//! What the app remembers across restarts: the last usage numbers and the
//! tracked sessions, in `state.json` in Trayward's folder (`%LOCALAPPDATA%\Trayward`, see
//! `os::data_dir`).

use crate::sessions::Sessions;
use crate::usage::Usage;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub usage: Option<Usage>,
    /// When `usage` was fetched (unix seconds).
    pub fetched_at: Option<i64>,
    /// Name of the subscription plan, e.g. "Ultra".
    pub plan: Option<String>,
    /// Readings of the weekly limit, for the daily budget and pace.
    pub history: Vec<crate::forecast::Sample>,
    pub sessions: Sessions,
    /// Limit warnings already shown: (which, the window's reset time).
    pub warned: Vec<(String, i64)>,
    /// Notifications are snoozed until then (unix seconds).
    pub snoozed_until: Option<i64>,
    /// The session pinned to the taskbar.
    pub pinned: Option<String>,
    /// The week (its Monday, unix seconds) the weekly summary was last made for.
    pub summary_week: Option<i64>,
    /// The weeks that are over, as they were summed up, the latest first.
    pub weeks: Vec<crate::alerts::Week>,
    /// The weekly limit's windows that are over, with their days, the latest first.
    pub limit_weeks: Vec<crate::forecast::LimitWeek>,
    /// Codex's weekly limit: its readings and its windows that are over (Claude's are `history` and
    /// `limit_weeks`, from before there were others).
    pub codex_limits: crate::limits::Kept,
    /// When the update check last asked GitHub (unix seconds).
    pub update_checked: Option<i64>,
    /// The newer version a bubble already told about.
    pub update_announced: Option<String>,
    /// The newer release the last check found, shown until a check finds none or this
    /// version is it (`update::still_newer`).
    pub update: Option<crate::update::Release>,
    /// The newer version the user skipped (the flyout's ×): it then shows only in
    /// Settings → About and the menu; a newer one shows everywhere again.
    pub update_skipped: Option<String>,
    /// The version that was installed here and didn't start, so this one came back: it isn't
    /// installed by itself again.
    pub update_failed: Option<String>,
    /// The GPG agent's process id and when it unlocked the signing key.
    pub gpg_unlocked: Option<(u32, i64)>,
    /// The session mailbox's folder last found (not one set in the settings).
    pub mailbox_found: Option<String>,
    /// The web companion's paired devices: their ids, names, and their keys' hashes (not
    /// the keys: a hash lets no one in).
    pub web_devices: Vec<crate::web::pairing::Device>,
    /// The web companion's activity log: what phones did and tried (`web::activity`).
    pub web_activity: crate::web::activity::Activity,
}

