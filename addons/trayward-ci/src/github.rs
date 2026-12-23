//! What GitHub says about self-hosted runners and workflow runs, asked with `gh api`: the user's
//! repositories, then the runs of each that was pushed to lately, and the runners of the
//! repositories and organizations the login administers. Only GET requests: nothing is changed.
//!
//! GitHub counts requests, all of a user's together, and has none for everything at once. So each
//! is asked with the ETag of its last answer (one that didn't change isn't counted), those without
//! runners are asked for them rarely, and a part of the hour's requests is left to the user's
//! other programs.

use crate::config::{Pipelines, Runners, Server, valid_project};
use crate::status::{Failure, Job, MAX_RUNNERS, Project, Runner, RunnerState, Status, order, other, sort};
use crate::tool::{Answer, Tool};
use serde_json::Value;
use std::collections::HashMap;

/// Repositories whose runs are asked for: those pushed to in this time, at most so many.
const RECENT: i64 = 7 * 86_400;
pub const REPOS: usize = 20;
/// Repositories that are asked for runners.
const RUNNER_REPOS: usize = 30;
/// Those that had none, or whose runners the login may not see, are asked again after this many seconds.
const AGAIN: i64 = 15 * 60;
/// Runs whose jobs are asked for, to say what the runners work on.
const RUNS: usize = 10;
/// An answer that wasn't asked for again in this time is forgotten.
const FORGET: i64 = 3600;
/// Requests at the same time. Each is a program that takes most of a second to start; GitHub takes a
/// hundred at once.
const AT_ONCE: usize = 4;
/// Limited without a word on how long: GitHub's documentation says a minute at least.
const LIMITED: u64 = 60;

// What's kept of each answer (jq, which gh has built in). No quotes: they'd have to survive
// another program's command line.
const REPO: &str = "[.[] | {full_name, pushed_at, archived, disabled, owner: .owner.login, type: .owner.type, \
                    admin: .permissions.admin}]";
/// Only a run or a job that ended has a conclusion.
const RUN: &str = "[.workflow_runs[] | select(.conclusion == null) | {id, name, run_number, status, head_branch}]";
const RUNNER: &str = "{total_count, runners: [.runners[] | {id, name, status, busy}]}";
const JOB: &str = "[.jobs[] | select(.conclusion == null) | {name, status, runner_id, runner_name, created_at, \
                   started_at}]";

/// Asks the server: takes a path, what to keep of the answer, and the ETag of the last one.
pub trait Get: Sync {
    fn get(&self, path: &str, keep: &str, etag: Option<&str>) -> Result<Answer, Failure>;
}

impl Get for Tool<'_> {
    fn get(&self, path: &str, keep: &str, etag: Option<&str>) -> Result<Answer, Failure> {
        let etag = etag.map(|e| format!("If-None-Match: {e}"));
        let mut args = vec![path, "--jq", keep];
        args.extend(etag.iter().flat_map(|e| ["-H", e]));
        self.api(&args)
    }
}

/// What's known from the updates before; it's of one login.
#[derive(Debug, Default)]
pub struct Memory {
    answers: HashMap<String, Kept>,
    /// By the path of their runners.
    scopes: HashMap<String, Checked>,
}

#[derive(Debug)]
struct Kept {
    etag: String,
    body: Value,
    used: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Has {
    Runners,
    None,
    /// The login may not see them.
    Hidden,
}

#[derive(Debug)]
struct Checked {
    at: i64,
    has: Has,
}

/// An answer's body; the inner error when this login may not see it.
type Asked = Result<Result<Value, String>, Failure>;

struct Client<'a, G> {
    get: &'a G,
    memory: &'a mut Memory,
    now: i64,
    /// Few requests are left until this many seconds from now.
    rest: Option<u64>,
}

