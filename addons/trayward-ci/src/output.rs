//! The extension file (docs/extensions.md): a server's runners and pipelines as rows, and what
//! this program keeps in it for the next time (how long to wait after a rate limit, the last rows
//! that were right). Trayward ignores fields it doesn't know.

use crate::config::{Auth, Server, forge_name, forge_named};
use crate::status::{Failure, Job, MAX_RUNNERS, Project, Runner, RunnerState, Status};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use trayward_core::forge::Forge;
use trayward_core::{extensions, os, timefmt, transcripts};

/// Most runners and projects listed; the rest is counted. With the headings, the lines for "more"
/// and the two lines of a failed update it's the flyout's limit.
const RUNNERS: usize = 8;
const PROJECTS: usize = 5;
/// Most jobs in a runner's details: five lines each, and one for the rest.
const JOBS: usize = 3;
/// Rate limited again and again, it waits no longer than this, unless the server says longer.
const WAIT_MAX: u64 = 15 * 60;
/// And never longer than this, whatever the server says.
const WAIT_LIMIT: u64 = 24 * 3600;
/// The field this program keeps its own notes in.
const OWN: &str = "trayward_ci";

/// What's kept from one update to the next, in the file itself: so it holds with `--once` too.
#[derive(Clone, Debug, PartialEq)]
pub struct Notes {
    /// The server this file is for, and the logins found for it.
    pub forge: Forge,
    pub host: String,
    pub logins: Vec<Auth>,
    /// The rows of the last update that worked, and when it was (unix seconds).
    flyout: Vec<Value>,
    tooltip: Vec<Value>,
    at: i64,
    /// Rate limited: no request before this moment.
    pub wait_until: i64,
    /// How long the last wait was, in seconds: the next one is twice that.
    step: u64,
}

impl Default for Notes {
    fn default() -> Notes {
        Notes::read("")
    }
}

/// What a kind of server calls its things.
struct Words {
    pipelines: &'static str,
    /// One of them, over a job's.
    pipeline: &'static str,
    pending: &'static str,
    projects: &'static str,
    /// The first ones, of too many.
    first: &'static str,
}

fn words(forge: Forge) -> Words {
    match forge {
        Forge::GitLab => Words {
            pipelines: "Pipelines",
            pipeline: "Pipeline",
            pending: "pending",
            projects: "projects",
            first: "the first",
        },
        Forge::GitHub => Words {
            pipelines: "Workflow runs",
            pipeline: "Workflow",
            pending: "queued",
            projects: "repositories",
            first: "the latest",
        },
    }
}

/// What it calls those that don't run yet.
pub fn pending(forge: Forge) -> &'static str {
    words(forge).pending
}

impl Notes {
    /// The notes in the extension file `text`; none when it has none.
    pub fn read(text: &str) -> Notes {
        let v: Value = serde_json::from_str(text).unwrap_or_default();
        let own = &v[OWN];
        let rows = |key: &str| own[key].as_array().cloned().unwrap_or_default();
        // Files from before there was another kind don't say it.
        let forge = own["forge"].as_str().and_then(forge_named).unwrap_or(Forge::GitLab);
        let logins = own["logins"].as_array().into_iter().flatten().filter_map(|l| Auth::named(l.as_str()?, forge));
        Notes {
            forge,
            host: own["host"].as_str().unwrap_or_default().to_string(),
            logins: logins.collect(),
            flyout: rows("flyout"),
            tooltip: rows("tooltip"),
            at: own["at"].as_i64().unwrap_or(0),
            wait_until: own["wait_until"].as_i64().unwrap_or(0),
            step: own["step"].as_u64().unwrap_or(0).min(WAIT_MAX),
        }
    }

    /// Whether no request may be made at `now`. A moment further away than it ever waits is from a
    /// clock that was wrong, and forgotten.
    pub fn waits(&mut self, now: i64) -> bool {
        if u64::try_from(self.wait_until.saturating_sub(now)).is_ok_and(|wait| wait > WAIT_LIMIT) {
            self.wait_until = 0;
        }
        self.wait_until > now
    }

