//! App state and the UI thread.
//!
//! Window procedures turn messages into [`Event`]s and [`dispatch`] them. Win32
//! can call a window procedure again while we are still handling a message
//! (e.g. a hook's WM_COPYDATA arrives while we wait on a cross-process
//! SetWindowPos), so events go through a queue: the outermost dispatch runs them
//! one after another and nested calls only enqueue. Nothing that runs a modal
//! loop (menus, message boxes) happens inside event handling; those run from
//! the window procedure directly and dispatch their outcome.

use crate::bubble::{self, Bubble};
use crate::codex;
use crate::collector::{self, Snapshot};
use crate::copilot;
use crate::extensions;
use crate::flyout::{self, Flyout};
use crate::forge;
use crate::hook::HookMessage;
use crate::i18n;
use crate::live_window::{self, LiveWindow};
use crate::mailbox;
use crate::pair_window::{self, PairWindow};
use crate::sessions::{Session, Sessions, Status};
use crate::settings_window::{self, SettingsWindow};
use crate::stats_window::{self, StatsWindow};
use crate::tip;
use crate::usage::{self, FetchError, Usage};
use crate::widget::{self, Widgets};
use crate::win::{self, SendHwnd, now_ms, post_boxed};
use crate::{forecast, settings, sound, store, theme, timefmt, tracking, uia, vscode, vscode_switch};
use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, KillTimer, PostMessageW, SetTimer, WM_APP};
use windows::core::{PCWSTR, w};

mod actions;
mod notify;
mod procs;
mod views;
mod web;

pub use actions::open_url;
use procs::needs_uia;
pub use procs::{run, single_instance};
use views::StatsJob;

/// Class of the hidden control window; hook processes find the app by it.
pub const CONTROL_CLASS: PCWSTR = w!("Trayward.Control");
/// The demo's control window: hooks of real sessions must not find it.
const DEMO_CONTROL_CLASS: PCWSTR = w!("Trayward.Control.Demo");

fn control_class() -> PCWSTR {
    if crate::demo::active() { DEMO_CONTROL_CLASS } else { CONTROL_CLASS }
}
const APP_NAME: PCWSTR = w!("Trayward");
/// This version (`Cargo.toml`). The core is told: its own `Cargo.toml` hasn't got it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The folder the demo says trayward.exe is in (Settings → About): where the README
/// suggests putting it, for a user who isn't anyone.
const DEMO_EXE_DIR: &str = r"C:\Users\you\AppData\Local\Programs\Trayward";

// Messages of our own to the control window and the flyout. They carry nothing:
// any program can post a message to a window.
const WM_APP_ENABLE_TRACKING: u32 = WM_APP + 3;
const WM_APP_HIDE_FLYOUT: u32 = WM_APP + 4;

// What background threads send to the control window with `post_boxed`: each
// kind has its type (see `posted`). These aren't window messages.
const POSTED_FETCHED: u32 = 1;
const POSTED_SWITCHED: u32 = 2;
const POSTED_SNAPSHOT: u32 = 3;
const POSTED_BUTTONS: u32 = 4;
const POSTED_STATS: u32 = 5;
const POSTED_CODEX: u32 = 6;
const POSTED_FORGE: u32 = 7;
const POSTED_WEEK: u32 = 8;
const POSTED_PUSH: u32 = 9;
const POSTED_UPDATE: u32 = 10;
const POSTED_MQTT: u32 = 11;
const POSTED_SYSMON: u32 = 12;
const POSTED_COPILOT: u32 = 13;
const POSTED_COPILOT_QUOTA: u32 = 14;
const POSTED_PROVIDERS: u32 = 15;
const POSTED_TRACKING: u32 = 16;
const POSTED_MAILBOX: u32 = 17;
const POSTED_EXTENSIONS: u32 = 18;
const POSTED_MAILBOX_DIR: u32 = 19;
const POSTED_LIVE: u32 = 20;
const POSTED_WEB: u32 = 21;
const POSTED_WEB_FEED: u32 = 22;
const POSTED_WEB_SENT: u32 = 23;
const POSTED_WEB_TYPED: u32 = 24;
const POSTED_LIVE_DIALOG: u32 = 25;
const POSTED_LIVE_ANSWERED: u32 = 26;
const POSTED_WEB_DIALOG: u32 = 27;
/// How often the update check asks GitHub.
const UPDATE_EVERY_SECS: i64 = 24 * 3600;
/// Kept statistics are saved this long after start, then this often.
const KEEP_AFTER: Duration = Duration::from_secs(60);
const KEEP_EVERY: Duration = Duration::from_secs(6 * 3600);

const T_LAYOUT: usize = 1;
const T_FETCH: usize = 2;
const T_HOUSEKEEPING: usize = 3;
const T_ANIMATION: usize = 4;
const ANIMATION_MS: u32 = 33;
/// After a manual refresh the button rests this long (the usage API rate-limits).
const REFRESH_REST: Duration = Duration::from_secs(15);
/// The refresh spinner turns at least this long, so a fast refresh is still visible.
const MIN_SPIN: Duration = Duration::from_millis(700);
/// A session that has needed the user this long turns the dot red.
const URGENT_AFTER_MS: i64 = 10 * 60 * 1000;
/// The GPG key timer turns amber in its last minutes.
const GPG_ENDING_SECS: i64 = 5 * 60;
/// How long a finished session stays with the active ones, seen or not: from when
/// it finished, or from when it was seen, if that was later.
const DONE_STAYS_MS: i64 = 65 * 60 * 1000;

/// One glow pulse, and how often and how long the needs-you dot shakes.
const PULSE_SECS: f32 = 1.6;
const SHAKE_EVERY_SECS: f32 = 6.0;
const SHAKE_SECS: f32 = 0.6;
const T_BUBBLE: usize = 5;
/// The tooltip shows when the mouse rests on the widget this long.
const T_TIP: usize = 6;
const TIP_MS: u32 = 600;
/// How long a bubble stays (longer while the mouse is on it).
const BUBBLE_MS: u32 = 6_000;
/// Right after start-up, sessions settle from the saved state: no sounds or bubbles yet.
/// How long statistics stay cached after their window is closed.
const STATS_KEEP_MS: i64 = 10 * 60 * 1000;
const STARTUP_QUIET: Duration = Duration::from_secs(10);
/// How long a VS Code window must be in front to count as looking at a finished session.
const FOCUS_SEEN: Duration = Duration::from_secs(2);
/// The same sound plays at most this often.
const SOUND_GAP: Duration = Duration::from_secs(2);
/// How often the subscription plan is re-read.
const PLAN_EVERY_SECS: i64 = 6 * 3600;
/// Numbers older than this, with failing refreshes, are shown dimmed.
const STALE_AFTER_SECS: i64 = 15 * 60;
const MAX_BACKOFF_SECS: u32 = 15 * 60;

