//! The live view of one session (Claude Code's; Codex's: `live/codex.rs`): what its agent writes and what it waits
//! for, from its transcript as it grows. A [`Feed`] turns the transcript's lines into a
//! short list of entries: the user's prompts, the agent's replies, its tool calls (each
//! with a one-line summary) and their results. [`watch`] reads the one transcript on a
//! thread of its own while the view is open and hands each new state over.
//!
//! The transcript's format is internal to Claude Code: what isn't understood is skipped.
//! Subagents' lines (sidechains) are left out, lines written again count once, and every
//! text is cut short: the feed is something to look at, not a copy of the transcript.

mod codex;

use crate::jsonl::{Outcome as ReadOutcome, Tail};
use crate::os::DirWatch;
use crate::transcripts::{once_key, result_text, user_prompt};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Most characters of a prompt or a reply: enough for the whole of nearly every one, so
/// what the agent wrote can be read in full.
pub const TEXT_MAX: usize = 20_000;
/// Most entries kept: older ones are dropped.
pub const ENTRIES_MAX: usize = 300;
/// Most bytes of all entries' texts together: older entries are dropped beyond it, so a
/// long session's feed stays small enough to send whole when it changes.
pub const FEED_MAX: usize = 1_000_000;
/// Most characters of what a call is about (its whole command, with its lines).
const SUMMARY_MAX: usize = 4_000;
/// A call's result keeps its first lines, each this long at most, this long in all.
const RESULT_LINES: usize = 20;
const RESULT_LINE_MAX: usize = 500;
const RESULT_MAX: usize = 4_000;
/// Where the view shows a call in short (the PC's window): one line of its summary, and
/// the first lines of its result, each this long at most.
const PREVIEW_MAX: usize = 300;
const PREVIEW_LINES: usize = 2;
const PREVIEW_LINE_MAX: usize = 200;
/// A line more than this much older than the newest one read is an earlier line written
/// again (Claude Code does that) from before where reading started: left out.
const OLDER_MAX_SECS: i64 = 10 * 60;

/// What an entry is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// A prompt the user wrote.
    Prompt(String),
    /// What the agent wrote: the text blocks of one reply, joined.
    Reply(String),
    /// A tool call: the tool's name, what it's about in one line ("" when the tool has
    /// nothing to say), and its result once it came.
    Call { tool: String, summary: String, result: Option<Done> },
}

/// A tool call's result: an error or not, and its first lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    pub error: bool,
    pub text: String,
}

/// One entry of the feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Counts up through a feed: the same entry keeps its number when more come.
    pub seq: u64,
    /// When it was written (unix seconds), if the line said.
    pub at: Option<i64>,
    pub what: What,
}

impl Entry {
    /// How many bytes its texts take.
    fn bytes(&self) -> usize {
        match &self.what {
            What::Prompt(t) | What::Reply(t) => t.len(),
            What::Call { tool, summary, result } => {
                tool.len() + summary.len() + result.as_ref().map_or(0, |d| d.text.len())
            }
        }
    }

    /// Its whole text as kept, to copy: a call with its summary and result.
    pub fn full_text(&self) -> String {
        match &self.what {
            What::Prompt(t) | What::Reply(t) => t.clone(),
            What::Call { tool, summary, result } => {
                let mut text = if summary.is_empty() { tool.clone() } else { format!("{tool}: {summary}") };
                if let Some(done) = result.as_ref().filter(|d| !d.text.is_empty()) {
                    text.push_str("\n\n");
                    text.push_str(&done.text);
                }
                text
            }
        }
    }
}

/// `text` without the space around it, at most `max` characters: cut at a character
/// (never inside one), with "…" for what's left out.
pub fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.truncate(out.trim_end().len());
    out.push('…');
    out
}

/// The first line of `text`, at most `max` characters; "…" when more was left out.
fn one_line(text: &str, max: usize) -> String {
    let text = text.trim();
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default().trim();
    if lines.next().is_some() { clip(&format!("{first} …"), max) } else { clip(first, max) }
}

/// What a tool call is about, whole (a command with all its lines): the command, the file,
/// the pattern, the address, the subagent's task, the question; "" for any other tool.
pub fn summary(tool: &str, input: &Value) -> String {
    let s = |k: &str| input[k].as_str().map(str::trim).filter(|v| !v.is_empty());
    let text = match tool {
        "Bash" | "PowerShell" => s("command"),
        "Read" | "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => s("file_path").or(s("notebook_path")),
        "Grep" | "Glob" => s("pattern"),
        "WebFetch" => s("url"),
        "WebSearch" => s("query"),
        "Agent" | "Task" => s("description").or(s("subagent_type")),
        "Monitor" => s("description").or(s("command")),
        "Skill" => s("skill"),
        "AskUserQuestion" => input["questions"][0]["question"].as_str().or(s("question")),
        _ => None,
    };
    // Its bidi controls and zero-width characters shown: a command reads as it runs.
    clip(&crate::web::screen::marked(text.unwrap_or_default()), SUMMARY_MAX)
}

