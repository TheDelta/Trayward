//! OpenAI's Codex CLI as a second provider: the limits of the ChatGPT plan it
//! runs on (a 5-hour and a weekly window) and its sessions. Both come from the
//! session files Codex writes, `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`
//! (`CODEX_HOME` moves `~/.codex`): no network, nothing written.
//!
//! Each line is `{"timestamp", "type", "payload"}`. Used here:
//! - `session_meta`: the session's id and folder (first line);
//! - `turn_context`: the model;
//! - `event_msg` `task_started` / `task_complete` / `turn_aborted`: a turn's start and end;
//! - `event_msg` `item_completed` with a `UserMessage`: a prompt (older versions: `user_message`,
//!   and `agent_message` for a reply);
//! - `event_msg` `token_count`: tokens and `rate_limits` (`primary` / `secondary`
//!   with `used_percent`, `window_minutes`, `resets_at`, older versions
//!   `resets_in_seconds`; `plan_type`);
//! - `response_item` `function_call` / `function_call_output`: tool calls.
//!
//! Session files can grow to hundreds of megabytes, so only the start (for
//! the id, folder and first prompt) and the end (for the latest state) are read.
//! Codex doesn't record that it waits for an approval, and Trayward doesn't guess it: a command
//! that takes long, or a wait for one, looks just the same in the file.
//!
//! Codex's own helpers (its automatic reviewer, subagents) write files of their own, naming the
//! session they work for (`parent_thread_id`): not sessions of the user's.

use crate::codex_heard::{Ask, Heard, Says, Told};
use crate::sessions::Status;
use crate::timefmt::parse_rfc3339;
use crate::tracking::codex as hooks;
use crate::usage::Limit;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// What's read from the start and the end of a session file.
const HEAD_BYTES: u64 = 64 * 1024;
const TAIL_BYTES: u64 = 256 * 1024;
/// How far back the end is read when it's one long line (a picture), or the turn began earlier.
const FAR_BYTES: u64 = 16 * 1024 * 1024;
/// How far into a file its first prompt is looked for (a project's instructions come before it).
const TITLE_BYTES: u64 = 1024 * 1024;
/// Limits are taken from session files of the last week.
const LIMITS_DAYS: i64 = 8;
/// How often every day's folder is looked at, however old: a session that goes on
/// for longer than that (left open, or resumed) is in the folder of its first day.
const WALK_EVERY_SECS: i64 = 10 * 60;
/// Sessions are listed when their file changed within a day.
const LIST_SECS: i64 = 24 * 3600;
/// Written to this recently: working.
const WORKING_SECS: i64 = 15;
/// How often it's asked whether a quiet turn's Codex still runs: asking takes the system a while.
const LOOK_EVERY_SECS: i64 = 30;
/// Done this long ago: idle.
const IDLE_AFTER_SECS: i64 = 3600;
/// How long OpenAI keeps a prompt cache after the last request that used it, at least: its
/// default, as Codex asks for no other (older models: typically).
const CACHE_SECS: i64 = 30 * 60;

/// Codex's limits, as of its last use.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Limits {
    pub five_hour: Option<Limit>,
    pub weekly: Option<Limit>,
    /// When Codex reported them (unix seconds).
    pub at: i64,
}

/// A Codex session (Copilot's sessions use it too).
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub id: String,
    pub cwd: String,
    /// The first prompt.
    pub title: String,
    pub status: Status,
    /// Since when it has had this status (unix seconds).
    pub since: i64,
    pub model: Option<String>,
    /// Tokens in the context window after the last step.
    pub context_tokens: u64,
    /// Until when its prompt cache lasts at least (unix seconds; none known: Copilot's).
    pub cache_until: Option<i64>,
    /// What it wrote last in this turn (its end, as long as a push takes; none known: Copilot's).
    pub reply: Option<String>,
}

impl Session {
    /// The seconds its prompt cache still lasts at `now` (unix seconds). None once they're over:
    /// OpenAI may keep it longer and doesn't say, so it isn't shown as expired.
    pub fn cache_left(&self, now: i64) -> Option<i64> {
        self.cache_until.map(|until| until - now).filter(|left| *left > 0)
    }

    /// When its cache runs out, while it waits for the user (needing them, or done): what the
    /// cache warning looks at.
    pub fn waiting_cache(&self) -> Option<i64> {
        self.cache_until.filter(|_| matches!(self.status, Status::NeedsInput | Status::Done))
    }

    /// Folder name of the working directory.
    pub fn project(&self) -> &str {
        let trimmed = self.cwd.trim_end_matches(['\\', '/']);
        trimmed.rsplit(['\\', '/']).next().filter(|s| !s.is_empty()).unwrap_or("—")
    }

    /// What it's about: its title, else its folder.
    pub fn about(&self) -> &str {
        if self.title.is_empty() { &self.cwd } else { &self.title }
    }

    /// Its model and tokens ("GPT-5 · 42k ctx").
    pub fn details(&self) -> String {
        let context =
            (self.context_tokens > 0).then(|| format!("{} ctx", crate::transcripts::tokens(self.context_tokens)));
        self.model.clone().into_iter().chain(context).collect::<Vec<_>>().join(" · ")
    }

    /// Where it goes in a list (as [`crate::sessions::Session::list_place`]).
    pub fn list_place(&self) -> (u8, i64) {
        (self.status.rank(), self.since * 1000)
    }
}

/// Everything read from Codex's files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub limits: Option<Limits>,
    /// The plan, e.g. "Plus" or "Pro".
    pub plan: Option<String>,
    pub sessions: Vec<Session>,
    /// Why asking Codex for its limits failed (see `codex_ask`).
    pub ask_error: Option<String>,
    /// How Trayward's hooks stand in Codex's file.
    pub hooks: crate::tracking::codex::Hooks,
    /// The user answers the approvals of a session that isn't idle, not Codex's own reviewer.
    pub asks: bool,
}

impl Snapshot {
    /// With what Codex answered when asked: its limits when they're the newer ones.
    fn with_asked(mut self, asked: &crate::codex_ask::Asked) -> Snapshot {
        if let Some((limits, plan)) = &asked.answer {
            if self.limits.is_none_or(|l| l.at < limits.at) {
                self.limits = Some(*limits);
                self.plan.clone_from(plan);
            }
        }
        self.ask_error.clone_from(&asked.error);
        self
    }
}

/// Codex's folder, if Codex is used on this PC (the demo's own one in demo mode).
pub fn home() -> Option<PathBuf> {
    let dir = if crate::demo::active() {
        crate::demo::codex_dir()?
    } else if let Some(h) = std::env::var_os("CODEX_HOME").filter(|h| !h.is_empty()) {
        PathBuf::from(h)
    } else {
        crate::os::home()?.join(".codex")
    };
    dir.join("sessions").is_dir().then_some(dir)
}

/// What a session file says, as far as Trayward needs it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Parsed {
    id: Option<String>,
    cwd: Option<String>,
    title: Option<String>,
    model: Option<String>,
    /// Latest rate limits: when, the limits, the plan.
    limits: Option<(i64, Limits, Option<String>)>,
    last_prompt: Option<i64>,
    last_reply: Option<i64>,
    /// A tool call started (unix seconds) that has no result yet.
    open_call: Option<i64>,
    /// Whether a turn runs; none when the file doesn't say (older versions).
    turn: Option<bool>,
    /// When the last turn started (unix seconds), when that was read.
    turn_started: Option<i64>,
    /// One of Codex's own helpers, not a session of the user's.
    helper: bool,
    context_tokens: u64,
    /// The last request that said its tokens (unix seconds).
    last_request: Option<i64>,
    /// Requests go to another provider than OpenAI, whose caches nothing is known of.
    foreign: bool,
    /// Codex's own reviewer answers approvals (`auto_review`), not the user.
    reviewed: Option<bool>,
    /// Its last words since the last prompt.
    reply: Option<String>,
    /// When its latest line was written (unix seconds).
    last_line: Option<i64>,
}

impl Parsed {
    /// When the file was last written, its time being `mtime`. Codex keeps the file open, and Windows
    /// may leave a file's time as it was until it's closed: its latest line says it then.
    fn written(&self, mtime: i64, now: i64) -> i64 {
        mtime.max(self.last_line.unwrap_or(0).min(now))
    }

    /// Who answers approvals now: a turn's own settings, or those just changed.
    fn reviewer(&mut self, settings: &Value) {
        if let Some(who) = settings["approvals_reviewer"].as_str() {
            self.reviewed = Some(who != "user");
        }
    }

    /// Keeps what the agent wrote, its end, cut as Markdown.
    fn says(&mut self, text: Option<&str>) {
        if let Some(text) = text.map(str::trim).filter(|t| !t.is_empty()) {
            self.reply = Some(crate::markdown::cut(text, crate::push::REPLY_MAX));
        }
    }

