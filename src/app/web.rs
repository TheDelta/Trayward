//! The web companion from the app: its thread (the core's `web::companion`) gets the
//! settings and the user's commands, and reports how it stands, the paired devices
//! (saved in the state file) and pairing codes; the pairing window shows a code, and asks
//! the user whether to pair a phone that sent it. The demo
//! has no thread: what it shows is made up (`web_companion.rs`), and nothing listens.
//!
//! Its page (`web_page.rs`) gets the status as the flyout shows it, whenever that
//! changes (at most once a second), and the live views of the sessions a phone follows:
//! their transcripts are read only while one does.
//!
//! Sending text from a phone (experimental, off by default; `trayward_core::web::send`):
//! the server hands a text over once the phone's right, its PIN and the text are checked,
//! and waits for what becomes of it. Here it's typed into the session's terminal
//! (`terminal::type_into`, which has its own checks: nobody at the PC, an empty input line)
//! only if sending is still on and the session still runs in a terminal and waits for a
//! prompt, and every send shows a bubble on the PC, so nothing is typed unseen.

use super::{App, POSTED_LIVE_ANSWERED, POSTED_LIVE_DIALOG, POSTED_WEB_FEED, POSTED_WEB_TYPED, open_url};
use crate::pair_window::{self, Input};
use crate::terminal::{Place, Typed};
use crate::web::companion::{self, Command, Report};
use crate::web::data::{self, FeedJson};
use crate::web::events::Topic;
use crate::web::page::{Done, Job};
use crate::web::router::NotNow;
use crate::web_companion::{self as wc, Pairing};
use crate::win::{SendHwnd, now_ms, post_boxed};
use crate::{bubble, i18n};
use crate::{settings_window, web_page, win};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::RECT;

/// Where the UI thread says what became of a text a phone sent (the server's thread waits
/// there).
pub(super) type Reply = std::sync::mpsc::Sender<Result<Done, NotNow>>;

/// What a phone hears when the helper couldn't do it ([`Typed::Sent`] isn't one).
fn not_now(typed: &Typed) -> NotNow {
    match typed {
        Typed::Gone => NotNow::Gone,
        Typed::InUse => NotNow::InUse,
        Typed::Draft => NotNow::Draft,
        Typed::Unseen => NotNow::Unseen,
        Typed::Unsent => NotNow::Unsent,
        Typed::NoDialog => NotNow::NoDialog,
        Typed::Idle => NotNow::Idle,
        Typed::Busy => NotNow::Busy,
        Typed::Unreachable => NotNow::Unreachable,
        Typed::Changed => NotNow::Changed,
        Typed::Sent | Typed::Failed(_) => NotNow::Failed,
    }
}

/// How long the server's thread waits for that: the typing's own limit, and a little.
pub(super) const SEND_WAIT: Duration = Duration::from_secs(15);

/// By when (after the server handed a text over) the job must start, so that it can end
/// within [`SEND_WAIT`] (the typing's own limit is `terminal::TYPE_TIMEOUT`; a console's helper
/// starts only in time, a tmux pane's runs end by then: `terminal::target_of`); later, the
/// server has stopped waiting and told the phone it failed.
pub(super) const START_BY: Duration = Duration::from_secs(4);
const _: () = assert!(START_BY.as_secs() + crate::terminal::TYPE_TIMEOUT.as_secs() < SEND_WAIT.as_secs());

/// While the live view's session waits for you and no dialog was found in its terminal, how
/// long until it's read again (ms).
const LIVE_LOOK_GAP_MS: i64 = 3_000;

/// After a text was typed into a session, the next waits this long: the session works on
/// it before its hook says so (ms).
const SESSION_GAP_MS: i64 = 5_000;