#[derive(Debug)]
pub enum Event {
    LayoutTick,
    FetchDue,
    Fetched(Box<Fetched>),
    Housekeeping,
    Snapshot(Box<Snapshot>),
    /// Where buttons and clocks are on the taskbars (from UI Automation).
    Edges(Vec<uia::Edges>),
    AnimationTick,
    Hook(Box<HookMessage>),
    ThemeChanged,
    TaskbarCreated,
    Resumed,
    WidgetHover(HWND, bool),
    WidgetClick(HWND),
    /// The widget was right-clicked: windows opened from its menu appear next to it.
    WidgetMenu(HWND),
    FlyoutMouse(Option<(i32, i32)>),
    FlyoutClick(i32, i32),
    /// Tab, Shift+Tab (all areas), Up or Down (`true`: from row to row) in the flyout.
    FlyoutFocus(crate::hits::Step, bool),
    /// Enter or Space in the flyout: as a click on the focused area.
    FlyoutEnter,
    /// A screen reader's Invoke on an area of the flyout (its index and what it does, written out).
    FlyoutInvoke(usize, String),
    /// A screen reader puts the keyboard's focus on an area of the flyout.
    FlyoutFocusOn(usize, String),
    /// A right-click in the flyout: a session's row there counts as looked at.
    FlyoutRightClick(i32, i32),
    /// Mouse-wheel delta over the flyout.
    FlyoutWheel(i16),
    FlyoutHide,
    FlyoutPaint,
    Refresh,
    SetInterval(u32),
    SetBars(settings::Bars),
    SetSolidBackground(bool),
    SetPlace(settings::Place),
    SetTaskbars(settings::Taskbars),
    /// Show or hide the widget on the taskbar of this display (by id).
    ToggleDisplay(String),
    SetPrefs(Box<settings::Prefs>),
    BubbleClick,
    /// A right-click on the bubble: noted, without switching to anything.
    BubbleDismiss,
    BubbleMouse,
    BubbleTimeout,
    /// The mouse rested on a widget: show the tooltip.
    TipDue,
    /// What Codex's files say now.
    Codex(Box<codex::Snapshot>),
    /// Copilot's sessions now.
    Copilot(Vec<codex::Session>),
    /// Copilot's monthly limit, or why it couldn't be read.
    CopilotQuota(copilot::QuotaResult),
    /// Whether Codex's and Copilot's folders exist (looked up off the UI thread).
    ProvidersFound(settings_window::Agents),
    /// The session mailbox now.
    Mailbox(Box<mailbox::Snapshot>),
    /// Why a pasted mailbox folder wasn't taken (or nothing to say).
    MailboxNote(Option<String>),
    /// A pasted mailbox folder, looked at off the UI thread: its path if it's a folder.
    MailboxPasted(Option<String>),
    /// What happened to a token just pasted or removed (the host, and what to
    /// say); asks GitLab and GitHub again when one was (a note under way).
    ForgeNote(Option<(String, settings_window::Status)>),
    /// The user's own extensions' folder now.
    Extensions(Box<extensions::Snapshot>),
    /// Merge and pull requests and pipelines, from GitLab and GitHub.
    Forge(Box<forge::Snapshot>),
    /// Last week, summed up for the weekly summary.
    Week(Box<crate::alerts::Week>),
    /// A push went out (or didn't); true for the settings' test.
    Pushed(Box<(bool, Result<(), String>)>),
    /// Send a test push.
    TestPush,
    /// What the settings say about the push service.
    PushStatus(Option<settings_window::Status>),
    /// Ask GitHub for a newer release now (Settings → About).
    CheckUpdate,
    /// The MQTT connection: connected, or why not.
    MqttStatus(Box<crate::mqtt::Status>),
    /// A second of the system monitor.
    Monitor(crate::sysmon::Sample),
    /// What the settings say about the broker address (a paste that didn't take).
    MqttNote(Option<String>),
    /// Connect to the broker now (the settings' Test).
    MqttTest,
    /// GitHub's answer: a newer release, or none.
    Update(Box<Result<Option<crate::update::Release>, String>>),
    /// Snooze notifications until then (unix seconds), or resume them.
    Snooze(Option<i64>),
    /// Demo mode: show this plan (an index into `demo::PLANS`).
    DemoPlan(usize),
    OpenSettings,
    OpenStats(Option<String>),
    /// Open the live view of a session (by its id).
    OpenLive(String),
    /// What the live view's window was told: the mouse, keys, scrolling, screen readers.
    Live(live_window::Input),
    /// A new feed for the live view: which watch it's from, and the feed.
    LiveFeed(Box<(u64, crate::live::Snapshot)>),
    StatsClick(i32, i32),
    /// Tab or Shift+Tab in the statistics window.
    StatsFocus(crate::hits::Step),
    /// Enter in the statistics window: as a click on the focused area.
    StatsEnter,
    /// A screen reader's Invoke on an area of the statistics window.
    StatsInvoke(usize, String),
    /// A screen reader puts the keyboard's focus on an area of the statistics window.
    StatsFocusOn(usize, String),
    /// Space: as Enter, or typed into the search.
    StatsSpace,
    /// Text typed (or pasted) into the statistics window.
    StatsType(String),
    StatsBackspace,
    StatsEscape,
    StatsBack,
    /// Scroll by DIPs, or by mouse-wheel delta.
    StatsScroll(f32),
    StatsWheel(i16),
    /// A step of smooth scrolling.
    StatsTick,
    StatsData(Box<(stats_window::Page, stats_window::Data)>),
    StatsMouse(Option<(i32, i32)>),
    StatsPaint,
    StatsClose,
    SettingsPage(usize),
    /// Open a setting's text fields, or close them.
    SettingsForm(Option<settings_window::Form>),
    /// Put text into the settings' fields.
    SettingsFill(Vec<(settings_window::Field, String)>),
    SettingsMouse(Option<(i32, i32)>),
    /// Tab or Shift+Tab (`true`), Up or Down (`false`) in the settings window, or Tab in a text field.
    SettingsFocus(crate::hits::Step, bool),
    /// A text field got the keyboard focus (clicked into, or a form opened).
    SettingsFieldFocus,
    /// A screen reader puts the keyboard's focus on an area of the settings window.
    SettingsFocusOn(usize, String),
    SettingsEscape,
    SettingsPaint,
    /// The settings window moved to a display with another scaling.
    SettingsRescale,
    SettingsClose,
    /// "Start with Windows" was switched: how it is now.
    AutostartChanged(bool),
    /// Session tracking was switched: how the hooks are now.
    TrackingChanged(tracking::State),
    /// What the web companion's thread reports.
    Web(Box<crate::web::companion::Report>),
    /// A feed for the web companion's page: its session, which watch it's from, the feed as JSON.
    WebFeed(Box<(String, u64, serde_json::Value)>),
    /// A text a phone sent a session, to type into its terminal, where to say what became
    /// of it (the server's thread waits there), and by when its typing must start.
    WebJob(Box<(crate::web::page::Job, web::Reply, std::time::Instant)>),
    /// What became of the text: what was sent, and the outcome.
    WebTyped(Box<(crate::web::page::Job, crate::terminal::Typed)>),
    /// The dialog the live view's session shows in its terminal (none found): its id, the dialog,
    /// the read generation it was started at.
    LiveDialog(Box<(String, Option<crate::web::screen::Dialog>, u64)>),
    /// What became of an answer picked in the live view: the session, the option, the outcome.
    LiveAnswered(Box<(String, String, crate::terminal::Typed)>),
    /// Hand this to the web companion's thread (the settings asked, and the user agreed).
    WebCommand(crate::web::companion::Command),
    /// Why the port typed wasn't taken (or nothing to say).
    WebNote(Option<String>),
    /// A dialog read for a phone, kept for the activity log (what an answer to it approved).
    WebDialog(Box<crate::web::screen::Dialog>),
    /// Forget the web companion's activity log (the user agreed).
    ClearWebActivity,
    /// Open the pairing window with a new code.
    OpenPair,
    /// What the pairing window was told: the mouse, keys, screen readers.
    Pair(pair_window::Input),
    Exit,
}