    /// Keeps from `before`, an earlier reading of the same file, what this one didn't reach.
    fn or(mut self, before: &Parsed) -> Parsed {
        self.title = self.title.or_else(|| before.title.clone());
        self.model = self.model.or_else(|| before.model.clone());
        self.limits = self.limits.or_else(|| before.limits.clone());
        self.last_prompt = self.last_prompt.or(before.last_prompt);
        self.turn = self.turn.or(before.turn);
        if self.last_prompt.is_none() {
            self.reply = self.reply.or_else(|| before.reply.clone());
        }
        self.last_request = self.last_request.or(before.last_request);
        self.reviewed = self.reviewed.or(before.reviewed);
        if before.turn == Some(true) {
            self.turn_started = self.turn_started.or(before.turn_started);
        }
        if self.context_tokens == 0 {
            self.context_tokens = before.context_tokens;
        }
        self.last_line = self.last_line.max(before.last_line);
        self
    }
}

/// Reads Codex's session files, re-reading only those that changed.
#[derive(Default)]
pub struct Reader {
    cache: HashMap<PathBuf, (u64, i64, Parsed)>,
    /// When every day's folder was last looked at (unix seconds).
    walked: Option<i64>,
    /// Quiet turns whose Codex was looked for: the file's time then, when (unix seconds), and
    /// whether it was gone.
    looked: HashMap<PathBuf, (i64, i64, bool)>,
    /// The day folders that had a file in use then or since.
    live_days: std::collections::HashSet<PathBuf>,
    /// What Codex's hooks told.
    heard: Heard,
}

impl Reader {
    pub fn read(&mut self, home: &Path, now: i64) -> Snapshot {
        self.read_with(home, now, crate::os::file_users)
    }

    /// [`Self::read`], with `users` saying which processes have a file open.
    fn read_with(&mut self, home: &Path, now: i64, users: impl Fn(&Path) -> Option<Vec<u32>>) -> Snapshot {
        let all = self.walked.is_none_or(|t| !(0..WALK_EVERY_SECS).contains(&(now - t)));
        let live = &self.live_days;
        let files = recent_files(&home.join("sessions"), now - LIMITS_DAYS * 86_400, |day| all || live.contains(day));
        if all {
            self.walked = Some(now);
        }
        self.live_days = files.iter().filter_map(|(f, _, _)| f.parent().map(Path::to_path_buf)).collect();
        self.cache.retain(|p, _| files.iter().any(|(f, _, _)| f == p));
        self.looked.retain(|p, _| files.iter().any(|(f, _, _)| f == p));
        let mut snap = Snapshot::default();
        let heard = self.heard.all();
        let asks = |id: &str| heard.values().flat_map(|t| &t.asks).any(|a| a.agent.as_deref() == Some(id));
        let mut found = Vec::new();
        // The subagents that asked for an approval, by their ids: their own files say how it went.
        let mut agents: HashMap<String, Parsed> = HashMap::new();
        for (path, len, mtime) in files {
            let Some((parsed, mtime)) = self.parsed(&path, len, mtime) else { continue };
            let mtime = parsed.written(mtime, now);
            if let Some((at, limits, plan)) = &parsed.limits {
                if snap.limits.is_none_or(|l| l.at < *at) {
                    snap.limits = Some(Limits { at: *at, ..*limits });
                    snap.plan.clone_from(plan);
                }
            }
            let asking = parsed.id.clone().filter(|id| parsed.helper && asks(id));
            if now - mtime <= LIST_SECS && (!parsed.helper || asking.is_some()) {
                // A turn that's quiet for a while: Codex may have been closed in the middle of it.
                let quiet = parsed.turn == Some(true) && now - mtime >= WORKING_SECS;
                let closed = quiet && self.closed(&path, mtime, now, &users);
                let parsed = if closed { Parsed { turn: Some(false), ..parsed } } else { parsed };
                if let Some(id) = asking {
                    agents.insert(id, parsed);
                } else if let Some(s) = session(&path, &parsed, mtime, now) {
                    found.push((s, parsed));
                }
            }
        }
        for (mut s, parsed) in found {
            let id = s.id.strip_prefix(crate::codex_stats::ID_PREFIX).unwrap_or_default();
            if let Some(told) = heard.get(id) {
                hear(&mut s, &parsed, told, &agents, now);
            }
            snap.asks |= s.status != Status::Idle && parsed.reviewed != Some(true);
            snap.sessions.push(s);
        }
        snap.sessions.sort_by_key(|s| std::cmp::Reverse(s.since));
        snap
    }
}

impl Reader {
    /// What the session file `path` says (`len` long, changed at `mtime`): read again only when
    /// it changed. One that can't be read now (another program holds it) says what it said before,
    /// if anything, and is read again the next time. With when it was changed, as of that reading.
    fn parsed(&mut self, path: &Path, len: u64, mtime: i64) -> Option<(Parsed, i64)> {
        let before = self.cache.get(path);
        if let Some((_, _, p)) = before.filter(|(l, m, _)| *l == len && *m == mtime) {
            return Some((p.clone(), mtime));
        }
        let first = before.is_none();
        let Ok(mut p) = parse_file(path, len) else { return before.map(|(_, m, p)| (p.clone(), *m)) };
        if let Some((_, _, before)) = before.filter(|(l, _, _)| *l <= len) {
            p = p.or(before);
        }
        // Further back than the end that's read: once, then it's remembered.
        if (p.turn_started.is_none() && (p.turn == Some(true) || p.turn.is_none() && first))
            || (first && p.reviewed.is_none())
        {
            let far = last_turn(path, len);
            (p.turn, p.turn_started) = (p.turn.or(far.turn), p.turn_started.or(far.turn_started));
            p.reviewed = p.reviewed.or(far.reviewed);
        }
        self.cache.insert(path.to_path_buf(), (len, mtime, p.clone()));
        Some((p, mtime))
    }

    /// Whether no process has the session file `path` (changed at `mtime`) open any more.
    fn closed(&mut self, path: &Path, mtime: i64, now: i64, users: impl Fn(&Path) -> Option<Vec<u32>>) -> bool {
        if let Some((m, at, gone)) = self.looked.get(path) {
            if *m == mtime && (*gone || (0..LOOK_EVERY_SECS).contains(&(now - at))) {
                return *gone;
            }
        }
        let gone = users(path).is_some_and(|u| u.is_empty());
        self.looked.insert(path.to_path_buf(), (mtime, now, gone));
        gone
    }
}

/// Session files changed since `since`: path, length and modification time.
/// `look` names the day folders to look into whatever their own age.
fn recent_files(sessions: &Path, since: i64, look: impl Fn(&Path) -> bool) -> Vec<(PathBuf, u64, i64)> {
    let mut out = Vec::new();
    // YYYY/MM/DD: a day's folder changes when a file is added to it, not when one
    // in it grows. Older days are skipped without looking at their files, except
    // the ones `look` names.
    for year in subfolders(sessions) {
        for month in subfolders(&year) {
            for day in subfolders(&month) {
                let Ok(meta) = std::fs::metadata(&day) else { continue };
                if mtime(&meta) >= since - 86_400 || look(&day) {
                    day_files(&day, since, &mut out);
                }
            }
        }
    }
    out
}

/// When a file or folder last changed, as unix seconds (0 if unknown).
fn mtime(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

/// The folders in `p`.
fn subfolders(p: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(p)
        .map(|r| r.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect())
        .unwrap_or_default()
}

/// A day folder's session files changed since `since`, added to `out`.
fn day_files(day: &Path, since: i64, out: &mut Vec<(PathBuf, u64, i64)>) {
    for e in std::fs::read_dir(day).into_iter().flatten().flatten() {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "jsonl") {
            continue;
        }
        if let Some(m) = e.metadata().ok().filter(|m| mtime(m) >= since) {
            out.push((path, m.len(), mtime(&m)));
        }
    }
}

fn parse_file(path: &Path, len: u64) -> std::io::Result<Parsed> {
    let mut p = Parsed::default();
    let mut f = std::fs::File::open(path)?;
    let mut head = Vec::new();
    (&mut f).take(HEAD_BYTES.min(len)).read_to_end(&mut head)?;
    // Long instructions are in the first line: it's read whole, as it says whose session it is.
    if !head.contains(&b'\n') && f.seek(SeekFrom::Start(0)).is_ok() {
        head = crate::codex_stats::first_line(&f)?;
    }
    // The start: the session's id, folder and first prompt.
    for line in complete_lines(&head, false) {
        parse_line(&mut p, line, true);
    }
    // The end: the latest state. (A short file is read whole above.)
    if len > HEAD_BYTES {
        let far = len.saturating_sub(TAIL_BYTES);
        // Reaching back to the start: on from the start's last whole line, so the
        // line across the border is read too. Else from inside some line.
        let head_end = head.iter().rposition(|&b| b == b'\n').map_or(0, |i| i as u64 + 1);
        if p.title.is_none() {
            p.title = title_after(&mut f, head_end, len);
        }
        let (start, cut) = if far <= HEAD_BYTES { (head_end, false) } else { (far, true) };
        let mut tail = part(&mut f, start, len);
        // All one line, longer than that: from further back.
        if cut && complete_lines(&tail, cut).next().is_none() {
            tail = part(&mut f, len.saturating_sub(FAR_BYTES).max(head_end), len);
        }
        // What the start said of a turn is long over.
        p.turn = None;
        p.turn_started = None;
        // So is who answered approvals then.
        p.reviewed = None;
        for line in complete_lines(&tail, cut) {
            parse_line(&mut p, line, false);
        }
    }
    Ok(p)
}

