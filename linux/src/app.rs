//! The app: its state, the loop that runs it, and what it does with each event. What it
//! decides is the core's (when to refresh, which warnings and announcements come, which
//! sessions show and in what order); this runs it on Linux. Readers run on threads of
//! their own (the usage on one per refresh, the sessions on the core's collector) and send
//! their results here; the loop also answers the tray over D-Bus, and sends without
//! waiting for answers, so nothing in it waits long.

use crate::i18n::{f, t};
use crate::notify::{self, Sound};
use crate::prefs::Prefs;
use crate::switch::{self, Way};
use crate::tray::Item;
use crate::view::{self, Action, Row, View};
use crate::{autostart, hooks, idle, signals};
use dbus::blocking::LocalConnection;
use dbus::blocking::stdintf::org_freedesktop_dbus::RequestNameReply;
use std::collections::HashMap;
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
use trayward_core::{
    alerts, codex, collector, copilot, demo, forge, gpg, os, status, store, timefmt, tracking, vscode, vscode_state,
    web,
};

/// One Trayward per login: the name it takes on the session's bus.
const BUS_NAME: &str = "io.github.thedelta.Trayward";
/// The demo's, so it runs next to the real one.
const DEMO_BUS_NAME: &str = "io.github.thedelta.Trayward.Demo";
/// How often the session lists are read.
const SNAPSHOT_EVERY: Duration = Duration::from_secs(2);
/// The view is made again at least this often: its times (resets, "now") move on.
const VIEW_EVERY: Duration = Duration::from_secs(1);

/// Unix seconds now.
fn now() -> i64 {
    os::now_ms() / 1000
}

/// What the readers send the loop.
enum Event {
    /// The usage, whether the plan's name was asked for, and the name.
    Fetched(Result<Usage, FetchError>, bool, Option<String>),
    Snapshot(Box<collector::Snapshot>),
    /// A hook's event: a session's state as it changes (`hooks.rs`).
    Hook(Box<HookMessage>),
    /// The week the summary is for (its Monday), and the week before it as counted.
    Week(i64, Box<alerts::Week>),
    /// Away mode's push service, as read from the Secret Service.
    Push(Option<Box<push::Config>>),
    /// The MQTT broker's password, as read from the Secret Service.
    MqttPassword(Option<String>),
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
    /// What GitLab and GitHub say of the sessions' branches and the user's requests.
    Forge(Box<forge::Snapshot>),
    /// The system monitor's second.
    Monitor(Box<trayward_core::sysmon::Sample>),
    /// The live view's session's dialog as read (none found), by the read with that number.
    LiveDialog(String, Option<Box<trayward_core::web::screen::Dialog>>, u64),
    /// An answer picked in the live view is through: the session, the option, what the keys did.
    LiveAnswered(Box<(String, String, trayward_core::terminal::Typed)>),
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
    /// Starts the reader, asking while `on`; what it reads goes to `events`.
    fn spawn(on: bool, events: &Sender<Event>) -> Forges {
        let f = Forges {
            on: Arc::new(AtomicBool::new(on)),
            poke: Arc::new(AtomicU64::new(0)),
            folders: Arc::new(Mutex::new(Vec::new())),
            last: forge::Snapshot::default(),
        };
        let to = events.clone();
        let send = move |snap| {
            let _ = to.send(Event::Forge(Box::new(snap)));
        };
        forge::spawn(send, f.on.clone(), f.poke.clone(), f.folders.clone());
        f
    }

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
    /// Starts the readers, looking as `prefs` say; what they read goes to `events`.
    fn spawn(prefs: &Prefs, events: &Sender<Event>) -> Readers {
        let r = Readers {
            codex: Arc::new(AtomicBool::new(false)),
            copilot: Arc::new(AtomicBool::new(false)),
            quota: Arc::new(AtomicBool::new(false)),
            poke: Arc::new(AtomicBool::new(false)),
        };
        r.set(prefs);
        let to = events.clone();
        codex::spawn(
            move |snap| {
                let _ = to.send(Event::Codex(Box::new(snap)));
            },
            r.codex.clone(),
        );
        let to = events.clone();
        copilot::spawn(
            move |sessions| {
                let _ = to.send(Event::Copilot(sessions));
            },
            r.copilot.clone(),
        );
        let to = events.clone();
        copilot::spawn_quota(
            move |q| {
                let _ = to.send(Event::CopilotQuota(q));
            },
            r.quota.clone(),
            r.poke.clone(),
        );
        r
    }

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
    next_fetch: Instant,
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
    /// The jobs phones hand over: which sessions keys go into, which run in tmux.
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
    events: Sender<Event>,
    /// Something changed since the view was made.
    changed: bool,
    view_at: Instant,
    quit: bool,
}

/// Runs the app; the exit code.
pub fn main() -> i32 {
    let demo = std::env::args().skip(1).any(|a| a == "--demo");
    match run(demo) {
        Ok(()) => 0,
        Err(e) => {
            say(&e);
            1
        }
    }
}

