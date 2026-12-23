//! The log file, for finding out what went wrong: `trayward.log` next to the exe, or in
//! Trayward's data folder where the exe's can't be written to.
//!
//! - Nothing is written until an app calls [`start`] (the hook mode, the terminal helper and the
//!   demo never do), nor with the level at Off.
//! - With any other level each run writes when it started and ended. A start that finds the
//!   last run without its end says so: a crash, or the system ended it.
//! - It never holds what's private: callers log what happened, not sessions' names, projects or
//!   texts, and `clean` takes tokens, the home folder and line breaks out of every line.
//! - Written on a thread of its own, so no caller waits for the disk. Only a panic writes
//!   itself, since the process ends right after.

use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How much is logged; each level has the ones before it too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Off,
    /// What failed, and crashes.
    #[default]
    Errors,
    /// What works again, and tools given up on because they didn't finish.
    Info,
    /// Each time the usage is asked for and each tool run (`git`, `glab`…), with how long it took.
    Debug,
}

impl Level {
    pub const ALL: [Level; 4] = [Level::Off, Level::Errors, Level::Info, Level::Debug];

    /// As it's kept in the settings.
    pub fn number(self) -> u8 {
        self as u8
    }

    /// From the settings; one a newer version may have added is the default.
    pub fn from_number(n: u32) -> Level {
        Level::ALL.into_iter().find(|l| u32::from(l.number()) == n).unwrap_or_default()
    }
}

/// The log's name, and the one before it once that was full.
pub const NAME: &str = "trayward.log";
const OLD_NAME: &str = "trayward.old.log";
/// A full log becomes the old one, so both together stay under twice this.
const MOST: u64 = 1024 * 1024;
/// A line's longest text, in characters.
const LINE: usize = 500;

/// What a run writes first and last (and nothing else says).
const STARTED: &str = "START";
const ENDED: &str = "END";

static LEVEL: AtomicU8 = AtomicU8::new(0);
static LOG: Mutex<Option<Running>> = Mutex::new(None);
/// What each part said last of why it fails ([`state`]).
static FAILING: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
/// Held while the log is written to, so it isn't renamed under someone else's line.
static WRITING: Mutex<()> = Mutex::new(());

struct Running {
    path: PathBuf,
    /// What runs: the version, the system.
    about: String,
    to: Sender<Line>,
}

enum Line {
    /// A run's start (its line), after a look at whether the last one ended.
    Start(String),
    Text(String),
    /// Answered once everything before it is written.
    Flush(Sender<()>),
}

fn running() -> MutexGuard<'static, Option<Running>> {
    LOG.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts logging into the first of `folders` that can be written to, and has panics logged
/// from now on. `about` says what runs (the version, the system).
pub fn start(folders: &[PathBuf], level: Level, about: &str) {
    let Some(path) = folders.iter().map(|f| f.join(NAME)).find(|p| writable(p, level)) else { return };
    let (to, lines) = channel::<Line>();
    let file = path.clone();
    std::thread::spawn(move || {
        while let Ok(line) = lines.recv() {
            let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
            match line {
                Line::Start(text) => {
                    if unfinished(&file) {
                        let why = "the last run didn't end properly: it crashed, or the system or a user ended it";
                        write(&file, &self::line(crate::os::now_ms(), "ERROR", "app", why), MOST);
                    }
                    write(&file, &text, MOST);
                }
                Line::Text(text) => write(&file, &text, MOST),
                Line::Flush(done) => {
                    let _ = done.send(());
                }
            }
        }
    });
    *running() = Some(Running { path, about: about.to_string(), to });
    set_level(level);
    log_panics(about.to_string());
}

