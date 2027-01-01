//! Statistics from session transcripts: per session, for any period over all
//! sessions, and how much disk space Claude Code's files take.
//!
//! Transcripts are large (tool results are stored in full), so lines are
//! filtered by cheap substring checks first and only the small ones that
//! matter are parsed. Every reply, prompt and tool call is kept with its time,
//! so any period can be summed up exactly. Results are cached per file and
//! only appended lines are read again, so reopening the statistics is quick.
//! With kept statistics (`keep`), a session's numbers are also on disk, with
//! how far its transcript was read: a later run goes on from there instead of
//! reading everything again (`session_stats`). Folder sizes are cached for a
//! few minutes.
//!
//! The transcript format is internal to Claude Code; unexpected lines are
//! skipped.

use crate::provider::Provider;
use crate::registry::Source;
use crate::transcripts::token_count;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const HOUR: i64 = 3600;
pub const DAY: i64 = 86_400;
const WEEK: i64 = 7 * DAY;

/// What transcripts are counted by: raised with every change that makes a
/// transcript count differently (a fix, or something new that's read from it).
/// Kept statistics say which number made them; ones from another number are
/// made again from their transcript, as long as it exists.
pub const PARSER: u32 = 4;

/// A pause in activity this long ends a turn.
const TURN_PAUSE: i64 = 30 * 60;
/// In the statistics, what's kept of a session is written again once this much
/// of its transcripts is new (`keep` brings every session up to date itself,
/// every few hours): how much a later run reads at most to catch up.
const KEEP_AFTER: u64 = 4 << 20;
/// Longest text kept for a tool call's detail and error.
const DETAIL_CHARS: usize = 200;
const ERROR_CHARS: usize = 300;
/// Tool results larger than this aren't parsed for their error text.
const MAX_RESULT_LINE: usize = 2 << 20;

// Claude Code's tools, then Copilot's and Codex's.
const EDIT_TOOLS: &[&str] =
    &["Edit", "Write", "MultiEdit", "NotebookEdit", "edit", "create", "str_replace_editor", crate::codex_stats::PATCH];
const SHELL_TOOLS: &[&str] = &["Bash", "PowerShell", "bash", "powershell", "shell"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The part of `cache_write` kept for an hour (billed higher than 5 minutes).
    pub cache_write_1h: u64,
    pub output: u64,
    pub thinking: u64,
}

/// API prices of a model in dollars per million tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Price {
    input: f64,
    output: f64,
    cache_read: f64,
}

/// First-party API prices by model id prefix (most specific first). Cache
/// writes cost 1.25x input for 5 minutes and 2x for an hour.
const PRICES: &[(&str, Price)] = &[
    ("fable-5-2", Price { input: 8.0, output: 40.0, cache_read: 0.20 }),
    ("mythos-5-2", Price { input: 8.0, output: 40.0, cache_read: 0.20 }),
    ("fable-5-1", Price { input: 10.0, output: 50.0, cache_read: 0.25 }),
    ("mythos-5-1", Price { input: 10.0, output: 50.0, cache_read: 0.25 }),
    ("fable-5", Price { input: 10.0, output: 50.0, cache_read: 1.0 }),
    ("mythos-5", Price { input: 10.0, output: 50.0, cache_read: 1.0 }),
    ("opus-5-5", Price { input: 4.0, output: 20.0, cache_read: 0.20 }),
    ("opus-5", Price { input: 5.0, output: 25.0, cache_read: 0.50 }),
    ("opus-4-8", Price { input: 5.0, output: 25.0, cache_read: 0.50 }),
    ("opus-4-7", Price { input: 5.0, output: 25.0, cache_read: 0.50 }),
    ("opus-4-6", Price { input: 5.0, output: 25.0, cache_read: 0.50 }),
    ("opus-4-5", Price { input: 5.0, output: 25.0, cache_read: 0.50 }),
    ("opus-4", Price { input: 15.0, output: 75.0, cache_read: 1.50 }),
    ("opus-3", Price { input: 15.0, output: 75.0, cache_read: 1.50 }),
    ("sonnet-5-5", Price { input: 2.0, output: 10.0, cache_read: 0.10 }),
    ("sonnet-5", Price { input: 2.0, output: 10.0, cache_read: 0.20 }),
    ("sonnet-4", Price { input: 3.0, output: 15.0, cache_read: 0.30 }),
    ("sonnet-3", Price { input: 3.0, output: 15.0, cache_read: 0.30 }),
    ("haiku-5-5", Price { input: 0.10, output: 0.50, cache_read: 0.01 }),
    ("haiku-4-5", Price { input: 1.0, output: 5.0, cache_read: 0.10 }),
    ("haiku-3-5", Price { input: 0.80, output: 4.0, cache_read: 0.08 }),
    ("haiku-3", Price { input: 0.25, output: 1.25, cache_read: 0.03 }),
];

/// OpenAI's API prices (the standard ones, https://developers.openai.com/api/docs/pricing) by
/// model id, without its `gpt-`. Cache writes cost 1.25x input.
const OPENAI: &[(&str, Price)] = &[
    ("6.3-astra", Price { input: 8.0, output: 40.0, cache_read: 0.40 }),
    ("6.2-astra", Price { input: 8.0, output: 40.0, cache_read: 0.40 }),
    ("6-astra", Price { input: 10.0, output: 50.0, cache_read: 1.0 }),
    ("6.2-sol", Price { input: 2.0, output: 10.0, cache_read: 0.10 }),
    ("6.1-sol", Price { input: 2.0, output: 10.0, cache_read: 0.10 }),
    ("6-sol", Price { input: 2.0, output: 10.0, cache_read: 0.20 }),
    ("6.1-terra", Price { input: 1.0, output: 5.0, cache_read: 0.05 }),
    ("6-luna", Price { input: 0.10, output: 0.50, cache_read: 0.01 }),
    ("5.6-sol", Price { input: 5.0, output: 30.0, cache_read: 0.50 }),
    ("5.6-terra", Price { input: 2.0, output: 12.0, cache_read: 0.20 }),
    ("5.6-luna", Price { input: 0.20, output: 1.20, cache_read: 0.02 }),
    ("5.5", Price { input: 5.0, output: 30.0, cache_read: 0.50 }),
    ("5.4-mini", Price { input: 0.75, output: 4.50, cache_read: 0.075 }),
    ("5.4-nano", Price { input: 0.20, output: 1.25, cache_read: 0.02 }),
    ("5.4", Price { input: 2.50, output: 15.0, cache_read: 0.25 }),
    ("5.3", Price { input: 1.75, output: 14.0, cache_read: 0.175 }),
    ("5.2", Price { input: 1.75, output: 14.0, cache_read: 0.175 }),
    ("5.1", Price { input: 1.25, output: 10.0, cache_read: 0.125 }),
];

/// The prices of the OpenAI model `id` (without `gpt-`): the model itself, its version for
/// Codex or one of a date. Others of its family (`-pro`, `-law`) have prices of their own.
fn openai_price(id: &str) -> Option<&'static Price> {
    let same =
        |rest: &str| rest.is_empty() || rest == "-codex" || rest.strip_prefix("-20").is_some_and(|d| d.len() >= 8);
    OPENAI.iter().find(|(known, _)| id.strip_prefix(known).is_some_and(same)).map(|(_, p)| p)
}

/// A model id with its family first, the order the prices go by: the ids of
/// Claude 3 have the version first (`3-7-sonnet-20250219` is `sonnet-3-7-…`
/// here); newer ones stay as they are.
fn family_first(id: &str) -> std::borrow::Cow<'_, str> {
    if !id.starts_with(|c: char| c.is_ascii_digit()) {
        return id.into();
    }
    let parts: Vec<&str> = id.split('-').collect();
    let versions = parts.iter().take_while(|p| p.len() <= 2 && p.bytes().all(|b| b.is_ascii_digit())).count();
    if versions == 0 || versions >= parts.len() {
        return id.into();
    }
    let (first, rest) = parts.split_at(versions);
    let mut out: Vec<&str> = rest.iter().take(1).chain(first).copied().collect();
    out.extend(rest.iter().skip(1));
    out.join("-").into()
}

/// What a reply of `model` would cost at API prices, in dollars.
pub fn cost(model: &str, t: &Tokens) -> f64 {
    if let Some(id) = model.strip_prefix("gpt-") {
        let Some(p) = openai_price(id) else { return 0.0 };
        // A request of over 272k tokens costs twice as much to read and half as much again to write.
        let (read, write) = if t.context() > 272_000 { (2.0, 1.5) } else { (1.0, 1.0) };
        let input =
            t.input as f64 * p.input + t.cache_write as f64 * p.input * 1.25 + t.cache_read as f64 * p.cache_read;
        return (input * read + t.output as f64 * p.output * write) / 1e6;
    }
    let id = family_first(model.strip_prefix("claude-").unwrap_or(model));
    let Some((_, p)) = PRICES.iter().find(|(prefix, _)| id.starts_with(prefix)) else { return 0.0 };
    // Haiku 5.5 costs five times as much for prompts over 100k tokens.
    let scale = if id.starts_with("haiku-5-5") && t.context() > 100_000 { 5.0 } else { 1.0 };
    let short_writes = t.cache_write.saturating_sub(t.cache_write_1h);
    (t.input as f64 * p.input
        + short_writes as f64 * p.input * 1.25
        + t.cache_write_1h as f64 * p.input * 2.0
        + t.cache_read as f64 * p.cache_read
        + t.output as f64 * p.output)
        * scale
        / 1e6
}

/// Dollars in a short form: `$0.42`, `$12.30`, `$1.2k`.
pub fn dollars(d: f64) -> String {
    match d {
        d if d >= 10_000.0 => format!("${:.0}k", d / 1000.0),
        d if d >= 1000.0 => format!("${:.1}k", d / 1000.0),
        d if d >= 100.0 => format!("${d:.0}"),
        d => format!("${d:.2}"),
    }
}

impl Tokens {
    pub fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
        self.cache_write_1h += o.cache_write_1h;
        self.output += o.output;
        self.thinking += o.thinking;
    }

    /// The whole prompt sent with a reply.
    pub fn context(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }

    /// Share of input tokens served from the prompt cache.
    pub fn cache_hit(&self) -> Option<f64> {
        let all = self.context();
        (all > 0).then_some(self.cache_read as f64 / all as f64)
    }
}

/// One reply of Claude.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reply {
    pub at: i64,
    /// Index into [`Stats::models`].
    pub model: Option<u16>,
    pub tokens: Tokens,
    pub web: u32,
}

/// One tool call.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Call {
    pub at: i64,
    pub tool: String,
    /// What it worked on: the command, path, pattern, URL…, shortened.
    pub detail: String,
    /// The file it read or changed.
    pub path: Option<String>,
    /// Lines written and replaced by edits.
    pub added: u32,
    pub removed: u32,
    /// The error it returned, shortened.
    pub error: Option<String>,
}

impl Call {
    pub fn edits(&self) -> bool {
        EDIT_TOOLS.contains(&self.tool.as_str())
    }

    pub fn shell(&self) -> bool {
        SHELL_TOOLS.contains(&self.tool.as_str())
    }

    pub fn agent(&self) -> bool {
        matches!(self.tool.as_str(), "Agent" | "Task")
    }

    pub fn commit(&self) -> bool {
        self.shell() && self.detail.contains("git commit")
    }

    /// A web search or fetch run by Claude Code (rather than on the server).
    pub fn web(&self) -> bool {
        matches!(self.tool.as_str(), "WebSearch" | "WebFetch" | crate::codex_stats::WEB_SEARCH)
    }

    /// What kind of failure this is, so that repeated ones group together:
    /// the program (or tool) and the error's first telling line, with
    /// numbers and paths left out. `None` if the call didn't fail.
    pub fn signature(&self) -> Option<String> {
        let e = self.error.as_deref().filter(|_| !self.declined())?;
        let lines: Vec<&str> = e.split(" ↵ ").map(str::trim).filter(|l| !l.is_empty()).collect();
        let line = match lines.iter().position(|l| l.starts_with("Traceback")) {
            // Python names the error at the end.
            Some(_) => lines.last().copied().unwrap_or(""),
            None => lines.iter().find(|l| !l.starts_with("Exit code")).or(lines.first()).copied().unwrap_or(""),
        };
        let words: Vec<String> = line
            .split_whitespace()
            .map(|w| {
                if w.len() > 3 && (w.contains('\\') || w.contains('/')) {
                    "…".to_string()
                } else {
                    let mut out = String::new();
                    for ch in w.chars() {
                        let ch = if ch.is_ascii_digit() { '#' } else { ch };
                        if !(ch == '#' && out.ends_with('#')) {
                            out.push(ch);
                        }
                    }
                    out
                }
            })
            .collect();
        let text = shorten(&words.join(" "), 90);
        // The last program of a command line is the likely culprit; earlier
        // ones tend to be set-up (changing folders, loading tools).
        let who = if self.shell() { programs(&self.detail).pop() } else { None };
        Some(format!("{}: {text}", who.unwrap_or_else(|| self.tool.clone())))
    }

    /// Declined by the user or blocked by a permission check rather than failed.
    pub fn declined(&self) -> bool {
        self.error.as_deref().is_some_and(|e| {
            e == crate::codex_stats::DECLINED
                || e.starts_with("The user doesn't want to proceed")
                || e.starts_with("[Request interrupted")
                || (e.starts_with("Permission for this") && e.contains("denied"))
        })
    }
}

/// A prompt and when it was sent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prompt {
    pub at: i64,
    /// Its start, shortened.
    pub text: String,
}

/// One turn: a prompt and how long Claude worked on it (until its last reply
/// or tool call before the next prompt). Includes time spent waiting for you
/// to answer a question or permission prompt in between.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    pub at: i64,
    pub secs: i64,
    pub prompt: String,
}

/// What one transcript tells. Saved as is for kept statistics (`keep`), which
/// can't be made again once the transcript is gone: this struct and the ones in
/// it take a missing field as its default, so a later version's new field
/// doesn't make the files of today unreadable. What reading the transcript on
/// needs (the last four fields) is saved with it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub first_prompt: Option<String>,
    pub first_at: Option<i64>,
    pub last_at: Option<i64>,
    pub prompts: Vec<Prompt>,
    pub replies: Vec<Reply>,
    pub models: Vec<String>,
    pub calls: Vec<Call>,
    pub compactions: Vec<i64>,
    /// What the session loaded: skills, MCP servers, instructions, memory.
    pub setup: crate::setup::Setup,
    /// Replies, tool calls and prompts already counted (see
    /// `transcripts::once_key`): lines can be written again later in the file.
    #[serde(skip_serializing_if = "HashSet::is_empty")]
    pub(crate) counted: HashSet<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    custom_title: bool,
    /// Tool call ids to their index in `calls`, to attach errors.
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub(crate) open: HashMap<String, usize>,
    /// In a fork's transcript, until its first prompt: the reply before it is
    /// the one of the session that started the fork, counted there.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    fork_head: bool,
    /// In a Codex session's file: what was read so far. (What's kept has none of Codex's.)
    #[serde(skip)]
    pub(crate) codex: crate::codex_stats::Reading,
}

/// Sums over a time window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub prompts: u32,
    pub replies: u32,
    pub tool_calls: u32,
    pub errors: u32,
    pub declined: u32,
    pub agents: u32,
    pub web: u32,
    pub compactions: u32,
    pub tokens: Tokens,
    /// Output tokens written by subagents.
    pub agent_output: u64,
    pub added: u64,
    pub removed: u64,
    pub commits: u32,
    pub files_changed: u32,
    pub files_read: u32,
    /// What it would have cost at API prices (dollars), Claude's own replies.
    pub cost: f64,
    /// The same for subagents.
    pub agent_cost: f64,
    /// How long each turn took (seconds).
    pub turns: Vec<i64>,
}

impl Summary {
    pub fn add(&mut self, o: &Summary) {
        self.prompts += o.prompts;
        self.replies += o.replies;
        self.tool_calls += o.tool_calls;
        self.errors += o.errors;
        self.declined += o.declined;
        self.agents += o.agents;
        self.web += o.web;
        self.compactions += o.compactions;
        self.tokens.add(&o.tokens);
        self.agent_output += o.agent_output;
        self.added += o.added;
        self.removed += o.removed;
        self.commits += o.commits;
        self.files_changed += o.files_changed;
        self.files_read += o.files_read;
        self.cost += o.cost;
        self.agent_cost += o.agent_cost;
        self.turns.extend_from_slice(&o.turns);
    }

    /// Everything at API prices, including subagents.
    pub fn total_cost(&self) -> f64 {
        self.cost + self.agent_cost
    }

    /// Time Claude spent on turns (seconds).
    pub fn working_secs(&self) -> i64 {
        self.turns.iter().sum()
    }

    /// The middle turn length (seconds).
    pub fn median_turn(&self) -> Option<i64> {
        let mut t = self.turns.clone();
        t.sort_unstable();
        t.get(t.len() / 2).copied()
    }

    pub fn longest_turn(&self) -> Option<i64> {
        self.turns.iter().max().copied()
    }

    /// Everything written, including subagents.
    pub fn output(&self) -> u64 {
        self.tokens.output + self.agent_output
    }
}

pub(crate) fn shorten(s: &str, max: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max + 8));
    let mut n = 0;
    for (i, line) in s.trim().lines().enumerate() {
        if i > 0 {
            out.push_str(" ↵ ");
        }
        for ch in line.chars() {
            if n >= max {
                out.push('…');
                return out;
            }
            out.push(if ch.is_control() { ' ' } else { ch });
            n += 1;
        }
    }
    out
}

/// The detail and the error of a call, as long as they're kept.
pub(crate) fn detail_text(s: &str) -> String {
    shorten(s, DETAIL_CHARS)
}

pub(crate) fn error_text(s: &str) -> String {
    shorten(s, ERROR_CHARS)
}

fn lines(s: &str) -> u32 {
    if s.is_empty() { 0 } else { s.lines().count() as u32 }
}

