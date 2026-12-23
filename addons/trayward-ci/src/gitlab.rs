//! What GitLab says about runners and pipelines, asked with `glab api graphql`: one request for
//! the runners and one per hundred projects. Read only: no query changes anything.

use crate::config::{Pipelines, Runners, Server, valid_project};
use crate::status::{Failure, Job, MAX_RUNNERS, Project, Runner, RunnerState, Status, order, other, sort};
use crate::tool::{Answer, Tool};
use serde_json::Value;
use trayward_core::os;

/// Projects in one request, and when the server finds that too much to ask at once.
const PAGE: usize = 100;
const SMALL_PAGE: usize = 20;
/// Most answers with projects in one update.
const MAX_PAGES: usize = 10;

/// Asks the server: takes a query, gives the answer's data.
pub trait Ask {
    fn ask(&mut self, query: &str) -> Result<Value, Failure>;
}

impl Ask for Tool<'_> {
    fn ask(&mut self, query: &str) -> Result<Value, Failure> {
        let answer = self.api(&["graphql", "-f", &format!("query={query}")])?;
        data(&answer, os::now_ms() / 1000).map_err(|e| self.hide(e))
    }
}

/// The data in GitLab's answer, or why there's none.
fn data(answer: &Answer, now: i64) -> Result<Value, Failure> {
    if answer.status == 429 {
        return Err(Failure::Limited(wait(answer, now)));
    }
    let body = &answer.body;
    let message = body["errors"][0]["message"].as_str().or_else(|| body["message"].as_str());
    if !(200..=299).contains(&answer.status) {
        return Err(answer.failure(message));
    }
    // A part the login may not see is null, with an error of its own beside it: the rest counts.
    match body.get("data").filter(|d| d.is_object()) {
        Some(data) => Ok(data.clone()),
        None => Err(other(message.unwrap_or("an answer without data"))),
    }
}

/// How many seconds a rate limit's headers ask to wait.
fn wait(answer: &Answer, now: i64) -> Option<u64> {
    let secs =
        answer.number("Retry-After").or_else(|| answer.number("RateLimit-Reset").map(|at| at.saturating_sub(now)))?;
    u64::try_from(secs).ok()
}

/// The runners' fields in a query.
const RUNNER: &str =
    "pageInfo{hasNextPage} nodes{id description shortSha status paused jobExecutionStatus contactedAt}";

/// A running job's fields in a query; its project and pipeline come with it, or from around it.
const JOB: &str = "name refName queuedAt startedAt runner{id}";
/// Projects whose running jobs are asked for one by one, for who isn't an administrator.
const BUSY: usize = 10;

