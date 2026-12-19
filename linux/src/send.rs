//! Typing into a session from a phone (experimental, off until switched on, with a PIN): the
//! web companion hands over a phone's job (a text, its dialog read or answered, its turn
//! stopped) once the phone's right, its PIN and the text are checked, and waits for what became
//! of it. Here it's done only in a session whose terminal takes keys from outside: a tmux pane,
//! a GNU screen window, a kitty window (with remote control on) or a WezTerm pane on this PC
//! ([`Pane`]). The core decides first (`trayward_core::terminal::jobs`), then its checks run
//! before and after each key (`trayward_core::terminal`: nobody at the PC, an empty input line,
//! the dialog the answer is for), and that terminal's program presses the keys. Other terminals
//! take no keys from outside. The tray shows each job as a notification, so nothing is typed
//! unseen.

use crate::idle;
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use trayward_core::os;
use trayward_core::sessions::Session;
use trayward_core::terminal::jobs::{self, Jobs, Situation};
use trayward_core::terminal::pane::{Pane, Sh};
use trayward_core::terminal::reach::{self, Missing};
use trayward_core::terminal::tmux::{self, Resolved};
use trayward_core::terminal::{self as keys, Typed};
use trayward_core::web::page::{Done, Job};
use trayward_core::web::router::{Answer, NotNow};
use trayward_core::web::screen::Dialog;

/// Where the tray says what became of a job (the server's thread waits there).
pub type Reply = Sender<Result<Done, NotNow>>;

/// What the tray hears of a job done on its thread: what a job's keys did, or the dialog read
/// for a phone (kept for the activity log: what an answer to it approved).
#[derive(Debug, PartialEq)]
pub enum After {
    Typed(Job, Typed),
    Read(Dialog),
}

/// A session's Claude Code as keys reach it: its process and that one's start time (clock
/// ticks since the PC started), without which its pid may be another's by now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    pid: u32,
    started: u64,
}

impl Place {
    /// A place of a test's own making.
    #[cfg(test)]
    pub(crate) fn of(pid: u32, started: u64) -> Place {
        Place { pid, started }
    }
}

/// Where session `s`'s Claude Code runs, if keys may go to it: an interactive one (`cli`; not
/// VS Code's extension, nor one run for a script, `claude -p`) on this PC, its start known.
pub fn place(s: &Session) -> Option<Place> {
    let cli = s.entrypoint.as_deref() == Some("cli") && s.distro.is_none();
    cli.then_some(Place { pid: s.claude_pid?, started: s.claude_started? })
}

/// How long finding a session's pane may take when no phone waits for it.
const LOOK_TIME: Duration = Duration::from_secs(10);
/// After finding out failed (not that its terminal can't be reached), it's asked again after this
/// long.
const RETRY: Duration = Duration::from_secs(60);
/// Places kept, at most: more, and all are forgotten (and found out again).
const KEPT: usize = 256;

/// What's known of a place's terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Known {
    /// Being found out.
    Asking,
    /// A pane keys reach.
    Reached,
    /// None that keys reach, for as long as the process runs.
    Unreachable,
    /// A terminal that can't be used, and why (GNU screen 4, a program that isn't installed):
    /// that stays so too.
    Refused(String),
    /// Finding out failed: not reached until then, when it's asked again.
    Failed(Instant),
}

/// Whether sessions' terminals take keys from outside, found out on a thread of its own (a run
/// of the core's script, and of the terminal's program, each) and kept by place: a process's
/// terminal doesn't change.
#[derive(Clone, Default)]
pub struct Reach(Arc<Mutex<Places>>);

/// The places known, and why the ones refused since it was last asked were ([`Reach::refused`]).
#[derive(Default)]
struct Places {
    known: HashMap<Place, Known>,
    refused: Vec<(Place, String)>,
}

impl Reach {
    fn lock(&self) -> MutexGuard<'_, Places> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The places found to run in a terminal that can't be used since this was last asked,
    /// and why: for the PC to say once.
    pub fn refused(&self) -> Vec<(Place, String)> {
        std::mem::take(&mut self.lock().refused)
    }

