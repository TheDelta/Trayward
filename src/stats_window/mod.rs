//! The statistics window: an overview of any period, every session in detail,
//! lists of tool calls, failures, files and past sessions, and disk usage.
//! Same look as the settings. Charts show values on hover; pages scroll.

mod combine;
mod lists;
mod overview;
mod session;
mod ui;
mod weeks;

use crate::a11y;
use crate::alerts::Week;
use crate::forecast;
use crate::frame::{self, scale_of};
use crate::gfx::{self, Canvas};
use crate::i18n::{f, t};
use crate::projects::Change;
use crate::provider::Provider;
use crate::sessions::Status;
use crate::stats::{self, CallRow, FileRow, Overview, Period, SessionData, SessionInfo, Storage};
use crate::theme;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use trayward_core::lists::Order as _;
pub use trayward_core::lists::{FileSort, LimitSort, ProjectSort, SessionSort, WeekSort};
pub use trayward_core::stats_text::CallFilter as Filter;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, IsWindowVisible, KillTimer, SW_HIDE, SW_SHOWNORMAL, SetForegroundWindow, SetTimer, SetWindowTextW,
    ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

use lists::{
    call_rows, calls_page, file_rows, files_page, project_rows, projects_page, session_rows, sessions_page,
    storage_page,
};
use overview::overview_page;
use session::session_page;
use ui::Ui;
use weeks::{limit_csv, week_rows, weeks_page};

pub const CLASS: PCWSTR = w!("Trayward.Stats");

const WIDTH: f32 = 1000.0;
const HEIGHT: f32 = 720.0;
/// How high the window's content area really is (DIPs): `HEIGHT`, or less on
/// a screen that hasn't the room. Scrolling and what's drawn go by this.
static VIEW_H: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(HEIGHT.to_bits());

/// Counts up whenever the page's data is replaced: what was worked out from
/// the old data (see [`memo`]) is forgotten then.
static DATA_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn new_data() {
    DATA_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // At once, not with the next page: the window may just have closed, and it can be a lot.
    MEMO.with(|m| m.borrow_mut().1.clear());
}

type Memo = (u64, std::collections::HashMap<u64, std::rc::Rc<dyn std::any::Any>>);
thread_local! {
    static MEMO: RefCell<Memo> = RefCell::new((0, std::collections::HashMap::new()));
}

/// What `make` works out from the page's data, kept until the data is
/// replaced: the page is laid out and drawn many times a second (hover,
/// scrolling), and tallies, filters and sorts over every tool call of a
/// period don't belong in each of those. `key` names what is worked out and
/// everything it depends on besides the data (filter, search, order).
fn memo<T: 'static>(key: &impl std::hash::Hash, make: impl FnOnce() -> T) -> std::rc::Rc<T> {
    // Tests draw different data without replacing a window's: nothing is kept.
    if cfg!(test) {
        return std::rc::Rc::new(make());
    }
    memo_at(DATA_GEN.load(std::sync::atomic::Ordering::Relaxed), key, make)
}

fn memo_at<T: 'static>(generation: u64, key: &impl std::hash::Hash, make: impl FnOnce() -> T) -> std::rc::Rc<T> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (std::any::TypeId::of::<T>(), key).hash(&mut h);
    let k = h.finish();
    let kept = MEMO.with(|m| {
        let mut m = m.borrow_mut();
        if m.0 != generation {
            *m = (generation, std::collections::HashMap::new());
        }
        m.1.get(&k).cloned().and_then(|v| v.downcast::<T>().ok())
    });
    kept.unwrap_or_else(|| {
        // Not borrowed while it's made: `make` may keep things of its own.
        let made = std::rc::Rc::new(make());
        MEMO.with(|m| {
            let mut m = m.borrow_mut();
            // Each search typed is a key of its own: don't keep them all.
            if m.1.len() >= MEMO_MAX {
                m.1.clear();
            }
            m.1.insert(k, made.clone());
        });
        made
    })
}

/// Most lists [`memo`] keeps at once.
const MEMO_MAX: usize = 16;

fn view_h() -> f32 {
    f32::from_bits(VIEW_H.load(std::sync::atomic::Ordering::Relaxed))
}
const NAV_W: f32 = 250.0;
const PAD: f32 = 24.0;
const GAP: f32 = 12.0;
const X0: f32 = NAV_W + PAD;
const W: f32 = WIDTH - X0 - PAD;
/// Height of a chart card.
const CHART_H: f32 = 250.0;
/// The room an agent's sign takes in front of a text.
const MARK_W: f32 = 19.0;
/// One mouse-wheel notch.
const WHEEL_STEP: f32 = 72.0;
/// Active sessions listed in the navigation.
const NAV_SESSIONS: usize = 9;

const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);
const CHART: char = '\u{E9D2}';
const LIST: char = '\u{E8FD}';
const DRIVE: char = '\u{EDA2}';
const CALENDAR: char = '\u{E787}';
const FOLDER: char = '\u{E838}';
const BACK: char = '\u{E72B}';
const CHEVRON: char = '\u{E76C}';
const SEARCH: char = '\u{E721}';
const DOWNLOAD: char = '\u{E896}';
const LINK: char = '\u{E71B}';
const COPY: char = '\u{E8C8}';
const CHECK: char = '\u{E73E}';
const EYE: char = '\u{E890}';

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    Overview(Period),
    Session(String),
    /// Tool calls of a session, or of all sessions in a period.
    Calls {
        session: Option<String>,
        period: Period,
        filter: Filter,
    },
    /// Files read or changed by a session, or by all sessions in a period.
    Files {
        session: Option<String>,
        period: Period,
    },
    /// The sessions of a period, or every one; `archived` filters.
    Sessions {
        period: Period,
        archived: Option<bool>,
    },
    /// Every project.
    Projects,
    /// The sessions in a period of the project in the folder `path`: the overview of them.
    Project {
        path: String,
        period: Period,
    },
    /// What's combined with a project, and the others to combine it with.
    Combine {
        path: String,
    },
    Storage,
    /// Every week, summed up.
    Weeks,
}

impl Page {
    /// The page whose data this one shows: filters don't need new data.
    pub fn data_key(&self) -> Page {
        match self {
            Page::Calls { session, period, .. } => {
                Page::Calls { session: session.clone(), period: *period, filter: Filter::All }
            }
            Page::Sessions { period, .. } => Page::Sessions { period: *period, archived: None },
            p => p.clone(),
        }
    }

    /// Whether this page belongs to the navigation entry `target`.
    fn under(&self, target: &Page) -> bool {
        match (self, target) {
            (
                Page::Overview(_) | Page::Calls { session: None, .. } | Page::Files { session: None, .. },
                Page::Overview(_),
            ) => true,
            (Page::Sessions { .. }, Page::Sessions { .. }) | (Page::Storage, Page::Storage) => true,
            (Page::Weeks, Page::Weeks) => true,
            (Page::Projects | Page::Project { .. } | Page::Combine { .. }, Page::Projects) => true,
            (
                Page::Session(a) | Page::Calls { session: Some(a), .. } | Page::Files { session: Some(a), .. },
                Page::Session(b),
            ) => a == b,
            _ => false,
        }
    }
}

/// The period a list covers, in words.
pub fn span(period: Period) -> String {
    match period {
        Period::Today => t("Today").to_string(),
        Period::All => t("All time").to_string(),
        p => f("Last {0}", &[&t(p.label())]),
    }
}

/// How the lists are sorted; kept while the window is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Order {
    sessions: SessionSort,
    sessions_desc: bool,
    files: FileSort,
    files_desc: bool,
    projects: ProjectSort,
    projects_desc: bool,
    weeks: WeekSort,
    weeks_desc: bool,
    /// The weeks page lists the limit's weeks, from reset to reset, instead of Monday to Sunday.
    weeks_by_reset: bool,
    limits: LimitSort,
    limits_desc: bool,
    calls_oldest_first: bool,
    /// The agent map shows all of a session's agents, not only the first few.
    all_agents: bool,
}

impl Default for Order {
    fn default() -> Order {
        Order {
            sessions: SessionSort::Recent,
            sessions_desc: true,
            files: FileSort::Edits,
            files_desc: true,
            projects: ProjectSort::Recent,
            projects_desc: true,
            weeks: WeekSort::Recent,
            weeks_desc: true,
            weeks_by_reset: false,
            limits: LimitSort::Recent,
            limits_desc: true,
            calls_oldest_first: false,
            all_agents: false,
        }
    }
}

/// A session in the navigation.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub workspace: String,
    pub status: Status,
}

/// What the window shows besides the computed statistics.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub dark: bool,
    pub now: i64,
    pub sessions: Vec<Entry>,
    /// The weekly limit of each agent that has one, Claude's first.
    pub limits: Vec<AgentLimits>,
    /// The live view is on: a Claude Code session's page has a button to it.
    pub live: bool,
}

/// An agent's weekly limit.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentLimits {
    pub who: Provider,
    /// Its readings and the current window's reset, for the limit chart.
    pub history: Vec<forecast::Sample>,
    pub weekly_reset: Option<i64>,
    /// Its windows, the current one first, as far as it is.
    pub weeks: Vec<forecast::LimitWeek>,
}

/// A list with a line saying what it covers.
#[derive(Clone, Debug, PartialEq)]
pub struct Listing<T> {
    pub title: String,
    pub items: Vec<T>,
}

/// Computed statistics for the page.
#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    Loading,
    Missing,
    Overview(Box<Overview>),
    Session(Box<SessionData>),
    Calls(Box<Listing<CallRow>>),
    Files(Box<Listing<FileRow>>),
    Sessions(Vec<SessionInfo>),
    Projects(Vec<stats::ProjectInfo>),
    Storage(Vec<Storage>),
    /// The latest first.
    Weeks(Vec<Week>),
}

/// What a click asks the app to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Compute the data for this page.
    Load(Page),
    /// Open a folder in Explorer.
    Open(PathBuf),
    /// Show a file in Explorer.
    Reveal(PathBuf),
    /// Save what the page lists as CSV and show the file ([`Export::csv`], on a thread).
    Export(Export),
    /// Put text on the clipboard.
    Copy(String),
    /// Open a session's live view.
    Live(String),
    /// Change which projects are combined, then compute the data for this page.
    Projects(Change, Page),
}

/// What is saved as CSV: the page as it was when its button was clicked. The text is made later,
/// on the thread that writes it: a hundred thousand tool calls take a moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Export {
    page: Page,
    data: std::sync::Arc<Data>,
    search: String,
    order: Order,
    now: i64,
    /// The agents' limits' weeks, when the page lists those.
    limit_weeks: Option<Vec<AgentLimits>>,
}

