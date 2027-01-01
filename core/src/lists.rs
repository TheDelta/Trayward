//! How the statistics' lists are searched and sorted, the same in both apps: the sessions, the
//! files, the projects and the weeks (Monday to Sunday, or the weekly limit's from reset to
//! reset), each by what its list offers, either way. Equal ones keep an order
//! that doesn't change from one sort to the next.

use crate::alerts::Week;
use crate::forecast::LimitWeek;
use crate::i18n::{self, f, t};
use crate::provider::Provider;
use crate::stats::{CallRow, Failure, FileRow, ProjectInfo, SessionInfo, TurnRow};
use std::cmp::Ordering;
use std::path::Path;

/// Whether `search` (empty: everything) is in one of `fields`, ignoring case.
pub fn matches(search: &str, fields: &[&str]) -> bool {
    search.is_empty() || {
        let s = search.to_lowercase();
        fields.iter().any(|f| f.to_lowercase().contains(&s))
    }
}

/// Whether a tool call has `search` in its tool, what it did, its error or its session's title.
pub fn call_matches(r: &CallRow, search: &str) -> bool {
    let session = r.session.as_ref().map_or("", |(_, title)| title.as_str());
    matches(search, &[&r.call.tool, &r.call.detail, r.call.error.as_deref().unwrap_or(""), session])
}

/// Whether a file's path has `search`.
pub fn file_matches(f: &FileRow, search: &str) -> bool {
    matches(search, &[&f.path])
}

/// Whether a session has `search` in its title, project, id or WSL distribution.
pub fn session_matches(s: &SessionInfo, search: &str) -> bool {
    matches(search, &[&s.title, &s.project, &s.id, s.distro.as_deref().unwrap_or("")])
}

/// Whether a project has `search` in its name or one of its folders.
pub fn project_matches(p: &ProjectInfo, search: &str) -> bool {
    matches(search, &[&p.name, &p.path]) || p.parts.iter().any(|part| matches(search, &[&part.path]))
}

/// Whether a turn has `search` in its prompt or its session's title.
pub fn turn_matches(r: &TurnRow, search: &str) -> bool {
    matches(search, &[&r.turn.prompt, &r.title])
}

/// Whether failures alike have `search` in what they share or the latest one's error.
pub fn failure_matches(f: &Failure, search: &str) -> bool {
    matches(search, &[&f.signature, f.example.error.as_deref().unwrap_or("")])
}

/// A path's last part: a file's name (a Windows or a Linux path).
pub fn file_name(path: &str) -> &str {
    path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(path)
}

/// `path` itself if it's a folder that's there, or else the nearest one above it that is: what a
/// file manager shows for a file that's gone. Looks at the disk.
pub fn nearest_folder(path: &Path) -> Option<&Path> {
    path.ancestors().find(|p| p.is_dir())
}

/// Claude Code's own folders and files, and what each is for (in English).
const STORAGE: [(&str, &str); 16] = [
    ("projects", "Transcripts"),
    ("file-history", "File history (undo)"),
    ("shell-snapshots", "Shell snapshots"),
    ("session-env", "Session environments"),
    ("plugins", "Plugins"),
    ("skills", "Skills"),
    ("todos", "To-do lists"),
    ("plans", "Plans"),
    ("cache", "Cache"),
    ("backups", "Backups"),
    ("debug", "Debug logs"),
    ("statsig", "Feature flags"),
    ("ide", "IDE connections"),
    ("sessions", "Running sessions"),
    ("history.jsonl", "Prompt history"),
    ("settings.json", "Settings"),
];

/// What a folder or file of Claude Code's own is for, if it's a known one.
pub fn storage_label(name: &str) -> Option<&'static str> {
    STORAGE.iter().find(|(known, _)| *known == name).map(|(_, label)| t(label))
}

/// What a session's own files are (`stats::SessionData::storage`), in the app's language; a
/// folder of its own that isn't known by its name.
pub fn session_file_label(u: &crate::stats::Usage) -> String {
    u.part.map_or_else(|| u.label.clone(), |part| i18n::tr(part.english()))
}

