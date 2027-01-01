//! Codex's sessions in the statistics: which files there are, whose helpers wrote which, and what
//! a line of them adds to a session's numbers (`stats::Stats`).
//!
//! Codex has written its sessions in two ways (`history_mode` in the first line): newer files
//! have an `item_completed` for each step with what came of it; older ones have the model's own
//! `function_call`s and their outputs. Tokens come from `token_usage_record` (one per request to
//! the model), in older files from `token_count`, which newer ones have as well: once a file has
//! the one, the other isn't counted. A step that names another thread was copied from the session
//! this one was forked from, and counts there.

use crate::stats::{Call, Prompt, Reply, Stats, Tokens};
use crate::transcripts::{once_key, token_count};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

/// Whether Codex's sessions are counted (the setting).
static ON: AtomicBool = AtomicBool::new(false);

pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub fn is_on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The prefix of a Codex session's id in the statistics.
pub const ID_PREFIX: &str = "codex:";

/// The tool names Codex's steps are counted under.
pub(crate) const SHELL: &str = "shell";
pub(crate) const PATCH: &str = "apply_patch";
pub(crate) const WEB_SEARCH: &str = "web_search";
/// The error of a call the user declined.
pub(crate) const DECLINED: &str = "declined";
/// Longest first line of a file that's read (it has the model's whole instructions).
const FIRST_LINE: u64 = 4 << 20;
/// How far into a line its kind is looked for.
const KIND_CHARS: usize = 600;

/// What the first line of a session's file says of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Head {
    id: String,
    /// The session it works for, if it's one of Codex's helpers.
    parent: Option<String>,
    /// What kind of helper it is, e.g. `guardian`.
    kind: Option<String>,
    /// The name Codex gave it.
    name: Option<String>,
    /// The line couldn't be used (Codex may still write it): the file's size and time then.
    unfinished: Option<(u64, std::time::SystemTime)>,
}

/// The session files, as last listed.
#[derive(Default)]
struct Listing {
    heads: HashMap<PathBuf, Head>,
    /// The helpers' files of each session, by its file.
    helpers: HashMap<PathBuf, Vec<PathBuf>>,
}

fn listing() -> MutexGuard<'static, Listing> {
    static LISTING: OnceLock<Mutex<Listing>> = OnceLock::new();
    LISTING.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `path` is one of Codex's session files (not a Claude Code transcript).
pub fn is_file(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("rollout-"))
}

/// Codex's folder, while its sessions are counted.
pub fn home() -> Option<PathBuf> {
    ON.load(Ordering::Relaxed).then(crate::codex::home)?
}

/// Every session of the user's: its id (with its prefix) and its file. Codex's helpers aren't
/// among them: see [`helpers`].
pub fn files() -> Vec<(String, PathBuf)> {
    home().map(|h| files_in(&h)).unwrap_or_default()
}

fn files_in(home: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    collect(&home.join("sessions"), 4, &mut found);
    // Where Codex moves the sessions archived in it.
    collect(&home.join("archived_sessions"), 4, &mut found);
    let mut list = listing();
    let heads: HashMap<PathBuf, Head> = found
        .into_iter()
        .filter_map(|path| {
            // One that Codex still wrote then is read again once the file changed.
            let known = list.heads.remove(&path).filter(|h| h.unfinished.is_none() || h.unfinished == stamp(&path));
            // One that can't be read now (another program holds it) says nothing: looked at again.
            let head = known.or_else(|| head_of(&path).ok())?;
            Some((path, head))
        })
        .collect();
    let by_id: HashMap<&str, (&PathBuf, &Head)> = heads.iter().map(|(p, h)| (h.id.as_str(), (p, h))).collect();
    let mut helpers: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
    for (path, head) in &heads {
        // A helper's helper works for the session, too. (Bounded, should two name each other.)
        let mut at = head;
        let mut root = None;
        for _ in 0..8 {
            let Some((file, parent)) = at.parent.as_deref().and_then(|id| by_id.get(id)) else { break };
            root = parent.parent.is_none().then_some(*file);
            at = parent;
        }
        if let Some(root) = root {
            helpers.entry(root.clone()).or_default().push(path.clone());
        }
    }
    let out = heads
        .iter()
        .filter(|(_, h)| h.parent.is_none())
        .map(|(p, h)| (format!("{ID_PREFIX}{}", h.id), p.clone()))
        .collect();
    helpers.values_mut().for_each(|files| files.sort());
    *list = Listing { heads, helpers };
    out
}

/// The session files in `dir` and its folders (a day's are three folders down).
fn collect(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() && depth > 0 => collect(&path, depth - 1, out),
            Ok(t) if t.is_file() && is_file(&path) && path.extension().is_some_and(|x| x == "jsonl") => out.push(path),
            _ => {}
        }
    }
}

/// The file of session `id` (with its prefix), if there is one.
pub fn file_of(id: &str) -> Option<PathBuf> {
    files().into_iter().find(|(i, _)| i == id).map(|(_, path)| path)
}

/// The files of the helpers (its automatic reviewer, subagents) that worked for the session in
/// `path`, as of the last [`files`].
pub fn helpers(path: &Path) -> Vec<PathBuf> {
    listing().helpers.get(path).cloned().unwrap_or_default()
}