impl App {
    /// Tells the companion's thread whether sending is on (with its PIN), then whether it's
    /// on, and its port: the PIN first, so a server that starts now has it.
    pub(super) fn configure_web(&self) {
        self.web_page.set_answering(self.prefs.web_send && self.prefs.web_answer);
        self.send_web(Command::Sending(self.web_send_pin()));
        self.send_web(Command::Configure { on: self.prefs.web_companion, port: self.prefs.web_port });
    }

    /// The PIN phones send while sending text is on; none while it's off (or no PIN is set).
    fn web_send_pin(&self) -> Option<crate::web::send::Pin> {
        self.prefs.web_send.then(crate::settings::web_pin).flatten()
    }

    /// Where session `id`'s Claude Code runs, if a phone may send it text now: in a terminal
    /// on this PC or in WSL (not VS Code's extension), and sending is on.
    fn web_terminal(&self, id: &str) -> Option<Place> {
        self.prefs.web_send.then(|| self.session_terminal(id)).flatten()
    }

    /// Where session `id`'s Claude Code runs if it's in a terminal Trayward can type into: an
    /// interactive Claude Code (`cli`; not VS Code's extension, nor one run for a script,
    /// `claude -p`, which may share another session's console), on Windows or in WSL (whose
    /// terminal's console on Windows is found when it's needed: `terminal::console_of`).
    pub(super) fn session_terminal(&self, id: &str) -> Option<Place> {
        let s = self.sessions.get(id)?;
        let pid = s.claude_pid.filter(|_| s.entrypoint.as_deref() == Some("cli"))?;
        let place = match &s.distro {
            None => Place::Windows(pid, s.claude_started),
            Some(distro) => Place::Wsl(distro.clone(), pid, s.claude_started),
        };
        // In WSL, only a terminal Windows shows (not one of VS Code's WSL window): until that's
        // known (found out on the side), none.
        (crate::terminal::reachable(&place) == Some(true)).then_some(place)
    }

