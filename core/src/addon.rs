//! The add-on `trayward-ci`, as Trayward runs it (the switch "CI runners and pipelines"): when it's
//! started, what its end means, when it's tried again, and what the settings say of it.
//!
//! It's the one program beside its own that Trayward starts and keeps running, so it's strict about
//! which: the file of this name next to Trayward's own, and only while it's the one the release of
//! this version signed ([`crate::self_update::release_file`]). How it's started is the app's
//! ([`Host`]; Windows' `ci_addon.rs`).

use crate::extensions::Snapshot;
use crate::i18n::{f, t};
use crate::status::{Status, Tone};
use std::time::{Duration, SystemTime};

/// Its file, next to Trayward's own and in a release.
pub const EXE: &str = "trayward-ci.exe";
/// Its files in the folder for extensions start with this, one for each server.
const FILES: &str = "trayward-ci-";
/// The exit code that says another copy runs already (its README: a contract).
const RUNS_ALREADY: i32 = 3;
/// How long after a failure it's tried again, the more often it failed the longer.
const PAUSES: [Duration; 5] = [
    Duration::from_secs(10),
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(60 * 60),
];
/// While another copy runs, it's looked for this often.
const ELSEWHERE: Duration = Duration::from_secs(60);
/// After running this long, failures before don't count any more.
const STEADY: Duration = Duration::from_secs(10 * 60);

/// How it stands, while it's switched on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// Its signature is looked at, then it starts.
    #[default]
    Checking,
    /// There's no such file next to Trayward's.
    Missing,
    Running,
    /// A copy that something else started runs.
    Elsewhere,
    /// It wasn't started, or ended: why.
    Failed(String),
}

impl State {
    /// The switch's line in the settings; switched off, what it is.
    pub fn status(&self, on: bool) -> Status {
        if !on {
            return Status::new(Tone::Plain, t("From GitLab and GitHub, by the add-on trayward-ci"));
        }
        match self {
            State::Checking => Status::new(Tone::Busy, t("Checking trayward-ci…")),
            State::Missing => Status::new(Tone::Warn, f("Put {0} from the release next to Trayward's exe", &[&EXE])),
            State::Running => Status::new(Tone::Good, t("trayward-ci is running")),
            State::Elsewhere => Status::new(Tone::Good, t("trayward-ci is running, started by another program")),
            State::Failed(why) => Status::new(Tone::Bad, why.clone()),
        }
    }
}

/// What the runner asks of the system. `started` and `stop` are of the one copy it started.
pub trait Host {
    /// The file's time and size, when it's there: another one is tried at once.
    fn stamp(&self) -> Option<(SystemTime, u64)>;
    /// Checks the file and starts it (may take as long as a small download).
    fn start(&mut self) -> Result<(), String>;
    /// Its exit code and what it said last, once it ended.
    fn ended(&mut self) -> Option<(Option<i32>, String)>;
    /// Ends it, with what it started.
    fn stop(&mut self);
}

/// Keeps it running while it's switched on. Its time is what [`tick`](Runner::tick) is told.
#[derive(Default)]
pub struct Runner {
    state: State,
    stamp: Option<(SystemTime, u64)>,
    /// Since when it runs.
    since: Option<Duration>,
    fails: usize,
    /// Not started before then.
    next: Duration,
}

impl Runner {
    /// Once a second: starts, watches or stops it, and says how it stands.
    pub fn tick(&mut self, on: bool, now: Duration, host: &mut impl Host) -> State {
        if !on {
            if self.since.is_some() {
                host.stop();
            }
            *self = Runner::default();
            return State::default();
        }
        if let Some(since) = self.since {
            let steady = now.saturating_sub(since) >= STEADY;
            if steady {
                self.fails = 0;
            }
            let Some((code, said)) = host.ended() else { return self.state.clone() };
            self.since = None;
            self.state = after(code, &said);
            if self.state == State::Elsewhere {
                self.next = now + ELSEWHERE;
            } else {
                self.failed(now);
            }
        }
        let stamp = host.stamp();
        if stamp.is_none() {
            *self = Runner { state: State::Missing, ..Runner::default() };
        } else if stamp != self.stamp {
            // New, or replaced: tried at the next tick, so that "Checking" shows meanwhile.
            *self = Runner { stamp, next: now, ..Runner::default() };
        } else if now >= self.next {
            match host.start() {
                Ok(()) => {
                    self.since = Some(now);
                    self.state = State::Running;
                }
                Err(why) => {
                    self.state = State::Failed(why);
                    self.failed(now);
                }
            }
        }
        self.state.clone()
    }

    fn failed(&mut self, now: Duration) {
        let last = PAUSES.len() - 1;
        self.next = now + PAUSES.get(self.fails.min(last)).copied().unwrap_or(ELSEWHERE);
        self.fails += 1;
    }
}

/// What its end means: `said` is what it wrote as an error, its last line says why.
fn after(code: Option<i32>, said: &str) -> State {
    if code == Some(RUNS_ALREADY) {
        return State::Elsewhere;
    }
    let why = said.lines().rev().map(|l| l.trim_start_matches('✗').trim()).find(|l| !l.is_empty());
    State::Failed(match (why, code) {
        (Some(why), _) => f("trayward-ci ended: {0}", &[&why]),
        (None, Some(code)) => f("trayward-ci ended with code {0}", &[&code]),
        (None, None) => t("trayward-ci ended").into(),
    })
}