/// The bytes of `f` from `start` to `end`.
fn part(f: &mut std::fs::File, start: u64, end: u64) -> Vec<u8> {
    let mut out = Vec::new();
    if f.seek(SeekFrom::Start(start)).is_ok() {
        let _ = f.take(end.saturating_sub(start)).read_to_end(&mut out);
    }
    out
}

/// When the latest line of the session file `path` was written (unix seconds), as it says itself:
/// the file's own time may be older (see [`Parsed::written`]).
pub(crate) fn last_line_at(path: &Path) -> Option<i64> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    [TAIL_BYTES, FAR_BYTES].into_iter().find_map(|back| {
        let from = len.saturating_sub(back);
        let end = part(&mut f, from, len);
        let line = complete_lines(&end, from > 0).last()?;
        parse_rfc3339(serde_json::from_str::<Value>(line).ok()?["timestamp"].as_str()?)
    })
}

/// What the file (`len` long) says of its last turn and who answers its approvals, unless that's too far back.
fn last_turn(path: &Path, len: u64) -> Parsed {
    let mut p = Parsed::default();
    let Ok(mut f) = std::fs::File::open(path) else { return p };
    let from = len.saturating_sub(FAR_BYTES);
    let end = part(&mut f, from, len);
    let marks = [
        "\"task_started\"",
        "\"task_complete\"",
        "\"turn_aborted\"",
        "\"turn_context\"",
        "\"thread_settings_applied\"",
    ];
    complete_lines(&end, from > 0)
        .filter(|l| marks.iter().any(|m| l.contains(m)))
        .for_each(|l| parse_line(&mut p, l, false));
    p
}

/// The first prompt in the file's part from `start` on, up to [`TITLE_BYTES`].
fn title_after(f: &mut std::fs::File, start: u64, len: u64) -> Option<String> {
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut part = Vec::new();
    let _ = f.take(len.min(TITLE_BYTES).saturating_sub(start)).read_to_end(&mut part);
    let mut p = Parsed::default();
    complete_lines(&part, false).filter(|l| l.contains("\"user_message\"") || l.contains("\"UserMessage\"")).find_map(
        |line| {
            parse_line(&mut p, line, true);
            p.title.take()
        },
    )
}

/// The whole lines in `buf`; a cut-off first line (`skip_first`) and an
/// unfinished last line are left out.
pub(crate) fn complete_lines(buf: &[u8], skip_first: bool) -> impl Iterator<Item = &str> {
    let end = buf.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let whole = buf.get(..end).unwrap_or_default();
    // Cut at the bytes, not the text: a read can start inside a character,
    // which would make the whole buffer invalid UTF-8.
    let start = if skip_first { whole.iter().position(|&b| b == b'\n').map_or(end, |i| i + 1) } else { 0 };
    let lines = whole.get(start..).unwrap_or_default();
    lines.split(|&b| b == b'\n').filter_map(|l| std::str::from_utf8(l).ok()).filter(|l| !l.trim().is_empty())
}

