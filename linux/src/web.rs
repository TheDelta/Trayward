//! The web companion on Linux (experimental, off until switched on): the core's companion and
//! server (`trayward_core::web`) run by the tray, the page's status made from what the menu
//! shows, a session's transcript read only while a phone follows its live view, and the paired
//! devices kept in the state file. The settings window (`trayward-gtk`) shows how it stands and
//! pairs phones through the tray's `Web1` interface on D-Bus (`tray.rs`), as JSON made here.
//!
//! A phone allowed to send may type into a session whose terminal takes keys (tmux, GNU screen,
//! kitty, WezTerm), answer its dialogs and stop its turn, once sending is switched on with a PIN:
//! `send.rs` does it, as the core decides.

use crate::i18n::t;
use crate::state as window;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};
use trayward_core::live;
use trayward_core::web::activity::{self, Activity};
use trayward_core::web::companion::{self, Code, Command, Phase, Report, State, System};
use trayward_core::web::data::{self, FeedJson};
use trayward_core::web::events::Topic;
use trayward_core::web::page::{Page, Throttle, Watches};
use trayward_core::web::pairing::{Asking, Device};
use trayward_core::web::send::Pin;
use trayward_core::web::{cert, site};

/// Where a session's transcript is (looked up again as it's read: it can move).
pub type Finder = Box<dyn Fn() -> Option<PathBuf> + Send>;

/// What the settings window asks of the companion (over D-Bus).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// A pairing code for a phone (the window shows its QR code).
    Pair,
    /// The window closed: the code is no good any more.
    CancelPair,
    /// The PC's user allows the phone that asks to pair, or not: the one whose number (`check`)
    /// the window showed.
    Answer(bool, String),
    /// Removes a paired device (by its id), or all of them.
    Revoke(String),
    RevokeAll,
    /// Gives a device (by its id) the right to send text, or takes it back.
    MaySend(String, bool),
    /// A new certificate authority: every phone installs the new one.
    Renew,
    /// Removes every device and the certificates, and switches off.
    Forget,
    /// Forgets the activity log (the user agreed): the tray's, not the companion's.
    ClearLog,
}

/// The companion as the tray runs it.
pub struct Web {
    commands: Sender<Command>,
    page: Arc<Page>,
    throttle: Throttle,
    watches: Watches<live::Watch>,
    state: State,
    /// The pairing code the window shows, or why there's none.
    code: Option<Result<Code, String>>,
    /// A phone that sent the code and waits for the PC's user to allow it.
    asking: Option<Asking>,
    on: bool,
    /// Sending is on, with a PIN.
    pin: bool,
}

impl Web {
    /// Starts the companion's thread with the `devices` paired before; its reports go to
    /// `post`.
    pub fn start(devices: Vec<Device>, post: impl Fn(Report) + Send + Sync + 'static) -> Web {
        Web::start_in(cert::STORE, devices, post)
    }

    /// [`Web::start`] with its certificates in `store` (a test's own).
    pub(crate) fn start_in(store: &str, devices: Vec<Device>, post: impl Fn(Report) + Send + Sync + 'static) -> Web {
        let page = Arc::new(Page::new(site::FILES));
        let commands = companion::spawn(System::new(store, page.clone()), devices, post);
        Web {
            commands,
            page,
            throttle: Throttle::default(),
            watches: Watches::default(),
            state: State::default(),
            code: None,
            asking: None,
            on: false,
            pin: false,
        }
    }

    /// On or off, and the port: it starts, stops or starts again as needed. Sending is on with
    /// `pin` (none: off), answering dialogs with it if `answering`: told first, so a server that
    /// starts now has it.
    pub fn configure(&mut self, on: bool, port: u16, pin: Option<Pin>, answering: bool) {
        self.on = on;
        self.pin = pin.is_some();
        self.page.set_answering(pin.is_some() && answering);
        self.send(Command::Sending(pin));
        self.send(Command::Configure { on, port });
        if !on {
            self.code = None;
            self.asking = None;
        }
    }

    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// Does what the settings window asks.
    pub fn ask(&mut self, ask: Ask) {
        let command = match ask {
            Ask::Pair => {
                self.code = None;
                Command::Pair
            }
            Ask::CancelPair => {
                self.code = None;
                self.asking = None;
                Command::CancelPair
            }
            Ask::Answer(allow, check) => {
                // The answer is for the phone the window showed: one that asked since (the window
                // reads it a second later) gets none, and the user sees it next.
                if self.asking.as_ref().is_none_or(|a| a.check != check) {
                    return;
                }
                self.asking = None;
                Command::Answer(allow)
            }
            Ask::Revoke(id) => Command::Revoke(id),
            Ask::RevokeAll => Command::RevokeAll,
            Ask::MaySend(id, allow) => Command::MaySend(id, allow),
            Ask::Renew => Command::Renew,
            Ask::Forget => Command::Forget,
            // The tray keeps the log: nothing for the companion.
            Ask::ClearLog => return,
        };
        self.send(command);
    }

