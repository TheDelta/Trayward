//! Your own extensions: information from programs of your own, shown in the
//! tooltip and the flyout (on Linux, the tray's menu). A program writes a JSON file into
//! `%LOCALAPPDATA%\Trayward\extensions\` (`~/.local/share/trayward/extensions/` on Linux);
//! Trayward only reads it, and writes beside it what the user picks of the options it offers
//! ([`options`]). Nothing in the file is run, opened or sent anywhere: a file can only
//! say what's shown (text, a bar, a time, numbers, how something stands), and only within limits. The format is in
//! `docs/extensions.md`; it's a contract (version 1).
//!
//! The folder is read when the system tells of a change in it, and once a minute
//! besides (a change can go untold); files that didn't change aren't read again.

pub mod options;

use crate::os::DirWatch;
use serde_json::Value as Json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

/// The file format's version this Trayward reads.
pub const VERSION: u64 = 1;
/// Most extension files read (in the order of their names).
pub const MAX_FILES: usize = 5;
/// A larger file isn't read.
pub const MAX_BYTES: u64 = 64 * 1024;
/// Most rows in the tooltip, per extension.
pub const MAX_ROWS: usize = 8;
/// Most rows in the flyout, per extension: it has more room, and headings of its own.
pub const MAX_FLYOUT_ROWS: usize = 20;
/// Most rows in a row's details.
pub const MAX_DETAILS: usize = 16;
/// Most numbers side by side in one row.
pub const MAX_COUNTS: usize = 4;
/// Longest text (a label, a value, the description), in characters; longer is cut.
pub const MAX_TEXT: usize = 100;
/// Longest id and label.
pub const MAX_NAME: usize = 40;

/// How often the folder is looked at when no change was told: a change can go
/// untold (and other systems tell none yet).
const EVERY: Duration = Duration::from_secs(60);
const EVERY_UNWATCHED: Duration = Duration::from_secs(5);
/// After a change, a moment for the writer to finish.
const SETTLE: Duration = Duration::from_millis(200);
/// But no longer than this: a file written all the time is read all the same.
const SETTLE_MAX: Duration = Duration::from_secs(2);

/// What a row's value means for its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// Nothing to say: the usual colour.
    #[default]
    Plain,
    /// Good (green).
    Ok,
    /// Needs a look (yellow).
    Warn,
    /// Failed (red).
    Bad,
    /// Under way (blue).
    Busy,
    /// Switched off, paused or not there (grey).
    Off,
}

impl State {
    /// The state a file names; one this version doesn't know is plain, so a file written for a
    /// later version still shows.
    fn named(name: Option<&str>) -> State {
        match name {
            Some("ok") => State::Ok,
            Some("warn") => State::Warn,
            Some("bad") => State::Bad,
            Some("busy") => State::Busy,
            Some("off") => State::Off,
            _ => State::Plain,
        }
    }
}

/// One of the numbers in a row: `3 pending`.
#[derive(Clone, Debug, PartialEq)]
pub struct Count {
    pub label: String,
    pub value: u64,
    pub state: State,
}

impl Count {
    pub fn text(&self) -> String {
        format!("{} {}", self.value, self.label).trim_end().to_string()
    }

    /// The state its colour goes by: none of something is grey, so "0 failed" isn't red.
    pub fn shown_state(&self) -> State {
        if self.value == 0 { State::Off } else { self.state }
    }
}

/// What a row shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// A bar filled to `fraction` (0 to 1), with `text` beside it (the
    /// percentage unless the file says something else).
    Progress {
        fraction: f64,
        text: String,
    },
    /// A moment (unix seconds): shown as how long until it, or since it.
    Time(i64),
    /// How long something has been going on: since a moment (unix seconds).
    Elapsed(i64),
    Text(String),
    /// Numbers side by side, each with its own colour.
    Counts(Vec<Count>),
    /// How something stands: a dot and a word in the state's colour, then (in grey) a detail and
    /// how long it's been so (since a moment, unix seconds).
    Status {
        word: String,
        detail: String,
        since: Option<i64>,
    },
    /// A small heading for the rows after it, with a text beside it (may be empty).
    Group(String),
}

/// One row: a label and its value.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub label: String,
    pub value: Value,
    pub state: State,
    /// More about it, shown while the flyout's row is pointed at. These have none of their own.
    pub details: Vec<Row>,
}

impl Row {
    /// The value as text at `now` (unix seconds): a time as `in 2h 05m` or `5m ago`.
    pub fn text(&self, now: i64) -> String {
        match &self.value {
            Value::Progress { text, .. } | Value::Text(text) | Value::Group(text) => text.clone(),
            Value::Counts(counts) => counts.iter().map(Count::text).collect::<Vec<_>>().join(" · "),
            Value::Status { word, .. } => {
                let more = self.more(now);
                if more.is_empty() { word.clone() } else { format!("{word} · {more}") }
            }
            Value::Elapsed(at) => crate::timefmt::elapsed(now - at),
            Value::Time(at) if *at >= now => {
                crate::i18n::fill(crate::i18n::t("in {0}"), &[&crate::timefmt::countdown(at - now)])
            }
            Value::Time(at) => crate::i18n::fill(crate::i18n::t("{0} ago"), &[&crate::timefmt::ago(now - at)]),
        }
    }