/// A call's detail, file and changed lines, from the tool's input.
fn describe(name: &str, input: &Value) -> (String, Option<String>, u32, u32) {
    let s = |k: &str| input[k].as_str().filter(|v| !v.is_empty());
    let path = s("file_path").or(s("notebook_path")).map(str::to_string);
    let (added, removed) = match name {
        "Edit" => (lines(s("new_string").unwrap_or("")), lines(s("old_string").unwrap_or(""))),
        "Write" => (lines(s("content").unwrap_or("")), 0),
        "NotebookEdit" => (lines(s("new_source").unwrap_or("")), 0),
        "MultiEdit" => input["edits"].as_array().into_iter().flatten().fold((0, 0), |(a, r), e| {
            (a + lines(e["new_string"].as_str().unwrap_or("")), r + lines(e["old_string"].as_str().unwrap_or("")))
        }),
        _ => (0, 0),
    };
    let detail = match name {
        "Agent" | "Task" => match (s("subagent_type"), s("description")) {
            (Some(t), Some(d)) => format!("{t}: {d}"),
            (t, d) => d.or(t).unwrap_or_default().to_string(),
        },
        "Grep" | "Glob" => match (s("pattern"), s("path")) {
            (Some(p), Some(dir)) => format!("{p}  in {dir}"),
            (p, _) => p.unwrap_or_default().to_string(),
        },
        _ => ["command", "file_path", "notebook_path", "url", "query", "pattern", "description", "skill", "prompt"]
            .iter()
            .find_map(|k| s(k))
            .map(str::to_string)
            .or_else(|| input.as_object().and_then(|o| o.values().find_map(|v| v.as_str().map(str::to_string))))
            .unwrap_or_default(),
    };
    (shorten(&detail, DETAIL_CHARS), path, added, removed)
}

impl Stats {
    fn seen(&mut self, at: i64) {
        self.first_at = Some(self.first_at.map_or(at, |f| f.min(at)));
        self.last_at = Some(self.last_at.map_or(at, |l| l.max(at)));
    }

    /// The line's time, or the last known one for lines without.
    pub(crate) fn time(&mut self, v: &Value) -> i64 {
        match v["timestamp"].as_str().and_then(crate::timefmt::parse_rfc3339) {
            Some(at) => {
                self.seen(at);
                at
            }
            None => self.last_at.unwrap_or(0),
        }
    }

    /// The index of the model `name` in [`Self::models`], added if it's new.
    pub(crate) fn model_index(&mut self, name: &str) -> u16 {
        let i = self.models.iter().position(|m| m == name).unwrap_or_else(|| {
            self.models.push(name.to_string());
            self.models.len() - 1
        });
        i as u16
    }

    /// Takes in one transcript line.
    pub fn line(&mut self, line: &str) {
        if line.contains("\"type\":\"attachment\"") {
            // Sizes count until the first reply: that is the starting context.
            self.setup.line(line, self.replies.is_empty());
        } else if line.contains("\"type\":\"fork-context-ref\"") {
            self.fork_head = true;
        } else if line.contains("\"type\":\"assistant\"") {
            self.reply_line(line);
        } else if line.contains("\"type\":\"user\"") {
            self.user_line(line);
        } else if line.contains("\"compact_boundary\"") {
            self.compaction_line(line);
        } else if line.contains("\"type\":\"custom-title\"") || line.contains("\"type\":\"ai-title\"") {
            self.title_line(line);
        }
    }

    /// A reply. In a fork's transcript, the one before its first prompt is the
    /// reply of the session that started the fork: counted there.
    fn reply_line(&mut self, line: &str) {
        if self.fork_head {
            return;
        }
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            self.assistant(&v);
        }
    }

    /// A prompt, or tools' results.
    fn user_line(&mut self, line: &str) {
        self.fork_head = false;
        if !line.contains("\"tool_use_id\"") {
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                self.prompt(&v);
            }
        } else if line.contains("\"is_error\":true") {
            // A tool result is often huge, so only failed ones are parsed.
            match (line.len() <= MAX_RESULT_LINE).then(|| serde_json::from_str::<Value>(line).ok()).flatten() {
                Some(v) => self.tool_results(&v),
                None => {
                    // Too big (or damaged) to read. With one result in it, that's the one that
                    // failed; with several, it isn't known which.
                    let mut ids = result_ids(line);
                    if let (Some(id), None) = (ids.next(), ids.next()) {
                        self.failed(id, "Failed with a very long message");
                    }
                    self.answered(line);
                }
            }
        } else {
            self.answered(line);
        }
    }

    /// The open call `id` failed. An error for a call the transcript doesn't have counts nowhere:
    /// no list could show it. (An index that isn't a call's comes from a damaged kept file.)
    fn failed(&mut self, id: &str, error: &str) {
        if let Some(call) = self.open.remove(id).and_then(|i| self.calls.get_mut(i)) {
            call.error = Some(error.to_string());
        }
    }

    /// The calls a line of results answers need no remembering any more.
    fn answered(&mut self, line: &str) {
        for id in result_ids(line) {
            self.open.remove(id);
        }
    }

    /// The conversation was compacted.
    fn compaction_line(&mut self, line: &str) {
        let v = serde_json::from_str::<Value>(line).unwrap_or_default();
        // Written again later: counted once, by the line's id.
        if v["uuid"].as_str().is_some_and(|id| !self.counted.insert(crate::transcripts::once_key(b'k', id))) {
            return;
        }
        let at = if v.is_null() { self.last_at.unwrap_or(0) } else { self.time(&v) };
        self.compactions.push(at);
    }

    /// The session's title: one the user set wins over generated ones.
    fn title_line(&mut self, line: &str) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        let custom = v["type"] == "custom-title";
        let title = v[if custom { "customTitle" } else { "aiTitle" }].as_str().map(str::trim);
        if let Some(title) = title.filter(|t| !t.is_empty() && (custom || !self.custom_title)) {
            self.title = Some(title.to_string());
            self.custom_title |= custom;
        }
    }

    /// One line of a Copilot session's `events.jsonl` (see `copilot`), read
    /// into the same numbers as a Claude Code transcript: prompts, a reply per
    /// model request with its tokens, tool calls and their errors.
    pub(crate) fn copilot_line(&mut self, line: &str) {
        const WANTED: [&str; 5] = [
            "session.start",
            "user.message",
            "session.usage_record",
            "tool.execution_start",
            "tool.execution_complete",
        ];
        if crate::copilot::kind_of(line).is_some_and(|k| !WANTED.contains(&k)) {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        let data = &v["data"];
        match v["type"].as_str().unwrap_or_default() {
            "session.start" => {
                self.time(&v);
                if self.cwd.is_none() {
                    self.cwd = data["context"]["cwd"].as_str().filter(|c| !c.is_empty()).map(str::to_string);
                }
            }
            "user.message" => {
                let Some(text) = data["content"].as_str().filter(|t| !t.trim().is_empty()) else { return };
                if self.first_prompt.is_none() {
                    self.first_prompt = Some(shorten(text, 120));
                }
                let at = self.time(&v);
                self.prompts.push(Prompt { at, text: shorten(text, 140) });
            }
            "session.usage_record" => {
                let u = &data["usage"];
                if !u.is_object() {
                    return;
                }
                let n = |k: &str| token_count(&u[k]);
                // Copilot's input includes what came from the cache and what was written to it.
                let (cache_read, cache_write) = (n("cacheReadTokens"), n("cacheWriteTokens"));
                let tokens = Tokens {
                    input: n("inputTokens").saturating_sub(cache_read + cache_write),
                    cache_read,
                    cache_write,
                    cache_write_1h: 0,
                    output: n("outputTokens"),
                    thinking: n("reasoningTokens"),
                };
                let name = u["modelDisplayName"].as_str().or(u["model"].as_str()).filter(|m| !m.is_empty());
                let model = name.map(|name| self.model_index(name));
                let at = self.time(&v);
                self.replies.push(Reply { at, model, tokens, web: 0 });
            }
            "tool.execution_start" => {
                let Some(name) = data["toolName"].as_str() else { return };
                let input = &data["arguments"];
                let s = |k: &str| input[k].as_str().filter(|v| !v.is_empty());
                let path = s("path").or(s("file_path")).map(str::to_string);
                let edits = EDIT_TOOLS.contains(&name);
                let added =
                    if edits { lines(s("new_str").or(s("file_text")).or(s("content")).unwrap_or("")) } else { 0 };
                let removed = if edits { lines(s("old_str").unwrap_or("")) } else { 0 };
                let detail =
                    ["command", "path", "file_path", "pattern", "query", "url", "question", "prompt", "description"]
                        .iter()
                        .find_map(|k| s(k))
                        .map(|d| shorten(d, DETAIL_CHARS))
                        .unwrap_or_default();
                let at = self.time(&v);
                if let Some(id) = data["toolCallId"].as_str() {
                    if !self.counted.insert(crate::transcripts::once_key(b'c', id)) {
                        return;
                    }
                    self.open.insert(id.to_string(), self.calls.len());
                }
                self.calls.push(Call { at, tool: name.to_string(), detail, path, added, removed, error: None });
            }
            "tool.execution_complete" => {
                self.time(&v);
                let Some(i) = data["toolCallId"].as_str().and_then(|id| self.open.remove(id)) else { return };
                if data["success"] == false {
                    let e = &data["error"];
                    let text = e["message"].as_str().or(e.as_str()).unwrap_or("failed");
                    if let Some(call) = self.calls.get_mut(i) {
                        call.error = Some(shorten(text, ERROR_CHARS));
                    }
                }
            }
            _ => {}
        }
    }

    fn note_cwd(&mut self, v: &Value) {
        if self.cwd.is_none() {
            self.cwd = v["cwd"].as_str().filter(|c| !c.is_empty()).map(str::to_string);
        }
    }

    fn assistant(&mut self, v: &Value) {
        if v["type"] != "assistant" {
            return;
        }
        self.note_cwd(v);
        let at = self.time(v);
        let m = &v["message"];
        for item in m["content"].as_array().into_iter().flatten() {
            if item["type"] != "tool_use" {
                continue;
            }
            let name = item["name"].as_str().unwrap_or("?");
            let (detail, path, added, removed) = describe(name, &item["input"]);
            if let Some(id) = item["id"].as_str() {
                if !self.counted.insert(crate::transcripts::once_key(b'c', id)) {
                    continue;
                }
                self.open.insert(id.to_string(), self.calls.len());
            }
            self.calls.push(Call { at, tool: name.to_string(), detail, path, added, removed, error: None });
        }
        // One reply is written as several lines carrying the same usage, and
        // lines can be written again later: each reply counts once.
        if m["id"].as_str().is_some_and(|id| !self.counted.insert(crate::transcripts::once_key(b'm', id))) {
            return;
        }
        let u = &m["usage"];
        if !u.is_object() {
            return;
        }
        let n = |k: &str| token_count(&u[k]);
        let tokens = Tokens {
            input: n("input_tokens"),
            cache_read: n("cache_read_input_tokens"),
            cache_write: n("cache_creation_input_tokens"),
            cache_write_1h: token_count(&u["cache_creation"]["ephemeral_1h_input_tokens"]),
            output: n("output_tokens"),
            thinking: token_count(&u["output_tokens_details"]["thinking_tokens"]),
        };
        let requests = |k: &str| u["server_tool_use"][k].as_u64().unwrap_or(0).min(1 << 16) as u32;
        let web = requests("web_search_requests") + requests("web_fetch_requests");
        let model = m["model"].as_str().filter(|s| s.starts_with("claude")).map(|name| self.model_index(name));
        self.replies.push(Reply { at, model, tokens, web });
    }

    fn tool_results(&mut self, v: &Value) {
        for item in v["message"]["content"].as_array().into_iter().flatten() {
            if item["is_error"] != true {
                // Answered without an error, next to one that failed.
                if let Some(id) = item["tool_use_id"].as_str() {
                    self.open.remove(id);
                }
                continue;
            }
            let text = match &item["content"] {
                Value::String(s) => s.clone(),
                Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
                _ => String::new(),
            };
            let text = text.trim();
            let error = shorten(text.strip_prefix("<tool_use_error>").unwrap_or(text), ERROR_CHARS);
            let error = error.trim_end_matches("</tool_use_error>").to_string();
            // A result written again: its call has its error already.
            let id = item["tool_use_id"].as_str();
            if id.is_some_and(|id| !self.counted.insert(crate::transcripts::once_key(b'e', id))) {
                continue;
            }
            if let Some(id) = id {
                self.failed(id, &error);
            }
        }
    }

    fn prompt(&mut self, v: &Value) {
        // Not prompts: system notes, subagent prompts, and the summary that
        // continues a conversation after compaction.
        if v["type"] != "user"
            || v["isMeta"] == true
            || v["isSidechain"] == true
            || v["isCompactSummary"] == true
            || v["isVisibleInTranscriptOnly"] == true
        {
            return;
        }
        self.note_cwd(v);
        // Slash-command plumbing, system notes, interruptions and other sessions' messages aren't prompts.
        let Some(text) = crate::transcripts::user_prompt(v) else { return };
        if v["uuid"].as_str().is_some_and(|id| !self.counted.insert(crate::transcripts::once_key(b'p', id))) {
            return;
        }
        if self.first_prompt.is_none() {
            self.first_prompt = Some(shorten(text, 120));
        }
        let at = self.time(v);
        self.prompts.push(Prompt { at, text: shorten(text, 140) });
    }

    /// Sums of everything in `from..to` (unix seconds).
    pub fn summary(&self, from: i64, to: i64) -> Summary {
        let inside = |at: i64| at >= from && at < to;
        let mut s = Summary {
            prompts: self.prompts.iter().filter(|p| inside(p.at)).count() as u32,
            turns: self.turns().into_iter().filter(|t| inside(t.at)).map(|t| t.secs).collect(),
            compactions: self.compactions.iter().filter(|&&t| inside(t)).count() as u32,
            ..Default::default()
        };
        for r in self.replies.iter().filter(|r| inside(r.at)) {
            s.replies += 1;
            s.tokens.add(&r.tokens);
            s.web += r.web;
            s.cost += self.reply_cost(r);
        }
        let mut changed = HashSet::new();
        let mut read = HashSet::new();
        for c in self.calls.iter().filter(|c| inside(c.at)) {
            s.tool_calls += 1;
            if c.declined() {
                s.declined += 1;
            } else if c.error.is_some() {
                s.errors += 1;
            }
            s.agents += u32::from(c.agent());
            s.web += u32::from(c.web());
            s.commits += u32::from(c.commit() && c.error.is_none());
            // A call that failed or was declined changed and read nothing.
            if c.error.is_some() {
                continue;
            }
            s.added += u64::from(c.added);
            s.removed += u64::from(c.removed);
            if let Some(p) = &c.path {
                if c.edits() {
                    changed.insert(p.as_str());
                } else if c.tool == "Read" {
                    read.insert(p.as_str());
                }
            }
        }
        s.files_changed = changed.len() as u32;
        s.files_read = read.len() as u32;
        s
    }

    pub fn reply_cost(&self, r: &Reply) -> f64 {
        self.model(r).map_or(0.0, |m| cost(m, &r.tokens))
    }

    /// Every turn: from a prompt to the last reply or tool call before the next.
    pub fn turns(&self) -> Vec<Turn> {
        let mut times: Vec<i64> = self.replies.iter().map(|r| r.at).chain(self.calls.iter().map(|c| c.at)).collect();
        times.sort_unstable();
        self.prompts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let next = self.prompts.get(i + 1).map_or(i64::MAX, |n| n.at);
                // The last activity before the next prompt, unless a long pause
                // came first: later activity was set off by something else, such
                // as a background task reporting back.
                let mut last = p.at;
                for &t in times.iter().skip(times.partition_point(|&t| t < p.at)) {
                    if t >= next || t - last > TURN_PAUSE {
                        break;
                    }
                    last = t;
                }
                Turn { at: p.at, secs: last - p.at, prompt: p.text.clone() }
            })
            .collect()
    }

    pub fn model(&self, r: &Reply) -> Option<&str> {
        r.model.and_then(|i| self.models.get(usize::from(i))).map(String::as_str)
    }

    /// The model that wrote the most.
    pub fn main_model(&self) -> Option<String> {
        let mut by: HashMap<&str, u64> = HashMap::new();
        for r in &self.replies {
            if let Some(m) = self.model(r) {
                *by.entry(m).or_default() += r.tokens.output;
            }
        }
        by.into_iter().max_by_key(|(_, v)| *v).map(|(k, _)| crate::transcripts::model_name(k))
    }

    /// The context of the first reply: what the session started with (tokens).
    pub fn starting_context(&self) -> Option<u64> {
        self.replies.first().map(|r| r.tokens.context()).filter(|&c| c > 0)
    }

    /// A title for lists: the session's title or its first prompt.
    pub fn display_title(&self) -> String {
        self.title.clone().or_else(|| self.first_prompt.clone()).unwrap_or_else(|| "Untitled session".into())
    }
}

// ---------- reading files, with a cache ----------

#[derive(Default)]
struct FileState {
    tail: crate::jsonl::Tail,
    stats: Arc<Stats>,
    /// What `keep` has of this session on disk, as far as this run knows.
    kept: Option<KeptState>,
}

/// How much of a session is in its kept file.
#[derive(Clone, Default, PartialEq)]
struct KeptState {
    /// Bytes of the transcript.
    offset: u64,
    /// Its subagents' transcripts.
    agents: Vec<AgentFile>,
}

/// A subagent's transcript as it was when it was read: name, modification time, size.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentFile {
    pub name: String,
    pub written: i64,
    pub size: u64,
}

