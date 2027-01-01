//! The app: its state, the loop that runs it, and what it does with each event. What it
//! decides is the core's (when to refresh, which warnings and announcements come, which
//! sessions show and in what order); this runs it on Linux. Readers run on threads of
//! their own (the usage on one per refresh, the sessions on the core's collector) and send
//! their results here; the loop also answers the tray over D-Bus, and sends without
//! waiting for answers, so nothing in it waits long.

use crate::flyout::{self, Flyout};
use crate::i18n::{f, t};
use crate::notify::{self, Dot, Popup, Sound};
use crate::prefs::{Popups, Prefs};
use crate::switch::{self, Way};
use crate::tray::Item;
use crate::view::{self, Action, Request, Row, View};
use crate::{autostart, hooks, idle, signals, state};
use dbus::blocking::LocalConnection;
use dbus::blocking::stdintf::org_freedesktop_dbus::RequestNameReply;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use trayward_core::away;
use trayward_core::hook::HookMessage;
use trayward_core::mqtt;
use trayward_core::provider::Provider;
use trayward_core::push;
use trayward_core::refresh::{self, Refresh};
use trayward_core::registry::Source;
use trayward_core::sessions::{self, Status};
use trayward_core::sounds::{self as chimes, Kind};
use trayward_core::terminal::jobs;
use trayward_core::update::{self, Release};
use trayward_core::usage::{self, FetchError, Usage};
use trayward_core::{
    alerts, codex, collector, copilot, demo, forecast, forge, gpg, keep, limits, os, snooze, stats, status, store,
    timefmt, tracking, vscode, vscode_state, web,
};

mod act;
mod files;
mod network;
mod news;
mod run;
mod show;
#[cfg(test)]
mod tests;
pub use run::main;

/// Kept statistics are saved this long after the start, then this often (as on Windows).
const KEEP_AFTER: Duration = Duration::from_secs(60);
const KEEP_EVERY: Duration = Duration::from_secs(6 * 3600);
/// The view is made again at least this often: its times (resets, "now") move on.
const VIEW_EVERY: Duration = Duration::from_secs(1);
/// Codex's limits are looked at for a warning when it reported new ones, then this often: the next
/// one that's due, and one held back by a snooze.
const CODEX_WARN_EVERY: Duration = Duration::from_secs(60);

/// Unix seconds now.
fn now() -> i64 {
    os::now_ms() / 1000
}

/// What's left to do on the loop with what was done off it.
type Then = Box<dyn FnOnce(&mut App, &LocalConnection) + Send>;

/// A session that came to need the user or got done, as it's told ([`App::tell`]): the
/// notification's headline and body, the session's name for MQTT, and whose last reply may go
/// to the phone.
struct News {
    headline: String,
    body: String,
    status: Status,
    name: Option<String>,
    reply_of: Option<String>,
    /// Its last reply, when that was read with the change (Codex).
    reply: Option<String>,
}

/// What the readers send the loop.
enum Event {
    /// The usage, whether the plan's name was asked for, and the name.
    Fetched(Result<Usage, FetchError>, refresh::Plan),
    Snapshot(Box<collector::Snapshot>),
    /// A hook's event: a session's state as it changes (`hooks.rs`).
    Hook(Box<HookMessage>),
    /// The week the summary is for (its Monday), and the week before it as counted.
    Week(i64, Box<alerts::Week>),
    /// What was read from the Secret Service, and for which reading (`App::secrets_asked`).
    Secrets(u64, Box<Secrets>),
    /// Whether something Trayward keeps is in a locked keyring.
    KeyringLocked(bool),
    /// How the connection to the MQTT broker goes.
    Mqtt(mqtt::Status),
    /// What Codex's files say: its limits, plan and sessions.
    Codex(Box<codex::Snapshot>),
    /// Copilot's agent's sessions.
    Copilot(Vec<codex::Session>),
    /// Copilot's monthly limit, as `gh` answered.
    CopilotQuota(copilot::QuotaResult),
    /// What the web companion reports.
    Web(Box<web::companion::Report>),
    /// A live view's feed for the page: the session, the watch's number, the feed.
    WebFeed(String, u64, serde_json::Value),
    /// A phone's job for a session's terminal, where to say what became of it, and by when it
    /// must start (the server stops waiting then).
    WebJob(Box<web::page::Job>, crate::send::Reply, Instant),
    /// A job's keys are through: what they did.
    WebTyped(Box<(web::page::Job, trayward_core::terminal::Typed)>),
    /// A dialog read for a phone (for the activity log: what an answer to it approved).
    WebDialog(Box<web::screen::Dialog>),
    /// What GitLab and GitHub say of the sessions' branches and the user's requests.
    Forge(Box<forge::Snapshot>),
    /// The system monitor's second.
    Monitor(Box<trayward_core::sysmon::Sample>),
    /// The session mailbox now.
    Mailbox(Box<trayward_core::mailbox::Snapshot>),
    /// GitHub's answer to the update check.
    Update(Box<Result<Option<Release>, String>>),
    /// The user's own extensions' folder now.
    Extensions(Box<trayward_core::extensions::Snapshot>),
    /// The live view's session's dialog as read (none found), by the read with that number.
    LiveDialog(String, Option<Box<trayward_core::web::screen::Dialog>>, u64),
    /// An answer picked in the live view is through: the session, the option, what the keys did.
    LiveAnswered(Box<(String, String, trayward_core::terminal::Typed)>),
    /// Work done off the loop (files read or written, see [`App::off_loop`]): what's left to do
    /// with its result, on the loop.
    Then(Then),
}

