//! What Codex's hooks told (`tracking::codex`): the last event of each session, kept for the
//! thread that reads Codex's files, which it wakes. The files stay what counts; an event fills in
//! what they don't say (that Codex asks the user to approve something) or say a moment later.

use crate::hook::HookMessage;
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

/// What a hook's event says of its session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Says {
    /// A prompt was sent, or a tool is through: it works.
    Works,
    /// It's about to ask for an approval: of the user, or of Codex's own reviewer.
    Asks,
    /// Its turn ended.
    Ends,
}

impl Says {
    fn of(event: &str) -> Option<Says> {
        match event {
            "UserPromptSubmit" | "PostToolUse" => Some(Says::Works),
            "PermissionRequest" => Some(Says::Asks),
            "Stop" | "Interrupt" => Some(Says::Ends),
            _ => None,
        }
    }
}

/// Sessions kept: the ones that said something last.
const KEPT: usize = 100;

#[derive(Default)]
struct Inner {
    /// By the session's id, as Codex has it: what, and when (unix ms).
    last: HashMap<String, (Says, i64)>,
    /// Something new since the reader looked.
    fresh: bool,
}

/// Shared between the app, which hears the hooks, and the reader.
#[derive(Clone, Default)]
pub struct Heard(Arc<(Mutex<Inner>, Condvar)>);

impl Heard {
    /// Keeps a hook's event and has the files read now.
    pub fn tell(&self, m: &HookMessage) {
        let Some(says) = Says::of(&m.event) else { return };
        self.change(|inner| {
            // They can arrive out of order: `PostToolUse` runs in the background.
            if inner.last.get(&m.session_id).is_none_or(|(_, at)| *at <= m.at_ms) {
                inner.last.insert(m.session_id.clone(), (says, m.at_ms));
            }
            if inner.last.len() > KEPT {
                let oldest = inner.last.iter().min_by_key(|(_, (_, at))| *at).map(|(id, _)| id.clone());
                oldest.and_then(|id| inner.last.remove(&id));
            }
        });
    }

    /// Has the files read now.
    pub fn wake(&self) {
        self.change(|_| {});
    }

    fn change(&self, change: impl FnOnce(&mut Inner)) {
        let (inner, woken) = &*self.0;
        let mut inner = inner.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut inner);
        inner.fresh = true;
        woken.notify_all();
    }

    /// The last event of the session `id` (as Codex has it), and when (unix seconds).
    pub(crate) fn last(&self, id: &str) -> Option<(Says, i64)> {
        let inner = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        inner.last.get(id).map(|(says, at)| (*says, at / 1000))
    }

    /// Until something new is told, `most` at the longest.
    pub(crate) fn wait(&self, most: Duration) {
        let (inner, woken) = &*self.0;
        let inner = inner.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut inner, _) =
            woken.wait_timeout_while(inner, most, |i| !i.fresh).unwrap_or_else(PoisonError::into_inner);
        inner.fresh = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_each_sessions_last_event_and_wakes_the_reader() {
        let heard = Heard::default();
        let tell = |id: &str, event: &str, at_ms: i64| {
            heard.tell(&HookMessage { event: event.into(), session_id: id.into(), at_ms, ..HookMessage::default() });
        };
        tell("a", "PermissionRequest", 5_000);
        tell("a", "PostToolUse", 4_000);
        tell("a", "Newer", 9_000);
        assert_eq!((heard.last("a"), heard.last("b")), (Some((Says::Asks, 5)), None));
        let started = std::time::Instant::now();
        heard.wait(Duration::from_secs(20));
        assert!(started.elapsed() < Duration::from_secs(10), "told already");
        heard.wait(Duration::from_millis(1));
        let other = heard.clone();
        let waker = std::thread::spawn(move || other.wake());
        heard.wait(Duration::from_secs(20));
        waker.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        tell("a", "UserPromptSubmit", 6_000);
        assert_eq!(heard.last("a"), Some((Says::Works, 6)));
        for i in 0..KEPT as i64 {
            tell(&format!("s{i}"), "Stop", 10_000 + i);
        }
        assert_eq!((heard.last("a"), heard.last("s0")), (None, Some((Says::Ends, 10))), "the oldest went");
    }
}
