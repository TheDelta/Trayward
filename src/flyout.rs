//! The flyout that opens above the widget: usage details and the session list.
//! Clicking a session switches to it; the × on a row hides it. Long lists
//! expand on request and scroll when the flyout would not fit on the screen.

use crate::a11y;
use crate::flyout_text::{
    Tone as Ink, active, cache_time, changes_line, counts, day_tip, day_tone, dec, extension_line, limits_line,
    over_from, pace_tone, pct, prediction, subagents_label, today_tone,
};
use crate::forecast;
use crate::forge;
use crate::frame;
use crate::gfx::{self, Canvas, NORMAL, SEMIBOLD};
use crate::hits::{self, Step};
use crate::i18n::{f, t};
use crate::provider::Provider;
use crate::sessions::Status;
use crate::theme::{self, Palette};
use crate::timefmt;
use crate::tracking;
use crate::usage::Limit;
use std::path::PathBuf;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, HWND_TOPMOST, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
    ShowWindow, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, Result, w};

pub const CLASS: PCWSTR = w!("Trayward.Flyout");

/// The flyout's width, or its first column's while it's wide.
const WIDTH: f32 = 420.0;
/// The sessions' column while it's wide.
const SESSIONS_W: f32 = 500.0;
/// Claude's usage page, which the flyout's title opens.
const USAGE_PAGE: &str = "https://claude.ai/settings/usage";
/// Codex's, where its CLI's `/status` leads to as well.
const CODEX_USAGE_PAGE: &str = "https://chatgpt.com/codex/settings/usage";
const PAD: f32 = 16.0;
/// The marked shape of whatever is pointed at: its distance to the column's edges, and its corners.
const INSET: f32 = 5.0;
const ROUND: f32 = 6.0;
/// The buttons at the top (their area's side, their glyph) and the space between them.
const TOP_BUTTON: f32 = 28.0;
const TOP_GLYPH: f32 = 16.0;
const TOP_GAP: f32 = 3.0;
/// A session's own buttons, over the end of its first line while it's pointed at.
const TOOL_W: f32 = 28.0;
const TOOL_H: f32 = 24.0;
const ROW_H: f32 = 48.0;
/// Extra height of a row with background work.
const WATCH_H: f32 = 21.0;
const RECENT_ROW_H: f32 = 30.0;
/// Between two sessions.
const ROW_GAP: f32 = 2.0;
/// Most session rows shown in total, and most of them for active sessions,
/// until the list is expanded.
const MAX_ROWS: usize = 12;
const MAX_ACTIVE_ROWS: usize = 8;
/// A scrolling list shows at least this much.
const MIN_LIST_H: f32 = 2.0 * ROW_H;
/// One mouse-wheel notch scrolls a row.
const WHEEL_STEP: f32 = ROW_H + ROW_GAP;
/// Archived sessions are drawn faded.
const ARCHIVED_OPACITY: f32 = 0.55;
/// Gap between the flyout and the taskbar / screen edge.
const MARGIN: f32 = 12.0;

/// The ids of the sections that collapse to one line, as the settings keep them.
pub mod section {
    pub const WEEKLY: &str = "weekly";
    pub const FABLE: &str = "fable";
    pub const FIVE_HOUR: &str = "five-hour";
    pub const CODEX: &str = "codex";
    pub const COPILOT: &str = "copilot";
    pub const CHANGES: &str = "changes";
    pub const MAILBOX: &str = "mailbox";

    /// One of the user's own extensions (an id of its own can't be one of the others).
    pub fn extension(id: &str) -> String {
        format!("ext:{id}")
    }
}

/// Collapses the section `id`, or expands it again.
pub fn toggle_section(collapsed: &mut Vec<String>, id: String) {
    let before = collapsed.len();
    collapsed.retain(|c| *c != id);
    if collapsed.len() == before {
        collapsed.push(id);
    }
}

/// A column of the flyout: where it starts and how wide it is.
#[derive(Clone, Copy, Debug)]
struct Column {
    x: f32,
    w: f32,
}

impl Column {
    /// Where its content starts and ends, and the room between.
    fn left(self) -> f32 {
        self.x + PAD
    }
    fn right(self) -> f32 {
        self.x + self.w - PAD
    }
    fn inner(self) -> f32 {
        self.w - 2.0 * PAD
    }
}

/// The flyout's width, `wide` or not.
fn width_of(wide: bool) -> f32 {
    if wide { WIDTH + SESSIONS_W } else { WIDTH }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionRow {
    pub id: String,
    /// Name of the VS Code window (or the folder).
    pub workspace: String,
    /// Conversation title.
    pub title: String,
    pub status: Status,
    /// A finished session that was already looked at (shown quieter).
    pub seen: bool,
    pub status_text: String,
    /// Model, tokens and agents, e.g. "Opus 5.5 · 142k context · 2 agents".
    pub details: String,
    /// Runs in VS Code (shows its icon).
    pub vscode: bool,
    /// Archived in the Claude Code extension (shows a tag).
    pub archived: bool,
    /// A session of another provider, by its name, e.g. "Codex" (shows it as
    /// a tag; no statistics, can't be hidden).
    pub other: Option<Provider>,
    /// Its branch's merge or pull request, or pipeline (see [`ChangeLine`]).
    pub change: Option<ChangeLine>,
    /// Pinned to the taskbar.
    pub pinned: bool,
    /// Seconds until the prompt cache expires (negative: expired), if known.
    pub cache_left: Option<i64>,
    /// Has needed the user for a long time.
    pub urgent: bool,
    /// Background work still running, e.g. "Wait for the pipeline".
    pub watching: Option<String>,
    /// Subagents running now (shown as a badge before the state).
    pub agents: usize,
    /// The context is getting full (see `transcripts::context_fill`).
    pub context: Option<crate::transcripts::Fill>,
    /// It has a live view (the extension is on, and it's Claude Code's or Codex's): a button opens it.
    pub live: bool,
    /// Since when it's in its state (unix milliseconds): what `status_text` counts from.
    pub since: i64,
}

/// The session of the row at (`x`, `y`) (DIPs), from its own clickable area under
/// whatever else is there.
fn session_at(hits: &[Hit], x: f32, y: f32) -> Option<String> {
    hits.iter().filter(|h| h.contains(x, y)).find_map(|h| match &h.action {
        Action::Session(id) => Some(id.clone()),
        _ => None,
    })
}

/// What a session's row shows the user missed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Missed {
    /// Done, and not looked at yet (in Trayward, through its bubble or its window).
    Done,
    /// Waiting for the user (needs them, or done and not looked at), and its
    /// prompt cache runs out within [`CACHE_WARN_SECS`] or ran out.
    Cache,
}

fn missed(row: &SessionRow) -> Option<Missed> {
    let waiting = row.status == Status::NeedsInput || (row.status == Status::Done && !row.seen);
    match (waiting, row.cache_left) {
        (true, Some(left)) if left <= CACHE_WARN_SECS => Some(Missed::Cache),
        _ if row.status == Status::Done && !row.seen => Some(Missed::Done),
        _ => None,
    }
}

/// A session's merge or pull request (or its branch's pipeline), as a pill
/// under it: e.g. "!37 · Pipeline running"; a click opens it.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeLine {
    pub text: String,
    pub url: Option<String>,
    pub checks: Option<forge::Checks>,
    pub merged: bool,
    /// What pointing at it shows.
    pub tip: ChangeTip,
}

/// What pointing at a merge or pull request (or a branch's own pipeline)
/// shows: its whole title, its branch, and since when its state is so.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChangeTip {
    /// Its reference and whole title ("!37 Fix the flaky login test"), or the
    /// branch, for a branch's own pipeline.
    pub title: String,
    /// Its source branch, if known.
    pub branch: Option<String>,
    /// Its state in words: "Pipeline passed", "Merged", "Draft".
    pub state: String,
    pub checks: Option<forge::Checks>,
    /// The state is the request's own (merged, closed, open), not its checks'.
    pub own: bool,
    /// Since when (unix seconds), if known: the checks' time, or when the
    /// request last changed.
    pub since: Option<i64>,
}

impl ChangeTip {
    /// A request's, with its state in words.
    pub fn of(c: &forge::Change, state: &str) -> ChangeTip {
        let checked = c.state == forge::State::Open && c.checks.is_some();
        let since = if checked { c.checks_at } else { c.updated };
        ChangeTip {
            title: format!("{} {}", c.reference(), c.title),
            branch: (!c.branch.is_empty()).then(|| c.branch.clone()),
            state: state.to_string(),
            checks: c.checks.filter(|_| checked),
            own: !checked,
            since: (since > 0).then_some(since),
        }
    }

    /// Its lines under the title: the branch; the state and since when, relative
    /// and as a time ("Pipeline failed 12m ago · 14:02", "Pipeline running for
    /// 5m · since 14:02"); an open request without checks: when it last changed.
    fn lines(&self, now: i64) -> Vec<(String, Ink)> {
        let mut lines = Vec::new();
        if let Some(b) = &self.branch {
            lines.push((f("Branch {0}", &[b]), Ink::Dim));
        }
        let ink = match self.checks {
            Some(forge::Checks::Passed) => Ink::Good,
            Some(forge::Checks::Failed) => Ink::Bad,
            _ => Ink::Dim,
        };
        let Some(at) = self.since else {
            lines.push((self.state.clone(), ink));
            return lines;
        };
        let time = timefmt::local_time(at, now - at > 20 * 3600);
        let ago = if now - at < 60 { t("just now").to_string() } else { f("{0} ago", &[&timefmt::ago(now - at)]) };
        let line = match self.checks {
            Some(forge::Checks::Running) => {
                f("{0} for {1} · since {2}", &[&self.state, &timefmt::countdown(now - at), &time])
            }
            Some(_) => f("{0} {1} · {2}", &[&self.state, &ago, &time]),
            // Open without checks: the state, and when the request last changed.
            None if self.own && self.state != t("Merged") && self.state != t("Closed") => {
                lines.push((self.state.clone(), ink));
                f("Updated {0} · {1}", &[&ago, &time])
            }
            None => f("{0} {1} · {2}", &[&self.state, &ago, &time]),
        };
        lines.push((line, ink));
        lines
    }
}

/// The words for a pipeline's (or GitHub's checks') state (the core's).
pub use crate::forge::checks_text;

/// The colour for a pipeline's state, or a merged request.
fn checks_color(pal: &Palette, checks: Option<forge::Checks>, merged: bool) -> crate::theme::Color {
    use forge::Checks;
    match (merged, checks) {
        (true, _) => pal.plan_to,
        (_, Some(Checks::Running)) => pal.working,
        (_, Some(Checks::Passed)) => pal.done,
        (_, Some(Checks::Failed)) => pal.crit,
        _ => pal.text_dim,
    }
}

/// Codex's limits, as of its last use.
#[derive(Clone, Debug, PartialEq)]
pub struct Codex {
    /// e.g. "Plus".
    pub plan: Option<String>,
    pub weekly: Option<Limit>,
    /// Its week split into days, as Claude's.
    pub weekly_plan: Option<forecast::Plan>,
    pub five_hour: Option<Limit>,
    /// `five_hour` is simulated.
    pub five_hour_simulated: bool,
    /// When Codex reported them (unix seconds).
    pub at: i64,
}

/// Copilot's monthly limit.
#[derive(Clone, Debug, PartialEq)]
pub struct Copilot {
    /// e.g. "Free".
    pub plan: Option<String>,
    /// What the limit counts, with how many are left: "Premium requests · 225 of 300 left".
    pub label: String,
    pub limit: Limit,
    /// When GitHub was asked (unix seconds).
    pub at: i64,
}

/// Below this many seconds left the cache timer turns red and glows.
pub const CACHE_WARN_SECS: i64 = crate::sessions::CACHE_WARN_SECS;

/// The GPG signing key: unlocked or not, and roughly how long it stays so (the core's).
pub use crate::gpg::Countdown as Gpg;

/// State of the refresh button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refresh {
    Ready,
    /// Spinning; the angle in degrees.
    Busy(u16),
    /// Just refreshed; ignores clicks for a moment.
    Resting,
}

impl Refresh {
    pub fn is_busy(self) -> bool {
        matches!(self, Refresh::Busy(_))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub dark: bool,
    pub now: i64,
    pub weekly: Option<Limit>,
    pub five_hour: Option<Limit>,
    /// Fable's own limit within the weekly one, when the plan has one and it's shown.
    pub fable: Option<crate::usage::ModelLimit>,
    /// Claude Code is on and used on this PC: without it, its limits are left out.
    pub claude: bool,
    pub plan: Option<String>,
    /// The week split into days, the budget left and the pace, if known.
    pub weekly_plan: Option<forecast::Plan>,
    /// How the weekly bar shows the days.
    pub week_bar: WeekBar,
    /// `five_hour` is simulated (the plan has no 5-hour limit).
    pub five_hour_simulated: bool,
    pub updated_at: Option<i64>,
    pub error: Option<String>,
    pub tracking: tracking::State,
    /// With the hooks off: the line that turns them on, until its × put it away.
    pub hooks_tip: bool,
    /// The line about Codex's hooks, if there's something to say of them.
    pub codex_hint: Option<tracking::codex::Hint>,
    /// The sessions in a column of their own, where the screen has room.
    pub wide: bool,
    /// The sections collapsed to one line ([`section`]).
    pub collapsed: Vec<String>,
    /// Visible sessions in display order (active first, then idle).
    pub sessions: Vec<SessionRow>,
    /// How many sessions the user hid.
    pub hidden: usize,
    pub refresh: Refresh,
    /// VS Code's exe, for its icon.
    pub vscode_exe: Option<PathBuf>,
    /// Glow strength (0 to 1) of things that pulse, like an expiring cache.
    pub pulse: f32,
    /// Where the shine on the Ultra plan's name is (see `plan::shine`).
    pub shine: Option<f32>,
    /// Codex's limits, when Codex is on and has used them.
    pub codex: Option<Codex>,
    /// Copilot's monthly limit, when it's on and known.
    pub copilot: Option<Copilot>,
    /// The user's own open merge and pull requests (when switched on).
    pub mine: Vec<forge::Change>,
    /// The session mailbox, when switched on (`mailbox.rs`).
    pub mailbox: Option<crate::mailbox::Snapshot>,
    /// The user's own extensions that are switched on and have flyout rows.
    pub extensions: Vec<crate::extensions::Extension>,
    /// The GPG key for signing commits, if shown.
    pub gpg: Option<Gpg>,
    /// Sounds muted or notifications snoozed: a sign in the header.
    pub hush: crate::settings::Hush,
    /// Until when notifications are snoozed (unix seconds), for the sign's tooltip.
    pub snoozed_until: Option<i64>,
    /// A newer release of Trayward: a line at the bottom leads to its page.
    pub update: Option<crate::update::Release>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Session(String),
    Hide(String),
    UnhideAll,
    Refresh,
    Settings,
    /// Statistics: of one session, or the overview.
    Stats(Option<String>),
    /// Open a web page (a merge or pull request).
    Open(String),
    /// Pin a session to the taskbar, or unpin it.
    Pin(String),
    /// Open a session's live view.
    Live(String),
    EnableTracking,
    /// Show all sessions, or only the first few again.
    MoreSessions,
    FewerSessions,
    /// A day of an agent's weekly bar (0 to 6): pointing at it shows its numbers; no click.
    Day(Provider, usize),
    /// Something that only shows a tooltip (a branch's pipeline); no click.
    Note,
    /// Open a folder in Explorer (a mailbox inbox).
    Folder(std::path::PathBuf),
    /// Resume snoozed notifications, or unmute sounds (the header's sign).
    EndHush,
    /// Skip a newer release (its version): its line goes until a newer one is out.
    SkipUpdate(String),
    /// Put the line that turns the hooks on away, for good.
    HideHooksTip,
    /// Codex's hooks in the settings, and the line about them put away.
    CodexHooks,
    HideCodexHint,
    /// One column, or the sessions in one of their own.
    Wide,
    /// Collapse a section ([`section`]) to one line, or expand it again.
    Section(String),
}

/// How the session list is shown: the flyout's own state, not the app's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    /// All sessions, not only the first few.
    pub expanded: bool,
    /// How far the list is scrolled (DIPs).
    pub scroll: f32,
    /// The list's visible height when it scrolls; `None`: it shows in full.
    pub list_max: Option<f32>,
    /// Everything under the header scrolls (`list_max`: its visible height), not only the
    /// list: the rest alone is higher than the screen.
    pub all: bool,
    /// Two columns: the sessions have their own, with the list's scrolling above.
    pub wide: bool,
    /// The screen is too narrow for two columns: the button for them isn't there.
    pub no_room: bool,
    /// Wide: how far the first column is scrolled, and its visible height when it scrolls.
    pub side_scroll: f32,
    pub side_max: Option<f32>,
}

/// What a layout pass returns.
pub struct Layout {
    pub height: f32,
    pub hits: Vec<Hit>,
    /// Height of the whole session list, scrolled or not.
    pub list_h: f32,
    /// Where the session list starts, and its rows' hits.
    pub list_top: f32,
    pub list_hits: std::ops::Range<usize>,
    /// Where what's under the header starts, and its first hit.
    pub body_top: f32,
    pub body_first: usize,
    /// Wide: where each column would end in full, and the first one's hits.
    pub side_end: f32,
    pub list_end: f32,
    pub side_hits: std::ops::Range<usize>,
}

pub type Hit = crate::hits::Hit<Action, usize>;

/// A tooltip: where it points (x, y: below what it's about; `above`: that
/// thing's top, for when there's no room below), its title and its lines
/// (`true`: a warning).
#[derive(Default)]
struct Tip {
    x: f32,
    y: f32,
    above: f32,
    title: String,
    /// After the title, dim and not bold: when a day runs.
    note: String,
    lines: Vec<(String, Ink)>,
    /// Then rows of an extension: labels on the left, what they say on the right.
    rows: Vec<TipRow>,
}

/// A row of a tooltip: a label, its value and that one's colour; a heading for those after it.
struct TipRow {
    label: String,
    value: String,
    state: crate::extensions::State,
    heading: bool,
}

/// Collects clickable areas while laying out and answers hover questions.
struct Hits<'a> {
    list: Vec<Hit>,
    /// Hovered hit (index, group), from the previous layout of the same model.
    hover: Option<(usize, usize)>,
    /// The keyboard's focus (index, group), while it shows: its row shows its
    /// buttons, as when hovered.
    focus: Option<(usize, usize)>,
    canvas: Option<&'a Canvas<'a>>,
    /// The column being laid out.
    col: Column,
    /// A tooltip to draw over everything once the rest is drawn: where it
    /// points (x, y), its title and lines (`true`: a warning).
    tip: Option<Tip>,
}

impl Hits<'_> {
    /// Whether the hovered hit (or the focused one) belongs to `group`.
    fn group_hovered(&self, group: usize) -> bool {
        self.hover.is_some_and(|(_, g)| g == group) || self.focus.is_some_and(|(_, g)| g == group)
    }
    /// Whether the hit about to be pushed (index `len`) is hovered itself.
    fn next_hovered(&self) -> bool {
        self.hover.is_some_and(|(i, _)| i == self.list.len())
    }
    /// Adds an area named `name` (what it shows, translated): its kind follows from what it does.
    #[allow(clippy::too_many_arguments, reason = "the area, its group, what it does and its name")]
    fn push(&mut self, x: f32, y: f32, w: f32, h: f32, group: usize, action: Action, name: impl Into<String>) {
        let kind = kind_of(&action);
        let mut hit = Hit::new(x, y, w, h, action, group).named(name);
        hit.desc.kind = kind;
        self.list.push(hit);
    }
    /// The heading line (`h` high from `y`) of the section `id`, named `name`: a click anywhere on it
    /// collapses or expands it, as the small arrow in the margin shows. Comes before its text, as it
    /// marks the line that's pointed at.
    #[allow(clippy::too_many_arguments, reason = "the section, how it is, and its line")]
    fn section(
        &mut self,
        g: &gfx::Gfx,
        pal: &Palette,
        id: String,
        name: &str,
        collapsed: bool,
        (y, h): (f32, f32),
    ) -> Result<()> {
        let hovered = self.next_hovered();
        if let Some(c) = self.canvas {
            if hovered {
                c.fill_round_rect(INSET, y - 4.0, WIDTH - 2.0 * INSET, h + 8.0, ROUND, pal.row_hover);
            }
            let arrow = g.glyph(if collapsed { EXPAND } else { COLLAPSE }, 8.0)?;
            c.text(&arrow, (PAD - arrow.width) / 2.0, y + (h - arrow.height) / 2.0, pal.text_dim);
        }
        let group = 6000 + self.list.len();
        // Down to the text's end only: the weekly bar's days start right below.
        self.push(INSET, y - 3.0, WIDTH - 2.0 * INSET, h + 3.0, group, Action::Section(id), name);
        self.help(if collapsed { t("Expand") } else { t("Collapse to one line") });
        Ok(())
    }
    /// More about the area pushed last, read after its name: its tooltip, a row's details.
    fn help(&mut self, help: impl Into<String>) {
        if let Some(h) = self.list.last_mut() {
            h.desc.help = help.into();
        }
    }
}

/// What kind of control an area that does `action` is, for screen readers.
fn kind_of(action: &Action) -> hits::Kind {
    match action {
        Action::Session(_) => hits::Kind::Row,
        Action::Open(_) | Action::Folder(_) => hits::Kind::Link,
        Action::Day(..) | Action::Note => hits::Kind::Info,
        Action::Pin(_) => hits::Kind::Switch,
        _ => hits::Kind::Button,
    }
}

/// A text link with a hover background, an icon before it if given; returns its height.
#[allow(clippy::too_many_arguments, reason = "a link's text, icon, place and action")]
fn link(
    g: &gfx::Gfx,
    hits: &mut Hits,
    pal: &Palette,
    label: &str,
    icon: Option<char>,
    y: f32,
    action: Action,
) -> Result<f32> {
    let icon = icon.map(|i| g.glyph(i, 13.0)).transpose()?;
    let indent = icon.as_ref().map_or(0.0, |i| i.width + 8.0);
    let t = g.text(label, 13.0, SEMIBOLD, None)?;
    let left = hits.col.left();
    let (x, w, h) = (left - 6.0, indent + t.width + 12.0, t.height + 8.0);
    let group = hits.list.len() + 1000;
    if let Some(c) = hits.canvas {
        if hits.next_hovered() {
            c.fill_round_rect(x, y, w, h, 4.0, pal.row_hover);
        }
        if let Some(i) = &icon {
            c.text(i, left, y + 4.0 + (t.height - i.height) / 2.0, pal.accent);
        }
        c.text(&t, left + indent, y + 4.0, pal.accent);
    }
    hits.push(x, y, w, h, group, action, label);
    Ok(h)
}

/// Segoe Fluent Icons' download arrow, before the line about a newer release.
const DOWNLOAD: char = '\u{E896}';
/// Segoe Fluent Icons' cross: the × that puts a footer line away.
const CLOSE: char = '\u{E711}';
/// Its arrows of a collapsed section and of one shown in full.
const EXPAND: char = '\u{E76C}';
const COLLAPSE: char = '\u{E70D}';
/// The buttons at the top, in Windows' icon font.
const REFRESH: char = '\u{E72C}';
const STATISTICS: char = '\u{E9D2}';
const SETTINGS: char = '\u{E713}';
/// Its panes, opened and closed: the button for two columns, and back to one.
const TWO_COLUMNS: char = '\u{E8A0}';
const ONE_COLUMN: char = '\u{E89F}';

/// A small × at the right end of the footer line at `y` (`h` high), that does `action`:
/// it puts that line away. Dim, and hover-highlighted like the links.
fn dismiss(g: &gfx::Gfx, hits: &mut Hits, pal: &Palette, y: f32, h: f32, action: Action, name: &str) -> Result<()> {
    let w = h;
    let x = WIDTH - PAD + 6.0 - w;
    let group = hits.list.len() + 1000;
    if let Some(c) = hits.canvas {
        if hits.next_hovered() {
            c.fill_round_rect(x, y, w, h, 4.0, pal.row_hover);
        }
        let cross = g.glyph(CLOSE, 10.0)?;
        c.text(&cross, x + (w - cross.width) / 2.0, y + (h - cross.height) / 2.0, pal.text_dim);
    }
    hits.push(x, y, w, h, group, action, name);
    Ok(())
}