/// Whether the log can be kept at `path`. With the level at Off no file is made for it: only
/// one that's there is tried.
fn writable(path: &Path, level: Level) -> bool {
    // On a PC's first start Trayward's data folder isn't there yet.
    if path.parent().is_some_and(|folder| std::fs::create_dir_all(folder).is_err()) {
        return false;
    }
    if level == Level::Off && !path.exists() {
        // Tried when it's switched on: a name of its own, gone right after.
        let probe = path.with_extension("tmp");
        // (A file of that name that's there already is someone else's, and stays.)
        let made = std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).is_ok();
        if made {
            let _ = std::fs::remove_file(probe);
        }
        return made;
    }
    append(path).is_ok()
}

fn append(path: &Path) -> std::io::Result<File> {
    std::fs::OpenOptions::new().create(true).append(true).open(path)
}

/// Logs from now on at `level`. Switched on, a run begins for the log; switched off, it ends.
pub fn set_level(level: Level) {
    let before = Level::from_number(LEVEL.load(Ordering::Relaxed).into());
    if before == level {
        return;
    }
    if level == Level::Off {
        // First, so no other thread's line comes after the end.
        LEVEL.store(0, Ordering::Relaxed);
        // Nothing after this says how the run ended: it's over for the log.
        send(ENDED, "app", "logging switched off");
    }
    if before == Level::Off {
        // What failed before it was switched off is said again, if it still does.
        *FAILING.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let Some(about) = running().as_ref().map(|r| r.about.clone()) else { return };
        put(Line::Start(line(crate::os::now_ms(), STARTED, "app", &about)));
    }
    LEVEL.store(level.number(), Ordering::Relaxed);
}

/// Where the log is, once [`start`] found a place.
pub fn path() -> Option<PathBuf> {
    running().as_ref().map(|r| r.path.clone())
}

/// The run ends as it should; waits until everything is written.
pub fn end() {
    // Off first, so no other thread's line comes after the end.
    if LEVEL.swap(0, Ordering::Relaxed) != 0 {
        send(ENDED, "app", "");
        flush();
    }
}

/// Waits (briefly) until everything logged so far is written.
pub fn flush() {
    let (done, wait) = channel();
    if put(Line::Flush(done)) {
        let _ = wait.recv_timeout(Duration::from_secs(1));
    }
}

/// Whether lines of `level` are logged.
pub fn on(level: Level) -> bool {
    LEVEL.load(Ordering::Relaxed) >= level.number()
}

/// Something failed. `area` is the part of Trayward it's about ("usage", "mqtt").
pub fn error(area: &str, text: &str) {
    if on(Level::Errors) {
        send("ERROR", area, text);
    }
}

pub fn info(area: &str, text: &str) {
    if on(Level::Info) {
        send("INFO", area, text);
    }
}

/// `text` is only made when it's logged.
pub fn debug(area: &str, text: impl FnOnce() -> String) {
    if on(Level::Debug) {
        send("DEBUG", area, &text());
    }
}

/// How a part of Trayward stands: `why` it fails, or `None` when it works. Logged when that
/// changes, so a failure that repeats every minute is one line.
pub fn state(area: &str, why: Option<&str>) {
    // Off: not taken note of, so what still fails is logged once it's on.
    if !on(Level::Errors) {
        return;
    }
    let before = {
        let mut failing = FAILING.lock().unwrap_or_else(PoisonError::into_inner);
        let failing = failing.get_or_insert_default();
        match why {
            Some(why) => failing.insert(area.to_string(), why.to_string()),
            None => failing.remove(area),
        }
    };
    match why {
        Some(why) if before.as_deref() != Some(why) => error(area, why),
        None if before.is_some() => info(area, "works again"),
        _ => {}
    }
}

/// A part of Trayward was switched off: neither failing nor working. On again, a failure is said anew.
pub fn forget(area: &str) {
    if let Some(failing) = FAILING.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        failing.remove(area);
    }
}

/// [`state`] of what gave `result`.
pub fn outcome<T>(area: &str, result: &Result<T, String>) {
    state(area, result.as_ref().err().map(String::as_str));
}

