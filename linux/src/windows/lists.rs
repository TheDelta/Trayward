//! The statistics' lists: the tool calls and files of a period, every session and every project,
//! each searched as you type and sorted as the core sorts them (`trayward_core::lists`), the
//! longest turns and the common failures. A long list shows its first [`SHOWN`] matches (the
//! search finds the rest).

use super::format::{count, duration};
use crate::i18n::{f, t};
use adw::prelude::*;
use std::rc::Rc;
use trayward_core::lists::{self, Order};
use trayward_core::os;
use trayward_core::stats::{CallRow, Failure, FileRow, ProjectInfo, SessionInfo, TurnRow};
use trayward_core::transcripts::tokens;

/// How many rows a list shows at most.
pub const SHOWN: usize = 200;

/// How a list can be sorted: the names of its orders (the core's), the one it starts with,
/// whether each starts with the most first, and what sorts its rows by one of them (by its
/// number), the most first or not.
pub struct Sort<T> {
    pub names: Vec<&'static str>,
    pub first: usize,
    pub most_first: Rc<dyn Fn(usize) -> bool>,
    pub sort: Sorter<T>,
}

/// Sorts rows by an order's number, the most first or not.
pub type Sorter<T> = Rc<dyn Fn(&mut [&T], usize, bool)>;

/// A list page of `items`: a search field over the rows `row` makes of those `matches` takes, and
/// with `sort`, a choice of how they're sorted and which way.
pub fn page<T: 'static>(
    items: Vec<T>,
    matches: fn(&T, &str) -> bool,
    sort: Option<Sort<T>>,
    row: impl Fn(&T) -> adw::ActionRow + 'static,
) -> gtk::Widget {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(18);
    content.set_margin_bottom(24);
    content.set_margin_start(12);
    content.set_margin_end(12);
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let search = gtk::SearchEntry::builder().placeholder_text(t("Search")).hexpand(true).build();
    tools.append(&search);
    content.append(&tools);
    let note = gtk::Label::builder().xalign(0.0).wrap(true).build();
    note.add_css_class("dim-label");
    content.append(&note);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    content.append(&list);
    if items.is_empty() {
        note.set_text(t("Nothing in this period"));
        list.set_visible(false);
    }
    // How it's sorted: by which order, the most first or not.
    let first = sort.as_ref().map_or((0, true), |s| (s.first, (s.most_first)(s.first)));
    let by = Rc::new(std::cell::Cell::new(first));
    let sorter = sort.as_ref().map(|s| s.sort.clone());
    let (items, row) = (Rc::new(items), Rc::new(row));
    let fill: Rc<dyn Fn()> = {
        let (list, note, search, by) = (list.clone(), note.clone(), search.clone(), by.clone());
        Rc::new(move || {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let query = search.text().trim().to_lowercase();
            let mut found: Vec<&T> = items.iter().filter(|i| query.is_empty() || matches(i, &query)).collect();
            if let Some(sort) = &sorter {
                let (order, desc) = by.get();
                sort(&mut found, order, desc);
            }
            for item in found.iter().take(SHOWN) {
                list.append(&row(item));
            }
            if !items.is_empty() {
                note.set_text(&shown_note(found.len(), items.len()));
            }
        })
    };
    if let Some(sort) = sort {
        let names = gtk::StringList::new(&sort.names);
        let choice = gtk::DropDown::builder().model(&names).selected(u32::try_from(sort.first).unwrap_or(0)).build();
        choice.set_tooltip_text(Some(t("Sort by")));
        let way = gtk::ToggleButton::builder()
            .icon_name(if first.1 { "view-sort-descending-symbolic" } else { "view-sort-ascending-symbolic" })
            .tooltip_text(t("The most first"))
            .active(first.1)
            .build();
        let (to, refill) = (by.clone(), fill.clone());
        way.connect_toggled(move |b| {
            b.set_icon_name(if b.is_active() {
                "view-sort-descending-symbolic"
            } else {
                "view-sort-ascending-symbolic"
            });
            to.set((to.get().0, b.is_active()));
            refill();
        });
        // Another order starts its own way, as on Windows: names A to Z, the rest the most first.
        let (to, refill, turn, most_first) = (by.clone(), fill.clone(), way.clone(), sort.most_first.clone());
        choice.connect_selected_notify(move |c| {
            let order = usize::try_from(c.selected()).unwrap_or(0);
            let desc = most_first(order);
            to.set((order, desc));
            if turn.is_active() == desc {
                refill();
            } else {
                // Its own handler sorts again.
                turn.set_active(desc);
            }
        });
        tools.append(&choice);
        tools.append(&way);
    }
    fill();
    search.connect_search_changed(move |_| fill());
    adw::Clamp::builder().maximum_size(720).child(&content).build().upcast()
}

