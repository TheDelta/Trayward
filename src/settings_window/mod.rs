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
mod web;
mod welcome;

pub use status::{Status, Tone};

use crate::a11y;
use crate::frame::{self, scale_of};
use crate::hits::{self, Step};
use crate::i18n::t;
use crate::provider::Provider;
use crate::settings::{self, Bars, Prefs, Taskbars, Volume};
use crate::sound::Kind;
use crate::theme;
use crate::tracking;
use layout::{Hit, Rect, inside};
#[cfg(test)]
use pages::render;
use pages::render_at;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, IsWindowVisible, KillTimer, SW_HIDE, SW_SHOWNORMAL, SetForegroundWindow, SetTimer, ShowWindow,
    WINDOW_EX_STYLE, WINDOW_STYLE, WS_CAPTION, WS_CLIPCHILDREN, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
};
use windows::core::{PCWSTR, w};

pub const CLASS: PCWSTR = w!("Trayward.Settings");

const WIDTH: f32 = 700.0;
/// The client area's height on a display with room for it; a page that's longer scrolls.
const HEIGHT: f32 = 660.0;
/// The least it gets on a low display: the sidebar and the Welcome page still fit.
const MIN_HEIGHT: f32 = 500.0;
/// Timer that animates scrolling.
pub const SCROLL_TIMER: usize = 1;
/// One mouse-wheel notch.
const WHEEL_STEP: f32 = 72.0;
/// The strip at the right edge where the scrollbar takes the mouse.
const SCROLLBAR_W: f32 = 14.0;

thread_local! {
    /// How high the window's client area is (DIPs): less than [`HEIGHT`] on a low display. Only the
    /// UI thread has the window.
    static VIEW_H: std::cell::Cell<f32> = const { std::cell::Cell::new(HEIGHT) };
}

fn view_h() -> f32 {
    VIEW_H.get()
}

/// The scrollbar's thumb (top, height) for a page `content_h` high scrolled by `scroll`; none when
/// all of it shows.
fn thumb(content_h: f32, scroll: f32) -> Option<(f32, f32)> {
    let view = view_h();
    if content_h <= view {
        return None;
    }
    let track = view - 16.0;
    let h = (track * view / content_h).max(40.0);
    Some((8.0 + (track - h) * (scroll / (content_h - view)).clamp(0.0, 1.0), h))
}
const NAV_W: f32 = 190.0;
const PAD: f32 = 24.0;
const CARD_H: f32 = 66.0;
const GAP: f32 = 6.0;

// Clip children: the text fields are child windows over what's drawn.
const STYLE: WINDOW_STYLE =
    WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0);

/// Pages: name and Segoe Fluent Icons glyph.
pub const PAGES: [(&str, char); 15] = [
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
    ("Web companion", '\u{E701}'),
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
    pub const WEB: usize = 12;
    pub const OWN_EXTENSIONS: usize = 13;
    pub const ABOUT: usize = 14;
    /// The Welcome page, on the first start: not in [`PAGES`](super::PAGES), so the
    /// sidebar never lists it (General → Welcome shows it again).
    pub const WELCOME: usize = 100;
}

/// Whether `page` is one the window can show: one of [`PAGES`], or the Welcome page.
fn is_page(page: usize) -> bool {
    page < PAGES.len() || page == page::WELCOME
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
        page::WEB => p.web_companion,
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
    /// The log file's path (the demo's is made up); none when no folder for it can be written to.
    pub log_file: Option<String>,
    /// The plan has a limit of its own for Fable (the usage endpoint reports one).
    pub fable_found: bool,
    /// Claude Code is used on this PC (its folder exists).
    pub claude_found: bool,
    /// Codex is used on this PC (its folder exists).
    pub codex_found: bool,
    /// Copilot's agent is used on this PC (its folder exists).
    pub copilot_found: bool,
    /// The agents whose folders are on this PC, for the Welcome page; none while they're
    /// looked for.
    pub agents: Option<Agents>,
    /// Why Copilot's limit couldn't be read, if so.
    pub copilot_error: Option<String>,
    /// Why Codex gave no limits when asked.
    pub codex_error: Option<String>,
    /// How `glab` and `gh` stand: found, and (while merge and pull requests are on) logged in.
    pub forge_tools: crate::forge::Tools,
    /// What happened to a token just pasted or removed: the host, and what to say.
    pub forge_note: Option<(String, Status)>,
    /// How the GPG key timer's setup stands (none until it was looked at).
    pub gpg_check: Option<crate::gpg::Check>,
    pub tracking: tracking::State,
    pub codex_hooks: tracking::codex::Hooks,
    /// Trayward runs as administrator: hooks of sessions that don't can't reach it.
    pub elevated: bool,
    pub autostart: bool,
    /// The folder of the Trayward that starts with Windows, when that's another copy than this one.
    pub installed_dir: Option<String>,
    /// How the last test push went, or why a paste didn't take.
    pub push_status: Option<Status>,
    /// The broker and whether it's connected, or why a paste didn't take.
    pub mqtt_line: Option<Status>,
    /// A broker password is saved.
    pub mqtt_password_set: bool,
    /// A newer release, if there is one.
    pub update: Option<crate::update::Release>,
    /// That release isn't skipped: About gets its dot in the sidebar.
    pub update_new: bool,
    /// What the update check says: "Up to date", "Checking…", an error.
    pub update_status: Status,
    /// Trayward can install it itself; or why this copy can't, when there's something to say.
    pub update_offered: bool,
    pub update_why_not: Option<String>,
    /// How the mailbox's folder stands.
    pub mailbox_folder: trayward_core::mailbox::Folder,
    /// The angle of the turning arrow while the folder is looked for.
    pub mailbox_spin: u16,
    /// Why a pasted mailbox folder wasn't taken, if so.
    pub mailbox_note: Option<String>,
    /// The mailbox's inboxes.
    pub mailbox_inboxes: Vec<InboxRow>,
    /// The user's own extensions' files.
    pub extensions: crate::extensions::Snapshot,
    /// How the add-on `trayward-ci` stands.
    pub ci_addon: trayward_core::addon::State,
    /// Notifications are snoozed until then (unix seconds).
    pub snoozed_until: Option<i64>,
    /// Whose limits the Limits page shows.
    pub limits_of: Provider,
    /// That agent's plan for this week, for the daily budget's card.
    pub week_plan: Option<crate::forecast::Plan>,
    /// The web companion: how it stands, the paired devices (the demo's made up).
    pub web: Web,
}

