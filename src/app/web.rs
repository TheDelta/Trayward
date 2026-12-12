//! The web companion from the app: its thread (the core's `web::companion`) gets the
//! settings and the user's commands, and reports how it stands, the paired devices
//! (saved in the state file) and pairing codes; the pairing window shows a code, and asks
//! the user whether to pair a phone that sent it. The demo
//! has no thread: what it shows is made up (`web_companion.rs`), and nothing listens.
//!
//! Its page (`web_page.rs`) gets the status as the flyout shows it, whenever that
//! changes (at most once a second), and the live views of the sessions a phone follows:
//! their transcripts are read only while one does.

use super::{App, POSTED_WEB_FEED, open_url};
use crate::pair_window::{self, Input};
use crate::web::companion::{self, Command, Report};
use crate::web::data::{self, FeedJson};
use crate::web::events::Topic;
use crate::web_companion::{self as wc, Pairing};
use crate::win::{SendHwnd, now_ms, post_boxed};
use crate::{settings_window, web_page, win};
use std::sync::{Arc, Mutex, PoisonError};
use windows::Win32::Foundation::RECT;

impl App {
    /// Tells the companion's thread whether it's on, and its port.
    pub(super) fn configure_web(&self) {
        self.send_web(Command::Configure { on: self.prefs.web_companion, port: self.prefs.web_port });
    }

    /// Hands `command` to the companion's thread (there's none in the demo).
    pub(super) fn send_web(&self, command: Command) {
        if let Some(web) = &self.web {
            let _ = web.send(command);
        }
    }

    /// What the companion reports.
    pub(super) fn on_web(&mut self, report: Report) {
        let was_asking = matches!(self.pairing, Some(Pairing::Asking(..)));
        let (pairing, cancel) = wc::after(self.pairing.take(), &report, &self.pair_known);
        // A phone asks to pair: the window wants the user's answer.
        if matches!(pairing, Some(Pairing::Asking(..))) && !was_asking {
            self.pair.attention();
        }
        self.pairing = pairing;
        if cancel {
            self.send_web(Command::CancelPair);
        }
        match report {
            Report::State(state) => self.web_state = state,
            Report::Devices(devices) => {
                self.web_devices = devices;
                self.save();
            }
            Report::Code(_) | Report::Asking(_) | Report::SendTaken(_) => {}
        }
        self.refresh_views();
    }

    /// Opens the pairing window with a new code.
    pub(super) fn open_pair(&mut self) {
        if !self.prefs.web_companion {
            return;
        }
        self.new_code();
        let (anchor, dpi) = self.widgets.anchor().unwrap_or((RECT::default(), 96));
        let model = self.pair_model();
        self.pair.open(model, anchor, dpi);
    }

    /// Asks for a new code (the demo makes one up); the devices paired so far, to see which is new.
    fn new_code(&mut self) {
        self.pair_known = self.web_devices.iter().map(|d| d.id.clone()).collect();
        if crate::demo::active() {
            self.pairing = Some(Pairing::Ready(wc::demo_code(self.prefs.web_port, win::now_ms())));
            return;
        }
        self.pairing = Some(Pairing::Making);
        self.send_web(Command::Pair);
    }

    /// Does what the pairing window asks.
    pub(super) fn pair_command(&mut self, command: Option<pair_window::Command>) {
        match command {
            Some(pair_window::Command::Copy(text)) => win::set_clipboard_text(self.ctl, &text),
            Some(pair_window::Command::NewCode) => {
                self.new_code();
                self.refresh_pair();
            }
            Some(pair_window::Command::Answer(allow)) => {
                if let Some(pairing) = self.pairing.take() {
                    let asked = matches!(pairing, Pairing::Asking(..));
                    self.pairing = Some(wc::answered(pairing, allow, win::now_ms()));
                    if asked {
                        self.send_web(Command::Answer(allow));
                    }
                }
                self.refresh_pair();
            }
            Some(pair_window::Command::Open(url)) => open_url(&url),
            Some(pair_window::Command::Closed) => {
                self.pairing = None;
                self.send_web(Command::CancelPair);
            }
            None => {}
        }
    }

    /// How the companion stands, as shown: the demo's made up.
    fn web_shown(&self) -> companion::State {
        if crate::demo::active() { wc::demo_state(self.prefs.web_port) } else { self.web_state.clone() }
    }

    fn pair_model(&self) -> pair_window::Model {
        let state = self.web_shown();
        let pairing = self.pairing.as_ref().unwrap_or(&Pairing::Making);
        wc::pair_model(self.apps_dark, pairing, state.cert.as_ref(), &wc::address(&state), win::now_ms())
    }