/// A call's `summary` in one line, for a view that shows it in short.
pub fn summary_line(summary: &str) -> String {
    one_line(summary, PREVIEW_MAX)
}

/// A call's result in short: its first lines, " …" when there's more.
pub fn result_preview(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut short: Vec<String> = lines.iter().take(PREVIEW_LINES).map(|l| clip(l, PREVIEW_LINE_MAX)).collect();
    if lines.len() > PREVIEW_LINES {
        if let Some(last) = short.last_mut() {
            last.push_str(" …");
        }
    }
    short.join("\n")
}

/// A result's first lines, trimmed; Claude Code's error tags left out.
fn result_lines(text: &str) -> String {
    let text = text.replace("<tool_use_error>", "").replace("</tool_use_error>", "");
    let lines: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(RESULT_LINES)
        .map(|l| clip(l, RESULT_LINE_MAX))
        .collect();
    clip(&lines.join("\n"), RESULT_MAX)
}

/// Of `entries`, the tool call the session waits on: the newest call without a result,
/// when nothing but calls came after it (a reply or a prompt after it means its result
/// is just missing).
pub fn waiting_call(entries: &[Entry]) -> Option<&Entry> {
    for e in entries.iter().rev() {
        match &e.what {
            What::Call { result: None, .. } => return Some(e),
            What::Call { .. } => {}
            _ => return None,
        }
    }
    None
}

/// The feed of one transcript, fed its lines in order (see [`Feed::line`]).
#[derive(Default)]
pub struct Feed {
    entries: VecDeque<Entry>,
    next: u64,
    /// Replies' text blocks, calls and prompts already in (see [`once_key`]).
    seen: HashSet<u64>,
    /// Calls waiting for their result: the call's id and its entry.
    calls: HashMap<String, u64>,
    /// The reply at the end: its message's id and its entry. Its next text block joins it.
    reply: Option<(String, u64)>,
    /// The newest time a line gave (unix seconds).
    newest: Option<i64>,
    /// Entries before the first were dropped or never read.
    earlier: bool,
    /// Counts up with every change.
    changes: u64,
}

