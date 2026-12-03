//! Server-sent events: the app publishes JSON to a topic (the status, one session's
//! live view), and every stream that follows it gets it. Each stream has a short queue
//! of its own: one that can't keep up is dropped (its connection closes and the browser
//! comes back), never waited for, so a slow phone holds up no one else and the app
//! never blocks.

use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// What a stream follows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Topic {
    /// Limits and sessions (`/api/events`).
    Status,
    /// One session's live view (`/api/live/<id>/events`).
    Live(String),
}

struct Subscriber {
    id: u64,
    topic: Topic,
    device: String,
    queue: SyncSender<Arc<[u8]>>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    subscribers: Vec<Subscriber>,
    closed: bool,
}

/// The streams open now, by topic.
pub struct Hub {
    inner: Mutex<Inner>,
    /// Most events waiting for one stream before it's dropped.
    queue: usize,
}

impl Hub {
    pub fn new(queue: usize) -> Hub {
        Hub { inner: Mutex::new(Inner::default()), queue: queue.max(1) }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A stream of `topic` for `device`; `None` when `max` streams are open already (or
    /// the server stopped).
    pub fn subscribe(self: &Arc<Self>, topic: Topic, device: &str, max: usize) -> Option<Subscription> {
        let mut inner = self.lock();
        if inner.closed || inner.subscribers.len() >= max {
            return None;
        }
        let (queue, events) = std::sync::mpsc::sync_channel(self.queue);
        inner.next += 1;
        let id = inner.next;
        inner.subscribers.push(Subscriber { id, topic, device: device.into(), queue });
        Some(Subscription { id, events, hub: Arc::clone(self) })
    }

    /// Hands `payload` to every stream of `topic`; how many got it. Streams whose queue
    /// is full are dropped.
    pub fn publish(&self, topic: &Topic, payload: &[u8]) -> usize {
        let payload: Arc<[u8]> = Arc::from(payload);
        let mut delivered = 0;
        self.lock().subscribers.retain(|s| {
            if s.topic != *topic {
                return true;
            }
            match s.queue.try_send(Arc::clone(&payload)) {
                Ok(()) => {
                    delivered += 1;
                    true
                }
                Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
            }
        });
        delivered
    }

    /// How many streams follow `topic` (the app reads a session's transcript only while
    /// someone watches it).
    pub fn following(&self, topic: &Topic) -> usize {
        self.lock().subscribers.iter().filter(|s| s.topic == *topic).count()
    }

    /// How many streams are open.
    pub fn open(&self) -> usize {
        self.lock().subscribers.len()
    }

    /// The devices with a stream open, each once.
    pub fn devices(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.lock().subscribers.iter().map(|s| s.device.clone()).collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// Ends the streams of `device` (removed).
    pub fn drop_device(&self, device: &str) {
        self.lock().subscribers.retain(|s| s.device != device);
    }

    /// Ends every stream, and takes no new ones.
    pub fn close(&self) {
        let mut inner = self.lock();
        inner.closed = true;
        inner.subscribers.clear();
    }

    fn unsubscribe(&self, id: u64) {
        self.lock().subscribers.retain(|s| s.id != id);
    }
}

/// One open stream: its events, until it's dropped (then it leaves the hub).
pub struct Subscription {
    id: u64,
    pub events: Receiver<Arc<[u8]>>,
    hub: Arc<Hub>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.hub.unsubscribe(self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::TryRecvError;

    #[test]
    fn delivers_to_followers_of_a_topic() {
        let hub = Arc::new(Hub::new(4));
        let status = hub.subscribe(Topic::Status, "a", 8).unwrap();
        let live = hub.subscribe(Topic::Live("s1".into()), "b", 8).unwrap();
        assert_eq!((hub.open(), hub.following(&Topic::Status), hub.following(&Topic::Live("s2".into()))), (2, 1, 0));
        assert_eq!(hub.publish(&Topic::Status, b"{}"), 1);
        assert_eq!(hub.publish(&Topic::Live("s2".into()), b"{}"), 0);
        assert_eq!(&*status.events.try_recv().unwrap(), b"{}");
        assert_eq!(live.events.try_recv().err(), Some(TryRecvError::Empty));
        drop(status);
        assert_eq!(hub.following(&Topic::Status), 0);
    }

    #[test]
    fn drops_a_stream_that_cannot_keep_up() {
        let hub = Arc::new(Hub::new(2));
        let slow = hub.subscribe(Topic::Status, "a", 8).unwrap();
        let fast = hub.subscribe(Topic::Status, "b", 8).unwrap();
        for i in 0..2u8 {
            assert_eq!(hub.publish(&Topic::Status, &[i]), 2);
            fast.events.try_recv().unwrap();
        }
        // The slow one's queue is full: it goes, the other gets the event.
        assert_eq!(hub.publish(&Topic::Status, b"3"), 1);
        assert_eq!(&*fast.events.try_recv().unwrap(), b"3");
        assert_eq!(hub.open(), 1);
        assert_eq!(slow.events.iter().count(), 2, "what was queued, then the end");
    }

    #[test]
    fn limits_streams_and_ends_them() {
        let hub = Arc::new(Hub::new(2));
        let a = hub.subscribe(Topic::Status, "phone", 2).unwrap();
        let b = hub.subscribe(Topic::Live("x".into()), "tablet", 2).unwrap();
        assert!(hub.subscribe(Topic::Status, "phone", 2).is_none());
        assert_eq!(hub.devices(), ["phone", "tablet"]);
        hub.drop_device("phone");
        assert_eq!(a.events.recv().err(), Some(std::sync::mpsc::RecvError));
        let c = hub.subscribe(Topic::Status, "phone", 2).unwrap();
        hub.close();
        assert!(b.events.recv().is_err() && c.events.recv().is_err());
        assert!(hub.subscribe(Topic::Status, "phone", 2).is_none());
        assert_eq!(hub.publish(&Topic::Status, b"x"), 0);
    }
}
