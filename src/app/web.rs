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
use crate::sessions::Status;
use crate::terminal::{Place, Typed};
use crate::web::companion::{self, Command, Report};
use crate::web::data::{self, FeedJson};
use crate::web::events::Topic;
use crate::web::page::{Done, Job};
use crate::web::router::{Answer, NotNow};
use crate::web::screen::Dialog;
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

/// What a phone asks of a session's terminal, as far as deciding whether it's done goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ask {
    /// A text typed and sent.
    Text,
    /// Its dialog read.
    Look,
    /// Its dialog answered.
    Answer,
    /// Its turn stopped.
    Stop,
}

impl Ask {
    /// What `job` asks, and of which session.
    fn of(job: &Job) -> (Ask, &str) {
        match job {
            Job::Send(sent) => (Ask::Text, &sent.id),
            Job::Look(id) => (Ask::Look, id),
            Job::Answer(id, ..) => (Ask::Answer, id),
            Job::Stop(id, _) => (Ask::Stop, id),
        }
    }

    /// Whether it presses keys: all but reading.
    fn presses(self) -> bool {
        self != Ask::Look
    }

    /// What the phone hears once its keys were taken.
    fn done(self) -> Done {
        match self {
            Ask::Text => Done::Sent,
            Ask::Stop => Done::Stopped,
            Ask::Look | Ask::Answer => Done::Answered,
        }
    }
}

/// How the app and a session stand when a phone's job for it comes: what [`admit`] decides on.
#[derive(Clone, Copy, Debug, Default)]
struct Standing {
    /// The server stopped waiting for it ([`START_BY`] passed): the phone was told it failed.
    late: bool,
    /// The companion is on (never in the demo, which doesn't listen).
    kept: bool,
    /// The session's state; none for a session not known (any more).
    status: Option<Status>,
    /// Sending is on, and the session runs in a terminal Trayward can type into.
    terminal: bool,
    /// Answering dialogs is on.
    answering: bool,
    /// Its process ended: the pid's start time isn't the session's (or isn't known).
    gone: bool,
    /// A text was typed into it a moment ago ([`SESSION_GAP_MS`]).
    sent_lately: bool,
    /// A job presses keys in it right now (another phone's, the live view's).
    pressing: bool,
}

/// Why a job that isn't done wasn't, for the bubble on the PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// The server had stopped waiting.
    Late,
    /// The session doesn't take it (any more): not in a terminal here, not waiting for it.
    NoLonger,
    /// Its process ended.
    Gone,
}

/// Whether a phone's job is done: `Ok`, or what the phone hears and why (none: no bubble,
/// as when the companion is off). Checked in this order: what's checked first can't be
/// passed by what comes after.
fn admit(ask: Ask, s: &Standing) -> Result<(), (NotNow, Option<Why>)> {
    // The phone was told it failed: done now, it might be done twice.
    if s.late {
        return Err((NotNow::Failed, Some(Why::Late)));
    }
    if !s.kept {
        return Err((NotNow::Elsewhere, None));
    }
    let Some(status) = s.status else { return Err((NotNow::Gone, Some(Why::NoLonger))) };
    // Reading and answering a dialog need their own switch, on top of sending.
    if !s.terminal || (matches!(ask, Ask::Look | Ask::Answer) && !s.answering) {
        return Err((NotNow::Elsewhere, Some(Why::NoLonger)));
    }
    if s.gone {
        return Err((NotNow::Gone, Some(Why::Gone)));
    }
    let refused = match ask {
        // A text sent it a moment ago: it's working on that, even if its hook hasn't said so.
        Ask::Text if !matches!(status, Status::Idle | Status::Done) || s.sent_lately => Some(NotNow::Busy),
        Ask::Stop if status != Status::Working => Some(NotNow::Idle),
        Ask::Look | Ask::Answer if status != Status::NeedsInput => Some(NotNow::NoDialog),
        _ => None,
    };
    if let Some(not) = refused {
        return Err((not, Some(Why::NoLonger)));
    }
    // One job that presses keys at a time per session (two phones, a phone and the live
    // view): a second one's keys could land on what the first one's brought up.
    if ask.presses() && s.pressing {
        return Err((NotNow::Busy, Some(Why::NoLonger)));
    }
    Ok(())
}