/// The agents whose folders are on this PC (the core's).
pub use crate::welcome::Agents;

/// The web companion's page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Web {
    pub state: crate::web::companion::State,
    /// The paired devices, the newest first.
    pub devices: Vec<DeviceRow>,
    /// Why the port or PIN typed wasn't taken, if so.
    pub note: Option<String>,
    /// A PIN is set for sending text (its form says whether to change or set one).
    pub pin_set: bool,
    /// What phones did and tried, the newest first.
    pub activity: Vec<ActivityRow>,
}

/// An entry of the web companion's activity log, as the settings list it (the core's).
pub use trayward_core::web::activity::Row as ActivityRow;

/// A paired device, as the settings list it.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceRow {
    pub id: String,
    pub name: String,
    /// When it was paired (a date) and last seen (how long ago, e.g. "3m").
    pub paired: String,
    pub seen: String,
    /// It may send text, and when it last did ("sent 4m ago").
    pub may_send: bool,
    pub sent: Option<String>,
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

/// One inbox of the mailbox, as the settings list it (the core's).
pub use trayward_core::mailbox::InboxRow;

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
    /// The web companion's port.
    WebPort,
    /// The PIN phones send before they send text.
    WebPin,
}

/// A drop-down list of the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Select {
    Language,
    /// How much is logged.
    Log,
    /// The sound for a kind of notification.
    Sound(Kind),
    /// A push service's priority for a kind of push (ntfy's, Gotify's).
    Priority(crate::push::Service, settings::Away),
    /// The values of the shown extension's option, by its place in the list.
    ExtensionOption(usize),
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
    /// The days' own budgets, of this agent's week.
    DayBudgets(Provider),
    /// The web companion's port.
    WebPort,
    /// The PIN phones send before they send text.
    WebPin,
    /// The web companion's activity log, in place of its page's cards: this page of it (0:
    /// the newest entries).
    WebActivity(usize),
    /// The paired devices from this page of their list on (0: the newest), in their card: the
    /// page stays short, and every phone needs its Remove and its right to send.
    WebDevices(usize),
    /// The options of one of the user's own extensions (its [`key`](crate::extensions::Extension::key)),
    /// in place of its page's cards.
    ExtensionOptions(u64),
}

/// An action that forgets something saved: its button is red.
fn destructive(action: &Action) -> bool {
    matches!(
        action,
        Action::RemovePush
            | Action::RemoveBroker
            | Action::RemoveToken(..)
            | Action::RemoveDevice(_)
            | Action::RemoveAllDevices
            | Action::RenewCertificate
            | Action::ForgetWeb
            | Action::ClearActivity
    )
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
    /// Trayward runs the add-on `trayward-ci`.
    CiAddon,
    /// The live view of a session.
    LiveView,
    /// One of them, by its id.
    Extension(String),
    /// What's picked for an option: the extension's id, the option's, and the pick.
    PickOption(String, String, crate::extensions::options::Pick),
    /// Open their folder.
    ExtensionsFolder,
    /// Show trayward.exe in its folder (About → Location).
    ShowExe,
    /// The same for the copy that starts with Windows, and to end this one and start that.
    ShowInstalled,
    SwitchCopy,
    PasteMailbox,
    FindMailbox,
    /// Display mode: slim or normal.
    Slim(bool),
    /// How long each limit is shown when they take turns (0: no turns).
    TurnSecs(u8),
    /// Whose limits the Limits page shows; the settings below are each agent's own.
    LimitsOf(Provider),
    DailyBudget(Provider, crate::forecast::Budget),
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
    /// Whose 5-hour limit is simulated.
    SimulateFiveHour {
        claude: bool,
        codex: bool,
    },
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
    WarnWeekly(Provider, u8),
    WarnFiveHour(Provider, u8),
    WarnPace(Provider),
    CountdownAt(u8),
    NotifyFree(Provider),
    Fable,
    Claude,
    Codex,
    CodexAsk,
    CodexHooks,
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
    AwayReply,
    /// A push service's priority for a kind of push: ntfy 1 to 5, Gotify 0 to 10, or `None`
    /// (Default: none sent, the service's own).
    Priority(crate::push::Service, settings::Away, Option<u8>),
    /// No day has a budget of its own any more: all of them share.
    DayBudgetsAuto(Provider),
    TestPush,
    /// Forget the push setup (asks first).
    RemovePush,
    /// Forget the MQTT broker and its password (asks first).
    RemoveBroker,
    UpdateCheck,
    /// Check for updates, and install them.
    Updates {
        check: bool,
        install: bool,
    },
    CheckNow,
    UpdateNow,
    LogLevel(crate::log::Level),
    /// Show the log file (About → Log).
    OpenLog,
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
    /// Switch the web companion on (asks first) or off.
    WebCompanion,
    /// Open the pairing window.
    PairPhone,
    /// Remove a paired device (by its id), or all of them (asks first).
    RemoveDevice(String),
    RemoveAllDevices,
    /// A new certificate: every phone has to trust it again (asks first).
    RenewCertificate,
    /// Remove every device, the certificate and its keys, and switch off (asks first).
    ForgetWeb,
    /// Show the web companion's activity log, at this page of it.
    ShowActivity(usize),
    /// Show this page of the paired devices' list.
    ShowDevices(usize),
    /// Forget the web companion's activity log (asks first).
    ClearActivity,
    /// Text that's only shown (an entry of that log, the Welcome page's words): nothing to
    /// click (`Kind::Info`), there for screen readers.
    Entry,
    /// Switch sending text from phones on (asks first; a PIN first) or off.
    WebSend(bool),
    /// Let a paired device (by its id) send text (asks first), or no longer.
    MaySend(String, bool),
    /// Switch answering a session's dialogs from phones on (asks first) or off.
    WebAnswer(bool),
    /// Show the Welcome page again (General → Welcome).
    ShowWelcome,
    /// Done with the Welcome page: close the window.
    WelcomeDone,
    /// Done with the Welcome page: on to the General page.
    AllSettings,
}

/// A place the Tab key stops at: a drawn area (by its index in the hits), or a text field.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stop {
    Hit(usize),
    Field(Field),
}