pub(crate) fn parse_line(p: &mut Parsed, line: &str, head: bool) {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    let at = v["timestamp"].as_str().and_then(parse_rfc3339).unwrap_or(0);
    p.last_line = p.last_line.max(Some(at).filter(|at| *at > 0));
    let payload = &v["payload"];
    let text = |key: &str| payload[key].as_str().map(str::to_string);
    match (v["type"].as_str(), payload["type"].as_str()) {
        (Some("session_meta"), _) => {
            p.id = p.id.take().or_else(|| text("id"));
            p.cwd = p.cwd.take().or_else(|| text("cwd"));
            p.foreign |= payload["model_provider"].as_str().is_some_and(|m| m != "openai");
            p.helper |= payload["parent_thread_id"].is_string() || payload["source"]["subagent"].is_object();
        }
        (Some("event_msg"), Some("task_started")) => {
            p.turn = Some(true);
            p.turn_started = Some(at);
            p.open_call = None;
        }
        (Some("event_msg"), Some("task_complete")) => {
            p.turn = Some(false);
            p.last_reply = Some(at);
            p.open_call = None;
            p.says(payload["last_agent_message"].as_str());
        }
        (Some("event_msg"), Some("item_completed")) => {
            // Only while a turn runs, whose start may be further back than what's read.
            p.turn = p.turn.or(Some(true));
            let item = &payload["item"];
            if item["type"] == "UserMessage" {
                if head && p.title.is_none() {
                    let said = item["content"].as_array().and_then(|c| c.iter().find_map(|c| c["text"].as_str()));
                    p.title = said.map(first_line).filter(|l| !l.is_empty());
                }
                p.last_prompt = Some(at);
                p.reply = None;
            } else if item["type"] == "AgentMessage" {
                let said = item["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str());
                p.says(Some(&said.collect::<Vec<_>>().join("\n\n")));
            }
        }
        (Some("turn_context"), _) => {
            p.model = text("model").or(p.model.take());
            p.reviewer(payload);
            if p.cwd.is_none() {
                p.cwd = text("cwd");
            }
        }
        (Some("event_msg"), Some("thread_settings_applied")) => p.reviewer(&payload["thread_settings"]),
        (Some("event_msg"), Some("user_message")) => {
            if head && p.title.is_none() {
                p.title = text("message").map(|m| first_line(&m));
            }
            p.last_prompt = Some(at);
            p.open_call = None;
            p.reply = None;
        }
        (Some("event_msg"), Some("agent_message")) => {
            p.says(payload["message"].as_str());
            p.last_reply = Some(at);
            p.open_call = None;
        }
        (Some("event_msg"), Some("turn_aborted")) => {
            p.turn = Some(false);
            p.last_reply = Some(at);
            p.open_call = None;
        }
        (Some("event_msg"), Some("token_count")) => {
            if let Some(t) = payload["info"]["last_token_usage"]["input_tokens"].as_u64() {
                p.context_tokens = t;
                p.last_request = Some(at);
            }
            if let Some(l) = rate_limits(&payload["rate_limits"], at) {
                let plan = payload["rate_limits"]["plan_type"].as_str().filter(|s| !s.is_empty()).map(plan_name);
                p.limits = Some((at, l, plan));
            }
        }
        (Some("response_item"), Some("function_call" | "custom_tool_call" | "local_shell_call")) => {
            p.open_call = Some(at);
            // What it said before a call wasn't its answer yet: the turn goes on.
            p.last_reply = None;
        }
        (Some("response_item"), Some("function_call_output" | "custom_tool_call_output")) => {
            p.open_call = None;
            p.last_reply = None;
        }
        (Some("response_item"), Some("message")) if payload["role"] == "assistant" => {
            p.last_reply = Some(at);
            p.open_call = None;
        }
        _ => {}
    }
}

/// The 5-hour and the weekly window from a `rate_limits` object.
fn rate_limits(v: &Value, at: i64) -> Option<Limits> {
    let window = |key: &str| {
        let w = &v[key];
        let used = w["used_percent"].as_f64()?.clamp(0.0, 100.0);
        let resets_at = w["resets_at"]
            .as_i64()
            .or_else(|| w["resets_in_seconds"].as_i64().and_then(|s| at.checked_add(s)))
            .filter(|t| *t > 0);
        Some(Window { limit: Limit { used, resets_at }, minutes: w["window_minutes"].as_i64() })
    };
    limits_of(window("primary"), window("secondary"))
}

/// A limit as Codex tells it, and how long its window is.
pub(crate) struct Window {
    pub limit: Limit,
    pub minutes: Option<i64>,
}

/// Which of Codex's two windows is the 5-hour and which the weekly one: their length says so,
/// else `primary` is the 5-hour one. A plan may have only one of them.
pub(crate) fn limits_of(primary: Option<Window>, secondary: Option<Window>) -> Option<Limits> {
    let mut limits = Limits::default();
    for (window, fallback_weekly) in [(primary, false), (secondary, true)] {
        let Some(w) = window else { continue };
        if w.minutes.map_or(fallback_weekly, |m| m > 10 * 60) {
            limits.weekly = Some(w.limit);
        } else {
            limits.five_hour = Some(w.limit);
        }
    }
    (limits.weekly.is_some() || limits.five_hour.is_some()).then_some(limits)
}

/// "plus" → "Plus"; the three Pro plans as OpenAI sells them: Pro 100, 200 and 500.
pub(crate) fn plan_name(t: &str) -> String {
    match t {
        "prolite" => "Pro 100".to_string(),
        "pro" => "Pro 200".to_string(),
        "promax" => "Pro 500".to_string(),
        _ => capitalized(t),
    }
}

/// "business" → "Business".
pub(crate) fn capitalized(t: &str) -> String {
    let mut c = t.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

pub(crate) fn first_line(s: &str) -> String {
    let line = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    let mut out: String = line.chars().take(120).collect();
    if line.chars().count() > 120 {
        out.push('…');
    }
    out
}

pub(crate) fn session(path: &Path, p: &Parsed, mtime: i64, now: i64) -> Option<Session> {
    // The id is the session's; else the file name's end (a UUID).
    let id = p.id.clone().or_else(|| {
        let stem = path.file_stem()?.to_string_lossy().to_string();
        Some(stem.get(stem.len().saturating_sub(36)..)?.to_string())
    })?;
    let idle = now - mtime;
    let replied = p.last_reply.is_some_and(|r| p.last_prompt.is_none_or(|q| r >= q));
    let works = match p.turn {
        // It says so itself; a turn quiet for an hour isn't followed any further.
        Some(runs) => runs && idle < IDLE_AFTER_SECS,
        // Older versions: written to just now, or a tool at work.
        None => p.last_prompt.is_some() && (idle < WORKING_SECS || p.open_call.is_some() && idle < IDLE_AFTER_SECS),
    };
    let (status, since) = if works {
        (Status::Working, p.turn_started.or(p.last_prompt).unwrap_or(mtime))
    } else if replied && idle < IDLE_AFTER_SECS {
        (Status::Done, mtime)
    } else {
        (Status::Idle, mtime)
    };
    Some(Session {
        id: format!("{}{id}", crate::codex_stats::ID_PREFIX),
        cwd: p.cwd.clone().unwrap_or_default(),
        title: p.title.clone().unwrap_or_default(),
        status,
        since,
        model: p.model.clone(),
        context_tokens: p.context_tokens,
        cache_until: p.last_request.filter(|_| !p.foreign).map(|at| at + CACHE_SECS),
        reply: p.reply.clone(),
    })
}

/// How long after an approval was asked for the request that asked may still say its tokens
/// (seconds): a later one means it was answered.
const ASKED_SECS: i64 = 5;
/// How long a hook's word counts that the file doesn't say too (seconds).
const TOLD_SECS: i64 = 30;

/// Whether `ask` still waits for the user. `file`: what the file of whoever asked says (the session's,
/// or the subagent's own); `reviewed`: whether Codex's reviewer answers in the session.
fn waits(ask: &Ask, file: Option<&Parsed>, reviewed: Option<bool>, now: i64) -> bool {
    let at = ask.at();
    // Codex runs this hook whoever answers: only the user is waited for.
    if file.and_then(|p| p.reviewed).or(reviewed) == Some(true) {
        return false;
    }
    let after = |t: Option<i64>, at: i64| t.is_some_and(|t| t > at);
    match file {
        Some(p) => p.turn != Some(false) && !after(p.last_prompt, at) && !after(p.last_request, at + ASKED_SECS),
        None => now < at + TOLD_SECS,
    }
}

/// What the hooks told of a session beyond its file `p`. `agents`: the files of its subagents that
/// asked for an approval.
fn hear(s: &mut Session, p: &Parsed, told: &Told, agents: &HashMap<String, Parsed>, now: i64) {
    let file = |ask: &Ask| ask.agent.as_ref().map_or(Some(p), |id| agents.get(id));
    if let Some(at) = told.asks.iter().filter(|a| waits(a, file(a), p.reviewed, now)).map(Ask::at).min() {
        (s.status, s.since) = (Status::NeedsInput, at);
        return;
    }
    let Some((says, at)) = told.last().filter(|(_, at)| (*at..at + TOLD_SECS).contains(&now)) else { return };
    let after = |t: Option<i64>, at: i64| t.is_some_and(|t| t > at);
    let status = match says {
        Says::Works => (s.status != Status::Working && !after(p.last_reply, at - 1)).then_some(Status::Working),
        Says::Ends => {
            let on = after(p.last_prompt, at) || after(p.last_request, at);
            (s.status == Status::Working && !on).then_some(Status::Done)
        }
    };
    if let Some(status) = status {
        (s.status, s.since) = (status, at);
    }
}

/// The process that runs the session `id` (as [`Session::id`] has it), and when it started: Codex
/// keeps the session's file, and its lock in `thread-writer-locks`, open while it does. Asks the
/// system, so not on the UI thread.
pub fn process_of(home: &Path, id: &str) -> Option<(u32, Option<u64>)> {
    process_with(home, id, crate::os::file_users)
}

/// [`process_of`], with `users` saying which processes have a file open.
fn process_with(home: &Path, id: &str, users: impl Fn(&Path) -> Option<Vec<u32>>) -> Option<(u32, Option<u64>)> {
    let id = id.strip_prefix(crate::codex_stats::ID_PREFIX)?;
    // An id only, as it becomes part of a file's name.
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    let lock = home.join("thread-writer-locks").join(format!("{id}.lock"));
    let holder = |p: &Path| users(p).into_iter().flatten().find(|pid| *pid != std::process::id());
    let pid = holder(&lock).or_else(|| {
        let ending = format!("{id}.jsonl");
        let files = recent_files(&home.join("sessions"), 0, |_| true).into_iter().map(|(p, _, _)| p);
        files.filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&ending))).find_map(|p| holder(&p))
    })?;
    Some((pid, crate::os::process_start_time(pid)))
}