/// What the helper in `path` is, and its type.
pub(crate) fn helper_name(path: &Path) -> (Option<String>, String) {
    let head = listing().heads.get(path).cloned().unwrap_or_default();
    if head.kind.as_deref() == Some("guardian") {
        return (Some(crate::i18n::t("Automatic review").to_string()), "guardian".to_string());
    }
    (head.name, head.kind.unwrap_or_default())
}

/// The first line of a session's file, with its end; up to [`FIRST_LINE`].
pub(crate) fn first_line(f: impl Read) -> std::io::Result<Vec<u8>> {
    let mut line = Vec::new();
    std::io::BufReader::new(f.take(FIRST_LINE)).read_until(b'\n', &mut line)?;
    Ok(line)
}

/// A file's size and when it was written.
fn stamp(path: &Path) -> Option<(u64, std::time::SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

fn head_of(path: &Path) -> std::io::Result<Head> {
    // Before it's read: what's written meanwhile counts as a change.
    let now = stamp(path).unwrap_or((0, std::time::UNIX_EPOCH));
    let line = std::fs::File::open(path).and_then(first_line)?;
    let mut head = parse_head(&String::from_utf8_lossy(&line));
    if head.id.is_empty() {
        head.unfinished = Some(now);
        // The file's name ends with the id: rollout-2026-12-31T10-00-00-<id>.jsonl.
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let parts: Vec<&str> = name.rsplitn(6, '-').take(5).collect();
        head.id = parts.into_iter().rev().collect::<Vec<_>>().join("-");
    }
    Ok(head)
}

pub(crate) fn parse_head(line: &str) -> Head {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return Head::default() };
    if v["type"] != "session_meta" {
        return Head::default();
    }
    let p = &v["payload"];
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    // {"subagent": "review"}, {"subagent": {"other": "guardian"}} or
    // {"subagent": {"thread_spawn": {"parent_thread_id", "agent_nickname", "agent_role"}}}
    let sub = &p["source"]["subagent"];
    let spawn = &sub["thread_spawn"];
    let kind = text(sub).or_else(|| text(&sub["other"])).or_else(|| text(&spawn["agent_role"]));
    Head {
        id: text(&p["id"]).unwrap_or_default(),
        parent: text(&p["parent_thread_id"]).or_else(|| text(&spawn["parent_thread_id"])),
        kind,
        name: text(&spawn["agent_nickname"]),
        unfinished: None,
    }
}

/// The names Codex gave its sessions (`session_index.jsonl`, the latest of each counts), read
/// again when the file changed.
pub(crate) fn name_of(path: &Path) -> Option<String> {
    type Names = (Option<std::time::SystemTime>, HashMap<String, String>);
    static NAMES: OnceLock<Mutex<Names>> = OnceLock::new();
    let index = home()?.join("session_index.jsonl");
    let changed = std::fs::metadata(&index).ok()?.modified().ok();
    let id = listing().heads.get(path)?.id.clone();
    let mut names = NAMES.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner);
    if names.0 != changed {
        *names = (changed, parse_names(&std::fs::read_to_string(&index).unwrap_or_default()));
    }
    names.1.get(&id).cloned()
}

pub(crate) fn parse_names(index: &str) -> HashMap<String, String> {
    index
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| Some((v["id"].as_str()?.to_string(), v["thread_name"].as_str()?.trim().to_string())))
        .filter(|(_, name)| !name.is_empty())
        .collect()
}

/// What reading a session's file on needs to know of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Reading {
    id: Option<String>,
    /// Steps are written as items, so the model's own calls aren't counted.
    items: bool,
    /// The file has `token_usage_record`s.
    records: bool,
    /// The session's tokens as of the last `token_count`, which can come twice.
    total: Option<Value>,
    model: Option<String>,
    /// Whether a turn runs.
    pub(crate) turn: bool,
    /// In a fork's file, its first line, until its own part starts.
    fork: Option<Box<Value>>,
}

/// Whether a line can be of a kind that counts, without reading it as JSON: most of a file are
/// outputs and pictures.
fn counts(line: &str) -> bool {
    const KINDS: [&str; 18] = [
        "\"thread_settings_applied\"",
        "\"session_meta\"",
        "\"turn_context\"",
        "\"token_usage_record\"",
        "\"compacted\"",
        "\"token_count\"",
        "\"item_completed\"",
        "\"task_started\"",
        "\"task_complete\"",
        "\"turn_aborted\"",
        "\"user_message\"",
        "\"patch_apply_end\"",
        "\"mcp_tool_call_end\"",
        "\"web_search_end\"",
        "\"function_call\"",
        "\"local_shell_call\"",
        "\"function_call_output\"",
        "\"agent_message\"",
    ];
    has_kind(line, &KINDS)
}

/// Whether the start of a line, where its kind is, has one of `kinds`.
pub(crate) fn has_kind(line: &str, kinds: &[&str]) -> bool {
    let end = line.char_indices().nth(KIND_CHARS).map_or(line.len(), |(i, _)| i);
    let start = line.get(..end).unwrap_or(line);
    kinds.iter().any(|k| start.contains(k))
}

