//! The settings: a JSON file of the user's. What's wrong in it is said with where it is, and a
//! name it doesn't know is an error, so a typing mistake doesn't pass unseen.

use serde_json::{Map, Value};
use std::path::PathBuf;

/// Seconds between two updates, unless the file says otherwise.
pub const EVERY: u64 = 60;
/// No more often than this: it's a server others use too.
pub const EVERY_MIN: u64 = 30;
pub const EVERY_MAX: u64 = 86_400;
/// Trayward reads at most five extension files.
pub const MAX_SERVERS: usize = trayward_core::extensions::MAX_FILES;
/// Most projects named one by one: what one request takes.
const MAX_PROJECTS: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub every: u64,
    pub servers: Vec<Server>,
}

/// Whose login is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Auth {
    /// The tool's own (`glab auth login`).
    Tool,
    /// The token the user gave Trayward for this host.
    Trayward,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runners {
    /// All of the server's where the login may see them (an administrator's), else the user's.
    Auto,
    All,
    /// The user's own: those of the projects and groups they manage.
    Mine,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pipelines {
    /// All of the server's projects for an administrator, else those the user is a member of.
    Auto,
    All,
    Member,
    Projects(Vec<String>),
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub host: String,
    pub label: String,
    pub auth: Auth,
    /// The program that asks, with its first arguments, instead of `glab` from PATH.
    pub command: Vec<String>,
    pub runners: Runners,
    pub pipelines: Pipelines,
}

/// Where the settings are: `config.json` next to the program, else in the user's settings
/// folder (`%APPDATA%\trayward-ci\`, `~/.config/trayward-ci/`), which is also where it should go.
pub fn path() -> Option<PathBuf> {
    let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("config.json")));
    if let Some(p) = beside.filter(|p| p.is_file()) {
        return Some(p);
    }
    Some(trayward_core::os::config_home()?.join("trayward-ci").join("config.json"))
}

fn known(v: &Map<String, Value>, names: &[&str], at: &str) -> Result<(), String> {
    match v.keys().find(|k| !names.contains(&k.as_str())) {
        Some(k) => Err(format!("{at}: unknown setting \"{k}\" (there are: {})", names.join(", "))),
        None => Ok(()),
    }
}

/// A text setting; none when it's left out.
fn text<'a>(v: &'a Map<String, Value>, name: &str, at: &str) -> Result<Option<&'a str>, String> {
    match v.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(t) => t.as_str().map(Some).ok_or_else(|| format!("{at}: \"{name}\" must be text")),
    }
}

/// A list of texts, none of them empty.
fn texts(v: &Value) -> Option<Vec<String>> {
    let list: Option<Vec<String>> =
        v.as_array()?.iter().map(|t| t.as_str().filter(|t| !t.is_empty()).map(String::from)).collect();
    list.filter(|l| !l.is_empty())
}

/// A host's name, perhaps with a port: nothing that could be read as an option or an address.
fn valid_host(host: &str) -> bool {
    host.starts_with(|c: char| c.is_ascii_alphanumeric())
        && host.len() <= 253
        && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c))
}

/// A project's path (`group/project`), safe inside a query.
fn valid_project(path: &str) -> bool {
    path.contains('/') && path.len() <= 255 && path.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
}

