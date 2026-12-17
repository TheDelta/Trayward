//! The app: its state, the loop that runs it, and what it does with each event. Readers
//! run on threads of their own (the usage on one per refresh, the sessions on the core's
//! collector) and send their results here; the loop also answers the tray over D-Bus, so
//! nothing in it waits long.

use crate::i18n::{f, t};
use crate::tray::Item;
use crate::view::{self, Action, Row, View};
use crate::{autostart, notify};
use dbus::blocking::LocalConnection;
use dbus::blocking::stdintf::org_freedesktop_dbus::RequestNameReply;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use trayward_core::sessions::{Session, Status, news};
use trayward_core::usage::{self, FetchError, Usage};
use trayward_core::{alerts, collector, demo, forecast, os, store, timefmt};

/// One Trayward per login: the name it takes on the session's bus.
const BUS_NAME: &str = "io.github.thedelta.Trayward";
/// The demo's, so it runs next to the real one.
const DEMO_BUS_NAME: &str = "io.github.thedelta.Trayward.Demo";
/// How often the usage is asked for: the Windows app's default (two minutes).
const INTERVAL_SECS: u32 = 120;
/// How often the session lists are read.
const SNAPSHOT_EVERY: Duration = Duration::from_secs(2);
/// Changes seen this soon after the start were there before it: not announced.
const STARTUP_QUIET: Duration = Duration::from_secs(10);
/// How often the plan's name is asked for.
const PLAN_EVERY_SECS: i64 = 6 * 3600;
/// The warnings the Windows app gives by default (Settings → Limits there).
const LEVELS: alerts::Levels = alerts::Levels { weekly: 80, five_hour: 90, pace: true };

/// Unix seconds now.
fn now() -> i64 {
    os::now_ms() / 1000
}

/// What the readers send the loop.
enum Event {
    Fetched(Result<Usage, FetchError>, Option<String>),
    Snapshot(Box<collector::Snapshot>),
}

/// The app's own settings, in `~/.config/trayward/settings.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Prefs {
    notifications: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { notifications: true }
    }
}

impl Prefs {
    fn path() -> Option<PathBuf> {
        Some(os::config_home()?.join("trayward").join("settings.json"))
    }

    /// The saved settings; the defaults for what isn't there or can't be read.
    fn load() -> Prefs {
        let text = Self::path().and_then(|p| std::fs::read(p).ok());
        text.and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
    }

    /// Best effort: a setting that wasn't saved only comes back as it was.
    fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let (Some(dir), Ok(text)) = (path.parent(), serde_json::to_vec_pretty(self)) {
            let _ = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, text));
        }
    }
}

struct App {
    config_dir: PathBuf,
    /// Usage, its history, the sessions and the warnings given, as saved between runs.
    saved: store::Saved,
    writer: store::Writer,
    prefs: Prefs,
    /// In the demo, "Start at login" changes nothing of the user's.
    demo_autostart: bool,
    /// Why there are no fresh numbers.
    problem: Option<FetchError>,
    plan_checked: Option<i64>,
    /// Rate limits in a row, for the back-off.
    rate_limited: u32,
    fetching: bool,
    next_fetch: Instant,
    /// The server asked to wait until then (`Retry-After`).
    not_before: Option<Instant>,
    next_snapshot: Instant,
    collector: Sender<collector::Request>,
    /// VS Code's command, to open a session's folder there.
    code: Option<PathBuf>,
    started: Instant,
    events: Sender<Event>,
    quit: bool,
}

/// Runs the app; the exit code.
pub fn main() -> i32 {
    if std::env::args().skip(1).any(|a| a == "--demo") {
        demo::start();
    }
    match run() {
        Ok(()) => 0,
        Err(e) => {
            say(&e);
            1
        }
    }
}

/// A line for whoever started it from a terminal (at login, nobody reads it).
#[allow(clippy::print_stderr, reason = "the one way to say why it can't run, when started from a terminal")]
fn say(text: &str) {
    eprintln!("trayward: {text}");
}