/// The settings' Tab order: the areas in layout order, each text field at its
/// place among them (`fields`: before which hit). With a list open (its options
/// from `top`), only its options. With `tab`, of the sidebar's pages only the
/// one shown, so Tab goes from it into the page; Up and Down go through them all, and pass the
/// text fields by.
fn stops(hits: &[Hit], fields: &[(usize, Field)], top: Option<usize>, page: usize, tab: bool) -> Vec<Stop> {
    if let Some(top) = top {
        return (top..hits.len()).map(Stop::Hit).collect();
    }
    let mut out = Vec::new();
    for i in 0..=hits.len() {
        out.extend(fields.iter().filter(|(at, _)| tab && *at == i).map(|(_, id)| Stop::Field(*id)));
        let other_page = |h: &Hit| matches!(h.action, Action::Page(p) if p != page);
        // What only shows something (a log's entry): the keyboard passes it by.
        if hits.get(i).is_some_and(|h| !(tab && other_page(h)) && h.desc.kind != hits::Kind::Info) {
            out.push(Stop::Hit(i));
        }
    }
    out
}

pub struct SettingsWindow {
    pub hwnd: Option<HWND>,
    pub page: usize,
    model: Option<Model>,
    hits: Vec<Hit>,
    hover: Option<usize>,
    /// The keyboard's focus: an index into `hits`, like `hover`; none while a
    /// text field has it.
    focus: Option<usize>,
    /// The keyboard was used (the focus ring shows) since the last click.
    keyboard: bool,
    /// What the mouse button went down on (`Some(None)`: on nothing), until it goes up.
    pressed: Option<Option<Action>>,
    /// Where each text field comes in the Tab order: before the hit at this index.
    field_at: Vec<(usize, Field)>,
    /// The open drop-down list's chosen option.
    chosen: Option<usize>,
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
    /// How far the page is scrolled, and where smooth scrolling is heading.
    scroll: f32,
    target: f32,
    /// How high the whole page is.
    content_h: f32,
    /// The scrollbar's thumb is held: how far from its top.
    drag: Option<f32>,
    /// Where the text fields are, to bring the focused one into view.
    field_areas: Vec<(Field, Rect)>,
}

impl SettingsWindow {
    pub const fn new() -> SettingsWindow {
        SettingsWindow {
            hwnd: None,
            page: 0,
            model: None,
            hits: Vec::new(),
            hover: None,
            focus: None,
            keyboard: false,
            pressed: None,
            field_at: Vec::new(),
            chosen: None,
            form: None,
            fields: crate::edit::Fields::new(),
            tips: Vec::new(),
            tip: None,
            mouse: None,
            select: None,
            top: None,
            scroll: 0.0,
            target: 0.0,
            content_h: 0.0,
            drag: None,
            field_areas: Vec::new(),
        }
    }