impl Export {
    /// The file's name and its text; none on a page without a list.
    pub fn csv(&self) -> Option<(String, String)> {
        match &self.limit_weeks {
            Some(limits) => Some(limit_csv(limits, &self.order, self.now)),
            None => export(&self.page, &self.data, &self.search, &self.order, self.now),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Action {
    /// Go to a page, remembering this one for "Back".
    Go(Page),
    /// Go to a navigation entry.
    Nav(Page),
    /// Change a filter or period in place.
    Swap(Page),
    Back,
    Open(PathBuf),
    Reveal(PathBuf),
    /// Save what the page lists as CSV.
    Export,
    ClearSearch,
    Copy(String),
    /// Open a session's live view.
    Live(String),
    /// Tick the project in this folder to be combined, or take that back.
    Pick(String),
    /// Combine the page's project with those ticked.
    Combine,
    /// Make a folder combined with the page's project one of its own again.
    Unlink(String),
    SortSessions(SessionSort),
    SortFiles(FileSort),
    SortProjects(ProjectSort),
    SortWeeks(WeekSort),
    /// The weeks page: Monday to Sunday (false), or the limit's weeks (true).
    WeeksByReset(bool),
    SortLimits(LimitSort),
    CallsOldestFirst(bool),
    /// Show all of a session's agents, or only the first few.
    AllAgents(bool),
    /// Nothing to click; shows a tooltip.
    Hover,
}

/// Tagged with whether it's in the scrolling page rather than the navigation.
type Hit = crate::hits::Hit<Action, bool>;

/// Laid-out clickable areas, areas with tooltips, and the page height.
#[derive(Default)]
struct Layout {
    hits: Vec<Hit>,
    zones: Vec<[f32; 4]>,
    content_h: f32,
}

struct View<'a> {
    m: &'a Model,
    page: &'a Page,
    data: &'a Data,
    period: Period,
    back: bool,
    hover: Option<usize>,
    /// The keyboard's focus, while its ring shows.
    focus: Option<usize>,
    /// Mouse in window DIPs.
    mouse: Option<(f32, f32)>,
    scroll: f32,
    /// What was typed to search the list.
    search: &'a str,
    order: Order,
    /// The projects ticked to be combined, by their folders.
    picked: &'a [String],
    /// What was copied last, so its button can say so.
    copied: Option<&'a str>,
    /// While reading: sessions done, of how many (0 until that's known).
    progress: (u32, u32),
}

/// Longest text the search takes.
const SEARCH_CHARS: usize = 200;

/// Lays out (and with a canvas draws) the window.
fn render<'a>(c: Option<&'a Canvas<'a>>, v: &View) -> Result<Layout> {
    let page_mouse = v.mouse.filter(|&(x, _)| x >= NAV_W).map(|(x, y)| (x, y + v.scroll));
    let ui = Ui {
        c,
        g: gfx::get()?,
        pal: theme::palette(v.m.dark),
        hover: v.hover,
        mouse: page_mouse,
        scroll: v.scroll,
        scrolls: Cell::new(false),
        hits: RefCell::new(Vec::new()),
        zones: RefCell::new(Vec::new()),
        tip: RefCell::new(None),
    };
    nav(&ui, v)?;
    ui.scrolls.set(true);
    if let Some(c) = c {
        c.push_clip(NAV_W, 0.0, WIDTH - NAV_W, view_h());
        c.set_offset(0.0, -v.scroll);
    }
    let bottom = page(&ui, v)?;
    ui.draw_tip()?;
    let content_h = bottom + PAD;
    // The focus's ring: in the page (scrolled, inside it) or in the navigation.
    let focused = v.focus.and_then(|i| ui.hits.borrow().get(i).cloned());
    if let (Some(c), Some(hit)) = (c, focused.as_ref().filter(|h| h.tag)) {
        frame::focus_ring(c, hit, ui.pal.text);
    }
    if let Some(c) = c {
        c.set_offset(0.0, 0.0);
        c.pop_clip();
        if let Some(hit) = focused.as_ref().filter(|h| !h.tag) {
            frame::focus_ring(c, hit, ui.pal.text);
        }
        let view = view_h();
        if content_h > view {
            let track = view - 16.0;
            let thumb = (track * view / content_h).max(40.0);
            let top = 8.0 + (track - thumb) * (v.scroll / (content_h - view)).clamp(0.0, 1.0);
            c.fill_round_rect(WIDTH - 9.0, top, 4.0, thumb, 2.0, ui.pal.text_dim.with_alpha(0.45));
        }
    }
    Ok(Layout { hits: ui.hits.into_inner(), zones: ui.zones.into_inner(), content_h })
}

fn nav(ui: &Ui, v: &View) -> Result<()> {
    let pal = ui.pal;
    let title = ui.text(t("Statistics"), 14.0, true, None)?;
    if let Some(c) = ui.c {
        c.text(&title, PAD, PAD - 4.0, pal.text);
    }
    let nav_w = NAV_W - PAD;
    let item = |y: f32, h: f32, target: Page, name: String, draw: &dyn Fn(&Canvas, f32, f32)| {
        let selected = v.page.under(&target);
        let hovered = ui.hit(PAD / 2.0, y, nav_w, h, Action::Nav(target), name);
        ui.describe(|d| d.state = Some(selected));
        if let Some(c) = ui.c {
            if selected {
                c.fill_round_rect(PAD / 2.0, y, nav_w, h, 5.0, pal.row_hover.with_alpha(1.6));
                c.fill_round_rect(PAD / 2.0, y + h / 2.0 - 8.0, 3.0, 16.0, 1.5, pal.accent);
            } else if hovered {
                c.fill_round_rect(PAD / 2.0, y, nav_w, h, 5.0, pal.row_hover);
            }
            draw(c, y, h);
        }
    };
    let mut y = PAD + 30.0;
    for (glyph, label, target) in [
        (CHART, "Overview", Page::Overview(v.period)),
        (LIST, "All sessions", Page::Sessions { period: Period::All, archived: None }),
        (FOLDER, "Projects", Page::Projects),
        (CALENDAR, "Weeks", Page::Weeks),
        (DRIVE, "Storage", Page::Storage),
    ] {
        let icon = ui.g.glyph(glyph, 16.0)?;
        let name = t(label).to_string();
        let label = ui.text(&name, 13.0, false, None)?;
        item(y, 38.0, target, name, &|c, y, h| {
            c.text(&icon, PAD / 2.0 + 14.0, y + (h - icon.height) / 2.0, pal.text);
            c.text(&label, PAD / 2.0 + 42.0, y + (h - label.height) / 2.0, pal.text);
        });
        y += 40.0;
    }
    y += 12.0;
    if v.m.sessions.is_empty() {
        return Ok(());
    }
    let header = ui.text(t("Active sessions"), 12.0, true, None)?;
    if let Some(c) = ui.c {
        c.text(&header, PAD, y, pal.text_dim);
    }
    y += header.height + 6.0;
    for e in v.m.sessions.iter().take(NAV_SESSIONS) {
        let t = ui.text(&e.title, 13.0, false, Some(nav_w - 40.0))?;
        let s = ui.text(&e.workspace, 11.5, false, Some(nav_w - 40.0 - MARK_W))?;
        let color = pal.status(e.status);
        let who = Provider::of(&e.id);
        let name = format!("{}, {} · {}", e.title, who.name(), e.workspace);
        item(y, 44.0, Page::Session(e.id.clone()), name, &|c, y, _| {
            c.fill_circle(PAD / 2.0 + 18.0, y + 13.0, 3.5, color);
            c.text(&t, PAD / 2.0 + 30.0, y + 5.0, pal.text);
            c.text(&s, PAD / 2.0 + 30.0 + MARK_W, y + 6.0 + t.height, pal.text_dim);
        });
        ui.mark(who, PAD / 2.0 + 30.0, y + 6.0 + t.height + s.height / 2.0)?;
        y += 46.0;
    }
    Ok(())
}

/// Draws the page; returns the y where it ends.
fn page(ui: &Ui, v: &View) -> Result<f32> {
    let mut y = PAD - 6.0;
    if v.back {
        let g = ui.g.glyph(BACK, 11.0)?;
        let t = ui.text(t("Back"), 12.0, false, None)?;
        let w = 10.0 + g.width + 6.0 + t.width + 10.0;
        let hovered = ui.hit(X0 - 10.0, y - 4.0, w, 26.0, Action::Back, crate::i18n::t("Back"));
        if let Some(c) = ui.c {
            if hovered {
                c.fill_round_rect(X0 - 10.0, y - 4.0, w, 26.0, 5.0, ui.pal.row_hover);
            }
            c.text(&g, X0, y + (t.height - g.height) / 2.0 + 1.0, ui.pal.accent);
            c.text(&t, X0 + g.width + 6.0, y, ui.pal.accent);
        }
        y += 28.0;
    }
    let message = |text: &str| -> Result<f32> {
        let t = ui.text(text, 14.0, false, Some(W))?;
        if let Some(c) = ui.c {
            c.text(&t, X0, y + 6.0, ui.pal.text_dim);
        }
        Ok(y + 30.0)
    };
    match (v.page, v.data) {
        // How far it is, once that's known (nothing is counted for the storage page).
        (_, Data::Loading) if v.progress.1 > 0 => {
            let (done, total) = (v.progress.0.min(v.progress.1), v.progress.1);
            let y = message(&f("Reading transcripts… {0} of {1}", &[&done, &total]))?;
            if let Some(c) = ui.c {
                let w = 260.0;
                c.fill_round_rect(X0, y, w, 6.0, 3.0, ui.pal.track);
                c.fill_round_rect(X0, y, (w * done as f32 / total as f32).max(6.0), 6.0, 3.0, ui.pal.accent);
            }
            Ok(y + 20.0)
        }
        (
            Page::Overview(Period::All)
            | Page::Sessions { period: Period::All, .. }
            | Page::Projects
            | Page::Combine { .. }
            | Page::Storage
            | Page::Weeks,
            Data::Loading,
        ) => message(t("Reading all transcripts… the first time takes a few seconds.")),
        (_, Data::Loading) => message(t("Reading transcripts…")),
        (_, Data::Missing) => message(t("No transcript found for this session.")),
        (Page::Overview(p), Data::Overview(o)) => overview_page(ui, v, (*p, None), o, y),
        (Page::Project { path, period }, Data::Overview(o)) => overview_page(ui, v, (*period, Some(path)), o, y),
        (Page::Combine { path }, Data::Projects(l)) => combine::combine_page(ui, v, path, l, y),
        (Page::Projects, Data::Projects(l)) => projects_page(ui, v, l, y),
        (Page::Session(_), Data::Session(d)) => session_page(ui, v, d, y),
        (Page::Calls { session, period, filter }, Data::Calls(l)) => {
            calls_page(ui, v, l, (session.as_ref(), *period), filter, y)
        }
        (Page::Files { .. }, Data::Files(l)) => files_page(ui, v, l, y),
        (Page::Sessions { period, archived }, Data::Sessions(l)) => sessions_page(ui, v, l, (*period, *archived), y),
        (Page::Storage, Data::Storage(s)) => storage_page(ui, s, y),
        (Page::Weeks, Data::Weeks(l)) => weeks_page(ui, v, l, y),
        _ => Ok(y),
    }
}

/// What the page lists, as a file name and CSV text (the core's `export`), in the order and with
/// the search the list shows.
fn export(page: &Page, data: &Data, search: &str, order: &Order, now: i64) -> Option<(String, String)> {
    use trayward_core::export as csv;
    let (kind, text) = match (page, data) {
        (Page::Overview(p), Data::Overview(o)) => (format!("overview-{}", csv::kind_of(p.label())), csv::overview(o)),
        (Page::Calls { filter, .. }, Data::Calls(l)) => {
            let rows: Vec<&CallRow> =
                call_rows(l, filter, search, order).into_iter().filter_map(|i| l.items.get(i)).collect();
            ("tool-calls".to_string(), csv::calls(&rows, &l.title))
        }
        (Page::Files { .. }, Data::Files(l)) => ("files".to_string(), csv::files(&file_rows(l, search, order))),
        (Page::Sessions { archived, .. }, Data::Sessions(l)) => {
            ("sessions".to_string(), csv::sessions(&session_rows(l, *archived, search, order)))
        }
        (Page::Projects, Data::Projects(l)) => ("projects".to_string(), csv::projects(&project_rows(l, order))),
        (Page::Project { path, .. }, Data::Overview(o)) => {
            (format!("project-{}", csv::kind_of(&stats::project_name(path))), csv::models(o))
        }
        (Page::Weeks, Data::Weeks(l)) => ("weeks".to_string(), csv::weeks(&week_rows(l, order))),
        (Page::Storage, Data::Storage(roots)) => ("storage".to_string(), csv::storage(roots)),
        _ => return None,
    };
    Some((csv::file_name(&kind, now), text))
}

pub struct StatsWindow {
    pub hwnd: Option<HWND>,
    pub page: Page,
    period: Period,
    model: Option<Model>,
    data: std::sync::Arc<Data>,
    layout: Layout,
    hover: Option<usize>,
    /// The keyboard's focus: an index into the layout's hits, like `hover`.
    focus: Option<usize>,
    /// The keyboard was used (the focus ring shows) since the last click.
    keyboard: bool,
    /// Another page: the focus goes to its first area once it's laid out.
    reset_focus: bool,
    /// Mouse in window DIPs.
    mouse: Option<(f32, f32)>,
    in_zone: bool,
    scroll: f32,
    /// Where smooth scrolling is heading.
    target: f32,
    /// The pages Back returns to, with where each was scrolled to and what it searched.
    history: Vec<(Page, f32, String)>,
    /// Where to scroll once the page's data has come (Back to a page read again).
    scroll_to: Option<f32>,
    search: String,
    order: Order,
    /// The projects ticked on the page that combines them.
    picked: Vec<String>,
    copied: Option<String>,
    /// How far the thread that reads for the page has got (see `stats::report_to`).
    pub progress: std::sync::Arc<stats::Progress>,
}

/// Timer that animates scrolling.
pub const SCROLL_TIMER: usize = 1;
/// Timer that draws the page again while it's being read, to show how far that is.
pub const LOAD_TIMER: usize = 2;

impl StatsWindow {
    pub fn new() -> StatsWindow {
        StatsWindow {
            hwnd: None,
            page: Page::Overview(Period::Week),
            period: Period::Week,
            model: None,
            data: Data::Loading.into(),
            layout: Layout::default(),
            hover: None,
            focus: None,
            keyboard: false,
            reset_focus: false,
            mouse: None,
            in_zone: false,
            scroll: 0.0,
            target: 0.0,
            history: Vec::new(),
            scroll_to: None,
            search: String::new(),
            order: Order::default(),
            picked: Vec::new(),
            copied: None,
            progress: Default::default(),
        }
    }

    /// The page's data is being read: nothing to show yet but how far that is.
    fn loading(&mut self) {
        self.data = Data::Loading.into();
        new_data();
        // (A new one: what still counts for an earlier page tells its own.)
        self.progress = Default::default();
        if let Some(hwnd) = self.hwnd {
            // SAFETY: our own window; setting the timer again restarts it.
            unsafe { SetTimer(Some(hwnd), LOAD_TIMER, 100, None) };
        }
    }

    fn loaded(&self) {
        if let Some(hwnd) = self.hwnd {
            // SAFETY: our own window; no harm if the timer isn't set.
            let _ = unsafe { KillTimer(Some(hwnd), LOAD_TIMER) };
        }
    }

    pub fn visible(&self) -> bool {
        // SAFETY: plain query on our own window.
        self.hwnd.is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool())
    }

    /// The window's size for `dpi`, at most `max_h` pixels high (the work
    /// area's height); notes how high the content area is then.
    fn window_size(dpi: u32, max_h: i32) -> (i32, i32) {
        let s = dpi as f32 / 96.0;
        let (w, full) = frame::outer_size(WIDTH, HEIGHT, dpi, STYLE);
        let h = full.min(max_h.max(1));
        // The title bar and borders stay; the content gives way.
        let content = ((HEIGHT * s).ceil() as i32 - (full - h)).max(1);
        VIEW_H.store((content as f32 / s).min(HEIGHT).to_bits(), std::sync::atomic::Ordering::Relaxed);
        (w, h)
    }

    /// Whose numbers the open window shows, to count them again.
    pub fn shown(&self) -> Option<Page> {
        self.visible().then(|| self.page.data_key())
    }

    /// The overview page for the period last shown.
    pub fn overview(&self) -> Page {
        Page::Overview(self.period)
    }

