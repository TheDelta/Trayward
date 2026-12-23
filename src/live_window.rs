//! The live view (an extension, off by default): what one Claude Code session's agent
//! writes and what it waits for, as it happens. A window like the statistics window, but
//! resizable: the session's name, project and state on top, a banner while it waits for
//! the user (what it wants, and the tool call it waits on), and the session's feed below
//! (`live.rs`): prompts, replies, tool calls with their results. The list follows the
//! newest entry until the user scrolls up; then "New below" brings them back down.
//!
//! The app reads the transcript on a thread of its own while the window is open
//! (`live::watch`) and hands each new feed to [`LiveWindow::set_feed`]. Like the other
//! windows, it lays out and draws in one function ([`render`]), works with the keyboard
//! (Tab through its buttons, Page Up and Down, Home and End scroll) and tells screen
//! readers each entry, its kind and its text.
//!
//! Prompts and replies are Markdown: read once per entry (`rich::parse`, kept by the
//! entry's number while its text stays the same) and drawn formatted (`rich_view`).
//! Screen readers get their text without the markup, and the links' addresses as help;
//! a link shows its address on hover and opens nothing.

use crate::a11y;
use crate::frame::{self, scale_of};
use crate::gfx::{self, Canvas, NORMAL, SEMIBOLD};
use crate::hits::{self, Kind, Step};
use crate::i18n::{f, t};
use crate::live::{self, Entry, Found, Snapshot, What};
use crate::rich::{self, Doc};
use crate::rich_view::{self, Link};
use crate::sessions::Status;
use crate::theme::{self, Palette};
use std::collections::HashMap;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetClientRect, IsWindowVisible, KillTimer, SW_HIDE, SW_SHOWNORMAL, SetForegroundWindow, SetTimer,
    SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
    WS_OVERLAPPED, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

pub const CLASS: PCWSTR = w!("Trayward.Live");

/// The window's client area when it opens, and the smallest it can be made (DIPs).
const WIDTH: f32 = 560.0;
const HEIGHT: f32 = 680.0;
pub const MIN_W: f32 = 380.0;
pub const MIN_H: f32 = 300.0;
const PAD: f32 = 16.0;
const HEADER_H: f32 = 66.0;
const GAP: f32 = 10.0;
/// Inside an entry: its text's distance from the entry's edge.
const INSET: f32 = 12.0;
const COPY_W: f32 = 28.0;
const WHEEL_STEP: f32 = 72.0;
/// A link's address on hover: at most this wide.
const TIP_W: f32 = 420.0;

/// A frame that can be resized and maximised, unlike the statistics window's.
pub const STYLE: WINDOW_STYLE =
    WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_THICKFRAME.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0);

const COPY: char = '\u{E8C8}';
const CHECK: char = '\u{E73E}';
const CROSS: char = '\u{E711}';
const OPEN: char = '\u{E8A7}';
const DOWN: char = '\u{E74B}';

/// A dialog option's button in the banner.
const CHOICE_H: f32 = 28.0;

/// Timer that animates scrolling.
pub const SCROLL_TIMER: usize = 1;

/// The session the window shows, as the app knows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub dark: bool,
    pub id: String,
    pub title: String,
    /// Its project (or VS Code window).
    pub project: String,
    pub status: Status,
    /// The state in words, with since when ("Needs you · 3m").
    pub status_text: String,
    /// What its Notification hook said while it waits ("Claude needs your permission to use Bash").
    pub notice: Option<String>,
    /// What the dialog its terminal shows while it waits asks, row by row, as the terminal
    /// shows it (the command, the file, the question): drawn above its options.
    pub asks: Vec<String>,
    /// The options of the dialog its terminal shows while it waits, that can be picked here
    /// (number and label; a permission's one-time Yes and No, a question's own options);
    /// none when there's no such dialog, or it's not read (yet).
    pub choices: Vec<(u32, String)>,
}

/// What the window asks the app to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Put text on the clipboard.
    Copy(String),
    /// Switch to the session (its VS Code window or terminal).
    Open(String),
    /// The window was closed: stop reading the transcript.
    Closed,
    /// Pick option `number` of the dialog session `id` shows (as [`Model::choices`] had it).
    Answer(String, u32),
}

/// What the window procedure tells the window.
#[derive(Debug)]
pub enum Input {
    Click(i32, i32),
    Mouse(Option<(i32, i32)>),
    Wheel(i16),
    /// Scroll by DIPs (keys): positive is down.
    Scroll(f32),
    /// A step of smooth scrolling.
    Tick,
    /// Tab or Shift+Tab.
    Focus(Step),
    /// Enter or Space: as a click on the focused button.
    Enter,
    /// A screen reader's Invoke on an area (its index and what it does, written out).
    Invoke(usize, String),
    /// A screen reader puts the keyboard's focus on an area.
    FocusOn(usize, String),
    /// The window's size changed.
    Resized,
    Paint,
    /// Escape, or the window's ✕.
    Close,
}

#[derive(Clone, Debug, PartialEq)]
enum Action {
    /// Switch to the session.
    Open,
    /// Copy an entry's text (by its number).
    Copy(u64),
    /// Down to the newest entries.
    End,
    /// An entry (by its number): read by screen readers, nothing to click.
    Entry(u64),
    /// The banner of a session that waits: read, nothing to click.
    Banner,
    /// An option of the dialog it shows (by its number).
    Answer(u32),
}

/// Tagged with whether it scrolls with the list.
type Hit = hits::Hit<Action, bool>;

/// Prompts' and replies' text read as Markdown, by the entry's number.
type Docs = HashMap<u64, Read>;

/// A prompt's or a reply's text as read, and what's worked out from it once: the list is laid out
/// for every frame (hover, scrolling), and long replies would take longer than a frame.
struct Read {
    text: String,
    doc: Doc,
    /// The text without its markup, for screen readers.
    plain: String,
    /// Its links' addresses, in a sentence; empty without links.
    addresses: String,
    size: std::cell::RefCell<Option<Laid>>,
}

/// How high a text is at a width, and where its links are, from the text's top left corner.
struct Laid {
    width: f32,
    height: f32,
    links: Vec<Link>,
}

impl Read {
    fn new(text: &str) -> Read {
        let doc = rich::parse(text);
        let urls = doc.links();
        let addresses = if urls.is_empty() { String::new() } else { f("Links: {0}", &[&urls.join(", ")]) };
        Read { text: text.to_string(), plain: doc.plain(), addresses, doc, size: Default::default() }
    }

    /// Its height `width` wide; where its links are when it's drawn at (`x`, `y`) goes to `links`.
    fn lay_out(&self, pal: &Palette, (x, y): (f32, f32), width: f32, links: &mut Vec<Link>) -> Result<f32> {
        let mut size = self.size.borrow_mut();
        if size.as_ref().is_none_or(|l| l.width != width) {
            let mut at = Vec::new();
            let height = rich_view::render(None, pal, &self.doc, 0.0, 0.0, width, pal.text, Some(&mut at))?;
            *size = Some(Laid { width, height, links: at });
        }
        let Some(laid) = size.as_ref() else { return Ok(0.0) };
        links.extend(laid.links.iter().map(|l| Link { x: l.x + x, y: l.y + y, ..l.clone() }));
        Ok(laid.height)
    }
}

/// Laid-out areas, and the list's height and where it starts.
#[derive(Default)]
struct Layout {
    hits: Vec<Hit>,
    /// Where the links are, scrolled with the list (like the areas tagged so).
    links: Vec<Link>,
    /// From the list's top to its last entry's bottom.
    content_h: f32,
    list_top: f32,
}

struct View<'a> {
    m: &'a Model,
    feed: &'a Snapshot,
    docs: &'a Docs,
    /// The link under the mouse: its address, and the mouse (window DIPs).
    tip: Option<(&'a str, (f32, f32))>,
    /// The client area (DIPs).
    w: f32,
    h: f32,
    scroll: f32,
    hover: Option<usize>,
    /// The keyboard's focus, while its ring shows.
    focus: Option<usize>,
    /// Mouse in window DIPs.
    mouse: Option<(f32, f32)>,
    /// The entry copied last, so its button can say so.
    copied: Option<u64>,
    /// New entries came while scrolled up.
    unseen: bool,
}

/// What an entry is called, for screen readers and its caption.
fn kind_label(what: &What) -> &'static str {
    match what {
        What::Prompt(_) => t("You"),
        What::Reply(_) => t("Claude"),
        What::Call { .. } => t("Tool call"),
    }
}

/// A call's state in words: what it returned, or that it runs or waits for the user.
fn call_state(result: Option<&live::Done>, waits: bool) -> String {
    match result {
        Some(d) if d.error => t("Failed").to_string(),
        Some(_) => t("Done").to_string(),
        None if waits => t("Waiting for you").to_string(),
        None => t("Running…").to_string(),
    }
}

