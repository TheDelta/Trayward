//! What the statistics say beyond their numbers, the same in both apps' windows: how a period
//! compares with the one before, what a session loads and what its starting context is made of,
//! and which tool calls a list shows.

use crate::i18n::{f, t};
use crate::setup::{Part, Setup};
use crate::stats::{
    self, Activity, AgentRun, Call, CallRow, DAY, Failure, HOUR, Overview, Period, SessionData, SessionInfo, Summary,
};
use crate::timefmt::{self, duration};
use crate::transcripts::tokens;

/// A count in at most five characters.
pub fn num(n: u64) -> String {
    if n < 10_000 { n.to_string() } else { tokens(n) }
}

/// A share in whole percent; a dash without one.
pub fn percent(v: Option<f64>) -> String {
    v.map_or("–".into(), |v| format!("{:.0}%", v * 100.0))
}

/// `n` in the template `one` or `many`, e.g. `"{0} file"` and `"{0} files"`.
pub fn plural(n: u64, one: &'static str, many: &'static str) -> String {
    f(if n == 1 { one } else { many }, &[&num(n)])
}

/// The hour, day or week (`bucket` seconds) of a chart that starts at `t`, as its tooltip says it.
pub fn bucket_title(t: i64, bucket: i64) -> String {
    let mid = t + 12 * HOUR;
    match bucket {
        HOUR => format!("{} – {}", timefmt::local_time(t, true), timefmt::local_time(t + HOUR, false)),
        DAY => format!("{} {}", timefmt::weekday(mid), timefmt::local_date(mid)),
        _ => f("Week of {0}", &[&timefmt::local_date(mid)]),
    }
}

/// What Claude did in an hour, a day or a week, for a chart's tooltip.
pub fn activity_lines(a: &Activity) -> Vec<String> {
    let mut lines = vec![if a.agent_output > 0 {
        f("{0} tokens written ({1} by agents)", &[&tokens(a.output + a.agent_output), &tokens(a.agent_output)])
    } else {
        f("{0} tokens written", &[&tokens(a.output)])
    }];
    lines.push(format!(
        "{} · {}",
        plural(a.prompts.into(), "{0} prompt", "{0} prompts"),
        plural(a.replies.into(), "{0} reply", "{0} replies")
    ));
    if a.tool_calls > 0 {
        let failed = if a.errors > 0 { format!(" · {}", f("{0} failed", &[&a.errors])) } else { String::new() };
        lines.push(format!("{}{failed}", plural(a.tool_calls.into(), "{0} tool call", "{0} tool calls")));
    }
    if a.cost > 0.0 {
        lines.push(f("≈ {0} at API prices", &[&stats::dollars(a.cost)]));
    }
    lines
}

/// A turn's length: `45s`, `3m 10s`, `1h 05m`.
pub fn turn_time(secs: i64) -> String {
    match secs.max(0) {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {:02}s", s / 60, s % 60),
        s => duration(s),
    }
}

// ---------- what the numbers mean ----------

/// Who wrote the tokens, and how many were thinking.
pub fn written_tip(s: &Summary) -> String {
    f(
        "{0} by the session itself, {1} by subagents. {2} of it was thinking.",
        &[&tokens(s.tokens.output), &tokens(s.agent_output), &tokens(s.tokens.thinking)],
    )
}

/// How much of what Claude read came from the prompt cache.
pub fn cache_tip(s: &Summary) -> String {
    f(
        "{0} of {1} input tokens were read from the prompt cache, which is cheaper and faster.",
        &[&tokens(s.tokens.cache_read), &tokens(s.tokens.context())],
    )
}

/// What the API value is.
pub fn price_tip(s: &Summary) -> String {
    f(
        "What these tokens would cost at the providers' API prices ({0} of it by subagents). Your plan is billed differently.",
        &[&stats::dollars(s.agent_cost)],
    )
}

/// The lines written, and those they replaced.
pub fn lines_tip(s: &Summary) -> String {
    f("{0} lines written and {1} lines replaced by edits.", &[&s.added, &s.removed])
}

// ---------- the period before ----------