/// A list's orders: all of them, each one's name, and whether it starts with the most first
/// (picked again, it turns): names and titles start A to Z, numbers and times the most first.
pub trait Order: Copy + PartialEq + 'static {
    /// Every order, as a list offers them.
    const ORDERS: &[Self];
    /// Whether each can be turned around (the orders of [`CallSort`] are each other's).
    const TURNS: bool = true;
    /// Its name, in the app's language.
    fn label(self) -> &'static str;
    /// Whether a list sorted by it starts with the most first.
    fn most_first(self) -> bool;
}

impl Order for SessionSort {
    const ORDERS: &[SessionSort] = &[
        SessionSort::Recent,
        SessionSort::Prompts,
        SessionSort::Tokens,
        SessionSort::Cost,
        SessionSort::Size,
        SessionSort::Length,
        SessionSort::Failures,
        SessionSort::Title,
    ];
    fn label(self) -> &'static str {
        t(match self {
            SessionSort::Recent => "Recent",
            SessionSort::Prompts => "Prompts",
            SessionSort::Tokens => "Tokens",
            SessionSort::Cost => "API value",
            SessionSort::Size => "Size",
            SessionSort::Length => "Duration",
            SessionSort::Failures => "Failures",
            SessionSort::Title => "Title",
        })
    }
    fn most_first(self) -> bool {
        self != SessionSort::Title
    }
}

impl Order for FileSort {
    const ORDERS: &[FileSort] = &[FileSort::Edits, FileSort::Lines, FileSort::Reads, FileSort::Recent, FileSort::Name];
    fn label(self) -> &'static str {
        t(match self {
            FileSort::Edits => "Edits",
            FileSort::Lines => "Lines",
            FileSort::Reads => "Reads",
            FileSort::Recent => "Recent",
            FileSort::Name => "Name",
        })
    }
    fn most_first(self) -> bool {
        self != FileSort::Name
    }
}

impl Order for ProjectSort {
    const ORDERS: &[ProjectSort] = &[
        ProjectSort::Recent,
        ProjectSort::Sessions,
        ProjectSort::Prompts,
        ProjectSort::Tokens,
        ProjectSort::Cost,
        ProjectSort::Failures,
        ProjectSort::Name,
    ];
    fn label(self) -> &'static str {
        t(match self {
            ProjectSort::Recent => "Recent",
            ProjectSort::Sessions => "Sessions",
            ProjectSort::Prompts => "Prompts",
            ProjectSort::Tokens => "Tokens",
            ProjectSort::Cost => "API value",
            ProjectSort::Failures => "Failures",
            ProjectSort::Name => "Name",
        })
    }
    fn most_first(self) -> bool {
        self != ProjectSort::Name
    }
}

impl Order for CallSort {
    const ORDERS: &[CallSort] = &[CallSort::Newest, CallSort::Oldest];
    const TURNS: bool = false;
    fn label(self) -> &'static str {
        t(match self {
            CallSort::Newest => "Newest first",
            CallSort::Oldest => "Oldest first",
        })
    }
    fn most_first(self) -> bool {
        true
    }
}

/// Which way the list of tool calls goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallSort {
    Newest,
    Oldest,
}

/// Puts tool calls, which come newest first, in the order `by`.
pub fn sort_calls(rows: &mut [&CallRow], by: CallSort, _: bool) {
    if by == CallSort::Oldest {
        rows.reverse();
    }
}

/// What the list of sessions is sorted by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionSort {
    Recent,
    Prompts,
    Tokens,
    Cost,
    Size,
    Length,
    Failures,
    Title,
}

/// What the list of files is sorted by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileSort {
    Edits,
    Lines,
    Reads,
    Recent,
    Name,
}

/// What the list of projects is sorted by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectSort {
    Recent,
    Sessions,
    Prompts,
    Tokens,
    Cost,
    Failures,
    Name,
}

impl Order for WeekSort {
    const ORDERS: &[WeekSort] =
        &[WeekSort::Recent, WeekSort::Sessions, WeekSort::Prompts, WeekSort::Tokens, WeekSort::Cost, WeekSort::Working];
    fn label(self) -> &'static str {
        t(match self {
            WeekSort::Recent => "Recent",
            WeekSort::Sessions => "Sessions",
            WeekSort::Prompts => "Prompts",
            WeekSort::Tokens => "Tokens",
            WeekSort::Cost => "API value",
            WeekSort::Working => "Time working",
        })
    }
    // Every order of the weeks starts with the most (the latest) first.
    fn most_first(self) -> bool {
        true
    }
}