fn run() -> Result<(), String> {
    let conn = LocalConnection::new_session().map_err(|e| format!("no D-Bus session: {e}"))?;
    let name = if demo::active() { DEMO_BUS_NAME } else { BUS_NAME };
    match conn.request_name(name, false, false, true).map_err(|e| e.to_string())? {
        RequestNameReply::PrimaryOwner => {}
        _ => return Err("Trayward is running already".into()),
    }
    let (events, received) = channel();
    let mut app = App::new(events);
    let (item, registered) = Item::start(&conn, app.view())?;
    if !registered {
        say("no tray found yet; the icon shows once there is one. On GNOME: \
             `sudo dnf install gnome-shell-extension-appindicator`, then turn on \"AppIndicator and \
             KStatusNotifierItem Support\" in Extensions (log out and in once)");
    }
    app.run(&conn, &item, &received)?;
    app.save();
    app.writer.flush();
    Ok(())
}

impl App {
    fn new(events: Sender<Event>) -> App {
        let config_dir = usage::config_dir();
        let sent = events.clone();
        let collector = collector::spawn(&config_dir, move |snap| {
            let _ = sent.send(Event::Snapshot(Box::new(snap)));
        });
        let now = Instant::now();
        App {
            config_dir,
            saved: store::load(),
            writer: store::Writer::spawn(),
            prefs: if demo::active() { Prefs::default() } else { Prefs::load() },
            demo_autostart: false,
            problem: None,
            plan_checked: None,
            rate_limited: 0,
            fetching: false,
            next_fetch: now,
            not_before: None,
            next_snapshot: now,
            collector,
            code: os::find_program("code"),
            started: now,
            events,
            quit: false,
        }
    }

    /// The loop: D-Bus calls, the menu's clicks, the readers' results, the timers.
    fn run(&mut self, conn: &LocalConnection, item: &Item, received: &Receiver<Event>) -> Result<(), String> {
        while !self.quit {
            conn.process(Duration::from_millis(250)).map_err(|e| e.to_string())?;
            while conn.process(Duration::ZERO).map_err(|e| e.to_string())? {}
            item.keep_registered(conn);
            for action in item.clicks() {
                self.act(action, conn);
            }
            while let Ok(event) = received.try_recv() {
                self.handle(event, conn);
            }
            self.tick(conn);
            item.show(conn, self.view());
        }
        Ok(())
    }

    /// What the tray shows now.
    fn view(&self) -> View {
        let mut rows: Vec<Row> = self
            .saved
            .sessions
            .iter()
            .filter(|s| listed(&self.saved.sessions, s))
            .map(|s| Row {
                id: s.id.clone(),
                name: s.display_name(),
                status: s.status,
                about: s.description().map(str::to_string),
                // Not in the demo, whose folders are made up.
                can_open: self.code.is_some() && s.in_vscode() && !s.cwd.is_empty() && !demo::active(),
            })
            .collect();
        rows.sort_by_key(|r| match r.status {
            Status::NeedsInput => 0,
            Status::Working => 1,
            Status::Done => 2,
            Status::Idle => 3,
        });
        let problem = self.problem.as_ref().map(ToString::to_string);
        view::build(&view::State {
            usage: self.saved.usage.as_ref(),
            problem,
            rows: &rows,
            now: now(),
            notifications: self.prefs.notifications,
            autostart: if demo::active() { self.demo_autostart } else { autostart::enabled() },
        })
    }

    fn act(&mut self, action: Action, conn: &LocalConnection) {
        match action {
            Action::Refresh => {
                self.next_fetch = Instant::now();
                self.request_snapshot(true);
            }
            Action::Open(id) => self.open(&id),
            Action::Notifications => {
                self.prefs.notifications = !self.prefs.notifications;
                if !demo::active() {
                    self.prefs.save();
                }
            }
            Action::Autostart => {
                if demo::active() {
                    self.demo_autostart = !self.demo_autostart;
                } else if let Err(e) = autostart::set(!autostart::enabled()) {
                    self.notify(conn, "Trayward", &e);
                }
            }
            Action::Quit => self.quit = true,
        }
    }