/// The server as it is now. `small_pages`: as an answer before said ([`Status::small_pages`]).
pub fn status(server: &Server, small_pages: bool, ask: &mut impl Ask) -> Result<Status, Failure> {
    let mut out = Status::default();
    // Whether the login sees all of the server's runners: an administrator's.
    let mut admin = false;
    // With their ids, until their jobs are known.
    let mut runners: Vec<(String, Runner)> = Vec::new();
    let without_ids = |list: Vec<(String, Runner)>| {
        (server.runners != Runners::None).then(|| list.into_iter().map(|(_, r)| r).collect())
    };
    let of_all = matches!(server.runners, Runners::Auto | Runners::All);
    // Not wanted, all of the server's runners still say whether it's an administrator, who gets
    // every project's pipelines: one is enough then.
    let probe = !of_all && server.pipelines == Pipelines::Auto;
    if server.runners != Runners::None || probe {
        let data = ask.ask(&runners_query(server.runners != Runners::None, of_all, probe))?;
        if data["currentUser"].is_null() {
            return Err(other(format!("not logged in to {}", server.host)));
        }
        // Null for those who aren't administrators; empty for a token that lacks the right to read
        // runners, with no error. An empty list so proves nothing: the user's own then, and never
        // all projects of a server, which on gitlab.com are the whole world's.
        let everyone = data["runners"]["nodes"].as_array().filter(|list| !list.is_empty());
        admin = everyone.is_some();
        if server.runners == Runners::All && !admin {
            return Err(other("no runners to see: \"all\" needs an administrator's login that may read runners"));
        }
        if server.runners != Runners::None {
            let mine = data["currentUser"]["runners"]["nodes"].as_array();
            out.own_runners = !(admin && of_all);
            // None there are, or none the login may see: GitLab doesn't say which.
            out.hidden_runners = true;
            let whose = if out.own_runners { &data["currentUser"]["runners"] } else { &data["runners"] };
            out.more_runners = whose["pageInfo"]["hasNextPage"].as_bool() == Some(true);
            let list = everyone
                .filter(|_| of_all)
                .or(mine)
                .ok_or_else(|| other("the runners can't be read with this login"))?;
            let jobs = data["jobs"]["nodes"].as_array();
            let jobs = jobs.into_iter().flatten().filter_map(|j| {
                job(j, j["project"]["fullPath"].as_str().unwrap_or_default(), j["pipeline"]["iid"].as_str())
            });
            let mut list: Vec<(String, Runner)> = list.iter().map(runner).collect();
            list.sort_by(|(_, a), (_, b)| order(a, b));
            give(&mut list, jobs);
            runners = list;
        }
    }
    let filter = match &server.pipelines {
        Pipelines::None => {
            out.runners = without_ids(runners);
            return Ok(out);
        }
        Pipelines::All => String::new(),
        Pipelines::Auto if admin => String::new(),
        // `Mine` is GitHub's name for it.
        Pipelines::Auto | Pipelines::Member | Pipelines::Mine => {
            out.own_projects = true;
            "membership:true,".into()
        }
        // Checked when the settings were read: letters, digits and "/._-" only.
        Pipelines::Projects(list) => {
            let list: Vec<String> = list.iter().map(|p| format!("\"{p}\"")).collect();
            format!("fullPaths:[{}],", list.join(","))
        }
    };
    out.small_pages = small_pages;
    let (list, first) = projects(&filter, &mut out.small_pages, ask)?;
    // The server's list of jobs is for administrators: the others' come from their projects.
    if !admin && runners.iter().any(|(_, r)| r.state == RunnerState::Active) {
        let found = jobs_of(&list, ask)?;
        give(&mut runners, found.into_iter());
    }
    out.runners = without_ids(runners);
    (out.projects, out.first_projects) = (Some(list), first);
    Ok(out)
}

/// The question for the runners. `wanted`: to show, with what they run, not only to see what the
/// login may; `of_all`, `probe`: the server's too, all of them or one.
fn runners_query(wanted: bool, of_all: bool, probe: bool) -> String {
    let mut query = String::new();
    if of_all || probe {
        let first = if of_all { MAX_RUNNERS } else { 1 };
        query += &format!("runners(first:{first}){{{RUNNER}}} ");
        if wanted {
            query +=
                &format!("jobs(statuses:RUNNING,first:100){{nodes{{{JOB} pipeline{{iid}} project{{fullPath}}}}}} ");
        }
    }
    let first = if wanted { MAX_RUNNERS } else { 1 };
    format!("{{{query}currentUser{{runners(first:{first}){{{RUNNER}}}}}}}")
}

/// Gives each job to the runner that runs it, the longest running first.
fn give(runners: &mut [(String, Runner)], jobs: impl Iterator<Item = (String, Job)>) {
    for (id, job) in jobs {
        if let Some((_, r)) = runners.iter_mut().find(|(known, _)| !id.is_empty() && *known == id) {
            r.jobs.push(job);
        }
    }
    for (_, r) in runners {
        r.jobs.sort_by_key(|j| j.started);
    }
}