/// Sorting by the core's orders ([`Order`]), starting with `first`, the rows sorted by `sort`.
pub fn sorts<T: 'static, O: Order>(first: O, sort: fn(&mut [&T], O, bool)) -> Sort<T> {
    let all = O::ORDERS;
    Sort {
        names: all.iter().map(|o| o.label()).collect(),
        first: all.iter().position(|o| *o == first).unwrap_or(0),
        most_first: Rc::new(move |n| all.get(n).is_none_or(|o| o.most_first())),
        sort: Rc::new(move |rows, n, desc| sort(rows, all.get(n).copied().unwrap_or(first), desc)),
    }
}

/// What the note over a list says: how many there are, and how many of them show.
pub fn shown_note(found: usize, all: usize) -> String {
    match (found == all, found > SHOWN) {
        (true, false) => f("{0} in all", &[&count(all as u64)]),
        (true, true) => f("{0} in all; the first {1} shown, search for the rest", &[&count(all as u64), &SHOWN]),
        (false, false) => f("{0} of {1} found", &[&count(found as u64), &count(all as u64)]),
        (false, true) => {
            f("{0} of {1} found; the first {2} shown", &[&count(found as u64), &count(all as u64), &SHOWN])
        }
    }
}

/// When something was, short: the local day and time.
fn when(unix: i64) -> String {
    format!("{} {}", os::local_date(unix), os::local_time(unix, false))
}

/// A row of text only (names come from the user's projects: never markup), with `value` at its end.
pub fn row(title: &str, subtitle: &str, value: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle(subtitle).use_markup(false).build();
    row.set_title_lines(2);
    if !value.is_empty() {
        let label = gtk::Label::new(Some(value));
        label.add_css_class("numeric");
        row.add_suffix(&label);
    }
    row
}

// ---------- tool calls ----------

pub fn call_matches(c: &CallRow, query: &str) -> bool {
    let session = c.session.as_ref().map(|(_, title)| title.as_str()).unwrap_or_default();
    [c.call.tool.as_str(), c.call.detail.as_str(), session].iter().any(|s| s.to_lowercase().contains(query))
}

/// A tool call: its tool and what it did, its session and when; an error marked.
pub fn call_row(c: &CallRow) -> adw::ActionRow {
    let title =
        if c.call.detail.is_empty() { c.call.tool.clone() } else { format!("{}: {}", c.call.tool, c.call.detail) };
    let mut about = vec![when(c.call.at)];
    about.extend(c.session.as_ref().map(|(_, title)| title.clone()));
    let row = row(&title, &about.join(" · "), "");
    if let Some(error) = &c.call.error {
        let icon = gtk::Image::from_icon_name("dialog-error-symbolic");
        icon.add_css_class("error");
        icon.set_tooltip_text(Some(error));
        row.add_suffix(&icon);
    }
    row
}

// ---------- files ----------

pub fn file_matches(f: &FileRow, query: &str) -> bool {
    f.path.to_lowercase().contains(query)
}

/// A file: its name and folder, how often it was changed and read, and the lines.
pub fn file_row(file: &FileRow) -> adw::ActionRow {
    let (folder, name) = file.path.rsplit_once(['/', '\\']).unwrap_or(("", file.path.as_str()));
    let mut about = Vec::new();
    if file.edits > 0 {
        about.push(if file.edits == 1 { t("1 change").to_string() } else { f("{0} changes", &[&file.edits]) });
    }
    if file.reads > 0 {
        about.push(if file.reads == 1 { t("read once").to_string() } else { f("read {0} times", &[&file.reads]) });
    }
    about.push(when(file.last_at));
    let lines = if file.added + file.removed > 0 {
        format!("+{} −{}", count(file.added), count(file.removed))
    } else {
        String::new()
    };
    let row = row(name, &format!("{folder}\n{}", about.join(" · ")), &lines);
    row.set_subtitle_lines(2);
    row
}