    /// [`Row::text`] for what's sent anew each time it changes (the Linux tray's menu and flyout): how
    /// long something has been going on in minutes, not every second.
    pub fn text_by_minute(&self, now: i64) -> String {
        match self.value {
            Value::Elapsed(at) => crate::timefmt::duration(now - at),
            _ => self.text(now),
        }
    }

    /// What a status says after its word: `2 jobs · 3d` (empty for every other row).
    pub fn more(&self, now: i64) -> String {
        let Value::Status { detail, since, .. } = &self.value else { return String::new() };
        let since = since.map(|at| crate::timefmt::ago(now - at));
        let parts = [Some(detail.clone()).filter(|d| !d.is_empty()), since];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }
}

/// Where an extension's rows show in the flyout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Position {
    /// After Trayward's own lists.
    #[default]
    Last,
    /// Right after the merge and pull requests.
    AfterChanges,
}

/// An extension, as its file describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Extension {
    pub id: String,
    pub label: String,
    pub description: String,
    /// A logo before its heading: one of Trayward's own, never a picture from the file.
    pub icon: Option<crate::forge::Forge>,
    pub position: Position,
    pub tooltip: Vec<Row>,
    pub flyout: Vec<Row>,
    /// What the user can pick for it in the settings, as it stands.
    pub options: Vec<options::Setting>,
    /// Whether its program was told that it's switched on ([`Snapshot::tell`]).
    pub told: Option<bool>,
    /// It offers no options any more, and its program's file still has some.
    pub leftover: bool,
    /// After this many seconds without a change to the file, it's shown as out of date.
    pub stale_after: Option<i64>,
    /// When the file last changed (unix seconds).
    pub changed: i64,
}

impl Extension {
    /// How long ago its file changed, when that's longer than it said is fine.
    pub fn stale(&self, now: i64) -> Option<i64> {
        let age = now - self.changed;
        self.stale_after.filter(|limit| age > *limit).map(|_| age)
    }

    /// Its id as a number, for what names it by a value that's copied (the settings' form).
    pub fn key(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        self.id.hash(&mut hash);
        hash.finish()
    }

    /// `Not updated for 2h`, when its file is out of date ([`Extension::stale`]).
    pub fn stale_note(&self, now: i64) -> Option<String> {
        self.stale(now).map(|age| crate::i18n::f("Not updated for {0}", &[&crate::timefmt::ago(age)]))
    }
}

/// A file in the folder: its extension, or why it can't be shown.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    /// The file's name, e.g. `backup.json`.
    pub name: String,
    pub read: Result<Extension, String>,
}

/// The folder now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// The folder looked at.
    pub dir: Option<PathBuf>,
    pub files: Vec<File>,
    /// Files past [`MAX_FILES`], not read.
    pub more: usize,
}

impl Snapshot {
    /// The extensions that could be read.
    pub fn extensions(&self) -> impl Iterator<Item = &Extension> {
        self.files.iter().filter_map(|f| f.read.as_ref().ok())
    }

    /// The extensions shown: while they're switched on (`on`), each one switched on by its id
    /// (`ids`; a new one is off).
    pub fn shown<'a>(&'a self, on: bool, ids: &'a [String]) -> impl Iterator<Item = &'a Extension> + 'a {
        self.extensions().filter(move |e| on && ids.contains(&e.id))
    }

    /// The folder's line in the settings: where it is, or that files were left out.
    pub fn folder_status(&self) -> crate::status::Status {
        use crate::status::{Status, Tone};
        if self.more > 0 {
            return Status::new(
                Tone::Warn,
                crate::i18n::f("Only the first {0} files (by name) are read", &[&MAX_FILES]),
            );
        }
        Status::new(Tone::Plain, self.dir.as_deref().map(crate::demo::shown_path).unwrap_or_default())
    }
}

impl File {
    /// What its card says: the extension's id, the file and its description; or why it can't be
    /// shown.
    pub fn detail(&self) -> String {
        match &self.read {
            Ok(e) if e.description.is_empty() => format!("{} · {}", e.id, self.name),
            Ok(e) => format!("{} · {} · {}", e.id, self.name, e.description),
            Err(why) => why.clone(),
        }
    }
}

/// The extensions' folder: `extensions` in Trayward's folder (`%LOCALAPPDATA%\Trayward` on
/// Windows, `~/.local/share/trayward` on Linux, see `os::data_dir`; the demo's own in the demo).
pub fn dir() -> Option<PathBuf> {
    if crate::demo::active() {
        return crate::demo::extensions_dir();
    }
    Some(crate::os::data_dir()?.join("extensions"))
}

/// Text from a file, made safe to show: no control characters or
/// direction marks (they could make it read as something else), at most
/// `max` characters.
fn clean(s: &str, max: usize) -> String {
    let invisible =
        |c: char| matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}');
    let s: String =
        s.chars().filter(|c| !invisible(*c)).map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= max {
        return s;
    }
    let cut: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// An id: lower-case letters, digits and hyphens.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_NAME
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A time with its time zone, as unix seconds: without one, the time would be guessed.
fn time(v: &Json) -> Option<i64> {
    let s = v.as_str()?;
    let zoned = s.ends_with(['Z', 'z'])
        || s.get(s.len().saturating_sub(6)..)
            .is_some_and(|z| z.starts_with(['+', '-']) && z.as_bytes().get(3) == Some(&b':'));
    crate::timefmt::parse_rfc3339(s).filter(|_| zoned)
}