impl Event {
    /// What the tray hears of a phone's job done on its thread.
    fn after(after: crate::send::After) -> Event {
        match after {
            crate::send::After::Typed(job, typed) => Event::WebTyped(Box::new((job, typed))),
            crate::send::After::Read(dialog) => Event::WebDialog(Box::new(dialog)),
        }
    }
}

/// The reader of merge and pull requests (the core's), and what it's told.
struct Forges {
    on: Arc<AtomicBool>,
    /// Counted up to ask right away (a token pasted, the sessions' folders changed).
    poke: Arc<AtomicU64>,
    /// The folders the sessions are in.
    folders: Arc<Mutex<Vec<String>>>,
    /// What they said last.
    last: forge::Snapshot,
}

impl Forges {
    /// Asks right away.
    fn poke(&self) {
        self.poke.fetch_add(1, Ordering::Relaxed);
    }

    /// Tells the reader which folders the sessions are in; asks again when they changed.
    fn set_folders(&self, mut folders: Vec<String>) {
        folders.retain(|f| !f.is_empty());
        folders.sort();
        folders.dedup();
        if let Ok(mut current) = self.folders.lock() {
            if *current != folders {
                *current = folders;
                self.poke();
            }
        }
    }
}

/// Whether the other agents' readers look (the settings), shared with their threads.
struct Readers {
    codex: Arc<AtomicBool>,
    /// Whether Codex is asked for its limits, too.
    codex_ask: trayward_core::codex_ask::Ask,
    /// What Codex's hooks told, for the thread that reads its files.
    codex_heard: trayward_core::codex_heard::Heard,
    copilot: Arc<AtomicBool>,
    quota: Arc<AtomicBool>,
    /// Ask for Copilot's limit now.
    poke: Arc<AtomicBool>,
}

impl Readers {
    /// Looks as `prefs` say; Copilot's limit switched on is asked for at once.
    fn set(&self, prefs: &Prefs) {
        let quota = prefs.copilot && prefs.copilot_limit;
        if quota && !self.quota.load(Ordering::Relaxed) {
            self.poke.store(true, Ordering::Relaxed);
        }
        self.codex.store(prefs.codex, Ordering::Relaxed);
        self.codex_ask.on.store(prefs.codex && prefs.codex_ask, Ordering::Relaxed);
        self.copilot.store(prefs.copilot, Ordering::Relaxed);
        self.quota.store(quota, Ordering::Relaxed);
        copilot::set_on(prefs.copilot);
        trayward_core::codex_stats::set_on(prefs.codex);
        stats::set_claude_on(prefs.claude);
    }
}

/// The app's version (the root Cargo.toml's, see `build.rs`).
const VERSION: &str = env!("TRAYWARD_VERSION");