impl Stats {
    /// One line of a Codex session's file, read into the same numbers as a Claude Code transcript.
    pub(crate) fn codex_line(&mut self, line: &str) {
        if !counts(line) {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        let p = &v["payload"];
        let foreign = |of: &Value| of.as_str().zip(self.codex.id.as_deref()).is_some_and(|(of, id)| of != id);
        if foreign(&p["thread_id"]) {
            return;
        }
        if p["type"] == "thread_settings_applied" {
            self.codex_own(p);
            return;
        }
        match (v["type"].as_str().unwrap_or_default(), p["type"].as_str().unwrap_or_default()) {
            ("session_meta", _) => self.codex_meta(&v),
            ("turn_context", _) => {
                self.codex.model = p["model"].as_str().map(str::to_string).or(self.codex.model.take());
                if self.cwd.is_none() {
                    self.cwd = p["cwd"].as_str().filter(|c| !c.is_empty()).map(str::to_string);
                }
            }
            ("token_usage_record", _) => {
                self.codex.records = true;
                let id = p["response_id"].as_str();
                if id.is_some_and(|id| !self.counted.insert(once_key(b'm', id))) {
                    return;
                }
                let model = p["model"].as_str().map(str::to_string);
                self.codex_reply(&v, &p["usage"], model);
            }
            ("compacted", _) => {
                let at = self.time(&v);
                self.compactions.push(at);
            }
            ("event_msg", "token_count") => {
                let info = &p["info"];
                let total = &info["total_token_usage"];
                let again = total.is_object() && self.codex.total.as_ref() == Some(total);
                if self.codex.records || again {
                    return;
                }
                self.codex.total = Some(total.clone());
                self.codex_reply(&v, &info["last_token_usage"], None);
            }
            ("event_msg", kind) => self.codex_event(&v, kind),
            ("response_item", kind) if !self.codex.items => self.codex_call(&v, kind),
            _ => {}
        }
    }

    /// A fork's own settings come after what it copied of the session it's from, which is counted
    /// there: what was read up to here isn't this one's. (Older files copy the steps without saying
    /// whose they were.)
    fn codex_own(&mut self, settings: &Value) {
        let own = settings["thread_id"].as_str().is_some_and(|id| self.codex.id.as_deref() == Some(id));
        if let Some(meta) = self.codex.fork.take_if(|_| own) {
            *self = Stats::default();
            self.codex_meta(&meta);
            self.codex.fork = None;
        }
    }

    fn codex_meta(&mut self, v: &Value) {
        // A fork's file has the first line of the session it came from, too: after its own.
        if self.codex.id.is_some() {
            return;
        }
        self.time(v);
        let p = &v["payload"];
        self.codex.id = p["id"].as_str().map(str::to_string);
        self.codex.items = p["history_mode"] == "paginated";
        self.codex.fork = p["forked_from_id"].is_string().then(|| Box::new(v.clone()));
        self.cwd = p["cwd"].as_str().filter(|c| !c.is_empty()).map(str::to_string);
    }

    fn codex_reply(&mut self, v: &Value, usage: &Value, model: Option<String>) {
        if !usage.is_object() {
            return;
        }
        let n = |k: &str| token_count(&usage[k]);
        // Codex's input includes what came from the cache and what was written to it.
        let (cache_read, cache_write) = (n("cached_input_tokens"), n("cache_write_input_tokens"));
        let tokens = Tokens {
            input: n("input_tokens").saturating_sub(cache_read + cache_write),
            cache_read,
            cache_write,
            cache_write_1h: 0,
            output: n("output_tokens"),
            thinking: n("reasoning_output_tokens"),
        };
        let name = model.or_else(|| self.codex.model.clone()).filter(|m| !m.is_empty());
        let model = name.map(|name| self.model_index(&name));
        let at = self.time(v);
        self.replies.push(Reply { at, model, tokens, web: 0 });
    }

    fn codex_prompt(&mut self, v: &Value, text: &str) {
        let text = text.trim();
        // A picture alone has no text, but it is a prompt.
        let text = if text.is_empty() { "…" } else { text };
        if self.first_prompt.is_none() {
            self.first_prompt = Some(crate::stats::shorten(text, 120));
        }
        let at = self.time(v);
        self.prompts.push(Prompt { at, text: crate::stats::shorten(text, 140) });
    }

    fn codex_event(&mut self, v: &Value, kind: &str) {
        let p = &v["payload"];
        match kind {
            "task_started" => self.codex.turn = true,
            "task_complete" | "turn_aborted" => self.codex.turn = false,
            "user_message" => self.codex_prompt(v, p["message"].as_str().unwrap_or_default()),
            "patch_apply_end" => patch_steps(p).into_iter().for_each(|step| self.codex_step(v, step)),
            "mcp_tool_call_end" => {
                let call = &p["invocation"];
                let tool = mcp_name(&call["server"], &call["tool"]);
                let error = p["result"]["Err"].as_str().map(str::to_string);
                self.codex_push(v, tool, first_text(&call["arguments"]), None, error);
            }
            "web_search_end" => {
                self.codex_push(v, WEB_SEARCH.into(), p["query"].as_str().unwrap_or_default().into(), None, None);
            }
            "item_completed" => self.codex_item(v),
            _ => {}
        }
    }

    /// A step that's done: a prompt, a command, a change of files, any other tool.
    fn codex_item(&mut self, v: &Value) {
        let item = &v["payload"]["item"];
        if item["id"].as_str().is_some_and(|id| !self.counted.insert(once_key(b'c', id))) {
            return;
        }
        if item["type"] == "UserMessage" {
            let said = item["content"].as_array().and_then(|c| c.iter().find_map(|c| c["text"].as_str()));
            self.codex_prompt(v, said.unwrap_or_default());
        }
        steps_of(item).into_iter().for_each(|step| self.codex_step(v, step));
    }

    fn codex_step(&mut self, v: &Value, step: Step) {
        let error = step.error();
        self.codex_push(v, step.tool, step.about, step.path, error);
        if let Some(call) = self.calls.last_mut() {
            (call.added, call.removed) = step.lines;
        }
    }

    /// The model's own call of the shell in an older file, or what came of it. (Changes of files
    /// and other tools have events there.)
    fn codex_call(&mut self, v: &Value, kind: &str) {
        let p = &v["payload"];
        let id = p["call_id"].as_str().unwrap_or_default();
        if kind == "function_call_output" {
            let failed = exit_code(&p["output"]).filter(|(code, _)| *code != 0);
            if let (Some(i), Some((code, text))) = (self.open.remove(id), failed) {
                if let Some(call) = self.calls.get_mut(i) {
                    call.error = Some(crate::stats::error_text(&format!("Exit code {code}\n{}", start_of(&text))));
                }
            }
            return;
        }
        let command = match p["name"].as_str() {
            _ if kind == "local_shell_call" => script(&p["action"]["command"]),
            Some("shell" | "shell_command" | "exec_command" | "container.exec") => {
                let input = serde_json::from_str(p["arguments"].as_str().unwrap_or_default()).unwrap_or(Value::Null);
                script(if input["command"].is_null() { &input["cmd"] } else { &input["command"] })
            }
            _ => return,
        };
        if !self.counted.insert(once_key(b'c', id)) {
            return;
        }
        self.open.insert(id.to_string(), self.calls.len());
        self.codex_push(v, SHELL.into(), command, None, None);
    }

    fn codex_push(&mut self, v: &Value, tool: String, detail: String, path: Option<String>, error: Option<String>) {
        let at = self.time(v);
        let detail = crate::stats::detail_text(&detail);
        let error = error.map(|e| crate::stats::error_text(&e));
        self.calls.push(Call { at, tool, detail, path, added: 0, removed: 0, error });
    }
}

/// What one step ran, as the statistics count it and the live view shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Step {
    pub tool: String,
    /// What it's about: the command, the file, the query.
    pub about: String,
    path: Option<String>,
    /// Lines added and removed.
    lines: (u32, u32),
    pub declined: bool,
    pub failed: bool,
    exit_code: Option<i64>,
    /// What came of it, or why it failed.
    pub text: String,
}