fn cache() -> &'static Mutex<HashMap<PathBuf, FileState>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, FileState>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Subagents' replies as kept statistics have them (tokens and models: what they
/// add to their session), by transcript: used while the transcript is as it was then.
fn kept_agents() -> &'static Mutex<KeptAgents> {
    static CACHE: OnceLock<Mutex<KeptAgents>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

type KeptAgents = HashMap<PathBuf, (AgentFile, Arc<Stats>)>;

/// Releases everything cached, e.g. when the statistics haven't been looked
/// at for a while. The next read starts from what was kept, or from scratch.
pub fn forget() {
    cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    kept_agents().lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    sizes().lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    crate::keep::forget();
    crate::os::trim_heap();
}

/// Statistics of one transcript, reading only what was appended since last time.
pub fn of_file(path: &Path) -> Option<Arc<Stats>> {
    read_file(path, None).map(|(stats, _, _)| stats)
}

/// [`of_file`], with how far the transcript is read now (bytes of whole lines)
/// and what is kept of it, as far as this run knows. With `session` (where it
/// runs, and its id), a transcript not read in this run starts from its kept
/// statistics, if they fit it.
fn read_file(path: &Path, session: Option<(&Source, &str)>) -> Option<(Arc<Stats>, u64, Option<KeptState>)> {
    let mut cache = cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((source, id)) = session.filter(|_| !cache.contains_key(path)) {
        if let Some(state) = from_kept(source, id, path) {
            cache.insert(path.to_path_buf(), state);
        }
    }
    let st = cache.entry(path.to_path_buf()).or_default();
    read_into(st, path)?;
    let agent = Provider::of_file(path);
    let name = agent.name_beside(path).map(|n| shorten(&n, 140));
    if name.is_some() && st.stats.title != name {
        Arc::make_mut(&mut st.stats).title = name;
    }
    Some((st.stats.clone(), st.tail.lines_end(), st.kept.clone()))
}

impl Stats {
    /// Only the replies and their models: what a subagent adds to its session (for `keep`).
    pub fn replies_only(&self) -> Stats {
        Stats { replies: self.replies.clone(), models: self.models.clone(), ..Stats::default() }
    }
}

/// Reads what was appended to a transcript since `st` last read it.
fn read_into(st: &mut FileState, path: &Path) -> Option<()> {
    use crate::jsonl::Outcome;
    let agent = Provider::of_file(path);
    loop {
        let FileState { tail, stats, .. } = st;
        let outcome = tail.read(path, None, |line| {
            // Its own copy only once there is something to add.
            let stats = Arc::make_mut(stats);
            match agent {
                Provider::Claude => stats.line(line),
                Provider::Codex => stats.codex_line(line),
                Provider::Copilot => stats.copilot_line(line),
            }
        });
        match outcome {
            Outcome::Replaced => *st = FileState::default(),
            Outcome::Unreadable => return None,
            Outcome::UpToDate | Outcome::More => return Some(()),
        }
    }
}

/// The transcript files of the subagents of the session whose transcript is `path`.
pub fn subagent_files(path: &Path) -> Vec<PathBuf> {
    if Provider::of_file(path) == Provider::Codex {
        return crate::codex_stats::helpers(path);
    }
    let Ok(entries) = std::fs::read_dir(path.with_extension("").join("subagents")) else { return Vec::new() };
    entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl")).collect()
}

/// The subagents' transcripts of the session whose transcript is `path`, as they are now, by name.
fn agent_files(path: &Path) -> Vec<(PathBuf, AgentFile)> {
    let mut files: Vec<(PathBuf, AgentFile)> = subagent_files(path)
        .into_iter()
        .filter_map(|p| {
            let meta = std::fs::metadata(&p).ok()?;
            let name = p.file_name()?.to_string_lossy().into_owned();
            Some((p, AgentFile { name, written: modified(&meta), size: meta.len() }))
        })
        .collect();
    files.sort_by(|a, b| a.1.name.cmp(&b.1.name));
    files
}

/// What the subagents of the session whose transcript is `path` add to it: their
/// replies. From what was kept for a transcript that is as it was then, else
/// from the transcript (only what was appended, like any other).
fn agent_replies(path: &Path) -> Vec<(AgentFile, Arc<Stats>)> {
    agent_files(path)
        .into_iter()
        .filter_map(|(file, now)| {
            let mut kept = kept_agents().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let as_kept = kept.get(&file).filter(|(then, _)| *then == now).map(|(_, stats)| stats.clone());
            if as_kept.is_none() {
                kept.remove(&file);
            }
            drop(kept);
            Some((now, as_kept.or_else(|| of_file(&file))?))
        })
        .collect()
}

/// When a session was last written: its transcript or one of its subagents'
/// (unix seconds). Kept statistics carry this time.
pub fn stamp(path: &Path) -> Option<i64> {
    let main = modified(&std::fs::metadata(path).ok()?);
    Some(agent_files(path).iter().map(|(_, f)| f.written).fold(main, i64::max))
}

/// A check of the bytes right before `offset` in a transcript (up to 256 of
/// them): reading goes on from what was kept only where the file still says
/// what it said then. `None` at the start of a file, or if it can't be read.
pub fn mark(path: &Path, offset: u64) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};
    let n = offset.min(256);
    if n == 0 {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(offset - n)).ok()?;
    let mut bytes = vec![0u8; n as usize];
    file.read_exact(&mut bytes).ok()?;
    Some(crate::transcripts::fnv1a(bytes))
}

/// Where reading the transcript `path` of session `id` goes on: its kept
/// statistics, if they fit the transcript (the same bytes before where reading
/// stopped). Its subagents' kept replies go where [`agent_replies`] finds them.
fn from_kept(source: &Source, id: &str, path: &Path) -> Option<FileState> {
    let saved = crate::keep::resume(source, id).filter(|s| mark(path, s.offset) == Some(s.mark))?;
    let dir = path.with_extension("").join("subagents");
    let mut files = Vec::new();
    let mut agents = kept_agents().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for (file, stats) in saved.agents {
        files.push(file.clone());
        agents.insert(dir.join(&file.name), (file, Arc::new(stats)));
    }
    Some(FileState {
        tail: crate::jsonl::Tail::at(saved.offset),
        stats: Arc::new(saved.stats),
        kept: Some(KeptState { offset: saved.offset, agents: files }),
    })
}

/// The ids of the tool calls a line of results answers, found without reading the line as JSON.
fn result_ids(line: &str) -> impl Iterator<Item = &str> {
    line.split("\"tool_use_id\":\"").skip(1).filter_map(|rest| rest.split('"').next())
}

/// A session's statistics and its subagents' replies.
type Loaded = (Arc<Stats>, Vec<Arc<Stats>>);

/// The statistics of the session `id` of `source` whose transcript is `path`,
/// and its subagents' replies. Read from the transcripts, but only what the
/// cache doesn't have yet; a session not read in this run starts from its kept
/// statistics, where they fit the transcript, so only what was written since is
/// read. What's kept is brought up to date afterwards: in the statistics once
/// enough is new (`exact` false), for `keep` whenever anything is.
///
/// Also returns whether there is anything to keep in it, and whether it was kept now.
fn read_session(source: &Source, id: &str, path: &Path, exact: bool) -> Option<(Loaded, bool, bool)> {
    if Provider::of_file(path) != Provider::Claude {
        // Nothing is kept of them: Codex and Copilot don't delete theirs.
        let agents = agent_replies(path).into_iter().map(|(_, s)| s).collect();
        return Some(((of_file(path)?, agents), false, false));
    }
    // Before reading: what's kept under this time has at least what was written until then.
    let written = std::fs::metadata(path).map_or(0, |m| modified(&m));
    let (stats, offset, kept) = read_file(path, Some((source, id)))?;
    let agents = agent_replies(path);
    let worth = !stats.prompts.is_empty() || !stats.replies.is_empty();
    let mut kept_now = false;
    if worth && crate::keep::enabled() {
        let now = KeptState { offset, agents: agents.iter().map(|(f, _)| f.clone()).collect() };
        let stamp = agents.iter().map(|(f, _)| f.written).fold(written, i64::max);
        let due = match &kept {
            None => true,
            Some(k) if exact => *k != now || crate::keep::written(source, id) != Some(stamp),
            Some(k) => {
                let new = now.agents.iter().filter(|f| !k.agents.contains(f)).map(|f| f.size).sum::<u64>();
                now.offset.saturating_sub(k.offset) + new >= KEEP_AFTER
            }
        };
        if due {
            if let Some(mark) = mark(path, now.offset) {
                let saved = crate::keep::Saving { stats: &stats, agents: &agents, offset: now.offset, mark };
                // A session may be written on within the same second: only `keep`, which
                // waits until it has been quiet for a while, says "everything until then".
                let as_of = if exact { stamp } else { stamp - 1 };
                if crate::keep::store(source, id, as_of, &saved) {
                    kept_now = true;
                    if let Some(st) = cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_mut(path) {
                        st.kept = Some(now);
                    }
                }
            }
        }
    }
    Some(((stats, agents.into_iter().map(|(_, s)| s).collect()), worth, kept_now))
}

/// For the statistics: see [`read_session`].
fn session_stats(source: &Source, id: &str, path: &Path) -> Option<Loaded> {
    read_session(source, id, path, false).map(|(loaded, _, _)| loaded)
}

/// For `keep`: brings what's kept of a session up to date, reading only what
/// its transcripts got since. `Some(false)`: nothing new, or nothing in it to
/// keep (`worth` says which). What it read doesn't stay in the cache, unless
/// the statistics had it there already.
pub fn keep_session(source: &Source, id: &str, path: &Path) -> Option<(bool, bool)> {
    let known = cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains_key(path);
    let read = read_session(source, id, path, true).map(|(_, worth, kept)| (kept, worth));
    if !known {
        let dir = path.with_extension("");
        cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|p, _| p != path && !p.starts_with(&dir));
        kept_agents().lock().unwrap_or_else(std::sync::PoisonError::into_inner).retain(|p, _| !p.starts_with(&dir));
    }
    read
}

// ---------- progress ----------

/// How far reading for the statistics has got: sessions done, of how many.
#[derive(Default)]
pub struct Progress {
    pub done: std::sync::atomic::AtomicU32,
    pub total: std::sync::atomic::AtomicU32,
}

thread_local! {
    static PROGRESS: std::cell::RefCell<Option<Arc<Progress>>> = const { std::cell::RefCell::new(None) };
}

/// What this thread reads for the statistics from now on is told to `progress`.
pub fn report_to(progress: Arc<Progress>) {
    PROGRESS.with(|p| *p.borrow_mut() = Some(progress));
}

fn progress(tell: impl FnOnce(&Progress)) {
    PROGRESS.with(|p| {
        if let Some(p) = p.borrow().as_ref() {
            tell(p);
        }
    });
}

/// A subagent of a session, for the agent map.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentRun {
    /// What it was asked to do, e.g. "Taiga UI variant".
    pub description: String,
    /// Its type, e.g. `fork`, `Explore`, `general-purpose`.
    pub kind: String,
    /// Not finished, and its transcript still being written.
    pub running: bool,
    pub first_at: Option<i64>,
    pub last_at: Option<i64>,
    pub model: Option<String>,
    pub output: u64,
    /// Its context at its last reply.
    pub context: u64,
    pub tool_calls: u32,
    pub errors: u32,
    /// At API prices (dollars).
    pub cost: f64,
}

/// A subagent whose transcript hasn't changed for this long isn't running,
/// whatever its metadata says (its session ended without finishing it).
const AGENT_STALE_SECS: i64 = 10 * 60;

/// What a subagent's `agent-<id>.meta.json` says: description, type, finished.
pub(crate) fn agent_meta(text: &str) -> (Option<String>, Option<String>, bool) {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return (None, None, false) };
    let s = |k: &str| v[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    (s("description"), s("agentType"), v["finished"] == true)
}

/// The subagents of the session whose transcript is `path`, oldest first.
fn agent_runs(path: &Path, now: i64) -> Vec<AgentRun> {
    let mut runs: Vec<AgentRun> = subagent_files(path)
        .iter()
        .filter_map(|p| {
            let stats = of_file(p)?;
            let meta = std::fs::read_to_string(p.with_extension("meta.json")).unwrap_or_default();
            let (mut description, mut kind, mut finished) = agent_meta(&meta);
            if Provider::of_file(p) == Provider::Codex {
                let (name, of) = crate::codex_stats::helper_name(p);
                (description, kind, finished) = (name, Some(of), !stats.codex.turn);
            }
            // (The time of a file Codex keeps open may be an old one.)
            let written = std::fs::metadata(p).ok().map(|m| modified(&m)).unwrap_or(0).max(stats.last_at.unwrap_or(0));
            let sum = stats.summary(i64::MIN, i64::MAX);
            Some(AgentRun {
                description: description.unwrap_or_else(|| stats.display_title()),
                kind: kind.unwrap_or_default(),
                running: !finished && now - written < AGENT_STALE_SECS,
                first_at: stats.first_at,
                last_at: stats.last_at,
                model: stats.main_model(),
                output: sum.tokens.output,
                context: stats.replies.last().map_or(0, |r| r.tokens.context()),
                tool_calls: sum.tool_calls,
                errors: sum.errors,
                cost: sum.cost,
            })
        })
        .collect();
    runs.sort_by_key(|r| r.first_at);
    runs
}

/// Output tokens and API cost of subagents in `from..to`.
fn agent_work(agents: &[Arc<Stats>], from: i64, to: i64) -> (u64, f64) {
    let mut out = (0, 0.0);
    for a in agents {
        for r in a.replies.iter().filter(|r| r.at >= from && r.at < to) {
            out.0 += r.tokens.output;
            out.1 += a.reply_cost(r);
        }
    }
    out
}

// ---------- disk usage, with a cache ----------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub bytes: u64,
    pub files: u64,
}

impl Size {
    fn add(&mut self, o: Size) {
        self.bytes += o.bytes;
        self.files += o.files;
    }
}

/// How long folder sizes are reused.
const SIZE_TTL: Duration = Duration::from_secs(5 * 60);

fn walk(path: &Path) -> Size {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return Size::default() };
    if meta.is_file() {
        return Size { bytes: meta.len(), files: 1 };
    }
    let mut total = Size::default();
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push(e.path());
            } else if t.is_file() {
                total.add(Size { bytes: e.metadata().map_or(0, |m| m.len()), files: 1 });
            }
        }
    }
    total
}

/// Size of a file or folder (folders cached for a few minutes).
fn sizes() -> &'static Mutex<HashMap<PathBuf, (Instant, Size)>> {
    static SIZES: OnceLock<Mutex<HashMap<PathBuf, (Instant, Size)>>> = OnceLock::new();
    SIZES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn size_of(path: &Path) -> Size {
    let sizes = sizes();
    if let Some((at, size)) = sizes.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(path) {
        if at.elapsed() < SIZE_TTL {
            return *size;
        }
    }
    let size = walk(path);
    sizes.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(path.to_path_buf(), (Instant::now(), size));
    size
}

/// A file or folder and its size.
#[derive(Clone, Debug, PartialEq)]
pub struct Usage {
    /// Its name on disk, or for a part of a session (`part`) the part's English name.
    pub label: String,
    pub path: PathBuf,
    pub size: Size,
    /// A folder (looked up here, in the background, not while drawing).
    pub dir: bool,
    /// Which part of a session it is, on a session's storage card: shown by its name in the
    /// app's language (`lists::session_file_label`); `None` for a file shown by its own name.
    pub part: Option<Part>,
}

/// The parts of a session's files its storage card names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Transcript,
    SubagentTranscripts,
    ToolOutput,
    FileHistory,
    Environment,
    /// The kept statistics of a session whose transcript is gone.
    Kept,
}

impl Part {
    /// Its name in English (the key of its translation).
    pub fn english(self) -> &'static str {
        match self {
            Self::Transcript => "Transcript",
            Self::SubagentTranscripts => "Subagent transcripts",
            Self::ToolOutput => "Saved tool output",
            Self::FileHistory => "File history",
            Self::Environment => "Session environment",
            Self::Kept => "Kept statistics",
        }
    }
}

impl Usage {
    fn new(label: impl Into<String>, path: PathBuf, size: Size) -> Self {
        let dir = path.is_dir();
        Self { label: label.into(), path, size, dir, part: None }
    }

    /// A part of a session: named by `part`.
    fn of(part: Part, path: PathBuf, size: Size) -> Self {
        Self { part: Some(part), ..Self::new(part.english(), path, size) }
    }
}

// ---------- finding transcripts ----------

fn modified(meta: &std::fs::Metadata) -> i64 {
    meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

/// A session's transcript, or what was kept of it once Claude Code deleted it.
struct Found<'a> {
    source: &'a Source,
    path: PathBuf,
    id: String,
    /// `path` is kept statistics (`keep`), not a transcript.
    kept: bool,
    /// What it says, once read.
    loaded: std::cell::OnceCell<Option<Loaded>>,
}

impl<'a> Found<'a> {
    fn new(source: &'a Source, path: PathBuf, id: String, kept: bool) -> Self {
        Found { source, path, id, kept, loaded: std::cell::OnceCell::new() }
    }

    fn load(&self) -> Option<&Loaded> {
        self.loaded
            .get_or_init(|| {
                let loaded = if self.kept {
                    crate::keep::load(&self.path)
                } else {
                    session_stats(self.source, &self.id, &self.path)
                };
                progress(|p| {
                    p.done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                });
                loaded
            })
            .as_ref()
    }

    fn stats(&self) -> Option<Arc<Stats>> {
        self.load().map(|(s, _)| s.clone())
    }

    fn agents(&self) -> Vec<Arc<Stats>> {
        self.load().map(|(_, a)| a.clone()).unwrap_or_default()
    }
}

/// The transcript files of `source` written to since `since`, with when: every
/// `.jsonl` in a project's folder. (No projects folder left can still mean kept
/// statistics: then there are none here.)
fn transcripts_in(source: &Source, since: i64) -> Vec<(i64, PathBuf)> {
    let folders = std::fs::read_dir(source.config_dir.join("projects")).into_iter().flatten().flatten();
    folders
        .filter_map(|folder| std::fs::read_dir(folder.path()).ok())
        .flat_map(Iterator::flatten)
        .filter(|f| f.path().extension().is_some_and(|x| x == "jsonl"))
        .map(|f| (f.metadata().map_or(0, |m| modified(&m)), f.path()))
        .filter(|(written, _)| since <= 0 || *written >= since)
        .collect()
}

/// Every session transcript in `roots` written to since `since`.
///
/// A session can have copies in several project folders (when its project
/// moved, Claude Code keeps the old one): only the latest written counts.
fn transcripts(roots: &[Source], since: i64) -> Vec<Found<'_>> {
    transcripts_of(roots, since, claude_on())
}