    /// Whether `place`'s terminal takes keys from outside; until that's known, not (it's found
    /// out on the side, and the page offers sending once it is).
    pub fn reachable(&self, place: Place) -> bool {
        let mut places = self.lock();
        match places.known.get(&place) {
            Some(Known::Reached) => return true,
            Some(Known::Asking | Known::Unreachable | Known::Refused(_)) => return false,
            Some(Known::Failed(again)) if Instant::now() < *again => return false,
            Some(Known::Failed(_)) | None => {}
        }
        if places.known.len() >= KEPT {
            places.known.clear();
        }
        places.known.insert(place, Known::Asking);
        drop(places);
        let me = self.clone();
        std::thread::spawn(move || me.keep(place, known_of(&located(place, Instant::now() + LOOK_TIME, false))));
        false
    }

    /// Keeps what was found out of `place`; a refusal also for the PC to say ([`Reach::refused`]).
    fn keep(&self, place: Place, known: Known) {
        let mut places = self.lock();
        if let Known::Refused(why) = &known {
            places.refused.push((place, why.clone()));
        }
        places.known.insert(place, known);
    }

    /// A test's stand-in for a lookup that found `place`'s pane.
    #[cfg(test)]
    pub(crate) fn reach(&self, place: Place) {
        self.keep(place, Known::Reached);
    }

    /// A test's stand-in for a lookup that found `place` in a terminal that can't be used.
    #[cfg(test)]
    pub(crate) fn refuse(&self, place: Place, why: &str) {
        self.keep(place, Known::Refused(why.to_string()));
    }
}

/// What finding a place's pane says for good, or for a while ([`RETRY`]) after a failure.
fn known_of(found: &Result<Pane<Sh>, Lost>) -> Known {
    match found {
        Ok(_) => Known::Reached,
        Err(Lost { refused: Some(why), .. }) => Known::Refused(why.clone()),
        Err(Lost { typed: Typed::Unreachable | Typed::Gone, .. }) => Known::Unreachable,
        Err(_) => Known::Failed(Instant::now() + RETRY),
    }
}

/// Why a place has no pane: what typing says of it, and, for a terminal that can't be used, why
/// (which stays so).
#[derive(Debug, PartialEq, Eq)]
struct Lost {
    typed: Typed,
    refused: Option<String>,
}

/// The pane `place`'s Claude Code runs in, if it's still that process (and, with `keys`, the
/// program in front in its terminal), found by `until`: a tmux pane, else a screen, kitty or
/// WezTerm pane its environment names and that terminal confirms ([`reach::find`]); another
/// terminal can't be reached.
fn located(place: Place, until: Instant, keys: bool) -> Result<Pane<Sh>, Lost> {
    let plain = |typed: Typed| Lost { typed, refused: None };
    // Its name as it is now: the start time says whether it's the same process.
    let comm = std::fs::read_to_string(format!("/proc/{}/comm", place.pid)).map_err(|_| plain(Typed::Gone))?;
    match tmux::resolve(&Sh, place.pid, Some(place.started), comm.trim(), keys, until).map_err(plain)? {
        Resolved::Tmux(socket, pane) => {
            // tmux by its whole path, as the other terminals' programs.
            let tmux = os::find_program("tmux").map(|path| path.to_string_lossy().into_owned());
            Ok(Pane::tmux(Sh, socket, pane, until).by(tmux))
        }
        Resolved::Tty(tty) => reach::find(&Sh, place.pid, &tty, until).map_err(|missing| {
            let refused = if let Missing::Refused(why) = &missing { Some(why.clone()) } else { None };
            Lost { typed: missing.into(), refused }
        }),
        Resolved::VsCode => Err(plain(Typed::Unreachable)),
    }
}

