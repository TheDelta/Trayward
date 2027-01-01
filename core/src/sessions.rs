//! Claude Code sessions and how they move between states.
//!
//! Two sources feed this, and both are optional:
//! - Claude Code's own list of running sessions (`~/.claude/sessions/*.json`,
//!   read by `registry.rs`). It covers every open session, hooks or not, with
//!   a coarse state: busy, waiting for the user, or idle.
//! - Hook events (`hook.rs`). They arrive instantly, count subagents, and tell
//!   a finished turn (`Stop`) apart from an interrupted one.
//!
//! The list only overrides the state when it's newer than the last change (`sync`); hook
//! events are taken in the order they arrive (`apply`). Pure logic, no Win32, so it is unit-tested.

use crate::hook::HookMessage;
use crate::transcripts::{self, Stats, WatchKind, Watcher};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Background tasks older than this are assumed gone.
const WATCH_MAX_SECS: i64 = 24 * 3600;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    /// Claude is working on a prompt.
    Working,
    /// Claude is waiting for you: a permission prompt or a question.
    NeedsInput,
    /// Claude finished and you haven't looked at it yet.
    Done,
    /// Nothing happening (seen, interrupted, or just opened).
    Idle,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub kind: String,
    /// When the hook said it started (unix ms).
    #[serde(default)]
    pub started_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub cwd: String,
    /// Title from the hook input, when Claude Code sent one.
    pub title: Option<String>,
    /// Title, model and token counts from the transcript.
    #[serde(default)]
    pub stats: Stats,
    /// Name of the VS Code window the session belongs to, e.g. "🚀 Shop".
    #[serde(default)]
    pub workspace: Option<String>,
    /// WSL distribution the session runs in, or `None` for Windows.
    #[serde(default)]
    pub distro: Option<String>,
    /// Claude Code's short session name, e.g. `web-game-01`.
    #[serde(default)]
    pub name: Option<String>,
    /// Start of the most recent prompt.
    pub last_prompt: Option<String>,
    pub status: Status,
    /// When `status` last changed (unix ms).
    pub since_ms: i64,
    /// Last event from any source (unix ms).
    pub updated_ms: i64,
    /// Subagents currently running.
    pub agents: Vec<Agent>,
    pub claude_pid: Option<u32>,
    pub claude_started: Option<u64>,
    /// When the Claude Code process started (unix ms); older background tasks died with an earlier one.
    #[serde(default)]
    pub process_started_ms: Option<i64>,
    /// VS Code's main process, when the session runs in VS Code.
    pub ide_pid: Option<u32>,
    /// How the session was started, e.g. `claude-vscode` or `cli`.
    pub entrypoint: Option<String>,
    /// Hook events arrive for this session.
    #[serde(default)]
    pub hooked: bool,
    /// When the session last finished a turn (unix ms); kept after it was seen.
    #[serde(default)]
    pub done_at: Option<i64>,
    /// When its last finished turn was seen (unix ms): it stays listed as done
    /// for a while after that too.
    #[serde(default)]
    pub seen_at: Option<i64>,
    /// Archived in the Claude Code extension.
    #[serde(default)]
    pub archived: bool,
    /// Claude Code's list says a command started in the background still runs (`shell`): the
    /// session's own or a subagent's, which its transcript doesn't show.
    #[serde(skip)]
    pub shell: bool,
    /// A tool event took "needs you" away: when, and since when it had needed
    /// the user. The event may have come from other work running in parallel
    /// (a subagent, another tool call) while the prompt is still open; the
    /// session list then says so (see `sync`).
    #[serde(skip)]
    tool_cleared: Option<(i64, i64)>,
    /// "Needs you" was given back after a tool event took it away: the
    /// prompt was announced already, and isn't again.
    #[serde(skip)]
    pub restored: bool,
    /// What the last Notification hook that made it need the user said ("Claude needs
    /// your permission to use Bash"), and when (unix ms). Kept in memory only.
    #[serde(skip)]
    notice: Option<(String, i64)>,
    /// When it last finished a turn and when that was seen, as a hook's "working" or "needs you"
    /// found them: work in the background (a subagent's) may have brought those, not a turn,
    /// and then they hold again (see `sync`).
    #[serde(skip)]
    done_before: Option<(i64, Option<i64>)>,
}

impl Session {
    /// A session known by its id alone, in `status` since `at` (unix ms).
    pub fn new(id: &str, status: Status, at: i64) -> Session {
        Session {
            id: id.to_string(),
            cwd: String::new(),
            title: None,
            stats: Stats::default(),
            workspace: None,
            distro: None,
            name: None,
            last_prompt: None,
            status,
            since_ms: at,
            updated_ms: at,
            agents: Vec::new(),
            claude_pid: None,
            claude_started: None,
            process_started_ms: None,
            ide_pid: None,
            entrypoint: None,
            hooked: false,
            done_at: (status == Status::Done).then_some(at),
            seen_at: None,
            archived: false,
            shell: false,
            tool_cleared: None,
            restored: false,
            notice: None,
            done_before: None,
        }
    }

    /// What the session waits for, as its Notification hook said ("Claude needs your
    /// permission to use Bash"), while it still needs the user since then.
    pub fn waiting_for(&self) -> Option<&str> {
        let (text, at) = self.notice.as_ref()?;
        (self.status == Status::NeedsInput && *at >= self.since_ms).then_some(text.as_str())
    }

    fn set_status(&mut self, status: Status, at: i64) {
        if self.status != status {
            self.tool_cleared = None;
            self.restored = false;
            self.status = status;
            self.since_ms = at;
            match status {
                Status::Done => {
                    (self.done_at, self.seen_at) = (Some(at), None);
                    self.done_before = None;
                }
                Status::Working | Status::NeedsInput => {
                    if let Some(done) = self.done_at.take() {
                        self.done_before = Some((done, self.seen_at.take()));
                    }
                }
                Status::Idle => {}
            }
        }
    }

    /// What the session is called in lists: its VS Code window's name, else its folder's.
    pub fn display_name(&self) -> String {
        self.workspace.clone().unwrap_or_else(|| self.project().to_string())
    }

    /// Folder name of the working directory, e.g. `my-app`.
    pub fn project(&self) -> &str {
        let trimmed = self.cwd.trim_end_matches(['\\', '/']);
        trimmed.rsplit(['\\', '/']).next().filter(|s| !s.is_empty()).unwrap_or("Claude")
    }

    /// Finished within `window_ms` before `at`, seen or not; a seen one counts from when it was seen, so looking at one
    /// that finished long ago doesn't drop it from the list at once.
    pub fn recently_done(&self, at: i64, window_ms: i64) -> bool {
        let since = self.done_at.map(|d| d.max(self.seen_at.unwrap_or(d)));
        matches!(self.status, Status::Done | Status::Idle) && since.is_some_and(|d| at - d < window_ms)
    }

    /// Listed as done at `at_ms`: finished and not seen, or finished (or seen) within
    /// [`DONE_STAYS_MS`]. Such a session still waits for the user: its cache is warned about.
    pub fn finished(&self, at_ms: i64) -> bool {
        self.status == Status::Done || self.recently_done(at_ms, DONE_STAYS_MS)
    }

    /// The state a list shows at `at_ms`: one that finished and was seen still shows as done for a
    /// while ([`DONE_STAYS_MS`]), and as long as something it started runs in the background.
    pub fn shown_status(&self, at_ms: i64) -> Status {
        let busy = || self.shell || !self.watchers(at_ms).is_empty() || self.running_agents(at_ms) > 0;
        if self.status == Status::Idle && (self.recently_done(at_ms, DONE_STAYS_MS) || busy()) {
            Status::Done
        } else {
            self.status
        }
    }

    /// Where it goes in a list at `at_ms`: its group (needs you, working, done, idle) and the time
    /// it's sorted by in it, newest first. A session seen when it was done stays among the done
    /// ones for [`DONE_STAYS_MS`], and while something it started runs.
    pub fn list_place(&self, at_ms: i64) -> (u8, i64) {
        (self.shown_status(at_ms).rank(), self.shown_since(at_ms))
    }

    /// Since when it's in the state it shows at `at_ms` ([`Session::shown_status`], unix ms): a done
    /// one since it finished, seen or not.
    pub fn shown_since(&self, at_ms: i64) -> i64 {
        if self.shown_status(at_ms) == Status::Done { self.done_at.unwrap_or(self.since_ms) } else { self.since_ms }
    }

    /// It has needed the user for long ([`URGENT_AFTER_MS`]).
    pub fn urgent(&self, at_ms: i64) -> bool {
        self.status == Status::NeedsInput && at_ms - self.since_ms >= URGENT_AFTER_MS
    }