struct App {
    ctl: HWND,
    widgets: Widgets,
    flyout: Flyout,
    /// The taskbar's theme is dark: for the widget, the flyout, the tooltip and bubbles.
    dark: bool,
    /// Apps' theme is dark: for the settings and statistics windows.
    apps_dark: bool,
    usage: Option<Usage>,
    /// Unix seconds of the last successful fetch.
    fetched_at: Option<i64>,
    error: Option<FetchError>,
    fetching: bool,
    rate_limited: u32,
    interval: u32,
    /// Subscription plan, e.g. "Ultra".
    plan: Option<String>,
    /// Readings of the weekly limit.
    history: Vec<forecast::Sample>,
    /// When the plan was last read (unix seconds).
    plan_checked: Option<i64>,
    sessions: Sessions,
    tracking: tracking::State,
    config_dir: PathBuf,
    /// Reads session lists, transcripts and window names in the background.
    collector: Sender<collector::Request>,
    /// Counts the statistics window's pages, one at a time ([`views::spawn_stats`]).
    stats_jobs: Sender<StatsJob>,
    widget_options: widget::Options,
    /// VS Code's exe, for its icon in the session list.
    vscode_exe: Option<PathBuf>,
    /// When the last manual refresh started.
    refresh_started: Option<Instant>,
    /// The manual refresh waits for fresh session data.
    awaiting_snapshot: bool,
    animating: bool,
    /// The VS Code window in front: handle, title, and since when.
    focus: Option<(isize, String, Instant)>,
    /// Which processes are VS Code, by pid.
    vscode_pids: HashMap<u32, bool>,
    /// The system monitor's values switched on (`sysmon` bits), shared with its sampler.
    monitor_on: Arc<AtomicU8>,
    /// Its last samples, oldest first (up to `widget::HISTORY`).
    monitor: VecDeque<crate::sysmon::Sample>,
    /// Start of the animation clock.
    started: Instant,
    gpg: GpgTimer,
    /// How the GPG key timer's setup stands, for the settings (none until the collector looked).
    gpg_check: Option<crate::gpg::Check>,
    prefs: settings::Prefs,
    /// Limit warnings already shown, so each shows once per window.
    warned: Vec<(String, i64)>,
    /// Notifications are snoozed until then (unix seconds).
    snoozed_until: Option<i64>,
    /// The session pinned to the taskbar.
    pinned: Option<String>,
    /// The week (its Monday) the weekly summary was last made for.
    summary_week: Option<i64>,
    /// The weeks that are over, as they were summed up (`alerts::save_weeks`), the latest first.
    weeks: Vec<crate::alerts::Week>,
    /// The weekly limit's windows that are over, with their days (`forecast::save_limit_weeks`).
    limit_weeks: Vec<forecast::LimitWeek>,
    /// A weekly summary waiting for a quiet moment to end.
    week_bubble: Option<bubble::Model>,
    /// The week (its Monday) whose summary is being counted or waits to show; it
    /// becomes `summary_week` once shown, so quitting before that doesn't lose it.
    week_pending: Option<i64>,
    /// How the last test push went, or why a paste didn't take.
    push_status: Option<settings_window::Status>,
    /// Away mode's pushes that carry a reply, waiting for their session's transcript to be read.
    away_pending: Vec<notify::AwayPush>,
    /// While a snapshot's changes are announced: when its pass started reading (ms).
    read_at: Option<i64>,
    /// A newer release of Trayward.
    update: Option<crate::update::Release>,
    /// The MQTT thread, the broker it was last given, how that went, and the
    /// state it was last sent.
    mqtt: std::sync::mpsc::Sender<crate::mqtt::Command>,
    mqtt_broker: Option<crate::mqtt::Broker>,
    /// Whose entities Home Assistant was last told about.
    mqtt_providers: Option<crate::mqtt::Providers>,
    mqtt_status: Option<crate::mqtt::Status>,
    mqtt_note: Option<String>,
    mqtt_sent: String,
    /// When kept statistics were last saved, and whether that's running now.
    kept_at: Option<Instant>,
    keeping: Arc<AtomicBool>,
    /// When the update check last asked (unix seconds).
    update_checked: Option<i64>,
    /// The newer version a bubble already told about.
    update_announced: Option<String>,
    /// The newer version the user skipped (the flyout's ×).
    update_skipped: Option<String>,
    /// The update check is asking right now; or why it couldn't.
    update_checking: bool,
    update_error: Option<String>,
    /// Codex's limits and sessions, while Codex is on.
    codex: codex::Snapshot,
    /// The Codex reader looks only while this is set.
    codex_on: Arc<AtomicBool>,
    /// Copilot's sessions, while Copilot is on.
    copilot: Vec<codex::Session>,
    copilot_on: Arc<AtomicBool>,
    /// Copilot's monthly limit, while it's asked for; why the last try failed.
    copilot_quota: Option<copilot::Quota>,
    copilot_error: Option<String>,
    copilot_quota_on: Arc<AtomicBool>,
    /// Set to ask for Copilot's limit right away.
    copilot_poke: Arc<AtomicBool>,
    /// The user's own extensions' files, while they're switched on.
    extensions: extensions::Snapshot,
    extensions_on: Arc<AtomicBool>,
    /// Asks the extensions' reader to look now.
    extensions_poke: Arc<AtomicBool>,
    /// The session mailbox, while it's switched on.
    mailbox: mailbox::Snapshot,
    mailbox_on: Arc<AtomicBool>,
    /// The mailbox folder set in the settings, for its reader.
    mailbox_dir: Arc<Mutex<Option<String>>>,
    mailbox_note: Option<String>,
    /// What happened to a token just pasted or removed, until the hosts were asked
    /// again (under way) or for a few seconds (anything else): since when, and the
    /// poke whose answer it waits for.
    forge_note: Option<(String, settings_window::Status, Instant, u64)>,
    /// Asks the mailbox's reader to look now.
    mailbox_poke: Arc<AtomicBool>,
    /// Since when the mailbox is being looked for, and whether the reader answered.
    mailbox_search: Option<(Instant, bool)>,
    /// The mailbox's folder last found (not one set in the settings), kept in
    /// the state: it stays in use when no session runs below it.
    mailbox_found: Option<String>,
    /// Whether Codex's and Copilot's folders exist, as of opening the settings.
    providers_found: Option<settings_window::Agents>,
    /// Claude Code isn't used on this PC (no config folder): its limits and errors stay out.
    claude_absent: bool,
    /// "Start with Windows", as of opening the settings or switching it there.
    autostart: bool,
    /// Writes the state file.
    writer: store::Writer,
    /// The usage endpoint asked to wait until then (Retry-After).
    fetch_not_before: Option<Instant>,
    /// Merge and pull requests, while switched on.
    forge: forge::Snapshot,
    forge_on: Arc<AtomicBool>,
    /// Ask GitLab and GitHub now (the flyout opened).
    /// Counted up to ask GitLab and GitHub right away (see `forge::spawn`).
    forge_poke: Arc<AtomicU64>,
    /// The sessions' folders, for the merge and pull request reader.
    forge_folders: Arc<Mutex<Vec<String>>>,
    bubble: Bubble,
    tip: tip::Tip,
    settings: SettingsWindow,
    stats: StatsWindow,
    /// The live view, and the thread reading its session's transcript while it's open
    /// (dropped: the thread ends); which watch it is, so a feed of an earlier one is dropped.
    live: LiveWindow,
    live_watch: Option<crate::live::Watch>,
    live_gen: u64,
    /// When the statistics window was closed; their cache is released a while later.
    stats_closed_at: Option<i64>,
    /// The web companion's thread (none in the demo), how it stands, the paired devices
    /// (kept in the state file), and why a port typed wasn't taken.
    web: Option<std::sync::mpsc::Sender<crate::web::companion::Command>>,
    web_state: crate::web::companion::State,
    web_devices: Vec<crate::web::pairing::Device>,
    web_note: Option<String>,
    /// When a phone's text was last typed into each session (unix ms), for the gap to the next.
    web_sent_at: HashMap<String, i64>,
    /// The dialog the live view's session showed in its terminal when last read: its id, the
    /// dialog (none found), when (unix ms); and whether a read is under way.
    live_dialog: Option<(String, Option<crate::web::screen::Dialog>, i64)>,
    live_looking: bool,
    /// Counts the times keys were pressed in a session: a dialog read started before is dropped.
    live_reads: u64,
    /// The sessions a helper presses keys in now (a text, an answer, a stop): one at a time.
    pressing: std::collections::HashSet<String>,
    /// What phones did and tried (kept in the state file), the phone asking to pair now, and
    /// the one the user answered until the companion says whether that counted, and the
    /// dialogs read for phones lately (by their keys), for the log.
    web_activity: crate::web::activity::Activity,
    web_asking: Option<crate::web::pairing::Asking>,
    web_answered: Option<crate::web::pairing::Asking>,
    web_dialogs: Vec<(String, crate::web::screen::Dialog)>,
    /// The pairing window, where pairing stands while it's open, and the devices paired
    /// before (to tell which one is new).
    pair: PairWindow,
    pairing: Option<crate::web_companion::Pairing>,
    pair_known: Vec<String>,
    /// The web companion's page as its server serves it (shared with the server's threads),
    /// when its status was last handed over, and the sessions whose transcript is read
    /// because a phone follows their live view.
    web_page: Arc<crate::web::page::Page>,
    web_throttle: crate::web::page::Throttle,
    web_watches: crate::web::page::Watches<crate::live::Watch>,
    /// Whether the UI Automation watcher should look at the taskbar.
    uia_active: Arc<AtomicBool>,
    /// When each kind of sound last played.
    last_sound: HashMap<sound::Kind, Instant>,
    /// Sessions already warned about their cache, with the expiry warned for.
    cache_warned: HashMap<String, i64>,
}

/// What is known about the GPG signing key's cache.
#[derive(Default)]
struct GpgTimer {
    reading: Option<collector::GpgReading>,
    /// When the key was seen to get unlocked (unix seconds).
    unlocked_at: Option<i64>,
    /// The agent and when it unlocked the key, kept in `state.json` so a
    /// restart of Trayward doesn't forget it.
    saved: Option<(u32, i64)>,
}

impl GpgTimer {
    /// Takes a new reading; true when what's worth saving changed.
    fn update(&mut self, r: collector::GpgReading, now: i64) -> bool {
        let was = self.reading.as_ref().map(|r| (r.cached, r.agent));
        self.unlocked_at = match (was, r.cached) {
            (_, false) => None,
            // Seen getting unlocked.
            (Some((false, _)), true) => Some(now),
            // A new agent that's already unlocked: it happened since the last look.
            (Some((true, agent)), true) if agent != r.agent => Some(now),
            (Some((true, _)), true) => self.unlocked_at,
            // The first look after start: the last run may have seen the
            // unlocking, by this same agent.
            // (Not a pid that Windows gave to a newer agent started after it.)
            (None, true) => self
                .saved
                .filter(|&(pid, at)| {
                    Some(pid) == r.agent && now - at < r.max_ttl as i64 && r.agent_started.is_none_or(|s| s <= at)
                })
                .map(|(_, at)| at),
        };
        let saved = r.agent.zip(self.unlocked_at);
        self.reading = Some(r);
        let changed = saved != self.saved;
        self.saved = saved;
        changed
    }

    /// The key's state for the flyout. The agent doesn't say how long is left:
    /// each signature restarts a `default_ttl` timer and `max_ttl` caps the
    /// whole time, so the last signature is taken to be the last commit.
    fn view(&self, now: i64) -> Option<flyout::Gpg> {
        let r = self.reading.as_ref()?;
        if !r.cached {
            return Some(flyout::Gpg { unlocked: false, left: None, total: r.default_ttl as i64, at_least: false });
        }
        let last_use = match (self.unlocked_at, r.last_commit) {
            (Some(u), Some(c)) => Some(u.max(c)),
            (Some(u), None) => Some(u),
            (None, c) => c,
        };
        let (default_ttl, max_ttl) = (r.default_ttl as i64, r.max_ttl as i64);
        let idle_deadline = last_use.map(|t| t + default_ttl);
        // Unlocked at an unknown time: not before the agent started, so the
        // hard limit is at least that far away.
        let at_least = self.unlocked_at.is_none();
        let hard_deadline = self.unlocked_at.or(r.agent_started).map(|t| t + max_ttl);
        // The deadline that comes first, and the length of its window (for the bar).
        let (deadline, total, hard) = match (idle_deadline, hard_deadline) {
            (Some(a), Some(b)) if b < a => (Some(b), max_ttl, true),
            (Some(a), _) => (Some(a), default_ttl, false),
            (None, Some(b)) => (Some(b), max_ttl, true),
            (None, None) => (None, default_ttl, false),
        };
        // Still unlocked past the estimate: it was used in a way we can't see.
        let left = deadline.map(|d| d - now).filter(|left| *left > 0);
        Some(flyout::Gpg { unlocked: true, left, total, at_least: at_least && hard })
    }
}

/// Result of a background refresh.
#[derive(Debug)]
pub struct Fetched {
    usage: Result<Usage, FetchError>,
    /// `None` when the plan wasn't due for a check (or the check failed).
    plan: Option<String>,
    /// The plan was asked for.
    plan_tried: bool,
}

/// After a failed plan check, the next one comes this much later (not with
/// every refresh, and not only after the usual 6 hours).
const PLAN_RETRY_SECS: i64 = 15 * 60;

/// How long to wait before asking for the usage again: the interval, doubled
/// for each rate limit in a row (within bounds), and at least as long as the
/// server asked for.
fn fetch_wait(interval: u32, rate_limited: u32, retry_after: Option<u32>) -> u32 {
    let doubled = interval.saturating_mul(1 << rate_limited.min(4)).clamp(interval, MAX_BACKOFF_SECS.max(interval));
    doubled.max(retry_after.unwrap_or(0).min(MAX_RETRY_AFTER_SECS))
}

/// A server's `Retry-After` counts up to this.
const MAX_RETRY_AFTER_SECS: u32 = 3600;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static QUEUE: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    /// The settings' text field that had the focus when the window was left
    /// (Alt+Tab): it gets it back on return, as in a dialog.
    /// The state's writer, also when App is busy (Windows shutting down can ask
    /// in the middle of an event): what it was handed last goes to disk then.
    static STATE_WRITER: RefCell<Option<store::Writer>> = const { RefCell::new(None) };
    static SETTINGS_FOCUS: std::cell::Cell<Option<HWND>> = const { std::cell::Cell::new(None) };
}

