//! Typing into a session from a phone (experimental, off until switched on, with a PIN): the
//! web companion hands over a phone's job (a text, its dialog read or answered, its turn
//! stopped) once the phone's right, its PIN and the text are checked, and waits for what became
//! of it. Here it's done only in a session that runs in tmux on this PC: the core decides first
//! (`trayward_core::terminal::jobs`), then its checks run before and after each key
//! (`trayward_core::terminal`: nobody at the PC, an empty input line, the dialog the answer is
//! for), and tmux presses the keys ([`Tmux`]). A terminal that isn't tmux can't be typed into
//! from outside. The tray shows each job as a notification, so nothing is typed unseen.

use crate::idle;
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use trayward_core::os;
use trayward_core::sessions::Session;
use trayward_core::terminal::jobs::{self, Jobs, Situation};
use trayward_core::terminal::tmux::{self, Resolved, Sh, Tmux};
use trayward_core::terminal::{self as keys, Typed};
use trayward_core::web::page::{Done, Job};
use trayward_core::web::router::{Answer, NotNow};
use trayward_core::web::screen::Dialog;

/// Where the tray says what became of a job (the server's thread waits there).
pub type Reply = Sender<Result<Done, NotNow>>;

/// A session's Claude Code as keys reach it: its process and that one's start time (clock
/// ticks since the PC started), without which its pid may be another's by now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    pid: u32,
    started: u64,
}

/// Where session `s`'s Claude Code runs, if keys may go to it: an interactive one (`cli`; not
/// VS Code's extension, nor one run for a script, `claude -p`) on this PC, its start known.
pub fn place(s: &Session) -> Option<Place> {
    let cli = s.entrypoint.as_deref() == Some("cli") && s.distro.is_none();
    cli.then_some(Place { pid: s.claude_pid?, started: s.claude_started? })
}

/// How long finding a session's pane may take when no phone waits for it.
const LOOK_TIME: Duration = Duration::from_secs(10);
/// After finding out failed (not that it isn't in tmux), it's asked again after this long.
const RETRY: Duration = Duration::from_secs(60);
/// Places kept, at most: more, and all are forgotten (and found out again).
const KEPT: usize = 256;

/// What's known of a place's terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Known {
    /// Being found out.
    Asking,
    /// A tmux pane, or not; after a failure, until when that holds.
    Tmux(bool, Option<Instant>),
}

/// Whether sessions run in tmux, found out on a thread of its own (one run of the core's
/// script each) and kept by place: a process's terminal doesn't change.
#[derive(Clone, Default)]
pub struct Reach(Arc<Mutex<HashMap<Place, Known>>>);

impl Reach {
    fn lock(&self) -> MutexGuard<'_, HashMap<Place, Known>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `place`'s terminal is a tmux pane; until that's known, not (it's found out on
    /// the side, and the page offers sending once it is).
    pub fn tmux(&self, place: Place) -> bool {
        let mut known = self.lock();
        match known.get(&place) {
            Some(Known::Asking) => return false,
            Some(Known::Tmux(tmux, again)) if again.is_none_or(|at| Instant::now() < at) => return *tmux,
            _ => {}
        }
        if known.len() >= KEPT {
            known.clear();
        }
        known.insert(place, Known::Asking);
        drop(known);
        let me = self.clone();
        std::thread::spawn(move || {
            let found = target(place, Instant::now() + LOOK_TIME, false);
            me.lock().insert(place, known_of(&found));
        });
        false
    }
}

/// What finding a place's pane says for good, or for a while ([`RETRY`]) after a failure.
fn known_of(found: &Result<Tmux<Sh>, Typed>) -> Known {
    match found {
        Ok(_) => Known::Tmux(true, None),
        Err(Typed::Unreachable | Typed::Gone) => Known::Tmux(false, None),
        Err(_) => Known::Tmux(false, Some(Instant::now() + RETRY)),
    }
}

