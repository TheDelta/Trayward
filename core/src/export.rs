//! The statistics' lists as CSV, as both apps save them: a file name, then one builder per list
//! (its rows in the order the list shows them, as the app found and sorted them). Text that a
//! spreadsheet would run as a formula is written so it stays text.

use crate::alerts::Week;
use crate::forecast::{self, LimitWeek};
use crate::provider::Provider;
use crate::stats::{CallRow, FileRow, Overview, ProjectInfo, SessionInfo, Storage};
use crate::timefmt::rfc3339;

/// A CSV field, quoted when needed. Text that a spreadsheet would run as a formula (it starts
/// with `=`, `+`, `-` or `@`; titles and tool details come from transcripts) gets a leading
/// apostrophe; numbers stay numbers.
pub fn field(s: &str) -> String {
    let formula = s.starts_with(['=', '+', '-', '@', '\t', '\r']) && s.parse::<f64>().is_err();
    let s = if formula { format!("'{s}") } else { s.to_string() };
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
}

/// CSV text (UTF-8 with a byte order mark, so Excel reads it right).
pub fn csv(header: &[&str], rows: impl Iterator<Item = Vec<String>>) -> String {
    let mut out = String::from("\u{FEFF}");
    out += &header.join(",");
    out += "\r\n";
    for row in rows {
        out += &row.iter().map(|f| field(f)).collect::<Vec<_>>().join(",");
        out += "\r\n";
    }
    out
}

/// The file's name for a list of `kind` saved at `now`: `trayward-files-202611301415.csv`. A
/// project's name can be part of `kind`: only what a file's name can have stays (a `:` would
/// write into a stream of another file on Windows, a `/` into another folder).
pub fn file_name(kind: &str, now: i64) -> String {
    let stamp: String = rfc3339(now).chars().filter(char::is_ascii_digit).take(12).collect();
    let kind: String = kind.chars().map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '-' }).collect();
    format!("trayward-{kind}-{stamp}.csv")
}

/// A period's or project's name as part of a file's name: `Last 7 days` → `last-7-days`.
pub fn kind_of(name: &str) -> String {
    name.replace(' ', "-").to_lowercase()
}

fn opt(at: Option<i64>) -> String {
    at.map(rfc3339).unwrap_or_default()
}

fn dollars(v: f64) -> String {
    format!("{v:.4}")
}

/// A period's overview: what each of its chart's buckets counted.
pub fn overview(o: &Overview) -> String {
    let header = [
        "start",
        "prompts",
        "replies",
        "tokens_written",
        "tokens_by_agents",
        "tool_calls",
        "failed_calls",
        "api_value_usd",
    ];
    csv(
        &header,
        o.buckets.iter().map(|(at, a)| {
            vec![
                rfc3339(*at),
                a.prompts.to_string(),
                a.replies.to_string(),
                a.output.to_string(),
                a.agent_output.to_string(),
                a.tool_calls.to_string(),
                a.errors.to_string(),
                dollars(a.cost),
            ]
        }),
    )
}

/// A project's page: its models.
pub fn models(o: &Overview) -> String {
    csv(
        &["model", "tokens_written", "tokens_read", "replies", "api_value_usd"],
        o.models.iter().map(|m| {
            vec![m.name.clone(), m.output.to_string(), m.input.to_string(), m.replies.to_string(), dollars(m.cost)]
        }),
    )
}

/// Tool calls; a call without a session is one of `title`'s (a session's own list).
pub fn calls(rows: &[&CallRow], title: &str) -> String {
    csv(
        &["time", "session", "tool", "detail", "error", "declined"],
        rows.iter().map(|r| {
            vec![
                rfc3339(r.call.at),
                r.session.as_ref().map_or_else(|| title.to_string(), |(_, s)| s.clone()),
                r.call.tool.clone(),
                r.call.detail.clone(),
                r.call.error.clone().unwrap_or_default(),
                r.call.declined().to_string(),
            ]
        }),
    )
}

pub fn files(rows: &[&FileRow]) -> String {
    csv(
        &["path", "edits", "lines_written", "lines_replaced", "reads", "last_used"],
        rows.iter().map(|f| {
            vec![
                f.path.clone(),
                f.edits.to_string(),
                f.added.to_string(),
                f.removed.to_string(),
                f.reads.to_string(),
                rfc3339(f.last_at),
            ]
        }),
    )
}

