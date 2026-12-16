//! Pairing a phone with the web companion: a small window with a QR code to scan, and
//! what the phone's browser will ask. On the left the code (black on white whatever the
//! theme, `qr.rs`), how long it's still valid, and New code; on the right the steps, the
//! page's address and the two fingerprints to compare (the CA's, which the phone
//! installs, and the server certificate's, which a browser's warning shows), each with a
//! Copy button. Closing the window ends the code (the app tells the server).
//!
//! A phone that sent the code asks to pair: the code's side shows its name and address with
//! Allow and Deny, and only an allowed phone gets its key (`web::pairing`).
//!
//! Like the other windows it lays out and draws in one function ([`render`]), works with
//! the keyboard (Tab through its buttons, Enter, Escape closes) and tells screen readers
//! each part. The QR code's address holds the pairing code: it's never said aloud.

use crate::a11y;
use crate::frame::{self, scale_of};
use crate::gfx::{self, Canvas, NORMAL, SEMIBOLD};
use crate::hits::{self, Kind, Step};
use crate::i18n::{f, t};
use crate::qr::Qr;
use crate::theme::{self, Palette};
use crate::web::companion::Wiped;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, FLASHW_ALL, FLASHW_TIMERNOFG, FLASHWINFO, FlashWindowEx, IsWindowVisible, SW_HIDE, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE,
    WINDOW_STYLE, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

pub const CLASS: PCWSTR = w!("Trayward.Pair");

/// The client area (DIPs).
const WIDTH: f32 = 660.0;
const HEIGHT: f32 = 440.0;
const PAD: f32 = 20.0;
/// The square the QR code (with its quiet zone) fits into.
const QR_ROOM: f32 = 240.0;
/// Where the right column starts.
const RIGHT: f32 = PAD + QR_ROOM + 28.0;
const COPY_W: f32 = 30.0;

pub const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);

const COPY: char = '\u{E8C8}';
const CHECK: char = '\u{E73E}';
const PHONE: char = '\u{E8EA}';

/// What the code's side of the window shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    /// The server makes a code.
    Making,
    /// The address with the code (for the QR code), and the seconds it's still valid.
    Code { url: Wiped, left: i64 },
    /// The code ran out.
    Expired,
    /// There's no code: why.
    Failed(String),
    /// A phone sent the code and asks to pair: the name it gave itself, where it asks
    /// from, the number it shows too (to compare), and the seconds it still waits.
    Asking { name: String, from: String, check: String, left: i64 },
    /// Allowed: waiting for the phone to take its key.
    Allowed(String),
    /// Denied.
    Denied,
    /// A phone paired with the code: the name it gave itself.
    Paired(String),
}

/// What the window shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub dark: bool,
    pub shown: Shown,
    /// The page's address, and the fingerprints (`AB:CD:…`) of the CA and the server's
    /// certificate.
    pub address: String,
    pub ca: String,
    pub server: String,
}

/// What the window asks the app to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Copy(String),
    /// A new code in place of the one shown.
    NewCode,
    /// The phone asking to pair: allowed, or not.
    Answer(bool),
    /// Open the help (a web page).
    Open(String),
    /// The window closed: the code is no good any more.
    Closed,
}

/// What the window procedure tells the window.
#[derive(Debug)]
pub enum Input {
    Click(i32, i32),
    Mouse(Option<(i32, i32)>),
    /// Tab or Shift+Tab.
    Focus(Step),
    /// Enter or Space: as a click on the focused button.
    Enter,
    /// A screen reader's Invoke on an area (its index and what it does, written out).
    Invoke(usize, String),
    /// A screen reader puts the keyboard's focus on an area.
    FocusOn(usize, String),
    Paint,
    /// Escape, or the window's ✕.
    Close,
}

/// Which value a Copy button copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Address,
    Ca,
    Server,
}

#[derive(Clone, Debug, PartialEq)]
enum Action {
    /// The QR code (or what shows in its place): read, nothing to click.
    Code,
    /// The steps: read.
    Steps,
    Copy(Value),
    NewCode,
    Allow,
    Deny,
    /// Closes the window (a phone paired).
    Done,
    Help,
}

type Hit = hits::Hit<Action>;

/// Whether the keyboard's focus goes to `h`: buttons, not what's only read.
fn focusable(h: &Hit) -> bool {
    !matches!(h.action, Action::Code | Action::Steps)
}

/// Whether `action` does something now: New code waits while a code is being made, so a
/// second click doesn't ask again (each code the server makes cancels the one before).
fn works(action: &Action, shown: &Shown) -> bool {
    !(*action == Action::NewCode && *shown == Shown::Making)
}

/// A fingerprint in two lines of 16 bytes, to fit.
fn two_lines(fingerprint: &str) -> String {
    let bytes: Vec<&str> = fingerprint.split(':').collect();
    bytes.chunks(16).map(|c| c.join(":")).collect::<Vec<_>>().join("\n")
}

/// How long a code is still valid, as `4:05`.
fn minutes(left: i64) -> String {
    let left = left.max(0);
    format!("{}:{:02}", left / 60, left % 60)
}

/// The window's state for one layout.
struct View<'a> {
    m: &'a Model,
    qr: Option<&'a Qr>,
    pal: Palette,
    hover: Option<usize>,
    /// The keyboard's focus, while its ring shows.
    focus: Option<usize>,
    /// What was copied last, so its button says so.
    copied: Option<Value>,
    /// Pixels per DIP: the QR code's modules are whole pixels.
    scale: f32,
}

