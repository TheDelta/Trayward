//! The page as the server serves it ([`Page`], a [`Site`]): its files, and the status and
//! live views the app last handed over. The server's threads read it; the app (its UI
//! thread) writes it and publishes events through it, never waiting on a phone.
//!
//! - **A shared snapshot**: the app sets the status ([`Page::set_status`]) and each
//!   watched session's feed ([`Page::set_feed`]); a request takes a copy under a read
//!   lock. The one thing that reaches back into the app is a text a phone sends a session
//!   ([`Page::set_sender`]): the request's thread waits for the app to type it, one text
//!   at a time; the app's UI thread never waits for it.
//! - **Events**: the server hands the page its event hub when it starts
//!   ([`Site::attach`]), so the app publishes through the same object the server reads
//!   ([`Page::publish`]); while it's stopped, nothing is published.
//! - **Throttled** ([`Throttle`]): the status goes out when it changed, at most once a
//!   second.
//! - **Read only while watched** ([`Watches`]): a session's transcript is read only while
//!   a phone follows its live view, and no longer once none does.

use super::data::{self, FeedJson, VERSION};
use super::events::{Hub, Topic};
use super::router::{Answer, Asset, NotNow, Phone, Site};
use super::screen::Dialog;
use serde_json::{Map, Value, json};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, TryLockError};

/// How long a phone's job waits while another one's is done, at most.
const HAND_OVER_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// One of the page's files, as the app embeds it.
pub struct File {
    /// Where it's served (`/` for the page itself).
    pub path: &'static str,
    pub content_type: &'static str,
    pub body: &'static [u8],
}

/// Where the page's texts are served: to anyone (they're the app's translations, nothing
/// of the user's), so the pairing screen has them before the phone is paired.
pub const TEXT_PATH: &str = "/text.json";

#[derive(Default)]
struct Data {
    /// The status, without the time it's sent.
    status: Option<Value>,
    /// The page's texts: `{"lang": …, "text": {…}}`.
    texts: Value,
    /// The sessions with a live view, by id: their row in the status.
    heads: HashMap<String, Value>,
    /// Their feeds, while they're watched.
    feeds: HashMap<String, Value>,
}

/// A text a phone sends a session, for the app to type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    /// The session's id.
    pub id: String,
    /// The text, clean ([`super::send::clean`]).
    pub text: String,
    /// The device.
    pub device: Phone,
}

/// What a phone asks of a session's terminal, for the app to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    /// Type a text and send it.
    Send(Sent),
    /// Read the dialog it shows (session `id`).
    Look(String),
    /// Pick an option of the dialog it shows: session `id`, the answer, the device.
    Answer(String, Answer, Phone),
    /// Stop the turn it works on (Esc): session `id`, the device.
    Stop(String, Phone),
}

impl Job {
    /// The session it's for.
    pub fn session(&self) -> &str {
        match self {
            Job::Send(sent) => &sent.id,
            Job::Look(id) | Job::Answer(id, ..) | Job::Stop(id, _) => id,
        }
    }
}

/// What the app did: the text sent, the dialog read, the answer given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Done {
    Sent,
    Dialog(Dialog),
    Answered,
    Stopped,
}

/// Where the app takes a [`Job`] and does it: what it did, or why not. Called on the
/// request's thread, one at a time; it may take seconds.
pub type Sender = Box<dyn Fn(Job) -> Result<Done, NotNow> + Send + Sync>;

/// The page the app serves (see the module's documentation).
pub struct Page {
    files: &'static [File],
    data: RwLock<Data>,
    hub: Mutex<Option<Arc<Hub>>>,
    /// Where texts phones send go (and their answers, and asking for a dialog); none:
    /// nowhere.
    sender: Mutex<Option<Sender>>,
    /// Whether phones may answer dialogs.
    answering: AtomicBool,
    /// Now, in unix seconds (a test's own clock).
    clock: fn() -> i64,
}

fn now_secs() -> i64 {
    crate::os::now_ms() / 1000
}