struct App {
    /// The settings file, as it's read and saved off the loop.
    settings: SettingsFile,
    config_dir: PathBuf,
    /// Usage, its history, the sessions and the warnings given, as saved between runs.
    saved: store::Saved,
    writer: store::Writer,
    prefs: Prefs,
    /// Whether it starts at login (read once, then kept: the menu is made often).
    autostart: bool,
    /// Whether Claude Code's hooks report to this app ("Claude Code hooks"); `None` where they
    /// can't: in the demo, or without the socket they report to.
    tracking: Option<tracking::State>,
    /// Why there are no fresh numbers.
    problem: Option<FetchError>,
    refresh: Refresh,
    fetching: bool,
    /// On the clock that runs while the PC sleeps ([`os::steady`]): fresh numbers soon after.
    next_fetch: Duration,
    next_snapshot: Instant,
    collector: Sender<collector::Request>,
    /// VS Code's command, to open a session's folder there.
    code: Option<PathBuf>,
    /// The settings and statistics windows' program, where it's installed.
    windows: Option<PathBuf>,
    /// How a session's window is brought to the front here, if the desktop lets a program.
    switch: Option<Way>,
    /// Trayward's GNOME Shell extension runs: it can bring windows to the front too.
    shell: bool,
    /// The last bubble's number, and what its click does.
    popup: (u32, Option<Action>),
    started: Instant,
    /// The first pass of the collector was taken in: what it finds was there before the start.
    sessions_read: bool,
    /// The week whose summary is being counted (its Monday).
    week_pending: Option<i64>,
    /// When each kind of sound last played (the core's rules).
    sounds: chimes::Gate,
    /// Away mode's push service, once read from the Secret Service.
    push: Option<push::Config>,
    /// Away mode's pushes that carry a reply, waiting for their session's transcript to be read.
    away: away::Waiting,
    /// While a snapshot's changes are announced: when its reading started (unix ms).
    read_at: Option<i64>,
    /// The MQTT thread and what it was sent (the core's).
    mqtt: mqtt::Publisher,
    /// The broker's password, once read from the Secret Service.
    mqtt_password: Option<String>,
    /// Why the broker couldn't be reached, as last said.
    mqtt_error: Option<String>,
    /// Codex's limits, plan and sessions, as last read.
    codex: codex::Snapshot,
    /// Copilot's agent's sessions, and its monthly limit while it's asked for.
    copilot: Vec<codex::Session>,
    copilot_quota: Option<copilot::Quota>,
    readers: Readers,
    /// How long nobody has used the PC, asked on a thread while away mode is on.
    idle: idle::Watch,
    /// The caches warned about, by session: when each runs out.
    cache_warned: HashMap<String, i64>,
    /// The web companion, while the app runs (never in the demo, which listens nowhere).
    web: Option<crate::web::Web>,
    /// The PIN phones send text with, once read from the Secret Service.
    web_pin: Option<web::send::Pin>,
    /// Something Trayward keeps is in a locked keyring, as last seen.
    keyring_locked: bool,
    /// How many times the secrets were asked for, and whether the last answer is still to come:
    /// until then the push service may be another one, and pushes wait.
    secrets_asked: u64,
    secrets_pending: bool,
    /// Pushes that wait for the push service.
    held: news::HeldPushes,
    /// Sends a push (the program to the push service; a test only notes it).
    send_push: Box<dyn Fn(Pushed)>,
    /// What the activity log remembers between the companion's reports (the log itself is kept
    /// in `saved`).
    web_log: web::activity::Recorder,
    /// The jobs phones hand over: which sessions keys go into, whose terminals take keys.
    sending: crate::send::Sending,
    /// How long the GPG signing key stays unlocked, as far as is known.
    gpg: gpg::Timer,
    /// How the GPG key timer's setup stands, for the settings window (none until it was looked at).
    gpg_check: Option<gpg::Check>,
    /// Merge and pull requests: the reader and what it said.
    forges: Forges,
    /// The live view's dialog: read in its session's pane, answered from the window.
    live: crate::live::Live,
    /// The values the system monitor samples (its bits), and its last second.
    monitor_on: Arc<std::sync::atomic::AtomicU8>,
    monitor: Option<trayward_core::sysmon::Sample>,
    /// The sessions archived in VS Code, read for last week's summary (the program reads VS
    /// Code's state; a test reads nothing of the PC's).
    archived: fn() -> Option<HashSet<String>>,
    /// Asks for a release newer than a version (the program asks GitHub; a test asks nobody).
    ask_update: fn(&str) -> Result<Option<Release>, String>,
    /// Reads the saved settings, and whether it starts at login (a test reads nothing of the user's).
    read_settings: fn() -> (Result<Prefs, String>, bool),
    /// Secrets are read from the desktop's keyring (the program; a test never touches the user's).
    keyring: bool,
    /// The session mailbox: its reader and what it read.
    mail: files::Mail,
    /// The user's own extensions: their reader and what it read.
    own: files::Own,
    events: Sender<Event>,
    /// GitHub is being asked for a newer release; why it couldn't say, the last time.
    update_checking: bool,
    update_error: Option<String>,
    /// When the statistics were last kept, and whether that's under way.
    kept_at: Option<Instant>,
    keeping: Arc<AtomicBool>,
    /// Limits free again during a snooze, told afterwards: Claude's, and Codex's.
    free_held: alerts::Held,
    codex_free_held: alerts::Held,
    /// When Codex's limits are next looked at for a warning.
    codex_warn_at: Instant,
    /// Something changed since the view was made.
    changed: bool,
    view_at: Instant,
    quit: bool,
}

/// What an app is made of that the program wires up (threads, what it read at its start, the
/// programs it found) and a test stands in for; the rest starts the same for both.
struct Parts {
    config_dir: PathBuf,
    saved: store::Saved,
    prefs: Prefs,
    autostart: bool,
    collector: Sender<collector::Request>,
    code: Option<PathBuf>,
    windows: Option<PathBuf>,
    switch: Option<Way>,
    archived: fn() -> Option<HashSet<String>>,
    ask_update: fn(&str) -> Result<Option<Release>, String>,
    read_settings: fn() -> (Result<Prefs, String>, bool),
    keyring: bool,
    send_push: Box<dyn Fn(Pushed)>,
    mqtt: mqtt::Publisher,
    readers: Readers,
    web: Option<crate::web::Web>,
    forges: Forges,
    monitor_on: Arc<std::sync::atomic::AtomicU8>,
    mail: files::Mail,
    own: files::Own,
    events: Sender<Event>,
}

/// What Trayward keeps in the Secret Service for what's switched on.
#[derive(Default)]
pub struct Secrets {
    /// Away mode's push service.
    push: Option<push::Config>,
    /// The MQTT broker's password.
    mqtt_password: Option<String>,
    /// The PIN phones send text with.
    pin: Option<web::send::Pin>,
}