/// Whether Claude Code's sessions are counted.
static CLAUDE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Counts Claude Code's sessions, or (switched off) leaves them and what was kept of them out.
pub fn set_claude_on(on: bool) {
    CLAUDE_ON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether Claude Code's sessions are counted ([`set_claude_on`]).
pub fn claude_on() -> bool {
    CLAUDE_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether `who`'s sessions are counted: it's switched on.
pub fn agent_on(who: Provider) -> bool {
    match who {
        Provider::Claude => claude_on(),
        Provider::Codex => crate::codex_stats::is_on(),
        Provider::Copilot => crate::copilot::is_on(),
    }
}

/// [`transcripts`], with Claude Code's own or without.
fn transcripts_of(roots: &[Source], since: i64, claude: bool) -> Vec<Found<'_>> {
    // By place (Windows, or a distribution, whose users share what's kept) and id.
    let mut by_id: HashMap<(Option<&str>, String), (i64, Found<'_>)> = HashMap::new();
    for source in roots.iter().filter(|_| claude) {
        for (written, path) in transcripts_in(source, since) {
            let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let key = (source.distro.as_deref(), id.clone());
            if by_id.get(&key).is_none_or(|(t, _)| written > *t) {
                by_id.insert(key, (written, Found::new(source, path, id, false)));
            }
        }
    }
    // Sessions whose transcript Claude Code deleted (or whose distribution isn't
    // running), from what was kept: after all transcripts, which come first.
    let mut places = HashSet::new();
    for source in roots.iter().filter(|s| claude && places.insert(s.distro.as_deref())) {
        for (id, path, written) in crate::keep::list(source) {
            if since == 0 || written >= since {
                let key = (source.distro.as_deref(), id.clone());
                by_id.entry(key).or_insert((written, Found::new(source, path, id, true)));
            }
        }
    }
    // Codex's and Copilot's sessions (while they're switched on), with the Windows ones.
    if let Some(source) = roots.iter().find(|s| s.distro.is_none()) {
        for (id, path) in crate::codex_stats::files().into_iter().chain(crate::copilot::event_files()) {
            let mut written = std::fs::metadata(&path).map_or(0, |m| modified(&m));
            // The time of a file Codex keeps open may be an old one: then its latest line says it.
            if written < since && Provider::of(&id) == Provider::Codex {
                written = written.max(crate::codex::last_line_at(&path).unwrap_or(0));
            }
            if since == 0 || written >= since {
                by_id.insert((None, id.clone()), (written, Found::new(source, path, id, false)));
            }
        }
    }
    progress(|p| {
        p.done.store(0, std::sync::atomic::Ordering::Relaxed);
        p.total.store(by_id.len() as u32, std::sync::atomic::Ordering::Relaxed);
    });
    by_id.into_values().map(|(_, f)| f).collect()
}

/// The transcripts of one place (the latest copy of each): id and file.
pub fn transcript_files(source: &Source) -> Vec<(String, PathBuf)> {
    // Claude Code's only: these are the ones `keep` keeps statistics of.
    let claude = |f: &Found| !f.kept && Provider::of(&f.id) == Provider::Claude;
    transcripts(std::slice::from_ref(source), 0).into_iter().filter(claude).map(|f| (f.id, f.path)).collect()
}

/// Where the transcript of session `id` is; `None` too while its agent is switched off.
pub fn locate(roots: &[Source], id: &str) -> Option<(Source, PathBuf)> {
    locate_of(roots, id, claude_on())
}

/// [`locate`], with Claude Code's own or without.
fn locate_of(roots: &[Source], id: &str, claude: bool) -> Option<(Source, PathBuf)> {
    let agent = Provider::of(id);
    if agent != Provider::Claude {
        let source = roots.iter().find(|s| s.distro.is_none())?;
        return Some((source.clone(), agent.file_of(id)?));
    }
    if !claude {
        return None;
    }
    let name = format!("{id}.jsonl");
    for source in roots {
        let Ok(folders) = std::fs::read_dir(source.config_dir.join("projects")) else { continue };
        // The latest written copy, if the project moved.
        let newest = folders
            .flatten()
            .map(|folder| folder.path().join(&name))
            .filter_map(|path| {
                std::fs::metadata(&path).ok().filter(std::fs::Metadata::is_file).map(|m| (modified(&m), path))
            })
            .max_by_key(|(t, _)| *t);
        if let Some((_, path)) = newest {
            return Some((source.clone(), path));
        }
    }
    None
}

pub fn project_name(cwd: &str) -> String {
    cwd.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(cwd).to_string()
}

// ---------- one session ----------

/// A session whose transcript is gone, from its kept statistics.
fn kept_session(roots: &[Source], id: &str) -> Option<SessionData> {
    let (source, path) = roots
        .iter()
        .find_map(|s| crate::keep::list(s).into_iter().find(|(i, _, _)| i == id).map(|(_, p, _)| (s, p)))?;
    let (stats, agents) = crate::keep::load(&path)?;
    let mut summary = stats.summary(i64::MIN, i64::MAX);
    (summary.agent_output, summary.agent_cost) = agent_work(&agents, i64::MIN, i64::MAX);
    let context = stats.replies.iter().map(|r| (r.at, r.tokens.context())).collect();
    let storage = vec![Usage::of(Part::Kept, path.clone(), size_of(&path))];
    Some(SessionData {
        id: id.to_string(),
        distro: source.distro.clone(),
        transcript: path,
        kept: true,
        summary,
        context,
        storage,
        memory_files: None,
        agents: Vec::new(),
        models: models_of(&stats, &agents),
        stats,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionData {
    pub id: String,
    pub distro: Option<String>,
    pub transcript: PathBuf,
    /// The transcript is gone; these are kept statistics.
    pub kept: bool,
    pub stats: Arc<Stats>,
    pub summary: Summary,
    /// Context size at each reply: (unix seconds, tokens).
    pub context: Vec<(i64, u64)>,
    /// Files and folders that belong to the session.
    pub storage: Vec<Usage>,
    /// Memory files of the session's project, if its folder is known.
    pub memory_files: Option<u32>,
    /// Its subagents, oldest first (none for kept statistics).
    pub agents: Vec<AgentRun>,
    /// The models that wrote its replies and its subagents', the one that wrote the most first.
    pub models: Vec<ModelUse>,
}

/// Statistics of session `id`, including what its subagents wrote and the
/// space its files take. None while its agent is switched off: nothing of it is read then.
pub fn session(roots: &[Source], id: &str) -> Option<SessionData> {
    session_of(roots, id, claude_on())
}

/// [`session`], with Claude Code's own or without.
fn session_of(roots: &[Source], id: &str, claude: bool) -> Option<SessionData> {
    if !claude && Provider::of(id) == Provider::Claude {
        return None;
    }
    let Some((source, path)) = locate_of(roots, id, claude) else { return kept_session(roots, id) };
    // Its numbers, and its subagents' replies.
    let (stats, replies) = session_stats(&source, id, &path)?;
    let mut summary = stats.summary(i64::MIN, i64::MAX);
    (summary.agent_output, summary.agent_cost) = agent_work(&replies, i64::MIN, i64::MAX);
    let context = stats.replies.iter().map(|r| (r.at, r.tokens.context())).collect();
    let mut storage = vec![Usage::of(Part::Transcript, path.clone(), size_of(&path))];
    let dir = path.with_extension("");
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let size = walk(&e.path());
            storage.push(match e.file_name().to_string_lossy().as_ref() {
                "subagents" => Usage::of(Part::SubagentTranscripts, e.path(), size),
                "tool-results" => Usage::of(Part::ToolOutput, e.path(), size),
                other => Usage::new(other, e.path(), size),
            });
        }
    }
    for (part, folder) in [(Part::FileHistory, "file-history"), (Part::Environment, "session-env")] {
        let p = source.config_dir.join(folder).join(id);
        let size = if p.is_dir() { walk(&p) } else { Size::default() };
        if size.files > 0 {
            storage.push(Usage::of(part, p, size));
        }
    }
    // Other agents' sessions have none (that's Claude Code's project memory).
    let memory_files =
        path.parent().filter(|_| Provider::of_file(&path) == Provider::Claude).map(crate::setup::memory_files);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let agents = agent_runs(&path, now);
    Some(SessionData {
        id: id.to_string(),
        distro: source.distro.clone(),
        transcript: path,
        kept: false,
        models: models_of(&stats, &replies),
        stats,
        summary,
        context,
        storage,
        memory_files,
        agents,
    })
}

// ---------- all sessions ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Period {
    Today,
    Week,
    Month,
    All,
}

impl Period {
    pub const ALL: [Period; 4] = [Period::Today, Period::Week, Period::Month, Period::All];

    pub fn label(self) -> &'static str {
        match self {
            Period::Today => "Today",
            Period::Week => "7 days",
            Period::Month => "30 days",
            Period::All => "All time",
        }
    }

    /// Where the period starts (a local midnight), given the start of today.
    pub fn start(self, today: i64, offset: Offset) -> i64 {
        // From the middle of that day: the clocks may have changed since.
        let days_ago = |n: i64| day_start_at(today - n * DAY + DAY / 2, offset);
        match self {
            Period::Today => today,
            Period::Week => days_ago(6),
            Period::Month => days_ago(29),
            Period::All => 0,
        }
    }
}

/// The local time's offset from UTC (seconds) at a moment. It changes with
/// the clocks, twice a year: a statistic over weeks can't use today's.
pub type Offset<'a> = &'a dyn Fn(i64) -> i64;

/// The start of the local day containing `t`: its midnight, by the offset
/// that applied then (not `t`'s, when the clocks changed during the day).
pub fn day_start_at(t: i64, offset: Offset) -> i64 {
    let date = (t + offset(t)).div_euclid(DAY) * DAY;
    date - offset(date - offset(t))
}

/// The time a period's numbers (`from..to`) are compared with: as long a time
/// right before it; for today, yesterday from midnight until the same time of
/// day (the hours right before midnight would be yesterday's evening against
/// this morning). `None` for all time, which has nothing before it.
pub fn previous_range(period: Period, from: i64, to: i64, offset: Offset) -> Option<(i64, i64)> {
    let len = to - from;
    match period {
        Period::All => None,
        Period::Today => {
            let start = day_start_at(from - DAY / 2, offset);
            Some((start, (start + len).min(from)))
        }
        _ => Some((from - len, from)),
    }
}

/// Activity in one bucket of a chart.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Activity {
    pub prompts: u32,
    pub replies: u32,
    pub output: u64,
    pub agent_output: u64,
    pub tool_calls: u32,
    pub errors: u32,
    /// At API prices, subagents included (dollars).
    pub cost: f64,
}

/// One project's share.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    /// Its folder's name, with the folder that one is in where two are called the same.
    pub name: String,
    pub path: String,
    pub output: u64,
    pub sessions: u32,
}

/// How much one model was used: tokens it wrote and read, replies, cost.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelUse {
    pub name: String,
    pub output: u64,
    /// Read: input, cache reads and cache writes.
    pub input: u64,
    pub replies: u32,
    /// At API prices (dollars).
    pub cost: f64,
}

impl ModelUse {
    /// Counts reply `r` of `model` (as the transcript names it) in `models`; `cost` at API prices.
    fn count(models: &mut HashMap<String, ModelUse>, model: Option<&str>, r: &Reply, cost: f64) {
        let Some(model) = model else { return };
        let name = crate::transcripts::model_name(model);
        let u = models.entry(name.clone()).or_insert_with(|| ModelUse { name, ..Default::default() });
        u.output += r.tokens.output;
        u.input += r.tokens.input + r.tokens.cache_read + r.tokens.cache_write;
        u.replies += 1;
        u.cost += cost;
    }

    /// The models by tokens written, the most first.
    fn ranked(models: HashMap<String, ModelUse>) -> Vec<ModelUse> {
        let mut models: Vec<ModelUse> = models.into_values().collect();
        models.sort_by(|a, b| b.output.cmp(&a.output).then(a.name.cmp(&b.name)));
        models
    }
}

/// The models that wrote a session's replies and its subagents', the one that wrote the most first.
fn models_of(s: &Stats, agents: &[Arc<Stats>]) -> Vec<ModelUse> {
    let mut models = HashMap::new();
    for stats in std::iter::once(s).chain(agents.iter().map(Arc::as_ref)) {
        for r in &stats.replies {
            ModelUse::count(&mut models, stats.model(r), r, stats.reply_cost(r));
        }
    }
    ModelUse::ranked(models)
}

/// A project in the list of projects: its sessions summed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectInfo {
    pub name: String,
    /// Its folder: which project it is.
    pub path: String,
    pub sessions: u32,
    pub prompts: u32,
    pub output: u64,
    pub cost: f64,
    pub errors: u32,
    pub first_at: Option<i64>,
    pub last_at: Option<i64>,
    /// The agents that worked in it.
    pub agents: Vec<Provider>,
    /// Its folders, its own first: more than one once the user combined it with others.
    pub parts: Vec<ProjectPart>,
}

/// One folder of a project.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectPart {
    pub path: String,
    pub sessions: u32,
    pub last_at: Option<i64>,
}

/// The projects of these sessions, the latest used first. A project is its folder, whichever agent
/// worked in it, with those the user combined with it ([`crate::projects`]).
pub fn projects(sessions: &[SessionInfo]) -> Vec<ProjectInfo> {
    let groups = crate::projects::load();
    let mut by_path: HashMap<String, ProjectInfo> = HashMap::new();
    for s in sessions {
        let main = groups.main_of(&s.path);
        let p = by_path.entry(crate::projects::key(main)).or_insert_with(|| {
            // With every folder combined, also one no session is left of.
            let parts = std::iter::once(main).chain(groups.others(main).iter().map(String::as_str));
            ProjectInfo {
                name: project_name(main),
                path: main.to_string(),
                parts: parts.map(|p| ProjectPart { path: p.to_string(), ..Default::default() }).collect(),
                ..Default::default()
            }
        });
        if let Some(part) = p.parts.iter_mut().find(|part| crate::projects::same(&part.path, &s.path)) {
            part.sessions += 1;
            part.last_at = part.last_at.max(s.last_at);
        }
        p.sessions += 1;
        let agent = Provider::of(&s.id);
        if !p.agents.contains(&agent) {
            p.agents.push(agent);
            p.agents.sort_unstable();
        }
        p.prompts += s.prompts;
        p.output += s.output;
        p.cost += s.cost;
        p.errors += s.errors;
        p.first_at = p.first_at.into_iter().chain(s.first_at).min();
        p.last_at = p.last_at.into_iter().chain(s.last_at).max();
    }
    let mut list: Vec<ProjectInfo> = by_path.into_values().collect();
    list.sort_by(|a, b| b.last_at.cmp(&a.last_at).then(a.name.cmp(&b.name)).then(a.path.cmp(&b.path)));
    list
}

/// Names the projects that are called the same with the folder each is in ("api · shop"), or by
/// their whole path where that's called the same too.
fn tell_apart(projects: &mut [Project]) {
    let with_parent = |p: &Project| {
        let (folder, _) = p.path.trim_end_matches(['\\', '/']).rsplit_once(['\\', '/'])?;
        let folder = project_name(folder);
        (!folder.is_empty()).then(|| format!("{} · {folder}", p.name))
    };
    for whole in [false, true] {
        let mut names: HashMap<String, u32> = HashMap::new();
        for p in projects.iter() {
            *names.entry(p.name.clone()).or_default() += 1;
        }
        for p in projects.iter_mut().filter(|p| names.get(&p.name).is_some_and(|n| *n > 1)) {
            if let Some(name) = if whole { Some(p.path.clone()) } else { with_parent(p) } {
                p.name = name;
            }
        }
    }
}

/// The folder a session from `source` worked in, as projects are told apart by it: one in WSL's own
/// files with its distribution, as Windows opens it (another may have the same path).
fn project_path(source: &Source, s: &Stats) -> String {
    let cwd = s.cwd.clone().unwrap_or_else(|| crate::projects::UNKNOWN.into());
    match &source.distro {
        Some(distro) if crate::projects::only_in_wsl(&cwd) => {
            crate::registry::wsl_path(distro, &cwd).display().to_string()
        }
        _ => cwd,
    }
}

/// A session in lists.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionInfo {
    pub id: String,
    pub title: String,
    /// Its folder's name, and its agent's.
    pub project: String,
    /// The folder it worked in.
    pub path: String,
    pub distro: Option<String>,
    pub first_at: Option<i64>,
    pub last_at: Option<i64>,
    pub prompts: u32,
    pub output: u64,
    pub errors: u32,
    /// At API prices, subagents included (dollars).
    pub cost: f64,
    pub size: Size,
    pub archived: bool,
    /// Its transcript is gone: from kept statistics.
    pub kept: bool,
}

/// A turn in lists, with its session.
#[derive(Clone, Debug, PartialEq)]
pub struct TurnRow {
    pub id: String,
    pub title: String,
    pub turn: Turn,
}

/// What a session did per hour, by when each hour starts: the active hours only.
/// (Local hours: some time zones are half an hour off the full one.)
pub fn hourly(s: &Stats, offset: Offset) -> BTreeMap<i64, Activity> {
    let mut hourly: BTreeMap<i64, Activity> = BTreeMap::new();
    let hour = |t: i64| t - (t + offset(t)).rem_euclid(HOUR);
    for p in &s.prompts {
        hourly.entry(hour(p.at)).or_default().prompts += 1;
    }
    for r in &s.replies {
        let a = hourly.entry(hour(r.at)).or_default();
        a.replies += 1;
        a.output += r.tokens.output;
        a.cost += s.reply_cost(r);
    }
    for c in &s.calls {
        let a = hourly.entry(hour(c.at)).or_default();
        a.tool_calls += 1;
        a.errors += u32::from(c.error.is_some() && !c.declined());
    }
    hourly
}

/// A session's `most` longest turns, the longest first; one that took no time isn't listed.
pub fn longest_turns(s: &Stats, most: usize) -> Vec<Turn> {
    let mut turns = s.turns();
    turns.retain(|t| t.secs > 0);
    turns.sort_by_key(|t| std::cmp::Reverse(t.secs));
    turns.truncate(most);
    turns
}

/// Failures that look alike.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub signature: String,
    pub count: u32,
    /// The latest one's detail and error.
    pub example: Call,
}

/// Groups failed calls by [`Call::signature`], most frequent first.
pub fn failures<'a>(calls: impl Iterator<Item = &'a Call>) -> Vec<Failure> {
    let mut by: HashMap<String, Failure> = HashMap::new();
    for c in calls {
        if let Some(sig) = c.signature() {
            let f = by.entry(sig.clone()).or_insert_with(|| Failure { signature: sig, count: 0, example: c.clone() });
            f.count += 1;
            if c.at >= f.example.at {
                f.example = c.clone();
            }
        }
    }
    let mut v: Vec<Failure> = by.into_values().collect();
    v.sort_by(|a, b| b.count.cmp(&a.count).then(a.signature.cmp(&b.signature)));
    v
}

/// What the sessions of one agent did in a period, subagents included.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentUse {
    pub agent: Provider,
    pub sessions: u32,
    pub prompts: u32,
    pub output: u64,
    /// At API prices (dollars).
    pub cost: f64,
    /// How long it worked (seconds).
    pub working: i64,
}

impl AgentUse {
    /// Adds a session of `agent` to its part of `all`.
    fn count(all: &mut Vec<AgentUse>, agent: Provider, sum: &Summary) {
        let i = all.iter().position(|a| a.agent == agent).unwrap_or_else(|| {
            all.push(AgentUse { agent, sessions: 0, prompts: 0, output: 0, cost: 0.0, working: 0 });
            all.len() - 1
        });
        if let Some(a) = all.get_mut(i) {
            a.sessions += 1;
            a.prompts += sum.prompts;
            a.output += sum.output();
            a.cost += sum.total_cost();
            a.working += sum.working_secs();
        }
    }
}