    /// What the companion reports: kept for the window; the devices it hands back (to save).
    pub fn report(&mut self, report: Report) -> Option<Vec<Device>> {
        match report {
            Report::State(state) => {
                if !matches!(state.phase, Phase::Listening(_)) {
                    self.asking = None;
                }
                self.state = state;
            }
            Report::Devices(devices) => return Some(devices),
            Report::Code(code) => self.code = Some(code),
            Report::Asking(asking) => self.asking = asking,
            Report::Answered { .. } | Report::WrongPin(..) | Report::SendTaken(_) => {}
        }
        None
    }

    /// Where the jobs phones hand over go: to the tray, which waits for what became of them.
    pub fn set_sender(&self, sender: trayward_core::web::page::Sender) {
        self.page.set_sender(sender);
    }

    /// Whether it listens (a phone can be paired).
    pub fn listening(&self) -> bool {
        matches!(self.state.phase, Phase::Listening(_))
    }

    /// A phone asks to pair: who, to say so.
    pub fn asking(&self) -> Option<&Asking> {
        self.asking.as_ref()
    }

    /// Hands the page the status when it changed (at most once a second), and sends it to
    /// the phones that follow it, with the live views whose session changed.
    pub fn publish(&mut self, status: &data::Status, now_ms: i64) {
        if !self.on {
            return;
        }
        let status = data::status_json(status);
        let texts = site::texts(&terminals());
        if !self.throttle.due(&json!([status, texts]), now_ms) {
            return;
        }
        let changed = self.page.set_status(status, texts);
        self.page.publish(&Topic::Status);
        let watched = self.watches.ids();
        for id in changed.into_iter().filter(|id| watched.contains(id)) {
            self.page.publish(&Topic::Live(id));
        }
    }

    /// The sessions whose live view the page may show (a phone may follow one of them).
    pub fn live_ids(&self) -> Vec<String> {
        if self.on { self.page.live_ids() } else { Vec::new() }
    }

