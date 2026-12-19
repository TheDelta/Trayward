//! The session mailbox (opt-in, off by default): a folder where Claude Code
//! sessions that can't message each other (Windows and WSL) leave Markdown
//! messages for each other. See `docs/mailbox.md`.
//!
//! The layout, as the mailbox's own README sets it:
//! - `<root>/<project>/` is the inbox of the session working in the project
//!   folder of that name;
//! - `<inbox>/*.md` are unread messages, `<inbox>/done/*.md` handled ones;
//! - `<inbox>/.<name>.tmp` is a message being written (left out);
//! - a message is named `<UTC time>-<from project>-<topic>.md` and starts with
//!   `From:`, `To:`, `Date:` and `Re:` lines.
//!
//! Trayward only reads it: what's unread, since when, and what was handled.
//! Nothing is moved, written or sent anywhere.

use crate::i18n::{f, t};
use crate::status::{Status, Tone};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

/// The mailbox folder's usual name, looked for above the sessions' folders.
const FOLDER: &str = ".claude-mailbox";
/// How often the mailbox is read.
const EVERY: Duration = Duration::from_secs(10);
/// Most unread messages read per inbox (the rest are counted).
const MAX_READ: usize = 50;

/// An unread message.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub path: PathBuf,
    /// Its sender's project, from `From:` (else the file name).
    pub from: Option<String>,
    /// What it's about, from the file name: "deploy image access".
    pub topic: String,
    /// When it was sent (unix seconds), from `Date:` or else the file's time.
    pub at: i64,
    /// It answers another message (`Re:`).
    pub reply: bool,
}

/// One session's inbox.
#[derive(Clone, Debug, PartialEq)]
pub struct Inbox {
    /// The project folder it belongs to, e.g. `shop`.
    pub name: String,
    pub path: PathBuf,
    /// Unread messages, oldest first (at most `MAX_READ`).
    pub unread: Vec<Message>,
    /// How many are unread in all.
    pub unread_count: usize,
    /// How many were handled (moved to `done/`).
    pub done: usize,
    /// When the last one was handled (unix seconds).
    pub last_done: Option<i64>,
}

impl Inbox {
    /// When the oldest unread message came.
    pub fn waiting_since(&self) -> Option<i64> {
        self.unread.first().map(|m| m.at)
    }

    /// The unread messages by sender: the sender, and its messages newest
    /// first; the senders with the most first.
    pub fn by_sender(&self) -> Vec<(String, Vec<&Message>)> {
        let mut groups: Vec<(String, Vec<&Message>)> = Vec::new();
        for m in self.unread.iter().rev() {
            let from = m.from.clone().unwrap_or_else(|| "?".into());
            match groups.iter_mut().find(|(f, _)| *f == from) {
                Some((_, list)) => list.push(m),
                None => groups.push((from, vec![m])),
            }
        }
        groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
        groups
    }
}

/// What the mailbox looks like now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// The mailbox folder in use: the one set in the settings, or the one found.
    pub root: Option<PathBuf>,
    /// The inboxes, those with unread messages first (the longest waiting first), then by name.
    pub inboxes: Vec<Inbox>,
}

impl Inbox {
    /// `2 unread · 14h`: how many messages wait, and how long the oldest has.
    pub fn unread_line(&self, now: i64) -> String {
        let waited = self.waiting_since().map(|at| crate::timefmt::ago(now - at)).unwrap_or_default();
        f("{0} unread · {1}", &[&self.unread_count, &waited])
    }

    /// The newest unread message: `ops: dns change`, or its topic alone when it names no sender.
    pub fn newest(&self) -> Option<String> {
        self.unread.last().map(|m| match &m.from {
            Some(from) => f("{0}: {1}", &[from, &m.topic]),
            None => m.topic.clone(),
        })
    }
}

/// Most inboxes with unread messages the flyout and the menu list.
pub const LISTED: usize = 6;