impl<G: Get> Client<'_, G> {
    /// What's at `path`; the inner error when this login may not see it.
    fn ask(&mut self, path: &str, keep: &str) -> Result<Result<Value, String>, Failure> {
        self.ask_all(&[path.to_string()], keep)?.pop().unwrap_or_else(|| Err(other("no answer")))
    }

    /// [`Client::ask`] for each of `paths`, a few at a time. A rate limit ends it: no more are asked.
    fn ask_all(&mut self, paths: &[String], keep: &str) -> Result<Vec<Asked>, Failure> {
        let mut out = Vec::new();
        for some in paths.chunks(AT_ONCE) {
            let etag = |path: &String| self.memory.answers.get(path).map(|k| k.etag.clone());
            let some: Vec<(&String, Option<String>)> = some.iter().map(|p| (p, etag(p))).collect();
            let get = self.get;
            let answers: Vec<Result<Answer, Failure>> = std::thread::scope(|threads| {
                let running: Vec<_> = some
                    .iter()
                    .map(|(path, etag)| threads.spawn(move || get.get(path, keep, etag.as_deref())))
                    .collect();
                running.into_iter().map(|t| t.join().unwrap_or_else(|_| Err(other("no answer")))).collect()
            });
            for ((path, _), answer) in some.into_iter().zip(answers) {
                match answer.and_then(|a| self.read(path, a)) {
                    Err(limited @ Failure::Limited(_)) => return Err(limited),
                    asked => out.push(asked),
                }
            }
        }
        Ok(out)
    }

    /// What `answer` says, and what's kept of it for the next time.
    fn read(&mut self, path: &str, answer: Answer) -> Asked {
        let until = answer.number("X-RateLimit-Reset").and_then(|at| u64::try_from(at.saturating_sub(self.now)).ok());
        if let (Some(limit), Some(left)) = (answer.number("X-RateLimit-Limit"), answer.number("X-RateLimit-Remaining"))
        {
            // The last tenth is left to the user's other programs.
            self.rest = until.filter(|secs| *secs > 0 && left < limit / 10);
        }
        let message = answer.body["message"].as_str();
        match answer.status {
            304 => {
                let kept = self.memory.answers.get_mut(path).ok_or_else(|| answer.failure(None))?;
                kept.used = self.now;
                Ok(Ok(kept.body.clone()))
            }
            200..=299 => {
                if let Some(etag) = answer.header("ETag").filter(|e| !e.is_empty()) {
                    let kept = Kept { etag: etag.to_string(), body: answer.body.clone(), used: self.now };
                    self.memory.answers.insert(path.to_string(), kept);
                }
                Ok(Ok(answer.body))
            }
            403 | 429 => {
                let asked = answer.number("Retry-After").and_then(|s| u64::try_from(s).ok());
                let none_left = answer.number("X-RateLimit-Remaining") == Some(0);
                let limited = message.is_some_and(|m| m.to_ascii_lowercase().contains("rate limit"));
                if asked.is_some() || none_left || limited || answer.status == 429 {
                    return Err(Failure::Limited(asked.or(until.filter(|_| none_left)).or(Some(LIMITED))));
                }
                Ok(Err(format!("403: {}", message.unwrap_or("no reason given"))))
            }
            404 => Ok(Err(format!("404: {}", message.unwrap_or("not found")))),
            _ => Err(answer.failure(message)),
        }
    }
}

struct Repo {
    path: String,
    owner: String,
    of_organization: bool,
    admin: bool,
    pushed: i64,
}

impl Repo {
    /// None for one that can't have runs, or whose name isn't one: it goes back into a path.
    fn read(r: &Value) -> Option<Repo> {
        let text = |key: &str| r[key].as_str();
        let is = |key: &str| r[key].as_bool() == Some(true);
        let path = text("full_name").filter(|p| valid_repo(p))?.to_string();
        let owner = path.split_once('/')?.0.to_string();
        (!is("archived") && !is("disabled")).then(|| Repo {
            path,
            owner,
            of_organization: text("type") == Some("Organization"),
            admin: is("admin"),
            pushed: text("pushed_at").and_then(trayward_core::timefmt::parse_rfc3339).unwrap_or(0),
        })
    }
}

/// `owner/repository`, safe inside a path.
pub fn valid_repo(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    valid_project(path) && parts.len() == 2 && parts.iter().all(|p| !p.is_empty() && !p.chars().all(|c| c == '.'))
}