// ---------- sessions and projects ----------

pub fn session_matches(s: &SessionInfo, query: &str) -> bool {
    [s.title.as_str(), s.project.as_str(), s.id.as_str()].iter().any(|v| v.to_lowercase().contains(query))
}

/// A session: its title, its project and when it last ran, what Claude wrote in it.
pub fn session_row(s: &SessionInfo) -> adw::ActionRow {
    let mut about = vec![s.project.clone()];
    about.extend(s.last_at.map(when));
    if s.archived {
        about.push(t("archived").to_string());
    }
    if s.kept {
        about.push(t("transcript gone").to_string());
    }
    row(&s.title, &about.join(" · "), &tokens(s.output))
}

pub fn project_matches(p: &ProjectInfo, query: &str) -> bool {
    p.name.to_lowercase().contains(query)
}

/// A project: its name, its sessions and prompts, when it was last worked in.
pub fn project_row(p: &ProjectInfo) -> adw::ActionRow {
    let sessions = if p.sessions == 1 { f("{0} session", &[&p.sessions]) } else { f("{0} sessions", &[&p.sessions]) };
    let prompts = if p.prompts == 1 { t("1 prompt").to_string() } else { f("{0} prompts", &[&p.prompts]) };
    let mut about = vec![sessions, prompts];
    about.extend(p.last_at.map(when));
    row(&p.name, &about.join(" · "), &tokens(p.output))
}

// ---------- turns and failures ----------

pub fn turn_matches(r: &TurnRow, query: &str) -> bool {
    lists::matches(query, &[&r.turn.prompt, &r.title])
}

/// A turn: its prompt, its session and when, how long it took.
pub fn turn_row(r: &TurnRow) -> adw::ActionRow {
    let prompt = r.turn.prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    row(&prompt, &format!("{} · {}", r.title, when(r.turn.at)), &duration(r.turn.secs))
}

pub fn failure_matches(f: &Failure, query: &str) -> bool {
    lists::matches(query, &[&f.signature, f.example.error.as_deref().unwrap_or("")])
}

/// Failures that look alike: what they have in common, the latest one's error, how many.
pub fn failure_row(f: &Failure) -> adw::ActionRow {
    let error = f.example.error.as_deref().unwrap_or_default();
    let first = error.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
    let row = row(&f.signature, first.trim(), &count(u64::from(f.count)));
    row.set_subtitle_lines(2);
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::i18n::{self, Choice};
    use trayward_core::stats::Call;

    #[test]
    fn says_how_much_of_a_list_shows() {
        i18n::set(Choice::English);
        assert_eq!(shown_note(12, 12), "12 in all");
        assert_eq!(shown_note(3, 12), "3 of 12 found");
        assert_eq!(shown_note(900, 900), "900 in all; the first 200 shown, search for the rest");
        assert_eq!(shown_note(300, 900), "300 of 900 found; the first 200 shown");
    }

    #[test]
    fn a_search_finds_by_any_shown_name() {
        let call = CallRow {
            call: Call { tool: "Bash".into(), detail: "cargo test".into(), ..Call::default() },
            session: Some(("s1".into(), "Fix the login".into())),
        };
        assert!(call_matches(&call, "cargo") && call_matches(&call, "bash") && call_matches(&call, "login"));
        assert!(!call_matches(&call, "npm"));
        let file = FileRow { path: "/home/me/shop/src/Login.rs".into(), ..FileRow::default() };
        assert!(file_matches(&file, "login.rs") && !file_matches(&file, "cart"));
        let turn = TurnRow {
            id: "s1".into(),
            title: "Fix the login".into(),
            turn: trayward_core::stats::Turn { at: 0, secs: 90, prompt: "Run the tests".into() },
        };
        assert!(turn_matches(&turn, "tests") && turn_matches(&turn, "login") && !turn_matches(&turn, "cart"));
        let failure = Failure {
            signature: "Bash: cargo test".into(),
            count: 3,
            example: Call { error: Some("exit code 101".into()), ..Call::default() },
        };
        assert!(failure_matches(&failure, "cargo") && failure_matches(&failure, "101"));
        assert!(!failure_matches(&failure, "npm"));
        let project = ProjectInfo { name: "shop".into(), ..ProjectInfo::default() };
        assert!(project_matches(&project, "sho") && !project_matches(&project, "api"));
    }
}