/// The numbers of a `counts` row, or what's wrong with them.
fn counts(v: &Json) -> Result<Vec<Count>, String> {
    let list = v.as_array().filter(|l| !l.is_empty() && l.len() <= MAX_COUNTS);
    let list = list.ok_or_else(|| format!("\"value\" must be a list of 1 to {MAX_COUNTS} numbers with labels"))?;
    list.iter()
        .map(|c| {
            Ok(Count {
                label: clean(c["label"].as_str().unwrap_or_default(), MAX_NAME),
                value: c["value"].as_u64().ok_or("each \"value\" in it must be a whole number, 0 or more")?,
                state: State::named(c["state"].as_str()),
            })
        })
        .collect()
}

/// The rows of `key` (`tooltip` or `flyout`; `details` of one of those rows), at most `max`; rows of
/// a type this version doesn't know are left out, so newer files still show what they can.
fn rows(v: &Json, key: &str, max: usize) -> Result<Vec<Row>, String> {
    let Some(list) = v.get(key).filter(|l| !l.is_null()) else { return Ok(Vec::new()) };
    let list = list.as_array().ok_or_else(|| format!("\"{key}\" isn't a list"))?;
    if list.len() > max {
        return Err(format!("\"{key}\" has {} rows; at most {max}", list.len()));
    }
    let mut out = Vec::new();
    for (i, row) in list.iter().enumerate() {
        let at = || format!("\"{key}\" row {}", i + 1);
        if !row.is_object() {
            return Err(format!("{} isn't an object", at()));
        }
        let label = clean(row["label"].as_str().unwrap_or_default(), MAX_NAME);
        let state = State::named(row["state"].as_str());
        let moment = |key: &str| {
            let wrong = || format!("{}: \"{key}\" must be a time like 2026-11-18T23:00:00+01:00", at());
            time(&row[key]).ok_or_else(wrong)
        };
        let words = |key: &str| clean(row[key].as_str().unwrap_or_default(), MAX_TEXT);
        let value = match row["type"].as_str() {
            Some("progress") => {
                let value = row["value"].as_f64().ok_or_else(|| format!("{}: \"value\" must be a number", at()))?;
                let max = match &row["max"] {
                    Json::Null => 100.0,
                    m => m.as_f64().filter(|m| *m > 0.0).ok_or_else(|| format!("{}: \"max\" must be above 0", at()))?,
                };
                let fraction = (value / max).clamp(0.0, 1.0);
                let text = match row["text"].as_str() {
                    Some(t) => clean(t, MAX_TEXT),
                    None => format!("{:.0} %", fraction * 100.0),
                };
                Value::Progress { fraction, text }
            }
            Some("time") => Value::Time(moment("value")?),
            Some("elapsed") => Value::Elapsed(moment("value")?),
            Some("text") => Value::Text(clean(
                row["value"].as_str().ok_or_else(|| format!("{}: \"value\" must be text", at()))?,
                MAX_TEXT,
            )),
            Some("counts") => Value::Counts(counts(&row["value"]).map_err(|why| format!("{}: {why}", at()))?),
            Some("status") => {
                let since = if row["since"].is_null() { None } else { Some(moment("since")?) };
                let word = words("value");
                if word.is_empty() {
                    return Err(format!("{}: \"value\" must be text", at()));
                }
                Value::Status { word, detail: words("detail"), since }
            }
            Some("group") => Value::Group(words("value")),
            // A type of a later version.
            Some(_) => continue,
            None => {
                return Err(format!("{}: no \"type\" (text, progress, time, elapsed, status, counts or group)", at()));
            }
        };
        // One level only: a detail's own details are left out.
        let details = if key == "details" {
            Vec::new()
        } else {
            rows(row, "details", MAX_DETAILS).map_err(|why| format!("{}: {why}", at()))?
        };
        out.push(Row { label, value, state, details });
    }
    Ok(out)
}