/// What a period is compared with, as [`Change::line`] says it; none for all time, which has
/// nothing before it (see [`crate::stats::previous_range`]).
pub fn before(period: Period) -> Option<&'static str> {
    match period {
        Period::Today => Some(t("yesterday until this time")),
        Period::Week => Some(t("the 7 days before")),
        Period::Month => Some(t("the 30 days before")),
        Period::All => None,
    }
}

/// A number's change against the period before.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// In percent of the number before.
    pub percent: f64,
    /// What it's compared with ([`before`]).
    pub what: String,
}

impl Change {
    /// The change from `before` to `now`, if there was something before.
    pub fn new(now: f64, before: f64, what: &str) -> Option<Change> {
        (before > 0.0).then(|| Change { percent: (now - before) / before * 100.0, what: what.to_string() })
    }

    /// Next to its number: `▲ 20%`, `▼ 50%`, `= same as before`.
    pub fn short(&self) -> String {
        match self.percent {
            p if p.abs() < 1.0 => t("= same as before").to_string(),
            p => format!("{} {:.0}%", if p > 0.0 { "▲" } else { "▼" }, p.abs().min(999.0)),
        }
    }

    /// In a sentence: `20% more than the 7 days before.`
    pub fn line(&self) -> String {
        let percent = format!("{:.0}", self.percent.abs());
        match self.percent {
            p if p.abs() < 1.0 => f("About the same as {0}.", &[&self.what]),
            p if p > 0.0 => f("{0}% more than {1}.", &[&percent, &self.what]),
            _ => f("{0}% less than {1}.", &[&percent, &self.what]),
        }
    }
}

// ---------- what a session loads ----------

/// What a session loads, a row each: its name and how many.
pub fn setup_rows(s: &Setup) -> Vec<(&'static str, String)> {
    let mcp = if s.mcp_tools > 0 {
        f("{0} · {1} tools", &[&s.mcp_servers, &s.mcp_tools])
    } else {
        num(s.mcp_servers.into())
    };
    vec![
        (t("Skills"), num(s.skills.into())),
        (t("MCP servers"), mcp),
        (t("Agent types"), num(s.agents.into())),
        (t("Instruction files"), num(s.instruction_files.into())),
        (t("Memory index"), if s.memory { t("loaded") } else { t("not loaded") }.to_string()),
    ]
}

/// [`setup_rows`] of session `d`, as far as its transcript says, and its project's memory files.
pub fn session_setup_rows(d: &SessionData) -> Vec<(&'static str, String)> {
    let setup = &d.stats.setup;
    let mut rows = if setup.known { setup_rows(setup) } else { Vec::new() };
    if let Some(n) = d.memory_files {
        rows.push((t("Memory files"), f("{0} in this project", &[&n])));
    }
    rows
}

/// A part of a whole, as a chart of its parts shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Slice<K> {
    pub part: K,
    pub name: &'static str,
    /// Its tokens: `3.5k`, or `~3.5k` for an estimate.
    pub size: String,
    /// Its share of the whole, from 0 to 1.
    pub share: f64,
}

/// A part of a starting context.
pub type StartPart = Slice<Part>;

impl<K> Slice<K> {
    /// Its share in percent: `12%`.
    pub fn percent(&self) -> String {
        format!("{:.0}%", self.share * 100.0)
    }
}

/// The parts of a starting context of `context` tokens; empty when the transcript doesn't say.
pub fn start_parts(setup: &Setup, context: Option<u64>) -> Vec<StartPart> {
    let parts = setup.parts(context.unwrap_or(0));
    let total = parts.iter().map(|p| p.1).sum::<u64>().max(1) as f64;
    parts
        .into_iter()
        .map(|(part, n)| Slice {
            part,
            name: t(part.label()),
            size: format!("~{}", tokens(n)),
            share: n as f64 / total,
        })
        .collect()
}

/// The middle one of a period's starting contexts, in tokens; none when no transcript says.
pub fn median_start(o: &Overview) -> Option<u64> {
    let mut sizes: Vec<u64> = o.starts.iter().map(|s| s.1).collect();
    sizes.sort_unstable();
    sizes.get(sizes.len() / 2).copied()
}