impl Order for LimitSort {
    const ORDERS: &[LimitSort] = &[LimitSort::Recent, LimitSort::Used, LimitSort::Busiest, LimitSort::DaysOver];
    fn label(self) -> &'static str {
        t(match self {
            LimitSort::Recent => "Recent",
            LimitSort::Used => "Used",
            LimitSort::Busiest => "Busiest day",
            LimitSort::DaysOver => "Days over",
        })
    }
    fn most_first(self) -> bool {
        true
    }
}

/// What the list of weeks, Monday to Sunday, is sorted by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeekSort {
    Recent,
    Sessions,
    Prompts,
    Tokens,
    Cost,
    Working,
}

/// What the list of the weekly limit's reset periods is sorted by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitSort {
    Recent,
    Used,
    Busiest,
    DaysOver,
}

/// Sorts the weeks by `by`, the most first when `desc`; equal ones the latest first, whichever
/// way the sort goes.
pub fn sort_weeks(rows: &mut [&Week], by: WeekSort, desc: bool) {
    rows.sort_by(|a, b| {
        let o = match by {
            WeekSort::Recent => a.start.cmp(&b.start),
            WeekSort::Sessions => a.sessions.cmp(&b.sessions),
            WeekSort::Prompts => a.prompts.cmp(&b.prompts),
            WeekSort::Tokens => a.tokens.cmp(&b.tokens),
            WeekSort::Cost => a.cost.total_cmp(&b.cost),
            WeekSort::Working => a.working.cmp(&b.working),
        };
        way(o, desc).then(b.start.cmp(&a.start))
    });
}

/// Sorts the limit's weeks by `by`, the most first when `desc`; equal ones the latest first,
/// whichever way the sort goes.
pub fn sort_limit_weeks(rows: &mut [&LimitWeek], by: LimitSort, desc: bool) {
    sort_weeks_of(rows, |w| w, by, desc);
}

/// The same for several agents' weeks in one list.
pub fn sort_agents_limit_weeks(rows: &mut [(Provider, &LimitWeek)], by: LimitSort, desc: bool) {
    sort_weeks_of(rows, |(_, w)| w, by, desc);
}

fn sort_weeks_of<T>(rows: &mut [T], week: impl Fn(&T) -> &LimitWeek, by: LimitSort, desc: bool) {
    let busiest = |w: &LimitWeek| w.busiest().and_then(|d| d.used).unwrap_or(0.0);
    rows.sort_by(|a, b| {
        let (a, b) = (week(a), week(b));
        let o = match by {
            LimitSort::Recent => a.resets_at.cmp(&b.resets_at),
            LimitSort::Used => a.used.total_cmp(&b.used),
            LimitSort::Busiest => busiest(a).total_cmp(&busiest(b)),
            LimitSort::DaysOver => a.days_over().cmp(&b.days_over()),
        };
        way(o, desc).then(b.resets_at.cmp(&a.resets_at))
    });
}

/// A percentage of the week with one decimal: `12.5%`.
pub fn week_percent(v: f64) -> String {
    format!("{v:.1}%")
}

/// What's said under a limit's week's dates: this week or last week, and when it resets.
pub fn limit_week_note(w: &LimitWeek, now: i64) -> String {
    let mut note = Vec::new();
    if w.resets_at > now {
        note.push(t("This week").to_string());
    } else if w.resets_at > now - crate::forecast::WEEK {
        note.push(t("Last week").to_string());
    }
    note.push(f("resets {0}", &[&crate::timefmt::local_time(w.resets_at, true)]));
    note.join(" · ")
}

/// A limit's week's dates: `9 Nov – 16 Nov`, from its start to its reset.
pub fn limit_week_dates(w: &LimitWeek) -> String {
    use crate::timefmt::local_date;
    format!("{} – {}", local_date(w.resets_at - crate::forecast::WEEK), local_date(w.resets_at))
}