impl Page {
    pub fn new(files: &'static [File]) -> Page {
        Page::with_clock(files, now_secs)
    }

    pub fn with_clock(files: &'static [File], clock: fn() -> i64) -> Page {
        Page {
            files,
            data: RwLock::new(Data::default()),
            hub: Mutex::new(None),
            sender: Mutex::new(None),
            answering: AtomicBool::new(false),
            clock,
        }
    }

    /// Where the texts phones send go (and their answers): to the app, which types them.
    pub fn set_sender(&self, sender: Sender) {
        *self.sender.lock().unwrap_or_else(PoisonError::into_inner) = Some(sender);
    }

    /// Whether phones may answer dialogs (the user's switch, with sending on).
    pub fn set_answering(&self, on: bool) {
        self.answering.store(on, Ordering::Relaxed);
    }

    /// Hands `job` to the app, one at a time (the next waits until this one is done, for
    /// [`HAND_OVER_WAIT`] at most: then it's busy, and one phone can't keep the others out).
    fn hand_over(&self, job: Job) -> Result<Done, NotNow> {
        let until = std::time::Instant::now() + HAND_OVER_WAIT;
        let sender = loop {
            match self.sender.try_lock() {
                Ok(sender) => break sender,
                Err(TryLockError::Poisoned(p)) => break p.into_inner(),
                Err(TryLockError::WouldBlock) if std::time::Instant::now() < until => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(TryLockError::WouldBlock) => return Err(NotNow::Busy),
            }
        };
        let send = sender.as_ref().ok_or(NotNow::Elsewhere)?;
        send(job)
    }