/// The user dismissed the keyring's dialog: it isn't shown again until they ask (Unlock
/// in the settings, `App1.Recheck`).
static KEYRING_DECLINED: AtomicBool = AtomicBool::new(false);

/// A push as it goes out: to which service, its text, the last reply that goes along, its priority.
#[derive(Clone, Debug, PartialEq)]
struct Pushed {
    config: push::Config,
    line: String,
    reply: Option<String>,
    priority: Option<u8>,
}

/// Sends a push on a thread of its own. The reply only goes into the request: it's never
/// logged or shown; a push that failed says why to whoever started Trayward from a terminal.
fn send_push(p: Pushed) {
    std::thread::spawn(move || {
        if let Err(e) = push::send(&p.config, &p.line, p.reply.as_deref(), p.priority) {
            say(&f("Away mode's push wasn't sent: {0}", &[&e]));
        }
    });
}

/// Opens a request's page in the browser (`xdg-open`): only an `https://` address, as on Windows.
/// On a thread of its own: finding `xdg-open` the first time searches PATH.
pub fn open_link(url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    let url = url.to_string();
    std::thread::spawn(move || {
        if let Some(opener) = xdg_open() {
            launch(opener, &[&url]);
        }
    });
}

/// `xdg-open`, which opens a link or a folder the desktop's way: looked for once.
fn xdg_open() -> Option<&'static Path> {
    static FOUND: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOUND.get_or_init(|| os::find_program("xdg-open")).as_deref()
}

/// Starts `program` with `args` on its own: not waited for (a thread reaps it when it ends), no
/// output kept, and never stopped: `xdg-open` and `code` may run the browser or VS Code itself.
/// In a process group of its own, so Ctrl+C in the terminal the tray runs in doesn't end it.
fn launch(program: &Path, args: &[&str]) {
    use std::os::unix::process::CommandExt;
    let _ = std::process::Command::new(program)
        .args(args)
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|mut child| std::thread::spawn(move || child.wait()));
}

/// A line for whoever started it from a terminal (at login, nobody reads it).
#[allow(clippy::print_stderr, reason = "the one way to say why it can't run, when started from a terminal")]
fn say(text: &str) {
    eprintln!("trayward: {text}");
}

/// The settings file's reads and saves under way, each on a thread of its own.
#[derive(Debug, Default)]
struct SettingsFile {
    /// Saves of the menu's changes under way.
    saving: u32,
    reading: bool,
    /// It's to be read (again): it changed.
    wanted: bool,
    /// The settings window saved, and that isn't read yet: what may be shared may have changed.
    unread: bool,
    /// The last read failed: when it's tried again.
    retry: Option<Instant>,
}

/// How long until settings that couldn't be read are read again.
const SETTINGS_RETRY: Duration = Duration::from_secs(5);

impl SettingsFile {
    /// Whether a read starts now: one is wanted, and nothing is under way.
    fn start_read(&mut self) -> bool {
        let start = self.wanted && !self.reading && self.saving == 0;
        if start {
            (self.wanted, self.reading) = (false, true);
        }
        start
    }

    /// A read came back: whether it's the settings as they are now. Not when they changed since it
    /// started (then it's read again).
    fn read_is_current(&mut self) -> bool {
        self.reading = false;
        self.wanted |= self.saving > 0;
        !self.wanted
    }
}

impl App {
    /// The app at its start, from its `parts`.
    fn of(parts: Parts) -> App {
        let now = Instant::now();
        let mut app = App {
            config_dir: parts.config_dir,
            gpg: gpg::Timer::new(parts.saved.gpg_unlocked),
            saved: parts.saved,
            writer: store::Writer::spawn(),
            prefs: parts.prefs,
            autostart: parts.autostart,
            tracking: None,
            problem: None,
            refresh: Refresh::default(),
            fetching: false,
            next_fetch: os::steady(),
            next_snapshot: now,
            collector: parts.collector,
            code: parts.code,
            windows: parts.windows,
            switch: parts.switch,
            shell: false,
            popup: (0, None),
            started: now,
            sessions_read: false,
            week_pending: None,
            sounds: chimes::Gate::default(),
            push: None,
            away: away::Waiting::default(),
            read_at: None,
            mqtt: parts.mqtt,
            mqtt_password: None,
            mqtt_error: None,
            codex: codex::Snapshot::default(),
            copilot: Vec::new(),
            copilot_quota: None,
            readers: parts.readers,
            idle: idle::Watch::spawn(),
            cache_warned: HashMap::new(),
            web: parts.web,
            web_pin: None,
            keyring_locked: false,
            secrets_asked: 0,
            secrets_pending: false,
            held: news::HeldPushes::default(),
            send_push: parts.send_push,
            web_log: Default::default(),
            sending: crate::send::Sending::default(),
            gpg_check: None,
            forges: parts.forges,
            live: crate::live::Live::default(),
            monitor_on: parts.monitor_on,
            monitor: None,
            archived: parts.archived,
            ask_update: parts.ask_update,
            read_settings: parts.read_settings,
            keyring: parts.keyring,
            mail: parts.mail,
            own: parts.own,
            events: parts.events,
            update_checking: false,
            update_error: None,
            kept_at: None,
            keeping: Arc::default(),
            free_held: alerts::Held::default(),
            codex_free_held: alerts::Held::default(),
            codex_warn_at: now,
            changed: true,
            view_at: now,
            quit: false,
            settings: SettingsFile::default(),
        };
        // Switched off while the tray didn't run: what was saved of it isn't shown.
        if !app.prefs.claude {
            app.forget_claude();
        }
        app
    }