/// Lays out the flyout and returns its height and clickable areas.
/// With a canvas it also draws, highlighting `hover` (hit index and group) and
/// ringing `focus`, the keyboard's (the same).
pub fn render<'a>(
    c: Option<&'a Canvas<'a>>,
    m: &Model,
    hover: Option<(usize, usize)>,
    focus: Option<(usize, usize)>,
    v: &View,
) -> Result<Layout> {
    let g = gfx::get()?;
    let pal: &Palette = &theme::palette(m.dark);
    let (width, inner) = (width_of(v.wide), WIDTH - 2.0 * PAD);
    let first_col = Column { x: 0.0, w: WIDTH };
    let mut hits = Hits { list: Vec::new(), hover, focus, canvas: c, col: first_col, tip: None };
    let collapsed = |id: &str| m.collapsed.iter().any(|c| c == id);
    let mut y = PAD;
    let icon = m.vscode_exe.as_deref().and_then(|exe| g.exe_icon(exe));

    // Header: title, plan, status of the data, refresh button.
    let title = g.text(t("Usage"), 14.0, SEMIBOLD, None)?;
    let plan =
        m.plan.as_deref().map(|p| g.text(&crate::plan::label(p), 13.0, SEMIBOLD, None).map(|t| (t, p))).transpose()?;
    let refresh_hovered = hits.next_hovered();
    let note = match (m.refresh, refresh_hovered) {
        (Refresh::Busy(_), _) => t("Updating…").to_string(),
        (Refresh::Resting, true) => t("Just updated").to_string(),
        (Refresh::Ready, true) => t("Update now").to_string(),
        // Without Claude's numbers: the others' sections say how old theirs are.
        _ if !m.claude => String::new(),
        _ => match m.updated_at {
            Some(at) => f("Updated {0}", &[&timefmt::local_time(at, false)]),
            None => t("Not updated yet").into(),
        },
    };
    let note_text = note;
    let rh = title.height + 6.0;
    // The buttons, from the right: settings, statistics, one column or two (where the screen has
    // room for two), refresh. Squares around the title's middle.
    let top_y = y + (title.height - TOP_BUTTON) / 2.0;
    let gx = width - PAD + 4.0 - TOP_BUTTON;
    let sx = gx - TOP_GAP - TOP_BUTTON;
    let wx = if v.no_room { sx } else { sx - TOP_GAP - TOP_BUTTON };
    let rx = wx - TOP_GAP - TOP_BUTTON;
    let top_tip = |x: f32, title: &str, line: Option<&str>| Tip {
        x: x + TOP_BUTTON / 2.0,
        y: top_y + TOP_BUTTON + 2.0,
        above: top_y,
        title: title.to_string(),
        lines: line.map(|l| (l.to_string(), Ink::Dim)).into_iter().collect(),
        ..Tip::default()
    };
    let top_button = |x: f32, glyph: &gfx::Text, hovered: bool, ink: crate::theme::Color, angle: f32| {
        if let Some(c) = c {
            // Pointed at, a wash of its own colour; a contrast theme has no washes.
            let face = if hovered && pal.contrast { pal.button_hover } else { pal.button };
            c.fill_round_rect(x, top_y, TOP_BUTTON, TOP_BUTTON, ROUND, face);
            if hovered {
                c.fill_round_rect(x, top_y, TOP_BUTTON, TOP_BUTTON, ROUND, pal.wash(ink, 0.22));
            }
            let (gx, gy) = (x + (TOP_BUTTON - glyph.width) / 2.0, top_y + (TOP_BUTTON - glyph.height) / 2.0);
            if angle == 0.0 { c.text(glyph, gx, gy, ink) } else { c.text_rotated(glyph, gx, gy, ink, angle) }
        }
    };
    // Muted or snoozed: its sign after the plan, where the note, which changes as the refresh
    // button is pointed at, doesn't move it. The note has what's left up to the button.
    let plan_end = PAD
        + title.width
        + plan.as_ref().map_or(0.0, |(p, name)| 8.0 + 2.0 * crate::plan::margin(name) + p.width)
        + 6.0;
    let sign = m.hush.glyph().map(|glyph| g.glyph(glyph, 13.0)).transpose()?;
    let sign_w = sign.as_ref().map_or(0.0, |s| s.width + 12.0);
    let note = g.text(&note_text, 12.0, NORMAL, Some((rx - 8.0 - plan_end - sign_w - 4.0).max(20.0)))?;
    if let Some(c) = c {
        c.text(&note, rx - 8.0 - note.width, y + (title.height - note.height) / 2.0, pal.text_dim);
    }
    let glyph = g.glyph(REFRESH, TOP_GLYPH)?;
    match m.refresh {
        Refresh::Busy(angle) => top_button(rx, &glyph, false, pal.accent, f32::from(angle)),
        Refresh::Resting => top_button(rx, &glyph, false, pal.faint(pal.text_dim, 0.45), 0.0),
        Refresh::Ready => top_button(rx, &glyph, refresh_hovered, pal.button_text, 0.0),
    }
    if refresh_hovered {
        hits.tip = Some(top_tip(rx, t("Update usage and sessions now"), None));
    }
    hits.push(rx, top_y, TOP_BUTTON, TOP_BUTTON, 0, Action::Refresh, t("Update usage and sessions now"));
    hits.help(note_text);
    if !v.no_room {
        let hovered = hits.next_hovered();
        let (name, line) = if v.wide {
            (t("Back to one column"), None)
        } else {
            (t("Sessions beside the limits"), Some(t("Wider, with room for more of them")))
        };
        if hovered {
            hits.tip = Some(top_tip(wx, name, line));
        }
        let pane = g.glyph(if v.wide { ONE_COLUMN } else { TWO_COLUMNS }, TOP_GLYPH)?;
        top_button(wx, &pane, hovered, pal.button_text, 0.0);
        hits.push(wx, top_y, TOP_BUTTON, TOP_BUTTON, 2002, Action::Wide, name);
        hits.help(line.unwrap_or_default());
    }
    // The two that open a window have a colour: statistics that of a session's own statistics button.
    for (x, glyph, ink, group, action, name) in [
        (sx, STATISTICS, pal.plan_to, 2001, Action::Stats(None), t("Statistics")),
        (gx, SETTINGS, pal.accent, 2000, Action::Settings, t("Settings")),
    ] {
        let hovered = hits.next_hovered();
        if hovered {
            hits.tip = Some(top_tip(x, name, None));
        }
        top_button(x, &g.glyph(glyph, TOP_GLYPH)?, hovered, ink, 0.0);
        hits.push(x, top_y, TOP_BUTTON, TOP_BUTTON, group, action, name);
    }
    // The title opens the usage page on claude.ai (it also has what Trayward
    // can't read, such as limit resets), or Codex's without Claude's limits.
    let page = match (m.claude, &m.codex) {
        (true, _) => Some((USAGE_PAGE, t("Opens your usage on claude.ai"))),
        (false, Some(_)) => Some((CODEX_USAGE_PAGE, t("Opens your Codex usage on chatgpt.com"))),
        (false, None) => None,
    };
    let (tx, tw) = (PAD - 6.0, title.width + 12.0);
    let title_hovered = page.is_some() && hits.next_hovered();
    if let Some((_, tip)) = page.filter(|_| title_hovered) {
        hits.tip = Some(Tip {
            x: tx + tw / 2.0,
            y: y + rh,
            above: y - 3.0,
            title: tip.to_string(),
            note: String::new(),
            lines: Vec::new(),
            ..Tip::default()
        });
    }
    if let Some(c) = c {
        if title_hovered {
            c.fill_round_rect(tx, y - 3.0, tw, rh, 4.0, pal.row_hover);
        }
        c.text(&title, PAD, y, pal.text);
        if let Some((p, name)) = &plan {
            let px = PAD + title.width + 8.0 + crate::plan::margin(name);
            crate::plan::draw(c, p, px, y + (title.height - p.height) / 2.0, name, pal, 1.0, m.shine);
        }
    }
    let usage = match &m.plan {
        // The plan without its star: a screen reader would read the star out.
        Some(p) => format!("{} · {}", t("Usage"), p.trim()),
        None => t("Usage").to_string(),
    };
    if let Some((url, tip)) = page {
        hits.push(tx, y - 3.0, tw, rh, 1999, Action::Open(url.to_string()), usage);
        hits.help(tip);
    }
    // The sign: a click ends it.
    if let Some(sign) = sign {
        let (hw, hx) = (sign_w, plan_end);
        let hovered = hits.next_hovered();
        let (name, line) = match m.hush {
            crate::settings::Hush::Snoozed => (
                m.snoozed_until.map_or_else(
                    || t("Notifications snoozed").to_string(),
                    |u| f("Notifications snoozed until {0}", &[&timefmt::local_time(u, true)]),
                ),
                t("No bubbles, sounds or pushes. Click to resume them."),
            ),
            _ => (t("Sounds muted").to_string(), t("Bubbles still come. Click to unmute.")),
        };
        if hovered {
            hits.tip = Some(Tip {
                x: hx + hw / 2.0,
                y: y + rh,
                above: y - 3.0,
                title: name.clone(),
                note: String::new(),
                lines: vec![(line.to_string(), Ink::Dim)],
                ..Tip::default()
            });
        }
        if let Some(c) = c {
            if hovered {
                c.fill_round_rect(hx, y - 3.0, hw, rh, 4.0, pal.row_hover);
            }
            c.text(&sign, hx + 6.0, y + (title.height - sign.height) / 2.0, pal.accent);
        }
        hits.push(hx, y - 3.0, hw, rh, 1998, Action::EndHush, name);
        hits.help(line);
    }
    y += title.height + 14.0;

    // Everything below scrolls when even the shortest list leaves no room for it.
    let (body_top, body_first) = (y, hits.list.len());
    let (body_max, body_scroll) = match (v.wide, v.all) {
        (true, _) => (v.side_max, v.side_scroll),
        (false, true) => (v.list_max, v.scroll),
        (false, false) => (None, 0.0),
    };
    if let Some(h) = body_max {
        if let Some(c) = c {
            c.push_clip(0.0, body_top, WIDTH, h);
        }
        y -= body_scroll;
    }

    // Limits. Plans without a 5-hour limit (e.g. Ultra) show only the weekly
    // one, unless a 5-hour limit is simulated.
    if m.claude {
        let no_five_hour = m.five_hour.is_none() && m.updated_at.is_some();
        let section = |id| Some((id, collapsed(id)));
        let mut parts = vec![Part {
            plan: m.weekly_plan.map(|p| (Provider::Claude, p, m.week_bar)),
            aside: no_five_hour.then(|| t("No 5-hour limit on this plan")),
            section: section(section::WEEKLY),
            ..Part::of(t("Weekly"), m.weekly)
        }];
        // Fable's limit under the weekly one, with how much of the week it may use.
        if let Some(fable) = m.fable {
            let u = crate::usage::Usage { weekly: m.weekly, five_hour: None, fable: m.fable };
            parts.push(Part {
                note: crate::web::rows::fable_note(&u, m.now),
                left: u.fable_left(m.now),
                section: section(section::FABLE),
                ..Part::of("Fable", Some(fable.limit))
            });
        }
        if !no_five_hour {
            let five = Part::five_hour(m.five_hour, m.five_hour_simulated);
            parts.push(Part { section: section(section::FIVE_HOUR), ..five });
        }
        for part in &parts {
            y = limit_part(&g, &mut hits, pal, part, m.now, y)?;
        }
    }
    if let Some(cx) = &m.codex {
        let plan = cx.plan.as_deref().map(|p| format!("ChatGPT {p}"));
        let weekly = Part {
            plan: cx.weekly_plan.map(|p| (Provider::Codex, p, m.week_bar)),
            aside: cx.five_hour.is_none().then(|| t("No 5-hour limit on this plan")),
            ..Part::of(t("Weekly"), cx.weekly)
        };
        let rows = [weekly, Part::five_hour(cx.five_hour, cx.five_hour_simulated)];
        y = other_limits(
            &g,
            &mut hits,
            pal,
            (crate::widget::Provider::Codex, "Codex"),
            (section::CODEX, collapsed(section::CODEX)),
            plan.as_deref(),
            cx.at,
            &rows,
            m.now,
            y,
        )?;
    }
    if let Some(hint) = m.codex_hint {
        let h = link(&g, &mut hits, pal, hint.text(), None, y - 4.0, Action::CodexHooks)?;
        hits.help(t("Opens the Codex hooks in the settings"));
        // What's off can stay off; what doesn't work stays until it does.
        if hint == tracking::codex::Hint::Off {
            dismiss(&g, &mut hits, pal, y - 4.0, h, Action::HideCodexHint, t("Don't show again"))?;
            hits.help(t("Codex hooks stay in Settings → Providers"));
        }
        y += h + 6.0;
    }
    if let Some(cp) = &m.copilot {
        let rows = [Part::of(&cp.label, Some(cp.limit))];
        y = other_limits(
            &g,
            &mut hits,
            pal,
            (crate::widget::Provider::Copilot, "Copilot"),
            (section::COPILOT, collapsed(section::COPILOT)),
            cp.plan.as_deref(),
            cp.at,
            &rows,
            m.now,
            y,
        )?;
    }
    if let Some(err) = &m.error {
        let t = g.text(err, 12.0, NORMAL, Some(inner))?;
        if let Some(c) = c {
            c.text(&t, PAD, y - 4.0, pal.warn);
        }
        y += t.height + 8.0;
    }

    // The sessions: here, or in a column of their own once this one is laid out.
    let list = if v.wide {
        None
    } else {
        if let Some(c) = c {
            c.fill_rect(PAD, y, inner, 1.0, pal.divider);
        }
        let list = sessions(&g, &mut hits, pal, m, v, icon.as_ref(), y + 1.0 + 14.0)?;
        y = list.end;
        Some(list)
    };

    // The user's own merge and pull requests.
    if !m.mine.is_empty() {
        y = mine(&g, &mut hits, pal, &m.mine, collapsed(section::CHANGES), m.now, y)?;
    }

    // The user's own extensions, those that belong with the requests first (a CI server's, say).
    let after_changes = |e: &&crate::extensions::Extension| e.position == crate::extensions::Position::AfterChanges;
    for e in m.extensions.iter().filter(after_changes) {
        y = extension(&g, &mut hits, pal, e, collapsed(&section::extension(&e.id)), m.now, y)?;
    }

    // The session mailbox, once its folder is known (the settings say where it's looked for).
    if let Some(mail) = m.mailbox.as_ref().filter(|m| m.root.is_some()) {
        y = mailbox(&g, &mut hits, pal, mail, collapsed(section::MAILBOX), m.now, y)?;
    }

    // The user's own extensions that say no place.
    for e in m.extensions.iter().filter(|e| !after_changes(e)) {
        y = extension(&g, &mut hits, pal, e, collapsed(&section::extension(&e.id)), m.now, y)?;
    }

    // GPG signing key.
    if let Some(k) = m.gpg {
        y += 6.0;
        if let Some(c) = c {
            c.fill_rect(PAD, y, inner, 1.0, pal.divider);
        }
        y += 1.0 + 12.0;
        let icon = g.glyph(if k.unlocked { '\u{E785}' } else { '\u{E72E}' }, 14.0)?;
        let label = g.text(k.label(), 13.0, NORMAL, None)?;
        let note = g.text(&k.note(), 12.0, NORMAL, None)?;
        let color = if k.unlocked { pal.text } else { pal.text_dim };
        if let Some(c) = c {
            c.text(&icon, PAD, y + (label.height - icon.height) / 2.0, color);
            c.text(&label, PAD + icon.width + 8.0, y, color);
            c.text(&note, WIDTH - PAD - note.width, y + (label.height - note.height) / 2.0, pal.text_dim);
        }
        y += label.height + 6.0;
        if let (true, Some(left)) = (k.unlocked, k.left) {
            let fraction = (left as f32 / k.total.max(1) as f32).clamp(0.0, 1.0);
            if let Some(c) = c {
                c.fill_round_rect(PAD, y, inner, 4.0, 2.0, pal.track);
                let bar = if k.ending() { pal.warn } else { pal.accent };
                c.fill_round_rect(PAD, y, (inner * fraction).max(4.0), 4.0, 2.0, bar);
            }
            y += 4.0 + 6.0;
        }
    }

    // Footer links: a newer release first, where it's seen.
    let hooks_tip = m.tracking == tracking::State::Off && m.hooks_tip;
    if m.hidden > 0 || hooks_tip || m.update.is_some() {
        y += 6.0;
    }
    if let Some(u) = &m.update {
        let label = u.flyout_line();
        let h = link(&g, &mut hits, pal, &label, Some(DOWNLOAD), y, Action::Open(u.url.clone()))?;
        hits.help(t("Opens its page on GitHub: what's new and the download"));
        dismiss(&g, &mut hits, pal, y, h, Action::SkipUpdate(u.version.clone()), crate::update::skip())?;
        hits.help(t("Hides it until a newer one is out; Settings → About still has it"));
        y += h;
    }
    if m.hidden > 0 {
        let label = if m.hidden == 1 {
            f("Show {0} hidden session", &[&m.hidden])
        } else {
            f("Show {0} hidden sessions", &[&m.hidden])
        };
        y += link(&g, &mut hits, pal, &label, None, y, Action::UnhideAll)?;
    }
    if hooks_tip {
        let h = link(&g, &mut hits, pal, t("Turn on hooks for instant feedback"), None, y, Action::EnableTracking)?;
        dismiss(&g, &mut hits, pal, y, h, Action::HideHooksTip, t("Don't show again"))?;
        hits.help(t("Claude Code hooks stay in Settings → Sessions"));
        y += h;
    }
    let side_end = y + PAD - 4.0;
    let mut height = side_end;
    if let Some(h) = body_max {
        end_scrolling(&mut hits, body_first, pal, body_top, h, height + body_scroll - body_top, body_scroll);
        height = body_top + h;
    }
    let side_hits = body_first..hits.list.len();
    let list = match list {
        Some(list) => list,
        None => {
            hits.col = Column { x: WIDTH, w: SESSIONS_W };
            let list = sessions(&g, &mut hits, pal, m, v, icon.as_ref(), body_top)?;
            height = height.max(list.end + PAD - 4.0);
            if let Some(c) = c {
                c.fill_rect(WIDTH, body_top, 1.0, height - PAD - body_top, pal.divider);
            }
            list
        }
    };
    let list_end = list.end + PAD - 4.0;
    if let (Some(c), Some(hit)) = (c, focus.and_then(|(i, _)| hits.list.get(i))) {
        frame::focus_ring(c, hit, pal.text);
    }
    if let (Some(c), Some(tip)) = (c, hits.tip.take()) {
        draw_tip(&g, c, pal, &tip, width, height)?;
    }
    Ok(Layout {
        height,
        hits: hits.list,
        list_h: list.h,
        list_top: list.top,
        list_hits: list.hits,
        body_top,
        body_first,
        side_end,
        list_end,
        side_hits,
    })
}

/// Where the session list is, once laid out.
struct List {
    /// Where the rows start, their height (scrolled or not) and their hits.
    top: f32,
    h: f32,
    hits: std::ops::Range<usize>,
    /// Where the part ends, with the links under the rows.
    end: f32,
}

/// The sessions from `y` on, in the column `hits.col`: the heading, the rows and the link to more.
fn sessions(
    g: &gfx::Gfx,
    hits: &mut Hits,
    pal: &Palette,
    m: &Model,
    v: &View,
    icon: Option<&gfx::Icon>,
    mut y: f32,
) -> Result<List> {
    let (c, col) = (hits.canvas, hits.col);
    let list_max = if v.all { None } else { v.list_max };
    // Twice as many rows in a column of their own.
    let more = if v.wide { 2 } else { 1 };
    let header = g.text(t("Sessions"), 14.0, SEMIBOLD, None)?;
    let states = || m.sessions.iter().map(|r| (r.status, r.agents));
    let room = col.inner() - header.width - 12.0;
    let mut summary = g.text(&counts(states()), 12.0, NORMAL, None)?;
    if summary.width > room {
        // Too long with everything at once: the idle ones matter least.
        summary = g.text(&active(states()), 12.0, NORMAL, Some(room))?;
    }
    if let Some(c) = c {
        c.text(&header, col.left(), y, pal.text);
        c.text(&summary, col.right() - summary.width, y + (header.height - summary.height) / 2.0, pal.text_dim);
    }
    y += header.height + 6.0;

    if m.tracking == tracking::State::Outdated {
        y += link(g, hits, pal, t("Repair session hooks"), None, y, Action::EnableTracking)? + 4.0;
    }
    let (active, idle): (Vec<&SessionRow>, Vec<&SessionRow>) =
        m.sessions.iter().partition(|r| r.status != Status::Idle);
    if m.sessions.is_empty() {
        let t = g.text(t("No agent sessions."), 12.0, NORMAL, Some(col.inner()))?;
        if let Some(c) = c {
            c.text(&t, col.left(), y, pal.text_dim);
        }
        y += t.height + 6.0;
    }
    // Collapsed, the first few rows; expanded, all of them.
    let collapsed_active = active.len().min(MAX_ACTIVE_ROWS * more);
    let collapsed_idle = idle.len().min((MAX_ROWS * more).saturating_sub(collapsed_active));
    let cut = m.sessions.len() - collapsed_active - collapsed_idle;
    let (active_shown, idle_shown) =
        if v.expanded { (active.len(), idle.len()) } else { (collapsed_active, collapsed_idle) };
    // When the flyout wouldn't fit on the screen, the rows scroll inside `list_max`.
    let list_top = y;
    let scroll = if list_max.is_some() { v.scroll } else { 0.0 };
    let first_hit = hits.list.len();
    if let (Some(c), Some(h)) = (c, list_max) {
        c.push_clip(col.x, list_top, col.w, h);
    }
    y -= scroll;
    for (i, row) in active.iter().take(active_shown).enumerate() {
        y += if i > 0 { ROW_GAP } else { 0.0 };
        y += session_row(g, hits, pal, row, icon, m.pulse, m.now, y, i + 1, false)?;
    }
    if idle_shown > 0 {
        let t = g.text(t("Recent"), 12.0, SEMIBOLD, None)?;
        y += if active_shown > 0 { 8.0 } else { 0.0 };
        if let Some(c) = c {
            c.text(&t, col.left(), y, pal.text_dim);
        }
        y += t.height + 2.0;
        for (i, row) in idle.iter().take(idle_shown).enumerate() {
            y += if i > 0 { ROW_GAP } else { 0.0 };
            y += session_row(g, hits, pal, row, icon, m.pulse, m.now, y, 100 + i, true)?;
        }
    }
    let list_h = y - (list_top - scroll);
    let list_hits = first_hit..hits.list.len();
    y = list_top + list_max.map_or(list_h, |h| h.min(list_h));
    if let Some(h) = list_max {
        end_scrolling(hits, first_hit, pal, list_top, h, list_h, scroll);
    }
    let not_shown = m.sessions.len() - active_shown - idle_shown;
    if not_shown > 0 {
        y += 2.0 + link(g, hits, pal, &f("+{0} more", &[&not_shown]), None, y + 2.0, Action::MoreSessions)?;
    } else if v.expanded && cut > 0 {
        y += 2.0 + link(g, hits, pal, t("Show fewer"), None, y + 2.0, Action::FewerSessions)?;
    }
    Ok(List { top: list_top, h: list_h, hits: list_hits, end: y })
}

/// The end of a part that scrolls: `h` of its `content_h` show from `top` on, `scroll` down.
fn end_scrolling(hits: &mut Hits, first: usize, pal: &Palette, top: f32, h: f32, content_h: f32, scroll: f32) {
    // What's scrolled out of view can't be clicked; its hits shrink to
    // nothing (instead of going away, so hover indices stay the same).
    for hit in hits.list.iter_mut().skip(first) {
        let (from, to) = (hit.y.max(top), (hit.y + hit.h).min(top + h));
        hit.y = from;
        hit.h = (to - from).max(0.0);
    }
    if let Some(c) = hits.canvas {
        c.pop_clip();
        if content_h > h {
            let thumb = (h * h / content_h).max(24.0).min(h);
            let y = top + (h - thumb) * (scroll / (content_h - h)).clamp(0.0, 1.0);
            let x = hits.col.x + hits.col.w - 6.0;
            c.fill_round_rect(x, y, 3.0, thumb, 1.5, pal.faint(pal.text_dim, 0.45));
        }
    }
}

/// What a screen reader says a session's row is: its title, state, window and tag,
/// as the row shows them.
fn row_name(row: &SessionRow) -> String {
    let tag = row.other.map(Provider::name).or_else(|| row.archived.then_some(t("archived"))).unwrap_or_default();
    let parts = [row.title.as_str(), row.status_text.as_str(), row.workspace.as_str(), tag];
    parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")
}