    /// Session `id`'s row, if it has a live view and runs in a terminal here; its state.
    fn in_terminal(&self, id: &str) -> Result<String, NotNow> {
        let data = self.read();
        let head = data.heads.get(id).ok_or(NotNow::Gone)?;
        if head["terminal"] != true {
            return Err(NotNow::Elsewhere);
        }
        Ok(head["state"].as_str().unwrap_or_default().to_string())
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Data> {
        self.data.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Data> {
        self.data.write().unwrap_or_else(PoisonError::into_inner)
    }

    fn hub(&self) -> Option<Arc<Hub>> {
        self.hub.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Takes the status (`data::status_json`) and the page's texts (`{"lang", "text"}`);
    /// the sessions with a live view are the status's sessions with `"live": true`. The
    /// sessions whose row changed (their live view's head), to publish again. The live views'
    /// streams of sessions that have none any more (ended, or the live view switched off) end:
    /// the browser comes back to a 404 and the page says the session ended.
    pub fn set_status(&self, status: Value, texts: Value) -> Vec<String> {
        let heads: HashMap<String, Value> = status["sessions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["live"] == true)
            .filter_map(|s| Some((s["id"].as_str()?.to_string(), s.clone())))
            .collect();
        let mut data = self.write();
        let mut changed: Vec<String> =
            heads.iter().filter(|(id, head)| data.heads.get(*id) != Some(head)).map(|(id, _)| id.clone()).collect();
        changed.sort();
        let removed: Vec<String> = data.heads.keys().filter(|id| !heads.contains_key(*id)).cloned().collect();
        // A session without a live view any more: its feed goes.
        data.feeds.retain(|id, _| heads.contains_key(id));
        data.heads = heads;
        data.status = Some(status);
        data.texts = texts;
        drop(data);
        // After the heads changed: a stream that starts now finds its session gone.
        if let Some(hub) = self.hub() {
            for id in removed {
                hub.drop_topic(&Topic::Live(id));
            }
        }
        changed
    }

    /// Takes the feed of session `id` (`data::FeedJson`), or drops it (`None`: no phone
    /// watches it any more).
    pub fn set_feed(&self, id: &str, feed: Option<Value>) {
        let mut data = self.write();
        match feed {
            Some(feed) if data.heads.contains_key(id) => {
                data.feeds.insert(id.to_string(), feed);
            }
            _ => {
                data.feeds.remove(id);
            }
        }
    }

    /// The ids of the sessions with a live view.
    pub fn live_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.read().heads.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// The status as sent: with the time, the language and the texts.
    pub fn status_bytes(&self) -> Vec<u8> {
        let data = self.read();
        let mut out = match &data.status {
            Some(Value::Object(status)) => status.clone(),
            _ => match data::status_json(&data::Status::default()) {
                Value::Object(empty) => empty,
                _ => Map::new(),
            },
        };
        out.insert("version".into(), VERSION.into());
        out.insert("now".into(), (self.clock)().into());
        out.insert("lang".into(), data.texts["lang"].clone());
        out.insert("text".into(), data.texts["text"].clone());
        Value::Object(out).to_string().into_bytes()
    }

    /// The live view of session `id` as sent; `None` if it has none.
    pub fn live_bytes(&self, id: &str) -> Option<Vec<u8>> {
        let data = self.read();
        let head = data.heads.get(id)?;
        Some(data::live_json(head, data.feeds.get(id), (self.clock)()).to_string().into_bytes())
    }

    /// How many streams follow `topic` (none while the server is stopped).
    pub fn following(&self, topic: &Topic) -> usize {
        self.hub().map_or(0, |hub| hub.following(topic))
    }

    /// Sends `topic`'s data to the streams that follow it (made only when some do); how
    /// many got it. Never waits on a phone.
    pub fn publish(&self, topic: &Topic) -> usize {
        let Some(hub) = self.hub() else { return 0 };
        if hub.following(topic) == 0 {
            return 0;
        }
        let payload = match topic {
            Topic::Status => Some(self.status_bytes()),
            Topic::Live(id) => self.live_bytes(id),
        };
        payload.map_or(0, |p| hub.publish(topic, &p))
    }
}

impl Site for Page {
    fn asset(&self, path: &str) -> Option<Asset> {
        if path == TEXT_PATH {
            let texts = self.read().texts.clone();
            let texts = if texts.is_null() { json!({ "lang": "en", "text": {} }) } else { texts };
            return Some(Asset { content_type: "application/json", body: Cow::Owned(texts.to_string().into_bytes()) });
        }
        self.files
            .iter()
            .find(|f| f.path == path)
            .map(|f| Asset { content_type: f.content_type, body: Cow::Borrowed(f.body) })
    }

    fn status(&self) -> Vec<u8> {
        self.status_bytes()
    }

    fn live(&self, id: &str) -> Option<Vec<u8>> {
        self.live_bytes(id)
    }

    fn attach(&self, hub: &Arc<Hub>) {
        *self.hub.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(hub));
    }

    fn detach(&self, hub: &Arc<Hub>) {
        let mut held = self.hub.lock().unwrap_or_else(PoisonError::into_inner);
        if held.as_ref().is_some_and(|h| Arc::ptr_eq(h, hub)) {
            *held = None;
        }
    }

    /// Only to a session with a live view that runs in a terminal here (`"terminal"`) and
    /// waits for a prompt (idle or done, as the status said last); the app looks again
    /// before it types. One text at a time: the next waits until this one is typed.
    fn send(&self, id: &str, text: &str, device: &Phone) -> Result<(), NotNow> {
        if !matches!(self.in_terminal(id)?.as_str(), "idle" | "done") {
            return Err(NotNow::Busy);
        }
        match self.hand_over(Job::Send(Sent { id: id.into(), text: text.into(), device: device.clone() }))? {
            Done::Sent => Ok(()),
            _ => Err(NotNow::Failed),
        }
    }

    fn answering(&self) -> bool {
        self.answering.load(Ordering::Relaxed)
    }

    /// Only of a session with a live view that runs in a terminal here and waits for the
    /// user (`needs_you`): any other shows no dialog.
    fn choices(&self, id: &str) -> Result<Dialog, NotNow> {
        if self.in_terminal(id)? != "needs_you" {
            return Err(NotNow::NoDialog);
        }
        match self.hand_over(Job::Look(id.into()))? {
            Done::Dialog(dialog) => Ok(dialog),
            _ => Err(NotNow::Failed),
        }
    }

    /// Only of a session with a live view that runs in a terminal here and works on a turn;
    /// the app looks at its terminal before it presses Esc.
    fn stop(&self, id: &str, device: &Phone) -> Result<(), NotNow> {
        if self.in_terminal(id)? != "working" {
            return Err(NotNow::Idle);
        }
        match self.hand_over(Job::Stop(id.into(), device.clone()))? {
            Done::Stopped => Ok(()),
            _ => Err(NotNow::Failed),
        }
    }

    /// As [`Page::choices`]; the app reads the dialog again before it presses the key.
    fn answer(&self, id: &str, answer: &Answer, device: &Phone) -> Result<(), NotNow> {
        if self.in_terminal(id)? != "needs_you" {
            return Err(NotNow::NoDialog);
        }
        match self.hand_over(Job::Answer(id.into(), answer.clone(), device.clone()))? {
            Done::Answered => Ok(()),
            _ => Err(NotNow::Failed),
        }
    }
}

/// Lets a value through when it changed, at most once per [`Throttle::GAP_MS`]: a
/// change that comes sooner waits for the next look (the app looks every second).
#[derive(Default)]
pub struct Throttle {
    sent: Option<Value>,
    at: Option<i64>,
}

impl Throttle {
    pub const GAP_MS: i64 = 1000;

    /// Whether `next` goes out now (`now` in unix ms); if so, it's taken as sent.
    pub fn due(&mut self, next: &Value, now: i64) -> bool {
        if self.sent.as_ref() == Some(next) || self.at.is_some_and(|at| now - at < Self::GAP_MS && now >= at) {
            return false;
        }
        self.sent = Some(next.clone());
        self.at = Some(now);
        true
    }
}

/// What [`Watches::update`] changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Watches started, and ended.
    pub started: Vec<String>,
    pub stopped: Vec<String>,
}

/// The sessions whose transcript is read for the page, while a phone follows their live
/// view: a watch `W` each (dropping it ends it), and its number, so a feed from a watch
/// that has ended since is dropped.
pub struct Watches<W> {
    on: HashMap<String, (u64, W)>,
    next: u64,
}

impl<W> Default for Watches<W> {
    fn default() -> Self {
        Watches { on: HashMap::new(), next: 0 }
    }
}

impl<W> Watches<W> {
    /// Starts a watch (`start(id, number)`) for each of `ids` that's `followed` and not
    /// watched yet, and ends the watches of sessions that aren't followed any more or
    /// aren't in `ids`.
    pub fn update(
        &mut self,
        ids: &[String],
        followed: impl Fn(&str) -> bool,
        mut start: impl FnMut(&str, u64) -> W,
    ) -> Changes {
        let mut changes = Changes::default();
        let mut gone: Vec<String> = self.on.keys().filter(|id| !ids.contains(id) || !followed(id)).cloned().collect();
        gone.sort();
        for id in gone {
            self.on.remove(&id);
            changes.stopped.push(id);
        }
        for id in ids {
            if self.on.contains_key(id) || !followed(id) {
                continue;
            }
            self.next += 1;
            self.on.insert(id.clone(), (self.next, start(id, self.next)));
            changes.started.push(id.clone());
        }
        changes
    }

    /// Whether the watch numbered `number` of session `id` still runs.
    pub fn current(&self, id: &str, number: u64) -> bool {
        self.on.get(id).is_some_and(|(n, _)| *n == number)
    }

    /// The sessions watched now.
    pub fn ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.on.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Ends every watch; the sessions they were for.
    pub fn clear(&mut self) -> Vec<String> {
        let ids = self.ids();
        for id in &ids {
            self.on.remove(id);
        }
        ids
    }
}

/// Where a session's transcript is (looked up again as it's read: it can move).
pub type Finder = Box<dyn Fn() -> Option<PathBuf> + Send>;

/// What the app hands the page while the companion is on: the status, when it changed, and the
/// live views phones follow.
pub struct Feeds {
    page: Arc<Page>,
    throttle: Throttle,
    watches: Watches<crate::live::Watch>,
}

impl Feeds {
    pub fn new(page: Arc<Page>) -> Feeds {
        Feeds { page, throttle: Throttle::default(), watches: Watches::default() }
    }

    /// Hands the page the `status` and its `texts` when they changed (at most once a second;
    /// `now` in unix ms), and sends them to the phones that follow it, with the live views whose
    /// session changed.
    pub fn publish(&mut self, status: &data::Status, texts: Value, now: i64) {
        let status = data::status_json(status);
        if !self.throttle.due(&json!([status, texts]), now) {
            return;
        }
        let changed = self.page.set_status(status, texts);
        self.page.publish(&Topic::Status);
        let watched = self.watches.ids();
        for id in changed.into_iter().filter(|id| watched.contains(id)) {
            self.page.publish(&Topic::Live(id));
        }
    }

    /// The sessions a phone follows the live view of (none while the companion is off, `on`).
    pub fn followed(&self, on: bool) -> Vec<String> {
        let ids = if on { self.page.live_ids() } else { Vec::new() };
        ids.into_iter().filter(|id| self.page.following(&Topic::Live(id.clone())) > 0).collect()
    }

    /// Reads the transcripts of the sessions in `followed` ([`Feeds::followed`], each with where
    /// its transcript is), and no others: started when a phone follows one, ended when none does.
    /// A feed goes to `post` with the session's id and its watch's number, for [`Feeds::feed`].
    pub fn follow(
        &mut self,
        followed: Vec<(String, Option<Finder>)>,
        post: &(impl Fn(String, u64, Value) + Clone + Send + 'static),
    ) {
        let ids: Vec<String> = followed.iter().map(|(id, _)| id.clone()).collect();
        let mut finders: HashMap<String, Option<Finder>> = followed.into_iter().collect();
        let start = |id: &str, number: u64| {
            let find = finders.remove(id).flatten();
            let (session, post) = (id.to_string(), post.clone());
            // The feed is made into JSON on the watch's thread, each entry's Markdown once.
            let feeds = Mutex::new(FeedJson::default());
            let deliver = move |snapshot| {
                let feed = feeds.lock().unwrap_or_else(PoisonError::into_inner).json(&snapshot);
                post(session.clone(), number, feed);
            };
            crate::live::watch(id.to_string(), move || find.as_ref().and_then(|f| f()), deliver)
        };
        for id in self.watches.update(&ids, |_| true, start).stopped {
            self.page.set_feed(&id, None);
        }
    }

    /// A feed from a watch: kept and sent, if that watch still runs.
    pub fn feed(&mut self, id: &str, number: u64, feed: Value) {
        if self.watches.current(id, number) {
            self.page.set_feed(id, Some(feed));
            self.page.publish(&Topic::Live(id.to_string()));
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::File;

    /// A page's files, as the app's would be.
    pub const FILES: &[File] = &[
        File { path: "/", content_type: "text/html; charset=utf-8", body: b"<!doctype html>page" },
        File { path: "/app.js", content_type: "text/javascript; charset=utf-8", body: b"\"use strict\";" },
    ];
}

#[cfg(test)]
mod tests {
    use super::testing::FILES;
    use super::*;
    use crate::provider::Provider;
    use crate::web::data::{Session, Status};
    use crate::web::screen::DialogKind;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn clock() -> i64 {
        1_800_000_000
    }

    fn session(id: &str, live: bool) -> Session {
        Session {
            id: id.into(),
            provider: if live { Provider::Claude } else { Provider::Codex },
            title: format!("Session {id}"),
            project: "shop".into(),
            state: crate::sessions::Status::Working,
            since: 1_799_999_000,
            waiting: None,
            details: String::new(),
            urgent: false,
            agents: 0,
            watching: None,
            cache_until: None,
            live,
            terminal: false,
        }
    }

    fn status(sessions: Vec<Session>) -> Value {
        data::status_json(&Status { sessions, ..Status::default() })
    }

    fn texts() -> Value {
        json!({ "lang": "de", "text": { "limits": "Limits" } })
    }

    fn parse(bytes: &[u8]) -> Value {
        serde_json::from_slice(bytes).unwrap()
    }

    #[test]
    fn serves_its_files_and_texts() {
        let page = Page::with_clock(FILES, clock);
        let index = page.asset("/").unwrap();
        assert_eq!((index.content_type, &*index.body), ("text/html; charset=utf-8", &b"<!doctype html>page"[..]));
        assert_eq!(page.asset("/app.js").unwrap().content_type, "text/javascript; charset=utf-8");
        assert!(page.asset("/missing.css").is_none());
        // The texts before the app gave any, and after.
        assert_eq!(parse(&page.asset(TEXT_PATH).unwrap().body), json!({ "lang": "en", "text": {} }));
        page.set_status(status(vec![]), texts());
        let text = page.asset(TEXT_PATH).unwrap();
        assert_eq!((text.content_type, parse(&text.body)), ("application/json", texts()));
    }

    #[test]
    fn the_status_goes_out_with_the_time_and_texts() {
        let page = Page::with_clock(FILES, clock);
        // Before the app said anything: empty.
        let empty = parse(&page.status());
        assert_eq!((empty["now"].clone(), empty["sessions"].clone()), (json!(1_800_000_000), json!([])));
        assert_eq!(empty["version"], VERSION);
        let changed = page.set_status(status(vec![session("a", true), session("b", false)]), texts());
        assert_eq!(changed, ["a"]);
        let sent = parse(&page.status());
        assert_eq!((sent["lang"].clone(), sent["text"]["limits"].clone()), (json!("de"), json!("Limits")));
        assert_eq!(sent["sessions"][1]["id"], "b");
        // The same again: no head changed.
        assert!(page.set_status(status(vec![session("a", true), session("b", false)]), texts()).is_empty());
        assert_eq!(page.live_ids(), ["a"]);
    }

    /// Live views: only of sessions in the status that have one, their feed while watched.
    #[test]
    fn live_views_only_for_listed_sessions() {
        let page = Page::with_clock(FILES, clock);
        assert!(page.live("a").is_none());
        page.set_status(status(vec![session("a", true), session("b", false)]), texts());
        let a = parse(&page.live("a").unwrap());
        assert_eq!(
            (a["title"].clone(), a["found"].clone(), a["now"].clone()),
            (json!("Session a"), json!("looking"), json!(1_800_000_000))
        );
        assert!(page.live("b").is_none(), "Codex: none");
        assert!(page.live("c").is_none());
        page.set_feed("a", Some(json!({ "found": "read", "entries": [{ "seq": 4 }] })));
        page.set_feed("c", Some(json!({ "found": "read" })));
        assert_eq!(parse(&page.live("a").unwrap())["entries"][0]["seq"], 4);
        assert!(page.live("c").is_none(), "a feed of a session not listed is dropped");
        // Its title changed: its head changed.
        let mut renamed = session("a", true);
        renamed.title = "Renamed".into();
        assert_eq!(page.set_status(status(vec![renamed]), texts()), ["a"]);
        assert_eq!(parse(&page.live("a").unwrap())["found"], "read");
        // It ended: its feed goes with it.
        page.set_status(status(vec![]), texts());
        assert!(page.live("a").is_none());
        page.set_status(status(vec![session("a", true)]), texts());
        assert_eq!(parse(&page.live("a").unwrap())["found"], "looking");
        // Not watched any more.
        page.set_feed("a", Some(json!({ "found": "read" })));
        page.set_feed("a", None);
        assert_eq!(parse(&page.live("a").unwrap())["found"], "looking");
    }

    #[test]
    fn publishes_through_the_servers_hub_while_it_runs() {
        let page = Page::with_clock(FILES, clock);
        page.set_status(status(vec![session("a", true)]), texts());
        // No server: nothing to publish to.
        assert_eq!((page.publish(&Topic::Status), page.following(&Topic::Status)), (0, 0));
        let hub = Arc::new(Hub::new(4));
        page.attach(&hub);
        // Nobody follows: nothing is made.
        assert_eq!(page.publish(&Topic::Status), 0);
        let status = hub.subscribe(Topic::Status, "phone", 8, 4).unwrap();
        let live = hub.subscribe(Topic::Live("a".into()), "phone", 8, 4).unwrap();
        let other = hub.subscribe(Topic::Live("z".into()), "phone", 8, 4).unwrap();
        assert_eq!(page.following(&Topic::Status), 1);
        assert_eq!(page.publish(&Topic::Status), 1);
        assert_eq!(parse(&status.events.try_recv().unwrap())["now"], 1_800_000_000);
        assert_eq!(page.publish(&Topic::Live("a".into())), 1);
        assert_eq!(parse(&live.events.try_recv().unwrap())["id"], "a");
        // A session without a live view: nothing.
        assert_eq!(page.publish(&Topic::Live("z".into())), 0);
        assert!(other.events.try_recv().is_err());
        // Another server's hub doesn't take this one away; the server's own stop does.
        page.detach(&Arc::new(Hub::new(1)));
        assert_eq!(page.following(&Topic::Status), 1);
        // The session ends: its live view's streams end with it, the status's stays.
        page.set_status(self::status(vec![]), texts());
        assert_eq!(live.events.recv().err(), Some(std::sync::mpsc::RecvError));
        assert_eq!(page.following(&Topic::Status), 1);
        page.detach(&hub);
        assert_eq!((page.following(&Topic::Status), page.publish(&Topic::Status)), (0, 0));
    }

    /// A text goes to the app only for a session in a terminal that waits for a prompt; a
    /// dialog is read and answered only for one that waits for the user.
    #[test]
    fn hands_a_text_to_the_app_only_when_its_session_takes_it() {
        let page = Page::with_clock(FILES, clock);
        let mut idle = session("a", true);
        idle.state = crate::sessions::Status::Idle;
        idle.terminal = true;
        let done = Session { id: "d".into(), state: crate::sessions::Status::Done, ..idle.clone() };
        let busy = Session { id: "w".into(), state: crate::sessions::Status::Working, ..idle.clone() };
        let asks = Session { id: "n".into(), state: crate::sessions::Status::NeedsInput, ..idle.clone() };
        let code = Session { id: "c".into(), terminal: false, ..idle.clone() };
        page.set_status(status(vec![idle, done, busy, asks, code, session("x", false)]), texts());
        let pixel = Phone { id: "p1".into(), name: "Pixel".into() };
        // Nobody to hand it to yet.
        assert_eq!(page.send("a", "hi", &pixel), Err(NotNow::Elsewhere));
        let dialog = Dialog { kind: DialogKind::Question, text: vec!["Which?".into()], options: vec![], tabs: vec![] };
        let got = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&got);
        let shown = dialog.clone();
        page.set_sender(Box::new(move |job| {
            into.lock().unwrap().push(job.clone());
            match job {
                Job::Send(sent) if sent.text == "draft" => Err(NotNow::Draft),
                Job::Send(_) => Ok(Done::Sent),
                Job::Look(_) => Ok(Done::Dialog(shown.clone())),
                Job::Answer(..) => Ok(Done::Answered),
                Job::Stop(..) => Ok(Done::Stopped),
            }
        }));
        assert_eq!(page.send("a", "hi", &pixel), Ok(()));
        assert_eq!(page.send("d", "go on", &pixel), Ok(()));
        // What the app says of the typing comes back.
        assert_eq!(page.send("a", "draft", &pixel), Err(NotNow::Draft));
        assert_eq!(page.send("w", "hi", &pixel), Err(NotNow::Busy));
        assert_eq!(page.send("n", "hi", &pixel), Err(NotNow::Busy));
        assert_eq!(page.send("c", "hi", &pixel), Err(NotNow::Elsewhere));
        assert_eq!(page.send("x", "hi", &pixel), Err(NotNow::Gone), "no live view");
        assert_eq!(page.send("z", "hi", &pixel), Err(NotNow::Gone));
        // Dialogs: only of a session that waits for the user.
        let answer = Answer { number: 1, label: "Yes".into(), key: "k".into(), text: None, tab: None };
        assert_eq!(page.choices("n"), Ok(dialog));
        assert_eq!(page.answer("n", &answer, &pixel), Ok(()));
        assert_eq!(page.choices("a"), Err(NotNow::NoDialog));
        assert_eq!(page.answer("w", &answer, &pixel), Err(NotNow::NoDialog));
        assert_eq!(page.choices("c"), Err(NotNow::Elsewhere));
        assert_eq!(page.answer("z", &answer, &pixel), Err(NotNow::Gone));
        // Stopping: only a session that works on a turn.
        assert_eq!(page.stop("w", &pixel), Ok(()));
        assert_eq!(page.stop("a", &pixel), Err(NotNow::Idle));
        assert_eq!(page.stop("c", &pixel), Err(NotNow::Elsewhere));
        assert!(!page.answering());
        page.set_answering(true);
        assert!(page.answering());
        let jobs = got.lock().unwrap().clone();
        let sent = |id: &str, text: &str| Job::Send(Sent { id: id.into(), text: text.into(), device: pixel.clone() });
        assert_eq!(
            jobs,
            [
                sent("a", "hi"),
                sent("d", "go on"),
                sent("a", "draft"),
                Job::Look("n".into()),
                Job::Answer("n".into(), answer, pixel.clone()),
                Job::Stop("w".into(), pixel.clone()),
            ]
        );
    }

    #[test]
    fn the_throttle_lets_changes_through_once_a_second() {
        let mut t = Throttle::default();
        let (a, b) = (json!({ "a": 1 }), json!({ "a": 2 }));
        assert!(t.due(&a, 10_000));
        assert!(!t.due(&a, 20_000), "unchanged");
        let mut t = Throttle::default();
        assert!(t.due(&a, 10_000));
        assert!(!t.due(&b, 10_500), "too soon");
        assert!(t.due(&b, 11_000), "a second later");
        assert!(!t.due(&b, 11_000));
        // The clock went back: not held up for good.
        assert!(t.due(&a, 5_000));
    }

    /// A watch that says when it ends.
    struct Fake(String, Rc<RefCell<Vec<String>>>);

    impl Drop for Fake {
        fn drop(&mut self) {
            self.1.borrow_mut().push(format!("end {}", self.0));
        }
    }

    #[test]
    fn reads_a_transcript_only_while_a_phone_follows_it() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut w: Watches<Fake> = Watches::default();
        let ids = vec!["a".to_string(), "b".to_string()];
        let start = |id: &str, n: u64| {
            log.borrow_mut().push(format!("start {id} {n}"));
            Fake(id.into(), Rc::clone(&log))
        };
        // Nobody follows: nothing is read.
        assert_eq!(w.update(&ids, |_| false, start), Changes::default());
        // A phone follows a.
        let changes = w.update(&ids, |id| id == "a", start);
        assert_eq!(changes, Changes { started: vec!["a".into()], stopped: vec![] });
        assert!(w.current("a", 1) && !w.current("a", 2) && !w.current("b", 1));
        // Still followed: not started again.
        assert_eq!(w.update(&ids, |id| id == "a", start), Changes::default());
        // Now b too, and a no more.
        let changes = w.update(&ids, |id| id == "b", start);
        assert_eq!(changes, Changes { started: vec!["b".into()], stopped: vec!["a".into()] });
        assert_eq!(w.ids(), ["b"]);
        // b's session ended: its watch ends, though followed.
        let changes = w.update(&[], |_| true, start);
        assert_eq!(changes.stopped, ["b"]);
        assert!(!w.current("b", 2));
        w.update(&ids, |_| true, start);
        assert_eq!(w.clear(), ["a", "b"]);
        // Ended before others start.
        assert_eq!(
            *log.borrow(),
            ["start a 1", "end a", "start b 2", "end b", "start a 3", "start b 4", "end a", "end b",]
        );
    }
}