    pub fn visible(&self) -> bool {
        // SAFETY: plain query on our own window.
        self.hwnd.is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool())
    }

    /// Window size for a client area of WIDTH × HEIGHT DIPs at `dpi`, lower (to MIN_HEIGHT) where
    /// the display has only `max_h` pixels; notes how high the client area is then.
    fn window_size(dpi: u32, max_h: i32) -> (i32, i32) {
        let (w, full) = frame::outer_size(WIDTH, HEIGHT, dpi, STYLE);
        // What's too much goes off the client area: the title bar and borders stay.
        let over = (full - max_h).max(0) as f32 / frame::scale(dpi);
        let view = (HEIGHT - over).floor().clamp(MIN_HEIGHT, HEIGHT);
        VIEW_H.set(view);
        (w, if view < HEIGHT { frame::outer_size(WIDTH, view, dpi, STYLE).1 } else { full })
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
        if !was_visible {
            (self.focus, self.keyboard) = (None, false);
            (self.scroll, self.target, self.drag) = (0.0, 0.0, None);
        }
        self.set_model(model);
        // SAFETY: Win32 calls on our own window.
        unsafe {
            if !was_visible {
                let work = frame::work_area(&anchor);
                let (w, h) = Self::window_size(dpi, work.bottom - work.top);
                let (x, y) = frame::centred(&work, w, h);
                frame::place(hwnd, (x, y), (w, h));
                // For the height and scale it has now.
                self.relayout();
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
        (self.focus, self.keyboard) = (None, false);
        self.form = None;
        self.select = None;
        self.fields.clear();
        // The Welcome page shows once (or when asked for): the next time, the settings.
        if self.page == page::WELCOME {
            self.page = page::GENERAL;
        }
        // Laid out again without the list or the form: opening the window with the same
        // model lays out nothing, and their areas would be left (a list's options taking
        // every click).
        (self.top, self.chosen) = (None, None);
        self.relayout();
    }

    /// Shows new values, repainting only when something changed.
    pub fn set_model(&mut self, model: Model) {
        let Some(hwnd) = self.hwnd else { return };
        if self.model.as_ref() == Some(&model) {
            return;
        }
        // Its extension was switched off: the Extensions page, where that happened.
        if !page_shown(self.page, &model.prefs) && self.page != page::WELCOME {
            self.page = page::EXTENSIONS;
            (self.scroll, self.target) = (0.0, 0.0);
            // Its form or list isn't there any more: Escape would only close it, unseen.
            (self.form, self.select) = (None, None);
        }
        frame::set_dark(hwnd, model.dark);
        self.model = Some(model);
        self.relayout();
    }

    pub fn set_page(&mut self, page: usize) {
        if is_page(page) && page != self.page {
            self.page = page;
            self.hover = None;
            (self.scroll, self.target) = (0.0, 0.0);
            // A form or a list doesn't follow to another page.
            self.form = None;
            self.select = None;
            self.relayout();
            // The focus on the page's entry in the sidebar: Tab goes on into the page,
            // Up and Down to the other pages.
            self.focus = self.hits.iter().position(|h| h.action == Action::Page(page));
        }
    }

    /// Opens a setting's text fields (or another protocol in the broker's), or
    /// closes them.
    pub fn set_form(&mut self, form: Option<Form>) {
        if form != self.form {
            let was = self.form;
            self.form = form;
            self.hover = None;
            self.relayout();
            // Closed: the focus back on its Edit button.
            if let (None, Some(was)) = (form, was) {
                let same = |f: &Form| std::mem::discriminant(f) == std::mem::discriminant(&was);
                let edit = self.hits.iter().position(|h| matches!(&h.action, Action::Edit(f) if same(f)));
                self.focus = edit.or(self.focus);
                self.reveal_focus();
            }
            // Opened: all of it in view, down to its Save button.
            let save = self.hits.iter().find(|h| h.action == Action::SaveForm).map(|h| (h.y, h.h));
            if let (Some(_), Some((y, h))) = (form, save) {
                self.reveal(y, h);
            }
        }
    }

    /// After a change of scaling (another display): the text fields follow.
    pub fn rescale(&mut self) {
        self.relayout();
    }

    /// Lays the page out again: its clickable areas and its text fields.
    fn relayout(&mut self) {
        let (Some(hwnd), Some(m)) = (self.hwnd, &self.model) else { return };
        let lay = |scroll: f32| {
            render_at(None, m, (self.page, scroll), None, self.form, self.select, None).unwrap_or_default()
        };
        let mut drawn = lay(self.scroll);
        // The page got shorter: no further down than it goes now.
        let max = (drawn.content_h - view_h()).max(0.0);
        if self.scroll > max {
            drawn = lay(max);
            self.scroll = max;
        }
        self.target = self.target.min(max);
        self.content_h = drawn.content_h;
        self.field_areas = drawn.fields.iter().map(|f| (f.id, f.rect)).collect();
        self.focus = hits::keep(&self.hits, self.focus, &drawn.hits, |_| true);
        self.hits = drawn.hits;
        self.top = drawn.top;
        self.chosen = drawn.chosen;
        self.field_at = drawn.field_at.into_iter().zip(drawn.fields.iter().map(|f| f.id)).collect();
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
        let in_field = self.fields.focused().is_some();
        if let Some(first) = self.fields.sync(hwnd, &wanted, (13.0 * s).round() as i32, m.dark) {
            crate::edit::focus(first);
            self.focus = None;
        } else if in_field && self.fields.focused().is_none() {
            // The field with the keyboard focus is gone (its form closed): the keys
            // come to the window again, or nothing would get them.
            // SAFETY: our own window, active (one of its fields had the focus).
            let _ = unsafe { SetFocus(Some(hwnd)) };
        }
        self.invalidate();
    }

    /// How far the page can be scrolled.
    fn max_scroll(&self) -> f32 {
        (self.content_h - view_h()).max(0.0)
    }

    /// Scrolls by `dy` DIPs (positive: down), gliding there.
    pub fn scroll_by(&mut self, dy: f32) {
        // An open list stays by its box.
        let to = (self.target + dy).clamp(0.0, self.max_scroll());
        if to != self.target && self.select.is_none() {
            self.target = to;
            if let Some(hwnd) = self.hwnd {
                // SAFETY: our own window; the timer calls `tick` until there.
                unsafe { SetTimer(Some(hwnd), SCROLL_TIMER, 15, None) };
            }
        }
    }

    /// One step of smooth scrolling: a third of the way, so it starts fast and settles softly.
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
        self.relayout();
    }

    /// Scrolls by mouse-wheel `delta` (120 per notch, positive: up).
    pub fn wheel(&mut self, delta: i16) {
        self.scroll_by(-f32::from(delta) / 120.0 * WHEEL_STEP);
    }

    pub fn page_height() -> f32 {
        view_h() - 80.0
    }

    /// Scrolls so that what's at `y` in the window, `h` high, shows, with a little room around it.
    fn reveal(&mut self, y: f32, h: f32) {
        let to = hits::reveal(y + self.scroll - 12.0, h + 24.0, self.target, view_h());
        self.scroll_by(to - self.target);
    }

    /// The same for the focused area (the sidebar doesn't scroll).
    fn reveal_focus(&mut self) {
        let hit = self.focus.and_then(|i| self.hits.get(i)).filter(|h| h.x >= NAV_W).map(|h| (h.y, h.h));
        if let Some((y, h)) = hit {
            self.reveal(y, h);
        }
    }

    /// The held thumb follows the mouse at `y`.
    fn drag_to(&mut self, y: f32) {
        let (Some(held), Some((_, h))) = (self.drag, thumb(self.content_h, self.scroll)) else { return };
        let room = (view_h() - 16.0 - h).max(1.0);
        self.scroll = ((y - held - 8.0) / room).clamp(0.0, 1.0) * self.max_scroll();
        self.target = self.scroll;
        self.relayout();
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
            let was = self.select;
            self.select = select;
            self.hover = None;
            self.relayout();
            // The focus goes into the list, onto its chosen option, and back onto its
            // box when it closes.
            self.focus = match (select, was) {
                (Some(_), _) => self.chosen.or(self.top),
                (None, Some(was)) => self.hits.iter().position(|h| h.action == Action::Select(was)).or(self.focus),
                (None, None) => self.focus,
            };
        }
    }

    /// Closes the open drop-down list; false when none was open.
    pub fn close_select(&mut self) -> bool {
        let open = self.select.is_some();
        self.set_select(None);
        open
    }

    pub fn set_mouse(&mut self, pos: Option<(i32, i32)>) {
        if self.drag.is_some() {
            // (Let go where this window didn't hear of it: it's no longer held.)
            // SAFETY: a plain query.
            if unsafe { GetKeyState(i32::from(VK_LBUTTON.0)) } >= 0 {
                self.drag = None;
            } else if let Some((_, y)) = pos {
                let s = self.hwnd.map_or(1.0, scale_of);
                self.drag_to(y as f32 / s);
                return;
            }
        }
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

    /// The mouse is over something to click (not over what only shows something).
    pub fn hovering(&self) -> bool {
        self.hover.and_then(|i| self.hits.get(i)).is_some_and(|h| h.desc.kind != hits::Kind::Info)
    }

    /// The mouse button went down at (`x`, `y`): a click only counts when it goes up on the same.
    /// On the scrollbar, it's held until it goes up.
    pub fn press(&mut self, x: i32, y: i32) {
        let s = self.hwnd.map_or(1.0, scale_of);
        let (dx, dy) = (x as f32 / s, y as f32 / s);
        let bar = thumb(self.content_h, self.scroll).filter(|_| dx >= WIDTH - SCROLLBAR_W && self.select.is_none());
        if let Some((top, h)) = bar {
            // Beside the thumb: it jumps there.
            let on = dy >= top && dy < top + h;
            (self.drag, self.pressed) = (Some(if on { dy - top } else { h / 2.0 }), None);
            if let Some(hwnd) = self.hwnd {
                // SAFETY: our own window; released when the button goes up.
                unsafe { SetCapture(hwnd) };
            }
            self.drag_to(dy);
            return;
        }
        self.pressed = Some(self.find(x, y).and_then(|i| self.hits.get(i)).map(|h| h.action.clone()));
    }

    /// The mouse button went up: a [`Self::click`], if it went down on the same area. A file
    /// picker over the window closes on the second press of a double click, and what comes up
    /// after it was never meant for this window.
    pub fn release(&mut self, x: i32, y: i32) -> Option<Action> {
        if self.drag.take().is_some() {
            // SAFETY: captured by `press`.
            let _ = unsafe { ReleaseCapture() };
            return None;
        }
        let on = self.find(x, y).and_then(|i| self.hits.get(i)).map(|h| h.action.clone());
        (self.pressed.take()? == on).then(|| self.click(x, y))?
    }

    /// What a click at (`x`, `y`) does. A click on a drop-down list opens it;
    /// while it's open, any click closes it, and one on an option picks it. The
    /// focus goes there, its ring away (until the keyboard is used again).
    pub fn click(&mut self, x: i32, y: i32) -> Option<Action> {
        let i = self.find(x, y);
        if self.keyboard {
            self.keyboard = false;
            self.invalidate();
        }
        if i.is_some() {
            self.focus = i;
        }
        self.click_at(i)
    }

    /// Enter or Space: what a click on the focused area does, while its ring shows.
    pub fn activate(&mut self) -> Option<Action> {
        let i = self.focus.filter(|_| self.keyboard)?;
        self.click_at(Some(i))
    }

    /// A screen reader's Invoke on the `i`th area (`key` says which it was): what a
    /// click on it does, the focus there.
    pub fn invoke(&mut self, i: usize, key: &str) -> Option<Action> {
        self.hits.get(i).filter(|h| a11y::same(&h.action, key))?;
        self.focus = Some(i);
        self.click_at(Some(i))
    }

    /// A screen reader puts the keyboard's focus on the `i`th area (`key` says which it
    /// was), as Tab would.
    pub fn focus_on(&mut self, i: usize, key: &str) {
        if !self.hits.get(i).is_some_and(|h| a11y::same(&h.action, key)) {
            return;
        }
        (self.focus, self.keyboard) = (Some(i), true);
        self.reveal_focus();
        if let (Some(hwnd), Some(_)) = (self.hwnd, self.fields.focused()) {
            // Out of a text field: the keys come to the window again.
            // SAFETY: our own window, active (its field had the focus).
            let _ = unsafe { SetFocus(Some(hwnd)) };
        }
        self.invalidate();
    }

    /// What a click on the `i`th area (or on none) does.
    fn click_at(&mut self, i: Option<usize>) -> Option<Action> {
        let action = i.and_then(|i| self.hits.get(i)).map(|h| h.action.clone());
        if self.close_select() {
            return action;
        }
        if let Some(Action::Select(select)) = action {
            self.set_select(Some(select));
            return None;
        }
        action
    }

    /// Moves the keyboard's focus to the next stop (or the one before), wrapping
    /// around: with `tab` (Tab, or Tab in a text field) through the areas and the
    /// text fields, else (Up and Down) through the areas.
    pub fn move_focus(&mut self, step: Step, tab: bool) {
        let stops = stops(&self.hits, &self.field_at, self.top, self.page, tab);
        let field = self.fields.focused();
        let at = field.map(Stop::Field).or(self.focus.map(Stop::Hit));
        let from = at.and_then(|s| stops.iter().position(|x| *x == s)).or_else(|| {
            // On an area that isn't a stop (another page's entry, reached with Up and
            // Down): on from where it is.
            let i = self.focus?;
            match step {
                Step::Next => stops.iter().rposition(|s| matches!(s, Stop::Hit(j) if *j < i)),
                Step::Back => stops.iter().position(|s| matches!(s, Stop::Hit(j) if *j > i)),
            }
        });
        let Some(to) = hits::step_by(stops.len(), from, step, |_| true).and_then(|i| stops.get(i)) else { return };
        self.keyboard = true;
        match *to {
            Stop::Hit(i) => {
                self.focus = Some(i);
                self.reveal_focus();
                if let (Some(hwnd), Some(_)) = (self.hwnd, field) {
                    // Out of a text field: the keys come to the window again.
                    // SAFETY: our own window, active (its field had the focus).
                    let _ = unsafe { SetFocus(Some(hwnd)) };
                }
            }
            Stop::Field(id) => {
                self.focus = None;
                self.fields.focus(id);
            }
        }
        self.invalidate();
    }

    /// A text field got the keyboard focus (clicked into, or reached with Tab):
    /// no area has it now.
    pub fn field_focused(&mut self) {
        let id = self.fields.focused();
        if let Some((_, (_, y, _, h))) = self.field_areas.iter().find(|(f, _)| Some(*f) == id).copied() {
            self.reveal(y, h);
        }
        if self.focus.take().is_some() && self.keyboard {
            self.invalidate();
        }
    }

    /// Enter or Escape in a text field: the keyboard is in use, so the focus ring
    /// shows where the focus goes next (the form's Edit button, when it closes).
    pub fn keys_used(&mut self) {
        self.keyboard = true;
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
        let pal = theme::palette(m.dark);
        let focus = self.focus.filter(|_| self.keyboard);
        frame::paint(hwnd, scale_of(hwnd), pal.window, |c| {
            let page = (self.page, self.scroll);
            if let Ok(drawn) = render_at(Some(c), m, page, self.hover, self.form, self.select, self.mouse) {
                ring(c, &pal, &drawn.hits, focus);
            }
        });
        a11y::publish(hwnd, || nodes(&self.hits, self.top, scale_of(hwnd)), self.focus);
    }
}