/// Queues `ev` and, unless an outer call is already doing so, handles the queue.
pub fn dispatch(ev: Event) {
    QUEUE.with(|q| q.borrow_mut().push_back(ev));
    APP.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else { return };
        let Some(app) = guard.as_mut() else { return };
        while let Some(ev) = QUEUE.with(|q| q.borrow_mut().pop_front()) {
            app.handle(ev);
        }
    });
}

/// Reads app state, unless it is busy (re-entrant call) or not running.
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}

fn now() -> i64 {
    now_ms() / 1000
}

/// Where the statistics read sessions from: Windows, with `wsl` the running
/// distributions, and (from what was kept of their sessions) the ones that
/// aren't running. Asks `wsl.exe`: never on the UI thread.
fn stats_roots(config_dir: PathBuf, wsl: bool) -> Vec<crate::registry::Source> {
    let mut roots = vec![crate::registry::Source { distro: None, config_dir }];
    if wsl {
        for d in crate::registry::wsl_running().unwrap_or_default() {
            roots.extend(crate::registry::wsl_sources(&d));
        }
        let stopped = crate::keep::stopped(&roots);
        roots.extend(stopped);
    }
    roots
}

impl App {
    fn handle(&mut self, ev: Event) {
        match ev {
            Event::LayoutTick => {
                self.notice_focus();
                self.warn_expiring_caches();
                self.announce_resets();
                self.summarize_week();
                self.check_update(false);
                self.send_away(None);
                self.announce_update();
                self.warn_copilot();
                self.keep_stats();
                self.forget_forge_note();
                self.follow_web();
                // Windows that were closed give their drawing memory back.
                crate::gfx::forget_hidden();
                self.refresh_views();
            }
            Event::FetchDue => self.start_fetch(),
            Event::Refresh => self.manual_refresh(),
            Event::Fetched(r) => self.on_fetched(*r),
            Event::Housekeeping => self.housekeeping(),
            Event::Snapshot(snap) => self.on_snapshot(*snap),
            Event::Edges(edges) => {
                if self.widgets.set_edges(edges) {
                    self.refresh_views();
                }
            }
            Event::AnimationTick => self.animate(),
            // Hook events are about real sessions, not the demo's.
            Event::Hook(_) if crate::demo::active() => {}
            Event::Hook(m) => {
                let before = self.statuses();
                if self.sessions.apply(&m) {
                    self.announce(&before);
                    self.save();
                    self.refresh_views();
                }
            }
            Event::ThemeChanged => {
                // A contrast theme on, off or other colours: the views' models don't show
                // that, so what's drawn is drawn again.
                if theme::refresh() {
                    self.widgets.repaint();
                    crate::frame::repaint_all();
                    if self.settings.visible() {
                        // Its text fields take their colours when laid out.
                        self.settings.rescale();
                    }
                }
                self.dark = theme::system_dark();
                self.apps_dark = theme::apps_dark();
                self.refresh_views();
            }
            Event::TaskbarCreated => {
                self.widgets.reset();
                self.refresh_views();
            }
            Event::Resumed => self.schedule_fetch(5),
            Event::WidgetHover(hwnd, on) => {
                if self.widgets.set_hover(hwnd, on) {
                    // The tooltip after a moment of rest; gone when the mouse leaves.
                    self.hide_tip();
                    if on {
                        // SAFETY: our own window and timer id.
                        unsafe { SetTimer(Some(self.ctl), T_TIP, TIP_MS, None) };
                    }
                    self.refresh_views();
                }
            }
            Event::TipDue => self.show_tip(),
            Event::Pushed(r) => {
                use settings_window::{Status, Tone};
                let status = match *r {
                    (true, Ok(())) => Some(Status::new(Tone::Good, i18n::t("Sent: have a look at your phone"))),
                    (_, Err(e)) => Some(Status::bad(i18n::f("Not sent: {0}", &[&e]))),
                    // A push that went out clears an earlier failure.
                    (false, Ok(())) => None,
                };
                self.set_push_status(status);
            }
            Event::TestPush => {
                if let Some(config) = self.prefs.push.clone() {
                    let sending = settings_window::Status::new(settings_window::Tone::Busy, i18n::t("Sending…"));
                    self.set_push_status(Some(sending));
                    // With the reply switched on, a sample of one, to see how the service shows it.
                    let reply =
                        self.prefs.away_reply.then(|| i18n::t("The agent's last reply comes here.").to_string());
                    // As loud as a session that needs you.
                    let priority = self.prefs.push_priority(settings::Away::NeedsYou);
                    let text = i18n::t("Trayward can reach your phone.").to_string();
                    self.send_push(config, text, reply, priority, true);
                }
            }
            Event::PushStatus(s) => self.set_push_status(s),
            Event::CheckUpdate => self.check_update(true),
            Event::Monitor(sample) => {
                // A sample can still arrive after everything was switched off.
                if self.prefs.monitor.bits() != 0 {
                    if self.monitor.len() >= widget::HISTORY {
                        self.monitor.pop_front();
                    }
                    self.monitor.push_back(sample);
                    // Only the widget and its tooltip show it: no need to lay out the other windows.
                    let m = self.widget_model();
                    self.widgets.update(&m, &self.widget_options);
                    if self.tip.visible() {
                        self.show_tip();
                    }
                }
            }
            Event::MqttStatus(s) => {
                self.mqtt_status = Some(*s);
                self.refresh_settings();
            }
            Event::MqttNote(n) => {
                self.mqtt_note = n;
                self.configure_mqtt();
                self.refresh_settings();
            }
            Event::MqttTest => {
                self.mqtt_note = None;
                self.mqtt_status = None;
                let _ = self.mqtt.send(crate::mqtt::Command::Test);
                self.refresh_settings();
            }
            Event::Update(r) => {
                self.update_checking = false;
                self.update_checked = Some(now());
                match *r {
                    Ok(u) => {
                        self.update = u;
                        self.update_error = None;
                    }
                    Err(e) => self.update_error = Some(e),
                }
                self.save();
                self.announce_update();
                self.refresh_views();
            }
            Event::Week(week) => {
                // Summing the week up read its transcripts into the statistics' cache:
                // unless the statistics are open, it's released like after they close.
                if !self.stats.visible() && self.stats_closed_at.is_none() {
                    self.stats_closed_at = Some(now_ms());
                }
                self.save_weeks(std::slice::from_ref(&week));
                if let Some((headline, detail)) = crate::alerts::week_text(&week) {
                    self.week_bubble = Some(bubble::Model {
                        dark: self.dark,
                        // A click opens the statistics' list of weeks.
                        session_id: "stats:weeks".into(),
                        status: Status::Done,
                        urgent: false,
                        headline,
                        detail,
                        badge: None,
                    });
                    self.summarize_week();
                } else {
                    // Nothing to say about that week: it's done all the same.
                    self.week_done();
                }
            }
            Event::Forge(snap) => {
                self.announce_forge(&snap);
                // Asked since the token was pasted or removed: what it did shows in the
                // hosts' state now. (An answer to a question asked before doesn't.)
                if self.forge_note.as_ref().is_some_and(|(.., poke)| snap.answers >= *poke) {
                    self.forge_note = None;
                }
                self.forge = *snap;
                self.refresh_views();
            }
            Event::Codex(snap) => {
                let before = std::mem::take(&mut self.codex.sessions);
                self.announce_other("Codex", &before, &snap.sessions);
                self.codex = *snap;
                self.refresh_views();
            }
            Event::Copilot(sessions) => {
                let before = std::mem::take(&mut self.copilot);
                self.announce_other("Copilot", &before, &sessions);
                self.copilot = sessions;
                self.refresh_views();
            }
            Event::ProvidersFound(agents) => {
                self.providers_found = Some(agents);
                self.refresh_views();
            }
            Event::Mailbox(snap) => {
                let found = snap.root.as_ref().map(|r| r.display().to_string());
                if found.is_some() && found != self.mailbox_found && self.prefs.mailbox_dir.is_none() {
                    self.mailbox_found = found;
                    self.save();
                }
                self.mailbox = *snap;
                if let Some((_, answered)) = &mut self.mailbox_search {
                    *answered = true;
                }
                self.refresh_views();
            }
            Event::MailboxNote(note) => {
                self.mailbox_note = note;
                self.refresh_views();
            }
            Event::MailboxPasted(path) => {
                if let Some(path) = path {
                    // Into the settings as they are now: others may have changed meanwhile.
                    let mut p = self.prefs.clone();
                    p.mailbox_dir = Some(path);
                    self.set_prefs(p);
                    self.mailbox_note = None;
                } else {
                    self.mailbox_note = Some(i18n::t("No folder's path on the clipboard").into());
                }
                self.refresh_views();
            }
            Event::ForgeNote(note) => {
                // A token was saved or removed: ask again (its note goes with the answer).
                let poke = if note.as_ref().is_some_and(|(_, s)| s.tone == settings_window::Tone::Busy) {
                    self.forge_poke.fetch_add(1, Ordering::Relaxed) + 1
                } else {
                    self.forge_poke.load(Ordering::Relaxed)
                };
                self.forge_note = note.map(|(host, status)| (host, status, Instant::now(), poke));
                self.refresh_views();
            }
            Event::Extensions(snap) => {
                self.extensions = *snap;
                self.refresh_views();
            }
            Event::CopilotQuota(result) => {
                // A failed try keeps the last numbers; the settings say why.
                match result {
                    Ok(quota) => {
                        self.copilot_quota = quota;
                        self.copilot_error = None;
                        self.warn_copilot();
                    }
                    Err(why) => self.copilot_error = Some(why),
                }
                self.refresh_views();
            }
            Event::Snooze(until) => {
                self.snoozed_until = until;
                self.save();
                self.refresh_views();
            }
            Event::DemoPlan(i) if crate::demo::active() => {
                crate::demo::set_plan(i);
                self.start_fetch();
            }
            Event::DemoPlan(_) => {}
            Event::WidgetClick(hwnd) => {
                self.hide_tip();
                // A click on another taskbar's widget moves the flyout there.
                let here = self.widgets.is_active(hwnd);
                self.widgets.set_active(hwnd);
                if self.flyout.visible() && here {
                    self.flyout.hide();
                } else if self.flyout.visible() || !self.flyout.just_hidden() || !here {
                    // Fresh merge requests while the flyout is open.
                    self.forge_poke.fetch_add(1, Ordering::Relaxed);
                    self.show_flyout(true);
                }
            }
            Event::WidgetMenu(hwnd) => {
                self.hide_tip();
                self.widgets.set_active(hwnd);
            }
            Event::FlyoutMouse(pos) => self.flyout.set_mouse(pos),
            Event::FlyoutRightClick(x, y) => {
                // Like a right-click on its bubble: a finished session counts as seen.
                if let Some(id) = self.flyout.session_at(x, y) {
                    if self.sessions.mark_seen(&id, now_ms()) {
                        self.save();
                        self.refresh_views();
                    }
                }
            }
            Event::FlyoutClick(x, y) => {
                let action = self.flyout.hit(x, y);
                self.flyout_action(action);
            }
            Event::FlyoutFocus(step, rows) => {
                if self.flyout.move_focus(step, rows) {
                    self.show_flyout(false);
                }
            }
            Event::FlyoutInvoke(i, key) => {
                let action = self.flyout.invoke(i, &key);
                self.flyout_action(action);
            }
            Event::FlyoutFocusOn(i, key) => {
                if self.flyout.focus_on(i, &key) {
                    self.show_flyout(false);
                }
            }
            Event::StatsInvoke(i, key) => {
                let cmd = self.stats.invoke(i, &key);
                self.stats_command(cmd);
            }
            Event::StatsFocusOn(i, key) => self.stats.focus_on(i, &key),
            Event::FlyoutEnter => {
                let action = self.flyout.focused();
                self.flyout_action(action);
            }
            Event::FlyoutWheel(delta) => {
                if self.flyout.wheel(delta) {
                    self.show_flyout(false);
                }
            }
            Event::FlyoutHide => self.flyout.hide(),
            Event::FlyoutPaint => {
                if let Some(h) = self.flyout.hwnd {
                    // SAFETY: our own window.
                    let _ = unsafe { windows::Win32::Graphics::Gdi::InvalidateRect(Some(h), None, false) };
                }
            }
            Event::SetInterval(secs) => {
                self.interval = secs;
                settings::set_interval(secs);
                self.start_fetch();
            }
            Event::SetBars(bars) => {
                self.widget_options.bars = bars;
                settings::set_bars(bars);
                self.refresh_views();
            }
            Event::SetPlace(place) => {
                self.widget_options.place = place;
                settings::set_place(place);
                self.refresh_views();
            }
            Event::SetSolidBackground(on) => {
                self.widget_options.solid = on;
                settings::set_solid_background(on);
                self.refresh_views();
            }
            Event::SetTaskbars(t) => {
                if t == settings::Taskbars::Chosen && self.widget_options.chosen.is_empty() {
                    // Start from where the widget is now.
                    let shown = crate::taskbars::pick(
                        self.widgets.displays(),
                        self.widget_options.taskbars,
                        &self.widget_options.chosen,
                    );
                    self.widget_options.chosen = shown.iter().map(|d| d.id.clone()).collect();
                    settings::set_chosen_displays(&self.widget_options.chosen);
                }
                self.widget_options.taskbars = t;
                settings::set_taskbars(t);
                self.refresh_views();
            }
            Event::ToggleDisplay(id) => {
                let chosen = &mut self.widget_options.chosen;
                if let Some(i) = chosen.iter().position(|c| *c == id) {
                    // Keep at least one connected display.
                    let connected = |c: &String| self.widgets.displays().iter().any(|d| d.id == *c);
                    if chosen.iter().filter(|c| connected(c)).count() > 1 {
                        chosen.remove(i);
                    }
                } else {
                    chosen.push(id);
                }
                settings::set_chosen_displays(chosen);
                self.refresh_views();
            }
            Event::SetPrefs(p) => self.set_prefs(*p),
            Event::BubbleClick => {
                if let Some(id) = self.bubble.model.as_ref().map(|m| m.session_id.clone()) {
                    self.hide_bubble();
                    if let Some(url) = id.strip_prefix("url:") {
                        open_url(url);
                    } else if id == "stats:weeks" {
                        self.open_stats(stats_window::Page::Weeks);
                    } else if id.is_empty() {
                        // A limit warning: show the limits.
                        self.show_flyout(true);
                    } else {
                        self.open_session(&id);
                    }
                }
            }
            Event::BubbleDismiss => {
                // A finished session counts as seen, as if switched to; one that needs you
                // keeps that until you answer it. Other bubbles just close.
                if let Some(id) = self.bubble.model.as_ref().map(|m| m.session_id.clone()) {
                    self.hide_bubble();
                    if self.sessions.mark_seen(&id, now_ms()) {
                        self.save();
                        self.refresh_views();
                    }
                }
            }
            Event::BubbleMouse => {
                if self.bubble.visible() {
                    // SAFETY: our own window; re-setting the timer restarts it.
                    unsafe { SetTimer(Some(self.ctl), T_BUBBLE, BUBBLE_MS, None) };
                }
            }
            Event::BubbleTimeout => self.hide_bubble(),
            Event::OpenStats(id) => {
                let page = id.map_or(self.stats.overview(), stats_window::Page::Session);
                self.open_stats(page);
            }
            Event::OpenLive(id) => self.open_live(&id),
            Event::Live(input) => {
                let cmd = self.live.input(input);
                self.live_command(cmd);
            }
            Event::LiveFeed(f) => {
                let (generation, feed) = *f;
                // From the watch of the session shown, while it's shown.
                if generation == self.live_gen && self.live_watch.is_some() && self.live.visible() {
                    self.live.set_feed(feed);
                }
            }
            Event::StatsClick(x, y) => {
                let cmd = self.stats.click(x, y);
                self.stats_command(cmd);
            }
            Event::StatsFocus(step) => self.stats.move_focus(step),
            Event::StatsEnter => {
                let cmd = self.stats.activate();
                self.stats_command(cmd);
            }
            Event::StatsSpace => {
                let cmd = self.stats.space();
                self.stats_command(cmd);
            }
            Event::StatsBack => {
                let cmd = self.stats.back();
                self.stats_command(cmd);
            }
            Event::StatsType(text) => self.stats.type_text(&text),
            Event::StatsBackspace => {
                // Deletes from the search, else goes back.
                if !self.stats.backspace() {
                    let cmd = self.stats.back();
                    self.stats_command(cmd);
                }
            }
            Event::StatsEscape => {
                // Clears the search, else closes.
                if !self.stats.clear_search() {
                    self.stats.close();
                    self.stats_closed_at = Some(now_ms());
                }
            }
            Event::StatsScroll(dy) => self.stats.scroll_by(dy),
            Event::StatsTick => self.stats.tick(),
            Event::StatsWheel(delta) => self.stats.wheel(delta),
            Event::StatsData(d) => {
                let (page, data) = *d;
                // The weeks that are over stay as they were counted now.
                if let stats_window::Data::Weeks(weeks) = &data {
                    self.save_weeks(weeks);
                }
                // Closed before it came (Escape while "All time" loads): not kept in the
                // hidden window, where nothing would free it until it opens again.
                if self.stats.visible() {
                    self.stats.set_data(&page, data);
                }
            }
            Event::StatsMouse(pos) => self.stats.set_mouse(pos),
            Event::StatsPaint => {
                if let Some(h) = self.stats.hwnd {
                    // SAFETY: our own window.
                    let _ = unsafe { windows::Win32::Graphics::Gdi::InvalidateRect(Some(h), None, false) };
                }
            }
            Event::StatsClose => {
                self.stats.close();
                self.stats_closed_at = Some(now_ms());
            }
            Event::OpenSettings => {
                self.flyout.hide();
                // The folders may be on a slow drive: looked up on a thread, shown when known.
                let ctl = SendHwnd::new(self.ctl);
                std::thread::spawn(move || {
                    let agents = settings_window::Agents {
                        claude: usage::config_dir().is_dir(),
                        codex: codex::home().is_some(),
                        copilot: copilot::home().is_some(),
                    };
                    post_boxed(ctl, POSTED_PROVIDERS, agents)
                });
                self.autostart = settings::autostart();
                let model = self.settings_model();
                let (anchor, dpi) = self.widgets.anchor().unwrap_or((RECT::default(), 96));
                self.settings.open(model, anchor, dpi);
            }
            Event::SettingsPage(i) => self.settings.set_page(i),
            Event::SettingsForm(form) => self.settings.set_form(form),
            Event::SettingsFill(values) => self.settings.fill(&values),
            Event::SettingsMouse(pos) => self.settings.set_mouse(pos),
            Event::SettingsFocus(step, tab) => self.settings.move_focus(step, tab),
            Event::SettingsFieldFocus => self.settings.field_focused(),
            Event::SettingsFocusOn(i, key) => self.settings.focus_on(i, &key),
            Event::SettingsPaint => {
                if let Some(h) = self.settings.hwnd {
                    // SAFETY: our own window.
                    let _ = unsafe { windows::Win32::Graphics::Gdi::InvalidateRect(Some(h), None, false) };
                }
            }
            Event::SettingsRescale => self.settings.rescale(),
            Event::SettingsClose => self.settings.close(),
            // Escape closes an open drop-down list, else the window.
            Event::SettingsEscape => {
                if !self.settings.close_select() {
                    self.settings.close();
                }
            }
            Event::AutostartChanged(on) => {
                self.autostart = on;
                self.refresh_views();
            }
            Event::Web(report) => self.on_web(*report),
            Event::WebFeed(feed) => {
                let (id, watch, feed) = *feed;
                self.on_web_feed(&id, watch, feed);
            }
            Event::WebJob(job) => {
                let (job, reply, deadline) = *job;
                self.on_web_job(job, reply, deadline);
            }
            Event::LiveDialog(read) => {
                let (id, dialog, started) = *read;
                self.on_live_dialog(id, dialog, started);
            }
            Event::LiveAnswered(answered) => {
                let (id, label, typed) = *answered;
                self.on_live_answered(&id, &label, &typed);
            }
            Event::WebTyped(typed) => {
                let (job, typed) = *typed;
                self.on_web_typed(&job, &typed);
            }
            Event::WebCommand(command) => self.send_web(command),
            Event::WebDialog(dialog) => self.on_web_dialog(&dialog),
            Event::ClearWebActivity => {
                self.web_activity.clear();
                self.save();
                self.refresh_settings();
            }
            Event::WebNote(note) => {
                self.web_note = note;
                self.refresh_settings();
            }
            Event::OpenPair => self.open_pair(),
            Event::Pair(input) => {
                let command = self.pair.input(input);
                self.pair_command(command);
            }
            Event::TrackingChanged(state) => {
                if state == tracking::State::Off {
                    self.sessions.unhook();
                }
                self.tracking = state;
                self.refresh_views();
            }
            Event::Exit => {
                self.save();
                self.writer.flush();
                // The web companion stops listening (its thread waits for the server's).
                self.send_web(crate::web::companion::Command::Stop);
                // Say offline and disconnect (the broker's last will covers it otherwise).
                if self.mqtt_broker.is_some() {
                    let _ = self.mqtt.send(crate::mqtt::Command::Stop);
                    std::thread::sleep(Duration::from_millis(300));
                }
                // SAFETY: destroying our own windows; WM_DESTROY handlers don't touch app state.
                unsafe {
                    for h in self.widgets.hwnds() {
                        let _ = DestroyWindow(h);
                    }
                    if let Some(h) = self.flyout.hwnd {
                        let _ = DestroyWindow(h);
                    }
                    let _ = DestroyWindow(self.ctl);
                }
            }
        }
    }