    /// Opens the window on `page`, centred on the monitor of `anchor`; the
    /// caller computes the page's data.
    pub fn open(&mut self, model: Model, page: Page, anchor: RECT, dpi: u32) {
        if self.hwnd.is_none() {
            // SAFETY: plain window creation with a registered class.
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    CLASS,
                    w!("Trayward Statistics"),
                    STYLE,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    None,
                    None,
                )
            };
            self.hwnd = hwnd.ok();
        }
        let Some(hwnd) = self.hwnd else { return };
        // SAFETY: our own window; the title is copied.
        let _ = unsafe { SetWindowTextW(hwnd, &HSTRING::from(t("Trayward Statistics"))) };
        let was_visible = self.visible();
        self.history.clear();
        // A search left from last time would stay, unseen, on pages without a search field.
        self.search.clear();
        self.picked.clear();
        self.page = page;
        self.loading();
        // (Closed while a page gone back to was still read: that one's place isn't this one's.)
        (self.scroll, self.target, self.scroll_to) = (0.0, 0.0, None);
        (self.focus, self.keyboard, self.reset_focus) = (None, false, false);
        self.model = None;
        self.set_model(model);
        // SAFETY: Win32 calls on our own window.
        unsafe {
            if !was_visible {
                let work = frame::work_area(&anchor);
                let (w, h) = Self::window_size(dpi, work.bottom - work.top);
                let (x, y) = frame::centred(&work, w, h);
                frame::place(hwnd, (x, y), (w, h));
            }
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
    }

    pub fn close(&mut self) {
        if let Some(hwnd) = self.hwnd {
            // SAFETY: our own window.
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
        self.hover = None;
        (self.focus, self.keyboard, self.reset_focus) = (None, false, false);
        // Lists can be large; they're computed again when the window opens.
        self.data = Data::Loading.into();
        new_data();
        self.loaded();
        self.layout = Layout::default();
    }

    fn view(&self) -> Option<View<'_>> {
        Some(View {
            m: self.model.as_ref()?,
            page: &self.page,
            data: &self.data,
            period: self.period,
            back: !self.history.is_empty(),
            hover: self.hover,
            focus: self.focus.filter(|_| self.keyboard),
            mouse: self.mouse,
            scroll: self.scroll,
            search: &self.search,
            order: self.order,
            picked: &self.picked,
            copied: self.copied.as_deref(),
            progress: {
                use std::sync::atomic::Ordering::Relaxed;
                (self.progress.done.load(Relaxed), self.progress.total.load(Relaxed))
            },
        })
    }

    fn invalidate(&self) {
        if let Some(hwnd) = self.hwnd {
            // SAFETY: our own window.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
        }
    }

    fn relayout(&mut self) {
        let layout = self.view().map(|v| render(None, &View { hover: None, ..v }).unwrap_or_default());
        if let Some(l) = layout {
            let old = std::mem::replace(&mut self.layout, l);
            let max = (self.layout.content_h - view_h()).max(0.0);
            self.scroll = self.scroll.min(max);
            self.target = self.target.min(max);
            let hits = &self.layout.hits;
            self.focus = if self.reset_focus {
                // The first area of the page that shows where it's heading (a page gone
                // back to shows where it was left); none if it has none (Tab starts at the top).
                let target = self.target;
                hits.iter().position(|h| h.tag && h.y >= target && focusable(h))
            } else {
                crate::hits::keep(&old.hits, self.focus, hits, focusable)
            };
            // Until the page's data has come, and it's scrolled to where it goes.
            self.reset_focus &= *self.data == Data::Loading || self.scroll_to.is_some();
        }
        self.update_hover();
        self.invalidate();
    }

    /// The language changed: the title, and the layout (the texts' widths change).
    pub fn retranslate(&mut self) {
        let Some(hwnd) = self.hwnd else { return };
        // SAFETY: our own window; the title is copied.
        let _ = unsafe { SetWindowTextW(hwnd, &HSTRING::from(t("Trayward Statistics"))) };
        if self.visible() {
            self.relayout();
        }
    }

    pub fn set_model(&mut self, model: Model) {
        let Some(hwnd) = self.hwnd else { return };
        if self.model.as_ref() == Some(&model) {
            return;
        }
        frame::set_dark(hwnd, model.dark);
        self.model = Some(model);
        self.relayout();
    }

    /// Shows computed statistics (ignored if they no longer fit the page).
    pub fn set_data(&mut self, key: &Page, data: Data) {
        if *key == self.page.data_key() {
            self.data = data.into();
            new_data();
            self.loaded();
            self.relayout();
            if let Some(to) = self.scroll_to.take() {
                self.scroll_at(to);
            }
        }
    }

    /// Switches to `page`; returns the page to compute if it needs new data.
    fn go(&mut self, page: Page, reload: bool) -> Option<Page> {
        let reload = reload || page.data_key() != self.page.data_key() || *self.data == Data::Loading;
        if let Page::Overview(p) = &page {
            self.period = *p;
        }
        if page.data_key() != self.page.data_key() {
            self.search.clear();
            self.picked.clear();
        }
        self.page = page;
        self.scroll = 0.0;
        self.target = 0.0;
        self.scroll_to = None;
        if reload {
            self.loading();
        }
        self.relayout();
        reload.then(|| self.page.data_key())
    }

    /// Handles a click at client pixel (x, y). The focus goes there, its ring
    /// away (until the keyboard is used again).
    pub fn click(&mut self, x: i32, y: i32) -> Option<Command> {
        if self.keyboard {
            self.keyboard = false;
            self.invalidate();
        }
        let i = self.find(self.dips(x, y)?)?;
        self.focus = Some(i);
        self.click_at(i)
    }

    /// Enter (or Space): what a click on the focused area does, while its ring shows.
    pub fn activate(&mut self) -> Option<Command> {
        let i = self.focus.filter(|_| self.keyboard)?;
        self.click_at(i)
    }

    /// Space: as Enter, unless something is being searched (then it's typed).
    pub fn space(&mut self) -> Option<Command> {
        if self.search.is_empty() && self.keyboard && self.focus.is_some() {
            return self.activate();
        }
        self.type_text(" ");
        None
    }

    /// Moves the keyboard's focus to the next area (or the one before), wrapping
    /// around, and scrolls the page to show it.
    pub fn move_focus(&mut self, step: crate::hits::Step) {
        let to = crate::hits::step(&self.layout.hits, self.focus, step, focusable);
        self.focus_to(to);
    }

    /// A screen reader's Invoke on the `i`th area (`key` says which it was): what a
    /// click on it does, the focus there.
    pub fn invoke(&mut self, i: usize, key: &str) -> Option<Command> {
        self.layout.hits.get(i).filter(|h| a11y::same(&h.action, key))?;
        self.focus = Some(i);
        self.click_at(i)
    }

    /// A screen reader puts the keyboard's focus on the `i`th area (`key` says which it
    /// was), as Tab would.
    pub fn focus_on(&mut self, i: usize, key: &str) {
        if self.layout.hits.get(i).is_some_and(|h| focusable(h) && a11y::same(&h.action, key)) {
            self.focus_to(Some(i));
        }
    }

    /// The keyboard's focus to `to`, the page scrolled to show it.
    fn focus_to(&mut self, to: Option<usize>) {
        self.focus = to;
        self.keyboard = true;
        self.reset_focus = false;
        if let Some(h) = self.focus.and_then(|i| self.layout.hits.get(i)).filter(|h| h.tag) {
            // A little room around it, so its ring shows too.
            let to = crate::hits::reveal(h.y - 12.0, h.h + 24.0, self.target, view_h());
            self.scroll_by(to - self.target);
        }
        self.invalidate();
    }

    /// What a click on the `i`th area does.
    fn click_at(&mut self, i: usize) -> Option<Command> {
        let action = self.layout.hits.get(i)?.action.clone();
        match action {
            Action::Go(p) => {
                self.history.push((self.page.clone(), self.target, self.search.clone()));
                self.reset_focus = true;
                self.go(p, false).map(Command::Load)
            }
            Action::Nav(p) => {
                self.history.clear();
                self.reset_focus = true;
                // Clicking the current entry again reads the transcripts again.
                self.go(p, true).map(Command::Load)
            }
            Action::Swap(p) => self.go(p, false).map(Command::Load),
            Action::Back => self.back(),
            Action::Open(p) => Some(Command::Open(p)),
            Action::Reveal(p) => Some(Command::Reveal(p)),
            Action::Export => {
                let now = self.model.as_ref().map_or(0, |m| m.now);
                let limits = self.model.as_ref().filter(|_| self.page == Page::Weeks && self.order.weeks_by_reset);
                Some(Command::Export(Export {
                    page: self.page.clone(),
                    data: self.data.clone(),
                    search: self.search.clone(),
                    order: self.order,
                    now,
                    limit_weeks: limits.map(|m| m.limits.clone()),
                }))
            }
            Action::SortSessions(s) => {
                let o = &mut self.order;
                // The selected one again turns the direction; titles start A to Z.
                o.sessions_desc = if o.sessions == s { !o.sessions_desc } else { s.most_first() };
                o.sessions = s;
                self.relayout();
                None
            }
            Action::SortFiles(s) => {
                let o = &mut self.order;
                o.files_desc = if o.files == s { !o.files_desc } else { s.most_first() };
                o.files = s;
                self.relayout();
                None
            }
            Action::SortProjects(s) => {
                let o = &mut self.order;
                o.projects_desc = if o.projects == s { !o.projects_desc } else { s.most_first() };
                o.projects = s;
                self.relayout();
                None
            }
            Action::SortWeeks(s) => {
                let o = &mut self.order;
                o.weeks_desc = if o.weeks == s { !o.weeks_desc } else { true };
                o.weeks = s;
                self.relayout();
                None
            }
            Action::WeeksByReset(on) => {
                self.order.weeks_by_reset = on;
                self.relayout();
                None
            }
            Action::SortLimits(s) => {
                let o = &mut self.order;
                o.limits_desc = if o.limits == s { !o.limits_desc } else { true };
                o.limits = s;
                self.relayout();
                None
            }
            Action::CallsOldestFirst(oldest) => {
                self.order.calls_oldest_first = oldest;
                self.relayout();
                None
            }
            Action::AllAgents(all) => {
                self.order.all_agents = all;
                self.relayout();
                None
            }
            Action::Copy(text) => {
                self.copied = Some(text.clone());
                self.relayout();
                Some(Command::Copy(text))
            }
            Action::ClearSearch => {
                self.clear_search();
                None
            }
            Action::Live(id) => Some(Command::Live(id)),
            Action::Pick(path) => {
                match self.picked.iter().position(|p| *p == path) {
                    Some(at) => drop(self.picked.remove(at)),
                    None => self.picked.push(path),
                }
                self.relayout();
                None
            }
            Action::Combine => {
                let Page::Combine { path } = &self.page else { return None };
                let (main, others) = (path.clone(), std::mem::take(&mut self.picked));
                self.change_projects(Change::Combine { main, others })
            }
            Action::Unlink(path) => self.change_projects(Change::Unlink(path)),
            Action::Hover => None,
        }
    }

    /// Changes which projects are combined; the page is counted again with that.
    fn change_projects(&mut self, change: Change) -> Option<Command> {
        let page = self.go(self.page.clone(), true)?;
        Some(Command::Projects(change, page))
    }

    fn searchable(&self) -> bool {
        matches!(self.page, Page::Calls { .. } | Page::Files { .. } | Page::Sessions { .. } | Page::Combine { .. })
    }

    fn set_search(&mut self, text: String) {
        self.search = text;
        self.scroll = 0.0;
        self.target = 0.0;
        self.relayout();
    }

    /// Typing on a list page searches it.
    pub fn type_text(&mut self, text: &str) {
        // The search is one line of this length at most (the clipboard can hold a book,
        // which would be laid out for every frame).
        let room = SEARCH_CHARS.saturating_sub(self.search.chars().count());
        let text: String = text.chars().filter(|c| !c.is_control()).take(room).collect();
        if self.searchable() && !text.is_empty() {
            self.set_search(self.search.clone() + &text);
        }
    }

    /// Backspace: deletes from the search; `false` if there was nothing to delete.
    pub fn backspace(&mut self) -> bool {
        let mut s = self.search.clone();
        if s.pop().is_none() {
            return false;
        }
        self.set_search(s);
        true
    }

    /// Esc: clears the search; `false` if it was empty.
    pub fn clear_search(&mut self) -> bool {
        if self.search.is_empty() {
            return false;
        }
        self.set_search(String::new());
        true
    }

    /// Back to the page before, scrolled and searched as it was left.
    pub fn back(&mut self) -> Option<Command> {
        let (page, scroll, search) = self.history.pop()?;
        let load = self.go(page, false);
        self.search = search;
        // The focus to the first area that shows, once it's scrolled there.
        self.reset_focus = true;
        if load.is_some() {
            // Read again: scrolled there once it has come.
            self.scroll_to = Some(scroll);
            self.relayout();
        } else {
            self.scroll_at(scroll);
        }
        load.map(Command::Load)
    }

    /// Scrolls to `y` DIPs at once (as far as the page goes).
    fn scroll_at(&mut self, y: f32) {
        // Before the layout, which keeps it within the page and puts the focus where it shows.
        (self.scroll, self.target) = (y.max(0.0), y.max(0.0));
        self.relayout();
    }

    /// Scrolls by `dy` DIPs (positive: down), gliding there.
    pub fn scroll_by(&mut self, dy: f32) {
        let max = (self.layout.content_h - view_h()).max(0.0);
        let to = (self.target + dy).clamp(0.0, max);
        if to != self.target {
            self.target = to;
            if let Some(hwnd) = self.hwnd {
                // SAFETY: our own window; the timer calls `tick` until there.
                unsafe { SetTimer(Some(hwnd), SCROLL_TIMER, 15, None) };
            }
        }
    }

    /// One step of smooth scrolling: a third of the way per frame, so it
    /// starts fast and settles softly.
    pub fn tick(&mut self) {
        let left = self.target - self.scroll;
        if left.abs() < 0.75 {
            self.scroll = self.target;
            if let Some(hwnd) = self.hwnd {
                // SAFETY: our own window and timer.
                let _ = unsafe { KillTimer(Some(hwnd), SCROLL_TIMER) };
            }
        } else {
            self.scroll += left * 0.33;
        }
        self.update_hover();
        self.invalidate();
    }

    /// Scrolls by mouse-wheel `delta` (120 per notch, positive: up).
    pub fn wheel(&mut self, delta: i16) {
        self.scroll_by(-f32::from(delta) / 120.0 * WHEEL_STEP);
    }

    pub fn page_height() -> f32 {
        view_h() - 80.0
    }

    fn dips(&self, x: i32, y: i32) -> Option<(f32, f32)> {
        let s = scale_of(self.hwnd?);
        Some((x as f32 / s, y as f32 / s))
    }

    fn find(&self, (x, y): (f32, f32)) -> Option<usize> {
        self.layout.hits.iter().position(|h| {
            let scrolls = h.tag;
            let y = if scrolls { y + self.scroll } else { y };
            let inside_page = !scrolls || x >= NAV_W;
            inside_page && h.contains(x, y)
        })
    }

    fn update_hover(&mut self) {
        self.hover = self.mouse.and_then(|p| self.find(p));
    }

    pub fn set_mouse(&mut self, pos: Option<(i32, i32)>) {
        self.mouse = pos.and_then(|(x, y)| self.dips(x, y));
        let old = self.hover;
        self.update_hover();
        let page_mouse = self.mouse.filter(|&(x, _)| x >= NAV_W).map(|(x, y)| (x, y + self.scroll));
        let in_zone = page_mouse.is_some_and(|(mx, my)| {
            self.layout.zones.iter().any(|z| mx >= z[0] && mx < z[0] + z[2] && my >= z[1] && my < z[1] + z[3])
        });
        if old != self.hover || in_zone || self.in_zone {
            self.invalidate();
        }
        self.in_zone = in_zone;
    }

    /// Whether the mouse is on something clickable.
    pub fn hovering(&self) -> bool {
        self.hover.is_some_and(|i| self.layout.hits.get(i).is_some_and(|h| h.action != Action::Hover))
    }

    /// Handles WM_PAINT.
    pub fn paint(&self, hwnd: HWND) {
        let Some(v) = self.view() else {
            frame::paint_nothing(hwnd);
            return;
        };
        frame::paint(hwnd, scale_of(hwnd), theme::palette(v.m.dark).window, |c| {
            let _ = render(Some(c), &v);
        });
        a11y::publish(hwnd, || self.nodes(scale_of(hwnd)), self.focus);
    }

    /// What screen readers see of the window now, at `scale` pixels per DIP: the page's
    /// areas where it's scrolled to, those scrolled out of view hidden.
    fn nodes(&self, scale: f32) -> Vec<a11y::Node> {
        a11y::nodes(&self.layout.hits, scale, |h| if h.tag { self.scroll } else { 0.0 }, view_h())
    }
}

/// Whether the keyboard's focus goes to `h`: not to what only shows a tooltip.
fn focusable(h: &Hit) -> bool {
    h.action != Action::Hover
}

/// Whether `path` is one Explorer may be shown: a whole path on a drive or in a
/// WSL distribution. Paths come from transcripts (a tool call's file, even one that
/// failed), so anything else is left alone: a relative name or an address would be
/// run or opened by Explorer, and another PC's share would be logged in to just by
/// looking at it.
fn explorable(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    let (Some(Component::Prefix(prefix)), Some(Component::RootDir)) = (parts.next(), parts.next()) else {
        return false;
    };
    match prefix.kind() {
        Prefix::Disk(_) => true,
        Prefix::UNC(server, _) => server.eq_ignore_ascii_case("wsl.localhost") || server.eq_ignore_ascii_case("wsl$"),
        _ => false,
    }
}

/// Opens a folder, or shows a file, in Explorer. Explorer only ever gets a folder
/// that exists (a file it's given, it opens: a program would run), or a file that
/// exists to select in its folder.
pub fn explore(path: &Path, select: bool) {
    if explorable(path) {
        show_in_explorer(path, select);
    }
}

/// [`explore`] for a path of Trayward's own making (a saved list), wherever that is: the
/// Downloads folder can be on another PC's share.
pub fn show_in_explorer(path: &Path, select: bool) {
    use std::os::windows::process::CommandExt;
    let path = path.to_path_buf();
    // On a thread: it looks at the disk (which can be WSL's) and starts a program.
    std::thread::spawn(move || {
        let Some(explorer) = crate::win::system_program("explorer.exe") else { return };
        let mut cmd = std::process::Command::new(explorer);
        if select && path.exists() {
            cmd.raw_arg(format!("/select,\"{}\"", path.display()));
        } else {
            // The file is gone (or was never there): the nearest folder that exists.
            let Some(dir) = trayward_core::lists::nearest_folder(&path) else { return };
            cmd.arg(dir);
        }
        let _ = cmd.spawn();
    });
}

