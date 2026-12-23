//! trayward-ci: GitLab's CI runners and pipelines in Trayward's flyout. It asks each server the
//! user has a login for with `glab` and writes one extension file per server, which Trayward reads
//! (docs/extensions.md); what the user picks in Trayward's settings it reads from a file as well.
//! Trayward neither starts it nor knows of it.

mod config;
mod find;
mod gitlab;
mod options;
mod output;

use config::Config;
use find::Known;
use gitlab::{Failure, Glab, RunnerState, Status};
use options::{Every, Plan};
use std::collections::HashMap;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const HELP: &str = "trayward-ci: GitLab's CI runners and pipelines in Trayward's flyout

  trayward-ci                  keep them up to date, every minute unless picked otherwise
  trayward-ci --once           one update, then end (for a scheduler)
  trayward-ci --every <s>      seconds between updates, 30 or more, whatever is picked
  trayward-ci --config <file>  a settings file elsewhere (none is needed)
  trayward-ci --version        its version

It asks the servers Trayward has a token for, and the one glab is logged in to.
In Trayward: Settings → Extensions → Your custom extensions on, then switch on the server's card;
its Options say what shows and how often.";

/// How often it looks for what the user picked, for servers, and whether glab has a login.
const LOOK: Duration = Duration::from_secs(2);
const FIND: Duration = Duration::from_secs(30);
const FIND_GLAB: Duration = Duration::from_secs(30 * 60);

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
fn summary(s: &Status) -> String {
    let mut parts = Vec::new();
    if let Some(projects) = &s.projects {
        let sum = |f: fn(&gitlab::Project) -> u64| projects.iter().map(f).sum::<u64>();
        parts.push(format!("{} pending, {} running", sum(|p| p.pending), sum(|p| p.running)));
    }
    if s.runners.as_ref().is_some_and(Vec::is_empty) {
        parts.push("no runners this login may see".into());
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

/// What's known of a server in its file, with the logins there are now.
fn notes(path: &Path, known: &Known) -> output::Notes {
    let mut notes = output::Notes::read(&std::fs::read_to_string(path).unwrap_or_default());
    notes.host.clone_from(&known.server.host);
    notes.logins.clone_from(&known.logins);
    notes
}

/// One update of one server: asks, writes its file, says what came of it.
fn update(known: &Known, plan: &Plan, config: &Config, every: Every, dir: &Path) -> Done {
    let start = Instant::now();
    let server = &plan.server;
    let path = output::path(dir, &server.host);
    let mut notes = notes(&path, known);
    let now = trayward_core::os::now_ms() / 1000;
    let time = trayward_core::timefmt::local_time(now, false);
    let time = paint(DIM, &time);
    // A rate limit holds after a restart too, and with --once.
    if notes.wait_until > now {
        let left = trayward_core::timefmt::duration(notes.wait_until - now);
        println!("{time} {} {}: rate limited, next try in {left}", paint(YELLOW, "…"), server.label);
        return Done { ok: true, wait_until: notes.wait_until };
    }
    let glab = Glab::new(&server.host, plan.auth, &config.glab);
    let outcome = glab.and_then(|mut glab| gitlab::status(server, &mut glab));
    let now = trayward_core::os::now_ms() / 1000;
    let mut file = notes.file(server, &outcome, plan.every, now);
    file["options"] = options::offered(known, every);
    let written = output::write(&path, &file);
    let took = paint(DIM, &format!("{:.1} s", start.elapsed().as_secs_f32()));
    match &outcome {
        Ok(s) => println!("{time} {} {}: {} {took}", paint(GREEN, "✓"), server.label, summary(s)),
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
fn rest(known: &Known, every: Every, dir: &Path) -> Result<(), String> {
    let path = output::path(dir, &known.server.host);
    let now: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default()).unwrap_or_default();
    let offered = options::offered(known, every);
    if now["options"] == offered {
        return Ok(());
    }
    let mut file = notes(&path, known).resting(&known.server);
    file["options"] = offered;
    output::write(&path, &file)
}

/// The servers there are now, at most as many as Trayward shows; and how many are left out.
fn look(config: &Config, glab: Option<&str>, dir: &Path) -> (Vec<Known>, usize) {
    let kept = find::kept(dir);
    let tokens = if config.find || !config.servers.is_empty() { find::tokens(&kept) } else { Vec::new() };
    let mut list = find::servers(config, &tokens, glab, &kept);
    let over = list.len().saturating_sub(config::MAX_SERVERS);
    list.truncate(config::MAX_SERVERS);
    (list, over)
}

/// How a server stood the last time: what was wanted of it, and when it's due again.
struct Turn {
    plan: Plan,
    due: Instant,
}

/// One round over the servers: each that's due, or that the user changed something about, is
/// updated. False when one failed.
fn round(known: &[Known], turns: &mut HashMap<String, Turn>, config: &Config, every: Every, dir: &Path) -> bool {
    let mut ok = true;
    for k in known {
        let host = &k.server.host;
        let plan = options::plan(k, every, &options::picked(dir, &output::id(host)));
        let now = Instant::now();
        let last = turns.get(host);
        let same = last.is_some_and(|t| t.plan == plan);
        if !plan.on {
            if !same {
                println!("{} {}: switched off in Trayward's settings", paint(DIM, "○"), plan.server.label);
            }
            if let Err(why) = rest(k, every, dir) {
                println!("{} {}: its file isn't written: {why}", paint(RED, "✗"), plan.server.label);
                ok = false;
            }
            turns.insert(host.clone(), Turn { plan, due: now });
            continue;
        }
        if same && last.is_some_and(|t| now < t.due) {
            continue;
        }
        let done = update(k, &plan, config, every, dir);
        ok &= done.ok;
        let wait = u64::try_from(done.wait_until - trayward_core::os::now_ms() / 1000).unwrap_or(0);
        let due = (now + Duration::from_secs(plan.every)).max(Instant::now() + Duration::from_secs(wait));
        turns.insert(host.clone(), Turn { plan, due });
    }
    ok
}

const NO_SERVER: &str = "no server found. Give Trayward a token for one (Settings → GitLab and GitHub), log glab \
in to one (glab auth login), or list it in a settings file (the README says how)";

fn run(args: Args) -> Result<bool, String> {
    let config = settings(args.config)?;
    let every = Every { secs: args.every.unwrap_or(config.every), fixed: args.every.is_some() };
    let dir = trayward_core::extensions::dir().ok_or("Trayward's folder for extensions wasn't found")?;
    let glab_host = || config.find.then(|| find::glab_host(&config.glab)).flatten();
    let mut glab = glab_host();
    if args.once {
        let (known, _) = look(&config, glab.as_deref(), &dir);
        if known.is_empty() {
            return Err(NO_SERVER.into());
        }
        return Ok(round(&known, &mut HashMap::new(), &config, every, &dir));
    }
    println!("Writing into {}. Ctrl+C ends it.", dir.display());
    let mut turns = HashMap::new();
    let mut known: Option<Vec<Known>> = None;
    let (mut looked, mut asked_glab) = (Instant::now(), Instant::now());
    loop {
        if known.is_none() || looked.elapsed() >= FIND {
            if asked_glab.elapsed() >= FIND_GLAB {
                // A login that's locked just now isn't gone: the server stays, by its file.
                glab = glab_host();
                asked_glab = Instant::now();
            }
            let (now, over) = look(&config, glab.as_deref(), &dir);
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
        round(known.as_deref().unwrap_or_default(), &mut turns, &config, every, &dir);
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
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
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

    /// Switched off in Trayward, a server isn't asked: its card stays, with its options. Switched
    /// on, or with something else picked, it's asked at once, and then not before it's due.
    #[test]
    fn does_what_was_picked() {
        let dir = std::env::temp_dir().join(format!("trayward-ci-round-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let known = [Known { server: config::Server::new("gitlab.example.com"), logins: vec![config::Auth::Tool] }];
        // A program that isn't there: an update fails at once, and asks nobody.
        let config = Config { glab: vec!["trayward-no-such-program".into()], ..Config::default() };
        let every = Every { secs: 60, fixed: false };
        let id = output::id("gitlab.example.com");
        let pick = |text: &str| std::fs::write(trayward_core::extensions::options::path(&dir, &id), text).unwrap();
        let file = || std::fs::read_to_string(output::path(&dir, "gitlab.example.com")).unwrap();
        let mut turns = HashMap::new();
        let mut go = || round(&known, &mut turns, &config, every, &dir);
        pick(r#"{"on":false}"#);
        assert!(go());
        assert!(!file().contains("Not updated") && file().contains("\"options\""));
        pick(r#"{"on":true}"#);
        assert!(!go(), "asked, and failed");
        assert!(file().contains("Not updated"));
        assert!(go(), "not due yet");
        pick(r#"{"on":true,"options":{"every":"300"}}"#);
        assert!(!go(), "at once, as something was picked");
        assert!(file().contains("\"stale_after\": 900"));
        // Found again by its file.
        let kept = find::kept(&dir);
        assert_eq!(find::servers(&Config::default(), &[], None, &kept), known);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn says_an_update_in_a_line() {
        let project = gitlab::Project { path: "g/a".into(), pending: 1, running: 2 };
        let s =
            Status { projects: Some(vec![project.clone(), project]), runners: Some(Vec::new()), ..Status::default() };
        assert_eq!(summary(&s), "2 pending, 4 running · no runners this login may see");
    }
}