/// Reads Codex's files every few seconds on its own thread and posts a
/// [`Snapshot`] to `send` when something changed. Looks only while `on`; `ask` says whether
/// Codex itself is asked for its limits too; `heard` has what Codex's hooks told, which run
/// `program`.
pub fn spawn(
    send: impl Fn(Snapshot) + Send + 'static,
    on: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ask: crate::codex_ask::Ask,
    heard: Heard,
    program: Option<String>,
) {
    let asked = crate::codex_ask::spawn(ask);
    std::thread::spawn(move || {
        crate::os::background_thread();
        let mut reader = Reader { heard: heard.clone(), ..Reader::default() };
        let mut last: Option<Snapshot> = None;
        let mut repaired = false;
        loop {
            let snap = if on.load(std::sync::atomic::Ordering::Relaxed) {
                home().map(|h| {
                    if let Some(program) = program.as_deref().filter(|_| !std::mem::replace(&mut repaired, true)) {
                        hooks::repair(&h, program);
                    }
                    let asked = asked.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                    let mut snap = reader.read(&h, crate::os::now_ms() / 1000).with_asked(&asked);
                    snap.hooks = program.as_deref().map(|p| hooks::current(&h, p)).unwrap_or_default();
                    // One that told something runs, whatever Codex's settings look like.
                    let runs = program.as_deref().is_some_and(|p| heard.runs(p));
                    snap.hooks.trusted |= snap.hooks.state == crate::tracking::State::On && runs;
                    snap
                })
            } else {
                None
            };
            let snap = snap.unwrap_or_default();
            if last.as_ref() != Some(&snap) {
                last = Some(snap.clone());
                send(snap);
            }
            heard.wait(std::time::Duration::from_secs(3));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_last_reply_of_the_turn() {
        let mut p = Parsed::default();
        let mut event = |payload: &str| {
            parse_line(&mut p, &format!(r#"{{"type":"event_msg","payload":{payload}}}"#), false);
            p.reply.clone()
        };
        assert_eq!(event(r#"{"type":"agent_message","message":" Older "}"#).as_deref(), Some("Older"));
        let item = |kind: &str, text: &str| {
            format!(r#"{{"type":"item_completed","item":{{"type":"{kind}","content":[{{"text":"{text}"}}]}}}}"#)
        };
        assert_eq!(event(&item("UserMessage", "Go on")), None, "nothing said in this turn yet");
        assert_eq!(event(&item("AgentMessage", "Looking.")).as_deref(), Some("Looking."));
        assert_eq!(event(r#"{"type":"task_complete"}"#).as_deref(), Some("Looking."));
        assert_eq!(event(r#"{"type":"task_complete","last_agent_message":"Done."}"#).as_deref(), Some("Done."));
        assert_eq!(event(r#"{"type":"user_message","message":"Next"}"#), None);
        // Read on from where the part before ended: its words stay until the next prompt.
        let before = Parsed { reply: Some("Done.".into()), ..Parsed::default() };
        assert_eq!(Parsed::default().or(&before).reply.as_deref(), Some("Done."));
        assert_eq!(Parsed { last_prompt: Some(1), ..Parsed::default() }.or(&before).reply, None);
    }

    #[test]
    fn a_hook_says_what_the_file_does_not() {
        const AT: i64 = 1_800_000_000;
        let none = HashMap::new();
        let told = |event: &str, agent: Option<&str>| {
            let heard = Heard::default();
            heard.tell(&crate::hook::HookMessage {
                event: event.into(),
                session_id: "a".into(),
                at_ms: AT * 1000,
                agent_id: agent.map(str::to_string),
                ..Default::default()
            });
            heard.all()["a"].clone()
        };
        let heard = |p: &Parsed, status: Status, told: &Told, agents: &HashMap<String, Parsed>, now: i64| {
            let mut s = session(Path::new("a.jsonl"), &Parsed { id: Some("a".into()), ..p.clone() }, AT, AT).unwrap();
            (s.status, s.since) = (status, AT - 100);
            hear(&mut s, p, told, agents, now);
            (s.status, s.since == AT)
        };
        let says = |p: &Parsed, status: Status, event: &str, now: i64| heard(p, status, &told(event, None), &none, now);
        let (works, needs) = ((Status::Working, false), (Status::NeedsInput, true));
        let turn = Parsed { turn: Some(true), last_request: Some(AT + 2), ..Parsed::default() };
        let asks = |p: Parsed| says(&p, Status::Working, "PermissionRequest", AT + 4_000);
        assert_eq!(asks(turn.clone()), needs, "until it's answered");
        assert_eq!(asks(Parsed { reviewed: Some(false), ..turn.clone() }), needs);
        assert_eq!(asks(Parsed { reviewed: Some(true), ..turn.clone() }), works, "Codex's reviewer answers");
        assert_eq!(asks(Parsed { last_request: Some(AT + 6), ..turn.clone() }), works, "answered: it went on");
        assert_eq!(asks(Parsed { last_prompt: Some(AT + 1), ..turn.clone() }), works);
        assert_eq!(asks(Parsed { turn: Some(false), ..turn.clone() }), works, "its turn ended, or Codex did");
        // A subagent's: its own file says how it went, and who answers there.
        let sub = |p: Option<Parsed>, now: i64| {
            let agents = p.map(|p| ("b".to_string(), p)).into_iter().collect();
            let ended = Parsed { turn: Some(false), last_request: Some(AT + 60), ..Parsed::default() };
            heard(&ended, Status::Done, &told("PermissionRequest", Some("b")), &agents, now).0
        };
        assert_eq!(sub(Some(turn.clone()), AT + 400), Status::NeedsInput, "its session's turn is over");
        assert_eq!(sub(Some(Parsed { last_request: Some(AT + 6), ..turn.clone() }), AT + 7), Status::Done);
        assert_eq!(sub(Some(Parsed { reviewed: Some(true), ..turn.clone() }), AT + 1), Status::Done);
        assert_eq!((sub(None, AT + 1), sub(None, AT + 60)), (Status::NeedsInput, Status::Done));
        let works_on = heard(&turn, Status::Done, &told("PostToolUse", Some("b")), &none, AT + 1);
        assert_eq!(works_on, (Status::Done, false), "a subagent at work doesn't wake its session");
        // A prompt shows at once, unless the file has a later reply; not for long on its word alone.
        let done = Parsed { turn: Some(false), last_reply: Some(AT - 60), ..Parsed::default() };
        assert_eq!(says(&done, Status::Done, "UserPromptSubmit", AT + 1), (Status::Working, true));
        assert_eq!(says(&done, Status::Done, "UserPromptSubmit", AT + 60), (Status::Done, false));
        let later = Parsed { last_reply: Some(AT), ..done };
        assert_eq!(says(&later, Status::Done, "UserPromptSubmit", AT + 1), (Status::Done, false));
        // The turn's end, unless it goes on (another hook can have it do so).
        let end = |p: &Parsed, now: i64| says(p, Status::Working, "Stop", now);
        let ended = Parsed { last_request: Some(AT - 1), ..turn.clone() };
        assert_eq!(end(&ended, AT + 1), (Status::Done, true));
        assert_eq!((end(&ended, AT + 60), end(&turn, AT + 3)), (works, works));
        // Who answers is in a turn's settings, and in those just changed.
        let mut p = Parsed::default();
        parse_line(&mut p, r#"{"type":"turn_context","payload":{"approvals_reviewer":"auto_review"}}"#, false);
        assert_eq!(p.reviewed, Some(true));
        let user = r#"{"type":"event_msg","payload":{"type":"thread_settings_applied","thread_settings":{"approvals_reviewer":"user"}}}"#;
        parse_line(&mut p, user, false);
        assert_eq!((p.reviewed, Parsed::default().or(&p).reviewed), (Some(false), Some(false)));
    }

    /// Without `CODEX_HOME`, Codex's folder is `.codex` in the home folder, and only
    /// when Codex was used there.
    #[test]
    fn looks_in_the_home_folder() {
        if std::env::var_os("CODEX_HOME").is_none() {
            assert!(home().is_none_or(|d| d.ends_with(".codex") && d.join("sessions").is_dir()));
        }
    }

    const META: &str = r#"{"timestamp":"2026-11-12T10:00:00.000Z","type":"session_meta","payload":{"id":"0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b","timestamp":"2026-11-12T10:00:00.000Z","cwd":"C:\\work\\shop","originator":"codex_cli_rs","cli_version":"0.63.0"}}"#;

    fn line(at: &str, kind: &str, payload: &str) -> String {
        format!(r#"{{"timestamp":"2026-11-12T{at}.000Z","type":"{kind}","payload":{payload}}}"#)
    }

    /// Who answers approvals is what the file says last, not what its start said; a subagent that
    /// asks is found by its own file.
    #[test]
    fn reads_who_answers_and_subagents_that_ask() {
        use serde_json::json;
        let (home, dir) = test_home("asks");
        let now = crate::os::now_ms() / 1000;
        let at = crate::timefmt::rfc3339(now - 60);
        let line = |kind: &str, payload: Value| json!({"timestamp": at, "type": kind, "payload": payload}).to_string();
        let started = line("event_msg", json!({"type": "task_started", "turn_id": "u"}));
        let settings = |who: &str| line("turn_context", json!({"approvals_reviewer": who}));
        // Longer than what's read of its start and its end.
        let filler = vec![line("other", json!({"x": "y".repeat(1000)})); 3000].join("\n");
        let long = [
            line("session_meta", json!({"id": "a", "cwd": "/p"})),
            settings("auto_review"),
            settings("user"),
            started.clone(),
            filler,
        ];
        std::fs::write(dir.join("rollout-a.jsonl"), long.join("\n") + "\n").unwrap();
        let sub = [line("session_meta", json!({"id": "b", "cwd": "/p", "parent_thread_id": "a"})), started];
        std::fs::write(dir.join("rollout-b.jsonl"), sub.join("\n") + "\n").unwrap();
        let heard = Heard::default();
        let mut reader = Reader { heard: heard.clone(), ..Reader::default() };
        let mut status = || {
            let Snapshot { sessions, asks, .. } = reader.read(&home, now);
            assert_eq!(sessions.len(), 1, "a subagent isn't a session of the user's");
            assert!(asks, "its user answers");
            sessions[0].status
        };
        assert_eq!(status(), Status::Working);
        let tell = |event: &str| {
            heard.tell(&crate::hook::HookMessage {
                event: event.into(),
                session_id: "a".into(),
                agent_id: Some("b".into()),
                at_ms: (now - 50) * 1000,
                ..Default::default()
            });
        };
        tell("PermissionRequest");
        assert_eq!(status(), Status::NeedsInput);
        tell("PostToolUse");
        assert_eq!(status(), Status::Working);
        assert_eq!(reader.cache.values().find(|c| c.2.id.as_deref() == Some("a")).unwrap().2.reviewed, Some(false));
        let _ = std::fs::remove_dir_all(home);
    }

    fn parse(lines: &[String]) -> Parsed {
        let mut p = Parsed::default();
        let mut all = vec![META.to_string()];
        all.extend_from_slice(lines);
        for l in &all {
            parse_line(&mut p, l, true);
        }
        p
    }

    /// Codex's answer counts while it's newer than what its files say.
    #[test]
    fn the_newer_limits_count() {
        let limits = |used: f64, at: i64| Limits { weekly: Some(Limit { used, resets_at: None }), five_hour: None, at };
        let snap = |l: Option<Limits>| Snapshot { limits: l, plan: Some("Plus".into()), ..Snapshot::default() };
        let asked = crate::codex_ask::Asked {
            answer: Some((limits(7.0, 100), Some("Pro 100".into()))),
            error: Some("codex: offline".into()),
        };
        let used = |s: &Snapshot| (s.limits.unwrap().weekly.unwrap().used, s.plan.clone().unwrap());
        assert_eq!(used(&snap(Some(limits(3.0, 50))).with_asked(&asked)), (7.0, "Pro 100".into()));
        assert_eq!(used(&snap(None).with_asked(&asked)), (7.0, "Pro 100".into()));
        assert_eq!(used(&snap(Some(limits(9.0, 150))).with_asked(&asked)), (9.0, "Plus".into()));
        assert_eq!(snap(None).with_asked(&asked).ask_error.as_deref(), Some("codex: offline"));
        assert_eq!(snap(None).with_asked(&Default::default()), snap(None));
    }

    /// Pro has no 5-hour limit: its weekly one comes as `primary`, and nothing as `secondary`.
    #[test]
    fn reads_a_plan_with_only_a_weekly_limit() {
        let p = parse(&[line(
            "10:05:00",
            "event_msg",
            r#"{"type":"token_count","rate_limits":{"primary":{"used_percent":2.0,"window_minutes":10080,"resets_at":1799346008},"secondary":null,"plan_type":"prolite"}}"#,
        )]);
        let (_, l, plan) = p.limits.unwrap();
        assert_eq!((l.weekly.unwrap().used, l.five_hour), (2.0, None));
        assert_eq!(plan.as_deref(), Some("Pro 100"));
        let names = ["pro", "promax", "plus", "go"].map(plan_name);
        assert_eq!(names, ["Pro 200", "Pro 500", "Plus", "Go"]);
    }

    #[test]
    fn reads_limits_and_plan() {
        let p = parse(&[line(
            "10:05:00",
            "event_msg",
            r#"{"type":"token_count","info":{"last_token_usage":{"input_tokens":51234}},"rate_limits":{"primary":{"used_percent":12.5,"window_minutes":300,"resets_at":1794500000},"secondary":{"used_percent":30.0,"window_minutes":10080,"resets_in_seconds":3600},"plan_type":"plus"}}"#,
        )]);
        let (at, l, plan) = p.limits.clone().unwrap();
        assert_eq!(l.five_hour.unwrap().used, 12.5);
        assert_eq!(l.five_hour.unwrap().resets_at, Some(1_794_500_000));
        // Older versions: seconds from the record's time.
        assert_eq!(l.weekly.unwrap().resets_at, Some(at + 3600));
        assert_eq!(plan.as_deref(), Some("Plus"));
        assert_eq!(p.context_tokens, 51_234);
        // Its cache lasts half an hour from its last request; with another provider's model
        // nothing is known of it.
        let asked = p.last_request.unwrap();
        let mut s = session(Path::new("a.jsonl"), &p, asked, asked).unwrap();
        assert_eq!((s.cache_left(asked + 60), s.cache_left(asked + 1800)), (Some(1740), None));
        for (status, waits) in
            [(Status::NeedsInput, true), (Status::Done, true), (Status::Working, false), (Status::Idle, false)]
        {
            s.status = status;
            assert_eq!(s.waiting_cache().is_some(), waits, "{status:?}");
        }
        let foreign = r#"{"type":"session_meta","payload":{"id":"x","model_provider":"azure"}}"#;
        let mut other = Parsed { last_request: Some(asked), ..Parsed::default() };
        parse_line(&mut other, foreign, true);
        assert_eq!(session(Path::new("a.jsonl"), &other, asked, asked).unwrap().cache_until, None);
        assert_eq!(p.cwd.as_deref(), Some("C:\\work\\shop"));
    }

    #[test]
    fn tells_the_status() {
        let prompt = line("10:01:00", "event_msg", r#"{"type":"user_message","message":"Fix the login test\nmore"}"#);
        let call = line(
            "10:01:05",
            "response_item",
            r#"{"type":"function_call","name":"shell","arguments":"{}","call_id":"c1"}"#,
        );
        let reply = line("10:02:00", "event_msg", r#"{"type":"agent_message","message":"Done."}"#);
        let path = Path::new("rollout-2026-11-12T10-00-00-0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b.jsonl");
        let t = parse_rfc3339("2026-11-12T10:02:00Z").unwrap();

        let p = parse(std::slice::from_ref(&prompt));
        assert_eq!(p.title.as_deref(), Some("Fix the login test"));
        assert_eq!(session(path, &p, t, t + 5).unwrap().status, Status::Working);

        // A tool that takes its time: at work, not waiting for the user.
        let p = parse(&[prompt.clone(), call.clone()]);
        assert_eq!(session(path, &p, t, t + 60).unwrap().status, Status::Working);

        // It said something, ran a tool, and thinks about the result: not done yet.
        let says = line("10:01:03", "event_msg", r#"{"type":"agent_message","message":"I'll run the tests."}"#);
        let output =
            line("10:01:20", "response_item", r#"{"type":"function_call_output","call_id":"c1","output":"ok"}"#);
        let mut lines = vec![prompt.clone(), says, call, output];
        assert_ne!(session(path, &parse(&lines), t, t + 60).unwrap().status, Status::Done);
        lines.push(reply.clone());
        assert_eq!(session(path, &parse(&lines), t, t + 60).unwrap().status, Status::Done);

        let p = parse(&[prompt, reply]);
        let s = session(path, &p, t, t + 60).unwrap();
        assert_eq!(s.status, Status::Done);
        assert_eq!(s.id, "codex:0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b");
        assert_eq!(s.project(), "shop");
        assert_eq!(session(path, &p, t, t + 2 * 3600).unwrap().status, Status::Idle);
    }

    /// A turn as Codex 0.180 writes it: its start, the prompt, a tool call; `done`: and its end.
    fn turn(done: bool) -> Vec<String> {
        let mut lines = vec![
            line("10:01:00", "event_msg", r#"{"type":"task_started","turn_id":"t1"}"#),
            line(
                "10:01:01",
                "event_msg",
                r#"{"type":"item_completed","item":{"type":"UserMessage","id":"i1","content":[{"type":"text","text":"Fix the login test\nmore"}]}}"#,
            ),
            line("10:01:05", "response_item", r#"{"type":"custom_tool_call","name":"exec","call_id":"c1"}"#),
        ];
        if done {
            lines.push(line("10:02:00", "event_msg", r#"{"type":"task_complete","turn_id":"t1"}"#));
        }
        lines
    }

    /// Codex says itself when a turn starts and ends: a long command isn't a wait for the user.
    #[test]
    fn follows_the_turns_codex_records() {
        let path = Path::new("short.jsonl");
        let start = parse_rfc3339("2026-11-12T10:01:00Z").unwrap();
        let p = parse(&turn(false));
        assert_eq!(p.title.as_deref(), Some("Fix the login test"));
        for quiet in [1, 31, 61, 1200] {
            let s = session(path, &p, start + 5, start + 5 + quiet).unwrap();
            assert_eq!((s.status, s.since), (Status::Working, start), "{quiet} s");
        }
        assert_eq!(session(path, &p, start, start + IDLE_AFTER_SECS).unwrap().status, Status::Idle);
        // Done at once, though the file was written to just now.
        let p = parse(&turn(true));
        assert_eq!(session(path, &p, start + 60, start + 61).unwrap().status, Status::Done);
        // A turn whose start is further back than what's read.
        let mut p = Parsed::default();
        parse_line(
            &mut p,
            &line("10:05:00", "event_msg", r#"{"type":"item_completed","item":{"type":"Reasoning"}}"#),
            false,
        );
        assert_eq!(p.turn, Some(true));
    }

    /// A folder of its own for a test, with one day's folder in it.
    fn test_home(name: &str) -> (PathBuf, PathBuf) {
        let home = std::env::temp_dir().join(format!("trayward-codex-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let day = home.join("sessions").join("2026").join("11").join("12");
        std::fs::create_dir_all(&day).unwrap();
        (home, day)
    }

    fn real_now() -> i64 {
        std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
    }

    /// Codex closed in the middle of a turn: nobody has the file open any more.
    #[test]
    fn a_turn_ends_with_its_codex() {
        let (home, day) = test_home("closed");
        let text = std::iter::once(META.to_string()).chain(turn(false)).collect::<Vec<_>>().join("\n") + "\n";
        std::fs::write(day.join("rollout-a.jsonl"), text).unwrap();
        let now = real_now() + 60;
        let status = |users: Option<Vec<u32>>| {
            Reader::default().read_with(&home, now, |_| users.clone()).sessions.first().map(|s| s.status)
        };
        assert_eq!(status(Some(vec![7])), Some(Status::Working));
        assert_eq!(status(None), Some(Status::Working), "not known: as the file says");
        assert_eq!(status(Some(Vec::new())), Some(Status::Idle));
        // Asked again only after a while.
        let asked = std::cell::Cell::new(0);
        let mut reader = Reader::default();
        for t in [0, 3, 6, LOOK_EVERY_SECS] {
            reader.read_with(&home, now + t, |_| {
                asked.set(asked.get() + 1);
                Some(vec![7])
            });
        }
        assert_eq!(asked.get(), 2);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Windows may leave the time of a file Codex keeps open as it was: its lines say it's written to.
    #[test]
    fn works_while_the_files_time_stands_still() {
        let (home, day) = test_home("frozen");
        let path = day.join("rollout-a.jsonl");
        let text = std::iter::once(META.to_string()).chain(turn(false)).collect::<Vec<_>>().join("\n") + "\n";
        std::fs::write(&path, text).unwrap();
        let last = last_line_at(&path).unwrap();
        let old = UNIX_EPOCH + std::time::Duration::from_secs((last - 20 * 3600) as u64);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        let status = |now: i64| {
            let snap = Reader::default().read_with(&home, now, |_| Some(vec![7]));
            snap.sessions.first().map(|s| s.status)
        };
        assert_eq!(status(last + 60), Some(Status::Working));
        // Nothing written for hours, by its lines too.
        assert_eq!(status(last + 2 * 3600), Some(Status::Idle));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The automatic reviewer's file is no session of the user's, but its limits count.
    #[test]
    fn leaves_the_helpers_out() {
        let (home, day) = test_home("helper");
        let meta = line(
            "10:00:00",
            "session_meta",
            r#"{"id":"h1","session_id":"s1","parent_thread_id":"s1","cwd":"C:\\work\\shop","source":{"subagent":{"other":"guardian"}}}"#,
        );
        let limits = line(
            "10:01:00",
            "event_msg",
            r#"{"type":"token_count","rate_limits":{"primary":{"used_percent":5.0},"plan_type":"plus"}}"#,
        );
        std::fs::write(day.join("rollout-h.jsonl"), format!("{meta}\n{limits}\n")).unwrap();
        let snap = Reader::default().read_with(&home, real_now(), |_| None);
        assert!(snap.sessions.is_empty() && snap.limits.is_some());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Instructions longer than the start that's read: whose session it is counts all the same.
    #[test]
    fn reads_a_long_first_line_whole() {
        let (home, day) = test_home("long-first");
        let long = "x".repeat(HEAD_BYTES as usize + 5_000);
        let meta = |id: &str, parent: &str| {
            let text = format!(r#"{{"id":"{id}","cwd":"C:\\work\\shop"{parent},"base_instructions":"{long}"}}"#);
            line("10:00:00", "session_meta", &text)
        };
        for filler in [1, 200_000] {
            let rest = "{}\n".repeat(filler);
            std::fs::write(day.join("rollout-s1.jsonl"), format!("{}\n{rest}", meta("s1", ""))).unwrap();
            let helper = meta("h1", r#","parent_thread_id":"s1""#);
            std::fs::write(day.join("rollout-h1.jsonl"), format!("{helper}\n{rest}")).unwrap();
            let snap = Reader::default().read_with(&home, real_now(), |_| None);
            let ids: Vec<&str> = snap.sessions.iter().map(|s| s.id.as_str()).collect();
            assert_eq!(ids, ["codex:s1"]);
            assert_eq!(snap.sessions[0].cwd, "C:\\work\\shop");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Held by another program when it's first seen: no session of its own, and read once it's free.
    #[cfg(windows)]
    #[test]
    fn reads_a_held_file_later() {
        use std::os::windows::fs::OpenOptionsExt;
        let (home, day) = test_home("held");
        let path = day.join("rollout-s1.jsonl");
        std::fs::write(&path, line("10:00:00", "session_meta", r#"{"id":"s1","cwd":"C:\\work\\shop"}"#) + "\n")
            .unwrap();
        let mut reader = Reader::default();
        let mut listed = || reader.read_with(&home, real_now(), |_| None).sessions;
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        assert!(listed().is_empty());
        drop(lock);
        // (Last changed a minute ago.)
        let write = |at: std::time::SystemTime| {
            std::fs::OpenOptions::new().append(true).open(&path).unwrap().set_modified(at).unwrap();
        };
        write(std::time::SystemTime::now() - std::time::Duration::from_secs(60));
        let before = listed();
        assert_eq!(before.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["codex:s1"]);
        // Changed and held again: as it was read, its time too.
        write(std::time::SystemTime::now());
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        assert_eq!(listed()[0].since, before[0].since);
        drop(lock);
        assert!(listed()[0].since > before[0].since);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Long lines (pictures) between the turn's start and the end, and at the end.
    #[test]
    fn finds_a_turn_behind_long_lines() {
        let (home, day) = test_home("long");
        let picture = line(
            "10:03:00",
            "response_item",
            &format!(r#"{{"type":"custom_tool_call_output","output":"{}"}}"#, "x".repeat(TAIL_BYTES as usize * 2)),
        );
        let step = line("10:04:00", "event_msg", r#"{"type":"item_completed","item":{"type":"Reasoning"}}"#);
        let mut lines = vec![META.to_string()];
        lines.extend(turn(false));
        lines.push(picture.clone());
        let path = day.join("rollout-a.jsonl");
        let mut reader = Reader::default();
        let mut working = |lines: &[String]| {
            std::fs::write(&path, lines.join("\n") + "\n").unwrap();
            let s = reader.read_with(&home, real_now() + 60, |_| None).sessions.remove(0);
            assert_eq!((s.status, s.title.as_str()), (Status::Working, "Fix the login test"));
            assert_eq!(Some(s.since), parse_rfc3339("2026-11-12T10:01:00Z"));
        };
        working(&lines);
        lines.push(step);
        working(&lines);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn finds_the_process_that_runs_a_session() {
        let (home, day) = test_home("process");
        std::fs::write(day.join("rollout-2026-11-12T10-00-00-0199a1b2.jsonl"), "").unwrap();
        let me = std::process::id();
        let by = |ending: &'static str| {
            move |p: &Path| Some(if p.to_string_lossy().ends_with(ending) { vec![me, 4_000_000_001] } else { vec![] })
        };
        let pid = |id: &str, ending| process_with(&home, id, by(ending)).map(|(pid, _)| pid);
        assert_eq!(pid("codex:0199a1b2", "0199a1b2.lock"), Some(4_000_000_001));
        assert_eq!(pid("codex:0199a1b2", "0199a1b2.jsonl"), Some(4_000_000_001));
        assert_eq!(pid("codex:0199ffff", "0199a1b2.jsonl"), None);
        // Nothing that isn't an id becomes part of a path.
        assert_eq!(pid("codex:..\\0199a1b2", "lock"), None);
        assert_eq!(pid("copilot:0199a1b2", "lock"), None);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn reads_a_codex_folder() {
        let home = std::env::temp_dir().join(format!("trayward-codex-test-{}", std::process::id()));
        let day = home.join("sessions").join("2026").join("11").join("12");
        std::fs::create_dir_all(&day).unwrap();
        let now = parse_rfc3339("2026-11-12T10:10:00Z").unwrap();
        // A big file: its start and its end are read, not the middle.
        let filler = line("10:03:00", "event_msg", r#"{"type":"agent_reasoning","text":"thinking …"}"#);
        let mut big = vec![
            META.to_string(),
            line("10:01:00", "event_msg", r#"{"type":"user_message","message":"Refactor the API"}"#),
        ];
        big.extend(std::iter::repeat_n(filler, 2000));
        big.push(line(
            "10:05:00",
            "event_msg",
            r#"{"type":"token_count","rate_limits":{"primary":{"used_percent":22.0,"window_minutes":300,"resets_at":1794500000},"secondary":{"used_percent":55.0,"window_minutes":10080,"resets_at":1794900000},"plan_type":"pro"}}"#,
        ));
        big.push(line("10:06:00", "event_msg", r#"{"type":"agent_message","message":"Done."}"#));
        let path = day.join("rollout-2026-11-12T10-00-00-0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b.jsonl");
        std::fs::write(&path, big.join("\n") + "\n").unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > HEAD_BYTES + TAIL_BYTES / 2);
        let modified = std::time::UNIX_EPOCH + std::time::Duration::from_secs((now - 240) as u64);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();

        let mut reader = Reader::default();
        let snap = reader.read(&home, now);
        let limits = snap.limits.unwrap();
        assert_eq!(limits.five_hour.unwrap().used, 22.0);
        assert_eq!(limits.weekly.unwrap().used, 55.0);
        assert_eq!(snap.plan.as_deref(), Some("Pro 200"));
        assert_eq!(snap.sessions.len(), 1);
        let s = &snap.sessions[0];
        assert_eq!((s.status, s.title.as_str(), s.project()), (Status::Done, "Refactor the API", "shop"));
        // Unchanged files come from the cache: the same result.
        assert_eq!(reader.read(&home, now), snap);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn follows_a_session_in_an_old_days_folder() {
        let home = std::env::temp_dir().join(format!("trayward-codex-old-{}", std::process::id()));
        let day = home.join("sessions").join("2026").join("10").join("01");
        std::fs::create_dir_all(&day).unwrap();
        // The folder is from now; seen from a month later, it's an old day's. The
        // session in it is still written to then.
        let real_now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
        let now = real_now + 30 * 86_400;
        let path = day.join("rollout-2026-10-01T10-00-00-0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b.jsonl");
        let reply = line("10:06:00", "event_msg", r#"{"type":"agent_message","message":"Done."}"#);
        std::fs::write(&path, format!("{META}\n{reply}\n")).unwrap();
        let modified = UNIX_EPOCH + std::time::Duration::from_secs((now - 100) as u64);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();

        let sessions = home.join("sessions");
        assert!(recent_files(&sessions, now - LIMITS_DAYS * 86_400, |_| false).is_empty());
        // The first pass looks at every day, the next ones at this one again.
        let mut reader = Reader::default();
        assert_eq!(reader.read(&home, now).sessions.len(), 1);
        assert_eq!(reader.read(&home, now + 5).sessions.len(), 1);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A project's long instructions come before the first prompt, which is still the title.
    #[test]
    fn finds_a_first_prompt_far_into_the_file() {
        let home = std::env::temp_dir().join(format!("trayward-codex-title-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let long = "Follow the rules. ".repeat(6000);
        let instructions = line(
            "10:00:01",
            "response_item",
            &format!(r#"{{"type":"message","role":"user","content":[{{"type":"input_text","text":"{long}"}}]}}"#),
        );
        let prompt =
            |text: &str| line("10:01:00", "event_msg", &format!(r#"{{"type":"user_message","message":"{text}"}}"#));
        let path = home.join("rollout.jsonl");
        let text =
            [META.to_string(), instructions, prompt("Refactor the API"), prompt("And the docs")].join("\n") + "\n";
        assert!(text.len() as u64 > HEAD_BYTES);
        std::fs::write(&path, &text).unwrap();
        let p = parse_file(&path, text.len() as u64).unwrap();
        assert_eq!(p.title.as_deref(), Some("Refactor the API"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn reads_the_line_across_the_starts_border() {
        let home = std::env::temp_dir().join(format!("trayward-codex-border-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let filler = line("10:03:00", "event_msg", r#"{"type":"agent_reasoning","text":"thinking …"}"#);
        let mut text = format!(
            "{META}\n{}\n",
            line("10:01:00", "event_msg", r#"{"type":"user_message","message":"Refactor the API"}"#)
        );
        while text.len() + filler.len() + 1 < HEAD_BYTES as usize - 10 {
            text += &filler;
            text.push('\n');
        }
        // The reply begins before the first 64 KB end, and ends after.
        text += &line("10:06:00", "event_msg", r#"{"type":"agent_message","message":"Done."}"#);
        text.push('\n');
        assert!(text.len() as u64 > HEAD_BYTES);
        let path = home.join("rollout.jsonl");
        std::fs::write(&path, &text).unwrap();
        let p = parse_file(&path, text.len() as u64).unwrap();
        assert!(p.last_reply.is_some() && p.last_reply > p.last_prompt);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn skips_cut_off_lines() {
        let buf = b"{\"cut\": 1}\n{\"a\":1}\n{\"b\":";
        assert_eq!(complete_lines(buf, true).collect::<Vec<_>>(), ["{\"a\":1}"]);
        assert_eq!(complete_lines(buf, false).count(), 2);
        // A read that starts inside a character ("ü" is two bytes) still gives the lines after it.
        let cut = &"ü\"}\n{\"a\":\"ö\"}\n".as_bytes()[1..];
        assert_eq!(complete_lines(cut, true).collect::<Vec<_>>(), ["{\"a\":\"ö\"}"]);
    }

    #[test]
    fn reads_every_kind_of_step() {
        // No session_meta (cut off): the folder comes from the turn's context.
        let mut p = Parsed::default();
        parse_line(&mut p, &line("10:00:00", "turn_context", r#"{"cwd":"C:\\work\\api","model":"gpt-6-codex"}"#), true);
        assert_eq!((p.cwd.as_deref(), p.model.as_deref()), (Some("C:\\work\\api"), Some("gpt-6-codex")));
        // A later context without a model keeps the one before, and the folder stays.
        parse_line(&mut p, &line("10:00:01", "turn_context", r#"{"cwd":"C:\\elsewhere"}"#), true);
        assert_eq!((p.cwd.as_deref(), p.model.as_deref()), (Some("C:\\work\\api"), Some("gpt-6-codex")));
        // A prompt read from the end of the file isn't the title.
        parse_line(&mut p, &line("10:01:00", "event_msg", r#"{"type":"user_message","message":"later"}"#), false);
        assert_eq!((p.title.as_deref(), p.last_prompt), (None, parse_rfc3339("2026-11-12T10:01:00Z")));
        let step = |p: &mut Parsed, kind: &str, payload: &str| parse_line(p, &line("10:02:00", kind, payload), true);
        step(&mut p, "response_item", r#"{"type":"local_shell_call"}"#);
        assert!(p.open_call.is_some());
        step(&mut p, "response_item", r#"{"type":"custom_tool_call_output"}"#);
        assert!(p.open_call.is_none());
        step(&mut p, "response_item", r#"{"type":"custom_tool_call"}"#);
        step(&mut p, "event_msg", r#"{"type":"turn_aborted"}"#);
        assert!(p.open_call.is_none() && p.last_reply.is_some());
        let mut q = Parsed::default();
        step(&mut q, "response_item", r#"{"type":"message","role":"user"}"#);
        assert_eq!(q.last_reply, None);
        step(&mut q, "response_item", r#"{"type":"message","role":"assistant"}"#);
        assert!(q.last_reply.is_some());
        // Limits without a percentage aren't limits.
        step(&mut q, "event_msg", r#"{"type":"token_count","rate_limits":{"primary":{"window_minutes":300}}}"#);
        assert_eq!(q.limits, None);
        // A long first prompt is cut.
        let long = "x".repeat(130);
        assert_eq!(first_line(&long).chars().count(), 121);
        assert!(first_line(&long).ends_with('…'));
        assert_eq!(first_line("\n  \n  second  "), "second");
        assert_eq!(plan_name(""), "");
    }

    #[test]
    fn a_session_without_its_id_takes_the_files() {
        let p = Parsed { cwd: Some("C:\\work\\shop\\".into()), ..Parsed::default() };
        let path = Path::new("rollout-2026-11-12T10-00-00-0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b.jsonl");
        let s = session(path, &p, 100, 100 + 2 * IDLE_AFTER_SECS).unwrap();
        assert_eq!(
            (s.id.as_str(), s.status, s.project()),
            ("codex:0199a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b", Status::Idle, "shop")
        );
        // A short name: all of it.
        assert_eq!(session(Path::new("short.jsonl"), &p, 0, 0).unwrap().id, "codex:short");
        let none = Session { cwd: String::new(), ..s };
        assert_eq!(none.project(), "—");
    }

    #[test]
    fn takes_the_newest_limits_of_all_files() {
        let home = std::env::temp_dir().join(format!("trayward-codex-limits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let day = home.join("sessions").join("2026").join("11").join("12");
        std::fs::create_dir_all(&day).unwrap();
        let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
        let limits = |at: &str, used: f64, plan: &str| {
            line(
                at,
                "event_msg",
                &format!(
                    r#"{{"type":"token_count","rate_limits":{{"primary":{{"used_percent":{used}}},"plan_type":"{plan}"}}}}"#
                ),
            )
        };
        let write = |name: &str, lines: &[String], changed: i64| {
            let path = day.join(name);
            std::fs::write(&path, lines.join("\n") + "\n").unwrap();
            let time = UNIX_EPOCH + std::time::Duration::from_secs(changed as u64);
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        };
        write("rollout-a.jsonl", &[META.to_string(), limits("10:05:00", 20.0, "plus")], now - 2 * 86_400);
        write("rollout-b.jsonl", &[META.to_string(), limits("10:01:00", 10.0, "pro")], now - 60);
        // Too old for the limits, and not a session file.
        write("rollout-c.jsonl", &[META.to_string(), limits("11:00:00", 90.0, "team")], now - 30 * 86_400);
        std::fs::write(day.join("notes.txt"), "x").unwrap();
        let snap = Reader::default().read(&home, now);
        // The file changed two days ago has the newer reading; only the recent one is listed.
        assert_eq!(
            (snap.limits.and_then(|l| l.five_hour).map(|l| l.used), snap.plan.as_deref()),
            (Some(20.0), Some("Plus"))
        );
        assert_eq!(snap.sessions.len(), 1);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn looks_only_while_on() {
        let (tx, rx) = std::sync::mpsc::channel();
        let off = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        spawn(move |s| drop(tx.send(s)), off, crate::codex_ask::Ask::default(), Heard::default(), None);
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(), Snapshot::default());
    }
}