/// A workflow run that hasn't ended.
struct Run {
    repo: String,
    id: u64,
    title: String,
    branch: Option<String>,
    running: bool,
}

/// Where runners are: an organization or a repository. Their ids are only unique in there.
#[derive(Clone, Debug, PartialEq)]
enum Scope {
    Organization(String),
    Repo(String),
}

impl Scope {
    fn path(&self) -> String {
        let of = match self {
            Scope::Organization(name) => format!("orgs/{name}"),
            Scope::Repo(path) => format!("repos/{path}"),
        };
        format!("{of}/actions/runners?per_page={MAX_RUNNERS}")
    }

    /// Whether its runners may run `repo`'s jobs.
    fn serves(&self, repo: &str) -> bool {
        match self {
            Scope::Organization(name) => {
                repo.split_once('/').is_some_and(|(owner, _)| owner.eq_ignore_ascii_case(name))
            }
            Scope::Repo(path) => path == repo,
        }
    }

    fn name(&self) -> &str {
        match self {
            Scope::Organization(name) | Scope::Repo(name) => name,
        }
    }
}

struct Found {
    scope: Scope,
    id: u64,
    runner: Runner,
}

/// The server as it is at `now` (unix seconds).
pub fn status(server: &Server, memory: &mut Memory, now: i64, get: &impl Get) -> Result<Status, Failure> {
    let mut client = Client { get, memory, now, rest: None };
    let mut out = Status::default();
    let repos = if server.runners != Runners::None || matches!(server.pipelines, Pipelines::Auto | Pipelines::Mine) {
        // The last pushed first: all that count here are among a hundred.
        let list = client.ask("user/repos?sort=pushed&per_page=100", REPO)?.map_err(other)?;
        let list = list.as_array().ok_or_else(|| other("the repositories can't be read"))?;
        list.iter().filter_map(Repo::read).collect()
    } else {
        Vec::new()
    };
    let recent = |r: &&Repo| r.pushed >= now - RECENT;
    let paths = |list: Vec<&Repo>| list.into_iter().map(|r| r.path.clone()).collect::<Vec<_>>();
    let asked = match &server.pipelines {
        Pipelines::None => None,
        Pipelines::Projects(list) => Some(list.clone()),
        Pipelines::Mine => {
            out.own_projects = true;
            // Only its owner administers a person's repository.
            Some(paths(repos.iter().filter(|r| r.admin && !r.of_organization).filter(recent).collect()))
        }
        _ => Some(paths(repos.iter().filter(recent).collect())),
    };
    let mut runs = Vec::new();
    if let Some(asked) = asked {
        out.first_projects = (asked.len() > REPOS).then_some(REPOS);
        let (projects, found) = runs_of(&asked, &mut client)?;
        (out.projects, runs) = (Some(projects), found);
    }
    if server.runners != Runners::None {
        let mut found = runners_of(&repos, &mut out, &mut client)?;
        give_jobs(&mut found, &runs, &mut client)?;
        out.runners = Some(named_apart(found));
    }
    out.rest = client.rest;
    memory.answers.retain(|_, k| now - k.used < FORGET);
    Ok(out)
}

/// The runs of each of `repos` that haven't ended, counted and one by one.
fn runs_of(repos: &[String], client: &mut Client<impl Get>) -> Result<(Vec<Project>, Vec<Run>), Failure> {
    let (mut projects, mut runs) = (Vec::new(), Vec::new());
    let (mut seen, mut refused) = (false, None);
    let repos: Vec<&String> = repos.iter().take(REPOS).collect();
    let path = |repo: &&String| format!("repos/{repo}/actions/runs?per_page=100&exclude_pull_requests=true");
    let answers = client.ask_all(&repos.iter().map(path).collect::<Vec<_>>(), RUN)?;
    for (repo, answer) in repos.into_iter().zip(answers) {
        let list = match answer? {
            Ok(list) => list,
            Err(why) => {
                refused.get_or_insert(format!("{repo}: {why}"));
                continue;
            }
        };
        seen = true;
        let list = list.as_array().map(Vec::as_slice).unwrap_or_default();
        let found: Vec<Run> = list.iter().filter_map(|r| run(repo, r)).collect();
        let running = found.iter().filter(|r| r.running).count() as u64;
        if !found.is_empty() {
            projects.push(Project { path: repo.clone(), pending: found.len() as u64 - running, running });
        }
        runs.extend(found);
    }
    // One of them may have gone; all of them, and it's the login.
    if let Some(why) = refused.filter(|_| !seen) {
        return Err(other(why));
    }
    sort(&mut projects);
    Ok((projects, runs))
}