impl Feed {
    /// Takes one line of the transcript.
    pub fn line(&mut self, line: &str) {
        // Cheap checks first: most lines are something else, and tool results can be huge.
        let user = line.contains("\"type\":\"user\"");
        if !user && !line.contains("\"type\":\"assistant\"") {
            return;
        }
        // A tool result is read only when it's for a call shown without one.
        if user && line.contains("\"type\":\"tool_result\"") && !self.calls.keys().any(|id| line.contains(id.as_str()))
        {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        if v["isSidechain"] == true {
            return;
        }
        let at = v["timestamp"].as_str().and_then(crate::timefmt::parse_rfc3339);
        match v["type"].as_str() {
            Some("assistant") => self.assistant(&v, at),
            Some("user") => self.user(&v, at),
            _ => {}
        }
        if let Some(at) = at {
            self.newest = Some(self.newest.map_or(at, |n| n.max(at)));
        }
    }

    /// Whether a line written at `at` is an earlier one written again.
    fn stale(&self, at: Option<i64>) -> bool {
        matches!((at, self.newest), (Some(at), Some(newest)) if at < newest - OLDER_MAX_SECS)
    }

    fn assistant(&mut self, v: &Value, at: Option<i64>) {
        let m = &v["message"];
        // Claude Code's own notes ("No response requested.") aren't the agent's words.
        if m["model"] == "<synthetic>" || self.stale(at) {
            return;
        }
        let msg = m["id"].as_str().unwrap_or_default();
        let items: Vec<&Value> = match &m["content"] {
            Value::Array(items) => items.iter().collect(),
            text @ Value::String(_) => vec![text],
            _ => Vec::new(),
        };
        for item in items {
            let (kind, text) = match item {
                Value::String(s) => ("text", Some(s.as_str())),
                _ => (item["type"].as_str().unwrap_or_default(), item["text"].as_str()),
            };
            match kind {
                "text" => {
                    let text = text.map(str::trim).unwrap_or_default();
                    if !text.is_empty() && self.seen.insert(once_key(b'r', &format!("{msg}\n{text}"))) {
                        self.reply_text(msg, text, at);
                    }
                }
                "tool_use" => self.call(item, at),
                // Thinking, and what else a reply may hold.
                _ => {}
            }
        }
    }

    /// A text block: joins the reply at the end if it's of the same message.
    fn reply_text(&mut self, msg: &str, text: &str, at: Option<i64>) {
        let last = self.entries.back().map(|e| e.seq);
        if let (Some((id, seq)), Some(last)) = (&self.reply, last) {
            if !msg.is_empty() && id == msg && *seq == last {
                if let Some(What::Reply(kept)) = self.entries.back_mut().map(|e| &mut e.what) {
                    *kept = clip(&format!("{kept}\n\n{text}"), TEXT_MAX);
                    self.changes += 1;
                    self.fit();
                    return;
                }
            }
        }
        let seq = self.push(at, What::Reply(clip(text, TEXT_MAX)));
        self.reply = Some((msg.to_string(), seq));
    }

    fn call(&mut self, item: &Value, at: Option<i64>) {
        let Some(tool) = item["name"].as_str().map(str::trim).filter(|n| !n.is_empty()) else { return };
        let id = item["id"].as_str().unwrap_or_default();
        // A call written again isn't a new one; one without an id can't be told apart.
        if id.is_empty() || !self.seen.insert(once_key(b'c', id)) {
            return;
        }
        let what = What::Call { tool: clip(tool, 100), summary: summary(tool, &item["input"]), result: None };
        let seq = self.push(at, what);
        self.calls.insert(id.to_string(), seq);
    }

    fn user(&mut self, v: &Value, at: Option<i64>) {
        for item in v["message"]["content"].as_array().into_iter().flatten() {
            if item["type"] == "tool_result" {
                self.result(item);
            }
        }
        let Some(text) = user_prompt(v).map(str::trim).filter(|t| !t.is_empty()) else { return };
        if self.stale(at) {
            return;
        }
        // By the line's own id; without one, by its time and text.
        let key = match v["uuid"].as_str() {
            Some(uuid) => once_key(b'p', uuid),
            None => once_key(b'p', &format!("{}\n{text}", v["timestamp"].as_str().unwrap_or_default())),
        };
        if self.seen.insert(key) {
            self.push(at, What::Prompt(clip(text, TEXT_MAX)));
        }
    }

    fn result(&mut self, item: &Value) {
        let Some(seq) = item["tool_use_id"].as_str().and_then(|id| self.calls.remove(id)) else { return };
        let done = Done { error: item["is_error"] == true, text: result_lines(&result_text(item)) };
        if let Some(e) = self.entries.iter_mut().rev().find(|e| e.seq == seq) {
            if let What::Call { result, .. } = &mut e.what {
                *result = Some(done);
                self.changes += 1;
            }
        }
        self.fit();
    }

    fn push(&mut self, at: Option<i64>, what: What) -> u64 {
        let seq = self.next;
        self.next += 1;
        self.entries.push_back(Entry { seq, at, what });
        self.changes += 1;
        self.fit();
        seq
    }

    /// Drops the oldest entries beyond [`ENTRIES_MAX`] or [`FEED_MAX`] bytes (the newest
    /// one always stays).
    fn fit(&mut self) {
        let mut bytes: usize = self.entries.iter().map(Entry::bytes).sum();
        while self.entries.len() > 1 && (self.entries.len() > ENTRIES_MAX || bytes > FEED_MAX) {
            if let Some(old) = self.entries.pop_front() {
                bytes = bytes.saturating_sub(old.bytes());
                self.calls.retain(|_, s| *s != old.seq);
                self.earlier = true;
            }
        }
    }

    /// Notes that reading started after the transcript's start: there's more before.
    pub fn starts_late(&mut self) {
        self.earlier = true;
        self.changes += 1;
    }

    /// Counts up with every change: the same number, the same entries.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter()
    }

    /// The feed as it is now, with how its transcript was found.
    pub fn snapshot(&self, found: Found) -> Snapshot {
        Snapshot { entries: self.entries.iter().cloned().collect(), earlier: self.earlier, found }
    }
}

/// Whether `id` can be the id of a session with a live view: it becomes part of a file's name.
pub fn valid_id(id: &str) -> bool {
    crate::hook::valid_session_id(id.strip_prefix(crate::codex_stats::ID_PREFIX).unwrap_or(id))
}

/// How the transcript stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Found {
    /// Not looked for yet.
    #[default]
    Looking,
    /// There's none (yet): a new session writes its first line with its first prompt.
    Missing,
    /// Read up to its end.
    Read,
}

/// What the view shows: the entries, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub entries: Vec<Entry>,
    /// There's more before the first entry: dropped, or before where reading started.
    pub earlier: bool,
    pub found: Found,
}

/// How far before its end a transcript is read when the view opens: enough for the
/// entries kept, without reading a file of hundreds of megabytes.
pub const START_BYTES: u64 = 8 << 20;
/// Most bytes read per pass.
const CHUNK: u64 = 8 << 20;
/// How often the file is looked at without a folder change told; and how long a
/// change is let settle (more lines usually follow).
const POLL: Duration = Duration::from_millis(500);
const WATCHED_POLL: Duration = Duration::from_secs(1);
const SETTLE: Duration = Duration::from_millis(150);
/// How long to wait before looking for a transcript that wasn't there.
const RETRY_FIND: Duration = Duration::from_secs(5);

