//! The statistics' lists: the tool calls and files of a period or a session, every session and every project,
//! each searched as you type and sorted as the core sorts them (`trayward_core::lists`), the
//! longest turns and the common failures. A long list shows its first [`SHOWN`] matches (the
//! search finds the rest).

use super::format::count;
use super::signs;
use super::statistics::{self, row};
use crate::i18n::{f, t};
use adw::prelude::*;
use gtk::glib;
use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use trayward_core::export as csv;
use trayward_core::lists::{CallSort, FileSort, Order, SessionSort};
use trayward_core::provider::Provider;
use trayward_core::stats::{CallRow, Failure, FileRow, ProjectInfo, SessionInfo, Turn};
use trayward_core::stats_text::{self, CallFilter};
use trayward_core::transcripts::tokens;

/// How many rows a list shows at most.
pub use super::format::SHOWN;

/// How a list is sorted: by the core's orders ([`Order`]), starting with `first`, its rows sorted
/// by `sort` (the most first or not).
pub struct Sort<T, O> {
    pub first: O,
    pub sort: fn(&mut [&T], O, bool),
}

/// Makes the CSV of the rows it's given.
type CsvOf<T> = Box<dyn Fn(&[&T]) -> String>;

/// Saving a list as CSV: the kind in the file's name (`trayward-files-….csv`), and the core's CSV
/// of the rows found, in the list's order (`trayward_core::export`).
pub struct Export<T> {
    pub kind: &'static str,
    pub csv: CsvOf<T>,
}

/// What a list page offers over its rows: a search field (`search`: whether a row matches what's
/// typed), a choice of how they're sorted, and saving them as CSV.
pub struct List<T, O> {
    search: Option<fn(&T, &str) -> bool>,
    filter: Option<Filters<T>>,
    sort: Option<Sort<T, O>>,
    export: Option<Export<T>>,
}

/// A choice of which rows a list shows, `first` (by its place) at the start.
struct Filters<T> {
    all: Vec<Filter<T>>,
    first: usize,
    over: Over,
}

/// What a list shows over its rows with the filter at a place picked; it can pick another.
type Over = Box<dyn Fn(usize, &Rc<dyn Fn(usize)>) -> Option<gtk::Widget>>;

/// One of them: its name in the choice, the page's title while it's picked, the rows it takes.
struct Filter<T> {
    name: String,
    title: String,
    takes: Box<dyn Fn(&T) -> bool>,
}

/// Hands what a list shows, in its order, to whatever fills the rows or writes the CSV with it.
type Found<T> = Rc<dyn Fn(&mut dyn FnMut(&[&T]))>;

/// The order of a list that has none to pick.
#[derive(Clone, Copy, PartialEq)]
pub enum NoOrder {}

impl Order for NoOrder {
    const ORDERS: &[NoOrder] = &[];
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
        List { search: None, filter: None, sort: None, export: None }
    }

    /// A list with a search field: `matches` says whether a row matches what's typed.
    pub fn searched(matches: fn(&T, &str) -> bool) -> List<T, NoOrder> {
        List { search: Some(matches), ..List::plain() }
    }

    /// With a choice of how it's sorted: by `first` at the start, its rows sorted by `sort`.
    pub fn sorted<O: Order>(self, first: O, sort: fn(&mut [&T], O, bool)) -> List<T, O> {
        List { search: self.search, filter: self.filter, sort: Some(Sort { first, sort }), export: self.export }
    }
}

impl<T, O> List<T, O> {
    /// With a choice of which rows it shows, and what's `over` them.
    fn filtered(self, all: Vec<Filter<T>>, first: usize, over: Over) -> List<T, O> {
        List { filter: Some(Filters { all, first, over }), ..self }
    }

    /// With a button that saves it as CSV, `kind` in the file's name.
    pub fn saved(self, kind: &'static str, csv: impl Fn(&[&T]) -> String + 'static) -> List<T, O> {
        List { export: Some(Export { kind, csv: Box::new(csv) }), ..self }
    }
}