fn run(repo: &str, r: &Value) -> Option<Run> {
    // It waits for a runner, for others of its group, or for someone's approval.
    let running = match r["status"].as_str()? {
        "in_progress" => true,
        "queued" | "requested" | "waiting" | "pending" => false,
        _ => return None,
    };
    let name = r["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Run");
    let number = r["run_number"].as_u64().map(|n| format!(" #{n}")).unwrap_or_default();
    Some(Run {
        repo: repo.to_string(),
        id: r["id"].as_u64()?,
        title: format!("{name}{number}"),
        branch: r["head_branch"].as_str().filter(|b| !b.is_empty()).map(String::from),
        running,
    })
}

/// The runners of the organizations `repos` are in, and of the repositories the user administers.
fn runners_of(repos: &[Repo], out: &mut Status, client: &mut Client<impl Get>) -> Result<Vec<Found>, Failure> {
    let mut scopes: Vec<Scope> = Vec::new();
    for r in repos.iter().filter(|r| r.of_organization) {
        let scope = Scope::Organization(r.owner.clone());
        if !scopes.contains(&scope) {
            scopes.push(scope);
        }
    }
    scopes.extend(repos.iter().filter(|r| r.admin).take(RUNNER_REPOS).map(|r| Scope::Repo(r.path.clone())));
    let mut hidden = false;
    let mut due = Vec::new();
    for scope in scopes {
        let last = client.memory.scopes.get(&scope.path());
        match last.filter(|c| c.has != Has::Runners && (0..AGAIN).contains(&(client.now - c.at))) {
            Some(checked) => hidden |= checked.has == Has::Hidden,
            None => due.push(scope),
        }
    }
    let answers = client.ask_all(&due.iter().map(Scope::path).collect::<Vec<_>>(), RUNNER)?;
    let mut found = Vec::new();
    for (scope, answer) in due.into_iter().zip(answers) {
        let now = match answer? {
            Err(_) => Has::Hidden,
            Ok(answer) => {
                let list = answer["runners"].as_array().map(Vec::as_slice).unwrap_or_default();
                out.more_runners |= answer["total_count"].as_u64().is_some_and(|n| n > list.len() as u64);
                found
                    .extend(list.iter().filter_map(|r| {
                        Some(Found { scope: scope.clone(), id: r["id"].as_u64()?, runner: runner(r) })
                    }));
                if list.is_empty() { Has::None } else { Has::Runners }
            }
        };
        client.memory.scopes.insert(scope.path(), Checked { at: client.now, has: now });
        hidden |= now == Has::Hidden;
    }
    out.hidden_runners = hidden;
    Ok(found)
}