/// What a screen reader says about an entry: its kind and its text (a prompt's or a
/// reply's without the Markdown, as `read`; a call: the tool, what it's about, its
/// state and the first lines of its result).
fn entry_name(e: &Entry, waits: bool, read: Option<&Read>) -> String {
    match &e.what {
        What::Prompt(text) | What::Reply(text) => match read {
            Some(read) => format!("{}: {}", kind_label(&e.what), read.plain),
            None => format!("{}: {text}", kind_label(&e.what)),
        },
        What::Call { tool, summary, result } => {
            let mut name = if summary.is_empty() {
                f("Tool call {0}", &[tool])
            } else {
                f("Tool call {0}: {1}", &[tool, &live::summary_line(summary)])
            };
            name.push_str(". ");
            name.push_str(&call_state(result.as_ref(), waits));
            if let Some(d) = result.as_ref().filter(|d| !d.text.is_empty()) {
                name.push_str(": ");
                name.push_str(&live::result_preview(&d.text));
            }
            name
        }
    }
}

/// The waiting banner's lines: what the session wants, and the call it waits on.
fn banner_lines(v: &View) -> Option<(String, Option<String>)> {
    if v.m.status != Status::NeedsInput {
        return None;
    }
    let wants = v.m.notice.clone().unwrap_or_else(|| t("Waiting for you").to_string());
    let call = live::waiting_call(&v.feed.entries).and_then(|e| match &e.what {
        What::Call { tool, summary, .. } if summary.is_empty() => Some(tool.clone()),
        What::Call { tool, summary, .. } => Some(format!("{tool}: {}", live::summary_line(summary))),
        _ => None,
    });
    Some((wants, call))
}

/// How far the first entry in view (scrolled to `scroll`) is from where it was in `old`; the first
/// one after it that's still there, when it isn't.
fn moved(old: &Layout, new: &Layout, scroll: f32) -> f32 {
    let entries = |l: &Layout| -> Vec<(u64, f32, f32)> {
        l.hits
            .iter()
            .filter_map(|h| if let Action::Entry(seq) = h.action { Some((seq, h.y, h.y + h.h)) } else { None })
            .collect()
    };
    let now: std::collections::HashMap<u64, f32> = entries(new).into_iter().map(|(seq, y, _)| (seq, y)).collect();
    let shown = entries(old).into_iter().filter(|(_, _, end)| *end > scroll + old.list_top);
    shown.filter_map(|(seq, y, _)| now.get(&seq).map(|n| n - y)).next().unwrap_or(0.0)
}

/// The header: the session's name; its state and project; the button to it.
fn header(c: Option<&Canvas>, v: &View, pal: &Palette, hits: &mut Vec<Hit>) -> Result<()> {
    let g = gfx::get()?;
    let w = v.w;
    let label = g.text(t("Go to session"), 12.0, NORMAL, None)?;
    let glyph = g.glyph(OPEN, 12.0)?;
    let (bw, bh) = (12.0 + glyph.width + 6.0 + label.width + 12.0, 30.0);
    let (bx, by) = (w - PAD - bw, 18.0);
    let open_hovered = v.hover == Some(hits.len());
    hits.push(Hit::new(bx, by, bw, bh, Action::Open, false).named(t("Go to session")));
    let title = g.text(&v.m.title, 16.0, SEMIBOLD, Some((bx - PAD - 12.0).max(40.0)))?;
    let state = g.text(&v.m.status_text, 12.0, NORMAL, None)?;
    let project = g.text(&v.m.project, 12.0, NORMAL, Some((bx - PAD - 12.0 - 14.0 - state.width - 16.0).max(30.0)))?;
    if let Some(c) = c {
        c.text(&title, PAD, 12.0, pal.text);
        let y2 = 12.0 + title.height + 4.0;
        let color = pal.status(v.m.status);
        c.fill_circle(PAD + 4.0, y2 + state.height / 2.0, 4.0, color);
        c.text(&state, PAD + 14.0, y2, if v.m.status == Status::Idle { pal.text_dim } else { color });
        c.text(&project, PAD + 14.0 + state.width + 16.0, y2, pal.text_dim);
        c.fill_round_rect(bx, by, bw, bh, 6.0, if open_hovered { pal.card_hover } else { pal.card });
        c.stroke_round_rect(bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, 6.0, 1.0, pal.divider);
        c.text(&glyph, bx + 12.0, by + (bh - glyph.height) / 2.0 + 1.0, pal.text);
        c.text(&label, bx + 12.0 + glyph.width + 6.0, by + (bh - label.height) / 2.0, pal.text);
        c.fill_rect(0.0, HEADER_H, w, 1.0, pal.divider);
    }
    Ok(())
}

/// The banner of a session that waits: what it wants, the call it waits on, and the dialog's
/// options. Returns where the list begins below it.
fn banner(
    c: Option<&Canvas>,
    v: &View,
    pal: &Palette,
    hits: &mut Vec<Hit>,
    wants: &str,
    call: Option<&str>,
) -> Result<f32> {
    let g = gfx::get()?;
    let w = v.w;
    let y = HEADER_H + GAP;
    let tw = (w - 2.0 * PAD - 2.0 * INSET - 14.0).max(60.0);
    let first = g.wrapped(wants, 13.0, SEMIBOLD, tw)?;
    let second = call.map(|c| g.wrapped(c, 12.0, NORMAL, tw)).transpose()?;
    // The dialog's options, as buttons in a row below (as many as fit).
    let options: Vec<(u32, String, crate::gfx::Text)> =
        v.m.choices
            .iter()
            .map(|(n, label)| {
                let name = format!("{n}. {label}");
                g.text(&name, 12.0, NORMAL, Some(tw)).map(|t| (*n, name, t))
            })
            .collect::<Result<_>>()?;
    // What the dialog asks, as the terminal shows it: what a click approves.
    let asked = (!options.is_empty() && !v.m.asks.is_empty())
        .then(|| g.wrapped(&v.m.asks.join("\n"), 12.0, NORMAL, tw))
        .transpose()?;
    let asked_h = asked.as_ref().map_or(0.0, |a| 8.0 + a.height);
    let row_h = if options.is_empty() { 0.0 } else { 8.0 + CHOICE_H };
    let bh = 10.0 + first.height + second.as_ref().map_or(0.0, |s| 4.0 + s.height) + asked_h + row_h + 10.0;
    let name = match call {
        Some(call) => format!("{wants}. {call}"),
        None => wants.to_string(),
    };
    let name = if asked.is_some() { format!("{name}. {}", v.m.asks.join(" ")) } else { name };
    let mut hit = Hit::new(PAD, y, w - 2.0 * PAD, bh, Action::Banner, false).named(name);
    hit.desc.kind = Kind::Info;
    hits.push(hit);
    let tx = PAD + INSET + 14.0;
    let by = y + bh - 10.0 - CHOICE_H;
    if let (Some(c), Some(a)) = (c, &asked) {
        c.text(a, tx, by - 8.0 - a.height, pal.text_dim);
    }
    let mut bx = tx;
    for (number, name, label) in &options {
        let bw = 12.0 + label.width + 12.0;
        if bx + bw > w - PAD - INSET {
            break;
        }
        let over = v.hover == Some(hits.len());
        hits.push(Hit::new(bx, by, bw, CHOICE_H, Action::Answer(*number), false).named(name.clone()));
        if let Some(c) = c {
            c.fill_round_rect(bx, by, bw, CHOICE_H, 6.0, if over { pal.card_hover } else { pal.card });
            c.stroke_round_rect(bx + 0.5, by + 0.5, bw - 1.0, CHOICE_H - 1.0, 6.0, 1.0, pal.divider);
            c.text(label, bx + 12.0, by + (CHOICE_H - label.height) / 2.0, pal.text);
        }
        bx += bw + 8.0;
    }
    if let Some(c) = c {
        c.fill_round_rect(PAD, y, w - 2.0 * PAD, bh, 8.0, pal.wash(pal.needs_input, 0.16));
        c.fill_round_rect(PAD, y, 4.0, bh, 2.0, pal.needs_input);
        let tx = PAD + INSET + 14.0;
        c.fill_circle(PAD + INSET + 4.0, y + 10.0 + first.height / 2.0, 4.0, pal.needs_input);
        c.text(&first, tx, y + 10.0, pal.text);
        if let Some(s) = &second {
            c.text(s, tx, y + 10.0 + first.height + 4.0, pal.text);
        }
    }
    Ok(y + bh + GAP)
}