/// A list page of `items`: the rows `row` makes of them, with what `list` offers over them.
pub fn page<T: 'static, O: Order>(
    items: Vec<T>,
    list: List<T, O>,
    row: impl Fn(&T) -> adw::ActionRow + 'static,
) -> gtk::Widget {
    let List { search: matches, filter, sort, export } = list;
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
    // A list with filters has them in a row of their own, with its order: tools' names are long.
    let choices = gtk::Box::builder().spacing(8).visible(filter.is_some()).build();
    content.append(&choices);
    let above = gtk::Box::builder().orientation(gtk::Orientation::Vertical).visible(false).build();
    content.append(&above);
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
    let by = Rc::new(Cell::new(sort.as_ref().map(|s| (s.first, s.first.most_first()))));
    let sorter = sort.as_ref().map(|s| s.sort);
    let all = items.len();
    let filter = filter.map(|f| (Rc::new(f.all), Rc::new(Cell::new(f.first)), f.over));
    // Hands `then` what the list shows, in its order: the rows that match the search, sorted.
    let with_found: Found<T> = {
        // (Weak: the field keeps what's called when it changes, which would keep the field.)
        let filter = filter.as_ref().map(|(all, at, _)| (all.clone(), at.clone()));
        let (search, by) = (search.downgrade(), by.clone());
        Rc::new(move |then| {
            let query = search.upgrade().map(|s| s.text().trim().to_string()).unwrap_or_default();
            let filter = filter.as_ref().and_then(|(all, at)| all.get(at.get()));
            let mut found: Vec<&T> = items
                .iter()
                .filter(|i| filter.is_none_or(|f| (f.takes)(i)))
                .filter(|i| matches.is_none_or(|m| m(i, &query)))
                .collect();
            if let (Some(sort), Some((order, desc))) = (sorter, by.get()) {
                sort(&mut found, order, desc);
            }
            then(&found);
        })
    };
    let fill: Rc<dyn Fn()> = {
        let (rows, note, with_found) = (rows.downgrade(), note.downgrade(), with_found.clone());
        Rc::new(move || {
            let (Some(rows), Some(note)) = (rows.upgrade(), note.upgrade()) else { return };
            while let Some(child) = rows.first_child() {
                rows.remove(&child);
            }
            with_found(&mut |found| {
                for item in found.iter().take(SHOWN) {
                    rows.append(&row(item));
                }
                if all > 0 {
                    note.set_text(&super::format::shown_note(found.len(), all));
                    rows.set_visible(!found.is_empty());
                }
            });
        })
    };
    if let Some((filters, at, over)) = filter {
        choices.append(&filter_choice(filters, at, over, &above, fill.clone()));
    }
    if let Some(sort) = sort {
        let row = if choices.is_visible() { &choices } else { &tools };
        let (choice, way) = sort_choice(sort.first, &by, &fill);
        row.append(&choice);
        row.append(&way);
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

/// The choice of which rows a list shows, with what's `over` them put into `above`; `fill` fills
/// the rows again.
fn filter_choice<T: 'static>(
    filters: Rc<Vec<Filter<T>>>,
    at: Rc<Cell<usize>>,
    over: Over,
    above: &gtk::Box,
    fill: Rc<dyn Fn()>,
) -> gtk::DropDown {
    let names: Vec<&str> = filters.iter().map(|f| f.name.as_str()).collect();
    let choice = drop_down(&names, at.get());
    choice.set_tooltip_text(Some(t("Show only")));
    choice.set_hexpand(true);
    // (Later: what picks is itself replaced by it. Weak: the choice keeps what holds this.)
    let to = choice.downgrade();
    let pick: Rc<dyn Fn(usize)> = Rc::new(move |i| {
        let to = to.clone();
        glib::idle_add_local_once(move || {
            if let (Some(to), Ok(i)) = (to.upgrade(), u32::try_from(i)) {
                to.set_selected(i);
            }
        });
    });
    let above = above.downgrade();
    let show_over = move |i: usize| {
        let Some(above) = above.upgrade() else { return };
        while let Some(old) = above.first_child() {
            above.remove(&old);
        }
        let shown = over(i, &pick);
        above.set_visible(shown.is_some());
        if let Some(shown) = shown {
            above.append(&shown);
        }
    };
    show_over(at.get());
    choice.connect_selected_notify(move |c| {
        let Some((i, filter)) = usize::try_from(c.selected()).ok().and_then(|i| Some((i, filters.get(i)?))) else {
            return;
        };
        at.set(i);
        // The page is called what it now lists, as on Windows.
        let page = c.ancestor(adw::NavigationPage::static_type()).and_downcast::<adw::NavigationPage>();
        if let Some(page) = page {
            page.set_title(&filter.title);
        }
        show_over(i);
        fill();
    });
    choice
}

/// How a list is sorted (`by`, `first` at the start) and which way; `fill` fills the rows again.
fn sort_choice<O: Order>(
    first: O,
    by: &Rc<Cell<Option<(O, bool)>>>,
    fill: &Rc<dyn Fn()>,
) -> (gtk::DropDown, gtk::ToggleButton) {
    let names: Vec<&str> = O::ORDERS.iter().map(|o| o.label()).collect();
    let at = O::ORDERS.iter().position(|o| *o == first).unwrap_or(0);
    let choice = drop_down(&names, at);
    choice.set_tooltip_text(Some(if O::TURNS { t("Sort by") } else { t("Order") }));
    let desc = first.most_first();
    let way = gtk::ToggleButton::builder()
        .icon_name(way_icon(desc))
        .tooltip_text(t("The most first"))
        .active(desc)
        .visible(O::TURNS)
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
    (choice, way)
}

/// A drop-down list of `names`, the one at `selected` picked. A long name is cut in the middle in
/// the button (never in the list), so it doesn't set how narrow the window can be.
fn drop_down(names: &[&str], selected: usize) -> gtk::DropDown {
    let choice = gtk::DropDown::builder().model(&gtk::StringList::new(names)).build();
    choice.set_selected(u32::try_from(selected).unwrap_or(0));
    let in_list = choice.factory();
    choice.set_list_factory(in_list.as_ref());
    let in_button = gtk::SignalListItemFactory::new();
    in_button.connect_setup(|_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            let label = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
            item.set_child(Some(&label));
        }
    });
    in_button.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let name = item.item().and_downcast::<gtk::StringObject>();
        if let (Some(name), Some(label)) = (name, item.child().and_downcast::<gtk::Label>()) {
            label.set_text(&name.string());
        }
    });
    choice.set_factory(Some(&in_button));
    choice
}