    /// Its model and tokens ("Opus 5.5 · 42k ctx · 3k out").
    pub fn details(&self) -> String {
        let mut details = Vec::new();
        if let Some(model) = &self.stats.model {
            details.push(transcripts::model_name(model));
        }
        if self.stats.context_tokens > 0 {
            details.push(format!("{} ctx", transcripts::tokens(self.stats.context_tokens)));
        }
        if self.stats.output_tokens > 0 {
            details.push(format!("{} out", transcripts::tokens(self.stats.output_tokens)));
        }
        details.join(" · ")
    }

    /// The background work that still runs, as a row names it: done with the turn, but not
    /// finished. None while it works on a prompt.
    pub fn watching(&self, at_ms: i64) -> Option<String> {
        let watchers = self.watchers(at_ms);
        let mut labels: Vec<String> = watchers.iter().map(|w| w.text()).collect();
        // A command in the background the transcript doesn't show (a subagent's): Claude Code's
        // list says one runs. A monitor is one too (its command runs in a shell).
        if self.shell && !watchers.iter().any(|w| matches!(w.kind, WatchKind::Command | WatchKind::Monitor)) {
            labels.push(crate::i18n::t("shell").into());
        }
        (self.status != Status::Working && !labels.is_empty()).then(|| labels.join(" · "))
    }

    /// Its prompt cache runs out within [`CACHE_WARN_SECS`] of `now` (unix seconds).
    pub fn cache_expiring(&self, now: i64) -> bool {
        self.stats.cache_expires_at.is_some_and(|e| e > now && e - now <= CACHE_WARN_SECS)
    }

    /// The best available description of the conversation.
    pub fn description(&self) -> Option<&str> {
        [&self.stats.title, &self.title, &self.last_prompt, &self.name]
            .into_iter()
            .find_map(|t| t.as_deref().filter(|t| !t.trim().is_empty()))
    }

    pub fn in_vscode(&self) -> bool {
        self.entrypoint.as_deref() == Some("claude-vscode")
    }

    /// Background work the session left running (commands, monitors,
    /// background agents, scheduled wake-ups) that is still going at `at_ms`.
    pub fn watchers(&self, at_ms: i64) -> Vec<&Watcher> {
        let t = at_ms / 1000;
        // Tasks from before the current process started died with the old one.
        let after = self.process_started_ms.map_or(i64::MIN, |p| p / 1000 - 5);
        self.stats
            .watchers
            .iter()
            .filter(|w| w.since >= after && w.until.is_none_or(|u| u > t) && t - w.since < WATCH_MAX_SECS)
            .collect()
    }

    /// Subagents running at `at_ms`: counted by hooks, or seen in the
    /// transcript (agents the turn waits for, and background agents, which
    /// keep running after the turn is done).
    pub fn running_agents(&self, at_ms: i64) -> usize {
        let background = self.watchers(at_ms).iter().filter(|w| w.kind == WatchKind::Agent).count();
        // Like the watchers: a call from before this process started died with the old one.
        let (t, after) = (at_ms / 1000, self.process_started_ms.map_or(i64::MIN, |p| p / 1000 - 5));
        let waited_for = self.stats.agent_calls.iter().filter(|c| **c >= after && t - **c < WATCH_MAX_SECS).count();
        self.agents.len().max(waited_for + background)
    }
}

/// State of a session in Claude Code's own session list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListedState {
    Busy,
    Waiting,
    Idle,
    Unknown,
}

impl ListedState {
    pub fn parse(s: &str) -> ListedState {
        match s {
            "busy" => ListedState::Busy,
            "waiting" => ListedState::Waiting,
            // "shell": idle, with a command it started in the background still running (the
            // transcript's watchers show that one).
            "idle" | "shell" => ListedState::Idle,
            _ => ListedState::Unknown,
        }
    }
}

/// A running session as Claude Code lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub id: String,
    pub pid: u32,
    pub started: Option<u64>,
    pub cwd: String,
    pub name: Option<String>,
    pub state: ListedState,
    /// Idle, with a command started in the background still running (`shell`).
    pub shell: bool,
    /// When `state` last changed (unix ms).
    pub state_at_ms: i64,
    pub entrypoint: Option<String>,
    /// WSL distribution, or `None` for Windows.
    pub distro: Option<String>,
    /// When the Claude Code process started (unix ms).
    pub started_ms: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sessions {
    list: Vec<Session>,
    /// Sessions the user hid, and when (unix ms). Kept when a session's process
    /// ends, so it stays hidden when it is resumed.
    #[serde(default)]
    hidden: BTreeMap<String, i64>,
    /// Sessions archived in the Claude Code extension, as last read; new ones start so.
    #[serde(skip)]
    archived: HashSet<String>,
}

/// Hidden sessions that are gone are forgotten after this long.
const HIDDEN_KEEP_MS: i64 = 30 * 24 * 3600 * 1000;

/// Notification types that mean Claude is blocked on the user.
const NEEDS_INPUT: &[&str] = &[
    "permission_prompt",
    "worker_permission_prompt",
    "elicitation_dialog",
    "elicitation_url_dialog",
    "agent_needs_input",
];

/// How long a hooked session that went idle waits for its `Stop` hook before
/// it counts as interrupted rather than done.
const STOP_GRACE_MS: i64 = 4_000;

impl Sessions {
    /// Saved sessions, each one that can be read: one that can't (damaged, or from a
    /// newer version) is left out, not all of them (`store::parse`).
    pub(crate) fn readable(v: &serde_json::Value) -> Sessions {
        serde_json::from_value(v.clone()).unwrap_or_else(|_| Sessions {
            list: crate::store::items(&v["list"]),
            hidden: serde_json::from_value(v["hidden"].clone()).unwrap_or_default(),
            archived: HashSet::new(),
        })
    }

