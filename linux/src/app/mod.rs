//! The app: its state, the loop that runs it, and what it does with each event. What it
//! decides is the core's (when to refresh, which warnings and announcements come, which
//! sessions show and in what order); this runs it on Linux. Readers run on threads of
//! their own (the usage on one per refresh, the sessions on the core's collector) and send
//! their results here; the loop also answers the tray over D-Bus, and sends without
//! waiting for answers, so nothing in it waits long.

use crate::flyout::{self, Flyout};
use crate::i18n::{f, t};
use crate::notify::{self, Sound};
use crate::prefs::Prefs;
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
use trayward_core::push;
use trayward_core::refresh::{self, Refresh};
use trayward_core::registry::Source;
use trayward_core::sessions::{self, Status};
use trayward_core::sounds::{self as chimes, Kind};
use trayward_core::terminal::jobs;
use trayward_core::usage::{self, FetchError, Usage};
use trayward_core::web::data::Provider;
use trayward_core::{
    alerts, codex, collector, copilot, demo, forecast, forge, gpg, os, status, store, timefmt, tracking, vscode,
    vscode_state, web,
};

mod files;
mod run;
pub use run::main;

/// How often the session lists are read.
const SNAPSHOT_EVERY: Duration = Duration::from_secs(2);
/// The view is made again at least this often: its times (resets, "now") move on.
const VIEW_EVERY: Duration = Duration::from_secs(1);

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
    /// Away mode's push service, as read from the Secret Service.
    Push(Option<Box<push::Config>>),
    /// The MQTT broker's password, as read from the Secret Service.
    MqttPassword(Option<String>),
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
    /// The PIN phones send text with, as read from the Secret Service.
    WebPin(Option<Box<web::send::Pin>>),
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
        self.copilot.store(prefs.copilot, Ordering::Relaxed);
        self.quota.store(quota, Ordering::Relaxed);
        copilot::set_on(prefs.copilot);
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
    started: Instant,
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
    /// Secrets are read from the desktop's keyring (the program; a test never touches the user's).
    keyring: bool,
    /// The session mailbox: its reader and what it read.
    mail: files::Mail,
    /// The user's own extensions: their reader and what it read.
    own: files::Own,
    events: Sender<Event>,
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
    keyring: bool,
    mqtt: mqtt::Publisher,
    readers: Readers,
    web: Option<crate::web::Web>,
    forges: Forges,
    monitor_on: Arc<std::sync::atomic::AtomicU8>,
    mail: files::Mail,
    own: files::Own,
    events: Sender<Event>,
}

/// The user dismissed the keyring's dialog: it isn't shown again until they ask (Unlock
/// in the settings, `App1.Recheck`).
static KEYRING_DECLINED: AtomicBool = AtomicBool::new(false);