fn send(kind: &str, area: &str, text: &str) {
    // Made before the lock is taken: a panic in there would log itself, and wait for the lock.
    put(Line::Text(line(crate::os::now_ms(), kind, area, text)));
}

/// Hands `line` to the log's thread; false when there's none.
fn put(line: Line) -> bool {
    running().as_ref().is_some_and(|r| r.to.send(line).is_ok())
}

/// `2026-12-23T14:45:34.120Z ERROR usage: …`, in UTC, so it reads the same everywhere.
fn line(ms: i64, kind: &str, area: &str, text: &str) -> String {
    let at = crate::timefmt::rfc3339(ms.div_euclid(1000));
    let at = at.trim_end_matches('Z');
    let home = crate::os::home().map(|h| h.display().to_string()).unwrap_or_default();
    let text = clean(text, &home);
    let gap = if text.is_empty() { "" } else { ": " };
    format!("{at}.{:03}Z {kind} {area}{gap}{text}\n", ms.rem_euclid(1000))
}

/// `text` as it may be kept: one line, not too long, without tokens and with `~` for the home
/// folder (its name is often the user's).
fn clean(text: &str, home: &str) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut text = crate::forge::redact(&one_line, None);
    if home.len() > 3 {
        // As it's written in JSON and in addresses too.
        for form in [home.to_string(), home.replace('\\', "\\\\"), home.replace('\\', "/")] {
            text = text.replace(&form, "~");
        }
    }
    match text.char_indices().nth(LINE) {
        Some((at, _)) => format!("{}…", text.get(..at).unwrap_or_default()),
        None => text,
    }
}

/// Adds `text` to the log at `path`; a full one (`most` bytes) becomes the old one first, and the
/// new one says that a run goes on in it: without its end there, it didn't end properly. While it
/// can't be renamed (a program has it open) it grows on, to twice that, and then starts over.
fn write(path: &Path, text: &str, most: u64) {
    let mut more = String::new();
    let size = std::fs::metadata(path).map_or(0, |m| m.len()).saturating_add(text.len() as u64);
    if size > most {
        let goes_on = |from: &str| line(crate::os::now_ms(), STARTED, "app", from);
        if std::fs::rename(path, path.with_file_name(OLD_NAME)).is_ok() {
            more = goes_on(&format!("goes on from {OLD_NAME}"));
        } else if size > most.saturating_mul(2) && File::create(path).is_ok() {
            more = goes_on("goes on, without what was here: the full log couldn't be renamed");
        }
    }
    if let Ok(mut file) = append(path) {
        let _ = file.write_all((more + text).as_bytes());
    }
}

/// Whether the last run in the log at `path` has no end.
fn unfinished(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|log| last_mark(&log) == Some(STARTED))
}

/// The last start or end in a log.
fn last_mark(log: &[u8]) -> Option<&'static str> {
    String::from_utf8_lossy(log).lines().rev().find_map(|line| {
        let kind = line.split(' ').nth(1)?;
        [STARTED, ENDED].into_iter().find(|mark| *mark == kind)
    })
}

/// Panics are logged with their place before they end the process, by the thread that
/// panicked: nothing else runs after it.
fn log_panics(about: String) {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if on(Level::Errors) {
            // What was logged before it comes first. (Not from the log's own thread, which
            // can't answer: that wait runs out.)
            flush();
            let at = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_default();
            let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
            // Rust's message can hold the text it stumbled over: only its first words, which
            // say what kind of panic it is.
            let payload = info.payload();
            let message = payload.downcast_ref::<&str>().copied();
            let message = message.or_else(|| payload.downcast_ref::<String>().map(String::as_str));
            let what = kind_of_panic(message.unwrap_or_default());
            if let Some(path) = path() {
                let text = format!("panicked at {at} (thread {thread}, {about}): {what}");
                // The log's thread is still at it (or is the one that panicked): only added to.
                let writing = WRITING.try_lock();
                let most = if writing.is_ok() { MOST } else { u64::MAX };
                write(&path, &line(crate::os::now_ms(), "ERROR", "app", &text), most);
            }
        }
        before(info);
    }));
}