/// The tmux pane `place`'s Claude Code runs in, if it's still that process (and, with `keys`,
/// the program in front in its terminal), found by `until`; another terminal can't be reached.
fn target(place: Place, until: Instant, keys: bool) -> Result<Tmux<Sh>, Typed> {
    // Its name as it is now: the start time says whether it's the same process.
    let comm = std::fs::read_to_string(format!("/proc/{}/comm", place.pid)).map_err(|_| Typed::Gone)?;
    match tmux::resolve(&Sh, place.pid, Some(place.started), comm.trim(), keys, until)? {
        Resolved::Tmux(socket, pane) => Ok(Tmux::new(Sh, socket, pane, until)),
        Resolved::Tty(_) | Resolved::VsCode => Err(Typed::Unreachable),
    }
}

/// How the tray stands when a job comes: the switches, and the session (none: not known).
pub struct Switches {
    /// The companion is on (never in the demo).
    pub kept: bool,
    /// Phones may type (with a PIN set).
    pub sending: bool,
    /// Phones may answer dialogs.
    pub answering: bool,
}

/// The jobs phones hand over, as the tray keeps them.
#[derive(Default)]
pub struct Sending {
    /// Sessions keys go into right now, and when a text last went to each.
    jobs: Jobs,
    pub reach: Reach,
}

impl Sending {
    /// A phone's job for session `s`: decided ([`jobs::admit`]) and, if it's done, done on a
    /// thread of its own, in time for the server (`deadline`, when it stops waiting for the
    /// start). What became of it goes to `reply` and, for keys, to `through` (with the job and
    /// what the keys did). Not done: why, for the PC to show (none when sending is off).
    pub fn job(
        &mut self,
        job: Job,
        reply: Reply,
        deadline: Instant,
        s: Option<&Session>,
        switches: &Switches,
        through: impl FnOnce(Job, Typed) + Send + 'static,
    ) -> Option<String> {
        let place = s.and_then(place).filter(|p| switches.sending && self.reach.tmux(*p));
        let situation = Situation {
            late: Instant::now() > deadline,
            kept: switches.kept,
            sending: switches.sending,
            answering: switches.answering,
            status: s.map(|s| s.status),
            terminal: place.is_some(),
            gone: place.is_some_and(|p| !os::process_alive(p.pid, Some(p.started))),
        };
        let (ask, place) = match (self.jobs.admit(&job, situation, os::now_ms()), place) {
            (Ok(ask), Some(place)) => (ask, place),
            (verdict, _) => {
                let (not, why) = verdict.err().unwrap_or((NotNow::Elsewhere, None));
                let _ = reply.send(Err(not));
                return why;
            }
        };
        // Keys go nowhere once the server has told the phone it failed.
        let until = jobs::keys_until(deadline);
        std::thread::spawn(move || {
            let pane = match target(place, until, true) {
                Ok(pane) => pane,
                Err(typed) => {
                    let _ = reply.send(Err(jobs::not_now(&typed)));
                    if ask.presses() {
                        through(job, typed);
                    }
                    return;
                }
            };
            let pc = idle::Pc::default();
            let typed = match &job {
                Job::Send(sent) => keys::type_checked(&pane, &sent.text, Some(&pc)),
                Job::Answer(_, answer, _) => keys::answer_checked(&pane, answer, Some(&pc)),
                Job::Stop(..) => keys::stop_checked(&pane),
                Job::Look(_) => {
                    let read = keys::dialog_of(&pane).and_then(|d| d.ok_or(Typed::NoDialog));
                    let _ = reply.send(read.map(Done::Dialog).map_err(|typed| jobs::not_now(&typed)));
                    return;
                }
            };
            let _ = reply.send(jobs::outcome(ask, &typed));
            through(job, typed);
        });
        None
    }

    /// A job's keys are through: the next one may go in its session.
    pub fn through(&mut self, job: &Job, typed: &Typed) {
        self.jobs.release(job, typed);
    }

