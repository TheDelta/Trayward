//! trayward-ci: CI runners and pipelines of GitLab and GitHub in Trayward's flyout. It asks each
//! server the user has a login for with `glab` or `gh` and writes one extension file per server,
//! which Trayward reads (docs/extensions.md); what the user picks in Trayward's settings it reads
//! from a file as well. On Windows Trayward starts it when the user switches that on (the core's
//! `addon.rs`); it runs the same by itself.

mod config;
mod find;
mod github;
mod gitlab;
mod options;
mod output;
mod status;
mod tool;

use config::Config;
use find::{Host, Known, ToolDefault};
use options::{Interval, Plan};
use status::{Failure, RunnerState, Status};
use std::collections::HashMap;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};
use tool::Tool;
use trayward_core::forge::Forge;

const HELP: &str = "trayward-ci: CI runners and pipelines of GitLab and GitHub in Trayward's flyout

  trayward-ci                  keep them up to date, every minute unless picked otherwise
  trayward-ci --once           one update, then end (for a scheduler)
  trayward-ci --every <s>      seconds between updates, 30 or more, whatever is picked
  trayward-ci --config <file>  a settings file elsewhere (none is needed)
  trayward-ci --version        its version

It asks the servers Trayward has a token for, and those glab and gh are logged in to.
In Trayward: Settings → Extensions → Your custom extensions on, then switch on the server's card;
its Options say what shows and how often.";

/// How often it looks for what the user picked, for servers, and whether glab and gh have a login.
const LOOK: Duration = Duration::from_secs(2);
const FIND: Duration = Duration::from_secs(30);
const FIND_TOOLS: Duration = Duration::from_secs(30 * 60);

/// Held in Trayward's folder for extensions while it runs: two copies would ask the servers twice
/// as often, and write over each other.
const LOCK: &str = "trayward-ci.lock";
/// The exit code of a copy that ends because another one runs already (a contract: README.md).
const RUNS_ALREADY: u8 = 3;

#[derive(Debug, Default, PartialEq)]
struct Args {
    once: bool,
    every: Option<u64>,
    config: Option<PathBuf>,
    help: bool,
    version: bool,
}

fn args(list: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut out = Args::default();
    let mut list = list.into_iter();
    while let Some(a) = list.next() {
        match a.as_str() {
            "--once" => out.once = true,
            "--every" => out.every = Some(config::every(list.next().and_then(|n| n.parse().ok()))?),
            "--config" => out.config = Some(list.next().ok_or("--config needs a file")?.into()),
            "--help" | "-h" => out.help = true,
            "--version" => out.version = true,
            _ => return Err(format!("unknown option {a} (--help lists them)")),
        }
    }
    Ok(out)
}

/// `text` in a colour (an ANSI code), in a terminal that wants colours.
fn paint(code: &str, text: &str) -> String {
    let plain = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) || !std::io::stdout().is_terminal();
    if plain { text.to_string() } else { format!("\x1b[{code}m{text}\x1b[0m") }
}

const GREEN: &str = "32";
const YELLOW: &str = "33";
const RED: &str = "31";
const DIM: &str = "90";