/// All sessions in a period.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overview {
    pub from: i64,
    pub to: i64,
    pub sessions: u32,
    pub summary: Summary,
    /// Hours with any activity.
    pub active_hours: u32,
    /// The first of them.
    pub first_at: Option<i64>,
    /// Length of one chart bucket (an hour, a day or a week).
    pub bucket: i64,
    /// Chart buckets, oldest first: (start, activity).
    pub buckets: Vec<(i64, Activity)>,
    /// Prompts and replies by local weekday (Monday first) and hour.
    pub heat: Vec<[u32; 24]>,
    pub projects: Vec<Project>,
    /// One project's overview: the folders combined with it.
    pub combined: Vec<String>,
    pub tools: Vec<(String, u32)>,
    /// By tokens written, the most first; subagents included.
    pub models: Vec<ModelUse>,
    pub commands: Vec<(String, u32)>,
    /// What each agent did, the one that wrote the most first.
    pub agents: Vec<AgentUse>,
    /// The sessions that wrote the most.
    pub top: Vec<SessionInfo>,
    /// The longest turns.
    pub longest: Vec<TurnRow>,
    /// Failures that happened most often.
    pub failures: Vec<Failure>,
    /// The same sums for the time just before, as long as this period.
    pub previous: Option<Summary>,
    /// Sessions started in the period: (when, starting context in tokens).
    pub starts: Vec<(i64, u64)>,
    /// What the latest of them loaded, and its starting context.
    pub setup: Option<(crate::setup::Setup, u64)>,
    /// Memory files over all projects.
    pub memory_files: Option<u32>,
}

fn sorted<K: Clone + Ord, V: Copy + Ord>(map: &HashMap<K, V>) -> Vec<(K, V)> {
    let mut v: Vec<(K, V)> = map.iter().map(|(k, v)| (k.clone(), *v)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

/// The programs a shell command runs, e.g. `git` and `cargo` for
/// `cd x && git status && cargo build`.
fn programs(command: &str) -> Vec<String> {
    // With a here-document, the lines after the first are its text, not commands.
    let first = command.split(" ↵ ").next().unwrap_or(command);
    let command = if first.contains("<<") { first } else { command };
    command
        .split("&&")
        .flat_map(|s| s.split("||"))
        // Not at pipes: `| head` and `| grep` would drown out the rest.
        .flat_map(|s| s.split([';', '↵']))
        .map(|s| s.split('|').next().unwrap_or(s))
        .filter_map(|part| {
            let word = part.split_whitespace().find(|w| !w.contains('='))?;
            let word = word.trim_matches(['"', '\'', '(', ')', '&', '{', '}']);
            let name = word.rsplit(['\\', '/']).next().unwrap_or(word);
            let name = name.strip_suffix(".exe").unwrap_or(name).to_ascii_lowercase();
            // Changing directories isn't what a command is about.
            let skip = name.is_empty()
                || matches!(name.as_str(), "cd" | "pushd" | "popd" | "set-location" | "sl" | "push-location")
                || !name.chars().next().is_some_and(char::is_alphanumeric);
            (!skip).then_some(name)
        })
        .collect()
}

/// Everything in `from..to` over all sessions in `roots`. `offset` places
/// hours and day boundaries in local time.
pub fn overview(roots: &[Source], from: i64, to: i64, offset: Offset, archived: &HashSet<String>) -> Overview {
    overview_of(roots, from, to, offset, archived, None)
}

/// [`overview`] of one project's sessions (by its folder, with those combined with it), or of all.
pub fn overview_of(
    roots: &[Source],
    from: i64,
    to: i64,
    offset: Offset,
    archived: &HashSet<String>,
    project: Option<&str>,
) -> Overview {
    let groups = crate::projects::load();
    let only = project.map(|p| crate::projects::key(groups.main_of(p)));
    let mut tally = Tally::new(from, to, offset);
    for found in transcripts(roots, from) {
        let Some(s) = found.stats() else { continue };
        if s.last_at.is_none_or(|t| t < from) || s.first_at.is_some_and(|t| t >= to) {
            continue;
        }
        let path = project_path(found.source, &s);
        let main = groups.main_of(&path);
        if only.as_ref().is_some_and(|p| *p != crate::projects::key(main)) {
            continue;
        }
        let agents = found.agents();
        let mut sum = s.summary(from, to);
        (sum.agent_output, sum.agent_cost) = agent_work(&agents, from, to);
        if sum.prompts == 0 && sum.replies == 0 {
            continue;
        }
        tally.session(&s, &agents, &sum, &found.id);
        tally.project(main, &sum);
        tally.top.push(SessionInfo {
            id: found.id.clone(),
            title: s.display_title(),
            project: format!("{}{}", project_name(&path), Provider::of(&found.id).tag()),
            path,
            distro: found.source.distro.clone(),
            first_at: s.first_at,
            last_at: s.last_at,
            prompts: sum.prompts,
            output: sum.output(),
            errors: sum.errors,
            cost: sum.total_cost(),
            size: Size::default(),
            archived: archived.contains(&found.id),
            kept: found.kept,
        });
    }
    let mut o = tally.finish();
    o.memory_files = claude_on().then(|| memory_files(roots));
    o.combined = project.map(|p| groups.others(p).to_vec()).unwrap_or_default();
    o
}

/// The overview of `period` as of `now`, of all sessions or of one `project`'s, with the sums of
/// the time before it to compare with ([`previous_range`]).
pub fn overview_compared(
    roots: &[Source],
    period: Period,
    now: i64,
    offset: Offset,
    archived: &HashSet<String>,
    project: Option<&str>,
) -> Overview {
    let (from, to) = (period.start(day_start_at(now, offset), offset), now + 1);
    let mut o = overview_of(roots, from, to, offset, archived, project);
    if let Some((from, to)) = previous_range(period, from, to, offset) {
        o.previous = Some(overview_of(roots, from, to, offset, archived, project).summary);
    }
    o
}

/// Where a time is in its local week and day: (weekday, Monday first; hour).
fn weekday_and_hour(t: i64, offset: Offset) -> (usize, usize) {
    let l = t + offset(t);
    // 1970-01-01 was a Thursday: Monday is 0.
    ((l.div_euclid(DAY) + 3).rem_euclid(7) as usize, (l.rem_euclid(DAY) / HOUR) as usize)
}

/// What the overview adds up, session by session, before it is sorted and put
/// into the chart's buckets.
struct Tally<'a> {
    from: i64,
    to: i64,
    offset: Offset<'a>,
    o: Overview,
    /// By folder, as it's compared.
    projects: HashMap<String, Project>,
    tools: HashMap<String, u32>,
    models: HashMap<String, ModelUse>,
    commands: HashMap<String, u32>,
    /// Files changed and read, each once over all sessions.
    files: HashSet<String>,
    read: HashSet<String>,
    /// Activity per local hour; the buckets are filled once the range is known.
    hourly: HashMap<i64, Activity>,
    top: Vec<SessionInfo>,
    longest: Vec<TurnRow>,
    failed: Vec<Call>,
    /// The latest session started in the period: when, what it loaded, its starting context.
    latest: Option<(i64, crate::setup::Setup, u64)>,
}

impl<'a> Tally<'a> {
    fn new(from: i64, to: i64, offset: Offset<'a>) -> Self {
        Tally {
            from,
            to,
            offset,
            o: Overview { from, to, heat: vec![[0; 24]; 7], ..Default::default() },
            projects: HashMap::new(),
            tools: HashMap::new(),
            models: HashMap::new(),
            commands: HashMap::new(),
            files: HashSet::new(),
            read: HashSet::new(),
            hourly: HashMap::new(),
            top: Vec::new(),
            longest: Vec::new(),
            failed: Vec::new(),
            latest: None,
        }
    }

    /// Whether a time is in the period (a check that doesn't hold on to the tally).
    fn inside(&self) -> impl Fn(i64) -> bool + use<> {
        let (from, to) = (self.from, self.to);
        move |at| at >= from && at < to
    }

    /// The activity of the local hour `t` is in (not UTC's hour: some time
    /// zones are half an hour off).
    fn hour(&mut self, t: i64) -> &mut Activity {
        let start = t - (t + (self.offset)(t)).rem_euclid(HOUR);
        self.hourly.entry(start).or_default()
    }

    /// One more prompt or reply at `t`, for "when you work".
    fn heat(&mut self, t: i64) {
        let (day, hour) = weekday_and_hour(t, self.offset);
        if let Some(cell) = self.o.heat.get_mut(day).and_then(|row| row.get_mut(hour)) {
            *cell += 1;
        }
    }

    fn use_model(&mut self, model: Option<&str>, r: &Reply, cost: f64) {
        ModelUse::count(&mut self.models, model, r, cost);
    }

    /// Adds a session: `sum` is its summary for the period, `agents` its subagents' replies.
    fn session(&mut self, s: &Stats, agents: &[Arc<Stats>], sum: &Summary, id: &str) {
        self.o.sessions += 1;
        self.o.summary.add(sum);
        AgentUse::count(&mut self.o.agents, Provider::of(id), sum);
        self.start(s);
        let inside = self.inside();
        for p in s.prompts.iter().filter(|p| inside(p.at)) {
            self.hour(p.at).prompts += 1;
            self.heat(p.at);
        }
        self.turns(s, id);
        self.failed.extend(s.calls.iter().filter(|c| inside(c.at) && c.signature().is_some()).cloned());
        self.replies(s, agents);
        for c in s.calls.iter().filter(|c| inside(c.at)) {
            self.call(c);
        }
    }

    /// The same session for its project, the one of the folder `main`.
    fn project(&mut self, main: &str, sum: &Summary) {
        let p = self.projects.entry(crate::projects::key(main)).or_insert_with(|| Project {
            name: project_name(main),
            path: main.to_string(),
            output: 0,
            sessions: 0,
        });
        p.output += sum.output();
        p.sessions += 1;
    }

    /// A session that started in the period: its starting context, and what it
    /// loaded if it's the latest.
    fn start(&mut self, s: &Stats) {
        let inside = self.inside();
        let (Some(at), Some(context)) = (s.first_at.filter(|&t| inside(t)), s.starting_context()) else {
            return;
        };
        self.o.starts.push((at, context));
        if s.setup.known && self.latest.as_ref().is_none_or(|(t, _, _)| at > *t) {
            self.latest = Some((at, s.setup.clone(), context));
        }
    }

    /// The session's turns among the eight longest.
    fn turns(&mut self, s: &Stats, id: &str) {
        let (title, inside) = (s.display_title(), self.inside());
        let turns = s.turns().into_iter().filter(|t| inside(t.at) && t.secs > 0);
        self.longest.extend(turns.map(|turn| TurnRow { id: id.to_string(), title: title.clone(), turn }));
        self.longest.sort_by_key(|t| std::cmp::Reverse(t.turn.secs));
        self.longest.truncate(8);
    }

    /// The session's replies and its subagents'.
    fn replies(&mut self, s: &Stats, agents: &[Arc<Stats>]) {
        let inside = self.inside();
        for r in s.replies.iter().filter(|r| inside(r.at)) {
            let cost = s.reply_cost(r);
            let a = self.hour(r.at);
            a.replies += 1;
            a.output += r.tokens.output;
            a.cost += cost;
            self.heat(r.at);
            self.use_model(s.model(r), r, cost);
        }
        for agent in agents {
            for r in agent.replies.iter().filter(|r| inside(r.at)) {
                let cost = agent.reply_cost(r);
                let a = self.hour(r.at);
                a.agent_output += r.tokens.output;
                a.cost += cost;
                self.use_model(agent.model(r), r, cost);
            }
        }
    }

    /// One tool call: its hour, its tool, the programs of a shell command, its file.
    fn call(&mut self, c: &Call) {
        let a = self.hour(c.at);
        a.tool_calls += 1;
        a.errors += u32::from(c.error.is_some() && !c.declined());
        *self.tools.entry(c.tool.clone()).or_default() += 1;
        if c.shell() {
            for p in programs(&c.detail) {
                *self.commands.entry(p).or_default() += 1;
            }
        }
        // A call that failed or was declined changed and read nothing.
        match c.path.as_ref().filter(|_| c.error.is_none()) {
            Some(p) if c.edits() => drop(self.files.insert(p.clone())),
            Some(p) if c.tool == "Read" => drop(self.read.insert(p.clone())),
            _ => {}
        }
    }

    /// The overview: everything sorted, the best of each list, the chart's buckets.
    fn finish(self) -> Overview {
        let Tally { from, to, offset, mut o, projects, tools, models, commands, files, read, hourly, .. } = self;
        o.longest = self.longest;
        o.starts.sort_unstable();
        o.setup = self.latest.map(|(_, s, c)| (s, c));
        o.failures = failures(self.failed.iter());
        o.failures.truncate(8);
        // Distinct over all sessions, not summed per session.
        o.summary.files_changed = files.len() as u32;
        o.summary.files_read = read.len() as u32;
        o.active_hours = hourly.values().filter(|a| a.prompts + a.replies > 0).count() as u32;
        // (Things without a time of their own have the time 0.)
        o.first_at = hourly.iter().filter(|(h, a)| **h > 0 && a.prompts + a.replies > 0).map(|(h, _)| *h).min();
        (o.bucket, o.buckets) = buckets(hourly, from, to, offset);
        o.agents.sort_by(|a, b| b.output.cmp(&a.output).then(a.agent.cmp(&b.agent)));
        o.tools = sorted(&tools);
        o.models = ModelUse::ranked(models);
        o.commands = sorted(&commands);
        let mut p: Vec<Project> = projects.into_values().collect();
        tell_apart(&mut p);
        p.sort_by(|a, b| b.output.cmp(&a.output).then(a.name.cmp(&b.name)).then(a.path.cmp(&b.path)));
        o.projects = p;
        let mut top = self.top;
        top.sort_by_key(|s| std::cmp::Reverse(s.output));
        top.truncate(8);
        o.top = top;
        o
    }
}

/// The chart's buckets for `from..to` and their length: hours for a day, days
/// for up to two months, else weeks; filled from the activity per hour.
fn buckets(mut hourly: HashMap<i64, Activity>, from: i64, to: i64, offset: Offset) -> (i64, Vec<(i64, Activity)>) {
    // `from` is a local midnight; for all time, start at the first active day.
    // Things without a time of their own (0) don't start all time in 1970.
    hourly.retain(|h, _| *h > 0);
    let first = if from > 0 {
        from
    } else {
        hourly.keys().min().map_or(day_start_at(to, offset), |&h| day_start_at(h, offset))
    };
    // One day (today, with its 23 or 25 hours on a clock change): by the hour.
    let bucket = if day_start_at(to - 1, offset) <= first {
        HOUR
    } else if to - first <= 62 * DAY {
        DAY
    } else {
        WEEK
    };
    let start = if bucket == WEEK {
        // Weeks start on Monday.
        day_start_at(first - weekday_and_hour(first, offset).0 as i64 * DAY + DAY / 2, offset)
    } else {
        first
    };
    // Days and weeks start at local midnights: a day with a clock change is
    // an hour shorter or longer, so the steps aren't all the same length.
    let step = |i: usize| match bucket {
        HOUR => start + i as i64 * HOUR,
        _ => day_start_at(start + i as i64 * bucket + DAY / 2, offset),
    };
    // A day is shown whole (to its next midnight), later hours empty.
    let end = if bucket == HOUR { day_start_at(start + DAY + DAY / 2, offset) } else { to };
    let mut n = 1;
    while n < 400 && step(n) < end {
        n += 1;
    }
    let mut buckets: Vec<(i64, Activity)> = (0..n).map(|i| (step(i), Activity::default())).collect();
    let after = step(n);
    for (h, a) in hourly {
        // The last bucket that starts at or before the hour.
        let at = buckets.partition_point(|(from, _)| *from <= h).checked_sub(1).filter(|_| h < after);
        if let Some((_, b)) = at.and_then(|i| buckets.get_mut(i)) {
            b.prompts += a.prompts;
            b.replies += a.replies;
            b.output += a.output;
            b.agent_output += a.agent_output;
            b.tool_calls += a.tool_calls;
            b.errors += a.errors;
            b.cost += a.cost;
        }
    }
    (bucket, buckets)
}

/// Every week with a prompt or a reply in it, the latest first, summed up like
/// the overview of that week (Monday 00:00 to Monday 00:00, local time).
pub fn weeks(roots: &[Source], offset: Offset) -> Vec<crate::alerts::Week> {
    weeks_until(roots, offset, crate::os::now_ms() / 1000 + DAY)
}

/// The first week looked at: before Claude Code (2020). A damaged time in a transcript (the
/// year 1, or 9999) would take thousands of weeks to go through.
const WEEKS_FROM: i64 = 1_577_836_800;

/// [`weeks`], none that starts after `until`.
fn weeks_until(roots: &[Source], offset: Offset, until: i64) -> Vec<crate::alerts::Week> {
    let mut by: HashMap<i64, (u32, Summary, Vec<AgentUse>)> = HashMap::new();
    for found in transcripts(roots, 0) {
        let Some(s) = found.stats() else { continue };
        let (Some(first), Some(last)) = (s.first_at, s.last_at) else { continue };
        let agents = found.agents();
        let mut start = crate::alerts::week_of(first.max(WEEKS_FROM), offset);
        while start <= last.min(until) {
            let end = crate::alerts::next_week(start, offset);
            let mut sum = s.summary(start, end);
            (sum.agent_output, sum.agent_cost) = agent_work(&agents, start, end);
            if sum.prompts > 0 || sum.replies > 0 {
                let (sessions, all, parts) = by.entry(start).or_default();
                *sessions += 1;
                all.add(&sum);
                AgentUse::count(parts, Provider::of(&found.id), &sum);
            }
            start = end;
        }
    }
    let mut weeks: Vec<crate::alerts::Week> = by
        .into_iter()
        .map(|(start, (sessions, s, parts))| crate::alerts::Week {
            start,
            sessions,
            prompts: s.prompts,
            tokens: s.output(),
            cost: s.total_cost(),
            working: s.working_secs(),
            agents: crate::alerts::AgentWeek::of(&parts),
        })
        .collect();
    weeks.sort_by_key(|w| std::cmp::Reverse(w.start));
    weeks
}

fn memory_files(roots: &[Source]) -> u32 {
    roots
        .iter()
        .flat_map(|s| std::fs::read_dir(s.config_dir.join("projects")).into_iter().flatten().flatten())
        .map(|folder| crate::setup::memory_files(&folder.path()))
        .sum()
}

/// A tool call in a list, with the session it belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct CallRow {
    pub call: Call,
    pub session: Option<(String, String)>,
}

/// Every tool call in `from..to` over all sessions, newest first.
pub fn calls(roots: &[Source], from: i64, to: i64) -> Vec<CallRow> {
    let mut out = Vec::new();
    for found in transcripts(roots, from) {
        let Some(s) = found.stats() else { continue };
        let title = s.display_title();
        out.extend(
            s.calls
                .iter()
                .filter(|c| c.at >= from && c.at < to)
                .map(|c| CallRow { call: c.clone(), session: Some((found.id.clone(), title.clone())) }),
        );
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.call.at));
    out
}