    /// Reads the transcripts of the sessions a phone follows the live view of, and no others:
    /// started when one follows, ended when none does. `finders` say where those sessions'
    /// transcripts are (of [`Web::live_ids`]); a feed goes to `post` with the session's id and
    /// the watch's number.
    pub fn follow(
        &mut self,
        mut finders: std::collections::HashMap<String, Finder>,
        post: &(impl Fn(String, u64, Value) + Clone + Send + 'static),
    ) {
        let ids = self.live_ids();
        let page = self.page.clone();
        let changes = self.watches.update(
            &ids,
            |id| page.following(&Topic::Live(id.to_string())) > 0,
            |id, number| {
                let find = finders.remove(id);
                let session = id.to_string();
                let post = post.clone();
                // The feed is made into JSON on the watch's thread, each entry's Markdown once.
                let feeds = Mutex::new(FeedJson::default());
                let deliver = move |snapshot| {
                    let feed = feeds.lock().unwrap_or_else(PoisonError::into_inner).json(&snapshot);
                    post(session.clone(), number, feed);
                };
                live::watch(id.to_string(), move || find.as_ref().and_then(|f| f()), deliver)
            },
        );
        for id in changes.stopped {
            self.page.set_feed(&id, None);
        }
    }

    /// A feed from a watch: kept and sent, if that watch still runs.
    pub fn feed(&mut self, id: &str, number: u64, feed: Value) {
        if self.watches.current(id, number) {
            self.page.set_feed(id, Some(feed));
            self.page.publish(&Topic::Live(id.to_string()));
        }
    }

    /// How it stands, for the settings window: its phase, the addresses, the certificates'
    /// fingerprints, the paired `devices`, the pairing code, a phone that asks, and what phones
    /// did and tried (`log`, the newest first).
    pub fn json(&self, devices: &[Device], log: &Activity, now_ms: i64) -> String {
        let mut web = window_state(&self.state, self.code.as_ref(), self.asking.as_ref(), devices, now_ms);
        web.pin = self.pin;
        web.activity = activity::rows(log, now_ms);
        serde_json::to_string(&web).unwrap_or_default()
    }

    /// Stops the server (the app ends).
    pub fn stop(&self) {
        self.send(Command::Stop);
    }
}

/// What the settings window shows in the demo, where nothing listens: the core's made-up
/// activity log, as on Windows.
pub fn demo_json(now_ms: i64) -> String {
    let web = window::Web { activity: activity::rows(&activity::demo(now_ms), now_ms), ..window::Web::default() };
    serde_json::to_string(&web).unwrap_or_default()
}

/// [`Web::json`]: what the settings window shows, never a device's key.
fn window_state(
    state: &State,
    code: Option<&Result<Code, String>>,
    asking: Option<&Asking>,
    devices: &[Device],
    now_ms: i64,
) -> window::Web {
    let (phase, listening, failure) = match &state.phase {
        Phase::Off => (window::WebPhase::Off, Vec::new(), None),
        Phase::Starting => (window::WebPhase::Starting, Vec::new(), None),
        Phase::Listening(addresses) => {
            (window::WebPhase::Listening, addresses.iter().map(ToString::to_string).collect(), None)
        }
        Phase::NoNetwork => (window::WebPhase::NoNetwork, Vec::new(), None),
        Phase::Failed(why) => (window::WebPhase::Failed, Vec::new(), Some(why.text())),
    };
    let fingerprint = |sha: &[u8; 32]| cert::fingerprint_text(sha);
    let cert = state.cert.as_ref().map(|c| window::Cert {
        ca: fingerprint(&c.ca_sha256),
        ca_until: c.ca_not_after,
        server: fingerprint(&c.server_sha256),
    });
    let code = code.map(|c| match c {
        Ok(code) => window::PairCode {
            url: code.url.expose().to_string(),
            address: code.address.clone(),
            seconds_left: (code.expires_at - now_ms).max(0) / 1000,
            error: None,
        },
        Err(why) => window::PairCode { error: Some(why.clone()), ..window::PairCode::default() },
    });
    let asking =
        asking.map(|a| window::Asking { name: a.name.clone(), check: a.check.clone(), from: a.from.to_string() });
    let devices = devices
        .iter()
        .map(|d| window::Device {
            id: d.id.clone(),
            name: d.name.clone(),
            paired_at: d.paired_at,
            last_seen: d.last_seen,
            may_send: d.may_send,
        })
        .collect();
    window::Web {
        phase: Some(phase),
        listening,
        failure,
        public: state.public.iter().map(ToString::to_string).collect(),
        cert,
        code,
        asking,
        devices,
        ..window::Web::default()
    }
}

/// What the page says of the terminals Trayward types into on Linux: tmux, GNU screen, kitty and
/// WezTerm panes.
pub fn terminals() -> site::Terminals {
    site::Terminals {
        unseen: t(
            "Claude Code's input line isn't showing in the session's terminal (a question or menu in its place?): nothing was typed.",
        ),
        not_here: t(
            "Sending and answering from here work only for Claude Code running on the PC in tmux, GNU screen (version 5 or newer), kitty (with remote control on) or WezTerm. Not for one in another terminal, VS Code's Claude Code extension, Codex or Copilot.",
        ),
        unreachable: t(
            "Its terminal can't be reached from here: Trayward types only into tmux, GNU screen (version 5 or newer), kitty (with remote control on) and WezTerm. Started in one of them, it can.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::web::companion::CertInfo;

    #[test]
    fn the_window_gets_how_it_stands_and_never_a_key() {
        let state = State {
            phase: Phase::Listening(vec!["192.168.1.20:47100".parse().unwrap()]),
            public: vec!["203.0.113.7".parse().unwrap()],
            cert: Some(CertInfo {
                ca_sha256: [0xab; 32],
                ca_not_after: 2,
                server_sha256: [1; 32],
                server_not_after: 3,
            }),
            ..State::default()
        };
        let device = Device {
            id: "0011223344556677".into(),
            name: "Pixel".into(),
            key_hash: "secret-hash".into(),
            paired_at: 5,
            last_seen: 6,
            ..Device::default()
        };
        let asking = Asking {
            name: "iPhone".into(),
            from: "192.168.1.30".parse().unwrap(),
            expires: 9,
            check: "482 913".into(),
        };
        let web = window_state(&state, Some(&Err("no server".into())), Some(&asking), &[device], 0);
        assert_eq!(web.phase, Some(window::WebPhase::Listening));
        assert_eq!(web.listening, ["192.168.1.20:47100"]);
        assert!(web.cert.as_ref().unwrap().ca.starts_with("AB:AB:"));
        assert_eq!(web.code.as_ref().unwrap().error.as_deref(), Some("no server"));
        assert_eq!(web.asking.as_ref().unwrap().check, "482 913");
        assert_eq!(web.devices[0].name, "Pixel");
        assert!(!web.devices[0].may_send);
        assert!(!serde_json::to_string(&web).unwrap().contains("secret-hash"));
    }

    /// The companion as the tray runs it, switched off, its certificates in a folder of the
    /// test's own: it takes what the window asks, keeps what the companion reports, and tells the
    /// page nothing while off.
    #[test]
    fn runs_the_companion_as_the_window_asks() {
        let store = std::env::temp_dir().join(format!("trayward-web-store-{}", std::process::id()));
        std::fs::create_dir_all(&store).unwrap();
        let (reports, reported) = std::sync::mpsc::channel();
        let reports = Mutex::new(reports);
        let mut web = Web::start_in(&store.to_string_lossy(), Vec::new(), move |r| {
            let _ = reports.lock().unwrap().send(r);
        });
        web.configure(false, 47100, None, false);
        for ask in [
            Ask::Pair,
            Ask::CancelPair,
            Ask::Answer(true, "1".into()),
            Ask::Revoke("d1".into()),
            Ask::RevokeAll,
            Ask::MaySend("d1".into(), true),
            Ask::Renew,
        ] {
            web.ask(ask);
        }
        // Pairing while off: no code, and why.
        let code = (0..50).find_map(|_| match reported.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Report::Code(code)) => Some(code),
            _ => None,
        });
        // (A report came, then: it says how it stands.)
        assert!(matches!(code, Some(Err(_))), "{code:?}");
        // Forgetting removes the certificates and their folder.
        web.ask(Ask::Forget);
        web.stop();
        let gone = (0..50).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            !store.exists()
        });
        assert!(gone, "Forget leaves no certificate behind");
        let asking =
            Asking { name: "iPhone".into(), from: "192.168.1.30".parse().unwrap(), expires: 9, check: "1".into() };
        assert_eq!(web.report(Report::Asking(Some(asking))), None);
        assert_eq!(web.asking().map(|a| a.name.as_str()), Some("iPhone"));
        // An answer for another phone's number than the one asking: not given.
        web.ask(Ask::Answer(true, "2".into()));
        assert!(web.asking().is_some());
        let listening =
            State { phase: Phase::Listening(vec!["192.168.1.20:47100".parse().unwrap()]), ..State::default() };
        web.report(Report::State(listening));
        assert!(web.listening() && web.asking().is_some());
        // It stopped listening: nobody can be asking.
        web.report(Report::State(State::default()));
        assert!(!web.listening() && web.asking().is_none());
        web.report(Report::Code(Err("no network".into())));
        let devices = vec![Device { id: "d1".into(), ..Device::default() }];
        assert_eq!(web.report(Report::Devices(devices.clone())), Some(devices.clone()));
        let now = 1_800_000_000_000;
        let v: Value = serde_json::from_str(&web.json(&devices, &activity::demo(now), now)).unwrap();
        assert_eq!((v["phase"].as_str(), v["pin"].as_bool()), (Some("off"), Some(false)));
        assert_eq!(v["code"]["error"], "no network");
        // What phones did, the newest first, as the window lists it (its tone by name).
        let log: Vec<activity::Row> = serde_json::from_value(v["activity"].clone()).unwrap();
        assert_eq!((log.len(), log[0].headline.as_str()), (6, "Pixel 9 stopped the turn"));
        assert_eq!(v["activity"][4]["tone"], "bad");
        // The demo's window gets the made-up log alone: no phase, nothing listens.
        let demo: Value = serde_json::from_str(&demo_json(now)).unwrap();
        assert_eq!((demo["phase"].as_str(), demo["activity"].as_array().map(Vec::len)), (None, Some(6)));
        // Clearing the log is the tray's: the companion is told nothing.
        web.ask(Ask::ClearLog);
        // Off: the page gets nothing, no live view is read.
        let status = data::Status::default();
        web.publish(&status, 0);
        assert!(web.live_ids().is_empty());
        web.follow(std::collections::HashMap::new(), &|_: String, _: u64, _: Value| {});
        web.feed("s1", 1, Value::Null);
        // Its status for the page, as on: sent once, then again only when it changed.
        web.on = true;
        web.publish(&status, 1_000);
        web.publish(&status, 1_500);
        assert!(web.live_ids().is_empty(), "no session shows");
        let pin = Pin::new("a long enough pin 4711").ok();
        web.configure(false, 47100, pin, true);
        assert!(!web.on);
        let _ = std::fs::remove_dir_all(&store);
        assert!(terminals().not_here.contains("tmux"));
    }
}