/// What the bubble says for a job [`admit`] refused.
fn refusal(ask: Ask, why: Why) -> String {
    match why {
        Why::Late => i18n::t("The phone stopped waiting for it, so nothing was typed.").to_string(),
        Why::Gone => crate::terminal::typed_why(&Typed::Gone).unwrap_or_default(),
        Why::NoLonger => match ask {
            Ask::Text => i18n::t("The session no longer waits for a prompt in a terminal here."),
            Ask::Stop => i18n::t("The session no longer works on a turn in a terminal here."),
            Ask::Look | Ask::Answer => i18n::t("The session no longer waits for you in a terminal here."),
        }
        .to_string(),
    }
}

/// What the phone hears once the helper is through with a job that presses keys.
fn outcome(ask: Ask, typed: &Typed) -> Result<Done, NotNow> {
    if *typed == Typed::Sent { Ok(ask.done()) } else { Err(not_now(typed)) }
}

/// Whether the process a session ran in ended, so its pid may be another's by now: not the
/// same start time, or (none known) not known to be the same. In WSL it's checked inside it,
/// as its console is found (`terminal::target_of`).
fn ended(place: &Place) -> bool {
    match place {
        Place::Windows(pid, started) => started.is_none() || win::process_start_time(*pid) != *started,
        Place::Wsl(..) => false,
    }
}

/// The bubble for a text a phone sent, a dialog it answered or a turn it stopped, in
/// `session` (its folder and what it's about): who did what, or why it wasn't done
/// (`failed`). None for reading a dialog, which changes nothing.
fn job_bubble(dark: bool, session: &str, job: &Job, failed: Option<String>) -> Option<bubble::Model> {
    let (id, device) = match job {
        Job::Look(_) => return None,
        Job::Send(sent) => (&sent.id, &sent.device),
        Job::Answer(id, _, device) | Job::Stop(id, device) => (id, device),
    };
    let device = if device.is_empty() { i18n::t("A phone").to_string() } else { device.clone() };
    let quote = match job {
        Job::Send(sent) => {
            let start: String = sent.text.chars().take(80).collect();
            if start.len() < sent.text.len() { format!("{start}…") } else { start }
        }
        Job::Answer(_, answer, _) => answer.label.clone(),
        Job::Stop(..) | Job::Look(_) => String::new(),
    };
    let done = failed.is_none();
    let headline = match (job, done) {
        (Job::Send(_), true) => i18n::f("{0} sent: {1}", &[&device, &quote]),
        (Job::Send(_), false) => i18n::f("{0}'s text wasn't sent: {1}", &[&device, &quote]),
        (Job::Answer(..), true) => i18n::f("{0} answered: {1}", &[&device, &quote]),
        (Job::Answer(..), false) => i18n::f("{0}'s answer wasn't given: {1}", &[&device, &quote]),
        (_, true) => i18n::f("{0} stopped the turn", &[&device]),
        (_, false) => i18n::f("{0} couldn't stop the turn", &[&device]),
    };
    // What the session does now: works on what it got (or, stopped, waits for you); or, not
    // done, as it was.
    let stop = matches!(job, Job::Stop(..));
    let status = if done != stop { Status::Working } else { Status::NeedsInput };
    let detail = match failed {
        None => session.to_string(),
        Some(why) => format!("{session}\n{why}").trim().to_string(),
    };
    Some(bubble::Model { dark, session_id: id.clone(), status, urgent: false, headline, detail, badge: None })
}