pub fn sessions(rows: &[&SessionInfo]) -> String {
    let header = [
        "id",
        "title",
        "project",
        "wsl",
        "first",
        "last",
        "prompts",
        "tokens_written",
        "api_value_usd",
        "failed_calls",
        "bytes",
        "archived",
    ];
    csv(
        &header,
        rows.iter().map(|s| {
            vec![
                s.id.clone(),
                s.title.clone(),
                s.project.clone(),
                s.distro.clone().unwrap_or_default(),
                opt(s.first_at),
                opt(s.last_at),
                s.prompts.to_string(),
                s.output.to_string(),
                dollars(s.cost),
                s.errors.to_string(),
                s.size.bytes.to_string(),
                s.archived.to_string(),
            ]
        }),
    )
}

pub fn projects(rows: &[&ProjectInfo]) -> String {
    csv(
        &["project", "sessions", "prompts", "tokens_written", "api_value_usd", "failed_calls", "first", "last", "path"],
        rows.iter().map(|p| {
            vec![
                p.name.clone(),
                p.sessions.to_string(),
                p.prompts.to_string(),
                p.output.to_string(),
                dollars(p.cost),
                p.errors.to_string(),
                opt(p.first_at),
                opt(p.last_at),
                p.path.clone(),
            ]
        }),
    )
}

/// The weeks, Monday to Sunday.
pub fn weeks(rows: &[&Week]) -> String {
    csv(
        &["week_start", "sessions", "prompts", "tokens_written", "api_value_usd", "claude_worked_seconds"],
        rows.iter().map(|w| {
            vec![
                rfc3339(w.start),
                w.sessions.to_string(),
                w.prompts.to_string(),
                w.tokens.to_string(),
                dollars(w.cost),
                w.working.to_string(),
            ]
        }),
    )
}

/// The weekly limit's weeks, from reset to reset: each week's start, reset, what it used and how
/// many days went over, then each day's start, budget and use.
pub fn limit_weeks(rows: &[&LimitWeek]) -> String {
    limit_weeks_csv(&rows.iter().map(|w| (None, *w)).collect::<Vec<_>>())
}

/// Several agents' in one list: the same, with whose each is in a last column.
pub fn agents_limit_weeks(rows: &[(Provider, &LimitWeek)]) -> String {
    limit_weeks_csv(&rows.iter().map(|(who, w)| (Some(*who), *w)).collect::<Vec<_>>())
}

fn limit_weeks_csv(rows: &[(Option<Provider>, &LimitWeek)]) -> String {
    let mut head: Vec<String> = ["week_start", "resets_at", "used_percent", "days_over"].map(String::from).to_vec();
    for d in 1..=7 {
        head.extend([format!("day{d}_start"), format!("day{d}_budget_percent"), format!("day{d}_used_percent")]);
    }
    if rows.iter().any(|(who, _)| who.is_some()) {
        head.push("agent".to_string());
    }
    let head: Vec<&str> = head.iter().map(String::as_str).collect();
    csv(
        &head,
        rows.iter().map(|(who, w)| {
            let mut row = vec![
                rfc3339(w.resets_at - forecast::WEEK),
                rfc3339(w.resets_at),
                format!("{:.1}", w.used),
                w.days_over().to_string(),
            ];
            for d in &w.days {
                row.extend([
                    rfc3339(d.begin),
                    format!("{:.2}", d.budget),
                    d.used.map(|u| format!("{u:.2}")).unwrap_or_default(),
                ]);
            }
            row.extend(who.map(|who| who.key().to_string()));
            row
        }),
    )
}