/// `trayward-gtk`: next to this program (as installed, or built), else on PATH.
fn windows_program() -> Option<PathBuf> {
    let beside = std::env::current_exe().ok()?.with_file_name("trayward-gtk");
    if beside.is_file() { Some(beside) } else { os::find_program("trayward-gtk") }
}

/// Sends a push on a thread of its own. The reply only goes into the request: it's never
/// logged or shown; a push that failed says why to whoever started Trayward from a terminal.
fn send_push(config: push::Config, line: String, reply: Option<String>, priority: Option<u8>) {
    std::thread::spawn(move || {
        if let Err(e) = push::send(&config, &line, reply.as_deref(), priority) {
            say(&f("Away mode's push wasn't sent: {0}", &[&e]));
        }
    });
}

/// How Claude Code's hooks stand for this app's tray program.
pub fn hooks_state(config_dir: &Path) -> tracking::State {
    crate::program::tray().map_or(tracking::State::Off, |tray| tracking::current_for(config_dir, &tray))
}

/// Opens a request's page in the browser (`xdg-open`): only an `https://` address, as on Windows.
pub fn open_link(url: &str) {
    if let Some(opener) = os::find_program("xdg-open").filter(|_| url.starts_with("https://")) {
        launch(&opener, &[url]);
    }
}

/// Starts `program` with `args` on its own: not waited for (a thread reaps it when it ends), no
/// output kept, and never stopped: `xdg-open` and `code` may run the browser or VS Code itself.
fn launch(program: &Path, args: &[&str]) {
    let _ = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|mut child| std::thread::spawn(move || child.wait()));
}

/// A status line as the settings window takes it: its tone and its text, translated.
fn line(s: status::Status) -> serde_json::Value {
    serde_json::json!({ "tone": tone_name(s.tone), "text": trayward_core::i18n::tr(&s.text) })
}

/// A status line's tone as the settings window names it.
fn tone_name(tone: status::Tone) -> &'static str {
    match tone {
        status::Tone::Plain => "plain",
        status::Tone::Busy | status::Tone::Info => "info",
        status::Tone::Good => "good",
        status::Tone::Warn => "warn",
        status::Tone::Bad => "bad",
    }
}

/// A line for whoever started it from a terminal (at login, nobody reads it).
#[allow(clippy::print_stderr, reason = "the one way to say why it can't run, when started from a terminal")]
fn say(text: &str) {
    eprintln!("trayward: {text}");
}

fn run(demo: bool) -> Result<(), String> {
    let conn = LocalConnection::new_session().map_err(|e| f("No D-Bus session: {0}", &[&e]))?;
    let name = if demo { DEMO_BUS_NAME } else { BUS_NAME };
    match conn.request_name(name, false, false, true).map_err(|e| e.to_string())? {
        RequestNameReply::PrimaryOwner => {}
        _ => return Err(t("Trayward is running already.").to_string()),
    }
    // Only now: a second demo would otherwise replace the running one's files.
    if demo {
        demo::start();
    }
    signals::watch();
    let (events, received) = channel();
    let mut app = App::new(events.clone());
    trayward_core::i18n::set(app.prefs.language.choice());
    // Claude Code's hooks report here while it runs (not to the demo, which reads nothing).
    let _hooks = if demo { None } else { app.listen(events) };
    app.read_secrets();
    app.configure_web();
    app.idle.set(app.prefs.away);
    let (item, registered) = Item::start(&conn, app.view())?;
    // Trayward's GNOME Shell extension shows it without a tray.
    if !registered && !item.shell() {
        say(t(
            "No tray found yet. The icon shows once there is one; on GNOME, turn on Trayward's extension (docs/linux.md).",
        ));
    }
    let ended = app.run(&conn, &item, &received);
    // However it ended (Quit, a signal, the session's bus gone at logout): saved now.
    app.save();
    app.writer.flush();
    if let Some(web) = &app.web {
        web.stop();
    }
    // Say offline and disconnect (the broker's last will covers it otherwise).
    if app.mqtt.broker().is_some() {
        app.mqtt.send(mqtt::Command::Stop);
        std::thread::sleep(Duration::from_millis(300));
    }
    ended
}