/// One session row. Full rows: title and status, then the VS Code window and
/// details. Compact rows (idle sessions): one line. Returns the row's height.
#[allow(clippy::too_many_arguments, reason = "a row's session, icon, animation, position and group")]
fn session_row(
    g: &gfx::Gfx,
    hits: &mut Hits,
    pal: &Palette,
    row: &SessionRow,
    icon: Option<&gfx::Icon>,
    pulse: f32,
    now: i64,
    y: f32,
    group: usize,
    compact: bool,
) -> Result<f32> {
    const ICON: f32 = 14.0;
    // A third line for the branch's merge request, a context getting full and
    // background work still running.
    let watching = row.watching.as_deref().filter(|_| !compact);
    let change = row.change.as_ref().filter(|_| !compact);
    let full = row.context.filter(|_| !compact);
    let h = if compact {
        RECENT_ROW_H
    } else if watching.is_some() || change.is_some() || full.is_some() {
        ROW_H + WATCH_H
    } else {
        ROW_H
    };
    let col = hits.col;
    let (x0, w) = (col.x + INSET, col.w - 2.0 * INSET);
    let close = g.text("✕", 11.0, NORMAL, None)?;
    let close_w = TOOL_W;
    let (tools_y, close_x) = (y + 3.0, x0 + w - close_w - 3.0);
    let row_hovered = hits.group_hovered(group);
    // Other providers' sessions can't be hidden or pinned: they have their statistics' and
    // Codex's live view's button only.
    let buttons = row.other.is_none();
    let stats_only = row.other.is_some();
    let close_hovered = buttons && hits.next_hovered();
    // The row's buttons, for screen readers: their names say whose they are.
    let whose = if row.title.is_empty() { &row.workspace } else { &row.title };
    // The buttons come first so they win over the row underneath.
    if buttons {
        let name = f("Hide {0}", &[whose]);
        hits.push(close_x, tools_y, close_w, TOOL_H, group, Action::Hide(row.id.clone()), name);
    }
    let stats = g.glyph('\u{E9D2}', 12.0)?;
    let stats_x = if stats_only { close_x } else { close_x - close_w };
    let stats_hovered = (buttons || stats_only) && hits.next_hovered();
    if buttons || stats_only {
        let name = f("Statistics of {0}", &[whose]);
        hits.push(stats_x, tools_y, close_w, TOOL_H, group, Action::Stats(Some(row.id.clone())), name);
    }
    // Pin (or unpin) to the taskbar.
    let pin = g.glyph(if row.pinned { '\u{E77A}' } else { '\u{E718}' }, 12.0)?;
    let pin_x = stats_x - close_w;
    let pin_hovered = buttons && hits.next_hovered();
    if buttons {
        let name = f("Pin {0} to the taskbar", &[whose]);
        hits.push(pin_x, tools_y, close_w, TOOL_H, group, Action::Pin(row.id.clone()), name);
        if let Some(pin) = hits.list.last_mut() {
            pin.desc.state = Some(row.pinned);
        }
    }
    // Its live view, while that extension is on.
    let live = row.live;
    let eye = g.glyph('\u{E890}', 12.0)?;
    let live_x = if stats_only { stats_x } else { pin_x } - close_w;
    let live_hovered = live && hits.next_hovered();
    if live {
        let name = f("Live view of {0}", &[whose]);
        hits.push(live_x, tools_y, close_w, TOOL_H, group, Action::Live(row.id.clone()), name);
        hits.help(t("What its agent writes, as it writes it"));
        if live_hovered {
            hits.tip = Some(Tip {
                x: live_x + close_w / 2.0,
                y: y + h,
                above: y,
                title: t("Live view").to_string(),
                note: String::new(),
                lines: vec![(t("What its agent writes, as it writes it").to_string(), Ink::Dim)],
                ..Tip::default()
            });
        }
    }

    // Archived sessions are faded, unless they need the user; the buttons are not.
    let fade = if row.archived && row.status != Status::NeedsInput { ARCHIVED_OPACITY } else { 1.0 };
    if let Some(c) = hits.canvas {
        // Under everything else of the row: it's solid with a contrast theme.
        if row_hovered {
            c.fill_round_rect(x0, y, w, h, ROUND, pal.row_hover);
        }
        c.set_opacity(fade);
        // What the user missed, at a glance: a faint red behind a waiting session
        // whose cache runs out (or ran out), a faint green behind one done and not
        // looked at yet.
        if let Some(tint) = missed(row) {
            let color = match tint {
                Missed::Cache => pal.crit,
                Missed::Done => pal.done,
            };
            c.fill_round_rect(x0, y, w, h, ROUND, pal.wash(color, 0.10));
        }
    }

    let text_x = col.left() + 16.0;
    // The request's pill comes before the row's own click area, so a click on it opens it.
    let line_y = y + ROW_H - 6.0;
    let mut pill_x = text_x - 6.0;
    if let Some(ch) = change {
        let t = g.text(&ch.text, 11.5, NORMAL, Some(col.right() - text_x - 12.0))?;
        let (w, h) = (t.width + 12.0, t.height + 4.0);
        let hovered = hits.next_hovered();
        // A click opens it; a branch's own pipeline has nothing to open, only its tooltip.
        let action = ch.url.clone().map_or(Action::Note, Action::Open);
        hits.push(pill_x, line_y, w, h, group, action, ch.text.clone());
        hits.help(ch.tip.title.clone());
        if hovered {
            hits.tip = Some(Tip {
                x: pill_x + w / 2.0,
                y: line_y + h + 4.0,
                above: line_y - 2.0,
                title: ch.tip.title.clone(),
                note: String::new(),
                lines: ch.tip.lines(now),
                ..Tip::default()
            });
        }
        if let Some(c) = hits.canvas {
            let color = checks_color(pal, ch.checks, ch.merged);
            c.fill_round_rect(pill_x, line_y, w, h, h / 2.0, pal.wash(color, if hovered { 0.26 } else { 0.14 }));
            c.text(&t, pill_x + 6.0, line_y + 2.0, color);
        }
        pill_x += w + 6.0;
    }
    if let Some(fill) = full {
        let percent = format!("{:.0}", fill.share * 100.0);
        let text = if fill.soon {
            f("Context {0}% full · compacts soon", &[&percent])
        } else {
            f("Context {0}% full", &[&percent])
        };
        let t = g.text(&text, 11.5, NORMAL, None)?;
        let (w, h) = (t.width + 12.0, t.height + 4.0);
        if let Some(c) = hits.canvas {
            let color = if fill.soon { pal.crit } else { pal.warn };
            c.fill_round_rect(pill_x, line_y, w, h, h / 2.0, pal.wash(color, 0.14));
            c.text(&t, pill_x + 6.0, line_y + 2.0, color);
        }
        pill_x += w + 6.0;
    }
    let right = col.right();
    let icon = icon.filter(|_| row.vscode);
    // Sessions in a terminal: a prompt symbol where VS Code's icon would be.
    let term = (!row.vscode).then(|| g.glyph('\u{E756}', 12.0)).transpose()?;
    let icon_w = if icon.is_some() || term.is_some() { ICON + 5.0 } else { 0.0 };
    let status = g.text(&row.status_text, 12.0, NORMAL, None)?;
    // Running subagents: a badge before the state, whatever the state (a done
    // turn can leave background agents working).
    let agents = (row.agents > 0).then(|| g.text(&subagents_label(row.agents), 11.0, NORMAL, None)).transpose()?;
    const AGENTS_GAP: f32 = 6.0;
    let agents_w = agents.as_ref().map_or(0.0, |t| t.width + 10.0 + AGENTS_GAP);
    // Ends `AGENTS_GAP` before `x_end`, centred on `mid`.
    let draw_agents = |c: &Canvas, x_end: f32, mid: f32| {
        if let Some(t) = &agents {
            let (w, h) = (t.width + 10.0, t.height + 2.0);
            let x = x_end - AGENTS_GAP - w;
            c.fill_round_rect(x, mid - h / 2.0, w, h, h / 2.0, pal.wash(pal.working, 0.16));
            c.text(t, x + 5.0, mid - t.height / 2.0, pal.working);
        }
    };
    let status_w = status.width + agents_w;
    let watch = watching
        .map(|w| g.text(&f("👀 Watching: {0}", &[&w]), 11.5, NORMAL, Some((right - pill_x - 12.0).max(40.0))))
        .transpose()?;
    if let (Some(c), Some(t)) = (hits.canvas, &watch) {
        let (w, h) = (t.width + 12.0, t.height + 4.0);
        c.fill_round_rect(pill_x, line_y, w, h, h / 2.0, pal.wash(pal.working, 0.14));
        c.text(t, pill_x + 6.0, line_y + 2.0, pal.working);
    }
    let color = pal.status(row.status);
    let dot = |c: &Canvas, cy: f32| match row.status {
        Status::Working => c.stroke_circle(col.left() + 4.0, cy, 3.6, 1.5, color),
        Status::Done if row.seen => c.stroke_circle(col.left() + 4.0, cy, 3.6, 1.5, color),
        Status::Idle => c.stroke_circle(col.left() + 4.0, cy, 3.0, 1.2, color),
        _ => c.fill_circle(col.left() + 4.0, cy, 4.0, color),
    };
    let status_color = match row.status {
        Status::Idle => pal.text_dim,
        Status::NeedsInput if row.urgent => pal.crit,
        Status::Done if row.seen => pal.faint(color, 0.75),
        _ => color,
    };
    // Prompt cache timer, a clock and the time left like in the Claude Code
    // extension: dim while there's time, red and glowing near the end, then a
    // faded yellow once the cache is gone (the next prompt re-reads everything).
    const CLOCK: f32 = 12.0;
    let cache = match row.cache_left {
        Some(left) if left > 0 => {
            let warn = left <= CACHE_WARN_SECS;
            Some((cache_time(left), warn, if warn { pal.crit } else { pal.text_dim }))
        }
        Some(_) if !compact => Some((t("expired").to_string(), false, pal.faint(pal.warn, 0.65))),
        _ => None,
    };
    let cache = cache.map(|(t, warn, color)| g.text(&t, 12.0, NORMAL, None).map(|t| (t, warn, color))).transpose()?;
    let cache_w = cache.as_ref().map_or(0.0, |(t, _, _)| CLOCK + 4.0 + t.width + 12.0);
    let draw_cache = |c: &Canvas, x: f32, y: f32| {
        if let Some((t, warn, color)) = &cache {
            let color = *color;
            if *warn {
                let w = CLOCK + 4.0 + t.width;
                c.fill_round_rect(
                    x - 4.0,
                    y - 1.0,
                    w + 8.0,
                    t.height + 2.0,
                    4.0,
                    pal.wash(pal.crit, 0.10 + 0.25 * pulse),
                );
            }
            c.clock(x + CLOCK / 2.0, y + t.height / 2.0, CLOCK / 2.0 - 0.5, color);
            c.text(t, x + CLOCK + 4.0, y, color);
        }
    };

    // "archived" tag after the window name for sessions archived in the extension.
    let tag = row.archived.then_some(t("archived"));
    // Its agent's mark, under the status dot; in a row of one line before the name.
    let (sign, mark_color) = crate::widget::mark(row.other.unwrap_or(Provider::Claude), pal);
    let mark = g.text(sign, 12.0, NORMAL, None)?;
    let draw_mark = |c: &Canvas, x: f32, mid: f32| c.text(&mark, x, mid - mark.height / 2.0, mark_color);
    let tag = tag.map(|t| g.text(t, 11.0, NORMAL, None)).transpose()?;
    let tag_w = tag.as_ref().map_or(0.0, |t| t.width + 14.0);
    let draw_tag = |c: &Canvas, x: f32, mid: f32| {
        if let Some(t) = &tag {
            let (w, h) = (t.width + 10.0, t.height + 2.0);
            c.stroke_round_rect(x + 0.5, mid - h / 2.0, w - 1.0, h, h / 2.0, 1.0, pal.faint(pal.text_dim, 0.6));
            c.text(t, x + 5.0, mid - t.height / 2.0, pal.text_dim);
        }
    };

    if compact {
        let mark_x = text_x + icon_w;
        let icon_w = icon_w + mark.width + 5.0;
        let name = g.text(
            &row.workspace,
            13.0,
            SEMIBOLD,
            Some((right - text_x - icon_w - tag_w - status_w - 10.0).max(40.0)),
        )?;
        let line_y = y + (h - name.height) / 2.0;
        let title_x = text_x + icon_w + name.width + 8.0 + tag_w;
        let room = right - title_x - status_w - cache_w - 10.0;
        let title = (room > 24.0).then(|| g.text(&row.title, 12.0, NORMAL, Some(room))).transpose()?;
        if let Some(c) = hits.canvas {
            dot(c, line_y + name.height / 2.0);
            if let Some(icon) = icon {
                c.icon(icon, text_x, line_y + (name.height - ICON) / 2.0, ICON);
            }
            if let Some(t) = &term {
                c.text(t, text_x + (ICON - t.width) / 2.0, line_y + (name.height - t.height) / 2.0, pal.text_dim);
            }
            c.text(&name, text_x + icon_w, line_y, pal.text);
            draw_mark(c, mark_x, line_y + name.height / 2.0);
            draw_tag(c, text_x + icon_w + name.width + 6.0, line_y + name.height / 2.0);
            if let Some(t) = &title {
                c.text(t, title_x, line_y + (name.height - t.height) / 2.0, pal.text_dim);
            }
            c.text(&status, right - status.width, line_y + (name.height - status.height) / 2.0, status_color);
            draw_agents(c, right - status.width, line_y + name.height / 2.0);
            if let Some((t, _, _)) = &cache {
                draw_cache(c, right - status_w - cache_w + 4.0, line_y + (name.height - t.height) / 2.0);
            }
        }
    } else {
        let top = y + 6.0;
        let title = g.text(&row.title, 13.0, SEMIBOLD, Some((right - text_x - status_w - 10.0).max(40.0)))?;
        let second_y = top + title.height + 2.0;
        let details = (!row.details.is_empty()).then(|| g.text(&row.details, 12.0, NORMAL, None)).transpose()?;
        let details_w = details.as_ref().map_or(0.0, |d| d.width + 10.0) + cache_w;
        let name =
            g.text(&row.workspace, 12.0, NORMAL, Some((right - text_x - icon_w - tag_w - details_w).max(40.0)))?;
        if let Some(c) = hits.canvas {
            dot(c, top + title.height / 2.0);
            c.text(&title, text_x, top, pal.text);
            c.text(&status, right - status.width, top + (title.height - status.height) / 2.0, status_color);
            draw_agents(c, right - status.width, top + title.height / 2.0);
            if let Some(icon) = icon {
                c.icon(icon, text_x, second_y + (name.height - ICON) / 2.0, ICON);
            }
            if let Some(t) = &term {
                c.text(t, text_x + (ICON - t.width) / 2.0, second_y + (name.height - t.height) / 2.0, pal.text_dim);
            }
            c.text(&name, text_x + icon_w, second_y, pal.text_dim);
            let under_dot = col.left() + 4.0 - mark.width / 2.0;
            draw_mark(c, under_dot, second_y + name.height / 2.0);
            draw_tag(c, text_x + icon_w + name.width + 6.0, second_y + name.height / 2.0);
            if let Some(d) = &details {
                c.text(d, right - cache_w - d.width, second_y, pal.text_dim);
            }
            draw_cache(c, right - cache_w + 12.0, second_y);
        }
    }
    if let Some(c) = hits.canvas {
        c.set_opacity(1.0);
        if row_hovered && (buttons || stats_only) {
            // Each button shows its own colour when pointed at: hide red,
            // statistics purple, pin blue (a pinned session's pin stays blue).
            // They lie on a solid plate over the line's end: nothing in the row moves for them.
            let from = if live {
                live_x
            } else if buttons {
                pin_x
            } else {
                stats_x
            };
            let plate = close_x + close_w - from;
            c.fill_round_rect(from, tools_y, plate, TOOL_H, ROUND, pal.surface);
            c.fill_round_rect(from, tools_y, plate, TOOL_H, ROUND, pal.button);
            c.stroke_round_rect(from + 0.5, tools_y + 0.5, plate - 1.0, TOOL_H - 1.0, ROUND, 1.0, pal.divider);
            let button = |t: &gfx::Text, x: f32, hovered: bool, color: crate::theme::Color, on: bool| {
                if hovered {
                    c.fill_round_rect(x, tools_y, close_w, TOOL_H, ROUND, pal.wash(color, 0.22));
                }
                let ink = if hovered || on { color } else { pal.button_text };
                c.text(t, x + (close_w - t.width) / 2.0, tools_y + (TOOL_H - t.height) / 2.0, ink);
            };
            if buttons {
                button(&close, close_x, close_hovered, pal.crit, false);
                button(&pin, pin_x, pin_hovered, pal.accent, row.pinned);
            }
            if live {
                button(&eye, live_x, live_hovered, pal.done, false);
            }
            button(&stats, stats_x, stats_hovered, pal.plan_to, false);
        }
    }
    hits.push(x0, y, w, h, group, Action::Session(row.id.clone()), row_name(row));
    hits.help(row.details.clone());
    Ok(h)
}

/// How the flyout's weekly bar shows the days (Settings → Limits → Weekly bar).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WeekBar {
    /// Seven equal columns, one per day, each filled by what its day used of its budget.
    #[default]
    Days,
    /// The bar is the week's limit, filled to its percentage, each day as wide as its
    /// budget (a day that's over as wide as what it used; today over it too, the
    /// days after it sharing what's left of the week).
    Budgets,
}

/// Where the weekly bar's days are: each day's place (x, width), how full it is
/// and how much of it the soft "time passed" fill covers (0 to 1), and where the
/// "now" marker goes.
type BarLayout = (Vec<(f32, f32)>, Vec<f32>, Vec<f32>, f32);

/// The weekly bar: the window's days (local midnight to midnight, see
/// `forecast::day_spans`), today outlined, weekday names below, drawn as
/// [`WeekBar`] says. Pointing at a day shows its budget and use; a day that
/// used more than its budget is yellow (today: its part of the bar and its
/// outline; days before: their name). Returns the y below it.
#[allow(clippy::too_many_arguments, reason = "whose week it is, how it's shown and where")]
fn week_bar(
    g: &gfx::Gfx,
    hits: &mut Hits,
    pal: &Palette,
    who: Provider,
    plan: &forecast::Plan,
    used: f64,
    style: WeekBar,
    y: f32,
) -> Result<f32> {
    const GAP: f32 = 3.0;
    const H: f32 = 6.0;
    let c = hits.canvas;
    let inner = WIDTH - 2.0 * PAD;
    // Named by the middle of the day: a day with a few hours of the next or the
    // day before is still its own calendar day.
    let names: Vec<String> = plan.days.iter().map(|d| timefmt::weekday(d.begin + (d.end - d.begin) / 2)).collect();
    let label_h = g.text(&names[0], 10.5, SEMIBOLD, None)?.height;
    let today_day = plan.today_day();
    let passed = today_day.passed(plan.now);
    let (places, fills, ghosts, marker): BarLayout = match style {
        WeekBar::Days => {
            let w = (inner - 6.0 * GAP) / 7.0;
            let places: Vec<(f32, f32)> = (0..7).map(|i| (PAD + i as f32 * (w + GAP), w)).collect();
            let fills = plan
                .days
                .iter()
                .map(|d| match (d.used, d.budget > 0.0) {
                    (Some(u), true) => (u / d.budget) as f32,
                    (Some(u), false) if u > 0.0 => 1.0,
                    _ => 0.0,
                })
                .collect();
            // The time passed: all of the days before, today's part of today.
            let ghosts = (0..7)
                .map(|i| match i.cmp(&plan.today) {
                    std::cmp::Ordering::Less => 1.0,
                    std::cmp::Ordering::Equal => passed as f32,
                    std::cmp::Ordering::Greater => 0.0,
                })
                .collect();
            let (x, w) = places[plan.today];
            (places, fills, ghosts, x + w * passed as f32)
        }
        WeekBar::Budgets => {
            // Where each day starts and ends on the week's percentage: days before
            // today from the readings, today and the days after by their budgets.
            let mut bounds = [0.0f64; 8];
            bounds[0] = plan.days[0].before.unwrap_or(0.0);
            for i in 1..=plan.today {
                let known = if i == plan.today { plan.days[i].before.or(Some(used)) } else { plan.days[i].before };
                bounds[i] = known.unwrap_or(bounds[i - 1]).max(bounds[i - 1]);
            }
            // Today over its budget: as wide as what it used, and the days after
            // share what's left of the week, each by its budget, so the bar still
            // ends where it did.
            let budgets_from = |from: usize| plan.days.iter().skip(from).map(|d| d.budget.max(0.0)).sum::<f64>();
            let end = bounds[plan.today] + budgets_from(plan.today);
            bounds[plan.today + 1] = (bounds[plan.today] + today_day.budget.max(0.0)).max(used);
            let later = budgets_from(plan.today + 1);
            let squeeze = if later > 0.0 { ((end - bounds[plan.today + 1]) / later).clamp(0.0, 1.0) } else { 0.0 };
            for i in plan.today + 1..7 {
                bounds[i + 1] = bounds[i] + plan.days[i].budget.max(0.0) * squeeze;
            }
            // Without what was used before its first day is known to begin (the plan changed since):
            // no day shows that, and the bar fills its width.
            let total = (bounds[7].max(used) - bounds[0]).max(1e-9);
            let shown = |i: usize| bounds[i + 1] - bounds[i] > total * 1e-3;
            let gaps = ((0..7).filter(|&i| shown(i)).count().max(1) - 1) as f32 * GAP;
            let scale = (inner - gaps) / total as f32;
            let mut x = PAD;
            let mut places = Vec::with_capacity(7);
            for i in 0..7 {
                let w = if shown(i) { (bounds[i + 1] - bounds[i]) as f32 * scale } else { 0.0 };
                places.push((x, w));
                if w > 0.0 {
                    x += w + GAP;
                }
            }
            let part = |at: f64, i: usize| ((at - bounds[i]) / (bounds[i + 1] - bounds[i]).max(1e-9)).clamp(0.0, 1.0);
            let fills = (0..7).map(|i| part(used, i) as f32).collect();
            // Where today's budget, spread over the day, would be now.
            let due = bounds[plan.today] + today_day.budget.max(0.0) * passed;
            let ghosts = (0..7).map(|i| part(due, i) as f32).collect();
            let (x, w) = places[plan.today];
            (places, fills, ghosts, x + w * part(due, plan.today) as f32)
        }
    };
    let group = if who == Provider::Claude { 2000 } else { 2100 };
    for (i, name) in names.iter().enumerate() {
        let (x, w) = places[i];
        let today = i == plan.today;
        if w <= 0.0 && !today {
            continue;
        }
        let over = plan.days[i].over();
        // Today ahead of its pace (its budget spread over its hours) warns like over it.
        let warn = over || (today && plan.today_over_pace());
        let day = g.text(name, 10.5, if today { SEMIBOLD } else { NORMAL }, None)?;
        // The day and its name, a little more than the bar, to point at.
        let hovered = hits.next_hovered();
        let (title, note, lines) = day_tip(plan, i, name);
        let said = [note.clone()].into_iter().chain(lines.iter().map(|(l, _)| l.clone()));
        let said: Vec<String> = said.filter(|l| !l.is_empty()).collect();
        hits.push(
            x - GAP / 2.0,
            y - 5.0,
            w + GAP,
            H + 8.0 + label_h + 2.0,
            group + i,
            Action::Day(who, i),
            title.clone(),
        );
        hits.help(said.join(". "));
        if hovered {
            hits.tip = Some(Tip {
                x: x + w / 2.0,
                y: y + H + 3.0 + label_h + 6.0,
                above: y - 6.0,
                title,
                note,
                lines,
                ..Tip::default()
            });
        }
        if let Some(c) = c {
            c.fill_round_rect(x, y, w.max(H), H, H / 2.0, pal.track);
            if ghosts[i] > 0.0 {
                c.fill_round_rect(x, y, (w * ghosts[i]).max(H), H, H / 2.0, pal.wash(pal.accent, 0.22));
            }
            let fill_color = ink(pal, day_tone(plan, i));
            let fill = fills[i].clamp(0.0, 1.0);
            if fill > 0.0 {
                c.fill_round_rect(x, y, (w * fill).max(H), H, H / 2.0, fill_color);
            }
            // What a day used over its budget, darker: from where its budget ends, with a
            // straight edge there (the fill clipped), and the fill's own round end.
            if let Some(from) = over_from(&plan.days[i]) {
                let (start, end) = (x + w * from, x + w * fill);
                if end - start >= 1.0 {
                    c.push_clip(start, y, end - start + 1.0, H);
                    c.fill_round_rect(x, y, (w * fill).max(H), H, H / 2.0, fill_color.darker(0.35));
                    c.pop_clip();
                }
            }
            if today {
                let ring = if warn { pal.warn } else { pal.accent };
                c.stroke_round_rect(x - 1.5, y - 1.5, w.max(H) + 3.0, H + 3.0, (H + 3.0) / 2.0, 1.0, ring);
            }
            if hovered {
                c.fill_round_rect(x - 1.5, y + H + 2.0, w.max(H) + 3.0, label_h + 2.0, 4.0, pal.row_hover);
            }
            let color = match (warn, today) {
                (true, _) => pal.warn,
                (false, true) => pal.text,
                (false, false) => pal.text_dim,
            };
            // A name wider than its day: its first letter, or nothing where even
            // that doesn't fit. Today's is always whole.
            let short = if today || day.width <= w + GAP {
                None
            } else {
                name.chars().next().map(|first| g.text(&first.to_string(), 10.5, NORMAL, None)).transpose()?
            };
            match short {
                None if today || day.width <= w + GAP => c.text(&day, x + (w - day.width) / 2.0, y + H + 3.0, color),
                Some(s) if s.width <= w + GAP => c.text(&s, x + (w - s.width) / 2.0, y + H + 3.0, color),
                _ => {}
            }
        }
    }
    // "Now": a small marker where the time passed (or today's due use) ends.
    if let Some(c) = c {
        c.fill_round_rect(marker - 1.5, y - 3.0, 3.0, H + 6.0, 1.5, pal.accent);
        c.fill_circle(marker, y - 4.0, 2.5, pal.accent);
    }
    Ok(y + H + 3.0 + label_h + 4.0)
}