    /// Does what a click on a flyout's area does (or Enter on it).
    fn flyout_action(&mut self, action: Option<flyout::Action>) {
        match action {
            Some(flyout::Action::Session(id)) => self.open_session(&id),
            Some(flyout::Action::Hide(id)) => {
                if self.sessions.hide(&id, now_ms()) {
                    self.save();
                    self.refresh_views();
                }
            }
            Some(flyout::Action::UnhideAll) => {
                if self.sessions.unhide_all() {
                    self.save();
                    self.refresh_views();
                }
            }
            Some(flyout::Action::Refresh) => dispatch(Event::Refresh),
            Some(flyout::Action::Settings) => dispatch(Event::OpenSettings),
            Some(flyout::Action::Stats(id)) => dispatch(Event::OpenStats(id)),
            Some(flyout::Action::Live(id)) => dispatch(Event::OpenLive(id)),
            Some(flyout::Action::Pin(id)) => {
                self.pinned = if self.pinned.as_deref() == Some(id.as_str()) { None } else { Some(id) };
                self.save();
                self.refresh_views();
            }
            Some(flyout::Action::Open(url)) => {
                self.flyout.hide();
                open_url(&url);
            }
            Some(flyout::Action::MoreSessions) => {
                self.flyout.set_expanded(true);
                self.show_flyout(false);
            }
            Some(flyout::Action::FewerSessions) => {
                self.flyout.set_expanded(false);
                self.show_flyout(false);
            }
            Some(flyout::Action::SkipUpdate(version)) => {
                self.update_skipped = Some(version);
                self.save();
                self.refresh_views();
            }
            Some(flyout::Action::HideHooksTip) => {
                self.set_prefs(settings::Prefs { hooks_tip: false, ..self.prefs.clone() });
                self.refresh_views();
            }
            Some(flyout::Action::EnableTracking) => {
                self.flyout.hide();
                // Asks for confirmation (a modal dialog), so it runs outside event handling.
                // SAFETY: posting to our own window.
                let _ = unsafe { PostMessageW(Some(self.ctl), WM_APP_ENABLE_TRACKING, WPARAM(0), LPARAM(0)) };
            }
            // Days of the weekly bar only show their numbers.
            Some(flyout::Action::Folder(path)) => {
                self.flyout.hide();
                stats_window::explore(&path, false);
            }
            Some(flyout::Action::EndHush) => match self.hush() {
                settings::Hush::Snoozed => {
                    self.snoozed_until = None;
                    self.save();
                    self.refresh_views();
                }
                settings::Hush::Muted => {
                    self.set_prefs(settings::Prefs { muted: false, ..self.prefs.clone() });
                }
                settings::Hush::None => {}
            },
            Some(flyout::Action::Day(_) | flyout::Action::Note) | None => {}
        }
    }