    pub fn get(&self, id: &str) -> Option<&Session> {
        self.list.iter().find(|s| s.id == id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Session> {
        self.list.iter()
    }

    fn index_or_insert(&mut self, id: &str, status: Status, at: i64) -> usize {
        match self.list.iter().position(|s| s.id == id) {
            Some(i) => i,
            None => {
                let mut s = Session::new(id, status, at);
                s.archived = self.archived.contains(id);
                self.list.push(s);
                self.list.len() - 1
            }
        }
    }

    /// The list without when each session was last heard of: every event
    /// changes that, and nothing shown depends on it.
    fn shown(&self) -> (Vec<Session>, usize) {
        let list = self.list.iter().map(|s| Session { updated_ms: 0, ..s.clone() }).collect();
        (list, self.hidden.len())
    }

    /// Applies one hook event. Returns whether anything changed that shows
    /// (when the session was last heard of doesn't count).
    pub fn apply(&mut self, m: &HookMessage) -> bool {
        let before = self.shown();
        self.apply_inner(m);
        // A prompt of the user's own shows a hidden session again; a message
        // from another session or a task notification doesn't.
        if m.event == "UserPromptSubmit" && m.prompt.as_deref().is_some_and(crate::transcripts::is_user_text) {
            self.hidden.remove(&m.session_id);
        }
        self.unhide_needing();
        self.shown() != before
    }

    fn apply_inner(&mut self, m: &HookMessage) {
        if m.session_id.is_empty() {
            return;
        }
        if m.event == "SessionEnd" {
            self.list.retain(|s| s.id != m.session_id);
            return;
        }
        let at = m.at_ms;
        let needs_input = m.notification_type.as_deref().is_some_and(|t| NEEDS_INPUT.contains(&t));
        // A session first heard of mid-turn (e.g. tracking was just turned on) is working.
        let initial = match m.event.as_str() {
            "SessionStart" => Status::Idle,
            "Stop" => Status::Done,
            "Notification" if needs_input => Status::NeedsInput,
            _ => Status::Working,
        };
        let idx = self.index_or_insert(&m.session_id, initial, at);
        let s = &mut self.list[idx];
        s.hooked = true;
        s.updated_ms = s.updated_ms.max(at);
        if !m.cwd.is_empty() {
            s.cwd.clone_from(&m.cwd);
        }
        if m.title.is_some() {
            s.title.clone_from(&m.title);
        }
        if m.claude_pid.is_some() {
            s.claude_pid = m.claude_pid;
            s.claude_started = m.claude_started;
        }
        if m.ide_pid.is_some() {
            s.ide_pid = m.ide_pid;
        }
        if m.entrypoint.is_some() {
            s.entrypoint.clone_from(&m.entrypoint);
        }
        match m.event.as_str() {
            "UserPromptSubmit" => {
                if m.prompt.as_deref().is_some_and(crate::transcripts::is_user_text) {
                    s.last_prompt.clone_from(&m.prompt);
                }
                s.set_status(Status::Working, at);
            }
            "Notification" if needs_input => {
                s.set_status(Status::NeedsInput, at);
                if m.message.is_some() {
                    s.notice = m.message.clone().map(|text| (text, at));
                }
            }
            // Tool events run asynchronously and can arrive late, so they only
            // clear a pending prompt: they never undo "done".
            "PostToolUse" | "PostToolUseFailure" => {
                if s.status == Status::NeedsInput {
                    let waiting_since = s.since_ms;
                    s.set_status(Status::Working, at);
                    s.tool_cleared = Some((at, waiting_since));
                }
            }
            "Stop" => s.set_status(Status::Done, at),
            // A new process (started, resumed or cleared): agents of an earlier one are gone.
            "SessionStart" => s.agents.clear(),
            "SubagentStart" => {
                if let (Some(id), Some(kind)) = (&m.agent_id, &m.agent_type) {
                    // Claude Code's internal helpers report an empty type; skip them.
                    // A start that arrives after the transcript showed its end is late, not
                    // a new run; an agent continued after its end starts again later.
                    let known = s.agents.iter().any(|a| &a.id == id) || s.stats.agent_ended_since(id, at);
                    if !kind.is_empty() && !known {
                        s.agents.push(Agent { id: id.clone(), kind: kind.clone(), started_ms: at });
                    }
                }
            }
            "SubagentStop" => {
                if let Some(id) = &m.agent_id {
                    s.agents.retain(|a| &a.id != id);
                }
            }
            _ => {}
        }
    }

    /// Merges Claude Code's list of running sessions in. Returns whether
    /// anything changed.
    pub fn sync(&mut self, listed: &[Listed], at: i64) -> bool {
        let before = (self.list.clone(), self.hidden.len());
        // A process that moved on to another session (e.g. after /clear) no
        // longer runs the old one.
        self.list.retain(|s| {
            !listed.iter().any(|l| {
                Some(l.pid) == s.claude_pid && l.started == s.claude_started && l.distro == s.distro && l.id != s.id
            })
        });
        for l in listed {
            // The same session listed more than once (resumed in a second process): idle only
            // when each says so, since the newest of them.
            let same = || listed.iter().filter(|o| o.id == l.id);
            let idle_since = same().all(|o| o.state == ListedState::Idle).then(|| same().map(|o| o.state_at_ms).max());
            let initial = match l.state {
                ListedState::Busy => Status::Working,
                ListedState::Waiting => Status::NeedsInput,
                ListedState::Idle | ListedState::Unknown => Status::Idle,
            };
            let idx = self.index_or_insert(&l.id, initial, l.state_at_ms);
            let s = &mut self.list[idx];
            if !l.cwd.is_empty() {
                s.cwd.clone_from(&l.cwd);
            }
            s.name.clone_from(&l.name);
            s.distro.clone_from(&l.distro);
            s.shell = l.shell;
            s.claude_pid = Some(l.pid);
            s.claude_started = l.started;
            s.process_started_ms = l.started_ms;
            if s.entrypoint.is_none() {
                s.entrypoint.clone_from(&l.entrypoint);
            }
            s.updated_ms = s.updated_ms.max(l.state_at_ms);
            // A tool event cleared "needs you", but the list still says the
            // session waits, a while later: the event came from parallel work
            // and the prompt is still open.
            if let (ListedState::Waiting, Status::Working, Some((cleared, since))) = (l.state, s.status, s.tool_cleared)
            {
                if l.state_at_ms <= cleared && at - cleared >= STOP_GRACE_MS {
                    s.set_status(Status::NeedsInput, since);
                    s.restored = true;
                    continue;
                }
            }
            // Working since a hook said so, but the list has said it waits for a prompt since
            // before that, a while later: Claude Code lists a turn of its own as busy at once, so
            // no turn runs. The hook came from a subagent working in the background (a tool event
            // after its permission prompt was answered, its resume), whose end sends no `Stop`.
            // It's idle since the list says so (a turn the list then shows busy is news), and a
            // turn it had finished before is as it was, seen: the user answered the subagent.
            if let Some(since) = idle_since.flatten().filter(|&since| {
                s.hooked && s.status == Status::Working && since <= s.since_ms && at - s.since_ms >= STOP_GRACE_MS
            }) {
                s.set_status(Status::Idle, since);
                if let Some((done, seen)) = s.done_before.take() {
                    (s.done_at, s.seen_at) = (Some(done), Some(seen.unwrap_or(at)));
                }
                continue;
            }
            // Only news counts: what we know may be newer than the list.
            if l.state_at_ms <= s.since_ms {
                continue;
            }
            match (l.state, s.status) {
                (ListedState::Busy, Status::Working) | (ListedState::Waiting, Status::NeedsInput) => {}
                (ListedState::Busy, _) => s.set_status(Status::Working, l.state_at_ms),
                (ListedState::Waiting, _) => s.set_status(Status::NeedsInput, l.state_at_ms),
                (ListedState::Idle, Status::Working | Status::NeedsInput) => {
                    if !s.hooked {
                        // Without hooks, a turn that ends is a finished turn.
                        s.set_status(Status::Done, l.state_at_ms);
                    } else if at - l.state_at_ms >= STOP_GRACE_MS {
                        // No Stop hook came: the turn was interrupted.
                        s.set_status(Status::Idle, l.state_at_ms);
                        s.agents.clear();
                    }
                }
                _ => {}
            }
        }
        self.unhide_needing();
        (self.list.clone(), self.hidden.len()) != before
    }

    /// The hooks are gone (Claude Code hooks switched off): no session waits for
    /// its `Stop` hook any more, so the end of a turn counts as done again
    /// rather than interrupted. A hook that still arrives marks its session anew.
    pub fn unhook(&mut self) {
        for s in &mut self.list {
            s.hooked = false;
        }
    }

    /// A hidden session that needs the user shows again.
    fn unhide_needing(&mut self) {
        let list = &self.list;
        self.hidden.retain(|id, _| !list.iter().any(|s| &s.id == id && s.status == Status::NeedsInput));
    }

    /// Drops WSL sessions that are gone: their distribution stopped, or it
    /// was read (`scanned`) and no longer lists them. Windows sessions are
    /// checked by process instead (see `retain_alive`).
    pub fn retain_wsl(&mut self, running: &[String], scanned: &[String], listed: &[Listed]) -> bool {
        let n = self.list.len();
        self.list.retain(|s| match &s.distro {
            None => true,
            Some(d) if !running.contains(d) => false,
            Some(d) if scanned.contains(d) => listed.iter().any(|l| l.id == s.id),
            Some(_) => true,
        });
        self.list.len() != n
    }

    /// Updates what the transcript says about a session. Returns whether it changed.
    pub fn set_stats(&mut self, id: &str, stats: Stats) -> bool {
        // The transcript shows a prompt the user wrote after hiding it: show it again.
        let prompted = |hidden_at: &i64| stats.last_prompt_at.is_some_and(|p| p * 1000 > *hidden_at);
        if self.hidden.get(id).is_some_and(prompted) {
            self.hidden.remove(id);
        }
        let Some(s) = self.list.iter_mut().find(|s| s.id == id) else { return false };
        // Agents whose SubagentStop was missed (Trayward wasn't running): the
        // transcript shows they ended.
        let before = s.agents.len();
        s.agents.retain(|a| !stats.agent_ended_since(&a.id, a.started_ms));
        let changed = s.agents.len() != before || s.stats != stats;
        s.stats = stats;
        changed
    }

    /// Marks the sessions in `archived` as archived, all others as not.
    /// Returns whether anything changed.
    pub fn set_archived(&mut self, archived: &HashSet<String>) -> bool {
        self.archived.clone_from(archived);
        let mut changed = false;
        for s in &mut self.list {
            let a = archived.contains(&s.id);
            if s.archived != a {
                s.archived = a;
                changed = true;
            }
        }
        changed
    }

    /// Updates the VS Code window name of a session. Returns whether it changed.
    pub fn set_workspace(&mut self, id: &str, workspace: Option<String>) -> bool {
        match self.list.iter_mut().find(|s| s.id == id) {
            Some(s) if s.workspace != workspace => {
                s.workspace = workspace;
                true
            }
            _ => false,
        }
    }

    /// Marks a finished session as seen. Returns whether it changed.
    pub fn mark_seen(&mut self, id: &str, at: i64) -> bool {
        match self.list.iter_mut().find(|s| s.id == id && s.status == Status::Done) {
            Some(s) => {
                s.set_status(Status::Idle, at);
                s.seen_at = Some(at);
                true
            }
            None => false,
        }
    }

    /// Hides a session until the user writes in it or it needs them; work it
    /// does on its own (messages from other sessions, background tasks) doesn't count.
    pub fn hide(&mut self, id: &str, at: i64) -> bool {
        let Some(s) = self.list.iter_mut().find(|s| s.id == id) else { return false };
        // Hiding a finished session also means it has been seen.
        if s.status == Status::Done {
            s.set_status(Status::Idle, at);
        }
        self.hidden.insert(id.to_string(), at);
        let list = &self.list;
        self.hidden.retain(|id, t| at - *t < HIDDEN_KEEP_MS || list.iter().any(|s| &s.id == id));
        true
    }

    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden.contains_key(id)
    }

    /// Shows all hidden sessions again.
    pub fn unhide_all(&mut self) -> bool {
        let changed = self.hidden_count() > 0;
        self.hidden.clear();
        changed
    }

    /// Hidden sessions that are running.
    pub fn hidden_count(&self) -> usize {
        self.list.iter().filter(|s| self.is_hidden(&s.id)).count()
    }

    /// Drops sessions whose Claude Code process has exited.
    pub fn retain_alive(&mut self, alive: impl Fn(&Session) -> bool) -> bool {
        let n = self.list.len();
        self.list.retain(|s| alive(s));
        self.list.len() != n
    }

    /// Drops the sessions on this PC whose process ended (`at`: unix ms). WSL's are left to
    /// the collector, which checks them inside the distribution (`retain_wsl`); one without a
    /// pid goes after a day without events.
    pub fn drop_ended(&mut self, at: i64) -> bool {
        self.retain_alive(|s| match (&s.distro, s.claude_pid) {
            (Some(_), _) => true,
            (None, Some(pid)) => crate::os::process_alive(pid, s.claude_started),
            (None, None) => at - s.updated_ms < 24 * 3600 * 1000,
        })
    }

    /// Whether lists show `s`: not one the user hid, nor (with `hide_archived`) one archived
    /// in VS Code, unless it needs the user.
    pub fn shows(&self, s: &Session, hide_archived: bool) -> bool {
        let archived = hide_archived && s.archived && s.status != Status::NeedsInput;
        !(self.is_hidden(&s.id) || archived)
    }

    /// The sessions to announce after a change, from each one's state `before` it: those
    /// shown that just started to need the user or just finished ([`news`]). One given back
    /// after a tool event of parallel work was announced already. One seen for the first time
    /// is announced when it needs the user since `new_since` (unix ms, [`first_seen_since`]).
    pub fn announced(
        &self,
        before: &HashMap<String, Status>,
        hide_archived: bool,
        new_since: i64,
    ) -> Vec<(&Session, Status)> {
        news(self.list.iter().filter(|s| self.shows(s, hide_archived)).filter_map(|s| {
            let needs = s.status == Status::NeedsInput;
            let prev = match before.get(&s.id) {
                Some(prev) => *prev,
                None if needs && s.since_ms >= new_since => Status::Idle,
                None => return None,
            };
            (!(s.restored && needs)).then_some((s, prev, s.status))
        }))
    }

    /// Each session's state now, to compare with after a change ([`Sessions::announced`]).
    pub fn states(&self) -> HashMap<String, Status> {
        self.list.iter().map(|s| (s.id.clone(), s.status)).collect()
    }
}

impl Status {
    /// Its place in lists: what needs the user first, then what works, what's done, what's idle.
    pub fn rank(self) -> u8 {
        match self {
            Status::NeedsInput => 0,
            Status::Working => 1,
            Status::Done => 2,
            Status::Idle => 3,
        }
    }