/// The space Claude Code's folders take: each folder, then each project's transcripts.
pub fn storage(roots: &[Storage]) -> String {
    csv(
        &["where", "folder", "path", "bytes", "files"],
        roots.iter().flat_map(|r| {
            r.entries.iter().chain(&r.projects).map(|u| {
                vec![
                    r.label.clone(),
                    u.label.clone(),
                    crate::demo::shown_path(&u.path),
                    u.size.bytes.to_string(),
                    u.size.files.to_string(),
                ]
            })
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::Call;

    #[test]
    fn writes_csv() {
        assert_eq!(field("plain"), "plain");
        // A formula stays text; a negative number stays a number.
        assert_eq!(field("=cmd|' /C calc'!A0"), "'=cmd|' /C calc'!A0");
        assert_eq!(field("@file, please"), "\"'@file, please\"");
        assert_eq!(field("+1+1"), "'+1+1");
        assert_eq!(field("-12.5"), "-12.5");
        assert_eq!(field("a,b"), "\"a,b\"");
        assert_eq!(field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(field("two\nlines"), "\"two\nlines\"");
        let text = csv(&["a", "b"], [vec!["1".to_string(), "x,y".to_string()]].into_iter());
        assert_eq!(text, "\u{FEFF}a,b\r\n1,\"x,y\"\r\n");
    }

    #[test]
    fn names_a_file_by_what_and_when() {
        // 2026-11-30 14:15:30 UTC
        let now = 1_796_048_130;
        assert_eq!(file_name("files", now), "trayward-files-202611301415.csv");
        assert_eq!(file_name("project-a:b/c", now), "trayward-project-a-b-c-202611301415.csv");
        assert_eq!(kind_of("Last 7 days"), "last-7-days");
    }

    #[test]
    fn writes_each_list() {
        let call = |at, session: Option<&str>| CallRow {
            call: Call { at, tool: "Bash".into(), detail: "=rm".into(), ..Call::default() },
            session: session.map(|s| ("id".to_string(), s.to_string())),
        };
        let (a, b) = (call(0, Some("Shop")), call(60, None));
        let text = calls(&[&a, &b], "Mine");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "\u{FEFF}time,session,tool,detail,error,declined");
        assert_eq!(lines[1], "1970-01-01T00:00:00Z,Shop,Bash,'=rm,,false");
        assert!(lines[2].contains(",Mine,"), "{}", lines[2]);

        let f = FileRow { path: "/a/b.rs".into(), edits: 2, ..FileRow::default() };
        assert!(files(&[&f]).contains("\r\n/a/b.rs,2,0,0,0,1970-01-01T00:00:00Z\r\n"));

        let s = SessionInfo {
            id: "s1".into(),
            title: "T".into(),
            project: String::new(),
            path: String::new(),
            distro: None,
            first_at: None,
            last_at: None,
            prompts: 0,
            output: 0,
            errors: 0,
            cost: 1.5,
            size: crate::stats::Size::default(),
            archived: false,
            kept: false,
        };
        assert!(sessions(&[&s]).contains("\r\ns1,T,,,,,0,0,1.5000,0,0,false\r\n"));

        let p = ProjectInfo { name: "p".into(), sessions: 3, ..ProjectInfo::default() };
        assert!(projects(&[&p]).contains("\r\np,3,0,0,0.0000,0,,,\r\n"));

        let w = Week { start: 0, prompts: 4, cost: 3.0, ..Week::default() };
        assert!(weeks(&[&w]).contains("\r\n1970-01-01T00:00:00Z,0,4,0,3.0000,0\r\n"));

        let o = Overview::default();
        assert_eq!(overview(&o).lines().count(), 1);
        assert_eq!(models(&o).lines().count(), 1);
        assert_eq!(storage(&[]).lines().count(), 1);
    }

    #[test]
    fn writes_the_limit_weeks_day_by_day() {
        let history =
            [crate::forecast::Sample { at: 1_000, used: 5.0, resets_at: Some(1_000 + forecast::WEEK), plan: None }];
        let weeks = forecast::all_limit_weeks(
            &[],
            None,
            &history,
            1_000 + 2 * forecast::WEEK,
            (forecast::Budget::Adaptive, None),
            &|_| 0,
        );
        let rows: Vec<&LimitWeek> = weeks.iter().collect();
        // Several agents': whose each is, at the end of its line.
        let both: Vec<_> = rows.iter().map(|w| (Provider::Codex, *w)).collect();
        let text = agents_limit_weeks(&both);
        assert!(text.lines().next().is_some_and(|l| l.ends_with(",agent")));
        assert!(text.lines().skip(1).all(|l| l.ends_with(",codex")));
        let text = limit_weeks(&rows);
        let mut lines = text.lines();
        let head = lines.next().unwrap_or_default();
        assert!(head.starts_with("\u{FEFF}week_start,resets_at,used_percent,days_over,day1_start,"), "{head}");
        assert!(head.ends_with(",day7_used_percent"), "{head}");
        // Four columns, then three for each day.
        for line in lines {
            assert_eq!(line.split(',').count(), 4 + 7 * 3, "{line}");
        }
    }
}