/// The button down to new entries, over the list.
fn new_below(c: Option<&Canvas>, v: &View, pal: &Palette, hits: &mut Vec<Hit>) -> Result<()> {
    let g = gfx::get()?;
    let (w, h) = (v.w, v.h);
    let label = g.text(t("New below"), 12.0, SEMIBOLD, None)?;
    let arrow = g.glyph(DOWN, 11.0)?;
    let (nw, nh) = (12.0 + arrow.width + 6.0 + label.width + 14.0, 30.0);
    let (nx, ny) = ((w - nw) / 2.0, h - nh - 14.0);
    let over = v.hover == Some(hits.len());
    hits.push(Hit::new(nx, ny, nw, nh, Action::End, false).named(t("New below")));
    if let Some(c) = c {
        let face = if over { pal.faint(pal.accent, 0.85) } else { pal.accent };
        c.fill_round_rect(nx, ny, nw, nh, nh / 2.0, face);
        c.text(&arrow, nx + 12.0, ny + (nh - arrow.height) / 2.0 + 1.0, pal.on_accent);
        c.text(&label, nx + 12.0 + arrow.width + 6.0, ny + (nh - label.height) / 2.0, pal.on_accent);
    }
    Ok(())
}

/// The link under the mouse: its address, over everything, below the mouse (above it
/// near the window's bottom). Only shown: nothing opens it.
fn link_tip(c: &Canvas, v: &View, pal: &Palette, url: &str, (mx, my): (f32, f32)) -> Result<()> {
    let g = gfx::get()?;
    let (w, h) = (v.w, v.h);
    let tw = (w - 2.0 * PAD).clamp(60.0, TIP_W);
    let text = g.wrapped(url, 12.0, NORMAL, tw - 20.0)?;
    let (bw, bh) = (text.width + 20.0, text.height + 12.0);
    let bx = (mx - 12.0).clamp(8.0, (w - bw - 8.0).max(8.0));
    let by = if my + 22.0 + bh <= h - 4.0 { my + 22.0 } else { (my - 10.0 - bh).max(4.0) };
    c.fill_round_rect(bx, by, bw, bh, 6.0, pal.window);
    c.stroke_round_rect(bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, 6.0, 1.0, pal.divider.with_alpha(2.5));
    c.text(&text, bx + 10.0, by + 6.0, pal.text);
    Ok(())
}

/// An entry's Copy button; `done`: it was just copied.
fn copy_button(
    c: &Canvas,
    pal: &Palette,
    (cx, cy, cw, chh): (f32, f32, f32, f32),
    button_hovered: bool,
    done: bool,
) -> Result<()> {
    let g = gfx::get()?;
    if button_hovered {
        c.fill_round_rect(cx, cy, cw, chh, 4.0, pal.row_hover);
    }
    let mark = g.glyph(if done { CHECK } else { COPY }, 12.0)?;
    let ink = if done {
        pal.done
    } else if button_hovered {
        pal.text
    } else {
        pal.text_dim
    };
    c.text(&mark, cx + (cw - mark.width) / 2.0, cy + (chh - mark.height) / 2.0, ink);
    Ok(())
}

/// A tool call: its state, name and what it's about, and the first lines of its result. Returns its
/// height; `canvas` gives the canvas for that height when the entry shows.
fn call_entry<'a>(
    canvas: &impl Fn(f32) -> Option<&'a Canvas<'a>>,
    pal: &Palette,
    (x0, top, ew): (f32, f32, f32),
    tool: &str,
    summary: &str,
    result: Option<&live::Done>,
    waits: bool,
) -> Result<f32> {
    let g = gfx::get()?;
    let text_w = (ew - 2.0 * INSET - COPY_W).max(40.0);
    let name = g.text(tool, 12.5, SEMIBOLD, Some(text_w - 18.0))?;
    let about_w = (text_w - 18.0 - name.width - 8.0).max(40.0);
    // In short: one line of what it's about, the first lines of its result (Copy
    // takes them whole).
    let summary = live::summary_line(summary);
    let about = (!summary.is_empty()).then(|| g.wrapped(&summary, 12.0, NORMAL, about_w)).transpose()?;
    let line1 = about.as_ref().map_or(name.height, |a| a.height.max(name.height));
    let state = call_state(result, waits);
    let out = match result.filter(|d| !d.text.is_empty()) {
        Some(d) => format!("{state} · {}", live::result_preview(&d.text)),
        None => state,
    };
    let out = g.wrapped(&out, 11.5, NORMAL, text_w - 18.0)?;
    let eh = 8.0 + line1 + 4.0 + out.height + 8.0;
    if let Some(c) = canvas(eh) {
        let failed = result.is_some_and(|d| d.error);
        let ink = match result {
            Some(_) if failed => pal.crit,
            Some(_) => pal.done,
            None if waits => pal.needs_input,
            None => pal.working,
        };
        c.fill_round_rect(x0, top, ew, eh, 6.0, pal.card);
        c.stroke_round_rect(x0 + 0.5, top + 0.5, ew - 1.0, eh - 1.0, 6.0, 1.0, pal.divider);
        // Its state: ✓ done, ✗ failed, a dot while it waits for the user, a ring while it runs.
        let mid = top + 8.0 + name.height / 2.0;
        match result {
            Some(_) => {
                let mark = g.glyph(if failed { CROSS } else { CHECK }, 11.0)?;
                c.text(&mark, x0 + INSET, mid - mark.height / 2.0, ink);
            }
            None if waits => c.fill_circle(x0 + INSET + 5.0, mid, 4.0, ink),
            None => c.stroke_circle(x0 + INSET + 5.0, mid, 3.6, 1.5, ink),
        }
        let tx = x0 + INSET + 18.0;
        c.text(&name, tx, top + 8.0, pal.text);
        if let Some(a) = &about {
            c.text(a, tx + name.width + 8.0, top + 8.5, pal.text_dim);
        }
        c.text(&out, tx, top + 8.0 + line1 + 4.0, if failed || waits { ink } else { pal.text_dim });
    }
    Ok(eh)
}