/// A session's own tool calls, newest first (all of one session: the rows don't name it).
pub fn session_calls(stats: &Stats) -> Vec<CallRow> {
    stats.calls.iter().rev().map(|c| CallRow { call: c.clone(), session: None }).collect()
}

/// A file in a list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileRow {
    pub path: String,
    pub edits: u32,
    pub reads: u32,
    pub added: u64,
    pub removed: u64,
    pub last_at: i64,
    /// WSL distribution, for Linux paths.
    pub distro: Option<String>,
}

fn add_files(map: &mut HashMap<String, FileRow>, calls: &[Call], from: i64, to: i64, distro: Option<&String>) {
    // Calls that failed or were declined changed and read nothing.
    for c in calls.iter().filter(|c| c.at >= from && c.at < to && c.error.is_none()) {
        let Some(p) = &c.path else { continue };
        let f = map.entry(p.clone()).or_insert_with(|| FileRow {
            path: p.clone(),
            distro: distro.cloned(),
            ..Default::default()
        });
        if c.edits() {
            f.edits += 1;
            f.added += u64::from(c.added);
            f.removed += u64::from(c.removed);
        } else {
            f.reads += 1;
        }
        f.last_at = f.last_at.max(c.at);
    }
}

fn file_list(map: HashMap<String, FileRow>) -> Vec<FileRow> {
    let mut v: Vec<FileRow> = map.into_values().collect();
    v.sort_by(|a, b| b.edits.cmp(&a.edits).then(b.reads.cmp(&a.reads)).then(a.path.cmp(&b.path)));
    v
}

/// Files a session read or changed.
pub fn session_files(stats: &Stats, distro: Option<&String>) -> Vec<FileRow> {
    let mut map = HashMap::new();
    add_files(&mut map, &stats.calls, i64::MIN, i64::MAX, distro);
    file_list(map)
}

/// Files read or changed in `from..to` over all sessions.
pub fn files(roots: &[Source], from: i64, to: i64) -> Vec<FileRow> {
    let mut map = HashMap::new();
    for found in transcripts(roots, from) {
        if let Some(s) = found.stats() {
            add_files(&mut map, &s.calls, from, to, found.source.distro.as_ref());
        }
    }
    file_list(map)
}

/// Every session, most recent first.
pub fn sessions(roots: &[Source], archived: &HashSet<String>) -> Vec<SessionInfo> {
    sessions_of(roots, None, archived)
}

/// The sessions the overview of `from..to` counts, with what they did then, the latest first.
pub fn sessions_in(roots: &[Source], from: i64, to: i64, archived: &HashSet<String>) -> Vec<SessionInfo> {
    sessions_of(roots, Some((from, to)), archived)
}

fn sessions_of(roots: &[Source], range: Option<(i64, i64)>, archived: &HashSet<String>) -> Vec<SessionInfo> {
    let (from, to) = range.unwrap_or((i64::MIN, i64::MAX));
    let mut out: Vec<SessionInfo> = transcripts(roots, range.map_or(0, |(from, _)| from))
        .into_iter()
        .filter_map(|found| {
            let s = found.stats()?;
            let sum = s.summary(from, to);
            // As the overview counts them (`overview_of`).
            let outside = s.last_at.is_none_or(|t| t < from) || s.first_at.is_some_and(|t| t >= to);
            if range.is_some() && (outside || (sum.prompts == 0 && sum.replies == 0)) {
                return None;
            }
            // What Claude Code's files take on disk; kept statistics take none of it.
            let mut size = Size::default();
            if !found.kept {
                size.add(size_of(&found.path));
                size.add(size_of(&found.path.with_extension("")));
            }
            let (agent_output, agent_cost) = agent_work(&found.agents(), from, to);
            let path = project_path(found.source, &s);
            Some(SessionInfo {
                title: s.display_title(),
                // Told apart in the list of all sessions.
                project: format!("{}{}", project_name(&path), Provider::of(&found.id).tag()),
                path,
                distro: found.source.distro.clone(),
                first_at: s.first_at,
                last_at: s.last_at,
                prompts: sum.prompts,
                output: sum.tokens.output + agent_output,
                cost: sum.cost + agent_cost,
                errors: sum.errors,
                size,
                archived: archived.contains(&found.id),
                kept: found.kept,
                id: found.id,
            })
        })
        .filter(|s| range.is_some() || s.prompts > 0 || s.output > 0)
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.last_at));
    out
}

/// Disk usage of one config folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Storage {
    pub label: String,
    pub dir: PathBuf,
    pub total: Size,
    /// Top-level files and folders, largest first.
    pub entries: Vec<Usage>,
    /// Transcript folders per project, largest first.
    pub projects: Vec<Usage>,
}

/// What this PC's own Claude Code folder is called next to WSL's: the system's name.
fn this_system() -> String {
    crate::os::system::name()
}

/// How much space the agents' files take: Claude Code's in each of `roots` (while it's on), and
/// Codex's.
pub fn storage(roots: &[Source]) -> Vec<Storage> {
    storage_of(if claude_on() { roots } else { &[] })
}

fn storage_of(roots: &[Source]) -> Vec<Storage> {
    let codex = crate::codex_stats::home().and_then(|dir| {
        let entries = std::fs::read_dir(&dir).ok()?.flatten().map(|e| {
            let size = size_of(&e.path());
            Usage::new(e.file_name().to_string_lossy(), e.path(), size)
        });
        let mut entries: Vec<Usage> = entries.collect();
        entries.sort_by_key(|u| std::cmp::Reverse(u.size.bytes));
        let mut total = Size::default();
        entries.iter().for_each(|u| total.add(u.size));
        Some(Storage { label: Provider::Codex.name().into(), dir, total, entries, projects: Vec::new() })
    });
    roots
        .iter()
        .filter_map(|source| {
            let entries = std::fs::read_dir(&source.config_dir).ok()?;
            let mut s = Storage {
                label: source.distro.as_ref().map_or(this_system(), |d| format!("WSL · {d}")),
                dir: source.config_dir.clone(),
                total: Size::default(),
                entries: Vec::new(),
                projects: Vec::new(),
            };
            for e in entries.flatten() {
                let path = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                let size = if name == "projects" {
                    // Per project, so each can be listed.
                    let mut total = Size::default();
                    for p in std::fs::read_dir(&path).into_iter().flatten().flatten() {
                        let size = size_of(&p.path());
                        total.add(size);
                        s.projects.push(Usage::new(p.file_name().to_string_lossy(), p.path(), size));
                    }
                    total
                } else {
                    size_of(&path)
                };
                s.total.add(size);
                s.entries.push(Usage::new(name, path, size));
            }
            s.entries.sort_by_key(|u| std::cmp::Reverse(u.size.bytes));
            s.projects.sort_by_key(|u| std::cmp::Reverse(u.size.bytes));
            Some(s)
        })
        .chain(codex)
        .collect()
}