    // ---------- usage ----------

    fn start_fetch(&mut self) {
        if self.fetching {
            return;
        }
        // The server asked to wait (Retry-After): not before then, whoever asks.
        if let Some(wait) = self.fetch_not_before.and_then(|t| t.checked_duration_since(Instant::now())) {
            self.schedule_fetch(wait.as_secs().max(1) as u32);
            return;
        }
        self.fetching = true;
        // SAFETY: our own window and timer id.
        let _ = unsafe { KillTimer(Some(self.ctl), T_FETCH) };
        let ctl = SendHwnd::new(self.ctl);
        if crate::demo::active() {
            let usage = Ok(crate::demo::usage(now()));
            post_boxed(
                ctl,
                POSTED_FETCHED,
                Fetched { usage, plan: Some(crate::demo::plan().into()), plan_tried: true },
            );
            return;
        }
        let dir = self.config_dir.clone();
        let plan_due = timefmt::due(self.plan_checked, PLAN_EVERY_SECS, now());
        std::thread::spawn(move || {
            let usage = usage::fetch(&dir);
            let plan_tried = plan_due && usage.is_ok();
            let plan = if plan_tried { usage::fetch_plan(&dir).ok() } else { None };
            post_boxed(ctl, POSTED_FETCHED, Fetched { usage, plan, plan_tried });
        });
    }

    fn schedule_fetch(&self, secs: u32) {
        // SAFETY: our own window; re-setting a timer id replaces it.
        unsafe { SetTimer(Some(self.ctl), T_FETCH, secs.saturating_mul(1000), None) };
    }

    fn on_fetched(&mut self, r: Fetched) {
        self.fetching = false;
        if r.plan.is_some() {
            self.plan = r.plan;
            self.plan_checked = Some(now());
        } else if r.plan_tried {
            // Failed: the plan stays as it was, and the next try waits a while.
            self.plan_checked = Some(now() - PLAN_EVERY_SECS + PLAN_RETRY_SECS);
        }
        let mut retry_after = None;
        match r.usage {
            Ok(u) => {
                if let Some(w) = u.weekly {
                    // The percentage fell, or jumped, within its window: likely the
                    // plan changed (a bigger limit, or a smaller one). Its name is
                    // asked for only every few hours: now, with the next refresh.
                    if forecast::plan_may_have_changed(self.history.last(), w.used, w.resets_at) {
                        self.plan_checked = None;
                    }
                    forecast::record(
                        &mut self.history,
                        forecast::Sample { at: now(), used: w.used, resets_at: w.resets_at, plan: self.plan.clone() },
                    );
                    // A window that just ended: saved with its days, as they were split.
                    let split = (self.prefs.daily_budget, self.prefs.day_budgets);
                    if !crate::demo::active() {
                        forecast::save_limit_weeks(
                            &mut self.limit_weeks,
                            &self.history,
                            now(),
                            split,
                            &timefmt::utc_offset,
                        );
                    }
                }
                // A window that reset since the last tick: said now, while the old
                // numbers still show it was nearly used up (the new ones are at 0).
                self.announce_freed();
                self.usage = Some(u);
                self.fetched_at = Some(now());
                self.error = None;
                self.claude_absent = false;
                self.rate_limited = 0;
                self.warn_limits();
                self.save();
            }
            // Not used here: no limits, and nothing wrong. Looked for again with each refresh.
            Err(FetchError::NotUsed) => {
                self.claude_absent = true;
                self.usage = None;
                self.error = None;
                self.rate_limited = 0;
            }
            Err(e) => {
                self.claude_absent = false;
                self.rate_limited = match e {
                    FetchError::RateLimited(after) => {
                        retry_after = after;
                        self.rate_limited + 1
                    }
                    _ => 0,
                };
                self.error = Some(e);
            }
        }
        self.fetch_not_before =
            retry_after.map(|s| Instant::now() + Duration::from_secs(u64::from(s.min(MAX_RETRY_AFTER_SECS))));
        self.schedule_fetch(fetch_wait(self.interval, self.rate_limited, retry_after));
        self.refresh_views();
    }

    fn stale(&self) -> bool {
        self.error.is_some() && timefmt::due(self.fetched_at, STALE_AFTER_SECS, now())
    }

    // ---------- sessions ----------

