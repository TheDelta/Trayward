//! The settings window, in the style of Windows 11 Settings: pages on the
//! left, each setting a card on the right with a switch or a set of choices.
//!
//! Here: the window, what it shows and what a click does. `layout.rs` has the
//! cards and controls, `pages.rs` each page, `forms.rs` the settings edited in
//! fields, `status.rs` the status lines.

mod forms;
mod layout;
mod pages;
mod status;

pub use status::{Status, Tone};

use crate::frame::{self, scale_of};
use crate::i18n::t;
use crate::settings::{self, Bars, Prefs, Taskbars, Volume};
use crate::sound::Kind;
use crate::theme;
use crate::tracking;
use layout::{Hit, Rect, inside};
use pages::render;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, IsWindowVisible, SW_HIDE, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow,
    SetWindowPos, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WS_CAPTION, WS_CLIPCHILDREN, WS_MINIMIZEBOX,
    WS_OVERLAPPED, WS_SYSMENU,
};
use windows::core::{PCWSTR, w};

pub const CLASS: PCWSTR = w!("Trayward.Settings");

const WIDTH: f32 = 700.0;
const HEIGHT: f32 = 500.0;
const NAV_W: f32 = 190.0;
const PAD: f32 = 24.0;
const CARD_H: f32 = 66.0;
const GAP: f32 = 6.0;

// Clip children: the text fields are child windows over what's drawn.
const STYLE: WINDOW_STYLE =
    WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0);

/// Pages: name and Segoe Fluent Icons glyph.
pub const PAGES: [(&str, char); 14] = [
    ("General", '\u{E713}'),
    ("Taskbar", '\u{E770}'),
    ("Sessions", '\u{E8F2}'),
    ("Notifications", '\u{EA8F}'),
    ("Limits", '\u{E7BA}'),
    ("Providers", '\u{E774}'),
    ("Extensions", '\u{EA86}'),
    ("System monitor", '\u{E9D9}'),
    ("GitLab and GitHub", '\u{E71B}'),
    ("Away", '\u{E8EA}'),
    ("MQTT", '\u{E80F}'),
    ("Mailbox", '\u{E715}'),
    ("Custom extensions", '\u{E943}'),
    ("About", '\u{E946}'),
];

/// The pages by name: indexes into [`PAGES`].
pub mod page {
    pub const GENERAL: usize = 0;
    pub const TASKBAR: usize = 1;
    pub const SESSIONS: usize = 2;
    pub const NOTIFICATIONS: usize = 3;
    pub const LIMITS: usize = 4;
    pub const PROVIDERS: usize = 5;
    pub const EXTENSIONS: usize = 6;
    pub const SYSTEM_MONITOR: usize = 7;
    pub const FORGE: usize = 8;
    pub const AWAY: usize = 9;
    pub const MQTT: usize = 10;
    pub const MAILBOX: usize = 11;
    pub const OWN_EXTENSIONS: usize = 12;
    pub const ABOUT: usize = 13;
}

/// Whether the sidebar lists `page`: an extension's page only while it's on
/// (switched on on the Extensions page), to keep the settings short.
pub fn page_shown(page: usize, p: &Prefs) -> bool {
    match page {
        page::SYSTEM_MONITOR => p.monitor.on,
        page::FORGE => p.forge,
        page::AWAY => p.away,
        page::MQTT => p.mqtt,
        page::MAILBOX => p.mailbox,
        page::OWN_EXTENSIONS => p.own_extensions,
        _ => page < PAGES.len(),
    }
}

/// [`Action::Sound`]'s number for "the same as when a session needs you".
pub const SAME_SOUND: u8 = 5;

