//! Whether a phone's job for a session's terminal is done (a text typed, its dialog read or
//! answered, its turn stopped): the app hands over how it and the session stand ([`Standing`]),
//! and [`admit`] decides, before any key; what the phone hears and what the PC shows follow from
//! it and from what the keys did ([`super::Typed`]).

use super::{Pc, Press, Term, Typed};
use crate::i18n::t;
use crate::sessions::Status;
use crate::web::page::{Done, Job};
use crate::web::router::{Answer, NotNow};
use crate::web::screen::Dialog;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// What a phone hears when the helper couldn't do it ([`Typed::Sent`] isn't one).
pub fn not_now(typed: &Typed) -> NotNow {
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
pub enum Ask {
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
    /// What `job` asks (of its session, [`Job::session`]).
    pub fn of(job: &Job) -> Ask {
        match job {
            Job::Send(_) => Ask::Text,
            Job::Look(_) => Ask::Look,
            Job::Answer(..) => Ask::Answer,
            Job::Stop(..) => Ask::Stop,
        }
    }

    /// Whether it presses keys: all but reading.
    pub fn presses(self) -> bool {
        self != Ask::Look
    }

    /// What the phone hears once its keys were taken.
    pub fn done(self) -> Done {
        match self {
            Ask::Text => Done::Sent,
            Ask::Stop => Done::Stopped,
            Ask::Look | Ask::Answer => Done::Answered,
        }
    }

    /// What its keys are for, for the words of what became of them (reading presses none: as
    /// the answer it's for).
    pub fn press(self) -> Press {
        match self {
            Ask::Text => Press::Text,
            Ask::Look | Ask::Answer => Press::Answer,
            Ask::Stop => Press::Stop,
        }
    }
}

/// How the app and a session stand when a phone's job for it comes: what [`admit`] decides on.
#[derive(Clone, Copy, Debug, Default)]
pub struct Standing {
    /// The server stopped waiting for it ([`START_BY`] passed): the phone was told it failed.
    pub late: bool,
    /// The companion is on (never in the demo, which doesn't listen).
    pub kept: bool,
    /// Sending is on (the user may have just switched it off: the server hears so a moment
    /// later).
    pub sending: bool,
    /// The session's state; none for a session not known (any more).
    pub status: Option<Status>,
    /// Sending is on, and the session runs in a terminal Trayward can type into.
    pub terminal: bool,
    /// Answering dialogs is on.
    pub answering: bool,
    /// Its process ended: the pid's start time isn't the session's (or isn't known).
    pub gone: bool,
    /// A text was typed into it a moment ago ([`SESSION_GAP_MS`]).
    pub sent_lately: bool,
    /// A job presses keys in it right now (another phone's, the live view's).
    pub pressing: bool,
}

/// Why a job that isn't done wasn't, for the bubble on the PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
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
pub fn admit(ask: Ask, s: &Standing) -> Result<(), (NotNow, Option<Why>)> {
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
pub fn refusal(ask: Ask, why: Why) -> String {
    let text = ask == Ask::Text;
    match why {
        Why::Late if text => t("The phone stopped waiting for it, so nothing was typed.").to_string(),
        Why::Late => t("The phone stopped waiting for it, so nothing was pressed.").to_string(),
        Why::Gone => super::typed_why(ask.press(), &Typed::Gone).unwrap_or_default(),
        Why::Busy if text => {
            t("The session's terminal is busy with another text, answer or stop, so nothing was typed.").to_string()
        }
        Why::Busy => {
            t("The session's terminal is busy with another text, answer or stop, so nothing was pressed.").to_string()
        }
        Why::NoLonger => match ask {
            Ask::Text => t("The session no longer waits for a prompt in a terminal here."),
            Ask::Stop => t("The session no longer works on a turn in a terminal here."),
            Ask::Look | Ask::Answer => t("The session no longer waits for you in a terminal here."),
        }
        .to_string(),
    }
}

/// What the PC says of a phone's job (a bubble, a notification): who did what, or whose wasn't
/// done (`done`), with what it sent or picked; none for reading a dialog, which changes nothing.
pub fn headline(job: &Job, done: bool) -> Option<String> {
    use crate::web::activity::{self, Kind};
    let (kind, device) = match job {
        Job::Look(_) => return None,
        Job::Send(sent) => (Kind::Sent, &sent.device),
        Job::Answer(_, _, device) => (Kind::Answered, device),
        Job::Stop(_, device) => (Kind::Stopped, device),
    };
    let device = activity::phone(&device.name);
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
    Some(activity::job_headline(kind, done, &device, &quote))
}

/// What the phone hears once the helper is through with a job that presses keys.
pub fn outcome(ask: Ask, typed: &Typed) -> Result<Done, NotNow> {
    if *typed == Typed::Sent { Ok(ask.done()) } else { Err(not_now(typed)) }
}

/// How an app and a session stand when a phone's job for it comes, besides what [`Jobs`] keeps.
#[derive(Clone, Copy, Debug, Default)]
pub struct Situation {
    /// See [`Standing::late`].
    pub late: bool,
    /// See [`Standing::kept`].
    pub kept: bool,
    /// See [`Standing::sending`].
    pub sending: bool,
    /// See [`Standing::answering`].
    pub answering: bool,
    /// See [`Standing::status`].
    pub status: Option<Status>,
    /// See [`Standing::terminal`].
    pub terminal: bool,
    /// See [`Standing::gone`].
    pub gone: bool,
}

/// Where the app says what became of a job (the server's thread waits there).
pub type Reply = Sender<Result<Done, NotNow>>;

/// What the app hears of a job done on its thread: what its keys did, or the dialog read for a
/// phone (kept for the activity log: what an answer to it approved).
#[derive(Debug, PartialEq)]
pub enum After {
    Typed(Job, Typed),
    Read(Dialog),
}

/// A session's terminal, as a phone's job reaches it: the checks before and after each key are
/// [`super`]'s, wherever they run (here, or in a console's helper).
pub trait Target {
    fn send(&self, text: &str) -> Typed;
    fn answer(&self, answer: &Answer) -> Typed;
    fn stop(&self) -> Typed;
    fn look(&self) -> Result<Dialog, Typed>;
}

/// A terminal read and typed into from here, and the PC, asked whether somebody uses it.
pub struct Here<T> {
    pub term: T,
    pub pc: Box<dyn Pc>,
}

impl<T: Term> Target for Here<T> {
    fn send(&self, text: &str) -> Typed {
        super::type_checked(&self.term, text, Some(self.pc.as_ref()))
    }

    fn answer(&self, answer: &Answer) -> Typed {
        super::answer_checked(&self.term, answer, Some(self.pc.as_ref()))
    }

    fn stop(&self) -> Typed {
        super::stop_checked(&self.term)
    }

    fn look(&self) -> Result<Dialog, Typed> {
        super::dialog_of(&self.term)?.ok_or(Typed::NoDialog)
    }
}

/// Does an admitted `job` in `target` (or says why there's none): what the phone hears goes to
/// `reply`, and what the app hears to `through` (nothing for a dialog that couldn't be read).
fn run(job: Job, target: Result<impl Target, Typed>, reply: &Reply, through: impl FnOnce(After)) {
    let ask = Ask::of(&job);
    let typed = match (&job, target) {
        (Job::Look(_), target) => {
            let read = target.and_then(|target| target.look());
            // Before the phone has it: an answer to it may follow at once.
            if let Ok(dialog) = &read {
                through(After::Read(dialog.clone()));
            }
            let _ = reply.send(read.map(Done::Dialog).map_err(|typed| not_now(&typed)));
            return;
        }
        (_, Err(typed)) => typed,
        (Job::Send(sent), Ok(target)) => target.send(&sent.text),
        (Job::Answer(_, answer, _), Ok(target)) => target.answer(answer),
        (Job::Stop(..), Ok(target)) => target.stop(),
    };
    let _ = reply.send(outcome(ask, &typed));
    through(After::Typed(job, typed));
}

/// A job as the server hands it over: where its answer goes, and by when it must start.
pub struct Handed {
    pub job: Job,
    pub reply: Reply,
    pub deadline: Instant,
}

/// What an app keeps of the jobs that press keys: the sessions keys go into right now (one job
/// at a time in each: a phone's, the live view's) and when a text last went to each.
#[derive(Debug, Default)]
pub struct Jobs {
    pressing: HashSet<String>,
    sent_at: HashMap<String, i64>,
}

impl Jobs {
    /// Decides a phone's `job` at `now` (unix ms), as [`admit`] does with what's kept here. When
    /// its keys may go, it's counted (a text as sent, a job that presses keys as pressing until
    /// [`Jobs::release`]) and what it asks comes back; else what the phone hears and what the PC
    /// says (none: nothing to say, sending is off).
    pub fn admit(&mut self, job: &Job, s: Situation, now: i64) -> Result<Ask, (NotNow, Option<String>)> {
        let (ask, id) = (Ask::of(job), job.session());
        self.sent_at.retain(|_, at| lately(*at, now, SESSION_GAP_MS));
        let standing = Standing {
            late: s.late,
            kept: s.kept,
            sending: s.sending,
            status: s.status,
            terminal: s.terminal,
            answering: s.answering,
            gone: s.gone,
            sent_lately: self.sent_at.contains_key(id),
            pressing: self.pressing.contains(id),
        };
        admit(ask, &standing).map_err(|(not, why)| (not, why.map(|why| refusal(ask, why))))?;
        if ask == Ask::Text {
            self.sent_at.insert(id.to_string(), now);
        }
        if ask.presses() {
            self.pressing.insert(id.to_string());
        }
        Ok(ask)
    }

    /// A phone's job, at `now` (unix ms): decided ([`Jobs::admit`]; `s`, whose `late` and
    /// `terminal` are set here) and, if it's done, done on a thread of its own in the terminal
    /// `find` finds at `place` in time for the server. The phone hears what became of it, and
    /// `through` what the app is to know. Not done: the job, and why, for the PC to say (none when
    /// sending is off).
    pub fn start<P: Send + 'static, T: Target>(
        &mut self,
        Handed { job, reply, deadline }: Handed,
        place: Option<P>,
        s: Situation,
        now: i64,
        find: impl FnOnce(P, Instant) -> Result<T, Typed> + Send + 'static,
        through: impl FnOnce(After) + Send + 'static,
    ) -> Option<(Job, Option<String>)> {
        // Late: the app was busy until the server gave up.
        let s = Situation { late: Instant::now() > deadline, terminal: place.is_some(), ..s };
        let place = match (self.admit(&job, s, now), place) {
            (Ok(_), Some(place)) => place,
            (verdict, _) => {
                let (not, why) = verdict.err().unwrap_or((NotNow::Elsewhere, None));
                let _ = reply.send(Err(not));
                return Some((job, why));
            }
        };
        // Keys go nowhere once the server has told the phone it failed.
        let until = keys_until(deadline);
        std::thread::spawn(move || run(job, find(place, until), &reply, through));
        None
    }

    /// A phone's job's keys are through at `now` (`typed`): the next job may go in its session.
    /// A text that went in holds the next text back from now on, as the session works on it from
    /// now (typing takes seconds); one that failed along the way ([`Typed::Failed`]: the helper
    /// took too long, say) may have gone in with its Enter, so the same. One that clearly wasn't
    /// sent doesn't hold the next one back.
    pub fn release(&mut self, job: &Job, typed: &Typed, now: i64) {
        let (ask, id) = (Ask::of(job), job.session());
        if ask.presses() {
            self.pressing.remove(id);
        }
        if ask == Ask::Text {
            if matches!(typed, Typed::Sent | Typed::Failed(_)) {
                self.sent_at.insert(id.to_string(), now);
            } else {
                self.sent_at.remove(id);
            }
        }
    }

    /// Whether keys go into session `id` right now.
    pub fn pressing(&self, id: &str) -> bool {
        self.pressing.contains(id)
    }

    /// Keys go into session `id` for something else than a phone (the live view's answer), until
    /// [`Jobs::pressed`].
    pub fn press(&mut self, id: &str) {
        self.pressing.insert(id.to_string());
    }

    /// Those keys are through.
    pub fn pressed(&mut self, id: &str) {
        self.pressing.remove(id);
    }
}

/// Whether `at` was less than `gap` before `now` (all ms). A time after `now` (the clock went
/// back) isn't: it would hold things up until the clock caught up.
pub fn lately(at: i64, now: i64, gap: i64) -> bool {
    (0..gap).contains(&now.saturating_sub(at))
}

/// By when a job's keys must have gone, for a job the server hands over with `deadline` (it
/// waits [`SEND_WAIT`] in all, `deadline` is [`START_BY`] after it handed it over): a second
/// before the server gives up and tells the phone it failed.
pub fn keys_until(deadline: Instant) -> Instant {
    deadline + (SEND_WAIT - START_BY) - Duration::from_secs(1)
}

/// How long the server's thread waits for that: the typing's own limit, and a little.
pub const SEND_WAIT: Duration = Duration::from_secs(15);

/// By when (after the server handed a text over) the job must start, so that it can end
/// within [`SEND_WAIT`] (the typing's own limit is `terminal::TYPE_TIMEOUT`; a console's helper
/// starts only in time, a tmux pane's runs end by then: `terminal::target_of`); later, the
/// server has stopped waiting and told the phone it failed.
pub const START_BY: Duration = Duration::from_secs(4);
const _: () = assert!(START_BY.as_secs() + super::TYPE_TIMEOUT.as_secs() < SEND_WAIT.as_secs());

/// After a text was typed into a session, the next waits this long: the session works on
/// it before its hook says so (ms).
pub const SESSION_GAP_MS: i64 = 5_000;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::page::Sent;
    use crate::web::router::Phone;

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
    fn the_pc_hears_who_did_what() {
        assert_eq!(headline(&sent("run the tests", "Pixel"), true).as_deref(), Some("Pixel sent: run the tests"));
        assert_eq!(headline(&sent("hi", ""), false).as_deref(), Some("A phone's text wasn't sent: hi"));
        assert_eq!(headline(&Job::Stop("s1".into(), phone("P")), true).as_deref(), Some("P stopped the turn"));
        assert_eq!(headline(&Job::Look("s1".into()), true), None);
    }

    #[test]
    fn a_process_that_ended_gets_nothing() {
        for ask in ASKS {
            let gone = Standing { gone: true, ..ready(fits(ask)) };
            assert_eq!(admit(ask, &gone), Err((NotNow::Gone, Some(Why::Gone))));
        }
        assert_eq!(refusal(Ask::Text, Why::Gone), super::super::typed_why(Press::Text, &Typed::Gone).unwrap());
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
        let busy =
            Situation { kept: true, sending: true, status: Some(Status::Idle), terminal: true, ..Situation::default() };
        let text = sent("hi", "P");
        // Sent: the session works on it from when its keys went, and the next text waits from
        // then. Failed along the way: it may have gone in (the helper timed out after Enter),
        // so the same.
        for typed in [Typed::Sent, Typed::Failed("it took too long".into())] {
            let mut jobs = Jobs::default();
            assert_eq!(jobs.admit(&text, busy, 1_000), Ok(Ask::Text));
            assert!(jobs.pressing("s1"));
            jobs.release(&text, &typed, 1_000 + 8_000);
            assert!(!jobs.pressing("s1"), "{typed:?}");
            // Typing took 8 s: the gap still runs from when the keys went.
            let late = 1_000 + 8_000 + SESSION_GAP_MS - 1;
            assert!(jobs.admit(&text, busy, late).is_err(), "{typed:?}");
            assert!(jobs.admit(&text, busy, 1_000 + 8_000 + SESSION_GAP_MS).is_ok(), "{typed:?}");
        }
        // Clearly not sent (a draft there, the PC in use): the next may come at once.
        for typed in [Typed::Draft, Typed::InUse, Typed::Unsent, Typed::Gone, Typed::Unseen, Typed::Busy, Typed::Idle] {
            let mut jobs = Jobs::default();
            assert_eq!(jobs.admit(&text, busy, 1_000), Ok(Ask::Text));
            jobs.release(&text, &typed, 1_500);
            assert!(!jobs.pressing("s1"), "{typed:?}");
            assert_eq!(jobs.admit(&text, busy, 1_600), Ok(Ask::Text), "{typed:?}");
        }
        // An answer or a stop leaves a text's gap as it is; reading presses nothing to release.
        let mut jobs = Jobs::default();
        assert_eq!(jobs.admit(&text, busy, 1_000), Ok(Ask::Text));
        jobs.release(&text, &Typed::Sent, 1_000);
        jobs.press("s2");
        jobs.release(&Job::Stop("s1".into(), phone("P")), &Typed::Idle, 1_100);
        assert!(jobs.admit(&text, busy, 1_200).is_err());
        jobs.release(&Job::Look("s2".into()), &Typed::NoDialog, 1_200);
        assert!(jobs.pressing("s2"));
    }

    /// A terminal of the test's own: it says what it was asked.
    struct Fake(Sender<String>);

    impl Target for Fake {
        fn send(&self, text: &str) -> Typed {
            let _ = self.0.send(format!("send {text}"));
            Typed::Sent
        }
        fn answer(&self, answer: &Answer) -> Typed {
            let _ = self.0.send(format!("answer {}", answer.number));
            Typed::Changed
        }
        fn stop(&self) -> Typed {
            let _ = self.0.send("stop".into());
            Typed::Sent
        }
        fn look(&self) -> Result<Dialog, Typed> {
            let _ = self.0.send("look".into());
            Err(Typed::NoDialog)
        }
    }

    /// The whole way of a job: decided, its terminal found by its place and in time, done there;
    /// the phone hears it, then the app.
    #[test]
    fn a_job_goes_its_whole_way() {
        use std::sync::mpsc::channel;
        let answer = Answer { number: 3, label: "No".into(), key: String::new(), text: None, tab: None };
        let stop = || Job::Stop("s1".into(), phone("P"));
        let cases = [
            (sent("hi", "P"), "send hi", Ok(Done::Sent), Some(Typed::Sent)),
            (Job::Answer("s1".into(), answer, phone("P")), "answer 3", Err(NotNow::Changed), Some(Typed::Changed)),
            (stop(), "stop", Ok(Done::Stopped), Some(Typed::Sent)),
            (Job::Look("s1".into()), "look", Err(NotNow::NoDialog), None),
        ];
        let wait = Duration::from_secs(5);
        for (job, asked, said, typed) in cases {
            let status = Some(fits(Ask::of(&job)));
            let s = Situation { kept: true, sending: true, answering: true, status, ..Situation::default() };
            let (reply, phone) = channel();
            let (tell, hears) = channel();
            let (ask, asks) = channel();
            let deadline = Instant::now() + START_BY;
            let handed = |job: &Job| Handed { job: job.clone(), reply: reply.clone(), deadline };
            let mut jobs = Jobs::default();
            let find = move |place: u32, until: Instant| {
                assert!(place == 7 && until == keys_until(deadline));
                Ok(Fake(ask))
            };
            let through = move |after| {
                let _ = tell.send(after);
            };
            assert_eq!(jobs.start(handed(&job), Some(7), s, 1_000, find, through), None);
            assert_eq!(asks.recv_timeout(wait).unwrap(), asked);
            assert_eq!(phone.recv_timeout(wait).unwrap(), said);
            // The app hears of keys, not of a dialog that wasn't there.
            assert_eq!(hears.recv_timeout(wait).ok(), typed.map(|typed| After::Typed(job.clone(), typed)));
            // No terminal here, or too late: nothing is looked for, and the job comes back.
            let never = |_: u32, _: Instant| -> Result<Fake, Typed> { panic!("looked for a terminal") };
            let (back, why) = Jobs::default().start(handed(&job), None, s, 1_000, never, |_| {}).unwrap();
            assert_eq!((back, why.is_some(), phone.recv().unwrap()), (job.clone(), true, Err(NotNow::Elsewhere)));
            let late = Handed { deadline: Instant::now() - Duration::from_secs(1), ..handed(&job) };
            assert!(Jobs::default().start(late, Some(7), s, 1_000, never, |_| {}).is_some());
            assert_eq!(phone.recv().unwrap(), Err(NotNow::Failed));
        }
        // Its terminal is gone by then: the phone hears so, and so does the app, for its keys.
        for (job, tells) in [(stop(), true), (Job::Look("s1".into()), false)] {
            let (reply, phone) = channel();
            let mut after = None;
            run(job.clone(), Err::<Fake, _>(Typed::Gone), &reply, |a| after = Some(a));
            assert_eq!(phone.recv().unwrap(), Err(NotNow::Gone));
            assert_eq!(after, tells.then_some(After::Typed(job, Typed::Gone)));
        }
    }

    #[test]
    fn jobs_keeps_what_admit_needs() {
        assert!(lately(10_000, 10_000, SESSION_GAP_MS) && lately(10_000, 10_000 + SESSION_GAP_MS - 1, SESSION_GAP_MS));
        assert!(!lately(10_000, 10_000 + SESSION_GAP_MS, SESSION_GAP_MS));
        // The clock went back: not lately, or it would wait until the clock caught up.
        assert!(!lately(10_000, 9_999, SESSION_GAP_MS));
        assert!(!lately(i64::MAX, i64::MIN, SESSION_GAP_MS));
        let mut jobs = Jobs::default();
        let s = Situation {
            kept: true,
            sending: true,
            answering: true,
            status: Some(Status::Idle),
            terminal: true,
            ..Situation::default()
        };
        assert_eq!(jobs.admit(&sent("hi", "P"), s, 1_000), Ok(Ask::Text));
        assert!(jobs.pressing("s1"));
        // A second text a moment later: held back, and the PC says why.
        let (not, why) = jobs.admit(&sent("again", "P"), s, 1_500).err().unwrap_or((NotNow::Gone, None));
        assert_eq!(not, NotNow::Busy);
        assert!(why.is_some());
        // Through, but sent: the next text still waits its gap; later it goes.
        jobs.release(&sent("hi", "P"), &Typed::Sent, 1_200);
        assert!(!jobs.pressing("s1"));
        assert!(jobs.admit(&sent("again", "P"), s, 1_500).is_err());
        assert_eq!(jobs.admit(&sent("again", "P"), s, 1_200 + SESSION_GAP_MS), Ok(Ask::Text));
        // Sending off: nothing to say.
        let off = Situation { sending: false, ..s };
        assert_eq!(jobs.admit(&sent("x", "P"), off, 0), Err((NotNow::Elsewhere, None)));
        // The live view's keys hold a phone's back.
        let mut jobs = Jobs::default();
        jobs.press("s1");
        assert!(jobs.admit(&sent("hi", "P"), s, 0).is_err());
        jobs.pressed("s1");
        assert!(jobs.admit(&sent("hi", "P"), s, 0).is_ok());
    }

    #[test]
    fn keys_stop_before_the_server_gives_up() {
        let handed = Instant::now();
        let deadline = handed + START_BY;
        // The server tells the phone it failed SEND_WAIT after it handed the job over.
        assert_eq!(keys_until(deadline) + Duration::from_secs(1), handed + SEND_WAIT);
        // A job that starts in time has the typing's whole limit.
        assert!(keys_until(deadline) >= deadline + super::super::TYPE_TIMEOUT);
    }

    #[test]
    fn a_job_says_what_it_asks_of_which_session() {
        use crate::web::router::Answer;
        let answer = Answer { number: 1, label: "Yes".into(), key: "k".into(), text: None, tab: None };
        let jobs = [
            (sent("hi", "pixel"), Ask::Text),
            (Job::Look("s2".into()), Ask::Look),
            (Job::Answer("s3".into(), answer, phone("pixel")), Ask::Answer),
            (Job::Stop("s4".into(), phone("pixel")), Ask::Stop),
        ];
        let got: Vec<(Ask, &str)> = jobs.iter().map(|(job, _)| (Ask::of(job), job.session())).collect();
        assert_eq!(got, [(Ask::Text, "s1"), (Ask::Look, "s2"), (Ask::Answer, "s3"), (Ask::Stop, "s4")]);
        assert!(jobs.iter().all(|(job, ask)| Ask::of(job) == *ask));
    }

    fn sent(text: &str, device: &str) -> Job {
        Job::Send(Sent { id: "s1".into(), text: text.into(), device: phone(device) })
    }

    /// A paired device named `name`.
    fn phone(name: &str) -> Phone {
        Phone { id: format!("id-{name}"), name: name.into() }
    }
}
