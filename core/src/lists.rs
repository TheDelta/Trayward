//! How the statistics' lists are searched and sorted, the same in both apps: the sessions, the
//! files and the projects, each by what its list offers, either way. Equal ones keep an order
//! that doesn't change from one sort to the next.

use crate::i18n::t;
use crate::stats::{CallRow, Failure, FileRow, ProjectInfo, SessionInfo, TurnRow};
use std::cmp::Ordering;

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

/// Whether a project's name has `search`.
pub fn project_matches(p: &ProjectInfo, search: &str) -> bool {
    matches(search, &[&p.name])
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

/// What a folder or file of Claude Code's own is for, if it's a known one.
pub fn storage_label(name: &str) -> Option<&'static str> {
    Some(t(match name {
        "projects" => "Transcripts",
        "file-history" => "File history (undo)",
        "shell-snapshots" => "Shell snapshots",
        "session-env" => "Session environments",
        "plugins" => "Plugins",
        "skills" => "Skills",
        "todos" => "To-do lists",
        "plans" => "Plans",
        "cache" => "Cache",
        "backups" => "Backups",
        "debug" => "Debug logs",
        "statsig" => "Feature flags",
        "ide" => "IDE connections",
        "sessions" => "Running sessions",
        "history.jsonl" => "Prompt history",
        "settings.json" => "Settings",
        _ => return None,
    }))
}

/// What a session's own files are (`stats::SessionData::storage`), in the app's language; a
/// folder of its own that isn't known by its name.
pub fn session_file_label(label: &str) -> String {
    match label {
        "Transcript" => t("Transcript"),
        "Subagent transcripts" => t("Subagent transcripts"),
        "Saved tool output" => t("Saved tool output"),
        "File history" => t("File history"),
        "Session environment" => t("Session environment"),
        other => return other.to_string(),
    }
    .to_string()
}

/// A list's orders: all of them, each one's name, and whether it starts with the most first
/// (picked again, it turns): names and titles start A to Z, numbers and times the most first.
pub trait Order: Copy + PartialEq + 'static {
    /// Every order, as a list offers them.
    const ORDERS: &'static [Self];
    /// Its name, in the app's language.
    fn label(self) -> &'static str;
    /// Whether a list sorted by it starts with the most first.
    fn most_first(self) -> bool;
}

impl Order for SessionSort {
    const ORDERS: &'static [SessionSort] = &SessionSort::ALL;
    fn label(self) -> &'static str {
        SessionSort::label(self)
    }
    fn most_first(self) -> bool {
        self != SessionSort::Title
    }
}

impl Order for FileSort {
    const ORDERS: &'static [FileSort] = &FileSort::ALL;
    fn label(self) -> &'static str {
        FileSort::label(self)
    }
    fn most_first(self) -> bool {
        self != FileSort::Name
    }
}

impl Order for ProjectSort {
    const ORDERS: &'static [ProjectSort] = &ProjectSort::ALL;
    fn label(self) -> &'static str {
        ProjectSort::label(self)
    }
    fn most_first(self) -> bool {
        self != ProjectSort::Name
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

impl SessionSort {
    pub const ALL: [SessionSort; 8] = [
        SessionSort::Recent,
        SessionSort::Prompts,
        SessionSort::Tokens,
        SessionSort::Cost,
        SessionSort::Size,
        SessionSort::Length,
        SessionSort::Failures,
        SessionSort::Title,
    ];

    pub fn label(self) -> &'static str {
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

impl FileSort {
    pub const ALL: [FileSort; 5] =
        [FileSort::Edits, FileSort::Lines, FileSort::Reads, FileSort::Recent, FileSort::Name];

    pub fn label(self) -> &'static str {
        t(match self {
            FileSort::Edits => "Edits",
            FileSort::Lines => "Lines",
            FileSort::Reads => "Reads",
            FileSort::Recent => "Recent",
            FileSort::Name => "Name",
        })
    }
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

impl ProjectSort {
    pub const ALL: [ProjectSort; 7] = [
        ProjectSort::Recent,
        ProjectSort::Sessions,
        ProjectSort::Prompts,
        ProjectSort::Tokens,
        ProjectSort::Cost,
        ProjectSort::Failures,
        ProjectSort::Name,
    ];

    pub fn label(self) -> &'static str {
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
        assert_eq!(FileSort::ALL.len(), 5);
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
        i18n::set(Choice::German);
        assert_eq!(session_file_label("Transcript"), "Transkript");
        assert_eq!(session_file_label("Subagent transcripts"), "Transkripte der Subagenten");
        assert_eq!(session_file_label("Session environment"), "Sitzungsumgebung");
        // A folder it doesn't know: by its own name.
        assert_eq!(session_file_label("memory"), "memory");
        i18n::set(Choice::English);
        assert_eq!(session_file_label("File history"), "File history");
        assert_eq!(session_file_label("Saved tool output"), "Saved tool output");
    }
}