impl App {
    fn new(events: Sender<Event>) -> App {
        let config_dir = usage::config_dir();
        let sent = events.clone();
        let collector = collector::spawn(&config_dir, move |snap| {
            let _ = sent.send(Event::Snapshot(Box::new(snap)));
        });
        let now = Instant::now();
        let to_loop = events.clone();
        let mqtt = mqtt::Publisher::new(mqtt::spawn(move |status| {
            let _ = to_loop.send(Event::Mqtt(status));
        }));
        let prefs = Prefs::load();
        let readers = Readers::spawn(&prefs, &events);
        let saved = store::load();
        let gpg = gpg::Timer::new(saved.gpg_unlocked);
        let forges = Forges::spawn(prefs.forge, &events);
        let to = events.clone();
        let monitor_on = trayward_core::sysmon::spawn::<crate::sysmon::Sampler>(move |sample| {
            let _ = to.send(Event::Monitor(Box::new(sample)));
        });
        monitor_on.store(prefs.monitor.bits(), Ordering::Relaxed);
        let web = (!demo::active()).then(|| {
            let to = events.clone();
            let web = crate::web::Web::start(saved.web_devices.clone(), move |report| {
                let _ = to.send(Event::Web(Box::new(report)));
            });
            // What a phone asks of a session's terminal goes to the loop, which has it done (or
            // not); the request's thread waits for what became of it.
            let to = Mutex::new(events.clone());
            web.set_sender(Box::new(move |job| {
                let (reply, answer) = channel();
                let deadline = Instant::now() + jobs::START_BY;
                let sent = to.lock().map(|to| to.send(Event::WebJob(Box::new(job), reply, deadline)));
                if !matches!(sent, Ok(Ok(()))) {
                    return Err(web::router::NotNow::Failed);
                }
                answer.recv_timeout(jobs::SEND_WAIT).unwrap_or(Err(web::router::NotNow::Failed))
            }));
            web
        });
        App {
            config_dir,
            saved,
            writer: store::Writer::spawn(),
            prefs,
            autostart: !demo::active() && autostart::enabled(),
            tracking: None,
            problem: None,
            refresh: Refresh::default(),
            fetching: false,
            next_fetch: now,
            next_snapshot: now,
            collector,
            code: os::find_program("code"),
            windows: windows_program(),
            // Not in the demo, whose sessions' processes are made up.
            switch: if demo::active() { None } else { switch::way() },
            shell: false,
            started: now,
            week_pending: None,
            sounds: chimes::Gate::default(),
            push: None,
            away: away::Waiting::default(),
            read_at: None,
            mqtt,
            mqtt_password: None,
            mqtt_error: None,
            codex: codex::Snapshot::default(),
            copilot: Vec::new(),
            copilot_quota: None,
            readers,
            idle: idle::Watch::spawn(),
            cache_warned: HashMap::new(),
            web,
            web_pin: None,
            sending: crate::send::Sending::default(),
            gpg,
            gpg_check: None,
            forges,
            monitor_on,
            monitor: None,
            live: crate::live::Live::default(),
            events,
            changed: true,
            view_at: now,
            quit: false,
        }
    }

    /// The loop: D-Bus calls, the menu's clicks, the readers' results, the timers.
    fn run(&mut self, conn: &LocalConnection, item: &Item, received: &Receiver<Event>) -> Result<(), String> {
        while !self.quit && !signals::stopping() {
            conn.process(Duration::from_millis(250)).map_err(|e| e.to_string())?;
            while conn.process(Duration::ZERO).map_err(|e| e.to_string())? {}
            item.keep_registered(conn);
            if self.shell != item.shell() {
                self.shell = item.shell();
                self.changed = true;
            }
            for action in item.clicks() {
                self.act(action, conn);
            }
            while let Ok(event) = received.try_recv() {
                self.handle(event, conn);
            }
            self.tick(conn);
            if self.changed || self.view_at.elapsed() >= VIEW_EVERY {
                item.show(conn, self.view());
                self.publish_mqtt();
                self.publish_web(item, conn);
                item.set_state(conn, self.state_json().to_string());
                self.changed = false;
                self.view_at = Instant::now();
            }
        }
        Ok(())
    }