#[cfg(test)]
mod tests {
    use super::lists::{MAX_ROWS, storage_label};
    use super::session::session_tallies;
    use super::ui::{activity_lines, bucket_label, bucket_title, local_path, percent, when};
    use super::weeks::limit_rows;
    use super::*;
    use crate::i18n;
    use crate::stats::{Activity, DAY, HOUR, Part, Turn};
    use trayward_core::lists::matches;
    use trayward_core::stats_text::{agent_rows, counted, setup_rows};

    #[test]
    fn explorer_only_gets_whole_local_paths() {
        for ok in [r"C:\dev\app\src\main.rs", r"d:\", r"\\wsl.localhost\Ubuntu\home\me\app", r"\\wsl$\Ubuntu\home"] {
            assert!(explorable(Path::new(ok)), "{ok}");
        }
        // A program's name, an address, another PC's share, a path without its drive.
        for bad in [
            "calc.exe",
            r"tools\setup.cmd\x",
            "https://example.com/a/x",
            "ms-settings:privacy/x",
            r"\\host\share\setup.exe\x",
            r"\dev\app",
            "C:app",
            "/home/me/app",
            "",
        ] {
            assert!(!explorable(Path::new(bad)), "{bad}");
        }
    }

    #[test]
    fn filters_share_data() {
        let a = Page::Calls { session: Some("s".into()), period: Period::All, filter: Filter::Failed };
        let b = Page::Calls { session: Some("s".into()), period: Period::All, filter: Filter::Tool("Bash".into()) };
        assert_eq!(a.data_key(), b.data_key());
        assert_ne!(a.data_key(), Page::Session("s".into()));
        assert!(a.under(&Page::Session("s".into())));
        assert!(!a.under(&Page::Session("t".into())));
        assert!(Page::Files { session: None, period: Period::Week }.under(&Page::Overview(Period::Today)));
    }

    /// Every agent's limit at once, each with its sign: in the chart's card and the weeks' list,
    /// and the CSV says whose each week is.
    #[test]
    fn shows_every_agents_limit() {
        i18n::set(i18n::Choice::English);
        let mut m = model(false);
        let data = Data::Weeks(Vec::new());
        let order = Order { weeks_by_reset: true, ..Order::default() };
        let height = |m: &Model| exercise(&View { order, ..view(m, &Page::Weeks, &data) }).content_h;
        let both = height(&m);
        let rows = limit_rows(&m.limits, &order);
        assert_eq!(rows.len(), m.limits.iter().map(|l| l.weeks.len()).sum::<usize>());
        assert!(rows.iter().any(|r| r.0 == Provider::Claude) && rows.iter().any(|r| r.0 == Provider::Codex));
        let (name, text) = limit_csv(&m.limits, &order, NOW);
        assert!(name.starts_with("trayward-limit-weeks-"), "{name}");
        assert!(text.contains(",claude\r\n") && text.contains(",codex\r\n"));
        // Claude Code switched off: Codex's alone.
        m.limits.remove(0);
        assert!(height(&m) < both);
        let (name, text) = limit_csv(&m.limits, &order, NOW);
        assert!(name.contains("codex") && !text.contains("agent"));
    }

    #[test]
    fn lists_the_limits_weeks() {
        let l = limit_weeks();
        assert!(l.len() >= 3, "{}", l.len());
        let claude = |weeks: &[forecast::LimitWeek]| {
            vec![AgentLimits { who: Provider::Claude, history: Vec::new(), weekly_reset: None, weeks: weeks.to_vec() }]
        };
        let l = claude(&l);
        let order = Order { weeks_by_reset: true, ..Order::default() };
        // The latest first, the current one at the top.
        let resets: Vec<i64> = limit_rows(&l, &order).iter().map(|(_, w)| w.resets_at).collect();
        assert!(resets.windows(2).all(|p| p[0] > p[1]) && resets[0] > NOW);
        let used = |desc: bool| {
            let order = Order { limits: LimitSort::Used, limits_desc: desc, ..order };
            limit_rows(&l, &order).iter().map(|(_, w)| w.used).collect::<Vec<_>>()
        };
        assert!(used(true).windows(2).all(|p| p[0] >= p[1]));
        assert!(used(false).windows(2).all(|p| p[0] <= p[1]));
        // The CSV: a line per week, each with its seven days.
        let (name, text) = limit_csv(&l, &order, 1_700_000_000);
        // Named as the other lists' files are: once it was the bare `limit-weeks`, written over
        // each time.
        assert_eq!(name, "trayward-limit-weeks-202311142213.csv");
        assert_eq!(text.lines().count(), l[0].weeks.len() + 1);
        assert_eq!(text.lines().next().unwrap_or_default().split(',').count(), 4 + 7 * 3);
    }

    #[test]
    fn keeps_what_was_worked_out_until_the_data_changes() {
        let made = Cell::new(0);
        let make = || {
            made.set(made.get() + 1);
            made.get()
        };
        assert_eq!(*memo_at(7, &("calls", "a"), make), 1);
        assert_eq!(*memo_at(7, &("calls", "a"), make), 1);
        // Another filter, another kind of value, new data: worked out again.
        assert_eq!(*memo_at(7, &("calls", "b"), make), 2);
        assert_eq!(*memo_at(7, &("calls", "a"), || "text"), "text");
        assert_eq!(*memo_at(8, &("calls", "a"), make), 3);
        assert_eq!(made.get(), 3);
        new_data();
        assert_eq!(MEMO.with(|m| m.borrow().1.len()), 0, "released with the data");
    }

    #[test]
    fn searches_fields() {
        assert!(matches("", &["x"]));
        assert!(matches("CARGO", &["git", "cargo build"]));
        assert!(!matches("npm", &["git"]));
    }

    // ---------- every page, laid out and drawn ----------