    /// Opens a session's folder in VS Code, which brings its window to the front.
    fn open(&mut self, id: &str) {
        let (Some(code), Some(s)) = (&self.code, self.saved.sessions.get(id)) else { return };
        if let Ok(mut child) = std::process::Command::new(code).arg(&s.cwd).spawn() {
            // `code` hands the folder to the running VS Code and ends: waited for, so it
            // doesn't stay behind as a zombie.
            std::thread::spawn(move || child.wait());
        }
        self.saved.sessions.mark_seen(id, os::now_ms());
    }

    fn handle(&mut self, event: Event, conn: &LocalConnection) {
        match event {
            Event::Fetched(usage, plan) => self.on_fetched(usage, plan, conn),
            Event::Snapshot(snap) => self.on_snapshot(*snap, conn),
        }
    }

    /// The timers: the next refresh, the next reading of the sessions, a limit that reset.
    fn tick(&mut self, conn: &LocalConnection) {
        let at = Instant::now();
        if !self.fetching && at >= self.next_fetch && self.not_before.is_none_or(|t| at >= t) {
            self.fetch();
        }
        if at >= self.next_snapshot {
            self.request_snapshot(false);
        }
        self.announce_freed(conn);
    }

    /// Asks for the usage on a thread of its own.
    fn fetch(&mut self) {
        self.fetching = true;
        let dir = self.config_dir.clone();
        let plan_due = timefmt::due(self.plan_checked, PLAN_EVERY_SECS, now());
        let events = self.events.clone();
        std::thread::spawn(move || {
            let (usage, plan) = if demo::active() {
                (Ok(demo::usage(now())), Some(demo::plan().to_string()))
            } else {
                let usage = usage::fetch(&dir);
                let plan = if plan_due && usage.is_ok() { usage::fetch_plan(&dir).ok() } else { None };
                (usage, plan)
            };
            let _ = events.send(Event::Fetched(usage, plan));
        });
    }

    fn on_fetched(&mut self, result: Result<Usage, FetchError>, plan: Option<String>, conn: &LocalConnection) {
        self.fetching = false;
        if plan.is_some() {
            self.saved.plan = plan;
            self.plan_checked = Some(now());
        }
        let mut retry_after = None;
        match result {
            Ok(u) => {
                if let Some(w) = u.weekly {
                    if forecast::plan_may_have_changed(self.saved.history.last(), w.used, w.resets_at) {
                        self.plan_checked = None;
                    }
                    let sample = forecast::Sample {
                        at: now(),
                        used: w.used,
                        resets_at: w.resets_at,
                        plan: self.saved.plan.clone(),
                    };
                    forecast::record(&mut self.saved.history, sample);
                }
                // A window that reset: said while the old numbers still show it was nearly used up.
                self.announce_freed(conn);
                self.saved.usage = Some(u);
                self.saved.fetched_at = Some(now());
                self.problem = None;
                self.rate_limited = 0;
                self.warn_limits(conn);
                self.save();
            }
            Err(e) => {
                if let FetchError::RateLimited(after) = e {
                    retry_after = after;
                    self.rate_limited += 1;
                } else {
                    self.rate_limited = 0;
                }
                if e == FetchError::NotUsed {
                    self.saved.usage = None;
                }
                self.problem = Some(e);
            }
        }
        self.not_before =
            retry_after.map(|s| Instant::now() + Duration::from_secs(u64::from(s.min(usage::MAX_RETRY_AFTER_SECS))));
        let wait = usage::fetch_wait(INTERVAL_SECS, self.rate_limited, retry_after);
        self.next_fetch = Instant::now() + Duration::from_secs(u64::from(wait));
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
        let _ = self.collector.send(collector::Request { known, force, transcripts: true, wsl: false, gpg: false });
    }