/// The jobs that run in the busiest of `list`, each with its runner's id. Only more about what's
/// known already, so none when the server won't say; but a rate limit counts.
fn jobs_of(list: &[Project], ask: &mut impl Ask) -> Result<Vec<(String, Job)>, Failure> {
    // As the server wrote them, back into a query: only what a path is made of.
    let busy = list.iter().filter(|p| p.running > 0 && valid_project(&p.path)).take(BUSY);
    let busy: Vec<String> = busy.map(|p| format!("\"{}\"", p.path)).collect();
    if busy.is_empty() {
        return Ok(Vec::new());
    }
    let query = format!(
        "{{projects(fullPaths:[{}],first:{BUSY}){{nodes{{fullPath pipelines(status:RUNNING,first:5){{nodes{{iid \
         jobs(statuses:[RUNNING],first:20){{nodes{{{JOB}}}}}}}}}}}}}}}",
        busy.join(",")
    );
    let data = match ask.ask(&query) {
        Ok(data) => data,
        Err(Failure::Other(_)) => return Ok(Vec::new()),
        Err(limited @ Failure::Limited(_)) => return Err(limited),
    };
    let nodes = |v: &Value| v["nodes"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for project in nodes(&data["projects"]) {
        let path = project["fullPath"].as_str().unwrap_or_default();
        for pipeline in nodes(&project["pipelines"]) {
            out.extend(nodes(&pipeline["jobs"]).iter().filter_map(|j| job(j, path, pipeline["iid"].as_str())));
        }
    }
    Ok(out)
}

/// A job and the id of the runner it's on; none when that isn't said.
fn job(j: &Value, project: &str, pipeline: Option<&str>) -> Option<(String, Job)> {
    let runner = j["runner"]["id"].as_str()?.to_string();
    let time = |key: &str| j[key].as_str().and_then(trayward_core::timefmt::parse_rfc3339);
    let branch = j["refName"].as_str().filter(|b| !b.is_empty()).map(|b| {
        let request = b.strip_prefix("refs/merge-requests/").and_then(|r| r.split('/').next());
        request.map_or_else(|| b.to_string(), |n| format!("!{n}"))
    });
    let job = Job {
        name: j["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or("a job").to_string(),
        project: project.to_string(),
        pipeline: pipeline.map(|n| format!("#{n}")),
        branch,
        queued: time("queuedAt"),
        started: time("startedAt"),
    };
    Some((runner, job))
}

/// The projects with a pipeline that waits or runs, the busiest first; and how many were asked about,
/// when there are more.
fn projects(filter: &str, small: &mut bool, ask: &mut impl Ask) -> Result<(Vec<Project>, Option<usize>), Failure> {
    let mut found = Vec::new();
    let mut after = String::new();
    let (mut pages, mut asked) = (0, 0);
    let first = loop {
        let page = if *small { SMALL_PAGE } else { PAGE };
        let query = format!(
            "{{projects({filter}first:{page}{after}){{pageInfo{{hasNextPage endCursor}} nodes{{fullPath \
             running:pipelines(status:RUNNING){{count}} pending:pipelines(status:PENDING){{count}}}}}}}}"
        );
        let data = match ask.ask(&query) {
            // Too much for one request (the limit is lower for some logins): in smaller parts.
            Err(Failure::Other(e)) if e.contains("complexity") && !*small => {
                *small = true;
                continue;
            }
            answer => answer?,
        };
        let list = data["projects"]["nodes"].as_array().ok_or_else(|| other("the projects can't be read"))?;
        pages += 1;
        asked += list.len();
        found.extend(list.iter().filter_map(|p| {
            let count = |key: &str| p[key]["count"].as_u64().unwrap_or(0);
            let project = Project {
                path: p["fullPath"].as_str()?.to_string(),
                pending: count("pending"),
                running: count("running"),
            };
            (project.pending + project.running > 0).then_some(project)
        }));
        let info = &data["projects"]["pageInfo"];
        // The cursor goes back into a query: only as the server makes them (Base64).
        let cursor = info["endCursor"]
            .as_str()
            .filter(|c| !c.is_empty() && c.chars().all(|c| c.is_ascii_alphanumeric() || "+/=_-".contains(c)));
        match cursor.filter(|_| info["hasNextPage"].as_bool() == Some(true)) {
            None => break None,
            Some(_) if pages >= MAX_PAGES => break Some(asked),
            Some(c) => after = format!(",after:\"{c}\""),
        }
    };
    sort(&mut found);
    Ok((found, first))
}

/// A runner, still without its jobs, and its id.
fn runner(r: &Value) -> (String, Runner) {
    let text = |key: &str| r[key].as_str().map(str::trim).filter(|t| !t.is_empty());
    let name = text("description").map(String::from);
    let state = match text("status") {
        _ if r["paused"].as_bool() == Some(true) => RunnerState::Paused,
        Some("NEVER_CONTACTED") => RunnerState::Never,
        Some("OFFLINE" | "STALE") => RunnerState::Offline,
        _ if text("jobExecutionStatus") == Some("ACTIVE") => RunnerState::Active,
        _ => RunnerState::Idle,
    };
    let runner = Runner {
        name: name.unwrap_or_else(|| format!("runner {}", text("shortSha").unwrap_or("?"))),
        state,
        jobs: Vec::new(),
        seen: text("contactedAt").map(String::from),
    };
    (text("id").unwrap_or_default().to_string(), runner)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    /// Answers one after the other, and what was asked.
    #[derive(Default)]
    pub struct Fake {
        pub answers: Vec<Result<Value, Failure>>,
        pub asked: Vec<String>,
    }

    impl Ask for Fake {
        fn ask(&mut self, query: &str) -> Result<Value, Failure> {
            self.asked.push(query.to_string());
            self.answers.remove(0)
        }
    }

    pub fn server(rest: &str) -> Server {
        let text = format!(r#"{{"servers":[{{"forge":"gitlab","host":"gitlab.example.com"{rest}}}]}}"#);
        crate::config::parse(&text).unwrap().servers.remove(0)
    }

    pub fn runner_json(id: u32, name: &str, status: &str, job: &str, paused: bool) -> Value {
        json!({ "id": format!("gid://gitlab/Ci::Runner/{id}"), "description": name, "shortSha": "abc", "status": status,
            "paused": paused, "jobExecutionStatus": job, "contactedAt": "2026-12-20T08:00:00Z" })
    }

    fn page(list: &[(&str, u64, u64)], next: Option<&str>) -> Value {
        let nodes: Vec<Value> = list
            .iter()
            .map(|(p, w, r)| json!({ "fullPath": p, "pending": { "count": w }, "running": { "count": r } }))
            .collect();
        json!({ "projects": { "nodes": nodes, "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next } } })
    }

    #[test]
    fn an_administrator_sees_everything() {
        let runners = json!([
            runner_json(1, "old", "OFFLINE", "IDLE", false),
            runner_json(2, "build-2", "ONLINE", "IDLE", false),
            runner_json(3, "docker", "OFFLINE", "IDLE", true),
            runner_json(4, "build-1", "ONLINE", "ACTIVE", false),
            runner_json(5, "", "NEVER_CONTACTED", "IDLE", false),
        ]);
        let job = |name: &str, started: &str| {
            json!({ "name": name, "refName": "refs/merge-requests/12/head", "queuedAt": "2026-12-20T07:59:00Z",
                "startedAt": started, "runner": { "id": "gid://gitlab/Ci::Runner/4" }, "pipeline": { "iid": "77" },
                "project": { "fullPath": "g/web" } })
        };
        let jobs =
            json!([job("late", "2026-12-20T08:01:00Z"), job("early", "2026-12-20T08:00:00Z"), { "runner": null }]);
        let mut fake = Fake {
            answers: vec![
                Ok(json!({ "runners": { "nodes": runners }, "jobs": { "nodes": jobs },
                    "currentUser": { "runners": { "nodes": [] } } })),
                Ok(page(&[("g/quiet", 0, 0), ("g/app", 0, 1)], Some("eyJpZCI6IjEifQ=="))),
                Ok(page(&[("g/web", 1, 2)], None)),
            ],
            ..Fake::default()
        };
        let s = status(&server(""), false, &mut fake).unwrap();
        let runners = s.runners.unwrap();
        let at = trayward_core::timefmt::parse_rfc3339("2026-12-20T08:00:00Z");
        let early = Job {
            name: "early".into(),
            project: "g/web".into(),
            pipeline: Some("#77".into()),
            branch: Some("!12".into()),
            queued: at.map(|t| t - 60),
            started: at,
        };
        assert_eq!(runners[0].jobs[0], early);
        let list: Vec<(String, RunnerState, usize)> =
            runners.into_iter().map(|r| (r.name, r.state, r.jobs.len())).collect();
        use RunnerState::*;
        let want = [
            ("build-1", Active, 2),
            ("build-2", Idle, 0),
            ("docker", Paused, 0),
            ("old", Offline, 0),
            ("runner abc", Never, 0),
        ];
        assert_eq!(list, want.map(|(n, s, j)| (n.to_string(), s, j)));
        let projects: Vec<String> = s.projects.unwrap().into_iter().map(|p| p.path).collect();
        assert_eq!(projects, ["g/web", "g/app"]);
        assert_eq!((s.own_runners, s.own_projects, s.first_projects), (false, false, None));
        assert!(!fake.asked[1].contains("membership") && fake.asked[2].contains(r#"after:"eyJpZCI6IjEifQ==""#));
        assert!(fake.asked.iter().all(|q| q.starts_with('{') && !q.contains("mutation")));
    }

    #[test]
    fn everyone_else_sees_their_own() {
        let mine = json!([runner_json(7, "mine", "ONLINE", "ACTIVE", false)]);
        let first = json!({ "runners": null, "jobs": null, "currentUser": { "runners": { "nodes": mine } } });
        let mut fake = Fake { answers: vec![Ok(first.clone()), Ok(page(&[], None))], ..Fake::default() };
        let s = status(&server(""), false, &mut fake).unwrap();
        assert_eq!((s.own_runners, s.own_projects, s.runners.unwrap()[0].jobs.len()), (true, true, 0));
        assert!(fake.asked[1].contains("membership:true"));
        // What the runner works on comes from the projects where something runs.
        let run = |third: Result<Value, Failure>| {
            let two = page(&[("g/web", 0, 1), ("g/wait", 2, 0), ("g/x\"y", 0, 1)], None);
            let mut fake = Fake { answers: vec![Ok(first.clone()), Ok(two), third], ..Fake::default() };
            (status(&server(""), false, &mut fake), fake.asked)
        };
        let job = json!({ "name": "test", "refName": "main", "startedAt": "2026-12-20T08:00:00Z",
            "runner": { "id": "gid://gitlab/Ci::Runner/7" } });
        let pipelines = json!({ "nodes": [{ "iid": "5", "jobs": { "nodes": [job, { "name": "elsewhere" }] } }] });
        let answer = json!({ "projects": { "nodes": [{ "fullPath": "g/web", "pipelines": pipelines }] } });
        let (s, asked) = run(Ok(answer));
        let jobs = s.unwrap().runners.unwrap().remove(0).jobs;
        assert_eq!(jobs.len(), 1);
        assert_eq!((jobs[0].project.as_str(), jobs[0].pipeline.as_deref()), ("g/web", Some("#5")));
        assert!(asked[2].contains(r#"fullPaths:["g/web"],"#), "{}", asked[2]);
        let (s, _) = run(Err(other("no such field")));
        assert!(s.unwrap().runners.unwrap()[0].jobs.is_empty());
        assert_eq!(run(Err(Failure::Limited(None))).0, Err(Failure::Limited(None)));
        // Asked for all of them, it says why not instead of showing less.
        let mut fake = Fake { answers: vec![Ok(first)], ..Fake::default() };
        assert!(
            matches!(status(&server(r#","runners":"all""#), false, &mut fake), Err(Failure::Other(e)) if e.contains("administrator"))
        );
        let mut fake = Fake { answers: vec![Ok(json!({ "currentUser": null }))], ..Fake::default() };
        assert!(matches!(status(&server(""), false, &mut fake), Err(Failure::Other(e)) if e.contains("not logged in")));
    }

    /// A token without the right to read runners gets empty lists and no error: that's no
    /// administrator, so not every project of the server is asked about.
    #[test]
    fn an_empty_list_is_no_administrators() {
        let nothing = json!({ "nodes": [] });
        let first = json!({ "runners": nothing, "jobs": nothing, "currentUser": { "runners": nothing } });
        let mut fake = Fake { answers: vec![Ok(first), Ok(page(&[("g/a", 1, 0)], None))], ..Fake::default() };
        let s = status(&server(""), false, &mut fake).unwrap();
        assert_eq!((s.runners, s.own_runners, s.own_projects), (Some(Vec::new()), true, true));
        assert!(fake.asked[1].contains("membership:true"));
    }

    #[test]
    fn asks_only_what_the_settings_say() {
        let run = |rest: &str, answers: Vec<Value>| {
            let mut fake = Fake { answers: answers.into_iter().map(Ok).collect(), ..Fake::default() };
            let s = status(&server(rest), false, &mut fake).unwrap();
            (s, fake.asked)
        };
        let user = json!({ "currentUser": { "runners": { "nodes": [] } } });
        let (s, asked) = run(r#","runners":"mine","pipelines":"none""#, vec![user]);
        assert!(
            s.projects.is_none() && s.runners == Some(Vec::new()) && asked.len() == 1 && !asked[0].contains("jobs")
        );
        let (s, asked) = run(r#","runners":"none","pipelines":["g/web"]"#, vec![page(&[("g/web", 1, 0)], None)]);
        assert!(s.runners.is_none() && s.projects.unwrap().len() == 1 && !s.own_projects);
        assert!(asked.len() == 1 && asked[0].contains(r#"fullPaths:["g/web"]"#));
        // Whether it's an administrator decides which projects are meant.
        let admin = json!({ "runners": { "nodes": [runner_json(1, "a", "ONLINE", "IDLE", false)] }, "currentUser": { "runners": null } });
        let (s, asked) = run(r#","runners":"none""#, vec![admin, page(&[], None)]);
        assert!(s.runners.is_none() && !s.own_projects && asked[0].contains("first:1)"));
        // Also with only their own runners picked: these show, and every project counts.
        let own =
            json!({ "nodes": [runner_json(2, "mine", "ONLINE", "IDLE", false)], "pageInfo": { "hasNextPage": true } });
        let admin = json!({ "runners": { "nodes": [runner_json(1, "a", "ONLINE", "IDLE", false)] }, "currentUser": { "runners": own } });
        let (s, asked) = run(r#","runners":"mine""#, vec![admin, page(&[], None)]);
        assert_eq!((s.own_runners, s.more_runners, s.own_projects), (true, true, false));
        assert_eq!(s.runners.unwrap()[0].name, "mine");
        assert!(asked[0].contains("{runners(first:1)") && asked[0].contains("currentUser{runners(first:100)"));
        assert!(!asked[1].contains("membership"));
        let (_, asked) = run(r#","runners":"none","pipelines":"all""#, vec![page(&[], None)]);
        assert!(asked.len() == 1 && !asked[0].contains("membership"));
    }

    #[test]
    fn too_much_at_once_is_asked_in_parts_and_has_an_end() {
        let rest = r#","runners":"none","pipelines":"all""#;
        let complex = Failure::Other("Query has complexity of 306, which exceeds max complexity of 250".into());
        let mut fake = Fake { answers: vec![Err(complex.clone()), Ok(page(&[], None))], ..Fake::default() };
        status(&server(rest), false, &mut fake).unwrap();
        assert!(fake.asked[0].contains("first:100") && fake.asked[1].contains("first:20"));
        let mut fake = Fake { answers: vec![Err(complex.clone()), Err(complex.clone())], ..Fake::default() };
        assert!(status(&server(rest), false, &mut fake).is_err());
        let mut fake =
            Fake { answers: (0..20).map(|_| Ok(page(&[("g/a", 1, 0)], Some("abc")))).collect(), ..Fake::default() };
        assert_eq!(status(&server(rest), false, &mut fake).unwrap().first_projects, Some(MAX_PAGES));
        assert_eq!(fake.asked.len(), MAX_PAGES);
        // The request that was too much is none of them, and isn't made again once that's known.
        let small = || (0..20).map(|_| Ok(page(&[("g/a", 1, 0)], Some("abc"))));
        let mut fake =
            Fake { answers: std::iter::once(Err(complex.clone())).chain(small()).collect(), ..Fake::default() };
        let s = status(&server(rest), false, &mut fake).unwrap();
        assert_eq!((s.first_projects, s.small_pages, fake.asked.len()), (Some(MAX_PAGES), true, MAX_PAGES + 1));
        let mut fake = Fake { answers: small().collect(), ..Fake::default() };
        assert!(status(&server(rest), true, &mut fake).unwrap().small_pages && fake.asked[0].contains("first:20"));
        // A cursor that isn't one doesn't get into a query.
        let mut fake = Fake { answers: vec![Ok(page(&[], Some("a\"){x}")))], ..Fake::default() };
        assert_eq!(status(&server(rest), false, &mut fake).unwrap().first_projects, None);
    }

    #[test]
    fn reads_what_glab_writes() {
        let http = |status: &str, headers: &str, body: &str| {
            format!("HTTP/2.0 {status}\r\nServer: web\r\n{headers}\r\n{body}")
        };
        let read = |out: &str, err: &str| Answer::read(out, err).and_then(|a| data(&a, 1000));
        assert_eq!(read(&http("200 OK", "", r#"{"data":{"a":1}}"#), ""), Ok(json!({ "a": 1 })));
        // glab adds the error behind the JSON; what the login may see counts all the same.
        let part = r#"{"errors":[{"message":"not yours"}],"data":{"runners":null,"b":2}}glab: not yours"#;
        assert_eq!(read(&http("200 OK", "", part), "").unwrap()["b"], 2);
        let none = r#"{"errors":[{"message":"Field 'nope' doesn't exist"}]}glab: Field"#;
        assert_eq!(read(&http("200 OK", "", none), ""), Err(other("Field 'nope' doesn't exist")));
        assert_eq!(read(&http("200 OK", "", "<html>"), ""), Err(other("an answer without data")));
        assert_eq!(
            read(&http("404 Not Found", "", r#"{"message":"404 Not Found"}"#), ""),
            Err(other("404: 404 Not Found"))
        );
        assert_eq!(read(&http("502 Bad Gateway", "", "<html>"), ""), Err(other("502: no reason given")));
        assert!(
            matches!(read(&http("401 Unauthorized", "", "{}"), ""), Err(Failure::Other(e)) if e.contains("logged in"))
        );
        assert_eq!(read("", "\nlocked: gitlab isn't unlocked\n\n"), Err(other("locked: gitlab isn't unlocked")));
        assert_eq!(read("", "glab: no such host"), Err(other("no such host")));
        assert_eq!(read("HTTP/2.0 huh\n\n{}", ""), Err(other("no answer")));
        // The rate limit, with how long to wait when it says so.
        let limited = |headers: &str| read(&http("429 Too Many Requests", headers, "Retry later"), "");
        assert_eq!(limited("Retry-After: 42\r\n"), Err(Failure::Limited(Some(42))));
        assert_eq!(limited("retry-after: 42\r\nRateLimit-Reset: 5000\r\n"), Err(Failure::Limited(Some(42))));
        assert_eq!(limited("RateLimit-Reset: 1300\r\n"), Err(Failure::Limited(Some(300))));
        assert_eq!(limited("RateLimit-Reset: 900\r\n"), Err(Failure::Limited(None)));
        assert_eq!(limited("Retry-After: soon\r\n"), Err(Failure::Limited(None)));
    }
}