/// The icon of the button that turns the order: the most first, or the least.
fn way_icon(most_first: bool) -> &'static str {
    if most_first { "view-sort-descending-symbolic" } else { "view-sort-ascending-symbolic" }
}

// ---------- tool calls ----------

/// The page of a list of tool calls, starting with those `filter` takes, with Windows' filters and
/// orders over it; `title` is their session's when it's one session's own list (its CSV names it,
/// the rows don't). A call of a list of all sessions opens its session, over `nav`.
pub fn calls_page(calls: Vec<CallRow>, title: &str, filter: &CallFilter, nav: &adw::NavigationView) -> gtk::Widget {
    let mut filters = stats_text::call_filters(&calls);
    let groups = stats_text::failure_groups(&calls);
    filters.extend(groups.iter().map(|g| {
        let name = format!("{}  {}", g.signature, stats_text::num(g.count.into()));
        (CallFilter::Error(g.signature.clone()), name)
    }));
    let first = filters.iter().position(|(f, _)| f == filter).unwrap_or_else(|| {
        // Failures alike, or a tool called too seldom to be among the choices: one more.
        filters.push((filter.clone(), filter.title()));
        filters.len() - 1
    });
    let picks: Vec<CallFilter> = filters.iter().map(|(f, _)| f.clone()).collect();
    let over = move |i: usize, pick: &Rc<dyn Fn(usize)>| {
        let picked = picks.get(i).filter(|f| f.groups_failures() && !groups.is_empty())?;
        Some(failures_over(&groups, picked, &picks, pick))
    };
    let filters = filters
        .into_iter()
        .map(|(filter, name)| Filter {
            name,
            title: filter.title(),
            takes: Box::new(move |r: &CallRow| filter.takes(&r.call)),
        })
        .collect();
    let (title, nav) = (title.to_string(), nav.downgrade());
    let list = List::searched(trayward_core::lists::call_matches)
        .filtered(filters, first, Box::new(over))
        .sorted(CallSort::Newest, trayward_core::lists::sort_calls)
        .saved("tool-calls", move |rows| csv::calls(rows, &title));
    page(calls, list, move |c| {
        let row = call_row(c);
        let Some((id, title)) = c.session.clone() else { return row };
        row.add_prefix(&signs::sign(Provider::of(&id)));
        let nav = nav.clone();
        statistics::opens(row, move || {
            if let Some(nav) = nav.upgrade() {
                super::session::open_session(&nav, &id, &title);
            }
        })
    })
}