    /// A phone asks something of a session's terminal ([`Job`]): a text typed, its dialog read
    /// or answered, on a thread of its own, if the session still takes it (on, the same process
    /// still in a terminal; for a text, waiting for a prompt and no other text a moment ago;
    /// for a dialog, waiting for the user and answering on), and the server still waits for
    /// the answer (`deadline`). What came of it goes to `reply` and, but for reading, shows in
    /// a bubble.
    pub(super) fn on_web_job(&mut self, job: Job, reply: Reply, deadline: Instant) {
        // This thread was busy until the server gave up: the phone was told it failed, so
        // it isn't done now after all (or it might be done twice).
        if Instant::now() > deadline {
            let why = i18n::t("The phone stopped waiting for it, so nothing was typed.");
            return self.refuse_job(&job, &reply, NotNow::Failed, why);
        }
        if !self.web_kept() {
            let _ = reply.send(Err(NotNow::Elsewhere));
            return;
        }
        let (id, text, stop) = match &job {
            Job::Send(sent) => (sent.id.clone(), true, false),
            Job::Look(id) | Job::Answer(id, ..) => (id.clone(), false, false),
            Job::Stop(id, _) => (id.clone(), false, true),
        };
        let no_longer = if text {
            i18n::t("The session no longer waits for a prompt in a terminal here.")
        } else if stop {
            i18n::t("The session no longer works on a turn in a terminal here.")
        } else {
            i18n::t("The session no longer waits for you in a terminal here.")
        };
        let Some(s) = self.sessions.get(&id) else { return self.refuse_job(&job, &reply, NotNow::Gone, no_longer) };
        let status = s.status;
        let Some(place) = self.web_terminal(&id).filter(|_| text || stop || self.prefs.web_answer) else {
            return self.refuse_job(&job, &reply, NotNow::Elsewhere, no_longer);
        };
        // Its process ended, and the pid may be another's by now: the same start time, or
        // (none known) not known to be the same. (In WSL: checked inside it, as its console is
        // found.)
        let gone = match &place {
            Place::Windows(pid, started) => started.is_none() || win::process_start_time(*pid) != *started,
            Place::Wsl(..) => false,
        };
        if gone {
            let gone = crate::terminal::typed_why(&Typed::Gone).unwrap_or_default();
            return self.refuse_job(&job, &reply, NotNow::Gone, &gone);
        }
        if text {
            // A text sent it a moment ago: it's working on that, even if its hook hasn't said so.
            let now = now_ms();
            self.web_sent_at.retain(|_, at| now - *at < SESSION_GAP_MS);
            let waits = matches!(status, crate::sessions::Status::Idle | crate::sessions::Status::Done);
            if !waits || self.web_sent_at.contains_key(&id) {
                return self.refuse_job(&job, &reply, NotNow::Busy, no_longer);
            }
            self.web_sent_at.insert(id.clone(), now);
        } else if stop {
            if status != crate::sessions::Status::Working {
                return self.refuse_job(&job, &reply, NotNow::Idle, no_longer);
            }
        } else if status != crate::sessions::Status::NeedsInput {
            return self.refuse_job(&job, &reply, NotNow::NoDialog, no_longer);
        }
        // One job that presses keys at a time per session (two phones, a phone and the live
        // view): a second one's keys could land on what the first one's brought up.
        if !matches!(job, Job::Look(_)) {
            if self.pressing.contains(&id) {
                return self.refuse_job(&job, &reply, NotNow::Busy, no_longer);
            }
            self.pressing.insert(id);
        }
        let ctl = SendHwnd::new(self.ctl);
        // Keys go nowhere once the server has told the phone it failed.
        let until = deadline + (SEND_WAIT - START_BY) - Duration::from_secs(1);
        std::thread::spawn(move || {
            let target = match crate::terminal::target_of(&place, until) {
                Ok(target) => target,
                Err(typed) => {
                    let _ = reply.send(Err(not_now(&typed)));
                    if !matches!(job, Job::Look(_)) {
                        post_boxed(ctl, POSTED_WEB_TYPED, (job, typed));
                    }
                    return;
                }
            };
            let typed = match &job {
                Job::Send(sent) => crate::terminal::type_to(&target, &sent.text),
                Job::Answer(_, answer, _) => crate::terminal::answer_to(&target, answer, false),
                Job::Stop(..) => crate::terminal::stop_at(&target),
                Job::Look(_) => {
                    let read = crate::terminal::look_at(&target);
                    let _ = reply.send(read.map(Done::Dialog).map_err(|typed| not_now(&typed)));
                    return;
                }
            };
            let done = match (text, stop) {
                (true, _) => Done::Sent,
                (_, true) => Done::Stopped,
                _ => Done::Answered,
            };
            let _ = reply.send(if typed == Typed::Sent { Ok(done) } else { Err(not_now(&typed)) });
            post_boxed(ctl, POSTED_WEB_TYPED, (job, typed));
        });
    }

    /// Says why `job` isn't done: to the phone (`not`) and, but for reading, in a bubble (`why`).
    fn refuse_job(&mut self, job: &Job, reply: &Reply, not: NotNow, why: &str) {
        let _ = reply.send(Err(not));
        if let Some(bubble) = self.job_bubble(job, Some(why.to_string())) {
            self.show_bubble(bubble);
        }
    }

    /// What became of a text or an answer: a bubble says it was done, or why not.
    pub(super) fn on_web_typed(&mut self, job: &Job, typed: &Typed) {
        match job {
            Job::Send(sent) => self.pressing.remove(&sent.id),
            Job::Answer(id, ..) | Job::Stop(id, _) => self.pressing.remove(id),
            Job::Look(_) => false,
        };
        if let Some(bubble) = self.job_bubble(job, crate::terminal::typed_why(typed)) {
            self.show_bubble(bubble);
        }
    }

