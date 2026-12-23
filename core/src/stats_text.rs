//! What the statistics say beyond their numbers, the same in both apps' windows: how a period
//! compares with the one before, what a session loads and what its starting context is made of,
//! and which tool calls a list shows.

use crate::i18n::{f, t};
use crate::setup::{Part, Setup};
use crate::stats::{Call, CallRow, Overview, Period, SessionData};
use crate::transcripts::tokens;

/// A count in at most five characters.
pub fn num(n: u64) -> String {
    if n < 10_000 { n.to_string() } else { tokens(n) }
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

/// A part of a starting context, as it's shown.
#[derive(Clone, Debug, PartialEq)]
pub struct StartPart {
    pub part: Part,
    pub name: &'static str,
    /// Its tokens, an estimate: `~3.5k`.
    pub size: String,
    /// Its share of the whole, from 0 to 1.
    pub share: f64,
}

impl StartPart {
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
        .map(|(part, n)| StartPart {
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
    rows.push((t("Memory files"), f("{0} in all projects", &[&o.memory_files])));
    rows
}

/// How big a starting context is: `51k before the first reply`.
pub fn start_note(context: u64) -> String {
    f("{0} before the first reply", &[&tokens(context)])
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
        let mut o = Overview { memory_files: 6, ..Overview::default() };
        assert_eq!(median_start(&o), None);
        // No session said what it loaded: the memory files are known all the same.
        assert_eq!(overview_setup_rows(&o), [("Memory files", "6 in all projects".to_string())]);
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
}