/// The colour a tone is drawn in.
fn ink(pal: &Palette, tone: Ink) -> crate::theme::Color {
    match tone {
        Ink::Dim => pal.text_dim,
        Ink::Good => pal.done,
        Ink::Warn => pal.warn,
        Ink::Bad => pal.crit,
    }
}

/// The space between a tooltip's two columns.
const TIP_COLUMNS: f32 = 16.0;

/// A small tooltip under what it's about (above it when there's no room
/// below, `bottom` being the flyout's end), kept inside the flyout, `width` wide.
fn draw_tip(g: &gfx::Gfx, c: &Canvas, pal: &Palette, tip: &Tip, width: f32, bottom: f32) -> Result<()> {
    let max = WIDTH - PAD - 20.0;
    let title = g.text(&tip.title, 12.0, SEMIBOLD, Some(max))?;
    let note = (!tip.note.is_empty()).then(|| g.text(&tip.note, 12.0, NORMAL, Some(max))).transpose()?;
    // The note on the title's line, if it fits there.
    let beside = title.width + note.as_ref().map_or(0.0, |n| 5.0 + n.width);
    let note_beside = beside <= max;
    let head_w = if note_beside { beside } else { title.width.max(note.as_ref().map_or(0.0, |n| n.width)) };
    let lines = &tip.lines;
    let texts = lines.iter().map(|(l, _)| g.text(l, 12.0, NORMAL, Some(max))).collect::<Result<Vec<_>>>()?;
    // The rows' two columns; a long value is cut, then a long label.
    let mut rows = Vec::new();
    for r in &tip.rows {
        let weight = if r.heading { SEMIBOLD } else { NORMAL };
        let label = g.text(&r.label, 12.0, weight, Some(max * 0.6))?;
        let value = g.text(&r.value, 12.0, NORMAL, Some(max - label.width - TIP_COLUMNS))?;
        rows.push((label, value, r));
    }
    let widest = rows.iter().map(|(l, v, _)| l.width + v.width + TIP_COLUMNS).fold(head_w, f32::max);
    let w = texts.iter().map(|t| t.width).fold(widest, f32::max) + 20.0;
    let gap = |i: usize, r: &TipRow| if r.heading && i > 0 { 5.0 } else { 0.0 };
    let rows_h: f32 = rows.iter().enumerate().map(|(i, (l, v, r))| l.height.max(v.height) + 1.0 + gap(i, r)).sum();
    let note_h = note.as_ref().filter(|_| !note_beside).map_or(0.0, |n| n.height + 1.0);
    let h = title.height + note_h + texts.iter().map(|t| t.height + 1.0).sum::<f32>() + rows_h + 14.0;
    let y = if tip.y + h > bottom - 4.0 { (tip.above - h - 2.0).max(4.0) } else { tip.y };
    let x = tip.x;
    let left = (x - w / 2.0).clamp(PAD / 2.0, (width - PAD / 2.0 - w).max(PAD / 2.0));
    let shadow = crate::theme::Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    c.fill_round_rect(left, y + 2.0, w, h, 6.0, pal.wash(shadow, 0.25));
    c.fill_round_rect(left, y, w, h, 6.0, pal.card_hover);
    c.stroke_round_rect(left + 0.5, y + 0.5, w - 1.0, h - 1.0, 6.0, 1.0, pal.divider.with_alpha(2.0));
    c.text(&title, left + 10.0, y + 7.0, pal.text);
    let mut ly = y + 7.0 + title.height + 1.0;
    if let Some(n) = &note {
        if note_beside {
            c.text(n, left + 10.0 + title.width + 5.0, y + 7.0 + (title.height - n.height) / 2.0, pal.text_dim);
        } else {
            c.text(n, left + 10.0, ly, pal.text_dim);
            ly += n.height + 1.0;
        }
    }
    for (t, (_, tone)) in texts.iter().zip(lines) {
        let color = ink(pal, *tone);
        c.text(t, left + 10.0, ly, color);
        ly += t.height + 1.0;
    }
    for (i, (label, value, row)) in rows.iter().enumerate() {
        ly += gap(i, row);
        let plain = if row.heading { pal.text_dim } else { pal.text };
        c.text(label, left + 10.0, ly, if row.heading { pal.text } else { pal.text_dim });
        c.text(value, left + w - 10.0 - value.width, ly, state_ink(pal, row.state, plain));
        ly += label.height.max(value.height) + 1.0;
    }
    Ok(())
}

/// "Your MRs and PRs": reference, project, title and pipeline state per row; a
/// click opens it. `short`: only how many, and how many failed. Returns where it ends.
fn mine(
    g: &gfx::Gfx,
    hits: &mut Hits,
    pal: &Palette,
    list: &[forge::Change],
    short: bool,
    now: i64,
    mut y: f32,
) -> Result<f32> {
    let inner = WIDTH - 2.0 * PAD;
    y += 6.0;
    if let Some(c) = hits.canvas {
        c.fill_rect(PAD, y, inner, 1.0, pal.divider);
    }
    y += 1.0 + 12.0;
    let head = g.text(t("Your MRs and PRs"), 14.0, SEMIBOLD, None)?;
    hits.section(g, pal, section::CHANGES.to_string(), t("Your MRs and PRs"), short, (y, head.height))?;
    if let Some(c) = hits.canvas {
        c.text(&head, PAD, y, pal.text);
    }
    if short {
        let (line, tone) = changes_line(list);
        line_end(g, hits, &line, ink(pal, tone), (y, head.height))?;
        return Ok(y + head.height + 6.0);
    }
    y += head.height + 6.0;
    for (i, ch) in list.iter().take(6).enumerate() {
        // The same words as Linux's menu (its open requests: their checks, else a draft or open).
        let state_text = crate::forge::state_text(ch);
        let state_text = state_text.as_str();
        let state = g.text(state_text, 12.0, NORMAL, None)?;
        let reference = g.text(&ch.reference(), 13.0, SEMIBOLD, None)?;
        let project = ch.project.rsplit('/').next().unwrap_or(&ch.project);
        let room = inner - reference.width - state.width - 24.0;
        let title = g.text(&format!("{project} · {}", ch.title), 12.0, NORMAL, Some(room.max(40.0)))?;
        let h = reference.height + 8.0;
        let hovered = hits.next_hovered();
        let name = format!("{} {project} · {}, {state_text}", ch.reference(), ch.title);
        hits.push(INSET, y, WIDTH - 2.0 * INSET, h, 3000 + i, Action::Open(ch.url.clone()), name);
        if hovered {
            let tip = ChangeTip::of(ch, state_text);
            hits.tip = Some(Tip {
                x: WIDTH - PAD - state.width / 2.0,
                y: y + h + 2.0,
                above: y,
                title: tip.title.clone(),
                note: String::new(),
                lines: tip.lines(now),
                ..Tip::default()
            });
        }
        if let Some(c) = hits.canvas {
            if hovered {
                c.fill_round_rect(INSET, y, WIDTH - 2.0 * INSET, h, ROUND, pal.row_hover);
            }
            let mid = y + h / 2.0;
            c.text(&reference, PAD, mid - reference.height / 2.0, pal.text);
            c.text(&title, PAD + reference.width + 8.0, mid - title.height / 2.0, pal.text_dim);
            let color = checks_color(pal, ch.checks, false);
            c.text(&state, WIDTH - PAD - state.width, mid - state.height / 2.0, color);
        }
        y += h;
    }
    Ok(y)
}

/// What a collapsed section says at the end of its heading's line (`h` high from `y`).
fn line_end(g: &gfx::Gfx, hits: &mut Hits, text: &str, color: crate::theme::Color, (y, h): (f32, f32)) -> Result<()> {
    let said = g.text(text, 12.0, NORMAL, None)?;
    if let Some(c) = hits.canvas {
        c.text(&said, WIDTH - PAD - said.width, y + (h - said.height) / 2.0, color);
    }
    // For screen readers with its name: "Mailbox · 3 unread".
    if let Some(hit) = hits.list.last_mut() {
        hit.desc.name = format!("{} · {text}", hit.desc.name);
    }
    Ok(())
}

/// The colour a state of an extension's row stands for; plain is as `plain` says.
fn state_ink(pal: &Palette, state: crate::extensions::State, plain: crate::theme::Color) -> crate::theme::Color {
    use crate::extensions::State;
    match state {
        State::Plain => plain,
        State::Ok => pal.done,
        State::Warn => pal.warn,
        State::Bad => pal.crit,
        State::Busy => pal.working,
        State::Off => pal.text_dim,
    }
}

/// One of the user's own extensions: its label as the heading (after its logo, and with how long
/// its file hasn't changed, when that's longer than it said is fine), then its rows. Only to
/// read: nothing in it can be clicked but its heading, a row with details shows them while it's
/// pointed at. `short`: only the heading, with what failed or needs a look. Returns where it ends.
fn extension(
    g: &gfx::Gfx,
    hits: &mut Hits,
    pal: &Palette,
    e: &crate::extensions::Extension,
    short: bool,
    now: i64,
    mut y: f32,
) -> Result<f32> {
    const LOGO: f32 = 15.0;
    let inner = WIDTH - 2.0 * PAD;
    let c = hits.canvas;
    y += 6.0;
    if let Some(c) = c {
        c.fill_rect(PAD, y, inner, 1.0, pal.divider);
    }
    y += 1.0 + 12.0;
    let stale = e.stale_note(now);
    // At the end of the heading's line: that it's out of date, or, collapsed, what matters most.
    let said = if short {
        extension_line(e, now)
    } else {
        stale.iter().map(|n| (n.clone(), crate::extensions::State::Warn)).collect()
    };
    // Between its parts a dot; all of them leave the label some room.
    const DOT: f32 = 14.0;
    let most = inner * 0.65 / said.len().max(1) as f32 - DOT;
    let notes = said.iter().map(|(n, _)| g.text(n, 12.0, NORMAL, Some(most))).collect::<Result<Vec<_>>>()?;
    let notes_w = notes.iter().map(|n| n.width + DOT).sum::<f32>();
    let indent = if e.icon.is_some() { LOGO + 7.0 } else { 0.0 };
    let room = inner - indent - notes_w;
    let head = g.text(&e.label, 14.0, SEMIBOLD, Some(room))?;
    let name =
        [e.label.as_str()].into_iter().chain(said.iter().map(|(n, _)| n.as_str())).collect::<Vec<_>>().join(" · ");
    hits.section(g, pal, section::extension(&e.id), &name, short, (y, head.height))?;
    if let Some(c) = c {
        if let Some(forge) = e.icon {
            crate::logo::draw(c, forge, PAD, y + (head.height - LOGO) / 2.0, LOGO, pal);
        }
        c.text(&head, PAD + indent, y, pal.text);
        let dot = g.text("·", 12.0, NORMAL, None)?;
        let mut x = WIDTH - PAD - notes_w + DOT;
        for (i, (note, (_, state))) in notes.iter().zip(&said).enumerate() {
            let note_y = y + (head.height - note.height) / 2.0;
            if i > 0 {
                c.text(&dot, x - (DOT + dot.width) / 2.0, note_y, pal.text_dim);
            }
            c.text(note, x, note_y, state_ink(pal, *state, pal.text_dim));
            x += note.width + DOT;
        }
    }
    y += head.height + 6.0;
    if short {
        return Ok(y);
    }
    for (i, row) in e.flyout.iter().enumerate() {
        // Not of a file that's out of date: what goes on now is no longer known.
        if !row.details.is_empty() && stale.is_none() {
            let end = extension_row(g, None, pal, row, stale.is_some(), i == 0, now, y)?;
            details_of(hits, pal, row, now, (y - 2.0, end - 2.0));
        }
        y = extension_row(g, c, pal, row, stale.is_some(), i == 0, now, y)?;
    }
    Ok(y)
}

/// The area of a row that has details, from `top` to `end`: pointed at, it's marked and they show.
fn details_of(hits: &mut Hits, pal: &Palette, row: &crate::extensions::Row, now: i64, (top, end): (f32, f32)) {
    let hovered = hits.next_hovered();
    // A group of its own: nothing else shows with it.
    let group = 5000 + hits.list.len();
    hits.push(
        INSET,
        top,
        WIDTH - 2.0 * INSET,
        end - top,
        group,
        Action::Note,
        format!("{}: {}", row.label, row.text(now)),
    );
    let said: Vec<String> = row.details.iter().map(|d| format!("{}: {}", d.label, d.text(now))).collect();
    hits.help(said.join(", "));
    if !hovered {
        return;
    }
    if let Some(c) = hits.canvas {
        c.fill_round_rect(INSET, top, WIDTH - 2.0 * INSET, end - top, ROUND, pal.row_hover);
    }
    let rows = row.details.iter().map(|d| TipRow {
        label: d.label.clone(),
        value: d.text(now),
        state: d.state,
        heading: matches!(d.value, crate::extensions::Value::Group(_)),
    });
    hits.tip = Some(Tip {
        x: WIDTH / 2.0,
        y: end + 2.0,
        above: top,
        title: row.label.clone(),
        note: String::new(),
        lines: Vec::new(),
        rows: rows.collect(),
    });
}

/// A row of an extension: its label, and on the right what it says. Out of date (`stale`), all
/// of it is dim, as it may no longer be so. Returns where it ends.
#[allow(clippy::too_many_arguments, reason = "the drawing's own state, then the row and how it shows")]
fn extension_row(
    g: &gfx::Gfx,
    c: Option<&Canvas>,
    pal: &Palette,
    row: &crate::extensions::Row,
    stale: bool,
    first: bool,
    now: i64,
    mut y: f32,
) -> Result<f32> {
    use crate::extensions::{State, Value};
    /// A status's dot, and what's after it.
    const DOT: f32 = 14.0;
    const GAP: f32 = 12.0;
    let inner = WIDTH - 2.0 * PAD;
    let right = WIDTH - PAD;
    let color = |state| if stale { pal.text_dim } else { state_ink(pal, state, pal.text_dim) };
    let text = if stale { pal.text_dim } else { pal.text };
    if let Value::Group(value) = &row.value {
        // Its heading, set off from the rows before it.
        y += if first { 0.0 } else { 6.0 };
        let label = g.text(&row.label, 12.0, SEMIBOLD, Some(inner * 0.6))?;
        let value = g.text(value, 12.0, NORMAL, Some(inner - label.width - GAP))?;
        if let Some(c) = c {
            c.text(&label, PAD, y, pal.text_dim);
            c.text(&value, right - value.width, y, color(row.state));
        }
        return Ok(y + label.height.max(value.height) + 4.0);
    }
    let indent = if matches!(row.value, Value::Status { .. }) { DOT } else { 0.0 };
    let label = g.text(&row.label, 13.0, NORMAL, Some(inner * 0.45 - indent))?;
    let room = inner - indent - label.width - GAP;
    let mut height = label.height;
    if let Some(c) = c {
        c.text(&label, PAD + indent, y, text);
    }
    // What's on the right, from left to right: each with its colour, and a dot before it or not.
    let mut parts = Vec::new();
    match &row.value {
        Value::Counts(counts) => {
            let each = (room + GAP) / counts.len().max(1) as f32 - GAP - DOT + 4.0;
            for n in counts {
                let state = n.shown_state();
                let ink = if state == State::Plain && !stale { pal.text } else { color(state) };
                parts.push((g.text(&n.text(), 12.0, NORMAL, Some(each))?, ink, true));
            }
        }
        Value::Status { word, .. } => {
            let word = g.text(word, 12.0, NORMAL, Some(room))?;
            let more = row.more(now);
            let left = room - word.width - GAP / 2.0;
            parts.push((word, color(row.state), false));
            if !more.is_empty() && left > 20.0 {
                parts.push((g.text(&more, 12.0, NORMAL, Some(left))?, pal.text_dim, false));
            }
            if let Some(c) = c {
                c.fill_circle(PAD + 4.0, y + label.height / 2.0, 4.0, color(row.state));
            }
        }
        _ => parts.push((g.text(&row.text(now), 12.0, NORMAL, Some(room))?, color(row.state), false)),
    }
    let mut x = right;
    for (part, ink, dot) in parts.iter().rev() {
        height = height.max(part.height);
        x -= part.width;
        if let Some(c) = c {
            c.text(part, x, y + (label.height - part.height).max(0.0) / 2.0, *ink);
        }
        if *dot {
            x -= DOT - 4.0;
            if let Some(c) = c {
                c.fill_circle(x + 3.0, y + label.height / 2.0, 3.0, *ink);
            }
            x -= GAP;
        } else {
            x -= GAP / 2.0;
        }
    }
    y += height + 4.0;
    if let Value::Progress { fraction, .. } = row.value {
        if let Some(c) = c {
            c.fill_round_rect(PAD, y, inner, 4.0, 2.0, pal.track);
            let bar = if row.state == State::Plain && !stale { pal.accent } else { color(row.state) };
            if fraction > 0.0 {
                c.fill_round_rect(PAD, y, (inner * fraction as f32).max(4.0), 4.0, 2.0, bar);
            }
        }
        y += 4.0 + 4.0;
    }
    Ok(y + 2.0)
}

/// The session mailbox: a heading with what's unread, a row per inbox with
/// unread messages (how many, how long the oldest has waited, the newest's
/// sender and topic), then the inboxes where everything was handled. A click
/// opens the inbox in Explorer. `short`: only the heading. Returns where it ends.
fn mailbox(
    g: &gfx::Gfx,
    hits: &mut Hits,
    pal: &Palette,
    mail: &crate::mailbox::Snapshot,
    short: bool,
    now: i64,
    mut y: f32,
) -> Result<f32> {
    let inner = WIDTH - 2.0 * PAD;
    y += 6.0;
    if let Some(c) = hits.canvas {
        c.fill_rect(PAD, y, inner, 1.0, pal.divider);
    }
    y += 1.0 + 12.0;
    let unread = mail.unread();
    let head = g.text(t("Mailbox"), 14.0, SEMIBOLD, None)?;
    hits.section(g, pal, section::MAILBOX.to_string(), t("Mailbox"), short, (y, head.height))?;
    if let Some(c) = hits.canvas {
        c.text(&head, PAD, y, pal.text);
    }
    let color = if unread > 0 { pal.warn } else { pal.text_dim };
    line_end(g, hits, &mail.heading(), color, (y, head.height))?;
    y += head.height + 6.0;
    if short {
        return Ok(y);
    }
    let Some(root) = &mail.root else { return Ok(y) };
    for (i, inbox) in mail.listed().enumerate() {
        let name = g.text(&inbox.name, 13.0, SEMIBOLD, None)?;
        let state = g.text(&inbox.unread_line(now), 12.0, NORMAL, None)?;
        let newest = inbox.newest();
        let newest_text = newest.clone();
        let line = newest.map(|l| g.text(&l, 12.0, NORMAL, Some(inner - 14.0))).transpose()?;
        let h = name.height + line.as_ref().map_or(0.0, |l| l.height + 1.0) + 8.0;
        let hovered = hits.next_hovered();
        let said = f("{0} · {1} unread", &[&inbox.name, &inbox.unread_count]);
        hits.push(INSET, y, WIDTH - 2.0 * INSET, h, 4000 + i, Action::Folder(inbox.path.clone()), said);
        hits.help(newest_text.clone().unwrap_or_default());
        if hovered {
            hits.tip = Some(Tip {
                x: WIDTH / 2.0,
                y: y + h + 2.0,
                above: y,
                title: f("{0} · {1} unread", &[&inbox.name, &inbox.unread_count]),
                note: String::new(),
                lines: sender_lines(inbox, now),
                ..Tip::default()
            });
        }
        if let Some(c) = hits.canvas {
            if hovered {
                c.fill_round_rect(INSET, y, WIDTH - 2.0 * INSET, h, ROUND, pal.row_hover);
            }
            let top = y + 4.0;
            c.fill_circle(PAD + 4.0, top + name.height / 2.0, 4.0, pal.warn);
            c.text(&name, PAD + 14.0, top, pal.text);
            c.text(&state, WIDTH - PAD - state.width, top + (name.height - state.height) / 2.0, pal.warn);
            if let Some(l) = &line {
                c.text(l, PAD + 14.0, top + name.height + 1.0, pal.text_dim);
            }
        }
        y += h;
    }
    // Everything handled: one line for all of them.
    if let Some(text) = mail.all_handled() {
        let line = g.text(&text, 12.0, NORMAL, Some(inner - 14.0))?;
        let h = line.height + 8.0;
        let hovered = hits.next_hovered();
        hits.push(INSET, y, WIDTH - 2.0 * INSET, h, 4999, Action::Folder(root.clone()), text.clone());
        if let Some(c) = hits.canvas {
            if hovered {
                c.fill_round_rect(INSET, y, WIDTH - 2.0 * INSET, h, ROUND, pal.row_hover);
            }
            c.fill_circle(PAD + 4.0, y + 4.0 + line.height / 2.0, 4.0, pal.done);
            c.text(&line, PAD + 14.0, y + 4.0, pal.text_dim);
        }
        y += h;
    }
    Ok(y)
}

/// What a mailbox row's tooltip says: its unread messages by sender, with
/// each one's topic and how long it has waited (newest first, a few per sender).
fn sender_lines(inbox: &crate::mailbox::Inbox, now: i64) -> Vec<(String, Ink)> {
    const PER_SENDER: usize = 3;
    const MOST: usize = 14;
    let mut lines = Vec::new();
    for (from, messages) in inbox.by_sender() {
        let count =
            if messages.len() == 1 { t("1 message").to_string() } else { f("{0} messages", &[&messages.len()]) };
        lines.push((f("{0} · {1}", &[&from, &count]), Ink::Warn));
        for m in messages.iter().take(PER_SENDER) {
            let re = if m.reply { t("Re: ") } else { "" };
            lines.push((f("   {0}{1} · {2}", &[&re, &m.topic, &timefmt::ago(now - m.at)]), Ink::Dim));
        }
        if messages.len() > PER_SENDER {
            lines.push((f("   and {0} more", &[&(messages.len() - PER_SENDER)]), Ink::Dim));
        }
        if lines.len() >= MOST {
            break;
        }
    }
    lines
}

/// Another provider's section: a heading with its mark, name, plan and how
/// fresh the numbers are (`at`), then a bar per limit. Collapsed (`id`, whether it is): only
/// the heading, with each limit's percentage. Returns where it ends.
#[allow(clippy::too_many_arguments, reason = "a row's position, its limits and how they look")]
fn other_limits(
    g: &gfx::Gfx,
    hits: &mut Hits,
    pal: &Palette,
    (provider, name): (crate::widget::Provider, &str),
    (id, short): (&str, bool),
    plan: Option<&str>,
    at: i64,
    rows: &[Part],
    now: i64,
    mut y: f32,
) -> Result<f32> {
    let inner = WIDTH - 2.0 * PAD;
    let (mark, color) = crate::widget::mark(provider, pal);
    let mark = g.text(mark, 13.0, SEMIBOLD, None)?;
    let title = g.text(name, 14.0, SEMIBOLD, None)?;
    let plan = plan.map(|p| g.text(p, 13.0, SEMIBOLD, None)).transpose()?;
    // On the right: how fresh the numbers are, or, collapsed, the numbers.
    let (as_of, as_of_color) = if short {
        let used: Vec<(&str, f64)> = rows.iter().filter_map(|p| Some((p.name, p.limit?.used_at(now)))).collect();
        let (line, most) = limits_line(&used);
        (line, if most >= 80.0 { pal.level(most) } else { pal.text })
    } else {
        (f("As of {0}", &[&timefmt::local_time(at, now - at > 20 * 3600)]), pal.text_dim)
    };
    let c = hits.canvas;
    if let Some(c) = c {
        c.fill_rect(PAD, y - 4.0, inner, 1.0, pal.divider);
    }
    hits.section(g, pal, id.to_string(), &format!("{name} · {as_of}"), short, (y + 8.0, title.height))?;
    let as_of = g.text(&as_of, 12.0, NORMAL, None)?;
    if let Some(c) = c {
        let ty = y + 8.0;
        c.text(&mark, PAD, ty + (title.height - mark.height) / 2.0, color);
        c.text(&title, PAD + mark.width + 6.0, ty, pal.text);
        if let Some(p) = &plan {
            c.text(p, PAD + mark.width + 6.0 + title.width + 8.0, ty + (title.height - p.height) / 2.0, color);
        }
        c.text(&as_of, WIDTH - PAD - as_of.width, ty + (title.height - as_of.height) / 2.0, as_of_color);
    }
    y += 8.0 + title.height + 10.0;
    if short {
        return Ok(y);
    }
    for part in rows.iter().filter(|p| p.limit.is_some()) {
        y = limit_part(g, hits, pal, part, now, y)?;
    }
    Ok(y)
}