    /// Takes in an update's outcome and gives the file to write. `every`: seconds between updates.
    pub fn file(&mut self, server: &Server, outcome: &Result<Status, Failure>, every: u64, now: i64) -> Value {
        let mut problem = Vec::new();
        // With what the runners work on: not kept, it's of this moment only.
        let mut full = None;
        match outcome {
            Ok(status) => {
                let (mut flyout, tooltip) = rows(server.forge, status, now);
                // Nor when the next update is far off: by then it isn't true any more.
                full = status.rest.is_none().then(|| flyout.clone());
                for row in flyout.iter_mut().filter_map(Value::as_object_mut) {
                    row.remove("details");
                }
                (self.flyout, self.tooltip, self.at) = (flyout, tooltip, now);
                (self.wait_until, self.step) = (0, 0);
                if let Some(rest) = status.rest {
                    self.wait_until = now + i64::try_from(rest.clamp(every.min(WAIT_LIMIT), WAIT_LIMIT)).unwrap_or(0);
                    problem.push(json!({ "label": "Few requests left, next update", "type": "time",
                        "value": timefmt::rfc3339(self.wait_until), "state": "warn" }));
                }
            }
            Err(Failure::Limited(asked)) => {
                self.step = if self.step == 0 { every } else { self.step * 2 }.clamp(every.min(WAIT_MAX), WAIT_MAX);
                let wait = self.step.max(asked.unwrap_or(0)).clamp(every.min(WAIT_LIMIT), WAIT_LIMIT);
                self.wait_until = now + i64::try_from(wait).unwrap_or(0);
                problem.push(json!({ "label": "Rate limited, next try", "type": "time",
                    "value": timefmt::rfc3339(self.wait_until), "state": "warn" }));
            }
            Err(Failure::Other(why)) => {
                problem.push(json!({ "label": "Not updated", "type": "text", "value": why, "state": "bad" }));
            }
        }
        // The last ones that were right stay, with when that was.
        if !problem.is_empty() && self.at > 0 {
            problem.push(json!({ "label": "As of", "type": "time", "value": timefmt::rfc3339(self.at) }));
        }
        let tooltip: Vec<&Value> = problem.iter().chain(&self.tooltip).collect();
        let flyout: Vec<&Value> = problem.iter().chain(full.as_ref().unwrap_or(&self.flyout)).collect();
        // Out of date once three updates are missing, counted from when the next one is due.
        let wait = u64::try_from(self.wait_until - now).unwrap_or(0);
        self.whole(server, &flyout, &tooltip, Some(wait + 3 * every))
    }

    /// The file while the server's card is switched off: with the last rows, and nothing asked.
    pub fn resting(&self, server: &Server) -> Value {
        self.whole(server, &self.flyout.iter().collect::<Vec<_>>(), &self.tooltip.iter().collect::<Vec<_>>(), None)
    }

    fn whole(&self, server: &Server, flyout: &[&Value], tooltip: &[&Value], stale_after: Option<u64>) -> Value {
        let logins: Vec<&str> = self.logins.iter().map(|l| l.name(self.forge)).collect();
        let own = json!({
            "forge": forge_name(self.forge),
            "host": self.host,
            "logins": logins,
            "flyout": self.flyout,
            "tooltip": self.tooltip,
            "at": self.at,
            "wait_until": self.wait_until,
            "step": self.step,
        });
        let words = words(server.forge);
        json!({
            "version": extensions::VERSION,
            "id": id(server.forge, &server.host),
            "label": server.label,
            "description": format!("Runners and {} of {}, from trayward-ci", words.pipelines.to_lowercase(), server.host),
            "icon": forge_name(server.forge),
            "position": "after-changes",
            "tooltip": tooltip,
            "flyout": flyout,
            "stale_after": stale_after,
            OWN: own,
        })
    }
}

/// A short hash of `text`, the same on every system and in every version. Not the core's SHA-256: that
/// is OpenSSL's on Linux, whose version differs between distributions, and one program is for all of them.
fn short_hash(text: &str) -> String {
    format!("{:08x}", transcripts::fnv1a(text.bytes()) & 0xffff_ffff)
}

/// An extension's id for a host: `gitlab-gitlab-example-com`; a long one is cut, with a hash that
/// keeps it apart from another.
pub fn id(forge: Forge, host: &str) -> String {
    let id: String = format!("{}-{host}", forge_name(forge))
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    if id.len() <= extensions::MAX_NAME {
        return id;
    }
    let start: String = id.chars().take(extensions::MAX_NAME - 9).collect();
    format!("{start}-{}", short_hash(host))
}