    /// What the tray shows now.
    fn view(&self) -> View {
        let sessions = &self.saved.sessions;
        let mut rows: Vec<Row> = sessions
            .iter()
            .filter(|s| sessions.shows(s, self.prefs.hide_archived))
            .map(|s| Row {
                id: s.id.clone(),
                name: s.display_name(),
                status: s.status,
                about: s.description().map(str::to_string),
                can_open: self.opens_in_vscode(s) || (self.way().is_some() && s.claude_pid.is_some()),
                change: self.branch_line(&s.cwd, &s.display_name()),
                live: true,
            })
            .collect();
        rows.extend(self.other_sessions().map(|(s, provider)| Row {
            id: s.id.clone(),
            name: format!("{provider} · {}", s.project()),
            status: s.status,
            about: Some(s.title.clone()).filter(|t| !t.is_empty()),
            can_open: false,
            change: self.branch_line(&s.cwd, &s.title),
            live: false,
        }));
        let mine: Vec<view::Change> =
            if self.prefs.forge { self.forges.last.mine.iter().map(view::Change::of).collect() } else { Vec::new() };
        rows.sort_by_key(|r| r.status.rank());
        let others = self.other_limits();
        view::build(&view::State {
            usage: self.saved.usage.as_ref(),
            problem: self.problem.as_ref().map(ToString::to_string),
            rows: &rows,
            now: now(),
            notifications: self.prefs.notifications,
            autostart: self.autostart,
            instant: self.tracking.map(|s| s == tracking::State::On),
            windows: self.windows.is_some(),
            others: &others,
            pairing: self.web.as_ref().is_some_and(crate::web::Web::listening),
            gpg: if self.prefs.gpg_timer { self.gpg.view(now()) } else { None },
            mine: &mine,
            monitor: self.monitor.map(|s| (self.prefs.monitor, s)),
        })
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
        if !self.prefs.forge || !self.prefs.forge_notify || self.started.elapsed() < refresh::STARTUP_QUIET {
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

    /// How what the settings window shows stands (JSON, `App1.State`): the GPG key timer's
    /// setup, and how `glab` and `gh` stand with their hosts, as status lines.
    fn state_json(&self) -> serde_json::Value {
        let tools = &self.forges.last.tools;
        let forge_name = |f: forge::Forge| if f == forge::Forge::GitLab { "gitlab" } else { "github" };
        let programs: Vec<serde_json::Value> = [(forge::Forge::GitLab, &tools.glab), (forge::Forge::GitHub, &tools.gh)]
            .into_iter()
            .map(|(f, tool)| serde_json::json!({ "name": forge::program(f), "line": line(status::tool_status(f, tool)) }))
            .collect();
        let hosts: Vec<serde_json::Value> = status::host_rows(tools)
            .into_iter()
            .map(|(f, host)| {
                let line = line(status::host_status(f, &host, tools, now()));
                serde_json::json!({ "forge": forge_name(f), "name": host.name, "token": host.token, "line": line })
            })
            .collect();
        let waits = |id: &str| self.saved.sessions.get(id).is_some_and(|s| s.status == Status::NeedsInput);
        serde_json::json!({
            "live": self.live.json(self.live.following().is_some_and(waits)),
            "gpg": line(status::gpg_status(self.prefs.gpg_timer, self.gpg_check)),
            "forge": { "line": line(status::forge_status(self.prefs.forge, tools)), "tools": programs, "hosts": hosts },
        })
    }

    /// The folders the sessions shown are in, for the reader of merge and pull requests.
    fn forge_folders(&self) -> Vec<String> {
        let sessions = &self.saved.sessions;
        let claude = sessions.iter().filter(|s| sessions.shows(s, self.prefs.hide_archived)).map(|s| s.cwd.clone());
        claude.chain(self.other_sessions().map(|(s, _)| s.cwd.clone())).collect()
    }

    /// Codex's and Copilot's sessions while they're shown, with whose they are.
    fn other_sessions(&self) -> impl Iterator<Item = (&codex::Session, &'static str)> {
        let codex = self.codex.sessions.iter().filter(|_| self.prefs.codex).map(|s| (s, "Codex"));
        codex.chain(self.copilot.iter().filter(|_| self.prefs.copilot).map(|s| (s, "Copilot")))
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
        if self.started.elapsed() < refresh::STARTUP_QUIET {
            return;
        }
        let prev = |id: &str| before.iter().find(|s| s.id == id).map(|s| s.status);
        let changed = sessions::news(next.iter().filter_map(|s| prev(&s.id).map(|p| (s, p, s.status))));
        let sound_of = |status: Status| if status == Status::NeedsInput { Kind::NeedsYou } else { Kind::Done };
        // The most urgent first: its sound is the one played.
        let Some(kind) = changed.first().map(|(_, status)| sound_of(*status)) else { return };
        let mut sound = Some(self.sound(kind));
        for (s, status) in changed {
            let headline = if status == Status::NeedsInput {
                f("{0} in {1} needs you", &[&name, &s.project()])
            } else {
                f("{0} in {1} is done", &[&name, &s.project()])
            };
            let played = if sound_of(status) == kind { sound.take() } else { None };
            self.notify(conn, &headline, &s.title, played.unwrap_or(Sound::Silent));
            // Their readers don't keep what the agent wrote: no reply goes along.
            self.push_away(&headline, away::Kind::of(status), None);
            let event = if status == Status::NeedsInput { "needs_you" } else { "done" };
            self.mqtt.event(event, Some(&format!("{name} · {}", s.project())), &headline);
        }
    }

    /// Copilot's monthly limit at the weekly limit's warning level, and at 95 %: once per
    /// month each (the core's rules), remembered across restarts.
    fn warn_copilot(&mut self, conn: &LocalConnection) {
        if self.started.elapsed() < refresh::STARTUP_QUIET {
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

    fn act(&mut self, action: Action, conn: &LocalConnection) {
        self.changed = true;
        match action {
            Action::Refresh => {
                // Not more often than the usage API takes: a rest between two by hand.
                if self.refresh.by_hand(os::now_ms()) {
                    self.next_fetch = Instant::now();
                    self.request_snapshot(true);
                }
            }
            Action::Open(id) => self.open(&id),
            Action::Notifications => {
                self.prefs.notifications = !self.prefs.notifications;
                // The demo changes nothing of the user's.
                if !demo::active() {
                    let _ = self.prefs.save();
                }
            }
            Action::Settings => self.open_window("settings"),
            Action::Statistics => self.open_window("statistics"),
            Action::Pair => self.open_window("pair"),
            Action::Live(id) => self.open_live(&id),
            Action::LiveLook(id) => self.live.asked(id),
            Action::LiveAnswer(id, number) => self.answer_live(&id, number),
            Action::Reload => self.reload(),
            Action::Web(ask) => {
                if let Some(web) = &mut self.web {
                    web.ask(ask);
                }
            }
            Action::Autostart => {
                // The demo changes nothing of the user's.
                let changed = if demo::active() { Ok(()) } else { autostart::set(!self.autostart) };
                match changed {
                    Ok(()) => self.autostart = !self.autostart,
                    // Said even with notifications off: it was asked for just now.
                    Err(e) => notify::show(conn, t("Start at login couldn't be changed"), &e, Sound::Desktop),
                }
            }
            Action::Hooks => self.set_tracking(conn),
            Action::Opened => self.seen(),
            Action::Link(url) => open_link(&url),
            Action::Recheck => self.forges.poke(),
            Action::Quit => self.quit = true,
        }
    }

    /// Opens one of the windows (`settings`, `statistics`): `trayward-gtk` shows it, or brings
    /// it to the front when it's open.
    fn open_window(&self, which: &str) {
        self.run_windows(vec![which.to_string()]);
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

    /// The settings window saved: its settings take effect, and what it switched (instant
    /// updates, start at login) is read again.
    fn reload(&mut self) {
        // The demo's settings window changes nothing: there's nothing to read.
        if demo::active() {
            return;
        }
        let gpg_was = self.prefs.gpg_timer;
        self.prefs = Prefs::load();
        trayward_core::i18n::set(self.prefs.language.choice());
        // The GPG key timer switched: looked at now, not at its next turn.
        if self.prefs.gpg_timer != gpg_was {
            self.request_snapshot(true);
        }
        self.autostart = autostart::enabled();
        self.read_secrets();
        self.configure_mqtt();
        self.readers.set(&self.prefs);
        self.forges.on.store(self.prefs.forge, Ordering::Relaxed);
        self.monitor_on.store(self.prefs.monitor.bits(), Ordering::Relaxed);
        if self.prefs.monitor.bits() == 0 {
            self.monitor = None;
        }
        self.idle.set(self.prefs.away);
        self.configure_web();
        if self.tracking.is_some() {
            self.tracking = Some(hooks_state(&self.config_dir));
        }
        // A shorter interval: the next refresh comes sooner.
        let soonest = Instant::now() + Duration::from_secs(u64::from(self.prefs.interval_secs));
        self.next_fetch = self.next_fetch.min(soonest);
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
        let locks = vscode::read_locks(&self.config_dir, true);
        let folder = vscode::workspace_folder(&locks, &s.cwd).unwrap_or_else(|| s.cwd.clone());
        // A whole path, never one that `code` could take for an option.
        if !Path::new(&folder).is_absolute() {
            return;
        }
        // `code` hands the folder to the running VS Code and ends, or starts VS Code.
        launch(&code, &[&folder]);
        if self.saved.sessions.mark_seen(id, os::now_ms()) {
            self.save();
        }
    }

    fn handle(&mut self, event: Event, conn: &LocalConnection) {
        self.changed = true;
        match event {
            Event::Fetched(usage, asked, plan) => self.on_fetched(usage, asked, plan, conn),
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
            Event::MqttPassword(password) => {
                self.mqtt_password = password;
                self.configure_mqtt();
            }
            Event::Codex(snap) => {
                let before = std::mem::take(&mut self.codex.sessions);
                self.announce_other(conn, "Codex", &before, &snap.sessions);
                self.codex = *snap;
            }
            Event::Copilot(next) => {
                let before = std::mem::take(&mut self.copilot);
                self.announce_other(conn, "Copilot", &before, &next);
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
                self.configure_web();
                self.changed = true;
            }
            Event::WebJob(job, reply, deadline) => self.on_web_job(*job, reply, deadline, conn),
            Event::WebTyped(done) => {
                let (job, typed) = *done;
                self.sending.through(&job, &typed);
                self.live.pressed(jobs::Ask::of(&job).1);
                self.job_ended(&job, trayward_core::terminal::typed_why(jobs::Ask::of(&job).0.press(), &typed), conn);
            }
            Event::Forge(snap) => self.on_forge(*snap),
            Event::LiveDialog(id, dialog, started) => {
                let pressing = self.sending.pressing(&id);
                self.live.read(id, dialog.map(|d| *d), started, pressing);
            }
            Event::LiveAnswered(answered) => {
                let (id, label, typed) = *answered;
                self.sending.release(&id);
                self.live.pressed(&id);
                if let Some(why) = trayward_core::terminal::typed_why(trayward_core::terminal::Press::Answer, &typed) {
                    notify::show(conn, &f("Not answered: {0}", &[&label]), &why, Sound::Silent);
                }
            }
            // A sample can still come after it was switched off.
            Event::Monitor(sample) => self.monitor = (self.prefs.monitor.bits() != 0).then_some(*sample),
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
                if hooks_state(&self.config_dir) == tracking::State::Outdated {
                    let _ = crate::program::tray().and_then(|tray| tracking::set_for(&self.config_dir, true, &tray));
                }
                self.tracking = Some(hooks_state(&self.config_dir));
                Some(l)
            }
            Err(e) => {
                say(&f("Claude Code hooks aren't available: {0}", &[&e]));
                None
            }
        }
    }

    /// Claude Code hooks on or off: Trayward's hooks in Claude Code's settings, added or removed.
    fn set_tracking(&mut self, conn: &LocalConnection) {
        let Some(state) = self.tracking else { return };
        let on = state != tracking::State::On;
        if let Err(e) = crate::program::tray().and_then(|tray| tracking::set_for(&self.config_dir, on, &tray)) {
            // Said even with notifications off: it was asked for just now.
            notify::show(conn, t("Couldn't change the Claude Code hooks"), &e, Sound::Desktop);
        }
        self.tracking = Some(hooks_state(&self.config_dir));
    }

    /// The timers: the next refresh, the next reading of the sessions, a limit that reset.
    fn tick(&mut self, conn: &LocalConnection) {
        let at = Instant::now();
        if !self.fetching && at >= self.next_fetch {
            match self.refresh.held_for(now()) {
                // The server asked to wait (Retry-After): not before then, whoever asks.
                Some(wait) => self.next_fetch = at + Duration::from_secs(u64::from(wait)),
                None => self.fetch(),
            }
        }
        if at >= self.next_snapshot {
            self.request_snapshot(false);
        }
        self.announce_freed(conn);
        self.summarize_week();
        self.warn_caches(conn);
        self.send_away(None);
        self.look_live();
    }

    /// While a live view is open and its session waits for the user in tmux: the dialog there,
    /// read on a thread of its own now and then (the core's rules).
    fn look_live(&mut self) {
        let Some(id) = self.live.following().map(str::to_string) else { return };
        let Some(s) = self.saved.sessions.get(&id) else { return };
        let waits = s.status == Status::NeedsInput;
        let place = crate::send::place(s).filter(|p| self.sending.reach.tmux(*p));
        let pressing = self.sending.pressing(&id);
        let Some(started) = self.live.start_look(&id, waits && place.is_some(), pressing) else { return };
        let Some(place) = place else { return };
        let events = self.events.clone();
        std::thread::spawn(move || {
            let dialog = crate::send::look(place).map(Box::new);
            let _ = events.send(Event::LiveDialog(id, dialog, started));
        });
    }

    /// Option `number` of session `id`'s dialog, picked in its live view: its key is pressed if
    /// the dialog is still the one read; a notification says when it couldn't be.
    fn answer_live(&mut self, id: &str, number: u32) {
        let place = self.saved.sessions.get(id).and_then(crate::send::place).filter(|p| self.sending.reach.tmux(*p));
        let pick = self.live.pick(id, number, place.is_some(), self.sending.pressing(id));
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
        if self.started.elapsed() < refresh::STARTUP_QUIET {
            return;
        }
        let sessions = &self.saved.sessions;
        let waiting = sessions.iter().filter(|s| {
            matches!(s.status, Status::NeedsInput | Status::Done) && sessions.shows(s, self.prefs.hide_archived)
        });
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
            let (usage, asked, plan) = if demo::active() {
                (Ok(demo::usage(now())), true, Some(demo::plan().to_string()))
            } else {
                let usage = usage::fetch(&dir);
                let asked = plan_due && usage.is_ok();
                let plan = if asked { usage::fetch_plan(&dir).ok() } else { None };
                (usage, asked, plan)
            };
            let _ = events.send(Event::Fetched(usage, asked, plan));
        });
    }

    fn on_fetched(
        &mut self,
        result: Result<Usage, FetchError>,
        asked: bool,
        plan: Option<String>,
        conn: &LocalConnection,
    ) {
        self.fetching = false;
        let asked = if asked { refresh::Plan::Asked(plan) } else { refresh::Plan::NotAsked };
        let saved = &mut self.saved;
        let interval = self.prefs.interval_secs;
        let wait = self.refresh.fetched(&result, asked, &mut saved.plan, &mut saved.history, interval, now());
        self.next_fetch = Instant::now() + Duration::from_secs(u64::from(wait));
        match result {
            Ok(u) => {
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

    /// Says which sessions came to need the user or got done since `before`; not right after
    /// the start, when what's found isn't news.
    /// One sound goes with them, as on Windows: "needs you" if one does, else "done".
    fn announce(&mut self, before: &HashMap<String, Status>, conn: &LocalConnection) {
        if self.started.elapsed() < refresh::STARTUP_QUIET {
            return;
        }
        let sessions = &self.saved.sessions;
        let lines: Vec<(String, String, Status, String)> = sessions
            .announced(before, self.prefs.hide_archived)
            .into_iter()
            .map(|(s, status)| {
                let body = s.description().unwrap_or_default().to_string();
                (sessions::headline(s, status), body, status, s.id.clone())
            })
            .collect();
        let sound_of = |status: Status| if status == Status::NeedsInput { Kind::NeedsYou } else { Kind::Done };
        let Some(kind) = lines.iter().map(|l| sound_of(l.2)).min_by_key(|k| *k != Kind::NeedsYou) else { return };
        let mut sound = Some(self.sound(kind));
        for (headline, body, status, id) in lines {
            let s = if sound_of(status) == kind { sound.take() } else { None };
            self.notify(conn, &headline, &body, s.unwrap_or(Sound::Silent));
            let name = self.saved.sessions.get(&id).map(sessions::Session::display_name);
            let kind = if status == Status::NeedsInput { "needs_you" } else { "done" };
            self.mqtt.event(kind, name.as_deref(), &headline);
            // Each one goes to the phone too, while the user is away.
            self.push_away(&headline, away::Kind::of(status), Some(&id));
        }
    }

    /// Reads away mode's push service and the MQTT broker's password from the Secret
    /// Service, on a thread of its own: a locked keyring may ask for its password first. Not
    /// in the demo.
    fn read_secrets(&self) {
        if demo::active() {
            return;
        }
        let events = self.events.clone();
        std::thread::spawn(move || {
            let config = os::secret::read(crate::prefs::PUSH_SECRET).and_then(|s| push::Config::load(&s));
            let _ = events.send(Event::Push(config.map(Box::new)));
            let password = os::secret::read(crate::prefs::MQTT_SECRET);
            let _ = events.send(Event::MqttPassword(password));
            let pin = os::secret::read(crate::prefs::PIN_SECRET).and_then(|p| web::send::Pin::from_text(&p));
            let _ = events.send(Event::WebPin(pin.map(Box::new)));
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
        let id = jobs::Ask::of(&job).1.to_string();
        let to = self.events.clone();
        let through = move |job, typed| {
            let _ = to.send(Event::WebTyped(Box::new((job, typed))));
        };
        let session = self.saved.sessions.get(&id);
        if let Some(why) = self.sending.job(job.clone(), reply, deadline, session, &switches, through) {
            self.job_ended(&job, Some(why), conn);
        }
    }

    /// A phone's job ended: done, or not and why (`failed`), in a notification, whatever the
    /// notification settings: nothing is typed unseen.
    fn job_ended(&self, job: &web::page::Job, failed: Option<String>, conn: &LocalConnection) {
        let Some(headline) = jobs::headline(job, failed.is_none()) else { return };
        let id = jobs::Ask::of(job).1;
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

    /// The page's status (what the menu shows: the limits and the sessions) and the live views
    /// phones follow; how the companion stands for the settings window.
    fn publish_web(&mut self, item: &Item, conn: &LocalConnection) {
        if self.web.is_none() {
            return;
        }
        let status = self.web_status();
        let at = os::now_ms();
        let to = self.events.clone();
        let post = move |id: String, number: u64, feed: serde_json::Value| {
            let _ = to.send(Event::WebFeed(id, number, feed));
        };
        let ids = self.web.as_ref().map(crate::web::Web::live_ids).unwrap_or_default();
        let finders = ids.into_iter().filter_map(|id| Some((id.clone(), self.transcript_finder(&id)?))).collect();
        let json = {
            let Some(web) = &mut self.web else { return };
            web.publish(&status, at);
            web.follow(finders, &post);
            web.json(&self.saved.web_devices, at)
        };
        item.set_web(conn, json);
    }

    /// Where a Claude Code session's transcript is, for its live view.
    fn transcript_finder(&self, id: &str) -> Option<crate::web::Finder> {
        let s = self.saved.sessions.get(id)?;
        let (config_dir, session, cwd) = (self.config_dir.clone(), id.to_string(), s.cwd.clone());
        Some(Box::new(move || trayward_core::transcripts::find(&config_dir, &session, &cwd)))
    }

    /// What the page shows: the menu's limits and sessions.
    fn web_status(&self) -> web::data::Status {
        use web::data::{LimitRow, Limits, Provider, Session};
        let at = now();
        let row = |label: &str, l: Option<usage::Limit>| LimitRow {
            label: label.to_string(),
            used: l.map(|l| l.used_at(at)),
            resets_at: l.and_then(|l| l.resets_at),
            note: None,
            simulated: false,
        };
        let mut limits = Vec::new();
        if !matches!(self.problem, Some(FetchError::NotUsed)) {
            let u = self.saved.usage.unwrap_or_default();
            let mut rows = vec![row(t("Weekly"), u.weekly)];
            rows.extend(u.fable.map(|f| row("Fable", Some(f.limit))));
            if u.five_hour.is_some() || self.saved.usage.is_none() {
                rows.push(row(t("5-hour"), u.five_hour));
            }
            limits.push(Limits { provider: Provider::Claude, plan: self.saved.plan.clone(), at: None, rows });
        }
        if let Some(c) = self.codex_limits() {
            let rows = vec![row(t("Weekly"), c.weekly), row(t("5-hour"), c.five_hour)];
            limits.push(Limits { provider: Provider::Codex, plan: self.codex.plan.clone(), at: Some(c.at), rows });
        }
        if let Some(q) = self.copilot_shown() {
            let rows = vec![row(t("Copilot monthly"), Some(q.limit))];
            limits.push(Limits { provider: Provider::Copilot, plan: q.plan.clone(), at: Some(q.at), rows });
        }
        let sessions_list = &self.saved.sessions;
        let mut sessions: Vec<Session> = sessions_list
            .iter()
            .filter(|s| sessions_list.shows(s, self.prefs.hide_archived))
            .map(|s| Session {
                id: s.id.clone(),
                provider: Provider::Claude,
                title: s.description().unwrap_or_default().to_string(),
                project: s.display_name(),
                state: s.status,
                since: s.since_ms / 1000,
                waiting: s.waiting_for().filter(|_| s.status == Status::NeedsInput).map(str::to_string),
                details: s.stats.model.clone().unwrap_or_default(),
                urgent: false,
                agents: s.agents.len(),
                watching: None,
                live: true,
                terminal: self.web_sending() && crate::send::place(s).is_some_and(|p| self.sending.reach.tmux(p)),
            })
            .collect();
        sessions.extend(self.other_sessions().map(|(s, provider)| Session {
            id: s.id.clone(),
            provider: if provider == "Codex" { Provider::Codex } else { Provider::Copilot },
            title: s.title.clone(),
            project: s.project().to_string(),
            state: s.status,
            since: s.since,
            waiting: None,
            details: s.model.clone().unwrap_or_default(),
            urgent: false,
            agents: 0,
            watching: None,
            live: false,
            terminal: false,
        }));
        sessions.sort_by_key(|s| s.state.rank());
        web::data::Status {
            updated_at: self.saved.fetched_at,
            error: self.problem.as_ref().map(ToString::to_string),
            limits,
            sessions,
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
    /// as the menu shows them, names and states only.
    fn mqtt_report(&self) -> mqtt::Report {
        let sessions = &self.saved.sessions;
        let shown: Vec<&sessions::Session> =
            sessions.iter().filter(|s| sessions.shows(s, self.prefs.hide_archived)).collect();
        // As on Windows, the other agents' sessions that are done aren't counted.
        let count = |status: Status| {
            let others = self.other_sessions().filter(|(s, _)| s.status == status && status != Status::Done);
            shown.iter().filter(|s| s.status == status).count() + others.count()
        };
        let mut listed: Vec<mqtt::Listed> = shown
            .iter()
            .map(|s| mqtt::Listed { name: s.display_name(), status: s.status, provider: "claude" })
            .collect();
        listed.extend(self.other_sessions().map(|(s, provider)| mqtt::Listed {
            name: s.project().to_string(),
            status: s.status,
            provider: if provider == "Codex" { "codex" } else { "copilot" },
        }));
        mqtt::Report {
            claude_plan: self.saved.plan.clone(),
            claude: self.saved.usage.unwrap_or_default(),
            codex: self.codex_limits().map(|l| (self.codex.plan.clone(), l)),
            copilot: self.copilot_shown().map(|q| (q.plan.clone(), q.limit)),
            counts: [count(Status::NeedsInput), count(Status::Done), count(Status::Working)],
            caches: Vec::new(),
            sessions: listed,
        }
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
        if self.started.elapsed() < refresh::STARTUP_QUIET {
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
        if self.started.elapsed() < refresh::STARTUP_QUIET {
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
    }

    /// The weekly summary: from Monday 08:00 (local time), once per week, last week's numbers
    /// in a notification. They're counted on a thread of their own (the core's).
    fn summarize_week(&mut self) {
        let on = self.prefs.week_summary && self.prefs.notifications;
        if !on || self.week_pending.is_some() || self.started.elapsed() < refresh::STARTUP_QUIET {
            return;
        }
        let t = now();
        let given = self.saved.summary_week;
        let Some(monday) = alerts::summary_due(t, &timefmt::offsets(), given, self.started.elapsed()) else {
            return;
        };
        self.week_pending = Some(monday);
        let roots = [Source { distro: None, config_dir: self.config_dir.clone() }];
        let events = self.events.clone();
        std::thread::spawn(move || {
            let offsets = timefmt::offsets();
            let archived = vscode_state::archived_sessions().unwrap_or_default();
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