    /// Claude Code is switched off: its sessions and the numbers it's at go (the weekly limit's
    /// readings stay, for when it's on again).
    fn forget_claude(&mut self) {
        self.saved.sessions.retain_alive(|_| false);
        (self.saved.usage, self.saved.fetched_at, self.problem) = (None, None, None);
        self.free_held = alerts::Held::default();
    }

    /// Saves both agents' windows that are over with their days as the settings split them, before
    /// those change.
    fn save_ended_weeks(&mut self) {
        if demo::active() {
            return;
        }
        let split = |who| self.prefs.limits(who).split();
        let (claude, codex) = (split(Provider::Claude), split(Provider::Codex));
        let (t, s) = (now(), &mut self.saved);
        let mut saved = forecast::save_limit_weeks(&mut s.limit_weeks, &s.history, t, claude, &timefmt::utc_offset);
        saved |= s.codex_limits.save_ended(t, codex, &timefmt::utc_offset);
        if saved {
            self.save();
        }
    }

    /// Claude Code was switched on or off in the settings: read at once, or let go of.
    fn claude_switched(&mut self) {
        if self.prefs.claude {
            // At once, but not before the time the server asked to wait.
            let held = self.refresh.held_for().unwrap_or(0);
            self.next_fetch = os::steady() + Duration::from_secs(u64::from(held));
            // What its first pass finds was there before: no news.
            self.sessions_read = false;
        } else {
            self.forget_claude();
            self.forges.set_folders(self.forge_folders());
        }
        self.request_snapshot(true);
        self.save();
    }

    /// GitLab's and GitHub's news, as on Windows: one notification, for the most urgent change (a
    /// failed pipeline first, with the sound of a session that needs the user) and how many more
    /// came, that opens the request when clicked; unless switched off, and not right after the
    /// start.
    fn on_forge(&mut self, next: forge::Snapshot, conn: &LocalConnection) {
        let news = forge::news(&self.forges.last, &next);
        self.forges.last = next;
        if !self.prefs.forge || !self.prefs.forge_notify || self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let Some(news) = forge::Announcement::of(news) else { return };
        if !self.prefs.notifications || self.snoozed().is_some() {
            return;
        }
        let sound = self.sound(if news.failed() { Kind::NeedsYou } else { Kind::Done });
        let tone = match news.what {
            forge::News::Passed | forge::News::Merged => notify::Tone::Good,
            forge::News::Failed => notify::Tone::Bad,
            forge::News::Canceled => notify::Tone::Warn,
        };
        let mut popup = Popup::new(news.headline(), news.detail(), sound);
        popup.dot = if news.failed() { Dot::Urgent } else { Dot::Done };
        popup.pill = Some((news.label(), tone));
        self.say(conn, popup.click(Action::Link(news.change.url.clone())));
    }