    fn housekeeping(&mut self) {
        let at = now_ms();
        if self.stats_closed_at.is_some_and(|t| at - t > STATS_KEEP_MS) {
            // Statistics not looked at for a while: free what they read.
            // On a thread: it waits for a transcript another thread may be reading.
            std::thread::spawn(crate::stats::forget);
            self.stats_closed_at = None;
        }
        let changed = self.sessions.retain_alive(|s| match (&s.distro, s.claude_pid) {
            // WSL sessions are checked by the collector, inside the distribution.
            (Some(_), _) => true,
            (None, Some(pid)) => win::process_alive(pid, s.claude_started),
            // Without a pid we can't tell; drop it after a day without events.
            (None, None) => at - s.updated_ms < 24 * 3600 * 1000,
        });
        // The activity log's old entries go also while no phone does anything (on start too).
        let pruned = self.web_activity.prune(at);
        if changed || pruned {
            self.save();
        }
        if pruned {
            self.refresh_settings();
        }
        self.request_snapshot(false);
        // A limit window just reset: fetch fresh numbers instead of waiting.
        let reset_passed = self.usage.is_some_and(|u| {
            [u.five_hour, u.weekly]
                .iter()
                .flatten()
                .any(|l| l.resets_at.is_some_and(|t| t <= now() && self.fetched_at.is_some_and(|f| f < t)))
        });
        if reset_passed && self.error.is_none() {
            self.start_fetch();
        }
        self.refresh_views();
    }

    /// Asks the collector for fresh session data.
    fn request_snapshot(&self, force: bool) {
        let known = self
            .sessions
            .iter()
            .map(|s| collector::Known { id: s.id.clone(), cwd: s.cwd.clone(), distro: s.distro.clone() })
            .collect();
        let _ = self.collector.send(collector::Request {
            known,
            force,
            transcripts: self.prefs.transcripts,
            wsl: self.prefs.wsl,
            gpg: self.prefs.gpg_timer,
        });
    }

    fn on_snapshot(&mut self, snap: Snapshot) {
        // As of when the lists were read: a pass can take a while after that.
        let at = if snap.listed_at_ms > 0 { snap.listed_at_ms } else { now_ms() };
        self.awaiting_snapshot = false;
        let before = self.statuses();
        let mut changed = self.sessions.sync(&snap.listed, at);
        changed |= self.sessions.retain_wsl(&snap.wsl_running, &snap.wsl_scanned, &snap.listed);
        for (id, stats) in snap.stats {
            changed |= self.sessions.set_stats(&id, stats);
        }
        for (id, name) in snap.workspaces {
            changed |= self.sessions.set_workspace(&id, name);
        }
        // Its transcripts were read in this pass: a push about a change it shows can carry the reply.
        self.read_at = Some(at);
        self.announce(&before);
        self.read_at = None;
        self.send_away(Some(at));
        if let Some(reading) = snap.gpg {
            if self.gpg.update(reading, now()) {
                self.save();
            }
        }
        if snap.gpg_check.is_some() {
            self.gpg_check = snap.gpg_check;
        }
        if let Some(archived) = &snap.archived {
            changed |= self.sessions.set_archived(archived);
        }
        if snap.vscode_exe.is_some() {
            self.vscode_exe = snap.vscode_exe;
        }
        if changed {
            self.save();
        }
        self.refresh_views();
    }

    /// Marks a finished session as seen once its VS Code window has been in
    /// front for a moment after it finished (see `vscode::seen_in`).
    fn notice_focus(&mut self) {
        let window = if crate::demo::active() { None } else { win::foreground_window() };
        let Some((hwnd, _, title)) = window.filter(|(_, pid, _)| self.is_vscode(*pid)) else {
            self.focus = None;
            return;
        };
        // A new window or tab (the title names the active editor) starts again.
        let since = match &self.focus {
            Some((h, t, since)) if *h == hwnd && *t == title => *since,
            _ => Instant::now(),
        };
        self.focus = Some((hwnd, title, since));
        if since.elapsed() < FOCUS_SEEN {
            return;
        }
        let at = now_ms();
        let finished = FOCUS_SEEN.as_millis() as i64;
        let unseen: Vec<vscode::Unseen> = self
            .sessions
            .iter()
            .filter(|s| s.status == Status::Done && s.in_vscode() && s.done_at.is_some_and(|d| at - d >= finished))
            .map(|s| vscode::Unseen {
                id: &s.id,
                window: s.workspace.as_deref().unwrap_or_else(|| s.project()),
                title: s.description(),
            })
            .collect();
        let Some((_, title, _)) = &self.focus else { return };
        let seen: Vec<String> = vscode::seen_in(title, &unseen).into_iter().map(str::to_string).collect();
        let mut changed = false;
        for id in seen {
            changed |= self.sessions.mark_seen(&id, at);
        }
        if changed {
            self.save();
            self.refresh_views();
        }
    }