/// [`setup_rows`] of a period's latest session, and all projects' memory files.
pub fn overview_setup_rows(o: &Overview) -> Vec<(&'static str, String)> {
    let mut rows = o.setup.as_ref().map(|(s, _)| setup_rows(s)).unwrap_or_default();
    // Claude Code's: not looked at while it's off.
    if let Some(n) = o.memory_files {
        rows.push((t("Memory files"), f("{0} in all projects", &[&n])));
    }
    rows
}

/// How big a starting context is: `51k before the first reply`.
pub fn start_note(context: u64) -> String {
    f("{0} before the first reply", &[&tokens(context)])
}

// ---------- a session's tokens and context ----------

/// A kind of tokens of a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    CacheRead,
    CacheWrite,
    Input,
    Output,
    /// What its subagents wrote.
    Agents,
}

/// A session's tokens by kind.
pub fn token_parts(s: &Summary) -> Vec<Slice<TokenKind>> {
    let parts = [
        (TokenKind::CacheRead, t("Cache read"), s.tokens.cache_read),
        (TokenKind::CacheWrite, t("Cache write"), s.tokens.cache_write),
        (TokenKind::Input, t("Input"), s.tokens.input),
        (TokenKind::Output, t("Output"), s.tokens.output),
        (TokenKind::Agents, t("By agents"), s.agent_output),
    ];
    let total = parts.iter().map(|p| p.2).sum::<u64>().max(1) as f64;
    parts.into_iter().map(|(part, name, n)| Slice { part, name, size: tokens(n), share: n as f64 / total }).collect()
}

/// How many of a session's tokens were thinking.
pub fn thinking_note(s: &Summary) -> String {
    f("{0} thinking", &[&tokens(s.tokens.thinking)])
}

/// The largest a session's context got, against its model's: `peak 160k of 200k`.
pub fn context_note(d: &SessionData) -> String {
    let peak = tokens(d.context.iter().map(|c| c.1).max().unwrap_or(0));
    let model = d.stats.replies.last().and_then(|r| d.stats.model(r));
    match model.and_then(crate::transcripts::context_window) {
        Some(window) => f("peak {0} of {1}", &[&peak, &tokens(window)]),
        None => f("peak {0}", &[&peak]),
    }
}

// ---------- a session's subagents ----------

/// Names with how often each comes, the most frequent first: `fork ×5 · Explore ×2`.
pub fn counted<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let mut by: Vec<(&str, u32)> = Vec::new();
    for name in names.filter(|n| !n.is_empty()) {
        match by.iter_mut().find(|(n, _)| *n == name) {
            Some((_, count)) => *count += 1,
            None => by.push((name, 1)),
        }
    }
    by.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let parts: Vec<String> = by
        .iter()
        .map(|(name, count)| if *count > 1 { format!("{name} ×{count}") } else { (*name).to_string() })
        .collect();
    parts.join(" · ")
}

/// What a session's subagents did, summed up, as rows of a card: how many, of which
/// types, on which models, how long they ran, what they wrote. None for a session without.
pub fn agent_rows(d: &SessionData) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    if !d.agents.is_empty() {
        let running = d.agents.iter().filter(|a| a.running).count();
        let mut started = num(d.agents.len() as u64);
        if running > 0 {
            started = format!("{started} · {}", f("{0} running", &[&running]));
        }
        rows.push((t("Started"), started));
        rows.push((t("Types"), counted(d.agents.iter().map(|a| a.kind.as_str()))));
        rows.push((t("Models"), counted(d.agents.iter().filter_map(|a| a.model.as_deref()))));
        // Each from its first reply to its last; agents that ran side by side count each.
        let ran: Vec<i64> = d.agents.iter().filter_map(|a| Some((a.last_at? - a.first_at?).max(0))).collect();
        rows.push((t("Ran for"), f("{0} in total", &[&duration(ran.iter().sum())])));
        rows.push((t("Longest"), duration(ran.iter().copied().max().unwrap_or(0))));
        rows.retain(|(_, value)| !value.is_empty());
    }
    // A kept session has its agents' replies, not the agents themselves.
    if d.summary.agent_output > 0 {
        rows.push((t("Tokens written"), tokens(d.summary.agent_output)));
        rows.push((t("API value"), stats::dollars(d.summary.agent_cost)));
    }
    rows
}