/// One limit of an agent, as the flyout shows it ([`limit_part`]).
#[derive(Default)]
struct Part<'a> {
    name: &'a str,
    limit: Option<Limit>,
    /// Said in front of its reset.
    note: Option<String>,
    /// What can still be used of it (percent), when another limit ends first: the rest shows as
    /// switched off.
    left: Option<f64>,
    /// It's simulated: it starts with the next use.
    simulated: bool,
    /// The weekly limit split into its days, whose it is, and how its bar shows them.
    plan: Option<(Provider, forecast::Plan, WeekBar)>,
    /// Said at the end of its reset's line.
    aside: Option<&'static str>,
    /// Collapses by itself: its id, and whether it is.
    section: Option<(&'static str, bool)>,
}

impl<'a> Part<'a> {
    fn of(name: &'a str, limit: Option<Limit>) -> Part<'a> {
        Part { name, limit, ..Part::default() }
    }

    fn five_hour(limit: Option<Limit>, simulated: bool) -> Part<'a> {
        let name = if simulated { t("5-hour (simulated)") } else { t("5-hour") };
        Part { simulated, ..Part::of(name, limit) }
    }
}

/// Draws one limit from `y` on: how much is used, its bar and its reset; of a weekly one also its
/// days, what today used, the pace and where the week is heading. Returns where it ends.
fn limit_part(g: &gfx::Gfx, hits: &mut Hits, pal: &Palette, part: &Part, now: i64, y: f32) -> Result<f32> {
    let (c, inner) = (hits.canvas, WIDTH - 2.0 * PAD);
    let limit = part.limit;
    let used = limit.map(|l| l.used_at(now));
    let label = g.text(part.name, 13.0, NORMAL, None)?;
    let reset = match limit.and_then(|l| l.resets_at) {
        Some(t) if t > now => {
            f("Resets in {0} · {1}", &[&timefmt::countdown(t - now), &timefmt::local_time(t, t - now > 20 * 3600)])
        }
        Some(_) => t("Reset, nothing used since").into(),
        None if part.simulated => t("Starts with your next use · a day's share of the week").into(),
        None if limit.is_some() => t("No reset scheduled").into(),
        None => t("No data yet").into(),
    };
    let reset = match &part.note {
        Some(n) => format!("{n} · {reset}"),
        None => reset,
    };
    let reset = g.text(&reset, 12.0, NORMAL, Some(inner))?;
    let level = used.unwrap_or(0.0);
    let week = part.plan.as_ref().filter(|_| limit.is_some_and(|l| l.resets_at.is_some()));
    let plan = week.map(|(_, plan, _)| plan);
    // The weekly limit in the colour of its pace; the others from 80 % used.
    let value_color = match plan {
        Some(plan) => ink(pal, pace_tone(plan.standing())),
        None if level >= 80.0 => pal.level(level),
        None => pal.text,
    };
    // The weekly limit: with one decimal, next to where an even pace would be
    // now ("14.5% of 15% even pace"), and today's use next to its name.
    let value = match (plan, used) {
        (_, None) => "–".to_string(),
        (Some(_), Some(u)) => format!("{}%", dec(u)),
        (None, Some(u)) => format!("{}%", u.round()),
    };
    let value = g.text(&value, 13.0, SEMIBOLD, None)?;
    let even =
        plan.map(|p| g.text(&f("of {0}% even pace", &[&dec(p.elapsed * 100.0)]), 12.0, NORMAL, None)).transpose()?;
    let today = match plan.and_then(|p| p.today_used.map(|u| (p, u))) {
        Some((p, u)) => Some((g.text(&f("(Today: {0})", &[&pct(u)]), 12.0, NORMAL, None)?, ink(pal, today_tone(p)))),
        None => None,
    };
    if let Some((id, short)) = part.section {
        let said = format!("{} {}", part.name, used.map_or("–".into(), |u| format!("{}%", u.round())));
        hits.section(g, pal, id.to_string(), &said, short, (y, label.height))?;
    }
    if let Some(c) = c {
        c.text(&label, PAD, y, pal.text);
        if let Some((t, color)) = &today {
            c.text(t, PAD + label.width + 6.0, y + (label.height - t.height) / 2.0, *color);
        }
    }
    if part.section.is_some_and(|(_, short)| short) {
        // One line: how much, and how long until the reset.
        let left = limit.and_then(|l| l.resets_at).filter(|r| *r > now);
        let left = left
            .map(|r| g.text(&f("Resets in {0}", &[&timefmt::countdown(r - now)]), 12.0, NORMAL, None))
            .transpose()?;
        if let Some(c) = c {
            let x = WIDTH - PAD - value.width;
            c.text(&value, x, y, value_color);
            if let Some(t) = &left {
                c.text(t, x - 8.0 - t.width, y + (label.height - t.height) / 2.0, pal.text_dim);
            }
        }
        return Ok(y + label.height + 10.0);
    }
    if let Some(c) = c {
        let mut right = WIDTH - PAD;
        if let Some(e) = &even {
            right -= e.width;
            c.text(e, right, y + (label.height - e.height) / 2.0, pal.text_dim);
            right -= 5.0;
        }
        c.text(&value, right - value.width, y, value_color);
    }
    let bar_y = y + label.height + 5.0;
    let Some((who, plan, style)) = week else {
        if let Some(c) = c {
            // Up to where it can be used; what's out of reach is only a thin line.
            let reach = part.left.map_or(1.0, |left| ((level + left) / 100.0).clamp(0.0, 1.0)) as f32;
            if reach < 1.0 {
                c.fill_round_rect(PAD, bar_y + 2.0, inner, 2.0, 1.0, pal.track);
            }
            c.fill_round_rect(PAD, bar_y, (inner * reach).max(6.0), 6.0, 3.0, pal.track);
            if level > 0.0 {
                let fill = (inner * (level as f32) / 100.0).max(6.0);
                c.fill_round_rect(PAD, bar_y, fill, 6.0, 3.0, pal.level(level));
            }
            c.text(&reset, PAD, bar_y + 10.0, pal.text_dim);
        }
        return Ok(y + label.height + 5.0 + 6.0 + 4.0 + reset.height + 12.0);
    };
    let mut y = week_bar(g, hits, pal, *who, plan, level, *style, bar_y)?;
    // On plans without a 5-hour limit, say so at the end of this line.
    let aside = part.aside.map(|n| g.text(n, 12.0, NORMAL, None)).transpose()?;
    if let Some(c) = c {
        c.text(&reset, PAD, y, pal.text_dim);
        if let Some(n) = &aside {
            c.text(n, WIDTH - PAD - n.width, y, pal.text_dim);
        }
    }
    y += reset.height + 2.0;
    let (line, tone) = prediction(plan);
    let t = g.text(&line, 12.0, NORMAL, Some(inner))?;
    if let Some(c) = c {
        c.text(&t, PAD, y, tone.map_or(pal.text_dim, |p| ink(pal, pace_tone(p))));
    }
    Ok(y + t.height + 2.0 + 10.0)
}

/// The flyout window. It is created once and shown/hidden.
pub struct Flyout {
    pub hwnd: Option<HWND>,
    pub model: Option<Model>,
    hits: Vec<Hit>,
    hover: Option<usize>,
    /// The keyboard's focus: an index into `hits`, like `hover`.
    focus: Option<usize>,
    /// The keyboard was used (the focus ring shows) since the last click.
    keyboard: bool,
    /// The focus moved: the next layout scrolls the list to show it.
    reveal: bool,
    /// The mouse in client pixels, to find the hovered hit again after a new layout.
    mouse: Option<(i32, i32)>,
    view: View,
    scale: f32,
    /// The screen is too narrow for two columns.
    no_room: bool,
    /// Screen position and size in pixels.
    rect: (i32, i32, i32, i32),
    /// When it was last hidden, so the click that hid it doesn't reopen it.
    hidden_at: Option<std::time::Instant>,
}

impl Flyout {
    pub const fn new() -> Flyout {
        Flyout {
            hwnd: None,
            model: None,
            hits: Vec::new(),
            hover: None,
            focus: None,
            keyboard: false,
            reveal: false,
            mouse: None,
            view: View {
                expanded: false,
                scroll: 0.0,
                list_max: None,
                all: false,
                wide: false,
                no_room: false,
                side_scroll: 0.0,
                side_max: None,
            },
            scale: 1.0,
            no_room: false,
            rect: (0, 0, 0, 0),
            hidden_at: None,
        }
    }

    pub fn create(&mut self) {
        self.create_of(CLASS);
    }

    /// Creates the window, of `class` (the app's, or the tests' own).
    fn create_of(&mut self, class: PCWSTR) {
        // SAFETY: plain window creation with a registered class.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class,
                w!("Trayward"),
                WS_POPUP,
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
        if let Ok(hwnd) = hwnd {
            frame::round_corners(hwnd);
            self.hwnd = Some(hwnd);
        }
    }

    pub fn visible(&self) -> bool {
        self.model.is_some()
    }

    /// Whether it was hidden in the last moment (by the same click).
    pub fn just_hidden(&self) -> bool {
        self.hidden_at.is_some_and(|t| t.elapsed().as_millis() < 300)
    }

    /// Shows the flyout next to `anchor` (the widget, at `dpi`), or updates it in place.
    pub fn show(&mut self, model: Model, anchor: RECT, dpi: u32, activate: bool) {
        let Some(hwnd) = self.hwnd else { return };
        let work = frame::work_area(&anchor);
        self.scale = frame::scale(dpi);
        let room = (work.bottom - work.top) as f32 / self.scale - 2.0 * MARGIN;
        self.no_room = (work.right - work.left) as f32 / self.scale < width_of(true) + 2.0 * MARGIN;
        let Some((h_dip, hits, view)) = self.layout(&model, room) else { return };
        self.reveal = false;
        frame::set_dark(hwnd, model.dark);
        // SAFETY: Win32 calls on our own window.
        unsafe {
            let (w, h) = ((width_of(view.wide) * self.scale).ceil() as i32, (h_dip * self.scale).ceil() as i32);
            let margin = (MARGIN * self.scale) as i32;
            // Out of the taskbar's edge, whichever it is.
            let (x, y) = crate::taskbars::popup(&anchor, w, h, margin, false);
            self.focus = if activate { None } else { hits::keep(&self.hits, self.focus, &hits, focusable) };
            self.keyboard &= !activate;
            self.hits = hits;
            if self.model.as_ref() != Some(&model) || activate || self.view != view {
                self.model = Some(model);
                self.view = view;
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            if activate || self.rect != (x, y, w, h) {
                self.rect = (x, y, w, h);
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW | SWP_NOACTIVATE);
            }
            if activate {
                self.hover = None;
                self.mouse = None;
                let _ = SetForegroundWindow(hwnd);
            }
        }
        // The rows may have moved under the mouse.
        self.set_mouse(self.mouse);
    }

    /// Lays out `model` in at most `room` DIPs of height: the session list
    /// scrolls when everything doesn't fit, and all of it but the header when the rest
    /// alone doesn't. Wide, each column scrolls by itself. Returns the height, the hits and the view.
    fn layout(&self, model: &Model, room: f32) -> Option<(f32, Vec<Hit>, View)> {
        let wide = model.wide && !self.no_room;
        let mut view = View { list_max: None, all: false, wide, no_room: self.no_room, side_max: None, ..self.view };
        let full = render(None, model, None, None, &view).ok()?;
        if full.height <= room {
            (view.scroll, view.side_scroll) = (0.0, 0.0);
            return Some((full.height, full.hits, view));
        }
        if wide {
            self.scroll_columns(&full, room, &mut view);
            let l = render(None, model, None, None, &view).ok()?;
            return Some((l.height, l.hits, view));
        }
        let shortest = MIN_LIST_H.min(full.list_h);
        view.all = full.height - full.list_h + shortest > room;
        // What scrolls: where it starts, its height and hits, and how much of it shows.
        let (top, content_h, own, visible) = if view.all {
            let visible = (room - full.body_top).max(MIN_LIST_H);
            (full.body_top, full.height - full.body_top, full.body_first..full.hits.len(), visible)
        } else {
            let visible = (full.list_h - (full.height - room)).max(shortest);
            (full.list_top, full.list_h, full.list_hits.clone(), visible)
        };
        view.list_max = Some(visible);
        // The keyboard moved the focus onto a row: scrolled to show it (laid out in
        // full, the rows are where they are in the list).
        let focused = self.focus.filter(|i| self.reveal && own.contains(i)).and_then(|i| full.hits.get(i));
        if let Some(h) = focused {
            view.scroll = hits::reveal(h.y - top, h.h, view.scroll, visible);
        }
        view.scroll = view.scroll.clamp(0.0, (content_h - visible).max(0.0));
        let l = render(None, model, None, None, &view).ok()?;
        Some((l.height, l.hits, view))
    }

    /// Wide, and not everything fits: how much of each column shows in `room`, and how far it's
    /// scrolled, so that the focus the keyboard moved shows.
    fn scroll_columns(&self, full: &Layout, room: f32, view: &mut View) {
        let focused = self.focus.filter(|_| self.reveal);
        // One column's own: its hits, where it starts, its height in full and what shows of it.
        let place = |scroll: f32, own: &std::ops::Range<usize>, top: f32, content_h: f32, visible: f32| {
            let hit = focused.filter(|i| own.contains(i)).and_then(|i| full.hits.get(i));
            let scroll = hit.map_or(scroll, |h| hits::reveal(h.y - top, h.h, scroll, visible));
            scroll.clamp(0.0, (content_h - visible).max(0.0))
        };
        if full.side_end > room {
            let (content_h, visible) = (full.side_end - full.body_top, (room - full.body_top).max(MIN_LIST_H));
            view.side_max = Some(visible);
            view.side_scroll = place(view.side_scroll, &full.side_hits, full.body_top, content_h, visible);
        } else {
            view.side_scroll = 0.0;
        }
        if full.list_end > room {
            let visible = (full.list_h - (full.list_end - room)).max(MIN_LIST_H.min(full.list_h));
            view.list_max = Some(visible);
            view.scroll = place(view.scroll, &full.list_hits, full.list_top, full.list_h, visible);
        } else {
            view.scroll = 0.0;
        }
    }

    /// Whether anything scrolls.
    fn scrolls(&self) -> bool {
        self.view.list_max.is_some() || self.view.side_max.is_some()
    }

    /// Shows all sessions, or the first few again. The caller lays it out again.
    pub fn set_expanded(&mut self, expanded: bool) {
        self.view.expanded = expanded;
        self.view.scroll = 0.0;
    }

    /// Scrolls the session list (wide: the column under the mouse) by a mouse-wheel `delta`
    /// (120 per notch, positive: up). Returns whether it scrolls at all; then the caller lays it out again.
    pub fn wheel(&mut self, delta: i16) -> bool {
        let side = self.view.wide && self.mouse.is_some_and(|(x, _)| (x as f32) < WIDTH * self.scale);
        let (max, scroll) = if side {
            (self.view.side_max, &mut self.view.side_scroll)
        } else {
            (self.view.list_max, &mut self.view.scroll)
        };
        if max.is_none() {
            return false;
        }
        // Clamped at the bottom by the next layout.
        *scroll = (*scroll - f32::from(delta) / 120.0 * WHEEL_STEP).max(0.0);
        // Drawn again in any case: the layout that follows compares with this
        // view, already scrolled, and would see no change.
        if let Some(hwnd) = self.hwnd {
            // SAFETY: our own window.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
        }
        true
    }