    /// The bubble for a text a phone sent or a dialog it answered: who sent or picked what in
    /// which session (its folder and what it's about), or why it wasn't done. None for
    /// reading a dialog, which changes nothing.
    fn job_bubble(&self, job: &Job, failed: Option<String>) -> Option<bubble::Model> {
        let (id, device, quote, answered) = match job {
            Job::Look(_) => return None,
            Job::Stop(id, device) => return Some(self.stop_bubble(id, device, failed)),
            Job::Send(sent) => {
                let start: String = sent.text.chars().take(80).collect();
                let quote = if start.len() < sent.text.len() { format!("{start}…") } else { start };
                (&sent.id, &sent.device, quote, false)
            }
            Job::Answer(id, answer, device) => (id, device, answer.label.clone(), true),
        };
        let session = self.sessions.get(id).map_or_else(String::new, |s| match s.description() {
            Some(about) => format!("{} · {about}", s.display_name()),
            None => s.display_name(),
        });
        let device = if device.is_empty() { i18n::t("A phone").to_string() } else { device.clone() };
        let (headline, detail, status) = match (failed, answered) {
            (None, false) => (i18n::f("{0} sent: {1}", &[&device, &quote]), session, crate::sessions::Status::Working),
            (None, true) => {
                (i18n::f("{0} answered: {1}", &[&device, &quote]), session, crate::sessions::Status::Working)
            }
            (Some(why), answered) => (
                if answered {
                    i18n::f("{0}'s answer wasn't given: {1}", &[&device, &quote])
                } else {
                    i18n::f("{0}'s text wasn't sent: {1}", &[&device, &quote])
                },
                format!("{session}\n{why}").trim().to_string(),
                crate::sessions::Status::NeedsInput,
            ),
        };
        Some(bubble::Model {
            dark: self.dark,
            session_id: id.clone(),
            status,
            urgent: false,
            headline,
            detail,
            badge: None,
        })
    }

    /// The bubble for a phone that stopped a session's turn: who and which, or why it didn't.
    fn stop_bubble(&self, id: &str, device: &str, failed: Option<String>) -> bubble::Model {
        let session = self.sessions.get(id).map_or_else(String::new, |s| match s.description() {
            Some(about) => format!("{} · {about}", s.display_name()),
            None => s.display_name(),
        });
        let device = if device.is_empty() { i18n::t("A phone").to_string() } else { device.to_string() };
        let (headline, detail, status) = match failed {
            None => (i18n::f("{0} stopped the turn", &[&device]), session, crate::sessions::Status::NeedsInput),
            Some(why) => (
                i18n::f("{0} couldn't stop the turn", &[&device]),
                format!("{session}\n{why}").trim().to_string(),
                crate::sessions::Status::Working,
            ),
        };
        bubble::Model {
            dark: self.dark,
            session_id: id.to_string(),
            status,
            urgent: false,
            headline,
            detail,
            badge: None,
        }
    }

    // ----- the live view's dialog: read from the terminal, answered from the window -----

    /// While the live view's session waits for you in a terminal here: the dialog it shows,
    /// read on a thread of its own, again every [`LIVE_LOOK_GAP_MS`] (another dialog may have
    /// come; each read starts the helper); forgotten once it doesn't wait any more.
    pub(super) fn look_live(&mut self) {
        let Some(id) = self.live.session().map(str::to_string) else { return };
        let waits = self.sessions.get(&id).is_some_and(|s| s.status == crate::sessions::Status::NeedsInput);
        if !waits {
            self.live_dialog = None;
            return;
        }
        let now = now_ms();
        let fresh = self.live_dialog.as_ref().is_some_and(|(at, _, when)| *at == id && now - *when < LIVE_LOOK_GAP_MS);
        let Some(place) = self.session_terminal(&id).filter(|_| !fresh && !self.live_looking) else { return };
        self.live_looking = true;
        let ctl = SendHwnd::new(self.ctl);
        std::thread::spawn(move || {
            let target = crate::terminal::target_of(&place, Instant::now() + crate::terminal::LOCAL_TIME);
            let dialog = target.ok().and_then(|target| crate::terminal::look_at(&target).ok());
            post_boxed(ctl, POSTED_LIVE_DIALOG, (id, dialog));
        });
    }