    /// The pairing window follows (its countdown, a phone that paired); with the web
    /// companion switched off, it closes.
    pub(super) fn refresh_pair(&mut self) {
        if !self.pair.visible() {
            return;
        }
        if !self.prefs.web_companion {
            let closed = self.pair.input(Input::Close);
            self.pair_command(closed);
            return;
        }
        let model = self.pair_model();
        self.pair.set_model(model);
    }

    /// The web companion's page in the settings.
    pub(super) fn web_view(&self) -> settings_window::Web {
        let now = win::now_ms();
        let devices = if crate::demo::active() { wc::demo_devices(now) } else { self.web_devices.clone() };
        settings_window::Web {
            state: self.web_shown(),
            devices: wc::device_rows(&devices, now),
            note: self.web_note.clone(),
        }
    }

    /// Whether the page's data is kept: the web companion is on (never in the demo, which
    /// doesn't listen).
    fn web_kept(&self) -> bool {
        self.web.is_some() && self.prefs.web_companion
    }

    /// What the page's status shows: the flyout's limits and sessions.
    fn web_status(&self) -> data::Status {
        let at = now_ms();
        let t = at / 1000;
        let (u, simulated) = self.shown_usage();
        let mut limits: Vec<data::Limits> = web_page::claude_limits(
            &u,
            simulated,
            self.fetched_at.is_some(),
            self.plan.clone(),
            !self.claude_absent,
            t,
        )
        .into_iter()
        .collect();
        limits.extend(self.codex_view().map(|c| web_page::codex_limits(&c, t)));
        limits.extend(self.copilot_view().map(|c| web_page::copilot_limits(&c, t)));
        // A phone shows no more than the PC: live views only with the Live view extension on.
        let live = self.prefs.transcripts && self.prefs.live_view;
        let sessions = self
            .session_rows(at)
            .iter()
            .map(|row| {
                let waiting = self.sessions.get(&row.id).and_then(|s| s.waiting_for()).map(str::to_string);
                web_page::session(row, waiting, live)
            })
            .collect();
        data::Status {
            updated_at: self.fetched_at,
            error: self.error.as_ref().map(ToString::to_string),
            limits,
            sessions,
            hidden: self.sessions.hidden_count(),
        }
    }

    /// Hands the page the status when it changed (at most once a second), and sends it to
    /// the phones that follow it, with the live views whose session changed.
    pub(super) fn publish_web(&mut self) {
        if !self.web_kept() {
            return;
        }
        let status = data::status_json(&self.web_status());
        let texts = web_page::texts();
        let both = serde_json::json!([status, texts]);
        if !self.web_throttle.due(&both, now_ms()) {
            return;
        }
        let changed = self.web_page.set_status(status, texts);
        self.web_page.publish(&Topic::Status);
        let watched = self.web_watches.ids();
        for id in changed.into_iter().filter(|id| watched.contains(id)) {
            self.web_page.publish(&Topic::Live(id));
        }
    }

    /// Reads the transcripts of the sessions a phone follows the live view of, and no
    /// others: started when one follows, ended when none does (looked at every second).
    pub(super) fn follow_web(&mut self) {
        let ids = if self.web_kept() { self.web_page.live_ids() } else { Vec::new() };
        let page = Arc::clone(&self.web_page);
        let ctl = SendHwnd::new(self.ctl);
        let mut watches = std::mem::take(&mut self.web_watches);
        let changes = watches.update(
            &ids,
            |id| page.following(&Topic::Live(id.to_string())) > 0,
            |id, watch| {
                let find = self.transcript_finder(id);
                let session = id.to_string();
                // The feed is made into JSON on the watch's thread, each entry's Markdown once.
                let json = Mutex::new(FeedJson::default());
                let post = move |feed| {
                    let feed = json.lock().unwrap_or_else(PoisonError::into_inner).json(&feed);
                    post_boxed(ctl, POSTED_WEB_FEED, (session.clone(), watch, feed));
                };
                crate::live::watch(id.to_string(), move || find.as_ref().and_then(|f| f()), post)
            },
        );
        self.web_watches = watches;
        for id in changes.stopped {
            self.web_page.set_feed(&id, None);
        }
    }

    /// A feed from a watch for the page: kept and sent, if that watch still runs.
    pub(super) fn on_web_feed(&mut self, id: &str, watch: u64, feed: serde_json::Value) {
        if self.web_watches.current(id, watch) {
            self.web_page.set_feed(id, Some(feed));
            self.web_page.publish(&Topic::Live(id.to_string()));
        }
    }
}