/// The dialog the live view read last: the session's id, the dialog (none found), when (ms).
type LiveRead = (String, Option<Dialog>, i64);

/// Whether the live view read session `id`'s dialog less than [`LIVE_LOOK_GAP_MS`] ago.
fn read_lately(read: Option<&LiveRead>, id: &str, now: i64) -> bool {
    read.is_some_and(|(at, _, when)| at == id && now - *when < LIVE_LOOK_GAP_MS)
}

/// What the live view shows of session `id`'s dialog while it `waits` for you, from what was
/// `read`: its text, and the options that can be picked there (as a phone may: one-time Yes
/// and No, a question's own). Nothing for another session's, or once it doesn't wait.
fn live_choices(read: Option<&LiveRead>, id: &str, waits: bool) -> (Vec<String>, Vec<(u32, String)>) {
    match read {
        Some((at, Some(dialog), _)) if at == id && waits => {
            (dialog.text.clone(), dialog.answers().into_iter().map(|c| (c.number, c.label.clone())).collect())
        }
        _ => (Vec::new(), Vec::new()),
    }
}

/// The answer option `number`, picked in the live view of session `id`, gives: for the dialog
/// that was `read` there (its key goes along, so the helper presses nothing if another one
/// shows by then), if it's one of the options that can be picked there.
fn live_answer(read: &LiveRead, id: &str, number: u32) -> Option<Answer> {
    let (at, Some(dialog), _) = read else { return None };
    let choice = dialog.answers().into_iter().find(|c| c.number == number)?;
    if at != id {
        return None;
    }
    Some(Answer { number, label: choice.label.clone(), key: dialog.key()? })
}