/// Most subagents a session's map shows at first.
pub const MAP_AGENTS: usize = 12;

/// How many subagents there are, and how many of them run: `5 agents · 1 running`.
pub fn agents_note(agents: &[AgentRun]) -> String {
    let all = plural(agents.len() as u64, "{0} agent", "{0} agents");
    match agents.iter().filter(|a| a.running).count() {
        0 => all,
        running => format!("{all} · {}", f("{0} running", &[&running])),
    }
}

/// The session's own line in the map: its model and its context.
pub fn session_line(d: &SessionData) -> String {
    let context = d.context.last().map_or(0, |c| c.1);
    f("{0} · {1} in context", &[&d.stats.main_model().unwrap_or_default(), &tokens(context)])
}

/// How long a subagent ran, from its first reply to its last.
fn agent_secs(a: &AgentRun) -> i64 {
    a.last_at.zip(a.first_at).map_or(0, |(last, first)| last - first)
}

/// A subagent's line in the map: `12m · 94k written · 31 calls`.
pub fn agent_line(a: &AgentRun) -> String {
    f("{0} · {1} written · {2} calls", &[&duration(agent_secs(a)), &tokens(a.output), &a.tool_calls])
}

/// All about a subagent, a line each; `when` says when it started.
pub fn agent_lines(a: &AgentRun, when: &dyn Fn(i64) -> String) -> Vec<String> {
    let mut lines = Vec::new();
    if !a.kind.is_empty() {
        lines.push(f("Type: {0}", &[&a.kind]));
    }
    if let Some(m) = &a.model {
        lines.push(f("Model: {0}", &[m]));
    }
    lines.push(f("{0} tokens written, {1} in context at the end", &[&tokens(a.output), &tokens(a.context)]));
    lines.push(f("{0} tool calls, {1} failed", &[&a.tool_calls, &a.errors]));
    lines.push(f("API value: {0}", &[&stats::dollars(a.cost)]));
    if let Some(start) = a.first_at {
        lines.push(f("Started {0}, ran {1}", &[&when(start), &duration(agent_secs(a))]));
    }
    lines.push(if a.running { t("Still running").to_string() } else { t("Finished").to_string() });
    lines
}

// ---------- lists of tool calls ----------

/// Which tool calls a list shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallFilter {
    All,
    /// Those that failed, not those the user declined.
    Failed,
    Tool(String),
    /// Failures with this [`Call::signature`].
    Error(String),
}

impl CallFilter {
    /// Whether its list shows [`failure_groups`] over the calls.
    pub fn groups_failures(&self) -> bool {
        matches!(self, CallFilter::Failed | CallFilter::Error(_))
    }

    /// What a click on the failures with `signature` lists: those alone, or, when they are what's
    /// listed, all that failed again.
    pub fn picked(&self, signature: &str) -> CallFilter {
        let these = CallFilter::Error(signature.to_string());
        if *self == these { CallFilter::Failed } else { these }
    }

    /// Whether a list with this filter shows `call`.
    pub fn takes(&self, call: &Call) -> bool {
        match self {
            CallFilter::All => true,
            CallFilter::Failed => call.error.is_some() && !call.declined(),
            CallFilter::Tool(tool) => call.tool == *tool,
            CallFilter::Error(signature) => call.signature().as_ref() == Some(signature),
        }
    }

    /// The list's title.
    pub fn title(&self) -> String {
        match self {
            CallFilter::All => t("Tool calls").to_string(),
            CallFilter::Failed => t("Failed tool calls").to_string(),
            CallFilter::Tool(tool) => f("{0} calls", &[tool]),
            CallFilter::Error(_) => t("Failures like this").to_string(),
        }
    }
}

/// Most tools a list of calls offers to show alone.
const FILTER_TOOLS: usize = 12;