/// Reads an extension's file; `changed` is when it last changed (unix seconds).
pub fn parse(text: &str, changed: i64) -> Result<Extension, String> {
    // Windows PowerShell 5 starts its UTF-8 files with a byte order mark.
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let v: Json = serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
    if !v.is_object() {
        return Err("not a JSON object".into());
    }
    match v["version"].as_u64() {
        Some(VERSION) => {}
        Some(n) => return Err(format!("version {n}; this Trayward reads version {VERSION}")),
        None => return Err(format!("no \"version\" ({VERSION})")),
    }
    let id = v["id"].as_str().unwrap_or_default();
    if !valid_id(id) {
        return Err(format!("\"id\" must be 1 to {MAX_NAME} lower-case letters, digits or hyphens"));
    }
    let label = clean(v["label"].as_str().unwrap_or_default(), MAX_NAME);
    if label.is_empty() {
        return Err("no \"label\"".into());
    }
    let stale_after = match &v["stale_after"] {
        Json::Null => None,
        s => Some(
            s.as_i64().filter(|s| *s > 0).ok_or_else(|| "\"stale_after\" must be a number of seconds".to_string())?,
        ),
    };
    Ok(Extension {
        id: id.to_string(),
        label,
        description: clean(v["description"].as_str().unwrap_or_default(), MAX_TEXT),
        // A logo or a place of a later version: as if the file named none.
        icon: match v["icon"].as_str() {
            Some("gitlab") => Some(crate::forge::Forge::GitLab),
            Some("github") => Some(crate::forge::Forge::GitHub),
            _ => None,
        },
        position: match v["position"].as_str() {
            Some("after-changes") => Position::AfterChanges,
            _ => Position::Last,
        },
        tooltip: rows(&v, "tooltip", MAX_ROWS)?,
        flyout: rows(&v, "flyout", MAX_FLYOUT_ROWS)?,
        options: options::parse(&v["options"])?,
        told: None,
        leftover: false,
        stale_after,
        changed,
    })
}

/// A file as last read, with what it was then (so it's read again only when it changed).
struct Known {
    modified: SystemTime,
    len: u64,
    read: Result<Extension, String>,
}

/// Reads the folder; `known` keeps the files read before.
fn read(dir: &Path, known: &mut HashMap<PathBuf, Known>) -> Snapshot {
    let mut paths: Vec<(PathBuf, std::fs::Metadata)> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")))
                // Files only: not a link elsewhere.
                .filter_map(|p| std::fs::symlink_metadata(&p).ok().filter(std::fs::Metadata::is_file).map(|m| (p, m)))
                .collect()
        })
        .unwrap_or_default();
    paths.sort_by(|a, b| a.0.cmp(&b.0));
    let more = paths.len().saturating_sub(MAX_FILES);
    paths.truncate(MAX_FILES);
    known.retain(|p, _| paths.iter().any(|(q, _)| q == p));
    let mut ids: HashMap<String, String> = HashMap::new();
    let mut files = Vec::new();
    for (path, meta) in paths {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let fresh = known.get(&path).is_some_and(|k| k.modified == modified && k.len == meta.len());
        if !fresh {
            let changed = modified.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
            let read = if meta.len() > MAX_BYTES {
                Err(format!("larger than {} KB", MAX_BYTES / 1024))
            } else {
                read_limited(&path).and_then(|text| parse(&text, changed))
            };
            known.insert(path.clone(), Known { modified, len: meta.len(), read });
        }
        let mut read = known.get(&path).map_or_else(|| Err(String::new()), |k| k.read.clone());
        // Two files with one id: the first one's.
        if let Ok(e) = &read {
            if let Some(first) = ids.get(&e.id) {
                read = Err(format!("the id \"{}\" is already {first}'s", e.id));
            } else {
                ids.insert(e.id.clone(), name.clone());
            }
        }
        // What was picked for it, in a file of its own beside it.
        if let Ok(e) = &mut read {
            // One that can't be read now says nothing (and is written into, not over: `options`).
            let stored = options::load(&options::path(dir, &e.id), &mut e.options).unwrap_or_default();
            // One with a pick that isn't offered any more is written again, as if nothing was told.
            e.told = stored.on.filter(|_| stored.current);
            e.leftover = e.options.is_empty() && stored.some;
        }
        files.push(File { name, read });
    }
    Snapshot { dir: Some(dir.to_path_buf()), files, more }
}

/// A file's text, at most [`MAX_BYTES`] of it (it may have grown since it was measured).
fn read_limited(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| format!("can't be read: {e}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| format!("can't be read: {e}"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("larger than {} KB", MAX_BYTES / 1024));
    }
    String::from_utf8(bytes).map_err(|_| "not UTF-8 text".into())
}

/// Reads the folder while `on`: when the system tells of a change, and every
/// minute; `poke` asks for a look now (it answers even if nothing changed).
/// Switched off, nothing is read and the folder isn't watched.
pub fn spawn(send: impl Fn(Snapshot) + Send + 'static, on: Arc<AtomicBool>, poke: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        crate::os::background_thread();
        let mut reader = Reader::default();
        let mut said_anew: Option<std::time::Instant> = None;
        loop {
            // A pick that couldn't be saved shows as it was, and is tried again if it's still to be
            // told: after a minute, not at once (that could fail again and again).
            let anew = said_anew.is_none_or(|at| at.elapsed() >= EVERY) && options::take_failed();
            if anew {
                said_anew = Some(std::time::Instant::now());
            }
            let asked = poke.swap(false, Ordering::Relaxed) || anew;
            let snap = reader.snapshot(dir().filter(|_| on.load(Ordering::Relaxed)), asked);
            if asked || reader.last.as_ref() != Some(&snap) {
                reader.last = Some(snap.clone());
                send(snap);
            }
            reader.wait();
        }
    });
}

/// What the reading thread keeps between looks.
struct Reader {
    known: HashMap<PathBuf, Known>,
    watch: Option<DirWatch>,
    last: Option<Snapshot>,
    /// Since the last read.
    since: Duration,
    /// The folder changed while waiting.
    changed: bool,
}

