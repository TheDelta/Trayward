//! The app's wiring: the session's bus, the tray item, the readers' threads and the loop that
//! hands their results to the app. What the app does with them is in `mod.rs`, tested there;
//! this needs a desktop's session bus and starts the readers, so it runs only as the program.

use super::{
    App, Arc, AtomicBool, AtomicU64, Duration, Event, Forges, Instant, Item, LocalConnection, Mutex, Ordering, Parts,
    PathBuf, Prefs, Readers, Receiver, RequestNameReply, Sender, VERSION, VIEW_EVERY, autostart, channel, codex,
    collector, copilot, demo, f, files, forge, jobs, launch, mqtt, os, say, send_push, signals, store, switch, t,
    update, usage, vscode_state, web,
};

/// One Trayward per login: the name it takes on the session's bus.
const BUS_NAME: &str = "io.github.thedelta.Trayward";
/// The demo's, so it runs next to the real one.
const DEMO_BUS_NAME: &str = "io.github.thedelta.Trayward.Demo";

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
}

impl files::Mail {
    /// Starts the mailbox's reader, looking as `prefs` say, above the sessions' `folders` (or in
    /// the folder found before, `remembered`); what it reads goes to `events`.
    fn spawn(
        prefs: &Prefs,
        folders: Arc<Mutex<Vec<String>>>,
        remembered: Option<String>,
        events: &Sender<Event>,
    ) -> files::Mail {
        let mail = files::Mail::new(prefs);
        let to = events.clone();
        trayward_core::mailbox::spawn(
            move |snap| {
                let _ = to.send(Event::Mailbox(Box::new(snap)));
            },
            mail.on.clone(),
            mail.poke.clone(),
            mail.dir.clone(),
            folders,
            remembered.map(PathBuf::from),
        );
        mail
    }
}

impl files::Own {
    /// Starts the reader of the user's own extensions, reading while `prefs` say so.
    fn spawn(prefs: &Prefs, events: &Sender<Event>) -> files::Own {
        let own = files::Own::new(prefs);
        let to = events.clone();
        trayward_core::extensions::spawn(
            move |snap| {
                let _ = to.send(Event::Extensions(Box::new(snap)));
            },
            own.on.clone(),
            own.poke.clone(),
        );
        own
    }
}

impl Readers {
    /// Starts the readers, looking as `prefs` say; what they read goes to `events`.
    fn spawn(prefs: &Prefs, events: &Sender<Event>) -> Readers {
        let r = Readers {
            codex: Arc::new(AtomicBool::new(false)),
            codex_ask: trayward_core::codex_ask::Ask::default(),
            codex_heard: trayward_core::codex_heard::Heard::default(),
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
            r.codex_ask.clone(),
            r.codex_heard.clone(),
            crate::program::tray().ok(),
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
}

/// How long after the start a tray, or the GNOME extension, may take to come (at login, the desktop
/// starts them at the same time) before a notification says that nothing shows Trayward.
const SHOWN_BY: Duration = Duration::from_secs(20);

/// Runs the app; the exit code.
pub fn main() -> i32 {
    // The version, for a bug report: the windows have no About page.
    if std::env::args().skip(1).any(|a| a == "--version") {
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), "Trayward {}", env!("TRAYWARD_VERSION"));
        return 0;
    }
    let demo = std::env::args().skip(1).any(|a| a == "--demo");
    match run(demo) {
        Ok(()) => 0,
        Err(e) => {
            say(&e);
            1
        }
    }
}

/// `trayward-gtk` next to this program (as installed, or built): the one the tray trusts
/// (`tray.rs`), so never one found elsewhere on PATH.
fn windows_program() -> Option<PathBuf> {
    crate::program::windows().filter(|p| p.is_file())
}