/// Lays out (and with a canvas draws) the window.
fn render(c: Option<&Canvas>, v: &View) -> Result<Vec<Hit>> {
    let g = gfx::get()?;
    let pal = v.pal;
    let mut hits: Vec<Hit> = Vec::new();
    let hovered = |hits: &[Hit]| v.hover == Some(hits.len());

    let title = g.text(t("Pair a phone"), 18.0, SEMIBOLD, Some(WIDTH - 2.0 * PAD))?;
    if let Some(c) = c {
        c.text(&title, PAD, PAD - 4.0, pal.text);
    }
    let top = PAD + title.height + 14.0;

    // The code, or what shows in its place: without its QR code (too long for one, which
    // a pairing address never is), why.
    let no_qr;
    let shown = match (&v.m.shown, v.qr) {
        (Shown::Code { .. }, None) => {
            no_qr = Shown::Failed(t("The QR code can't be made. Try a new code.").to_string());
            &no_qr
        }
        (shown, _) => shown,
    };
    let (qx, qy) = (PAD, top);
    let (name, help) = match shown {
        Shown::Code { left, .. } => {
            (t("QR code for your phone's camera").to_string(), f("Valid for {0}", &[&minutes(*left)]))
        }
        Shown::Making => (t("Making a code…").to_string(), String::new()),
        Shown::Expired => (t("The code ran out").to_string(), t("Make a new one to pair a phone.").to_string()),
        Shown::Failed(why) => (t("No code").to_string(), why.clone()),
        Shown::Asking { name, from, .. } => (
            f("{0} wants to pair", &[name]),
            f("Allow it only if your phone shows this number too. From {0}.", &[from]),
        ),
        Shown::Allowed(phone) => (f("Pairing {0}…", &[phone]), t("Waiting for the phone.").to_string()),
        Shown::Denied => (t("Not paired").to_string(), t("Make a new code to pair a phone.").to_string()),
        Shown::Paired(phone) => (f("{0} is paired", &[phone]), t("It shows in the settings' list.").to_string()),
    };
    let mut code = Hit::new(qx, qy, QR_ROOM, QR_ROOM, Action::Code, ()).named(name.clone());
    (code.desc.kind, code.desc.help) = (Kind::Info, help.clone());
    // Under it: how long the code is valid, or how long the phone still waits for an answer.
    let (under, hurry) = match shown {
        Shown::Code { left, .. } => (help.clone(), *left < 60),
        Shown::Asking { left, .. } => (f("Answer within {0}", &[&minutes(*left)]), *left < 30),
        _ => (String::new(), false),
    };
    if let Shown::Asking { check, .. } = shown {
        // Screen readers hear the number first, and the time left last.
        code.desc.help = format!("{check}. {help} {under}.");
    }
    hits.push(code);
    if let Some(c) = c {
        match (shown, v.qr) {
            (Shown::Code { .. }, Some(qr)) => {
                let side = qr.draw(c, qx, qy, QR_ROOM, v.scale);
                let edge = (QR_ROOM - side) / 2.0;
                c.stroke_round_rect(qx + edge - 0.5, qy + edge - 0.5, side + 1.0, side + 1.0, 2.0, 1.0, pal.divider);
            }
            (Shown::Asking { check, .. }, _) => {
                // The name, the number to compare, large, and what to do.
                c.fill_round_rect(qx, qy, QR_ROOM, QR_ROOM, 8.0, pal.card);
                let head = g.wrapped(&name, 14.0, SEMIBOLD, QR_ROOM - 32.0)?;
                let number = g.text(check, 32.0, SEMIBOLD, None)?;
                let more = g.wrapped(&help, 12.0, NORMAL, QR_ROOM - 32.0)?;
                let tall = head.height + 14.0 + number.height + 14.0 + more.height;
                let mut y = qy + (QR_ROOM - tall).max(0.0) / 2.0;
                c.text(&head, qx + (QR_ROOM - head.width) / 2.0, y, pal.text);
                y += head.height + 14.0;
                c.text(&number, qx + (QR_ROOM - number.width) / 2.0, y, pal.accent);
                y += number.height + 14.0;
                c.text(&more, qx + (QR_ROOM - more.width) / 2.0, y, pal.text_dim);
            }
            _ => {
                c.fill_round_rect(qx, qy, QR_ROOM, QR_ROOM, 8.0, pal.card);
                let mut y = qy + 70.0;
                if let Shown::Paired(_) = shown {
                    let mark = g.glyph(CHECK, 34.0)?;
                    c.text(&mark, qx + (QR_ROOM - mark.width) / 2.0, qy + 40.0, pal.done);
                    y = qy + 100.0;
                } else if !matches!(shown, Shown::Making | Shown::Allowed(_)) {
                    let mark = g.glyph(PHONE, 30.0)?;
                    c.text(&mark, qx + (QR_ROOM - mark.width) / 2.0, qy + 40.0, pal.text_dim);
                    y = qy + 96.0;
                }
                let head = g.wrapped(&name, 14.0, SEMIBOLD, QR_ROOM - 32.0)?;
                c.text(&head, qx + (QR_ROOM - head.width) / 2.0, y, pal.text);
                let more = g.wrapped(&help, 12.0, NORMAL, QR_ROOM - 32.0)?;
                let color = if matches!(shown, Shown::Failed(_)) { pal.crit } else { pal.text_dim };
                c.text(&more, qx + (QR_ROOM - more.width) / 2.0, y + head.height + 6.0, color);
            }
        }
    }
    // Under it: how long it's valid (or the phone waits), and the buttons.
    let mut y = qy + QR_ROOM + 10.0;
    if !under.is_empty() {
        let valid = g.text(&under, 12.0, NORMAL, None)?;
        if let Some(c) = c {
            // The last moments in yellow.
            let color = if hurry { pal.warn } else { pal.text_dim };
            c.text(&valid, qx + (QR_ROOM - valid.width) / 2.0, y, color);
        }
        y += valid.height;
    }
    // Allow and Deny while a phone asks; Done once one paired; else New code.
    let buttons: Vec<(Action, &str, bool)> = match shown {
        Shown::Asking { .. } => vec![(Action::Allow, t("Allow"), true), (Action::Deny, t("Deny"), false)],
        Shown::Paired(_) => vec![(Action::Done, t("Done"), true), (Action::NewCode, t("Pair another phone"), false)],
        Shown::Code { .. } | Shown::Making | Shown::Allowed(_) => vec![(Action::NewCode, t("New code"), false)],
        Shown::Expired | Shown::Failed(_) | Shown::Denied => vec![(Action::NewCode, t("New code"), true)],
    };
    let texts = buttons.iter().map(|(_, label, _)| g.text(label, 13.0, NORMAL, None)).collect::<Result<Vec<_>>>()?;
    let bh = 30.0;
    let widths: Vec<f32> = texts.iter().map(|text| text.width + 28.0).collect();
    let all = widths.iter().sum::<f32>() + 10.0 * (widths.len().saturating_sub(1)) as f32;
    // Side by side when they fit under the code, else one under the other.
    let row = all <= QR_ROOM;
    let mut bx = qx + (QR_ROOM - all) / 2.0;
    let mut by = y + 10.0;
    for ((action, label, primary), (text, bw)) in buttons.into_iter().zip(texts.iter().zip(widths)) {
        if !row {
            bx = qx + (QR_ROOM - bw) / 2.0;
        }
        let on = works(&action, shown);
        let over = hovered(&hits) && on;
        let mut hit = Hit::new(bx, by, bw, bh, action, ()).named(label);
        if !on {
            // Screen readers hear why it does nothing.
            hit.desc.help = t("Making a code…").to_string();
        }
        hits.push(hit);
        if let Some(c) = c {
            let (face, ink) = if primary {
                (pal.accent.with_alpha(if over { 0.85 } else { 1.0 }), pal.on_accent)
            } else {
                (if over { pal.button_hover } else { pal.button }, if on { pal.button_text } else { pal.text_dim })
            };
            c.fill_round_rect(bx, by, bw, bh, 5.0, face);
            if !primary {
                c.stroke_round_rect(bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, 5.0, 1.0, pal.divider.with_alpha(2.0));
            }
            c.text(text, bx + (bw - text.width) / 2.0, by + (bh - text.height) / 2.0, ink);
        }
        if row {
            bx += bw + 10.0;
        } else {
            by += bh + 8.0;
        }
    }

    // The steps.
    let rw = WIDTH - RIGHT - PAD;
    let steps = [
        t("Scan the code with your phone's camera and open the address."),
        t(
            "The browser warns: the certificate is Trayward's own. Install the CA certificate the page offers, compare its fingerprint with the one below, and open the address again: now without a warning. Still a warning? Don't pair.",
        ),
        t("Give the phone a name, tap Pair, and allow it here. It stays paired until you remove it."),
    ];
    let mut y = top;
    let start = y;
    for (i, step) in steps.iter().enumerate() {
        let text = g.wrapped(step, 12.5, NORMAL, rw - 26.0)?;
        if let Some(c) = c {
            let n = g.text(&(i + 1).to_string(), 11.0, SEMIBOLD, None)?;
            c.fill_circle(RIGHT + 9.0, y + 9.0, 9.0, pal.accent.with_alpha(0.18));
            c.text(&n, RIGHT + 9.0 - n.width / 2.0, y + 9.0 - n.height / 2.0, pal.accent);
            c.text(&text, RIGHT + 26.0, y, pal.text);
        }
        y += text.height.max(18.0) + 8.0;
    }
    let mut said = Hit::new(RIGHT, start, rw, y - start, Action::Steps, ()).named(steps.join(" "));
    said.desc.kind = Kind::Info;
    hits.push(said);
    let link = g.text(t("How to install the certificate"), 12.5, NORMAL, None)?;
    let over = hovered(&hits);
    hits.push(Hit::new(RIGHT + 26.0, y - 2.0, link.width, link.height + 4.0, Action::Help, ()).named(link_name()));
    if let Some(l) = hits.last_mut() {
        l.desc.kind = Kind::Link;
    }
    if let Some(c) = c {
        c.text(&link, RIGHT + 26.0, y, pal.accent);
        if over {
            c.fill_rect(RIGHT + 26.0, y + link.height, link.width, 1.0, pal.accent);
        }
    }
    y += link.height + 16.0;

    // The address and the fingerprints, each with Copy.
    let rows = [
        (Value::Address, t("Address"), v.m.address.clone(), false, t("Copy the address")),
        (Value::Ca, t("CA fingerprint (to install)"), two_lines(&v.m.ca), true, t("Copy the CA fingerprint")),
        (
            Value::Server,
            t("Server certificate (the browser's warning shows it)"),
            two_lines(&v.m.server),
            true,
            t("Copy the server certificate's fingerprint"),
        ),
    ];
    for (value, label, text, mono, copy) in rows {
        let label = g.text(label, 11.0, NORMAL, Some(rw - COPY_W - 6.0))?;
        let body = if mono {
            g.rich(&text, 11.0, NORMAL, true, &[], rw - COPY_W - 6.0)?
        } else {
            g.text(&text, 13.0, NORMAL, Some(rw - COPY_W - 6.0))?
        };
        let (cx, cy) = (RIGHT + rw - COPY_W, y + label.height + 2.0);
        let over = hovered(&hits);
        let mut hit = Hit::new(cx, cy, COPY_W, 26.0, Action::Copy(value), ()).named(copy);
        hit.desc.help = text.replace('\n', ":");
        hits.push(hit);
        if let Some(c) = c {
            c.text(&label, RIGHT, y, pal.text_dim);
            c.text(&body, RIGHT, y + label.height + 2.0, pal.text);
            if over {
                c.fill_round_rect(cx, cy, COPY_W, 26.0, 4.0, pal.row_hover);
            }
            let done = v.copied == Some(value);
            let mark = g.glyph(if done { CHECK } else { COPY }, 13.0)?;
            let ink = if done { pal.done } else { pal.text };
            c.text(&mark, cx + (COPY_W - mark.width) / 2.0, cy + (26.0 - mark.height) / 2.0, ink);
        }
        y += label.height + 2.0 + body.height.max(26.0) + 10.0;
    }

    if let (Some(c), Some(hit)) = (c, v.focus.and_then(|i| hits.get(i))) {
        frame::focus_ring(c, hit, pal.text);
    }
    Ok(hits)
}