impl Default for Reader {
    fn default() -> Self {
        Reader { known: HashMap::new(), watch: None, last: None, since: Duration::MAX, changed: false }
    }
}

impl Reader {
    /// The folder `dir` now (none: switched off), read again when it changed, when
    /// `asked`, or once its time is up.
    fn snapshot(&mut self, dir: Option<PathBuf>, asked: bool) -> Snapshot {
        let Some(dir) = dir else {
            self.watch = None;
            self.known.clear();
            self.since = Duration::MAX;
            return Snapshot::default();
        };
        if self.watch.is_none() {
            let _ = crate::os::create_private_dir(&dir);
            self.watch = DirWatch::new(&dir);
        }
        let every = if self.watch.is_some() { EVERY } else { EVERY_UNWATCHED };
        if self.changed {
            // More changes while the writer finishes: one read after them.
            std::thread::sleep(SETTLE);
            let start = std::time::Instant::now();
            while start.elapsed() < SETTLE_MAX && self.told(SETTLE) {}
        }
        if asked || self.changed || self.since >= every || self.last.is_none() {
            self.since = Duration::ZERO;
            read(&dir, &mut self.known)
        } else {
            self.last.clone().unwrap_or_default()
        }
    }

    /// Until a change, the next look, or until asked.
    fn wait(&mut self) {
        let step = Duration::from_millis(250);
        self.changed = match &self.watch {
            Some(_) => self.told(step),
            None => {
                std::thread::sleep(step);
                false
            }
        };
        self.since = self.since.saturating_add(step);
    }