/// The failures by kind over a list of failed calls: a click lists only those, a second one all
/// that failed again.
fn failures_over(
    groups: &[Failure],
    picked: &CallFilter,
    filters: &[CallFilter],
    pick: &Rc<dyn Fn(usize)>,
) -> gtk::Widget {
    let all = statistics::group(t("Common failures"));
    all.set_description(Some(t("Click one to list only those")));
    for g in groups {
        let row = failure_row(g);
        if *picked == CallFilter::Error(g.signature.clone()) {
            row.add_suffix(&gtk::Image::from_icon_name("object-select-symbolic"));
        }
        let next = picked.picked(&g.signature);
        if let Some(i) = filters.iter().position(|f| *f == next) {
            let pick = pick.clone();
            row.set_activatable(true);
            row.connect_activated(move |_| pick(i));
        }
        all.add(&row);
    }
    all.upcast()
}

/// A tool call: its tool and what it did, its session and when, its error under it; all of it when
/// pointed at.
fn call_row(c: &CallRow) -> adw::ActionRow {
    let title =
        if c.call.detail.is_empty() { c.call.tool.clone() } else { format!("{}: {}", c.call.tool, c.call.detail) };
    let mut about = vec![super::format::when(c.call.at)];
    about.extend(c.session.as_ref().map(|(_, title)| title.clone()));
    let mut about = about.join(" · ");
    let mut whole = title.clone();
    let error = stats_text::call_error(&c.call);
    if let Some(error) = &error {
        about = format!("{about}\n{}", error.split_whitespace().collect::<Vec<_>>().join(" "));
        whole = format!("{whole}\n{error}");
    }
    let row = row(&title, Some(&about), "");
    row.set_subtitle_lines(2);
    row.set_tooltip_text(Some(&whole));
    if error.is_some() {
        // One the user declined didn't fail: yellow, as on Windows.
        let (icon, class) =
            if c.call.declined() { ("dialog-warning-symbolic", "warning") } else { ("dialog-error-symbolic", "error") };
        let icon = gtk::Image::from_icon_name(icon);
        icon.add_css_class(class);
        row.add_suffix(&icon);
    }
    row
}

// ---------- files ----------

/// The page of a list of files, sorted as on Windows: the most changed first at the start.
pub fn files_page(files: Vec<FileRow>) -> gtk::Widget {
    let list = List::searched(trayward_core::lists::file_matches)
        .sorted(FileSort::Edits, trayward_core::lists::sort_files)
        .saved("files", csv::files);
    page(files, list, file_row)
}