/// What the window shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub dark: bool,
    pub prefs: Prefs,
    pub interval: u32,
    pub bars: Bars,
    pub solid: bool,
    pub taskbars: Taskbars,
    pub chosen: Vec<String>,
    /// Displays with a taskbar: id, name and where it is.
    pub displays: Vec<(String, String, String)>,
    /// More monitors than taskbars: Windows shows the taskbar on the main display only.
    pub more_monitors: bool,
    /// Where the widget sits.
    pub place: settings::Place,
    /// Windows shows its Widgets button (UI Automation found it).
    pub widgets_button: bool,
    /// What the widget left out to fit onto the Widgets button, if anything.
    pub fit: Option<crate::widget::Fit>,
    /// The folder trayward.exe is in (the demo shows a made-up one: nothing of the user's).
    pub exe_dir: String,
    /// The plan has a limit of its own for Fable (the usage endpoint reports one).
    pub fable_found: bool,
    /// Claude Code is used on this PC (its folder exists).
    pub claude_found: bool,
    /// Codex is used on this PC (its folder exists).
    pub codex_found: bool,
    /// Copilot's agent is used on this PC (its folder exists).
    pub copilot_found: bool,
    /// Why Copilot's limit couldn't be read, if so.
    pub copilot_error: Option<String>,
    /// How `glab` and `gh` stand: found, and (while merge and pull requests are on) logged in.
    pub forge_tools: crate::forge::Tools,
    /// What happened to a token just pasted or removed: the host, and what to say.
    pub forge_note: Option<(String, Status)>,
    /// How the GPG key timer's setup stands (none until it was looked at).
    pub gpg_check: Option<crate::gpg::Check>,
    pub tracking: tracking::State,
    /// Trayward runs as administrator: hooks of sessions that don't can't reach it.
    pub elevated: bool,
    pub autostart: bool,
    /// How the last test push went, or why a paste didn't take.
    pub push_status: Option<Status>,
    /// The broker and whether it's connected, or why a paste didn't take.
    pub mqtt_line: Option<Status>,
    /// A broker password is saved.
    pub mqtt_password_set: bool,
    /// A newer release, if there is one.
    pub update: Option<crate::update::Release>,
    /// What the update check says: "Up to date", "Checking…", an error.
    pub update_status: Status,
    /// How the mailbox's folder stands.
    pub mailbox_folder: MailboxFolder,
    /// Why a pasted mailbox folder wasn't taken, if so.
    pub mailbox_note: Option<String>,
    /// The mailbox's inboxes.
    pub mailbox_inboxes: Vec<InboxRow>,
    /// The user's own extensions' files.
    pub extensions: crate::extensions::Snapshot,
    /// Notifications are snoozed until then (unix seconds).
    pub snoozed_until: Option<i64>,
    /// This week's plan, for the daily budget's card.
    pub week_plan: Option<crate::forecast::Plan>,
}

impl Model {
    /// What's held back: snoozed (until a time still to come), or muted.
    pub fn hush(&self, now: i64) -> settings::Hush {
        match (self.snoozed_until.is_some_and(|u| u > now), self.prefs.muted) {
            (true, _) => settings::Hush::Snoozed,
            (false, true) => settings::Hush::Muted,
            (false, false) => settings::Hush::None,
        }
    }
}

/// How the mailbox's folder stands, for its card.
#[derive(Clone, Debug, PartialEq)]
pub enum MailboxFolder {
    /// Being looked for; the spinner's angle.
    Searching(u16),
    /// In use: set by hand, or found.
    Found { path: String, set: bool },
    /// Not there: the folder set by hand, or none was found.
    Missing(Option<String>),
}

/// One inbox of the mailbox, as the settings list it.
#[derive(Clone, Debug, PartialEq)]
pub struct InboxRow {
    pub name: String,
    pub unread: usize,
    /// How long the oldest unread message has waited, e.g. "14h".
    pub waiting: Option<String>,
    pub done: usize,
    /// How long ago the last one was handled, e.g. "2h".
    pub last_done: Option<String>,
    /// A session runs in the project folder of this name.
    pub session: bool,
}