    /// Whether a change is told within `timeout`. A watch that broke is given up (and
    /// made anew with the next look), and counts as a change: the folder is read.
    fn told(&mut self, timeout: Duration) -> bool {
        match self.watch.as_ref().map(|w| w.wait(timeout)) {
            Some(Some(changed)) => changed,
            Some(None) => {
                self.watch = None;
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"{
        "version": 1,
        "id": "nas-backup",
        "label": "Backup",
        "description": "Nightly backup of the NAS",
        "tooltip": [
            { "label": "Backup", "type": "progress", "value": 42 },
            { "label": "Next run", "type": "time", "value": "2026-11-18T23:00:00+01:00" },
            { "label": "Status", "type": "text", "value": "Copying photos" }
        ],
        "flyout": [
            { "label": "Shares", "type": "progress", "value": 3, "max": 5, "text": "3 of 5", "state": "ok" },
            { "label": "Last error", "type": "text", "value": "Share offline", "state": "bad", "link": "https://x" }
        ],
        "stale_after": 600
    }"#;

    #[test]
    fn reads_the_format() {
        let e = parse(FULL, 100).unwrap();
        assert_eq!((e.id.as_str(), e.label.as_str()), ("nas-backup", "Backup"));
        assert_eq!(e.description, "Nightly backup of the NAS");
        assert_eq!(e.tooltip.len(), 3);
        assert_eq!(e.tooltip[0].value, Value::Progress { fraction: 0.42, text: "42 %".into() });
        assert_eq!(e.tooltip[1].value, Value::Time(crate::timefmt::parse_rfc3339("2026-11-18T22:00:00Z").unwrap()));
        assert_eq!(e.tooltip[2].value, Value::Text("Copying photos".into()));
        assert_eq!(e.flyout[0].value, Value::Progress { fraction: 0.6, text: "3 of 5".into() });
        assert_eq!((e.flyout[0].state, e.flyout[1].state), (State::Ok, State::Bad));
        assert_eq!((e.stale_after, e.changed), (Some(600), 100));
    }

    /// What a runner works on, for one: rows as anywhere, one level deep, and a clock that runs.
    #[test]
    fn a_row_has_details_one_level_deep() {
        let file = |details: &str| {
            let row = format!(r#"{{"label":"build-1","type":"status","value":"active","details":{details}}}"#);
            parse(&format!(r#"{{"version":1,"id":"a","label":"A","flyout":[{row}]}}"#), 0)
        };
        let e = file(
            r#"[{"label":"unit-tests","type":"group","value":"group/web"},
                {"label":"Running for","type":"elapsed","value":"1970-01-01T00:01:40Z","details":[{"type":"text","value":"x"}]},
                {"label":"Later","type":"dial","value":1}]"#,
        )
        .unwrap();
        let details = &e.flyout[0].details;
        assert_eq!(details.len(), 2, "a type of a later version is left out");
        assert_eq!((details[1].text(113), details[1].text(100 + 3725)), ("13s".into(), "1h 02m".into()));
        assert_eq!((details[1].text_by_minute(113), details[0].text_by_minute(0)), ("0m".into(), "group/web".into()));
        assert!(details[1].details.is_empty());
        assert!(file("null").unwrap().flyout[0].details.is_empty());
        let wrong = |details: &str| file(details).unwrap_err();
        assert!(wrong("5").starts_with("\"flyout\" row 1: \"details\" isn't a list"));
        assert!(wrong(r#"[{"type":"elapsed","value":5}]"#).contains("\"details\" row 1: \"value\" must be a time"));
        let many = vec![r#"{"type":"text","value":"x"}"#; MAX_DETAILS + 1].join(",");
        assert!(wrong(&format!("[{many}]")).contains("at most 16"));
    }

    #[test]
    fn shows_those_switched_on_and_says_what_each_file_is() {
        crate::i18n::set(crate::i18n::Choice::English);
        let plain = parse("{\"version\":1,\"id\":\"a\",\"label\":\"A\"}", 0).unwrap();
        let snap = Snapshot {
            dir: Some(PathBuf::from("/x/extensions")),
            files: vec![
                File { name: "backup.json".into(), read: parse(FULL, 0) },
                File { name: "a.json".into(), read: Ok(plain) },
                File { name: "bad.json".into(), read: Err("not JSON".into()) },
            ],
            more: 0,
        };
        let ids = |snap: &Snapshot, on, list: &[String]| snap.shown(on, list).map(|e| e.id.clone()).collect::<Vec<_>>();
        let chosen = ["a".to_string(), "gone".to_string()];
        assert_eq!(ids(&snap, true, &chosen), ["a"]);
        // Switched off as a whole: none, whichever are chosen.
        assert!(ids(&snap, false, &chosen).is_empty());
        let details: Vec<String> = snap.files.iter().map(File::detail).collect();
        assert_eq!(details, ["nas-backup · backup.json · Nightly backup of the NAS", "a · a.json", "not JSON"]);
        let line = snap.folder_status();
        assert_eq!((line.tone, line.text.as_str()), (crate::status::Tone::Plain, "/x/extensions"));
        let line = Snapshot { more: 2, ..snap }.folder_status();
        assert_eq!(
            (line.tone, line.text.as_str()),
            (crate::status::Tone::Warn, "Only the first 5 files (by name) are read")
        );
    }

    #[test]
    fn a_byte_order_mark_and_missing_parts_are_fine() {
        let e = parse("\u{FEFF}{\"version\":1,\"id\":\"a\",\"label\":\"A\"}", 0).unwrap();
        assert!(e.tooltip.is_empty() && e.flyout.is_empty() && e.description.is_empty() && e.stale_after.is_none());
    }

    #[test]
    fn says_what_is_wrong() {
        let bad = |s: &str| parse(s, 0).unwrap_err();
        assert!(bad("not json").starts_with("not valid JSON"));
        assert!(bad("[]").contains("object"));
        assert!(bad(r#"{"id":"a","label":"A"}"#).contains("version"));
        assert!(bad(r#"{"version":2,"id":"a","label":"A"}"#).contains("version 2"));
        assert!(bad(r#"{"version":1,"id":"Not ok","label":"A"}"#).contains("\"id\""));
        assert!(bad(r#"{"version":1,"id":"a"}"#).contains("label"));
        assert!(bad(r#"{"version":1,"id":"a","label":"A","tooltip":{}}"#).contains("isn't a list"));
        let row = |r: &str| bad(&format!(r#"{{"version":1,"id":"a","label":"A","tooltip":[{r}]}}"#));
        assert!(row(r#"{"label":"x","type":"progress","value":"1"}"#).contains("number"));
        assert!(row(r#"{"label":"x","type":"progress","value":1,"max":0}"#).contains("max"));
        assert!(row(r#"{"label":"x","type":"time","value":"2026-11-18T23:00:00"}"#).contains("time like"));
        assert!(row(r#"{"label":"x","type":"text","value":5}"#).contains("text"));
        assert!(row(r#"{"type":"counts","value":[]}"#).contains("1 to 4 numbers"));
        assert!(row(r#"{"type":"counts","value":3}"#).contains("1 to 4 numbers"));
        assert!(
            row(r#"{"type":"counts","value":[{"value":1},{"value":1},{"value":1},{"value":1},{"value":1}]}"#)
                .contains("1 to 4")
        );
        assert!(row(r#"{"type":"counts","value":[{"label":"failed","value":-1}]}"#).contains("whole number"));
        assert!(row(r#"{"type":"counts","value":["3 failed"]}"#).contains("whole number"));
        assert!(row(r#"{"type":"status","label":"build-1"}"#).contains("must be text"));
        assert!(row(r#"{"type":"status","value":"idle","since":"yesterday"}"#).contains("since"));
        assert!(row(r#"{"label":"x"}"#).contains("type"));
        let many = [r#"{"type":"text","value":"y"}"#; MAX_ROWS + 1].join(",");
        assert!(row(&many).contains("at most 8"));
    }

    #[test]
    fn the_flyout_takes_more_rows_than_the_tooltip() {
        let file = |n: usize| {
            let rows = vec![r#"{"type":"text","value":"y"}"#; n].join(",");
            parse(&format!(r#"{{"version":1,"id":"a","label":"A","flyout":[{rows}]}}"#), 0)
        };
        assert_eq!(file(MAX_FLYOUT_ROWS).unwrap().flyout.len(), 20);
        assert!(file(MAX_FLYOUT_ROWS + 1).unwrap_err().contains("at most 20"));
    }

    /// What a CI server's extension says: numbers, headings and how each runner stands.
    #[test]
    fn reads_counts_statuses_and_groups() {
        crate::i18n::set(crate::i18n::Choice::English);
        let now = crate::timefmt::parse_rfc3339("2026-12-23T12:00:00Z").unwrap();
        let e = parse(
            r#"{"version":1,"id":"ci","label":"GitLab · gitlab.example.com","icon":"gitlab","position":"after-changes",
                "flyout":[
                {"type":"counts","label":"Pipelines","value":[
                    {"label":"pending","value":3,"state":"warn"},{"label":"failed","value":0,"state":"bad"}]},
                {"type":"group","label":"Runners","value":"4 active"},
                {"type":"status","label":"build-1","value":"active","detail":"2 jobs","state":"busy"},
                {"type":"status","label":"build-2","value":"offline","since":"2026-12-20T12:00:00Z","state":"off"},
                {"type":"status","label":"build-3","value":"idle","detail":"arm64","since":"2026-12-23T11:00:00Z"},
                {"type":"group","label":"Projects"}]}"#,
            now,
        )
        .unwrap();
        assert_eq!((e.icon, e.position), (Some(crate::forge::Forge::GitLab), Position::AfterChanges));
        let texts: Vec<String> = e.flyout.iter().map(|r| r.text(now)).collect();
        assert_eq!(
            texts,
            ["3 pending · 0 failed", "4 active", "active · 2 jobs", "offline · 3d", "idle · arm64 · 1h", ""]
        );
        let states: Vec<State> = e.flyout.iter().map(|r| r.state).collect();
        assert_eq!(states[2..5], [State::Busy, State::Off, State::Plain]);
        assert_eq!((e.flyout[1].more(now).as_str(), e.flyout[4].more(now).as_str()), ("", "arm64 · 1h"));
        // None of something is grey, whatever its state says.
        let Value::Counts(counts) = &e.flyout[0].value else { panic!("{:?}", e.flyout[0]) };
        assert_eq!((counts[0].shown_state(), counts[1].shown_state()), (State::Warn, State::Off));
        assert_eq!(Count { label: String::new(), value: 7, state: State::Plain }.text(), "7");
    }

    /// A state, a logo or a place of a later version: as if the file named none.
    #[test]
    fn what_a_later_version_names_is_plain() {
        let e = parse(
            r#"{"version":1,"id":"a","label":"A","icon":"https://x/y.png","position":"top","tooltip":[
                {"type":"text","value":"y","state":"sparkling"},
                {"type":"counts","value":[{"label":"new","value":1,"state":"sparkling"}]}]}"#,
            0,
        )
        .unwrap();
        assert_eq!((e.icon, e.position, e.tooltip[0].state), (None, Position::Last, State::Plain));
        assert_eq!(e.tooltip[1].text(0), "1 new");
    }

    #[test]
    fn newer_row_types_are_left_out() {
        let e = parse(
            r#"{"version":1,"id":"a","label":"A","tooltip":[{"type":"chart","value":[1],"state":"busy"},{"type":"text","value":"y"}]}"#,
            0,
        )
        .unwrap();
        assert_eq!(e.tooltip.len(), 1);
    }

    #[test]
    fn text_is_cleaned_and_cut() {
        assert_eq!(clean("a\nb\t c\u{202E}d\u{200B}", 50), "a b cd");
        let long = "x".repeat(MAX_TEXT + 10);
        let cut = clean(&long, MAX_TEXT);
        assert_eq!(cut.chars().count(), MAX_TEXT);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn progress_stays_within_its_bar() {
        let e = parse(
            r#"{"version":1,"id":"a","label":"A","tooltip":[{"type":"progress","value":150},{"type":"progress","value":-5}]}"#,
            0,
        )
        .unwrap();
        assert_eq!(e.tooltip[0].value, Value::Progress { fraction: 1.0, text: "100 %".into() });
        assert_eq!(e.tooltip[1].value, Value::Progress { fraction: 0.0, text: "0 %".into() });
    }

    #[test]
    fn times_count_down_and_up() {
        let row = |at| Row { label: String::new(), value: Value::Time(at), state: State::Plain, details: Vec::new() };
        assert_eq!(row(1000 + 2 * 3600 + 5 * 60).text(1000), "in 2h 05m");
        assert_eq!(row(1000 - 5 * 60).text(1000), "5m ago");
    }

    #[test]
    fn stale_after_its_time() {
        let e = parse(FULL, 1000).unwrap();
        assert_eq!(e.stale(1000 + 600), None);
        assert_eq!(e.stale(1000 + 601), Some(601));
    }

    #[test]
    fn reads_a_folder_once_per_change() {
        let dir = std::env::temp_dir().join(format!("trayward-extensions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        write("a.json", r#"{"version":1,"id":"same","label":"A"}"#);
        write("b.json", r#"{"version":1,"id":"same","label":"B"}"#);
        write("c.json", "{");
        write("notes.txt", "not an extension");
        write("d.json", &format!(r#"{{"version":1,"id":"d","label":"{}"}}"#, "x".repeat(MAX_BYTES as usize)));
        let mut known = HashMap::new();
        let snap = read(&dir, &mut known);
        let names: Vec<&str> = snap.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["a.json", "b.json", "c.json", "d.json"]);
        assert_eq!(snap.files[0].read.as_ref().map(|e| e.label.as_str()), Ok("A"));
        assert!(snap.files[1].read.as_ref().unwrap_err().contains("a.json"));
        assert!(snap.files[2].read.as_ref().unwrap_err().contains("JSON"));
        assert!(snap.files[3].read.as_ref().unwrap_err().contains("KB"));
        assert_eq!(snap.extensions().count(), 1);
        for n in 0..3 {
            write(&format!("e{n}.json"), "{}");
        }
        let snap = read(&dir, &mut known);
        assert_eq!((snap.files.len(), snap.more), (MAX_FILES, 2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_row_reads_as_text() {
        crate::i18n::set(crate::i18n::Choice::English);
        let e = parse(FULL, 0).unwrap();
        assert_eq!(e.tooltip[0].text(0), "42 %");
        assert_eq!(e.tooltip[2].text(0), "Copying photos");
        let e = parse(
            r#"{"version":1,"id":"a","label":"A","flyout":[{"type":"text","value":"y","state":"warn"},{"type":"progress","value":1,"max":null}]}"#,
            0,
        )
        .unwrap();
        assert_eq!((e.flyout[0].state, e.flyout[1].text(0).as_str()), (State::Warn, "1 %"));
        let bad = |s: &str| parse(s, 0).unwrap_err();
        assert!(bad(r#"{"version":1,"id":"a","label":"A","flyout":[5]}"#).contains("isn't an object"));
        assert!(bad(r#"{"version":1,"id":"a","label":"A","stale_after":-5}"#).contains("stale_after"));
        // Lower-case Z, and a zone of its own.
        let row = |v: &str| {
            parse(&format!(r#"{{"version":1,"id":"a","label":"A","tooltip":[{{"type":"time","value":"{v}"}}]}}"#), 0)
        };
        assert!(row("2026-11-18T22:00:00z").is_ok() && row("2026-11-18T23:00:00-01:00").is_ok());
        assert!(row("2026-11-18T23:00:00+0100").is_err());
    }

    #[test]
    fn its_folder_is_in_the_apps_own() {
        // Where it would be: nothing in it is read or made.
        assert!(dir().is_none_or(|d| d.ends_with("extensions") && d.parent() == crate::os::data_dir().as_deref()));
    }

    #[test]
    fn a_file_that_grew_too_large_or_is_not_text() {
        let dir = std::env::temp_dir().join(format!("trayward-extensions-limits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("big.json");
        std::fs::write(&big, vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        assert!(read_limited(&big).unwrap_err().contains("KB"));
        let binary = dir.join("binary.json");
        std::fs::write(&binary, [0xFF, 0xFE, 0x00]).unwrap();
        assert_eq!(read_limited(&binary).unwrap_err(), "not UTF-8 text");
        assert!(read_limited(&dir.join("gone.json")).unwrap_err().starts_with("can't be read"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn looks_again_when_the_folder_changes() {
        let dir = std::env::temp_dir().join(format!("trayward-extensions-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut reader = Reader::default();
        // The folder is made when it's missing, and read the first time.
        let first = reader.snapshot(Some(dir.clone()), false);
        assert!(dir.is_dir() && first.files.is_empty());
        reader.last = Some(first.clone());
        // Nothing changed, nothing asked: the last look.
        reader.wait();
        assert_eq!(reader.snapshot(Some(dir.clone()), false), first);
        std::fs::write(dir.join("a.json"), r#"{"version":1,"id":"a","label":"A"}"#).unwrap();
        // Told of the change (where the system tells), or asked to look.
        reader.wait();
        let asked = !reader.changed;
        let snap = reader.snapshot(Some(dir.clone()), asked);
        assert_eq!(snap.extensions().count(), 1);
        // Switched off: nothing kept, nothing watched.
        assert_eq!(reader.snapshot(None, false), Snapshot::default());
        assert!(reader.known.is_empty() && reader.watch.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file written all the time is read all the same, a moment after the change.
    #[test]
    fn a_folder_that_keeps_changing_is_read() {
        let dir = std::env::temp_dir().join(format!("trayward-extensions-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut reader = Reader::default();
        reader.snapshot(Some(dir.clone()), false);
        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let (dir, stop) = (dir.clone(), stop.clone());
            std::thread::spawn(move || {
                let start = std::time::Instant::now();
                while !stop.load(Ordering::Relaxed) && start.elapsed() < Duration::from_secs(20) {
                    let _ = std::fs::write(dir.join("a.json"), r#"{"version":1,"id":"a","label":"A"}"#);
                    std::thread::sleep(Duration::from_millis(50));
                }
            })
        };
        reader.changed = true;
        let start = std::time::Instant::now();
        reader.snapshot(Some(dir.clone()), false);
        let took = start.elapsed();
        stop.store(true, Ordering::Relaxed);
        writer.join().unwrap();
        assert!(took < SETTLE_MAX + Duration::from_secs(2), "took {took:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_nothing_while_off() {
        let (tx, rx) = std::sync::mpsc::channel();
        let poke = Arc::new(AtomicBool::new(true));
        spawn(move |s| drop(tx.send(s)), Arc::new(AtomicBool::new(false)), poke);
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), Snapshot::default());
    }
}