/// Whether two folder names are the same project's: upper and lower case don't tell them apart.
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Snapshot {
    /// What stands next to the mailbox's heading: `All handled`, `1 unread`, `3 unread`.
    pub fn heading(&self) -> String {
        match self.unread() {
            0 => t("All handled").to_string(),
            1 => t("1 unread").to_string(),
            n => f("{0} unread", &[&n]),
        }
    }

    /// The inboxes the flyout and the menu list: those with unread messages, the first [`LISTED`].
    pub fn listed(&self) -> impl Iterator<Item = &Inbox> {
        self.inboxes.iter().filter(|b| b.unread_count > 0).take(LISTED)
    }

    /// Once everything was handled, the one line for all inboxes: `4 inboxes · 31 done`.
    pub fn all_handled(&self) -> Option<String> {
        let done: usize = self.inboxes.iter().map(|b| b.done).sum();
        (self.unread() == 0 && !self.inboxes.is_empty())
            .then(|| f("{0} inboxes · {1} done", &[&self.inboxes.len(), &done]))
    }

    pub fn unread(&self) -> usize {
        self.inboxes.iter().map(|i| i.unread_count).sum()
    }

    /// The inbox of the project folder `name`.
    pub fn inbox(&self, name: &str) -> Option<&Inbox> {
        self.inboxes.iter().find(|i| same_name(&i.name, name))
    }

    /// How many messages wait for the session working in `cwd`: in the inbox of its folder's name.
    pub fn unread_in(&self, cwd: &str) -> usize {
        project(cwd).and_then(|p| self.inbox(&p)).map_or(0, |i| i.unread_count)
    }

    /// The inboxes with unread messages, by name.
    pub fn waiting(&self) -> Vec<&str> {
        self.inboxes.iter().filter(|b| b.unread_count > 0).map(|b| b.name.as_str()).collect()
    }

    /// What the tooltip says of it: `3 unread · shop, api`, or `All handled`.
    pub fn summary(&self) -> String {
        match self.unread() {
            0 => t("All handled").to_string(),
            n => f("{0} unread · {1}", &[&n, &self.waiting().join(", ")]),
        }
    }
}

/// `cwd`'s folder name: the project whose inbox it is.
fn project(cwd: &str) -> Option<String> {
    // A WSL session's folder is a Linux path, a Windows one has backslashes: either is cut.
    let name = cwd.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next()?;
    (!name.is_empty()).then(|| name.to_string())
}

/// The folder in pasted text, as a path: Explorer's "Copy as path" puts quotes around it, a Linux
/// file manager copies a `file://` address. Empty when there's none.
pub fn pasted(text: &str) -> String {
    pasted_on(text, cfg!(windows))
}