/// By when a job's keys must have gone, for a job the server hands over with `deadline` (it
/// waits [`SEND_WAIT`] in all, `deadline` is [`START_BY`] after it handed it over): a second
/// before the server gives up and tells the phone it failed.
fn keys_until(deadline: Instant) -> Instant {
    deadline + (SEND_WAIT - START_BY) - Duration::from_secs(1)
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
        let (ask, id) = Ask::of(&job);
        let id = id.to_string();
        let place = self.web_terminal(&id);
        let now = now_ms();
        self.web_sent_at.retain(|_, at| now - *at < SESSION_GAP_MS);
        let standing = Standing {
            // This thread was busy until the server gave up.
            late: Instant::now() > deadline,
            kept: self.web_kept(),
            status: self.sessions.get(&id).map(|s| s.status),
            terminal: place.is_some(),
            answering: self.prefs.web_answer,
            gone: place.as_ref().is_some_and(ended),
            sent_lately: self.web_sent_at.contains_key(&id),
            pressing: self.pressing.contains(&id),
        };
        let place = match (admit(ask, &standing), place) {
            (Ok(()), Some(place)) => place,
            (verdict, _) => {
                let (not, why) = verdict.err().unwrap_or((NotNow::Elsewhere, None));
                let _ = reply.send(Err(not));
                let bubble = why.and_then(|why| self.job_bubble(&job, Some(refusal(ask, why))));
                if let Some(bubble) = bubble {
                    self.show_bubble(bubble);
                }
                return;
            }
        };
        if ask == Ask::Text {
            self.web_sent_at.insert(id.clone(), now);
        }
        if ask.presses() {
            self.pressing.insert(id);
        }
        let ctl = SendHwnd::new(self.ctl);
        // Keys go nowhere once the server has told the phone it failed.
        let until = keys_until(deadline);
        std::thread::spawn(move || {
            let target = match crate::terminal::target_of(&place, until) {
                Ok(target) => target,
                Err(typed) => {
                    let _ = reply.send(Err(not_now(&typed)));
                    if ask.presses() {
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
            let _ = reply.send(outcome(ask, &typed));
            post_boxed(ctl, POSTED_WEB_TYPED, (job, typed));
        });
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

    /// The bubble for what a phone asked of a session ([`job_bubble`]), with the session's name.
    fn job_bubble(&self, job: &Job, failed: Option<String>) -> Option<bubble::Model> {
        let (_, id) = Ask::of(job);
        let session = self.sessions.get(id).map_or_else(String::new, |s| match s.description() {
            Some(about) => format!("{} · {about}", s.display_name()),
            None => s.display_name(),
        });
        job_bubble(self.dark, &session, job, failed)
    }

    // ----- the live view's dialog: read from the terminal, answered from the window -----

    /// While the live view's session waits for you in a terminal here: the dialog it shows,
    /// read on a thread of its own, again every [`LIVE_LOOK_GAP_MS`] (another dialog may have
    /// come; each read starts the helper); forgotten once it doesn't wait any more.
    pub(super) fn look_live(&mut self) {
        let Some(id) = self.live.session().map(str::to_string) else { return };
        let waits = self.sessions.get(&id).is_some_and(|s| s.status == Status::NeedsInput);
        if !waits {
            self.live_dialog = None;
            return;
        }
        let fresh = read_lately(self.live_dialog.as_ref(), &id, now_ms());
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
    pub(super) fn on_live_dialog(&mut self, id: String, dialog: Option<Dialog>) {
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
        let waits = self.sessions.get(id).is_some_and(|s| s.status == Status::NeedsInput);
        live_choices(self.live_dialog.as_ref(), id, waits)
    }

    /// Option `number` of the dialog session `id` shows, picked in the live view: its key is
    /// pressed (the user is at the PC: no waiting for the keyboard to rest), if the dialog is
    /// still the one read; it's read again after.
    pub(super) fn answer_live(&mut self, id: &str, number: u32) {
        let Some(read) = self.live_dialog.take() else { return };
        let (Some(answer), Some(place)) = (live_answer(&read, id, number), self.session_terminal(id)) else { return };
        if self.pressing.contains(id) {
            return;
        }
        self.pressing.insert(id.to_string());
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
            status: Status::NeedsInput,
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
                    status: Status::NeedsInput,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::page::Sent;
    use crate::web::screen::{Choice, DialogKind};

    /// A session that waits for a prompt in a terminal here, with sending and answering on:
    /// one every job that fits its state is done in.
    fn ready(status: Status) -> Standing {
        Standing { kept: true, status: Some(status), terminal: true, answering: true, ..Standing::default() }
    }

    const ASKS: [Ask; 4] = [Ask::Text, Ask::Look, Ask::Answer, Ask::Stop];

    /// The state each job needs: a text a prompt to wait for, a dialog the user's answer, a
    /// stop a turn.
    fn fits(ask: Ask) -> Status {
        match ask {
            Ask::Text => Status::Idle,
            Ask::Look | Ask::Answer => Status::NeedsInput,
            Ask::Stop => Status::Working,
        }
    }

    #[test]
    fn a_job_is_done_only_in_a_session_that_takes_it() {
        for ask in ASKS {
            assert_eq!(admit(ask, &ready(fits(ask))), Ok(()), "{ask:?}");
        }
        assert_eq!(admit(Ask::Text, &ready(Status::Done)), Ok(()), "a finished turn waits for a prompt too");
        // Every state but the one it needs: refused, and why.
        let all = [Status::Idle, Status::Done, Status::Working, Status::NeedsInput];
        for (ask, not) in [
            (Ask::Text, NotNow::Busy),
            (Ask::Look, NotNow::NoDialog),
            (Ask::Answer, NotNow::NoDialog),
            (Ask::Stop, NotNow::Idle),
        ] {
            for status in all {
                let fit = status == fits(ask) || (ask == Ask::Text && status == Status::Done);
                let got = admit(ask, &ready(status));
                assert_eq!(got.is_ok(), fit, "{ask:?} in {status:?}");
                if !fit {
                    assert_eq!(got, Err((not, Some(Why::NoLonger))), "{ask:?} in {status:?}");
                }
            }
        }
    }

    #[test]
    fn nothing_is_done_once_the_phone_was_told_it_failed() {
        for ask in ASKS {
            let late = Standing { late: true, ..ready(fits(ask)) };
            assert_eq!(admit(ask, &late), Err((NotNow::Failed, Some(Why::Late))));
            // Whatever else: late comes first.
            let off = Standing { late: true, ..Standing::default() };
            assert_eq!(admit(ask, &off), Err((NotNow::Failed, Some(Why::Late))));
        }
        assert_eq!(refusal(Ask::Text, Why::Late), "The phone stopped waiting for it, so nothing was typed.");
    }

    #[test]
    fn nothing_is_done_with_the_companion_or_sending_off() {
        for ask in ASKS {
            // Off: the phone hears it runs elsewhere, and no bubble.
            let off = Standing { kept: false, ..ready(fits(ask)) };
            assert_eq!(admit(ask, &off), Err((NotNow::Elsewhere, None)));
            // Sending off, or not in a terminal Trayward can type into.
            let elsewhere = Standing { terminal: false, ..ready(fits(ask)) };
            assert_eq!(admit(ask, &elsewhere), Err((NotNow::Elsewhere, Some(Why::NoLonger))));
            // A session not known (any more).
            let unknown = Standing { status: None, ..ready(fits(ask)) };
            assert_eq!(admit(ask, &unknown), Err((NotNow::Gone, Some(Why::NoLonger))));
        }
    }

    #[test]
    fn dialogs_need_answering_on() {
        for ask in ASKS {
            let off = Standing { answering: false, ..ready(fits(ask)) };
            let dialog = matches!(ask, Ask::Look | Ask::Answer);
            assert_eq!(admit(ask, &off).is_ok(), !dialog, "{ask:?}");
            if dialog {
                assert_eq!(admit(ask, &off), Err((NotNow::Elsewhere, Some(Why::NoLonger))));
            }
        }
    }

    #[test]
    fn a_process_that_ended_gets_nothing() {
        for ask in ASKS {
            let gone = Standing { gone: true, ..ready(fits(ask)) };
            assert_eq!(admit(ask, &gone), Err((NotNow::Gone, Some(Why::Gone))));
        }
        assert_eq!(refusal(Ask::Text, Why::Gone), crate::terminal::typed_why(&Typed::Gone).unwrap());
        // This test's own process, by its start time: still the same one.
        let me = std::process::id();
        let started = win::process_start_time(me);
        assert!(started.is_some());
        assert!(!ended(&Place::Windows(me, started)));
        // Another start time (the pid reused), or none known: not the session's.
        assert!(ended(&Place::Windows(me, started.map(|s| s + 1))));
        assert!(ended(&Place::Windows(me, None)));
        // In WSL it's checked inside it.
        assert!(!ended(&Place::Wsl("Ubuntu".into(), 4242, None)));
    }

    #[test]
    fn one_job_presses_keys_in_a_session_at_a_time() {
        for ask in ASKS {
            let pressing = Standing { pressing: true, ..ready(fits(ask)) };
            let got = admit(ask, &pressing);
            // Reading presses nothing: it may run alongside.
            if ask == Ask::Look {
                assert_eq!(got, Ok(()));
            } else {
                assert_eq!(got, Err((NotNow::Busy, Some(Why::NoLonger))), "{ask:?}");
            }
        }
        // A text a moment ago: the session works on it, whatever its hook says yet.
        let sent = Standing { sent_lately: true, ..ready(Status::Idle) };
        assert_eq!(admit(Ask::Text, &sent), Err((NotNow::Busy, Some(Why::NoLonger))));
        assert_eq!(admit(Ask::Stop, &Standing { sent_lately: true, ..ready(Status::Working) }), Ok(()));
    }

    #[test]
    fn says_why_in_words_of_what_was_asked() {
        assert_eq!(refusal(Ask::Text, Why::NoLonger), "The session no longer waits for a prompt in a terminal here.");
        assert_eq!(refusal(Ask::Stop, Why::NoLonger), "The session no longer works on a turn in a terminal here.");
        assert_eq!(refusal(Ask::Answer, Why::NoLonger), "The session no longer waits for you in a terminal here.");
    }

    #[test]
    fn the_phone_hears_what_became_of_it() {
        assert_eq!(outcome(Ask::Text, &Typed::Sent), Ok(Done::Sent));
        assert_eq!(outcome(Ask::Answer, &Typed::Sent), Ok(Done::Answered));
        assert_eq!(outcome(Ask::Stop, &Typed::Sent), Ok(Done::Stopped));
        for (typed, not) in [
            (Typed::Gone, NotNow::Gone),
            (Typed::InUse, NotNow::InUse),
            (Typed::Draft, NotNow::Draft),
            (Typed::Unseen, NotNow::Unseen),
            (Typed::Unsent, NotNow::Unsent),
            (Typed::NoDialog, NotNow::NoDialog),
            (Typed::Idle, NotNow::Idle),
            (Typed::Busy, NotNow::Busy),
            (Typed::Unreachable, NotNow::Unreachable),
            (Typed::Changed, NotNow::Changed),
            (Typed::Failed("no".into()), NotNow::Failed),
        ] {
            assert_eq!(outcome(Ask::Text, &typed), Err(not), "{typed:?}");
        }
        // Sent isn't a reason: as a refusal, it failed.
        assert_eq!(not_now(&Typed::Sent), NotNow::Failed);
    }

    #[test]
    fn keys_stop_before_the_server_gives_up() {
        let handed = Instant::now();
        let deadline = handed + START_BY;
        // The server tells the phone it failed SEND_WAIT after it handed the job over.
        assert_eq!(keys_until(deadline) + Duration::from_secs(1), handed + SEND_WAIT);
        // A job that starts in time has the typing's whole limit.
        assert!(keys_until(deadline) >= deadline + crate::terminal::TYPE_TIMEOUT);
    }

    fn sent(text: &str, device: &str) -> Job {
        Job::Send(Sent { id: "s1".into(), text: text.into(), device: device.into() })
    }

    #[test]
    fn a_bubble_says_who_did_what_where() {
        let b = job_bubble(false, "app · fixes a bug", &sent("run the tests", "Pixel"), None).unwrap();
        assert_eq!((b.headline.as_str(), b.detail.as_str()), ("Pixel sent: run the tests", "app · fixes a bug"));
        assert_eq!((b.session_id.as_str(), b.status, b.urgent), ("s1", Status::Working, false));
        // Not sent: why, under the session.
        let b = job_bubble(true, "app", &sent("hi", ""), Some("A draft is there.".into())).unwrap();
        assert_eq!(b.headline, "A phone's text wasn't sent: hi");
        assert_eq!((b.detail.as_str(), b.status, b.dark), ("app\nA draft is there.", Status::NeedsInput, true));
        // A long text, cut at 80 characters (not bytes).
        let long = "ä".repeat(100);
        let b = job_bubble(false, "", &sent(&long, "P"), None).unwrap();
        assert_eq!(b.headline, format!("P sent: {}…", "ä".repeat(80)));
        let b = job_bubble(false, "", &sent(&"ä".repeat(80), "P"), None).unwrap();
        assert!(!b.headline.ends_with('…'));
        // A reason without a session's name: no empty line above it.
        let b = job_bubble(false, "", &sent("hi", "P"), Some("Gone.".into())).unwrap();
        assert_eq!(b.detail, "Gone.");
    }

    #[test]
    fn a_bubble_for_answers_and_stops_but_not_for_reading() {
        let answer = Answer { number: 1, label: "Yes".into(), key: "k".into() };
        let job = Job::Answer("s1".into(), answer, "Pixel".into());
        let b = job_bubble(false, "app", &job, None).unwrap();
        assert_eq!((b.headline.as_str(), b.status), ("Pixel answered: Yes", Status::Working));
        let b = job_bubble(false, "app", &job, Some("Changed.".into())).unwrap();
        assert_eq!((b.headline.as_str(), b.status), ("Pixel's answer wasn't given: Yes", Status::NeedsInput));
        // A stopped turn waits for you; one that wasn't stopped still works.
        let stop = Job::Stop("s1".into(), "Pixel".into());
        let b = job_bubble(false, "app", &stop, None).unwrap();
        assert_eq!((b.headline.as_str(), b.status), ("Pixel stopped the turn", Status::NeedsInput));
        let b = job_bubble(false, "app", &stop, Some("Idle.".into())).unwrap();
        assert_eq!((b.headline.as_str(), b.status), ("Pixel couldn't stop the turn", Status::Working));
        // Reading a dialog changes nothing: no bubble, even when it failed.
        assert_eq!(job_bubble(false, "app", &Job::Look("s1".into()), None), None);
        assert_eq!(job_bubble(false, "app", &Job::Look("s1".into()), Some("x".into())), None);
    }

    /// A permission dialog as Claude Code shows it: Yes, a lasting Yes, No.
    fn permission() -> Dialog {
        let choice = |number: u32, label: &str| Choice { number, label: label.into() };
        Dialog {
            kind: DialogKind::Permission,
            text: vec!["Bash command".into(), "rm -f probe.txt".into(), "Do you want to proceed?".into()],
            options: vec![choice(1, "Yes"), choice(2, "Yes, and don't ask again for rm commands"), choice(3, "No")],
        }
    }

    #[test]
    fn the_live_view_offers_only_what_a_phone_may_pick() {
        let read: LiveRead = ("s1".into(), Some(permission()), 1_000);
        let (text, options) = live_choices(Some(&read), "s1", true);
        assert_eq!(text.last().map(String::as_str), Some("Do you want to proceed?"));
        assert_eq!(options, [(1, "Yes".to_string()), (3, "No".to_string())], "nothing that lasts");
        // Another session's dialog, one that doesn't wait any more, or none found: nothing.
        let none = (Vec::new(), Vec::new());
        assert_eq!(live_choices(Some(&read), "s2", true), none);
        assert_eq!(live_choices(Some(&read), "s1", false), none);
        assert_eq!(live_choices(Some(&("s1".into(), None, 1_000)), "s1", true), none);
        assert_eq!(live_choices(None, "s1", true), none);
    }

    #[test]
    fn the_live_view_answers_only_the_dialog_it_read() {
        let read: LiveRead = ("s1".into(), Some(permission()), 1_000);
        let answer = live_answer(&read, "s1", 3).unwrap();
        assert_eq!((answer.number, answer.label.as_str()), (3, "No"));
        // The key of what was read goes along: the helper presses nothing for another dialog.
        assert_eq!(Some(answer.key), permission().key());
        // An option a phone may not pick, one there isn't, another session, none read: nothing.
        assert!(live_answer(&read, "s1", 2).is_none());
        assert!(live_answer(&read, "s1", 7).is_none());
        assert!(live_answer(&read, "s2", 1).is_none());
        assert!(live_answer(&("s1".into(), None, 1_000), "s1", 1).is_none());
    }

    #[test]
    fn the_live_view_reads_a_dialog_again_after_a_while() {
        let read: LiveRead = ("s1".into(), None, 10_000);
        assert!(read_lately(Some(&read), "s1", 10_000 + LIVE_LOOK_GAP_MS - 1));
        assert!(!read_lately(Some(&read), "s1", 10_000 + LIVE_LOOK_GAP_MS));
        assert!(!read_lately(Some(&read), "s2", 10_000));
        assert!(!read_lately(None, "s1", 10_000));
    }
}