/// A file: its name and folder, how often it was changed and read, and the lines; it shows in the
/// file manager.
fn file_row(file: &FileRow) -> adw::ActionRow {
    let (folder, name) = file.path.rsplit_once(['/', '\\']).unwrap_or(("", file.path.as_str()));
    let mut about = Vec::new();
    if file.edits > 0 {
        about.push(if file.edits == 1 { t("1 change").to_string() } else { f("{0} changes", &[&file.edits]) });
    }
    if file.reads > 0 {
        about.push(if file.reads == 1 { t("read once").to_string() } else { f("read {0} times", &[&file.reads]) });
    }
    about.push(super::format::when(file.last_at));
    let lines = if file.added + file.removed > 0 {
        format!("+{} −{}", count(file.added), count(file.removed))
    } else {
        String::new()
    };
    let row = row(name, Some(&format!("{folder}\n{}", about.join(" · "))), &lines);
    row.set_subtitle_lines(2);
    super::reveal::shows(row, Path::new(&file.path))
}

// ---------- sessions and projects ----------

/// The page of every session, with Windows' filter (archived in VS Code or not) and orders over
/// it; a session opens its page over `nav`.
pub fn sessions_page(sessions: Vec<SessionInfo>, nav: &adw::NavigationView) -> gtk::Widget {
    let filters = stats_text::session_filters(&sessions).map(|(archived, name)| Filter {
        name,
        title: t("All sessions").to_string(),
        takes: Box::new(move |s: &SessionInfo| stats_text::session_taken(s, archived)),
    });
    let list = List::searched(trayward_core::lists::session_matches)
        .filtered(filters.into(), 0, Box::new(|_, _| None))
        .sorted(SessionSort::Recent, trayward_core::lists::sort_sessions)
        .saved("sessions", csv::sessions);
    let nav = nav.downgrade();
    page(sessions, list, move |s| {
        let (id, title, nav) = (s.id.clone(), s.title.clone(), nav.clone());
        statistics::opens(session_row(s), move || {
            if let Some(nav) = nav.upgrade() {
                super::session::open_session(&nav, &id, &title);
            }
        })
    })
}

/// A session: its title, its project and when it last ran, what Claude wrote in it.
fn session_row(s: &SessionInfo) -> adw::ActionRow {
    let mut about = vec![s.project.clone()];
    about.extend(s.last_at.map(super::format::when));
    if s.archived {
        about.push(t("archived").to_string());
    }
    if s.kept {
        about.push(t("transcript gone").to_string());
    }
    let row = row(&s.title, Some(&about.join(" · ")), &tokens(s.output));
    row.add_prefix(&signs::sign(Provider::of(&s.id)));
    row
}

/// A project: its name and folder, its sessions and prompts, when it was last worked in, the agents that did.
pub fn project_row(p: &ProjectInfo) -> adw::ActionRow {
    let (sessions, prompts) = (super::format::sessions(p.sessions), super::format::prompts(p.prompts));
    let mut about = vec![sessions, prompts];
    about.extend(p.last_at.map(super::format::when));
    if p.parts.len() > 1 {
        about.push(f("{0} folders", &[&p.parts.len()]));
    }
    let row = row(&p.name, Some(&format!("{}\n{}", p.path, about.join(" · "))), "");
    row.add_suffix(&signs::signs(p.agents.iter().copied()));
    row.add_suffix(&statistics::number(&tokens(p.output)));
    row
}

// ---------- turns and failures ----------

/// A turn: its prompt, its `session` (none on that session's own page) and when, how long it took.
pub fn turn_row(turn: &Turn, session: Option<&str>) -> adw::ActionRow {
    let prompt = turn.prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    let about: Vec<String> = session.map(str::to_string).into_iter().chain([super::format::when(turn.at)]).collect();
    row(&prompt, Some(&about.join(" · ")), &stats_text::turn_time(turn.secs))
}

/// Failures that look alike: what they have in common, the latest one's error, how many.
pub fn failure_row(f: &Failure) -> adw::ActionRow {
    let error = f.example.error.as_deref().unwrap_or_default();
    let first = error.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
    let row = row(&f.signature, Some(first.trim()), &count(u64::from(f.count)));
    row.set_subtitle_lines(2);
    row
}