/// The settings file's; without one, unless it was asked for, everything as by default.
fn settings(asked: Option<PathBuf>) -> Result<Config, String> {
    let needed = asked.is_some();
    let Some(path) = asked.or_else(config::path) else { return Ok(Config::default()) };
    match std::fs::read_to_string(&path) {
        Ok(text) => config::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !needed => Ok(Config::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// What an update found, in one line.
fn summary(forge: Forge, s: &Status) -> String {
    let mut parts = Vec::new();
    if let Some(projects) = &s.projects {
        let sum = |f: fn(&status::Project) -> u64| projects.iter().map(f).sum::<u64>();
        parts.push(format!("{} {}, {} running", sum(|p| p.pending), output::pending(forge), sum(|p| p.running)));
    }
    if s.runners.as_ref().is_some_and(Vec::is_empty) {
        parts.push(if s.hidden_runners { "no runners this login may see" } else { "no runners" }.into());
    } else if let Some(runners) = &s.runners {
        let tally = output::tally(runners);
        let count = |state| tally.iter().find(|(s, _)| *s == state).map_or(0, |(_, n)| *n);
        let (active, offline) = (count(RunnerState::Active), count(RunnerState::Offline));
        parts.push(format!("{} runners, {active} active, {offline} offline", runners.len()));
    }
    parts.join(" · ")
}

/// What an update came to: whether it worked, and the moment before which none may follow.
struct Done {
    ok: bool,
    wait_until: i64,
}

/// What a server's updates leave for the next one; it's of one login.
#[derive(Default)]
struct Memory {
    /// Only few projects in one request, as the server said ([`Status::small_pages`]).
    small_pages: bool,
    github: github::Memory,
}

/// What holds for every server: the settings, how often it updates, Trayward's folder.
struct Setup {
    config: Config,
    every: Interval,
    dir: PathBuf,
}

/// What's known of a server in its file, with the logins there are now.
fn notes(path: &Path, known: &Known) -> output::Notes {
    let mut notes = output::Notes::read(&std::fs::read_to_string(path).unwrap_or_default());
    notes.forge = known.server.forge;
    notes.host.clone_from(&known.server.host);
    notes.logins.clone_from(&known.logins);
    notes
}

/// How a server stood the last time: what was wanted of it, and when it's due again.
struct Turn {
    plan: Plan,
    due: Instant,
    memory: Memory,
}

impl Setup {
    /// Whether a server may be asked now: not while its card is switched off, nor in a rate limit's wait.
    fn may_ask(&self, (forge, host): &Host) -> bool {
        let on = options::picked(&self.dir, &output::id(*forge, host)).is_some_and(|text| options::on(&text));
        let file = std::fs::read_to_string(output::path(&self.dir, *forge, host)).unwrap_or_default();
        on && !output::Notes::read(&file).waits(trayward_core::os::now_ms() / 1000)
    }

    /// One update of one server: asks, writes its file, says what came of it.
    fn update(&self, known: &Known, plan: &Plan, memory: &mut Memory) -> Done {
        let start = Instant::now();
        let server = &plan.server;
        let path = output::path(&self.dir, server.forge, &server.host);
        let mut notes = notes(&path, known);
        let now = trayward_core::os::now_ms() / 1000;
        let time = trayward_core::timefmt::local_time(now, false);
        let time = paint(DIM, &time);
        // A rate limit holds after a restart too, and with --once.
        if notes.waits(now) {
            let left = trayward_core::timefmt::duration(notes.wait_until - now);
            println!("{time} {} {}: no requests for another {left}", paint(YELLOW, "…"), server.label);
            return Done { ok: true, wait_until: notes.wait_until };
        }
        let tool = Tool::new(server.forge, &server.host, plan.auth, self.config.command(server.forge));
        let outcome = tool.and_then(|mut tool| match server.forge {
            Forge::GitLab => gitlab::status(server, memory.small_pages, &mut tool),
            Forge::GitHub => github::status(server, &mut memory.github, now, &tool),
        });
        if let Ok(s) = &outcome {
            memory.small_pages = s.small_pages;
        }
        let now = trayward_core::os::now_ms() / 1000;
        let mut file = notes.file(server, &outcome, plan.every, now);
        file["options"] = options::offered(known, self.every);
        let written = output::write(&path, &file);
        let took = paint(DIM, &format!("{:.1} s", start.elapsed().as_secs_f32()));
        match &outcome {
            Ok(s) => println!("{time} {} {}: {} {took}", paint(GREEN, "✓"), server.label, summary(server.forge, s)),
            Err(Failure::Limited(_)) => {
                let wait = trayward_core::timefmt::duration(notes.wait_until - now);
                println!("{time} {} {}: rate limited, next try in {wait}", paint(YELLOW, "!"), server.label);
            }
            Err(Failure::Other(why)) => println!("{time} {} {}: {why} {took}", paint(RED, "✗"), server.label),
        }
        if let Err(why) = &written {
            println!("{time} {} {}: its file isn't written: {why}", paint(RED, "✗"), server.label);
        }
        Done { ok: written.is_ok() && !matches!(outcome, Err(Failure::Other(_))), wait_until: notes.wait_until }
    }

    /// A server that's switched off isn't asked, but its card stays, with the options there are now.
    fn rest(&self, known: &Known) -> Result<(), String> {
        let path = output::path(&self.dir, known.server.forge, &known.server.host);
        let now: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default()).unwrap_or_default();
        let offered = options::offered(known, self.every);
        if now["options"] == offered {
            return Ok(());
        }
        let mut file = notes(&path, known).resting(&known.server);
        file["options"] = offered;
        output::write(&path, &file)
    }

    /// The servers there are now, at most as many as Trayward shows; and how many are left out.
    fn servers(&self, tools: &mut [ToolDefault]) -> (Vec<Known>, usize) {
        let config = &self.config;
        let kept = find::kept(&self.dir);
        let login = |t: &mut ToolDefault| t.logged_in(config.command(t.forge), &kept, |host| self.may_ask(host));
        let tools: Vec<Host> = tools.iter_mut().filter_map(login).collect();
        let tokens = if config.find || !config.servers.is_empty() { find::tokens(&kept) } else { Vec::new() };
        let mut list = find::servers(config, &tokens, &tools, &kept);
        let over = list.len().saturating_sub(config::MAX_SERVERS);
        list.truncate(config::MAX_SERVERS);
        (list, over)
    }

    /// One round over the servers: each that's due, or that the user changed something about, is
    /// updated. False when one failed.
    fn round(&self, known: &[Known], turns: &mut HashMap<String, Turn>) -> bool {
        let mut ok = true;
        for k in known {
            let id = output::id(k.server.forge, &k.server.host);
            let now = Instant::now();
            let last = turns.remove(&id);
            let picked = options::picked(&self.dir, &id);
            let plan = match (&picked, &last) {
                (Some(text), _) => options::plan(k, self.every, text),
                // Perhaps it's written right now: as before then.
                (None, Some(turn)) => turn.plan.clone(),
                // It may say that the server is switched off: not asked before that's known.
                (None, None) => Plan { on: false, ..options::plan(k, self.every, "") },
            };
            let same = last.filter(|t| t.plan == plan);
            if !plan.on {
                if same.is_none() {
                    let why = if picked.is_some() {
                        "switched off in Trayward's settings"
                    } else {
                        "what's picked for it can't be read"
                    };
                    println!("{} {}: {why}", paint(DIM, "○"), plan.server.label);
                }
                if let Err(why) = self.rest(k) {
                    println!("{} {}: its file isn't written: {why}", paint(RED, "✗"), plan.server.label);
                    ok = false;
                }
                turns.insert(id, Turn { plan, due: now, memory: Memory::default() });
                continue;
            }
            let mut memory = match same {
                Some(turn) if now < turn.due => {
                    turns.insert(id, turn);
                    continue;
                }
                same => same.map(|t| t.memory).unwrap_or_default(),
            };
            let done = self.update(k, &plan, &mut memory);
            ok &= done.ok;
            let wait = u64::try_from(done.wait_until - trayward_core::os::now_ms() / 1000).unwrap_or(0);
            let due = (now + Duration::from_secs(plan.every)).max(Instant::now() + Duration::from_secs(wait));
            turns.insert(id, Turn { plan, due, memory });
        }
        ok
    }
}

const NO_SERVER: &str = "no server found. Give Trayward a token for one (Settings → GitLab and GitHub), log glab \
or gh in to one (glab auth login, gh auth login), or list it in a settings file (the README says how)";

/// The sign that this copy is the one that writes into `dir`; None while another one is.
fn only_one(dir: &Path) -> Result<Option<std::fs::File>, String> {
    let path = dir.join(LOCK);
    trayward_core::os::create_private_dir(dir)
        .and_then(|()| trayward_core::os::lock_file(&path))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn run(args: Args) -> Result<ExitCode, String> {
    let config = settings(args.config)?;
    let every = Interval { secs: args.every.unwrap_or(config.every), fixed: args.every.is_some() };
    let dir = trayward_core::extensions::dir().ok_or("Trayward's folder for extensions wasn't found")?;
    let Some(_lock) = only_one(&dir)? else {
        println!("{} trayward-ci runs already and keeps the rows up to date", paint(DIM, "○"));
        // A scheduler's update isn't needed then: nothing went wrong.
        return Ok(if args.once { ExitCode::SUCCESS } else { ExitCode::from(RUNS_ALREADY) });
    };
    let setup = Setup { config, every, dir };
    let read = || [Forge::GitLab, Forge::GitHub].map(|forge| ToolDefault::read(forge, &setup.config));
    let mut tools = read();
    if args.once {
        let (known, _) = setup.servers(&mut tools);
        if known.is_empty() {
            return Err(NO_SERVER.into());
        }
        let ok = setup.round(&known, &mut HashMap::new());
        return Ok(if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }
    println!("Writing into {}. Ctrl+C ends it.", setup.dir.display());
    let mut turns = HashMap::new();
    let mut known: Option<Vec<Known>> = None;
    let (mut looked, mut asked_tools) = (Instant::now(), Instant::now());
    loop {
        if known.is_none() || looked.elapsed() >= FIND {
            if asked_tools.elapsed() >= FIND_TOOLS {
                // A login that's locked just now isn't gone: the server stays, by its file.
                tools = read();
                asked_tools = Instant::now();
            }
            let (now, over) = setup.servers(&mut tools);
            if known.as_ref().is_none_or(|before| *before != now) {
                match now.len() {
                    0 => println!("{} {NO_SERVER}. Looking again every {} s.", paint(YELLOW, "!"), FIND.as_secs()),
                    n => println!("{} {n} server{}", paint(GREEN, "✓"), if n == 1 { "" } else { "s" }),
                }
                if over > 0 {
                    println!("{} {over} more left out: Trayward reads five files at most", paint(YELLOW, "!"));
                }
            }
            known = Some(now);
            looked = Instant::now();
        }
        setup.round(known.as_deref().unwrap_or_default(), &mut turns);
        std::thread::sleep(LOOK);
    }
}

fn main() -> ExitCode {
    let args = match args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{} {e}", paint(RED, "✗"));
            return ExitCode::from(2);
        }
    };
    if args.help {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if args.version {
        println!("trayward-ci {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    match run(args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{} {e}", paint(RED, "✗"));
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_its_options() {
        let read = |list: &[&str]| args(list.iter().map(ToString::to_string));
        assert_eq!(read(&[]), Ok(Args::default()));
        let want = Args { once: true, every: Some(30), config: Some("c.json".into()), ..Args::default() };
        assert_eq!(read(&["--once", "--every", "30", "--config", "c.json"]), Ok(want));
        assert!(read(&["-h"]).unwrap().help && read(&["--version"]).unwrap().version);
        for bad in [&["--every"][..], &["--every", "5"], &["--every", "x"], &["--config"], &["--twice"]] {
            assert!(read(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn settings_asked_for_must_be_there() {
        let gone = std::env::temp_dir().join("trayward-ci-no-such-file.json");
        assert!(settings(Some(gone)).unwrap_err().contains("trayward-ci-no-such-file.json"));
    }

    #[test]
    fn only_one_copy_runs() {
        let dir = std::env::temp_dir().join(format!("trayward-ci-one-{}", std::process::id()));
        let first = only_one(&dir).unwrap();
        assert!(first.is_some());
        assert!(only_one(&dir).unwrap().is_none());
        drop(first);
        assert!(only_one(&dir).unwrap().is_some());
        // It's no server's file: Trayward shows no card for it.
        assert!(find::kept(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Switched off in Trayward, a server isn't asked: its card stays, with its options. Switched
    /// on, or with something else picked, it's asked at once, and then not before it's due.
    #[test]
    fn does_what_was_picked() {
        let dir = std::env::temp_dir().join(format!("trayward-ci-round-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let known = [Known {
            server: config::Server::new(Forge::GitLab, "gitlab.example.com"),
            logins: vec![config::Auth::Tool],
        }];
        // A program that isn't there: an update fails at once, and asks nobody.
        let config = Config { glab: vec!["trayward-no-such-program".into()], ..Config::default() };
        let setup = Setup { config, every: Interval { secs: 60, fixed: false }, dir: dir.clone() };
        let host: Host = (Forge::GitLab, "gitlab.example.com".into());
        let id = output::id(host.0, &host.1);
        let pick = |text: &str| std::fs::write(trayward_core::extensions::options::path(&dir, &id), text).unwrap();
        let file = || std::fs::read_to_string(output::path(&dir, host.0, &host.1)).unwrap();
        let mut turns = HashMap::new();
        let mut go = || setup.round(&known, &mut turns);
        // Unreadable, it may say the server is switched off: not asked.
        pick("{");
        assert!(go() && !file().contains("Not updated") && !setup.may_ask(&host));
        pick(r#"{"on":false}"#);
        assert!(go() && !setup.may_ask(&host));
        assert!(!file().contains("Not updated") && file().contains("\"options\""));
        pick(r#"{"on":true}"#);
        assert!(!go(), "asked, and failed");
        assert!(file().contains("Not updated"));
        assert!(go() && setup.may_ask(&host), "not due yet");
        // Written right now: as before.
        pick("");
        assert!(go(), "not asked again");
        pick(r#"{"on":true,"options":{"every":"300"}}"#);
        assert!(!go(), "at once, as something was picked");
        assert!(file().contains("\"stale_after\": 900"));
        // Found again by its file.
        let kept = find::kept(&dir);
        assert_eq!(find::servers(&Config::default(), &[], &[], &kept), known);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn says_an_update_in_a_line() {
        let project = status::Project { path: "g/a".into(), pending: 1, running: 2 };
        let projects = Some(vec![project.clone(), project]);
        let s = Status { projects, runners: Some(Vec::new()), hidden_runners: true, ..Status::default() };
        assert_eq!(summary(Forge::GitLab, &s), "2 pending, 4 running · no runners this login may see");
        let s = Status { hidden_runners: false, ..s };
        assert_eq!(summary(Forge::GitHub, &s), "2 queued, 4 running · no runners");
    }
}