/// A limit's week's busiest day and what it used: `Tue 18.2%`; `–` when no day used any.
pub fn busiest_day(w: &LimitWeek) -> String {
    match w.busiest().filter(|d| d.used.is_some_and(|u| u > 0.0)) {
        Some(d) => format!("{} {}", crate::timefmt::weekday(d.middle()), week_percent(d.used.unwrap_or(0.0))),
        None => "–".to_string(),
    }
}

/// A day of a limit's week when pointed at: its weekday and date, and what it used of its budget,
/// the budget of one still to come, or that there were no readings.
pub fn limit_day_tip(d: &crate::forecast::Day, now: i64) -> (String, String) {
    let middle = d.middle();
    let title = format!("{} {}", crate::timefmt::weekday(middle), crate::timefmt::local_date(middle));
    let line = match d.used {
        Some(u) => f("Used {0} of its {1}", &[&week_percent(u), &week_percent(d.budget)]),
        None if d.begin > now => f("Budget {0}", &[&week_percent(d.budget)]),
        None => t("No readings").to_string(),
    };
    (title, line)
}

/// `o` the way the list goes: the most (or the latest, the last name) first when `desc`.
fn way(o: Ordering, desc: bool) -> Ordering {
    if desc { o.reverse() } else { o }
}

/// Sorts sessions by `by`, the most first when `desc`; equal ones by when they last ran.
pub fn sort_sessions(rows: &mut [&SessionInfo], by: SessionSort, desc: bool) {
    let length = |s: &SessionInfo| s.last_at.zip(s.first_at).map_or(0, |(l, f)| l - f);
    rows.sort_by(|a, b| {
        let o = match by {
            SessionSort::Recent => a.last_at.cmp(&b.last_at),
            SessionSort::Prompts => a.prompts.cmp(&b.prompts),
            SessionSort::Tokens => a.output.cmp(&b.output),
            SessionSort::Cost => a.cost.total_cmp(&b.cost),
            SessionSort::Size => a.size.bytes.cmp(&b.size.bytes),
            SessionSort::Length => length(a).cmp(&length(b)),
            SessionSort::Failures => a.errors.cmp(&b.errors),
            SessionSort::Title => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
        };
        way(o.then(a.last_at.cmp(&b.last_at)), desc)
    });
}

/// Sorts files by `by`, the most first when `desc`.
pub fn sort_files(rows: &mut [&FileRow], by: FileSort, desc: bool) {
    rows.sort_by(|a, b| {
        let o = match by {
            FileSort::Edits => a.edits.cmp(&b.edits).then(a.reads.cmp(&b.reads)),
            FileSort::Lines => (a.added + a.removed).cmp(&(b.added + b.removed)),
            FileSort::Reads => a.reads.cmp(&b.reads),
            FileSort::Recent => a.last_at.cmp(&b.last_at),
            FileSort::Name => file_name(&a.path).to_lowercase().cmp(&file_name(&b.path).to_lowercase()),
        };
        way(o, desc)
    });
}