/// `1 job`, `2 jobs`.
fn many(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// How a state is called, and its colour.
fn word_and_state(state: RunnerState) -> (&'static str, &'static str) {
    match state {
        RunnerState::Active => ("active", "busy"),
        RunnerState::Idle => ("idle", "ok"),
        RunnerState::Paused => ("paused", "off"),
        RunnerState::Offline => ("offline", "bad"),
        RunnerState::Never => ("never connected", "off"),
    }
}

fn counts(forge: Forge, label: &str, pending: u64, running: u64) -> Value {
    json!({ "label": label, "type": "counts", "value": [
        { "label": words(forge).pending, "value": pending, "state": "warn" },
        { "label": "running", "value": running, "state": "busy" },
    ] })
}

/// How many runners are in each state, those there are.
pub fn tally(runners: &[Runner]) -> Vec<(RunnerState, usize)> {
    use RunnerState::{Active, Idle, Never, Offline, Paused};
    let count = |s| runners.iter().filter(|r| r.state == s).count();
    [Active, Idle, Paused, Offline, Never].map(|s| (s, count(s))).into_iter().filter(|(_, n)| *n > 0).collect()
}

/// What a runner works on, for its row's tooltip: a job's name and project, its pipeline, when it was
/// queued and started, and how long it has been running.
fn details(forge: Forge, jobs: &[Job], now: i64) -> Vec<Value> {
    let line = |label: &str, value: String| json!({ "label": label, "type": "text", "value": value });
    // The time alone when it's today's.
    let clock = |at: i64| timefmt::local_time(at, timefmt::local_date(at) != timefmt::local_date(now));
    let mut out = Vec::new();
    for job in jobs.iter().take(JOBS) {
        out.push(json!({ "label": job.name, "type": "group", "value": short(&job.project) }));
        let pipeline: Vec<&str> = job.pipeline.iter().chain(&job.branch).map(String::as_str).collect();
        if !pipeline.is_empty() {
            out.push(line(words(forge).pipeline, pipeline.join(" · ")));
        }
        if let Some(queued) = job.queued {
            let waited = job.started.map(|s| format!(", waited {}", timefmt::elapsed(s - queued)));
            out.push(line("Queued", clock(queued) + &waited.unwrap_or_default()));
        }
        if let Some(started) = job.started {
            out.push(line("Started", clock(started)));
            let since = timefmt::rfc3339(started);
            out.push(json!({ "label": "Running for", "type": "elapsed", "value": since, "state": "busy" }));
        }
    }
    if jobs.len() > JOBS {
        out.push(line(&format!("+{} more", jobs.len() - JOBS), String::new()));
    }
    out
}

fn runner_row(forge: Forge, r: &Runner, now: i64) -> Value {
    let (word, state) = word_and_state(r.state);
    let mut row = json!({ "label": r.name, "type": "status", "value": word, "state": state });
    if !r.jobs.is_empty() {
        if r.state == RunnerState::Active {
            row["detail"] = many(r.jobs.len(), "job").into();
        }
        row["details"] = details(forge, &r.jobs, now).into();
    }
    // Since when it's gone; a time Trayward couldn't read would cost the whole file.
    let seen = r.seen.as_deref().and_then(timefmt::parse_rfc3339).filter(|_| r.state == RunnerState::Offline);
    if let Some(at) = seen {
        row["since"] = timefmt::rfc3339(at).into();
    }
    row
}

/// `text` with its first letter large.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn text(label: String) -> Value {
    json!({ "label": label, "type": "text", "value": "" })
}

