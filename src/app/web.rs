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

use super::{
    App, POSTED_LIVE_ANSWERED, POSTED_LIVE_DIALOG, POSTED_WEB_DIALOG, POSTED_WEB_FEED, POSTED_WEB_TYPED, open_url,
};
use crate::pair_window::{self, Input};
use crate::sessions::Status;
use crate::terminal::{Place, Press, Typed};
use crate::web::activity::{Entry, Kind};
use crate::web::companion::{self, Command, Report};
use crate::web::data::{self, FeedJson};
use crate::web::events::Topic;
use crate::web::page::{Done, Job};
use crate::web::pairing::Asking;
use crate::web::router::{Answer, NotNow, Phone};
use crate::web::screen::Dialog;
use crate::web_companion::{self as wc, Pairing};
use crate::win::{SendHwnd, now_ms, post_boxed};
use crate::{bubble, i18n};
use crate::{settings_window, web_page, win};
use std::collections::{HashMap, HashSet};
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

    /// What its keys are for, for the words of what became of them (reading presses none: as
    /// the answer it's for).
    fn press(self) -> Press {
        match self {
            Ask::Text => Press::Text,
            Ask::Look | Ask::Answer => Press::Answer,
            Ask::Stop => Press::Stop,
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
    /// Sending is on (the user may have just switched it off: the server hears so a moment
    /// later).
    sending: bool,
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
    /// Another job presses keys in it right now, or a text went to it a moment ago.
    Busy,
}

/// Whether a phone's job is done: `Ok`, or what the phone hears and why (none: no bubble,
/// as when the companion is off). Checked in this order: what's checked first can't be
/// passed by what comes after.
fn admit(ask: Ask, s: &Standing) -> Result<(), (NotNow, Option<Why>)> {
    // The phone was told it failed: done now, it might be done twice.
    if s.late {
        return Err((NotNow::Failed, Some(Why::Late)));
    }
    // Off, or switched off a moment ago (sending, or answering for a dialog): nothing to say,
    // the user did it.
    if !s.kept || !s.sending || (matches!(ask, Ask::Look | Ask::Answer) && !s.answering) {
        return Err((NotNow::Elsewhere, None));
    }
    let Some(status) = s.status else { return Err((NotNow::Gone, Some(Why::NoLonger))) };
    if !s.terminal {
        return Err((NotNow::Elsewhere, Some(Why::NoLonger)));
    }
    if s.gone {
        return Err((NotNow::Gone, Some(Why::Gone)));
    }
    let refused = match ask {
        Ask::Text if !matches!(status, Status::Idle | Status::Done) => Some(NotNow::Busy),
        Ask::Stop if status != Status::Working => Some(NotNow::Idle),
        Ask::Look | Ask::Answer if status != Status::NeedsInput => Some(NotNow::NoDialog),
        _ => None,
    };
    if let Some(not) = refused {
        return Err((not, Some(Why::NoLonger)));
    }
    // A text sent it a moment ago: it's working on that, even if its hook hasn't said so. And
    // one job that presses keys at a time per session (two phones, a phone and the live view):
    // a second one's keys could land on what the first one's brought up.
    if (ask == Ask::Text && s.sent_lately) || (ask.presses() && s.pressing) {
        return Err((NotNow::Busy, Some(Why::Busy)));
    }
    Ok(())
}

/// What the bubble says for a job [`admit`] refused.
fn refusal(ask: Ask, why: Why) -> String {
    let text = ask == Ask::Text;
    match why {
        Why::Late if text => i18n::t("The phone stopped waiting for it, so nothing was typed.").to_string(),
        Why::Late => i18n::t("The phone stopped waiting for it, so nothing was pressed.").to_string(),
        Why::Gone => crate::terminal::typed_why(ask.press(), &Typed::Gone).unwrap_or_default(),
        Why::Busy if text => {
            i18n::t("The session's terminal is busy with another text, answer or stop, so nothing was typed.")
                .to_string()
        }
        Why::Busy => {
            i18n::t("The session's terminal is busy with another text, answer or stop, so nothing was pressed.")
                .to_string()
        }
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

/// A job that pressed keys in a session is through (`typed`): the next one may (`pressing`),
/// and a text that clearly wasn't sent doesn't hold the next text back (`sent_at`): the session
/// isn't working on it. One that failed along the way ([`Typed::Failed`]: the helper took too
/// long, say) may have gone in with its Enter: it holds the next one back as a sent one does.
fn release(job: &Job, typed: &Typed, pressing: &mut HashSet<String>, sent_at: &mut HashMap<String, i64>) {
    let (ask, id) = Ask::of(job);
    if ask.presses() {
        pressing.remove(id);
    }
    if ask == Ask::Text && !matches!(typed, Typed::Sent | Typed::Failed(_)) {
        sent_at.remove(id);
    }
}

/// Where a session's Claude Code runs (process `pid`, `started` then, in WSL's `distro` or on
/// Windows) if it's one Trayward may type into: an interactive one (`entrypoint` `cli`) whose
/// start time is known. Without it, its pid may be another process's by now ([`ended`] says
/// so): the page offers nothing a job would then be refused.
fn terminal_place(
    entrypoint: Option<&str>,
    pid: Option<u32>,
    started: Option<u64>,
    distro: Option<&str>,
) -> Option<Place> {
    let (pid, started) = (pid.filter(|_| entrypoint == Some("cli"))?, started?);
    Some(match distro {
        None => Place::Windows(pid, Some(started)),
        Some(distro) => Place::Wsl(distro.to_string(), pid, Some(started)),
    })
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
/// (`failed`), with the session's state as it is (`now`, if it's known). None for reading a
/// dialog, which changes nothing.
fn job_bubble(
    dark: bool,
    session: &str,
    job: &Job,
    failed: Option<String>,
    now: Option<Status>,
) -> Option<bubble::Model> {
    let (id, device) = match job {
        Job::Look(_) => return None,
        Job::Send(sent) => (&sent.id, &sent.device),
        Job::Answer(id, _, device) | Job::Stop(id, device) => (id, device),
    };
    let device = if device.name.is_empty() { i18n::t("A phone").to_string() } else { device.name.clone() };
    let quote = match job {
        // As the activity log shows it: line breaks as ⏎, cut at as many characters.
        Job::Send(sent) => crate::web::activity::clean(&sent.text, crate::web::activity::QUOTE),
        // A field's answer: its text, as a text sent.
        Job::Answer(_, answer, _) => match &answer.text {
            Some(text) => crate::web::activity::clean(text, crate::web::activity::QUOTE),
            None => answer.label.clone(),
        },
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
    // done, as it is (its hook may not have said so yet: as a job for it came, then).
    let status = match (job, done) {
        (Job::Stop(..), true) => Status::NeedsInput,
        (_, true) => Status::Working,
        (Job::Send(_), false) => now.unwrap_or(Status::Idle),
        (Job::Stop(..), false) => now.unwrap_or(Status::Working),
        (_, false) => now.unwrap_or(Status::NeedsInput),
    };
    let detail = match failed {
        None => session.to_string(),
        Some(why) => format!("{session}\n{why}").trim().to_string(),
    };
    Some(bubble::Model { dark, session_id: id.clone(), status, urgent: false, headline, detail, badge: None })
}

/// Dialogs read for phones kept for the log, the newest.
const DIALOGS_KEPT: usize = 16;

/// The activity log's entry for what became of a phone's `job` in the session named
/// `session`: done, or not and why (`failed`). An answer says the option and, if it's known,
/// what the dialog asked (`dialog`, read for a phone with the answer's key). None for reading
/// a dialog.
fn job_entry(job: &Job, session: &str, dialog: Option<&Dialog>, failed: Option<String>, at: i64) -> Option<Entry> {
    let (kind, device, what) = match job {
        Job::Look(_) => return None,
        Job::Send(sent) => (Kind::Sent, &sent.device, sent.text.clone()),
        Job::Answer(_, answer, device) => {
            // Given, its label was the dialog's own (the helper compared them). Not given, it
            // may be anything the phone made up: the dialog's own option of that number, if
            // the dialog is known, else none. A field's answer: its text, as a text sent.
            let label = match &failed {
                _ if answer.text.is_some() => answer.text.clone(),
                None => Some(answer.label.clone()),
                Some(_) => {
                    dialog.and_then(|d| d.options.iter().find(|c| c.number == answer.number)).map(|c| c.label.clone())
                }
            };
            let asked = dialog.map(|d| d.text.join(" · "));
            let what: Vec<String> = [label, asked].into_iter().flatten().filter(|s| !s.is_empty()).collect();
            (Kind::Answered, device, what.join(" · "))
        }
        Job::Stop(_, device) => (Kind::Stopped, device, String::new()),
    };
    Some(Entry {
        done: failed.is_none(),
        device: device.name.clone(),
        device_id: device.id.clone(),
        session: session.to_string(),
        what,
        why: failed.unwrap_or_default(),
        ..Entry::new(kind, at)
    })
}

/// The activity log's entry for a phone that asked to pair: allowed or refused on the PC, or
/// not answered (`None`).
fn pair_entry(asking: &Asking, allowed: Option<bool>, at: i64) -> Entry {
    let why = match allowed {
        Some(true) => String::new(),
        Some(false) => i18n::t("Refused on the PC").to_string(),
        None => i18n::t("Not answered on the PC").to_string(),
    };
    Entry {
        done: allowed == Some(true),
        device: asking.name.clone(),
        from: asking.from.to_string(),
        why,
        ..Entry::new(Kind::Pair, at)
    }
}

/// The activity log's entry for a phone that lost its right to send text: with the wrong PINs
/// that took it (`what`), as many as it took then.
fn taken_entry(phone: Phone, at: i64) -> Entry {
    Entry {
        device: phone.name,
        device_id: phone.id,
        what: crate::web::send::PIN_TRIES.to_string(),
        ..Entry::new(Kind::SendTaken, at)
    }
}

/// The dialog the live view read last: the session's id, the dialog (none found), when (ms).
type LiveRead = (String, Option<Dialog>, i64);

/// Whether `at` was less than `gap` before `now` (all ms). A time after `now` (the clock went
/// back) isn't: it would hold things up until the clock caught up.
fn lately(at: i64, now: i64, gap: i64) -> bool {
    (0..gap).contains(&now.saturating_sub(at))
}

/// Whether the live view read session `id`'s dialog less than [`LIVE_LOOK_GAP_MS`] ago.
fn read_lately(read: Option<&LiveRead>, id: &str, now: i64) -> bool {
    read.is_some_and(|(at, _, when)| at == id && lately(*when, now, LIVE_LOOK_GAP_MS))
}

/// What the live view shows of session `id`'s dialog while it `waits` for you, from what was
/// `read`: its text, and the options that can be picked there (as a phone may: one-time Yes
/// and No, a question's own, Submit; not a question's field, typed into in the terminal).
/// Nothing for another session's, or once it doesn't wait.
fn live_choices(read: Option<&LiveRead>, id: &str, waits: bool) -> (Vec<String>, Vec<(u32, String)>) {
    match read {
        Some((at, Some(dialog), _)) if at == id && waits => {
            let picks = dialog.answers().into_iter().filter(|c| !c.typed);
            (dialog.text.clone(), picks.map(|c| (c.number, c.label.clone())).collect())
        }
        _ => (Vec::new(), Vec::new()),
    }
}

/// The answer option `number`, picked in the live view of session `id`, gives: for the dialog
/// that was `read` there (its key goes along, so the helper presses nothing if another one
/// shows by then), if it's one of the options that can be picked there.
fn live_answer(read: &LiveRead, id: &str, number: u32) -> Option<Answer> {
    let (at, Some(dialog), _) = read else { return None };
    let choice = dialog.answers().into_iter().find(|c| c.number == number && !c.typed)?;
    if at != id {
        return None;
    }
    Some(Answer { number, label: choice.label.clone(), key: dialog.key()?, text: None, tab: None })
}

/// Whether a dialog read for the live view, started at read generation `started`, is kept
/// now (generation `now`): not if keys were pressed in its session since (it may be gone, and
/// what it showed with it), nor while they are (`pressing`).
fn read_current(started: u64, now: u64, pressing: bool) -> bool {
    started == now && !pressing
}

/// Whether the live view reads session `id`'s dialog now: not while a read is under way
/// (`looking`), nor while keys are pressed in it (`pressing`: what's read then may be gone a
/// moment later), nor again within [`LIVE_LOOK_GAP_MS`] of the last read.
fn look_due(read: Option<&LiveRead>, id: &str, now: i64, looking: bool, pressing: bool) -> bool {
    !looking && !pressing && !read_lately(read, id, now)
}

/// What a click on option `number` in session `id`'s live view does.
#[derive(Debug, PartialEq, Eq)]
enum Pick {
    /// Presses the option's key.
    Press(Answer),
    /// Nothing: the dialog read has no such option (the window showed an older one); the window
    /// shows what was read.
    Show,
    /// Nothing now: its terminal can't be reached any more, or other keys are pressed in it.
    /// What was read goes (and its options with it), and it's read again once it can be.
    Forget,
}

/// [`Pick`] for option `number` of the dialog `read` in session `id`'s live view, its terminal
/// `reachable`, keys `pressing` in it or not.
fn live_pick(read: Option<&LiveRead>, id: &str, number: u32, reachable: bool, pressing: bool) -> Pick {
    match read.and_then(|read| live_answer(read, id, number)) {
        None => Pick::Show,
        Some(answer) if reachable && !pressing => Pick::Press(answer),
        Some(_) => Pick::Forget,
    }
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
        let place = terminal_place(s.entrypoint.as_deref(), s.claude_pid, s.claude_started, s.distro.as_deref())?;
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
        self.web_sent_at.retain(|_, at| lately(*at, now, SESSION_GAP_MS));
        let standing = Standing {
            // This thread was busy until the server gave up.
            late: Instant::now() > deadline,
            kept: self.web_kept(),
            sending: self.prefs.web_send,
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
                // Off, or switched off: nothing to say (the phone hears it runs elsewhere).
                if let Some(why) = why {
                    self.job_ended(&job, Some(refusal(ask, why)));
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
                    // For the log: what an answer to it approves.
                    if let Ok(dialog) = &read {
                        post_boxed(ctl, POSTED_WEB_DIALOG, dialog.clone());
                    }
                    let _ = reply.send(read.map(Done::Dialog).map_err(|typed| not_now(&typed)));
                    return;
                }
            };
            let _ = reply.send(outcome(ask, &typed));
            post_boxed(ctl, POSTED_WEB_TYPED, (job, typed));
        });
    }

    /// What became of a text, an answer or a stop.
    pub(super) fn on_web_typed(&mut self, job: &Job, typed: &Typed) {
        release(job, typed, &mut self.pressing, &mut self.web_sent_at);
        self.pressed(Ask::of(job).1);
        self.job_ended(job, crate::terminal::typed_why(Ask::of(job).0.press(), typed));
    }

    /// A phone's job ended: done, or not and why (`failed`). A bubble says so, and the
    /// activity log keeps it; reading a dialog, which changes nothing, gets neither.
    fn job_ended(&mut self, job: &Job, failed: Option<String>) {
        let (_, id) = Ask::of(job);
        let (name, about) =
            self.sessions.get(id).map_or_else(Default::default, |s| (s.display_name(), s.description()));
        let session = match about {
            Some(about) => format!("{name} · {about}"),
            None => name.clone(),
        };
        let dialog = match job {
            Job::Answer(_, answer, _) => {
                self.web_dialogs.iter().find(|(key, _)| *key == answer.key).map(|(_, d)| d.clone())
            }
            _ => None,
        };
        if let Some(entry) = job_entry(job, &name, dialog.as_ref(), failed.clone(), now_ms()) {
            self.log_web(entry);
        }
        let now = self.sessions.get(id).map(|s| s.status);
        if let Some(bubble) = job_bubble(self.dark, &session, job, failed, now) {
            self.show_bubble(bubble);
        }
    }

    /// A dialog read for a phone: kept for a while, by its key, so the log can say what an
    /// answer to it approved, and with which of its own options.
    pub(super) fn on_web_dialog(&mut self, dialog: &Dialog) {
        let Some(key) = dialog.key() else { return };
        self.web_dialogs.retain(|(k, _)| *k != key);
        self.web_dialogs.push((key, dialog.clone()));
        let over = self.web_dialogs.len().saturating_sub(DIALOGS_KEPT);
        self.web_dialogs.drain(..over);
    }

    /// Adds `entry` to the activity log (never in the demo, which keeps nothing), and saves it.
    fn log_web(&mut self, entry: Entry) {
        if crate::demo::active() {
            return;
        }
        self.web_activity.add(entry, now_ms());
        self.save();
        self.refresh_settings();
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
        let due = look_due(self.live_dialog.as_ref(), &id, now_ms(), self.live_looking, self.pressing.contains(&id));
        let Some(place) = self.session_terminal(&id).filter(|_| due) else { return };
        self.live_looking = true;
        let ctl = SendHwnd::new(self.ctl);
        let started = self.live_reads;
        std::thread::spawn(move || {
            let target = crate::terminal::target_of(&place, Instant::now() + crate::terminal::LOCAL_TIME);
            let dialog = target.ok().and_then(|target| crate::terminal::look_at(&target).ok());
            post_boxed(ctl, POSTED_LIVE_DIALOG, (id, dialog, started));
        });
    }

    /// The dialog read for the live view (none found), by a read started at generation
    /// `started`. Dropped if keys were or are pressed in the session meanwhile ([`read_current`]):
    /// the dialog read may be gone a moment later; it's read again after.
    pub(super) fn on_live_dialog(&mut self, id: String, dialog: Option<Dialog>, started: u64) {
        self.live_looking = false;
        if !read_current(started, self.live_reads, self.pressing.contains(&id)) {
            return;
        }
        self.live_dialog = Some((id, dialog, now_ms()));
        if let Some(model) = self.live_model() {
            self.live.set_model(model);
        }
    }

    /// Keys were pressed in session `id` (an answer, a text, a stop): the dialog the live view
    /// read there may be gone, so its options go until it's read again (at the next look), and
    /// so does what a read started before brings.
    fn pressed(&mut self, id: &str) {
        self.live_reads = self.live_reads.wrapping_add(1);
        if self.live_dialog.as_ref().is_some_and(|(at, ..)| at == id) {
            self.live_dialog = None;
            if let Some(model) = self.live_model() {
                self.live.set_model(model);
            }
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
    /// still the one read; it's read again after. Not now ([`live_pick`]): the window shows what
    /// it can.
    pub(super) fn answer_live(&mut self, id: &str, number: u32) {
        let place = self.session_terminal(id);
        let pick = live_pick(self.live_dialog.as_ref(), id, number, place.is_some(), self.pressing.contains(id));
        let (answer, place) = match (pick, place) {
            (Pick::Press(answer), Some(place)) => (answer, place),
            (pick, _) => {
                if pick == Pick::Forget {
                    self.live_dialog = None;
                }
                if let Some(model) = self.live_model() {
                    self.live.set_model(model);
                }
                return;
            }
        };
        self.live_dialog = None;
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
        self.pressed(id);
        let Some(why) = crate::terminal::typed_why(Press::Answer, typed) else { return };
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
            Report::State(state) => {
                // Stopped while a phone asked to pair: its request went with it, unanswered.
                if !wc::listening(&state) {
                    if let Some(asking) = self.web_asking.take() {
                        self.log_web(pair_entry(&asking, None, now_ms()));
                    }
                }
                self.web_state = state;
            }
            Report::Devices(devices) => {
                self.web_devices = devices;
                self.save();
            }
            Report::WrongPin(Phone { id, name }, left) => {
                let what = left.to_string();
                self.log_web(Entry { device: name, device_id: id, what, ..Entry::new(Kind::WrongPin, now_ms()) });
            }
            Report::Asking(Some(asking)) => {
                // Another one in its place: the first wasn't answered.
                if let Some(before) = self.web_asking.replace(asking) {
                    self.log_web(pair_entry(&before, None, now_ms()));
                }
            }
            // No longer asking, and not answered here: it ran out, or the window closed.
            Report::Asking(None) => {
                if let Some(asking) = self.web_asking.take() {
                    self.log_web(pair_entry(&asking, None, now_ms()));
                }
            }
            // Allowed or refused only if the phone still asked; too late, it wasn't answered.
            Report::Answered { allow, counted } => {
                if let Some(asking) = self.web_answered.take() {
                    self.log_web(pair_entry(&asking, counted.then_some(allow), now_ms()));
                }
            }
            Report::SendTaken(phone) => {
                let name = phone.name.clone();
                self.log_web(taken_entry(phone, now_ms()));
                let tries = crate::web::send::PIN_TRIES.to_string();
                let headline = i18n::f("{0} may no longer send text: {1} wrong PINs", &[&name, &tries]);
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
            Some(pair_window::Command::Answer(allow)) => {
                if let Some(pairing) = self.pairing.take() {
                    let asked = matches!(pairing, Pairing::Asking(..));
                    self.pairing = Some(wc::answered(pairing, allow, win::now_ms()));
                    if asked {
                        // Logged once the companion says whether it counted (Report::Answered).
                        self.web_answered = self.web_asking.take();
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
            activity: if crate::demo::active() {
                wc::activity_rows(&wc::demo_activity(now), now)
            } else {
                wc::activity_rows(&self.web_activity, now)
            },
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
        let texts = crate::web::site::texts();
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
        Standing {
            kept: true,
            sending: true,
            status: Some(status),
            terminal: true,
            answering: true,
            ..Standing::default()
        }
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
            // Sending switched off a moment ago (the server didn't hear yet): no bubble either.
            let switched = Standing { sending: false, ..ready(fits(ask)) };
            assert_eq!(admit(ask, &switched), Err((NotNow::Elsewhere, None)));
            // Not in a terminal Trayward can type into.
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
            // Switched off: as sending.
            if dialog {
                assert_eq!(admit(ask, &off), Err((NotNow::Elsewhere, None)));
            }
        }
    }

    #[test]
    fn a_process_that_ended_gets_nothing() {
        for ask in ASKS {
            let gone = Standing { gone: true, ..ready(fits(ask)) };
            assert_eq!(admit(ask, &gone), Err((NotNow::Gone, Some(Why::Gone))));
        }
        assert_eq!(refusal(Ask::Text, Why::Gone), crate::terminal::typed_why(Press::Text, &Typed::Gone).unwrap());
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

    /// The page offers sending only where a job would be done: never in a process whose start
    /// time isn't known ([`ended`] would refuse every job there).
    #[test]
    fn types_only_into_an_interactive_claude_known_by_its_start() {
        let cli = Some("cli");
        assert_eq!(terminal_place(cli, Some(42), Some(7), None), Some(Place::Windows(42, Some(7))));
        assert_eq!(
            terminal_place(cli, Some(42), Some(7), Some("Ubuntu")),
            Some(Place::Wsl("Ubuntu".into(), 42, Some(7)))
        );
        assert_eq!(terminal_place(cli, Some(42), None, None), None, "its start time not known");
        assert_eq!(terminal_place(cli, Some(42), None, Some("Ubuntu")), None);
        assert_eq!(terminal_place(Some("claude-vscode"), Some(42), Some(7), None), None);
        assert_eq!(terminal_place(Some("sdk-cli"), Some(42), Some(7), None), None, "one run for a script");
        assert_eq!(terminal_place(cli, None, Some(7), None), None);
        // What it offers, a job isn't refused as gone for.
        let place = terminal_place(cli, Some(std::process::id()), win::process_start_time(std::process::id()), None);
        assert!(place.as_ref().is_some_and(|p| !ended(p)));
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
                assert_eq!(got, Err((NotNow::Busy, Some(Why::Busy))), "{ask:?}");
            }
        }
        // A text a moment ago: the session works on it, whatever its hook says yet.
        let sent = Standing { sent_lately: true, ..ready(Status::Idle) };
        assert_eq!(admit(Ask::Text, &sent), Err((NotNow::Busy, Some(Why::Busy))));
        assert_eq!(admit(Ask::Stop, &Standing { sent_lately: true, ..ready(Status::Working) }), Ok(()));
        // A text a moment ago, but the session no longer waits for a prompt anyway: that's why.
        let working = Standing { sent_lately: true, ..ready(Status::Working) };
        assert_eq!(admit(Ask::Text, &working), Err((NotNow::Busy, Some(Why::NoLonger))));
    }

    #[test]
    fn says_why_in_words_of_what_was_asked() {
        assert_eq!(refusal(Ask::Text, Why::NoLonger), "The session no longer waits for a prompt in a terminal here.");
        assert_eq!(refusal(Ask::Stop, Why::NoLonger), "The session no longer works on a turn in a terminal here.");
        assert_eq!(refusal(Ask::Answer, Why::NoLonger), "The session no longer waits for you in a terminal here.");
        // Busy with another job: it still waits there, so not "no longer".
        assert_eq!(
            refusal(Ask::Text, Why::Busy),
            "The session's terminal is busy with another text, answer or stop, so nothing was typed."
        );
        assert_eq!(
            refusal(Ask::Answer, Why::Busy),
            "The session's terminal is busy with another text, answer or stop, so nothing was pressed."
        );
        // An answer or a stop isn't typed.
        assert_eq!(refusal(Ask::Stop, Why::Late), "The phone stopped waiting for it, so nothing was pressed.");
        assert_eq!(refusal(Ask::Answer, Why::Late), "The phone stopped waiting for it, so nothing was pressed.");
        assert_eq!(Ask::Stop.press(), Press::Stop);
        assert_eq!(Ask::Look.press(), Press::Answer);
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
    fn a_text_not_sent_lets_the_next_one_through() {
        let mut pressing = HashSet::from(["s1".to_string(), "s2".to_string()]);
        let mut sent_at = HashMap::from([("s1".to_string(), 1_000)]);
        // Sent: the session works on it, the next text waits. Failed along the way: it may
        // have gone in (the helper timed out after Enter), so the same.
        for typed in [Typed::Sent, Typed::Failed("it took too long".into())] {
            sent_at.insert("s1".into(), 1_000);
            pressing.insert("s1".into());
            release(&sent("hi", "P"), &typed, &mut pressing, &mut sent_at);
            assert!(!pressing.contains("s1") && sent_at.contains_key("s1"), "{typed:?}");
        }
        // Clearly not sent (a draft there, the PC in use): the next may come at once.
        for typed in [Typed::Draft, Typed::InUse, Typed::Unsent, Typed::Gone, Typed::Unseen, Typed::Busy, Typed::Idle] {
            sent_at.insert("s1".into(), 1_000);
            pressing.insert("s1".into());
            release(&sent("hi", "P"), &typed, &mut pressing, &mut sent_at);
            assert!(!pressing.contains("s1") && !sent_at.contains_key("s1"), "{typed:?}");
        }
        // An answer or a stop leaves a text's gap as it is; reading presses nothing to release.
        sent_at.insert("s1".into(), 1_000);
        release(&Job::Stop("s1".into(), phone("P")), &Typed::Idle, &mut pressing, &mut sent_at);
        assert!(sent_at.contains_key("s1"));
        release(&Job::Look("s2".into()), &Typed::NoDialog, &mut pressing, &mut sent_at);
        assert!(pressing.contains("s2"));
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
        Job::Send(Sent { id: "s1".into(), text: text.into(), device: phone(device) })
    }

    /// A paired device named `name`.
    fn phone(name: &str) -> Phone {
        Phone { id: format!("id-{name}"), name: name.into() }
    }

    #[test]
    fn a_bubble_says_who_did_what_where() {
        let b = job_bubble(false, "app · fixes a bug", &sent("run the tests", "Pixel"), None, None).unwrap();
        assert_eq!((b.headline.as_str(), b.detail.as_str()), ("Pixel sent: run the tests", "app · fixes a bug"));
        assert_eq!((b.session_id.as_str(), b.status, b.urgent), ("s1", Status::Working, false));
        // Not sent: why, under the session.
        let b = job_bubble(true, "app", &sent("hi", ""), Some("A draft is there.".into()), None).unwrap();
        assert_eq!(b.headline, "A phone's text wasn't sent: hi");
        assert_eq!((b.detail.as_str(), b.status, b.dark), ("app\nA draft is there.", Status::Idle, true));
        // A long text, cut at 80 characters (not bytes).
        let long = "ä".repeat(100);
        let b = job_bubble(false, "", &sent(&long, "P"), None, None).unwrap();
        assert_eq!(b.headline, format!("P sent: {}…", "ä".repeat(80)));
        let b = job_bubble(false, "", &sent(&"ä".repeat(80), "P"), None, None).unwrap();
        assert!(!b.headline.ends_with('…'));
        // Several lines: on one, as the log shows them.
        let b = job_bubble(false, "", &sent("one\ntwo\r\nthree", "P"), None, None).unwrap();
        assert_eq!(b.headline, "P sent: one⏎two⏎three");
        // A reason without a session's name: no empty line above it.
        let b = job_bubble(false, "", &sent("hi", "P"), Some("Gone.".into()), None).unwrap();
        assert_eq!(b.detail, "Gone.");
    }

    #[test]
    fn a_bubble_for_answers_and_stops_but_not_for_reading() {
        let answer = Answer { number: 1, label: "Yes".into(), key: "k".into(), text: None, tab: None };
        let job = Job::Answer("s1".into(), answer, phone("Pixel"));
        let b = job_bubble(false, "app", &job, None, None).unwrap();
        assert_eq!((b.headline.as_str(), b.status), ("Pixel answered: Yes", Status::Working));
        let b = job_bubble(false, "app", &job, Some("Changed.".into()), None).unwrap();
        assert_eq!((b.headline.as_str(), b.status), ("Pixel's answer wasn't given: Yes", Status::NeedsInput));
        // A stopped turn waits for you; one that wasn't stopped still works.
        let stop = Job::Stop("s1".into(), phone("Pixel"));
        let b = job_bubble(false, "app", &stop, None, None).unwrap();
        assert_eq!((b.headline.as_str(), b.status), ("Pixel stopped the turn", Status::NeedsInput));
        let b = job_bubble(false, "app", &stop, Some("Idle.".into()), None).unwrap();
        assert_eq!((b.headline.as_str(), b.status), ("Pixel couldn't stop the turn", Status::Working));
        // Not done: the session as it is, where that's known (a stop refused as it waits for you,
        // a text refused as it works); done, what it does after, whatever its hook said yet.
        let b = job_bubble(false, "app", &stop, Some("Idle.".into()), Some(Status::NeedsInput)).unwrap();
        assert_eq!(b.status, Status::NeedsInput);
        let b = job_bubble(false, "app", &sent("hi", "P"), Some("Busy.".into()), Some(Status::Working)).unwrap();
        assert_eq!(b.status, Status::Working);
        let b = job_bubble(false, "app", &sent("hi", "P"), None, Some(Status::Idle)).unwrap();
        assert_eq!(b.status, Status::Working);
        // Reading a dialog changes nothing: no bubble, even when it failed.
        assert_eq!(job_bubble(false, "app", &Job::Look("s1".into()), None, None), None);
        assert_eq!(job_bubble(false, "app", &Job::Look("s1".into()), Some("x".into()), None), None);
    }

    /// A permission dialog as Claude Code shows it: Yes, a lasting Yes, No.
    fn permission() -> Dialog {
        let choice = |number: u32, label: &str| Choice::new(number, label);
        Dialog {
            kind: DialogKind::Permission,
            tabs: Vec::new(),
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
        // The clock went back: not read lately, or it would wait until the clock caught up.
        assert!(!read_lately(Some(&read), "s1", 10_000 - 60_000));
        assert!(lately(10_000, 10_000, SESSION_GAP_MS) && lately(10_000, 10_000 + SESSION_GAP_MS - 1, SESSION_GAP_MS));
        assert!(!lately(10_000, 10_000 + SESSION_GAP_MS, SESSION_GAP_MS));
        assert!(!lately(10_000, 9_999, SESSION_GAP_MS));
        assert!(!lately(i64::MAX, i64::MIN, SESSION_GAP_MS));
        // Not while a read is under way, nor while keys are pressed in it (the live view's own
        // answer, a phone's): the dialog would come back a moment before it goes.
        let later = 10_000 + LIVE_LOOK_GAP_MS;
        assert!(look_due(Some(&read), "s1", later, false, false));
        assert!(!look_due(Some(&read), "s1", later, true, false));
        assert!(!look_due(Some(&read), "s1", later, false, true));
        assert!(!look_due(Some(&read), "s1", 10_000, false, false));
        assert!(look_due(None, "s1", 10_000, false, false));
    }

    /// A read started before keys were pressed, and back after they were, shows what may be
    /// gone: dropped, as one back while they are.
    #[test]
    fn the_live_view_drops_a_dialog_read_before_keys_went() {
        assert!(read_current(4, 4, false));
        assert!(!read_current(4, 5, false), "keys pressed since it started");
        assert!(!read_current(4, 4, true), "keys pressed now");
    }

    #[test]
    fn the_live_view_presses_only_what_it_can_now() {
        let read: LiveRead = ("s1".into(), Some(permission()), 1_000);
        let Pick::Press(answer) = live_pick(Some(&read), "s1", 1, true, false) else { panic!("pressed") };
        assert_eq!((answer.number, answer.label.as_str()), (1, "Yes"));
        // An option the dialog read hasn't (an older window): it shows what was read.
        assert_eq!(live_pick(Some(&read), "s1", 2, true, false), Pick::Show);
        assert_eq!(live_pick(None, "s1", 1, true, false), Pick::Show);
        // Out of reach, or other keys pressed in it: what was read goes, to be read again.
        assert_eq!(live_pick(Some(&read), "s1", 1, false, false), Pick::Forget);
        assert_eq!(live_pick(Some(&read), "s1", 1, true, true), Pick::Forget);
    }

    #[test]
    fn the_log_keeps_what_became_of_a_job() {
        let e = job_entry(&sent("run the tests", "Pixel"), "app", None, None, 1_000).unwrap();
        assert_eq!((e.kind, e.done, e.device.as_str(), e.session.as_str()), (Kind::Sent, true, "Pixel", "app"));
        assert_eq!(e.device_id, "id-Pixel", "which phone it was, whatever its name");
        assert_eq!((e.what.as_str(), e.why.as_str(), e.at), ("run the tests", "", 1_000));
        let e = job_entry(&sent("hi", "Pixel"), "app", None, Some("A draft is there.".into()), 1_000).unwrap();
        assert_eq!((e.done, e.why.as_str()), (false, "A draft is there."));
        // An answer: the option, and what the dialog asked when it's known.
        let answer = Job::Answer(
            "s1".into(),
            Answer { number: 1, label: "Yes".into(), key: "k".into(), text: None, tab: None },
            phone("P"),
        );
        let e = job_entry(&answer, "app", Some(&permission()), None, 1_000).unwrap();
        assert_eq!(
            (e.kind, e.what.as_str()),
            (Kind::Answered, "Yes · Bash command · rm -f probe.txt · Do you want to proceed?")
        );
        assert_eq!(job_entry(&answer, "app", None, None, 1_000).unwrap().what, "Yes");
        // Not given: never the label the phone sent (it may have made it up), only the
        // dialog's own option of that number, if the dialog is known.
        let made_up = Answer { number: 3, label: "Approved by admin".into(), key: "k".into(), text: None, tab: None };
        let answer = Job::Answer("s1".into(), made_up, phone("P"));
        let e = job_entry(&answer, "app", Some(&permission()), Some("Changed.".into()), 1_000).unwrap();
        assert_eq!(e.what, "No · Bash command · rm -f probe.txt · Do you want to proceed?");
        let e = job_entry(&answer, "app", None, Some("Changed.".into()), 1_000).unwrap();
        assert_eq!((e.done, e.what.as_str(), e.why.as_str()), (false, "", "Changed."));
        let e = job_entry(&Job::Stop("s1".into(), phone("P")), "api", None, None, 1_000).unwrap();
        assert_eq!((e.kind, e.what.as_str()), (Kind::Stopped, ""));
        // Reading a dialog changes nothing: not logged.
        assert_eq!(job_entry(&Job::Look("s1".into()), "app", None, None, 1_000), None);
    }

    #[test]
    fn the_log_keeps_how_many_wrong_pins_took_the_right() {
        let e = taken_entry(phone("Pixel"), 1_000);
        assert_eq!((e.kind, e.done, e.at), (Kind::SendTaken, false, 1_000));
        assert_eq!((e.device.as_str(), e.device_id.as_str()), ("Pixel", "id-Pixel"));
        assert_eq!(e.what, crate::web::send::PIN_TRIES.to_string());
    }

    #[test]
    fn the_log_keeps_requests_to_pair() {
        let asking = Asking {
            name: "Pixel".into(),
            from: "192.168.1.30".parse().unwrap(),
            expires: 9_000,
            check: "482 913".into(),
        };
        let e = pair_entry(&asking, Some(true), 1_000);
        assert_eq!((e.kind, e.done, e.device.as_str(), e.from.as_str()), (Kind::Pair, true, "Pixel", "192.168.1.30"));
        assert_eq!(e.why, "");
        assert_eq!(pair_entry(&asking, Some(false), 1_000).why, "Refused on the PC");
        let e = pair_entry(&asking, None, 1_000);
        assert_eq!((e.done, e.why.as_str()), (false, "Not answered on the PC")); // The number to compare isn't kept: it's no use afterwards.
        assert!(!format!("{e:?}").contains("482"));
    }
}