/// Lays out (and with a canvas draws) the window.
fn render(c: Option<&Canvas>, v: &View) -> Result<Layout> {
    let g = gfx::get()?;
    let pal = theme::palette(v.m.dark);
    let mut hits: Vec<Hit> = Vec::new();
    let (w, h) = (v.w, v.h);

    header(c, v, &pal, &mut hits)?;
    // While it waits: what it wants, and the call it waits on.
    let mut list_top = HEADER_H + 1.0;
    if let Some((wants, call)) = banner_lines(v) {
        list_top = banner(c, v, &pal, &mut hits, &wants, call.as_deref())?;
    }

    // The list, scrolled.
    let view = (h - list_top).max(0.0);
    if let Some(c) = c {
        c.push_clip(0.0, list_top, w, view);
        c.set_offset(0.0, -v.scroll);
    }
    let mouse = v.mouse.filter(|&(_, y)| y >= list_top).map(|(x, y)| (x, y + v.scroll));
    let (x0, ew) = (PAD, (w - 2.0 * PAD).max(80.0));
    let text_w = (ew - 2.0 * INSET - COPY_W).max(40.0);
    let mut y = list_top + GAP;
    let note = |text: &str, y: f32| -> Result<f32> {
        let n = g.wrapped(text, 12.0, NORMAL, ew)?;
        if let Some(c) = c {
            c.text(&n, x0 + (ew - n.width) / 2.0, y, pal.text_dim);
        }
        Ok(n.height)
    };
    if v.feed.earlier {
        y += note(t("Earlier entries are left out."), y)? + GAP;
    }
    if v.feed.entries.is_empty() {
        let text = match v.feed.found {
            Found::Looking => t("Reading the transcript…"),
            Found::Missing => t("No transcript yet: it starts with the session's first prompt."),
            Found::Read => t("Nothing written yet."),
        };
        y += note(text, y + 20.0)? + 20.0 + GAP;
    }
    let waiting = live::waiting_call(&v.feed.entries).map(|e| e.seq).filter(|_| v.m.status == Status::NeedsInput);
    let mut links: Vec<Link> = Vec::new();
    for e in &v.feed.entries {
        let top = y;
        let waits = waiting == Some(e.seq);
        // Only what shows is drawn.
        let canvas = |eh: f32| c.filter(|_| top + eh >= v.scroll + list_top && top <= v.scroll + h);
        // A prompt's or reply's Markdown, as read when the feed came (read now only if it wasn't).
        let read_now;
        let read = match (&e.what, v.docs.get(&e.seq)) {
            (What::Prompt(text) | What::Reply(text), Some(read)) if read.text == *text => Some(read),
            (What::Prompt(text) | What::Reply(text), _) => {
                read_now = Read::new(text);
                Some(&read_now)
            }
            _ => None,
        };
        let eh = match (&e.what, read) {
            (What::Prompt(_) | What::Reply(_), Some(read)) => {
                let prompt = matches!(e.what, What::Prompt(_));
                let caption = g.text(kind_label(&e.what), 11.0, SEMIBOLD, None)?;
                let time = e.at.map(|at| crate::timefmt::local_time(at, false));
                let time = time.map(|at| g.text(&at, 11.0, NORMAL, None)).transpose()?;
                let (bx, by) = (x0 + INSET, top + 8.0 + caption.height + 4.0);
                let body_h = read.lay_out(&pal, (bx, by), text_w, &mut links)?;
                let eh = 8.0 + caption.height + 4.0 + body_h + 10.0;
                if let Some(c) = canvas(eh) {
                    if prompt {
                        c.fill_round_rect(x0, top, ew, eh, 8.0, pal.wash(pal.accent, 0.12));
                    }
                    c.text(&caption, x0 + INSET, top + 8.0, if prompt { pal.accent } else { pal.text_dim });
                    if let Some(time) = &time {
                        c.text(time, x0 + INSET + caption.width + 8.0, top + 8.0, pal.text_dim);
                    }
                    rich_view::render(Some(c), &pal, &read.doc, bx, by, text_w, pal.text, None)?;
                }
                eh
            }
            (What::Call { tool, summary, result }, _) => {
                call_entry(&canvas, &pal, (x0, top, ew), tool, summary, result.as_ref(), waits)?
            }
            // (A prompt or a reply is always read above.)
            _ => 0.0,
        };
        // Its Copy button, before the entry so it wins the click; shown while the entry
        // is pointed at, the button has the focus, or it was just copied.
        let (cx, cy, cw, chh) = (x0 + ew - COPY_W - 4.0, top + 4.0, COPY_W, 24.0);
        let copy_index = hits.len();
        let done = v.copied == Some(e.seq);
        let copy_name = match &e.what {
            What::Prompt(_) => t("Copy the prompt"),
            What::Reply(_) => t("Copy the reply"),
            What::Call { .. } => t("Copy the tool call"),
        };
        hits.push(Hit::new(cx, cy, cw, chh, Action::Copy(e.seq), true).named(copy_name));
        let mut hit = Hit::new(x0, top, ew, eh, Action::Entry(e.seq), true).named(entry_name(e, waits, read));
        hit.desc.kind = Kind::Info;
        // Its links' addresses: shown on hover, said here.
        if let Some(read) = read {
            hit.desc.help = read.addresses.clone();
        }
        hits.push(hit);
        if let Some(c) = canvas(eh) {
            let pointed = mouse.is_some_and(|(mx, my)| mx >= x0 && mx < x0 + ew && my >= top && my < top + eh);
            if pointed || v.focus == Some(copy_index) || done {
                copy_button(c, &pal, (cx, cy, cw, chh), v.hover == Some(copy_index), done)?;
            }
        }
        y = top + eh + GAP;
    }
    let content_h = y - list_top;
    // The focus's ring in the list: scrolled, inside it.
    if let (Some(c), Some(hit)) = (c, v.focus.and_then(|i| hits.get(i)).filter(|h| h.tag)) {
        frame::focus_ring(c, hit, pal.text);
    }
    if let Some(c) = c {
        c.set_offset(0.0, 0.0);
        c.pop_clip();
    }

    // New entries below while scrolled up: a button down to them, over the list.
    if v.unseen {
        new_below(c, v, &pal, &mut hits)?;
    }
    // Outside the list: the ring of what's over it, "New below" included.
    if let (Some(c), Some(hit)) = (c, v.focus.and_then(|i| hits.get(i)).filter(|h| !h.tag)) {
        frame::focus_ring(c, hit, pal.text);
    }
    // The scroll bar's thumb, when the list is longer than its room.
    if let Some(c) = c {
        if content_h > view && view > 24.0 {
            let track = view - 16.0;
            let thumb = (track * view / content_h).max(40.0).min(track);
            let top = list_top + 8.0 + (track - thumb) * (v.scroll / (content_h - view)).clamp(0.0, 1.0);
            c.fill_round_rect(w - 9.0, top, 4.0, thumb, 2.0, pal.faint(pal.text_dim, 0.45));
        }
    }
    if let (Some(c), Some((url, at))) = (c, v.tip) {
        link_tip(c, v, &pal, url, at)?;
    }
    Ok(Layout { hits, links, content_h, list_top })
}

/// Whether the keyboard's focus goes to `h`: buttons, not what's only read.
fn focusable(h: &Hit) -> bool {
    !matches!(h.action, Action::Entry(_) | Action::Banner)
}

/// The window.
pub struct LiveWindow {
    pub hwnd: Option<HWND>,
    model: Option<Model>,
    feed: Snapshot,
    /// The feed's prompts and replies read as Markdown.
    docs: Docs,
    layout: Layout,
    /// The client area (DIPs).
    size: (f32, f32),
    scroll: f32,
    /// Where smooth scrolling is heading.
    target: f32,
    /// The list follows the newest entry (until the user scrolls up).
    follow: bool,
    /// New entries came while it didn't follow.
    unseen: bool,
    hover: Option<usize>,
    focus: Option<usize>,
    /// The keyboard was used (the focus ring shows) since the last click.
    keyboard: bool,
    /// Mouse in window DIPs.
    mouse: Option<(f32, f32)>,
    /// The link under the mouse (in the layout's links).
    link: Option<usize>,
    copied: Option<u64>,
}

impl LiveWindow {
    pub fn new() -> LiveWindow {
        LiveWindow {
            hwnd: None,
            model: None,
            feed: Snapshot::default(),
            docs: Docs::new(),
            layout: Layout::default(),
            size: (WIDTH, HEIGHT),
            scroll: 0.0,
            target: 0.0,
            follow: true,
            unseen: false,
            hover: None,
            focus: None,
            keyboard: false,
            mouse: None,
            link: None,
            copied: None,
        }
    }