fn server(v: &Value, at: &str) -> Result<Server, String> {
    let v = v.as_object().ok_or_else(|| format!("{at} isn't an object"))?;
    known(v, &["forge", "host", "label", "auth", "command", "runners", "pipelines"], at)?;
    match text(v, "forge", at)? {
        Some("gitlab") => {}
        Some("github") => return Err(format!("{at}: \"github\" isn't supported yet, only \"gitlab\"")),
        _ => return Err(format!("{at}: \"forge\" must be \"gitlab\"")),
    }
    let host = text(v, "host", at)?.unwrap_or_default().to_ascii_lowercase();
    if !valid_host(&host) {
        return Err(format!("{at}: \"host\" must be the server's name, like gitlab.example.com"));
    }
    let auth = match text(v, "auth", at)? {
        None | Some("glab") => Auth::Tool,
        Some("trayward") => Auth::Trayward,
        Some(_) => return Err(format!("{at}: \"auth\" must be \"glab\" or \"trayward\"")),
    };
    let command = match v.get("command") {
        None | Some(Value::Null) => Vec::new(),
        Some(c) => texts(c).ok_or_else(|| {
            format!("{at}: \"command\" must be a list of texts, like [\"wsl.exe\", \"-e\", \"glab\"]")
        })?,
    };
    // The token goes to the program as an environment variable: to glab, and to nothing else.
    if auth == Auth::Trayward && !command.is_empty() {
        return Err(format!("{at}: \"command\" goes with \"auth\": \"glab\" only"));
    }
    let runners = match text(v, "runners", at)? {
        None | Some("auto") => Runners::Auto,
        Some("all") => Runners::All,
        Some("mine") => Runners::Mine,
        Some("none") => Runners::None,
        Some(_) => return Err(format!("{at}: \"runners\" must be \"auto\", \"all\", \"mine\" or \"none\"")),
    };
    let pipelines = match v.get("pipelines") {
        None | Some(Value::Null) => Pipelines::Auto,
        Some(Value::String(s)) if s == "auto" => Pipelines::Auto,
        Some(Value::String(s)) if s == "all" => Pipelines::All,
        Some(Value::String(s)) if s == "member" => Pipelines::Member,
        Some(Value::String(s)) if s == "none" => Pipelines::None,
        Some(list) => {
            let list = texts(list).filter(|l| l.len() <= MAX_PROJECTS && l.iter().all(|p| valid_project(p)));
            Pipelines::Projects(list.ok_or_else(|| {
                format!(
                    "{at}: \"pipelines\" must be \"auto\", \"all\", \"member\", \"none\" or a list of up to {MAX_PROJECTS} projects like \"group/project\""
                )
            })?)
        }
    };
    if runners == Runners::None && pipelines == Pipelines::None {
        return Err(format!("{at}: with \"runners\" and \"pipelines\" both \"none\" there's nothing to show"));
    }
    let label = text(v, "label", at)?.map_or_else(|| format!("GitLab · {host}"), String::from);
    Ok(Server { host, label, auth, command, runners, pipelines })
}

/// Reads the settings.
pub fn parse(text: &str) -> Result<Config, String> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
    let v = v.as_object().ok_or("not a JSON object")?;
    known(v, &["every", "servers"], "the file")?;
    let every = match v.get("every") {
        None | Some(Value::Null) => EVERY,
        Some(n) => every(n.as_u64())?,
    };
    let list = v.get("servers").and_then(Value::as_array).filter(|l| !l.is_empty());
    let list = list.ok_or("no \"servers\": a list with at least one server")?;
    if list.len() > MAX_SERVERS {
        return Err(format!("{} servers; at most {MAX_SERVERS}", list.len()));
    }
    let mut servers: Vec<Server> = Vec::new();
    for (i, s) in list.iter().enumerate() {
        let s = server(s, &format!("server {}", i + 1))?;
        if servers.iter().any(|known| known.host == s.host) {
            return Err(format!("server {}: {} is in the list twice", i + 1, s.host));
        }
        servers.push(s);
    }
    Ok(Config { every, servers })
}