fn run(demo: bool) -> Result<(), String> {
    let conn = LocalConnection::new_session().map_err(|e| f("No D-Bus session: {0}", &[&e]))?;
    let name = if demo { DEMO_BUS_NAME } else { BUS_NAME };
    match conn.request_name(name, false, false, true).map_err(|e| e.to_string())? {
        RequestNameReply::PrimaryOwner => {}
        // Started again (from the applications' list): its settings open, so there's a way to it
        // also where nothing shows it.
        _ => match windows_program() {
            Some(windows) => {
                say(t("Trayward is running already."));
                let args: &[&str] = if demo { &["settings", "--demo"] } else { &["settings"] };
                launch(&windows, args);
                return Ok(());
            }
            None => return Err(t("Trayward is running already.").to_string()),
        },
    }
    // Only now: a second demo would otherwise replace the running one's files.
    if demo {
        demo::start();
    }
    signals::watch();
    crate::notify::learn_markup();
    let (events, received) = channel();
    let mut app = App::new(events.clone());
    trayward_core::i18n::set(app.prefs.language.choice());
    // Claude Code's hooks report here while it runs (not to the demo, which reads nothing).
    let _hooks = if demo { None } else { app.listen(events) };
    // Start at login names the program as it is now (moved, or installed from a package since).
    if !demo {
        let _ = autostart::renew();
    }
    trayward_core::keep::set_enabled(app.prefs.keep_stats);
    // Switched off in the settings window while the tray didn't run: what was kept goes now.
    if !app.prefs.keep_stats {
        std::thread::spawn(|| trayward_core::keep::delete_all().unwrap_or_else(|e| say(&e)));
    }
    app.prepare_sounds();
    app.read_secrets(false);
    app.configure_web();
    app.idle.set(app.prefs.away);
    let (item, registered) = Item::start(&conn, app.view())?;
    // Trayward's GNOME Shell extension shows it without a tray.
    if !registered && !item.shell() {
        say(t(
            "No tray found yet. The icon shows once there is one; on GNOME, turn on Trayward's extension (docs/linux.md).",
        ));
    }
    app.greet(trayward_core::welcome::asked(std::env::args().skip(1)));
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
        let to_loop = events.clone();
        let mqtt = mqtt::Publisher::new(mqtt::spawn(move |status| {
            let _ = to_loop.send(Event::Mqtt(status));
        }));
        let prefs = Prefs::load();
        let readers = Readers::spawn(&prefs, &events);
        let mut saved = store::load();
        // Found before an update to it: nothing to point at any more.
        saved.update = saved.update.filter(|r| update::still_newer(r, VERSION));
        let forges = Forges::spawn(prefs.forge, &events);
        // The mailbox is looked for above the sessions' folders, as merge requests are asked for.
        let mail = files::Mail::spawn(&prefs, forges.folders.clone(), saved.mailbox_found.clone(), &events);
        let own = files::Own::spawn(&prefs, &events);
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
        App::of(Parts {
            config_dir,
            autostart: !demo::active() && autostart::enabled(),
            code: os::find_program("code"),
            windows: windows_program(),
            // Not in the demo, whose sessions' processes are made up.
            switch: if demo::active() { None } else { switch::way() },
            archived: vscode_state::archived_sessions,
            ask_update: update::check,
            read_settings: || (Prefs::read(), autostart::enabled()),
            keyring: true,
            send_push: Box::new(send_push),
            saved,
            prefs,
            collector,
            mqtt,
            readers,
            web,
            forges,
            monitor_on,
            mail,
            own,
            events,
        })
    }

    /// The loop: D-Bus calls, the menu's clicks, the readers' results, the timers.
    fn run(&mut self, conn: &LocalConnection, item: &Item, received: &Receiver<Event>) -> Result<(), String> {
        let mut hint = true;
        while !self.quit && !signals::stopping() {
            conn.process(Duration::from_millis(250)).map_err(|e| e.to_string())?;
            while conn.process(Duration::ZERO).map_err(|e| e.to_string())? {}
            item.keep_registered(conn);
            if self.shell != item.shell() {
                self.shell = item.shell();
                self.changed = true;
            }
            // Said where it's read: at login, nobody sees what it writes to a terminal.
            if hint && self.started.elapsed() >= SHOWN_BY {
                hint = false;
                if !item.shown() {
                    self.say_hidden(conn);
                }
            }
            for action in item.clicks() {
                self.act(action);
            }
            for request in item.requests() {
                self.request(request);
            }
            while let Ok(event) = received.try_recv() {
                self.handle(event, conn);
            }
            self.tick(conn);
            if self.changed || self.view_at.elapsed() >= VIEW_EVERY {
                item.show(conn, self.view());
                self.publish_mqtt();
                self.publish_web(item, conn);
                item.set_state(conn, serde_json::to_string(&self.window_state()).unwrap_or_default());
                self.changed = false;
                self.view_at = Instant::now();
            }
        }
        Ok(())
    }
}