    use crate::setup::Chars;
    use crate::stats::{
        AgentRun, Call, ModelUse, Project, Prompt, Reply, Size, Stats, Summary, Tokens, TurnRow, Usage,
    };
    use std::sync::Arc;
    use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, HWND_MESSAGE};

    /// Thursday 2026-11-12, 14:30 UTC: "now" for every page, so nothing depends on the clock.
    const NOW: i64 = 1_794_493_800;

    /// Eleven open sessions (more than the navigation lists), the demo's weekly limit readings.
    fn model(dark: bool) -> Model {
        let status = [Status::Working, Status::NeedsInput, Status::Done, Status::Idle];
        Model {
            dark,
            now: NOW,
            sessions: (0..11)
                .map(|i| Entry {
                    id: format!("s{i}"),
                    title: format!("Session {i}"),
                    workspace: if i == 2 { String::new() } else { "shop".into() },
                    status: status[i % 4],
                })
                .collect(),
            limits: vec![
                AgentLimits {
                    who: Provider::Claude,
                    history: crate::demo::history(NOW),
                    weekly_reset: Some(NOW + 2 * DAY + 7 * HOUR),
                    weeks: limit_weeks(),
                },
                AgentLimits {
                    who: Provider::Codex,
                    history: crate::demo::codex_history(NOW),
                    weekly_reset: Some(NOW + 4 * DAY + 2 * HOUR),
                    weeks: limit_weeks().into_iter().take(1).collect(),
                },
            ],
            live: true,
        }
    }

    /// The demo's windows: the current one and the ones its history has.
    fn limit_weeks() -> Vec<forecast::LimitWeek> {
        let history = crate::demo::history(NOW);
        let reset = NOW + 2 * DAY + 7 * HOUR;
        let current = forecast::LimitWeek::of(&forecast::plan(&history, 40.0, reset, NOW));
        forecast::all_limit_weeks(&[], Some(current), &history, NOW, (forecast::Budget::Adaptive, None), &|_| 0)
    }

    /// A day and a bit of work in one project: prompts, replies of two models, reads and
    /// edits (two files of the same name, one file written two ways), commands that fail,
    /// a declined call, commits, agents and web lookups; what it loaded at the start.
    fn transcript() -> Stats {
        let mut s = Stats::default();
        let start = NOW - 30 * HOUR;
        s.cwd = Some(r"C:\dev\shop".into());
        s.title = Some("Checkout: card payments".into());
        s.models = vec!["claude-opus-5-5".into(), "claude-haiku-4-5-20251001".into()];
        s.first_at = Some(start);
        s.last_at = Some(NOW - 600);
        let files = [
            r"C:\dev\shop\src\ui\mod.rs",
            r"C:\dev\shop\src\core\mod.rs",
            r"C:\dev\shop\src\cart.rs",
            "c:/dev/shop/src/cart.rs",
        ];
        let call = |at: i64, tool: &str, detail: &str| Call {
            at,
            tool: tool.into(),
            detail: detail.into(),
            ..Default::default()
        };
        for i in 0..40i64 {
            let at = start + i * 45 * 60;
            s.prompts.push(Prompt { at, text: format!("Prompt {i}: make the cart's total right") });
            for (k, after) in [60, 300, 900 + i * 20].into_iter().enumerate() {
                let tokens = Tokens {
                    input: 5,
                    cache_read: 20_000 + i as u64 * 3_000,
                    cache_write: 1_500,
                    output: 400 + 50 * k as u64,
                    thinking: 100,
                    ..Default::default()
                };
                s.replies.push(Reply { at: at + after, model: Some((k % 2) as u16), tokens, web: u32::from(k == 2) });
            }
            let file = files[(i % 4) as usize];
            s.calls.push(Call { path: Some(file.into()), ..call(at + 120, "Read", "src/cart.rs") });
            s.calls.push(Call {
                path: Some(file.into()),
                added: 12,
                removed: 3,
                ..call(at + 200, "Edit", "src/cart.rs")
            });
            let error = (i % 3 == 0).then(|| "error[E0308]: mismatched types ↵ Exit code 101".to_string());
            s.calls.push(Call { error, ..call(at + 400, "Bash", "cd shop && cargo test") });
            if i % 8 == 0 {
                s.calls.push(call(at + 500, "Bash", "git commit -m \"Fix the total\""));
                s.calls.push(call(at + 510, "Agent", "Find where the totals are computed"));
                s.calls.push(call(at + 520, "WebFetch", "https://example.com/docs"));
                let declined = Some("The user doesn't want to proceed with this tool use.".to_string());
                s.calls.push(Call { error: declined, ..call(at + 530, "Bash", "rm -rf target") });
                let failed = Some("File has not been read yet.".to_string());
                s.calls.push(Call {
                    path: Some(files[0].into()),
                    error: failed,
                    ..call(at + 540, "Write", "src/ui/mod.rs")
                });
            }
        }
        s.compactions = vec![start + 10 * HOUR, start + 20 * HOUR];
        s.setup.known = true;
        s.setup.skills = 4;
        s.setup.mcp_servers = 2;
        s.setup.mcp_tools = 15;
        s.setup.agents = 3;
        s.setup.instruction_files = 2;
        s.setup.memory = true;
        s.setup.chars =
            Chars { system: 40_000, skills: 6_000, mcp: 9_000, agents: 2_000, instructions: 8_000, memory: 1_200 };
        s
    }

    /// `n` subagents: of three types, some running, one without times or model.
    fn agent_runs(n: usize) -> Vec<AgentRun> {
        (0..n)
            .map(|i| AgentRun {
                description: format!("Agent task {i}"),
                kind: ["Explore", "fork", ""][i % 3].into(),
                running: i % 4 == 1,
                first_at: (i != 2).then_some(NOW - HOUR + i as i64 * 60),
                last_at: (i != 2).then_some(NOW - 600),
                model: (i % 2 == 0).then(|| "Opus 5.5".to_string()),
                output: 900 * i as u64,
                context: 40_000,
                tool_calls: 7,
                errors: (i % 3) as u32,
                cost: 0.12,
            })
            .collect()
    }

    fn models_used() -> Vec<ModelUse> {
        vec![
            ModelUse { name: "Opus 5.5".into(), output: 90_000, input: 3_000_000, replies: 80, cost: 12.5 },
            ModelUse { name: "Haiku 4.5".into(), output: 9_000, input: 400_000, replies: 40, cost: 0.4 },
        ]
    }

    /// A session's page data, with `agents` subagents.
    fn session(id: &str, agents: usize) -> SessionData {
        let stats = transcript();
        let mut summary = stats.summary(i64::MIN, i64::MAX);
        summary.agent_output = 54_000;
        summary.agent_cost = 1.25;
        let dir = PathBuf::from(r"C:\nowhere\.claude\projects\C--dev-shop");
        let usage = |part: Part, path: PathBuf, bytes: u64, is_dir: bool| Usage {
            label: part.english().into(),
            path,
            size: Size { bytes, files: bytes / 4000 + 1 },
            dir: is_dir,
            part: Some(part),
        };
        SessionData {
            id: id.into(),
            distro: None,
            transcript: dir.join(format!("{id}.jsonl")),
            kept: false,
            context: stats.replies.iter().map(|r| (r.at, r.tokens.context())).collect(),
            storage: vec![
                usage(Part::Transcript, dir.join(format!("{id}.jsonl")), 2_400_000, false),
                usage(Part::SubagentTranscripts, dir.join(id).join("subagents"), 800_000, true),
                usage(Part::FileHistory, dir.join("file-history"), 40_000, true),
            ],
            memory_files: Some(3),
            agents: agent_runs(agents),
            models: models_used(),
            stats: Arc::new(stats),
            summary,
        }
    }

    /// `n` past sessions: in three projects (one Copilot's), some in WSL, archived, kept,
    /// without times or size, with failures.
    fn session_list(n: usize) -> Vec<SessionInfo> {
        (0..n)
            .map(|i| SessionInfo {
                id: format!("s{i}"),
                title: format!("Session {i} about the cart"),
                project: ["shop", "infra", "docs · Copilot"][i % 3].into(),
                path: format!(r"C:\dev\{}", ["shop", "infra", "docs"][i % 3]),
                distro: (i % 4 == 3).then(|| "Ubuntu".to_string()),
                first_at: (i != 5).then_some(NOW - (i as i64 + 2) * DAY),
                last_at: (i != 5).then_some(NOW - i as i64 * HOUR),
                prompts: 3 * i as u32 + 1,
                output: 10_000 * i as u64,
                errors: (i % 3) as u32,
                cost: 0.5 * i as f64,
                size: Size { bytes: if i % 2 == 0 { 1_000_000 * i as u64 } else { 0 }, files: 2 },
                archived: i % 3 == 1,
                kept: i == 7,
            })
            .collect()
    }

    /// All sessions in `period`, with the period before to compare with: some numbers more,
    /// some less, one the same.
    fn overview(period: Period) -> Overview {
        let t = transcript();
        let mut summary = t.summary(i64::MIN, i64::MAX);
        summary.agent_output = 54_000;
        let previous = Summary {
            prompts: summary.prompts,
            replies: summary.replies / 2,
            tool_calls: summary.tool_calls * 3,
            turns: vec![60, 120],
            ..Default::default()
        };
        let (bucket, n) = match period {
            Period::Today => (HOUR, 15),
            Period::Week => (DAY, 7),
            Period::Month => (DAY, 30),
            Period::All => (7 * DAY, 20),
        };
        let from = NOW - (n - 2) * bucket;
        let buckets = (0..n)
            .map(|i| {
                let a = Activity {
                    prompts: (i % 5) as u32,
                    replies: (i % 7) as u32,
                    output: 1_000 * (i % 4) as u64,
                    agent_output: if i % 2 == 0 { 500 } else { 0 },
                    tool_calls: i as u32,
                    errors: (i % 2) as u32,
                    cost: 0.1 * i as f64,
                };
                (from + i * bucket, a)
            })
            .collect();
        let heat = (0..7)
            .map(|d| {
                let mut row = [0u32; 24];
                for (h, v) in row.iter_mut().enumerate().skip(8).take(12) {
                    *v = ((d + h) % 5) as u32;
                }
                row[7] = 1;
                row
            })
            .collect();
        let named = |names: &[&str]| -> Vec<(String, u32)> {
            names.iter().enumerate().map(|(i, n)| (n.to_string(), 100 / (i as u32 + 1))).collect()
        };
        let turn = |i: i64| Turn { at: NOW - i * HOUR, secs: 3000 - i * 400, prompt: format!("Prompt {i}") };
        Overview {
            from,
            to: NOW + 1,
            sessions: 12,
            summary,
            combined: Vec::new(),
            active_hours: 31,
            first_at: Some(from + bucket),
            bucket,
            buckets,
            heat,
            projects: (0..10)
                .map(|i| Project {
                    name: format!("project-{i}"),
                    path: format!(r"C:\dev\project-{i}"),
                    output: 100_000 / (i + 1),
                    sessions: i as u32 + 1,
                })
                .collect(),
            tools: named(&["Read", "Edit", "Bash", "Grep", "Glob", "Write", "Agent", "WebFetch", "WebSearch", "Task"]),
            models: models_used(),
            commands: named(&["git", "cargo", "npm", "python", "rg", "ls", "cd", "node", "gh"]),
            agents: [crate::provider::Provider::Claude, crate::provider::Provider::Codex]
                .map(|agent| stats::AgentUse {
                    agent,
                    sessions: 6,
                    prompts: 40,
                    output: 90_000,
                    cost: 2.5,
                    working: 3600,
                })
                .into(),
            top: session_list(5),
            longest: (0..4)
                .map(|i| TurnRow { id: format!("s{i}"), title: format!("Session {i}"), turn: turn(i) })
                .collect(),
            failures: stats::failures(t.calls.iter()),
            previous: Some(previous),
            starts: (0..12).map(|i| (NOW - (12 - i) * DAY, 20_000 + i as u64 * 1_000)).collect(),
            setup: Some((t.setup.clone(), 51_000)),
            memory_files: Some(6),
        }
    }

    fn files() -> Listing<FileRow> {
        let mut items = stats::session_files(&transcript(), None);
        items.push(FileRow {
            path: "/home/me/shop/README.md".into(),
            reads: 2,
            last_at: NOW - 8 * DAY,
            distro: Some("Ubuntu".into()),
            ..Default::default()
        });
        Listing { title: "Last 7 days".into(), items }
    }

    /// The transcript's calls, newest first; with their session for a list of all sessions'.
    fn calls(of_all: bool) -> Listing<CallRow> {
        let session = of_all.then(|| ("s1".to_string(), "Checkout: card payments".to_string()));
        let items =
            transcript().calls.into_iter().rev().map(|call| CallRow { call, session: session.clone() }).collect();
        Listing { title: "Checkout: card payments".into(), items }
    }

    /// Two config folders: one with more entries and projects than the page lists, one empty.
    fn storage() -> Vec<Storage> {
        let root = PathBuf::from(r"C:\nowhere\.claude");
        let usage = |label: &str, bytes: u64, dir: bool| Usage {
            label: label.into(),
            path: root.join(label),
            size: Size { bytes, files: bytes / 1000 + 1 },
            dir,
            part: None,
        };
        let names = [
            "projects",
            "file-history",
            "shell-snapshots",
            "session-env",
            "plugins",
            "skills",
            "todos",
            "plans",
            "cache",
            "backups",
            "debug",
            "statsig",
            "ide",
            "sessions",
            "history.jsonl",
            "settings.json",
            "something-else",
        ];
        vec![
            Storage {
                label: "Windows".into(),
                dir: root.clone(),
                total: Size { bytes: 9_000_000, files: 900 },
                entries: names
                    .iter()
                    .enumerate()
                    .map(|(i, n)| usage(n, 4_000_000 / (i as u64 + 1), !n.contains('.')))
                    .collect(),
                projects: (0..14).map(|i| usage(&format!("C--dev-p{i}"), 1_000_000 / (i + 1), true)).collect(),
            },
            Storage {
                label: "WSL Ubuntu".into(),
                dir: PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\.claude"),
                total: Size::default(),
                entries: vec![usage("projects", 0, true)],
                projects: Vec::new(),
            },
        ]
    }

    /// Sixty weeks back from this one (into last year), one without tokens.
    fn weeks() -> Vec<Week> {
        let this = crate::alerts::week_of(NOW, &crate::timefmt::offsets());
        (0..60i64)
            .map(|i| Week {
                start: this - i * 7 * DAY,
                sessions: (i % 3) as u32,
                prompts: 10 * i as u32,
                tokens: if i == 4 { 0 } else { 50_000 * (i as u64 % 7 + 1) },
                cost: 1.5,
                working: 3 * HOUR,
                agents: trayward_core::alerts::AgentWeek::of(&[
                    stats::AgentUse {
                        agent: Provider::Claude,
                        sessions: 3,
                        prompts: 20,
                        output: 900_000,
                        cost: 12.5,
                        working: 3600,
                    },
                    stats::AgentUse {
                        agent: Provider::Codex,
                        sessions: 2,
                        prompts: 9,
                        output: 300_000,
                        cost: 3.0,
                        working: 3600,
                    },
                ]),
            })
            .collect()
    }

    /// Every page with its data, as the app computes it.
    fn pages() -> Vec<(Page, Data)> {
        let mut pages: Vec<(Page, Data)> =
            Period::ALL.iter().map(|&p| (Page::Overview(p), Data::Overview(Box::new(overview(p))))).collect();
        let project = Page::Project { path: "shop".into(), period: Period::Month };
        pages.extend([
            (project, Data::Overview(Box::new(overview(Period::Month)))),
            (Page::Session("s1".into()), Data::Session(Box::new(session("s1", 14)))),
            (Page::Session("s2".into()), Data::Session(Box::new(session("s2", 3)))),
            (
                Page::Calls { session: None, period: Period::Week, filter: Filter::All },
                Data::Calls(Box::new(calls(true))),
            ),
            (
                Page::Calls { session: Some("s1".into()), period: Period::All, filter: Filter::Failed },
                Data::Calls(Box::new(calls(false))),
            ),
            (Page::Files { session: None, period: Period::Week }, Data::Files(Box::new(files()))),
            (Page::Sessions { period: Period::All, archived: None }, Data::Sessions(session_list(12))),
            (Page::Sessions { period: Period::All, archived: Some(true) }, Data::Sessions(session_list(12))),
            (Page::Projects, Data::Projects(stats::projects(&session_list(12)))),
            (Page::Storage, Data::Storage(storage())),
            (Page::Weeks, Data::Weeks(weeks())),
        ]);
        pages
    }

    /// A view of `page` with `data`: at the top, nothing hovered.
    fn view<'a>(m: &'a Model, page: &'a Page, data: &'a Data) -> View<'a> {
        View {
            m,
            page,
            data,
            period: Period::Week,
            back: false,
            hover: None,
            focus: None,
            mouse: None,
            scroll: 0.0,
            search: "",
            order: Order::default(),
            picked: &[],
            copied: None,
            progress: (0, 0),
        }
    }

    /// Draws `views` one over the other into a frame in memory at `scale`; whether anything was drawn.
    /// Draws `views` at `scale`; whether anything was drawn. Each is laid out too: the
    /// layout and the drawing must have the same clickable areas, in the same order
    /// (`hits`: a hover found in one frame is highlighted in the next).
    fn draw_at(views: &[View], scale: f32) -> bool {
        let (w, h) = ((WIDTH * scale) as i32, (HEIGHT * scale) as i32);
        let mut drawn = Vec::new();
        let pixels = gfx::testing::offscreen(w, h, 96.0 * scale, |c| {
            drawn = views.iter().map(|v| render(Some(c), v)).collect();
        })
        .unwrap();
        let areas = |l: &Layout| l.hits.iter().map(|h| (h.action.clone(), [h.x, h.y, h.w, h.h])).collect::<Vec<_>>();
        for (v, drawn) in views.iter().zip(drawn) {
            let (drawn, laid_out) = (drawn.unwrap(), render(None, v).unwrap());
            assert_eq!(areas(&drawn), areas(&laid_out), "{:?} at {}", v.page, v.scroll);
            assert_eq!(drawn.content_h, laid_out.content_h, "{:?}", v.page);
        }
        gfx::testing::drew(&pixels)
    }

    /// `v` as one sees it: laid out, then drawn from the top to the bottom, with each
    /// clickable area and each chart under the mouse. Returns the layout.
    fn exercise(v: &View) -> Layout {
        let layout = render(None, v).unwrap();
        // Screen readers have a name for each area.
        let unnamed: Vec<_> = a11y::nodes(&layout.hits, 1.0, |_| 0.0, view_h())
            .into_iter()
            .filter(|n| n.desc.name.trim().is_empty())
            .map(|n| n.key)
            .collect();
        assert!(unnamed.is_empty(), "{:?}: no name for {unnamed:?}", v.page);
        let max = (layout.content_h - view_h()).max(0.0);
        let near = |y: f32| (y - 120.0).clamp(0.0, max);
        let mut views = Vec::new();
        let mut scroll = 0.0;
        loop {
            views.push(View { scroll, ..*v });
            if scroll >= max {
                break;
            }
            scroll = (scroll + view_h() * 0.75).min(max);
        }
        for (i, h) in layout.hits.iter().enumerate() {
            let scroll = if h.tag { near(h.y) } else { 0.0 };
            let mouse = Some((h.x + h.w / 2.0, h.y + h.h / 2.0 - scroll));
            // Hovered, and with the keyboard's focus (its ring drawn).
            views.push(View { hover: Some(i), focus: Some(i), mouse, scroll, ..*v });
        }
        for z in &layout.zones {
            let scroll = near(z[1]);
            for (fx, fy) in [(0.02, 0.1), (0.5, 0.5), (0.98, 0.9), (0.3, 0.95)] {
                let mouse = (z[0] + z[2] * fx, z[1] + z[3] * fy - scroll);
                views.push(View { mouse: Some(mouse), scroll, ..*v });
            }
        }
        assert!(draw_at(&views, 1.0), "{:?}: nothing drawn", v.page);
        gfx::take_cut();
        layout
    }

    fn has(layout: &Layout, action: &Action) -> bool {
        layout.hits.iter().any(|h| h.action == *action)
    }

    fn count(layout: &Layout, pick: impl Fn(&Action) -> bool) -> usize {
        layout.hits.iter().filter(|h| pick(&h.action)).count()
    }

    #[test]
    fn every_page_is_laid_out_and_drawn_in_both_themes() {
        i18n::set(i18n::Choice::English);
        for dark in [false, true] {
            let m = model(dark);
            for (page, data) in pages() {
                let v = view(&m, &page, &data);
                // Light: every area hovered; dark: from the top to the bottom.
                let layout = if dark {
                    let layout = render(None, &v).unwrap();
                    let bottom = View { scroll: (layout.content_h - view_h()).max(0.0), ..v };
                    assert!(draw_at(&[View { back: true, ..v }, bottom], 1.0));
                    layout
                } else {
                    exercise(&v)
                };
                // The navigation: five pages and the first nine open sessions.
                let nav = count(&layout, |a| matches!(a, Action::Nav(_)));
                assert_eq!(nav, 5 + NAV_SESSIONS, "{page:?}");
                assert!(layout.content_h > 200.0, "{page:?}");
                // Every list and overview but a session's can be saved as CSV.
                let csv = !matches!(page, Page::Session(_));
                assert_eq!(has(&layout, &Action::Export), csv, "{page:?}");
            }
        }
        gfx::take_cut();
    }

    #[test]
    fn the_overview_links_to_its_lists() {
        i18n::set(i18n::Choice::English);
        let m = model(false);
        let page = Page::Overview(Period::Month);
        let data = Data::Overview(Box::new(overview(Period::Month)));
        let layout = render(None, &view(&m, &page, &data)).unwrap();
        for p in Period::ALL {
            assert!(has(&layout, &Action::Swap(Page::Overview(p))), "{p:?}");
        }
        let calls = |filter| Action::Go(Page::Calls { session: None, period: Period::Month, filter });
        for action in [
            calls(Filter::All),
            calls(Filter::Failed),
            calls(Filter::Tool("Grep".into())),
            Action::Go(Page::Files { session: None, period: Period::Month }),
            Action::Go(Page::Sessions { period: Period::Month, archived: None }),
            Action::Go(Page::Sessions { period: Period::All, archived: None }),
            Action::Go(Page::Project { path: r"C:\dev\project-0".into(), period: Period::Month }),
            Action::Go(Page::Session("s0".into())),
        ] {
            assert!(has(&layout, &action), "{action:?}");
        }
        // The projects card lists eight of ten; the tiles that explain themselves can be hovered.
        assert_eq!(count(&layout, |a| matches!(a, Action::Go(Page::Project { .. }))), 8);
        assert!(count(&layout, |a| *a == Action::Hover) >= 8);
        // The charts follow the mouse: tokens per day, both agents' weekly limits, starting context,
        // the heatmap.
        assert_eq!(layout.zones.len(), 5);

        // A project's page doesn't link to all sessions' lists; its sessions lead to theirs.
        let page = Page::Project { path: "shop".into(), period: Period::Month };
        let layout = render(None, &view(&m, &page, &data)).unwrap();
        assert!(!has(&layout, &calls(Filter::All)));
        assert!(has(&layout, &Action::Swap(Page::Project { path: "shop".into(), period: Period::Today })));
        assert!(has(&layout, &Action::Go(Page::Session("s0".into()))));
        assert_eq!(layout.zones.len(), 3, "no weekly limit on a project's page");
    }

    #[test]
    fn an_empty_period_says_so() {
        i18n::set(i18n::Choice::English);
        let mut m = model(false);
        m.limits.clear();
        m.sessions.clear();
        for page in [Page::Overview(Period::All), Page::Project { path: "shop".into(), period: Period::Week }] {
            let data = Data::Overview(Box::new(Overview { bucket: DAY, heat: vec![[0; 24]; 7], ..Default::default() }));
            let layout = exercise(&view(&m, &page, &data));
            // No sessions open: only the pages in the navigation.
            assert_eq!(count(&layout, |a| matches!(a, Action::Nav(_))), 5);
            assert!(!has(&layout, &Action::Go(Page::Session("s0".into()))));
        }
        // Lists with nothing in them, and nothing found.
        for (page, data, search) in [
            (Page::Sessions { period: Period::All, archived: None }, Data::Sessions(Vec::new()), ""),
            (
                Page::Sessions { period: Period::All, archived: None },
                Data::Sessions(session_list(4)),
                "no such session",
            ),
            (Page::Projects, Data::Projects(Vec::new()), ""),
            (Page::Weeks, Data::Weeks(Vec::new()), ""),
            (Page::Storage, Data::Storage(Vec::new()), ""),
            (
                Page::Files { session: None, period: Period::Today },
                Data::Files(Box::new(Listing { title: "Today".into(), items: Vec::new() })),
                "",
            ),
            (
                Page::Calls { session: None, period: Period::Today, filter: Filter::All },
                Data::Calls(Box::new(Listing { title: "Today".into(), items: Vec::new() })),
                "",
            ),
        ] {
            let layout = exercise(&View { search, ..view(&m, &page, &data) });
            assert!(layout.content_h < view_h(), "{page:?}");
            assert_eq!(has(&layout, &Action::ClearSearch), !search.is_empty());
        }
    }

    #[test]
    fn says_how_far_reading_is() {
        i18n::set(i18n::Choice::English);
        let m = model(true);
        for (page, data, progress) in [
            (Page::Overview(Period::All), Data::Loading, (3, 10)),
            (Page::Overview(Period::All), Data::Loading, (12, 10)),
            (Page::Overview(Period::All), Data::Loading, (0, 0)),
            (Page::Storage, Data::Loading, (0, 0)),
            (Page::Session("s1".into()), Data::Loading, (0, 0)),
            (Page::Session("s1".into()), Data::Missing, (0, 0)),
            // Data of another page: nothing but the navigation.
            (Page::Weeks, Data::Projects(Vec::new()), (0, 0)),
        ] {
            let v = View { progress, back: true, ..view(&m, &page, &data) };
            let layout = render(None, &v).unwrap();
            assert!(layout.content_h < 150.0, "{page:?}");
            assert!(has(&layout, &Action::Back));
            assert!(draw_at(&[v], 1.0));
        }
    }

    #[test]
    fn a_session_page_has_its_folders_and_the_command_that_resumes_it() {
        i18n::set(i18n::Choice::English);
        let m = model(false);
        let page = Page::Session("s1".into());
        let layout_of = |d: SessionData, order: Order, copied: Option<&str>| {
            let data = Data::Session(Box::new(d));
            let layout = render(None, &View { order, copied, ..view(&m, &page, &data) }).unwrap();
            assert!(draw_at(&[View { order, copied, ..view(&m, &page, &data) }], 1.0));
            layout
        };
        let resume = r"cd C:\dev\shop; claude --resume s1";
        let layout = layout_of(session("s1", 14), Order::default(), None);
        assert!(has(&layout, &Action::Copy(resume.into())));
        assert!(has(&layout, &Action::Open(PathBuf::from(r"C:\dev\shop"))));
        assert!(has(&layout, &Action::Open(PathBuf::from(r"C:\nowhere\.claude\projects\C--dev-shop"))));
        assert!(has(&layout, &Action::Reveal(PathBuf::from(r"C:\nowhere\.claude\projects\C--dev-shop\s1.jsonl"))));
        // Its live view, while that's on.
        assert!(has(&layout, &Action::Live("s1".into())));
        let off = Model { live: false, ..m.clone() };
        let data = Data::Session(Box::new(session("s1", 14)));
        let without = render(None, &view(&off, &page, &data)).unwrap();
        assert_eq!(count(&without, |a| matches!(a, Action::Live(_))), 0);
        // A session that doesn't run any more: nothing to watch.
        let ended = layout_of(session("ended", 0), Order::default(), None);
        assert_eq!(count(&ended, |a| matches!(a, Action::Live(_))), 0);
        // Files it changed, by the names that tell them apart; the failed write changed nothing.
        assert!(has(&layout, &Action::Reveal(PathBuf::from(r"C:\dev\shop\src\cart.rs"))));
        assert!(has(&layout, &Action::Reveal(PathBuf::from(r"C:\dev\shop\src\ui\mod.rs"))));
        // Twelve of fourteen agents: the link and the line under them show the rest.
        assert_eq!(count(&layout, |a| *a == Action::AllAgents(true)), 2);
        let all = layout_of(session("s1", 14), Order { all_agents: true, ..Order::default() }, Some(resume));
        assert_eq!(count(&all, |a| *a == Action::AllAgents(false)), 1);
        assert!(all.content_h > layout.content_h);
        assert!(has(&all, &Action::Copy(resume.into())), "copied, the button stays");

        // In WSL: a Linux path, quoted for its shell; Copilot's sessions resume with copilot.
        let mut d = session("copilot:abc", 0);
        d.distro = Some("Ubuntu".into());
        let mut s = transcript();
        s.cwd = Some("/home/me/my shop".into());
        s.title = None;
        s.models = vec!["gpt-5".into()];
        s.setup = Default::default();
        d.stats = Arc::new(s);
        d.models.clear();
        d.memory_files = None;
        d.summary.agent_output = 0;
        let layout = layout_of(d, Order::default(), None);
        assert!(has(&layout, &Action::Copy("cd '/home/me/my shop'; copilot --resume abc".into())));
        assert!(has(&layout, &Action::Open(PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\my shop"))));
        assert_eq!(count(&layout, |a| matches!(a, Action::AllAgents(_))), 0);
        assert_eq!(count(&layout, |a| matches!(a, Action::Live(_))), 0, "no live view of Copilot's");

        // Kept statistics: its transcript is gone, so it can't be resumed or shown.
        let mut d = session("s2", 0);
        d.kept = true;
        let mut s = Stats::default();
        s.cwd = Some(r"C:\dev\shop".into());
        d.stats = Arc::new(s);
        d.context.clear();
        d.storage.clear();
        let layout = layout_of(d, Order::default(), None);
        assert_eq!(count(&layout, |a| matches!(a, Action::Copy(_))), 0);
        assert_eq!(count(&layout, |a| matches!(a, Action::Open(_))), 1, "only the project's folder");
        assert_eq!(count(&layout, |a| matches!(a, Action::Live(_))), 0);
    }

    #[test]
    fn the_lists_filter_sort_and_search() {
        i18n::set(i18n::Choice::English);
        let m = model(false);
        let rows = |page: &Page, data: &Data, search: &str, order: Order, pick: &dyn Fn(&Action) -> bool| {
            let layout = render(None, &View { search, order, ..view(&m, page, data) }).unwrap();
            count(&layout, pick)
        };
        let order = Order::default();
        // All sessions, the archived ones, a search; every sort.
        let sessions = Data::Sessions(session_list(12));
        let row = |a: &Action| matches!(a, Action::Go(Page::Session(_)));
        assert_eq!(rows(&Page::Sessions { period: Period::All, archived: None }, &sessions, "", order, &row), 12);
        assert_eq!(rows(&Page::Sessions { period: Period::All, archived: Some(true) }, &sessions, "", order, &row), 4);
        assert_eq!(rows(&Page::Sessions { period: Period::All, archived: Some(false) }, &sessions, "", order, &row), 8);
        assert_eq!(rows(&Page::Sessions { period: Period::All, archived: None }, &sessions, "UBUNTU", order, &row), 3);
        for &s in SessionSort::ORDERS {
            for desc in [true, false] {
                let order = Order { sessions: s, sessions_desc: desc, ..order };
                assert_eq!(
                    rows(&Page::Sessions { period: Period::All, archived: None }, &sessions, "", order, &row),
                    12
                );
            }
        }
        // Files: every sort, a search.
        let data = Data::Files(Box::new(files()));
        let page = Page::Files { session: None, period: Period::Week };
        let file = |a: &Action| matches!(a, Action::Reveal(_));
        let all = rows(&page, &data, "", order, &file);
        assert_eq!(all, 5, "four paths of the transcript (one file written two ways) and one in WSL");
        assert_eq!(rows(&page, &data, "readme", order, &file), 1);
        for &s in FileSort::ORDERS {
            let order = Order { files: s, files_desc: s != FileSort::Name, ..order };
            assert_eq!(rows(&page, &data, "", order, &file), all);
            exercise(&View { order, ..view(&m, &page, &data) });
        }
        // Projects: every sort.
        let data = Data::Projects(stats::projects(&session_list(12)));
        let project = |a: &Action| matches!(a, Action::Go(Page::Project { .. }));
        for &s in ProjectSort::ORDERS {
            assert_eq!(rows(&Page::Projects, &data, "", Order { projects: s, ..order }, &project), 3);
        }
        // The limit's weeks: every sort, each way.
        for &s in LimitSort::ORDERS {
            for desc in [true, false] {
                let order = Order { weeks_by_reset: true, limits: s, limits_desc: desc, ..order };
                exercise(&View { order, ..view(&m, &Page::Weeks, &Data::Weeks(weeks())) });
            }
        }
        // Weeks: every sort, each way.
        for &s in WeekSort::ORDERS {
            for desc in [true, false] {
                exercise(&View {
                    order: Order { weeks: s, weeks_desc: desc, ..order },
                    ..view(&m, &Page::Weeks, &Data::Weeks(weeks()))
                });
            }
        }
        // Tool calls: by tool, failed, one kind of failure, a search, oldest first.
        let data = Data::Calls(Box::new(calls(true)));
        let page = |filter| Page::Calls { session: None, period: Period::Week, filter };
        let call = |a: &Action| matches!(a, Action::Go(Page::Session(_)));
        let all = rows(&page(Filter::All), &data, "", order, &call);
        assert_eq!(all, transcript().calls.len());
        assert_eq!(rows(&page(Filter::Tool("Read".into())), &data, "", order, &call), 40);
        assert_eq!(rows(&page(Filter::Failed), &data, "", order, &call), 14 + 5);
        let oldest = Order { calls_oldest_first: true, ..order };
        assert_eq!(rows(&page(Filter::All), &data, "git commit", oldest, &call), 5);
        let failures = stats::failures(transcript().calls.iter());
        let sig = failures.first().map(|f| f.signature.clone()).unwrap();
        assert_eq!(rows(&page(Filter::Error(sig.clone())), &data, "", order, &call), 14);
        let layout = exercise(&view(&m, &page(Filter::Error(sig.clone())), &data));
        // The selected kind of failure, clicked again, lists all failures again.
        assert!(has(&layout, &Action::Swap(page(Filter::Failed))));
        exercise(&View { search: "cargo", order: oldest, ..view(&m, &page(Filter::Failed), &data) });
        // A session's calls: no session to open, each call explained on hover.
        let data = Data::Calls(Box::new(calls(false)));
        let page = Page::Calls { session: Some("s1".into()), period: Period::All, filter: Filter::All };
        let layout = render(None, &view(&m, &page, &data)).unwrap();
        assert_eq!(count(&layout, call), 0);
        assert!(count(&layout, |a| *a == Action::Hover) >= transcript().calls.len());
    }

    #[test]
    fn a_long_list_shows_its_start() {
        i18n::set(i18n::Choice::English);
        let m = model(false);
        let row = CallRow {
            call: Call { at: NOW, tool: "Read".into(), ..Default::default() },
            session: Some(("s".into(), "S".into())),
        };
        let data = Data::Calls(Box::new(Listing { title: "All time".into(), items: vec![row; MAX_ROWS + 5] }));
        let page = Page::Calls { session: None, period: Period::All, filter: Filter::All };
        let layout = render(None, &view(&m, &page, &data)).unwrap();
        assert_eq!(count(&layout, |a| matches!(a, Action::Go(Page::Session(_)))), MAX_ROWS);
        let bottom = View { scroll: layout.content_h - view_h(), ..view(&m, &page, &data) };
        assert!(draw_at(&[view(&m, &page, &data), bottom], 1.0));
        let file = FileRow { path: r"C:\a\b.rs".into(), edits: 1, ..Default::default() };
        let data = Data::Files(Box::new(Listing { title: "All time".into(), items: vec![file; MAX_ROWS + 1] }));
        let page = Page::Files { session: None, period: Period::All };
        assert_eq!(
            count(&render(None, &view(&m, &page, &data)).unwrap(), |a| matches!(a, Action::Reveal(_))),
            MAX_ROWS
        );
        let data = Data::Sessions(vec![session_list(1).remove(0); MAX_ROWS + 1]);
        let page = Page::Sessions { period: Period::All, archived: None };
        assert_eq!(count(&render(None, &view(&m, &page, &data)).unwrap(), |a| matches!(a, Action::Go(_))), MAX_ROWS);
    }

    /// A label wider than its chart is drawn, not a panic; one point is a dot.
    #[test]
    fn draws_charts_with_odd_data() {
        let m = model(false);
        let page = Page::Overview(Period::Week);
        let mut o = overview(Period::Week);
        o.starts.truncate(1);
        o.models = (0..9).map(|i| ModelUse { name: format!("Model {i}"), ..models_used()[0].clone() }).collect();
        let data = Data::Overview(Box::new(o));
        assert!(draw_at(&[view(&m, &page, &data)], 1.0));
        gfx::testing::offscreen(300, 200, 96.0, |c| {
            let ui = Ui {
                c: Some(c),
                g: gfx::get().unwrap(),
                pal: theme::palette(false),
                hover: None,
                mouse: None,
                scroll: 0.0,
                scrolls: Cell::new(false),
                hits: RefCell::new(Vec::new()),
                zones: RefCell::new(Vec::new()),
                tip: RefCell::new(None),
            };
            let label = "a very wide label".repeat(9);
            let bars = [ui::Bar { label, value: 1.0, title: String::new(), lines: Vec::new() }];
            ui.bars(10.0, 10.0, 40.0, 100.0, &bars, None).unwrap();
        })
        .unwrap();
    }

    /// A project's sessions with the same title each open their own page.
    #[test]
    fn sessions_with_the_same_title_open_their_own_page() {
        let m = model(false);
        let page = Page::Project { path: "shop".into(), period: Period::Week };
        let mut o = overview(Period::Week);
        o.top.iter_mut().for_each(|s| s.title = "Fix the cart".into());
        let ids: Vec<String> = o.top.iter().map(|s| s.id.clone()).collect();
        let data = Data::Overview(Box::new(o));
        let layout = render(None, &view(&m, &page, &data)).unwrap();
        let opened: Vec<&String> = layout
            .hits
            .iter()
            .filter(|h| h.tag && h.desc.name.starts_with("Fix the cart"))
            .filter_map(|h| if let Action::Go(Page::Session(id)) = &h.action { Some(id) } else { None })
            .collect();
        // In the card of the project's sessions, and in the list of the biggest ones.
        assert_eq!(opened, ids.iter().chain(&ids).collect::<Vec<_>>());
    }

    #[test]
    fn draws_at_150_percent_and_in_german() {
        let m = model(true);
        let page = Page::Overview(Period::Week);
        let data = Data::Overview(Box::new(overview(Period::Week)));
        i18n::set(i18n::Choice::English);
        assert!(draw_at(&[view(&m, &page, &data)], 1.5));
        i18n::set(i18n::Choice::German);
        for (page, data) in pages() {
            i18n::take_untranslated();
            let v = view(&m, &page, &data);
            let layout = render(None, &v).unwrap();
            assert!(draw_at(&[View { scroll: (layout.content_h - view_h()).max(0.0), ..v }, v], 1.0));
            // What a session's storage is called comes from elsewhere: it's translated too.
            assert_eq!(i18n::take_untranslated(), Vec::<String>::new(), "{page:?}");
        }
        // The navigation and the messages fit, in German too.
        let mut m = model(false);
        m.sessions.truncate(2);
        gfx::take_cut();
        for data in [Data::Missing, Data::Loading] {
            let page = Page::Session("s1".into());
            assert!(draw_at(&[View { back: true, ..view(&m, &page, &data) }], 1.0));
            assert_eq!(gfx::take_cut(), Vec::<String>::new());
        }
        i18n::set(i18n::Choice::English);
    }

    #[test]
    fn helpers_for_charts_and_rows() {
        i18n::set(i18n::Choice::English);
        // Bucket labels and titles of hours, days and weeks.
        assert_eq!(bucket_label(NOW, HOUR, 1, 15), "");
        assert!(!bucket_label(NOW, HOUR, 3, 15).is_empty());
        assert!(!bucket_label(NOW, DAY, 2, 7).is_empty());
        assert!(!bucket_label(NOW, DAY, 29, 30).is_empty());
        assert_eq!(bucket_label(NOW, DAY, 28, 30), "");
        assert!(!bucket_label(NOW, 7 * DAY, 19, 20).is_empty());
        assert!(bucket_title(NOW, HOUR).contains('–'));
        assert!(bucket_title(NOW, 7 * DAY).starts_with("Week of"));
        assert!(!bucket_title(NOW, DAY).is_empty());
        let a =
            Activity { prompts: 1, replies: 2, output: 1_000, agent_output: 500, tool_calls: 3, errors: 1, cost: 0.5 };
        let lines = activity_lines(&a);
        assert_eq!(lines.len(), 4);
        assert!(lines[0].contains("by agents"), "{lines:?}");
        assert_eq!(lines[1], "1 prompt · 2 replies");
        assert_eq!(lines[2], "3 tool calls · 1 failed");
        assert_eq!(activity_lines(&Activity { output: 10, ..Default::default() }).len(), 2);
        // A time shows its date once it's more than six days ago.
        assert!(when(NOW - 7 * DAY, NOW).len() > when(NOW - HOUR, NOW).len());
        assert!(when(NOW - 366 * DAY, NOW).ends_with(" 2025"));
        assert_eq!(percent(None), "–");
        assert_eq!(percent(Some(0.25)), "25%");
        assert_eq!(counted(["fork", "Explore", "fork", ""].into_iter()), "fork ×2 · Explore");
        for name in ["projects", "history.jsonl", "settings.json", "todos"] {
            assert!(storage_label(name).is_some(), "{name}");
        }
        assert_eq!(storage_label("something-else"), None);
        assert_eq!(local_path("/home/me", None), PathBuf::from("/home/me"));
        assert_eq!(local_path(r"C:\a", Some(&"Ubuntu".to_string())), PathBuf::from(r"C:\a"));
        // A session's agents summed up; kept statistics have only their replies' numbers.
        let rows = agent_rows(&session("s1", 5));
        let labels: Vec<&str> = rows.iter().map(|r| r.0).collect();
        assert_eq!(labels, ["Started", "Types", "Models", "Ran for", "Longest", "Tokens written", "API value"]);
        assert!(rows[0].1.contains("running"), "{rows:?}");
        let mut kept = session("s1", 0);
        assert_eq!(agent_rows(&kept).len(), 2);
        kept.summary.agent_output = 0;
        assert!(agent_rows(&kept).is_empty());
        let mut setup = transcript().setup;
        assert_eq!(setup_rows(&setup)[1].1, "2 · 15 tools");
        setup.mcp_tools = 0;
        assert_eq!(setup_rows(&setup)[1].1, "2");
        // What a session's page works out: the files by the names that tell them apart.
        let tallies = session_tallies(&transcript());
        let names: Vec<&str> = tallies.changed.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, ["cart.rs", "core/mod.rs", "ui/mod.rs"]);
        assert_eq!(tallies.changed[0].1, 20.0, "one file however its path is written");
        assert_eq!(tallies.turns.len(), 5);
        assert!(tallies.failures.len() <= 5);
        assert_eq!(tallies.tools.first().map(|t| t.0.as_str()), Some("Bash"));
        // Explorer isn't even started for a path it shouldn't get.
        explore(Path::new("calc.exe"), true);
    }

    #[test]
    fn every_list_saves_as_csv() {
        i18n::set(i18n::Choice::English);
        let order = Order::default();
        let csv_of = |page: &Page, data: &Data| export(page, data, "", &order, NOW);
        for (page, data, name, header) in [
            (
                Page::Overview(Period::Week),
                Data::Overview(Box::new(overview(Period::Week))),
                "overview-7-days",
                "start,",
            ),
            (
                Page::Project { path: "C:\\my shop".into(), period: Period::Week },
                Data::Overview(Box::new(overview(Period::Week))),
                "project-my-shop",
                "model,",
            ),
            (
                Page::Calls { session: None, period: Period::Week, filter: Filter::All },
                Data::Calls(Box::new(calls(true))),
                "tool-calls",
                "time,",
            ),
            (
                Page::Calls { session: Some("s1".into()), period: Period::All, filter: Filter::Failed },
                Data::Calls(Box::new(calls(false))),
                "tool-calls",
                "time,",
            ),
            (Page::Files { session: None, period: Period::Week }, Data::Files(Box::new(files())), "files", "path,"),
            (
                Page::Sessions { period: Period::All, archived: Some(false) },
                Data::Sessions(session_list(6)),
                "sessions",
                "id,",
            ),
            (Page::Projects, Data::Projects(stats::projects(&session_list(6))), "projects", "project,"),
            (Page::Weeks, Data::Weeks(weeks()), "weeks", "week_start,"),
            (Page::Storage, Data::Storage(storage()), "storage", "where,"),
        ] {
            let (file, text) = csv_of(&page, &data).unwrap();
            assert!(file.starts_with(&format!("trayward-{name}-")), "{file}");
            assert!(file.ends_with(".csv") && !file.contains(':'), "{file}");
            assert!(text.starts_with(&format!("\u{FEFF}{header}")), "{name}");
            assert!(text.lines().count() > 2, "{name}: {text}");
        }
        // The failed calls of a session, with the session's title for each.
        let page = Page::Calls { session: Some("s1".into()), period: Period::All, filter: Filter::Failed };
        let (_, text) = csv_of(&page, &Data::Calls(Box::new(calls(false)))).unwrap();
        assert_eq!(text.lines().count(), 1 + 14 + 5);
        assert!(text.contains("Checkout: card payments,Bash,cd shop && cargo test"));
        // A page without a list, or data that isn't the page's.
        assert_eq!(csv_of(&Page::Session("s1".into()), &Data::Session(Box::new(session("s1", 0)))), None);
        assert_eq!(csv_of(&Page::Weeks, &Data::Loading), None);
    }

    /// A message-only window of a system class: never shown, gone with the test.
    struct Hidden(HWND);

    impl Drop for Hidden {
        fn drop(&mut self) {
            // SAFETY: the window this test made, on this thread.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    fn hidden() -> Hidden {
        // SAFETY: plain window creation of a system class, under the message-only parent.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        };
        Hidden(hwnd.unwrap())
    }

    /// Where on the window (pixels) the first area of the page that `pick` takes is, scrolled into view.
    fn spot(w: &mut StatsWindow, pick: impl Fn(&Action) -> bool) -> (i32, i32) {
        let s = scale_of(w.hwnd.unwrap());
        let i = w.layout.hits.iter().position(|h| pick(&h.action)).expect("no such area");
        let h = w.layout.hits[i].clone();
        if h.tag {
            w.scroll = (h.y - 100.0).max(0.0);
        }
        let y = h.y + h.h / 2.0 - if h.tag { w.scroll } else { 0.0 };
        let px = (((h.x + h.w / 2.0) * s).round() as i32, (y * s).round() as i32);
        assert_eq!(w.find(w.dips(px.0, px.1).unwrap()), Some(i), "{:?} is under another area", h.action);
        px
    }

    fn click(w: &mut StatsWindow, pick: impl Fn(&Action) -> bool) -> Option<Command> {
        let (x, y) = spot(w, pick);
        w.click(x, y)
    }

    /// Back returns to a list as it was left: searched, and scrolled where it was,
    /// also when its data is read again.
    #[test]
    fn back_returns_to_where_the_list_was() {
        i18n::set(i18n::Choice::English);
        let window = hidden();
        let mut w = StatsWindow::new();
        w.hwnd = Some(window.0);
        w.set_model(model(false));
        let load = |w: &mut StatsWindow, data: Data| {
            let key = w.page.data_key();
            w.set_data(&key, data);
        };
        let sessions = Page::Sessions { period: Period::All, archived: None };
        assert_eq!(w.go(sessions.clone(), false), Some(sessions.clone()));
        load(&mut w, Data::Sessions(session_list(60)));
        w.type_text("cart");
        w.scroll_by(300.0);
        assert_eq!(w.target, 300.0);
        let row = |a: &Action| matches!(a, Action::Go(Page::Session(_)));
        let Some(Command::Load(Page::Session(id))) = click(&mut w, row) else { panic!("no session opened") };
        assert_eq!((w.search.as_str(), w.target), ("", 0.0));
        load(&mut w, Data::Session(Box::new(session(&id, 3))));
        // The list is read again: searched at once, scrolled once it has come.
        assert_eq!(w.back(), Some(Command::Load(sessions.clone())));
        assert_eq!(w.search, "cart");
        load(&mut w, Data::Sessions(session_list(60)));
        assert_eq!((w.scroll, w.target), (300.0, 300.0));
        // The keyboard's focus is on what shows, not on a button above it.
        let focused = &w.layout.hits[w.focus.unwrap()];
        assert!(focused.y >= 300.0 && row(&focused.action), "{:?}", focused.action);
        // Shorter when it comes again: as far as it goes.
        let Some(Command::Load(Page::Session(id))) = click(&mut w, row) else { panic!("no session opened") };
        load(&mut w, Data::Session(Box::new(session(&id, 3))));
        assert_eq!(w.back(), Some(Command::Load(sessions)));
        load(&mut w, Data::Sessions(session_list(4)));
        let max = (w.layout.content_h - view_h()).max(0.0);
        assert!(max < 300.0);
        assert_eq!((w.scroll, w.target), (max, max));
        // Closed before the page gone back to has come: another one opens at its top.
        let Some(Command::Load(Page::Session(_))) = click(&mut w, row) else { panic!("no session opened") };
        assert!(w.back().is_some() && w.scroll_to.is_some());
        w.close();
        w.open(model(false), Page::Weeks, RECT::default(), 96);
        assert_eq!((w.scroll, w.target, w.scroll_to), (0.0, 0.0, None));
        w.close();
    }

    /// What screen readers get: each area named as it's drawn, of its kind, in pixels
    /// (here at 150 %), the page's where it's scrolled to, those out of view hidden.
    #[test]
    fn screen_readers_hear_each_area_as_it_is_drawn() {
        use crate::hits::Kind;
        i18n::set(i18n::Choice::English);
        let window = hidden();
        let mut w = StatsWindow::new();
        w.hwnd = Some(window.0);
        w.set_model(model(false));
        let sessions = Page::Sessions { period: Period::All, archived: None };
        w.go(sessions.clone(), false);
        let key = w.page.data_key();
        w.set_data(&key, Data::Sessions(session_list(60)));
        let heard = w.nodes(1.5);
        assert_eq!(heard.len(), w.layout.hits.len());
        assert!(heard.iter().all(|n| !n.desc.name.is_empty()), "{heard:?}");
        let said = |w: &StatsWindow, heard: &[a11y::Node], a: &Action| {
            let i = w.layout.hits.iter().position(|h| &h.action == a).unwrap();
            (heard[i].desc.name.clone(), heard[i].desc.kind, heard[i].desc.state)
        };
        // The navigation: tabs, the page shown chosen.
        assert_eq!(said(&w, &heard, &Action::Nav(sessions.clone())), ("All sessions".into(), Kind::Tab, Some(true)));
        assert_eq!(said(&w, &heard, &Action::Nav(Page::Weeks)), ("Weeks".into(), Kind::Tab, Some(false)));
        // A session's row: its title, its project after.
        let row = w.layout.hits.iter().position(|h| h.action == Action::Go(Page::Session("s2".into()))).unwrap();
        assert_eq!((heard[row].desc.name.as_str(), heard[row].desc.kind), ("Session 2 about the cart", Kind::Row));
        assert_eq!(heard[row].desc.help, "docs · Copilot");
        // Sorting: choices, one chosen.
        let sorts: Vec<_> = heard.iter().filter(|n| n.desc.kind == Kind::Choice).collect();
        assert!(sorts.len() > 2 && sorts.iter().filter(|n| n.desc.state == Some(true)).count() >= 1);
        // Scrolled: the page's areas move up, the navigation's stay; what's out of view is hidden.
        let h = w.layout.hits[row].clone();
        let nav = w.layout.hits.iter().position(|h| !h.tag).unwrap();
        w.scroll = h.y - 100.0;
        let scrolled = w.nodes(1.5);
        assert_eq!(scrolled[row].rect[1], (100.0f32 * 1.5).round() as i32);
        assert_eq!(scrolled[nav].rect, heard[nav].rect);
        assert!(!scrolled[row].hidden);
        let last = w.layout.hits.iter().rposition(|h| h.tag).unwrap();
        assert!(scrolled[last].hidden && !heard[nav].hidden);
        // Searching: the search can be cleared.
        w.type_text("cart");
        assert_eq!(said(&w, &w.nodes(1.0), &Action::ClearSearch), ("Clear the search".into(), Kind::Button, None));
        // A session's page: Back, and its areas named too.
        w.clear_search();
        w.go(Page::Session("s2".into()), false);
        let key = w.page.data_key();
        w.set_data(&key, Data::Session(Box::new(session("s2", 3))));
        let heard = w.nodes(1.0);
        assert!(heard.iter().all(|n| !n.desc.name.is_empty()), "{heard:?}");
        assert!(heard.iter().any(|n| n.desc.kind == Kind::Info), "areas that only show a tooltip");
        w.close();
    }

    /// A screen reader's Invoke does what a click does; its SetFocus moves the focus
    /// as Tab does. Either only on the area it meant.
    #[test]
    fn a_screen_reader_clicks_and_focuses_the_area_it_meant() {
        i18n::set(i18n::Choice::English);
        let window = hidden();
        let mut w = StatsWindow::new();
        w.hwnd = Some(window.0);
        w.set_model(model(false));
        let sessions = Page::Sessions { period: Period::All, archived: None };
        w.go(sessions.clone(), false);
        let key = w.page.data_key();
        w.set_data(&key, Data::Sessions(session_list(60)));
        let go = Action::Go(Page::Session("s40".into()));
        let row = w.layout.hits.iter().position(|h| h.action == go).unwrap();
        let key = format!("{go:?}");
        // Out of view: focused, the page scrolls to show it.
        w.focus_on(row, "Back");
        assert_eq!((w.focus, w.keyboard), (None, false), "another area by now");
        w.focus_on(row, &key);
        assert_eq!((w.focus, w.keyboard), (Some(row), true));
        assert!(w.target > 0.0);
        // Invoked: opens it, as a click.
        assert_eq!(w.invoke(row, "Back"), None);
        assert_eq!(w.invoke(row, &key), Some(Command::Load(Page::Session("s40".into()))));
        w.close();
    }

    /// Tab moves the focus through the areas (scrolling to show it), Enter clicks
    /// it; another page puts it on that page's first area.
    #[test]
    fn the_keyboard_moves_the_focus_and_clicks_what_it_is_on() {
        use crate::hits::Step;
        i18n::set(i18n::Choice::English);
        let window = hidden();
        let mut w = StatsWindow::new();
        w.hwnd = Some(window.0);
        w.set_model(model(false));
        let load = |w: &mut StatsWindow, data: Data| {
            let key = w.page.data_key();
            w.set_data(&key, data);
        };
        let sessions = Page::Sessions { period: Period::All, archived: None };
        w.go(sessions.clone(), false);
        load(&mut w, Data::Sessions(session_list(60)));
        // Nothing focused yet: Enter and Space do nothing (Space types, but there's no search).
        assert_eq!(w.activate(), None);
        assert_eq!(w.space(), None);
        assert_eq!(w.search, " ");
        w.clear_search();
        // Shift+Tab from nothing: the last area, at the bottom of the list, scrolled into view.
        w.move_focus(Step::Back);
        let last = w.layout.hits.iter().rposition(focusable).unwrap();
        assert_eq!(w.focus, Some(last));
        assert!(w.target > 0.0);
        let h = &w.layout.hits[last];
        assert!(h.y >= w.target && h.y + h.h <= w.target + view_h());
        // Round to the first (the navigation's Overview), and back.
        w.move_focus(Step::Next);
        assert_eq!(w.focus, w.layout.hits.iter().position(focusable));
        w.move_focus(Step::Back);
        assert_eq!(w.focus, Some(last));
        // Enter on a session's row opens it; the focus goes to the new page's first area.
        let row = w.layout.hits.iter().position(|h| matches!(h.action, Action::Go(Page::Session(_)))).unwrap();
        w.focus = Some(row);
        let Some(Command::Load(Page::Session(id))) = w.activate() else { panic!("no session opened") };
        load(&mut w, Data::Session(Box::new(session(&id, 3))));
        assert_eq!(w.focus.map(|i| &w.layout.hits[i].action), Some(&Action::Back));
        // Space as Enter: back to the list.
        assert_eq!(w.space(), Some(Command::Load(sessions)));
        // Searching, Space is typed.
        load(&mut w, Data::Sessions(session_list(60)));
        w.type_text("cart");
        assert_eq!(w.space(), None);
        assert_eq!(w.search, "cart ");
        // A click hides the ring: Enter does nothing until the keyboard is used again.
        let (x, y) = spot(&mut w, |a| matches!(a, Action::Nav(Page::Weeks)));
        w.click(x, y);
        assert!(!w.keyboard);
        assert_eq!(w.activate(), None);
        w.close();
        assert_eq!((w.focus, w.keyboard), (None, false));
    }

    #[test]
    fn the_window_follows_clicks_typing_and_scrolling() {
        i18n::set(i18n::Choice::English);
        let window = hidden();
        let mut w = StatsWindow::new();
        // Without a window, nothing to show or click.
        w.set_model(model(false));
        assert!(w.model.is_none());
        assert_eq!(w.click(10, 10), None);
        w.retranslate();
        w.hwnd = Some(window.0);
        w.set_model(model(false));
        w.set_model(model(false));
        assert!(!w.visible());
        assert_eq!(w.overview(), Page::Overview(Period::Week));
        let load = |w: &mut StatsWindow, data: Data| {
            let key = w.page.data_key();
            w.set_data(&key, data);
        };
        load(&mut w, Data::Overview(Box::new(overview(Period::Week))));
        // Data of another page comes too late: it's left out.
        w.set_data(&Page::Weeks, Data::Weeks(weeks()));
        assert!(matches!(*w.data, Data::Overview(_)));

        // Another period: read again.
        let month = Page::Overview(Period::Month);
        assert_eq!(click(&mut w, |a| *a == Action::Swap(month.clone())), Some(Command::Load(month.clone())));
        assert_eq!(w.overview(), month);
        load(&mut w, Data::Overview(Box::new(overview(Period::Month))));
        match click(&mut w, |a| *a == Action::Export) {
            Some(Command::Export(e)) => {
                let (name, csv) = e.csv().unwrap();
                assert!(name.starts_with("trayward-overview-30-days-"), "{name}");
                assert!(csv.contains("tokens_written"));
            }
            other => panic!("{other:?}"),
        }
        // Into the tool calls, and back.
        let calls = Page::Calls { session: None, period: Period::Month, filter: Filter::All };
        assert_eq!(click(&mut w, |a| *a == Action::Go(calls.clone())), Some(Command::Load(calls.clone())));
        load(&mut w, Data::Calls(Box::new(self::calls(true))));
        assert!(has(&w.layout, &Action::Back));
        // A filter needs no new data.
        let failed = Page::Calls { session: None, period: Period::Month, filter: Filter::Failed };
        assert_eq!(click(&mut w, |a| *a == Action::Swap(failed.clone())), None);
        assert_eq!(w.page, failed);
        assert_eq!(click(&mut w, |a| *a == Action::CallsOldestFirst(true)), None);
        assert!(w.order.calls_oldest_first);
        // Typing searches; a click on the cross, Esc or backspace clear it.
        w.type_text("car\u{7}ts");
        assert_eq!(w.search, "carts");
        assert!(w.backspace());
        assert_eq!(w.search, "cart");
        assert_eq!(click(&mut w, |a| *a == Action::ClearSearch), None);
        assert_eq!(w.search, "");
        assert!(!w.backspace());
        assert!(!w.clear_search());
        w.type_text(&"x".repeat(SEARCH_CHARS + 50));
        assert_eq!(w.search.chars().count(), SEARCH_CHARS);
        w.type_text("more");
        assert_eq!(w.search.chars().count(), SEARCH_CHARS);
        assert!(w.clear_search());
        // A call's session opens it.
        assert_eq!(
            click(&mut w, |a| *a == Action::Go(Page::Session("s1".into()))),
            Some(Command::Load(Page::Session("s1".into())))
        );
        assert_eq!(w.back(), Some(Command::Load(calls.clone())), "the filter's data");
        assert_eq!(click(&mut w, |a| *a == Action::Back), Some(Command::Load(month.clone())));
        assert_eq!(w.back(), None);

        // All sessions: sorting, the archived ones, a session's page.
        let sessions = Page::Sessions { period: Period::All, archived: None };
        assert_eq!(click(&mut w, |a| *a == Action::Nav(sessions.clone())), Some(Command::Load(sessions.clone())));
        load(&mut w, Data::Sessions(session_list(60)));
        assert!(!has(&w.layout, &Action::Back));
        assert_eq!(click(&mut w, |a| *a == Action::SortSessions(SessionSort::Prompts)), None);
        assert_eq!((w.order.sessions, w.order.sessions_desc), (SessionSort::Prompts, true));
        assert_eq!(click(&mut w, |a| *a == Action::SortSessions(SessionSort::Prompts)), None);
        assert!(!w.order.sessions_desc);
        assert_eq!(click(&mut w, |a| *a == Action::SortSessions(SessionSort::Title)), None);
        assert!(!w.order.sessions_desc, "titles start A to Z");
        let archived = Page::Sessions { period: Period::All, archived: Some(true) };
        assert_eq!(click(&mut w, |a| *a == Action::Swap(archived.clone())), None);
        // Scrolling glides there, and stops at the end.
        let max = (w.layout.content_h - view_h()).max(0.0);
        assert!(max > 0.0);
        w.wheel(-120);
        assert_eq!(w.target, WHEEL_STEP);
        for _ in 0..40 {
            w.tick();
        }
        assert_eq!(w.scroll, WHEEL_STEP);
        w.scroll_by(1e6);
        assert_eq!(w.target, max);
        w.scroll_by(1e6);
        w.wheel(i16::MAX);
        assert_eq!(w.target, 0.0);
        assert_eq!(StatsWindow::page_height(), view_h() - 80.0);
        // The mouse: on a row, on nothing.
        let (x, y) = spot(&mut w, |a| matches!(a, Action::Go(Page::Session(_))));
        w.set_mouse(Some((x, y)));
        assert!(w.hovering());
        w.set_mouse(Some((5, 5)));
        assert!(!w.hovering());
        w.set_mouse(None);
        let row = |a: &Action| matches!(a, Action::Go(Page::Session(_)));
        let Some(Command::Load(Page::Session(id))) = click(&mut w, row) else { panic!("no session opened") };
        load(&mut w, Data::Session(Box::new(session(&id, 14))));

        // A session's page: its folders, the resume command, its agents.
        assert!(matches!(click(&mut w, |a| matches!(a, Action::Copy(_))), Some(Command::Copy(_))));
        assert!(w.copied.is_some());
        assert!(matches!(click(&mut w, |a| matches!(a, Action::Open(_))), Some(Command::Open(_))));
        assert!(matches!(click(&mut w, |a| matches!(a, Action::Reveal(_))), Some(Command::Reveal(_))));
        assert_eq!(click(&mut w, |a| *a == Action::AllAgents(true)), None);
        assert!(w.order.all_agents);
        assert_eq!(click(&mut w, |a| *a == Action::AllAgents(false)), None);
        assert_eq!(click(&mut w, |a| *a == Action::Hover), None);
        // A chart under the mouse is drawn again as it moves.
        let zone = w.layout.zones[0];
        let s = scale_of(window.0);
        w.scroll = (zone[1] - 100.0).max(0.0);
        let at = |fx: f32| (((zone[0] + zone[2] * fx) * s) as i32, ((zone[1] + zone[3] / 2.0 - w.scroll) * s) as i32);
        let (a, b) = (at(0.3), at(0.6));
        w.set_mouse(Some(a));
        assert!(w.in_zone);
        w.set_mouse(Some(b));
        w.set_mouse(None);
        assert!(!w.in_zone);
        w.paint(window.0);

        // Projects, a project's page, files, storage, weeks.
        assert_eq!(click(&mut w, |a| *a == Action::Nav(Page::Projects)), Some(Command::Load(Page::Projects)));
        load(&mut w, Data::Projects(stats::projects(&session_list(12))));
        assert_eq!(click(&mut w, |a| *a == Action::SortProjects(ProjectSort::Name)), None);
        assert_eq!((w.order.projects, w.order.projects_desc), (ProjectSort::Name, false));
        assert_eq!(click(&mut w, |a| *a == Action::SortProjects(ProjectSort::Name)), None);
        assert!(w.order.projects_desc);
        let project = |a: &Action| matches!(a, Action::Go(Page::Project { .. }));
        assert!(matches!(click(&mut w, project), Some(Command::Load(Page::Project { .. }))));
        // Combined with others: ticked, one unticked again, then counted anew.
        let mut shop = overview(Period::All);
        shop.combined = vec![r"C:\dev\old-shop".into()];
        load(&mut w, Data::Overview(Box::new(shop)));
        let combine = |a: &Action| matches!(a, Action::Go(Page::Combine { .. }));
        let Some(Command::Load(page)) = click(&mut w, combine) else { panic!("no page to combine") };
        let Page::Combine { path: main } = page.clone() else { panic!("{page:?}") };
        load(&mut w, Data::Projects(stats::projects(&session_list(12))));
        assert!(!w.layout.hits.iter().any(|h| h.action == Action::Combine));
        let others: Vec<String> = ["shop", "infra", "docs"].map(|p| format!(r"C:\dev\{p}")).into();
        let others: Vec<String> = others.into_iter().filter(|p| *p != main).collect();
        for path in [&others[0], &others[1], &others[0]] {
            assert_eq!(click(&mut w, |a| *a == Action::Pick(path.clone())), None);
        }
        let change = Change::Combine { main: main.clone(), others: vec![others[1].clone()] };
        let asked = Command::Projects(change, page.clone());
        assert_eq!(click(&mut w, |a| *a == Action::Combine), Some(asked));
        assert!(w.picked.is_empty() && *w.data == Data::Loading);
        // The project with a part, which can be unlinked; the page's own folder can't.
        let mut list = stats::projects(&session_list(12));
        list.retain(|p| p.path != others[1]);
        let part = stats::ProjectPart { path: others[1].clone(), sessions: 2, last_at: None };
        list.iter_mut().find(|p| p.path == main).unwrap().parts.push(part);
        load(&mut w, Data::Projects(list));
        assert_eq!(w.layout.hits.iter().filter(|h| matches!(h.action, Action::Unlink(_))).count(), 1);
        let asked = Command::Projects(Change::Unlink(others[1].clone()), page);
        assert_eq!(click(&mut w, |a| matches!(a, Action::Unlink(_))), Some(asked));
        let files = Page::Files { session: None, period: Period::Week };
        w.go(files.clone(), false);
        load(&mut w, Data::Files(Box::new(self::files())));
        assert_eq!(click(&mut w, |a| *a == Action::SortFiles(FileSort::Name)), None);
        assert_eq!((w.order.files, w.order.files_desc), (FileSort::Name, false));
        assert_eq!(click(&mut w, |a| *a == Action::SortFiles(FileSort::Name)), None);
        assert!(w.order.files_desc);
        w.type_text("cart");
        assert!(matches!(click(&mut w, |a| matches!(a, Action::Reveal(_))), Some(Command::Reveal(_))));
        assert_eq!(click(&mut w, |a| *a == Action::Nav(Page::Storage)), Some(Command::Load(Page::Storage)));
        assert_eq!(w.search, "", "a search stays with its list");
        // Clicking the page shown again reads it again.
        assert_eq!(click(&mut w, |a| *a == Action::Nav(Page::Storage)), Some(Command::Load(Page::Storage)));
        load(&mut w, Data::Storage(storage()));
        assert!(matches!(click(&mut w, |a| matches!(a, Action::Open(_))), Some(Command::Open(_))));
        w.type_text("nothing to search here");
        assert_eq!(w.search, "");
        assert_eq!(click(&mut w, |a| *a == Action::Nav(Page::Weeks)), Some(Command::Load(Page::Weeks)));
        load(&mut w, Data::Weeks(weeks()));
        assert!(matches!(click(&mut w, |a| *a == Action::Export), Some(Command::Export { .. })));
        // The page under the mouse, with nothing at the click.
        assert_eq!(w.click(-50, -50), None);

        // The window's size: at most the screen's height; the page scrolls in what's left.
        let (width, height) = StatsWindow::window_size(96, 100_000);
        assert!(width >= WIDTH as i32 && height >= HEIGHT as i32);
        assert_eq!(view_h(), HEIGHT);
        assert_eq!(StatsWindow::window_size(96, 500).1, 500);
        assert!(view_h() < HEIGHT);
        StatsWindow::window_size(96, 100_000);
        assert_eq!(view_h(), HEIGHT);

        w.retranslate();
        w.close();
        assert_eq!(*w.data, Data::Loading);
        assert!(w.layout.hits.is_empty());
        assert!(!w.hovering());
    }

    /// On a window that can't be shown: painted with nothing to show, then with a page.
    #[test]
    fn paints_its_window_without_showing_it() {
        let window = crate::frame::testing::hidden();
        let mut w = StatsWindow::new();
        w.hwnd = Some(window.0);
        w.paint(window.0);
        w.set_model(model(true));
        w.paint(window.0);
        assert!(!w.visible());
    }
}