impl Step {
    fn of(tool: &str, about: String) -> Step {
        Step { tool: tool.to_string(), about, ..Step::default() }
    }

    /// The same, failed for `why` if it did.
    fn failing(self, failed: bool, why: &Value) -> Step {
        let text = if failed { why.as_str().unwrap_or("failed").to_string() } else { String::new() };
        Step { failed, text, ..self }
    }

    /// Why it didn't go well.
    fn error(&self) -> Option<String> {
        let code = self.exit_code.map_or(String::new(), |c| format!("Exit code {c}\n"));
        match (self.declined, self.failed) {
            (true, _) => Some(DECLINED.to_string()),
            (_, true) => Some(format!("{code}{}", self.text)),
            _ => None,
        }
    }
}

/// The tools a finished item ran; none for a prompt, a reply and what isn't understood.
pub(crate) fn steps_of(item: &Value) -> Vec<Step> {
    let text = |k: &str| item[k].as_str().unwrap_or_default().to_string();
    let step = match item["type"].as_str().unwrap_or_default() {
        "CommandExecution" => Step {
            declined: item["status"] == "declined",
            failed: item["status"] == "failed",
            exit_code: item["exit_code"].as_i64(),
            text: start_of(item["aggregated_output"].as_str().unwrap_or_default()).to_string(),
            ..Step::of(SHELL, script(&item["command"]))
        },
        "FileChange" => return patch_steps(item),
        "McpToolCall" => {
            let step = Step::of(&mcp_name(&item["server"], &item["tool"]), first_text(&item["arguments"]));
            match item["status"] == "failed" {
                true => step.failing(true, &item["error"]["message"]),
                false => Step { text: texts(&item["result"]["content"]), ..step },
            }
        }
        "DynamicToolCall" => {
            Step::of(&text("tool"), first_text(&item["arguments"])).failing(item["success"] == false, &item["error"])
        }
        "CollabAgentToolCall" if item["tool"] == "spawn_agent" => Step::of("Agent", text("prompt")),
        "WebSearch" => Step::of(WEB_SEARCH, text("query")),
        // A tool of an extension, by its kind: `web.search`, `clock.sleep`.
        "Extension" => match item["kind"].as_str() {
            Some("web.search") => Step::of(WEB_SEARCH, text("query")),
            Some(kind) => Step::of(&kind.replace('.', "_"), String::new()),
            None => return Vec::new(),
        },
        "ImageView" => {
            let path = local(&text("path"));
            Step { path: Some(path.clone()), ..Step::of("view_image", path) }
        }
        _ => return Vec::new(),
    };
    vec![step]
}