    /// Whether keys go into session `id` right now.
    pub fn pressing(&self, id: &str) -> bool {
        self.jobs.pressing(id)
    }

    /// The live view's answer goes into session `id`: no other keys meanwhile.
    pub fn press(&mut self, id: &str) {
        self.jobs.press(id);
    }

    /// The live view's answer is through.
    pub fn release(&mut self, id: &str) {
        self.jobs.pressed(id);
    }
}

/// The dialog `place`'s session shows in its tmux pane, for the live view (none found, or out
/// of reach).
pub fn look(place: Place) -> Option<Dialog> {
    let pane = target(place, Instant::now() + LOOK_TIME, false).ok()?;
    keys::dialog_of(&pane).ok().flatten()
}

/// Answers the dialog in `place`'s pane with `answer`, picked in the live view: the core's
/// checks, without waiting for the keyboard to rest (the user is at the PC).
pub fn answer(place: Place, answer: &Answer) -> Typed {
    match target(place, Instant::now() + LOOK_TIME, true) {
        Ok(pane) => keys::answer_checked(&pane, answer, None),
        Err(typed) => typed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::sessions::Status;
    use trayward_core::web::page::Sent;
    use trayward_core::web::router::Phone;

    fn session(entrypoint: &str, pid: Option<u32>, started: Option<u64>) -> Session {
        let mut s = Session::new("s1", Status::Idle, 0);
        s.entrypoint = Some(entrypoint.into());
        s.claude_pid = pid;
        s.claude_started = started;
        s
    }

    /// Only an interactive Claude Code here whose start is known: not one for a script, not
    /// VS Code's, not one in WSL, not one whose pid may be another's.
    #[test]
    fn types_only_into_an_interactive_claude_known_by_its_start() {
        assert_eq!(place(&session("cli", Some(7), Some(9))), Some(Place { pid: 7, started: 9 }));
        assert_eq!(place(&session("sdk-cli", Some(7), Some(9))), None);
        assert_eq!(place(&session("claude-vscode", Some(7), Some(9))), None);
        assert_eq!(place(&session("cli", Some(7), None)), None);
        assert_eq!(place(&session("cli", None, Some(9))), None);
        let mut wsl = session("cli", Some(7), Some(9));
        wsl.distro = Some("Ubuntu".into());
        assert_eq!(place(&wsl), None);
    }

    /// Another terminal than tmux, or a process gone: not for good; a failure: for a while.
    #[test]
    fn keeps_what_it_found_out() {
        assert_eq!(known_of(&Err(Typed::Unreachable)), Known::Tmux(false, None));
        assert_eq!(known_of(&Err(Typed::Gone)), Known::Tmux(false, None));
        let failed = known_of(&Err(Typed::Failed("it took too long".into())));
        assert!(matches!(failed, Known::Tmux(false, Some(at)) if at > Instant::now()));
        // A process that isn't there: not tmux, without a script run.
        assert!(matches!(
            target(Place { pid: u32::MAX, started: 1 }, Instant::now() + LOOK_TIME, false),
            Err(Typed::Gone)
        ));
    }

    /// Nothing is done with sending off, and nothing is said either; a session not known is gone.
    #[test]
    fn a_job_is_refused_before_any_key() {
        let mut sending = Sending::default();
        let job = Job::Send(Sent { id: "s1".into(), text: "hi".into(), device: Phone::default() });
        let (reply, answer) = std::sync::mpsc::channel();
        let off = Switches { kept: true, sending: false, answering: false };
        let s = session("cli", Some(u32::MAX), Some(1));
        let later = Instant::now() + Duration::from_secs(4);
        assert_eq!(sending.job(job.clone(), reply.clone(), later, Some(&s), &off, |_, _| {}), None);
        assert_eq!(answer.recv().unwrap(), Err(NotNow::Elsewhere));
        let on = Switches { kept: true, sending: true, answering: false };
        assert!(sending.job(job.clone(), reply.clone(), later, None, &on, |_, _| {}).is_some());
        assert_eq!(answer.recv().unwrap(), Err(NotNow::Gone));
        // Its terminal not known to be tmux (yet): not here.
        assert!(sending.job(job, reply, later, Some(&s), &on, |_, _| {}).is_some());
        assert_eq!(answer.recv().unwrap(), Err(NotNow::Elsewhere));
    }

    /// A phone's text typed into a session that runs in a real tmux pane, as the tray does it:
    /// its pane found from the process, the PC's idle time asked on D-Bus, the keys pressed,
    /// Enter once the line shows the text. A Python program draws Claude Code's input line and
    /// logs what it reads. Needs tmux, Python and a session bus whose screensaver says nobody
    /// used the PC for a while; run by hand.
    #[test]
    #[ignore = "starts tmux; needs tmux, Python and a session bus with an idle time"]
    fn types_into_a_session_in_tmux() {
        let name = format!("trayward-send-{}", std::process::id());
        let log = format!("/tmp/{name}.log");
        let fake = r#"import os, sys, tty
log = sys.argv[1]
typed = ""
def draw():
    rule = "─" * 60
    sys.stdout.write(f"\x1b[2J\x1b[H● Done.\r\n{rule}\r\n❯ {typed}\r\n{rule}\r\n  ? for shortcuts")
    sys.stdout.flush()
draw()
tty.setraw(0)
while True:
    data = os.read(0, 4096).decode("utf-8", "replace")
    with open(log, "a") as f:
        f.write(data)
    for c in data:
        typed = "" if c == "\r" else typed + c
    draw()
"#;
        let sh = |script: &str, args: &[&str]| {
            let mut all = vec!["-c", script, "sh"];
            all.extend_from_slice(args);
            os::run(std::ffi::OsStr::new("/bin/sh"), &all, Duration::from_secs(20)).unwrap().stdout_text()
        };
        let start = r#"tmux new-session -d -s "$1" -x 100 -y 30 python3 -c "$3" "$2" && sleep 0.5 && tmux display-message -p -t "$1" '#{pane_pid}'"#;
        let pid: u32 = sh(start, &[&name, &log, fake]).trim().parse().unwrap();
        let mut s = session("cli", Some(pid), os::process_start_time(pid));
        s.status = Status::Idle;
        let at = place(&s).unwrap();
        let mut sending = Sending::default();
        // Found out on the side first, as the page's status does.
        let found = (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            sending.reach.tmux(at)
        });
        assert!(found, "its pane wasn't found");
        let text = "it's \"$HOME\" 🎉; done";
        let job = Job::Send(Sent { id: "s1".into(), text: text.into(), device: Phone::default() });
        let (reply, answer) = std::sync::mpsc::channel();
        let (done, typed) = std::sync::mpsc::channel();
        let on = Switches { kept: true, sending: true, answering: true };
        let refused = sending.job(job, reply, Instant::now() + jobs::START_BY, Some(&s), &on, move |_, t| {
            let _ = done.send(t);
        });
        assert_eq!(refused, None);
        let said = answer.recv_timeout(jobs::SEND_WAIT).unwrap();
        let keys = typed.recv_timeout(Duration::from_secs(1)).unwrap();
        // Another text right after: held back, the session works on the first.
        let (reply, answer) = std::sync::mpsc::channel();
        let job = Job::Send(Sent { id: "s1".into(), text: "more".into(), device: Phone::default() });
        assert!(sending.job(job, reply, Instant::now() + jobs::START_BY, Some(&s), &on, |_, _| {}).is_some());
        let again = answer.recv().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let read = sh(r#"cat "$2"; tmux kill-session -t "$1"; rm -f "$2""#, &[&name, &log]);
        assert_eq!((said, keys, again), (Ok(Done::Sent), Typed::Sent, Err(NotNow::Busy)), "{read:?}");
        assert_eq!(read, format!("{text}\r"));
    }
}