    /// Whether process `pid` is VS Code (remembered per pid).
    fn is_vscode(&mut self, pid: u32) -> bool {
        if self.vscode_pids.len() > 64 {
            self.vscode_pids.clear();
        }
        *self.vscode_pids.entry(pid).or_insert_with(|| {
            win::process_image(pid)
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()))
                .is_some_and(|n| n == "code.exe" || n == "code - insiders.exe")
        })
    }

    // ---------- manual refresh ----------

    /// Reloads usage and sessions now, unless that just happened.
    fn manual_refresh(&mut self) {
        if self.refresh_state() != flyout::Refresh::Ready {
            return;
        }
        self.refresh_started = Some(Instant::now());
        self.awaiting_snapshot = true;
        self.copilot_poke.store(true, Ordering::Relaxed);
        self.start_fetch();
        self.request_snapshot(true);
        self.refresh_views();
    }

    /// Kept statistics: soon after start and then every 6 hours, the numbers
    /// of transcripts that changed are saved (`keep`), on a background thread.
    fn keep_stats(&mut self) {
        crate::keep::set_enabled(self.prefs.keep_stats);
        if !self.prefs.keep_stats || self.started.elapsed() < KEEP_AFTER {
            return;
        }
        if self.kept_at.is_some_and(|t| t.elapsed() < KEEP_EVERY) || self.keeping.load(Ordering::Relaxed) {
            return;
        }
        self.kept_at = Some(Instant::now());
        self.keeping.store(true, Ordering::Relaxed);
        let keeping = self.keeping.clone();
        let config_dir = self.config_dir.clone();
        let wsl = self.prefs.wsl && !crate::demo::active();
        std::thread::spawn(move || {
            win::background_thread();
            let mut roots = vec![crate::registry::Source { distro: None, config_dir }];
            if wsl {
                for d in crate::registry::wsl_running().unwrap_or_default() {
                    roots.extend(crate::registry::wsl_sources(&d));
                }
            }
            if crate::keep::keep_all(&roots, now()) > 0 {
                // Reading transcripts took memory the app no longer needs.
                win::trim_heap();
            }
            keeping.store(false, Ordering::Relaxed);
        });
    }

    // ---------- animation ----------

    /// Seconds on the animation clock.
    fn clock(&self) -> f32 {
        self.started.elapsed().as_secs_f32()
    }

    /// Listed as done: finished and not seen, or finished (or seen) within `DONE_STAYS_MS`.
    fn finished(&self, s: &Session, at_ms: i64) -> bool {
        self.listed(s) && (s.status == Status::Done || s.recently_done(at_ms, DONE_STAYS_MS))
    }

    /// Pulse (0 to 1) for things in the flyout that ask for attention.
    fn pulse(&self) -> f32 {
        if !self.prefs.animations {
            return 0.5;
        }
        let wave = 0.5 + 0.5 * (self.clock() * std::f32::consts::TAU / PULSE_SECS).sin();
        (wave * 20.0).round() / 20.0
    }

    /// Whether anything on screen is moving: the refresh spinner, the
    /// needs-you dot, or an expiring cache timer in the open flyout.
    fn wants_animation(&self) -> bool {
        if !self.prefs.animations {
            return false;
        }
        let cache_warning = || {
            let t = now();
            self.sessions.iter().any(|s| {
                self.listed(s) && s.stats.cache_expires_at.is_some_and(|e| e > t && e - t <= flyout::CACHE_WARN_SECS)
            })
        };
        let at = now_ms();
        let done_expiring = || self.sessions.iter().any(|s| self.finished(s, at) && self.cache_expiring(s));
        self.refresh_state().is_busy()
            || (self.settings.visible() && self.mailbox_searching())
            || self.shining()
            || self.waiting().next().is_some()
            || self.others_waiting().next().is_some()
            || done_expiring()
            || (self.flyout.visible() && cache_warning())
    }

    /// Tells the merge and pull request reader which folders the sessions are in.
    fn update_forge_folders(&self) {
        let mut folders: Vec<String> = self.sessions.iter().filter(|s| self.listed(s)).map(|s| s.cwd.clone()).collect();
        folders.extend(self.other_sessions().map(|(s, _)| s.cwd.clone()));
        folders.retain(|f| !f.is_empty());
        folders.sort();
        folders.dedup();
        if let Ok(mut current) = self.forge_folders.lock() {
            if *current != folders {
                *current = folders;
                self.forge_poke.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// The Ultra plan's name shines while the user looks at it: the mouse on a
    /// widget, or the flyout open.
    fn shining(&self) -> bool {
        self.prefs.animations
            && self.plan.as_deref().is_some_and(|p| crate::plan::tier(p) == crate::plan::Tier::Ultra)
            && ((self.widgets.hovered().is_some() && !self.prefs.slim) || self.flyout.visible())
    }

    fn plan_shine(&self) -> Option<f32> {
        if self.shining() { crate::plan::shine(self.clock()) } else { None }
    }

    /// Starts or stops the animation timer as needed.
    fn update_animation(&mut self) {
        let wanted = self.wants_animation();
        if wanted != self.animating {
            self.animating = wanted;
            // SAFETY: our own window and timer id.
            unsafe {
                if wanted {
                    SetTimer(Some(self.ctl), T_ANIMATION, ANIMATION_MS, None);
                } else {
                    let _ = KillTimer(Some(self.ctl), T_ANIMATION);
                }
            }
        }
    }

    fn open_session(&mut self, id: &str) {
        self.flyout.hide();
        if id.starts_with("copilot:") {
            let why = i18n::t("Copilot sessions can't be switched to from here yet.");
            post_boxed(SendHwnd::new(self.ctl), POSTED_SWITCHED, Err::<(), String>(why.into()));
            return;
        }
        if id.starts_with("codex:") {
            let ctl = SendHwnd::new(self.ctl);
            let why = i18n::t(
                "Codex sessions can't be switched to from here yet: Codex doesn't say which terminal runs them.",
            );
            post_boxed(ctl, POSTED_SWITCHED, Err::<(), String>(why.into()));
            return;
        }
        let Some(s) = self.sessions.get(id) else { return };
        let target = s.in_vscode().then(|| vscode_switch::Target {
            session_id: s.id.clone(),
            cwd: s.cwd.clone(),
            ide_pid: s.ide_pid,
            distro: s.distro.clone(),
        });
        // A terminal on Windows: its console. In WSL, the console its terminal is on Windows,
        // found from inside the distribution (`terminal::console_of`).
        let terminal = match (s.in_vscode(), &s.distro) {
            (false, None) => s.claude_pid.map(|pid| crate::terminal::Place::Windows(pid, s.claude_started)),
            (false, Some(_)) => self.session_terminal(id),
            (true, _) => None,
        };
        let cwd = s.cwd.clone();
        let in_wsl = s.distro.is_some();
        if self.sessions.mark_seen(id, now_ms()) {
            self.save();
            self.refresh_views();
        }
        let ctl = SendHwnd::new(self.ctl);
        let dir = self.config_dir.clone();
        match target {
            Some(_) if crate::demo::active() => post_boxed(
                ctl,
                POSTED_SWITCHED,
                Err::<(), String>(i18n::t("Demo mode: this would now open the session in VS Code.").into()),
            ),
            Some(t) => {
                std::thread::spawn(move || post_boxed(ctl, POSTED_SWITCHED, vscode_switch::switch_to(&dir, &t)));
            }
            None => match terminal {
                Some(_) if crate::demo::active() => post_boxed(
                    ctl,
                    POSTED_SWITCHED,
                    Err::<(), String>(i18n::t("Demo mode: this would now switch to the session's terminal.").into()),
                ),
                Some(place) => {
                    std::thread::spawn(move || {
                        let switched = match crate::terminal::console_of(&place) {
                            Ok((pid, _)) => crate::terminal::switch_to(pid, &cwd),
                            Err(_) => Err(i18n::t("This session's terminal wasn't found.").to_string()),
                        };
                        post_boxed(ctl, POSTED_SWITCHED, switched);
                    });
                }
                None => {
                    let why = if in_wsl {
                        i18n::t("This session runs in a terminal in WSL, so it can't be switched to from here.")
                    } else {
                        i18n::t("This session runs in a terminal Trayward can't find.")
                    };
                    post_boxed(ctl, POSTED_SWITCHED, Err::<(), String>(why.into()));
                }
            },
        }
    }

    /// One frame of the animations (30 a second while a session needs you,
    /// a refresh runs or the plan shines): only what animates is drawn again,
    /// the widget and the open flyout. Everything else follows the events
    /// and the once-a-second tick, through [`Self::refresh_views`].
    fn animate(&mut self) {
        let m = self.widget_model();
        self.widgets.redraw(&m, &self.widget_options);
        if self.settings.visible() && self.mailbox_search.is_some() {
            let model = self.settings_model();
            self.settings.set_model(model);
            if !self.mailbox_searching() {
                self.mailbox_search = None;
            }
        }
        if self.flyout.visible() {
            self.show_flyout(false);
        }
        self.update_animation();
    }

    fn refresh_views(&mut self) {
        let m = self.widget_model();
        self.widgets.update(&m, &self.widget_options);
        self.update_forge_folders();
        if self.tip.visible() {
            if self.widgets.hovered().is_some() {
                self.show_tip();
            } else {
                // Its widget is gone (Explorer restarted, a display was removed).
                self.hide_tip();
            }
        }
        // UI Automation is needed for the bars' room, for clocks on other taskbars
        // and for the Widgets button.
        let uia = needs_uia(&self.widget_options) || self.widgets.beyond_main();
        self.uia_active.store(uia, Ordering::Relaxed);
        if self.flyout.visible() {
            self.show_flyout(false);
        }
        if self.stats.visible() {
            let model = self.stats_model();
            self.stats.set_model(model);
        }
        if self.live.visible() {
            // Switched off: closed. A session that ended keeps what it showed last.
            match (self.live_on(), self.live_model()) {
                (false, _) => {
                    let closed = self.live.input(live_window::Input::Close);
                    self.live_command(closed);
                }
                (true, Some(model)) => {
                    self.live.set_model(model);
                    self.look_live();
                }
                (true, None) => {}
            }
        }
        if self.settings.visible() {
            let model = self.settings_model();
            self.settings.set_model(model);
        }
        self.refresh_pair();
        self.publish_web();
        self.publish_mqtt_state();
        self.update_animation();
    }

    /// Saves the state soon, on the writer's thread.
    fn save(&self) {
        self.writer.save(store::Saved {
            usage: self.usage,
            fetched_at: self.fetched_at,
            plan: self.plan.clone(),
            history: self.history.clone(),
            sessions: self.sessions.clone(),
            warned: self.warned.clone(),
            snoozed_until: self.snoozed_until,
            pinned: self.pinned.clone(),
            summary_week: self.summary_week,
            weeks: self.weeks.clone(),
            limit_weeks: self.limit_weeks.clone(),
            update_checked: self.update_checked,
            update_announced: self.update_announced.clone(),
            update: self.update.clone(),
            update_skipped: self.update_skipped.clone(),
            gpg_unlocked: self.gpg.saved,
            mailbox_found: self.mailbox_found.clone(),
            web_devices: self.web_devices.clone(),
            web_activity: self.web_activity.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_longer_after_rate_limits() {
        assert_eq!(fetch_wait(120, 0, None), 120);
        // Doubled for each one in a row, up to the longest wait.
        assert_eq!(fetch_wait(120, 1, None), 240);
        assert_eq!(fetch_wait(120, 9, None), MAX_BACKOFF_SECS);
        // At least what the server asked for, within reason.
        assert_eq!(fetch_wait(120, 1, Some(600)), 600);
        assert_eq!(fetch_wait(120, 1, Some(30)), 240);
        assert_eq!(fetch_wait(120, 1, Some(999_999)), MAX_RETRY_AFTER_SECS);
        // An interval above the longest back-off stays.
        assert_eq!(fetch_wait(1800, 3, None), 1800);
    }

    fn reading(cached: bool, agent: Option<u32>) -> collector::GpgReading {
        collector::GpgReading { cached, agent, agent_started: None, default_ttl: 600, max_ttl: 7200, last_commit: None }
    }

    #[test]
    fn gpg_timer_counts_from_the_unlocking() {
        let mut g = GpgTimer::default();
        assert!(!g.update(reading(false, Some(7)), 1000));
        assert!(!g.view(1000).unwrap().unlocked);
        // Unlocked: the 10 minutes run from now, and that's worth saving.
        assert!(g.update(reading(true, Some(7)), 1030));
        assert_eq!(g.saved, Some((7, 1030)));
        assert_eq!(g.view(1100).unwrap().left, Some(530));
        // A commit restarts the 10 minutes; the 2 hours still count from unlocking.
        g.update(collector::GpgReading { last_commit: Some(8000), ..reading(true, Some(7)) }, 8000);
        let v = g.view(8100).unwrap();
        assert_eq!((v.left, v.total), (Some(130), 7200));
        // Locked again: nothing to save.
        assert!(g.update(reading(false, Some(7)), 9000));
        assert_eq!(g.saved, None);
    }

    #[test]
    fn gpg_timer_remembers_across_restarts() {
        // The last run saw agent 7 unlock the key at 1000.
        let fresh = || GpgTimer { saved: Some((7, 1000)), ..GpgTimer::default() };
        let mut g = fresh();
        assert!(!g.update(reading(true, Some(7)), 2000));
        assert_eq!(g.view(2000).unwrap().left, None, "10 minutes after unlocking, nothing signed: past the estimate");
        let mut g = fresh();
        g.update(collector::GpgReading { max_ttl: 28_800, default_ttl: 28_800, ..reading(true, Some(7)) }, 2000);
        assert_eq!(g.view(2000).unwrap().left, Some(27_800));
        // Another agent: the saved time is someone else's.
        let mut g = fresh();
        g.update(reading(true, Some(8)), 2000);
        assert_eq!(g.unlocked_at, None);
        // Unknown, but the agent started at 1500: at least until 1500 + 2 hours.
        let mut g = GpgTimer::default();
        g.update(collector::GpgReading { agent_started: Some(1500), ..reading(true, Some(7)) }, 2000);
        let v = g.view(2000).unwrap();
        assert_eq!((v.left, v.at_least), (Some(6700), true));
        // A saved time from before the agent started belongs to an older agent with the same pid.
        let mut g = fresh();
        g.update(collector::GpgReading { agent_started: Some(1500), ..reading(true, Some(7)) }, 2000);
        assert_eq!(g.unlocked_at, None);
        // An agent restarted between two looks and already unlocked again.
        let mut g = GpgTimer::default();
        g.update(reading(true, Some(7)), 1000);
        g.update(reading(true, Some(9)), 1030);
        assert_eq!(g.unlocked_at, Some(1030));
    }
}