/// The ids of its servers whose cards are new: none of `seen`. They're switched on once, as its own
/// switch is the user's yes to them; one that's switched off later stays off.
pub fn new_servers(files: &Snapshot, seen: &[String]) -> Vec<String> {
    let its = files.files.iter().filter(|file| file.name.starts_with(FILES));
    let ids = its.filter_map(|file| Some(file.read.as_ref().ok()?.id.clone()));
    ids.filter(|id| !seen.contains(id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that does as it's told.
    #[derive(Default)]
    struct Fake {
        file: Option<u64>,
        refuses: Option<String>,
        ends: Option<(Option<i32>, String)>,
        starts: u32,
        stops: u32,
    }

    impl Host for Fake {
        fn stamp(&self) -> Option<(SystemTime, u64)> {
            Some((SystemTime::UNIX_EPOCH, self.file?))
        }
        fn start(&mut self) -> Result<(), String> {
            self.starts += 1;
            self.refuses.clone().map_or(Ok(()), Err)
        }
        fn ended(&mut self) -> Option<(Option<i32>, String)> {
            self.ends.take()
        }
        fn stop(&mut self) {
            self.stops += 1;
        }
    }

    fn at(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    #[test]
    fn runs_while_it_is_switched_on() {
        let (mut runner, mut host) = (Runner::default(), Fake::default());
        assert_eq!(runner.tick(true, at(0), &mut host), State::Missing);
        host.file = Some(1);
        assert_eq!(runner.tick(true, at(1), &mut host), State::Checking);
        assert_eq!(runner.tick(true, at(2), &mut host), State::Running);
        assert_eq!(runner.tick(true, at(3), &mut host), State::Running);
        assert_eq!((host.starts, host.stops), (1, 0));
        runner.tick(false, at(4), &mut host);
        runner.tick(false, at(5), &mut host);
        assert_eq!((host.starts, host.stops), (1, 1), "stopped once");
        // On again: from the start.
        assert_eq!(runner.tick(true, at(6), &mut host), State::Checking);
        assert_eq!(runner.tick(true, at(7), &mut host), State::Running);
    }

    #[test]
    fn waits_longer_after_each_failure() {
        let (mut runner, mut host) = (Runner::default(), Fake { file: Some(1), ..Fake::default() });
        host.refuses = Some("no".into());
        let mut started = Vec::new();
        for now in 0..6000 {
            let before = host.starts;
            runner.tick(true, at(now), &mut host);
            if host.starts > before {
                started.push(now);
            }
        }
        assert_eq!(started, [1, 11, 71, 371, 1271, 4871]);
        // Another file: at once.
        host.file = Some(2);
        host.refuses = None;
        assert_eq!(runner.tick(true, at(6000), &mut host), State::Checking);
        assert_eq!(runner.tick(true, at(6001), &mut host), State::Running);
        // It crashes after a long while: the failures before are forgotten.
        host.ends = Some((Some(101), String::new()));
        assert!(matches!(runner.tick(true, at(7000), &mut host), State::Failed(_)));
        assert!(matches!(runner.tick(true, at(7009), &mut host), State::Failed(_)));
        assert_eq!(runner.tick(true, at(7010), &mut host), State::Running);
    }

    #[test]
    fn leaves_a_copy_started_elsewhere_alone() {
        let (mut runner, mut host) = (Runner::default(), Fake { file: Some(1), ..Fake::default() });
        runner.tick(true, at(0), &mut host);
        runner.tick(true, at(1), &mut host);
        host.ends = Some((Some(RUNS_ALREADY), String::new()));
        assert_eq!(runner.tick(true, at(2), &mut host), State::Elsewhere);
        assert_eq!(runner.tick(true, at(61), &mut host), State::Elsewhere);
        assert_eq!(runner.tick(true, at(62), &mut host), State::Running, "looked again");
    }

    #[test]
    fn says_why_it_ended_and_how_it_stands() {
        crate::i18n::set(crate::i18n::Choice::English);
        let failed = |code, said| match after(code, said) {
            State::Failed(why) => why,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            failed(Some(2), "a\n✗ config.json: no \"servers\"\n\n"),
            "trayward-ci ended: config.json: no \"servers\""
        );
        assert_eq!(failed(Some(101), "\n"), "trayward-ci ended with code 101");
        assert_eq!(failed(None, ""), "trayward-ci ended");
        let tone = |state: State| state.status(true).tone;
        assert_eq!(tone(State::Checking), Tone::Busy);
        assert_eq!(tone(State::Missing), Tone::Warn);
        assert_eq!((tone(State::Running), tone(State::Elsewhere)), (Tone::Good, Tone::Good));
        assert_eq!(State::Failed("why".into()).status(true), Status::new(Tone::Bad, "why"));
        assert_eq!(State::Failed("why".into()).status(false).tone, Tone::Plain);
    }

    #[test]
    fn switches_a_new_servers_card_on_once() {
        let file = |name: &str, id: &str| crate::extensions::File {
            name: name.into(),
            read: crate::extensions::parse(&format!(r#"{{"version":1,"id":"{id}","label":"x"}}"#), 0),
        };
        let bad = crate::extensions::File { name: "trayward-ci-bad.json".into(), read: Err("no".into()) };
        let files = vec![file("trayward-ci-a.json", "a"), file("trayward-ci-b.json", "b"), file("mine.json", "c"), bad];
        let files = Snapshot { files, ..Snapshot::default() };
        assert_eq!(new_servers(&files, &[]), ["a", "b"]);
        assert_eq!(new_servers(&files, &["a".into()]), ["b"]);
    }
}