/// The filters a list of tool calls offers, each with its name and how many it takes: all, those
/// that failed, and each of the tools called most.
pub fn call_filters(calls: &[CallRow]) -> Vec<(CallFilter, String)> {
    let failed = calls.iter().filter(|r| CallFilter::Failed.takes(&r.call)).count();
    let mut filters = vec![
        (CallFilter::All, f("All  {0}", &[&num(calls.len() as u64)])),
        (CallFilter::Failed, f("Failed  {0}", &[&num(failed as u64)])),
    ];
    let tools = tool_counts(calls.iter().map(|r| &r.call)).into_iter().take(FILTER_TOOLS);
    filters.extend(tools.map(|(tool, n)| {
        let name = format!("{tool}  {}", num(n));
        (CallFilter::Tool(tool), name)
    }));
    filters
}

/// The filters the list of all sessions offers, each with its name and how many it takes: all
/// (none), those not archived in VS Code (false), those archived (true).
pub fn session_filters(sessions: &[SessionInfo]) -> [(Option<bool>, String); 3] {
    let archived = sessions.iter().filter(|s| s.archived).count() as u64;
    let all = sessions.len() as u64;
    [
        (None, f("All  {0}", &[&num(all)])),
        (Some(false), f("Not archived  {0}", &[&num(all - archived)])),
        (Some(true), f("Archived  {0}", &[&num(archived)])),
    ]
}

/// Whether the list of all sessions shows `session` with the filter `archived`
/// ([`session_filters`]).
pub fn session_taken(session: &SessionInfo, archived: Option<bool>) -> bool {
    archived.is_none_or(|a| session.archived == a)
}

/// Most groups of failures a list of calls shows over it.
const FAILURE_GROUPS: usize = 6;

/// The failures of a list of calls by kind, the most frequent first: what the lists of failed
/// calls show over them, to pick one.
pub fn failure_groups(calls: &[CallRow]) -> Vec<Failure> {
    let mut groups = stats::failures(calls.iter().map(|r| &r.call));
    groups.truncate(FAILURE_GROUPS);
    groups
}

/// A call's error in a sentence: that it failed, or that the user (or a rule) didn't let it run.
pub fn call_error(call: &Call) -> Option<String> {
    let error = call.error.as_ref()?;
    Some(if call.declined() { f("Declined or blocked: {0}", &[error]) } else { f("Error: {0}", &[error]) })
}