/// The help link's name.
fn link_name() -> &'static str {
    t("How to install the certificate")
}

/// The window.
pub struct PairWindow {
    pub hwnd: Option<HWND>,
    model: Option<Model>,
    /// The QR code of the address shown, made once per address.
    qr: Option<(Wiped, Qr)>,
    hits: Vec<Hit>,
    hover: Option<usize>,
    focus: Option<usize>,
    /// The keyboard was used (the focus ring shows) since the last click.
    keyboard: bool,
    copied: Option<Value>,
}

impl PairWindow {
    pub const fn new() -> PairWindow {
        PairWindow {
            hwnd: None,
            model: None,
            qr: None,
            hits: Vec::new(),
            hover: None,
            focus: None,
            keyboard: false,
            copied: None,
        }
    }

    pub fn visible(&self) -> bool {
        // SAFETY: plain query on our own window.
        self.hwnd.is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool())
    }

    /// Opens the window (or brings it to the front), centred on the monitor of `anchor`.
    pub fn open(&mut self, model: Model, anchor: RECT, dpi: u32) {
        if self.hwnd.is_none() {
            // SAFETY: plain window creation with a registered class.
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    CLASS,
                    &HSTRING::from(t("Pair a phone")),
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
        if !was_visible {
            (self.focus, self.keyboard, self.copied) = (None, false, None);
        }
        // SAFETY: Win32 calls on our own window; the title is copied.
        unsafe {
            let _ = SetWindowTextW(hwnd, &HSTRING::from(t("Pair a phone")));
            if !was_visible {
                let (w, h) = frame::outer_size(WIDTH, HEIGHT, dpi, STYLE);
                let (x, y) = frame::centred(&frame::work_area(&anchor), w, h);
                let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
        self.model = None;
        self.set_model(model);
    }

    /// Brings the window to the user's attention (a phone asks to pair): to the front if
    /// Windows lets it, its taskbar button flashing until it's active.
    pub fn attention(&self) {
        let Some(hwnd) = self.hwnd.filter(|_| self.visible()) else { return };
        let flash = FLASHWINFO {
            cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
            hwnd,
            dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
            uCount: 0,
            dwTimeout: 0,
        };
        // SAFETY: Win32 calls on our own window, with a filled-in FLASHWINFO.
        unsafe {
            let _ = SetForegroundWindow(hwnd);
            let _ = FlashWindowEx(&flash);
        }
    }

    /// Hides the window and forgets the code.
    pub fn close(&mut self) {
        if let Some(hwnd) = self.hwnd {
            // SAFETY: our own window.
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
        (self.model, self.qr) = (None, None);
        self.hits.clear();
        (self.hover, self.focus, self.keyboard, self.copied) = (None, None, false, None);
    }

    pub fn set_model(&mut self, model: Model) {
        let Some(hwnd) = self.hwnd else { return };
        if self.model.as_ref() == Some(&model) {
            return;
        }
        frame::set_dark(hwnd, model.dark);
        self.take(model);
    }

    /// Takes `model`: its QR code made when the address is new.
    fn take(&mut self, model: Model) {
        if let Shown::Code { url, .. } = &model.shown {
            if self.qr.as_ref().is_none_or(|(had, _)| had != url) {
                self.qr = Qr::new(url.expose()).map(|qr| (url.clone(), qr));
            }
        } else {
            self.qr = None;
        }
        // A phone starts asking: Allow comes where New code was, so the focus doesn't stay
        // there (Enter would pair it unseen); Tab moves to Allow and Deny.
        let asking = |m: Option<&Model>| m.is_some_and(|m| matches!(m.shown, Shown::Asking { .. }));
        if asking(Some(&model)) && !asking(self.model.as_ref()) {
            self.focus = None;
        }
        // Another code: what was copied was the address and fingerprints, which stay.
        self.model = Some(model);
        self.relayout();
    }

    fn view(&self) -> Option<View<'_>> {
        let m = self.model.as_ref()?;
        Some(View {
            m,
            qr: self.qr.as_ref().map(|(_, qr)| qr),
            pal: theme::palette(m.dark),
            hover: self.hover,
            focus: self.focus.filter(|_| self.keyboard),
            copied: self.copied,
            scale: self.hwnd.map_or(1.0, scale_of),
        })
    }

    fn relayout(&mut self) {
        let hits = self.view().map(|v| render(None, &View { hover: None, ..v }).unwrap_or_default());
        if let Some(hits) = hits {
            self.focus = hits::keep(&self.hits, self.focus, &hits, focusable);
            self.hits = hits;
        }
        self.invalidate();
    }

    fn invalidate(&self) {
        if let Some(hwnd) = self.hwnd {
            // SAFETY: our own window.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
        }
    }

    /// What the window procedure tells it; what it asks the app to do.
    pub fn input(&mut self, input: Input) -> Option<Command> {
        match input {
            Input::Click(x, y) => {
                if self.keyboard {
                    self.keyboard = false;
                    self.invalidate();
                }
                let s = self.hwnd.map_or(1.0, scale_of);
                let i = hits::find(&self.hits, x as f32 / s, y as f32 / s)?;
                self.focus = Some(i).filter(|&i| self.hits.get(i).is_some_and(focusable));
                return self.click_at(i);
            }
            Input::Mouse(pos) => {
                let s = self.hwnd.map_or(1.0, scale_of);
                let hover = pos.and_then(|(x, y)| hits::find(&self.hits, x as f32 / s, y as f32 / s));
                if hover != self.hover {
                    self.hover = hover;
                    self.invalidate();
                }
            }
            Input::Focus(step) => {
                self.focus = hits::step(&self.hits, self.focus, step, focusable);
                self.keyboard = true;
                self.invalidate();
            }
            Input::Enter => return self.focus.filter(|_| self.keyboard).and_then(|i| self.click_at(i)),
            Input::Invoke(i, key) => {
                self.hits.get(i).filter(|h| a11y::same(&h.action, &key))?;
                self.focus = Some(i);
                return self.click_at(i);
            }
            Input::FocusOn(i, key) => {
                if self.hits.get(i).is_some_and(|h| focusable(h) && a11y::same(&h.action, &key)) {
                    (self.focus, self.keyboard) = (Some(i), true);
                    self.invalidate();
                }
            }
            Input::Paint => self.invalidate(),
            Input::Close => {
                self.close();
                return Some(Command::Closed);
            }
        }
        None
    }

    fn click_at(&mut self, i: usize) -> Option<Command> {
        let action = self.hits.get(i)?.action.clone();
        if action == Action::Done {
            return self.input(Input::Close);
        }
        let m = self.model.as_ref()?;
        if !works(&action, &m.shown) {
            return None;
        }
        match action {
            Action::Copy(value) => {
                let text = match value {
                    Value::Address => m.address.clone(),
                    Value::Ca => m.ca.clone(),
                    Value::Server => m.server.clone(),
                };
                self.copied = Some(value);
                self.invalidate();
                Some(Command::Copy(text))
            }
            Action::NewCode => Some(Command::NewCode),
            Action::Allow => Some(Command::Answer(true)),
            Action::Deny => Some(Command::Answer(false)),
            Action::Help => Some(Command::Open(crate::help::url("Pair a phone"))),
            Action::Code | Action::Steps | Action::Done => None,
        }
    }

    /// Whether the mouse is on something clickable.
    pub fn hovering(&self) -> bool {
        let shown = self.model.as_ref().map(|m| &m.shown);
        self.hover
            .and_then(|i| self.hits.get(i))
            .is_some_and(|h| focusable(h) && shown.is_none_or(|s| works(&h.action, s)))
    }

    /// Handles WM_PAINT.
    pub fn paint(&self, hwnd: HWND) {
        let Some(v) = self.view() else {
            frame::paint_nothing(hwnd);
            return;
        };
        frame::paint(hwnd, scale_of(hwnd), v.pal.window, |c| {
            let _ = render(Some(c), &v);
        });
        a11y::publish(hwnd, || a11y::nodes(&self.hits, scale_of(hwnd), |_| 0.0, HEIGHT), self.focus);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};

    const CA: &str = "3F:2A:9C:10:5B:7E:44:D1:08:AA:6C:21:F0:93:5E:B2:7D:01:C4:88:19:E6:52:3B:A0:0F:7C:D9:61:2E:B5:48";
    const SERVER: &str =
        "A1:B2:C3:D4:E5:F6:07:18:29:3A:4B:5C:6D:7E:8F:90:01:12:23:34:45:56:67:78:89:9A:AB:BC:CD:DE:EF:F0";

    fn url() -> Wiped {
        Wiped::new("https://192.168.1.20:47832/#pair=AAAAAAAAAAAAAAAAAAAAAA".into())
    }

    fn model(shown: Shown) -> Model {
        Model { dark: true, shown, address: "https://192.168.1.20:47832".into(), ca: CA.into(), server: SERVER.into() }
    }

    fn every() -> Vec<Shown> {
        vec![
            Shown::Making,
            Shown::Code { url: url(), left: 272 },
            Shown::Code { url: url(), left: 42 },
            Shown::Expired,
            Shown::Failed("No random numbers from the system".into()),
            Shown::Asking {
                name: "Pixel 9 Pro Fold of somebody".into(),
                from: "192.168.178.123".into(),
                check: "482 913".into(),
                left: 90,
            },
            Shown::Asking { name: "x".into(), from: "fd12:3456:789a:1::1234".into(), check: "000 001".into(), left: 5 },
            Shown::Allowed("Pixel 9".into()),
            Shown::Denied,
            Shown::Paired("Pixel 9".into()),
        ]
    }

    fn window(m: Model) -> PairWindow {
        let mut w = PairWindow::new();
        w.take(m);
        w
    }

    /// The contrast theme "Night sky", as Windows 11 has it.
    fn night_sky() -> Palette {
        let rgb = |c: u32| theme::Color {
            r: ((c >> 16) & 0xFF) as f32 / 255.0,
            g: ((c >> 8) & 0xFF) as f32 / 255.0,
            b: (c & 0xFF) as f32 / 255.0,
            a: 1.0,
        };
        theme::contrast_palette(&theme::SystemColors {
            window: rgb(0x000000),
            window_text: rgb(0xFFFFFF),
            highlight: rgb(0xD6B4FD),
            highlight_text: rgb(0x2B2B2B),
            link: rgb(0x8080FF),
            gray_text: rgb(0xA6A6A6),
            button: rgb(0x000000),
            button_text: rgb(0xFFFFFF),
        })
    }

    /// Every state laid out and drawn, in light, dark and a contrast theme, at 100 and
    /// 150 %, in English and German: drawn as laid out, nothing cut off, inside the window.
    #[test]
    fn is_laid_out_and_drawn_as_it_is_hit() {
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            for shown in every() {
                let w = window(model(shown.clone()));
                for pal in [theme::palette(true), theme::palette(false), night_sky()] {
                    for scale in [1.0f32, 1.5] {
                        let v = View { pal, scale, ..w.view().unwrap() };
                        let laid = render(None, &v).unwrap();
                        let (pw, ph) = ((WIDTH * scale) as i32, (HEIGHT * scale) as i32);
                        let mut drawn = None;
                        let px = gfx::testing::offscreen(pw, ph, 96.0 * scale, |c| drawn = render(Some(c), &v).ok())
                            .unwrap();
                        assert!(gfx::testing::drew(&px));
                        let at = |h: &[Hit]| h.iter().map(|h| (h.action.clone(), h.x, h.y)).collect::<Vec<_>>();
                        assert_eq!(at(&drawn.unwrap()), at(&laid), "{shown:?}");
                        assert!(
                            laid.iter().all(|h| h.x >= 0.0 && h.x + h.w <= WIDTH && h.y >= 0.0 && h.y + h.h <= HEIGHT),
                            "{lang:?}, {shown:?}: outside the window"
                        );
                        let cut = gfx::take_cut();
                        assert!(cut.is_empty(), "{lang:?}, {shown:?}: cut off {cut:?}");
                    }
                }
            }
        }
        i18n::set(Choice::English);
    }

    /// The QR code is made once per address, gone without one; it's drawn where the
    /// code's area is, black on white also in the dark.
    #[test]
    fn shows_the_qr_code_of_the_address() {
        let mut w = window(model(Shown::Code { url: url(), left: 100 }));
        let qr = w.qr.as_ref().map(|(_, qr)| qr.clone()).unwrap();
        assert_eq!(Some(qr.clone()), Qr::new(url().expose()));
        // The countdown changes, the code stays.
        w.take(model(Shown::Code { url: url(), left: 99 }));
        assert_eq!(w.qr.as_ref().map(|(_, q)| q), Some(&qr));
        let v = w.view().unwrap();
        let px = gfx::testing::offscreen(WIDTH as i32, HEIGHT as i32, 96.0, |c| drop(render(Some(c), &v))).unwrap();
        let code = &w.hits[0];
        assert_eq!(code.action, Action::Code);
        // The middle of the top left finder pattern: black (the code sits centred in its area).
        let side = qr.with_quiet_zone() as f32 * qr.module(QR_ROOM, 1.0);
        let edge = code.x + (QR_ROOM - side) / 2.0 + qr.module(QR_ROOM, 1.0) * (crate::qr::QUIET as f32 + 3.5);
        let y = code.y + (QR_ROOM - side) / 2.0 + qr.module(QR_ROOM, 1.0) * (crate::qr::QUIET as f32 + 3.5);
        let i = ((y.round() as usize) * WIDTH as usize + edge.round() as usize) * 4;
        assert_eq!(&px[i..i + 4], &[0, 0, 0, 255]);
        w.take(model(Shown::Expired));
        assert!(w.qr.is_none());
    }

    /// Screen readers hear what each part is; the address with the code is never said.
    #[test]
    fn screen_readers_hear_each_part_but_not_the_code() {
        i18n::set(Choice::English);
        let w = window(model(Shown::Code { url: url(), left: 272 }));
        let heard = a11y::nodes(&w.hits, 1.5, |_| 0.0, HEIGHT);
        assert_eq!(heard.len(), w.hits.len());
        assert!(heard.iter().all(|n| !n.desc.name.is_empty() && !n.hidden));
        let said: Vec<String> = heard.iter().map(|n| format!("{} {}", n.desc.name, n.desc.help)).collect();
        assert!(said.iter().all(|s| !s.contains("pair=")), "{said:?}");
        assert_eq!(
            (heard[0].desc.name.as_str(), heard[0].desc.help.as_str()),
            ("QR code for your phone's camera", "Valid for 4:32")
        );
        assert_eq!(heard[0].desc.kind, Kind::Info);
        let copy =
            |v: Value| heard.iter().zip(&w.hits).find(|(_, h)| h.action == Action::Copy(v)).unwrap().0.desc.clone();
        assert_eq!(
            (copy(Value::Address).name.as_str(), copy(Value::Address).help.as_str()),
            ("Copy the address", "https://192.168.1.20:47832")
        );
        assert_eq!(copy(Value::Ca).help, CA);
        assert_eq!(copy(Value::Server).help, SERVER);
        let link = heard.iter().find(|n| n.desc.kind == Kind::Link).unwrap();
        assert_eq!(link.desc.name, "How to install the certificate");
        let mut w = window(model(Shown::Paired("Pixel 9".into())));
        assert_eq!(w.hits[0].desc.name, "Pixel 9 is paired");
        assert!(w.hits.iter().any(|h| h.action == Action::NewCode && h.desc.name == "Pair another phone"));
        // Done closes it.
        let done = w.hits.iter().position(|h| h.action == Action::Done && h.desc.name == "Done").unwrap();
        assert_eq!(w.click_at(done), Some(Command::Closed));
        assert!(w.model.is_none());
        // A phone asks: its name and address, Allow and Deny (and no New code).
        let asking =
            Shown::Asking { name: "Pixel 9".into(), from: "192.168.1.30".into(), check: "482 913".into(), left: 90 };
        let mut w = window(model(asking));
        assert_eq!(w.hits[0].desc.name, "Pixel 9 wants to pair");
        assert!(w.hits[0].desc.help.starts_with("482 913. ") && w.hits[0].desc.help.contains("192.168.1.30"));
        assert!(w.hits[0].desc.help.ends_with(" Answer within 1:30."), "{}", w.hits[0].desc.help);
        assert!(!w.hits.iter().any(|h| h.action == Action::NewCode));
        let allow = w.hits.iter().position(|h| h.action == Action::Allow && h.desc.name == "Allow").unwrap();
        let deny = w.hits.iter().position(|h| h.action == Action::Deny && h.desc.name == "Deny").unwrap();
        assert_eq!(w.click_at(allow), Some(Command::Answer(true)));
        assert_eq!(w.click_at(deny), Some(Command::Answer(false)));
        w.input(Input::Focus(Step::Next));
        assert_eq!(w.focus.map(|i| w.hits[i].action.clone()), Some(Action::Allow), "Allow comes first");
    }

    /// Tab goes through the buttons (New code, the help, the Copy buttons); Enter and a
    /// screen reader's Invoke do what a click does; Escape closes.
    #[test]
    fn the_keyboard_and_screen_readers_use_its_buttons() {
        i18n::set(Choice::English);
        let mut w = window(model(Shown::Code { url: url(), left: 272 }));
        assert_eq!(w.input(Input::Enter), None, "nothing focused");
        let mut seen = Vec::new();
        for _ in 0..5 {
            w.input(Input::Focus(Step::Next));
            seen.push(w.focus.map(|i| w.hits[i].action.clone()).unwrap());
        }
        assert_eq!(
            seen,
            [
                Action::NewCode,
                Action::Help,
                Action::Copy(Value::Address),
                Action::Copy(Value::Ca),
                Action::Copy(Value::Server)
            ]
        );
        assert_eq!(w.input(Input::Enter), Some(Command::Copy(SERVER.into())));
        assert_eq!(w.copied, Some(Value::Server));
        w.input(Input::Focus(Step::Next));
        assert_eq!(w.input(Input::Enter), Some(Command::NewCode));
        w.input(Input::Focus(Step::Back));
        assert_eq!(w.focus.map(|i| w.hits[i].action.clone()), Some(Action::Copy(Value::Server)));
        let help = w.hits.iter().position(|h| h.action == Action::Help).unwrap();
        assert_eq!(w.input(Input::Invoke(help, "NewCode".into())), None, "another area by now");
        assert!(
            matches!(w.input(Input::Invoke(help, "Help".into())), Some(Command::Open(url)) if url.ends_with("#pair-a-phone"))
        );
        let ca = w.hits.iter().position(|h| h.action == Action::Copy(Value::Ca)).unwrap();
        assert_eq!(
            w.input(Input::Invoke(ca, format!("{:?}", Action::Copy(Value::Ca)))),
            Some(Command::Copy(CA.into()))
        );
        w.input(Input::FocusOn(0, "Code".into()));
        assert_eq!(w.focus, Some(ca), "the code takes no focus");
        w.input(Input::FocusOn(help, "Help".into()));
        assert_eq!((w.focus, w.keyboard), (Some(help), true));
        // The code's area is read, not clicked.
        assert_eq!(w.click_at(0), None);
        w.input(Input::Paint);
        assert_eq!(w.input(Input::Close), Some(Command::Closed));
        assert!(w.model.is_none() && w.hits.is_empty() && w.qr.is_none());
    }

    /// On a real window that's never shown: clicks find the buttons; painted with and
    /// without a model; nothing happens without a window.
    #[test]
    fn clicks_and_paints_without_showing_it() {
        i18n::set(Choice::English);
        let mut w = PairWindow::new();
        w.set_model(model(Shown::Making));
        assert!(w.model.is_none(), "no window: nothing taken");
        let window = crate::frame::testing::hidden();
        w.hwnd = Some(window.0);
        w.paint(window.0);
        w.set_model(model(Shown::Code { url: url(), left: 100 }));
        w.set_model(model(Shown::Code { url: url(), left: 100 }));
        w.paint(window.0);
        w.set_model(Model { dark: false, ..model(Shown::Expired) });
        w.paint(window.0);
        let s = scale_of(window.0);
        let new = w.hits.iter().find(|h| h.action == Action::NewCode).unwrap().clone();
        let (x, y) = (((new.x + 4.0) * s) as i32, ((new.y + 4.0) * s) as i32);
        w.input(Input::Mouse(Some((x, y))));
        assert!(w.hovering());
        assert_eq!(w.input(Input::Click(x, y)), Some(Command::NewCode));
        assert_eq!(w.input(Input::Click(1, 1)), None);
        w.input(Input::Mouse(None));
        assert!(!w.hovering());
        assert!(!w.visible() && !crate::frame::testing::shown(window.0));
    }

    /// Without its QR code (an address too long for one), the window says so in its place, and
    /// New code is the main button; laid out and drawn as it's hit, in English and German.
    #[test]
    fn says_so_when_the_qr_code_cant_be_made() {
        for (lang, name, said) in [
            (Choice::English, "No code", "The QR code can't be made. Try a new code."),
            (Choice::German, "Kein Code", "Der QR-Code lässt sich nicht erstellen. Versuche einen neuen Code."),
        ] {
            i18n::set(lang);
            let w = window(model(Shown::Code { url: url(), left: 272 }));
            for pal in [theme::palette(true), theme::palette(false)] {
                for scale in [1.0f32, 1.5] {
                    let v = View { qr: None, pal, scale, ..w.view().unwrap() };
                    let laid = render(None, &v).unwrap();
                    assert_eq!((laid[0].desc.name.as_str(), laid[0].desc.help.as_str()), (name, said));
                    assert!(laid.iter().any(|h| h.action == Action::NewCode));
                    let (pw, ph) = ((WIDTH * scale) as i32, (HEIGHT * scale) as i32);
                    let mut drawn = None;
                    let px =
                        gfx::testing::offscreen(pw, ph, 96.0 * scale, |c| drawn = render(Some(c), &v).ok()).unwrap();
                    assert!(gfx::testing::drew(&px));
                    let at = |h: &[Hit]| h.iter().map(|h| (h.action.clone(), h.x, h.y)).collect::<Vec<_>>();
                    assert_eq!(at(&drawn.unwrap()), at(&laid));
                    assert!(gfx::take_cut().is_empty());
                }
            }
        }
        i18n::set(Choice::English);
    }

    /// A phone starts asking while the keyboard is on New code: the focus goes, so Enter or
    /// Space doesn't hit Allow, which takes New code's place; Tab goes to Allow then. Its
    /// countdown keeps the focus where the user put it.
    #[test]
    fn a_phone_asking_takes_the_focus_off_new_code() {
        i18n::set(Choice::English);
        let mut w = window(model(Shown::Code { url: url(), left: 272 }));
        w.input(Input::Focus(Step::Next));
        assert_eq!(w.focus.map(|i| w.hits[i].action.clone()), Some(Action::NewCode));
        let asking =
            |left| Shown::Asking { name: "Pixel".into(), from: "192.168.1.30".into(), check: "482 913".into(), left };
        w.take(model(asking(90)));
        assert_eq!(w.focus, None);
        assert_eq!(w.input(Input::Enter), None, "nothing allowed unseen");
        w.input(Input::Focus(Step::Next));
        w.input(Input::Focus(Step::Next));
        assert_eq!(w.focus.map(|i| w.hits[i].action.clone()), Some(Action::Deny));
        w.take(model(asking(89)));
        assert_eq!(w.focus.map(|i| w.hits[i].action.clone()), Some(Action::Deny), "kept while it asks");
    }

    /// While a code is being made, New code does nothing (a second ask would cancel the code
    /// on its way), and says why; once it's there, it asks again.
    #[test]
    fn new_code_waits_while_a_code_is_made() {
        i18n::set(Choice::English);
        let mut w = window(model(Shown::Making));
        let new = w.hits.iter().position(|h| h.action == Action::NewCode).unwrap();
        assert_eq!(w.hits[new].desc.help, "Making a code…");
        assert_eq!(w.click_at(new), None);
        w.input(Input::Focus(Step::Next));
        assert_eq!(w.focus, Some(new), "still a stop for the keyboard");
        assert_eq!(w.input(Input::Enter), None);
        w.hover = Some(new);
        assert!(!w.hovering(), "no hand");
        w.take(model(Shown::Code { url: url(), left: 300 }));
        let new = w.hits.iter().position(|h| h.action == Action::NewCode).unwrap();
        assert_eq!(w.hits[new].desc.help, "");
        assert_eq!(w.focus, Some(new));
        assert_eq!(w.input(Input::Enter), Some(Command::NewCode));
    }

    #[test]
    fn fingerprints_go_on_two_lines_and_minutes_count_down() {
        assert_eq!(two_lines(CA).lines().count(), 2);
        assert_eq!(two_lines(CA).replace('\n', ":"), CA);
        assert!(two_lines(CA).lines().all(|l| l.len() == 47));
        assert_eq!(two_lines(""), "");
        assert_eq!(
            (minutes(300), minutes(61), minutes(9), minutes(-3)),
            ("5:00".into(), "1:01".into(), "0:09".into(), "0:00".into())
        );
    }
}