/// The seconds between two updates, when they're allowed.
pub fn every(secs: Option<u64>) -> Result<u64, String> {
    secs.filter(|s| (EVERY_MIN..=EVERY_MAX).contains(s))
        .ok_or_else(|| format!("\"every\" must be {EVERY_MIN} to {EVERY_MAX} seconds"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(server: &str) -> Result<Server, String> {
        parse(&format!(r#"{{"servers":[{server}]}}"#)).map(|mut c| c.servers.remove(0))
    }

    #[test]
    fn the_example_reads_and_says_the_defaults() {
        let example = parse(include_str!("../config.example.json")).unwrap();
        let short = parse(r#"{"servers":[{"forge":"gitlab","host":"GitLab.example.com"}]}"#).unwrap();
        assert_eq!(example, short);
        assert_eq!((short.every, short.servers[0].label.as_str()), (60, "GitLab · gitlab.example.com"));
    }

    #[test]
    fn reads_every_setting() {
        let s =
            one(r#"{"forge":"gitlab","host":"git.example.com:8443","label":"Work","command":["wsl.exe","-e","glab"],
                "runners":"mine","pipelines":["group/web","group/sub/app"]}"#)
            .unwrap();
        assert_eq!((s.label.as_str(), s.command.len(), s.runners), ("Work", 3, Runners::Mine));
        assert_eq!(s.pipelines, Pipelines::Projects(vec!["group/web".into(), "group/sub/app".into()]));
        let s = one(r#"{"forge":"gitlab","host":"a.example","auth":"trayward","runners":"all","pipelines":"all"}"#);
        assert_eq!(s.map(|s| (s.auth, s.runners, s.pipelines)), Ok((Auth::Trayward, Runners::All, Pipelines::All)));
        let s = one(r#"{"forge":"gitlab","host":"a.example","runners":"none","pipelines":"member"}"#).unwrap();
        assert_eq!((s.runners, s.pipelines), (Runners::None, Pipelines::Member));
        assert_eq!(parse(r#"{"every":30,"servers":[{"forge":"gitlab","host":"a"}]}"#).unwrap().every, 30);
    }

    #[test]
    fn says_what_is_wrong_and_where() {
        let bad = |s: &str| parse(s).unwrap_err();
        assert!(bad("{").starts_with("not valid JSON"));
        assert!(bad("[]").contains("object"));
        assert!(bad("{}").contains("servers"));
        assert!(bad(r#"{"interval":30,"servers":[]}"#).contains("\"interval\""));
        assert!(bad(r#"{"every":5,"servers":[{}]}"#).contains("30 to 86400"));
        let gitlab = |i: usize| format!(r#"{{"forge":"gitlab","host":"h{i}.example"}}"#);
        let list = |n: usize| (0..n).map(gitlab).collect::<Vec<_>>().join(",");
        assert!(bad(&format!(r#"{{"servers":[{}]}}"#, list(6))).contains("at most 5"));
        assert!(bad(&format!(r#"{{"servers":[{},{}]}}"#, gitlab(1), gitlab(1))).contains("twice"));
        let row = |rest: &str| one(&format!(r#"{{"forge":"gitlab","host":"a.example",{rest}}}"#)).unwrap_err();
        assert!(row(r#""runner":"all""#).contains("server 1: unknown setting \"runner\""));
        assert!(row(r#""auth":"token""#).contains("auth"));
        assert!(row(r#""runners":"some""#).contains("runners"));
        assert!(row(r#""runners":5"#).contains("must be text"));
        assert!(row(r#""pipelines":["web"]"#).contains("group/project"));
        assert!(row(r#""pipelines":["a/b\"){x}"]"#).contains("group/project"));
        assert!(row(r#""pipelines":[]"#).contains("group/project"));
        assert!(row(r#""command":"wsl glab""#).contains("list of texts"));
        assert!(row(r#""command":["wsl.exe"],"auth":"trayward""#).contains("only"));
        assert!(row(r#""runners":"none","pipelines":"none""#).contains("nothing to show"));
        assert!(one("5").unwrap_err().contains("isn't an object"));
        assert!(one(r#"{"forge":"github","host":"github.com"}"#).unwrap_err().contains("yet"));
        assert!(one(r#"{"host":"a.example"}"#).unwrap_err().contains("forge"));
        for host in ["", "-x", "https://a.example", "a b", "a/b"] {
            assert!(one(&format!(r#"{{"forge":"gitlab","host":"{host}"}}"#)).unwrap_err().contains("host"), "{host}");
        }
    }
}