/// How often each tool was called, the most first.
pub fn tool_counts<'a>(calls: impl Iterator<Item = &'a Call>) -> Vec<(String, u64)> {
    let mut counts: Vec<(String, u64)> = Vec::new();
    for call in calls {
        match counts.iter_mut().find(|(tool, _)| *tool == call.tool) {
            Some((_, n)) => *n += 1,
            None => counts.push((call.tool.clone(), 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};
    use crate::setup::Chars;

    #[test]
    fn compares_periods() {
        i18n::set(Choice::English);
        let change = |now, then| Change::new(now, then, "the 7 days before");
        let more = change(120.0, 100.0).unwrap();
        assert_eq!((more.short().as_str(), more.line().as_str()), ("▲ 20%", "20% more than the 7 days before."));
        let less = change(50.0, 100.0).unwrap();
        assert_eq!((less.short().as_str(), less.line().as_str()), ("▼ 50%", "50% less than the 7 days before."));
        let same = change(100.4, 100.0).unwrap();
        assert_eq!(
            (same.short().as_str(), same.line().as_str()),
            ("= same as before", "About the same as the 7 days before.")
        );
        // A huge change stays short next to its number.
        assert_eq!(change(5000.0, 1.0).unwrap().short(), "▲ 999%");
        // Nothing before: nothing to compare with.
        assert_eq!(change(5.0, 0.0), None);
        assert_eq!(before(Period::All), None);
        assert_eq!(before(Period::Today), Some("yesterday until this time"));
        i18n::set(Choice::German);
        let more = Change::new(3.0, 2.0, before(Period::Week).unwrap()).unwrap();
        assert_eq!(more.line(), "50% mehr als in den 7 Tagen davor.");
        i18n::set(Choice::English);
    }

    #[test]
    fn says_what_a_session_loads() {
        i18n::set(Choice::English);
        let mut setup = Setup::default();
        (setup.known, setup.skills, setup.mcp_servers, setup.mcp_tools) = (true, 12, 2, 15);
        let value = |s: &Setup, name| setup_rows(s).into_iter().find(|(n, _)| *n == name).map(|(_, v)| v);
        assert_eq!(value(&setup, "Skills").as_deref(), Some("12"));
        assert_eq!(value(&setup, "MCP servers").as_deref(), Some("2 · 15 tools"));
        assert_eq!(value(&setup, "Memory index").as_deref(), Some("not loaded"));
        (setup.mcp_tools, setup.memory) = (0, true);
        assert_eq!(value(&setup, "MCP servers").as_deref(), Some("2"));
        assert_eq!(value(&setup, "Memory index").as_deref(), Some("loaded"));
    }

    #[test]
    fn splits_a_starting_context() {
        i18n::set(Choice::English);
        let chars = Chars { system: 4_000, skills: 8_000, ..Chars::default() };
        let mut setup = Setup::default();
        (setup.known, setup.chars) = (true, chars);
        let parts = start_parts(&setup, Some(10_000));
        let skills = parts.iter().find(|p| p.part == Part::Skills).unwrap();
        assert_eq!((skills.name, skills.percent().as_str()), ("Skills", "20%"));
        assert!(skills.size.starts_with("~2"), "{}", skills.size);
        assert_eq!(parts.last().map(|p| (p.part, p.percent())), Some((Part::Rest, "70%".to_string())));
        assert!((parts.iter().map(|p| p.share).sum::<f64>() - 1.0).abs() < 1e-9);
        // Nothing known, or no reply yet.
        assert!(start_parts(&Setup::default(), Some(10_000)).is_empty());
        assert!(start_parts(&setup, None).is_empty());
        assert!(start_note(51_000).ends_with(" before the first reply"));
    }

    #[test]
    fn filters_and_counts_tool_calls() {
        i18n::set(Choice::English);
        let call = |tool: &str, error: Option<&str>| Call {
            tool: tool.into(),
            error: error.map(str::to_string),
            ..Call::default()
        };
        let calls = [
            call("Read", None),
            call("Bash", Some("Exit code 1")),
            call("Bash", None),
            call("Bash", Some("The user doesn't want to proceed with this tool use.")),
            call("Edit", None),
        ];
        let taken = |filter: &CallFilter| calls.iter().filter(|c| filter.takes(c)).count();
        assert_eq!(taken(&CallFilter::All), 5);
        // One the user declined didn't fail.
        assert_eq!(taken(&CallFilter::Failed), 1);
        let bash = CallFilter::Tool("Bash".into());
        assert_eq!((taken(&bash), bash.title().as_str()), (3, "Bash calls"));
        let alike = CallFilter::Error(calls[1].signature().unwrap());
        assert_eq!(taken(&alike), 1);
        let counts = tool_counts(calls.iter());
        assert_eq!(counts, [("Bash".to_string(), 3), ("Edit".to_string(), 1), ("Read".to_string(), 1)]);
    }

    #[test]
    fn offers_filters_with_their_counts() {
        i18n::set(Choice::English);
        let row = |tool: &str, error: Option<&str>| CallRow {
            call: Call { tool: tool.into(), error: error.map(str::to_string), ..Call::default() },
            session: None,
        };
        let declined = "The user doesn't want to proceed with this tool use.";
        let calls = [row("Bash", Some("Exit code 1")), row("Bash", None), row("Edit", Some(declined))];
        let filters = call_filters(&calls);
        let names: Vec<&str> = filters.iter().map(|(_, name)| name.as_str()).collect();
        assert_eq!(names, ["All  3", "Failed  1", "Bash  2", "Edit  1"]);
        assert_eq!(filters.last().map(|(f, _)| f), Some(&CallFilter::Tool("Edit".into())));
        // Of many tools, only those called most.
        let many: Vec<CallRow> = (0..30).map(|i| row(&format!("tool-{i}"), None)).collect();
        assert_eq!(call_filters(&many).len(), 2 + FILTER_TOOLS);
        let errors: Vec<Option<String>> = calls.iter().map(|r| call_error(&r.call)).collect();
        assert_eq!(errors, [Some("Error: Exit code 1".into()), None, Some(format!("Declined or blocked: {declined}"))]);
    }

    #[test]
    fn sums_up_a_periods_starts() {
        i18n::set(Choice::English);
        let mut o = Overview { memory_files: Some(6), ..Overview::default() };
        assert_eq!(median_start(&o), None);
        // No session said what it loaded: the memory files are known all the same.
        assert_eq!(overview_setup_rows(&o), [("Memory files", "6 in all projects".to_string())]);
        assert!(overview_setup_rows(&Overview::default()).is_empty(), "none while Claude Code is off");
        o.starts = vec![(1, 90_000), (2, 10_000), (3, 50_000)];
        o.setup = Some((Setup::default(), 50_000));
        assert_eq!(median_start(&o), Some(50_000));
        assert_eq!(overview_setup_rows(&o).len(), 6);
    }

    #[test]
    fn counts_compactly() {
        assert_eq!(num(9999), "9999");
        assert_eq!(num(12_345), "12k");
    }

    #[test]
    fn says_what_subagents_did() {
        i18n::set(Choice::English);
        let agent = |description: &str, running| AgentRun {
            description: description.into(),
            kind: "Explore".into(),
            running,
            first_at: Some(1000),
            last_at: Some(1000 + 12 * 60),
            model: Some("Opus 5.5".into()),
            output: 94_000,
            context: 80_000,
            tool_calls: 31,
            errors: 2,
            cost: 1.5,
        };
        let agents = [agent("Find the parser", false), agent("Read the docs", true)];
        assert_eq!(agents_note(&agents), "2 agents · 1 running");
        assert_eq!(agents_note(&agents[..1]), "1 agent");
        assert_eq!(agent_line(&agents[0]), "12m · 94k written · 31 calls");
        let lines = agent_lines(&agents[1], &|at| format!("at {at}"));
        assert_eq!(lines.first().map(String::as_str), Some("Type: Explore"));
        assert!(lines.contains(&"Started at 1000, ran 12m".to_string()), "{lines:?}");
        assert_eq!(lines.last().map(String::as_str), Some("Still running"));
        let unknown = AgentRun { kind: String::new(), model: None, first_at: None, ..agent("?", false) };
        assert_eq!(agent_lines(&unknown, &|_| String::new()).len(), 4);
    }

    #[test]
    fn splits_a_sessions_tokens() {
        i18n::set(Choice::English);
        let mut s = Summary { agent_output: 100, ..Summary::default() };
        (s.tokens.cache_read, s.tokens.output, s.tokens.thinking) = (700, 200, 50);
        let parts = token_parts(&s);
        let shown: Vec<_> = parts.iter().map(|p| (p.part, p.size.as_str(), p.percent())).collect();
        assert_eq!(shown[0], (TokenKind::CacheRead, "700", "70%".to_string()));
        assert_eq!(shown[4], (TokenKind::Agents, "100", "10%".to_string()));
        assert_eq!(thinking_note(&s), "50 thinking");
        assert_eq!(written_tip(&s), "200 by the session itself, 100 by subagents. 50 of it was thinking.");
        assert!(cache_tip(&s).starts_with("700 of 700 input tokens"));
        // Nothing read or written: no share of it, not a division by nothing.
        assert!(token_parts(&Summary::default()).iter().all(|p| p.share == 0.0));
    }

    #[test]
    fn says_how_long_a_turn_took() {
        i18n::set(Choice::English);
        assert_eq!([45, 190, 3900].map(turn_time), ["45s", "3m 10s", "1h 05m"]);
    }

    #[test]
    fn picks_failures_that_look_alike() {
        let failed = |error: &str| CallRow {
            call: Call { tool: "Bash".into(), error: Some(error.into()), ..Call::default() },
            session: None,
        };
        let calls: Vec<CallRow> = ["a", "b", "b", "c", "d", "e", "f", "g"].map(failed).into();
        let groups = failure_groups(&calls);
        assert_eq!((groups.len(), groups[0].count), (FAILURE_GROUPS, 2));
        let these = CallFilter::Failed.picked(&groups[0].signature);
        assert_eq!(calls.iter().filter(|r| these.takes(&r.call)).count(), 2);
        // A second click lists all that failed again.
        assert_eq!(these.picked(&groups[0].signature), CallFilter::Failed);
        assert!(these.groups_failures() && !CallFilter::All.groups_failures());
    }
}