/// [`located`], for keys and reads: what typing says when there's no pane.
fn target(place: Place, until: Instant, keys: bool) -> Result<Pane<Sh>, Typed> {
    located(place, until, keys).map_err(|lost| lost.typed)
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

/// Where a job's checks ask how long nobody used the PC: the desktop ([`idle::Pc`]); a test's own.
pub type PcSource = fn() -> Box<dyn keys::Pc>;

/// The jobs phones hand over, as the tray keeps them.
pub struct Sending {
    /// Sessions keys go into right now, and when a text last went to each.
    jobs: Jobs,
    pub reach: Reach,
    /// The PC as a job's thread asks it.
    pc: PcSource,
}

impl Default for Sending {
    fn default() -> Sending {
        Sending { jobs: Jobs::default(), reach: Reach::default(), pc: || Box::new(idle::Pc::default()) }
    }
}

impl Sending {
    /// A phone's job for session `s`: decided ([`jobs::admit`]) and, if it's done, done on a
    /// thread of its own, in time for the server (`deadline`, when it stops waiting for the
    /// start). What became of it goes to `reply` and, for keys, to `through` (with the job and
    /// what the keys did; a dialog read, as read). Not done: why, for the PC to show (none when sending is off).
    pub fn job(
        &mut self,
        job: Job,
        reply: Reply,
        deadline: Instant,
        s: Option<&Session>,
        switches: &Switches,
        through: impl FnOnce(After) + Send + 'static,
    ) -> Option<String> {
        let place = s.and_then(place).filter(|p| switches.sending && self.reach.reachable(*p));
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
        let at_pc = self.pc;
        std::thread::spawn(move || {
            let pane = match target(place, until, true) {
                Ok(pane) => pane,
                Err(typed) => {
                    let _ = reply.send(Err(jobs::not_now(&typed)));
                    if ask.presses() {
                        through(After::Typed(job, typed));
                    }
                    return;
                }
            };
            let pc = at_pc();
            let typed = match &job {
                Job::Send(sent) => keys::type_checked(&pane, &sent.text, Some(pc.as_ref())),
                Job::Answer(_, answer, _) => keys::answer_checked(&pane, answer, Some(pc.as_ref())),
                Job::Stop(..) => keys::stop_checked(&pane),
                Job::Look(_) => {
                    let read = keys::dialog_of(&pane).and_then(|d| d.ok_or(Typed::NoDialog));
                    if let Ok(dialog) = &read {
                        through(After::Read(dialog.clone()));
                    }
                    let _ = reply.send(read.map(Done::Dialog).map_err(|typed| jobs::not_now(&typed)));
                    return;
                }
            };
            let _ = reply.send(jobs::outcome(ask, &typed));
            through(After::Typed(job, typed));
        });
        None
    }

    /// A job's keys are through: the next one may go in its session (the core's names: a job
    /// is released, the live view's keys are pressed).
    pub fn release(&mut self, job: &Job, typed: &Typed) {
        self.jobs.release(job, typed, os::now_ms());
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
    pub fn pressed(&mut self, id: &str) {
        self.jobs.pressed(id);
    }
}

/// The dialog `place`'s session shows in its pane, for the live view (none found, or out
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

    /// A terminal keys can't reach, or a process gone: not for good; a failure: for a while.
    #[test]
    fn keeps_what_it_found_out() {
        let lost = |typed: Typed, refused: Option<&str>| Err(Lost { typed, refused: refused.map(str::to_string) });
        assert_eq!(known_of(&lost(Typed::Unreachable, None)), Known::Unreachable);
        assert_eq!(known_of(&lost(Typed::Gone, None)), Known::Unreachable);
        let failed = known_of(&lost(Typed::Failed("it took too long".into()), None));
        assert!(matches!(failed, Known::Failed(at) if at > Instant::now()));
        // A terminal that can't be used stays so, with why.
        let old = known_of(&lost(Typed::Failed("needs version 5".into()), Some("needs version 5")));
        assert_eq!(old, Known::Refused("needs version 5".into()));
        // What was found out is kept: a refusal is told once, and not looked up again.
        let (reach, place) = (Reach::default(), Place { pid: u32::MAX, started: 1 });
        reach.refuse(place, "needs version 5");
        assert_eq!(reach.refused(), [(place, "needs version 5".to_string())]);
        assert_eq!(reach.refused(), []);
        assert!(!reach.reachable(place));
        assert_eq!(reach.lock().known.get(&place), Some(&Known::Refused("needs version 5".into())));
        reach.keep(place, Known::Reached);
        assert!(reach.reachable(place) && reach.refused().is_empty());
        reach.keep(place, Known::Failed(Instant::now() + RETRY));
        assert!(!reach.reachable(place), "not asked again before then");
        assert_eq!(reach.lock().known.get(&place).map(|k| matches!(k, Known::Failed(_))), Some(true));
        // A process that isn't there: not reached, without a script run.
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
        assert_eq!(sending.job(job.clone(), reply.clone(), later, Some(&s), &off, |_| {}), None);
        assert_eq!(answer.recv().unwrap(), Err(NotNow::Elsewhere));
        let on = Switches { kept: true, sending: true, answering: false };
        assert!(sending.job(job.clone(), reply.clone(), later, None, &on, |_| {}).is_some());
        assert_eq!(answer.recv().unwrap(), Err(NotNow::Gone));
        // Its terminal not known to take keys (yet): not here.
        assert!(sending.job(job, reply, later, Some(&s), &on, |_| {}).is_some());
        assert_eq!(answer.recv().unwrap(), Err(NotNow::Elsewhere));
    }

    /// A PC nobody has used for a minute.
    struct Away;

    impl keys::Pc for Away {
        fn idle(&self) -> Option<Duration> {
            Some(Duration::from_secs(60))
        }
    }

    /// The tmux servers the tests started, for each a socket of its own.
    static SERVERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// A stand-in for Claude Code in a real tmux pane, on a tmux server of the test's own (never
    /// the user's), or in a GNU screen window (its sockets in a folder of the test's own): a
    /// Python program that draws its input line (`line`), a permission dialog (`dialog`) or a turn
    /// running (`working`), and logs each read. Stopped when dropped.
    struct Pane {
        server: String,
        log: String,
        pid: u32,
        /// In screen: the folder of its sockets.
        screen: Option<String>,
    }

    const FAKE: &str = r#"import json, os, sys, tty
log, mode = sys.argv[1], sys.argv[2]
rule = "─" * 60
typed = ""
def draw():
    footer = "  esc to interrupt" if mode == "working" else "  ? for shortcuts"
    sys.stdout.write(f"\x1b[2J\x1b[H● Done.\r\n{rule}\r\n❯ {typed}\r\n{rule}\r\n{footer}")
    sys.stdout.flush()
if mode == "dialog":
    sys.stdout.write(f"● Done.\r\n{rule}\r\n Bash command\r\n rm -f probe.txt\r\n Do you want to proceed?\r\n")
    sys.stdout.write(" ❯ 1. Yes\r\n   2. Yes, and don't ask again for rm commands\r\n   3. No\r\n Esc to cancel · Tab to amend")
    sys.stdout.flush()
else:
    draw()
tty.setraw(0)
with open(log + ".ready", "w") as f:
    f.write(str(os.getpid()))
while True:
    data = os.read(0, 4096).decode("utf-8", "replace")
    with open(log, "a") as f:
        f.write(json.dumps(data) + "\n")
    if mode in ("dialog", "working"):
        mode = "line"
    for c in data:
        typed = "" if c in "\r\x1b" else typed + c
    draw()
"#;

    impl Pane {
        /// None where tmux or Python isn't installed (CI has both): the test then checks nothing.
        fn start(mode: &str) -> Option<Pane> {
            if !keys::real_terminal("tmux", &["tmux", "python3"]) {
                return None;
            }
            let n = SERVERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let server = format!("trayward-send-{}-{n}", std::process::id());
            let log = format!("{}/{server}.log", std::env::temp_dir().display());
            let start = r#"s=$1; l=$2; m=$3; f=$4
tmux -L "$s" -f /dev/null new-session -d -x 100 -y 30 python3 -c "$f" "$l" "$m" || exit 1
i=0; while [ ! -e "$l.ready" ] && [ $i -lt 50 ]; do sleep 0.1; i=$((i+1)); done
sleep 0.2
tmux -L "$s" display-message -p '#{pane_pid}'"#;
            let pid = sh(start, &[&server, &log, mode, FAKE]).trim().parse().unwrap();
            Some(Pane { server, log, pid, screen: None })
        }

        /// The stand-in in a GNU screen window; none where screen or Python isn't installed.
        fn start_in_screen(mode: &str) -> Option<Pane> {
            if !keys::real_terminal("screen", &["screen", "python3"]) {
                return None;
            }
            // Screen 4 (Ubuntu 24.04's) is refused before any key: the core's test checks that.
            let version = std::process::Command::new("screen").arg("-v").output().ok()?;
            let major = trayward_core::terminal::gnu_screen::major(&String::from_utf8_lossy(&version.stdout));
            if major < Some(trayward_core::terminal::gnu_screen::READS_SINCE) {
                eprintln!("screen older than 5: this test checks nothing here");
                return None;
            }
            let n = SERVERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let server = format!("trayward-send-{}-{n}", std::process::id());
            let tmp = std::env::temp_dir().display().to_string();
            let (log, sockets) = (format!("{tmp}/{server}.log"), format!("{tmp}/{server}.screens"));
            // The session in a UTF-8 locale, as a user's starts: its window's copy is in the
            // session's own encoding, whatever the tray's (rpmbuild's %check has no locale).
            let start = r#"s=$1; l=$2; m=$3; f=$4; d=$5
mkdir -m 700 "$d" && SCREENDIR=$d LC_ALL=C.UTF-8 screen -S "$s" -d -m python3 -c "$f" "$l" "$m" || exit 1
i=0; while [ ! -s "$l.ready" ] && [ $i -lt 50 ]; do sleep 0.1; i=$((i+1)); done
sleep 0.2
cat "$l.ready""#;
            let pid = sh(start, &[&server, &log, mode, FAKE, &sockets]).trim().parse().unwrap();
            Some(Pane { server, log, pid, screen: Some(sockets) })
        }

        /// The session as the tray knows it: Claude Code's process is the pane's.
        fn session(&self, status: Status) -> Session {
            let mut s = session("cli", Some(self.pid), os::process_start_time(self.pid));
            s.status = status;
            s
        }

        /// What the stand-in read, one read each.
        fn read(&self) -> Vec<String> {
            std::thread::sleep(Duration::from_millis(300));
            let text = std::fs::read_to_string(&self.log).unwrap_or_default();
            text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
        }
    }

    impl Drop for Pane {
        fn drop(&mut self) {
            match &self.screen {
                Some(sockets) => {
                    let quit = r#"SCREENDIR=$3 screen -S "$1" -X quit; rm -rf "$2" "$2.ready" "$3""#;
                    sh(quit, &[&self.server, &self.log, sockets])
                }
                None => sh(r#"tmux -L "$1" kill-server; rm -f "$2" "$2.ready""#, &[&self.server, &self.log]),
            };
        }
    }

    fn sh(script: &str, args: &[&str]) -> String {
        let mut all = vec!["-c", script, "sh"];
        all.extend_from_slice(args);
        os::run(std::ffi::OsStr::new("/bin/sh"), &all, Duration::from_secs(20)).unwrap().stdout_text()
    }

    /// A job for `s` with every switch on, and nobody at the PC: what the phone is told, and what
    /// the keys did (none for a read).
    fn run(sending: &mut Sending, job: Job, s: &Session) -> (Result<Done, NotNow>, Option<Typed>) {
        let (said, after) = run_after(sending, job, s);
        let typed = match after {
            Some(After::Typed(_, typed)) => Some(typed),
            _ => None,
        };
        (said, typed)
    }

    /// [`run`], with what the tray hears of the job.
    fn run_after(sending: &mut Sending, job: Job, s: &Session) -> (Result<Done, NotNow>, Option<After>) {
        let (reply, answer) = std::sync::mpsc::channel();
        let (done, after) = std::sync::mpsc::channel();
        let on = Switches { kept: true, sending: true, answering: true };
        let deadline = Instant::now() + jobs::START_BY;
        let refused = sending.job(job, reply, deadline, Some(s), &on, move |a| {
            let _ = done.send(a);
        });
        assert_eq!(refused, None);
        let said = answer.recv_timeout(jobs::SEND_WAIT).unwrap();
        (said, after.recv_timeout(Duration::from_secs(1)).ok())
    }

    /// A Sending that asks the test's PC, once it knows the pane is reached (found out on the side,
    /// as the page's status does).
    fn sending_for(s: &Session) -> Sending {
        let sending = Sending { pc: || Box::new(Away), ..Sending::default() };
        let at = place(s).unwrap();
        let found = (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            sending.reach.reachable(at)
        });
        assert!(found, "its pane wasn't found");
        sending
    }

    /// A phone's text typed into a real tmux pane, as the tray does it: its pane found from the
    /// process, the keys pressed, Enter once the line shows the text; another right after is held
    /// back while the session works on the first.
    #[test]
    fn types_a_phones_text_into_tmux() {
        let Some(pane) = Pane::start("line") else { return };
        let s = pane.session(Status::Idle);
        let mut sending = sending_for(&s);
        let text = "it's \"$HOME\" 🎉; done";
        let job = |text: &str| Job::Send(Sent { id: "s1".into(), text: text.into(), device: Phone::default() });
        let (said, typed) = run(&mut sending, job(text), &s);
        assert_eq!((said, typed), (Ok(Done::Sent), Some(Typed::Sent)), "{:?}", pane.read());
        sending.release(&job(text), &Typed::Sent);
        let (reply, answer) = std::sync::mpsc::channel();
        let on = Switches { kept: true, sending: true, answering: true };
        assert!(sending.job(job("more"), reply, Instant::now() + jobs::START_BY, Some(&s), &on, |_| {}).is_some());
        assert_eq!(answer.recv().unwrap(), Err(NotNow::Busy));
        assert_eq!(pane.read().concat(), format!("{text}\r"));
    }

    /// The same in a GNU screen window: its pane found from the process's environment, and the
    /// screen that holds it.
    #[test]
    fn types_a_phones_text_into_screen() {
        let Some(pane) = Pane::start_in_screen("line") else { return };
        let s = pane.session(Status::Idle);
        let mut sending = sending_for(&s);
        let job = Job::Send(Sent { id: "s1".into(), text: "it's \"$HOME\" ^M; done".into(), device: Phone::default() });
        let (said, typed) = run(&mut sending, job, &s);
        assert_eq!((said, typed), (Ok(Done::Sent), Some(Typed::Sent)), "{:?}", pane.read());
        assert_eq!(pane.read().concat(), "it's \"$HOME\" ^M; done\r");
    }

    /// A turn stopped with Esc, from the phone.
    #[test]
    fn stops_a_turn_in_tmux() {
        let Some(pane) = Pane::start("working") else { return };
        let s = pane.session(Status::Working);
        let mut sending = sending_for(&s);
        let (said, typed) = run(&mut sending, Job::Stop("s1".into(), Phone::default()), &s);
        assert_eq!((said, typed), (Ok(Done::Stopped), Some(Typed::Sent)), "{:?}", pane.read());
        assert_eq!(pane.read(), ["\u{1b}"]);
    }

    /// A dialog in tmux: read for the phone and the live view, and answered with its number.
    #[test]
    fn reads_and_answers_a_dialog_in_tmux() {
        let Some(pane) = Pane::start("dialog") else { return };
        let s = pane.session(Status::NeedsInput);
        let at = place(&s).unwrap();
        let mut sending = sending_for(&s);
        let (said, after) = run_after(&mut sending, Job::Look("s1".into()), &s);
        let Ok(Done::Dialog(dialog)) = said else { panic!("no dialog read: {said:?}") };
        assert_eq!(after, Some(After::Read(dialog.clone())), "reading presses nothing; the tray keeps what was read");
        assert_eq!(look(at).as_ref(), Some(&dialog), "the live view reads the same");
        let no = dialog.answers().iter().find(|c| c.label == "No").map(|c| c.number).unwrap();
        let no_answer = Answer { number: no, label: "No".into(), key: dialog.key().unwrap(), text: None, tab: None };
        let (said, typed) = run(&mut sending, Job::Answer("s1".into(), no_answer.clone(), Phone::default()), &s);
        assert_eq!((said, typed), (Ok(Done::Answered), Some(Typed::Sent)), "{:?}", pane.read());
        assert_eq!(pane.read(), [no.to_string()]);
        // The dialog is gone now: the live view finds none to read or answer.
        assert_eq!(look(at), None);
        assert_ne!(answer(at, &no_answer), Typed::Sent);
        // Another one, answered from the live view (no wait for the keyboard: the user is there).
        let Some(again) = Pane::start("dialog") else { return };
        let at = place(&again.session(Status::NeedsInput)).unwrap();
        assert_eq!(answer(at, &no_answer), Typed::Sent, "{:?}", again.read());
        assert_eq!(again.read(), [no.to_string()]);
    }
}