/// A server's rows for the flyout and for the tooltip.
fn rows(forge: Forge, s: &Status, now: i64) -> (Vec<Value>, Vec<Value>) {
    let words = words(forge);
    let (mut flyout, mut tooltip) = (Vec::new(), Vec::new());
    if s.projects.is_none() && s.runners.is_none() {
        flyout.push(text(format!("Neither runners nor {} picked", words.pipelines.to_lowercase())));
    }
    if let Some(projects) = &s.projects {
        let sum = |f: fn(&Project) -> u64| projects.iter().map(f).sum::<u64>();
        let total = counts(forge, words.pipelines, sum(|p| p.pending), sum(|p| p.running));
        tooltip.push(total.clone());
        flyout.push(total);
    }
    if let Some(runners) = &s.runners {
        let title = if s.own_runners { "Your runners" } else { "Runners" };
        let tally = tally(runners);
        let states: Vec<String> = tally.iter().map(|(s, n)| format!("{n} {}", word_and_state(*s).0)).collect();
        let mut summary = match states.is_empty() {
            true if s.hidden_runners => "none visible".to_string(),
            true => "none".into(),
            false => states.join(" · "),
        };
        if s.more_runners {
            summary += &format!(" (of the first {MAX_RUNNERS})");
        }
        flyout.push(json!({ "label": title, "type": "group", "value": summary }));
        tooltip.push(json!({ "label": title, "type": "text", "value": summary }));
        flyout.extend(runners.iter().take(RUNNERS).map(|r| runner_row(forge, r, now)));
        if runners.len() > RUNNERS {
            flyout.push(text(format!("+{} more", runners.len() - RUNNERS)));
        }
    }
    if let Some(projects) = s.projects.as_ref().filter(|p| !p.is_empty() || s.first_projects.is_some()) {
        let title = if s.own_projects { format!("Your {}", words.projects) } else { capital(words.projects) };
        // Not all of them were asked about: said, not passed over.
        let note = s.first_projects.map(|n| format!("{} {n} only", words.first)).unwrap_or_default();
        flyout.push(json!({ "label": title, "type": "group", "value": note }));
        flyout.extend(projects.iter().take(PROJECTS).map(|p| counts(forge, &short(&p.path), p.pending, p.running)));
        if projects.len() > PROJECTS {
            flyout.push(text(format!("+{} more", projects.len() - PROJECTS)));
        }
    }
    (flyout, tooltip)
}

/// A project's path with its group: `…/sub/app` of a long one, as its end says which it is.
fn short(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        [_, .., group, name] => format!("…/{group}/{name}"),
        _ => path.to_string(),
    }
}

/// Where a server's file goes in Trayward's folder.
pub fn path(dir: &Path, forge: Forge, host: &str) -> PathBuf {
    dir.join(format!("trayward-ci-{}.json", id(forge, host)))
}