/// A text field of the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    MqttHost,
    MqttPort,
    MqttUser,
    MqttPassword,
    /// Away mode's push setup (`push::Fields`).
    PushServer,
    PushTopic,
    PushToken,
    PushAddress,
    /// Away mode's own time (minutes).
    AwayMinutes,
    /// A weekday's own budget, Monday (0) to Sunday (6).
    DayBudget(usize),
}

/// A drop-down list of the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Select {
    Language,
    /// The sound for a kind of notification.
    Sound(Kind),
}

/// A setting being edited in fields, instead of its card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The MQTT broker; `tls`: mqtts://.
    Broker { tls: bool },
    /// Away mode's push setup, for this service.
    Push { service: crate::push::Service },
    /// Away mode's own time, in minutes.
    AwayMinutes,
    /// The days' own budgets.
    DayBudgets,
}

/// An action that forgets something saved: its button is red.
fn destructive(action: &Action) -> bool {
    matches!(action, Action::RemovePush | Action::RemoveBroker | Action::RemoveToken(..))
}

/// What a click does.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Page(usize),
    /// Opens (or closes) a drop-down list.
    Select(Select),
    Autostart,
    Interval(u32),
    Animations,
    Mailbox,
    /// The user's own extensions, as a whole.
    OwnExtensions,
    /// One of them, by its id.
    Extension(String),
    /// Open their folder.
    ExtensionsFolder,
    /// Show trayward.exe in its folder (About → Location).
    ShowExe,
    PasteMailbox,
    FindMailbox,
    /// Display mode: slim or normal.
    Slim(bool),
    /// How long each limit is shown when they take turns (0: no turns).
    TurnSecs(u8),
    DailyBudget(crate::forecast::Budget),
    WeekBar(crate::flyout::WeekBar),
    Bars(Bars),
    Solid,
    Place(settings::Place),
    Taskbars(Taskbars),
    /// Show or hide the widget on a display's taskbar (by id).
    Display(String),
    Hooks,
    Transcripts,
    Wsl,
    HideArchived,
    GpgTimer,
    SimulateFiveHour,
    Poll(u32),
    Bubbles,
    /// Sound for a kind: 0 off, 1 to 3 built-in, 4 custom file, [`SAME_SOUND`]
    /// the "needs you" sound (the cache's).
    Sound(Kind, u8),
    Play(Kind),
    ChooseFile(Kind),
    Volume(Volume),
    /// Mute all sounds (a volume picked turns them on again).
    Mute,
    /// Snooze notifications for so many minutes (0: until 8:00), or resume them (`None`).
    Snooze(Option<i64>),
    /// Warning levels in percent (0: off).
    WarnWeekly(u8),
    WarnFiveHour(u8),
    WarnPace,
    CountdownAt(u8),
    NotifyFree,
    Fable,
    Codex,
    /// Copilot: its sessions, and its monthly limit.
    Copilot(bool, bool),
    Shows(settings::Shown),
    Language(crate::i18n::Choice),
    Forge,
    ForgeBubbles,
    /// Where merge and pull requests show: in the flyout, as bubbles, or both.
    ForgeShows {
        flyout: bool,
        bubbles: bool,
    },
    /// Take a token for a host from the clipboard, as Trayward's own.
    PasteToken(crate::forge::Forge, String),
    /// Forget Trayward's own token for a host (asks first).
    RemoveToken(crate::forge::Forge, String),
    WeekSummary,
    Away,
    AwayAfter(u32),
    AwayDone,
    AwayCache,
    /// No day has a budget of its own any more: all of them share.
    DayBudgetsAuto,
    TestPush,
    /// Forget the push setup (asks first).
    RemovePush,
    /// Forget the MQTT broker and its password (asks first).
    RemoveBroker,
    UpdateCheck,
    CheckNow,
    KeepStats,
    Mqtt,
    TestMqtt,
    /// Edit a setting in text fields.
    Edit(Form),
    /// The broker form's protocol: mqtts:// (true) or mqtt://.
    FormTls(bool),
    /// The push form's service.
    FormService(crate::push::Service),
    /// Save what's in the fields.
    SaveForm,
    /// Close the fields without saving.
    CancelForm,
    /// Fill the fields from an address on the clipboard.
    PasteForm,
    /// Open a web page.
    Open(String),
    /// Switch the system monitor as a whole on or off.
    MonitorOn,
    /// Switch a value of the system monitor (a `sysmon` bit) on or off.
    Monitor(u8),
    /// Show a value of the system monitor (a `sysmon` bit): off (`None`), as
    /// a percentage (`Some(false)`) or the other way (`Some(true)`: GB, rates).
    MonitorShow(u8, Option<bool>),
    MonitorGraphs,
}