fn runner(r: &Value) -> Runner {
    let state = match r["status"].as_str() {
        Some("offline") => RunnerState::Offline,
        _ if r["busy"].as_bool() == Some(true) => RunnerState::Active,
        _ => RunnerState::Idle,
    };
    let name = r["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).unwrap_or("a runner");
    Runner { name: name.to_string(), state, jobs: Vec::new(), seen: None }
}

/// Gives the runners the jobs they run, as far as those are of `runs`. Only more about what's known
/// already, so none when the server won't say; but a rate limit counts.
fn give_jobs(found: &mut [Found], runs: &[Run], client: &mut Client<impl Get>) -> Result<(), Failure> {
    let busy: Vec<Scope> =
        found.iter().filter(|f| f.runner.state == RunnerState::Active).map(|f| f.scope.clone()).collect();
    let served = |r: &&Run| r.running && busy.iter().any(|scope| scope.serves(&r.repo));
    let runs: Vec<&Run> = runs.iter().filter(served).take(RUNS).collect();
    let path = |run: &&Run| format!("repos/{}/actions/runs/{}/jobs?per_page=100", run.repo, run.id);
    let answers = client.ask_all(&runs.iter().map(path).collect::<Vec<_>>(), JOB)?;
    for (run, answer) in runs.into_iter().zip(answers) {
        let Ok(Ok(list)) = answer else { continue };
        for j in list.as_array().into_iter().flatten().filter(|j| j["status"].as_str() == Some("in_progress")) {
            let time = |key: &str| j[key].as_str().and_then(trayward_core::timefmt::parse_rfc3339);
            // GitHub's own runners have ids and names too.
            let on = found.iter_mut().find(|f| {
                j["runner_id"].as_u64() == Some(f.id)
                    && j["runner_name"].as_str().map(str::trim) == Some(f.runner.name.as_str())
                    && f.scope.serves(&run.repo)
            });
            if let Some(f) = on {
                f.runner.jobs.push(Job {
                    name: j["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or("a job").to_string(),
                    project: run.repo.clone(),
                    pipeline: Some(run.title.clone()),
                    branch: run.branch.clone(),
                    queued: time("created_at"),
                    started: time("started_at"),
                });
            }
        }
    }
    Ok(())
}

/// The runners in their order; those of one name say where they are.
fn named_apart(found: Vec<Found>) -> Vec<Runner> {
    let mut names: HashMap<String, usize> = HashMap::new();
    for f in &found {
        *names.entry(f.runner.name.clone()).or_default() += 1;
    }
    let apart = |mut f: Found| {
        if names.get(&f.runner.name).is_some_and(|n| *n > 1) {
            f.runner.name = format!("{} ({})", f.runner.name, f.scope.name());
        }
        f.runner
    };
    let mut list: Vec<Runner> = found.into_iter().map(apart).collect();
    list.sort_by(order);
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_798_000_000;
    const LEFT: &str = "X-RateLimit-Limit: 5000\nX-RateLimit-Remaining: 4000\nX-RateLimit-Reset: 1798001000\n";

    /// Answers by path (its start, up to `?`), and what was asked: a path, with `*` when it had an ETag.
    #[derive(Default)]
    struct Fake {
        answers: HashMap<String, (u16, String, Value)>,
        asked: Vec<String>,
        log: std::sync::Mutex<Vec<String>>,
    }

    impl Fake {
        fn put(&mut self, path: &str, body: Value) -> &mut Fake {
            self.set(path, 200, LEFT, body)
        }

        fn set(&mut self, path: &str, status: u16, head: &str, body: Value) -> &mut Fake {
            self.answers.insert(path.to_string(), (status, head.to_string(), body));
            self
        }

        fn now(&mut self, server: &Server, memory: &mut Memory, now: i64) -> Result<Status, Failure> {
            let s = status(server, memory, now, self);
            // Some of them at the same time: in no order.
            self.asked = std::mem::take(&mut *self.log.lock().unwrap());
            self.asked.sort();
            s
        }
    }

    impl Get for Fake {
        fn get(&self, path: &str, keep: &str, etag: Option<&str>) -> Result<Answer, Failure> {
            assert!(!keep.contains(['"', '\'']), "{keep}");
            let start = path.split('?').next().unwrap();
            self.log.lock().unwrap().push(format!("{start}{}", if etag.is_some() { "*" } else { "" }));
            let missing = (404, LEFT.to_string(), json!({ "message": "Not Found" }));
            let (status, head, body) = self.answers.get(start).cloned().unwrap_or(missing);
            let tag = format!("W/\"{}\"", body.to_string().len());
            // Not changed: the headers alone, as GitHub does it.
            let (status, body) =
                if status == 200 && etag == Some(&tag) { (304, String::new()) } else { (status, body.to_string()) };
            Answer::read(&format!("HTTP/2.0 {status} X\n{head}ETag: {tag}\n\n{body}"), "gh: HTTP")
        }
    }

    fn server(rest: &str) -> Server {
        let text = format!(r#"{{"servers":[{{"forge":"github","host":"github.com"{rest}}}]}}"#);
        crate::config::parse(&text).unwrap().servers.remove(0)
    }

    fn repo(path: &str, days: i64, kind: &str, admin: bool) -> Value {
        let pushed = trayward_core::timefmt::rfc3339(NOW - days * 86_400);
        json!({ "full_name": path, "pushed_at": pushed, "archived": false, "disabled": false,
            "owner": path.split('/').next(), "type": kind, "admin": admin })
    }

    fn run_json(id: u64, status: &str) -> Value {
        json!({ "id": id, "name": "CI", "run_number": id + 100, "status": status, "head_branch": "main" })
    }

    fn runner_json(id: u64, name: &str, status: &str, busy: bool) -> Value {
        json!({ "id": id, "name": name, "status": status, "busy": busy })
    }

    fn runners(list: &[Value]) -> Value {
        json!({ "total_count": list.len(), "runners": list })
    }

    /// Two repositories of the user's, an organization's, and one that sleeps.
    fn some() -> Fake {
        let mut fake = Fake::default();
        let list = [
            repo("me/app", 0, "User", true),
            repo("acme/web", 1, "Organization", false),
            repo("friend/lib", 2, "User", false),
            repo("me/old", 30, "User", true),
        ];
        fake.put("user/repos", list.into())
            .put(
                "repos/me/app/actions/runs",
                json!([run_json(1, "in_progress"), run_json(2, "queued"), run_json(3, "waiting")]),
            )
            .put("repos/acme/web/actions/runs", json!([run_json(4, "in_progress"), run_json(5, "new-state")]))
            .put("repos/friend/lib/actions/runs", json!([]))
            .put("orgs/acme/actions/runners", runners(&[runner_json(7, "build", "online", true)]))
            .put("repos/me/app/actions/runners", runners(&[]))
            .put(
                "repos/me/old/actions/runners",
                runners(&[
                    runner_json(7, "build", "offline", false),
                    runner_json(8, "Attic", "online", false),
                    runner_json(9, "gone", "offline", true),
                ]),
            );
        fake
    }

    #[test]
    fn shows_what_runs_and_on_what() {
        let mut fake = some();
        let job = |id: u64, name: &str, status: &str| {
            json!({ "name": "test", "status": status, "runner_id": id, "runner_name": name,
                "created_at": "2026-12-20T07:59:00Z", "started_at": "2026-12-20T08:00:00Z" })
        };
        // The second is on one of GitHub's own runners, that happens to have the same number.
        fake.put(
            "repos/acme/web/actions/runs/4/jobs",
            json!([
                job(7, "build", "in_progress"),
                job(7, "GitHub Actions 7", "in_progress"),
                job(7, "build", "queued")
            ]),
        );
        let s = fake.now(&server(""), &mut Memory::default(), NOW).unwrap();
        let project = |path: &str, pending, running| Project { path: path.into(), pending, running };
        assert_eq!(s.projects, Some(vec![project("me/app", 2, 1), project("acme/web", 0, 1)]));
        let list = s.runners.unwrap();
        let names: Vec<(&str, RunnerState)> = list.iter().map(|r| (r.name.as_str(), r.state)).collect();
        use RunnerState::{Active, Idle, Offline};
        // Two of one name say where they are.
        let want = [("build (acme)", Active), ("Attic", Idle), ("build (me/old)", Offline), ("gone", Offline)];
        assert_eq!(names, want);
        let at = trayward_core::timefmt::parse_rfc3339("2026-12-20T08:00:00Z");
        let want = Job {
            name: "test".into(),
            project: "acme/web".into(),
            pipeline: Some("CI #104".into()),
            branch: Some("main".into()),
            queued: at.map(|t| t - 60),
            started: at,
        };
        assert_eq!(list[0].jobs, [want]);
        assert_eq!((s.own_projects, s.first_projects, s.hidden_runners, s.rest), (false, None, false, None));
        // Only where a busy runner may be: not the run of a repository it doesn't serve.
        assert!(!fake.asked.contains(&"repos/me/app/actions/runs/1/jobs".into()), "{:?}", fake.asked);
        assert!(!fake.asked.contains(&"repos/me/old/actions/runs".into()), "not pushed to lately");
        assert!(!fake.asked.contains(&"repos/friend/lib/actions/runners".into()), "not the user's");
    }

    /// What didn't change is asked with its ETag and taken from memory; who had no runners isn't
    /// asked for them each time.
    #[test]
    fn asks_as_little_as_it_can() {
        let mut fake = some();
        let mut memory = Memory::default();
        let first = fake.now(&server(""), &mut memory, NOW).unwrap();
        assert!(fake.asked.iter().all(|a| !a.ends_with('*')));
        assert!(fake.asked.contains(&"repos/me/app/actions/runners".into()));
        let second = fake.now(&server(""), &mut memory, NOW + 60).unwrap();
        assert_eq!(second, first);
        assert!(!fake.asked.iter().any(|a| a.starts_with("repos/me/app/actions/runners")), "{:?}", fake.asked);
        // The jobs were not there: asked again, without an ETag.
        let plain: Vec<_> = fake.asked.iter().filter(|a| !a.ends_with('*')).collect();
        assert_eq!(plain, ["repos/acme/web/actions/runs/4/jobs"]);
        fake.now(&server(""), &mut memory, NOW + AGAIN).unwrap();
        assert!(fake.asked.contains(&"repos/me/app/actions/runners*".into()));
        // Something changed: that counts at once.
        fake.put("repos/friend/lib/actions/runs", json!([run_json(9, "pending")]));
        let s = fake.now(&server(""), &mut memory, NOW + AGAIN + 60).unwrap();
        assert_eq!(s.projects.unwrap().len(), 3);
        // Not asked for any more, it's forgotten.
        fake.now(&server(r#","runners":"none","pipelines":["me/app"]"#), &mut memory, NOW + 3 * FORGET).unwrap();
        assert_eq!((fake.asked.len(), memory.answers.len()), (1, 1));
    }

    #[test]
    fn asks_only_what_the_settings_say() {
        let run = |rest: &str| {
            let mut fake = some();
            let s = fake.now(&server(rest), &mut Memory::default(), NOW).unwrap();
            (s, fake.asked)
        };
        let (s, asked) = run(r#","runners":"none","pipelines":"none""#);
        assert!(s == Status::default() && asked.is_empty());
        let (s, asked) = run(r#","runners":"none","pipelines":["me/old","me/app"]"#);
        assert_eq!(
            (s.projects.unwrap().len(), asked),
            (1, vec!["repos/me/app/actions/runs".into(), "repos/me/old/actions/runs".into()])
        );
        let (s, asked) = run(r#","runners":"none","pipelines":"mine""#);
        assert!(s.own_projects && s.runners.is_none());
        assert_eq!(asked, ["repos/me/app/actions/runs", "user/repos"]);
        let (s, asked) = run(r#","pipelines":"none""#);
        assert!(s.projects.is_none() && s.runners.unwrap().len() == 4 && !asked.iter().any(|a| a.contains("/runs")));
    }

    #[test]
    fn many_repositories_have_an_end() {
        let list: Vec<Value> = (0..50).map(|i| repo(&format!("me/r{i}"), 0, "User", true)).collect();
        let mut fake = Fake::default();
        fake.put("user/repos", list.into()).put("repos/me/r0/actions/runs", json!([]));
        let s = fake.now(&server(""), &mut Memory::default(), NOW).unwrap();
        assert_eq!((s.first_projects, fake.asked.len()), (Some(REPOS), 1 + REPOS + RUNNER_REPOS));
        // What GitHub calls a repository goes back into a path: only when it is one.
        for bad in ["me", "me/", "/a", "me/a/b", "me/..", "../a", "me/a?b", "me/a b", "me/a%2f"] {
            assert!(!valid_repo(bad) && Repo::read(&repo(bad, 0, "User", true)).is_none(), "{bad}");
        }
        assert!(valid_repo("me/.github") && valid_repo("me/a.b-c_d"));
        let mut archived = repo("me/a", 0, "User", true);
        archived["archived"] = true.into();
        assert!(Repo::read(&archived).is_none());
    }

    #[test]
    fn what_the_login_may_not_see() {
        let no = json!({ "message": "Resource not accessible by personal access token" });
        let mut fake = some();
        for path in ["orgs/acme/actions/runners", "repos/me/app/actions/runners", "repos/me/old/actions/runners"] {
            fake.set(path, 403, LEFT, no.clone());
        }
        let mut memory = Memory::default();
        let s = fake.now(&server(""), &mut memory, NOW).unwrap();
        assert_eq!((s.runners, s.hidden_runners), (Some(Vec::new()), true));
        // Still so when they weren't asked again.
        assert!(fake.now(&server(""), &mut memory, NOW + 60).unwrap().hidden_runners);
        assert!(!fake.asked.iter().any(|a| a.contains("/runners")));
        // One repository that's gone is passed over, all of them aren't.
        fake.set("repos/me/app/actions/runs", 404, LEFT, json!({ "message": "Not Found" }));
        assert_eq!(fake.now(&server(""), &mut memory, NOW + 120).unwrap().projects.unwrap().len(), 1);
        let listed = server(r#","runners":"none","pipelines":["me/app","me/typo"]"#);
        assert_eq!(fake.now(&listed, &mut memory, NOW), Err(other("me/app: 404: Not Found")));
        let bad = json!({ "message": "Bad credentials" });
        fake.set("user/repos", 401, "", bad);
        let e = fake.now(&server(""), &mut memory, NOW).unwrap_err();
        assert!(matches!(e, Failure::Other(e) if e.contains("not logged in")));
        fake.set("user/repos", 502, "", Value::Null);
        assert_eq!(fake.now(&server(""), &mut memory, NOW), Err(other("502: no reason given")));
        fake.set("user/repos", 200, "", json!({}));
        assert_eq!(fake.now(&server(""), &mut memory, NOW), Err(other("the repositories can't be read")));
    }

    #[test]
    fn a_rate_limit_is_told_from_a_refusal() {
        let limited = |status: u16, head: &str, message: &str| {
            let mut fake = Fake::default();
            fake.set("user/repos", status, head, json!({ "message": message }));
            fake.now(&server(""), &mut Memory::default(), NOW).unwrap_err()
        };
        let none = "X-RateLimit-Limit: 5000\nX-RateLimit-Remaining: 0\nX-RateLimit-Reset: 1798000700\n";
        assert_eq!(limited(403, none, "API rate limit exceeded"), Failure::Limited(Some(700)));
        assert_eq!(limited(429, none, ""), Failure::Limited(Some(700)));
        assert_eq!(limited(403, "Retry-After: 30\n", "secondary"), Failure::Limited(Some(30)));
        assert_eq!(limited(403, LEFT, "You have exceeded a secondary rate limit."), Failure::Limited(Some(60)));
        assert_eq!(limited(429, "", ""), Failure::Limited(Some(60)));
        assert_eq!(limited(403, LEFT, "Forbidden"), other("403: Forbidden"));
        // Also while asking for something that may be missing.
        let mut fake = some();
        fake.set("repos/acme/web/actions/runs/4/jobs", 403, none, json!({}));
        assert_eq!(fake.now(&server(""), &mut Memory::default(), NOW), Err(Failure::Limited(Some(700))));
    }

    /// The hour's last requests are left to the user's other programs.
    #[test]
    fn rests_when_few_requests_are_left() {
        let left = |head: &str| {
            let mut fake = Fake::default();
            fake.set("user/repos", 200, head, json!([]));
            fake.now(&server(""), &mut Memory::default(), NOW).unwrap().rest
        };
        let head = |left: u32, reset: i64| {
            format!("X-RateLimit-Limit: 5000\nX-RateLimit-Remaining: {left}\nX-RateLimit-Reset: {reset}\n")
        };
        assert_eq!(left(&head(499, NOW + 900)), Some(900));
        assert_eq!((left(&head(500, NOW + 900)), left(&head(3, NOW - 5)), left("")), (None, None, None));
    }
}