/// Writes the file whole: to a temporary name first, then renamed over the old one. First it's
/// read as Trayward will: a file it can't show isn't written.
pub fn write(path: &Path, file: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(file).map_err(|e| e.to_string())? + "\n";
    extensions::parse(&text, 0).map_err(|e| format!("Trayward couldn't read this: {e}"))?;
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(failed)?;
    }
    os::replace_file(path, &path.with_extension("tmp"), text.as_bytes()).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitlab::tests::server;

    const NOW: i64 = 1_798_000_000;

    fn runner(name: &str, state: RunnerState) -> Runner {
        Runner { name: name.into(), state, jobs: Vec::new(), seen: Some("2026-12-20T08:00:00Z".into()) }
    }

    fn job(name: &str) -> Job {
        Job {
            name: name.into(),
            project: "group/sub/web".into(),
            pipeline: Some("#1234".into()),
            branch: Some("main".into()),
            queued: Some(NOW - 317),
            started: Some(NOW - 245),
        }
    }

    fn full(runners: usize, projects: usize) -> Status {
        let project = |i| Project { path: format!("group/sub/p{i}"), pending: 1, running: 2 };
        Status {
            runners: Some((0..runners).map(|i| runner(&format!("r{i}"), RunnerState::Idle)).collect()),
            projects: Some((0..projects).map(project).collect()),
            first_projects: Some(1000),
            ..Status::default()
        }
    }

    /// The file as Trayward reads it.
    fn shown(file: &Value) -> extensions::Extension {
        extensions::parse(&file.to_string(), NOW).unwrap()
    }

    fn lines(rows: &[extensions::Row]) -> Vec<String> {
        rows.iter().map(|r| format!("{}: {}", r.label, r.text(NOW))).collect()
    }

    #[test]
    fn a_server_as_the_flyout_shows_it() {
        let status = Status {
            runners: Some(vec![
                Runner { jobs: vec![job("test"), job("lint")], ..runner("build-1", RunnerState::Active) },
                runner("build-2", RunnerState::Idle),
                runner("docker", RunnerState::Paused),
                runner("old", RunnerState::Offline),
                Runner { seen: Some("yesterday".into()), ..runner("odd", RunnerState::Offline) },
                runner("new", RunnerState::Never),
            ]),
            projects: Some(vec![
                Project { path: "group/web".into(), pending: 1, running: 2 },
                Project { path: "group/sub/app".into(), pending: 0, running: 1 },
            ]),
            ..Status::default()
        };
        let e = shown(&Notes::default().file(&server(""), &Ok(status), 60, NOW));
        assert_eq!((e.id.as_str(), e.stale_after), ("gitlab-gitlab-example-com", Some(180)));
        assert_eq!(
            (e.icon, e.position),
            (Some(trayward_core::forge::Forge::GitLab), extensions::Position::AfterChanges)
        );
        let ago = trayward_core::timefmt::ago(NOW - timefmt::parse_rfc3339("2026-12-20T08:00:00Z").unwrap());
        assert_eq!(
            lines(&e.flyout),
            [
                "Pipelines: 1 pending · 3 running".to_string(),
                "Runners: 1 active · 1 idle · 1 paused · 2 offline · 1 never connected".into(),
                "build-1: active · 2 jobs".into(),
                "build-2: idle".into(),
                "docker: paused".into(),
                format!("old: offline · {ago}"),
                "odd: offline".into(),
                "new: never connected".into(),
                "Projects: ".into(),
                "group/web: 1 pending · 2 running".into(),
                "…/sub/app: 0 pending · 1 running".into(),
            ]
        );
        assert_eq!(e.tooltip.len(), 2);
    }

    /// Pointed at, a runner says what it works on; a failed update later doesn't say it any more.
    #[test]
    fn a_runner_says_what_it_works_on() {
        let runs = |jobs: Vec<Job>| Status {
            runners: Some(vec![Runner { jobs, ..runner("build-1", RunnerState::Active) }]),
            ..Status::default()
        };
        let mut notes = Notes::default();
        let e = shown(&notes.file(&server(""), &Ok(runs(vec![job("test")])), 60, NOW));
        let clock = |at| timefmt::local_time(at, timefmt::local_date(at) != timefmt::local_date(NOW));
        assert_eq!(
            lines(&e.flyout[1].details),
            [
                "test: …/sub/web".to_string(),
                "Pipeline: #1234 · main".into(),
                format!("Queued: {}, waited 1m 12s", clock(NOW - 317)),
                format!("Started: {}", clock(NOW - 245)),
                "Running for: 4m 05s".into(),
            ]
        );
        let e = shown(&notes.file(&server(""), &Err(Failure::Other("gone".into())), 60, NOW));
        assert!(e.flyout.iter().any(|r| r.label == "build-1") && e.flyout.iter().all(|r| r.details.is_empty()));
        // Many at once, and one that says little.
        let e = shown(&notes.file(&server(""), &Ok(runs((0..9).map(|_| job("x")).collect())), 60, NOW));
        assert_eq!((e.flyout[1].details.len(), e.flyout[1].details[15].label.as_str()), (16, "+6 more"));
        let little = Job { name: "test".into(), ..Job::default() };
        let e = shown(&notes.file(&server(""), &Ok(runs(vec![little])), 60, NOW));
        assert_eq!(lines(&e.flyout[1].details), ["test: "]);
        let old = Job { queued: Some(NOW - 3 * 86_400), started: None, ..Job::default() };
        let queued = details(Forge::GitLab, &[old], NOW)[1]["value"].as_str().unwrap().to_string();
        assert!(queued.contains(&timefmt::weekday(NOW - 3 * 86_400)), "{queued}");
    }

    /// Switched off, the file is there with the last rows, for its card in the settings.
    #[test]
    fn a_server_that_rests_keeps_its_card() {
        let mut notes = Notes { host: "gitlab.example.com".into(), logins: vec![Auth::Tool], ..Notes::default() };
        let e = shown(&notes.resting(&server("")));
        assert_eq!((e.flyout.len(), e.stale_after), (0, None));
        notes.file(&server(""), &Ok(full(1, 0)), 60, NOW);
        let file = notes.resting(&server(""));
        assert_eq!((shown(&file).flyout.len(), Notes::read(&file.to_string())), (4, notes));
        let e = shown(&Notes::default().file(&server(""), &Ok(Status::default()), 60, NOW));
        assert_eq!(lines(&e.flyout), ["Neither runners nor pipelines picked: "]);
    }

    #[test]
    fn little_and_nothing_show_too() {
        let mut notes = Notes::default();
        let own = Status {
            runners: Some(Vec::new()),
            own_runners: true,
            hidden_runners: true,
            projects: Some(Vec::new()),
            own_projects: true,
            ..Status::default()
        };
        let e = shown(&notes.file(&server(""), &Ok(own), 60, NOW));
        assert_eq!(lines(&e.flyout), ["Pipelines: 0 pending · 0 running", "Your runners: none visible"]);
        let e =
            shown(&notes.file(&server(""), &Ok(Status { runners: Some(Vec::new()), ..Status::default() }), 60, NOW));
        assert_eq!(lines(&e.flyout), ["Runners: none"]);
    }

    #[test]
    fn github_is_shown_in_its_own_words() {
        let github = Server::new(Forge::GitHub, "github.com");
        let ran = Job { pipeline: Some("CI #12".into()), project: "me/app".into(), ..job("test") };
        let status = Status {
            runners: Some(vec![Runner { jobs: vec![ran], ..runner("build", RunnerState::Active) }]),
            projects: Some(vec![Project { path: "me/app".into(), pending: 1, running: 2 }]),
            first_projects: Some(20),
            ..Status::default()
        };
        let mut notes = Notes { forge: Forge::GitHub, logins: vec![Auth::Tool], ..Notes::default() };
        let file = notes.file(&github, &Ok(status.clone()), 60, NOW);
        assert_eq!(Notes::read(&file.to_string()), notes);
        let e = shown(&file);
        assert_eq!((e.id.as_str(), e.icon), ("github-github-com", Some(Forge::GitHub)));
        assert_eq!(
            lines(&e.flyout),
            [
                "Workflow runs: 1 queued · 2 running",
                "Runners: 1 active",
                "build: active · 1 job",
                "Repositories: the latest 20 only",
                "me/app: 1 queued · 2 running",
            ]
        );
        assert_eq!(lines(&e.flyout[2].details)[1], "Workflow: CI #12 · main");
        // Few requests are left: that's said, and nothing that won't be true for long.
        let e = shown(&notes.file(&github, &Ok(Status { rest: Some(1800), ..status }), 60, NOW));
        assert_eq!(lines(&e.flyout)[0], "Few requests left, next update: in 30m");
        assert_eq!((e.flyout[1].label.as_str(), e.flyout[2].label.as_str()), ("As of", "Workflow runs"));
        assert!(e.flyout.iter().all(|r| r.details.is_empty()) && notes.waits(NOW + 1799) && !notes.waits(NOW + 1800));
        assert_eq!(e.stale_after, Some(1800 + 180));
    }

    /// As much as there can be, after a failed update too: within what Trayward takes.
    #[test]
    fn the_longest_file_fits() {
        let mut notes = Notes::default();
        let mut status = full(100, 100);
        for r in status.runners.iter_mut().flatten() {
            r.jobs = (0..100).map(|_| job(&"long name ".repeat(10))).collect();
        }
        let file = notes.file(&server(""), &Ok(status), 60, NOW);
        let size = serde_json::to_string_pretty(&file).unwrap().len();
        assert!(size < 48 * 1024 && size < extensions::MAX_BYTES as usize, "{size}");
        let e = shown(&file);
        assert_eq!(e.flyout.len(), 18);
        assert!(
            lines(&e.flyout).contains(&"+92 more: ".to_string())
                && lines(&e.flyout).contains(&"+95 more: ".to_string())
        );
        let e = shown(&notes.file(&server(""), &Err(Failure::Limited(None)), 60, NOW));
        assert_eq!(e.flyout.len(), extensions::MAX_FLYOUT_ROWS);
    }

    #[test]
    fn a_failed_update_keeps_the_last_rows_and_says_why() {
        let mut notes = Notes::default();
        let e = shown(&notes.file(&server(""), &Err(Failure::Other("no such host".into())), 60, NOW));
        assert_eq!(lines(&e.flyout), ["Not updated: no such host"]);
        notes.file(&server(""), &Ok(full(1, 0)), 60, NOW - 300);
        let e = shown(&notes.file(&server(""), &Err(Failure::Other("no such host".into())), 60, NOW));
        assert_eq!(
            lines(&e.flyout)[..3],
            ["Not updated: no such host", "As of: 5m ago", "Pipelines: 0 pending · 0 running"]
        );
        assert_eq!(e.flyout[0].state, extensions::State::Bad);
        // It works again: nothing of that is left.
        let e = shown(&notes.file(&server(""), &Ok(full(1, 0)), 60, NOW));
        assert_eq!(e.flyout[0].label, "Pipelines");
    }

    /// Twice as long each time, at least what the server asks for, and kept in the file.
    #[test]
    fn a_rate_limit_is_waited_out() {
        let s = server("");
        let mut notes = Notes::default();
        let mut waits = Vec::new();
        for _ in 0..6 {
            let file = notes.file(&s, &Err(Failure::Limited(None)), 60, NOW);
            waits.push(notes.wait_until - NOW);
            assert_eq!(shown(&file).stale_after, Some(notes.wait_until - NOW + 180));
            // Read back from the file, as after a restart or with --once.
            assert_eq!(Notes::read(&file.to_string()), notes);
        }
        assert_eq!(waits, [60, 120, 240, 480, 900, 900]);
        let limited = |asked, every| {
            let mut notes = Notes::default();
            let file = notes.file(&s, &Err(Failure::Limited(Some(asked))), every, NOW);
            (notes.wait_until - NOW, lines(&shown(&file).flyout).remove(0))
        };
        assert_eq!(limited(7200, 60), (7200, "Rate limited, next try: in 2h 00m".into()));
        assert_eq!(limited(5, 60).0, 60);
        assert_eq!(limited(u64::MAX, 60).0, 24 * 3600);
        // Updates are rarer than the longest wait of its own: not sooner than they are.
        assert_eq!(limited(5, 3600).0, 3600);
        notes.file(&s, &Ok(full(1, 1)), 60, NOW);
        assert_eq!((notes.wait_until, notes.step), (0, 0));
    }

    #[test]
    fn a_wait_from_a_wrong_clock_is_forgotten() {
        let mut notes = Notes { wait_until: NOW + 60, ..Notes::default() };
        assert!(notes.waits(NOW) && !notes.waits(NOW + 60));
        notes.wait_until = NOW + 400 * 24 * 3600;
        assert!(!notes.waits(NOW));
        assert_eq!(notes.wait_until, 0);
    }

    #[test]
    fn what_was_left_out_is_said() {
        let runners = vec![runner("a", RunnerState::Idle)];
        let s = Status { runners: Some(runners), more_runners: true, ..Status::default() };
        assert_eq!(rows(Forge::GitLab, &s, NOW).0[0]["value"], "1 idle (of the first 100)");
        let s = Status { projects: Some(Vec::new()), first_projects: Some(200), ..Status::default() };
        assert_eq!(rows(Forge::GitLab, &s, NOW).0[1]["value"], "the first 200 only");
    }

    #[test]
    fn notes_from_a_file_that_is_not_one() {
        assert_eq!(Notes::read(""), Notes::default());
        assert_eq!(Notes::read(r#"{"trayward_ci":{"step":"x","at":null,"flyout":5}}"#), Notes::default());
    }

    #[test]
    fn long_hosts_have_ids_of_their_own() {
        assert_eq!(id(Forge::GitLab, "git.example.com:8443"), "gitlab-git-example-com-8443");
        let long = |end: &str| id(Forge::GitLab, &format!("{}.{end}", "a-long-name-of-a-server".repeat(3)));
        assert_ne!(long("one"), long("two"));
        assert!(long("one").len() <= extensions::MAX_NAME);
        // Never another one for a host: its file and the user's picks are found by it
        // cspell:disable-next-line
        assert_eq!(long("one"), "gitlab-a-long-name-of-a-servera-5fb196f1");
    }

    #[test]
    fn writes_only_what_trayward_reads() {
        let dir = std::env::temp_dir().join(format!("trayward-ci-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = path(&dir.join("extensions"), Forge::GitLab, "gitlab.example.com");
        let v = Notes::default().file(&server(""), &Ok(full(2, 2)), 60, NOW);
        write(&file, &v).unwrap();
        write(&file, &v).unwrap();
        assert_eq!(Notes::read(&std::fs::read_to_string(&file).unwrap()).at, NOW);
        assert_eq!(std::fs::read_dir(dir.join("extensions")).unwrap().count(), 1, "no temporary file is left");
        assert!(write(&file, &json!({ "version": 1 })).unwrap_err().contains("couldn't read"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