/// Sorts projects by `by`, the most first when `desc`; equal ones the one used last first, then
/// by name, whichever way the sort goes.
pub fn sort_projects(rows: &mut [&ProjectInfo], by: ProjectSort, desc: bool) {
    rows.sort_by(|a, b| {
        let o = match by {
            ProjectSort::Recent => a.last_at.cmp(&b.last_at),
            ProjectSort::Sessions => a.sessions.cmp(&b.sessions),
            ProjectSort::Prompts => a.prompts.cmp(&b.prompts),
            ProjectSort::Tokens => a.output.cmp(&b.output),
            ProjectSort::Cost => a.cost.total_cmp(&b.cost),
            ProjectSort::Failures => a.errors.cmp(&b.errors),
            ProjectSort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        };
        way(o, desc).then(b.last_at.cmp(&a.last_at)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_start_a_to_z_and_numbers_the_most_first() {
        assert!(SessionSort::ORDERS.iter().all(|o| o.most_first() == (*o != SessionSort::Title)));
        assert!(FileSort::ORDERS.iter().all(|o| o.most_first() == (*o != FileSort::Name)));
        assert!(ProjectSort::ORDERS.iter().all(|o| o.most_first() == (*o != ProjectSort::Name)));
        assert_eq!(Order::label(FileSort::Name), FileSort::Name.label());
        assert_eq!(Order::label(SessionSort::Title), SessionSort::Title.label());
        assert_eq!(Order::label(ProjectSort::Name), ProjectSort::Name.label());
    }
    use crate::i18n::{self, Choice};

    fn session(title: &str, last: i64, prompts: u32, errors: u32) -> SessionInfo {
        SessionInfo {
            id: title.into(),
            title: title.into(),
            project: "shop".into(),
            path: String::new(),
            distro: None,
            first_at: Some(last - i64::from(prompts) * 60),
            last_at: Some(last),
            prompts,
            output: u64::from(prompts) * 100,
            errors,
            cost: f64::from(prompts),
            size: crate::stats::Size::default(),
            archived: false,
            kept: false,
        }
    }

    #[test]
    fn sorts_sessions_either_way() {
        let list = [session("b", 300, 5, 0), session("a", 100, 9, 2), session("c", 200, 1, 2)];
        let titles = |by, desc| {
            let mut rows: Vec<&SessionInfo> = list.iter().collect();
            sort_sessions(&mut rows, by, desc);
            rows.iter().map(|s| s.title.as_str()).collect::<String>()
        };
        assert_eq!(titles(SessionSort::Recent, true), "bca");
        assert_eq!(titles(SessionSort::Prompts, true), "abc");
        assert_eq!(titles(SessionSort::Length, true), "abc");
        assert_eq!(titles(SessionSort::Title, false), "abc");
        // Equal failures: the latest first.
        assert_eq!(titles(SessionSort::Failures, true), "cab");
        assert_eq!(titles(SessionSort::Cost, false), "cba");
    }

    #[test]
    fn sorts_files_and_projects() {
        let file = |path: &str, edits, reads, lines, at| FileRow {
            path: path.into(),
            edits,
            reads,
            added: lines,
            removed: 0,
            last_at: at,
            distro: None,
        };
        let files = [file("/x/b.rs", 1, 9, 50, 3), file(r"C:\x\a.rs", 4, 0, 5, 1), file("/x/C.rs", 0, 2, 0, 2)];
        let names = |by, desc| {
            let mut rows: Vec<&FileRow> = files.iter().collect();
            sort_files(&mut rows, by, desc);
            rows.iter().map(|f| file_name(&f.path)).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(names(FileSort::Edits, true), "a.rs b.rs C.rs");
        assert_eq!(names(FileSort::Lines, true), "b.rs a.rs C.rs");
        assert_eq!(names(FileSort::Reads, true), "b.rs C.rs a.rs");
        assert_eq!(names(FileSort::Recent, true), "b.rs C.rs a.rs");
        assert_eq!(names(FileSort::Name, false), "a.rs b.rs C.rs");
        let project = |name: &str, sessions, last| ProjectInfo {
            name: name.into(),
            sessions,
            last_at: Some(last),
            ..ProjectInfo::default()
        };
        let projects = [project("api", 2, 10), project("shop", 2, 20), project("docs", 5, 5)];
        let mut rows: Vec<&ProjectInfo> = projects.iter().collect();
        sort_projects(&mut rows, ProjectSort::Sessions, true);
        // The same number of sessions: the one used last first.
        assert_eq!(rows.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["docs", "shop", "api"]);
        sort_projects(&mut rows, ProjectSort::Name, false);
        assert_eq!(rows.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["api", "docs", "shop"]);
    }

    #[test]
    fn searches_and_names() {
        assert!(matches("", &["anything"]));
        assert!(matches("LOG", &["Fix the login", "shop"]));
        assert!(!matches("cart", &["Fix the login"]));
        assert_eq!(file_name("/home/me/shop/src/"), "src");
        assert_eq!(file_name(r"C:\shop\main.rs"), "main.rs");
        i18n::set(Choice::English);
        assert_eq!(SessionSort::Cost.label(), "API value");
        assert_eq!(FileSort::ORDERS.len(), 5);
        assert_eq!(ProjectSort::Name.label(), "Name");
    }

    #[test]
    fn each_list_is_searched_by_what_it_shows() {
        use crate::stats::{Call, Turn};
        let call = CallRow {
            call: Call {
                tool: "Bash".into(),
                detail: "cargo test".into(),
                error: Some("exit 101".into()),
                ..Call::default()
            },
            session: Some(("s1".into(), "Fix the login".into())),
        };
        assert!(["cargo", "BASH", "login", "101", ""].iter().all(|q| call_matches(&call, q)));
        assert!(!call_matches(&call, "npm"));
        let file = FileRow { path: "/home/me/shop/src/Login.rs".into(), ..FileRow::default() };
        assert!(file_matches(&file, "login.rs") && file_matches(&file, "shop") && !file_matches(&file, "cart"));
        let mut s = session("Fix the login", 100, 1, 0);
        s.distro = Some("Ubuntu".into());
        assert!(["login", "shop", "ubuntu", "fix the login"].iter().all(|q| session_matches(&s, q)));
        assert!(!session_matches(&s, "api"));
        let project = ProjectInfo { name: "shop".into(), ..ProjectInfo::default() };
        assert!(project_matches(&project, "SHO") && !project_matches(&project, "api"));
        let turn = TurnRow {
            id: "s1".into(),
            title: "Fix the login".into(),
            turn: Turn { at: 0, secs: 90, prompt: "Run the tests".into() },
        };
        assert!(turn_matches(&turn, "tests") && turn_matches(&turn, "login") && !turn_matches(&turn, "cart"));
        let failure = Failure {
            signature: "Bash: cargo test".into(),
            count: 3,
            example: Call { error: Some("exit code 101".into()), ..Call::default() },
        };
        assert!(failure_matches(&failure, "cargo") && failure_matches(&failure, "101"));
        assert!(!failure_matches(&failure, "npm"));
    }

    #[test]
    fn names_a_sessions_files_in_the_apps_language() {
        use crate::stats::{Part, Usage};
        let file = |part: Option<Part>, label: &str| Usage {
            label: part.map_or_else(|| label.to_string(), |p| p.english().to_string()),
            path: std::path::PathBuf::new(),
            size: Default::default(),
            dir: false,
            part,
        };
        i18n::set(Choice::German);
        assert_eq!(session_file_label(&file(Some(Part::Transcript), "")), "Transkript");
        assert_eq!(session_file_label(&file(Some(Part::SubagentTranscripts), "")), "Transkripte der Subagenten");
        assert_eq!(session_file_label(&file(Some(Part::Environment), "")), "Sitzungsumgebung");
        // A session whose transcript is gone: its kept statistics.
        assert_eq!(session_file_label(&file(Some(Part::Kept), "")), "Behaltene Statistik");
        // A folder it doesn't know: by its own name, also one called like a part.
        assert_eq!(session_file_label(&file(None, "memory")), "memory");
        assert_eq!(session_file_label(&file(None, "Transcript")), "Transcript");
        // Every part has its German.
        let parts = [
            Part::Transcript,
            Part::SubagentTranscripts,
            Part::ToolOutput,
            Part::FileHistory,
            Part::Environment,
            Part::Kept,
        ];
        for part in parts {
            assert_ne!(session_file_label(&file(Some(part), "")), part.english(), "{part:?}");
        }
        i18n::set(Choice::English);
        assert_eq!(session_file_label(&file(Some(Part::FileHistory), "")), "File history");
        assert_eq!(session_file_label(&file(Some(Part::ToolOutput), "")), "Saved tool output");
    }

    #[test]
    fn sorts_weeks() {
        let week = |start: i64, prompts: u32, cost: f64| Week { start, prompts, cost, ..Week::default() };
        let l = [week(10, 5, 1.0), week(30, 9, 0.5), week(20, 5, 3.0)];
        let starts = |by: WeekSort, desc: bool| {
            let mut rows: Vec<&Week> = l.iter().collect();
            sort_weeks(&mut rows, by, desc);
            rows.iter().map(|w| w.start).collect::<Vec<_>>()
        };
        assert_eq!(starts(WeekSort::Recent, true), [30, 20, 10]);
        assert_eq!(starts(WeekSort::Recent, false), [10, 20, 30]);
        // Equal prompts: the latest first, either way.
        assert_eq!(starts(WeekSort::Prompts, true), [30, 20, 10]);
        assert_eq!(starts(WeekSort::Prompts, false), [20, 10, 30]);
        assert_eq!(starts(WeekSort::Cost, true), [20, 10, 30]);
        assert_eq!(starts(WeekSort::Sessions, true), [30, 20, 10]);
        // Every order of the weeks starts with the most first, and each has a name.
        assert!(WeekSort::ORDERS.iter().all(|o| Order::most_first(*o) && !Order::label(*o).is_empty()));
        assert!(LimitSort::ORDERS.iter().all(|o| Order::most_first(*o) && !Order::label(*o).is_empty()));
    }

    #[test]
    fn sorts_the_limits_weeks() {
        const NOW: i64 = 1_796_048_130;
        let history = crate::demo::history(NOW);
        let reset = NOW + 2 * 86_400;
        let current = crate::forecast::LimitWeek::of(&crate::forecast::plan(&history, 40.0, reset, NOW));
        let split = (crate::forecast::Budget::Adaptive, None);
        let l = crate::forecast::all_limit_weeks(&[], Some(current), &history, NOW, split, &|_| 0);
        assert!(l.len() >= 3, "{}", l.len());
        let sorted = |by: LimitSort, desc: bool| {
            let mut rows: Vec<&LimitWeek> = l.iter().collect();
            sort_limit_weeks(&mut rows, by, desc);
            rows.into_iter().cloned().collect::<Vec<_>>()
        };
        // The latest first, the current one at the top.
        let resets: Vec<i64> = sorted(LimitSort::Recent, true).iter().map(|w| w.resets_at).collect();
        assert!(resets.windows(2).all(|p| p[0] > p[1]) && resets[0] > NOW);
        let used = |desc| sorted(LimitSort::Used, desc).iter().map(|w| w.used).collect::<Vec<_>>();
        assert!(used(true).windows(2).all(|p| p[0] >= p[1]));
        assert!(used(false).windows(2).all(|p| p[0] <= p[1]));
        let over = sorted(LimitSort::DaysOver, true);
        assert!(over.windows(2).all(|p| p[0].days_over() >= p[1].days_over()));
        let busiest = |w: &LimitWeek| w.busiest().and_then(|d| d.used).unwrap_or(0.0);
        let busy = sorted(LimitSort::Busiest, false);
        assert!(busy.windows(2).all(|p| busiest(&p[0]) <= busiest(&p[1])));
    }

    #[test]
    fn says_what_a_limits_week_used() {
        use crate::forecast::{Day, WEEK};
        i18n::set(Choice::English);
        let day = |begin: i64, budget: f64, used: Option<f64>| Day {
            begin,
            end: begin + 86_400,
            budget,
            used,
            ..Day::default()
        };
        let now = 10 * WEEK;
        let mut w = LimitWeek { resets_at: now + 86_400, used: 40.0, days: [day(0, 14.0, None); 7] };
        assert!(limit_week_note(&w, now).starts_with("This week · resets "));
        assert!(limit_week_dates(&w).contains(" – "));
        assert_eq!(busiest_day(&w), "–");
        w.days[2] = day(2 * 86_400, 14.0, Some(18.25));
        w.days[3] = day(3 * 86_400, 14.0, Some(3.0));
        assert!(busiest_day(&w).ends_with(" 18.2%") || busiest_day(&w).ends_with(" 18.3%"), "{}", busiest_day(&w));
        w.resets_at = now - 86_400;
        assert!(limit_week_note(&w, now).starts_with("Last week · "));
        w.resets_at = now - 2 * WEEK;
        assert!(limit_week_note(&w, now).starts_with("resets "));
        // A day: what it used of its budget, the budget of one to come, or no readings.
        assert_eq!(limit_day_tip(&day(now - 86_400, 14.0, Some(7.0)), now).1, "Used 7.0% of its 14.0%");
        assert_eq!(limit_day_tip(&day(now + 86_400, 12.5, None), now).1, "Budget 12.5%");
        assert_eq!(limit_day_tip(&day(now - 86_400, 12.5, None), now).1, "No readings");
        assert!(!limit_day_tip(&day(now, 1.0, None), now).0.is_empty());
        // As a bar: the share of its budget, more when over; full without a budget.
        assert_eq!(day(0, 10.0, Some(5.0)).fill(), 0.5);
        assert_eq!(day(0, 10.0, Some(15.0)).fill(), 1.5);
        assert_eq!(day(0, 0.0, Some(1.0)).fill(), 1.0);
        assert_eq!(day(0, 0.0, Some(0.0)).fill(), 0.0);
        assert_eq!(day(0, 10.0, None).fill(), 0.0);
        assert_eq!(day(0, 10.0, None).middle(), 43_200);
    }
    /// The orders' names are picked in a `match` inside `t(…)`, where the scan of the code doesn't
    /// see them: each has its German.
    #[test]
    fn every_name_has_its_german() {
        fn names<O: Order>() -> Vec<&'static str> {
            O::ORDERS.iter().map(|o| o.label()).collect()
        }
        i18n::set(Choice::English);
        let mut all = names::<SessionSort>();
        all.extend(names::<FileSort>());
        all.extend(names::<ProjectSort>());
        all.extend(names::<WeekSort>());
        all.extend(names::<LimitSort>());
        all.extend(STORAGE.map(|(_, label)| label));
        all.extend(crate::stats::Period::ALL.map(crate::stats::Period::label));
        {
            use crate::stats::Part;
            let parts = [Part::Transcript, Part::SubagentTranscripts, Part::ToolOutput, Part::FileHistory];
            all.extend(parts.into_iter().chain([Part::Environment, Part::Kept]).map(Part::english));
        }
        assert!(all.len() > 45, "{all:?}");
        i18n::set(Choice::German);
        let _ = i18n::take_untranslated();
        for name in &all {
            i18n::tr(name);
        }
        assert_eq!(i18n::take_untranslated(), Vec::<String>::new());
        i18n::set(Choice::English);
    }

    #[test]
    fn tool_calls_go_either_way() {
        let at = |at| CallRow { call: crate::stats::Call { at, ..Default::default() }, session: None };
        // Two of the same second keep their places next to each other, turned.
        let calls = [at(3), at(2), at(2), at(1)];
        let mut rows: Vec<&CallRow> = calls.iter().collect();
        sort_calls(&mut rows, CallSort::Newest, true);
        assert!(std::ptr::eq(rows[1], &calls[1]));
        sort_calls(&mut rows, CallSort::Oldest, true);
        assert_eq!(rows.iter().map(|r| r.call.at).collect::<Vec<_>>(), [1, 2, 2, 3]);
        assert!(std::ptr::eq(rows[1], &calls[2]));
        const { assert!(!CallSort::TURNS && FileSort::TURNS) };
    }

    #[test]
    fn finds_the_nearest_folder_of_a_path() {
        let dir = std::env::temp_dir().join(format!("trayward-nearest-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let file = dir.join("src").join("main.rs");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(nearest_folder(&file), Some(dir.join("src").as_path()));
        assert_eq!(nearest_folder(&dir.join("src")), Some(dir.join("src").as_path()));
        // Gone, its folder too: the nearest one that's left.
        assert_eq!(nearest_folder(&dir.join("gone").join("a.rs")), Some(dir.as_path()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn filters_sessions_by_whether_they_are_archived() {
        use crate::stats_text::{session_filters, session_taken};
        crate::i18n::set(crate::i18n::Choice::English);
        let sessions =
            [true, false, false].map(|archived| SessionInfo { archived, ..session("Fix the login", 100, 1, 0) });
        let filters = session_filters(&sessions);
        let names: Vec<&str> = filters.iter().map(|(_, name)| name.as_str()).collect();
        assert_eq!(names, ["All  3", "Not archived  2", "Archived  1"]);
        let shown = filters.map(|(filter, _)| sessions.iter().filter(|s| session_taken(s, filter)).count());
        assert_eq!(shown, [3, 2, 1]);
    }
}