    fn on_snapshot(&mut self, snap: collector::Snapshot, conn: &LocalConnection) {
        let at = if snap.listed_at_ms > 0 { snap.listed_at_ms } else { os::now_ms() };
        let before: Vec<(String, Status)> = self.saved.sessions.iter().map(|s| (s.id.clone(), s.status)).collect();
        let mut changed = self.saved.sessions.sync(&snap.listed, at);
        for (id, stats) in snap.stats {
            changed |= self.saved.sessions.set_stats(&id, stats);
        }
        for (id, name) in snap.workspaces {
            changed |= self.saved.sessions.set_workspace(&id, name);
        }
        if let Some(archived) = &snap.archived {
            changed |= self.saved.sessions.set_archived(archived);
        }
        self.announce(&before, conn);
        if changed {
            self.save();
        }
    }

    /// A notification for each session that just started to need the user or just finished.
    fn announce(&mut self, before: &[(String, Status)], conn: &LocalConnection) {
        if self.started.elapsed() < STARTUP_QUIET {
            return;
        }
        let sessions = &self.saved.sessions;
        let changed = news(sessions.iter().filter(|s| listed(sessions, s)).filter_map(|s| {
            let restored = s.restored && s.status == Status::NeedsInput;
            let prev = before.iter().find(|(id, _)| *id == s.id).map(|(_, st)| *st);
            prev.filter(|_| !restored).map(|prev| (s, prev, s.status))
        }));
        let lines: Vec<(String, String)> = changed
            .into_iter()
            .map(|(s, status)| {
                let name = s.display_name();
                let headline = if status == Status::NeedsInput {
                    f("{0} needs you", &[&name])
                } else {
                    f("{0} is done", &[&name])
                };
                (headline, s.description().unwrap_or_default().to_string())
            })
            .collect();
        for (headline, body) in lines {
            self.notify(conn, &headline, &body);
        }
    }

    /// The first limit warning that's due and wasn't given yet.
    fn warn_limits(&mut self, conn: &LocalConnection) {
        let Some(u) = self.saved.usage else { return };
        let due = alerts::warnings(&u, LEVELS, &self.saved.history, now());
        if let Some(w) = alerts::take_fresh(due, &mut self.saved.warned) {
            self.notify(conn, &w.headline, &w.detail);
        }
    }

    /// Limits that were nearly used up and have just reset.
    fn announce_freed(&mut self, conn: &LocalConnection) {
        let Some(u) = self.saved.usage else { return };
        if self.started.elapsed() < STARTUP_QUIET {
            return;
        }
        let free = alerts::freed(&u, &self.saved.warned, now());
        if free.is_empty() {
            return;
        }
        for f in &free {
            self.saved.warned.push((f.key.to_string(), f.reset));
        }
        self.notify(conn, alerts::freed_headline(&free), t("Back to work, Claude is ready."));
    }

    fn notify(&self, conn: &LocalConnection, headline: &str, body: &str) {
        if self.prefs.notifications {
            notify::show(conn, headline, body);
        }
    }

    /// Saves the state soon (not in the demo, which changes nothing of the user's).
    fn save(&self) {
        if demo::active() {
            return;
        }
        let saved = store::Saved {
            usage: self.saved.usage,
            fetched_at: self.saved.fetched_at,
            plan: self.saved.plan.clone(),
            history: self.saved.history.clone(),
            sessions: self.saved.sessions.clone(),
            warned: self.saved.warned.clone(),
            // The rest is the Windows app's (weeks, GPG, the web companion): not kept here.
            ..Default::default()
        };
        self.writer.save(saved);
    }
}

/// Whether the menu lists `s`: not one the user hid, nor one archived in VS Code (unless
/// it needs the user), as on Windows.
fn listed(sessions: &trayward_core::sessions::Sessions, s: &Session) -> bool {
    let archived = s.archived && s.status != Status::NeedsInput;
    !(sessions.is_hidden(&s.id) || archived)
}