    pub fn hide(&mut self) {
        if let (Some(hwnd), true) = (self.hwnd, self.visible()) {
            self.model = None;
            self.hover = None;
            self.focus = None;
            self.keyboard = false;
            self.mouse = None;
            // Opens collapsed and scrolled to the top next time.
            self.view = View::default();
            self.hidden_at = Some(std::time::Instant::now());
            // SAFETY: our own window.
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
    }

    /// Updates the hovered row from a mouse position in client pixels.
    pub fn set_mouse(&mut self, pos: Option<(i32, i32)>) {
        self.mouse = pos;
        let hover = pos.and_then(|(x, y)| {
            let (x, y) = (x as f32 / self.scale, y as f32 / self.scale);
            crate::hits::find(&self.hits, x, y)
        });
        if hover != self.hover {
            self.hover = hover;
            if let Some(hwnd) = self.hwnd {
                // SAFETY: our own window.
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
        }
    }

    /// Pointing at something that can be clicked (not a day of the weekly bar).
    pub fn hovering(&self) -> bool {
        self.hover.and_then(|i| self.hits.get(i)).is_some_and(|h| !matches!(h.action, Action::Day(..)))
    }

    /// What a click at (`x`, `y`) (pixels) does. The focus goes there, its ring
    /// away (until the keyboard is used again).
    pub fn hit(&mut self, x: i32, y: i32) -> Option<Action> {
        let (x, y) = (x as f32 / self.scale, y as f32 / self.scale);
        let i = crate::hits::find(&self.hits, x, y);
        if self.keyboard {
            self.keyboard = false;
            self.invalidate();
        }
        if i.is_some() {
            self.focus = i;
        }
        i.and_then(|i| self.hits.get(i)).map(|h| h.action.clone())
    }

    /// Moves the keyboard's focus: Tab to every area, Up and Down (`rows`) from
    /// row to row, over the buttons on them. Returns whether the list scrolls (it
    /// may have to, to show the focus): then the caller lays it out again.
    pub fn move_focus(&mut self, step: Step, rows: bool) -> bool {
        let list = &self.hits;
        self.focus = hits::step(list, self.focus, step, |h| focusable(h) && !(rows && on_row(list, h)));
        self.keyboard = true;
        self.invalidate();
        self.reveal = self.scrolls();
        self.reveal
    }

    /// What Enter or Space does: what a click on the focused area does, while
    /// its ring shows.
    pub fn focused(&self) -> Option<Action> {
        self.focus.filter(|_| self.keyboard).and_then(|i| self.hits.get(i)).map(|h| h.action.clone())
    }

    /// A screen reader's Invoke on the `i`th area (`key` says which it was): what a
    /// click on it does, the focus there.
    pub fn invoke(&mut self, i: usize, key: &str) -> Option<Action> {
        let action = self.hits.get(i).filter(|h| a11y::same(&h.action, key))?.action.clone();
        self.focus = Some(i);
        Some(action)
    }

    /// A screen reader puts the keyboard's focus on the `i`th area (`key` says which it
    /// was), as Tab would. Returns whether the list scrolls to show it: then the caller
    /// lays it out again.
    pub fn focus_on(&mut self, i: usize, key: &str) -> bool {
        if !self.hits.get(i).is_some_and(|h| focusable(h) && a11y::same(&h.action, key)) {
            return false;
        }
        self.focus = Some(i);
        self.keyboard = true;
        self.invalidate();
        self.reveal = self.scrolls();
        self.reveal
    }

    /// What screen readers see of the flyout now.
    fn nodes(&self) -> Vec<a11y::Node> {
        // Rows scrolled out of view have no height: they count as hidden.
        a11y::nodes(&self.hits, self.scale, |_| 0.0, f32::INFINITY)
    }

    fn invalidate(&self) {
        if let Some(hwnd) = self.hwnd {
            // SAFETY: our own window.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
        }
    }

    /// The session whose row is at (`x`, `y`) (pixels), anywhere on it, its buttons
    /// and pill too: a right-click there marks it as looked at.
    pub fn session_at(&self, x: i32, y: i32) -> Option<String> {
        session_at(&self.hits, x as f32 / self.scale, y as f32 / self.scale)
    }

    /// Handles WM_PAINT.
    pub fn paint(&self, hwnd: HWND) {
        let Some(m) = &self.model else {
            frame::paint_nothing(hwnd);
            return;
        };
        let hover = self.hover.and_then(|i| self.hits.get(i).map(|h| (i, h.tag)));
        let focus = self.focus.filter(|_| self.keyboard).and_then(|i| self.hits.get(i).map(|h| (i, h.tag)));
        frame::paint(hwnd, self.scale, theme::palette(m.dark).surface, |c| {
            let _ = render(Some(c), m, hover, focus, &self.view);
        });
        a11y::publish(hwnd, || self.nodes(), self.focus);
    }
}

/// Whether the keyboard's focus goes to `h`: not to what only shows a tooltip.
fn focusable(h: &Hit) -> bool {
    !matches!(h.action, Action::Day(..) | Action::Note)
}

/// Whether `h` is a button (or a pill) on a session's row: Up and Down go past it.
fn on_row(hits: &[Hit], h: &Hit) -> bool {
    !matches!(h.action, Action::Session(_))
        && hits.iter().any(|row| row.tag == h.tag && matches!(row.action, Action::Session(_)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};

    const NOW: i64 = 1_794_490_000;

    fn row(i: usize, status: Status, codex: bool) -> SessionRow {
        SessionRow {
            id: format!("s{i}"),
            workspace: format!("project-{i}"),
            title: "A rather long conversation title that will not fit into one row of the flyout".into(),
            status,
            seen: false,
            status_text: "Working · 3m".into(),
            details: "Opus 5.5 · 343k ctx · 97k out".into(),
            vscode: !codex,
            archived: i == 4,
            other: codex.then_some(Provider::Codex),
            cache_left: Some(if i == 1 { 300 } else { -60 }),
            urgent: i == 0,
            watching: (i == 2).then(|| "Wait for the CI pipeline".into()),
            agents: if codex { 0 } else { [0, 1, 3, 2, 0][i % 5] },
            context: (i == 3).then_some(crate::transcripts::Fill { share: 0.91, soon: true }),
            live: i != 2,
            since: NOW * 1000,
            pinned: i == 1,
            change: (i < 3).then(|| ChangeLine {
                text: "!37 · Pipeline running".into(),
                url: Some(format!("https://example.com/{i}")),
                checks: Some(forge::Checks::Running),
                merged: false,
                tip: ChangeTip {
                    title: "!37 Fix the flaky login test".into(),
                    branch: Some("fix/flaky-login".into()),
                    state: "Pipeline running".into(),
                    checks: Some(forge::Checks::Running),
                    own: false,
                    since: Some(NOW - 300),
                },
            }),
        }
    }

    /// Everything the flyout can show at once.
    fn model() -> Model {
        let limit = |used| Some(Limit { used, resets_at: Some(NOW + 30 * 3600) });
        Model {
            dark: true,
            now: NOW,
            weekly: limit(46.0),
            five_hour: limit(31.0),
            plan: Some("Ultra".into()),
            weekly_plan: Some(forecast::plan(&[], 46.0, NOW + 30 * 3600, NOW)),
            claude: true,
            fable: Some(crate::usage::ModelLimit {
                limit: Limit { used: 4.0, resets_at: Some(NOW + 30 * 3600) },
                share: Some(50.0),
            }),
            week_bar: WeekBar::Days,
            five_hour_simulated: false,
            updated_at: Some(NOW - 60),
            error: Some("Rate limited, retrying later.".into()),
            tracking: tracking::State::Outdated,
            hooks_tip: true,
            codex_hint: None,
            wide: false,
            collapsed: Vec::new(),
            sessions: [Status::NeedsInput, Status::Working, Status::Done, Status::Done, Status::Idle, Status::Working]
                .iter()
                .enumerate()
                .map(|(i, s)| row(i, *s, i == 5))
                .collect(),
            hidden: 2,
            refresh: Refresh::Ready,
            vscode_exe: None,
            pulse: 0.5,
            shine: Some(0.4),
            codex: Some(Codex {
                plan: Some("Plus".into()),
                weekly: limit(41.0),
                weekly_plan: None,
                five_hour: limit(18.0),
                five_hour_simulated: false,
                at: NOW - 600,
            }),
            copilot: Some(Copilot {
                plan: Some("Pro".into()),
                label: "Premium requests · 225 of 300 left".into(),
                limit: limit(25.0).unwrap(),
                at: NOW - 120,
            }),
            gpg: Some(Gpg { unlocked: true, left: Some(1200), total: 3600, at_least: false }),
            mailbox: None,
            extensions: Vec::new(),
            hush: crate::settings::Hush::None,
            snoozed_until: None,
            update: None,
            mine: vec![forge::Change {
                forge: forge::Forge::GitLab,
                number: 42,
                title: "A long merge request title that does not fit into the row".into(),
                url: "https://example.com/42".into(),
                project: "acme/shop".into(),
                state: forge::State::Open,
                draft: false,
                checks: Some(forge::Checks::Failed),
                checks_at: NOW - 2 * 86_400,
                updated: 0,
                branch: "feat/shop".into(),
            }],
        }
    }

    #[test]
    fn lays_out_everything_in_both_languages() {
        let m = model();
        // Session titles and details may be shortened ("…"); nothing else.
        let mut may_cut: Vec<&str> =
            m.sessions.iter().flat_map(|r| [r.title.as_str(), r.details.as_str(), r.workspace.as_str()]).collect();
        let titles: Vec<String> = m.mine.iter().map(|c| format!("shop · {}", c.title)).collect();
        may_cut.extend(titles.iter().map(String::as_str));
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            let l = render(None, &m, None, None, &View::default()).unwrap();
            assert!(l.height > 400.0 && !l.hits.is_empty(), "{lang:?}: {}", l.height);
            let cut: Vec<String> = gfx::take_cut().into_iter().filter(|c| !may_cut.contains(&c.as_str())).collect();
            assert!(cut.is_empty(), "{lang:?}: cut off: {cut:?}");
        }
    }

    /// What's left of Fable's limit when the week ends first fits its line, with the reset.
    #[test]
    fn fables_line_fits_when_the_week_ends_first() {
        let reset = Some(NOW + 6 * 86_400 + 23 * 3600 + 59 * 60);
        let m = Model {
            weekly: Some(Limit { used: 88.0, resets_at: reset }),
            fable: Some(crate::usage::ModelLimit { limit: Limit { used: 10.0, resets_at: reset }, share: Some(50.0) }),
            ..model()
        };
        for (lang, said) in [(Choice::English, "Only 24% usable"), (Choice::German, "Nur 24% nutzbar")] {
            i18n::set(lang);
            gfx::take_cut();
            let u = crate::usage::Usage { weekly: m.weekly, five_hour: None, fable: m.fable };
            assert!(crate::web::rows::fable_note(&u, NOW).is_some_and(|n| n.starts_with(said)));
            drawn(&m, None, &View::default());
            let cut = gfx::take_cut();
            assert!(!cut.iter().any(|c| c.starts_with(said)), "{cut:?}");
        }
    }

    #[test]
    fn extensions_show_their_rows_with_nothing_to_click() {
        let mut m = model();
        let without = render(None, &m, None, None, &View::default()).unwrap();
        let e = crate::extensions::parse(
            r#"{"version":1,"id":"a","label":"Backup","stale_after":60,"flyout":[
                {"label":"Photos","type":"progress","value":40},
                {"label":"Next run","type":"time","value":"2026-11-18T23:00:00Z"},
                {"label":"Documents","type":"text","value":"Done","state":"ok"}]}"#,
            NOW - 10,
        )
        .unwrap();
        // The second one is out of date.
        m.extensions = vec![e.clone(), crate::extensions::Extension { changed: NOW - 3600, ..e }];
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            let with = render(None, &m, None, None, &View::default()).unwrap();
            assert!(with.height > without.height + 150.0, "{}", with.height - without.height);
            let clicks = |l: &Layout| l.hits.iter().filter(|h| !matches!(h.action, Action::Section(_))).count();
            assert_eq!(clicks(&with), clicks(&without), "only the headings, which collapse them");
        }
    }

    #[test]
    fn the_title_opens_the_usage_page() {
        let hits = render(None, &model(), None, None, &View::default()).unwrap().hits;
        let usage = hits.iter().position(|h| matches!(&h.action, Action::Open(u) if u == USAGE_PAGE));
        // In the header, after its buttons (hover goes by the order of the hits).
        assert_eq!(usage, Some(4));
        let title = &hits[4];
        assert!(title.x < PAD && title.y < PAD + 10.0);
    }

    #[test]
    fn other_providers_rows_have_statistics_only() {
        let m = model();
        let hits = render(None, &m, None, None, &View::default()).unwrap().hits;
        let any = |a: &dyn Fn(&Action) -> bool| hits.iter().any(|h| a(&h.action));
        assert!(any(&|a| matches!(a, Action::Hide(x) if x == "s1")));
        assert!(any(&|a| matches!(a, Action::Stats(Some(x)) if x == "s1")));
        assert!(!any(&|a| matches!(a, Action::Hide(x) | Action::Pin(x) if x == "s5")));
        assert!(any(&|a| matches!(a, Action::Stats(Some(x)) if x == "s5")));
        let mut m = model();
        m.sessions[5].other = Some(Provider::Copilot);
        let hover_row = render(None, &m, None, None, &View::default()).unwrap().hits;
        let of = |a: fn(&Action) -> bool| hover_row.iter().filter(|h| a(&h.action)).count();
        assert_eq!(of(|a| matches!(a, Action::Stats(Some(x)) if x == "s5")), 1);
        assert_eq!(of(|a| matches!(a, Action::Hide(x) | Action::Pin(x) if x == "s5")), 0);
    }

    #[test]
    fn long_lists_expand_and_scroll() {
        let mut m = model();
        m.sessions = (0..20).map(|i| row(i % 4, if i < 10 { Status::Working } else { Status::Idle }, false)).collect();
        for (i, r) in m.sessions.iter_mut().enumerate() {
            r.id = format!("s{i}");
        }
        let count = |hits: &[Hit], a: &Action| hits.iter().filter(|h| &h.action == a).count();
        let rows = |hits: &[Hit]| hits.iter().filter(|h| matches!(h.action, Action::Session(_)) && h.h > 0.0).count();
        // Collapsed: the first few rows and "+N more".
        let collapsed = render(None, &m, None, None, &View::default()).unwrap();
        assert_eq!(rows(&collapsed.hits), MAX_ROWS);
        assert_eq!(count(&collapsed.hits, &Action::MoreSessions), 1);
        // Expanded: all rows and "Show fewer".
        let open = View { expanded: true, ..View::default() };
        let expanded = render(None, &m, None, None, &open).unwrap();
        assert_eq!(rows(&expanded.hits), 20);
        assert_eq!(count(&expanded.hits, &Action::FewerSessions), 1);
        assert!(expanded.height > collapsed.height);
        // Limited to 200 DIPs: shorter, only the visible rows can be clicked.
        let limited = View { list_max: Some(200.0), ..open };
        let top = render(None, &m, None, None, &limited).unwrap();
        assert!((expanded.height - top.height - (expanded.list_h - 200.0)).abs() < 0.5);
        assert!(rows(&top.hits) < 6);
        let first = |l: &Layout| {
            l.hits.iter().find(|h| h.h > 0.0 && matches!(h.action, Action::Session(_))).map(|h| h.action.clone())
        };
        let scrolled = render(None, &m, None, None, &View { scroll: 400.0, ..limited }).unwrap();
        assert_ne!(first(&top), first(&scrolled));
        // Hidden rows keep their place in the list (hover indices stay the same).
        assert_eq!(top.hits.len(), scrolled.hits.len());
    }

    /// Lays `m` out, then draws it into memory: the drawing has the layout's
    /// height and hits, and shows something.
    fn drawn(m: &Model, hover: Option<(usize, usize)>, v: &View) -> Layout {
        drawn_with(m, hover, None, v)
    }

    /// The same with the keyboard's focus on an area: its ring drawn, the hits as without.
    fn drawn_with(m: &Model, hover: Option<(usize, usize)>, focus: Option<(usize, usize)>, v: &View) -> Layout {
        let laid = render(None, m, hover, None, v).unwrap();
        let mut out = None;
        let px = gfx::testing::offscreen(width_of(v.wide) as i32, laid.height.ceil() as i32, 96.0, |c| {
            out = Some(render(Some(c), m, hover, focus, v).unwrap());
        })
        .unwrap();
        assert!(gfx::testing::drew(&px));
        let out = out.unwrap();
        assert_eq!((out.height, out.hits.len()), (laid.height, laid.hits.len()));
        let areas = |l: &Layout| l.hits.iter().map(|h| (h.action.clone(), [h.x, h.y, h.w, h.h])).collect::<Vec<_>>();
        assert_eq!(areas(&out), areas(&laid));
        out
    }

    /// Draws `m` with nothing hovered, then with each of its hits hovered in turn,
    /// and with the keyboard's focus on each.
    fn drawn_hovering_each(m: &Model, v: &View) -> Layout {
        let l = drawn(m, None, v);
        for (i, h) in l.hits.iter().enumerate() {
            drawn(m, Some((i, h.tag)), v);
            drawn_with(m, None, Some((i, h.tag)), v);
        }
        l
    }

    /// A week half used: days before today under, over and unknown, today
    /// over its pace, a day without a budget, with a prediction.
    fn week(used: f64) -> forecast::Plan {
        let mut plan = forecast::plan(&[], used, NOW + 30 * 3600, NOW);
        let today = plan.today;
        let mut before = 0.0;
        for (i, d) in plan.days.iter_mut().enumerate().take(today) {
            d.budget = 12.0;
            d.before = Some(before);
            d.used = match i {
                0 => Some(8.0),
                1 => Some(20.0),
                2 => None,
                3 => Some(12.0),
                _ => Some(0.5),
            };
            before += d.used.unwrap_or(0.0);
        }
        plan.days[today].budget = 10.0;
        plan.days[today].used = Some(9.0);
        plan.days[today].before = Some(before);
        plan.today_used = Some(9.0);
        plan.days[6].budget = 0.0;
        // A day without a budget that used some, with no reading from before it.
        if today > 4 {
            (plan.days[4].budget, plan.days[4].before) = (0.0, None);
        }
        plan.pace = Some(9.5);
        plan.this_week = true;
        plan.past_pace = Some(7.0);
        plan.at_reset = Some(120.0);
        plan.full_at = Some(NOW + 20 * 3600);
        plan
    }

    /// The week's bar ends at the flyout's edge, also when its first day began with some used.
    #[test]
    fn the_week_bar_fills_its_width() {
        for before in [0.0, 34.0] {
            let mut plan = forecast::plan(&[], before + 1.0, NOW + 160 * 3600, NOW);
            (plan.days[0].before, plan.days[0].used) = (Some(before), Some(1.0));
            for style in [WeekBar::Days, WeekBar::Budgets] {
                let m = Model { weekly_plan: Some(plan), week_bar: style, ..model() };
                let laid = render(None, &m, None, None, &View::default()).unwrap();
                let days = laid.hits.iter().filter(|h| matches!(h.action, Action::Day(Provider::Claude, _)));
                let end = days.map(|h| h.x + h.w).fold(0.0, f32::max);
                assert!((end - (WIDTH - PAD)).abs() < 3.0, "{style:?} from {before}: ends at {end}");
            }
        }
    }

    /// The session mailbox: one inbox with many senders, one with a message
    /// without a sender, one with everything handled.
    fn mail() -> crate::mailbox::Snapshot {
        use crate::mailbox::{Inbox, Message, Snapshot};
        let msg = |from: Option<&str>, topic: &str, ago: i64, reply: bool| Message {
            path: PathBuf::from("message.md"),
            from: from.map(str::to_string),
            topic: topic.into(),
            at: NOW - ago,
            reply,
        };
        let mut busy = Vec::new();
        for (i, from) in ["alpha", "beta", "gamma", "delta", "epsilon"].iter().enumerate() {
            for j in 0..=(4 - i) {
                busy.push(msg(Some(from), "deploy image access", 600 * (i + j) as i64, j % 2 == 1));
            }
        }
        let inbox = |name: &str, unread: Vec<Message>, done| Inbox {
            name: name.into(),
            path: PathBuf::from(name),
            unread_count: unread.len(),
            unread,
            done,
            last_done: None,
        };
        Snapshot {
            root: Some(PathBuf::from("mailbox")),
            inboxes: vec![
                inbox("infra", busy, 3),
                inbox("shop", vec![msg(None, "a question", 60, false)], 0),
                // More unread than were read.
                Inbox { unread_count: 2, ..inbox("blog", Vec::new(), 0) },
                inbox("docs", Vec::new(), 5),
            ],
        }
    }

    /// An extension with a row of each kind and state.
    fn extension(changed: i64) -> crate::extensions::Extension {
        use crate::extensions::{Extension, Row, State, Value};
        let row = |label: &str, value, state| Row { label: label.into(), value, state, details: Vec::new() };
        Extension {
            id: "backup".into(),
            label: "Backup".into(),
            description: String::new(),
            icon: None,
            position: crate::extensions::Position::Last,
            tooltip: Vec::new(),
            flyout: vec![
                row("Photos", Value::Progress { fraction: 0.4, text: "40%".into() }, State::Plain),
                row("Music", Value::Progress { fraction: 0.0, text: "0%".into() }, State::Warn),
                row("Next run", Value::Time(NOW + 3600), State::Ok),
                row("Last run", Value::Time(NOW - 3600), State::Bad),
                row("Documents", Value::Text("Done".into()), State::Ok),
            ],
            options: Vec::new(),
            told: None,
            has_file: false,
            stale_after: Some(600),
            changed,
        }
    }

    /// A CI server's extension: numbers, headings, and how each runner stands.
    fn ci(changed: i64) -> crate::extensions::Extension {
        let file = r#"{"version":1,"id":"ci","label":"GitLab · gitlab.example.com","icon":"gitlab",
            "position":"after-changes","stale_after":180,"flyout":[
            {"type":"counts","label":"Pipelines","value":[
                {"label":"pending","value":3,"state":"warn"},{"label":"running","value":5,"state":"busy"}]},
            {"type":"group","label":"Runners","value":"4 active · 2 idle"},
            {"type":"status","label":"build-1","value":"active","detail":"2 jobs","state":"busy","details":[
                {"type":"group","label":"unit-tests","value":"group/web"},
                {"type":"text","label":"Pipeline","value":"1234 · main"},
                {"type":"text","label":"Queued","value":"13:02, for 1m 12s"},
                {"type":"text","label":"Started","value":"13:03"},
                {"type":"elapsed","label":"Running for","value":"2026-01-01T00:00:00Z","state":"busy"},
                {"type":"group","label":"deploy","value":"group/app"},
                {"type":"text","label":"Started","value":"13:05"}]},
            {"type":"status","label":"build-2","value":"idle","state":"ok"},
            {"type":"status","label":"docker","value":"paused","state":"off"},
            {"type":"status","label":"old-runner","value":"offline","since":"2026-01-01T00:00:00Z","state":"bad"},
            {"type":"group","label":"Projects"},
            {"type":"counts","label":"group/web","value":[
                {"label":"pending","value":1,"state":"warn"},{"label":"running","value":0,"state":"busy"}]},
            {"type":"counts","label":"group/app","value":[{"label":"open","value":2}]}]}"#;
        crate::extensions::parse(file, changed).unwrap()
    }

    /// Those that belong with the requests come right after them, the others after the mailbox.
    #[test]
    fn an_extension_shows_where_it_says() {
        i18n::set(Choice::English);
        let mailbox = |m: &Model| {
            let hits = render(None, m, None, None, &View::default()).unwrap().hits;
            hits.iter().find(|h| matches!(h.action, Action::Folder(_))).unwrap().y
        };
        let base = Model { mailbox: Some(mail()), ..model() };
        let y = mailbox(&base);
        let last = Model { extensions: vec![extension(NOW)], ..base.clone() };
        assert_eq!(mailbox(&last), y, "under the mailbox");
        let first = Model { extensions: vec![extension(NOW), ci(NOW)], ..base };
        assert!(mailbox(&first) > y + 200.0, "above it: {} {y}", mailbox(&first));
    }

    /// Every kind of row, in every colour, light and dark, up to date and not; nothing of it is
    /// cut that fits, and numbers with long labels share the room there is.
    #[test]
    fn a_ci_servers_extension_is_drawn() {
        i18n::set(Choice::English);
        let long = crate::extensions::parse(
            r#"{"version":1,"id":"l","label":"L","flyout":[{"type":"counts","label":"A project with a long name in it","value":[
                {"label":"waiting for a runner","value":123456},{"label":"waiting for approval","value":123456},
                {"label":"running right now","value":123456},{"label":"failed","value":123456,"state":"bad"}]}]}"#,
            NOW,
        )
        .unwrap();
        gfx::take_cut();
        for dark in [true, false] {
            let m = Model { dark, extensions: vec![ci(NOW), ci(NOW - 7200)], ..model() };
            drawn(&m, None, &View::default());
            let cut = gfx::take_cut();
            assert!(
                !cut.iter().any(|c| c.contains("pending") || c.contains("jobs") || c.contains("GitLab")),
                "{cut:?}"
            );
        }
        drawn(&Model { extensions: vec![long], ..model() }, None, &View::default());
        assert!(gfx::take_cut().iter().any(|c| c.contains("waiting for a runner")));
    }

    /// A row with details shows them while it's pointed at, marked; nothing to click, and a screen
    /// reader says them after its name. The others have no area at all.
    #[test]
    fn a_runner_says_what_it_works_on() {
        i18n::set(Choice::English);
        for dark in [false, true] {
            let m = Model { dark, extensions: vec![ci(NOW), ci(NOW - 7200)], ..model() };
            let l = drawn(&m, None, &View::default());
            let of = |h: &&Hit| h.desc.name.starts_with("build-1: active");
            let rows: Vec<(usize, &Hit)> = l.hits.iter().enumerate().filter(|(_, h)| of(h)).collect();
            assert_eq!(rows.len(), 1, "not the one that's out of date");
            assert!(!l.hits.iter().any(|h| h.desc.name.contains("build-2")));
            for (i, h) in rows {
                assert_eq!((&h.action, focusable(h)), (&Action::Note, false));
                assert!(h.desc.help.starts_with("unit-tests: group/web, Pipeline: 1234 · main"), "{}", h.desc.help);
                gfx::take_cut();
                drawn(&m, Some((i, h.tag)), &View::default());
                let cut = gfx::take_cut();
                assert!(!cut.iter().any(|c| c.contains("Pipeline") || c.contains("unit-tests")), "{cut:?}");
            }
        }
    }

    /// A newer release than this one.
    fn release() -> crate::update::Release {
        crate::update::Release { version: "9.1.0".into(), url: "https://example.com/releases/tag/v9.1.0".into() }
    }

    /// A newer release: a line at the bottom, above the other footer links, a link to
    /// its page, named for screen readers; none without one.
    #[test]
    fn a_newer_release_shows_at_the_bottom() {
        let base = model();
        let without = drawn(&base, None, &View::default());
        let m = Model { update: Some(release()), ..base };
        let with = drawn_hovering_each(&m, &View::default());
        let open = Action::Open(release().url);
        assert!(!without.hits.iter().any(|h| h.action == open));
        assert!(with.height > without.height);
        let hit = with.hits.iter().find(|h| h.action == open).unwrap();
        assert_eq!(hit.desc.name, "Trayward 9.1.0 is out: what's new");
        assert_eq!(hit.desc.kind, crate::hits::Kind::Link);
        assert!(!hit.desc.help.is_empty());
        // Above "Show hidden sessions", under everything else.
        let footer = Action::UnhideAll;
        assert!(with.hits.iter().filter(|h| h.action == footer).all(|h| h.y > hit.y));
        assert!(with.hits.iter().filter(|h| h.action != footer).all(|h| h.y <= hit.y));
        // Its ×, at the line's right end: skips this version.
        let skip = with.hits.iter().find(|h| h.action == Action::SkipUpdate("9.1.0".into())).unwrap();
        assert_eq!(skip.desc.name, "Skip this version");
        assert_eq!(skip.y, hit.y);
        assert!(skip.x > hit.x + hit.w && skip.x + skip.w <= WIDTH);
    }

    /// [`model`] with everything else the flyout can show: the mailbox, extensions
    /// (one out of date), more merge requests, a week with a forecast.
    fn full() -> Model {
        let mut m = model();
        m.weekly_plan = Some(week(46.0));
        m.mailbox = Some(mail());
        m.update = Some(release());
        m.extensions = vec![extension(NOW - 10), extension(NOW - 7200)];
        let change = |forge, number, draft, checks| forge::Change {
            forge,
            number,
            title: "Make it faster".into(),
            url: format!("https://example.com/{number}"),
            project: "acme/shop".into(),
            state: forge::State::Open,
            draft,
            checks,
            checks_at: 0,
            updated: NOW - 30,
            branch: String::new(),
        };
        m.mine.extend([
            change(forge::Forge::GitHub, 7, true, None),
            change(forge::Forge::GitHub, 8, false, None),
            change(forge::Forge::GitHub, 9, false, Some(forge::Checks::Passed)),
            change(forge::Forge::GitLab, 10, false, Some(forge::Checks::Canceled)),
            change(forge::Forge::GitLab, 11, false, Some(forge::Checks::Running)),
            change(forge::Forge::GitLab, 12, false, None),
        ]);
        m
    }

    /// The buttons at the top are squares side by side, and stay clear of the note, also in German.
    #[test]
    fn the_buttons_at_the_top_are_easy_to_hit() {
        let m = full();
        let l = drawn(&m, None, &View::default());
        let of = |a: Action| l.hits.iter().find(|h| h.action == a).unwrap();
        let row = [of(Action::Refresh), of(Action::Wide), of(Action::Stats(None)), of(Action::Settings)];
        for b in row {
            assert!(b.w >= 28.0 && b.h >= 28.0 && b.y >= 0.0 && b.x + b.w <= WIDTH, "{:?}", b.action);
        }
        for pair in row.windows(2) {
            assert!(pair[1].x - (pair[0].x + pair[0].w) >= 2.0);
        }
    }

    /// Two sessions never touch, and a session's buttons lie inside its row.
    #[test]
    fn sessions_have_space_between_them() {
        let l = drawn(&full(), None, &View::default());
        let rows: Vec<&Hit> = l.hits.iter().filter(|h| matches!(h.action, Action::Session(_))).collect();
        assert!(rows.len() > 3);
        for pair in rows.windows(2) {
            assert!(pair[1].y - (pair[0].y + pair[0].h) >= ROW_GAP - 0.01);
        }
        for row in rows {
            for tool in
                l.hits.iter().filter(|h| h.tag == row.tag && matches!(h.action, Action::Hide(_) | Action::Pin(_)))
            {
                assert!(tool.y >= row.y && tool.y + tool.h <= row.y + row.h && tool.x + tool.w <= row.x + row.w);
            }
        }
    }

    #[test]
    fn draws_every_part_with_each_one_hovered_in_both_themes() {
        for dark in [true, false] {
            let m = Model { dark, ..full() };
            let l = drawn_hovering_each(&m, &View::default());
            // At most six of the user's requests; the mailbox's rows and the
            // handled inboxes open their folders; extensions add nothing to click.
            assert_eq!(l.hits.iter().filter(|h| (3000..4000).contains(&h.tag)).count(), 6);
            let folders: Vec<&Action> =
                l.hits.iter().map(|h| &h.action).filter(|a| matches!(a, Action::Folder(_))).collect();
            assert_eq!(folders.len(), 3);
            let days = l.hits.iter().filter(|h| matches!(h.action, Action::Day(..))).count();
            assert!(days >= 6, "{days}");
        }
    }

    /// Pointing at a row covers none of it, also with a contrast theme, whose hover is solid.
    #[test]
    fn a_hovered_row_shows_its_request_with_a_contrast_theme() {
        let pixels = |m: &Model, hover| {
            let laid = render(None, m, hover, None, &View::default()).unwrap();
            gfx::testing::offscreen(WIDTH as i32, laid.height.ceil() as i32, 96.0, |c| {
                render(Some(c), m, hover, None, &View::default()).unwrap();
            })
            .unwrap()
        };
        let mut other = full();
        for row in &mut other.sessions {
            if let Some(ch) = &mut row.change {
                ch.text = ch.text.chars().rev().collect();
            }
        }
        let l = render(None, &full(), None, None, &View::default()).unwrap();
        let row = l.hits.iter().position(|h| matches!(&h.action, Action::Session(_))).unwrap();
        let hover = Some((row, l.hits[row].tag));
        // Only this row's request can differ: the others' are the same.
        let id = |a: &Action| if let Action::Session(id) = a { id.clone() } else { String::new() };
        let own = id(&l.hits[row].action);
        for (row, was) in other.sessions.iter_mut().zip(full().sessions) {
            if row.id != own {
                *row = was;
            }
        }
        assert_ne!(other.sessions, full().sessions, "the row has a request");
        assert_ne!(pixels(&full(), hover), pixels(&other, hover));
        theme::with_contrast(|| {
            assert_ne!(pixels(&full(), hover), pixels(&full(), None), "the hover shows");
            assert_ne!(pixels(&full(), hover), pixels(&other, hover), "and the request on it");
        });
    }

    #[test]
    fn the_header_says_how_fresh_the_numbers_are() {
        let base = Model { sessions: Vec::new(), ..model() };
        for refresh in [Refresh::Ready, Refresh::Busy(90), Refresh::Resting] {
            for updated_at in [Some(NOW - 60), None] {
                let m = Model { refresh, updated_at, ..base.clone() };
                let l = drawn(&m, None, &View::default());
                // The refresh button comes first; hovered, it says what a click does.
                assert_eq!(l.hits[0].action, Action::Refresh);
                drawn(&m, Some((0, 0)), &View::default());
            }
        }
        // In both languages next to a long plan name and the mute sign: nothing cut, and the
        // sign stays where it is while the refresh button is pointed at.
        for lang in [i18n::Choice::English, i18n::Choice::German] {
            i18n::set(lang);
            gfx::take_cut();
            for refresh in [Refresh::Ready, Refresh::Busy(90), Refresh::Resting] {
                let hush = crate::settings::Hush::Muted;
                let m = Model { refresh, plan: Some("Max 20x".into()), hush, ..base.clone() };
                let sign = |l: &Layout| l.hits.iter().find(|h| h.action == Action::EndHush).map(|h| h.x);
                let at = sign(&drawn(&m, None, &View::default()));
                assert_eq!(at, sign(&drawn(&m, Some((0, 0)), &View::default())));
            }
            // (The model's request has a title too long for its row.)
            let cut: Vec<String> = gfx::take_cut().into_iter().filter(|t| !t.starts_with("shop · ")).collect();
            assert_eq!(cut, Vec::<String>::new());
        }
        i18n::set(i18n::Choice::English);
        assert!(Refresh::Busy(0).is_busy() && !Refresh::Ready.is_busy() && !Refresh::Resting.is_busy());
        // Each plan's look, and none.
        for plan in [Some("Max 20x"), Some("Pro"), Some("Ultra"), None] {
            for shine in [None, Some(0.5)] {
                let m = Model { plan: plan.map(str::to_string), shine, ..base.clone() };
                drawn(&m, None, &View::default());
            }
        }
    }

    #[test]
    fn limits_show_in_every_state() {
        let limit = |used, resets_at| Some(Limit { used, resets_at });
        let base = Model { sessions: Vec::new(), gpg: None, codex: None, copilot: None, error: None, ..model() };
        let height = |m: &Model| drawn(m, None, &View::default()).height;
        let usual = height(&base);
        // Nothing known yet: both limits without data.
        let empty = Model { weekly: None, five_hour: None, fable: None, updated_at: None, ..base.clone() };
        assert!(height(&empty) < usual);
        // Ultra: no 5-hour limit, said at the end of the weekly line.
        let ultra = Model { five_hour: None, ..base.clone() };
        assert!(height(&ultra) < usual);
        // A simulated 5-hour limit that hasn't started, one that reset, one without a reset.
        for (five, simulated) in [
            (limit(0.0, None), true),
            (limit(31.0, Some(NOW - 10)), false),
            (limit(31.0, None), false),
            (limit(85.0, Some(NOW + 3600)), false),
            (limit(97.0, Some(NOW + 3600)), true),
        ] {
            let m = Model { five_hour: five, five_hour_simulated: simulated, ..base.clone() };
            assert_eq!(height(&m), usual);
        }
        // The weekly limit without its week's plan: a plain bar, red near the end;
        // Fable's limit without its share.
        let plain = Model {
            weekly: limit(96.0, Some(NOW + 3600)),
            weekly_plan: None,
            fable: Some(crate::usage::ModelLimit { limit: Limit { used: 0.0, resets_at: None }, share: None }),
            ..base.clone()
        };
        assert!(height(&plain) < usual);
        // Claude Code not on this PC: none of its limits.
        let no_claude = Model { claude: false, ..base.clone() };
        assert!(height(&no_claude) < height(&empty));
    }

    #[test]
    fn the_weekly_bar_shows_each_day_and_its_tip() {
        let base = Model { sessions: Vec::new(), gpg: None, codex: None, copilot: None, error: None, ..model() };
        let mut plans = Vec::new();
        // On pace (green), over it (yellow), running out (red); the forecast in its variants.
        plans.push(week(46.0));
        let mut out = week(96.0);
        out.days[1].used = Some(30.0);
        plans.push(out);
        let mut past = week(46.0);
        past.this_week = false;
        past.at_reset = Some(80.0);
        past.full_at = None;
        plans.push(past);
        let mut even = week(46.0);
        even.pace = None;
        even.today_used = None;
        plans.push(even);
        let mut quiet = week(10.0);
        (quiet.at_reset, quiet.full_at, quiet.past_pace) = (None, None, None);
        plans.push(quiet);
        // Today over its budget at its very end, on a week that's on pace.
        let mut late = week(30.0);
        let today = late.today;
        late.elapsed = 0.3;
        late.days[today].begin = NOW - 86_400;
        late.days[today].end = NOW;
        late.days[today].budget = 9.0;
        late.days[today].used = Some(9.5);
        plans.push(late);
        // At its end, today at 95 % of its budget (yellow) and well within it (dim).
        for budget in [9.5, 20.0] {
            let mut close = week(30.0);
            let today = close.today;
            close.elapsed = 0.3;
            close.days[today].begin = NOW - 86_400;
            close.days[today].end = NOW;
            close.days[today].budget = budget;
            plans.push(close);
        }
        for plan in plans {
            for style in [WeekBar::Days, WeekBar::Budgets] {
                let m = Model {
                    weekly_plan: Some(plan),
                    week_bar: style,
                    weekly: Some(Limit { used: plan.used, resets_at: Some(NOW + 30 * 3600) }),
                    ..base.clone()
                };
                let l = drawn(&m, None, &View::default());
                // Each day's tip, above the day when there's no room below it.
                for (i, h) in l.hits.iter().enumerate().filter(|(_, h)| matches!(h.action, Action::Day(..))) {
                    drawn(&m, Some((i, h.tag)), &View::default());
                }
            }
        }
    }

    /// Budgets: today over its budget grows to what it used, the days after it
    /// shrink to share what's left, and the bar still ends where it did.
    #[test]
    fn today_over_its_budget_takes_room_from_the_days_after() {
        let base = model();
        let day_hits = |used: f64| {
            let plan = forecast::plan(&[], used, NOW + 6 * 86_400 + 12 * 3600, NOW);
            assert_eq!(plan.today, 0);
            let m = Model {
                weekly_plan: Some(plan),
                week_bar: WeekBar::Budgets,
                weekly: Some(Limit { used, resets_at: Some(NOW + 6 * 86_400 + 12 * 3600) }),
                ..base.clone()
            };
            let l = drawn(&m, None, &View::default());
            l.hits.iter().filter(|h| matches!(h.action, Action::Day(..))).map(|h| (h.x, h.w)).collect::<Vec<_>>()
        };
        let within = day_hits(5.0);
        let over = day_hits(30.0);
        assert_eq!(over.len(), 7);
        // Today is 30 of 100: about three tenths of the bar, the days after narrower.
        assert!(over[0].1 > 2.0 * within[0].1, "{within:?} {over:?}");
        assert!(over[1].1 < within[1].1, "{within:?} {over:?}");
        let end = |d: &[(f32, f32)]| d.last().map(|(x, w)| x + w).unwrap_or_default();
        assert!((end(&within) - end(&over)).abs() < 1.0);
    }

    /// Rows show what the user missed: done and not looked at (green), a waiting
    /// session's cache running or run out (red, over green).
    #[test]
    fn rows_show_what_was_missed() {
        let mut r = row(0, Status::Done, false);
        r.cache_left = Some(3000);
        assert_eq!(missed(&r), Some(Missed::Done));
        r.seen = true;
        assert_eq!(missed(&r), None);
        r.seen = false;
        r.cache_left = Some(120);
        assert_eq!(missed(&r), Some(Missed::Cache));
        let mut r = row(1, Status::NeedsInput, false);
        r.cache_left = Some(-60);
        assert_eq!(missed(&r), Some(Missed::Cache));
        r.cache_left = None;
        assert_eq!(missed(&r), None);
        let mut r = row(2, Status::Idle, false);
        r.cache_left = Some(-60);
        assert_eq!(missed(&r), None);
    }

    /// A request's tooltip: its branch, and since when its state is, relative and as a time.
    #[test]
    fn a_requests_tooltip_says_its_branch_and_since_when() {
        i18n::set(Choice::English);
        let c = forge::Change {
            forge: forge::Forge::GitLab,
            number: 37,
            title: "Fix the flaky login test".into(),
            url: "https://example.com/37".into(),
            project: "acme/api".into(),
            state: forge::State::Open,
            draft: false,
            checks: Some(forge::Checks::Failed),
            checks_at: NOW - 12 * 60,
            updated: NOW - 3600,
            branch: "fix/flaky-login".into(),
        };
        let tip = ChangeTip::of(&c, "Pipeline failed");
        assert_eq!(tip.title, "!37 Fix the flaky login test");
        let lines = tip.lines(NOW);
        let time = timefmt::local_time(NOW - 12 * 60, false);
        assert_eq!(lines[0], ("Branch fix/flaky-login".to_string(), Ink::Dim));
        assert_eq!(lines[1], (format!("Pipeline failed 12m ago · {time}"), Ink::Bad));
        // Running: for how long, since when.
        let running = forge::Change { checks: Some(forge::Checks::Running), ..c.clone() };
        let lines = ChangeTip::of(&running, "Pipeline running").lines(NOW);
        assert_eq!(lines[1].0, format!("Pipeline running for 12m · since {time}"));
        // Merged: since it last changed; open without checks: the state, then when.
        let merged = forge::Change { state: forge::State::Merged, ..c.clone() };
        let hour = timefmt::local_time(NOW - 3600, false);
        assert_eq!(ChangeTip::of(&merged, "Merged").lines(NOW)[1].0, format!("Merged 1h ago · {hour}"));
        let open = forge::Change { checks: None, branch: String::new(), ..c.clone() };
        let lines = ChangeTip::of(&open, "open").lines(NOW);
        assert_eq!(lines, [("open".to_string(), Ink::Dim), (format!("Updated 1h ago · {hour}"), Ink::Dim)]);
        // Nothing known about the time: the state alone.
        let unknown = forge::Change { checks_at: 0, ..c };
        assert_eq!(ChangeTip::of(&unknown, "Pipeline failed").lines(NOW)[1].0, "Pipeline failed");
    }

    /// A right-click anywhere on a session's row, its buttons too, finds the session.
    #[test]
    fn a_right_click_finds_the_row_under_it() {
        let m = model();
        let l = drawn(&m, None, &View::default());
        for h in &l.hits {
            let (x, y) = (h.x + h.w / 2.0, h.y + h.h / 2.0);
            match &h.action {
                Action::Session(id) | Action::Hide(id) | Action::Pin(id) => {
                    assert_eq!(session_at(&l.hits, x, y).as_ref(), Some(id));
                }
                Action::Refresh | Action::Settings => assert_eq!(session_at(&l.hits, x, y), None),
                _ => {}
            }
        }
    }

    /// Muted or snoozed: a sign in the header, its tooltip, a click to end it.
    #[test]
    fn the_header_says_when_notifications_are_held_back() {
        use crate::settings::Hush;
        i18n::set(Choice::English);
        for (hush, until) in [(Hush::Muted, None), (Hush::Snoozed, Some(NOW + 3600)), (Hush::Snoozed, None)] {
            let m = Model { hush, snoozed_until: until, ..model() };
            let l = drawn(&m, None, &View::default());
            let (i, h) = l.hits.iter().enumerate().find(|(_, h)| h.action == Action::EndHush).unwrap();
            drawn(&m, Some((i, h.tag)), &View::default());
        }
        let l = drawn(&model(), None, &View::default());
        assert!(!l.hits.iter().any(|h| h.action == Action::EndHush));
    }

    /// The part over a day's budget starts where the budget ends.
    #[test]
    fn the_part_over_a_budget_is_darker() {
        let day = |budget, used| forecast::Day { budget, used, ..forecast::Day::default() };
        assert_eq!(over_from(&day(10.0, Some(20.0))), Some(0.5));
        assert_eq!(over_from(&day(0.0, Some(2.0))), Some(0.0));
        assert_eq!(over_from(&day(10.0, Some(9.0))), None);
        assert_eq!(over_from(&day(10.0, None)), None);
    }

    /// The day after one that overspent, on a week that runs out because of it:
    /// green while it keeps to its own budget, in both styles.
    #[test]
    fn on_a_week_running_out_a_day_that_kept_its_budget_is_green_and_today_yellow() {
        let pal = &theme::palette(true);
        // A window from midnight (UTC, as `forecast::plan` has its days).
        let reset = (NOW / 86_400 + 6) * 86_400;
        let start = reset - forecast::WEEK;
        // The first day used 40 %, the next one 1 % so far, a few hours in.
        let h = [
            forecast::Sample { at: start + 60, used: 0.0, resets_at: Some(reset), plan: None },
            forecast::Sample { at: start + 86_400 - 60, used: 40.0, resets_at: Some(reset), plan: None },
        ];
        let now = start + 86_400 + 8 * 3600;
        let plan = forecast::plan(&h, 41.0, reset, now);
        assert_eq!((plan.today, plan.standing()), (1, forecast::Pace::Out));
        assert!(!plan.days[1].over() && !plan.today_over_pace());
        assert_eq!(ink(pal, day_tone(&plan, 1)), pal.warn);
        assert_eq!(ink(pal, day_tone(&plan, 0)), pal.crit);
        // The day after, it's one that kept to its budget.
        let mut later = h.to_vec();
        later.push(forecast::Sample { at: start + 2 * 86_400 - 60, used: 41.0, resets_at: Some(reset), plan: None });
        let later = forecast::plan(&later, 42.0, reset, now + 86_400);
        assert_eq!((later.today, later.standing()), (2, forecast::Pace::Out));
        assert_eq!(ink(pal, day_tone(&later, 1)), pal.done);
        // Today ahead of its own pace: yellow too.
        let ahead = forecast::plan(&h, 49.0, reset, now);
        assert!(ahead.today_over_pace() && !ahead.days[1].over());
        assert_eq!(ink(pal, day_tone(&ahead, 1)), pal.warn);
    }

    /// A day too narrow for its name shows its first letter.
    #[test]
    fn narrow_days_keep_their_first_letter() {
        let plan = forecast::plan(&[], 30.0, NOW + 6 * 86_400 + 12 * 3600, NOW);
        let m = Model {
            weekly_plan: Some(plan),
            week_bar: WeekBar::Budgets,
            weekly: Some(Limit { used: 95.0, resets_at: Some(NOW + 6 * 86_400 + 12 * 3600) }),
            ..model()
        };
        drawn(&m, None, &View::default());
    }

    #[test]
    fn day_tips_say_what_a_day_used() {
        i18n::set(Choice::English);
        let mut plan = week(46.0);
        let today = plan.today;
        let ink = |plan: &forecast::Plan, i: usize| day_tip(plan, i, "Day").2;
        // A day still to come: what its budget will be (adaptive budgets), or nothing more.
        if today < 6 {
            assert_eq!(ink(&plan, 6).len(), 2);
            plan.budget = forecast::Budget::Even;
            assert_eq!(ink(&plan, 6).len(), 1);
        }
        // A day the readings don't tell.
        assert_eq!(ink(&plan, 2)[1].1, Ink::Dim);
        // Used just its budget: no "under" or "over".
        assert_eq!(ink(&plan, 3)[1].0, "Used 12.0%");
        // Today on an even week, and today ahead of it or behind it.
        let lines = ink(&plan, today);
        assert!(lines.iter().any(|(l, _)| l.starts_with("Week so far")), "{lines:?}");
        for (used, elapsed) in [(46.0, 0.46), (40.0, 0.46), (60.0, 0.46)] {
            plan.used = used;
            plan.elapsed = elapsed;
            assert!(ink(&plan, today).iter().any(|(l, _)| l.starts_with("Week so far")));
        }
        // A day before today that used its even share: the week on pace after it.
        let (start, end) = (plan.days[0].begin, plan.days[6].end);
        let d = &mut plan.days[0];
        d.budget = 100.0 * (d.end - start) as f64 / (end - start) as f64;
        (d.before, d.used) = (Some(0.0), Some(d.budget));
        assert_eq!(ink(&plan, 0)[2], ("Week after this day: on pace".into(), Ink::Dim));
    }

    #[test]
    fn session_rows_show_every_state() {
        let base = Model { gpg: None, codex: None, copilot: None, error: None, mine: Vec::new(), ..model() };
        let mut rows = Vec::new();
        for (i, status) in [Status::NeedsInput, Status::Working, Status::Done, Status::Idle].into_iter().enumerate() {
            for variant in 0..6 {
                let mut r = row(i, status, false);
                r.id = format!("s{i}-{variant}");
                r.seen = variant % 2 == 1;
                r.urgent = variant == 2;
                r.archived = variant >= 4;
                r.vscode = variant != 3;
                r.pinned = variant == 1;
                r.details = if variant == 5 { String::new() } else { r.details };
                r.cache_left = [Some(3000), Some(120), Some(-5), None, Some(0), Some(59 * 60)][variant];
                r.agents = variant % 3;
                r.watching = (variant == 3).then(|| "Wait for the deploy".into());
                r.context = match variant {
                    1 => Some(crate::transcripts::Fill { share: 0.72, soon: false }),
                    2 => Some(crate::transcripts::Fill { share: 0.95, soon: true }),
                    _ => None,
                };
                r.change = match variant {
                    0 => Some(ChangeLine {
                        text: "!37 · Merged".into(),
                        url: None,
                        checks: None,
                        merged: true,
                        tip: ChangeTip { title: "main".into(), own: true, ..ChangeTip::default() },
                    }),
                    3 => Some(ChangeLine {
                        text: "#8 · Checks passed".into(),
                        url: Some("https://example.com/8".into()),
                        checks: Some(forge::Checks::Passed),
                        merged: false,
                        tip: ChangeTip::default(),
                    }),
                    4 => Some(ChangeLine {
                        text: "!9 · Pipeline failed".into(),
                        url: Some("https://example.com/9".into()),
                        checks: Some(forge::Checks::Failed),
                        merged: false,
                        tip: ChangeTip::default(),
                    }),
                    5 => Some(ChangeLine {
                        text: "!10 · open".into(),
                        url: Some("https://example.com/10".into()),
                        checks: Some(forge::Checks::Canceled),
                        merged: false,
                        tip: ChangeTip::default(),
                    }),
                    _ => None,
                };
                rows.push(r);
            }
        }
        // Other providers' sessions: Codex's without buttons, Copilot's with statistics only.
        for (i, other) in [(0, Provider::Codex), (1, Provider::Copilot)] {
            for status in [Status::Working, Status::Idle] {
                let mut r = row(i, status, true);
                r.id = format!("{other:?}-{status:?}");
                r.other = Some(other);
                rows.push(r);
            }
        }
        let n = rows.len();
        let m = Model { sessions: rows, ..base };
        let open = View { expanded: true, ..View::default() };
        let l = drawn_hovering_each(&m, &open);
        let rows_shown = l.hits.iter().filter(|h| matches!(h.action, Action::Session(_))).count();
        assert_eq!(rows_shown, n);
        // Only the pills with an address open something, and compact rows have none.
        let pills =
            l.hits.iter().filter(|h| matches!(&h.action, Action::Open(u) if u.starts_with("https://example.com/")));
        let with_url = |r: &&SessionRow| r.status != Status::Idle && r.change.as_ref().is_some_and(|c| c.url.is_some());
        assert_eq!(pills.count(), m.sessions.iter().filter(with_url).count());
        // In a terminal or in VS Code, with its icon.
        windows_com();
        let with_icon = Model { vscode_exe: Some(gfx::testing::system_exe()), ..m };
        let l = drawn(&with_icon, None, &open);
        for (i, h) in l.hits.iter().enumerate().filter(|(_, h)| matches!(h.action, Action::Session(_))).step_by(5) {
            drawn(&with_icon, Some((i, h.tag)), &open);
        }
    }

    /// COM for this test's thread, which loading an icon needs (the app has it on its UI thread).
    fn windows_com() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // SAFETY: plain initialisation of this thread; a second call just says so.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    }

    #[test]
    fn the_list_scrolls_with_a_thumb_and_links() {
        let mut m = Model { gpg: None, mine: Vec::new(), ..model() };
        m.sessions = (0..20).map(|i| row(i % 4, if i < 10 { Status::Working } else { Status::Idle }, false)).collect();
        for (i, r) in m.sessions.iter_mut().enumerate() {
            r.id = format!("s{i}");
        }
        let open = View { expanded: true, list_max: Some(200.0), scroll: 300.0, ..View::default() };
        let l = drawn_hovering_each(&m, &open);
        // Rows out of view can't be clicked.
        assert!(l.hits.iter().any(|h| matches!(h.action, Action::Session(_)) && h.h == 0.0));
        drawn_hovering_each(&m, &View::default());
        // Room for all of it: no thumb.
        drawn(&m, None, &View { list_max: Some(10_000.0), ..open });
        // Only idle sessions: "Recent" right at the top.
        let idle =
            Model { sessions: m.sessions.iter().filter(|r| r.status == Status::Idle).cloned().collect(), ..m.clone() };
        drawn(&idle, None, &View::default());
        // None at all.
        let none = Model { sessions: Vec::new(), hidden: 1, tracking: tracking::State::Off, ..m.clone() };
        let l = drawn_hovering_each(&none, &View::default());
        assert!(l.hits.iter().any(|h| h.action == Action::UnhideAll));
        assert!(l.hits.iter().any(|h| h.action == Action::EnableTracking));
        // Its ×: put away, the line is gone.
        let tip = l.hits.iter().find(|h| h.action == Action::EnableTracking).unwrap();
        let hide = l.hits.iter().find(|h| h.action == Action::HideHooksTip).unwrap();
        assert_eq!((hide.y, hide.desc.name.as_str()), (tip.y, "Don't show again"));
        let put_away = drawn(&Model { hooks_tip: false, ..none.clone() }, None, &View::default());
        assert!(!put_away.hits.iter().any(|h| matches!(h.action, Action::EnableTracking | Action::HideHooksTip)));
        let on = Model { tracking: tracking::State::On, hidden: 0, ..none };
        assert!(
            !drawn(&on, None, &View::default())
                .hits
                .iter()
                .any(|h| matches!(h.action, Action::EnableTracking | Action::UnhideAll))
        );
    }

    /// What's off can be put away; what doesn't work can't.
    #[test]
    fn says_what_the_codex_hooks_need() {
        use tracking::codex::Hint;
        for hint in [Hint::Off, Hint::Trust, Hint::Repair] {
            for codex in [model().codex, None] {
                let l = drawn_hovering_each(&Model { codex_hint: Some(hint), codex, ..model() }, &View::default());
                let line = l.hits.iter().find(|h| h.action == Action::CodexHooks).unwrap();
                assert_eq!(line.desc.name, hint.text());
                let hide = l.hits.iter().find(|h| h.action == Action::HideCodexHint);
                assert_eq!(hide.is_some(), hint == Hint::Off);
                let end = hide.map_or(WIDTH - PAD, |h| h.x);
                assert!(line.x + line.w <= end + 6.0, "{hint:?}: it fits");
            }
        }
    }

    #[test]
    fn the_gpg_key_says_how_long_it_stays_unlocked() {
        let base = Model { sessions: Vec::new(), ..model() };
        for gpg in [
            Gpg { unlocked: true, left: Some(1200), total: 3600, at_least: true },
            Gpg { unlocked: true, left: Some(60), total: 3600, at_least: false },
            Gpg { unlocked: true, left: Some(0), total: 0, at_least: false },
            Gpg { unlocked: true, left: None, total: 3600, at_least: false },
            Gpg { unlocked: false, left: None, total: 3600, at_least: false },
        ] {
            let m = Model { gpg: Some(gpg), ..base.clone() };
            let with = drawn(&m, None, &View::default()).height;
            let without = drawn(&Model { gpg: None, ..m }, None, &View::default()).height;
            assert!(with > without + 20.0);
        }
    }

    #[test]
    fn other_providers_show_their_limits() {
        let base = Model { sessions: Vec::new(), gpg: None, ..model() };
        let limit = |used, resets_at| Some(Limit { used, resets_at });
        let codex = |weekly, five_hour, at| Codex {
            plan: None,
            weekly,
            weekly_plan: None,
            five_hour,
            five_hour_simulated: false,
            at,
        };
        let height =
            |cx| drawn(&Model { codex: Some(cx), copilot: None, ..base.clone() }, None, &View::default()).height;
        // A day old, with one limit; near the end of both; one reset, one without data.
        let one = height(codex(limit(41.0, Some(NOW + 3600)), None, NOW - 86_400));
        let two = height(codex(limit(85.0, Some(NOW + 3600)), limit(97.0, None), NOW));
        assert!(two > one + 20.0, "{two} vs {one}");
        assert_eq!(height(codex(limit(50.0, Some(NOW - 10)), None, NOW)), one);
        assert_eq!(height(codex(None, limit(0.0, None), NOW)), one);
        let copilot = Copilot {
            plan: None,
            label: "Premium requests".into(),
            limit: Limit { used: 100.0, resets_at: Some(NOW + 40 * 86_400) },
            at: NOW,
        };
        drawn(&Model { copilot: Some(copilot), codex: None, claude: false, ..base }, None, &View::default());
    }

    /// Codex's week has its days, like Claude's: alone, and next to Claude's with its own split.
    #[test]
    fn codex_has_its_week_split_into_days() {
        let split = (forecast::Budget::Even, Some([Some(40), None, None, None, None, None, None]));
        let plan = forecast::plan_with(&[], 41.0, NOW + 30 * 3600, NOW, split, &|_| 0);
        let codex = Codex { weekly_plan: Some(plan), five_hour: None, ..model().codex.unwrap() };
        let days = |m: &Model, who| {
            let hits = drawn(m, None, &View::default()).hits;
            hits.iter().filter(|h| matches!(h.action, Action::Day(w, _) if w == who)).count()
        };
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            let both = Model { codex: Some(codex.clone()), ..model() };
            assert_eq!((days(&both, Provider::Claude), days(&both, Provider::Codex)), (7, 7));
            let alone = Model { claude: false, plan: None, updated_at: None, error: None, ..both.clone() };
            assert_eq!((days(&alone, Provider::Claude), days(&alone, Provider::Codex)), (0, 7));
            // The title leads to the usage page of whose limits it shows.
            let leads = |m: &Model, to: &str| {
                let hits = drawn(m, None, &View::default()).hits;
                hits.iter().any(|h| matches!(&h.action, Action::Open(u) if u == to))
            };
            assert!(leads(&both, USAGE_PAGE) && !leads(&both, CODEX_USAGE_PAGE));
            assert!(leads(&alone, CODEX_USAGE_PAGE) && !leads(&alone, USAGE_PAGE));
            let nobody = Model { codex: None, ..alone.clone() };
            assert!(!leads(&nobody, USAGE_PAGE) && !leads(&nobody, CODEX_USAGE_PAGE));
        }
        // Collapsed, only its heading.
        let m = Model { codex: Some(codex), collapsed: vec![section::CODEX.into()], ..model() };
        assert_eq!(days(&m, Provider::Codex), 0);
    }

    #[test]
    fn the_mailbox_lists_inboxes_with_unread_messages() {
        let base = Model { sessions: Vec::new(), gpg: None, codex: None, copilot: None, ..model() };
        let height = |mailbox| drawn(&Model { mailbox, ..base.clone() }, None, &View::default()).height;
        let without = height(None);
        // Not found yet: left out.
        assert_eq!(height(Some(crate::mailbox::Snapshot::default())), without);
        i18n::set(Choice::English);
        let all = mail();
        let lines = sender_lines(&all.inboxes[0], NOW);
        // Three messages per sender, the rest counted; the senders with the
        // most first, until the tip has fourteen lines.
        assert_eq!(lines.len(), 14);
        assert_eq!(lines[0], ("alpha · 5 messages".into(), Ink::Warn));
        assert_eq!(lines[4], ("   and 2 more".into(), Ink::Dim));
        assert!(lines.iter().any(|(l, _)| l.starts_with("   Re: ")));
        // One unread message; everything handled.
        let mut one = mail();
        one.inboxes.remove(0);
        let mut handled = mail();
        for inbox in &mut handled.inboxes {
            inbox.unread.clear();
            inbox.unread_count = 0;
        }
        let m = Model { mailbox: Some(handled.clone()), ..base.clone() };
        let l = drawn_hovering_each(&m, &View::default());
        assert!(l.hits.iter().any(|h| h.action == Action::Folder(PathBuf::from("mailbox"))));
        assert!(height(Some(one)) > without);
        // A mailbox without inboxes: just its heading.
        let empty = crate::mailbox::Snapshot { root: Some(PathBuf::from("mailbox")), inboxes: Vec::new() };
        assert!(height(Some(empty)) > without);
        drawn_hovering_each(&Model { mailbox: Some(all), ..base }, &View::default());
    }

    #[test]
    fn names_states_and_counts() {
        i18n::set(Choice::English);
        let all = [forge::Checks::Running, forge::Checks::Passed, forge::Checks::Failed, forge::Checks::Canceled];
        let texts: Vec<&str> = [forge::Forge::GitLab, forge::Forge::GitHub]
            .into_iter()
            .flat_map(|f| all.map(|c| checks_text(f, c)))
            .collect();
        assert_eq!(texts.len(), 8);
        assert!(texts.iter().all(|t| !t.is_empty()));
        let pal = &theme::palette(true);
        assert_eq!(checks_color(pal, None, true), pal.plan_to);
        assert_eq!(checks_color(pal, Some(forge::Checks::Canceled), false), pal.text_dim);
    }

    #[test]
    fn the_window_scrolls_hovers_and_hits_without_showing() {
        let mut f = Flyout::new();
        // Without its window class (the app registers it when it starts): no window.
        f.create();
        assert!(f.hwnd.is_none());
        assert!(!f.visible() && !f.just_hidden());
        // Without a window, nothing shows.
        f.show(model(), RECT::default(), 96, true);
        assert!(!f.visible());
        f.hide();
        // Fits: no scrolling.
        let m = model();
        let (h, hits, view) = f.layout(&m, 10_000.0).unwrap();
        assert!(h > 400.0 && view.list_max.is_none() && view.scroll == 0.0);
        assert!(!f.wheel(-120));
        // Doesn't fit: the session list scrolls, down and back up, never past its ends.
        f.view.scroll = 1_000.0;
        let (short, _, view) = f.layout(&m, 300.0).unwrap();
        assert!(short < h && view.list_max.is_some());
        assert!(view.scroll < 1_000.0);
        f.view = view;
        assert!(f.wheel(120));
        assert!(f.wheel(-240));
        assert!(f.view.scroll > 0.0);
        f.set_expanded(true);
        assert!(f.view.expanded && f.view.scroll == 0.0);
        // The mouse over the refresh button: hovering something to click.
        f.hits = hits;
        f.scale = 1.5;
        let r = &f.hits[0];
        let (x, y) = (((r.x + 1.0) * 1.5) as i32, ((r.y + 1.0) * 1.5) as i32);
        f.set_mouse(Some((x, y)));
        assert!(f.hovering());
        assert_eq!(f.hit(x, y), Some(Action::Refresh));
        // Over a day of the weekly bar: hovered, but nothing to click.
        let day = f.hits.iter().find(|h| matches!(h.action, Action::Day(..))).map(|h| (h.x + 1.0, h.y + 1.0)).unwrap();
        f.set_mouse(Some(((day.0 * 1.5) as i32, (day.1 * 1.5) as i32)));
        assert!(!f.hovering());
        f.set_mouse(None);
        assert!(!f.hovering());
        assert_eq!(f.hit(-10, -10), None);
    }

    /// Its window, made as the app makes it (of the tests' class), is painted with
    /// nothing to show and with the flyout, a row hovered, and never shown.
    #[test]
    fn paints_its_window_without_showing_it() {
        let mut f = Flyout::new();
        f.create_of(crate::frame::testing::class());
        let window = crate::frame::testing::Gone(f.hwnd.unwrap());
        f.paint(window.0);
        let m = model();
        let (_, hits, view) = f.layout(&m, 10_000.0).unwrap();
        (f.model, f.hits, f.view, f.hover) = (Some(m), hits, view, Some(0));
        f.paint(window.0);
        assert!(!crate::frame::testing::shown(window.0));
    }

    #[test]
    fn the_keyboard_moves_the_focus_and_clicks_what_it_is_on() {
        let mut f = Flyout::new();
        let m = model();
        let (_, hits, view) = f.layout(&m, 10_000.0).unwrap();
        f.hits = hits;
        f.view = view;
        // Nothing focused yet: Enter does nothing.
        assert_eq!(f.focused(), None);
        // Tab: the first area (the refresh button), then the next ones in turn.
        assert!(!f.move_focus(Step::Next, false), "the list fits: nothing to scroll");
        assert_eq!(f.focused(), Some(Action::Refresh));
        f.move_focus(Step::Next, false);
        assert_eq!(f.focus, Some(1));
        // Shift+Tab from the first: round to the last.
        f.move_focus(Step::Back, false);
        f.move_focus(Step::Back, false);
        assert_eq!(f.focus, Some(f.hits.len() - 1));
        // The days of the weekly bar only show tooltips: Tab goes past them.
        f.focus = None;
        for _ in 0..f.hits.len() {
            f.move_focus(Step::Next, false);
            assert!(!matches!(f.focused(), Some(Action::Day(..) | Action::Note)));
        }
        // Down goes from row to row, past the buttons on them; Tab stops at those too.
        let rows: Vec<usize> =
            f.hits.iter().enumerate().filter(|(_, h)| matches!(h.action, Action::Session(_))).map(|(i, _)| i).collect();
        assert!(rows[1] > rows[0] + 1, "the second row has buttons");
        f.focus = Some(rows[0]);
        f.move_focus(Step::Next, true);
        assert_eq!(f.focus, Some(rows[1]));
        f.move_focus(Step::Back, true);
        assert_eq!(f.focus, Some(rows[0]));
        f.move_focus(Step::Next, false);
        assert_eq!(f.focus, Some(rows[0] + 1));
        assert!(matches!(f.focused(), Some(Action::Hide(_))), "{:?}", f.focused());
        // A click moves the focus there and hides its ring: Enter does nothing until
        // the keyboard is used again.
        f.scale = 1.0;
        let r = f.hits[0].clone();
        assert_eq!(f.hit(r.x as i32 + 1, r.y as i32 + 1), Some(Action::Refresh));
        assert_eq!((f.focus, f.focused()), (Some(0), None));
        f.move_focus(Step::Next, false);
        assert_eq!(f.focus, Some(1));
        // A new layout keeps it on the same area.
        let (_, hits, _) = f.layout(&m, 10_000.0).unwrap();
        f.focus = hits::keep(&f.hits, f.focus, &hits, focusable);
        assert_eq!(f.focus, Some(1));
    }

    /// What screen readers get from the flyout: each area named as it's drawn, of its
    /// kind, in pixels (here at 150 %); rows scrolled out of view hidden.
    #[test]
    fn screen_readers_hear_each_area_as_it_is_drawn() {
        use crate::hits::Kind;
        i18n::set(Choice::English);
        let m = model();
        let mut f = Flyout::new();
        let (_, hits, view) = f.layout(&m, 10_000.0).unwrap();
        (f.hits, f.view, f.scale) = (hits, view, 1.5);
        let heard = f.nodes();
        assert_eq!(heard.len(), f.hits.len());
        let said = |a: &Action| {
            let i = f.hits.iter().position(|h| &h.action == a).unwrap();
            (heard[i].desc.name.clone(), heard[i].desc.kind, heard[i].desc.state)
        };
        assert_eq!(said(&Action::Refresh), ("Update usage and sessions now".into(), Kind::Button, None));
        assert_eq!(said(&Action::Settings).0, "Settings");
        assert_eq!(said(&Action::Stats(None)).0, "Statistics");
        let usage = said(&Action::Open(USAGE_PAGE.to_string()));
        assert_eq!((usage.0.as_str(), usage.1), ("Usage · Ultra", Kind::Link));
        // A session's row: its title, state and window; its buttons say whose they are.
        let title = &m.sessions[1].title;
        assert_eq!(said(&Action::Session("s1".into())), (format!("{title}, Working · 3m, project-1"), Kind::Row, None));
        assert_eq!(said(&Action::Hide("s1".into())).0, format!("Hide {title}"));
        assert_eq!(said(&Action::Stats(Some("s1".into()))).0, format!("Statistics of {title}"));
        // Pinned or not: a switch.
        assert_eq!(said(&Action::Pin("s1".into())).1, Kind::Switch);
        assert_eq!((said(&Action::Pin("s1".into())).2, said(&Action::Pin("s0".into())).2), (Some(true), Some(false)));
        // Its live view, with the extension on; none on rows without it.
        assert_eq!(said(&Action::Live("s1".into())), (format!("Live view of {title}"), Kind::Button, None));
        let live = |id: &str| f.hits.iter().any(|h| h.action == Action::Live(id.into()));
        assert!(live("s0") && !live("s2") && live("s5"));
        // The archived one says so; the days of the weekly bar only tell (no click).
        assert!(said(&Action::Session("s4".into())).0.ends_with(", archived"));
        assert_eq!(said(&Action::Day(Provider::Claude, 0)).1, Kind::Info);
        assert!(heard.iter().all(|n| !n.desc.name.is_empty()), "{heard:?}");
        // In pixels.
        let i = f.hits.iter().position(|h| h.action == Action::Settings).unwrap();
        let h = &f.hits[i];
        assert_eq!(
            heard[i].rect,
            [
                (h.x * 1.5).round() as i32,
                (h.y * 1.5).round() as i32,
                (h.w * 1.5).round() as i32,
                (h.h * 1.5).round() as i32
            ]
        );
        // A long list that scrolls: the rows out of view are hidden.
        let mut long = model();
        long.sessions = (0..20).map(|i| row(i % 4, Status::Working, false)).collect();
        for (i, r) in long.sessions.iter_mut().enumerate() {
            r.id = format!("s{i}");
        }
        f.view.expanded = true;
        let (_, hits, view) = f.layout(&long, 700.0).unwrap();
        (f.hits, f.view) = (hits, view);
        let rows: Vec<bool> = f.nodes().iter().filter(|n| n.desc.kind == Kind::Row).map(|n| n.hidden).collect();
        assert_eq!(rows.len(), 20);
        assert!(!rows[0] && rows[19]);
    }

    /// A screen reader's Invoke does what a click does; its SetFocus moves the focus
    /// as Tab does. Either only on the area it meant.
    #[test]
    fn a_screen_reader_clicks_and_focuses_the_area_it_meant() {
        let mut f = Flyout::new();
        let (_, hits, view) = f.layout(&model(), 10_000.0).unwrap();
        (f.hits, f.view) = (hits, view);
        let settings = f.hits.iter().position(|h| h.action == Action::Settings).unwrap();
        assert_eq!(f.invoke(settings, "Refresh"), None, "another area by now");
        assert_eq!(f.invoke(settings, "Settings"), Some(Action::Settings));
        assert_eq!((f.focus, f.keyboard), (Some(settings), false));
        assert!(!f.focus_on(0, "Settings"));
        assert!(!f.focus_on(settings, "Settings"), "the list fits: nothing to scroll");
        assert_eq!((f.focus, f.keyboard), (Some(settings), true));
        assert_eq!(f.focused(), Some(Action::Settings));
        // Not to what only shows a tooltip.
        let day = f.hits.iter().position(|h| h.action == Action::Day(Provider::Claude, 0)).unwrap();
        f.focus_on(day, "Day(0)");
        assert_eq!(f.focus, Some(settings));
    }

    /// Limits of every agent, requests, a mailbox: on a small screen more than fits without
    /// any session. All of it but the header scrolls, down to the last link.
    #[test]
    fn everything_scrolls_when_the_rest_alone_is_higher_than_the_screen() {
        let m = Model { hidden: 2, ..full() };
        let mut f = Flyout::new();
        let room = 400.0;
        let (h, hits, view) = f.layout(&m, room).unwrap();
        assert!(view.all && h <= room, "{h}");
        let last = hits.iter().position(|h| h.action == Action::UnhideAll).unwrap();
        assert_eq!(hits[last].h, 0.0, "below what shows");
        assert!(hits.iter().any(|h| h.action == Action::Settings && h.h > 0.0));
        (f.hits, f.view) = (hits, view);
        assert!(f.wheel(-12_000));
        let (h, hits, view) = f.layout(&m, room).unwrap();
        assert!(hits[last].h > 0.0 && hits[last].y + hits[last].h <= h);
        assert!(hits.iter().any(|h| h.action == Action::Settings && h.h > 0.0), "the header stays");
        drawn(&m, None, &view);
        // The keyboard gets there too.
        (f.hits, f.view.scroll) = (hits, 0.0);
        (f.focus, f.reveal) = (Some(last), true);
        let (_, hits, view) = f.layout(&m, room).unwrap();
        assert!(view.scroll > 0.0 && hits[last].h > 0.0);
        // With more room only the list scrolls, as before.
        let whole = render(None, &m, None, None, &View::default()).unwrap().height;
        assert!(!f.layout(&m, whole - 10.0).unwrap().2.all);
    }

    /// Every section that collapses: its heading stays, with the most important of it.
    #[test]
    fn sections_collapse_to_one_line_and_back() {
        i18n::set(Choice::English);
        let m = full();
        let all = drawn(&m, None, &View::default());
        let ids = |l: &Layout| -> Vec<String> {
            let id = |h: &Hit| if let Action::Section(id) = &h.action { Some(id.clone()) } else { None };
            l.hits.iter().filter_map(id).collect()
        };
        let sections = ids(&all);
        for id in [
            section::WEEKLY,
            section::FABLE,
            section::FIVE_HOUR,
            section::CODEX,
            section::COPILOT,
            section::CHANGES,
            section::MAILBOX,
        ] {
            assert!(sections.iter().any(|s| s == id), "{id}: {sections:?}");
            let one = drawn(&Model { collapsed: vec![id.to_string()], ..m.clone() }, None, &View::default());
            assert!(one.height < all.height - 15.0, "{id}: {} of {}", one.height, all.height);
            assert_eq!(ids(&one), sections, "{id}: all headings stay");
        }
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            for dark in [true, false] {
                let short = Model { dark, collapsed: sections.clone(), ..m.clone() };
                let l = drawn_hovering_each(&short, &View::default());
                assert_eq!(ids(&l), sections);
                let gone = |h: &Hit| matches!(h.action, Action::Day(..) | Action::Folder(_));
                assert!(!l.hits.iter().any(gone), "none of their rows");
            }
        }
        i18n::set(Choice::English);
        let short = render(None, &Model { collapsed: sections, ..m }, None, None, &View::default()).unwrap();
        let said = |id: &str| {
            let hit = short.hits.iter().find(|h| h.action == Action::Section(id.into())).unwrap();
            (hit.desc.name.clone(), hit.desc.help.clone())
        };
        assert_eq!(said(section::FABLE), ("Fable 4%".into(), "Expand".into()));
        assert_eq!(said(section::CODEX).0, "Codex · Weekly 41% · 5-hour 18%");
        assert_eq!(said(section::CHANGES).0, "Your MRs and PRs · 7 open · 1 failed");
        // A CI server: its own numbers, those of all its projects together.
        let server = Model { extensions: vec![ci(NOW)], collapsed: vec![section::extension("ci")], ..full() };
        let hits = drawn(&server, None, &View::default()).hits;
        let name = hits.iter().find(|h| h.action == Action::Section("ext:ci".into())).map(|h| h.desc.name.clone());
        assert_eq!(name.as_deref(), Some("GitLab · gitlab.example.com · 3 pending · 5 running"));
        assert_eq!(said(section::MAILBOX).0, format!("Mailbox · {}", mail().heading()));
        // Collapsed and expanded again.
        let mut kept = vec!["fable".to_string()];
        toggle_section(&mut kept, "mailbox".into());
        toggle_section(&mut kept, "fable".into());
        assert_eq!(kept, ["mailbox"]);
    }

    /// Wide: the sessions beside the rest, more of them, each column scrolling by itself.
    #[test]
    fn wide_the_sessions_have_a_column_of_their_own() {
        let mut m = Model { wide: true, ..full() };
        m.sessions = (0..40).map(|i| row(i % 4, if i < 20 { Status::Working } else { Status::Idle }, false)).collect();
        for (i, r) in m.sessions.iter_mut().enumerate() {
            r.id = format!("s{i}");
        }
        let mut f = Flyout::new();
        let (h, hits, view) = f.layout(&m, 10_000.0).unwrap();
        assert!(view.wide && view.side_max.is_none() && view.list_max.is_none());
        let is_row = |h: &&Hit| matches!(h.action, Action::Session(_));
        let rows: Vec<&Hit> = hits.iter().filter(is_row).collect();
        assert_eq!(rows.len(), 2 * MAX_ROWS);
        assert!(rows.iter().all(|r| r.x >= WIDTH && r.x + r.w <= width_of(true)));
        let beside = |h: &&Hit| matches!(h.action, Action::Section(_) | Action::Day(..) | Action::Folder(_));
        assert!(hits.iter().filter(beside).all(|h| h.x + h.w <= WIDTH));
        let one = f.layout(&Model { wide: false, ..m.clone() }, 10_000.0).unwrap().0;
        assert!(h < one, "{h} of {one}");
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            drawn_hovering_each(&m, &view);
        }
        // A low screen: each column scrolls where the mouse is.
        let room = 420.0;
        let (h, hits, view) = f.layout(&m, room).unwrap();
        assert!(h <= room + 0.5 && view.side_max.is_some() && view.list_max.is_some(), "{h}");
        drawn(&m, None, &view);
        let (last_row, last_side) = (
            hits.iter().rposition(|h| matches!(h.action, Action::Session(_))).unwrap(),
            hits.iter().position(|h| h.action == Action::UnhideAll).unwrap(),
        );
        assert_eq!((hits[last_row].h, hits[last_side].h), (0.0, 0.0), "below what shows");
        (f.hits, f.view, f.scale) = (hits, view, 1.0);
        f.mouse = Some((10, 200));
        assert!(f.wheel(-12_000));
        let (_, hits, view) = f.layout(&m, room).unwrap();
        assert!(hits[last_side].h > 0.0 && hits[last_row].h == 0.0);
        assert_eq!(view.scroll, 0.0);
        (f.hits, f.view) = (hits, view);
        f.mouse = Some((WIDTH as i32 + 10, 200));
        assert!(f.wheel(-12_000));
        let (_, hits, view) = f.layout(&m, room).unwrap();
        assert!(hits[last_row].h > 0.0 && view.scroll > 0.0);
        drawn(&m, None, &view);
        // The keyboard scrolls its column too.
        (f.hits, f.view) = (hits, View { scroll: 0.0, side_scroll: 0.0, ..view });
        for at in [last_row, last_side] {
            (f.focus, f.reveal) = (Some(at), true);
            assert!(f.layout(&m, room).unwrap().1[at].h > 0.0);
        }
        // Without room on the screen: one column, and no button for two.
        f.no_room = true;
        let (_, hits, view) = f.layout(&m, 10_000.0).unwrap();
        assert!(!view.wide && !hits.iter().any(|h| h.action == Action::Wide));
    }

    #[test]
    fn the_list_scrolls_to_show_the_focused_row() {
        let mut m = model();
        m.sessions = (0..20).map(|i| row(i % 4, Status::Working, false)).collect();
        for (i, r) in m.sessions.iter_mut().enumerate() {
            r.id = format!("s{i}");
        }
        let mut f = Flyout::new();
        f.view.expanded = true;
        let (_, hits, view) = f.layout(&m, 500.0).unwrap();
        assert!(view.list_max.is_some() && view.scroll == 0.0);
        f.hits = hits;
        f.view = view;
        // The last row, down below: the list must scroll to show it.
        let last = f.hits.iter().rposition(|h| matches!(h.action, Action::Session(_))).unwrap();
        assert_eq!(f.hits[last].h, 0.0, "scrolled out of view");
        f.focus = Some(last - 1);
        f.keyboard = true;
        assert!(f.move_focus(Step::Next, true));
        assert_eq!(f.focus, Some(last));
        let (_, hits, view) = f.layout(&m, 500.0).unwrap();
        assert!(view.scroll > 0.0);
        assert!(hits[last].h > 0.0, "in view now");
        // Without a key, a new layout doesn't scroll.
        f.reveal = false;
        let (_, _, again) = f.layout(&m, 500.0).unwrap();
        assert_eq!(again.scroll, 0.0);
    }
}