/// Sends a push on a thread of its own. The reply only goes into the request: it's never
/// logged or shown; a push that failed says why to whoever started Trayward from a terminal.
fn send_push(config: push::Config, line: String, reply: Option<String>, priority: Option<u8>) {
    std::thread::spawn(move || {
        if let Err(e) = push::send(&config, &line, reply.as_deref(), priority) {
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
}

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
        App {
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
            started: now,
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
            web_log: Default::default(),
            sending: crate::send::Sending::default(),
            gpg_check: None,
            forges: parts.forges,
            live: crate::live::Live::default(),
            monitor_on: parts.monitor_on,
            monitor: None,
            archived: parts.archived,
            keyring: parts.keyring,
            mail: parts.mail,
            own: parts.own,
            events: parts.events,
            changed: true,
            view_at: now,
            quit: false,
            settings: SettingsFile::default(),
        }
    }

    /// What the tray shows now.
    fn view(&self) -> View {
        let at = os::now_ms();
        // As on Windows: needs you, working, done (also one seen, for a while), idle; the newest
        // first in each. Opening the menu doesn't move what just finished among the idle ones.
        let mut placed: Vec<((u8, i64), Row)> = self
            .shown()
            .map(|s| {
                let row = Row {
                    id: s.id.clone(),
                    name: s.display_name(),
                    status: s.shown_status(at),
                    about: s.description().map(str::to_string),
                    can_open: self.can_open(s),
                    change: self.branch_line(&s.cwd, &s.display_name()),
                    live: true,
                    mail: self.mail_for(&s.cwd),
                    since: Some(s.shown_since(at) / 1000),
                };
                (s.list_place(at), row)
            })
            .collect();
        placed.extend(self.other_sessions().map(|(s, provider)| {
            let row = Row {
                id: s.id.clone(),
                name: format!("{} · {}", provider.name(), s.project()),
                status: s.status,
                about: Some(s.title.clone()).filter(|t| !t.is_empty()),
                can_open: false,
                change: self.branch_line(&s.cwd, &s.title),
                live: false,
                mail: self.mail_for(&s.cwd),
                since: Some(s.since),
            };
            (s.list_place(), row)
        }));
        let rows = sessions::in_list_order(placed);
        let mine: Vec<view::Change> =
            if self.prefs.forge { self.forges.last.mine.iter().map(view::Change::of).collect() } else { Vec::new() };
        let others = self.other_limits();
        let extensions = self.extensions_shown();
        let mut view = view::build(&view::State {
            usage: self.saved.usage.as_ref(),
            problem: self.problem.as_ref().map(ToString::to_string),
            rows: &rows,
            now: now(),
            notifications: self.prefs.notifications,
            autostart: self.autostart,
            hooks: self.tracking.map(|s| s == tracking::State::On),
            windows: self.windows.is_some(),
            others: &others,
            pairing: self.web.as_ref().is_some_and(crate::web::Web::listening),
            gpg: if self.prefs.gpg_timer { self.gpg.view(now()) } else { None },
            mine: &mine,
            monitor: self.monitor.map(|s| (self.prefs.monitor, s)),
            mailbox: self.mailbox_shown(),
            extensions: &extensions,
        });
        view.flyout = self.flyout(at);
        view
    }

    /// What the flyout of Trayward's GNOME Shell extension shows at `at` (unix ms): the menu's
    /// limits, sessions and lists, as Windows' flyout shows them.
    fn flyout(&self, at: i64) -> Flyout {
        let status = self.web_status();
        let live = self.windows.is_some();
        // The same sessions in the same order, each with what only the flyout shows.
        let mut found: HashMap<&str, &sessions::Session> = self.shown().map(|s| (s.id.as_str(), s)).collect();
        let folders: HashMap<&str, &str> =
            self.other_sessions().map(|(s, _)| (s.id.as_str(), s.cwd.as_str())).collect();
        let rows: Vec<flyout::Session> = status
            .sessions
            .into_iter()
            .map(|row| {
                let own = found.remove(row.id.as_str());
                let folder = own.map(|s| s.cwd.as_str()).or_else(|| folders.get(row.id.as_str()).copied());
                let folder = folder.unwrap_or_default();
                let branch = self.forges.last.sessions.get(folder).filter(|_| self.prefs.forge);
                flyout::Session {
                    seen: own.is_some_and(|s| s.status == Status::Idle && row.state == Status::Done),
                    cache_left: own.and_then(|s| s.stats.cache_expires_at).map(|e| e - at / 1000),
                    context: own.and_then(|s| {
                        trayward_core::transcripts::context_fill(s.stats.model.as_deref()?, s.stats.context_tokens)
                    }),
                    vscode: own.is_some_and(sessions::Session::in_vscode),
                    archived: own.is_some_and(|s| s.archived),
                    change: branch.and_then(|b| flyout::Pill::of(b, &row.title)),
                    can_open: own.is_some_and(|s| self.can_open(s)),
                    live: live && own.is_some(),
                    mail: self.mail_for(folder),
                    row,
                }
            })
            .collect();
        let extensions = self.extensions_shown();
        let monitor = self.monitor.map(|s| trayward_core::sysmon::rows(self.prefs.monitor.values(), &s));
        flyout::build(&flyout::State {
            now: at / 1000,
            updated_at: status.updated_at,
            busy: self.fetching,
            error: status.error,
            limits: &status.limits,
            others: &self.other_limits(),
            week: self.week_plan(at / 1000),
            sessions: &rows,
            mine: if self.prefs.forge { &self.forges.last.mine } else { &[] },
            mailbox: self.mailbox_shown(),
            extensions: &extensions,
            monitor: monitor.unwrap_or_default(),
            gpg: if self.prefs.gpg_timer { self.gpg.view(at / 1000) } else { None },
            windows: live,
        })
    }

    /// The weekly limit split into its days, when its reset is known (as on Windows by default).
    fn week_plan(&self, now: i64) -> Option<forecast::Plan> {
        let weekly = self.saved.usage?.weekly?;
        let reset = weekly.resets_at.filter(|r| *r > now)?;
        let used = weekly.used_at(now);
        let split = forecast::DEFAULT_SPLIT;
        Some(forecast::plan_with(&self.saved.history, used, reset, now, split, &timefmt::utc_offset))
    }

    /// Whether a click on a session switches to it.
    fn can_open(&self, s: &sessions::Session) -> bool {
        self.opens_in_vscode(s) || (self.way().is_some() && s.claude_pid.is_some())
    }

    /// What a session's branch has, for its line in the menu (`title`: the session's own, which
    /// the request's title doesn't repeat), as on Windows ([`forge::branch_line`]).
    fn branch_line(&self, folder: &str, title: &str) -> Option<String> {
        if !self.prefs.forge {
            return None;
        }
        forge::branch_line(self.forges.last.sessions.get(folder)?, title)
    }

    /// GitLab's and GitHub's news, as on Windows: one notification, for the most urgent change (a
    /// failed pipeline first, with the sound of a session that needs the user) and how many more
    /// came, that opens the request when clicked; unless switched off, and not right after the
    /// start.
    fn on_forge(&mut self, next: forge::Snapshot) {
        let news = forge::news(&self.forges.last, &next);
        self.forges.last = next;
        if !self.prefs.forge || !self.prefs.forge_notify || self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let Some(news) = forge::Announcement::of(news) else { return };
        if !self.prefs.notifications {
            return;
        }
        let sound = self.sound(if news.failed() { Kind::NeedsYou } else { Kind::Done });
        let body = format!("{} · {}", news.label(), news.detail());
        notify::show_link(news.headline(), body, sound, news.change.url.clone(), |url| open_link(&url));
    }

    /// How what the settings window and the live view show stands (`App1.State`): the GPG key
    /// timer's setup, how `glab` and `gh` stand with their hosts, as status lines, and the live
    /// view's dialog.
    fn window_state(&self) -> state::State {
        let tools = &self.forges.last.tools;
        let programs = [(forge::Forge::GitLab, &tools.glab), (forge::Forge::GitHub, &tools.gh)]
            .into_iter()
            .map(|(f, tool)| state::Tool { name: forge::program(f).to_string(), line: status::tool_status(f, tool) })
            .collect();
        // The page scrolls: every host, so each can get a token.
        let hosts = status::host_rows(tools, usize::MAX)
            .into_iter()
            .map(|(f, host)| {
                let line = status::host_status(f, &host, tools, now());
                state::Host { forge: f, name: host.name, token: host.token, line }
            })
            .collect();
        let waits = |id: &str| self.saved.sessions.get(id).is_some_and(|s| s.status == Status::NeedsInput);
        state::State {
            dialogs: self.live.dialogs(waits),
            gpg: status::gpg_status(self.prefs.gpg_timer, self.gpg_check),
            forge: state::Forges { line: status::forge_status(self.prefs.forge, tools), tools: programs, hosts },
            mailbox: self.mailbox_state(),
            extensions: self.extensions_state(),
            idle: self.idle.known(),
            keyring_locked: self.keyring_locked,
            menu: state::Menu {
                notifications: Some(self.prefs.notifications),
                autostart: Some(self.autostart),
                hooks: self.tracking.map(|s| s == tracking::State::On),
            },
        }
    }

    /// The folders the sessions shown are in, for the reader of merge and pull requests.
    fn forge_folders(&self) -> Vec<String> {
        let claude = self.shown().map(|s| s.cwd.clone());
        claude.chain(self.other_sessions().map(|(s, _)| s.cwd.clone())).collect()
    }

    /// Codex's and Copilot's sessions while they're shown, with whose they are.
    fn other_sessions(&self) -> impl Iterator<Item = (&codex::Session, Provider)> {
        let codex = self.codex.sessions.iter().filter(|_| self.prefs.codex).map(|s| (s, Provider::Codex));
        codex.chain(self.copilot.iter().filter(|_| self.prefs.copilot).map(|s| (s, Provider::Copilot)))
    }

    /// Claude Code's sessions the menu shows (archived ones in VS Code left out if so set).
    fn shown(&self) -> impl Iterator<Item = &sessions::Session> {
        let sessions = &self.saved.sessions;
        sessions.iter().filter(|s| sessions.shows(s, self.prefs.hide_archived))
    }

    /// Codex's limits while they're shown.
    fn codex_limits(&self) -> Option<codex::Limits> {
        self.codex.limits.filter(|_| self.prefs.codex)
    }

    /// Copilot's monthly limit while it's shown.
    fn copilot_shown(&self) -> Option<&copilot::Quota> {
        self.copilot_quota.as_ref().filter(|_| self.prefs.copilot && self.prefs.copilot_limit)
    }

    /// The other agents' limits as the menu lists them.
    fn other_limits(&self) -> Vec<(String, usage::Limit)> {
        let mut out = Vec::new();
        if let Some(l) = self.codex_limits() {
            out.extend(l.five_hour.map(|f| (t("Codex 5-hour").to_string(), f)));
            out.extend(l.weekly.map(|w| (t("Codex weekly").to_string(), w)));
        }
        out.extend(self.copilot_shown().map(|q| (t("Copilot monthly").to_string(), q.limit)));
        out
    }

    /// A notification, with a sound, when a session of another agent (`name`: Codex,
    /// Copilot) comes to need the user or gets done; to the phone in away mode and to MQTT
    /// too, as on Windows. Not right after the start.
    fn announce_other(
        &mut self,
        conn: &LocalConnection,
        name: &str,
        before: &[codex::Session],
        next: &[codex::Session],
    ) {
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let prev = |id: &str| before.iter().find(|s| s.id == id).map(|s| s.status);
        let changed = sessions::news(next.iter().filter_map(|s| prev(&s.id).map(|p| (s, p, s.status))));
        let news = changed
            .into_iter()
            .map(|(s, status)| News {
                headline: if status == Status::NeedsInput {
                    f("{0} in {1} needs you", &[&name, &s.project()])
                } else {
                    f("{0} in {1} is done", &[&name, &s.project()])
                },
                body: s.title.clone(),
                status,
                name: Some(format!("{name} · {}", s.project())),
                // Their readers don't keep what the agent wrote: no reply goes along.
                reply_of: None,
            })
            .collect();
        self.tell(conn, news);
    }

    /// Notifies of each session that came to need the user or got done, the most urgent's sound
    /// alone (one sound for several, as on Windows: "needs you" if one does, else "done"); each
    /// to MQTT, and to the phone while the user is away.
    fn tell(&mut self, conn: &LocalConnection, news: Vec<News>) {
        let sound_of = |status: Status| if status == Status::NeedsInput { Kind::NeedsYou } else { Kind::Done };
        let Some(kind) = news.iter().map(|n| sound_of(n.status)).min_by_key(|k| *k != Kind::NeedsYou) else { return };
        let mut sound = Some(self.sound(kind));
        for n in news {
            let played = if sound_of(n.status) == kind { sound.take() } else { None };
            self.notify(conn, &n.headline, &n.body, played.unwrap_or(Sound::Silent));
            let event = if n.status == Status::NeedsInput { "needs_you" } else { "done" };
            self.mqtt.event(event, n.name.as_deref(), &n.headline);
            self.push_away(&n.headline, away::Kind::of(n.status), n.reply_of.as_deref());
        }
    }

    /// Copilot's monthly limit at the weekly limit's warning level, and at 95 %: once per
    /// month each (the core's rules), remembered across restarts.
    fn warn_copilot(&mut self, conn: &LocalConnection) {
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let Some((limit, reset)) = self.copilot_shown().and_then(|q| Some((q.limit, q.limit.resets_at?))) else {
            return;
        };
        let due = alerts::copilot_warnings(limit, reset, self.prefs.warn_weekly, now());
        if let Some(w) = alerts::take_fresh(due, &mut self.saved.warned) {
            self.mqtt.event("limit_warning", None, &w.headline);
            self.notify(conn, &w.headline, &w.detail, Sound::Desktop);
            self.save();
        }
    }

    fn act(&mut self, action: Action) {
        self.changed = true;
        match action {
            Action::Refresh => {
                // Not more often than the usage API takes: a rest between two by hand.
                if self.refresh.by_hand(os::now_ms()) {
                    self.next_fetch = os::steady();
                    self.request_snapshot(true);
                }
            }
            Action::Open(id) => self.open(&id),
            Action::Notifications => {
                let before = self.prefs.clone();
                self.prefs.notifications = !self.prefs.notifications;
                // The demo changes nothing of the user's.
                if !demo::active() {
                    self.save_prefs(before);
                }
            }
            Action::Settings => self.open_window("settings"),
            Action::Statistics => self.open_window("statistics"),
            Action::Pair => self.open_window("pair"),
            Action::Live(id) => self.open_live(&id),
            Action::Autostart => {
                let on = !self.autostart;
                // The demo changes nothing of the user's.
                if demo::active() {
                    self.autostart = on;
                } else {
                    self.off_loop(
                        move || autostart::set(on),
                        move |app, done, conn| match done {
                            Ok(()) => app.autostart = on,
                            // Said even with notifications off: it was asked for just now.
                            Err(e) => notify::show(conn, t("Start at login couldn't be changed"), &e, Sound::Desktop),
                        },
                    );
                }
            }
            Action::Hooks => self.set_tracking(),
            Action::Opened => self.seen(),
            Action::Link(url) => open_link(&url),
            Action::Folder(path) => files::open_folder(&path),
            Action::Quit => self.quit = true,
        }
    }

    /// Does what one of Trayward's windows asked (`App1`, `Web1`).
    fn request(&mut self, request: Request) {
        self.changed = true;
        match request {
            Request::LiveLook(id) => self.live.asked(id),
            Request::LiveAnswer(id, number, key) => self.answer_live(&id, number, key.as_deref()),
            Request::Reload => self.reload(),
            Request::Web(ask) => {
                match ask {
                    // Logged once the companion says whether the answer counted.
                    crate::web::Ask::Answer(..) => self.web_log.answering(),
                    // Forgetting the companion clears its log too, as on Windows.
                    crate::web::Ask::ClearLog | crate::web::Ask::Forget => self.clear_web_log(),
                    _ => {}
                }
                let forget = ask == crate::web::Ask::Forget;
                if let Some(web) = &mut self.web {
                    web.ask(ask);
                }
                if forget {
                    // Off at once, so nothing starts it again before the window saved that too
                    // (it also forgets the PIN).
                    self.prefs.web = false;
                    self.prefs.web_send = false;
                    self.prefs.web_answer = false;
                    self.web_pin = None;
                    self.idle.set(self.idle_wanted());
                    self.configure_web();
                }
            }
            Request::Recheck => {
                // The user asked: a locked keyring may be unlocked now, for the tokens too.
                self.read_secrets(true);
                self.forges.poke();
            }
        }
    }

    /// Opens one of the windows (`settings`, `statistics`): `trayward-gtk` shows it, or brings
    /// it to the front when it's open.
    fn open_window(&self, which: &str) {
        self.run_windows(vec![which.to_string()]);
    }

    /// The Welcome window, on the first start and after an update from a Trayward without it, or
    /// `asked` for (`--welcome`). Without the windows' program there's none to show: it's kept for
    /// the start that has it. The demo shows it only when asked, and keeps nothing.
    pub(super) fn greet(&mut self, asked: bool) {
        if self.windows.is_none() {
            return;
        }
        let due = trayward_core::welcome::welcome(self.prefs.settings_version);
        if asked || (due.show && !demo::active()) {
            self.open_window("welcome");
        }
        if due.mark && !demo::active() {
            let before = self.prefs.clone();
            self.prefs.settings_version = trayward_core::welcome::SETTINGS_VERSION;
            self.save_prefs(before);
        }
    }

    /// Starts the windows' program with `args` (and `--demo` in the demo).
    fn run_windows(&self, mut args: Vec<String>) {
        let Some(program) = self.windows.clone() else { return };
        if demo::active() {
            args.push("--demo".to_string());
        }
        launch(&program, &args.iter().map(String::as_str).collect::<Vec<_>>());
    }

    /// Opens session `id`'s live view (`trayward-gtk live <id>`), or brings it to the front.
    fn open_live(&self, id: &str) {
        // An id names a file: only one that is one.
        if trayward_core::hook::valid_session_id(id) {
            self.run_windows(vec!["live".to_string(), id.to_string()]);
        }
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

    /// Saves the change the menu made to the settings (from `before`: Notifications, the one setting
    /// it changes), off the loop, into the file as it is: what the settings window saved meanwhile
    /// stays. One that wasn't saved is said and put back.
    fn save_prefs(&mut self, before: Prefs) {
        let after = self.prefs.clone();
        let undo = before.clone();
        self.settings.saving += 1;
        self.off_loop(
            move || Prefs::save_change(&before, &after),
            move |app, saved, conn| {
                if let Err(e) = saved {
                    notify::show(conn, &f("The settings couldn't be saved: {0}", &[&e]), "", Sound::Desktop);
                    app.prefs.notifications = undo.notifications;
                }
                app.settings.saving -= 1;
                app.reload_if_wanted();
            },
        );
    }

    /// The settings window saved: its settings take effect, and what it switched (Claude Code
    /// hooks, start at login) is read again, off the loop.
    fn reload(&mut self) {
        // The demo's settings window changes nothing: there's nothing to read.
        if demo::active() {
            return;
        }
        self.settings.wanted = true;
        self.reload_if_wanted();
    }

    /// Reads the settings again if that's wanted, one read at a time and none while the menu's
    /// change is being saved: a read overtaken by either would bring older settings back.
    fn reload_if_wanted(&mut self) {
        if !self.settings.start_read() {
            return;
        }
        let dir = self.config_dir.clone();
        let hooks_here = self.tracking.is_some();
        self.off_loop(
            move || (Prefs::read(), autostart::enabled(), hooks_here.then(|| hooks::state(&dir))),
            |app, (prefs, autostart, hooks), _| {
                if !app.settings.read_is_current() {
                    app.reload_if_wanted();
                    return;
                }
                app.autostart = autostart;
                if let (Some(state), Some(_)) = (hooks, app.tracking) {
                    app.tracking = Some(state);
                }
                match prefs {
                    Ok(prefs) => app.apply_prefs(prefs),
                    // Kept as they are: a file that can't be read now isn't the defaults.
                    Err(e) => say(&f("The settings couldn't be read: {0}", &[&e])),
                }
            },
        );
    }

    /// The settings as read again take effect.
    fn apply_prefs(&mut self, prefs: Prefs) {
        let before = std::mem::replace(&mut self.prefs, prefs);
        let gpg_was = before.gpg_timer;
        self.mail.set(&before, &self.prefs);
        self.own.set(&before, &self.prefs);
        trayward_core::i18n::set(self.prefs.language.choice());
        // The GPG key timer switched: looked at now, not at its next turn.
        if self.prefs.gpg_timer != gpg_was {
            self.request_snapshot(true);
        }
        self.read_secrets(false);
        self.configure_mqtt();
        self.readers.set(&self.prefs);
        self.forges.on.store(self.prefs.forge, Ordering::Relaxed);
        self.monitor_on.store(self.prefs.monitor.bits(), Ordering::Relaxed);
        if self.prefs.monitor.bits() == 0 {
            self.monitor = None;
        }
        self.idle.set(self.idle_wanted());
        self.configure_web();
        // A shorter interval: the next refresh comes sooner. Only then: another setting changed
        // mustn't cut short the wait the server asked for (a rate limit).
        if self.prefs.interval_secs < before.interval_secs {
            let soonest = os::steady() + Duration::from_secs(u64::from(self.prefs.interval_secs));
            self.next_fetch = self.next_fetch.min(soonest);
        }
    }

    /// The menu was opened: the sessions that are done count as seen.
    fn seen(&mut self) {
        let at = os::now_ms();
        let done: Vec<String> =
            self.saved.sessions.iter().filter(|s| s.status == Status::Done).map(|s| s.id.clone()).collect();
        let mut changed = false;
        for id in done {
            changed |= self.saved.sessions.mark_seen(&id, at);
        }
        if changed {
            self.save();
        }
    }

    /// How a session's window is brought to the front now: the desktop's way, else the GNOME
    /// Shell extension's while it runs (not in the demo).
    fn way(&self) -> Option<Way> {
        self.switch.or((self.shell && !demo::active()).then_some(Way::Shell))
    }

    /// Whether a session in VS Code's extension opens there (not in the demo, whose folders are
    /// made up).
    fn opens_in_vscode(&self, s: &sessions::Session) -> bool {
        self.code.is_some() && s.in_vscode() && !s.cwd.is_empty() && !demo::active()
    }

    /// Switches to a session: its window to the front.
    fn open(&mut self, id: &str) {
        let Some(s) = self.saved.sessions.get(id) else { return };
        if self.opens_in_vscode(s) {
            self.open_in_vscode(id);
        } else if let (Some(way), Some(pid)) = (self.way(), s.claude_pid) {
            switch::raise_soon(way, pid);
            if self.saved.sessions.mark_seen(id, os::now_ms()) {
                self.save();
            }
        }
    }

    /// Opens a session's folder in VS Code (its workspace's, if a window has it open), which
    /// brings that window to the front.
    fn open_in_vscode(&mut self, id: &str) {
        let (Some(code), Some(s)) = (self.code.clone(), self.saved.sessions.get(id)) else { return };
        let (dir, cwd, id) = (self.config_dir.clone(), s.cwd.clone(), id.to_string());
        // VS Code's lock files are read off the loop.
        self.off_loop(
            move || {
                let locks = vscode::read_locks(&dir, true);
                let folder = vscode::workspace_folder(&locks, &cwd).unwrap_or(cwd);
                // A whole path, never one that `code` could take for an option.
                let whole = Path::new(&folder).is_absolute();
                if whole {
                    // `code` hands the folder to the running VS Code and ends, or starts VS Code.
                    launch(&code, &[&folder]);
                }
                whole
            },
            move |app, opened, _| {
                if opened && app.saved.sessions.mark_seen(&id, os::now_ms()) {
                    app.save();
                }
            },
        );
    }

    fn handle(&mut self, event: Event, conn: &LocalConnection) {
        self.changed = true;
        match event {
            Event::Fetched(usage, plan) => self.on_fetched(usage, plan, conn),
            Event::Snapshot(snap) => self.on_snapshot(*snap, conn),
            Event::Hook(m) => {
                let before = self.saved.sessions.states();
                if self.saved.sessions.apply(&m) {
                    self.announce(&before, conn);
                    self.save();
                }
            }
            Event::Week(monday, week) => self.on_week(monday, &week, conn),
            Event::Push(config) => self.push = config.map(|c| *c),
            Event::KeyringLocked(locked) => {
                self.changed |= self.keyring_locked != locked;
                self.keyring_locked = locked;
            }
            Event::MqttPassword(password) => {
                self.mqtt_password = password;
                self.configure_mqtt();
            }
            Event::Codex(snap) => {
                let before = std::mem::take(&mut self.codex.sessions);
                self.announce_other(conn, Provider::Codex.name(), &before, &snap.sessions);
                self.codex = *snap;
            }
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
            Event::WebPin(pin) => {
                self.web_pin = pin.map(|p| *p);
                self.idle.set(self.idle_wanted());
                self.configure_web();
                self.changed = true;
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
            Event::Forge(snap) => self.on_forge(*snap),
            Event::LiveDialog(id, dialog, started) => {
                let pressing = self.sending.pressing(&id);
                self.live.read(id, dialog.map(|d| *d), started, pressing);
            }
            Event::LiveAnswered(answered) => {
                let (id, label, typed) = *answered;
                self.sending.pressed(&id);
                self.live.pressed(&id);
                if let Some(why) = self.why_not_typed(trayward_core::terminal::Press::Answer, &typed) {
                    notify::show(conn, &f("Not answered: {0}", &[&label]), &why, Sound::Silent);
                }
            }
            Event::Then(then) => then(self, conn),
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

    /// Claude Code hooks on or off: Trayward's hooks in Claude Code's settings, added or removed.
    fn set_tracking(&mut self) {
        let Some(state) = self.tracking else { return };
        let on = state != tracking::State::On;
        let dir = self.config_dir.clone();
        // Claude Code's settings are read and written (and synced to the disk) off the loop.
        self.off_loop(
            move || {
                let set = crate::program::tray().and_then(|tray| tracking::set_for(&dir, on, &tray));
                (set, hooks::state(&dir))
            },
            |app, (set, now), conn| {
                if let Err(e) = set {
                    // Said even with notifications off: it was asked for just now.
                    notify::show(conn, t("Couldn't change the Claude Code hooks"), &e, Sound::Desktop);
                }
                if app.tracking.is_some() {
                    app.tracking = Some(now);
                }
            },
        );
    }

    /// The timers: the next refresh, the next reading of the sessions, a limit that reset.
    fn tick(&mut self, conn: &LocalConnection) {
        let at = Instant::now();
        if !self.fetching && os::steady() >= self.next_fetch {
            match self.refresh.held_for() {
                // The server asked to wait (Retry-After): not before then, whoever asks.
                Some(wait) => self.next_fetch = os::steady() + Duration::from_secs(u64::from(wait)),
                None => self.fetch(),
            }
        }
        if at >= self.next_snapshot {
            self.request_snapshot(false);
        }
        self.announce_freed(conn);
        // The activity log's old entries go also while no phone does anything (as on Windows).
        if !demo::active() && self.saved.web_activity.prune(os::now_ms()) {
            self.save();
            self.changed = true;
        }
        self.summarize_week();
        self.warn_caches(conn);
        self.send_away(None);
        self.look_live();
        self.say_refused(conn);
    }

    /// A session found in a terminal keys can't go into, for a reason worth knowing (GNU screen
    /// 4, a terminal whose program isn't installed): said once, on the PC, as the phone only
    /// shows that it can't type there.
    fn say_refused(&mut self, conn: &LocalConnection) {
        for (place, why) in self.sending.reach.refused() {
            let session = self.saved.sessions.iter().find(|s| crate::send::place(s) == Some(place));
            let name = session.map(sessions::Session::display_name).unwrap_or_default();
            notify::show(conn, &f("Phones can't type into {0}", &[&name]), &why, Sound::Silent);
        }
    }

    /// While live views are open and their sessions wait for the user in a terminal keys reach:
    /// the dialog there, read on a thread of its own now and then (the core's rules), for each.
    fn look_live(&mut self) {
        for id in self.live.following() {
            let Some(s) = self.saved.sessions.get(&id) else { continue };
            let waits = s.status == Status::NeedsInput;
            let place = crate::send::place(s).filter(|p| self.sending.reach.reachable(*p));
            let pressing = self.sending.pressing(&id);
            let Some(started) = self.live.start_look(&id, waits && place.is_some(), pressing) else { continue };
            let Some(place) = place else { continue };
            let events = self.events.clone();
            std::thread::spawn(move || {
                let dialog = crate::send::look(place).map(Box::new);
                let _ = events.send(Event::LiveDialog(id, dialog, started));
            });
        }
    }

    /// Option `number` of session `id`'s dialog, picked in its live view under the dialog keyed
    /// `shown`: its key is pressed if that dialog is still the one read; a notification says when
    /// it couldn't be.
    fn answer_live(&mut self, id: &str, number: u32, shown: Option<&str>) {
        let place =
            self.saved.sessions.get(id).and_then(crate::send::place).filter(|p| self.sending.reach.reachable(*p));
        let pick = self.live.pick(id, number, shown, place.is_some(), self.sending.pressing(id));
        let (trayward_core::terminal::live::Pick::Press(answer), Some(place)) = (pick, place) else { return };
        self.sending.press(id);
        let (events, id) = (self.events.clone(), id.to_string());
        std::thread::spawn(move || {
            let typed = crate::send::answer(place, &answer);
            let _ = events.send(Event::LiveAnswered(Box::new((id, answer.label, typed))));
        });
    }

    /// Warns once when the prompt cache of a session that waits for the user enters its last
    /// minutes (the core's rule): a notification with the cache's sound, and to the phone in away
    /// mode when that's switched on.
    fn warn_caches(&mut self, conn: &LocalConnection) {
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        // Waiting for the user: needing them, or done (also one seen, for a while), as on Windows.
        let at = os::now_ms();
        let waiting = self.shown().filter(|s| s.status == Status::NeedsInput || s.finished(at));
        let Some((s, expires)) = sessions::cache_due(waiting, &self.cache_warned, now()) else { return };
        let (id, name, about) = (s.id.clone(), s.display_name(), s.description().unwrap_or_default().to_string());
        self.cache_warned.insert(id.clone(), expires);
        let minutes = (expires - now() + 59) / 60;
        let headline = f("{0}: cache expires in {1}m", &[&name, &minutes]);
        let sound = self.sound(Kind::Cache);
        self.notify(conn, &headline, &about, sound);
        self.push_away(&headline, away::Kind::Cache, Some(&id));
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
        let saved = &mut self.saved;
        let interval = self.prefs.interval_secs;
        let wait = self.refresh.fetched(&result, plan, &mut saved.plan, &mut saved.history, interval, now());
        self.next_fetch = os::steady() + Duration::from_secs(u64::from(wait));
        match result {
            Ok(u) => {
                // A window that just ended: kept with its days, for the statistics' weeks from reset
                // to reset (the days split as on Windows by default).
                if u.weekly.is_some() && !demo::active() {
                    let split = forecast::DEFAULT_SPLIT;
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
                self.warn_limits(conn);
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
        self.next_snapshot = Instant::now() + SNAPSHOT_EVERY;
        let known = self
            .saved
            .sessions
            .iter()
            .map(|s| collector::Known { id: s.id.clone(), cwd: s.cwd.clone(), distro: s.distro.clone() })
            .collect();
        let gpg = self.prefs.gpg_timer;
        let _ = self.collector.send(collector::Request { known, force, transcripts: true, wsl: false, gpg });
    }

    fn on_snapshot(&mut self, snap: collector::Snapshot, conn: &LocalConnection) {
        let at = if snap.listed_at_ms > 0 { snap.listed_at_ms } else { os::now_ms() };
        let sessions = &mut self.saved.sessions;
        let before = sessions.states();
        let mut changed = sessions.sync(&snap.listed, at);
        // Those whose Claude Code ended are gone from the menu.
        changed |= sessions.drop_ended(at);
        for (id, stats) in snap.stats {
            changed |= sessions.set_stats(&id, stats);
        }
        for (id, name) in snap.workspaces {
            changed |= sessions.set_workspace(&id, name);
        }
        if let Some(archived) = &snap.archived {
            changed |= sessions.set_archived(archived);
        }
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
        self.announce(&before, conn);
        self.read_at = None;
        self.send_away(Some(at));
        self.forges.set_folders(self.forge_folders());
        if changed {
            self.save();
        }
    }

    /// Says which sessions came to need the user or got done since `before` ([`App::tell`]);
    /// not right after the start, when what's found isn't news.
    fn announce(&mut self, before: &HashMap<String, Status>, conn: &LocalConnection) {
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let news = self
            .saved
            .sessions
            .announced(before, self.prefs.hide_archived)
            .into_iter()
            .map(|(s, status)| News {
                headline: sessions::headline(s, status),
                body: s.description().unwrap_or_default().to_string(),
                status,
                name: Some(s.display_name()),
                reply_of: Some(s.id.clone()),
            })
            .collect();
        self.tell(conn, news);
    }

    /// Reads the secrets of what's switched on (away mode's push service, the MQTT broker's
    /// password, the PIN phones type with) from the Secret Service, on a thread of its own. A
    /// locked keyring is asked to unlock here, once, when something switched on keeps a secret
    /// there (merge and pull requests a token): when Trayward starts and when the user acts (the
    /// settings, Recheck), never on a reader's turn. A dialog the user dismissed isn't shown
    /// again for a settings change, only when `asked` (Recheck says so). What a feature that's
    /// off keeps isn't read. Not in the demo.
    fn read_secrets(&self, asked: bool) {
        if demo::active() || !self.keyring {
            return;
        }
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
            let config = read(away, crate::prefs::PUSH_SECRET).and_then(|s| push::Config::load(&s));
            let _ = events.send(Event::Push(config.map(Box::new)));
            let _ = events.send(Event::MqttPassword(read(mqtt, crate::prefs::MQTT_SECRET)));
            let pin = read(pin, crate::prefs::PIN_SECRET).and_then(|p| web::send::Pin::from_text(&p));
            let _ = events.send(Event::WebPin(pin.map(Box::new)));
            let _ = events.send(Event::KeyringLocked(os::secret::locked()));
        });
    }

    /// Tells the web companion whether it's on, its port, and whether phones may type (with
    /// the PIN, once it's read) and answer.
    fn configure_web(&mut self) {
        let (on, port, answering) = (self.prefs.web, self.prefs.web_port, self.prefs.web_answer);
        let pin = self.web_pin.clone().filter(|_| self.prefs.web_send);
        if let Some(web) = &mut self.web {
            web.configure(on, port, pin, answering);
        }
    }

    /// Phones may type now: sending switched on, with a PIN.
    fn web_sending(&self) -> bool {
        self.prefs.web_send && self.web_pin.is_some()
    }

    /// Whether the idle time is asked: for away mode, and for phones typing (keys go only after
    /// nobody used the PC for a while, so where the desktop doesn't say, phones aren't offered it).
    fn idle_wanted(&self) -> bool {
        self.prefs.away || self.web_sending()
    }

    /// Why keys didn't go, for the PC's notification: where the desktop doesn't say how long the
    /// PC has been idle, "in use" is that, not someone at the keyboard.
    fn why_not_typed(
        &self,
        press: trayward_core::terminal::Press,
        typed: &trayward_core::terminal::Typed,
    ) -> Option<String> {
        use trayward_core::terminal::{Press, Typed};
        match typed {
            Typed::InUse if self.idle.known() == Some(false) => Some(
                if press == Press::Text {
                    t("This desktop doesn't say how long the PC has been idle, so nothing was typed.")
                } else {
                    t("This desktop doesn't say how long the PC has been idle, so nothing was pressed.")
                }
                .to_string(),
            ),
            _ => trayward_core::terminal::typed_why(press, typed),
        }
    }

    /// A phone asks something of a session's terminal: done as `send.rs` and the core decide.
    /// Every job but reading a dialog shows a notification on the PC, done or not.
    fn on_web_job(
        &mut self,
        job: web::page::Job,
        reply: crate::send::Reply,
        deadline: Instant,
        conn: &LocalConnection,
    ) {
        let switches = crate::send::Switches {
            kept: self.web.is_some() && self.prefs.web,
            sending: self.web_sending(),
            answering: self.prefs.web_answer,
        };
        let id = job.session().to_string();
        let to = self.events.clone();
        let through = move |after| {
            let _ = to.send(Event::after(after));
        };
        let session = self.saved.sessions.get(&id);
        if let Some(why) = self.sending.job(job.clone(), reply, deadline, session, &switches, through) {
            self.job_ended(&job, Some(why), conn);
        }
    }

    /// A phone's job ended: done, or not and why (`failed`), in a notification, whatever the
    /// notification settings: nothing is typed unseen; and in the activity log.
    fn job_ended(&mut self, job: &web::page::Job, failed: Option<String>, conn: &LocalConnection) {
        let Some(headline) = jobs::headline(job, failed.is_none()) else { return };
        let id = job.session();
        let name = self.saved.sessions.get(id).map(sessions::Session::display_name).unwrap_or_default();
        if let Some(entry) = self.web_log.job(job, &name, failed.clone(), os::now_ms()) {
            self.log_web(entry);
        }
        let session = self.saved.sessions.get(id).map(|s| match s.description() {
            Some(about) => format!("{} · {about}", s.display_name()),
            None => s.display_name(),
        });
        let body = [session, failed].into_iter().flatten().collect::<Vec<_>>().join("\n");
        notify::show(conn, &headline, &body, Sound::Silent);
    }

    /// What the web companion reports: devices to save, a phone that asks to pair (said in a
    /// notification: the settings window answers it).
    fn on_web(&mut self, report: web::companion::Report, conn: &LocalConnection) {
        if self.web.is_none() {
            return;
        }
        if let Some(entry) = self.web_log.report(&report, os::now_ms()) {
            self.log_web(entry);
        }
        if let web::companion::Report::SendTaken(phone) = &report {
            // Said even with notifications off, as each job is: a phone tried PINs.
            let (headline, body) = web::activity::taken_notice(&phone.name);
            notify::show(conn, &headline, &body, self.sound(Kind::NeedsYou));
        }
        let Some(web) = &mut self.web else { return };
        let asked = web.asking().map(|a| a.check.clone());
        if let Some(devices) = web.report(report) {
            self.saved.web_devices = devices;
            self.save();
        }
        let asking = self.web.as_ref().and_then(|w| w.asking()).map(|a| (a.name.clone(), a.check.clone()));
        if let Some((name, check)) = asking.filter(|(_, check)| asked.as_ref() != Some(check)) {
            let headline = f("{0} asks to pair", &[&name]);
            let body = f("Allow it in Trayward's settings if your phone shows {0} too.", &[&check]);
            let sound = self.sound(Kind::NeedsYou);
            self.notify(conn, &headline, &body, sound);
        }
    }

    /// Adds `entry` to the activity log (never in the demo, which keeps nothing), and saves it.
    fn log_web(&mut self, entry: web::activity::Entry) {
        if demo::active() {
            return;
        }
        self.saved.web_activity.add(entry, os::now_ms());
        self.save();
        self.changed = true;
    }

    /// Forgets the activity log (the user agreed, in the settings window).
    fn clear_web_log(&mut self) {
        if demo::active() || self.saved.web_activity.is_empty() {
            return;
        }
        self.saved.web_activity.clear();
        self.save();
        self.changed = true;
    }

    /// The page's status (what the menu shows: the limits and the sessions) and the live views
    /// phones follow; how the companion stands for the settings window.
    fn publish_web(&mut self, item: &Item, conn: &LocalConnection) {
        if self.web.is_none() {
            // The demo's window shows a made-up activity log, as on Windows; nothing listens.
            if demo::active() {
                item.set_web(conn, crate::web::demo_json(os::now_ms()));
            }
            return;
        }
        let status = self.web_status();
        let at = os::now_ms();
        let to = self.events.clone();
        let post = move |id: String, number: u64, feed: serde_json::Value| {
            let _ = to.send(Event::WebFeed(id, number, feed));
        };
        let ids = self.web.as_ref().map(crate::web::Web::followed).unwrap_or_default();
        let followed = ids.into_iter().map(|id| (id.clone(), self.transcript_finder(&id))).collect();
        let json = {
            let Some(web) = &mut self.web else { return };
            web.publish(&status, at);
            web.follow(followed, &post);
            web.json(&self.saved.web_devices, &self.saved.web_activity, at)
        };
        item.set_web(conn, json);
    }

    /// Where a Claude Code session's transcript is, for its live view.
    fn transcript_finder(&self, id: &str) -> Option<crate::web::Finder> {
        let s = self.saved.sessions.get(id)?;
        let (config_dir, session, cwd) = (self.config_dir.clone(), id.to_string(), s.cwd.clone());
        Some(Box::new(move || trayward_core::transcripts::find(&config_dir, &session, &cwd)))
    }

    /// What the page shows: the menu's limits and sessions, by the core's rules (`web::rows`).
    fn web_status(&self) -> web::data::Status {
        use web::rows;
        let at = os::now_ms();
        let t = at / 1000;
        let mut limits = Vec::new();
        if !matches!(self.problem, Some(FetchError::NotUsed)) {
            let u = self.saved.usage.unwrap_or_default();
            limits.push(rows::claude_limits(&u, false, self.saved.usage.is_some(), self.saved.plan.clone(), t));
        }
        limits.extend(self.codex_limits().map(|c| rows::codex_limits(self.codex.plan.as_deref(), &c, t)));
        limits.extend(self.copilot_shown().map(|q| rows::copilot_limits(q, t)));
        // Keys go only after nobody used the PC for a while: not offered where the desktop doesn't
        // say how long it's been idle.
        let sending = self.web_sending() && self.idle.known() != Some(false);
        let terminal =
            |s: &sessions::Session| sending && crate::send::place(s).is_some_and(|p| self.sending.reach.reachable(p));
        let mut placed: Vec<_> =
            self.shown().map(|s| (s.list_place(at), rows::claude_session(s, at, true, terminal(s)))).collect();
        placed.extend(self.other_sessions().map(|(s, provider)| (s.list_place(), rows::other_session(s, provider))));
        web::data::Status {
            updated_at: self.saved.fetched_at,
            error: self.problem.as_ref().map(ToString::to_string),
            limits,
            sessions: sessions::in_list_order(placed),
            hidden: 0,
        }
    }

    /// Hands the MQTT thread the broker to use: the one in the settings while MQTT is on
    /// (never in the demo), else none.
    fn configure_mqtt(&mut self) {
        let broker = (self.prefs.mqtt && !demo::active())
            .then(|| self.prefs.mqtt_broker.as_deref().and_then(|b| mqtt::parse(b).ok()))
            .flatten()
            .map(|b| mqtt::Broker { password: self.mqtt_password.clone().filter(|_| b.user.is_some()), ..b });
        if self.mqtt.configure(broker) {
            self.mqtt_error = None;
            self.publish_mqtt();
        }
    }

    /// What MQTT's state tells (the core's `mqtt::state`): the limits, the plan, the sessions
    /// as the menu shows them, names and states only; counted and with the caches as on Windows
    /// (the core's [`mqtt::Report::with_sessions`]).
    fn mqtt_report(&self) -> mqtt::Report {
        let shown: Vec<&sessions::Session> = self.shown().collect();
        let others = self
            .other_sessions()
            .map(|(s, provider)| mqtt::Listed {
                name: s.project().to_string(),
                status: s.status,
                provider: provider.key(),
            })
            .collect();
        let report = mqtt::Report {
            claude_plan: self.saved.plan.clone(),
            claude: self.saved.usage.unwrap_or_default(),
            codex: self.codex_limits().map(|l| (self.codex.plan.clone(), l)),
            copilot: self.copilot_shown().map(|q| (q.plan.clone(), q.limit)),
            ..mqtt::Report::default()
        };
        report.with_sessions(&shown, others, |s| s.cache_expiring(now()), os::now_ms())
    }

    /// Sends the state to the broker when it changed (the core's publisher keeps what went).
    fn publish_mqtt(&mut self) {
        let read = self.saved.usage.is_some();
        let u = self.saved.usage.unwrap_or_default();
        // Before the first reading, a limit counts as there: its entity doesn't come and go.
        let providers = mqtt::Providers {
            claude: !matches!(self.problem, Some(FetchError::NotUsed)),
            claude_five_hour: !read || u.five_hour.is_some(),
            claude_fable: !read || u.fable.is_some(),
            codex: self.codex_limits().is_some(),
            copilot: self.copilot_shown().is_some(),
            codex_five_hour: self.codex_limits().is_some_and(|c| c.five_hour.is_some()),
        };
        let state = match self.mqtt.broker() {
            Some(_) => mqtt::state(&self.mqtt_report(), now()),
            None => serde_json::Value::Null,
        };
        self.mqtt.publish(providers, &state, VERSION);
    }

    /// Away mode: while nobody has used the PC for the chosen time, a session that needs
    /// the user goes to their phone too, and one that's done when the settings say so (the
    /// core's rules). `session`: the session whose last reply goes along when that's on; such
    /// a push waits until its transcript has been read past the change (`send_away`).
    fn push_away(&mut self, text: &str, kind: away::Kind, session: Option<&str>) {
        let settings = self.prefs.away();
        // (How long it's been idle comes from the idle watch's thread: nothing waits here.)
        if !settings.on || self.push.is_none() || !away::wanted(&settings, kind, false, self.idle.secs()) {
            return;
        }
        let Some(config) = self.push.clone() else { return };
        let line = kind.text(text);
        let priority = self.prefs.priorities.get(config.service(), kind);
        match session.filter(|_| self.prefs.away_reply && kind.with_reply()) {
            None => send_push(config, line, None, priority),
            Some(id) => {
                let after_ms = self.read_at.unwrap_or_else(os::now_ms);
                self.away.add(away::Push { config, line, priority, session: id.to_string(), after_ms });
                if self.read_at.is_none() {
                    self.request_snapshot(false);
                }
            }
        }
    }

    /// Sends the pushes waiting for their reply: those whose transcript a reading that
    /// started at `read_ms` has read, and any that waited too long (the core's).
    fn send_away(&mut self, read_ms: Option<i64>) {
        if self.away.is_empty() {
            return;
        }
        for p in self.away.due(read_ms, os::now_ms()) {
            let reply = self.saved.sessions.get(&p.session).and_then(|s| s.stats.last_reply.clone());
            send_push(p.config, p.line, reply, p.priority);
        }
    }

    /// A kind's sound, as the core's rules let it play: none while sounds are off, and one
    /// for several notifications of a moment.
    fn sound(&mut self, kind: Kind) -> Sound {
        if self.sounds.pass(kind, !self.prefs.sounds) { Sound::Play(kind) } else { Sound::Silent }
    }

    /// The first limit warning that's due and wasn't given yet. Right after the start it
    /// waits for the next reading rather than be lost before the desktop shows notifications.
    fn warn_limits(&mut self, conn: &LocalConnection) {
        let Some(u) = self.saved.usage else { return };
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let t = now();
        alerts::forget_reset(&mut self.saved.warned, t);
        let due = alerts::warnings(&u, self.prefs.levels(), &self.saved.history, t);
        if let Some(w) = alerts::take_fresh(due, &mut self.saved.warned) {
            self.mqtt.event("limit_warning", None, &w.headline);
            self.notify(conn, &w.headline, &w.detail, Sound::Desktop);
        }
    }

    /// Limits that were nearly used up and have just reset.
    fn announce_freed(&mut self, conn: &LocalConnection) {
        let Some(u) = self.saved.usage else { return };
        if self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let free = alerts::freed(&u, &self.saved.warned, now());
        if free.is_empty() {
            return;
        }
        alerts::mark_freed(&mut self.saved.warned, &free);
        self.mqtt.event("free_again", None, alerts::freed_headline(&free));
        let sound = self.sound(Kind::Done);
        self.notify(conn, alerts::freed_headline(&free), t("Back to work, Claude is ready."), sound);
        self.save();
        // Then fresh numbers, as on Windows (unless the server asked to wait: `tick`).
        self.next_fetch = os::steady();
    }

    /// The weekly summary: from Monday 08:00 (local time), once per week, last week's numbers
    /// in a notification. They're counted on a thread of their own (the core's).
    fn summarize_week(&mut self) {
        self.summarize_week_at(now());
    }

    /// [`App::summarize_week`] at `t` (unix seconds).
    fn summarize_week_at(&mut self, t: i64) {
        let on = self.prefs.week_summary && self.prefs.notifications;
        if !on || self.week_pending.is_some() || self.started.elapsed() < alerts::STARTUP_QUIET {
            return;
        }
        let given = self.saved.summary_week;
        let Some(monday) = alerts::summary_due(t, &timefmt::offsets(), given, self.started.elapsed()) else {
            return;
        };
        self.week_pending = Some(monday);
        let roots = [Source { distro: None, config_dir: self.config_dir.clone() }];
        let (events, archived) = (self.events.clone(), self.archived);
        std::thread::spawn(move || {
            let offsets = timefmt::offsets();
            let archived = archived().unwrap_or_default();
            let week = alerts::count_week(&roots, alerts::summary_span(monday, t, &offsets), &offsets, &archived);
            let _ = events.send(Event::Week(monday, Box::new(week)));
        });
    }

    /// Last week, counted: kept for the statistics, and told unless it had nothing to tell.
    /// Either way the summary for that week was given.
    fn on_week(&mut self, monday: i64, week: &alerts::Week, conn: &LocalConnection) {
        self.week_pending = None;
        let this_week = alerts::week_of(now(), &timefmt::offsets());
        alerts::save_weeks(&mut self.saved.weeks, std::slice::from_ref(week), this_week);
        if let Some((headline, detail)) = alerts::week_text(week) {
            self.notify(conn, &headline, &detail, Sound::Desktop);
        }
        self.saved.summary_week = Some(monday);
        self.save();
    }

    fn notify(&self, conn: &LocalConnection, headline: &str, body: &str, sound: Sound) {
        if self.prefs.notifications {
            notify::show(conn, headline, body, sound);
        }
    }

    /// Saves the state soon, all of it as read (not in the demo, which changes nothing of
    /// the user's).
    fn save(&self) {
        if !demo::active() {
            self.writer.save(self.saved.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_bus::{Bus, Calls, Dir, Service, notifications, wait};
    use trayward_core::forge::{Branch, Change, Checks};

    /// An app as the program has one, but reading and writing nothing of the user's: its folders
    /// are the test's, no reader runs, and its notifications go to a stand-in on a bus of its own.
    struct Test {
        app: App,
        events: Receiver<Event>,
        collector: Receiver<collector::Request>,
        mqtt: Receiver<mqtt::Command>,
        conn: LocalConnection,
        shown: Calls,
        _desktop: Service,
        _bus: Bus,
        _dir: Dir,
    }

    impl Test {
        /// None where there's no `dbus-daemon` (CI has one).
        fn new(prefs: Prefs) -> Option<Test> {
            let bus = Bus::start()?;
            let (desktop, shown) = notifications(&bus);
            let dir = Dir::new("app");
            let (events, received) = channel();
            let (collector, requests) = channel();
            let (mqtt, commands) = channel();
            let flag = || Arc::new(AtomicBool::new(false));
            let (mail, own) = (files::Mail::new(&prefs), files::Own::new(&prefs));
            let mut app = App::of(Parts {
                // A folder that isn't there: Claude Code isn't used here, nothing is asked online.
                config_dir: dir.path().join("claude"),
                saved: store::Saved::default(),
                prefs,
                autostart: false,
                collector,
                code: None,
                windows: None,
                switch: None,
                // Nothing of VS Code's on this PC is read.
                archived: || None,
                keyring: false,
                mqtt: mqtt::Publisher::new(mqtt),
                readers: Readers { codex: flag(), copilot: flag(), quota: flag(), poke: flag() },
                web: None,
                forges: Forges {
                    on: flag(),
                    poke: Arc::new(AtomicU64::new(0)),
                    folders: Arc::default(),
                    last: forge::Snapshot::default(),
                },
                monitor_on: Arc::default(),
                mail,
                own,
                events,
            });
            // Long enough ago that what comes is news.
            app.started = Instant::now().checked_sub(alerts::STARTUP_QUIET * 2).unwrap();
            app.changed = false;
            Some(Test {
                app,
                events: received,
                collector: requests,
                mqtt: commands,
                conn: bus.local(),
                shown,
                _desktop: desktop,
                _bus: bus,
                _dir: dir,
            })
        }

        /// The notifications' summaries shown so far (waiting a moment for them).
        fn shown(&self, count: usize) -> Vec<String> {
            self.conn.channel().flush();
            wait(|| self.shown.lock().unwrap().len() >= count);
            self.shown.lock().unwrap().iter().map(|(_, args)| args.clone()).collect()
        }

        /// A hook's event for session `id`.
        fn hook(&mut self, id: &str, event: &str, kind: Option<&str>) {
            let m = HookMessage {
                event: event.into(),
                session_id: id.into(),
                cwd: format!("/home/me/{id}"),
                at_ms: os::now_ms(),
                notification_type: kind.map(str::to_string),
                title: Some(format!("Work on {id}")),
                ..HookMessage::default()
            };
            self.app.handle(Event::Hook(Box::new(m)), &self.conn);
        }
    }

    fn change(number: u64, state: forge::State, checks: Option<Checks>) -> Change {
        Change {
            forge: forge::Forge::GitLab,
            number,
            title: "Fix the login".into(),
            url: format!("https://gitlab.example/shop/-/merge_requests/{number}"),
            project: "team/shop".into(),
            state,
            draft: false,
            checks,
            checks_at: 0,
            updated: 0,
            branch: "fix-login".into(),
        }
    }

    fn other(id: &str, status: Status) -> codex::Session {
        codex::Session {
            id: id.into(),
            cwd: format!("/home/me/{id}"),
            title: "Tidy up".into(),
            status,
            since: 0,
            model: Some("gpt".into()),
            context_tokens: 0,
        }
    }

    #[test]
    fn sessions_that_change_are_announced_with_one_sound() {
        let Some(mut t) = Test::new(Prefs::default()) else { return };
        t.hook("a", "UserPromptSubmit", None);
        t.hook("b", "UserPromptSubmit", None);
        assert!(t.shown(0).is_empty(), "working is no news");
        t.hook("a", "Notification", Some("permission_prompt"));
        t.hook("b", "Stop", None);
        let shown = t.shown(2);
        assert_eq!(shown.len(), 2, "{shown:?}");
        assert!(shown[0].contains("needs you") && shown[0].contains("message-new-instant"), "{}", shown[0]);
        assert!(shown[1].contains("is done"), "{}", shown[1]);
        // The menu: the one that needs you first.
        let view = t.app.view();
        let text = format!("{:?}", view.menu);
        assert!(text.find("Needs you").unwrap_or(usize::MAX) < text.find("Done").unwrap_or(0), "{text}");
        // Opening the menu counts the done one as seen; nothing to open it with here.
        t.app.act(Action::Opened);
        t.app.act(Action::Open("a".into()));
        assert!(t.app.saved.sessions.get("b").is_some());
        // With notifications off, nothing shows.
        t.app.prefs.notifications = false;
        t.hook("a", "Stop", None);
        assert_eq!(t.shown(3).len(), 2);
    }

    /// Without the windows' program there's no Welcome to show: it's kept for the start that has it.
    #[test]
    fn welcome_waits_for_the_windows_program() {
        let Some(mut t) = Test::new(Prefs::default()) else { return };
        t.app.greet(true);
        assert_eq!(t.app.prefs.settings_version, 0);
        // Seen already: nothing is kept again.
        t.app.windows = Some(PathBuf::from("/bin/true"));
        t.app.prefs.settings_version = trayward_core::welcome::SETTINGS_VERSION;
        t.app.greet(false);
        assert_eq!(t.app.settings.saving, 0);
    }

    #[test]
    fn the_other_agents_sessions_show_and_are_announced() {
        let prefs = Prefs { codex: true, copilot: true, copilot_limit: true, ..Prefs::default() };
        let Some(mut t) = Test::new(prefs) else { return };
        let snap = codex::Snapshot { sessions: vec![other("c1", Status::Working)], ..Default::default() };
        t.app.handle(Event::Codex(Box::new(snap)), &t.conn);
        let snap = codex::Snapshot { sessions: vec![other("c1", Status::NeedsInput)], ..Default::default() };
        t.app.handle(Event::Codex(Box::new(snap)), &t.conn);
        t.app.handle(Event::Copilot(vec![other("p1", Status::Working)]), &t.conn);
        t.app.handle(Event::Copilot(vec![other("p1", Status::Done)]), &t.conn);
        let shown = t.shown(2);
        assert!(shown[0].contains("Codex in c1 needs you"), "{shown:?}");
        assert!(shown[1].contains("Copilot in p1 is done"), "{shown:?}");
        let view = format!("{:?}", t.app.view().menu);
        assert!(view.contains("Codex · c1") && view.contains("Copilot · p1"), "{view}");
        let status = t.app.web_status();
        let ids: Vec<&str> = status.sessions.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["c1", "p1"], "in the menu's order");
        let report = t.app.mqtt_report();
        assert_eq!(report.counts, [1, 0, 0], "done ones of other agents aren't counted");
        assert_eq!(t.app.forge_folders(), ["/home/me/c1", "/home/me/p1"]);
        // Copilot's limit: kept when asked, and warned about near its end.
        let limit = usage::Limit { used: 97.0, resets_at: Some(now() + 86_400) };
        let quota = copilot::Quota {
            kind: copilot::Kind::Premium,
            limit,
            remaining: 9.0,
            entitlement: 300.0,
            plan: Some("Pro".into()),
            at: now(),
        };
        t.app.handle(Event::CopilotQuota(Ok(Some(quota))), &t.conn);
        t.app.handle(Event::CopilotQuota(Err("gh isn't there".into())), &t.conn);
        assert!(t.app.copilot_quota.is_some(), "a failed answer keeps the last");
        assert_eq!(t.app.other_limits().len(), 1);
        assert!(t.shown(3).len() >= 3, "the limit's warning");
        // Switched off, they're gone from the menu.
        t.app.prefs.codex = false;
        t.app.prefs.copilot = false;
        assert!(t.app.other_limits().is_empty() && t.app.other_sessions().next().is_none());
    }

    #[test]
    fn a_reading_of_the_usage_warns_and_one_that_failed_says_why() {
        let Some(mut t) = Test::new(Prefs::default()) else { return };
        let weekly = usage::Limit { used: 96.0, resets_at: Some(now() + 3 * 86_400) };
        let five = usage::Limit { used: 20.0, resets_at: Some(now() + 3600) };
        let u = Usage { five_hour: Some(five), weekly: Some(weekly), fable: None };
        t.app.handle(Event::Fetched(Ok(u), refresh::Plan::Asked(Some("Max".into()))), &t.conn);
        assert_eq!(t.app.saved.usage, Some(u));
        assert!(!t.shown(1).is_empty(), "the weekly limit's warning");
        let status = t.app.web_status();
        assert_eq!(status.limits[0].rows.len(), 2);
        assert!(t.app.view().label.contains("96"));
        t.app.publish_mqtt();
        // A failed reading keeps the numbers and says why.
        t.app.handle(Event::Fetched(Err(FetchError::BadResponse), refresh::Plan::NotAsked), &t.conn);
        assert!(t.app.problem.is_some() && t.app.saved.usage.is_some());
        // Claude Code not used here: nothing to show.
        t.app.handle(Event::Fetched(Err(FetchError::NotUsed), refresh::Plan::NotAsked), &t.conn);
        assert_eq!(t.app.saved.usage, None);
        assert!(t.app.web_status().limits.is_empty());
        // The next reading: asked on a thread, in a folder that isn't there (nothing online).
        t.app.next_fetch = os::steady();
        t.app.tick(&t.conn);
        assert!(t.app.fetching);
        // The tick asks other readers too: their answers may come first.
        let until = Instant::now() + Duration::from_secs(5);
        let (read, plan) = loop {
            let event = t.events.recv_timeout(until.saturating_duration_since(Instant::now())).unwrap();
            if let Event::Fetched(read, plan) = event {
                break (read, plan);
            }
        };
        assert_eq!((&read, &plan), (&Err(FetchError::NotUsed), &refresh::Plan::NotAsked));
        t.app.handle(Event::Fetched(read, plan), &t.conn);
        assert!(!t.app.fetching);
        assert!(t.collector.try_iter().count() >= 1, "the sessions were asked for too");
    }

    #[test]
    fn a_weekly_window_that_ended_is_kept_with_its_days() {
        let Some(mut t) = Test::new(Prefs::default()) else { return };
        // Readings of last week's window, which reset an hour ago.
        let ended = now() - 3600;
        let sample = |at: i64, used: f64| forecast::Sample { at, used, resets_at: Some(ended), plan: None };
        t.app.saved.history = vec![sample(ended - 6 * 86_400, 10.0), sample(ended - 7200, 70.0)];
        let weekly = usage::Limit { used: 2.0, resets_at: Some(ended + forecast::WEEK) };
        let u = Usage { five_hour: None, weekly: Some(weekly), fable: None };
        t.app.handle(Event::Fetched(Ok(u), refresh::Plan::NotAsked), &t.conn);
        assert_eq!(t.app.saved.limit_weeks.len(), 1);
        assert_eq!((t.app.saved.limit_weeks[0].resets_at, t.app.saved.limit_weeks[0].used), (ended, 70.0));
        // Once only.
        t.app.handle(Event::Fetched(Ok(u), refresh::Plan::NotAsked), &t.conn);
        assert_eq!(t.app.saved.limit_weeks.len(), 1);
    }

    /// A read of the settings overtaken by the menu's save, or by a later change, isn't taken.
    #[test]
    fn older_settings_never_come_back() {
        let mut file = SettingsFile { wanted: true, ..SettingsFile::default() };
        assert!(file.start_read() && !file.start_read(), "one at a time");
        assert!(file.read_is_current());
        // The menu changes a setting while they're read.
        file.wanted = true;
        assert!(file.start_read());
        file.saving = 1;
        assert!(!file.read_is_current() && !file.start_read(), "not before it's saved");
        file.saving = 0;
        assert!(file.start_read());
        // Saved again in the window meanwhile.
        file.wanted = true;
        assert!(!file.read_is_current() && file.start_read() && file.read_is_current());
        assert!(!file.start_read(), "nothing more to read");
    }

    /// A shorter interval brings the next refresh forward; another setting doesn't.
    #[test]
    fn only_a_shorter_interval_refreshes_sooner() {
        let Some(mut t) = Test::new(Prefs { interval_secs: 600, ..Prefs::default() }) else { return };
        let asked = os::steady() + Duration::from_secs(3600);
        t.app.next_fetch = asked;
        t.app.apply_prefs(Prefs { interval_secs: 600, notifications: false, ..Prefs::default() });
        assert_eq!(t.app.next_fetch, asked);
        t.app.apply_prefs(Prefs { interval_secs: 900, ..Prefs::default() });
        assert_eq!(t.app.next_fetch, asked, "a longer one waits as it was");
        t.app.apply_prefs(Prefs { interval_secs: 120, ..Prefs::default() });
        assert!(t.app.next_fetch <= os::steady() + Duration::from_secs(120));
    }

    /// Away: a session that's done goes to the phone, with its last reply once its transcript has
    /// been read past the change; at the PC, nothing does.
    #[test]
    fn a_push_waits_for_the_last_reply() {
        let prefs = Prefs { away: true, away_reply: true, away_done: true, ..Prefs::default() };
        let Some(mut t) = Test::new(prefs) else { return };
        t.app.push = push::Config::from_address("https://ntfy.sh/a-topic");
        // One that asks nothing: the test says how long nobody used the PC.
        t.app.idle = idle::Watch::spawn();
        assert!(t.app.push.is_some());
        t.app.idle.set_secs(Some(5));
        t.app.push_away("shop is done", away::Kind::Done, Some("a"));
        assert!(t.app.away.is_empty(), "the user is here");
        t.app.idle.set_secs(Some(3600));
        t.app.push_away("shop is done", away::Kind::Done, Some("a"));
        assert!(!t.app.away.is_empty());
    }

    #[test]
    fn a_limit_free_again_and_the_week_are_told() {
        let Some(mut t) = Test::new(Prefs::default()) else { return };
        // Nearly used up and warned about, then reset.
        let weekly = usage::Limit { used: 99.0, resets_at: Some(now() + 3 * 86_400) };
        let u = Usage { five_hour: None, weekly: Some(weekly), fable: None };
        t.app.handle(Event::Fetched(Ok(u), refresh::Plan::NotAsked), &t.conn);
        let warned = t.shown(1).len();
        let reset = usage::Limit { used: 99.0, resets_at: Some(now() - 1) };
        t.app.saved.usage = Some(Usage { weekly: Some(reset), ..u });
        t.app.next_fetch = os::steady() + Duration::from_secs(600);
        t.app.announce_freed(&t.conn);
        assert!(t.shown(warned + 1).len() > warned, "free again");
        assert!(t.app.next_fetch <= os::steady(), "then fresh numbers");
        let week = alerts::Week { prompts: 12, sessions: 3, ..alerts::Week::default() };
        t.app.week_pending = Some(0);
        t.app.handle(Event::Week(1_700_000_000, Box::new(week)), &t.conn);
        assert_eq!(t.app.saved.summary_week, Some(1_700_000_000));
        assert_eq!(t.app.week_pending, None);
        assert!(t.shown(warned + 2).len() > warned + 1, "last week's summary");
    }

    #[test]
    fn a_waiting_sessions_cache_is_warned_about_once() {
        let Some(mut t) = Test::new(Prefs::default()) else { return };
        t.hook("a", "UserPromptSubmit", None);
        t.hook("a", "Notification", Some("permission_prompt"));
        let before = t.shown(1).len();
        let mut stats = t.app.saved.sessions.get("a").unwrap().stats.clone();
        stats.cache_expires_at = Some(now() + 300);
        t.app.saved.sessions.set_stats("a", stats);
        t.app.warn_caches(&t.conn);
        t.app.warn_caches(&t.conn);
        let shown = t.shown(before + 2);
        assert_eq!(shown.len(), before + 1, "{shown:?}");
        assert!(shown[before].contains("cache expires in 5m"), "{}", shown[before]);
    }

    #[test]
    fn merge_requests_show_in_the_menu_and_by_their_sessions() {
        let prefs = Prefs { forge: true, ..Prefs::default() };
        let Some(mut t) = Test::new(prefs) else { return };
        t.hook("a", "UserPromptSubmit", None);
        let mut snap = forge::Snapshot::default();
        let branch = Branch {
            name: "fix-login".into(),
            change: Some(change(42, forge::State::Open, None)),
            checks: Some(Checks::Failed),
            checks_at: 0,
        };
        snap.sessions.insert("/home/me/a".into(), branch);
        snap.mine.push(change(42, forge::State::Open, Some(Checks::Failed)));
        t.app.handle(Event::Forge(Box::new(snap.clone())), &t.conn);
        let line = t.app.branch_line("/home/me/a", "Work on a").unwrap();
        assert!(line.contains("!42"), "{line}");
        assert!(format!("{:?}", t.app.view().menu).contains("!42"));
        // Merged: said in a notification, unless that's switched off (it is here: nothing opens).
        t.app.prefs.forge_notify = false;
        let mut merged = snap.clone();
        merged.mine[0].state = forge::State::Merged;
        t.app.on_forge(merged.clone());
        assert_eq!(t.app.forges.last, merged);
        // The window's state: each tool and the line above them.
        let state = t.app.window_state();
        assert_eq!(state.forge.tools.len(), 2);
        assert!(state.dialogs.is_empty());
        // Off: no branch lines, no requests in the menu.
        t.app.prefs.forge = false;
        assert_eq!(t.app.branch_line("/home/me/a", "Work on a"), None);
        // The folders go to the reader once, sorted and without repeats; the same again asks nothing.
        t.app.forges.set_folders(vec!["/b".into(), String::new(), "/a".into(), "/b".into()]);
        t.app.forges.set_folders(vec!["/a".into(), "/b".into()]);
        assert_eq!(*t.app.forges.folders.lock().unwrap(), ["/a", "/b"]);
        assert_eq!(t.app.forges.poke.load(Ordering::Relaxed), 1);
        t.app.request(Request::Recheck);
        assert_eq!(t.app.forges.poke.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn the_menus_clicks_do_what_they_say() {
        let Some(mut t) = Test::new(Prefs::default()) else { return };
        t.app.act(Action::Refresh);
        assert!(t.collector.try_recv().is_ok_and(|r| r.force), "read now");
        // No windows' program, no tracking, no web companion: nothing happens, nothing breaks.
        for action in [
            Action::Settings,
            Action::Statistics,
            Action::Pair,
            Action::Live("a".into()),
            Action::Live("../x".into()),
            Action::Hooks,
            Action::Link("http://example.org".into()),
        ] {
            t.app.act(action);
        }
        for request in [
            Request::Web(crate::web::Ask::Pair),
            Request::LiveLook("a".into()),
            Request::LiveAnswer("a".into(), 1, None),
        ] {
            t.app.request(request);
        }
        assert_eq!(t.app.live.following(), ["a"]);
        // The live view's session waits in no tmux: nothing is read or pressed.
        t.hook("a", "Notification", Some("permission_prompt"));
        t.app.look_live();
        assert!(t.events.try_recv().is_err());
        let dialog = trayward_core::web::screen::Dialog {
            options: vec![trayward_core::web::screen::Choice { number: 1, label: "Yes".into(), typed: false }],
            ..Default::default()
        };
        t.app.handle(Event::LiveDialog("a".into(), Some(Box::new(dialog)), 0), &t.conn);
        t.app.handle(Event::LiveDialog("a".into(), None, 0), &t.conn);
        t.app.handle(
            Event::LiveAnswered(Box::new(("a".into(), "Yes".into(), trayward_core::terminal::Typed::Gone))),
            &t.conn,
        );
        assert!(t.shown(1).iter().any(|s| s.contains("Not answered: Yes")));
        t.app.act(Action::Quit);
        assert!(t.app.quit);
    }

    /// Opening the menu counts as having seen what's done, and a session seen stays among the
    /// done ones (`Done · now`), as on Windows; its cache is still warned about and told to MQTT.
    #[test]
    fn a_session_seen_stays_among_the_done_ones() {
        let Some(mut t) = Test::new(Prefs::default()) else { return };
        t.hook("a", "Stop", None);
        t.hook("b", "UserPromptSubmit", None);
        t.app.act(Action::Opened);
        assert_eq!(t.app.saved.sessions.get("a").map(|s| s.status), Some(Status::Idle), "seen");
        let menu = format!("{:?}", t.app.view().menu);
        let (working, done) = (menu.find("b · Working · now"), menu.find("a · Done · now"));
        assert!(working.is_some() && done.is_some() && working < done, "{menu}");
        // Its cache runs out soon: it still waits for the user.
        let expires = now() + 120;
        let mut stats = t.app.saved.sessions.get("a").unwrap().stats.clone();
        stats.cache_expires_at = Some(expires);
        t.app.saved.sessions.set_stats("a", stats);
        let report = t.app.mqtt_report();
        assert_eq!(report.caches, [("a".to_string(), expires)]);
        assert_eq!(report.counts, [0, 1, 1]);
        t.app.warn_caches(&t.conn);
        assert!(t.shown(1).iter().any(|s| s.contains("a: cache expires in 2m")), "{:?}", t.shown(1));
    }

    /// What's done off the loop (a file read or written) comes back to it.
    #[test]
    fn work_off_the_loop_comes_back_to_it() {
        let Some(mut t) = Test::new(Prefs::default()) else { return };
        t.app.off_loop(|| 41 + 1, |app, n, _| app.autostart = n == 42);
        let back = t.events.recv_timeout(Duration::from_secs(5)).unwrap();
        t.app.handle(back, &t.conn);
        assert!(t.app.autostart);
    }

    #[test]
    fn the_mailbox_shows_whats_unread_while_on() {
        use trayward_core::mailbox::{Inbox, Message, Snapshot};
        use trayward_core::status::Tone;
        trayward_core::i18n::set(trayward_core::i18n::Choice::English);
        let Some(mut t) = Test::new(Prefs { mailbox: true, ..Prefs::default() }) else { return };
        // Switched on: looked for until its reader answers.
        assert_eq!(t.app.window_state().mailbox.line.tone, Tone::Busy);
        t.hook("shop", "UserPromptSubmit", None);
        let message =
            Message { path: PathBuf::new(), from: Some("api".into()), topic: "dns".into(), at: now(), reply: false };
        let snap = Snapshot {
            root: Some(PathBuf::from("/m")),
            inboxes: vec![Inbox {
                name: "shop".into(),
                path: PathBuf::from("/m/shop"),
                unread: vec![message],
                unread_count: 1,
                done: 0,
                last_done: None,
            }],
        };
        t.app.handle(Event::Mailbox(Box::new(snap.clone())), &t.conn);
        // The folder found is kept for the next start.
        assert_eq!(t.app.saved.mailbox_found.as_deref(), Some("/m"));
        let menu = format!("{:?}", t.app.view().menu);
        assert!(menu.contains("Mailbox · 1 unread") && menu.contains("shop · Working · now · ✉ 1"), "{menu}");
        let state = t.app.window_state().mailbox;
        assert_eq!((state.line.tone, state.line.text.as_str()), (Tone::Good, "✓ Found: /m"));
        assert_eq!((state.inboxes.len(), state.inboxes[0].session), (1, true));
        // Clicking an inbox opens only a folder that's there.
        t.app.act(Action::Folder(PathBuf::from("/m/shop")));
        t.app.act(Action::Folder(PathBuf::from("relative")));

        // Another folder set: looked for again, nothing of the old one shown meanwhile; one set by
        // hand isn't kept as found.
        let before = t.app.prefs.clone();
        let set = Prefs { mailbox_dir: Some("/n".into()), ..before.clone() };
        t.app.mail.set(&before, &set);
        t.app.prefs = set.clone();
        assert!(t.app.view().menu.iter().all(|e| !format!("{e:?}").contains("Mailbox")));
        let other = Snapshot { root: Some(PathBuf::from("/n")), inboxes: Vec::new() };
        t.app.handle(Event::Mailbox(Box::new(other)), &t.conn);
        assert_eq!(t.app.saved.mailbox_found.as_deref(), Some("/m"));
        assert_eq!(t.app.window_state().mailbox.line.text, "✓ /n");
        t.app.handle(Event::Mailbox(Box::default()), &t.conn);
        assert_eq!(t.app.window_state().mailbox.line.text, "Not there: /n");

        // Off: nothing of it, also not what its reader sends just after.
        let off = Prefs { mailbox: false, ..set.clone() };
        t.app.mail.set(&set, &off);
        t.app.prefs = off;
        assert!(!t.app.mail.on.load(Ordering::Relaxed) && t.app.mail.poke.load(Ordering::Relaxed));
        t.app.handle(Event::Mailbox(Box::new(snap)), &t.conn);
        assert_eq!(t.app.mailbox_shown(), None);
        assert_eq!(t.app.window_state().mailbox, state::Mailbox::default());
        assert!(!format!("{:?}", t.app.view().menu).contains('✉'));
    }

    #[test]
    fn the_users_extensions_show_and_do_nothing_else() {
        use trayward_core::extensions::{File, Snapshot};
        trayward_core::i18n::set(trayward_core::i18n::Choice::English);
        let prefs = Prefs { own_extensions: true, extensions_on: vec!["nas-backup".into()], ..Prefs::default() };
        let Some(mut t) = Test::new(prefs) else { return };
        let file = r#"{"version": 1, "id": "nas-backup", "label": "Backup",
            "flyout": [{"label": "Photos", "type": "text", "value": "Copying", "link": "https://x"}]}"#;
        let other = r#"{"version": 1, "id": "other", "label": "Other",
            "flyout": [{"label": "Lights", "type": "text", "value": "On"}]}"#;
        let snap = Snapshot {
            dir: Some(PathBuf::from("/x")),
            files: vec![
                File { name: "backup.json".into(), read: trayward_core::extensions::parse(file, now()) },
                File { name: "other.json".into(), read: trayward_core::extensions::parse(other, now()) },
                File { name: "bad.json".into(), read: Err("not JSON".into()) },
            ],
            more: 0,
        };
        t.app.handle(Event::Extensions(Box::new(snap.clone())), &t.conn);
        let menu = t.app.view().menu;
        assert!(menu.contains(&view::Entry::Info("Photos: Copying".into())), "{menu:?}");
        // Only the one switched on.
        assert!(!format!("{menu:?}").contains("Lights"));
        // Nothing it says opens, runs or sends anything: no notification, nothing to click.
        assert!(!format!("{menu:?}").contains("https://x"));
        assert!(t.shown(0).is_empty() && t.events.try_recv().is_err());
        let state = t.app.window_state().extensions;
        let ids: Vec<Option<&str>> = state.files.iter().map(|f| f.id.as_deref()).collect();
        assert_eq!(ids, [Some("nas-backup"), Some("other"), None]);
        assert_eq!(state.files[2].detail, "not JSON");
        assert!(state.dir.is_some());

        // Switched off: the folder is no longer read, nothing of it kept or shown.
        let before = t.app.prefs.clone();
        let off = Prefs { own_extensions: false, ..before.clone() };
        t.app.own.set(&before, &off);
        t.app.prefs = off.clone();
        assert!(!t.app.own.on.load(Ordering::Relaxed) && t.app.own.poke.load(Ordering::Relaxed));
        t.app.handle(Event::Extensions(Box::new(snap)), &t.conn);
        assert!(t.app.extensions_shown().is_empty() && t.app.window_state().extensions.files.is_empty());
        // The same settings again: nothing to look at anew.
        t.app.own.poke.store(false, Ordering::Relaxed);
        t.app.own.set(&off, &off);
        assert!(!t.app.own.poke.load(Ordering::Relaxed));
    }

    #[test]
    fn phones_type_only_where_the_desktop_says_how_long_the_pc_is_idle() {
        use trayward_core::terminal::{Press, Typed};
        let Some(mut t) = Test::new(Prefs { web_send: true, ..Prefs::default() }) else { return };
        t.app.web_pin = web::send::Pin::new("a long enough pin 4711").ok();
        assert!(t.app.idle_wanted(), "asked for phones typing, away mode off");
        // A session in a terminal that takes keys.
        let m = HookMessage {
            event: "UserPromptSubmit".into(),
            session_id: "a".into(),
            cwd: "/home/me/a".into(),
            at_ms: os::now_ms(),
            entrypoint: Some("cli".into()),
            claude_pid: Some(4242),
            claude_started: Some(7),
            ..HookMessage::default()
        };
        t.app.handle(Event::Hook(Box::new(m)), &t.conn);
        t.app.sending.reach.reach(crate::send::Place::of(4242, 7));
        let offered = |t: &Test| t.app.web_status().sessions.iter().find(|s| s.id == "a").is_some_and(|s| s.terminal);
        // Not asked yet, or the desktop says: offered, and "in use" is someone at the PC.
        assert!(offered(&t));
        let in_use = t.app.why_not_typed(Press::Text, &Typed::InUse).unwrap();
        assert!(in_use.contains("in use"), "{in_use}");
        assert_eq!(t.app.window_state().idle, None);
        // KDE Plasma on Wayland, sway: not offered, and why says so.
        t.app.idle.set_known(Some(false));
        assert!(!offered(&t));
        assert_eq!(t.app.window_state().idle, Some(false));
        for press in [Press::Text, Press::Answer] {
            let why = t.app.why_not_typed(press, &Typed::InUse).unwrap();
            assert!(why.contains("doesn't say how long"), "{why}");
        }
        assert_eq!(t.app.why_not_typed(Press::Text, &Typed::Sent), None);
        t.app.idle.set_known(Some(true));
        assert!(offered(&t));
    }

    #[test]
    fn a_phones_job_that_cant_be_done_is_refused_and_said() {
        let Some(mut t) = Test::new(Prefs { web_send: true, ..Prefs::default() }) else { return };
        t.app.web_pin = web::send::Pin::new("a long enough pin 4711").ok();
        assert!(t.app.web_sending());
        t.hook("a", "Notification", Some("permission_prompt"));
        let phone = trayward_core::web::router::Phone { id: "d1".into(), name: "Pixel".into() };
        let (reply, answer) = channel();
        let job = web::page::Job::Stop("a".into(), phone);
        // Come too late: the phone was told it failed, so nothing is done, and the PC says so.
        let late = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        t.app.handle(Event::WebJob(Box::new(job.clone()), reply, late), &t.conn);
        assert!(answer.recv_timeout(Duration::from_secs(1)).unwrap().is_err());
        let shown = t.shown(2);
        assert!(shown.iter().any(|s| s.contains("Pixel")), "{shown:?}");
        // Its terminal found to be one that can't be used: said once, with why.
        let place = crate::send::Place::of(4242, 7);
        t.app.sending.reach.refuse(place, "typing into GNU screen needs version 5 or newer");
        let had = t.shown(0).len();
        t.app.say_refused(&t.conn);
        let shown = t.shown(had + 1);
        let said = shown.last().is_some_and(|s| s.contains("Phones can't type into") && s.contains("version 5"));
        assert!(shown.len() == had + 1 && said, "{shown:?}");
        t.app.say_refused(&t.conn);
        assert_eq!(t.shown(had + 1).len(), had + 1, "once");
        // A job's keys that went through: the session may take the next.
        t.app.sending.press("a");
        t.app.handle(Event::WebTyped(Box::new((job, trayward_core::terminal::Typed::Sent))), &t.conn);
        assert!(!t.app.sending.pressing("a"));
        // The PIN gone: phones may type no more.
        t.app.handle(Event::WebPin(None), &t.conn);
        t.app.handle(Event::WebFeed("a".into(), 1, serde_json::Value::Null), &t.conn);
        assert!(!t.app.web_sending());
        t.app.publish_web(&Item::start(&t.conn, t.app.view()).unwrap().0, &t.conn);
    }

    /// What phones did and tried goes into the activity log, as on Windows: wrong PINs, a right
    /// lost (said on the PC too), a request to pair answered, an answer with what it approved;
    /// the window clears it, and old entries go by themselves.
    #[test]
    fn what_phones_did_is_logged() {
        use trayward_core::web::activity::{Entry, Kind};
        use trayward_core::web::companion::Report;
        use trayward_core::web::pairing::Asking;
        use trayward_core::web::router::{Answer, Phone};
        use trayward_core::web::screen::{Choice, Dialog};
        trayward_core::i18n::set(trayward_core::i18n::Choice::English);
        let Some(mut t) = Test::new(Prefs { web: true, ..Prefs::default() }) else { return };
        let report = |t: &mut Test, r: Report| t.app.handle(Event::Web(Box::new(r)), &t.conn);
        // Without the companion (the demo's case) nothing is logged.
        report(&mut t, Report::WrongPin(Phone::default(), 4));
        assert!(t.app.saved.web_activity.is_empty());
        let store = t._dir.path().join("certs");
        t.app.web = Some(crate::web::Web::start_in(&store.to_string_lossy(), Vec::new(), |_| {}));
        let phone = Phone { id: "d1".into(), name: "Pixel".into() };
        report(&mut t, Report::WrongPin(phone.clone(), 2));
        report(&mut t, Report::SendTaken(phone.clone()));
        assert!(t.shown(1).iter().any(|s| s.contains("Pixel may no longer send text: 5 wrong PINs")));
        // A phone asks to pair and is allowed in the window: logged once the companion says it counted.
        let asking =
            Asking { name: "iPad".into(), from: "192.168.1.31".parse().unwrap(), expires: i64::MAX, check: "1".into() };
        report(&mut t, Report::Asking(Some(asking)));
        t.app.request(Request::Web(crate::web::Ask::Answer(true, "1".into())));
        report(&mut t, Report::Asking(None));
        report(&mut t, Report::Answered { allow: true, counted: true });
        // A dialog read for a phone, then answered: what the answer approved.
        t.hook("a", "Notification", Some("permission_prompt"));
        let dialog = Dialog {
            text: vec!["Bash command".into(), "npm test".into()],
            options: vec![Choice { number: 1, label: "Yes".into(), typed: false }],
            ..Default::default()
        };
        let key = dialog.key().unwrap();
        t.app.handle(Event::after(crate::send::After::Read(dialog)), &t.conn);
        let answer = Answer { number: 1, label: "Yes".into(), key, text: None, tab: None };
        let job = web::page::Job::Answer("a".into(), answer, phone);
        t.app.handle(Event::WebTyped(Box::new((job, trayward_core::terminal::Typed::Sent))), &t.conn);
        let log: Vec<(Kind, bool, String)> =
            t.app.saved.web_activity.entries.iter().map(|e| (e.kind, e.done, e.what.clone())).collect();
        assert_eq!(
            log,
            [
                (Kind::WrongPin, false, "2".to_string()),
                (Kind::SendTaken, false, "5".to_string()),
                (Kind::Pair, true, String::new()),
                (Kind::Answered, true, "Yes · Bash command · npm test".to_string()),
            ]
        );
        assert_eq!(t.app.saved.web_activity.entries[3].session, "a", "its name, as on Windows");
        t.app.publish_web(&Item::start(&t.conn, t.app.view()).unwrap().0, &t.conn);
        // Old entries go on the tick; the window's Clear log forgets the rest.
        let old = Entry { device: "Old".into(), ..Entry::new(Kind::Stopped, os::now_ms()) };
        t.app.saved.web_activity.add(old, os::now_ms());
        t.app.saved.web_activity.entries.last_mut().unwrap().at = 0;
        t.app.tick(&t.conn);
        assert_eq!(t.app.saved.web_activity.len(), 4, "a month old: gone");
        t.app.request(Request::Web(crate::web::Ask::ClearLog));
        assert!(t.app.saved.web_activity.is_empty());
        // Forgetting the companion clears it too.
        report(&mut t, Report::WrongPin(Phone::default(), 1));
        t.app.prefs.web = true;
        t.app.prefs.web_send = true;
        t.app.web_pin = web::send::Pin::new("a long enough pin 4711").ok();
        t.app.request(Request::Web(crate::web::Ask::Forget));
        assert!(t.app.saved.web_activity.is_empty());
        assert!(!t.app.prefs.web && !t.app.prefs.web_send && t.app.web_pin.is_none(), "off, and it stays off");
        if let Some(web) = t.app.web.take() {
            web.stop();
        }
    }

    #[test]
    fn the_readers_answers_are_kept() {
        let Some(mut t) = Test::new(Prefs::default()) else { return };
        t.app.handle(Event::Push(None), &t.conn);
        t.app.handle(Event::MqttPassword(Some("secret".into())), &t.conn);
        assert_eq!(t.app.mqtt_password.as_deref(), Some("secret"));
        assert!(!t.app.window_state().keyring_locked);
        t.app.handle(Event::KeyringLocked(true), &t.conn);
        assert!(t.app.window_state().keyring_locked, "the windows offer to unlock it");
        t.app.handle(Event::Mqtt(Err("refused".into())), &t.conn);
        t.app.handle(Event::Mqtt(Err("refused".into())), &t.conn);
        assert_eq!(t.app.mqtt_error.as_deref(), Some("refused"));
        // The monitor's second: only while it's on.
        let sample = trayward_core::sysmon::Sample::default();
        t.app.handle(Event::Monitor(Box::new(sample)), &t.conn);
        assert!(t.app.monitor.is_none());
        t.app.prefs.monitor.on = true;
        t.app.prefs.monitor.cpu = true;
        t.app.handle(Event::Monitor(Box::new(sample)), &t.conn);
        assert!(t.app.monitor.is_some());
        // A snapshot of the sessions: taken in, and their folders to the reader of requests.
        let snap = collector::Snapshot { listed_at_ms: os::now_ms(), ..Default::default() };
        t.app.handle(Event::Snapshot(Box::new(snap)), &t.conn);
        t.app.request_snapshot(false);
        assert!(t.collector.try_recv().is_ok_and(|r| !r.force && !r.gpg));
        // Away mode with a push service, but nobody counts as away here: nothing goes.
        t.app.prefs.away = true;
        t.app.push_away("x needs you", away::Kind::NeedsYou, Some("a"));
        t.app.send_away(None);
        assert!(t.app.away.is_empty());
        assert_eq!(t.app.sound(Kind::Done), Sound::Play(Kind::Done));
        t.app.prefs.sounds = false;
        assert_eq!(t.app.sound(Kind::NeedsYou), Sound::Silent);
        t.app.configure_web();
        t.app.save();
        // MQTT switched on with a broker: it's handed the broker (with the password) and the state.
        t.app.prefs.mqtt = true;
        t.app.prefs.mqtt_broker = Some("mqtt://me@127.0.0.1:1883".into());
        t.app.configure_mqtt();
        assert!(t.app.mqtt.broker().is_some_and(|b| b.password.as_deref() == Some("secret")));
        assert!(t.mqtt.try_iter().count() >= 2, "the broker, then the state");
    }

    #[test]
    fn opens_the_windows_and_vs_code_with_their_programs() {
        let Some(mut t) = Test::new(Prefs::default()) else { return };
        // A program that does nothing, in their places.
        t.app.windows = Some(PathBuf::from("/bin/true"));
        t.app.code = Some(PathBuf::from("/bin/true"));
        for action in [Action::Settings, Action::Statistics, Action::Pair, Action::Live("a".into())] {
            t.app.act(action);
        }
        let m = HookMessage {
            event: "UserPromptSubmit".into(),
            session_id: "v".into(),
            cwd: "/home/me/v".into(),
            at_ms: os::now_ms(),
            entrypoint: Some("claude-vscode".into()),
            ..HookMessage::default()
        };
        t.app.handle(Event::Hook(Box::new(m.clone())), &t.conn);
        let s = t.app.saved.sessions.get("v").unwrap();
        assert!(t.app.opens_in_vscode(s));
        assert!(t.app.view().menu.iter().any(|e| matches!(e, view::Entry::Action(_, Action::Open(id)) if id == "v")));
        t.app.act(Action::Open("v".into()));
        // A folder that isn't a whole path: never handed to `code`, which could take it for an option.
        let m = HookMessage { cwd: "--help".into(), ..m };
        t.app.handle(Event::Hook(Box::new(m)), &t.conn);
        assert_eq!(t.app.saved.sessions.get("v").unwrap().cwd, "--help");
        t.app.open_in_vscode("v");
        // The other agents' readers look as the settings say: Copilot's limit is asked for at once.
        let prefs = Prefs { codex: true, copilot: true, copilot_limit: true, ..Prefs::default() };
        t.app.readers.set(&prefs);
        assert!(t.app.readers.poke.load(Ordering::Relaxed) && t.app.readers.codex.load(Ordering::Relaxed));
        t.app.readers.set(&Prefs::default());
    }

    #[test]
    fn last_weeks_summary_is_counted_once_when_due() {
        let Some(mut t) = Test::new(Prefs::default()) else { return };
        let offsets = timefmt::offsets();
        let this_monday = alerts::week_of(now(), &offsets);
        // Monday at 07:00: not yet; at 10:00, last week's summary is counted.
        t.app.summarize_week_at(this_monday + 7 * 3600);
        assert_eq!(t.app.week_pending, None, "due from 08:00");
        t.app.summarize_week_at(this_monday + 10 * 3600);
        assert_eq!(t.app.week_pending, Some(this_monday));
        let monday = this_monday;
        // Counted once: while it's counted, not again.
        t.app.summarize_week_at(this_monday + 10 * 3600);
        let event = t.events.recv_timeout(Duration::from_secs(10)).unwrap();
        let Event::Week(of, week) = event else { panic!("not a week") };
        assert_eq!(of, monday);
        t.app.handle(Event::Week(of, week), &t.conn);
        assert_eq!(t.app.saved.summary_week, Some(monday));
        t.app.summarize_week_at(this_monday + 20 * 3600);
        assert_eq!(t.app.week_pending, None, "given once a week");
        // Switched off: none.
        t.app.prefs.week_summary = false;
        t.app.summarize_week_at(this_monday + 7 * 86_400 + 10 * 3600);
        assert_eq!(t.app.week_pending, None);
    }
}