    /// What it's called, in the user's language.
    pub fn label(self) -> &'static str {
        match self {
            Status::Working => crate::i18n::t("Working"),
            Status::NeedsInput => crate::i18n::t("Needs you"),
            Status::Done => crate::i18n::t("Done"),
            Status::Idle => crate::i18n::t("Idle"),
        }
    }
}

/// How long ago a session seen for the first time may have come to need the user to be news:
/// longer than a WSL distribution without sessions isn't looked into (`collector`).
const FIRST_SEEN_MS: i64 = 90_000;

/// Since when (unix ms) a session seen for the first time at `at_ms` must have come to need the
/// user to be announced ([`Sessions::announced`]): since the app, which has `run` so long,
/// started (what was there before isn't news), and not long ago (one that was only gone from
/// the lists for a moment).
pub fn first_seen_since(run: std::time::Duration, at_ms: i64) -> i64 {
    let run = i64::try_from(run.as_millis()).unwrap_or(i64::MAX);
    at_ms.saturating_sub(run.min(FIRST_SEEN_MS))
}

/// How long a session needs the user until it's urgent.
pub const URGENT_AFTER_MS: i64 = 10 * 60 * 1000;

/// `rows` in a list's order ([`Session::list_place`]): by group, the newest first in each.
pub fn in_list_order<T>(mut rows: Vec<((u8, i64), T)>) -> Vec<T> {
    rows.sort_by_key(|((group, at), _)| (*group, std::cmp::Reverse(*at)));
    rows.into_iter().map(|(_, row)| row).collect()
}

/// How long before a waiting session's prompt cache runs out it's warned about (seconds).
pub const CACHE_WARN_SECS: i64 = 10 * 60;

/// A session's state with `detail` (how long, what runs), as a list shows it: `Done · 3m`; an
/// idle one by its detail alone.
pub fn status_line(status: Status, detail: &str) -> String {
    match status {
        Status::Working => crate::i18n::f("Working · {0}", &[&detail]),
        Status::NeedsInput => crate::i18n::f("Needs you · {0}", &[&detail]),
        Status::Done => crate::i18n::f("Done · {0}", &[&detail]),
        Status::Idle => detail.to_string(),
    }
}

/// How long a finished session that was seen is still listed as done (ms): a glance at the list
/// doesn't move what just finished down among the idle ones.
pub const DONE_STAYS_MS: i64 = 65 * 60 * 1000;

/// The cache warning that's due at `now` (unix seconds): of `waiting` (the ids of the sessions that
/// wait for the user, as each app shows them, and when their caches run out), the one whose prompt cache runs out first within
/// [`CACHE_WARN_SECS`], with when; none for one already warned about for that time (`warned`).
fn cache_due<'a>(
    waiting: impl Iterator<Item = (&'a str, Option<i64>)>,
    warned: &HashMap<String, i64>,
    now: i64,
) -> Option<(&'a str, i64)> {
    waiting
        .filter_map(|(id, expires)| expires.map(|e| (id, e)))
        .filter(|(id, e)| *e > now && e - now <= CACHE_WARN_SECS && warned.get(*id) != Some(e))
        .min_by_key(|(_, e)| *e)
}

/// The warning that a session's prompt cache runs out soon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheWarning {
    pub id: String,
    /// When (unix seconds): what's kept to warn of it once.
    pub expires: i64,
    pub status: Status,
    pub headline: String,
    /// What the session is about.
    pub detail: String,
}

/// The cache warning to show now, once for each time (`warned`, by id): of Claude Code's
/// sessions that wait for the user (`own`) and the other agents' (`others`).
pub fn cache_warning<'a>(
    own: impl Iterator<Item = &'a Session>,
    others: impl Iterator<Item = (&'a crate::codex::Session, crate::provider::Provider)>,
    warned: &HashMap<String, i64>,
    now: i64,
) -> Option<CacheWarning> {
    let (own, others): (Vec<_>, Vec<_>) = (own.collect(), others.collect());
    let waiting = own.iter().map(|s| (s.id.as_str(), s.stats.cache_expires_at));
    let waiting = waiting.chain(others.iter().map(|(s, _)| (s.id.as_str(), s.waiting_cache())));
    let (id, expires) = cache_due(waiting, warned, now)?;
    let (name, status, detail) = match own.iter().find(|s| s.id == id) {
        Some(s) => (s.display_name(), s.status, s.description().unwrap_or_default().to_string()),
        None => {
            let (s, provider) = others.iter().find(|(s, _)| s.id == id)?;
            (format!("{} · {}", provider.name(), s.project()), s.status, s.title.clone())
        }
    };
    Some(CacheWarning { id: id.to_string(), expires, status, headline: cache_headline(&name, expires, now), detail })
}

/// A notification's headline for `s`, which just started to need the user or finished.
pub fn headline(s: &Session, status: Status) -> String {
    let name = s.display_name();
    match status {
        Status::NeedsInput => crate::i18n::f("{0} needs you", &[&name]),
        _ => crate::i18n::f("{0} is done", &[&name]),
    }
}