/// `n` bytes in a short form: `812 KB`, `1.6 GB`.
pub fn bytes(n: u64) -> String {
    let n = n as f64;
    match n {
        n if n >= 1e9 => format!("{:.1} GB", n / 1e9),
        n if n >= 1e6 => format!("{:.0} MB", n / 1e6),
        n if n >= 1e3 => format!("{:.0} KB", n / 1e3),
        n => format!("{n:.0} B"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assistant(id: &str, at: &str, out: u64, ctx: u64, tools: &str) -> String {
        format!(
            r#"{{"type":"assistant","cwd":"C:\\p\\proj","timestamp":"{at}","message":{{"id":"{id}","model":"claude-opus-5-5","usage":{{"input_tokens":1,"cache_read_input_tokens":{ctx},"cache_creation_input_tokens":0,"output_tokens":{out},"output_tokens_details":{{"thinking_tokens":5}}}},"content":[{tools}]}}}}"#
        )
    }

    /// With Claude Code switched off, neither its transcripts nor what was kept of them count.
    #[test]
    fn claude_switched_off_leaves_its_transcripts_out() {
        let dir = std::env::temp_dir().join(format!("trayward-stats-off-{}", std::process::id()));
        let project = dir.join("projects").join("p");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("s1.jsonl"), "{}\n").unwrap();
        let roots = [Source { distro: Some("trayward-test-off".into()), config_dir: dir.clone() }];
        let on: Vec<String> = transcripts_of(&roots, 0, true).into_iter().map(|f| f.id).collect();
        let off = transcripts_of(&roots, 0, false).len();
        // Nor is one of them found, or its page counted, by its id.
        let by_id = [true, false]
            .map(|claude| (locate_of(&roots, "s1", claude).is_some(), session_of(&roots, "s1", claude).is_some()));
        assert_eq!(by_id, [(true, true), (false, false)]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((on, off), (vec!["s1".to_string()], 0));
    }

    /// The same path in two distributions is two projects; the same folder of Windows, one.
    #[cfg(windows)]
    #[test]
    fn distributions_have_projects_of_their_own() {
        let path = |distro: Option<&str>, cwd: &str| {
            let source = Source { distro: distro.map(Into::into), config_dir: PathBuf::new() };
            project_path(&source, &Stats { cwd: Some(cwd.into()), ..Stats::default() })
        };
        let (ubuntu, debian) = (path(Some("Ubuntu"), "/home/me/app"), path(Some("Debian"), "/home/me/app"));
        assert_eq!(ubuntu, r"\\wsl.localhost\Ubuntu\home\me\app");
        assert!(!crate::projects::same(&ubuntu, &debian));
        assert_eq!(project_name(&ubuntu), "app");
        // Opened from Windows through its share: the same.
        assert!(crate::projects::same(&ubuntu, &path(None, r"\\wsl$\ubuntu\home\me\app")));
        assert!(crate::projects::same(
            &path(Some("Ubuntu"), "/mnt/c/dev/app"),
            &path(Some("Debian"), "/mnt/c/dev/app")
        ));
        assert_eq!(path(Some("Ubuntu"), "/mnt/c/dev/app"), "/mnt/c/dev/app");
        let unknown = Source { distro: Some("Ubuntu".into()), config_dir: PathBuf::new() };
        assert_eq!(project_path(&unknown, &Stats::default()), crate::projects::UNKNOWN);
    }

    fn sample() -> Stats {
        let mut s = Stats::default();
        s.line(r#"{"type":"user","timestamp":"2026-11-11T10:00:00Z","message":{"content":"fix the bug"}}"#);
        s.line(&assistant(
            "m1",
            "2026-11-11T10:00:05Z",
            100,
            1000,
            r#"{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"a.rs","old_string":"x","new_string":"y\nz"}}"#,
        ));
        s.line(&assistant(
            "m1",
            "2026-11-11T10:00:06Z",
            100,
            1000,
            r#"{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"cd x && git commit -m hi | cat"}}"#,
        ));
        s.line(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","is_error":true,"content":"<tool_use_error>boom\nmore</tool_use_error>"}]}}"#);
        s.line(&assistant(
            "m2",
            "2026-11-11T11:30:00Z",
            50,
            2000,
            r#"{"type":"tool_use","id":"t3","name":"Agent","input":{"subagent_type":"Explore","description":"look"}}"#,
        ));
        s.line(r#"{"type":"user","isMeta":true,"message":{"content":"meta"}}"#);
        s.line(r#"{"type":"user","message":{"content":"<command-name>/clear</command-name>"}}"#);
        s.line(r#"{"type":"system","subtype":"compact_boundary","timestamp":"2026-11-11T11:00:00Z"}"#);
        s.line(r#"{"type":"ai-title","aiTitle":"Bug fix"}"#);
        s
    }

    #[test]
    fn a_forks_transcript_starts_with_another_sessions_reply() {
        let mut s = Stats::default();
        s.line(
            r#"{"type":"fork-context-ref","agentId":"a1","parentSessionId":"abc","parentLastUuid":"u1","contextLength":869}"#,
        );
        // The reply of the session that started the fork, with the same id as there.
        let agent =
            r#"{"type":"tool_use","id":"t1","name":"Agent","input":{"subagent_type":"fork","description":"x"}}"#;
        s.line(&assistant("m1", "2026-11-11T10:00:05Z", 1691, 500, agent));
        s.line(
            r#"{"type":"user","timestamp":"2026-11-11T10:00:06Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"go"}]}}"#,
        );
        s.line(&assistant("m2", "2026-11-11T10:00:09Z", 382, 600, ""));
        assert_eq!(s.replies.iter().map(|r| r.tokens.output).collect::<Vec<_>>(), [382]);
        assert!(s.calls.is_empty());
        // Any other transcript's first reply is its own.
        let mut s = Stats::default();
        s.line(&assistant("m1", "2026-11-11T10:00:05Z", 40, 0, ""));
        assert_eq!(s.replies.len(), 1);
    }

    #[test]
    fn reads_agent_metadata() {
        let (d, k, f) =
            agent_meta(r#"{"agentType":"fork","isFork":true,"description":"Taiga UI variant","toolUseId":"t1"}"#);
        assert_eq!((d.as_deref(), k.as_deref(), f), (Some("Taiga UI variant"), Some("fork"), false));
        assert!(agent_meta(r#"{"description":"x","finished":true}"#).2);
        assert_eq!(agent_meta("garbage"), (None, None, false));
    }

    #[test]
    fn counts_a_session() {
        let s = sample();
        let sum = s.summary(i64::MIN, i64::MAX);
        assert_eq!((sum.prompts, sum.replies, sum.agents, sum.errors, sum.compactions), (1, 2, 1, 1, 1));
        assert_eq!(sum.tokens.output, 150);
        assert_eq!(sum.tokens.thinking, 10);
        assert_eq!(sum.tool_calls, 3);
        assert_eq!((sum.added, sum.removed, sum.files_changed), (2, 1, 1));
        // The commit failed, so it doesn't count.
        assert_eq!(sum.commits, 0);
        assert_eq!(s.calls[1].error.as_deref(), Some("boom ↵ more"));
        assert_eq!(s.calls[2].detail, "Explore: look");
        assert_eq!(s.title.as_deref(), Some("Bug fix"));
        assert_eq!(s.first_prompt.as_deref(), Some("fix the bug"));
        assert_eq!(s.cwd.as_deref(), Some("C:\\p\\proj"));
        assert_eq!(s.main_model().as_deref(), Some("Opus 5.5"));
        let hit = sum.tokens.cache_hit().unwrap();
        assert!((hit - 3000.0 / 3002.0).abs() < 1e-9);
        assert_eq!(s.last_at.unwrap() - s.first_at.unwrap(), 5400);
    }

    #[test]
    fn reads_a_copilot_session() {
        let line = |kind: &str, at: &str, data: &str| {
            format!(r#"{{"type":"{kind}","data":{data},"id":"e","timestamp":"2026-11-12T{at}.000Z","parentId":null}}"#)
        };
        let mut s = Stats::default();
        for l in [
            line("session.start", "10:00:00", r#"{"sessionId":"s1","context":{"cwd":"C:\\work\\shop"}}"#),
            line("hook.start", "10:00:01", r#"{"hookType":"sessionStart"}"#),
            line("user.message", "10:00:05", r#"{"content":"Fix the cart total\nand its test"}"#),
            line(
                "session.usage_record",
                "10:00:20",
                r#"{"usage":{"model":"gpt-6-luna","modelDisplayName":"GPT-6 Luna","inputTokens":31125,"outputTokens":377,"cacheReadTokens":2304,"cacheWriteTokens":0,"reasoningTokens":256,"cost":1.0}}"#,
            ),
            line(
                "tool.execution_start",
                "10:00:21",
                r#"{"toolCallId":"c1","toolName":"powershell","arguments":{"command":"git commit -m fix"}}"#,
            ),
            line(
                "tool.execution_complete",
                "10:00:25",
                r#"{"toolCallId":"c1","success":false,"error":{"message":"nothing to commit"}}"#,
            ),
            line(
                "tool.execution_start",
                "10:00:26",
                r#"{"toolCallId":"c2","toolName":"edit","arguments":{"path":"C:\\work\\shop\\cart.rs","old_str":"a","new_str":"b\nc"}}"#,
            ),
            line("tool.execution_complete", "10:00:27", r#"{"toolCallId":"c2","success":true}"#),
            // Written again, cut off, unknown: no harm.
            line("tool.execution_start", "10:00:26", r#"{"toolCallId":"c2","toolName":"edit","arguments":{}}"#),
            r#"{"type":"session.usage_record","data":{"usage":"#.to_string(),
            line("session.usage_record", "10:00:30", r#"{"usage":"soon"}"#),
        ] {
            s.copilot_line(&l);
        }
        let sum = s.summary(i64::MIN, i64::MAX);
        assert_eq!((sum.prompts, sum.replies, sum.tool_calls, sum.errors), (1, 1, 2, 1));
        assert_eq!((sum.tokens.output, sum.tokens.cache_read, sum.tokens.input), (377, 2304, 31125 - 2304));
        assert_eq!((sum.added, sum.removed, sum.files_changed), (2, 1, 1));
        // The commit failed, so it doesn't count.
        assert_eq!(sum.commits, 0);
        assert_eq!(s.cwd.as_deref(), Some(r"C:\work\shop"));
        assert_eq!(s.first_prompt.as_deref(), Some("Fix the cart total ↵ and its test"));
        assert_eq!(s.calls[0].error.as_deref(), Some("nothing to commit"));
        assert_eq!(s.main_model().as_deref(), Some("GPT-6 Luna"));
        assert_eq!(s.last_at.unwrap() - s.first_at.unwrap(), 27);
    }

    #[test]
    fn days_start_at_local_midnight_across_a_clock_change() {
        let at = |t: &str| crate::timefmt::parse_rfc3339(t).unwrap();
        // Central Europe, autumn: at 01:00 UTC on 25 October the clocks go from 03:00 back to 02:00.
        let switch = at("2026-10-25T01:00:00Z");
        let offset = move |t: i64| if t < switch { 7200 } else { 3600 };
        // The 25th starts at 22:00 UTC the day before, seen from before and after the change.
        assert_eq!(day_start_at(at("2026-10-24T22:30:00Z"), &offset), at("2026-10-24T22:00:00Z"));
        assert_eq!(day_start_at(at("2026-10-25T11:00:00Z"), &offset), at("2026-10-24T22:00:00Z"));
        // It has 25 hours: the 26th starts at 23:00 UTC.
        assert_eq!(day_start_at(at("2026-10-25T23:30:00Z"), &offset), at("2026-10-25T23:00:00Z"));
        assert_eq!(day_start_at(at("2026-10-25T22:30:00Z"), &offset), at("2026-10-24T22:00:00Z"));
        // A week back from the 27th is the 21st, at its own midnight (22:00 UTC, not 23:00).
        let today = day_start_at(at("2026-10-27T10:00:00Z"), &offset);
        assert_eq!(today, at("2026-10-26T23:00:00Z"));
        assert_eq!(Period::Week.start(today, &offset), at("2026-10-20T22:00:00Z"));
        assert_eq!(Period::Today.start(today, &offset), today);
    }

    #[test]
    fn today_is_compared_with_yesterday_until_the_same_time() {
        let at = |t: &str| crate::timefmt::parse_rfc3339(t).unwrap();
        let utc = |_: i64| 0;
        let (today, now) = (at("2026-11-19T00:00:00Z"), at("2026-11-19T10:00:00Z"));
        // Yesterday's morning, not its last ten hours.
        assert_eq!(
            previous_range(Period::Today, today, now, &utc),
            Some((at("2026-11-18T00:00:00Z"), at("2026-11-18T10:00:00Z")))
        );
        // The other periods: as long a time right before.
        let week = Period::Week.start(today, &utc);
        assert_eq!(previous_range(Period::Week, week, now, &utc), Some((week - (now - week), week)));
        assert_eq!(previous_range(Period::All, 0, now, &utc), None);
        // The day after the clocks went back: yesterday had 25 hours, and never reaches into today.
        let switch = at("2026-10-25T01:00:00Z");
        let offset = move |t: i64| if t < switch { 7200 } else { 3600 };
        let today = day_start_at(at("2026-10-26T10:00:00Z"), &offset);
        let before = |len: i64| previous_range(Period::Today, today, today + len, &offset).unwrap();
        assert_eq!(before(10 * HOUR), (at("2026-10-24T22:00:00Z"), at("2026-10-25T08:00:00Z")));
        assert_eq!(before(26 * HOUR), (at("2026-10-24T22:00:00Z"), today));
    }

    #[test]
    fn counts_lines_written_again_once() {
        let mut s = sample();
        let before = s.summary(i64::MIN, i64::MAX);
        let prompt =
            r#"{"type":"user","uuid":"u1","timestamp":"2026-11-11T12:00:00Z","message":{"content":"and the test"}}"#;
        s.line(prompt);
        // Claude Code wrote these again: the first reply with its tool call, and the prompt.
        s.line(&assistant(
            "m1",
            "2026-11-11T10:00:05Z",
            100,
            1000,
            r#"{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"a.rs","old_string":"x","new_string":"y\nz"}}"#,
        ));
        s.line(prompt);
        let after = s.summary(i64::MIN, i64::MAX);
        assert_eq!(after.prompts, before.prompts + 1);
        assert_eq!((after.replies, after.tool_calls), (before.replies, before.tool_calls));
        assert_eq!(after.tokens.output, before.tokens.output);
    }

    #[test]
    fn sums_a_window() {
        let s = sample();
        let at = |t: &str| crate::timefmt::parse_rfc3339(t).unwrap();
        let sum = s.summary(at("2026-11-11T11:00:00Z"), at("2026-11-11T12:00:00Z"));
        assert_eq!((sum.prompts, sum.replies, sum.tool_calls, sum.compactions), (0, 1, 1, 1));
        assert_eq!(sum.tokens.output, 50);
    }

    #[test]
    fn prices_replies() {
        let m = 1_000_000;
        let t = Tokens { input: m, output: m, cache_read: m, cache_write: m, cache_write_1h: m / 2, thinking: 0 };
        // 4 input + 20 output + 0.20 read + 0.5M at 5 (5 min) + 0.5M at 8 (1 h).
        assert!((cost("claude-opus-5-5", &t) - (4.0 + 20.0 + 0.2 + 2.5 + 4.0)).abs() < 1e-9);
        assert!((cost("claude-opus-5", &Tokens { output: m, ..Default::default() }) - 25.0).abs() < 1e-9);
        assert!((cost("claude-haiku-4-5-20251001", &Tokens { input: m, ..Default::default() }) - 1.0).abs() < 1e-9);
        assert_eq!(cost("<synthetic>", &t), 0.0);
        // Claude 3's ids have the version first.
        let output = Tokens { output: m, ..Default::default() };
        for (id, dollars) in [
            ("claude-3-7-sonnet-20250219", 15.0),
            ("claude-3-5-sonnet-20241022", 15.0),
            ("claude-3-5-haiku-20241022", 4.0),
            ("claude-3-haiku-20240307", 1.25),
            ("claude-3-opus-20240229", 75.0),
        ] {
            assert!((cost(id, &output) - dollars).abs() < 1e-9, "{id}");
        }
        assert_eq!(family_first("opus-5-5"), "opus-5-5");
        assert_eq!(family_first("3-5"), "3-5");
        assert_eq!(dollars(0.4249), "$0.42");
        assert_eq!(dollars(1234.0), "$1.2k");
    }

    #[test]
    fn groups_failures() {
        let call = |detail: &str, error: &str| Call {
            tool: "Bash".into(),
            detail: detail.into(),
            error: Some(error.into()),
            ..Default::default()
        };
        let a = call("cd x && cargo build", r"Exit code 101 ↵ error[E0308]: mismatched types in C:\x\a.rs:12");
        let b = call("cargo build --release", r"Exit code 101 ↵ error[E0277]: mismatched types in C:\y\b.rs:40");
        assert_eq!(a.signature().as_deref(), Some("cargo: error[E#]: mismatched types in …"));
        assert_eq!(a.signature(), b.signature());
        let declined = call("rm -rf x", "The user doesn't want to proceed with this tool use.");
        assert_eq!(declined.signature(), None);
        let groups = failures([a, b, declined].iter());
        assert_eq!((groups.len(), groups[0].count), (1, 2));
    }

    #[test]
    fn ends_turns_at_long_pauses() {
        let mut s = Stats::default();
        s.line(r#"{"type":"user","timestamp":"2026-11-11T10:00:00Z","message":{"content":"go"}}"#);
        s.line(&assistant("a", "2026-11-11T10:10:00Z", 1, 1, ""));
        // Hours later a background task reports back and Claude answers it.
        s.line(&assistant("b", "2026-11-11T15:00:00Z", 1, 1, ""));
        s.line(r#"{"type":"user","isCompactSummary":true,"timestamp":"2026-11-11T16:00:00Z","message":{"content":"This session is being continued"}}"#);
        let turns = s.turns();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].secs, 600);
    }

    #[test]
    fn measures_turns() {
        let s = sample();
        let turns = s.turns();
        assert_eq!(turns.len(), 1);
        assert_eq!((turns[0].secs, turns[0].prompt.as_str()), (6, "fix the bug"));
        assert_eq!(s.summary(i64::MIN, i64::MAX).median_turn(), Some(6));
    }

    #[test]
    fn finds_programs() {
        assert_eq!(programs("cd x && git status && cargo build | head"), ["git", "cargo"]);
        assert_eq!(programs("FOO=1 C:\\bin\\rg.exe -n x"), ["rg"]);
        assert_eq!(programs(r"Set-Location C:\x; npm test"), ["npm"]);
        assert_eq!(programs("cd x && python - <<'EOF' ↵ import sys ↵ print(1) ↵ EOF"), ["python"]);
        assert!(programs("").is_empty());
    }

    #[test]
    fn sums_sessions_per_project() {
        let s = |project: &str, prompts: u32, last: i64| SessionInfo {
            id: if project.contains("Copilot") { "copilot:c".into() } else { format!("{project}{last}") },
            title: String::new(),
            project: project.into(),
            path: format!("/work/{}", project.trim_end_matches(" · Copilot")),
            distro: None,
            first_at: Some(last - 100),
            last_at: Some(last),
            prompts,
            output: 1000,
            errors: 1,
            cost: 0.5,
            size: Size::default(),
            archived: false,
            kept: false,
        };
        let p = projects(&[s("shop", 3, 200), s("api", 1, 900), s("shop · Copilot", 2, 500)]);
        assert_eq!(p.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["api", "shop"]);
        let shop = &p[1];
        assert_eq!((shop.sessions, shop.prompts, shop.output, shop.errors), (2, 5, 2000, 2));
        assert_eq!((shop.first_at, shop.last_at), (Some(100), Some(500)));
        assert_eq!(
            (&p[0].agents[..], &shop.agents[..]),
            (&[Provider::Claude][..], &[Provider::Claude, Provider::Copilot][..])
        );
        assert!((shop.cost - 1.0).abs() < 1e-9);
        assert_eq!((shop.path.as_str(), shop.parts.len()), ("/work/shop", 1));
    }

    #[test]
    fn projects_called_the_same_are_told_apart() {
        let p = |path: &str| Project { name: project_name(path), path: path.into(), output: 0, sessions: 1 };
        let mut list = [p("/a/src/api"), p("/b/src/api"), p("/shop/api"), p("/docs")];
        tell_apart(&mut list);
        assert_eq!(list.map(|p| p.name), ["/a/src/api", "/b/src/api", "api · shop", "docs"]);
    }

    /// Folders of the same name are projects of their own, until the user combines them.
    #[test]
    fn combined_folders_are_one_project() {
        let dir = std::env::temp_dir().join(format!("trayward-combined-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::store::use_dir(&dir);
        let roots = [Source { distro: None, config_dir: dir.join("claude") }];
        for (i, cwd) in ["/work/shop", "/old/shop", "/work/shop/api"].iter().enumerate() {
            let folder = dir.join("claude").join("projects").join(format!("p{i}"));
            std::fs::create_dir_all(&folder).unwrap();
            let prompt = format!(
                r#"{{"type":"user","timestamp":"2026-11-11T1{i}:00:00Z","cwd":"{cwd}","message":{{"content":"hi"}}}}"#
            );
            let reply = assistant(&format!("m{i}"), &format!("2026-11-11T1{i}:00:05Z"), 100, 10, "");
            std::fs::write(folder.join(format!("s{i}.jsonl")), format!("{prompt}\n{reply}\n")).unwrap();
        }
        let of = |project| overview_of(&roots, 0, i64::MAX / 2, &|_| 0, &HashSet::new(), project);
        let names = |o: &Overview| o.projects.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&of(None)), ["api", "shop · old", "shop · work"]);
        assert_eq!(of(Some("/work/shop")).sessions, 1);

        let others = vec!["/old/shop".to_string(), "/gone".into(), "/work/shop/api".into()];
        crate::projects::change(&crate::projects::Change::Combine { main: "/work/shop".into(), others }).unwrap();
        assert_eq!(names(&of(None)), ["shop"]);
        let shop = of(Some("/work/shop"));
        assert_eq!((shop.sessions, shop.combined.len()), (3, 3));
        // Asked for by a part: the whole project.
        assert_eq!(of(Some("/old/shop")).sessions, 3);
        let list = projects(&sessions(&roots, &HashSet::new()));
        let parts: Vec<(&str, u32)> = list[0].parts.iter().map(|p| (p.path.as_str(), p.sessions)).collect();
        assert_eq!(parts, [("/work/shop", 1), ("/old/shop", 1), ("/gone", 0), ("/work/shop/api", 1)]);
        assert_eq!((list.len(), list[0].sessions), (1, 3));

        crate::projects::change(&crate::projects::Change::Unlink("/old/shop".into())).unwrap();
        assert_eq!(projects(&sessions(&roots, &HashSet::new())).len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Calls answered on a line with a failed one, or on one too big to read, aren't
    /// remembered as open. In a line too big to read, the failed one is known when it's alone.
    #[test]
    fn calls_answered_next_to_an_error_are_not_kept_open() {
        let mut s = Stats::default();
        let call = |id: &str| {
            format!(
                r#"{{"type":"assistant","timestamp":"2026-11-11T10:00:00Z","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"Read","input":{{}}}}]}}}}"#
            )
        };
        for id in ["a", "b", "c", "d"] {
            s.line(&call(id));
        }
        s.line(
            r#"{"type":"user","timestamp":"2026-11-11T10:00:01Z","message":{"content":[{"type":"tool_result","tool_use_id":"a","content":"ok"},{"type":"tool_result","tool_use_id":"b","is_error":true,"content":"boom"}]}}"#,
        );
        assert_eq!(s.calls[1].error.as_deref(), Some("boom"));
        let big = format!(
            r#"{{"type":"user","timestamp":"2026-11-11T10:00:02Z","message":{{"content":[{{"type":"tool_result","tool_use_id":"c","content":"{}"}},{{"type":"tool_result","tool_use_id":"d","is_error":true,"content":"boom"}}]}}}}"#,
            "x".repeat(MAX_RESULT_LINE)
        );
        s.line(&big);
        s.line(&big);
        assert!(s.open.is_empty(), "still open: {:?}", s.open);
        assert_eq!(s.calls.iter().filter(|c| c.error.is_some()).count(), 1, "c or d: not known which");
        s.line(&call("e"));
        s.line(&format!(
            r#"{{"type":"user","timestamp":"2026-11-11T10:00:03Z","message":{{"content":[{{"type":"tool_result","tool_use_id":"e","is_error":true,"content":"{}"}}]}}}}"#,
            "x".repeat(MAX_RESULT_LINE)
        ));
        assert!(s.calls.last().is_some_and(|c| c.error.is_some()));
        assert_eq!(s.summary(i64::MIN, i64::MAX).errors, 2, "as many as the list of failed calls has");
    }

    #[test]
    fn formats_bytes() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(812_000), "812 KB");
        assert_eq!(bytes(1_600_000_000), "1.6 GB");
    }

    /// Kept statistics bring along which calls are still open, by their place in
    /// the list. A file that doesn't fit itself (damaged, or changed by hand) must
    /// not end the app: an error for a call that isn't there is left out.
    #[test]
    fn an_error_for_a_call_that_is_not_there_is_left_out() {
        let mut s: Stats = serde_json::from_str(r#"{"open":{"t9":5,"c9":7}}"#).unwrap();
        s.line(
            r#"{"type":"user","timestamp":"2026-11-11T10:00:00Z","message":{"content":[{"type":"tool_result","tool_use_id":"t9","is_error":true,"content":"boom"}]}}"#,
        );
        assert_eq!((s.calls.len(), s.summary(i64::MIN, i64::MAX).errors), (0, 0));
        s.copilot_line(
            r#"{"type":"tool.execution_complete","timestamp":"2026-11-11T10:00:01Z","data":{"toolCallId":"c9","success":false,"error":{"message":"boom"}}}"#,
        );
        assert_eq!((s.calls.len(), s.summary(i64::MIN, i64::MAX).errors), (0, 0));
        // A model id of Claude 3, which has its version first, and ones that only look like it.
        assert_eq!(family_first("3-7-sonnet-20250219"), "sonnet-3-7-20250219");
        assert_eq!(family_first("3-7"), "3-7");
        assert_eq!(family_first("3"), "3");
    }

    #[test]
    fn overview_of_files() {
        let dir = std::env::temp_dir().join(format!("trayward-stats-{}", std::process::id()));
        let folder = dir.join("projects").join("C--p-proj");
        std::fs::create_dir_all(folder.join("abc").join("subagents")).unwrap();
        let now = crate::timefmt::parse_rfc3339("2026-11-11T12:00:00Z").unwrap();
        std::fs::write(
            folder.join("abc.jsonl"),
            format!(
                "{}\n{}\n",
                r#"{"type":"user","timestamp":"2026-11-11T10:00:00Z","cwd":"C:\\p\\proj","message":{"content":"hi"}}"#,
                assistant(
                    "m1",
                    "2026-11-11T10:00:05Z",
                    100,
                    10,
                    r#"{"type":"tool_use","id":"t","name":"Read","input":{"file_path":"b.rs"}}"#
                )
            ),
        )
        .unwrap();
        std::fs::write(
            folder.join("abc").join("subagents").join("agent-1.jsonl"),
            format!("{}\n", assistant("s1", "2026-11-11T10:01:00Z", 40, 0, "")),
        )
        .unwrap();
        // An older copy of the same session in the folder of its project's old place.
        let old = dir.join("projects").join("C--old-proj");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::copy(folder.join("abc.jsonl"), old.join("abc.jsonl")).unwrap();
        let file = std::fs::File::options().write(true).open(old.join("abc.jsonl")).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000)).unwrap();
        drop(file);
        let roots = [Source { distro: None, config_dir: dir.clone() }];
        let today = day_start_at(now, &|_| 0);
        let o = overview(&roots, Period::Week.start(today, &|_| 0), now, &|_| 0, &HashSet::new());
        assert_eq!((o.sessions, o.summary.prompts, o.summary.replies), (1, 1, 1));
        assert_eq!(o.summary.agent_output, 40);
        assert_eq!(o.bucket, DAY);
        assert_eq!(o.buckets.len(), 7);
        // The first active hour, not the first bucket's start.
        assert_eq!(o.first_at, Some(now - 2 * HOUR));
        assert_eq!(o.buckets[6].1.output, 100);
        assert_eq!(o.buckets[6].1.agent_output, 40);
        assert_eq!(o.projects[0].name, "proj");
        assert_eq!(o.projects[0].output, 140);
        assert_eq!(o.summary.files_read, 1);
        // 2026-11-11 was a Wednesday.
        assert_eq!(o.heat[2][10], 2);
        // Its model: what it wrote, and the subagent's replies counted too.
        assert!(!o.models.is_empty() && o.models.iter().map(|m| m.output).sum::<u64>() >= 100);
        // One project's overview: this one, or none of another.
        let week = Period::Week.start(today, &|_| 0);
        assert_eq!(overview_of(&roots, week, now, &|_| 0, &HashSet::new(), Some("C:\\p\\proj")).sessions, 1);
        assert_eq!(overview_of(&roots, week, now, &|_| 0, &HashSet::new(), Some("other")).sessions, 0);
        let today_view = overview(&roots, Period::Today.start(today, &|_| 0), now, &|_| 0, &HashSet::new());
        assert_eq!(today_view.bucket, HOUR);
        assert_eq!(today_view.buckets[10].1.prompts, 1);
        // Against the period before: a day later, yesterday until this time had all of it.
        let compared = |now, period, project| overview_compared(&roots, period, now, &|_| 0, &HashSet::new(), project);
        let next = compared(now + DAY, Period::Today, None);
        assert_eq!((next.sessions, next.previous.as_ref().map(|s| (s.prompts, s.output()))), (0, Some((1, 140))));
        assert_eq!(compared(now + DAY, Period::Today, Some("other")).previous, Some(Summary::default()));
        assert_eq!(compared(now, Period::Week, Some(r"C:\p\proj")).summary, o.summary);
        // All time has nothing before it.
        assert_eq!(compared(now, Period::All, None).previous, None);
        let list = sessions(&roots, &HashSet::from(["abc".to_string()]));
        assert_eq!(list.len(), 1);
        assert!(list[0].archived);
        assert_eq!(list[0].title, "hi");
        // A period's list has the sessions its overview counts, with what they did then.
        let nobody = HashSet::new();
        let listed = sessions_in(&roots, week, now, &nobody);
        assert_eq!(listed.len(), o.sessions as usize);
        assert_eq!((listed[0].prompts, listed[0].output), (o.summary.prompts, o.summary.output()));
        assert!(sessions_in(&roots, now, now + DAY, &nobody).is_empty(), "worked before it only");
        let reply_only = sessions_in(&roots, now - 2 * HOUR + 1, now, &nobody);
        assert_eq!((reply_only.len(), reply_only[0].prompts), (1, 0));
        assert_eq!(files(&roots, 0, now)[0].path, "b.rs");
        assert_eq!(calls(&roots, 0, now).len(), 1);
        // Its week, from Monday 2026-11-09: the same sums as the overview's.
        // A declined edit and a failed read: no file more, as in the list of files.
        let failed = |id: &str, name: &str| {
            let call = format!(r#"{{"type":"tool_use","id":"{id}","name":"{name}","input":{{"file_path":"c.rs"}}}}"#);
            let line = assistant(&format!("m-{id}"), "2026-11-11T10:00:06Z", 0, 0, &call);
            let error = format!(r#"{{"tool_use_id":"{id}","type":"tool_result","is_error":true,"content":"no"}}"#);
            format!("{line}\n{{\"type\":\"user\",\"message\":{{\"content\":[{error}]}}}}\n")
        };
        let other = folder.join("def.jsonl");
        std::fs::write(&other, failed("w", "Write") + &failed("r", "Read")).unwrap();
        let with_failed = overview(&roots, week, now, &|_| 0, &HashSet::new());
        assert_eq!((with_failed.summary.files_changed, with_failed.summary.files_read), (0, 1));
        assert_eq!(files(&roots, 0, now).len(), 1);
        std::fs::remove_file(&other).unwrap();
        // Damaged times don't make weeks (nor thousands of steps to them).
        let damaged = ["0001-01-01T00:00:00Z", "9999-12-31T00:00:00Z"];
        std::fs::write(&other, damaged.map(|at| assistant(at, at, 1, 0, "") + "\n").concat()).unwrap();
        let mut asked = 0;
        let count = std::cell::RefCell::new(&mut asked);
        weeks_until(
            &roots,
            &|_| {
                **count.borrow_mut() += 1;
                0
            },
            now,
        );
        assert!(asked < 10_000, "{asked}");
        std::fs::remove_file(&other).unwrap();
        let all = weeks_until(&roots, &|_| 0, now);
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].start, all[0].sessions, all[0].prompts, all[0].tokens), (1_794_182_400, 1, 1, 140));
        assert!((all[0].cost - o.summary.total_cost()).abs() < 1e-9);
        let data = session(&roots, "abc").unwrap();
        assert_eq!(data.summary.agent_output, 40);
        assert!(data.storage.iter().any(|u| u.label == "Subagent transcripts" && u.size.files == 1));
        // Its model, with the subagent's reply counted in.
        let models: Vec<_> = data.models.iter().map(|m| (m.name.as_str(), m.output, m.replies)).collect();
        assert_eq!(models, [("Opus 5.5", 140, 2)]);
        assert!(storage(&roots)[0].total.files >= 2);

        // Kept statistics: saved, then the transcripts are deleted, and the session still counts.
        let kept = dir.join("kept");
        crate::keep::use_dir(&kept);
        crate::keep::set_enabled(true);
        assert_eq!(crate::keep::keep_all(&roots, crate::os::now_ms() / 1000 + 3600), 1);
        assert_eq!(crate::keep::keep_all(&roots, crate::os::now_ms() / 1000 + 3600), 0, "unchanged: not saved again");
        std::fs::remove_dir_all(dir.join("projects")).unwrap();
        forget();
        let o = overview(&roots, Period::Week.start(today, &|_| 0), now, &|_| 0, &HashSet::new());
        assert_eq!((o.sessions, o.summary.prompts, o.summary.agent_output), (1, 1, 40));
        let list = sessions(&roots, &HashSet::new());
        assert!(list[0].kept && list[0].title == "hi" && list[0].size.bytes == 0);
        assert_eq!(files(&roots, 0, now)[0].path, "b.rs");
        let data = session(&roots, "abc").unwrap();
        assert!(data.kept);
        assert_eq!(data.summary.agent_output, 40);
        assert_eq!((data.models.len(), data.models[0].output), (1, 140));
        // Switched off: not counted, and deleted.
        crate::keep::set_enabled(false);
        assert_eq!(overview(&roots, Period::Week.start(today, &|_| 0), now, &|_| 0, &HashSet::new()).sessions, 0);
        crate::keep::delete_all().unwrap();
        assert!(!kept.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The statistics start from what was kept of a session and read only what
    /// its transcripts got since; what doesn't fit is read from the start.
    #[test]
    fn reads_on_from_what_was_kept() {
        use std::io::{Seek, SeekFrom, Write};
        let dir = std::env::temp_dir().join(format!("trayward-stats-resume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("projects").join("C--p-proj");
        std::fs::create_dir_all(folder.join("abc").join("subagents")).unwrap();
        crate::keep::use_dir(&dir.join("kept"));
        crate::keep::set_enabled(true);
        let transcript = folder.join("abc.jsonl");
        let agent = folder.join("abc").join("subagents").join("agent-1.jsonl");
        // Written at times of the test's choosing (seconds after `T`), long before `later`.
        const T: u64 = 1_800_000_000;
        let later = (T + 100_000) as i64;
        let at = |path: &Path, secs: u64| {
            let file = std::fs::File::options().write(true).open(path).unwrap();
            file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(T + secs)).unwrap();
        };
        let written = |path: &Path| modified(&std::fs::metadata(path).unwrap()) - T as i64;
        // Writes `text` over what's at the last place `find` is at.
        let overwrite = |find: &str, text: &str| {
            let place = std::fs::read_to_string(&transcript).unwrap().rfind(find).unwrap();
            let mut file = std::fs::File::options().write(true).open(&transcript).unwrap();
            file.seek(SeekFrom::Start(place as u64)).unwrap();
            file.write_all(text.as_bytes()).unwrap();
        };
        let prompt = r#"{"type":"user","uuid":"u1","timestamp":"2026-11-11T10:00:00Z","cwd":"C:\\p\\proj","message":{"content":"first"}}"#;
        // Long enough that the prompt isn't among the bytes checked before reading on.
        let text = format!(r#"{{"type":"text","text":"{}"}}"#, "x".repeat(400));
        let reply = assistant("m1", "2026-11-11T10:00:05Z", 100, 10, &text);
        std::fs::write(&transcript, format!("{prompt}\n{reply}\n")).unwrap();
        std::fs::write(&agent, format!("{}\n", assistant("s1", "2026-11-11T10:01:00Z", 40, 0, ""))).unwrap();
        at(&transcript, 0);
        at(&agent, 0);
        let roots = [Source { distro: None, config_dir: dir.clone() }];
        let all = || overview(&roots, 0, i64::MAX / 2, &|_| 0, &HashSet::new());
        let title = || sessions(&roots, &HashSet::new())[0].title.clone();
        let o = all();
        assert_eq!((o.sessions, o.summary.prompts, o.summary.replies, o.summary.agent_output), (1, 1, 1, 40));

        // Read for the first time: kept right away, with where reading stopped. Not as "all
        // until then" (its time is a second earlier): more may be written in the same second.
        let kept = dir.join("kept").join("windows").join("abc.json");
        let offset = || {
            let text = std::fs::read_to_string(&kept).unwrap();
            assert!(
                text.starts_with(&format!(r#"{{"version":2,"parser":{PARSER},"#)),
                "{}",
                text.get(..40).unwrap_or(&text)
            );
            let (_, rest) = text.split_once(r#""offset":"#).unwrap();
            rest.split(',').next().unwrap().parse::<u64>().unwrap()
        };
        let len = || std::fs::metadata(&transcript).unwrap().len();
        assert_eq!((offset(), written(&kept)), (len(), -1));

        // A later run: the prompt's text changed meanwhile (which no transcript does), the
        // first reply was written again (as Claude Code does) and a new one was added. Only
        // what was added is read: the text is the one that was kept, the reply counts once.
        forget();
        overwrite("first", "FIRST");
        let mut file = std::fs::File::options().append(true).open(&transcript).unwrap();
        writeln!(file, "{reply}\n{}", assistant("m2", "2026-11-11T10:02:00Z", 7, 10, "")).unwrap();
        drop(file);
        at(&transcript, 10);
        let o = all();
        assert_eq!((o.summary.prompts, o.summary.replies, o.summary.tokens.output), (1, 2, 107));
        assert_eq!((o.summary.agent_output, title().as_str()), (40, "first"));
        // Too little is new to write the kept file again: `keep` does, and then nothing is new.
        assert!(offset() < len());
        assert_eq!(crate::keep::keep_all(&roots, later), 1);
        assert_eq!(crate::keep::keep_all(&roots, later), 0);
        assert_eq!((offset(), written(&kept)), (len(), 10));

        // A subagent's transcript that grew is read again; the session's isn't.
        forget();
        let mut file = std::fs::File::options().append(true).open(&agent).unwrap();
        writeln!(file, "{}", assistant("s2", "2026-11-11T10:03:00Z", 2, 0, "")).unwrap();
        drop(file);
        at(&agent, 20);
        let o = all();
        assert_eq!((o.summary.replies, o.summary.agent_output, title().as_str()), (2, 42, "first"));
        assert_eq!(crate::keep::keep_all(&roots, later), 1);
        assert_eq!(written(&kept), 20);

        // The bytes before where reading stopped aren't the ones from then: another file,
        // read from its start.
        forget();
        overwrite("10:02:00Z", "10:02:01Z");
        at(&transcript, 30);
        assert_eq!(title(), "FIRST");
        assert_eq!(crate::keep::keep_all(&roots, later), 1);
        assert_eq!((offset(), written(&kept)), (len(), 30));

        // Kept by a version that counted differently: `keep` makes it again from the
        // transcript, although the session wasn't written since.
        forget();
        overwrite("FIRST", "first");
        at(&transcript, 30);
        assert_eq!(title(), "FIRST");
        forget();
        let text = std::fs::read_to_string(&kept).unwrap();
        std::fs::write(&kept, text.replace(&format!(r#""parser":{PARSER},"#), r#""parser":0,"#)).unwrap();
        at(&kept, 30);
        assert_eq!(crate::keep::keep_all(&roots, later), 1);
        assert_eq!(crate::keep::keep_all(&roots, later), 0);
        forget();
        assert_eq!(title(), "first");

        crate::keep::set_enabled(false);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A distribution that isn't running counts from what was kept of it, once,
    /// however many users' folders it has when it runs.
    #[test]
    fn counts_a_stopped_distribution_from_what_was_kept() {
        let dir = std::env::temp_dir().join(format!("trayward-stats-stopped-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("ubuntu").join("projects").join("-home-me-proj");
        std::fs::create_dir_all(&folder).unwrap();
        crate::keep::use_dir(&dir.join("kept"));
        crate::keep::set_enabled(true);
        std::fs::write(
            folder.join("abc.jsonl"),
            format!(
                "{}\n{}\n",
                r#"{"type":"user","timestamp":"2026-11-11T10:00:00Z","cwd":"/home/me/proj","message":{"content":"hi"}}"#,
                assistant("m1", "2026-11-11T10:00:05Z", 100, 10, "")
            ),
        )
        .unwrap();
        let ubuntu = |config: &str| Source { distro: Some("Ubuntu".into()), config_dir: dir.join(config) };
        let windows = Source { distro: None, config_dir: dir.join("windows") };
        // Running, with a second user's folder that has nothing: read, and kept.
        let running = [windows.clone(), ubuntu("root"), ubuntu("ubuntu")];
        let all = |roots: &[Source]| overview(roots, 0, i64::MAX / 2, &|_| 0, &HashSet::new());
        assert_eq!(all(&running).sessions, 1);
        assert!(dir.join("kept").join("wsl-Ubuntu").join("abc.json").is_file());
        assert!(crate::keep::stopped(&running).is_empty());
        // Stopped: it's not among the places, but what was kept of it is.
        forget();
        let mut roots = vec![windows];
        assert_eq!(all(&roots).sessions, 0);
        roots.extend(crate::keep::stopped(&roots));
        assert_eq!(roots[1].distro.as_deref(), Some("Ubuntu"));
        let o = all(&roots);
        assert_eq!((o.sessions, o.summary.prompts, o.summary.tokens.output), (1, 1, 100));
        let list = sessions(&roots, &HashSet::new());
        assert!(list[0].kept && list[0].distro.as_deref() == Some("Ubuntu"));
        assert!(session(&roots, "abc").unwrap().kept);
        assert!(storage(&roots).is_empty());
        // Running again, its transcript counts, and what's kept isn't counted on top.
        forget();
        assert_eq!(all(&running).sessions, 1);
        assert!(!sessions(&running, &HashSet::new())[0].kept);

        crate::keep::set_enabled(false);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn small_parts() {
        let s = Summary { turns: vec![30, 90, 60], ..Summary::default() };
        assert_eq!((s.longest_turn(), s.median_turn(), s.working_secs()), (Some(90), Some(60), 180));
        assert_eq!(Summary::default().longest_turn(), None);
        // Cut after `max` characters, lines joined, control characters made spaces.
        assert_eq!(shorten("abc\ndef", 4), "abc ↵ d…");
        assert_eq!(shorten("a\u{7}b", 10), "a b");
        let multi = serde_json::json!({"edits": [{"new_string": "a\nb", "old_string": "c"}, {"new_string": "d"}]});
        let (_, _, added, removed) = describe("MultiEdit", &multi);
        assert_eq!((added, removed), (3, 1));
        let notebook = serde_json::json!({"notebook_path": "n.ipynb", "new_source": "x\ny"});
        let (_, path, added, removed) = describe("NotebookEdit", &notebook);
        assert_eq!((path.as_deref(), added, removed), (Some("n.ipynb"), 2, 0));
        let labels: Vec<&str> = Period::ALL.iter().map(|p| p.label()).collect();
        assert_eq!(labels, ["Today", "7 days", "30 days", "All time"]);
    }

    #[test]
    fn lists_a_sessions_own_calls_the_newest_first() {
        let s = sample();
        let calls = session_calls(&s);
        assert_eq!(calls.len(), s.calls.len());
        assert!(calls.len() > 1 && calls.iter().all(|c| c.session.is_none()));
        assert_eq!(calls.first().map(|c| &c.call), s.calls.last());
    }

    /// By local hours, also where the clocks are half an hour off (India).
    #[test]
    fn a_sessions_hours_are_local_ones() {
        let mut s = Stats::default();
        for (id, at) in [("a", "2026-11-11T10:20:00Z"), ("b", "2026-11-11T10:40:00Z")] {
            s.line(&assistant(id, at, 10, 0, ""));
        }
        let ten = crate::timefmt::parse_rfc3339("2026-11-11T10:00:00Z").unwrap();
        let starts = |offset| hourly(&s, &move |_| offset).into_keys().collect::<Vec<_>>();
        assert_eq!(starts(0), [ten]);
        assert_eq!(starts(HOUR), [ten]);
        assert_eq!(starts(5 * HOUR + HOUR / 2), [ten - HOUR / 2, ten + HOUR / 2]);
    }

    #[test]
    fn lists_the_files_of_a_session() {
        let s = sample();
        let files = session_files(&s, None);
        let a = files.iter().find(|f| f.path == "a.rs").unwrap();
        assert_eq!((a.edits, a.added, a.removed, a.reads), (1, 2, 1, 0));
        let mut more = s.clone();
        more.line(&assistant(
            "m9",
            "2026-11-11T12:00:00Z",
            1,
            1,
            r#"{"type":"tool_use","id":"t9","name":"Read","input":{"file_path":"b.rs"}}"#,
        ));
        let files = session_files(&more, Some(&"Ubuntu".to_string()));
        // Edited first, then read.
        assert_eq!(files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a.rs", "b.rs"]);
        assert!(files.iter().all(|f| f.distro.as_deref() == Some("Ubuntu")));
    }

    #[test]
    fn tells_how_far_reading_got() {
        let p = Arc::new(Progress::default());
        progress(|p| p.done.store(9, std::sync::atomic::Ordering::Relaxed));
        report_to(p.clone());
        progress(|p| p.total.store(4, std::sync::atomic::Ordering::Relaxed));
        assert_eq!(p.total.load(std::sync::atomic::Ordering::Relaxed), 4);
        assert_eq!(p.done.load(std::sync::atomic::Ordering::Relaxed), 0);
    }
}

#[cfg(test)]
mod timing {
    /// `cargo test --release timing -- --ignored --nocapture`: reads the real transcripts,
    /// first all of them, then again starting from kept statistics (kept in a folder of
    /// the test's own, not Trayward's), which must give the same numbers.
    #[test]
    #[ignore]
    fn all_time_on_real_data() {
        let dir = crate::os::home().unwrap().join(".claude");
        let roots = [crate::registry::Source { distro: None, config_dir: dir }];
        let now = crate::os::now_ms() / 1000;
        let kept = std::env::temp_dir().join(format!("trayward-timing-kept-{}", std::process::id()));
        crate::keep::use_dir(&kept);
        let numbers = |o: &super::Overview| {
            let s = &o.summary;
            (o.sessions, s.prompts, s.replies, s.tool_calls, s.errors, s.tokens.output, s.agent_output, s.files_changed)
        };
        let read = |round: &str| {
            let t = std::time::Instant::now();
            let o = super::overview(&roots, 0, now, &|_| 0, &Default::default());
            println!("{round}: {:?} in {:?}", numbers(&o), t.elapsed());
            o
        };
        let cold = read("everything, nothing kept");
        read("again");
        super::forget();
        crate::keep::set_enabled(true);
        let keeping = read("everything, keeping it");
        super::forget();
        let resumed = read("from what was kept");
        // Sessions written to in between have more in them: told apart by the time they end.
        assert_eq!(numbers(&cold), numbers(&keeping), "a session was written to meanwhile? Run it again.");
        assert_eq!(numbers(&keeping), numbers(&resumed), "a session was written to meanwhile? Run it again.");
        let size: u64 = super::walk(&kept).bytes;
        println!("kept: {}", super::bytes(size));
        let t = std::time::Instant::now();
        let s = super::storage(&roots);
        println!("storage: {} in {:?}", super::bytes(s[0].total.bytes), t.elapsed());
        crate::keep::set_enabled(false);
        let _ = std::fs::remove_dir_all(&kept);
    }
}