    /// Runs `work` on a thread of its own (it reads or writes files, which can be on a slow or
    /// network drive) and hands its result to `then` back on the loop: the loop never waits for a
    /// file.
    fn off_loop<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut App, T, &LocalConnection) + Send + 'static,
    ) {
        let events = self.events.clone();
        std::thread::spawn(move || {
            let done = work();
            let _ = events.send(Event::Then(Box::new(move |app, conn| then(app, done, conn))));
        });
    }

    fn handle(&mut self, event: Event, conn: &LocalConnection) {
        self.changed = true;
        match event {
            Event::Fetched(usage, plan) => self.on_fetched(usage, plan, conn),
            Event::Snapshot(snap) => self.on_snapshot(*snap, conn),
            // The thread that reads Codex's files makes of it what it is.
            Event::Hook(m) if m.of_codex() => self.readers.codex_heard.tell(&m),
            // Switched off: nothing of Claude Code's is taken in.
            Event::Hook(_) if !self.prefs.claude => {}
            Event::Hook(m) => {
                let before = self.saved.sessions.states();
                if self.saved.sessions.apply(&m) {
                    self.announce(&before, conn);
                    self.save();
                }
            }
            Event::Week(monday, week) => self.on_week(monday, &week, conn),
            Event::Secrets(asked, secrets) => self.on_secrets(asked, *secrets),
            Event::KeyringLocked(locked) => {
                self.changed |= self.keyring_locked != locked;
                self.keyring_locked = locked;
            }
            Event::Codex(snap) => self.on_codex(*snap, conn),
            Event::Copilot(next) => {
                let before = std::mem::take(&mut self.copilot);
                self.announce_other(conn, Provider::Copilot.name(), &before, &next);
                self.copilot = next;
            }
            Event::CopilotQuota(answer) => {
                match answer {
                    Ok(quota) => self.copilot_quota = quota,
                    // Kept as it was; why it failed is said to whoever started it from a terminal.
                    Err(e) => say(&f("Copilot's limit: {0}", &[&e])),
                }
                self.warn_copilot(conn);
            }
            Event::Web(report) => self.on_web(*report, conn),
            Event::WebFeed(id, number, feed) => {
                if let Some(web) = &mut self.web {
                    web.feed(&id, number, feed);
                }
            }
            Event::WebJob(job, reply, deadline) => self.on_web_job(*job, reply, deadline, conn),
            Event::WebTyped(done) => {
                let (job, typed) = *done;
                self.sending.release(&job, &typed);
                self.live.pressed(job.session());
                let why = self.why_not_typed(jobs::Ask::of(&job).press(), &typed);
                self.job_ended(&job, why, conn);
            }
            Event::WebDialog(dialog) => self.web_log.dialog(&dialog),
            Event::Forge(snap) => self.on_forge(*snap, conn),
            Event::LiveDialog(id, dialog, started) => {
                let pressing = self.sending.pressing(&id);
                self.live.read(id, dialog.map(|d| *d), started, pressing);
            }
            Event::LiveAnswered(answered) => {
                let (id, label, typed) = *answered;
                self.sending.pressed(&id);
                self.live.pressed(&id);
                if let Some(why) = self.why_not_typed(trayward_core::terminal::Press::Answer, &typed) {
                    self.say(conn, Popup::new(f("Not answered: {0}", &[&label]), why, Sound::Silent).dot(Dot::Urgent));
                }
            }
            Event::Then(then) => then(self, conn),
            Event::Update(answer) => self.on_update(*answer, conn),
            // A sample can still come after it was switched off.
            Event::Monitor(sample) => self.monitor = (self.prefs.monitor.bits() != 0).then_some(*sample),
            Event::Mailbox(snap) => self.on_mailbox(*snap),
            Event::Extensions(snap) => self.on_extensions(*snap),
            Event::Mqtt(status) => {
                // Said once each time it fails anew, for whoever started it from a terminal.
                let error = status.err();
                if let Some(e) = error.as_ref().filter(|e| self.mqtt_error.as_ref() != Some(*e)) {
                    say(&f("MQTT: {0}", &[e]));
                }
                self.mqtt_error = error;
            }
        }
    }

    /// What Codex's files say now.
    fn on_codex(&mut self, snap: codex::Snapshot, conn: &LocalConnection) {
        let before = std::mem::take(&mut self.codex.sessions);
        self.announce_other(conn, Provider::Codex.name(), &before, &snap.sessions);
        // Said once to whoever started it from a terminal; the limits stay as they were.
        // Not why: what Codex says can name the account.
        if snap.ask_error.is_some() && self.codex.ask_error.is_none() {
            say(t("Codex gave no limits"));
        }
        // A window that reset: said while the old numbers still show it was nearly used up.
        self.announce_freed(conn);
        let newer = snap.limits != self.codex.limits;
        self.codex = snap;
        if !newer {
            return;
        }
        self.codex_warn_at = Instant::now();
        // The demo has its readings already.
        if let Some(l) = self.codex.limits.filter(|_| self.prefs.codex && !demo::active()) {
            let split = self.prefs.limits(Provider::Codex).split();
            let plan = self.codex.plan.as_deref();
            if self.saved.codex_limits.note_codex(&l, plan, now(), split, &timefmt::utc_offset) {
                self.save();
            }
        }
    }

    /// Asks Codex for its limits now, if it's asked at all.
    fn ask_codex(&self) {
        if self.prefs.codex && self.prefs.codex_ask {
            self.readers.codex_ask.now.store(true, Ordering::Relaxed);
        }
    }

    /// Listens for Claude Code's hooks, and points them at this program if they were set up
    /// for one that moved. Without the socket there are no hooks to offer.
    fn listen(&mut self, events: Sender<Event>) -> Option<hooks::Listener> {
        let listener = hooks::listen(move |m| {
            let _ = events.send(Event::Hook(Box::new(m)));
        });
        match listener {
            Ok(l) => {
                if hooks::state(&self.config_dir) == tracking::State::Outdated {
                    let _ = crate::program::tray().and_then(|tray| tracking::set_for(&self.config_dir, true, &tray));
                }
                self.tracking = Some(hooks::state(&self.config_dir));
                Some(l)
            }
            Err(e) => {
                say(&f("Claude Code hooks aren't available: {0}", &[&e]));
                None
            }
        }
    }

    /// The timers: the next refresh, the next reading of the sessions, a limit that reset.
    fn tick(&mut self, conn: &LocalConnection) {
        let at = Instant::now();
        if self.prefs.claude && !self.fetching && os::steady() >= self.next_fetch {
            match self.refresh.held_for() {
                // The server asked to wait (Retry-After): not before then, whoever asks.
                Some(wait) => self.next_fetch = os::steady() + Duration::from_secs(u64::from(wait)),
                None => self.fetch(),
            }
        }
        if at >= self.next_snapshot {
            self.request_snapshot(false);
        }
        self.end_snooze();
        self.announce_freed(conn);
        if at >= self.codex_warn_at {
            self.codex_warn_at = at + CODEX_WARN_EVERY;
            self.warn_limits(Provider::Codex, conn);
        }
        self.check_update(false);
        self.announce_update(conn);
        // The activity log's old entries go also while no phone does anything (as on Windows).
        if !demo::active() && self.saved.web_activity.prune(os::now_ms()) {
            self.save();
            self.changed = true;
        }
        self.summarize_week();
        self.keep_stats();
        self.warn_caches(conn);
        self.retry_settings();
        self.send_away(None);
        self.look_live();
        self.say_refused(conn);
    }

    /// Kept statistics: soon after the start and then every 6 hours, the numbers of transcripts
    /// that changed are saved (the core's `keep`), on a thread of its own. The demo keeps nothing.
    fn keep_stats(&mut self) {
        let due = self.kept_at.is_none_or(|at| at.elapsed() >= KEEP_EVERY);
        // (Claude Code's transcripts only: switched off, they aren't read.)
        if !self.prefs.keep_stats || !self.prefs.claude || demo::active() || !due || self.started.elapsed() < KEEP_AFTER
        {
            return;
        }
        if self.keeping.swap(true, Ordering::Relaxed) {
            return;
        }
        self.kept_at = Some(Instant::now());
        let (keeping, config_dir) = (self.keeping.clone(), self.config_dir.clone());
        std::thread::spawn(move || {
            keep::keep_all(&[Source { distro: None, config_dir }], now());
            keeping.store(false, Ordering::Relaxed);
        });
    }

    /// Asks for the usage on a thread of its own.
    fn fetch(&mut self) {
        self.fetching = true;
        let dir = self.config_dir.clone();
        let plan_due = self.refresh.plan_due(now());
        let events = self.events.clone();
        std::thread::spawn(move || {
            let (usage, plan) = if demo::active() {
                (Ok(demo::usage(now())), refresh::Plan::Asked(Some(demo::plan().to_string())))
            } else {
                let usage = usage::fetch(&dir);
                let plan = if plan_due && usage.is_ok() {
                    refresh::Plan::Asked(usage::fetch_plan(&dir).ok())
                } else {
                    refresh::Plan::NotAsked
                };
                (usage, plan)
            };
            let _ = events.send(Event::Fetched(usage, plan));
        });
    }

    fn on_fetched(&mut self, result: Result<Usage, FetchError>, plan: refresh::Plan, conn: &LocalConnection) {
        self.fetching = false;
        let off = !self.prefs.claude;
        // Switched off while it was asked: let go of, but for how long the server asked to wait, in
        // case it's switched on again.
        if off && result.is_ok() {
            return;
        }
        let plan = if off { refresh::Plan::NotAsked } else { plan };
        let saved = &mut self.saved;
        let interval = self.prefs.interval_secs;
        let wait = self.refresh.fetched(&result, plan, &mut saved.plan, &mut saved.history, interval, now());
        self.next_fetch = os::steady() + Duration::from_secs(u64::from(wait));
        if off {
            return;
        }
        match result {
            Ok(u) => {
                // A window that just ended: kept with its days, for the statistics' weeks from reset
                // to reset (the days split as the settings say).
                if u.weekly.is_some() && !demo::active() {
                    let split = self.prefs.limits(Provider::Claude).split();
                    let saved = &mut self.saved;
                    forecast::save_limit_weeks(
                        &mut saved.limit_weeks,
                        &saved.history,
                        now(),
                        split,
                        &timefmt::utc_offset,
                    );
                }
                // A window that reset: said while the old numbers still show it was nearly used up.
                self.announce_freed(conn);
                self.saved.usage = Some(u);
                self.saved.fetched_at = Some(now());
                self.problem = None;
                self.warn_limits(Provider::Claude, conn);
                self.save();
            }
            Err(e) => {
                if e == FetchError::NotUsed {
                    self.saved.usage = None;
                }
                self.problem = Some(e);
            }
        }
    }

    /// Asks the collector to read the session lists (and the transcripts that changed).
    fn request_snapshot(&mut self, force: bool) {
        self.next_snapshot = Instant::now() + Duration::from_secs(u64::from(self.prefs.session_poll_secs));
        let known = self
            .saved
            .sessions
            .iter()
            .map(|s| collector::Known { id: s.id.clone(), cwd: s.cwd.clone(), distro: s.distro.clone() })
            .collect();
        let (claude, gpg) = (self.prefs.claude, self.prefs.gpg_timer);
        let request = collector::Request { claude, known, force, transcripts: true, wsl: false, gpg };
        let _ = self.collector.send(request);
    }

    /// The sessions as the collector found them, at `at` (unix ms); whether anything changed.
    fn take_sessions(&mut self, snap: &mut collector::Snapshot, at: i64) -> bool {
        let sessions = &mut self.saved.sessions;
        let mut changed = sessions.sync(&snap.listed, at);
        // Those whose Claude Code ended are gone from the menu.
        changed |= sessions.drop_ended(at);
        for (id, stats) in std::mem::take(&mut snap.stats) {
            changed |= sessions.set_stats(&id, stats);
        }
        for (id, name) in std::mem::take(&mut snap.workspaces) {
            changed |= sessions.set_workspace(&id, name);
        }
        if let Some(archived) = &snap.archived {
            changed |= sessions.set_archived(archived);
        }
        changed
    }

    fn on_snapshot(&mut self, mut snap: collector::Snapshot, conn: &LocalConnection) {
        let at = if snap.listed_at_ms > 0 { snap.listed_at_ms } else { os::now_ms() };
        let before = self.saved.sessions.states();
        // (A pass from before Claude Code was switched off still has its sessions.)
        let mut changed = self.prefs.claude && self.take_sessions(&mut snap, at);
        if let Some(reading) = snap.gpg {
            if self.gpg.update(reading, now()) {
                self.saved.gpg_unlocked = self.gpg.saved();
                changed = true;
            }
        }
        if snap.gpg_check.is_some() {
            self.gpg_check = snap.gpg_check;
        }
        // Its transcripts were read in this pass: a push about a change it shows can carry the reply.
        self.read_at = Some(at);
        // (The first pass may take longer than the quiet after the start.)
        if self.prefs.claude && std::mem::replace(&mut self.sessions_read, true) {
            self.announce(&before, conn);
        }
        self.read_at = None;
        self.send_away(Some(at));
        self.forges.set_folders(self.forge_folders());
        if changed {
            self.save();
        }
    }

    /// Reads the secrets of what's switched on (away mode's push service, the MQTT broker's
    /// password, the PIN phones type with) from the Secret Service, on a thread of its own. A
    /// locked keyring is asked to unlock here, once, when something switched on keeps a secret
    /// there (merge and pull requests a token): when Trayward starts and when the user acts (the
    /// settings, Recheck), never on a reader's turn. A dialog the user dismissed isn't shown
    /// again for a settings change, only when `asked` (Recheck says so). What a feature that's
    /// off keeps isn't read. Not in the demo.
    fn read_secrets(&mut self, asked: bool) {
        if demo::active() {
            return;
        }
        self.distrust_secrets();
        if !self.keyring {
            return;
        }
        let reading = self.secrets_asked;
        let p = &self.prefs;
        let (away, mqtt, pin, forge) = (p.away, p.mqtt, p.web_send, p.forge);
        let (events, poke) = (self.events.clone(), self.forges.poke.clone());
        std::thread::spawn(move || {
            let may_ask = asked || !KEYRING_DECLINED.load(Ordering::Relaxed);
            if may_ask && (away || mqtt || pin || forge) && os::secret::locked() {
                let unlocked = os::secret::unlock().is_ok_and(|all| all);
                KEYRING_DECLINED.store(!unlocked, Ordering::Relaxed);
                if unlocked {
                    // Trayward's tokens are readable now: merge and pull requests are asked again.
                    poke.fetch_add(1, Ordering::Relaxed);
                }
            }
            let read = |on: bool, target: &str| if on { os::secret::read(target) } else { None };
            let secrets = Secrets {
                push: read(away, crate::prefs::PUSH_SECRET).and_then(|s| push::Config::load(&s)),
                mqtt_password: read(mqtt, crate::prefs::MQTT_SECRET),
                pin: read(pin, crate::prefs::PIN_SECRET).and_then(|p| web::send::Pin::from_text(&p)),
            };
            let _ = events.send(Event::Secrets(reading, Box::new(secrets)));
            let _ = events.send(Event::KeyringLocked(os::secret::locked()));
        });
    }

    /// The secrets may have changed: pushes wait until they're read again, and a reading under way
    /// says nothing any more.
    fn distrust_secrets(&mut self) {
        self.secrets_asked += 1;
        self.secrets_pending = true;
        self.cap_waiting();
    }

    /// The secrets as reading `asked` found them. One that a later reading overtook says nothing:
    /// it would bring an older push service, password or PIN back.
    fn on_secrets(&mut self, asked: u64, secrets: Secrets) {
        if asked != self.secrets_asked {
            return;
        }
        self.secrets_pending = false;
        self.push = secrets.push;
        self.mqtt_password = secrets.mqtt_password;
        self.configure_mqtt();
        self.web_pin = secrets.pin;
        self.idle.set(self.idle_wanted());
        self.configure_web();
        self.push_held();
    }

    /// Whether the idle time is asked: for away mode, and for phones typing (keys go only after
    /// nobody used the PC for a while, so where the desktop doesn't say, phones aren't offered it).
    fn idle_wanted(&self) -> bool {
        self.prefs.away || self.web_sending()
    }

    /// Saves the state soon, all of it as read (not in the demo, which changes nothing of
    /// the user's).
    fn save(&self) {
        if !demo::active() {
            self.writer.save(self.saved.clone());
        }
    }
}