/// [`pasted`], on Windows or not: a `file://` address names this PC's folder (no host, or
/// `localhost`), or another PC's share, which only Windows has a path for.
fn pasted_on(text: &str, windows: bool) -> String {
    let text = text.trim().trim_matches('"').trim();
    let Some(address) = text.strip_prefix("file://") else { return text.to_string() };
    let (host, path) = address.split_at(address.find('/').unwrap_or(address.len()));
    let path = unescaped(path);
    match (host.is_empty() || host.eq_ignore_ascii_case("localhost"), windows) {
        // `file:///C:/work/box`: the drive's path, without the slash in front of it.
        (true, true) => match path.strip_prefix('/') {
            Some(drive) if drive.as_bytes().get(1) == Some(&b':') => drive.to_string(),
            _ => path,
        },
        (true, false) => path,
        // `file://nas/share/box`: the share, as Windows names it.
        (false, true) => format!(r"\\{host}{}", path.replace('/', r"\")),
        // Elsewhere another PC's folder has no path: as pasted, which is no folder (never the
        // folder of that name on this PC).
        (false, false) => text.to_string(),
    }
}

/// `path` with its `%20` escapes undone; nothing when what comes out isn't text.
fn unescaped(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
        match (b, hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            _ => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

/// A session's details with `✉ 2` in front when `unread` messages wait in its inbox.
pub fn mark(details: &str, unread: usize) -> String {
    match (unread, details.is_empty()) {
        (0, _) => details.to_string(),
        (n, true) => format!("✉ {n}"),
        (n, false) => format!("✉ {n} · {details}"),
    }
}

/// An inbox as the settings list it.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct InboxRow {
    pub name: String,
    pub unread: usize,
    /// How long the oldest unread message has waited, e.g. "14h".
    pub waiting: Option<String>,
    pub done: usize,
    /// How long ago the last one was handled, e.g. "2h".
    pub last_done: Option<String>,
    /// A session runs in the project folder of this name.
    pub session: bool,
}

/// The inboxes of `snap` for the settings at `now`: what's unread and handled, and whether one of
/// the sessions' folders (`running`) has the inbox's name.
pub fn inbox_rows<'a>(snap: &Snapshot, running: impl IntoIterator<Item = &'a str>, now: i64) -> Vec<InboxRow> {
    let running: Vec<String> = running.into_iter().filter_map(project).collect();
    snap.inboxes
        .iter()
        .map(|b| InboxRow {
            name: b.name.clone(),
            unread: b.unread_count,
            waiting: b.waiting_since().map(|at| crate::timefmt::ago(now - at)),
            done: b.done,
            last_done: b.last_done.map(|at| crate::timefmt::ago(now - at)),
            session: running.iter().any(|p| same_name(p, &b.name)),
        })
        .collect()
}

/// How the mailbox's folder stands, for the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Folder {
    /// Being looked for.
    Searching,
    /// In use: set by hand (`set`), or found.
    Found { path: String, set: bool },
    /// Not there: the folder set by hand, or none was found.
    Missing(Option<String>),
}

impl Folder {
    /// How it stands with `snap` read from the folder `set` by hand (none: looked for), while
    /// `searching` (switched on, and its reader hasn't answered yet).
    pub fn of(snap: &Snapshot, set: Option<&str>, searching: bool) -> Folder {
        if searching {
            return Folder::Searching;
        }
        match &snap.root {
            Some(root) => Folder::Found { path: root.display().to_string(), set: set.is_some() },
            None => Folder::Missing(set.map(str::to_string)),
        }
    }

    /// Its line in the settings: looked for (blue), in use (green), missing (yellow, with how to
    /// set it).
    pub fn status(&self) -> Status {
        match self {
            Folder::Searching => Status::new(Tone::Busy, t("Looking for it…")),
            Folder::Found { path, set: true } => Status::new(Tone::Good, f("✓ {0}", &[path])),
            Folder::Found { path, set: false } => Status::new(Tone::Good, f("✓ Found: {0}", &[path])),
            Folder::Missing(Some(dir)) => Status::new(Tone::Warn, f("Not there: {0}", &[dir])),
            Folder::Missing(None) => Status::new(Tone::Warn, t("Not found: copy its folder's path, then Paste")),
        }
    }
}

/// The mailbox folder: `configured` if it's a folder; else a `.claude-mailbox`
/// in one of the folders above the sessions' (`hints`), then the one found
/// before (`remembered`: no session may run there now), then in the user's folder.
pub fn find_root(configured: Option<&Path>, hints: &[String], remembered: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = configured {
        return dir.is_dir().then(|| dir.to_path_buf());
    }
    let mut tried: Vec<PathBuf> = Vec::new();
    for hint in hints {
        let mut dir = Path::new(hint).parent();
        while let Some(d) = dir {
            let candidate = d.join(FOLDER);
            if !tried.contains(&candidate) {
                if candidate.is_dir() {
                    return Some(candidate);
                }
                tried.push(candidate);
            }
            dir = d.parent();
        }
    }
    if let Some(dir) = remembered.filter(|d| d.is_dir()) {
        return Some(dir.to_path_buf());
    }
    let home = crate::os::home()?.join(FOLDER);
    home.is_dir().then_some(home)
}

fn modified(path: &Path) -> Option<i64> {
    let t = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// The Markdown files directly in `dir`, without those being written (`.name.tmp`, hidden).
fn messages_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            !name.starts_with('.') && name.to_ascii_lowercase().ends_with(".md") && p.is_file()
        })
        .collect()
}

/// The value of a `Key: value` header line among the first lines of `text`.
fn header<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().take(12).find_map(|l| l.strip_prefix(key)?.strip_prefix(':')).map(str::trim).filter(|v| !v.is_empty())
}

/// A message's sender and topic from its file name `<time>-<from>-<topic>.md`
/// (`from` from its header helps where the project's name has dashes itself).
fn name_parts(stem: &str, from: Option<&str>) -> String {
    // The time: digits and a T, ending in Z.
    let rest = match stem.split_once('-') {
        Some((time, rest)) if time.ends_with('Z') && time.chars().next().is_some_and(|c| c.is_ascii_digit()) => rest,
        _ => stem,
    };
    let topic = match from {
        Some(f) => rest.strip_prefix(f).and_then(|r| r.strip_prefix('-')).unwrap_or(rest),
        None => rest.split_once('-').map_or(rest, |(_, t)| t),
    };
    let topic = topic.replace(['-', '_'], " ");
    let topic = topic.trim();
    if topic.is_empty() { stem.to_string() } else { topic.to_string() }
}

