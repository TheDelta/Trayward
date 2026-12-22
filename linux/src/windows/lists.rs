//! The statistics' lists: the tool calls and files of a period, every session and every project,
//! each searched as you type and sorted as the core sorts them (`trayward_core::lists`), the
//! longest turns and the common failures. A long list shows its first [`SHOWN`] matches (the
//! search finds the rest).

use super::format::{count, duration};
use crate::i18n::{f, t};
use adw::prelude::*;
use std::rc::Rc;
use trayward_core::lists::Order;
use trayward_core::os;
use trayward_core::stats::{CallRow, Failure, FileRow, ProjectInfo, SessionInfo, TurnRow};
use trayward_core::transcripts::tokens;

/// How many rows a list shows at most.
pub const SHOWN: usize = 200;

/// How a list is sorted: by the core's orders ([`Order`]), starting with `first`, its rows sorted
/// by `sort` (the most first or not).
pub struct Sort<T, O> {
    pub first: O,
    pub sort: fn(&mut [&T], O, bool),
}

/// Saving a list as CSV: the kind in the file's name (`trayward-files-….csv`), and the core's CSV
/// of the rows found, in the list's order (`trayward_core::export`).
pub struct Export<T> {
    pub kind: &'static str,
    pub csv: fn(&[&T]) -> String,
}

/// What a list page offers over its rows: a search field (`search`: whether a row matches what's
/// typed), a choice of how they're sorted, and saving them as CSV.
pub struct List<T, O> {
    search: Option<fn(&T, &str) -> bool>,
    sort: Option<Sort<T, O>>,
    export: Option<Export<T>>,
}

/// Hands what a list shows, in its order, to whatever fills the rows or writes the CSV with it.
type Found<T> = Rc<dyn Fn(&mut dyn FnMut(&[&T]))>;

/// The order of a list that has none to pick.
#[derive(Clone, Copy, PartialEq)]
pub enum NoOrder {}

impl Order for NoOrder {
    const ORDERS: &'static [NoOrder] = &[];
    fn label(self) -> &'static str {
        match self {}
    }
    fn most_first(self) -> bool {
        match self {}
    }
}

impl<T> List<T, NoOrder> {
    /// A list as it comes, with nothing over it.
    pub fn plain() -> List<T, NoOrder> {
        List { search: None, sort: None, export: None }
    }

    /// A list with a search field: `matches` says whether a row matches what's typed.
    pub fn searched(matches: fn(&T, &str) -> bool) -> List<T, NoOrder> {
        List { search: Some(matches), ..List::plain() }
    }

    /// With a choice of how it's sorted: by `first` at the start, its rows sorted by `sort`.
    pub fn sorted<O: Order>(self, first: O, sort: fn(&mut [&T], O, bool)) -> List<T, O> {
        List { search: self.search, sort: Some(Sort { first, sort }), export: self.export }
    }
}

impl<T, O> List<T, O> {
    /// With a button that saves it as CSV, `kind` in the file's name.
    pub fn saved(self, kind: &'static str, csv: fn(&[&T]) -> String) -> List<T, O> {
        List { export: Some(Export { kind, csv }), ..self }
    }
}

/// A list page of `items` that isn't sorted: a search field over the rows `row` makes of those
/// `matches` takes, and with `export`, saving them as CSV.
pub fn unsorted<T: 'static>(
    items: Vec<T>,
    matches: fn(&T, &str) -> bool,
    export: Option<Export<T>>,
    row: impl Fn(&T) -> adw::ActionRow + 'static,
) -> gtk::Widget {
    page(items, List { export, ..List::searched(matches) }, row)
}