/// A change of files, one step for each.
fn patch_steps(patch: &Value) -> Vec<Step> {
    let declined = patch["status"] == "declined";
    let failed = !declined && (patch["status"] == "failed" || patch["success"] == false);
    let why = if failed { start_of(patch["stderr"].as_str().unwrap_or("failed")) } else { "" };
    let changes = patch["changes"].as_object().into_iter().flatten();
    changes
        .map(|(path, change)| {
            // `{"type": "add", …}`, before that `{"add": {…}}`.
            let kind = change["type"].as_str().or(change.as_object().and_then(|c| c.keys().next().map(String::as_str)));
            let of = |k: &str| change[k].as_str().or(kind.and_then(|n| change[n][k].as_str())).unwrap_or_default();
            let (added, removed) = match kind {
                Some("add") => (of("content").lines().count(), 0),
                Some("delete") => (0, of("content").lines().count()),
                _ => changed(of("unified_diff")),
            };
            let path = local(path);
            Step {
                path: Some(path.clone()),
                lines: (added as u32, removed as u32),
                declined,
                failed,
                text: why.to_string(),
                ..Step::of(PATCH, path)
            }
        })
        .collect()
}

/// The texts of a prompt's, a reply's or a result's content, joined.
pub(crate) fn texts(content: &Value) -> String {
    let parts = content.as_array().into_iter().flatten().filter_map(|c| c["text"].as_str());
    parts.map(str::trim).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n")
}

/// A command as it was meant: what a shell was given to run, without the shell.
pub(crate) fn script(command: &Value) -> String {
    let Some(parts) = command.as_array() else { return command.as_str().unwrap_or_default().to_string() };
    let parts: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
    let flag = |p: &&str| matches!(p.to_ascii_lowercase().as_str(), "-c" | "-lc" | "-command" | "/c");
    match (parts.iter().any(flag), parts.last()) {
        (true, Some(script)) => (*script).to_string(),
        _ => parts.join(" "),
    }
}

/// An MCP tool's name as Claude Code writes it, so both agents' calls of it count together.
pub(crate) fn mcp_name(server: &Value, tool: &Value) -> String {
    format!("mcp__{}__{}", server.as_str().unwrap_or("?"), tool.as_str().unwrap_or("?"))
}

/// The first text among a tool's arguments.
pub(crate) fn first_text(arguments: &Value) -> String {
    let first = arguments.as_object().and_then(|o| o.values().find_map(Value::as_str));
    first.unwrap_or_default().to_string()
}

/// The start of an output that can be long: enough for the text of an error.
pub(crate) fn start_of(text: &str) -> &str {
    let end = text.char_indices().nth(4000).map_or(text.len(), |(i, _)| i);
    text.get(..end).unwrap_or(text)
}

/// A file's path as the system writes it: some come as addresses (`file:///C:/dev/a%20b.rs`).
pub(crate) fn local(path: &str) -> String {
    let Some(rest) = path.strip_prefix("file://") else { return path.to_string() };
    let rest = String::from_utf8_lossy(&crate::percent::decoded(rest)).into_owned();
    match rest.strip_prefix('/').filter(|r| r.chars().nth(1) == Some(':')) {
        Some(windows) => windows.replace('/', "\\"),
        None => rest,
    }
}

/// The lines a diff adds and removes.
fn changed(diff: &str) -> (usize, usize) {
    let count = |sign: char, head: &str| diff.lines().filter(|l| l.starts_with(sign) && !l.starts_with(head)).count();
    (count('+', "+++ "), count('-', "--- "))
}

/// What a call gave back, as the model read it.
pub(crate) fn output_text(output: &Value) -> Option<&str> {
    match output {
        Value::Array(parts) => parts.iter().find_map(|p| p["text"].as_str()),
        other => other.as_str(),
    }
}