#[cfg(any(test, feature = "testing"))]
thread_local! {
    static TEST_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Points the tests of this thread (and the writers they start) at their own
/// folder: tests never read or write the real state.
#[cfg(any(test, feature = "testing"))]
pub fn use_dir(dir: &std::path::Path) {
    TEST_DIR.with(|d| *d.borrow_mut() = Some(dir.to_path_buf()));
}

fn path() -> Option<PathBuf> {
    Some(dir()?.join("state.json"))
}

/// The folder Trayward keeps its state in: none in a test that didn't set its own.
pub(crate) fn dir() -> Option<PathBuf> {
    #[cfg(any(test, feature = "testing"))]
    {
        TEST_DIR.with(|d| d.borrow().clone())
    }
    #[cfg(not(any(test, feature = "testing")))]
    {
        crate::os::data_dir()
    }
}

/// The state as saved, for another program that only reads it (the Linux app's windows): what
/// can be read of it, never set aside or written.
pub fn read() -> Saved {
    if crate::demo::active() {
        // With the limits its tray would have fetched.
        return Saved { usage: Some(crate::demo::usage(crate::os::now_ms() / 1000)), ..load() };
    }
    read_from(path().as_deref())
}

/// What can be read of the state file at `path`; the defaults without one.
fn read_from(path: Option<&std::path::Path>) -> Saved {
    let bytes = path.and_then(|path| std::fs::read(path).ok());
    bytes.and_then(|b| parse(&b)).map(|(saved, _)| saved).unwrap_or_default()
}

pub fn load() -> Saved {
    if crate::demo::active() {
        // Made-up usage history; nothing of the real state.
        let now = crate::os::now_ms() / 1000;
        return Saved {
            history: crate::demo::history(now),
            plan: Some(crate::demo::plan().into()),
            codex_limits: crate::limits::Kept { history: crate::demo::codex_history(now), weeks: Vec::new() },
            ..Default::default()
        };
    }
    let Some(path) = path() else { return Saved::default() };
    let Ok(bytes) = std::fs::read(&path) else { return Saved::default() };
    match parse(&bytes) {
        Some((saved, true)) => saved,
        found => {
            // Not all of it readable (cut off, or from a newer version): set
            // aside, not overwritten by the next save, so it can be recovered.
            // What could be read is used.
            crate::log::error("state", "state.json couldn't be read whole: set aside as state.bad.json");
            let _ = std::fs::rename(&path, path.with_extension("bad.json"));
            found.map(|(saved, _)| saved).unwrap_or_default()
        }
    }
}

/// Reads a state file: whole, or else field by field and the lists item by item,
/// so one unreadable part (a session's numbers, one reading) doesn't lose the rest
/// (the other sessions, the history of the weekly limit). `None` if it isn't JSON
/// at all; the flag says whether all was read.
pub(crate) fn parse(bytes: &[u8]) -> Option<(Saved, bool)> {
    if let Ok(saved) = serde_json::from_slice::<Saved>(bytes) {
        return Some((saved, true));
    }
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    fn field<T: serde::de::DeserializeOwned + Default>(v: &serde_json::Value, key: &str) -> T {
        serde_json::from_value(v[key].clone()).unwrap_or_default()
    }
    let saved = Saved {
        usage: field(&v, "usage"),
        fetched_at: field(&v, "fetched_at"),
        plan: field(&v, "plan"),
        history: items(&v["history"]),
        sessions: Sessions::readable(&v["sessions"]),
        warned: items(&v["warned"]),
        snoozed_until: field(&v, "snoozed_until"),
        pinned: field(&v, "pinned"),
        summary_week: field(&v, "summary_week"),
        weeks: items(&v["weeks"]),
        limit_weeks: items(&v["limit_weeks"]),
        codex_limits: crate::limits::Kept::readable(&v["codex_limits"]),
        update_checked: field(&v, "update_checked"),
        update_announced: field(&v, "update_announced"),
        update: field(&v, "update"),
        update_skipped: field(&v, "update_skipped"),
        update_failed: field(&v, "update_failed"),
        gpg_unlocked: field(&v, "gpg_unlocked"),
        mailbox_found: field(&v, "mailbox_found"),
        web_devices: items(&v["web_devices"]),
        web_activity: crate::web::activity::Activity { entries: items(&v["web_activity"]["entries"]) },
    };
    Some((saved, false))
}

/// The items of a saved list that can be read; the others are left out.
pub(crate) fn items<T: serde::de::DeserializeOwned>(list: &serde_json::Value) -> Vec<T> {
    let all = list.as_array().map(Vec::as_slice).unwrap_or_default();
    all.iter().filter_map(|item| serde_json::from_value(item.clone()).ok()).collect()
}

/// Saves the state on its own thread, so the UI thread never waits for the
/// disk. Saves that follow each other closely (every hook event and every
/// reading of the sessions asks for one) become one: the newest state is written
/// half a minute after the first request. Exiting, and Windows shutting down,
/// write it at once (`flush`).
#[derive(Clone)]
pub struct Writer(std::sync::mpsc::Sender<Request>);

enum Request {
    Save(Box<Saved>),
    /// Write what's waiting now and answer when it's on disk.
    Flush(std::sync::mpsc::Sender<()>),
}

/// How long a save waits for newer ones: while sessions work, the state changes
/// every second or two, and the whole file (with its weeks of readings) would be
/// written as often.
const SAVE_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

impl Writer {
    pub fn spawn() -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<Request>();
        #[cfg(any(test, feature = "testing"))]
        let dir = TEST_DIR.with(|d| d.borrow().clone());
        std::thread::spawn(move || {
            #[cfg(any(test, feature = "testing"))]
            TEST_DIR.with(|d| *d.borrow_mut() = dir);
            crate::os::background_thread();
            while let Ok(first) = rx.recv() {
                let (mut newest, mut waiting) = match first {
                    Request::Save(s) => (Some(s), None),
                    Request::Flush(done) => (None, Some(done)),
                };
                let until = std::time::Instant::now() + SAVE_AFTER;
                while waiting.is_none() {
                    match rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
                        Ok(Request::Save(s)) => newest = Some(s),
                        Ok(Request::Flush(done)) => waiting = Some(done),
                        Err(_) => break,
                    }
                }
                if let Some(s) = newest {
                    save(&s);
                }
                if let Some(done) = waiting {
                    let _ = done.send(());
                }
            }
        });
        Self(tx)
    }

    /// Saves `saved` soon.
    pub fn save(&self, saved: Saved) {
        let _ = self.0.send(Request::Save(Box::new(saved)));
    }

    /// Waits until everything asked for is on disk (when the app exits).
    pub fn flush(&self) {
        let (done, wait) = std::sync::mpsc::channel();
        if self.0.send(Request::Flush(done)).is_ok() {
            let _ = wait.recv_timeout(std::time::Duration::from_secs(3));
        }
    }
}