/// A list page of `items`: the rows `row` makes of them, with what `list` offers over them.
pub fn page<T: 'static, O: Order>(
    items: Vec<T>,
    list: List<T, O>,
    row: impl Fn(&T) -> adw::ActionRow + 'static,
) -> gtk::Widget {
    let List { search: matches, sort, export } = list;
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(18);
    content.set_margin_bottom(24);
    content.set_margin_start(12);
    content.set_margin_end(12);
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let search = gtk::SearchEntry::builder().placeholder_text(t("Search")).hexpand(true).build();
    search.set_visible(matches.is_some());
    tools.append(&search);
    // Without a search field, what's left sits at the right.
    let gap = gtk::Box::builder().hexpand(true).visible(matches.is_none()).build();
    tools.append(&gap);
    content.append(&tools);
    let note = gtk::Label::builder().xalign(0.0).wrap(true).hexpand(true).build();
    note.add_css_class("dim-label");
    content.append(&note);
    let rows = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    rows.add_css_class("boxed-list");
    content.append(&rows);
    if items.is_empty() {
        note.set_text(t("Nothing in this period"));
        rows.set_visible(false);
    }
    // How it's sorted: by which order, the most first or not.
    let by = Rc::new(std::cell::Cell::new(sort.as_ref().map(|s| (s.first, s.first.most_first()))));
    let sorter = sort.as_ref().map(|s| s.sort);
    let all = items.len();
    // Hands `then` what the list shows, in its order: the rows that match the search, sorted.
    let with_found: Found<T> = {
        let (search, by) = (search.clone(), by.clone());
        Rc::new(move |then| {
            let query = search.text().trim().to_string();
            let mut found: Vec<&T> = items.iter().filter(|i| matches.is_none_or(|m| m(i, &query))).collect();
            if let (Some(sort), Some((order, desc))) = (sorter, by.get()) {
                sort(&mut found, order, desc);
            }
            then(&found);
        })
    };
    let fill: Rc<dyn Fn()> = {
        let (rows, note, with_found) = (rows.clone(), note.clone(), with_found.clone());
        Rc::new(move || {
            while let Some(child) = rows.first_child() {
                rows.remove(&child);
            }
            with_found(&mut |found| {
                for item in found.iter().take(SHOWN) {
                    rows.append(&row(item));
                }
                if all > 0 {
                    note.set_text(&shown_note(found.len(), all));
                }
            });
        })
    };
    if let Some(sort) = sort {
        let names: Vec<&str> = O::ORDERS.iter().map(|o| o.label()).collect();
        let at = O::ORDERS.iter().position(|o| *o == sort.first).and_then(|i| u32::try_from(i).ok()).unwrap_or(0);
        let choice = gtk::DropDown::builder().model(&gtk::StringList::new(&names)).selected(at).build();
        choice.set_tooltip_text(Some(t("Sort by")));
        let desc = sort.first.most_first();
        let way = gtk::ToggleButton::builder()
            .icon_name(way_icon(desc))
            .tooltip_text(t("The most first"))
            .active(desc)
            .build();
        let (to, refill) = (by.clone(), fill.clone());
        way.connect_toggled(move |b| {
            b.set_icon_name(way_icon(b.is_active()));
            to.set(to.get().map(|(order, _)| (order, b.is_active())));
            refill();
        });
        // Another order starts its own way, as on Windows: names A to Z, the rest the most first.
        let (to, refill, turn) = (by.clone(), fill.clone(), way.clone());
        choice.connect_selected_notify(move |c| {
            let Some(order) = usize::try_from(c.selected()).ok().and_then(|i| O::ORDERS.get(i)).copied() else {
                return;
            };
            let desc = order.most_first();
            to.set(Some((order, desc)));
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
    if let Some(export) = export {
        // The CSV has every row found, in the list's order, not only those shown.
        let save = super::export::button(export.kind.to_string(), move || {
            let mut csv = String::new();
            with_found(&mut |found| csv = (export.csv)(found));
            csv
        });
        tools.append(&save);
    }
    fill();
    search.connect_search_changed(move |_| fill());
    adw::Clamp::builder().maximum_size(720).child(&content).build().upcast()
}

/// The icon of the button that turns the order: the most first, or the least.
fn way_icon(most_first: bool) -> &'static str {
    if most_first { "view-sort-descending-symbolic" } else { "view-sort-ascending-symbolic" }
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

/// A project: its name, its sessions and prompts, when it was last worked in.
pub fn project_row(p: &ProjectInfo) -> adw::ActionRow {
    let sessions = if p.sessions == 1 { f("{0} session", &[&p.sessions]) } else { f("{0} sessions", &[&p.sessions]) };
    let prompts = if p.prompts == 1 { t("1 prompt").to_string() } else { f("{0} prompts", &[&p.prompts]) };
    let mut about = vec![sessions, prompts];
    about.extend(p.last_at.map(when));
    row(&p.name, &about.join(" · "), &tokens(p.output))
}

// ---------- turns and failures ----------

/// A turn: its prompt, its session and when, how long it took.
pub fn turn_row(r: &TurnRow) -> adw::ActionRow {
    let prompt = r.turn.prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    row(&prompt, &format!("{} · {}", r.title, when(r.turn.at)), &duration(r.turn.secs))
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

    #[test]
    fn says_how_much_of_a_list_shows() {
        i18n::set(Choice::English);
        assert_eq!(shown_note(12, 12), "12 in all");
        assert_eq!(shown_note(3, 12), "3 of 12 found");
        assert_eq!(shown_note(900, 900), "900 in all; the first 200 shown, search for the rest");
        assert_eq!(shown_note(300, 900), "300 of 900 found; the first 200 shown");
    }
}