/// Reads one transcript as it grows.
struct Reader {
    /// The session's id (the demo writes to its own session's transcript while it's watched).
    id: String,
    path: Option<PathBuf>,
    looked: Option<Instant>,
    tail: Tail,
    /// Reading starts mid-file: its first line is cut and skipped.
    skip_first: bool,
    started: bool,
    feed: Feed,
    dir: Option<DirWatch>,
    /// What was handed over last: the feed's changes and how the file stood.
    posted: Option<(u64, Found)>,
    demo: crate::demo::Stream,
}

impl Reader {
    fn new(id: String) -> Reader {
        Reader {
            id,
            path: None,
            looked: None,
            tail: Tail::default(),
            skip_first: false,
            started: false,
            feed: Feed::default(),
            dir: None,
            posted: None,
            demo: crate::demo::Stream::default(),
        }
    }

    /// Looks for the file if needed, reads what was added, and returns the feed if it
    /// changed since the last time.
    fn pass(&mut self, find: &dyn Fn() -> Option<PathBuf>) -> Option<Snapshot> {
        let gone = self.path.as_ref().is_none_or(|p| !p.is_file());
        if gone && self.looked.is_none_or(|t| t.elapsed() >= RETRY_FIND) {
            self.looked = Some(Instant::now());
            let found = find();
            if found != self.path && found.is_some() {
                // Another file (or the first): from its end, anew.
                (self.tail, self.feed, self.started) = (Tail::default(), Feed::default(), false);
                self.dir = found.as_deref().and_then(Path::parent).and_then(DirWatch::new);
                self.path = found;
            }
        }
        let path = self.path.clone().filter(|p| !gone || p.is_file());
        let found = match &path {
            Some(path) => {
                if crate::demo::active() {
                    self.demo.step(&self.id, path);
                }
                self.read(path);
                Found::Read
            }
            None => Found::Missing,
        };
        let now = (self.feed.changes(), found);
        if self.posted == Some(now) {
            return None;
        }
        self.posted = Some(now);
        Some(self.feed.snapshot(found))
    }

    fn read(&mut self, path: &Path) {
        for _ in 0..64 {
            if !self.started {
                let len = std::fs::metadata(path).map_or(0, |m| m.len());
                let from = len.saturating_sub(START_BYTES);
                (self.tail, self.feed, self.started, self.skip_first) =
                    (Tail::at(from), Feed::default(), true, from > 0);
                if from > 0 {
                    self.feed.starts_late();
                }
            }
            let codex = self.id.starts_with(crate::codex_stats::ID_PREFIX);
            let Reader { tail, feed, skip_first, .. } = self;
            let outcome = tail.read(path, Some(CHUNK), |line| {
                if std::mem::take(skip_first) {
                    return;
                }
                if codex { feed.codex_line(line) } else { feed.line(line) }
            });
            match outcome {
                // Written anew: from its end again.
                ReadOutcome::Replaced => self.started = false,
                ReadOutcome::More => {}
                ReadOutcome::UpToDate | ReadOutcome::Unreadable => return,
            }
        }
    }

    /// Until the folder says something changed (then a moment more), or the next look.
    fn wait(&mut self) {
        match self.dir.as_ref().map(|d| d.wait(WATCHED_POLL)) {
            Some(Some(true)) => std::thread::sleep(SETTLE),
            Some(Some(false)) => {}
            // The folder can't be watched any more: looked at now and then instead.
            Some(None) => self.dir = None,
            None => std::thread::sleep(POLL),
        }
    }
}