/// How an older file's command ended, and what it wrote: `{"output": …, "metadata":
/// {"exit_code": 1}}`, `Exit code: 1` or `Process exited with code 1` at the start of its output.
pub(crate) fn exit_code(output: &Value) -> Option<(i64, String)> {
    let text = output_text(output)?;
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        if let Some(code) = v["metadata"]["exit_code"].as_i64() {
            return Some((code, v["output"].as_str().unwrap_or_default().to_string()));
        }
    }
    let code = text.lines().take(6).find_map(|l| {
        let code = l.strip_prefix("Exit code: ").or_else(|| l.strip_prefix("Process exited with code "))?;
        code.trim().parse::<i64>().ok()
    })?;
    let said = text.split_once("Output:\n").map_or(text, |(_, said)| said);
    Some((code, said.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Provider;
    use crate::stats::cost;
    use serde_json::json;

    fn line(at: &str, kind: &str, payload: Value) -> String {
        json!({"timestamp": format!("2026-12-31T{at}.000Z"), "ordinal": 1, "type": kind, "payload": payload})
            .to_string()
    }

    fn item(at: &str, item: Value) -> String {
        line(at, "event_msg", json!({"type": "item_completed", "thread_id": "t1", "turn_id": "u", "item": item}))
    }

    fn read(lines: &[String]) -> Stats {
        let mut s = Stats::default();
        lines.iter().for_each(|l| s.codex_line(l));
        s
    }

    #[test]
    fn reads_a_session() {
        let usage = json!({"input_tokens": 1000, "cached_input_tokens": 800, "cache_write_input_tokens": 50, "output_tokens": 40, "reasoning_output_tokens": 10});
        let record = |id: &str, thread: &str| json!({"thread_id": thread, "response_id": id, "model": "gpt-6.3-astra", "usage": usage});
        let command = |id: &str, status: &str, code: i64, script: &str| json!({"type": "CommandExecution", "id": id, "command": ["pwsh.exe", "-NoProfile", "-Command", script], "status": status, "exit_code": code, "aggregated_output": "no such file"});
        let mut lines = vec![
            line(
                "10:00:00",
                "session_meta",
                json!({"id": "t1", "cwd": "C:\\work\\shop", "source": "cli", "history_mode": "paginated"}),
            ),
            // A fork has its origin's first line and steps, too.
            line("10:00:00", "session_meta", json!({"id": "t0", "cwd": "C:\\work\\old"})),
            line("10:00:00", "token_usage_record", record("r0", "t0")),
            line("10:00:01", "event_msg", json!({"type": "task_started"})),
            line("10:00:01", "turn_context", json!({"model": "gpt-6.3-astra"})),
            item(
                "10:00:01",
                json!({"type": "UserMessage", "id": "m1", "content": [{"type": "text", "text": "Fix the cart\nand test it"}]}),
            ),
            line("10:00:05", "token_usage_record", record("r1", "t1")),
            line("10:00:05", "event_msg", json!({"type": "token_count", "info": {"last_token_usage": usage}})),
            item("10:00:07", command("c1", "completed", 0, "git commit -m fix")),
            item("10:00:08", command("c2", "failed", 1, "cat nothing")),
            item("10:00:09", command("c3", "declined", 0, "rm -r out")),
            // The model's own call of it isn't another one.
            line("10:00:09", "response_item", json!({"type": "function_call", "name": "shell", "call_id": "x"})),
        ];
        let changes = json!({
            "file:///C:/work/shop/a%20b.rs": {"type": "update", "unified_diff": "--- a\n+++ b\n@@ -1 +1,2 @@\n-old\n+new\n+more\n"},
            "C:\\work\\shop\\new.rs": {"type": "add", "content": "one\ntwo\n"},
        });
        lines.extend([
            item("10:00:10", json!({"type": "FileChange", "id": "p1", "status": "completed", "changes": changes})),
            item("10:00:11", json!({"type": "Extension", "id": "w1", "kind": "web.search", "query": "cart totals"})),
            item(
                "10:00:12",
                json!({"type": "McpToolCall", "id": "q1", "server": "docs", "tool": "find", "arguments": {"q": "cart"}, "status": "failed", "error": {"message": "offline"}}),
            ),
            item("10:00:13", json!({"type": "ImageView", "id": "i1", "path": "file:///home/me/a.png"})),
            line("10:00:14", "compacted", json!({"message": ""})),
            line("10:00:20", "event_msg", json!({"type": "task_complete"})),
        ]);
        // Written again, cut off, unknown: no harm.
        lines.push(lines[6].clone());
        lines.push(lines[8].clone());
        lines.push(r#"{"type":"token_usage_record","payload":{"usage":"#.into());
        lines.push(item("10:00:20", json!({"type": "SomethingNew", "id": "n"})));
        lines.push(line("10:00:20", "token_usage_record", json!({"thread_id": "t1", "usage": "soon"})));

        let s = read(&lines);
        let sum = s.summary(i64::MIN, i64::MAX);
        assert_eq!((sum.prompts, sum.replies, sum.compactions), (1, 1, 1));
        assert_eq!((sum.tokens.input, sum.tokens.cache_read, sum.tokens.cache_write), (150, 800, 50));
        assert_eq!((sum.tokens.output, sum.tokens.thinking), (40, 10));
        assert_eq!((sum.tool_calls, sum.errors, sum.declined, sum.commits, sum.web), (8, 2, 1, 1, 1));
        assert_eq!((sum.added, sum.removed, sum.files_changed), (4, 1, 2));
        assert_eq!(s.cwd.as_deref(), Some("C:\\work\\shop"));
        assert_eq!(s.first_prompt.as_deref(), Some("Fix the cart ↵ and test it"));
        assert_eq!(s.main_model().as_deref(), Some("GPT-6.3 Astra"));
        assert_eq!(s.calls[1].error.as_deref(), Some("Exit code 1 ↵ no such file"));
        assert_eq!(s.calls[1].detail, "cat nothing");
        assert!(s.calls.iter().any(|c| c.path.as_deref() == Some("C:\\work\\shop\\a b.rs")));
        assert!(s.calls.iter().any(|c| c.tool == "mcp__docs__find" && c.error.as_deref() == Some("offline")));
        assert!(s.calls.iter().any(|c| c.path.as_deref() == Some("/home/me/a.png")));
        assert_eq!(s.turns()[0].secs, 12);
        assert!(!s.codex.turn);
    }

    #[test]
    fn reads_an_older_session() {
        let count = |at: &str, total: u64| {
            let last = json!({"input_tokens": 100, "cached_input_tokens": 60, "output_tokens": 5});
            let info = json!({"total_token_usage": {"total_tokens": total}, "last_token_usage": last});
            line(at, "event_msg", json!({"type": "token_count", "info": info}))
        };
        let call = |id: &str, args: &str| {
            line(
                "10:00:02",
                "response_item",
                json!({"type": "function_call", "name": "shell", "call_id": id, "arguments": args}),
            )
        };
        let output = |id: &str, text: &str| {
            line("10:00:03", "response_item", json!({"type": "function_call_output", "call_id": id, "output": text}))
        };
        let s = read(&[
            line("10:00:00", "session_meta", json!({"id": "t1", "cwd": "/home/me/shop"})),
            line("10:00:00", "turn_context", json!({"model": "gpt-5.5-codex"})),
            line("10:00:01", "event_msg", json!({"type": "user_message", "message": "Look"})),
            call("c1", r#"{"command":["bash","-lc","ls -la"]}"#),
            output("c1", r#"{"output":"x","metadata":{"exit_code":0}}"#),
            call("c2", r#"{"cmd":"make test"}"#),
            output("c2", "Exit code: 2\nWall time: 1 s\nOutput:\nno rule"),
            count("10:00:04", 105),
            // The same count again, with new limits.
            count("10:00:05", 105),
            count("10:00:06", 210),
            line("10:00:07", "event_msg", json!({"type": "user_message", "message": ""})),
            line(
                "10:00:08",
                "event_msg",
                json!({"type": "patch_apply_end", "success": true, "changes": {"a.rs": {"delete": {"content": "x\ny"}}}}),
            ),
            line("10:00:09", "event_msg", json!({"type": "web_search_end", "query": "make"})),
            line(
                "10:00:09",
                "event_msg",
                json!({"type": "mcp_tool_call_end", "invocation": {"server": "d", "tool": "t"}, "result": {"Err": "gone"}}),
            ),
        ]);
        let sum = s.summary(i64::MIN, i64::MAX);
        assert_eq!((sum.prompts, sum.replies, sum.tokens.output, sum.tokens.input), (2, 2, 10, 80));
        assert_eq!((sum.tool_calls, sum.errors, sum.removed, sum.web), (5, 2, 2, 1));
        assert_eq!((s.calls[0].detail.as_str(), s.calls[0].error.as_deref()), ("ls -la", None));
        assert_eq!(s.calls[1].error.as_deref(), Some("Exit code 2 ↵ no rule"));
        assert_eq!(s.prompts[1].text, "…");
        assert_eq!(s.main_model().as_deref(), Some("GPT-5.5 Codex"));
    }

    /// A fork's file starts with what it copied of the session it's from: counted there.
    #[test]
    fn a_fork_counts_only_its_own() {
        let prompt = |at: &str, text: &str| line(at, "event_msg", json!({"type": "user_message", "message": text}));
        let settings = |id: &str| {
            line(
                "10:02:00",
                "event_msg",
                json!({"type": "thread_settings_applied", "thread_id": id, "thread_settings": {}}),
            )
        };
        let meta = |id: &str, from: Value| {
            line("10:00:00", "session_meta", json!({"id": id, "cwd": "/p", "forked_from_id": from}))
        };
        let copied = [meta("f", json!("a")), meta("a", Value::Null), settings("a"), prompt("10:01:00", "theirs")];
        let own = [settings("f"), prompt("10:03:00", "mine"), settings("f")];
        let s = read(&[&copied[..], &own[..]].concat());
        let texts = |s: &Stats| s.prompts.len();
        assert_eq!((texts(&s), s.first_prompt.as_deref(), s.cwd.as_deref()), (1, Some("mine"), Some("/p")));
        // Not a fork: its settings change nothing.
        let s = read(&[meta("f", Value::Null), prompt("10:01:00", "one"), settings("f"), prompt("10:03:00", "two")]);
        assert_eq!(texts(&s), 2);
    }

    #[test]
    fn finds_sessions_and_their_helpers() {
        let dir = std::env::temp_dir().join(format!("trayward-codex-files-{}", std::process::id()));
        let day = dir.join("sessions/2026/12/31");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::create_dir_all(dir.join("archived_sessions")).unwrap();
        let write =
            |path: &Path, meta: Value| std::fs::write(path, line("10:00:00", "session_meta", meta) + "\n").unwrap();
        let main = day.join("rollout-2026-12-31T10-00-00-a.jsonl");
        let guard = day.join("rollout-2026-12-31T10-00-01-b.jsonl");
        let spawned = day.join("rollout-2026-12-31T10-00-02-c.jsonl");
        write(&main, json!({"id": "a", "source": "cli"}));
        write(&guard, json!({"id": "b", "parent_thread_id": "a", "source": {"subagent": {"other": "guardian"}}}));
        let spawn = json!({"parent_thread_id": "b", "agent_nickname": "Ada", "agent_role": "explorer"});
        write(&spawned, json!({"id": "c", "source": {"subagent": {"thread_spawn": spawn}}}));
        // Its session is gone.
        write(&day.join("rollout-2026-12-31T10-00-03-d.jsonl"), json!({"id": "d", "parent_thread_id": "gone"}));
        let id = "0199c0de-0000-7000-8000-00000000c0d1";
        let old = dir.join(format!("archived_sessions/rollout-2025-01-01T10-00-00-{id}.jsonl"));
        std::fs::write(&old, "{\"id\":\"no first line as today's\"}\n").unwrap();
        std::fs::write(day.join("notes.jsonl"), "").unwrap();

        let mut files = files_in(&dir);
        files.sort();
        assert_eq!(files, [(format!("codex:{id}"), old), ("codex:a".to_string(), main.clone())]);
        assert_eq!(helpers(&main), [guard.clone(), spawned.clone()]);
        // The list of sessions gives them the same ids: its statistics button finds them here.
        let listed = crate::codex::Reader::default().read(&dir, crate::os::now_ms() / 1000).sessions;
        assert!(listed.iter().any(|s| s.id == "codex:a"), "{listed:?}");
        assert_eq!(helper_name(&guard).1, "guardian");
        assert_eq!(helper_name(&spawned), (Some("Ada".into()), "explorer".into()));
        assert_eq!(
            (Provider::of("codex:a"), Provider::of("copilot:a"), Provider::of("a")),
            (Provider::Codex, Provider::Copilot, Provider::Claude)
        );
        // Listed while Codex still wrote its first line: read again until that says whose it is.
        let early = day.join("rollout-early.jsonl");
        for start in ["", r#"{"type":"session_me"#] {
            std::fs::write(&early, start).unwrap();
            assert_eq!(files_in(&dir).len(), 3);
        }
        assert_eq!(listing().heads[&early].unfinished, stamp(&early), "not read again until it changes");
        write(&early, json!({"id": "e", "parent_thread_id": "a"}));
        assert_eq!(files_in(&dir).len(), 2);
        assert_eq!(helpers(&main), [guard, spawned, early]);
        // Held by another program when it's first seen, and unchanged since: read once it's free.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held = day.join("rollout-held.jsonl");
            write(&held, json!({"id": "h", "parent_thread_id": "a"}));
            let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&held).unwrap();
            assert_eq!(files_in(&dir).len(), 2);
            assert!(!helpers(&main).contains(&held));
            drop(lock);
            assert_eq!(files_in(&dir).len(), 2);
            assert!(helpers(&main).contains(&held));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn takes_the_latest_name() {
        let names = parse_names(
            "{\"id\":\"a\",\"thread_name\":\"Old\"}\nbroken\n{\"id\":\"a\",\"thread_name\":\"New\"}\n{\"id\":\"b\",\"thread_name\":\" \"}\n",
        );
        assert_eq!((names.len(), names.get("a").map(String::as_str)), (1, Some("New")));
    }

    #[test]
    fn prices_openai_models() {
        let t =
            Tokens { input: 100_000, cache_read: 100_000, cache_write: 10_000, output: 10_000, ..Default::default() };
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} {b}");
        near(cost("gpt-6.3-astra", &t), 0.8 + 0.04 + 0.1 + 0.4);
        near(cost("gpt-5.5-codex", &t), cost("gpt-5.5", &t));
        near(cost("gpt-5.5-2026-04-01", &t), cost("gpt-5.5", &t));
        // Prices of their own, or none: not guessed.
        near(cost("gpt-5.5-pro", &t) + cost("gpt-6.3-astra-law", &t) + cost("codex-auto-review", &t), 0.0);
        let long = Tokens { input: 300_000, output: 10_000, ..Default::default() };
        near(cost("gpt-6-sol", &long), 1.2 + 0.15);
    }

    /// Counts this PC's own Codex sessions (by hand: `--ignored --nocapture`); prints numbers only.
    #[test]
    #[ignore = "reads this PC's own sessions"]
    fn counts_the_real_ones() {
        let started = std::time::Instant::now();
        for (_, path) in files_in(&crate::codex::home().unwrap()) {
            let s = crate::stats::of_file(&path).unwrap();
            let sum = s.summary(i64::MIN, i64::MAX);
            println!(
                "{:?} prompts {} replies {} calls {} errors {} web {} written {} cost {:.2} turns {:?} helpers {}",
                s.models,
                sum.prompts,
                sum.replies,
                sum.tool_calls,
                sum.errors,
                sum.web,
                sum.tokens.output,
                sum.cost,
                sum.turns,
                helpers(&path).len()
            );
        }
        println!("{:?}", started.elapsed());
    }
}