/// [`headline`] for a session of another agent (`Codex`), which has no name of its own: its project's.
pub fn agent_headline(agent: &str, project: &str, status: Status) -> String {
    match status {
        Status::NeedsInput => crate::i18n::f("{0} in {1} needs you", &[&agent, &project]),
        _ => crate::i18n::f("{0} in {1} is done", &[&agent, &project]),
    }
}

/// The warning's headline for a session (`name`) whose prompt cache runs out at `expires`.
fn cache_headline(name: &str, expires: i64, now: i64) -> String {
    crate::i18n::f("{0}: cache expires in {1}m", &[&name, &((expires - now + 59) / 60)])
}

/// The sessions that just started to need the user or just finished, from each one's
/// state before and now (sessions seen for the first time aren't in it): every one of
/// them, those that need the user first, each in the order given.
pub fn news<T>(sessions: impl IntoIterator<Item = (T, Status, Status)>) -> Vec<(T, Status)> {
    let (mut needs, mut done) = (Vec::new(), Vec::new());
    for (s, prev, status) in sessions {
        match (prev, status) {
            (Status::NeedsInput, Status::NeedsInput) => {}
            (_, Status::NeedsInput) => needs.push((s, status)),
            (Status::Working | Status::NeedsInput, Status::Done) => done.push((s, status)),
            _ => {}
        }
    }
    needs.extend(done);
    needs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warns_of_the_cache_that_runs_out_first_once() {
        let now = 1_800_000_000;
        let with = |id: &'static str, expires: Option<i64>| (id, expires);
        let list = [
            with("later", Some(now + 9 * 60)),
            with("first", Some(now + 3 * 60)),
            with("far", Some(now + 30 * 60)),
            with("gone", Some(now - 1)),
            with("none", None),
        ];
        let mut warned = HashMap::new();
        assert_eq!(cache_due(list.into_iter(), &warned, now), Some(("first", now + 3 * 60)));
        assert!(cache_headline("Codex · shop", now + 200, now).starts_with("Codex · shop: "));
        // Warned about: the next one, and the first again only for a new expiry.
        warned.insert("first".to_string(), now + 3 * 60);
        assert_eq!(cache_due(list.into_iter(), &warned, now).map(|(id, _)| id), Some("later"));
        warned.insert("later".to_string(), now + 9 * 60);
        assert!(cache_due(list.into_iter(), &warned, now).is_none());
    }

    #[test]
    fn a_cache_warning_names_whose_it_is() {
        use crate::provider::Provider;
        let now = 1_800_000_000;
        let mut own = Session::new("a", Status::Done, now * 1000);
        own.stats.cache_expires_at = Some(now + 300);
        let other = crate::codex::Session {
            id: "codex:b".into(),
            title: "Fix it".into(),
            cwd: "/p/shop".into(),
            status: Status::NeedsInput,
            cache_until: Some(now + 200),
            since: now,
            model: None,
            context_tokens: 0,
            reply: None,
        };
        let warning = |warned: &HashMap<String, i64>| {
            cache_warning([&own].into_iter(), [(&other, Provider::Codex)].into_iter(), warned, now)
        };
        let mut warned = HashMap::new();
        let first = warning(&warned).unwrap();
        assert_eq!((first.id.as_str(), first.status, first.detail.as_str()), ("codex:b", Status::NeedsInput, "Fix it"));
        assert!(first.headline.starts_with("Codex · shop: "));
        warned.insert(first.id, first.expires);
        let second = warning(&warned).unwrap();
        assert_eq!((second.id.as_str(), second.status), ("a", Status::Done));
        warned.insert(second.id, second.expires);
        assert_eq!(warning(&warned), None);
    }

    #[test]
    fn drops_sessions_whose_process_ended() {
        let at = 10 * 86_400 * 1000;
        let mut alive = Session::new("alive", Status::Working, at);
        alive.claude_pid = Some(std::process::id());
        let mut ended = Session::new("ended", Status::Working, at);
        ended.claude_pid = Some(u32::MAX - 7);
        let mut wsl = Session::new("wsl", Status::Working, at);
        wsl.distro = Some("Ubuntu".into());
        wsl.claude_pid = Some(u32::MAX - 7);
        let fresh = Session::new("fresh", Status::Idle, at - 3600 * 1000);
        let old = Session::new("old", Status::Idle, at - 2 * 86_400 * 1000);
        let mut sessions = Sessions { list: vec![alive, ended, wsl, fresh, old], ..Default::default() };
        assert!(sessions.drop_ended(at));
        let left: Vec<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(left, ["alive", "wsl", "fresh"]);
        assert!(!sessions.drop_ended(at));
    }

    #[test]
    fn announces_what_lists_show_and_ranks_states() {
        let mut archived = Session::new("archived", Status::Done, 0);
        archived.archived = true;
        let mut restored = Session::new("restored", Status::NeedsInput, 0);
        restored.restored = true;
        let mut sessions = Sessions {
            list: vec![
                Session::new("a", Status::NeedsInput, 0),
                archived,
                restored,
                Session::new("new", Status::Done, 0),
            ],
            ..Default::default()
        };
        let before: HashMap<String, Status> =
            [("a", Status::Working), ("archived", Status::Working), ("restored", Status::Working)]
                .into_iter()
                .map(|(id, st)| (id.to_string(), st))
                .collect();
        let ids = |v: Vec<(&Session, Status)>| v.into_iter().map(|(s, _)| s.id.clone()).collect::<Vec<_>>();
        // Hidden in VS Code's archive; given back; seen for the first time: not announced.
        assert_eq!(ids(sessions.announced(&before, true, 1)), ["a"]);
        assert_eq!(ids(sessions.announced(&before, false, 1)), ["a", "archived"]);
        // Seen for the first time, but it came to need the user just now: announced.
        sessions.list.push(Session::new("asks", Status::NeedsInput, 5));
        assert_eq!(ids(sessions.announced(&before, true, 5)), ["a", "asks"]);
        assert_eq!(ids(sessions.announced(&before, true, 6)), ["a"]);
        sessions.list.pop();
        let secs = std::time::Duration::from_secs;
        assert_eq!(first_seen_since(secs(20), 100_000), 80_000, "since the app started");
        assert_eq!(first_seen_since(secs(3600), 100_000), 10_000, "not long ago");
        assert!(sessions.hide("a", 1));
        assert!(!sessions.shows(sessions.get("a").unwrap(), true));
        assert_eq!(sessions.states().len(), 4);
        let mut ranks = [Status::Idle, Status::Done, Status::NeedsInput, Status::Working];
        ranks.sort_by_key(|s| s.rank());
        assert_eq!(ranks, [Status::NeedsInput, Status::Working, Status::Done, Status::Idle]);
        let mut named = Session::new("x", Status::Done, 0);
        named.cwd = "/home/u/shop".into();
        assert_eq!(headline(&named, Status::Done), "shop is done");
        assert_eq!(headline(&named, Status::NeedsInput), "shop needs you");
        assert_eq!(Status::NeedsInput.label(), "Needs you");
    }

    /// Every kind of question Claude Code asks: its own permission, a worker's, an MCP server's.
    #[test]
    fn every_kind_of_question_needs_the_user() {
        for kind in NEEDS_INPUT.iter().chain(&["idle_prompt"]) {
            let mut s = Sessions::default();
            s.apply(&msg("UserPromptSubmit", 1));
            s.apply(&HookMessage { notification_type: Some((*kind).into()), ..msg("Notification", 2) });
            let expected = if *kind == "idle_prompt" { Status::Working } else { Status::NeedsInput };
            assert_eq!(status(&s), expected, "{kind}");
        }
    }

    /// Every session that changed in one pass is announced (pushed, published), the ones
    /// that need the user first; not only the last one seen.
    #[test]
    fn announces_every_change_of_a_pass() {
        use Status::{Done, Idle, NeedsInput, Working};
        let changed = news([
            ("a", Working, Done),
            ("b", Working, NeedsInput),
            ("c", NeedsInput, Done),
            ("d", Done, NeedsInput),
            ("e", NeedsInput, NeedsInput),
            ("f", Idle, Done),
            ("g", Done, Working),
        ]);
        assert_eq!(changed, [("b", NeedsInput), ("d", NeedsInput), ("a", Done), ("c", Done)]);
        assert!(news(Vec::<(&str, Status, Status)>::new()).is_empty());
    }

    fn msg(event: &str, at: i64) -> HookMessage {
        HookMessage {
            event: event.into(),
            session_id: "s1".into(),
            cwd: "C:\\code\\proj".into(),
            at_ms: at,
            ..Default::default()
        }
    }

    fn listed(state: ListedState, at: i64) -> Listed {
        Listed {
            id: "s1".into(),
            pid: 10,
            started: Some(99),
            cwd: "C:\\code\\proj".into(),
            name: Some("proj-1a".into()),
            state,
            shell: false,
            state_at_ms: at,
            entrypoint: Some("claude-vscode".into()),
            distro: None,
            started_ms: None,
        }
    }

    fn status(s: &Sessions) -> Status {
        s.get("s1").unwrap().status
    }

    #[test]
    fn prompt_then_stop_is_done() {
        let mut s = Sessions::default();
        assert!(s.apply(&msg("SessionStart", 1)));
        assert_eq!(status(&s), Status::Idle);
        let mut p = msg("UserPromptSubmit", 2);
        p.prompt = Some("fix the bug".into());
        s.apply(&p);
        let x = s.get("s1").unwrap();
        assert_eq!((x.status, x.since_ms), (Status::Working, 2));
        assert_eq!(x.description(), Some("fix the bug"));
        s.apply(&msg("Stop", 3));
        assert_eq!(status(&s), Status::Done);
        assert_eq!(s.get("s1").unwrap().project(), "proj");
    }

    #[test]
    fn first_heard_mid_turn_is_working() {
        let mut s = Sessions::default();
        s.apply(&msg("PostToolUse", 1));
        assert_eq!(status(&s), Status::Working);
    }

    #[test]
    fn permission_prompt_needs_input_until_tool_runs() {
        let mut s = Sessions::default();
        s.apply(&msg("UserPromptSubmit", 1));
        let mut n = msg("Notification", 2);
        n.notification_type = Some("idle_prompt".into());
        s.apply(&n);
        assert_eq!(status(&s), Status::Working);
        n.notification_type = Some("permission_prompt".into());
        s.apply(&n);
        assert_eq!(status(&s), Status::NeedsInput);
        s.apply(&msg("PostToolUse", 3));
        assert_eq!(status(&s), Status::Working);
    }

    /// What the notification said shows while the session waits for that, not after.
    #[test]
    fn says_what_it_waits_for_while_it_waits() {
        let mut s = Sessions::default();
        s.apply(&msg("UserPromptSubmit", 1_000));
        let mut n = msg("Notification", 2_000);
        n.notification_type = Some("permission_prompt".into());
        n.message = Some("Claude needs your permission to use Bash".into());
        s.apply(&n);
        let waits = |s: &Sessions| s.get("s1").and_then(Session::waiting_for).map(str::to_string);
        assert_eq!(waits(&s).as_deref(), Some("Claude needs your permission to use Bash"));
        // Answered: gone. Needing the user again later (the list says so): not that.
        s.apply(&msg("PostToolUse", 3_000));
        assert_eq!(waits(&s), None);
        s.sync(&[listed(ListedState::Waiting, 9_000)], 9_000);
        assert_eq!(status(&s), Status::NeedsInput);
        assert_eq!(waits(&s), None);
        // Kept in memory only.
        assert!(!serde_json::to_string(&s).unwrap().contains("permission"));
    }

    #[test]
    fn a_prompt_still_open_after_parallel_work_needs_the_user_again() {
        let mut s = Sessions::default();
        s.apply(&msg("UserPromptSubmit", 1_000));
        s.sync(&[listed(ListedState::Waiting, 2_000)], 2_000);
        assert_eq!(status(&s), Status::NeedsInput);
        // Another tool call, running in parallel, finishes: the hook can't tell whose it was.
        s.apply(&msg("PostToolUse", 3_000));
        assert_eq!(status(&s), Status::Working);
        // The list read right after may be older than the event: nothing yet.
        s.sync(&[listed(ListedState::Waiting, 2_000)], 3_500);
        assert_eq!(status(&s), Status::Working);
        // Still waiting a while later: the prompt is open, since when it was asked.
        s.sync(&[listed(ListedState::Waiting, 2_000)], 3_000 + STOP_GRACE_MS);
        assert_eq!((status(&s), s.list[0].since_ms), (Status::NeedsInput, 2_000));

        // The prompt was answered: the list says busy, and it stays working.
        s.apply(&msg("PostToolUse", 9_000));
        s.sync(&[listed(ListedState::Busy, 8_900)], 9_000 + STOP_GRACE_MS);
        assert_eq!(status(&s), Status::Working);
        s.sync(&[listed(ListedState::Busy, 8_900)], 60_000);
        assert_eq!(status(&s), Status::Working);
    }

    #[test]
    fn late_tool_event_does_not_undo_done() {
        let mut s = Sessions::default();
        s.apply(&msg("UserPromptSubmit", 1));
        s.apply(&msg("Stop", 3));
        s.apply(&msg("PostToolUse", 2));
        assert_eq!(status(&s), Status::Done);
    }

    #[test]
    fn tracks_subagents() {
        let mut s = Sessions::default();
        let mut a = msg("SubagentStart", 1);
        a.agent_id = Some("a1".into());
        a.agent_type = Some("Explore".into());
        s.apply(&a);
        s.apply(&a); // duplicates ignored
        let mut internal = a.clone();
        internal.agent_id = Some("a2".into());
        internal.agent_type = Some(String::new());
        s.apply(&internal);
        assert_eq!(s.get("s1").unwrap().agents.len(), 1);
        let mut stop = msg("SubagentStop", 2);
        stop.agent_id = Some("a1".into());
        s.apply(&stop);
        assert!(s.get("s1").unwrap().agents.is_empty());
    }

    #[test]
    fn the_transcript_ends_agents_whose_stop_was_missed() {
        let mut s = Sessions::default();
        let mut a = msg("SubagentStart", 1);
        a.agent_id = Some("a1".into());
        a.agent_type = Some("general-purpose".into());
        s.apply(&a);
        assert_eq!(s.get("s1").unwrap().running_agents(1), 1);
        let stats = Stats { agents_ended: vec![("a1".into(), 0)], ..Stats::default() };
        assert!(s.set_stats("s1", stats));
        assert_eq!(s.get("s1").unwrap().running_agents(2), 0);
        // A late start of an agent that already ended doesn't count it again.
        s.apply(&a);
        assert_eq!(s.get("s1").unwrap().running_agents(3), 0);
        // Continued later (a message to it), it runs again until it ends again.
        let mut again = msg("SubagentStart", 5_000);
        again.agent_id = Some("a1".into());
        again.agent_type = Some("general-purpose".into());
        s.apply(&again);
        assert_eq!(s.get("s1").unwrap().running_agents(5_001), 1);
        let still = Stats { agents_ended: vec![("a1".into(), 0)], output_tokens: 1, ..Stats::default() };
        s.set_stats("s1", still);
        assert_eq!(s.get("s1").unwrap().running_agents(5_002), 1);
        let ended = Stats { agents_ended: vec![("a1".into(), 9)], ..Stats::default() };
        s.set_stats("s1", ended);
        assert_eq!(s.get("s1").unwrap().running_agents(9_001), 0);
    }

    #[test]
    fn background_agents_outlive_the_turn_but_not_the_process() {
        let mut s = Sessions::default();
        s.apply(&msg("UserPromptSubmit", 1));
        let mut a = msg("SubagentStart", 2);
        a.agent_id = Some("a1".into());
        a.agent_type = Some("general-purpose".into());
        s.apply(&a);
        s.apply(&msg("Stop", 3));
        assert_eq!(status(&s), Status::Done);
        assert_eq!(s.get("s1").unwrap().running_agents(3), 1);
        s.apply(&msg("SessionStart", 4));
        assert_eq!(s.get("s1").unwrap().running_agents(4), 0);
    }

    #[test]
    fn counts_agents_from_the_transcript() {
        let mut s = Session::new("s1", Status::Done, 0);
        let agent = |until| Watcher { kind: WatchKind::Agent, label: "Review".into(), since: 100, until };
        s.stats.agent_calls = vec![100];
        s.stats.watchers = vec![
            agent(None),
            agent(Some(150)),
            Watcher { kind: WatchKind::Command, label: "Build".into(), since: 100, until: None },
        ];
        assert_eq!(s.running_agents(120_000), 3);
        assert_eq!(s.running_agents(200_000), 2);
        // The process was started again since: what it waited for is gone.
        s.process_started_ms = Some(180_000);
        assert_eq!(s.running_agents(200_000), 0);
    }

    #[test]
    fn session_end_removes() {
        let mut s = Sessions::default();
        s.apply(&msg("SessionStart", 1));
        assert!(s.apply(&msg("SessionEnd", 2)));
        assert!(s.get("s1").is_none());
        assert!(!s.apply(&msg("SessionEnd", 3)));
    }

    #[test]
    fn listed_sessions_appear_with_their_state() {
        let mut s = Sessions::default();
        assert!(s.sync(&[listed(ListedState::Busy, 5)], 6));
        let x = s.get("s1").unwrap();
        assert_eq!((x.status, x.since_ms, x.claude_pid), (Status::Working, 5, Some(10)));
        assert_eq!(x.description(), Some("proj-1a"));
        assert!(x.in_vscode());
        s.sync(&[listed(ListedState::Waiting, 7)], 8);
        assert_eq!(status(&s), Status::NeedsInput);
        // Without hooks, going idle after work means done.
        s.sync(&[listed(ListedState::Idle, 9)], 10);
        assert_eq!(status(&s), Status::Done);
        // The same listing again changes nothing.
        assert!(!s.sync(&[listed(ListedState::Idle, 9)], 11));
    }

    #[test]
    fn idle_listing_of_a_new_session_is_idle() {
        let mut s = Sessions::default();
        s.sync(&[listed(ListedState::Idle, 5)], 6);
        assert_eq!(status(&s), Status::Idle);
    }

    #[test]
    fn hooked_session_waits_for_stop() {
        let mut s = Sessions::default();
        s.apply(&msg("UserPromptSubmit", 1));
        s.sync(&[listed(ListedState::Idle, 10)], 11);
        assert_eq!(status(&s), Status::Working); // Stop may still be on its way
        s.apply(&msg("Stop", 12));
        assert_eq!(status(&s), Status::Done);
    }

    /// A subagent in the background asks the user and goes on once answered, while the session
    /// itself waits for a prompt: its tool event says "working", but no turn runs, and no `Stop`
    /// will come. The list, idle all along, says so a while later.
    #[test]
    fn a_background_agents_work_is_no_turn() {
        let mut s = Sessions::default();
        s.apply(&msg("UserPromptSubmit", 1_000));
        s.apply(&msg("Stop", 2_000));
        s.sync(&[listed(ListedState::Idle, 2_000)], 2_100);
        let mut asks = msg("Notification", 10_000);
        asks.notification_type = Some("permission_prompt".into());
        s.apply(&asks);
        assert_eq!(status(&s), Status::NeedsInput);
        // Still needs the user, whatever the list says: the subagent waits for them.
        s.sync(&[listed(ListedState::Idle, 2_000)], 10_000 + STOP_GRACE_MS);
        assert_eq!(status(&s), Status::NeedsInput);
        s.apply(&msg("PostToolUse", 20_000));
        assert_eq!(status(&s), Status::Working);
        s.sync(&[listed(ListedState::Idle, 2_000)], 21_000);
        assert_eq!(status(&s), Status::Working);
        // The same session in a second process, busy with a turn: that one counts.
        let second = Listed { pid: 11, state: ListedState::Busy, state_at_ms: 19_000, ..listed(ListedState::Busy, 0) };
        s.sync(&[listed(ListedState::Idle, 2_000), second], 20_000 + STOP_GRACE_MS);
        assert_eq!(status(&s), Status::Working);
        s.sync(&[listed(ListedState::parse("shell"), 2_000)], 20_000 + STOP_GRACE_MS);
        // Idle since the list says so; the turn it had finished is done again, and seen.
        let x = s.get("s1").unwrap();
        assert_eq!((x.status, x.since_ms), (Status::Idle, 2_000));
        assert_eq!((x.done_at, x.seen_at), (Some(2_000), Some(20_000 + STOP_GRACE_MS)));
        // A turn the list shows busy after that is news, though the read came later.
        s.sync(&[listed(ListedState::Busy, 23_000)], 30_000);
        assert_eq!(status(&s), Status::Working);
        // A turn of its own: the list says busy, and it stays working.
        s.apply(&msg("UserPromptSubmit", 30_000));
        s.sync(&[listed(ListedState::Busy, 30_000)], 40_000);
        assert_eq!(status(&s), Status::Working);
        // Without hooks, "working" came from the list itself: an older list changes nothing.
        s.unhook();
        s.apply(&msg("UserPromptSubmit", 50_000));
        s.unhook();
        s.sync(&[listed(ListedState::Idle, 2_000)], 60_000);
        assert_eq!(status(&s), Status::Working);
    }

    #[test]
    fn hooked_session_without_stop_was_interrupted() {
        let mut s = Sessions::default();
        s.apply(&msg("UserPromptSubmit", 1));
        s.sync(&[listed(ListedState::Idle, 10)], 10 + STOP_GRACE_MS);
        assert_eq!(status(&s), Status::Idle);
    }

    #[test]
    fn stale_listing_does_not_override_newer_hooks() {
        let mut s = Sessions::default();
        s.apply(&msg("UserPromptSubmit", 1));
        s.apply(&msg("Stop", 20));
        s.sync(&[listed(ListedState::Busy, 15)], 21);
        assert_eq!(status(&s), Status::Done);
        // A new turn the list saw first does count.
        s.sync(&[listed(ListedState::Busy, 30)], 31);
        assert_eq!(status(&s), Status::Working);
    }

    #[test]
    fn process_that_moved_on_drops_old_session() {
        let mut s = Sessions::default();
        s.sync(&[listed(ListedState::Idle, 5)], 6);
        let mut cleared = listed(ListedState::Idle, 7);
        cleared.id = "s2".into();
        s.sync(&[cleared], 8);
        assert!(s.get("s1").is_none());
        assert!(s.get("s2").is_some());
    }

    #[test]
    fn wsl_sessions_follow_their_distro() {
        let mut s = Sessions::default();
        let mut wsl = listed(ListedState::Idle, 5);
        wsl.distro = Some("Ubuntu".into());
        s.sync(
            &[wsl.clone(), listed(ListedState::Idle, 5)].map(|mut l| {
                if l.distro.is_none() {
                    l.id = "win".into();
                    l.pid = 11;
                }
                l
            }),
            6,
        );
        let running = ["Ubuntu".to_string()];
        // A failed read of the distribution keeps its sessions.
        assert!(!s.retain_wsl(&running, &[], &[]));
        // Read and still listed: kept.
        assert!(!s.retain_wsl(&running, &running, &[wsl.clone()]));
        // Read and gone: dropped. Windows sessions are untouched.
        assert!(s.retain_wsl(&running, &running, &[]));
        assert!(s.get("s1").is_none());
        assert!(s.get("win").is_some());
        // A Windows process with the same pid doesn't push out a WSL session.
        s.sync(&[wsl.clone()], 7);
        let mut other = listed(ListedState::Idle, 8);
        other.id = "s2".into();
        s.sync(&[wsl, other], 9);
        assert!(s.get("s1").is_some());
        assert!(s.retain_wsl(&[], &[], &[]));
        assert!(s.get("s1").is_none());
    }

    #[test]
    fn marks_archived_sessions() {
        let mut s = Sessions::default();
        s.apply(&msg("SessionStart", 1));
        let ids: HashSet<String> = ["s1".to_string(), "s2".to_string()].into();
        assert!(s.set_archived(&ids));
        assert!(s.get("s1").unwrap().archived);
        assert!(!s.set_archived(&ids));
        // A session that appears later is archived from the start.
        let mut m = msg("SessionStart", 2);
        m.session_id = "s2".into();
        s.apply(&m);
        assert!(s.get("s2").unwrap().archived);
        assert!(s.set_archived(&Default::default()));
        assert!(!s.get("s1").unwrap().archived);
    }

    #[test]
    fn hiding_until_the_user_writes() {
        let mut s = Sessions::default();
        s.apply(&msg("Stop", 1));
        assert!(s.hide("s1", 2));
        assert!(s.is_hidden("s1"));
        assert_eq!(status(&s), Status::Idle);
        assert_eq!(s.hidden_count(), 1);
        // Another session's message starts a turn: still hidden.
        let mut peer = msg("UserPromptSubmit", 3);
        peer.prompt = Some("Another Claude session sent a message: <cross-session-message>".into());
        s.apply(&peer);
        s.apply(&msg("Stop", 4));
        assert!(s.is_hidden("s1"));
        // So is a turn seen only in the session list.
        s.sync(&[listed(ListedState::Busy, 5)], 5);
        s.sync(&[listed(ListedState::Idle, 6)], 6 + STOP_GRACE_MS);
        assert!(s.is_hidden("s1"));
        // The user's own prompt shows it.
        let mut p = msg("UserPromptSubmit", 7);
        p.prompt = Some("fix the bug".into());
        s.apply(&p);
        assert!(!s.is_hidden("s1"));
        s.hide("s1", 8);
        assert!(s.unhide_all());
        assert_eq!(s.hidden_count(), 0);
    }

    #[test]
    fn hidden_until_a_prompt_in_the_transcript_or_a_question() {
        let mut s = Sessions::default();
        s.sync(&[listed(ListedState::Idle, 1)], 1);
        s.hide("s1", 10_000);
        // A prompt from before hiding changes nothing; a newer one shows it.
        s.set_stats("s1", Stats { last_prompt_at: Some(9), ..Default::default() });
        assert!(s.is_hidden("s1"));
        s.set_stats("s1", Stats { last_prompt_at: Some(11), ..Default::default() });
        assert!(!s.is_hidden("s1"));
        // Needing the user shows it too.
        s.hide("s1", 20_000);
        s.sync(&[listed(ListedState::Waiting, 20_001)], 20_001);
        assert!(!s.is_hidden("s1"));
    }

    #[test]
    fn hidden_sessions_stay_hidden_when_resumed() {
        let mut s = Sessions::default();
        s.sync(&[listed(ListedState::Idle, 1)], 1);
        s.hide("s1", 2);
        assert!(s.retain_alive(|_| false));
        assert_eq!(s.hidden_count(), 0);
        s.sync(&[listed(ListedState::Idle, 3)], 3);
        assert!(s.is_hidden("s1"));
        assert_eq!(s.hidden_count(), 1);
    }

    #[test]
    fn seen_and_recently_done() {
        let mut s = Sessions::default();
        for (id, ev, at) in [("a", "Stop", 1), ("b", "UserPromptSubmit", 2), ("c", "Stop", 3)] {
            let mut m = msg(ev, at);
            m.session_id = id.into();
            s.apply(&m);
        }
        assert!(s.mark_seen("c", 4));
        // Seen, but still recently done.
        let c = s.get("c").unwrap();
        assert!(c.recently_done(5, 10) && !c.recently_done(20, 10));
        assert!(!s.get("b").unwrap().recently_done(5, 10));
        assert!(!s.mark_seen("b", 4));
        // Seen long after it finished: it counts from then.
        let mut m = msg("Stop", 30);
        m.session_id = "d".into();
        s.apply(&m);
        assert!(s.mark_seen("d", 100));
        let d = s.get("d").unwrap();
        assert!(d.recently_done(105, 10) && !d.recently_done(111, 10));
        // Working again: the time it was seen goes with the turn.
        let mut m = msg("UserPromptSubmit", 106);
        m.session_id = "d".into();
        s.apply(&m);
        assert_eq!(s.get("d").unwrap().seen_at, None);
    }

    /// A finished session seen (Idle now) is listed as done for [`DONE_STAYS_MS`], among the done
    /// ones, newest first, and its cache still counts as waiting for the user.
    #[test]
    fn a_seen_session_is_listed_as_done_for_a_while() {
        let mut s = Sessions::default();
        for (id, ev, at) in [("a", "Stop", 1_000), ("b", "UserPromptSubmit", 2_000), ("c", "Stop", 3_000)] {
            let mut m = msg(ev, at);
            m.session_id = id.into();
            s.apply(&m);
        }
        assert!(s.mark_seen("a", 4_000));
        let (a, b, c) = (s.get("a").unwrap(), s.get("b").unwrap(), s.get("c").unwrap());
        assert_eq!(a.status, Status::Idle);
        assert_eq!(a.shown_status(5_000), Status::Done, "a glance doesn't make it idle");
        assert!(a.finished(5_000) && c.finished(5_000) && !b.finished(5_000));
        assert_eq!((a.list_place(5_000).0, b.list_place(5_000).0, c.list_place(5_000).0), (2, 1, 2));
        assert!(c.list_place(5_000).1 > a.list_place(5_000).1, "the newest done first");
        // An hour and more after it was seen: idle.
        let later = 4_000 + DONE_STAYS_MS;
        assert_eq!(a.shown_status(later), Status::Idle);
        assert!(!a.finished(later));
        assert_eq!(a.list_place(later).0, 3);
        assert_eq!(c.shown_status(later), Status::Done, "not seen: done until it is");
    }

    #[test]
    fn a_cache_expiring_is_one_in_its_last_minutes() {
        let mut s = Session::new("x", Status::NeedsInput, 0);
        assert!(!s.cache_expiring(100));
        s.stats.cache_expires_at = Some(100 + CACHE_WARN_SECS);
        assert!(s.cache_expiring(100) && !s.cache_expiring(99) && !s.cache_expiring(100 + CACHE_WARN_SECS));
    }

    #[test]
    fn description_prefers_transcript_title() {
        let mut s = Sessions::default();
        let mut p = msg("UserPromptSubmit", 1);
        p.prompt = Some("prompt".into());
        s.apply(&p);
        let stats = Stats { title: Some("Nice title".into()), ..Default::default() };
        assert!(s.set_stats("s1", stats.clone()));
        assert!(!s.set_stats("s1", stats));
        assert_eq!(s.get("s1").unwrap().description(), Some("Nice title"));
    }

    #[test]
    fn project_name_from_cwd() {
        let mut x = Session::new("x", Status::Idle, 0);
        x.cwd = "c:\\dev\\tools\\my-app\\".into();
        assert_eq!(x.project(), "my-app");
        x.cwd = String::new();
        assert_eq!(x.project(), "Claude");
        assert_eq!(x.display_name(), "Claude");
        x.workspace = Some("🛍️ Shop".into());
        assert_eq!(x.display_name(), "🛍️ Shop");
    }

    #[test]
    fn a_hook_tells_where_the_session_runs() {
        let mut s = Sessions::default();
        // No session id: nothing to say.
        assert!(!s.apply(&HookMessage { session_id: String::new(), ..msg("UserPromptSubmit", 1) }));
        let m = HookMessage {
            title: Some("Fix it".into()),
            claude_pid: Some(42),
            claude_started: Some(7),
            ide_pid: Some(43),
            entrypoint: Some("cli".into()),
            ..msg("UserPromptSubmit", 2)
        };
        assert!(s.apply(&m));
        let x = s.get("s1").unwrap();
        assert_eq!(
            (x.title.as_deref(), x.claude_pid, x.claude_started, x.ide_pid),
            (Some("Fix it"), Some(42), Some(7), Some(43))
        );
        assert!(!x.in_vscode() && s.iter().count() == 1);
        // A stop for an agent it never heard start, and one without its id: nothing changes.
        assert!(!s.apply(&HookMessage { agent_id: Some("a9".into()), ..msg("SubagentStop", 3) }));
        assert!(!s.apply(&msg("SubagentStop", 4)));
        assert_eq!(ListedState::parse("waiting"), ListedState::Waiting);
        assert_eq!(ListedState::parse("asleep"), ListedState::Unknown);
    }

    #[test]
    fn the_list_says_what_hooks_missed() {
        let mut s = Sessions::default();
        s.apply(&msg("Stop", 1));
        assert_eq!(status(&s), Status::Done);
        // Working again, then waiting for the user, by the list alone.
        assert!(s.sync(&[listed(ListedState::Busy, 10)], 10));
        assert_eq!(status(&s), Status::Working);
        assert!(s.sync(&[listed(ListedState::Waiting, 20)], 20));
        assert_eq!(status(&s), Status::NeedsInput);
        // A state it doesn't know: the status stays.
        s.sync(&[listed(ListedState::Unknown, 30)], 30);
        assert_eq!(status(&s), Status::NeedsInput);
        // Hooks switched off: a turn that ends in the list is done, not interrupted.
        s.apply(&msg("UserPromptSubmit", 40));
        s.unhook();
        assert!(s.sync(&[listed(ListedState::Idle, 41)], 41));
        assert_eq!(status(&s), Status::Done);
    }

    /// A turn that ends while a command it started runs on in the background: the list says
    /// "shell", which is done, without hooks too.
    #[test]
    fn a_turn_with_a_background_shell_ends() {
        assert_eq!(ListedState::parse("shell"), ListedState::Idle);
        let mut s = Sessions::default();
        s.apply(&msg("UserPromptSubmit", 1));
        s.unhook();
        assert!(s.sync(&[listed(ListedState::Busy, 10)], 10));
        assert_eq!(status(&s), Status::Working);
        let shell = Listed { shell: true, ..listed(ListedState::parse("shell"), 20) };
        assert!(s.sync(&[shell], 20));
        assert_eq!(status(&s), Status::Done);
        assert!(s.get("s1").unwrap().shell);
        // The command ended: the list says idle again.
        assert!(s.sync(&[listed(ListedState::Idle, 30)], 30));
        assert!(!s.get("s1").unwrap().shell);
    }

    #[test]
    fn names_its_window() {
        let mut s = Sessions::default();
        s.apply(&msg("SessionStart", 1));
        assert!(s.set_workspace("s1", Some("Shop".into())));
        assert!(!s.set_workspace("s1", Some("Shop".into())));
        assert!(!s.set_workspace("other", Some("Shop".into())));
        assert_eq!(s.get("s1").unwrap().display_name(), "Shop");
    }
}