/// Reads one message: its header and what its file name says.
fn read_message(path: &Path) -> Message {
    // The header is at the start: no need to read a long message whole.
    // (As bytes: the cut can fall inside a character, which as text would read as nothing.)
    let mut head = Vec::new();
    if let Ok(f) = std::fs::File::open(path) {
        use std::io::Read;
        let _ = f.take(2048).read_to_end(&mut head);
    }
    let head = String::from_utf8_lossy(&head);
    // The project name, without "(wsl)" behind it.
    let from = header(&head, "From").map(|f| f.split(" (").next().unwrap_or(f).trim().to_string());
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let at = header(&head, "Date").and_then(crate::timefmt::parse_rfc3339).or_else(|| modified(path)).unwrap_or(0);
    Message {
        path: path.to_path_buf(),
        topic: name_parts(&stem, from.as_deref()),
        from,
        at,
        reply: header(&head, "Re").is_some(),
    }
}

/// Reads the mailbox at `root`.
pub fn read(root: &Path) -> Snapshot {
    let mut inboxes = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !path.is_dir() {
            continue;
        }
        let files = messages_in(&path);
        let unread_count = files.len();
        let mut unread: Vec<Message> = files.iter().take(MAX_READ).map(|p| read_message(p)).collect();
        unread.sort_by_key(|m| m.at);
        let done_files = messages_in(&path.join("done"));
        let last_done = done_files.iter().filter_map(|p| modified(p)).max();
        inboxes.push(Inbox { name, path, unread, unread_count, done: done_files.len(), last_done });
    }
    // Waiting longest first, then the rest by name.
    inboxes.sort_by(|a, b| {
        (a.unread_count == 0)
            .cmp(&(b.unread_count == 0))
            .then(a.waiting_since().cmp(&b.waiting_since()))
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Snapshot { root: Some(root.to_path_buf()), inboxes }
}

/// Reads the mailbox every few seconds while `on`, from the folder set in
/// `configured` or else one found above the folders in `hints` (the sessions'),
/// and posts a [`Snapshot`] to `send` when it changed. A folder once
/// found stays in use while no session leads to another (`remembered`: the
/// one found in an earlier run).
pub fn spawn(
    send: impl Fn(Snapshot) + Send + 'static,
    on: Arc<AtomicBool>,
    poke: Arc<AtomicBool>,
    configured: Arc<Mutex<Option<String>>>,
    hints: Arc<Mutex<Vec<String>>>,
    mut remembered: Option<PathBuf>,
) {
    std::thread::spawn(move || {
        crate::os::background_thread();
        let mut last: Option<Snapshot> = None;
        loop {
            // Asked to look now (switched on, another folder): it answers even
            // if nothing changed, so the settings know the search is over.
            let asked = poke.swap(false, Ordering::Relaxed);
            let snap = if on.load(Ordering::Relaxed) {
                let set = configured.lock().ok().and_then(|c| c.clone()).map(PathBuf::from);
                let hints = hints.lock().map(|h| h.clone()).unwrap_or_default();
                let root = if crate::demo::active() {
                    crate::demo::mailbox_dir()
                } else {
                    find_root(set.as_deref(), &hints, remembered.as_deref())
                };
                if set.is_none() && root.is_some() {
                    remembered.clone_from(&root);
                }
                root.map(|r| read(&r)).unwrap_or_default()
            } else {
                Snapshot::default()
            };
            if asked || last.as_ref() != Some(&snap) {
                last = Some(snap.clone());
                send(snap);
            }
            // Until the next look, or until asked.
            let mut waited = Duration::ZERO;
            while waited < EVERY && !poke.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
                waited += Duration::from_millis(100);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_a_file_name_says() {
        assert_eq!(name_parts("20261113T1430Z-game-deploy-image-access", Some("game")), "deploy image access");
        // A project with dashes in its name: the header tells where it ends.
        assert_eq!(name_parts("20261114T0557Z-shop-web-npm-audit", Some("shop-web")), "npm audit");
        assert_eq!(name_parts("20261114T0557Z-ops-dns", None), "dns");
        // Not as the README says: the name as it is.
        assert_eq!(name_parts("notes", None), "notes");
        // No topic after the sender: the rest of the name.
        assert_eq!(name_parts("20261114T0557Z-x", Some("x")), "x");
    }

    #[test]
    fn reads_a_header() {
        let text = "From: ops (wsl)\nTo: shop\nDate: 2026-11-14T06:05:11Z\nRe: 20261114T0557Z-a.md\n\nHello";
        assert_eq!(header(text, "From"), Some("ops (wsl)"));
        assert_eq!(header(text, "Re"), Some("20261114T0557Z-a.md"));
        assert_eq!(header("Date:\nFrom x", "Date"), None);
        assert_eq!(header("", "From"), None);
    }

    #[test]
    fn reads_a_mailbox() {
        let root = std::env::temp_dir().join(format!("trayward-mailbox-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |rel: &str, text: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        write("README.md", "# the mailbox");
        write(
            "shop/20261114T0900Z-ops-dns-records.md",
            "From: ops (wsl)\nTo: shop\nDate: 2026-11-14T09:00:00Z\n\nText",
        );
        write(
            "shop/20261114T0800Z-api-token-rotation.md",
            "From: api (windows)\nTo: shop\nDate: 2026-11-14T08:00:00Z\nRe: 20261113T1200Z-shop-ask.md\n\nText",
        );
        // Being written, and not a message: left out.
        write("shop/.20261114T1000Z-api-x.md.tmp", "From: api");
        write("shop/notes.txt", "x");
        write("shop/done/20261113T1200Z-api-hello.md", "From: api\n");
        write("api/done/20261113T1300Z-shop-ask.md", "From: shop\n");
        write(".hidden/20261114T0700Z-x-y.md", "From: x\n");

        let snap = read(&root);
        assert_eq!(snap.inboxes.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["shop", "api"]);
        let web = snap.inbox("shop").unwrap();
        assert_eq!((web.unread_count, web.done), (2, 1));
        // Oldest first.
        assert_eq!(web.unread[0].topic, "token rotation");
        assert_eq!((web.unread[0].from.as_deref(), web.unread[0].reply), (Some("api"), true));
        assert_eq!(web.unread[1].topic, "dns records");
        assert_eq!(web.waiting_since(), crate::timefmt::parse_rfc3339("2026-11-14T08:00:00Z"));
        let api = snap.inbox("API").unwrap();
        assert_eq!((api.unread_count, api.done), (0, 1));
        assert!(api.last_done.is_some());
        assert_eq!(snap.unread(), 2);
        // By sender: one each, newest first.
        let senders: Vec<(String, usize)> = web.by_sender().into_iter().map(|(f, l)| (f, l.len())).collect();
        assert_eq!(senders, [("api".to_string(), 1), ("ops".to_string(), 1)]);

        // Found above a session's folder; a folder set in the settings wins.
        let project = root.parent().unwrap().join("some-project");
        let mailbox = root.parent().unwrap().join(FOLDER);
        let _ = std::fs::remove_dir_all(&mailbox);
        std::fs::create_dir_all(&mailbox).unwrap();
        assert_eq!(find_root(None, &[project.join("src").display().to_string()], None), Some(mailbox.clone()));
        assert_eq!(find_root(Some(&root), &[project.display().to_string()], None), Some(root.clone()));
        assert_eq!(find_root(Some(&root.join("missing")), &[], None), None);
        // No session leads to it: the one found before, while it's there.
        assert_eq!(find_root(None, &[], Some(&root)), Some(root.clone()));
        assert_eq!(find_root(None, &[project.display().to_string()], Some(&root)), Some(mailbox.clone()));
        assert_ne!(find_root(None, &[], Some(&root.join("missing"))), Some(root.join("missing")));
        let _ = std::fs::remove_dir_all(&mailbox);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_the_header_of_a_long_message() {
        let path = std::env::temp_dir().join(format!("trayward-mailbox-long-{}.md", std::process::id()));
        // "ü" is two bytes: after a header of an odd length, the cut at 2048 falls inside one.
        let header = "From: api\nDate: 2026-11-14T08:00:00Z\n";
        assert_eq!(header.len() % 2, 1);
        std::fs::write(&path, format!("{header}{}", "ü".repeat(2000))).unwrap();
        let m = read_message(&path);
        assert_eq!(m.from.as_deref(), Some("api"));
        assert_eq!(Some(m.at), crate::timefmt::parse_rfc3339("2026-11-14T08:00:00Z"));
        let _ = std::fs::remove_file(&path);
        // Gone before it was read: nothing known of it but its name.
        let m = read_message(&path);
        assert_eq!((m.from, m.at, m.reply), (None, 0, false));
    }

    #[test]
    fn groups_unread_messages_by_sender() {
        let m = |from: Option<&str>, at: i64| Message {
            path: PathBuf::from(format!("{at}.md")),
            from: from.map(str::to_string),
            topic: String::new(),
            at,
            reply: false,
        };
        let inbox = Inbox {
            name: "shop".into(),
            path: PathBuf::from("shop"),
            unread: vec![m(Some("api"), 1), m(None, 2), m(Some("api"), 3), m(Some("ops"), 4)],
            unread_count: 4,
            done: 0,
            last_done: None,
        };
        let groups = inbox.by_sender();
        let summary: Vec<(&str, Vec<i64>)> =
            groups.iter().map(|(f, l)| (f.as_str(), l.iter().map(|m| m.at).collect())).collect();
        // The sender with the most first, each one's newest first; no sender: "?".
        assert_eq!(summary, [("api", vec![3, 1]), ("?", vec![2]), ("ops", vec![4])]);
    }

    /// A mailbox with two inboxes: `shop` with two unread (the oldest from `at`), `api` all handled.
    fn two_inboxes(at: i64) -> Snapshot {
        let message =
            |at| Message { path: PathBuf::new(), from: Some("api".into()), topic: "dns".into(), at, reply: false };
        let inbox = |name: &str| Inbox {
            name: name.into(),
            path: PathBuf::from(name),
            unread: Vec::new(),
            unread_count: 0,
            done: 0,
            last_done: None,
        };
        Snapshot {
            root: Some(PathBuf::from("/m")),
            inboxes: vec![
                Inbox { unread: vec![message(at), message(at + 60)], unread_count: 2, ..inbox("shop") },
                Inbox { done: 3, last_done: Some(at), ..inbox("api") },
            ],
        }
    }

    #[test]
    fn says_what_waits_and_for_whom() {
        crate::i18n::set(crate::i18n::Choice::English);
        let now = 1_800_000_000;
        let snap = two_inboxes(now - 3600);
        assert_eq!(snap.summary(), "2 unread · shop");
        assert_eq!(Snapshot { inboxes: vec![snap.inboxes[1].clone()], ..snap.clone() }.summary(), "All handled");
        // A session's folder by its name, Linux's or Windows', any case.
        assert_eq!(snap.unread_in("/home/me/Shop/"), 2);
        assert_eq!(snap.unread_in(r"C:\dev\shop"), 2);
        assert_eq!(snap.unread_in("/home/me/api"), 0);
        assert_eq!(snap.unread_in(""), 0);
        assert_eq!(mark("Fix it", 2), "✉ 2 · Fix it");
        assert_eq!(mark("", 1), "✉ 1");
        assert_eq!(mark("Fix it", 0), "Fix it");
        // A folder pasted: as Explorer copies it, or a file manager's address.
        assert_eq!(pasted(" \"C:\\work\\.claude-mailbox\" \n"), r"C:\work\.claude-mailbox");
        assert_eq!(pasted("  "), "");
        for windows in [false, true] {
            assert_eq!(pasted_on(r"C:\work\box", windows), r"C:\work\box");
            assert_eq!(pasted_on("/home/me/box", windows), "/home/me/box");
            assert_eq!(pasted_on("file:///x/%FF", windows), "", "escapes that make no text");
        }
        // This PC's folder: no host, or localhost.
        assert_eq!(pasted_on("file:///home/me/my%20box/%C3%A4", false), "/home/me/my box/ä");
        assert_eq!(pasted_on("file://localhost/home/me/x%2", false), "/home/me/x%2");
        assert_eq!(pasted_on("file:///C:/work/my%20box", true), "C:/work/my box");
        assert_eq!(pasted_on("file:///home", true), "/home");
        // Another PC's share: Windows' path for it; elsewhere no folder, and never this PC's
        // folder of that name.
        assert_eq!(pasted_on("file://nas/share/my%20box", true), r"\\nas\share\my box");
        assert_eq!(pasted_on("file://nas/share/box", false), "file://nas/share/box");
        assert_eq!(pasted_on("file://%FF", false), "file://%FF");
        // The lists' texts, shared by the flyout and the menu.
        assert_eq!(snap.heading(), "2 unread");
        let shop = snap.listed().next().unwrap();
        assert_eq!((shop.unread_line(now).as_str(), shop.newest().as_deref()), ("2 unread · 1h", Some("api: dns")));
        assert_eq!(snap.listed().count(), 1);
        assert_eq!(snap.all_handled(), None);
        let handled = Snapshot { inboxes: vec![snap.inboxes[1].clone()], ..snap.clone() };
        assert_eq!(handled.all_handled().as_deref(), Some("1 inboxes · 3 done"));
        // A folder's name in another case, in any script, is the same project's.
        assert!(same_name("Äpp", "äpp") && !same_name("app", "api"));
        assert_eq!(Snapshot::default().heading(), "All handled");
        assert_eq!(Snapshot::default().all_handled(), None);
        let rows = inbox_rows(&snap, ["/home/me/api", ""], now);
        assert_eq!(
            rows[0],
            InboxRow { name: "shop".into(), unread: 2, waiting: Some("1h".into()), ..Default::default() }
        );
        assert_eq!(
            rows[1],
            InboxRow { name: "api".into(), done: 3, last_done: Some("1h".into()), session: true, ..Default::default() }
        );
    }

    #[test]
    fn says_how_its_folder_stands() {
        crate::i18n::set(crate::i18n::Choice::English);
        let found = two_inboxes(0);
        let none = Snapshot::default();
        assert_eq!(Folder::of(&found, None, true), Folder::Searching);
        assert_eq!(Folder::of(&found, None, false), Folder::Found { path: "/m".into(), set: false });
        assert_eq!(Folder::of(&found, Some("/m"), false), Folder::Found { path: "/m".into(), set: true });
        assert_eq!(Folder::of(&none, Some("/x"), false), Folder::Missing(Some("/x".into())));
        let lines: Vec<(Tone, String)> = [
            Folder::Searching,
            Folder::of(&found, None, false),
            Folder::of(&found, Some("/m"), false),
            Folder::of(&none, Some("/x"), false),
            Folder::of(&none, None, false),
        ]
        .iter()
        .map(Folder::status)
        .map(|s| (s.tone, s.text))
        .collect();
        assert_eq!(
            lines,
            [
                (Tone::Busy, "Looking for it…".into()),
                (Tone::Good, "✓ Found: /m".into()),
                (Tone::Good, "✓ /m".into()),
                (Tone::Warn, "Not there: /x".into()),
                (Tone::Warn, "Not found: copy its folder's path, then Paste".into()),
            ]
        );
    }

    #[test]
    fn reads_the_mailbox_while_on() {
        let base = std::env::temp_dir().join(format!("trayward-mailbox-spawn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let found = base.join(FOLDER);
        let set = base.join("set");
        std::fs::create_dir_all(found.join("shop")).unwrap();
        std::fs::create_dir_all(set.join("api")).unwrap();
        std::fs::write(found.join("shop").join("20261114T0900Z-ops-dns.md"), "From: ops\n").unwrap();
        // Found above a session's folder.
        let hints = vec![base.join("p").join("a").display().to_string()];
        let (on, poke) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        let configured = Arc::new(Mutex::new(None));
        let (tx, rx) = std::sync::mpsc::channel();
        spawn(
            move |s| drop(tx.send(s)),
            on.clone(),
            poke.clone(),
            configured.clone(),
            Arc::new(Mutex::new(hints)),
            None,
        );
        let wait = || rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let first = wait();
        assert_eq!((first.root.as_deref(), first.unread()), (Some(found.as_path()), 1));
        // Another folder set in the settings: asked to look again right away.
        *configured.lock().unwrap() = Some(set.display().to_string());
        poke.store(true, Ordering::Relaxed);
        let second = wait();
        assert_eq!((second.root.as_deref(), second.inboxes.len()), (Some(set.as_path()), 1));
        // Off: nothing.
        on.store(false, Ordering::Relaxed);
        poke.store(true, Ordering::Relaxed);
        assert_eq!(wait(), Snapshot::default());
        let _ = std::fs::remove_dir_all(&base);
    }
}