/// Best effort: losing the cache only means starting empty next time.
fn save(saved: &Saved) {
    if crate::demo::active() {
        return;
    }
    let Some(path) = path() else { return };
    let Ok(bytes) = serde_json::to_vec(saved) else { return };
    if let Some(dir) = path.parent() {
        let _ = crate::os::create_private_dir(dir);
    }
    let tmp = path.with_extension("json.tmp");
    let written = crate::os::replace_file(&path, &tmp, &bytes).map_err(|e| format!("state.json not saved: {e}"));
    crate::log::state("state", written.err().as_deref());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_it_can_read_of_a_damaged_state() {
        let ok = br#"{"history":[{"at":1,"used":5.0,"resets_at":null}],"warned":[["weekly80",9]]}"#;
        let (saved, whole) = parse(ok).unwrap();
        assert!(whole);
        assert_eq!((saved.history.len(), saved.warned.len()), (1, 1));
        // Every field may be missing: a file from before it was kept.
        assert!(parse(b"{}").is_some_and(|(_, whole)| whole));
        // A session list it can't read: the history stays.
        let bad = br#"{"history":[{"at":1,"used":5.0,"resets_at":null}],"sessions":{"list":[{"id":7}]}}"#;
        let (saved, whole) = parse(bad).unwrap();
        assert!(!whole);
        assert_eq!(saved.history.len(), 1);
        // One session or reading it can't read: the others stay.
        let good = serde_json::json!({"id": "a", "cwd": "x", "status": "Working", "since_ms": 1, "updated_ms": 1, "agents": []});
        let session: crate::sessions::Session = serde_json::from_value(good.clone()).unwrap();
        let bad =
            serde_json::json!({"id": "b", "cwd": "x", "status": "Newer", "since_ms": 1, "updated_ms": 1, "agents": []});
        let v = serde_json::json!({"list": [good, bad], "hidden": {"b": 3}});
        let state = serde_json::json!({
            "history": [{"at": 1, "used": 5.0, "resets_at": null}, {"at": "two"}],
            "sessions": v,
        });
        let (saved, whole) = parse(state.to_string().as_bytes()).unwrap();
        assert!(!whole);
        assert_eq!(saved.history.len(), 1);
        assert_eq!(saved.sessions.iter().collect::<Vec<_>>(), [&session]);
        assert!(saved.sessions.is_hidden("b"));
        assert_eq!(parse(b"cut off {").map(|(_, w)| w), None);
    }

    /// The web companion's activity log: kept, read back; an entry that can't be read loses
    /// only itself.
    #[test]
    fn keeps_the_activity_log() {
        use crate::web::activity::{Activity, Entry, Kind};
        let mut log = Activity::default();
        log.add(
            Entry {
                done: true,
                device: "Pixel".into(),
                what: "hi".into(),
                ..Entry::new(Kind::Sent, 1_800_000_000_000)
            },
            1_800_000_000_000,
        );
        let saved = Saved { web_activity: log.clone(), ..Default::default() };
        let (back, whole) = parse(&serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(whole);
        assert_eq!(back.web_activity, log);
        let entry = serde_json::to_value(&log.entries[0]).unwrap();
        let state = serde_json::json!({"web_activity": {"entries": [{"at": "late"}, entry]}, "sessions": {"list": [{"id": 7}]}});
        let (back, whole) = parse(state.to_string().as_bytes()).unwrap();
        assert!(!whole);
        assert_eq!(back.web_activity, log);
    }

    /// Another program reads what it can of the file, and never sets it aside.
    #[test]
    fn reading_only_takes_what_it_can_and_moves_nothing() {
        // The test's own folder, where `path` points in tests: never this PC's state.
        let dir = test_dir("read-only");
        let path = super::path().unwrap();
        assert!(path.starts_with(&dir));
        // Nothing there yet: the defaults.
        assert_eq!(read().plan, None);
        let damaged = r#"{"plan": "max", "fetched_at": "not a number"}"#;
        std::fs::write(&path, damaged).unwrap();
        let saved = read();
        assert_eq!(saved.plan.as_deref(), Some("max"));
        assert_eq!(saved.fetched_at, None);
        // Only read: not set aside, not rewritten.
        assert!(!path.with_extension("bad.json").exists(), "left where it is");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), damaged);
        assert_eq!(read_from(Some(&dir.join("missing.json"))).plan, None);
        assert_eq!(read_from(None).plan, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trayward-store-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        use_dir(&dir);
        dir
    }

    /// The web companion's devices: kept, read back; a state from before has none, and one
    /// device that can't be read loses only itself.
    #[test]
    fn keeps_the_paired_devices() {
        use crate::web::pairing::Device;
        let phone = Device {
            id: "0123456789abcdef".into(),
            name: "Pixel".into(),
            key_hash: "ab".repeat(32),
            paired_at: 1_800_000_000_000,
            last_seen: 1_800_000_100_000,
            may_send: true,
            last_sent: 1_800_000_050_000,
            pin_wrong: 2,
        };
        let saved = Saved { web_devices: vec![phone.clone()], ..Default::default() };
        let (back, whole) = parse(&serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(whole);
        assert_eq!(back.web_devices, std::slice::from_ref(&phone));
        let (old, whole) = parse(br#"{"plan":"Max"}"#).unwrap();
        assert!(whole && old.web_devices.is_empty());
        // A field missing: its default; one of another type: that device goes.
        let state = serde_json::json!({
            "web_devices": [{"id": "1", "name": "Old"}, {"id": 2}, serde_json::to_value(&phone).unwrap()],
            "sessions": {"list": [{"id": 7}]},
        });
        let (back, whole) = parse(state.to_string().as_bytes()).unwrap();
        assert!(!whole);
        assert_eq!(back.web_devices.len(), 2);
        assert_eq!((back.web_devices[0].name.as_str(), back.web_devices[0].paired_at), ("Old", 0));
        assert_eq!(back.web_devices[1], phone);
    }

    #[test]
    fn nothing_is_read_or_written_without_a_folder() {
        // A test thread that set no folder of its own never reaches the real state.
        assert!(path().is_none());
        assert!(load().plan.is_none());
        save(&Saved { plan: Some("Max".into()), ..Default::default() });
    }

    #[test]
    fn saves_and_loads_the_state() {
        let dir = test_dir("saves");
        assert!(load().history.is_empty());
        let w = Writer::spawn();
        // Saves close together become one: the newest.
        w.save(Saved { plan: Some("Pro".into()), ..Default::default() });
        w.save(Saved { plan: Some("Max".into()), pinned: Some("abc".into()), ..Default::default() });
        w.flush();
        let saved = load();
        assert_eq!((saved.plan.as_deref(), saved.pinned.as_deref()), (Some("Max"), Some("abc")));
        assert!(!dir.join("state.json.tmp").exists());
        // A flush with nothing waiting answers too.
        w.flush();
        drop(w);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sets_a_damaged_state_aside() {
        let dir = test_dir("damaged");
        let file = dir.join("state.json");
        std::fs::write(&file, br#"{"plan":"Max","sessions":{"list":[{"id":7}]}}"#).unwrap();
        let saved = load();
        assert_eq!(saved.plan.as_deref(), Some("Max"));
        assert!(!file.exists() && dir.join("state.bad.json").is_file());
        // Not JSON at all: nothing of it, and set aside too.
        std::fs::write(&file, b"cut off {").unwrap();
        assert!(load().plan.is_none());
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_that_fails_leaves_nothing_behind() {
        let dir = test_dir("fails");
        // The state's folder is a file: nothing can be written into it.
        let blocked = dir.join("blocked");
        std::fs::write(&blocked, b"").unwrap();
        use_dir(&blocked);
        save(&Saved::default());
        assert!(std::fs::read(&blocked).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