    pub fn visible(&self) -> bool {
        // SAFETY: plain query on our own window.
        self.hwnd.is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool())
    }

    /// The session shown, while the window is open.
    pub fn session(&self) -> Option<&str> {
        self.model.as_ref().filter(|_| self.visible()).map(|m| m.id.as_str())
    }

    fn title(model: &Model) -> String {
        f("{0} · Live view", &[&model.title])
    }

    /// Opens the window on `model`'s session, centred on the monitor of `anchor` (where it
    /// was, if it's open already). Another session starts with an empty feed.
    pub fn open(&mut self, model: Model, anchor: RECT, dpi: u32) {
        if self.hwnd.is_none() {
            // SAFETY: plain window creation with a registered class.
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    CLASS,
                    &HSTRING::from(Self::title(&model)),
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
        let was_visible = self.visible();
        if self.model.as_ref().is_none_or(|m| m.id != model.id) || !was_visible {
            self.feed = Snapshot::default();
            (self.scroll, self.target, self.follow, self.unseen) = (0.0, 0.0, true, false);
            (self.focus, self.keyboard, self.copied) = (None, false, None);
        }
        // SAFETY: Win32 calls on our own window.
        unsafe {
            if !was_visible {
                let work = frame::work_area(&anchor);
                let (w, h) = frame::outer_size(WIDTH, HEIGHT, dpi, STYLE);
                let (w, h) = (w.min(work.right - work.left), h.min(work.bottom - work.top));
                let (x, y) = frame::centred(&work, w, h);
                frame::place(hwnd, (x, y), (w, h));
            }
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
        self.model = None;
        self.set_model(model);
        self.resized();
    }

    /// Hides the window and forgets the feed.
    pub fn close(&mut self) {
        if let Some(hwnd) = self.hwnd {
            // SAFETY: our own window.
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
        self.feed = Snapshot::default();
        self.docs.clear();
        self.layout = Layout::default();
        (self.hover, self.focus, self.keyboard, self.copied, self.link) = (None, None, false, None, None);
    }

    pub fn set_model(&mut self, model: Model) {
        let Some(hwnd) = self.hwnd else { return };
        if self.model.as_ref() == Some(&model) {
            return;
        }
        frame::set_dark(hwnd, model.dark);
        if self.model.as_ref().is_none_or(|m| m.title != model.title) {
            // SAFETY: our own window; the title is copied.
            let _ = unsafe { SetWindowTextW(hwnd, &HSTRING::from(Self::title(&model))) };
        }
        self.model = Some(model);
        self.relayout();
    }

    /// The theme may have changed: what's shown, in it.
    pub fn set_dark(&mut self, dark: bool) {
        if let Some(model) = self.model.clone() {
            self.set_model(Model { dark, ..model });
        }
    }

    /// The language changed: the title, and the layout.
    pub fn retranslate(&mut self) {
        if let (Some(hwnd), Some(m)) = (self.hwnd, &self.model) {
            // SAFETY: our own window; the title is copied.
            let _ = unsafe { SetWindowTextW(hwnd, &HSTRING::from(Self::title(m))) };
            // An image without alt text says so in the language.
            self.docs.clear();
            self.relayout();
        }
    }

    /// The session's feed now. While following, the list shows its newest entry;
    /// scrolled up, it stays and "New below" says there's more.
    pub fn set_feed(&mut self, feed: Snapshot) {
        let newest = |s: &Snapshot| s.entries.last().map(|e| (e.seq, e.what.clone()));
        let news = newest(&feed) != newest(&self.feed);
        self.feed = feed;
        if news && !self.follow {
            self.unseen = true;
        }
        self.relayout();
    }

    /// How far the list scrolls.
    fn max_scroll(&self) -> f32 {
        (self.layout.content_h - (self.size.1 - self.layout.list_top)).max(0.0)
    }

    fn view(&self) -> Option<View<'_>> {
        let tip = self.link.and_then(|i| self.layout.links.get(i)).zip(self.mouse).map(|(l, m)| (l.url.as_str(), m));
        Some(View {
            m: self.model.as_ref()?,
            feed: &self.feed,
            docs: &self.docs,
            tip,
            w: self.size.0,
            h: self.size.1,
            scroll: self.scroll,
            hover: self.hover,
            focus: self.focus.filter(|_| self.keyboard),
            mouse: self.mouse,
            copied: self.copied,
            unseen: self.unseen,
        })
    }

    fn invalidate(&self) {
        if let Some(hwnd) = self.hwnd {
            // SAFETY: our own window.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
        }
    }

    /// Reads the prompts and replies that are new or changed (a reply's next text block
    /// joins it) as Markdown; forgets those that are gone.
    fn read_docs(&mut self) {
        let mut old = std::mem::take(&mut self.docs);
        for e in &self.feed.entries {
            if let What::Prompt(text) | What::Reply(text) = &e.what {
                let doc = match old.remove(&e.seq) {
                    Some(read) if read.text == *text => read,
                    _ => Read::new(text),
                };
                self.docs.insert(e.seq, doc);
            }
        }
    }

    fn relayout(&mut self) {
        self.read_docs();
        if let Some(l) = self.view().map(|v| render(None, &View { hover: None, tip: None, ..v }).unwrap_or_default()) {
            let old = std::mem::replace(&mut self.layout, l);
            let max = self.max_scroll();
            if self.follow {
                (self.scroll, self.target) = (max, max);
            } else {
                // What's read stays where it is: a full feed drops its oldest entry for a new one.
                let moved = moved(&old, &self.layout, self.scroll);
                self.scroll = (self.scroll + moved).max(0.0);
                self.target = (self.target + moved).max(0.0);
            }
            self.scroll = self.scroll.min(max);
            self.target = self.target.min(max);
            self.focus = hits::keep(&old.hits, self.focus, &self.layout.hits, focusable);
        }
        self.update_hover();
        self.invalidate();
    }

    /// Reads the client area's size again (after the window was resized or moved to
    /// another display).
    pub fn resized(&mut self) {
        let Some(hwnd) = self.hwnd else { return };
        let mut rc = RECT::default();
        // SAFETY: plain query on our own window.
        let _ = unsafe { GetClientRect(hwnd, &mut rc) };
        let s = scale_of(hwnd);
        // Minimised (or not shown yet): its size stays as it was.
        if rc.right > 0 && rc.bottom > 0 {
            self.size = (rc.right as f32 / s, rc.bottom as f32 / s);
        }
        self.relayout();
    }

    /// What the window procedure tells it; what it asks the app to do.
    pub fn input(&mut self, input: Input) -> Option<Command> {
        match input {
            Input::Click(x, y) => return self.click(x, y),
            Input::Mouse(pos) => self.set_mouse(pos),
            Input::Wheel(delta) => self.scroll_by(-f32::from(delta) / 120.0 * WHEEL_STEP),
            Input::Scroll(dy) => self.scroll_by(dy),
            Input::Tick => self.tick(),
            Input::Focus(step) => self.move_focus(step),
            Input::Enter => return self.focus.filter(|_| self.keyboard).and_then(|i| self.click_at(i)),
            Input::Invoke(i, key) => {
                self.layout.hits.get(i).filter(|h| a11y::same(&h.action, &key))?;
                self.focus = Some(i);
                return self.click_at(i);
            }
            Input::FocusOn(i, key) => {
                if self.layout.hits.get(i).is_some_and(|h| focusable(h) && a11y::same(&h.action, &key)) {
                    self.focus_to(Some(i));
                }
            }
            Input::Resized => self.resized(),
            Input::Paint => self.invalidate(),
            Input::Close => {
                self.close();
                return Some(Command::Closed);
            }
        }
        None
    }

    /// A click at client pixel (x, y). The focus goes there, its ring away.
    fn click(&mut self, x: i32, y: i32) -> Option<Command> {
        if self.keyboard {
            self.keyboard = false;
            self.invalidate();
        }
        let i = self.find(self.dips(x, y)?)?;
        self.focus = Some(i).filter(|&i| self.layout.hits.get(i).is_some_and(focusable));
        self.click_at(i)
    }

    fn click_at(&mut self, i: usize) -> Option<Command> {
        let action = self.layout.hits.get(i)?.action.clone();
        match action {
            Action::Open => self.model.as_ref().map(|m| Command::Open(m.id.clone())),
            Action::Copy(seq) => {
                let text = self.feed.entries.iter().find(|e| e.seq == seq)?.full_text();
                self.copied = Some(seq);
                self.relayout();
                Some(Command::Copy(text))
            }
            Action::End => {
                self.scroll_by(1e9);
                None
            }
            Action::Answer(number) => self.model.as_ref().map(|m| Command::Answer(m.id.clone(), number)),
            Action::Entry(_) | Action::Banner => None,
        }
    }

    /// Moves the keyboard's focus to the next button (or the one before), wrapping
    /// around, and scrolls the list to show it.
    fn move_focus(&mut self, step: Step) {
        let to = hits::step(&self.layout.hits, self.focus, step, focusable);
        self.focus_to(to);
    }

    fn focus_to(&mut self, to: Option<usize>) {
        self.focus = to;
        self.keyboard = true;
        if let Some(h) = to.and_then(|i| self.layout.hits.get(i)).filter(|h| h.tag) {
            // In list coordinates, with a little room around it so its ring shows too.
            let view = self.size.1 - self.layout.list_top;
            let to = hits::reveal(h.y - self.layout.list_top - 8.0, h.h + 16.0, self.target, view);
            self.scroll_by(to - self.target);
        }
        self.invalidate();
    }

    /// Scrolls by `dy` DIPs (positive: down), gliding there. Scrolled to the end, the
    /// list follows the newest entry again; scrolled up, it stays.
    fn scroll_by(&mut self, dy: f32) {
        let max = self.max_scroll();
        let to = (self.target + dy).clamp(0.0, max);
        self.follow = to >= max - 1.0;
        if self.follow && self.unseen {
            self.unseen = false;
            self.relayout();
        }
        if to != self.target {
            self.target = to;
            match self.hwnd {
                // SAFETY: our own window; the timer calls `tick` until there.
                Some(hwnd) if self.visible() => unsafe {
                    SetTimer(Some(hwnd), SCROLL_TIMER, 15, None);
                },
                // Not shown (a test's window): there at once.
                _ => self.scroll = to,
            }
        }
        self.invalidate();
    }

    /// One step of smooth scrolling: a third of the way per frame.
    fn tick(&mut self) {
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

    /// How far Page Up and Page Down scroll.
    pub fn page_height(&self) -> f32 {
        (self.size.1 - self.layout.list_top - 60.0).max(40.0)
    }

    fn dips(&self, x: i32, y: i32) -> Option<(f32, f32)> {
        let s = scale_of(self.hwnd?);
        Some((x as f32 / s, y as f32 / s))
    }

    /// The area at (`x`, `y`) (window DIPs): what's over the list first, then the list's,
    /// scrolled, inside it.
    fn find(&self, (x, y): (f32, f32)) -> Option<usize> {
        let hits = &self.layout.hits;
        hits.iter().position(|h| !h.tag && h.contains(x, y)).or_else(|| {
            (y >= self.layout.list_top).then(|| hits.iter().position(|h| h.tag && h.contains(x, y + self.scroll)))?
        })
    }

    fn update_hover(&mut self) {
        self.hover = self.mouse.and_then(|p| self.find(p));
        // A link in the list, unless what's over the list ("New below") is there.
        let over = self.hover.and_then(|i| self.layout.hits.get(i)).is_some_and(|h| !h.tag);
        let (top, scroll) = (self.layout.list_top, self.scroll);
        self.link = self
            .mouse
            .filter(|&(_, y)| y >= top && !over)
            .and_then(|(x, y)| self.layout.links.iter().position(|l| l.contains(x, y + scroll)));
    }

    fn set_mouse(&mut self, pos: Option<(i32, i32)>) {
        self.mouse = pos.and_then(|(x, y)| self.dips(x, y));
        let old = (self.hover, self.link);
        self.update_hover();
        // The entry under the mouse (an area too) shows its Copy button, a link its
        // address: drawn again when the mouse is on another one, and along a link.
        if old != (self.hover, self.link) || self.link.is_some() {
            self.invalidate();
        }
    }

    /// Whether the mouse is on something clickable.
    pub fn hovering(&self) -> bool {
        self.hover.and_then(|i| self.layout.hits.get(i)).is_some_and(focusable)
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

    /// What screen readers see of the window now, at `scale` pixels per DIP: the list's
    /// entries where they're scrolled to, those out of its view hidden.
    fn nodes(&self, scale: f32) -> Vec<a11y::Node> {
        let top = self.layout.list_top;
        let mut nodes = a11y::nodes(&self.layout.hits, scale, |h| if h.tag { self.scroll } else { 0.0 }, self.size.1);
        for (n, h) in nodes.iter_mut().zip(&self.layout.hits) {
            // Scrolled up under the header.
            n.hidden |= h.tag && h.y + h.h - self.scroll <= top;
        }
        nodes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n;
    use live::Done;

    fn model(status: Status, notice: Option<&str>) -> Model {
        Model {
            dark: true,
            id: "s1".into(),
            title: "Fix the flaky login test".into(),
            project: "🧩 API".into(),
            status,
            status_text: "Needs you · 3m".into(),
            notice: notice.map(str::to_string),
            asks: Vec::new(),
            choices: Vec::new(),
        }
    }

    fn entry(seq: u64, what: What) -> Entry {
        Entry { seq, at: Some(1_794_406_200 + seq as i64 * 7), what }
    }

    fn call(seq: u64, tool: &str, summary: &str, result: Option<(bool, &str)>) -> Entry {
        let result = result.map(|(error, text)| Done { error, text: text.into() });
        entry(seq, What::Call { tool: tool.into(), summary: summary.into(), result })
    }

    /// A feed of every kind, `n` entries long, its last call waiting.
    fn feed(n: u64) -> Snapshot {
        let mut entries = Vec::new();
        for i in 0..n {
            entries.push(match i % 5 {
                0 => entry(i, What::Prompt(format!("Prompt {i}: the login test fails every few runs, find out why"))),
                1 => entry(i, What::Reply(format!("Reply {i}. ") + &"Let me look at the session handling. ".repeat(6))),
                2 => call(i, "Bash", "cargo test login", Some((true, "1 failed\nlogin::keeps_the_session"))),
                3 => call(i, "Read", r"C:\p\src\auth\session.rs", Some((false, "1\tuse std::time::Duration;"))),
                _ => call(i, "TodoWrite", "", Some((false, ""))),
            });
        }
        entries.push(call(n, "Bash", "git push", None));
        Snapshot { entries, earlier: n > 50, found: Found::Read }
    }

    fn window(m: Model, f: Snapshot) -> LiveWindow {
        let mut w = LiveWindow::new();
        w.model = Some(m);
        w.feed = f;
        w.relayout();
        w
    }

    fn has(w: &LiveWindow, pick: impl Fn(&Action) -> bool) -> bool {
        w.layout.hits.iter().any(|h| pick(&h.action))
    }

    /// Every state laid out and drawn, in light, dark and a contrast theme, at 100 and
    /// 150 %, narrow and wide: drawing pushes the same areas as laying out.
    #[test]
    fn is_laid_out_and_drawn_as_it_is_hit() {
        i18n::set(i18n::Choice::English);
        let cases = [
            (model(Status::NeedsInput, Some("Claude needs your permission to use Bash")), feed(12)),
            (model(Status::Working, None), feed(80)),
            (model(Status::Idle, None), Snapshot::default()),
            (model(Status::Done, None), Snapshot { found: Found::Missing, ..Snapshot::default() }),
            (model(Status::Done, None), Snapshot { found: Found::Read, ..Snapshot::default() }),
        ];
        for (m, f) in &cases {
            theme::with_contrast(|| drawn_as_laid_out(m, f, true));
            for dark in [false, true] {
                drawn_as_laid_out(m, f, dark);
            }
        }
    }

    fn drawn_as_laid_out(m: &Model, f: &Snapshot, dark: bool) {
        for (size, scale) in [((WIDTH, HEIGHT), 1.0), ((MIN_W, MIN_H), 1.5)] {
            let m = Model { dark, ..m.clone() };
            let mut w = window(m, f.clone());
            w.size = size;
            w.unseen = true;
            w.relayout();
            let v = w.view().unwrap();
            let (pw, ph) = ((size.0 * scale) as i32, (size.1 * scale) as i32);
            let mut drawn = None;
            let px = gfx::testing::offscreen(pw, ph, 96.0 * scale, |c| drawn = render(Some(c), &v).ok()).unwrap();
            assert!(gfx::testing::drew(&px));
            let drawn = drawn.unwrap();
            let actions = |l: &Layout| l.hits.iter().map(|h| (h.action.clone(), h.y)).collect::<Vec<_>>();
            assert_eq!(actions(&drawn), actions(&w.layout), "drawing pushes what layout does");
            // Everything fits across.
            assert!(w.layout.hits.iter().all(|h| h.x >= 0.0 && h.x + h.w <= size.0 + 0.5));
        }
    }

    /// A text's height and links are worked out once per width, and are where they'd be drawn.
    #[test]
    fn a_text_is_laid_out_once_per_width() {
        i18n::set(i18n::Choice::English);
        let w = window(model(Status::Working, None), markdown_feed());
        let read = w.docs.get(&1).unwrap();
        let pal = theme::palette(true);
        for width in [420.0, 180.0, 420.0] {
            let (mut kept, mut direct) = (Vec::new(), Vec::new());
            let h = read.lay_out(&pal, (30.0, 500.0), width, &mut kept).unwrap();
            let drawn =
                rich_view::render(None, &pal, &read.doc, 30.0, 500.0, width, pal.text, Some(&mut direct)).unwrap();
            assert!((h - drawn).abs() < 0.01 && kept.len() == direct.len() && !kept.is_empty());
            assert!(
                kept.iter()
                    .zip(&direct)
                    .all(|(a, b)| a.url == b.url && (a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01 && a.w == b.w)
            );
            // Again, from what's kept: a height nobody would work out stays.
            read.size.borrow_mut().as_mut().unwrap().height = 1234.0;
            assert_eq!(read.lay_out(&pal, (0.0, 0.0), width, &mut Vec::new()).unwrap(), 1234.0);
        }
    }

    /// Replies and prompts with Markdown of every kind.
    fn markdown_feed() -> Snapshot {
        let reply = "## Done\n\nThe button **stays** where it is, *even* on ~~small~~ phones: `min-height` holds it. See [the docs](https://example.com/docs) and ![the chart](https://x.example/c.png).\n\n1. Fixed the layout\n2. Ran the tests\n   - [x] checkout\n   - [ ] cart\n\n> Note\n\n```css\n.summary { min-height: 4.5rem; }\n```\n\n| Test | Time |\n|---|--:|\n| checkout | 8.4 s |\n\n---\n\n<b>raw</b>";
        let entries = vec![
            entry(0, What::Prompt("Make the **checkout** button stay put:\n- on mobile\n- on desktop".into())),
            entry(1, What::Reply(reply.into())),
            call(2, "Bash", "npm test", Some((false, "12 passed"))),
            entry(3, What::Reply("Plain text, no markup.".into())),
        ];
        Snapshot { entries, earlier: false, found: Found::Read }
    }

    /// Markdown drawn formatted, in light and dark, at 100 and 150 %, wide and narrow: the
    /// same areas as laid out (one Copy button and one entry each, as for plain text),
    /// as high when drawn as when laid out; screen readers hear the text without its
    /// markup and the links' addresses.
    #[test]
    fn markdown_is_drawn_formatted_and_read_plain() {
        i18n::set(i18n::Choice::English);
        for dark in [false, true] {
            for (size, scale) in [((WIDTH, HEIGHT), 1.0), ((MIN_W, MIN_H), 1.5)] {
                let mut w = window(Model { dark, ..model(Status::Working, None) }, markdown_feed());
                w.size = size;
                w.relayout();
                let actions: Vec<Action> = w.layout.hits.iter().map(|h| h.action.clone()).collect();
                let mut expected = vec![Action::Open];
                for seq in 0..4 {
                    expected.extend([Action::Copy(seq), Action::Entry(seq)]);
                }
                assert_eq!(actions, expected);
                let v = w.view().unwrap();
                let (pw, ph) = ((size.0 * scale) as i32, (size.1 * scale) as i32);
                let mut drawn = None;
                let px = gfx::testing::offscreen(pw, ph, 96.0 * scale, |c| drawn = render(Some(c), &v).ok()).unwrap();
                assert!(gfx::testing::drew(&px));
                let drawn = drawn.unwrap();
                let at = |l: &Layout| l.hits.iter().map(|h| (h.action.clone(), h.y, h.h)).collect::<Vec<_>>();
                assert_eq!(at(&drawn), at(&w.layout));
                assert_eq!((drawn.content_h, drawn.links.len()), (w.layout.content_h, w.layout.links.len()));
                assert!(w.layout.hits.iter().all(|h| h.x >= 0.0 && h.x + h.w <= size.0 + 0.5));
            }
        }
        let w = window(model(Status::Working, None), markdown_feed());
        let name = |seq: u64| w.layout.hits.iter().find(|h| h.action == Action::Entry(seq)).unwrap().desc.clone();
        assert_eq!(name(0).name, "You: Make the checkout button stay put:\non mobile\non desktop");
        let reply = name(1);
        assert!(reply.name.starts_with("Claude: Done\nThe button stays where it is, even on small phones: min-height holds it. See the docs and the chart.\n1. Fixed the layout\n2. Ran the tests\n☑ checkout\n☐ cart\nNote\n.summary { min-height: 4.5rem; }\nTest, Time\ncheckout, 8.4 s\n<b>raw</b>"), "{}", reply.name);
        for markup in ["**", "##", "```", "](", "|---", "x.example"] {
            assert!(!reply.name.contains(markup), "{markup}");
        }
        assert_eq!(reply.help, "Links: https://example.com/docs");
        assert_eq!((name(3).name.as_str(), name(3).help.as_str()), ("Claude: Plain text, no markup.", ""));
        // Read once: the same document while the text stays, read again when it grows.
        assert_eq!(w.docs.len(), 3);
        let mut w = w;
        let before = w.docs.get(&1).map(|r| r.doc.clone());
        w.relayout();
        assert_eq!(w.docs.get(&1).map(|r| r.doc.clone()), before);
        let mut grown = markdown_feed();
        grown.entries[3].what = What::Reply("Plain text, no markup.\n\n**More.**".into());
        w.set_feed(grown);
        assert!(w.docs.get(&3).is_some_and(|r| r.text.ends_with("**More.**") && r.doc.blocks.len() == 2));
        w.set_feed(Snapshot::default());
        assert!(w.docs.is_empty());
    }

    /// A link shows its address on hover, over the list; nothing to click, no hand.
    #[test]
    fn a_link_shows_its_address_on_hover() {
        i18n::set(i18n::Choice::English);
        let window = crate::frame::testing::hidden();
        let mut w = LiveWindow::new();
        w.hwnd = Some(window.0);
        w.set_model(model(Status::Working, None));
        w.input(Input::Scroll(-1e6));
        w.set_feed(markdown_feed());
        w.input(Input::Scroll(-1e6));
        let s = scale_of(window.0);
        let link = w.layout.links.first().cloned().unwrap();
        assert_eq!(link.url, "https://example.com/docs");
        let (x, y) = (link.x + link.w / 2.0, link.y + link.h / 2.0 - w.scroll);
        assert!(y >= w.layout.list_top, "in view: {y}");
        let px = ((x * s).round() as i32, (y * s).round() as i32);
        w.input(Input::Mouse(Some(px)));
        assert_eq!(w.link, Some(0));
        let v = w.view().unwrap();
        assert_eq!(v.tip.map(|(url, _)| url), Some("https://example.com/docs"));
        assert!(!w.hovering(), "not clickable");
        let drawn = gfx::testing::offscreen(560, 680, 96.0, |c| {
            let _ = render(Some(c), &v);
        });
        assert!(gfx::testing::drew(&drawn.unwrap()));
        assert_eq!(w.input(Input::Click(px.0, px.1)), None);
        // Away from it: no address.
        w.input(Input::Mouse(Some((2, 2))));
        assert_eq!(w.link, None);
        assert!(w.view().unwrap().tip.is_none());
        w.input(Input::Mouse(None));
        assert!(!crate::frame::testing::shown(window.0));
    }

    /// The options of the dialog the session's terminal shows, read by the app: buttons in
    /// the banner, each picking its number.
    #[test]
    fn the_banner_offers_the_dialogs_options() {
        i18n::set(i18n::Choice::English);
        let choices = vec![(1, "Yes".to_string()), (4, "No".to_string())];
        let asks = vec!["Bash command".to_string(), "rm -f probe.txt".to_string()];
        let mut w = window(Model { asks, choices, ..model(Status::NeedsInput, None) }, feed(3));
        // What a click approves, read out with the banner.
        let banner = w.layout.hits.iter().find(|h| h.action == Action::Banner).unwrap();
        assert!(banner.desc.name.ends_with("Bash command rm -f probe.txt"), "{}", banner.desc.name);
        let picks: Vec<(usize, String)> = w
            .layout
            .hits
            .iter()
            .enumerate()
            .filter(|(_, h)| matches!(h.action, Action::Answer(_)))
            .map(|(i, h)| (i, h.desc.name.clone()))
            .collect();
        assert_eq!(picks.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(), ["1. Yes", "4. No"]);
        assert_eq!(w.click_at(picks[1].0), Some(Command::Answer("s1".into(), 4)));
        // None read: no buttons, the banner as before.
        let w = window(model(Status::NeedsInput, None), feed(3));
        assert!(!has(&w, |a| matches!(a, Action::Answer(_))));
    }

    /// The banner says what the session wants and the call it waits on; without the
    /// hook's words, that it waits. None while it doesn't.
    #[test]
    fn the_banner_says_what_it_waits_for() {
        i18n::set(i18n::Choice::English);
        let w = window(model(Status::NeedsInput, Some("Claude needs your permission to use Bash")), feed(3));
        let banner = w.layout.hits.iter().find(|h| h.action == Action::Banner).unwrap();
        assert_eq!(banner.desc.name, "Claude needs your permission to use Bash. Bash: git push");
        assert_eq!(banner.desc.kind, Kind::Info);
        let pending = w.layout.hits.iter().find(|h| h.action == Action::Entry(3)).unwrap();
        assert_eq!(pending.desc.name, "Tool call Bash: git push. Waiting for you");
        // From the session list only: no words of the hook's.
        let w = window(model(Status::NeedsInput, None), feed(3));
        let banner = w.layout.hits.iter().find(|h| h.action == Action::Banner).unwrap();
        assert_eq!(banner.desc.name, "Waiting for you. Bash: git push");
        // Working: no banner, the call runs.
        let w = window(model(Status::Working, None), feed(3));
        assert!(!has(&w, |a| *a == Action::Banner));
        let pending = w.layout.hits.iter().find(|h| h.action == Action::Entry(3)).unwrap();
        assert_eq!(pending.desc.name, "Tool call Bash: git push. Running…");
        // A reply after the last call: waiting, but on no call.
        let mut f = feed(3);
        f.entries.push(entry(9, What::Reply("Which branch?".into())));
        let w = window(model(Status::NeedsInput, None), f);
        let banner = w.layout.hits.iter().find(|h| h.action == Action::Banner).unwrap();
        assert_eq!(banner.desc.name, "Waiting for you");
    }

    /// Screen readers: each entry by its kind and text, its Copy button by what it copies;
    /// what's scrolled out of the list's view is hidden.
    #[test]
    fn screen_readers_hear_each_entry() {
        i18n::set(i18n::Choice::English);
        let mut w = window(model(Status::Working, None), feed(40));
        let heard = w.nodes(1.5);
        assert_eq!(heard.len(), w.layout.hits.len());
        assert!(heard.iter().all(|n| !n.desc.name.is_empty()));
        let name = |a: Action| heard[w.layout.hits.iter().position(|h| h.action == a).unwrap()].desc.clone();
        assert_eq!(name(Action::Open).name, "Go to session");
        let prompt = name(Action::Entry(0));
        assert_eq!(
            (prompt.kind, prompt.name.as_str()),
            (Kind::Info, "You: Prompt 0: the login test fails every few runs, find out why")
        );
        assert!(name(Action::Entry(1)).name.starts_with("Claude: Reply 1."));
        assert_eq!(
            name(Action::Entry(2)).name,
            "Tool call Bash: cargo test login. Failed: 1 failed\nlogin::keeps_the_session"
        );
        assert_eq!(name(Action::Entry(4)).name, "Tool call TodoWrite. Done");
        assert_eq!((name(Action::Copy(1)).name.as_str(), name(Action::Copy(1)).kind), ("Copy the reply", Kind::Button));
        // Following the end: the first entries are scrolled out of view, the last ones show.
        assert!(w.scroll > 0.0);
        let at = |w: &LiveWindow, a: Action| w.layout.hits.iter().position(|h| h.action == a).unwrap();
        let (first, last) = (at(&w, Action::Entry(0)), at(&w, Action::Entry(40)));
        assert!(heard[first].hidden);
        assert!(!heard[last].hidden);
        assert!(!heard[at(&w, Action::Open)].hidden);
        // Scrolled to the top: the other way round.
        w.scroll_by(-1e9);
        let heard = w.nodes(1.0);
        assert!(!heard[first].hidden && heard[last].hidden);
    }

    /// The list follows the newest entry; scrolled up, it stays where it is and "New
    /// below" shows when more come, and takes it down to them.
    #[test]
    fn follows_the_end_unless_scrolled_up() {
        i18n::set(i18n::Choice::English);
        let mut w = window(model(Status::Working, None), feed(30));
        let max = w.max_scroll();
        assert!(max > 0.0 && w.follow);
        assert_eq!(w.scroll, max);
        // More: still at the end.
        w.set_feed(feed(35));
        assert!(w.max_scroll() > max);
        assert_eq!(w.scroll, w.max_scroll());
        assert!(!has(&w, |a| *a == Action::End));
        // Scrolled up: stays, and more says so.
        w.scroll_by(-300.0);
        let up = w.scroll;
        assert!(!w.follow && up < w.max_scroll());
        w.set_feed(feed(35));
        assert!(!w.unseen, "nothing new");
        w.set_feed(feed(38));
        assert_eq!(w.scroll, up);
        assert!(w.unseen && has(&w, |a| *a == Action::End));
        // Its button takes it down; it follows again.
        let i = w.layout.hits.iter().position(|h| h.action == Action::End).unwrap();
        assert_eq!(w.click_at(i), None);
        assert!(w.follow && !w.unseen);
        assert_eq!(w.scroll, w.max_scroll());
        w.set_feed(feed(40));
        assert_eq!(w.scroll, w.max_scroll());
        // Scrolling down to the end by hand does the same.
        w.scroll_by(-500.0);
        w.set_feed(feed(42));
        assert!(w.unseen);
        w.scroll_by(1e9);
        assert!(w.follow && !w.unseen);
        // A full feed: each new entry drops the oldest, and what's read stays where it is.
        w.scroll_by(-600.0);
        let place = |w: &LiveWindow| {
            let entry = w.layout.hits.iter().find(|h| h.action == Action::Entry(30)).unwrap();
            entry.y - w.scroll
        };
        let was = place(&w);
        let mut full = feed(43);
        full.entries.drain(..5);
        w.set_feed(full);
        assert!((place(&w) - was).abs() < 0.5, "{was} is now {}", place(&w));
        assert!(!w.follow && w.scroll == w.target);
    }

    /// Tab goes through the buttons (Go to session, each entry's Copy), not the entries;
    /// Enter does what a click does; a screen reader's Invoke and SetFocus too.
    #[test]
    fn the_keyboard_and_screen_readers_use_its_buttons() {
        i18n::set(i18n::Choice::English);
        let mut w = window(model(Status::Working, None), feed(20));
        assert_eq!(w.input(Input::Enter), None, "nothing focused yet");
        w.input(Input::Focus(Step::Next));
        assert_eq!(w.focus.map(|i| &w.layout.hits[i].action), Some(&Action::Open));
        assert_eq!(w.input(Input::Enter), Some(Command::Open("s1".into())));
        w.input(Input::Focus(Step::Next));
        assert_eq!(w.focus.map(|i| &w.layout.hits[i].action), Some(&Action::Copy(0)));
        // The list scrolls up to show it, with its ring.
        let copy = w.focus.map(|i| w.layout.hits[i].clone()).unwrap();
        assert!(copy.y - 4.0 - w.scroll >= w.layout.list_top, "{} {}", copy.y, w.scroll);
        assert_eq!(w.input(Input::Enter), Some(Command::Copy(feed(20).entries[0].full_text())));
        assert_eq!(w.copied, Some(0));
        // Shift+Tab from the first: around to the last Copy.
        w.input(Input::Focus(Step::Back));
        w.input(Input::Focus(Step::Back));
        let last = w.focus.map(|i| w.layout.hits[i].action.clone());
        assert_eq!(last, Some(Action::Copy(20)));
        assert!(w.scroll > 0.0);
        // Entries aren't stops.
        assert!(w.layout.hits.iter().filter(|h| matches!(h.action, Action::Entry(_))).all(|h| !focusable(h)));
        // A screen reader: Invoke on the area it meant only.
        let copy = w.layout.hits.iter().position(|h| h.action == Action::Copy(1)).unwrap();
        assert_eq!(w.input(Input::Invoke(copy, "Open".into())), None);
        let key = format!("{:?}", Action::Copy(1));
        assert!(matches!(w.input(Input::Invoke(copy, key.clone())), Some(Command::Copy(_))));
        w.input(Input::FocusOn(copy, key));
        assert_eq!((w.focus, w.keyboard), (Some(copy), true));
        let entry = w.layout.hits.iter().position(|h| h.action == Action::Entry(1)).unwrap();
        w.input(Input::FocusOn(entry, format!("{:?}", Action::Entry(1))));
        assert_eq!(w.focus, Some(copy), "an entry takes no focus");
        // Page keys and the wheel scroll.
        w.input(Input::Scroll(-1e6));
        assert_eq!(w.scroll, 0.0);
        w.input(Input::Wheel(-120));
        assert_eq!(w.scroll, WHEEL_STEP);
        w.input(Input::Scroll(w.page_height()));
        assert!(w.scroll > WHEEL_STEP);
        w.input(Input::Tick);
        assert_eq!(w.input(Input::Close), Some(Command::Closed));
        assert!(w.feed.entries.is_empty() && w.layout.hits.is_empty());
    }

    /// Clicks, on a real window that's never shown: the Copy button over its entry wins,
    /// "New below" over the list wins; the mouse over an entry shows its button.
    #[test]
    fn clicks_find_what_is_on_top() {
        i18n::set(i18n::Choice::English);
        let window = crate::frame::testing::hidden();
        let mut w = LiveWindow::new();
        w.hwnd = Some(window.0);
        w.set_model(model(Status::Working, None));
        w.set_feed(feed(30));
        let s = scale_of(window.0);
        let px = |x: f32, y: f32| ((x * s).round() as i32, (y * s).round() as i32);
        // The last entry's Copy button, scrolled into view at the end.
        let copy = w.layout.hits.iter().rposition(|h| matches!(h.action, Action::Copy(_))).unwrap();
        let h = w.layout.hits[copy].clone();
        let (x, y) = px(h.x + h.w / 2.0, h.y + h.h / 2.0 - w.scroll);
        w.input(Input::Mouse(Some((x, y))));
        assert!(w.hovering());
        assert!(matches!(w.input(Input::Click(x, y)), Some(Command::Copy(_))));
        // The entry itself: nothing to click.
        let entry = w.layout.hits.iter().rposition(|h| matches!(h.action, Action::Entry(_))).unwrap();
        let e = w.layout.hits[entry].clone();
        let (x, y) = px(e.x + 4.0, e.y + e.h - 4.0 - w.scroll);
        w.input(Input::Mouse(Some((x, y))));
        assert!(!w.hovering());
        assert_eq!(w.input(Input::Click(x, y)), None);
        // Scrolled up, more came: the button over the list takes the click.
        w.input(Input::Scroll(-400.0));
        w.set_feed(feed(33));
        let end = w.layout.hits.iter().find(|h| h.action == Action::End).unwrap().clone();
        let (x, y) = px(end.x + end.w / 2.0, end.y + end.h / 2.0);
        assert_eq!(w.find(w.dips(x, y).unwrap()), w.layout.hits.iter().position(|h| h.action == Action::End));
        w.input(Input::Click(x, y));
        assert!(w.follow);
        // Above the list (the header): the list's areas don't count there.
        assert_eq!(w.find((PAD + 2.0, 10.0)), None);
        w.input(Input::Mouse(None));
        assert!(!w.hovering());
        assert!(!crate::frame::testing::shown(window.0));
    }

    /// On a window that can't be shown: painted with nothing to show, then with a feed;
    /// resized; its title follows the session's.
    #[test]
    fn paints_its_window_without_showing_it() {
        i18n::set(i18n::Choice::English);
        let window = crate::frame::testing::hidden();
        let mut w = LiveWindow::new();
        w.hwnd = Some(window.0);
        w.paint(window.0);
        w.set_model(model(Status::NeedsInput, Some("Claude needs your permission to use Bash")));
        w.set_feed(feed(10));
        w.paint(window.0);
        w.input(Input::Resized);
        w.input(Input::Paint);
        w.retranslate();
        assert!(!w.visible());
        assert_eq!(w.session(), None, "not open");
        assert!(!crate::frame::testing::shown(window.0));
    }

    /// German labels fit, and the caption and state words are translated.
    #[test]
    fn speaks_german() {
        i18n::set(i18n::Choice::German);
        let w = window(model(Status::NeedsInput, None), feed(3));
        let banner = w.layout.hits.iter().find(|h| h.action == Action::Banner).unwrap();
        assert!(banner.desc.name.starts_with(t("Waiting for you")));
        assert_ne!(t("Waiting for you"), "Waiting for you");
        let open = w.layout.hits.iter().find(|h| h.action == Action::Open).unwrap();
        assert!(open.x > PAD);
        i18n::set(i18n::Choice::English);
    }
}