/// While it's kept, a thread reads one session's transcript.
pub struct Watch {
    stop: Arc<AtomicBool>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Starts reading the transcript of session `id` (where `find` says it is; looked for
/// again while there's none) on a thread of its own: the last part of it at once, then
/// what's added, within a second or so. `post` gets the feed each time it changed. The
/// thread ends soon after the [`Watch`] is dropped.
pub fn watch(
    id: String,
    find: impl Fn() -> Option<PathBuf> + Send + 'static,
    post: impl Fn(Snapshot) + Send + 'static,
) -> Watch {
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    std::thread::spawn(move || {
        crate::os::background_thread();
        let mut reader = Reader::new(id);
        while !stopped.load(Ordering::Relaxed) {
            if let Some(snapshot) = reader.pass(&find) {
                if stopped.load(Ordering::Relaxed) {
                    break;
                }
                post(snapshot);
            }
            reader.wait();
        }
    });
    Watch { stop }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(uuid: &str, at: &str, text: &str) -> String {
        format!(
            r#"{{"type":"user","uuid":"{uuid}","timestamp":"2026-11-11T14:{at}Z","message":{{"role":"user","content":"{text}"}}}}"#
        )
    }

    fn said(id: &str, at: &str, content: &str) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"2026-11-11T14:{at}Z","message":{{"id":"{id}","model":"claude-opus-5-5","content":[{content}]}}}}"#
        )
    }

    fn text(t: &str) -> String {
        format!(r#"{{"type":"text","text":"{t}"}}"#)
    }

    fn call(id: &str, name: &str, input: &str) -> String {
        format!(r#"{{"type":"tool_use","id":"{id}","name":"{name}","input":{input}}}"#)
    }

    fn result(id: &str, content: &str, error: bool) -> String {
        format!(
            r#"{{"type":"user","message":{{"content":[{{"tool_use_id":"{id}","type":"tool_result","content":{content},"is_error":{error}}}]}}}}"#
        )
    }

    fn whats(feed: &Feed) -> Vec<What> {
        feed.entries().map(|e| e.what.clone()).collect()
    }

    fn calling(tool: &str, summary: &str, result: Option<(bool, &str)>) -> What {
        What::Call {
            tool: tool.into(),
            summary: summary.into(),
            result: result.map(|(error, text)| Done { error, text: text.into() }),
        }
    }

    /// Every kind of entry, from lines as Claude Code writes them: a prompt, a reply's
    /// blocks (thinking, text, a call) under one message, results ok and failed.
    #[test]
    fn reads_every_kind_of_entry() {
        let mut f = Feed::default();
        f.line(&prompt("u1", "00:00", "Fix the flaky test"));
        f.line(&said("m1", "00:10", r#"{"type":"thinking","thinking":"hmm"}"#));
        f.line(&said("m1", "00:11", &text("Let me run the tests.")));
        f.line(&said("m1", "00:12", &text("They take a minute.")));
        f.line(&said(
            "m1",
            "00:13",
            &call("t1", "Bash", r#"{"command":"npm test\nnpm run lint","description":"Run"}"#),
        ));
        f.line(&result("t1", r#""1 failing\n\n  login › keeps the session\n  more""#, true));
        f.line(&said("m2", "00:20", &call("t2", "Read", r#"{"file_path":"C:\\p\\src\\a.rs"}"#)));
        f.line(&result("t2", r#"[{"type":"text","text":"     1\tfn main() {}"}]"#, false));
        f.line(&said("m3", "00:21", &call("t3", "Grep", r#"{"pattern":"TODO","path":"src"}"#)));
        f.line(&said("m3", "00:21", &call("t4", "WebFetch", r#"{"url":"https://example.com/a","prompt":"x"}"#)));
        f.line(&said("m3", "00:21", &call("t5", "Agent", r#"{"subagent_type":"Explore","description":"Find it"}"#)));
        f.line(&said("m3", "00:21", &call("t6", "TodoWrite", r#"{"todos":[]}"#)));
        f.line(&said("m3", "00:21", &call("t7", "Edit", r#"{"file_path":"b.rs","old_string":"a","new_string":"b"}"#)));
        f.line(&result("t7", r#""<tool_use_error>File has not been read yet.</tool_use_error>""#, true));
        assert_eq!(
            whats(&f),
            [
                What::Prompt("Fix the flaky test".into()),
                What::Reply("Let me run the tests.\n\nThey take a minute.".into()),
                calling("Bash", "npm test\nnpm run lint", Some((true, "1 failing\nlogin › keeps the session\nmore"))),
                calling("Read", r"C:\p\src\a.rs", Some((false, "1\tfn main() {}"))),
                calling("Grep", "TODO", None),
                calling("WebFetch", "https://example.com/a", None),
                calling("Agent", "Find it", None),
                calling("TodoWrite", "", None),
                calling("Edit", "b.rs", Some((true, "File has not been read yet."))),
            ]
        );
        // Each in order, with its time.
        let numbers: Vec<u64> = f.entries().map(|e| e.seq).collect();
        assert_eq!(numbers, (0..9).collect::<Vec<_>>());
        assert_eq!(f.entries().next().and_then(|e| e.at), Some(1_794_405_600));
        // The newest call without a result, after nothing but calls: waited on.
        let entries = f.snapshot(Found::Read).entries;
        assert_eq!(waiting_call(&entries).map(|e| e.seq), Some(7));
        // A reply after it: it isn't (its result is just missing).
        f.line(&said("m4", "00:30", &text("Done.")));
        assert_eq!(waiting_call(&f.snapshot(Found::Read).entries), None);
        assert_eq!(waiting_call(&[]), None);
    }

    #[test]
    fn summarises_each_tool() {
        let v = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        assert_eq!(summary("PowerShell", &v(r#"{"command":"  Get-ChildItem  "}"#)), "Get-ChildItem");
        assert_eq!(summary("Write", &v(r#"{"file_path":"a.md","content":"x"}"#)), "a.md");
        assert_eq!(summary("NotebookEdit", &v(r#"{"notebook_path":"n.ipynb"}"#)), "n.ipynb");
        assert_eq!(summary("Glob", &v(r#"{"pattern":"**/*.rs"}"#)), "**/*.rs");
        assert_eq!(summary("WebSearch", &v(r#"{"query":"rust"}"#)), "rust");
        assert_eq!(summary("Task", &v(r#"{"subagent_type":"Plan"}"#)), "Plan");
        assert_eq!(summary("Skill", &v(r#"{"skill":"pdf"}"#)), "pdf");
        assert_eq!(summary("Monitor", &v(r#"{"command":"tail -f log"}"#)), "tail -f log");
        // A bidi control shows, so the command reads as it runs.
        assert_eq!(summary("Bash", &v(r#"{"command":"ls \u202e x"}"#)), "ls ⟨U+202E⟩ x");
        let ask = v(r#"{"questions":[{"question":"Which one?","options":[]}]}"#);
        assert_eq!(summary("AskUserQuestion", &ask), "Which one?");
        // Unknown tools, and inputs of the wrong shape: nothing to say.
        assert_eq!(summary("mcp__docs__query", &v(r#"{"q":"x"}"#)), "");
        assert_eq!(summary("Bash", &v(r#"{"command":7}"#)), "");
        assert_eq!(summary("Bash", &Value::Null), "");
        // A long command: kept whole, with its lines, up to SUMMARY_MAX characters; in short,
        // one line.
        let lines = v(r#"{"command":"cd x &&\n  npm test"}"#);
        assert_eq!(summary("Bash", &lines), "cd x &&\n  npm test");
        assert_eq!(summary_line(&summary("Bash", &lines)), "cd x && …");
        let long = format!(r#"{{"command":"{}"}}"#, "ä".repeat(SUMMARY_MAX + 10));
        let s = summary("Bash", &v(&long));
        assert_eq!(s.chars().count(), SUMMARY_MAX);
        assert!(s.ends_with('…'));
        assert_eq!(summary_line(&s).chars().count(), PREVIEW_MAX);
    }

    /// Texts are cut at characters, never inside one; an entry at most TEXT_MAX long.
    #[test]
    fn cuts_every_text_short() {
        assert_eq!(clip("  short  ", 10), "short");
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(clip("äöü ßx", 5), "äöü…", "no space left before the …");
        assert_eq!(clip("x", 0), "…");
        assert_eq!(one_line("a\nb", 10), "a …");
        let mut f = Feed::default();
        let long = "€".repeat(TEXT_MAX * 2);
        f.line(&prompt("u1", "00:00", &long));
        f.line(&said("m1", "00:01", &text(&long)));
        f.line(&said("m1", "00:02", &text("and more")));
        for e in f.entries() {
            let (What::Prompt(t) | What::Reply(t)) = &e.what else { panic!("{e:?}") };
            assert_eq!(t.chars().count(), TEXT_MAX);
            assert!(t.ends_with('…'));
        }
        // A result: its first RESULT_LINES lines, each cut; in short, two, with " …" for more.
        let many: Vec<String> = (0..30).map(|i| if i == 0 { "x".repeat(900) } else { format!("line {i}") }).collect();
        let kept = result_lines(&many.join("\n"));
        assert_eq!(kept.lines().count(), RESULT_LINES);
        assert_eq!(kept.lines().next().map(|l| l.chars().count()), Some(RESULT_LINE_MAX));
        let short = result_preview(&kept);
        assert_eq!(short.lines().count(), 2);
        assert_eq!(short.lines().next().map(|l| l.chars().count()), Some(PREVIEW_LINE_MAX));
        assert_eq!(short.lines().nth(1), Some("line 1 …"));
        assert_eq!(result_preview("one\ntwo"), "one\ntwo");
        assert_eq!(result_preview(""), "");
    }

    /// Long replies are kept whole, and the feed's size is bounded: the oldest go first.
    #[test]
    fn keeps_long_replies_within_the_feeds_size() {
        let mut f = Feed::default();
        let reply = "word ".repeat(1_500);
        f.line(&said("m0", "00:00", &text(&reply)));
        assert_eq!(f.entries().next().map(Entry::full_text), Some(reply.trim().to_string()));
        assert!(!f.earlier);
        let big = "€".repeat(TEXT_MAX);
        let fits = FEED_MAX / big.len();
        for i in 1..=fits + 3 {
            f.line(&said(&format!("m{i}"), "00:01", &text(&big)));
        }
        let s = f.snapshot(Found::Read);
        assert!(s.entries.iter().map(Entry::bytes).sum::<usize>() <= FEED_MAX);
        assert!(s.earlier);
        assert_eq!(s.entries.last().map(|e| e.seq), Some((fits + 3) as u64));
        // One entry alone stays, whatever its size.
        let mut one = Feed::default();
        one.entries.push_back(Entry { seq: 0, at: None, what: What::Reply("x".repeat(FEED_MAX + 1)) });
        one.fit();
        assert_eq!(one.entries.len(), 1);
    }

    #[test]
    fn keeps_the_newest_entries() {
        let mut f = Feed::default();
        f.line(&said("m0", "00:00", &call("t0", "Bash", r#"{"command":"sleep 1"}"#)));
        for i in 1..=ENTRIES_MAX + 20 {
            f.line(&said(&format!("m{i}"), "00:01", &text(&format!("Step {i}"))));
        }
        let s = f.snapshot(Found::Read);
        assert_eq!(s.entries.len(), ENTRIES_MAX);
        assert!(s.earlier);
        assert_eq!(s.entries.last().map(|e| e.seq), Some((ENTRIES_MAX + 20) as u64));
        assert_eq!(s.entries.first().map(|e| &e.what), Some(&What::Reply("Step 21".into())));
        // The dropped call's result comes: nothing to show it on.
        assert!(f.calls.is_empty());
        let before = f.changes();
        f.line(&result("t0", r#""ok""#, false));
        assert_eq!(f.changes(), before);
    }

    /// Claude Code writes earlier lines again: each counts once. Subagents' lines,
    /// its own notes, cut-off lines and other kinds of lines aren't entries.
    #[test]
    fn skips_what_is_not_the_sessions_own_new_words() {
        let mut f = Feed::default();
        f.line(&prompt("u1", "00:00", "Go"));
        f.line(&said("m1", "00:01", &text("On it.")));
        f.line(&said("m1", "00:02", &call("t1", "Bash", r#"{"command":"ls"}"#)));
        f.line(&result("t1", r#""a\nb""#, false));
        let before = whats(&f);
        // Written again.
        f.line(&prompt("u1", "00:00", "Go"));
        f.line(&said("m1", "00:01", &text("On it.")));
        f.line(&said("m1", "00:02", &call("t1", "Bash", r#"{"command":"ls"}"#)));
        f.line(&result("t1", r#""changed""#, true));
        // A subagent's, Claude Code's own note, a system note, a task notification,
        // another session's message, a compaction's summary, a cut-off line.
        f.line(
            &said("s1", "00:03", &text("Sidechain"))
                .replace(r#""type":"assistant","#, r#""type":"assistant","isSidechain":true,"#),
        );
        f.line(&said("m2", "00:04", &text("No response requested.")).replace("claude-opus-5-5", "<synthetic>"));
        f.line(r#"{"type":"system","subtype":"compact_boundary","content":"x"}"#);
        f.line(&prompt("u2", "00:05", "<task-notification>x</task-notification>"));
        f.line(&prompt("u3", "00:05", "Hi").replace(r#""type":"user","#, r#""type":"user","isCompactSummary":true,"#));
        f.line(&prompt("u4", "00:05", "Hi").replace(r#""type":"user","#, r#""type":"user","origin":{"kind":"peer"},"#));
        f.line(said("m3", "00:06", &text("Cut off")).get(..50).unwrap());
        f.line(r#"{"type":"assistant","message":"not an object"}"#);
        f.line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash"}]}}"#);
        f.line(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":7}]}}"#);
        assert_eq!(whats(&f), before);
        // A prompt that quotes a result's type isn't taken for one.
        f.line(&prompt("u5", "00:07", r#"what does \"type\":\"tool_result\" mean"#));
        assert_eq!(whats(&f).last(), Some(&What::Prompt(r#"what does "type":"tool_result" mean"#.into())));
        // Text blocks of another message: a reply of their own.
        f.line(&said("m6", "00:08", &text("First.")));
        f.line(&said("m7", "00:09", &text("Second.")));
        assert_eq!(whats(&f).len(), before.len() + 3);
        // A line from long before the newest one: an earlier one written again.
        f.line(&said("m0", "40:00", &text("Later.")));
        f.line(&said("m8", "00:10", &text("Old, written again")));
        f.line(&prompt("u9", "00:10", "Old too"));
        assert_eq!(whats(&f).last(), Some(&What::Reply("Later.".into())));
    }

    /// Lines come as the file grows: the same feed as from all of them at once.
    #[test]
    fn takes_lines_as_they_come() {
        let lines = [
            prompt("u1", "00:00", "Go"),
            said("m1", "00:01", &text("Running it.")),
            said("m1", "00:02", &call("t1", "Bash", r#"{"command":"npm test"}"#)),
            result("t1", r#""42 passing""#, false),
            said("m2", "00:03", &text("All pass.")),
        ];
        let mut all = Feed::default();
        lines.iter().for_each(|l| all.line(l));
        let mut f = Feed::default();
        let mut changes = vec![f.changes()];
        for l in &lines {
            f.line(l);
            changes.push(f.changes());
        }
        assert_eq!(whats(&f), whats(&all));
        assert!(changes.windows(2).all(|w| w[1] > w[0]), "each line changed it: {changes:?}");
        assert_eq!(
            f.entries().find_map(|e| match &e.what {
                What::Call { result, .. } => result.clone(),
                _ => None,
            }),
            Some(Done { error: false, text: "42 passing".into() })
        );
        let copied: Vec<String> = f.entries().map(Entry::full_text).collect();
        assert_eq!(copied, ["Go", "Running it.", "Bash: npm test\n\n42 passing", "All pass."]);
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trayward-live-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The reader: none there yet, then its lines as the file grows, a line still being
    /// written waits; written anew, read anew; a long file from near its end.
    #[test]
    fn reads_the_transcript_as_it_grows() {
        use std::io::Write;
        let dir = temp("grows");
        let path = dir.join("s.jsonl");
        let find = {
            let path = path.clone();
            move || path.is_file().then(|| path.clone())
        };
        let mut r = Reader::new("s".into());
        let s = r.pass(&find).unwrap();
        assert_eq!((s.found, s.entries.len()), (Found::Missing, 0));
        assert_eq!(r.pass(&find), None, "nothing new");
        std::fs::write(&path, prompt("u1", "00:00", "Go") + "\n" + &said("m1", "00:01", &text("Hal"))).unwrap();
        // Not looked for again yet.
        assert_eq!(r.pass(&find), None);
        r.looked = None;
        let s = r.pass(&find).unwrap();
        assert_eq!((s.found, s.entries.len(), s.earlier), (Found::Read, 1, false));
        let mut file = std::fs::File::options().append(true).open(&path).unwrap();
        file.write_all(b"\n").unwrap();
        let s = r.pass(&find).unwrap();
        assert_eq!(s.entries.last().map(|e| &e.what), Some(&What::Reply("Hal".into())));
        assert_eq!(r.pass(&find), None);
        // Written anew, shorter: read from its start.
        std::fs::write(&path, prompt("u2", "00:02", "Again") + "\n").unwrap();
        let s = r.pass(&find).unwrap();
        assert_eq!(s.entries.iter().map(|e| &e.what).collect::<Vec<_>>(), [&What::Prompt("Again".into())]);
        // A long one: only its end is read, the first line there skipped.
        let filler = said("m9", "00:03", &text(&"x".repeat(900)));
        let mut long = String::new();
        while (long.len() as u64) < START_BYTES + 4096 {
            long.push_str(&filler);
            long.push('\n');
        }
        long.push_str(&said("m10", "00:04", &text("The end.")));
        long.push('\n');
        std::fs::write(dir.join("long.jsonl"), &long).unwrap();
        let mut r = Reader::new("l".into());
        let long_path = dir.join("long.jsonl");
        let s = r.pass(&move || Some(long_path.clone())).unwrap();
        assert!(s.earlier);
        assert_eq!(s.entries.last().map(|e| &e.what), Some(&What::Reply("The end.".into())));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The thread: posts the feed, then what's added; ends once its Watch is dropped.
    #[test]
    fn a_codex_session_is_read_as_one() {
        assert!(valid_id("codex:0199-a") && valid_id("demo_1") && !valid_id("codex:../a") && !valid_id("copilot:a"));
        let dir = temp("codex");
        let path = dir.join("rollout-a.jsonl");
        std::fs::write(&path, "{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"Hi\"}}\n")
            .unwrap();
        let read = |id: &str| Reader::new(id.into()).pass(&|| Some(path.clone())).unwrap().entries.len();
        assert_eq!((read("codex:a"), read("a")), (1, 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_thread_posts_until_it_is_dropped() {
        use std::sync::mpsc;
        let dir = temp("thread");
        let path = dir.join("s.jsonl");
        std::fs::write(&path, prompt("u1", "00:00", "Go") + "\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let found = path.clone();
        let w = watch(
            "s".into(),
            move || Some(found.clone()),
            move |s| {
                let _ = tx.send(s);
            },
        );
        let first = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(first.entries.len(), 1);
        let mut file = std::fs::File::options().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut file, (said("m1", "00:01", &text("Hi")) + "\n").as_bytes()).unwrap();
        drop(file);
        let next = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(next.entries.len(), 2);
        drop(w);
        // It ends: the sender goes with it.
        let start = Instant::now();
        while rx.recv_timeout(Duration::from_secs(5)).is_ok() {
            assert!(start.elapsed() < Duration::from_secs(10));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