    /// The dialog read for the live view (none found).
    pub(super) fn on_live_dialog(&mut self, id: String, dialog: Option<crate::web::screen::Dialog>) {
        self.live_looking = false;
        self.live_dialog = Some((id, dialog, now_ms()));
        if let Some(model) = self.live_model() {
            self.live.set_model(model);
        }
    }

    /// What the live view shows of session `id`'s dialog while it waits for you: what it
    /// asks, as its terminal shows it (so a click approves only what's seen), and the options
    /// a phone may pick too (one-time Yes and No, a question's own).
    pub(super) fn live_choices(&self, id: &str) -> (Vec<String>, Vec<(u32, String)>) {
        let waits = self.sessions.get(id).is_some_and(|s| s.status == crate::sessions::Status::NeedsInput);
        match &self.live_dialog {
            Some((at, Some(dialog), _)) if at == id && waits => {
                (dialog.text.clone(), dialog.answers().into_iter().map(|c| (c.number, c.label.clone())).collect())
            }
            _ => (Vec::new(), Vec::new()),
        }
    }

    /// Option `number` of the dialog session `id` shows, picked in the live view: its key is
    /// pressed (the user is at the PC: no waiting for the keyboard to rest), if the dialog is
    /// still the one read; it's read again after.
    pub(super) fn answer_live(&mut self, id: &str, number: u32) {
        let Some((at, Some(dialog), _)) = self.live_dialog.take() else { return };
        let choice = dialog.answers().into_iter().find(|c| c.number == number).cloned();
        let (Some(choice), Some(key), Some(place)) = (choice, dialog.key(), self.session_terminal(id)) else { return };
        if at != id || self.pressing.contains(id) {
            return;
        }
        self.pressing.insert(id.to_string());
        let answer = crate::web::router::Answer { number, label: choice.label.clone(), key };
        let (ctl, id) = (SendHwnd::new(self.ctl), id.to_string());
        std::thread::spawn(move || {
            let typed = match crate::terminal::target_of(&place, Instant::now() + crate::terminal::LOCAL_TIME) {
                Ok(target) => crate::terminal::answer_to(&target, &answer, true),
                Err(typed) => typed,
            };
            post_boxed(ctl, POSTED_LIVE_ANSWERED, (id, answer.label, typed));
        });
        if let Some(model) = self.live_model() {
            self.live.set_model(model);
        }
    }

    /// What became of an answer picked in the live view: a bubble only if it wasn't given.
    pub(super) fn on_live_answered(&mut self, id: &str, label: &str, typed: &Typed) {
        self.pressing.remove(id);
        let Some(why) = crate::terminal::typed_why(typed) else { return };
        self.show_bubble(bubble::Model {
            dark: self.dark,
            session_id: id.to_string(),
            status: crate::sessions::Status::NeedsInput,
            urgent: false,
            headline: i18n::f("Not answered: {0}", &[&label]),
            detail: why,
            badge: None,
        });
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
            Report::SendTaken(name) => {
                let headline = i18n::f("{0} may no longer send text: 5 wrong PINs", &[&name]);
                self.show_bubble(bubble::Model {
                    dark: self.dark,
                    session_id: String::new(),
                    status: crate::sessions::Status::NeedsInput,
                    urgent: true,
                    headline,
                    detail: i18n::t("Allow it again in the web companion's settings, if it was you.").into(),
                    badge: None,
                });
            }
            Report::Code(_) | Report::Asking(_) => {}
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
            pin_set: crate::settings::web_pin().is_some(),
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
                web_page::session(row, waiting, live, self.web_terminal(&row.id).is_some())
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