/// A panic's message up to where it quotes data (`byte index 5 is not a char boundary; it is
/// inside 'ü' (bytes 4..6) of …`, `called … on an Err value: …`).
fn kind_of_panic(message: &str) -> &str {
    let end = message.find([';', '`', '"', '\'']).unwrap_or(message.len());
    let message = message.get(..end).unwrap_or_default();
    message.split_once(": ").map_or(message, |(kind, _)| kind).trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trayward-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn levels_survive_the_settings() {
        for level in Level::ALL {
            assert_eq!(Level::from_number(level.number().into()), level);
        }
        assert_eq!(Level::from_number(99), Level::Errors);
        assert!(Level::Off < Level::Errors && Level::Info < Level::Debug);
    }

    #[test]
    fn a_line_says_when_what_and_where() {
        assert_eq!(line(1_234, "ERROR", "usage", "no\nanswer"), "1970-01-01T00:00:01.234Z ERROR usage: no answer\n");
        assert_eq!(line(0, "END", "app", ""), "1970-01-01T00:00:00.000Z END app\n");
    }

    #[test]
    fn a_line_holds_nothing_private() {
        let home = r"C:\Users\somebody";
        let said = clean(r"C:\Users\somebody\x C:/Users/somebody/y glpat-abc123 C:\\Users\\somebody", home);
        assert_eq!(said, r"~\x ~/y [token] ~");
        // No home known: nothing is replaced.
        assert_eq!(clean("a / b", ""), "a / b");
        assert_eq!(clean("a / b", "/"), "a / b");
        let long = clean(&"ü".repeat(LINE + 10), home);
        assert_eq!(long.chars().count(), LINE + 1);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn a_panic_says_its_kind_and_no_data() {
        assert_eq!(kind_of_panic("index out of bounds: the len is 3"), "index out of bounds");
        assert_eq!(
            kind_of_panic("byte index 5 is not a char boundary; it is inside 'ü'"),
            "byte index 5 is not a char boundary"
        );
        assert_eq!(kind_of_panic("called `Result::unwrap()` on an `Err` value: secret"), "called");
        assert_eq!(kind_of_panic("attempt to divide by zero"), "attempt to divide by zero");
    }

    #[test]
    fn a_full_log_becomes_the_old_one() {
        let dir = folder("full");
        let path = dir.join(NAME);
        write(&path, "one\n", 10);
        write(&path, "two\n", 10);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\n");
        write(&path, "three\n", 10);
        let log = std::fs::read_to_string(&path).unwrap();
        assert!(log.ends_with(" START app: goes on from trayward.old.log\nthree\n"), "{log}");
        assert_eq!(std::fs::read_to_string(dir.join(OLD_NAME)).unwrap(), "one\ntwo\n");
        // It can't be renamed (a folder is in the way): it grows to twice the size, not on and on.
        std::fs::remove_file(dir.join(OLD_NAME)).unwrap();
        std::fs::create_dir_all(dir.join(OLD_NAME).join("in the way")).unwrap();
        std::fs::write(&path, "one\ntwo\n").unwrap();
        write(&path, "three\n", 10);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\nthree\n");
        write(&path, "four, long\n", 10);
        let log = std::fs::read_to_string(&path).unwrap();
        assert!(!log.contains("three") && log.contains(" START app: goes on, "), "{log}");
        assert!(log.ends_with("\nfour, long\n"), "{log}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_run_without_its_end_is_found() {
        let dir = folder("runs");
        let path = dir.join(NAME);
        assert!(!unfinished(&path), "no log yet");
        write(&path, &line(0, STARTED, "app", "1.0"), MOST);
        write(&path, &line(1, "ERROR", "usage", "START of something"), MOST);
        assert!(unfinished(&path));
        write(&path, &line(2, ENDED, "app", ""), MOST);
        assert!(!unfinished(&path));
        // A run that began before the log was full.
        write(&path, &line(3, STARTED, "app", "1.0"), MOST);
        write(&path, &line(4, "INFO", "app", "more"), 1);
        write(&path, &line(5, "INFO", "app", "even more"), 1);
        assert!(unfinished(&path), "its start is in neither file");
        write(&path, &line(6, ENDED, "app", ""), MOST);
        assert!(!unfinished(&path));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_first_folder_that_can_be_written_to_is_used() {
        let dir = folder("place");
        // No folder can be made where a file is.
        std::fs::write(dir.join("file"), "").unwrap();
        assert!(!writable(&dir.join("file").join(NAME), Level::Errors));
        assert!(!writable(&dir.join("file").join(NAME), Level::Off));
        std::fs::remove_file(dir.join("file")).unwrap();
        // Off leaves nothing behind.
        assert!(writable(&dir.join(NAME), Level::Off));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        assert!(writable(&dir.join(NAME), Level::Errors));
        // One that isn't there yet is made.
        assert!(writable(&dir.join("new").join(NAME), Level::Errors));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The whole of it, in one test: the log is one for the process.
    #[test]
    fn logs_what_the_level_asks_for() {
        let dir = folder("whole");
        let read = || std::fs::read_to_string(dir.join(NAME)).unwrap_or_default();
        error("app", "before it started: nowhere to go");
        std::fs::write(dir.join("file"), "").unwrap();
        start(&[dir.join("file"), dir.clone()], Level::Errors, "1.2.3");
        assert_eq!(path(), Some(dir.join(NAME)));
        error("usage", "no answer");
        info("usage", "asked");
        debug("usage", || unreachable!("made only when it's logged"));
        let refused = || Err::<(), _>("refused".to_string());
        for result in [refused(), refused(), Ok(()), Ok(()), refused()] {
            outcome("mqtt", &result);
        }
        flush();
        let log = read();
        assert!(log.contains(" START app: 1.2.3\n") && log.contains(" ERROR usage: no answer\n"), "{log}");
        assert_eq!(log.matches("ERROR mqtt: refused").count(), 2, "{log}");
        assert!(!log.contains("INFO") && !log.contains("nowhere"), "{log}");

        set_level(Level::Debug);
        state("mqtt", None);
        state("usage", Some("still fails"));
        // Switched off and on again: it doesn't work again meanwhile, and its failure is said anew.
        for _ in 0..2 {
            state("web", Some("no port"));
            forget("web");
            state("web", None);
        }
        debug("usage", || "asked".into());
        set_level(Level::Off);
        error("usage", "while off");
        flush();
        let log = read();
        assert!(log.contains("INFO mqtt: works again") && log.contains("DEBUG usage: asked"), "{log}");
        assert!(log.matches("ERROR web: no port").count() == 2 && !log.contains("INFO web"), "{log}");
        assert!(log.ends_with("END app: logging switched off\n"), "{log}");

        // On again: a run of its own, which says once more what still fails; a panic is logged with its place, and the run has no end.
        set_level(Level::Errors);
        state("usage", Some("still fails"));
        let _ = std::thread::Builder::new().name("reader".into()).spawn(|| panic!("odd: private")).unwrap().join();
        let log = read();
        assert!(log.contains("ERROR app: panicked at ") && log.contains("(thread reader, 1.2.3): odd\n"), "{log}");
        assert_eq!(log.matches("ERROR usage: still fails").count(), 2, "{log}");
        assert!(!log.contains("private") && !log.contains("didn't end"), "{log}");
        assert!(unfinished(&dir.join(NAME)));
        end();
        assert!(!unfinished(&dir.join(NAME)));
        *running() = None;
        let _ = std::fs::remove_dir_all(dir);
    }
}