/// What screen readers see of the window, its areas `hits` at `scale` pixels per DIP. With a
/// list open (its options from `top`), only its options show: they lie over the others.
fn nodes(hits: &[Hit], top: Option<usize>, scale: f32) -> Vec<a11y::Node> {
    let mut nodes = a11y::nodes(hits, scale, |_| 0.0, view_h());
    nodes.iter_mut().take(top.unwrap_or(0)).for_each(|n| n.hidden = true);
    nodes
}

/// The keyboard focus's ring around the `focus`th of `hits`, over what's drawn.
fn ring(c: &crate::gfx::Canvas, pal: &theme::Palette, hits: &[Hit], focus: Option<usize>) {
    if let Some(hit) = focus.and_then(|i| hits.get(i)) {
        frame::focus_ring(c, hit, pal.text);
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
                web_companion: true,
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
            log_file: Some(r"C:\Users\you\AppData\Local\Programs\Trayward\trayward.log".into()),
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
            agents: Some(Agents { claude: true, codex: false, copilot: false }),
            copilot_error: Some("gh: program not found".into()),
            codex_error: None,
            forge_tools: Default::default(),
            forge_note: None,
            gpg_check: None,
            tracking: tracking::State::Outdated,
            codex_hooks: tracking::codex::Hooks::default(),
            elevated: false,
            autostart: true,
            installed_dir: None,
            push_status: Some(Status::bad("Not sent: The server answered 404")),
            update: Some(crate::update::Release { version: "0.12.0".into(), url: "https://example.com".into() }),
            mqtt_line: Some(Status::bad("Not connected: wrong user name or password")),
            mqtt_password_set: true,
            update_new: true,
            update_status: Status::new(Tone::Info, "Version 0.12.0 is out"),
            update_offered: true,
            update_why_not: None,
            mailbox_folder: trayward_core::mailbox::Folder::Found { path: r"C:\work\.claude-mailbox".into(), set: false },
            mailbox_spin: 0,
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
            limits_of: Provider::Claude,
            // A week 46 % used, a day and a bit before the reset.
            week_plan: Some(crate::forecast::plan(&[], 46.0, 1_800_000_000 + 30 * 3600, 1_800_000_000)),
            // Listening, with more devices than the page lists.
            web: Web {
                state: crate::web_companion::demo_state(47832),
                devices: (0..5)
                    .map(|i| DeviceRow {
                        id: format!("d{i}"),
                        name: format!("Pixel 9 Pro number {i}"),
                        paired: "12 Nov".into(),
                        seen: "seen 4m ago".into(),
                        may_send: i == 0,
                        sent: (i == 0).then(|| "sent 2m ago".into()),
                    })
                    .collect(),
                note: None,
                pin_set: true,
                // More entries than a page of the log lists.
                activity: trayward_core::web::activity::rows(
                    &trayward_core::web::activity::demo(1_800_000_000_000),
                    1_800_000_000_000,
                )
                .into_iter()
                .cycle()
                .take(23)
                .collect(),
            },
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
            ci_addon: trayward_core::addon::State::Running,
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
        // The Welcome page, outside the sidebar's pages; closing leaves it, so the next
        // Settings opens the settings.
        w.set_page(page::WELCOME);
        assert_eq!(w.page, page::WELCOME);
        w.close();
        assert_eq!(w.page, page::GENERAL);
        w.set_page(page::ABOUT);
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
        // Closed with a list open: its options are gone too.
        (w.select, w.top, w.chosen) = (Some(Select::Language), Some(1), Some(2));
        w.close();
        assert_eq!((w.form, w.select, w.hover), (None, None, None));
        assert_eq!((w.top, w.chosen), (None, None));
    }

    #[test]
    fn tab_goes_through_the_areas_and_the_text_fields_in_their_order() {
        let m = model();
        // Every form's fields have their place in the order.
        let forms = [
            (page::MQTT, Form::Broker { tls: false }),
            (page::AWAY, Form::Push { service: crate::push::Service::Ntfy }),
            (page::AWAY, Form::AwayMinutes),
            (page::LIMITS, Form::DayBudgets(Provider::Claude)),
            (page::WEB, Form::WebPort),
            (page::WEB, Form::WebPin),
        ];
        for (page, form) in forms {
            let drawn = render(None, &m, page, None, Some(form), None, None).unwrap();
            assert!(!drawn.fields.is_empty(), "{form:?}");
            assert_eq!(drawn.field_at.len(), drawn.fields.len(), "{form:?}");
        }
        let drawn = render(None, &m, page::MQTT, None, Some(Form::Broker { tls: false }), None, None).unwrap();
        let fields: Vec<_> = drawn.field_at.iter().copied().zip(drawn.fields.iter().map(|f| f.id)).collect();
        assert!(!fields.is_empty());
        let all = stops(&drawn.hits, &fields, None, page::MQTT, false);
        let tab = stops(&drawn.hits, &fields, None, page::MQTT, true);
        // Up and Down: every area once, no field.
        assert_eq!(all.len(), drawn.hits.len());
        // Each field between the areas laid out before and after it.
        for (at, id) in &fields {
            let pos = tab.iter().position(|s| *s == Stop::Field(*id)).unwrap();
            if *at > 0 {
                assert!(tab[..pos].contains(&Stop::Hit(at - 1)), "{id:?}");
            }
            assert!(!tab[..pos].contains(&Stop::Hit(*at)), "{id:?}");
        }
        // Tab: of the sidebar's pages only the one shown.
        let pages = |s: &[Stop]| {
            s.iter().filter(|s| matches!(s, Stop::Hit(i) if matches!(drawn.hits[*i].action, Action::Page(_)))).count()
        };
        assert_eq!(pages(&tab), 1);
        assert!(pages(&all) > 5);
        assert!(
            tab.contains(&Stop::Hit(drawn.hits.iter().position(|h| h.action == Action::Page(page::MQTT)).unwrap()))
        );
        // An open list: only its options.
        assert_eq!(stops(&drawn.hits, &fields, Some(drawn.hits.len() - 2), page::MQTT, true).len(), 2);
    }

    /// As the window paints it: the page, then the ring around the focused area,
    /// which shows wherever it is.
    #[test]
    fn the_focus_ring_shows_on_each_area() {
        let m = model();
        let (page, form) = (page::MQTT, Some(Form::Broker { tls: false }));
        let laid = render(None, &m, page, None, form, None, None).unwrap();
        let paint = |focus: Option<usize>| {
            let mut hits = Vec::new();
            let pixels = crate::gfx::testing::offscreen(WIDTH as i32, HEIGHT as i32, 96.0, |c| {
                let drawn = render(Some(c), &m, page, None, form, None, None).unwrap();
                ring(c, &theme::palette(m.dark), &drawn.hits, focus);
                hits = drawn.hits;
            })
            .unwrap();
            (pixels, hits.into_iter().map(|h| (h.action, [h.x, h.y, h.w, h.h])).collect::<Vec<_>>())
        };
        let (plain, hits) = paint(None);
        assert_eq!(hits, laid.hits.iter().map(|h| (h.action.clone(), [h.x, h.y, h.w, h.h])).collect::<Vec<_>>());
        for (i, hit) in laid.hits.iter().enumerate() {
            let (ringed, same) = paint(Some(i));
            assert_ne!(ringed, plain, "no ring around {:?}", hit.action);
            assert_eq!(same, hits);
        }
        crate::gfx::take_cut();
    }

    #[test]
    fn a_list_opened_with_the_keyboard_has_the_focus_on_its_chosen_option() {
        let m = model();
        let page = page::GENERAL;
        let open = render(None, &m, page, None, None, Some(Select::Language), None).unwrap();
        let (top, chosen) = (open.top.unwrap(), open.chosen.unwrap());
        assert!(chosen >= top && chosen < open.hits.len());
        assert!(matches!(open.hits[chosen].action, Action::Language(c) if c == m.prefs.language));
    }

    #[test]
    fn enter_does_what_a_click_on_the_focused_area_does() {
        let mut w = SettingsWindow::new();
        w.hits = render(None, &model(), page::GENERAL, None, None, None, None).unwrap().hits;
        // Nothing focused, or its ring hidden (after a click): nothing.
        assert_eq!(w.activate(), None);
        let autostart = w.hits.iter().position(|h| h.action == Action::Autostart).unwrap();
        w.focus = Some(autostart);
        assert_eq!(w.activate(), None);
        // Tab from there: on to the next stop; Enter clicks it.
        w.move_focus(Step::Back, true);
        w.move_focus(Step::Next, true);
        assert_eq!(w.focus, Some(autostart));
        assert_eq!(w.activate(), Some(Action::Autostart));
        // A drop-down list opens (no action yet), the focus on its chosen option.
        let select = w.hits.iter().position(|h| h.action == Action::Select(Select::Language)).unwrap();
        w.focus = Some(select);
        assert_eq!(w.activate(), None);
        assert_eq!(w.select, Some(Select::Language));
        // A click hides the ring, and closes the list.
        assert_eq!(w.click(-1, -1), None);
        assert!(!w.keyboard && w.select.is_none());
        // Shift+Tab from the start: round to the end.
        w.focus = None;
        w.move_focus(Step::Back, true);
        assert_eq!(w.focus, Some(w.hits.len() - 1));
        w.close();
        assert_eq!((w.focus, w.keyboard), (None, false));
    }

    /// What screen readers get from a page: each area named as it's drawn, of its kind,
    /// in pixels (here at 150 %), in English and German.
    #[test]
    fn screen_readers_hear_each_area_as_it_is_drawn() {
        use crate::hits::Kind;
        use crate::i18n::{self, Choice};
        let m = model();
        i18n::set(Choice::English);
        let drawn = render(None, &m, page::GENERAL, None, None, None, None).unwrap();
        let heard = nodes(&drawn.hits, None, 1.5);
        assert_eq!(heard.len(), drawn.hits.len());
        let at = |action: Action| drawn.hits.iter().position(|h| h.action == action).unwrap();
        // The pages: tabs, the one shown chosen.
        let tabs: Vec<_> = heard.iter().filter(|n| n.desc.kind == Kind::Tab).collect();
        assert_eq!(tabs.len(), (0..PAGES.len()).filter(|&i| page_shown(i, &m.prefs)).count());
        assert_eq!(
            tabs.iter().filter(|n| n.desc.state == Some(true)).map(|n| n.desc.name.as_str()).collect::<Vec<_>>(),
            ["General"]
        );
        // A switch: named by its card's title, its description after; on or off.
        let n = &heard[at(Action::Autostart)];
        assert_eq!(
            (n.desc.name.as_str(), n.desc.help.as_str()),
            ("Start with Windows", "Start the app when you sign in")
        );
        assert_eq!((n.desc.kind, n.desc.state), (Kind::Switch, Some(m.autostart)));
        let h = &drawn.hits[at(Action::Autostart)];
        assert_eq!(
            n.rect,
            [
                (h.x * 1.5).round() as i32,
                (h.y * 1.5).round() as i32,
                (h.w * 1.5).round() as i32,
                (h.h * 1.5).round() as i32
            ]
        );
        // Choices: their own label, then whose they are.
        let n = &heard[at(Action::Interval(120))];
        assert_eq!(
            (n.desc.name.as_str(), n.desc.kind, n.desc.state),
            ("2m (Refresh usage every)", Kind::Choice, Some(true))
        );
        // The drop-down list: its card's title, what's chosen its value; closed.
        let n = &heard[at(Action::Select(Select::Language))];
        assert_eq!((n.desc.name.as_str(), n.desc.value.as_str()), ("Language", "System"));
        assert_eq!((n.desc.kind, n.desc.state), (Kind::Select, Some(false)));
        // The "?": the help on the card's topic, or the page's.
        let help: Vec<&str> =
            heard.iter().filter(|n| n.desc.kind == Kind::Link).map(|n| n.desc.name.as_str()).collect();
        assert!(help.contains(&"Help (General)") && help.contains(&"Help (Language)"), "{help:?}");
        // Every area of every page has a name.
        for (page, (title, _)) in PAGES.iter().enumerate() {
            let drawn = render(None, &m, page, None, None, None, None).unwrap();
            let unnamed: Vec<_> =
                nodes(&drawn.hits, None, 1.0).into_iter().filter(|n| n.desc.name.is_empty()).collect();
            assert!(unnamed.is_empty(), "{title}: {unnamed:?}");
        }
        // Open, its options: each of its kind, the chosen one so.
        let open = render(None, &m, page::GENERAL, None, None, Some(Select::Language), None).unwrap();
        let options = nodes(&open.hits, open.top, 1.0).split_off(open.top.unwrap());
        let said: Vec<_> = options.iter().map(|n| (n.desc.name.as_str(), n.desc.kind, n.desc.state)).collect();
        assert_eq!(said[0], ("System (Language)", Kind::Item, Some(true)));
        // What lies under them isn't there while it's open.
        assert!(options.iter().all(|n| !n.hidden));
        let covered = nodes(&open.hits, open.top, 1.0);
        assert!(covered.iter().take(open.top.unwrap()).all(|n| n.hidden));
        assert_eq!(said[2], ("Deutsch (Language)", Kind::Item, Some(false)));
        assert_eq!(nodes(&open.hits, open.top, 1.0)[at(Action::Select(Select::Language))].desc.state, Some(true));
        // In German: the names as drawn, translated.
        i18n::set(Choice::German);
        let drawn = render(None, &m, page::GENERAL, None, None, None, None).unwrap();
        let heard = nodes(&drawn.hits, None, 1.0);
        assert_eq!(heard[at(Action::Page(page::GENERAL))].desc.name, "Allgemein");
        assert_eq!(heard[at(Action::Autostart)].desc.name, "Mit Windows starten");
        i18n::set(Choice::English);
    }

    /// A screen reader's Invoke does what a click does; its SetFocus moves the focus
    /// as Tab does. Either only on the area it meant.
    #[test]
    fn a_screen_reader_clicks_and_focuses_the_area_it_meant() {
        let mut w = SettingsWindow::new();
        w.hits = render(None, &model(), page::GENERAL, None, None, None, None).unwrap().hits;
        let autostart = w.hits.iter().position(|h| h.action == Action::Autostart).unwrap();
        let key = format!("{:?}", Action::Autostart);
        assert_eq!(w.invoke(autostart, "Animations"), None, "another area by now");
        assert_eq!(w.invoke(autostart, &key), Some(Action::Autostart));
        assert_eq!((w.focus, w.keyboard), (Some(autostart), false));
        w.focus_on(autostart + 1, &key);
        assert_eq!(w.focus, Some(autostart));
        w.focus_on(autostart, &key);
        assert_eq!((w.focus, w.keyboard), (Some(autostart), true));
        // A drop-down list opens, as with a click.
        let select = w.hits.iter().position(|h| h.action == Action::Select(Select::Language)).unwrap();
        assert_eq!(w.invoke(select, &format!("{:?}", Action::Select(Select::Language))), None);
        assert_eq!(w.select, Some(Select::Language));
    }

    #[test]
    fn the_window_is_as_big_as_its_client_area_and_frame() {
        let (w, h) = SettingsWindow::window_size(96, 2000);
        assert!(w >= WIDTH as i32 && h > HEIGHT as i32, "{w} × {h}");
        // A low display: lower, but never under what the sidebar needs.
        let low = SettingsWindow::window_size(96, h - 60).1;
        assert_eq!((low, view_h()), (h - 60, HEIGHT - 60.0));
        SettingsWindow::window_size(96, 100);
        assert_eq!(view_h(), MIN_HEIGHT);
        let (w2, h2) = SettingsWindow::window_size(144, 4000);
        assert_eq!(view_h(), HEIGHT);
        assert!(w2 >= (WIDTH * 1.5) as i32 && h2 > h, "{w2} × {h2}");
        // A window that isn't there: its scale is 1.
        assert_eq!(scale_of(HWND::default()), 1.0);
    }

    /// A page longer than the window scrolls: with the wheel, the scrollbar, and to where the
    /// keyboard goes; the sidebar stays.
    #[test]
    fn a_long_page_scrolls() {
        let window = crate::frame::testing::hidden();
        let mut w = SettingsWindow::new();
        w.hwnd = Some(window.0);
        w.set_model(model());
        w.set_page(page::EXTENSIONS);
        assert!(w.max_scroll() > 0.0, "{}", w.content_h);
        let y_of = |w: &SettingsWindow, a: &Action| w.hits.iter().find(|h| h.action == *a).unwrap().y;
        let (nav, first, last) = (Action::Page(page::GENERAL), Action::MonitorOn, Action::CiAddon);
        let (nav_y, first_y) = (y_of(&w, &nav), y_of(&w, &first));
        let settle = |w: &mut SettingsWindow| (0..40).for_each(|_| w.tick());
        w.wheel(-120);
        settle(&mut w);
        assert_eq!((w.scroll, y_of(&w, &nav)), (WHEEL_STEP.min(w.max_scroll()), nav_y));
        assert_eq!(y_of(&w, &first), first_y - w.scroll);
        // No further than the page goes, either way.
        w.scroll_by(1e6);
        settle(&mut w);
        assert_eq!(w.scroll, w.max_scroll());
        assert!(y_of(&w, &last) + CARD_H < view_h());
        w.paint(window.0);
        // Another page starts at its top; one that fits doesn't scroll.
        w.set_page(page::GENERAL);
        assert_eq!((w.scroll, w.max_scroll()), (0.0, 0.0));
        w.wheel(-120);
        assert_eq!(w.target, 0.0);
        // The keyboard on the last card: scrolled to it.
        w.set_page(page::EXTENSIONS);
        let i = w.hits.iter().position(|h| h.action == last).unwrap();
        let key = format!("{last:?}");
        w.focus_on(i, &key);
        settle(&mut w);
        assert!(y_of(&w, &last) + CARD_H <= view_h());
        // The scrollbar: pressed at its end, then let go; no click comes of it.
        let s = scale_of(window.0);
        let at = |x: f32, y: f32| ((x * s) as i32, (y * s) as i32);
        let (x, y) = at(WIDTH - 5.0, 12.0);
        w.press(x, y);
        assert_eq!(w.scroll, 0.0);
        let (x, y) = at(WIDTH - 5.0, view_h() - 2.0);
        w.press(x, y);
        assert_eq!(w.scroll, w.max_scroll());
        assert_eq!(w.release(x, y), None);
        assert!(w.drag.is_none());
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
        // A click counts when the button went down and up on the same area.
        let s = scale_of(window.0);
        let hit = w.hits.iter().find(|h| h.action == Action::Autostart).unwrap();
        let (x, y) = (((hit.x + 2.0) * s) as i32, ((hit.y + 2.0) * s) as i32);
        assert_eq!(w.release(x, y), None, "it went down in another window");
        w.press(-1, -1);
        assert_eq!(w.release(x, y), None);
        w.press(x, y);
        assert_eq!(w.release(x, y), Some(Action::Autostart));
        assert_eq!(w.release(x, y), None);
        // Its page's extension switched off while its form is open: the form is gone too.
        (w.page, w.form) = (page::MQTT, Some(Form::Broker { tls: false }));
        let off = Prefs { mqtt: false, ..model().prefs };
        w.set_model(Model { prefs: off, ..model() });
        assert_eq!((w.page, w.form), (page::EXTENSIONS, None));
        assert!(!w.visible());
    }
}
