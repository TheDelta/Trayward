//! The web companion from the app: its thread (the core's `web::companion`) gets the
//! settings and the user's commands, and reports how it stands, the paired devices
//! (saved in the state file) and pairing codes; the pairing window shows a code. The demo
//! has no thread: what it shows is made up (`web_companion.rs`), and nothing listens.

use super::{App, open_url};
use crate::pair_window::{self, Input};
use crate::web::companion::{self, Command, Report};
use crate::web_companion::{self as wc, Pairing};
use crate::{settings_window, win};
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
        let (pairing, cancel) = wc::after(self.pairing.take(), &report, &self.pair_known);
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
            Report::Code(_) => {}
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
}
