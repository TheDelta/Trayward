//! trayward-ci: GitLab's CI runners and pipelines in Trayward's flyout. It asks each server in
//! its settings with `glab` and writes one extension file per server, which Trayward reads
//! (docs/extensions.md). Trayward neither starts it nor knows of it.

mod config;
mod gitlab;
mod output;

use config::{Config, Server};
use gitlab::{Failure, Glab, RunnerState, Status};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const HELP: &str = "trayward-ci: GitLab's CI runners and pipelines in Trayward's flyout

  trayward-ci                  keep them up to date, every 60 seconds unless the settings say otherwise
  trayward-ci --once           one update, then end (for a scheduler)
  trayward-ci --every <s>      seconds between updates, 30 or more
  trayward-ci --config <file>  other settings than the usual ones
  trayward-ci --version        its version

In Trayward: Settings → Extensions → Your custom extensions on, then switch on the server's card.";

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

/// The settings, or what's wrong and what to do about it.
fn settings(path: Option<PathBuf>) -> Result<Config, String> {
    let path = path.or_else(config::path).ok_or("no folder for the settings")?;
    let text = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!(
                "no settings yet. Create {} like this:\n\n{}",
                path.display(),
                include_str!("../config.example.json")
            )
        } else {
            format!("{}: {e}", path.display())
        }
    })?;
    config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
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

/// One update of one server: asks, writes its file, says what came of it. False when it failed.
fn update(server: &Server, dir: &Path, every: u64) -> bool {
    let start = Instant::now();
    let path = output::path(dir, &server.host);
    let mut notes = output::Notes::read(&std::fs::read_to_string(&path).unwrap_or_default());
    let now = trayward_core::os::now_ms() / 1000;
    let time = trayward_core::timefmt::local_time(now, false);
    let time = paint(DIM, &time);
    // A rate limit holds after a restart too, and with --once.
    if notes.wait_until > now {
        let left = trayward_core::timefmt::duration(notes.wait_until - now);
        println!("{time} {} {}: rate limited, next try in {left}", paint(YELLOW, "…"), server.label);
        return true;
    }
    let outcome = Glab::new(server).and_then(|mut glab| gitlab::status(server, &mut glab));
    let now = trayward_core::os::now_ms() / 1000;
    let written = output::write(&path, &notes.file(server, &outcome, every, now));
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
    written.is_ok() && !matches!(outcome, Err(Failure::Other(_)))
}

fn run(args: Args) -> Result<bool, String> {
    let config = settings(args.config)?;
    let every = args.every.unwrap_or(config.every);
    let dir = trayward_core::extensions::dir().ok_or("Trayward's folder for extensions wasn't found")?;
    if !args.once {
        println!("{} server(s), every {every} s, into {}. Ctrl+C ends it.", config.servers.len(), dir.display());
    }
    loop {
        let start = Instant::now();
        let failed = config.servers.iter().filter(|s| !update(s, &dir, every)).count();
        if args.once {
            return Ok(failed == 0);
        }
        std::thread::sleep(Duration::from_secs(every).saturating_sub(start.elapsed()));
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
    fn missing_settings_say_what_to_write_where() {
        let gone = std::env::temp_dir().join("trayward-ci-no-such-file.json");
        let e = settings(Some(gone)).unwrap_err();
        assert!(e.contains("trayward-ci-no-such-file.json") && e.contains("gitlab.example.com"));
    }

    #[test]
    fn says_an_update_in_a_line() {
        let project = gitlab::Project { path: "g/a".into(), pending: 1, running: 2 };
        let s =
            Status { projects: Some(vec![project.clone(), project]), runners: Some(Vec::new()), ..Status::default() };
        assert_eq!(summary(&s), "2 pending, 4 running · no runners this login may see");
    }
}