pub struct SettingsWindow {
    pub hwnd: Option<HWND>,
    pub page: usize,
    model: Option<Model>,
    hits: Vec<Hit>,
    hover: Option<usize>,
    /// The setting being edited in text fields, if any.
    pub form: Option<Form>,
    /// The text fields on screen.
    fields: crate::edit::Fields<Field>,
    /// The descriptions cut short, and the one the mouse is on.
    tips: Vec<Rect>,
    tip: Option<usize>,
    /// Where the mouse is (DIPs).
    mouse: Option<(f32, f32)>,
    /// The open drop-down list, and where its options start in `hits`.
    select: Option<Select>,
    top: Option<usize>,
}

impl SettingsWindow {
    pub const fn new() -> SettingsWindow {
        SettingsWindow {
            hwnd: None,
            page: 0,
            model: None,
            hits: Vec::new(),
            hover: None,
            form: None,
            fields: crate::edit::Fields::new(),
            tips: Vec::new(),
            tip: None,
            mouse: None,
            select: None,
            top: None,
        }
    }

    pub fn visible(&self) -> bool {
        // SAFETY: plain query on our own window.
        self.hwnd.is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool())
    }

    /// Window size for a client area of WIDTH × HEIGHT DIPs at `dpi`.
    fn window_size(dpi: u32) -> (i32, i32) {
        frame::outer_size(WIDTH, HEIGHT, dpi, STYLE)
    }

    /// The language changed: the title follows it.
    pub fn retitle(&self) {
        if let Some(hwnd) = self.hwnd {
            // SAFETY: our own window; the title is copied.
            let _ = unsafe {
                windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(
                    hwnd,
                    &windows::core::HSTRING::from(t("Trayward Settings")),
                )
            };
        }
    }

    /// Opens the window (or brings it to the front), centred on the monitor of `anchor`.
    pub fn open(&mut self, model: Model, anchor: RECT, dpi: u32) {
        if self.hwnd.is_none() {
            // SAFETY: plain window creation with a registered class.
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    CLASS,
                    &windows::core::HSTRING::from(t("Trayward Settings")),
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
        // SAFETY: our own window; the title is copied. Set again: the language may have changed.
        let _ = unsafe {
            windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(
                hwnd,
                &windows::core::HSTRING::from(t("Trayward Settings")),
            )
        };
        let was_visible = self.visible();
        self.set_model(model);
        // SAFETY: Win32 calls on our own window.
        unsafe {
            if !was_visible {
                let (w, h) = Self::window_size(dpi);
                let (x, y) = frame::centred(&frame::work_area(&anchor), w, h);
                let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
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
        self.form = None;
        self.select = None;
        self.fields.clear();
    }

    /// Shows new values, repainting only when something changed.
    pub fn set_model(&mut self, model: Model) {
        let Some(hwnd) = self.hwnd else { return };
        if self.model.as_ref() == Some(&model) {
            return;
        }
        // Its extension was switched off: the Extensions page, where that happened.
        if !page_shown(self.page, &model.prefs) {
            self.page = page::EXTENSIONS;
        }
        frame::set_dark(hwnd, model.dark);
        self.model = Some(model);
        self.relayout();
    }

    pub fn set_page(&mut self, page: usize) {
        if page < PAGES.len() && page != self.page {
            self.page = page;
            self.hover = None;
            // A form or a list doesn't follow to another page.
            self.form = None;
            self.select = None;
            self.relayout();
        }
    }

    /// Opens a setting's text fields (or another protocol in the broker's), or
    /// closes them.
    pub fn set_form(&mut self, form: Option<Form>) {
        if form != self.form {
            self.form = form;
            self.hover = None;
            self.relayout();
        }
    }

    /// After a change of scaling (another display): the text fields follow.
    pub fn rescale(&mut self) {
        self.relayout();
    }

    /// Lays the page out again: its clickable areas and its text fields.
    fn relayout(&mut self) {
        let (Some(hwnd), Some(m)) = (self.hwnd, &self.model) else { return };
        let drawn = render(None, m, self.page, None, self.form, self.select, None).unwrap_or_default();
        self.hits = drawn.hits;
        self.top = drawn.top;
        self.tips = drawn.tips;
        self.tip = self.mouse.and_then(|m| self.tips.iter().position(|r| inside(*r, m)));
        // The areas may have moved (a page shown or hidden in the sidebar): what's
        // under the pointer now, not the index it had before.
        self.hover = self.mouse.and_then(|(x, y)| self.find_at(x, y));
        let s = scale_of(hwnd);
        let wanted: Vec<_> = drawn
            .fields
            .into_iter()
            .map(|f| {
                let (x, y, w, h) = f.rect;
                crate::edit::Want { rect: (x * s, y * s, w * s, h * s), ..f }
            })
            .collect();
        let pal = theme::palette(m.dark);
        crate::edit::set_colors(pal.text, pal.window);
        if let Some(first) = self.fields.sync(hwnd, &wanted, (13.0 * s).round() as i32, m.dark) {
            crate::edit::focus(first);
        }
        self.invalidate();
    }

    /// What's typed into a field (empty when it isn't shown).
    pub fn field_text(&self, field: Field) -> String {
        self.fields.text(field).unwrap_or_default()
    }

    /// Puts text into the fields (from a pasted address).
    pub fn fill(&self, values: &[(Field, String)]) {
        for (field, text) in values {
            self.fields.set_text(*field, text);
        }
    }

    fn invalidate(&self) {
        if let Some(hwnd) = self.hwnd {
            // SAFETY: our own window.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
        }
    }

    fn find(&self, x: i32, y: i32) -> Option<usize> {
        let s = scale_of(self.hwnd?);
        self.find_at(x as f32 / s, y as f32 / s)
    }

    /// The same at (`x`, `y`) in DIPs.
    fn find_at(&self, x: f32, y: f32) -> Option<usize> {
        match self.top {
            // An open list: only its options.
            Some(top) => crate::hits::find(self.hits.get(top..).unwrap_or_default(), x, y).map(|i| top + i),
            None => crate::hits::find(&self.hits, x, y),
        }
    }

    /// Opens a drop-down list, or closes the open one.
    fn set_select(&mut self, select: Option<Select>) {
        if select != self.select {
            self.select = select;
            self.hover = None;
            self.relayout();
        }
    }

    /// Closes the open drop-down list; false when none was open.
    pub fn close_select(&mut self) -> bool {
        let open = self.select.is_some();
        self.set_select(None);
        open
    }

    pub fn set_mouse(&mut self, pos: Option<(i32, i32)>) {
        let hover = pos.and_then(|(x, y)| self.find(x, y));
        let s = self.hwnd.map_or(1.0, scale_of);
        self.mouse = pos.map(|(x, y)| (x as f32 / s, y as f32 / s));
        let tip = self.mouse.and_then(|m| self.tips.iter().position(|r| inside(*r, m)));
        if hover != self.hover || tip != self.tip {
            self.hover = hover;
            self.tip = tip;
            self.invalidate();
        }
    }

    pub fn hovering(&self) -> bool {
        self.hover.is_some()
    }

    /// What a click at (`x`, `y`) does. A click on a drop-down list opens it;
    /// while it's open, any click closes it, and one on an option picks it.
    pub fn click(&mut self, x: i32, y: i32) -> Option<Action> {
        let action = self.find(x, y).map(|i| self.hits[i].action.clone());
        if self.close_select() {
            return action;
        }
        if let Some(Action::Select(select)) = action {
            self.set_select(Some(select));
            return None;
        }
        action
    }

    pub fn model(&self) -> Option<&Model> {
        self.model.as_ref()
    }

    /// Handles WM_PAINT.
    pub fn paint(&self, hwnd: HWND) {
        let Some(m) = &self.model else {
            frame::paint_nothing(hwnd);
            return;
        };
        frame::paint(hwnd, scale_of(hwnd), theme::palette(m.dark).window, |c| {
            let _ = render(Some(c), m, self.page, self.hover, self.form, self.select, self.mouse);
        });
    }
}

/// Asks for a WAV file with the standard Open dialog. Modal: run it outside
/// event handling.
pub fn pick_wav(owner: HWND) -> Option<String> {
    use windows::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let mut buf = [0u16; 1024];
    // The filter is "name\0pattern\0\0"; both in the app's language.
    let filter: Vec<u16> = format!("{}\0*.wav\0\0", t("Sounds (*.wav)")).encode_utf16().collect();
    let title: Vec<u16> = t("Choose a sound").encode_utf16().chain(Some(0)).collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    // SAFETY: the struct points at `buf`, which outlives the modal call.
    if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(buf.get(..len).unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Settings with everything that adds a card: Codex on, chosen displays.
    pub(super) fn model() -> Model {
        Model {
            dark: true,
            prefs: Prefs {
                forge: true,
                away: true,
                mailbox: true,
                own_extensions: true,
                extensions_on: vec!["ext-0".into()],
                push: crate::push::Config::from_address("https://ntfy.sh/my-phone"),
                mqtt: true,
                mqtt_broker: Some("mqtt://ha@homeassistant.local:1883".into()),
                // On: the page with all its cards.
                monitor: crate::settings::Monitor { on: true, ..Prefs::defaults().monitor },
                ..Prefs::defaults()
            },
            interval: 120,
            bars: Bars::Auto,
            solid: false,
            place: settings::Place::Tray,
            widgets_button: false,
            fit: None,
            exe_dir: r"C:\Users\you\AppData\Local\Programs\Trayward".into(),
            taskbars: Taskbars::Chosen,
            chosen: vec!["a".into()],
            displays: vec![
                ("a".into(), "DELL U2723QE".into(), "Main display · 3840 × 2160".into()),
                ("b".into(), "LG 27GP850".into(), "Right of the main display · 2560 × 1440".into()),
            ],
            more_monitors: true,
            fable_found: true,
            claude_found: true,
            codex_found: false,
            copilot_found: false,
            copilot_error: Some("gh: program not found".into()),
            forge_tools: Default::default(),
            forge_note: None,
            gpg_check: None,
            tracking: tracking::State::Outdated,
            elevated: false,
            autostart: true,
            push_status: Some(Status::bad("Not sent: The server answered 404")),
            update: Some(crate::update::Release { version: "0.12.0".into(), url: "https://example.com".into() }),
            mqtt_line: Some(Status::bad("Not connected: wrong user name or password")),
            mqtt_password_set: true,
            update_status: Status::new(Tone::Good, "Up to date"),
            mailbox_folder: MailboxFolder::Found { path: r"C:\work\.claude-mailbox".into(), set: false },
            mailbox_note: None,
            mailbox_inboxes: (0..9)
                .map(|i| InboxRow {
                    name: format!("project-number-{i}"),
                    unread: i,
                    waiting: (i > 0).then(|| "14h".into()),
                    done: 26,
                    last_done: Some("2h".into()),
                    session: i % 2 == 0,
                })
                .collect(),
            // As many files as are read, one of them wrong, and more not read.
            snoozed_until: None,
            // A week 46 % used, a day and a bit before the reset.
            week_plan: Some(crate::forecast::plan(&[], 46.0, 1_800_000_000 + 30 * 3600, 1_800_000_000)),
            extensions: crate::extensions::Snapshot {
                dir: Some(r"C:\Users\someone\AppData\Local\Trayward\extensions".into()),
                files: (0..crate::extensions::MAX_FILES)
                    .map(|i| crate::extensions::File {
                        name: format!("extension-{i}.json"),
                        read: if i == 3 {
                            Err(r#""tooltip" row 2: "value" must be a time like 2026-11-18T23:00:00+01:00"#.into())
                        } else {
                            crate::extensions::parse(
                                &format!(
                                    r#"{{"version":1,"id":"ext-{i}","label":"Extension {i}","description":"Nightly backup of the NAS"}}"#
                                ),
                                0,
                            )
                        },
                    })
                    .collect(),
                more: 2,
            },
        }
    }

    /// The widget on the Widgets button without the bars, the network and the disk.
    pub(super) fn short() -> Option<crate::widget::Fit> {
        let values = vec!["↑", "↓", "R", "W"];
        Some(crate::widget::Fit { room: 180, full: 262, bars: true, values, slim: false })
    }

    /// Without its window (never opened), the settings window keeps its state but
    /// shows, finds and clicks nothing.
    #[test]
    fn without_a_window_nothing_is_shown() {
        let mut w = SettingsWindow::new();
        assert!(!w.visible() && !w.hovering());
        w.retitle();
        // The model is only taken for a window that shows it.
        w.set_model(model());
        assert!(w.model().is_none());
        w.set_page(page::ABOUT);
        assert_eq!(w.page, page::ABOUT);
        w.set_page(PAGES.len());
        assert_eq!(w.page, page::ABOUT);
        w.set_form(Some(Form::Broker { tls: false }));
        w.set_form(Some(Form::Broker { tls: false }));
        assert_eq!(w.form, Some(Form::Broker { tls: false }));
        // No fields on screen: nothing typed, nothing to fill.
        assert_eq!(w.field_text(Field::MqttHost), "");
        w.fill(&[(Field::MqttHost, "homeassistant.local".into())]);
        assert_eq!(w.field_text(Field::MqttHost), "");
        // The mouse over a description cut short: its tip, but no hit.
        w.tips = vec![(10.0, 10.0, 50.0, 20.0)];
        w.set_mouse(Some((20, 15)));
        w.set_mouse(Some((21, 15)));
        assert_eq!((w.tip, w.hover), (Some(0), None));
        w.set_mouse(None);
        assert_eq!(w.tip, None);
        assert_eq!(w.click(20, 15), None);
        // An open list closes on any click.
        w.select = Some(Select::Language);
        assert_eq!(w.click(20, 15), None);
        assert!(w.select.is_none());
        assert!(!w.close_select());
        w.set_select(Some(Select::Language));
        assert!(w.close_select());
        w.close();
        assert_eq!((w.form, w.select, w.hover), (None, None, None));
    }

    #[test]
    fn the_window_is_as_big_as_its_client_area_and_frame() {
        let (w, h) = SettingsWindow::window_size(96);
        assert!(w >= WIDTH as i32 && h > HEIGHT as i32, "{w} × {h}");
        let (w2, h2) = SettingsWindow::window_size(144);
        assert!(w2 >= (WIDTH * 1.5) as i32 && h2 > h, "{w2} × {h2}");
        // A window that isn't there: its scale is 1.
        assert_eq!(scale_of(HWND::default()), 1.0);
    }

    /// On a window that can't be shown: painted with nothing to show, then with its
    /// settings, dark and light.
    #[test]
    fn paints_its_window_without_showing_it() {
        let window = crate::frame::testing::hidden();
        let mut w = SettingsWindow::new();
        w.hwnd = Some(window.0);
        w.paint(window.0);
        w.set_model(model());
        w.paint(window.0);
        w.set_model(Model { dark: false, ..model() });
        assert_eq!(w.model().map(|m| m.dark), Some(false));
        w.paint(window.0);
        assert!(!w.visible());
    }
}
