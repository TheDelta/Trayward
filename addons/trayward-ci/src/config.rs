//! The settings file: a JSON file of the user's, for what Trayward's settings don't offer. Without
//! one everything is as by default. What's wrong in it is said with where it is, and a name it
//! doesn't know is an error, so a typing mistake doesn't pass unseen.

use serde_json::{Map, Value};
use std::path::PathBuf;
use trayward_core::forge::{self, Forge};

/// Seconds between two updates, unless the file says otherwise.
pub const EVERY: u64 = 60;
/// No more often than this: it's a server others use too.
pub const EVERY_MIN: u64 = 30;
pub const EVERY_MAX: u64 = 86_400;
/// Trayward reads at most five extension files.
pub const MAX_SERVERS: usize = trayward_core::extensions::MAX_FILES;
/// Most projects named one by one: what one request takes. On GitHub each is a request of its own.
const MAX_PROJECTS: usize = 100;
const MAX_REPOS: usize = crate::github::REPOS;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub every: u64,
    /// The program that asks, with its first arguments, instead of `glab` from PATH.
    pub glab: Vec<String>,
    /// The same instead of `gh`.
    pub gh: Vec<String>,
    /// Whether servers are looked for, besides those listed.
    pub find: bool,
    pub servers: Vec<Server>,
}

impl Default for Config {
    fn default() -> Config {
        Config { every: EVERY, glab: Vec::new(), gh: Vec::new(), find: true, servers: Vec::new() }
    }
}

impl Config {
    /// The program that asks a server of this kind, with its first arguments; empty for the usual one.
    pub fn command(&self, forge: Forge) -> &[String] {
        match forge {
            Forge::GitLab => &self.glab,
            Forge::GitHub => &self.gh,
        }
    }
}

/// Whose login is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Auth {
    /// The tool's own (`glab auth login`, `gh auth login`).
    Tool,
    /// The token the user gave Trayward for this host.
    Trayward,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runners {
    /// All of the server's where the login may see them (an administrator's), else the user's. On
    /// GitHub, which has no more to pick from, those of what the user administers.
    Auto,
    All,
    /// The user's own: those of the projects and groups they manage.
    Mine,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pipelines {
    /// All of the server's projects for an administrator, else those the user is a member of. On
    /// GitHub the user's repositories, their organizations' and those they work on.
    Auto,
    /// GitLab only.
    All,
    Member,
    /// GitHub only: the user's own repositories.
    Mine,
    Projects(Vec<String>),
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub forge: Forge,
    pub host: String,
    pub label: String,
    /// None: Trayward's token when there is one, else the tool's login.
    pub auth: Option<Auth>,
    pub runners: Runners,
    pub pipelines: Pipelines,
}

/// The one GitHub that isn't a company's own.
pub const GITHUB: &str = "github.com";

/// As the settings file and the notes call it.
pub fn forge_named(name: &str) -> Option<Forge> {
    [Forge::GitLab, Forge::GitHub].into_iter().find(|f| forge_name(*f) == name)
}

pub fn forge_name(forge: Forge) -> &'static str {
    match forge {
        Forge::GitLab => "gitlab",
        Forge::GitHub => "github",
    }
}

impl Server {
    /// A server that was found, as by default.
    pub fn new(forge: Forge, host: &str) -> Server {
        let label = match forge {
            Forge::GitLab => format!("GitLab · {host}"),
            Forge::GitHub if host == GITHUB => "GitHub".into(),
            Forge::GitHub => format!("GitHub · {host}"),
        };
        Server { forge, host: host.to_string(), label, auth: None, runners: Runners::Auto, pipelines: Pipelines::Auto }
    }
}

impl Auth {
    /// As the settings file and the options call it.
    pub fn name(self, forge: Forge) -> &'static str {
        match self {
            Auth::Tool => forge::program(forge),
            Auth::Trayward => "trayward",
        }
    }

    pub fn named(name: &str, forge: Forge) -> Option<Auth> {
        [Auth::Tool, Auth::Trayward].into_iter().find(|a| a.name(forge) == name)
    }
}

impl Runners {
    pub fn name(self) -> &'static str {
        match self {
            Runners::Auto => "auto",
            Runners::All => "all",
            Runners::Mine => "mine",
            Runners::None => "none",
        }
    }

    pub fn named(name: &str, forge: Forge) -> Option<Runners> {
        let list: &[Runners] = match forge {
            Forge::GitLab => &[Runners::Auto, Runners::All, Runners::Mine, Runners::None],
            Forge::GitHub => &[Runners::Auto, Runners::None],
        };
        list.iter().copied().find(|r| r.name() == name)
    }
}

impl Pipelines {
    /// A list of projects has no name of its own there, only among the options.
    pub fn name(&self) -> &'static str {
        match self {
            Pipelines::Auto => "auto",
            Pipelines::All => "all",
            Pipelines::Member => "member",
            Pipelines::Mine => "mine",
            Pipelines::None => "none",
            Pipelines::Projects(_) => "listed",
        }
    }

    pub fn named(name: &str, forge: Forge) -> Option<Pipelines> {
        let list = match forge {
            Forge::GitLab => vec![Pipelines::Auto, Pipelines::All, Pipelines::Member, Pipelines::None],
            Forge::GitHub => vec![Pipelines::Auto, Pipelines::Mine, Pipelines::None],
        };
        list.into_iter().find(|p| p.name() == name)
    }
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
pub fn valid_host(host: &str) -> bool {
    host.starts_with(|c: char| c.is_ascii_alphanumeric())
        && host.len() <= 253
        && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c))
}

/// A project's path (`group/project`), safe inside a query.
pub fn valid_project(path: &str) -> bool {
    path.contains('/') && path.len() <= 255 && path.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
}

fn server(v: &Value, at: &str) -> Result<Server, String> {
    let v = v.as_object().ok_or_else(|| format!("{at} isn't an object"))?;
    known(v, &["forge", "host", "label", "auth", "runners", "pipelines"], at)?;
    let forge = text(v, "forge", at)?.and_then(forge_named);
    let forge = forge.ok_or_else(|| format!("{at}: \"forge\" must be \"gitlab\" or \"github\""))?;
    let host = text(v, "host", at)?.unwrap_or_default().to_ascii_lowercase();
    if !valid_host(&host) {
        return Err(format!("{at}: \"host\" must be the server's name, like gitlab.example.com"));
    }
    let auth = match text(v, "auth", at)? {
        None => None,
        Some(name) => {
            let bad = || format!("{at}: \"auth\" must be \"{}\" or \"trayward\"", forge::program(forge));
            Some(Auth::named(name, forge).ok_or_else(bad)?)
        }
    };
    let runners = Runners::named(text(v, "runners", at)?.unwrap_or("auto"), forge).ok_or_else(|| {
        let names = match forge {
            Forge::GitLab => "\"auto\", \"all\", \"mine\" or \"none\"",
            Forge::GitHub => "\"auto\" or \"none\" for GitHub",
        };
        format!("{at}: \"runners\" must be {names}")
    })?;
    let pipelines = match v.get("pipelines") {
        None | Some(Value::Null) => Pipelines::Auto,
        Some(v) => match (v.as_str().and_then(|s| Pipelines::named(s, forge)), forge) {
            (Some(named), _) => named,
            (None, Forge::GitLab) => {
                let list = texts(v).filter(|l| l.len() <= MAX_PROJECTS && l.iter().all(|p| valid_project(p)));
                Pipelines::Projects(list.ok_or_else(|| {
                    format!(
                        "{at}: \"pipelines\" must be \"auto\", \"all\", \"member\", \"none\" or a list of up to \
                         {MAX_PROJECTS} projects like \"group/project\""
                    )
                })?)
            }
            (None, Forge::GitHub) => {
                let list = texts(v).filter(|l| l.len() <= MAX_REPOS && l.iter().all(|p| crate::github::valid_repo(p)));
                Pipelines::Projects(list.ok_or_else(|| {
                    format!(
                        "{at}: \"pipelines\" must be \"auto\", \"mine\", \"none\" or a list of up to {MAX_REPOS} \
                         repositories like \"owner/repository\""
                    )
                })?)
            }
        },
    };
    let found = Server::new(forge, &host);
    let label = text(v, "label", at)?.map_or(found.label, String::from);
    Ok(Server { forge, host, label, auth, runners, pipelines })
}

/// Reads the settings.
pub fn parse(text: &str) -> Result<Config, String> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
    let v = v.as_object().ok_or("not a JSON object")?;
    known(v, &["every", "glab", "gh", "find", "servers"], "the file")?;
    let every = match v.get("every") {
        None | Some(Value::Null) => EVERY,
        Some(n) => every(n.as_u64())?,
    };
    let command = |tool: &str| match v.get(tool) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(c) => texts(c)
            .ok_or_else(|| format!("\"{tool}\" must be a list of texts, like [\"wsl.exe\", \"-e\", \"{tool}\"]")),
    };
    let (glab, gh) = (command("glab")?, command("gh")?);
    let find = match v.get("find") {
        None | Some(Value::Null) => true,
        Some(f) => f.as_bool().ok_or("\"find\" must be true or false")?,
    };
    let list = match v.get("servers") {
        None | Some(Value::Null) => &Vec::new(),
        Some(l) => l.as_array().ok_or("\"servers\" must be a list")?,
    };
    if list.is_empty() && !find {
        return Err("no \"servers\", and with \"find\": false none are looked for".into());
    }
    if list.len() > MAX_SERVERS {
        return Err(format!("{} servers; at most {MAX_SERVERS}", list.len()));
    }
    let mut servers: Vec<Server> = Vec::new();
    for (i, s) in list.iter().enumerate() {
        let s = server(s, &format!("server {}", i + 1))?;
        if servers.iter().any(|known| (known.forge, &known.host) == (s.forge, &s.host)) {
            return Err(format!("server {}: {} is in the list twice", i + 1, s.host));
        }
        servers.push(s);
    }
    Ok(Config { every, glab, gh, find, servers })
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
        assert_eq!(short.servers, [Server::new(Forge::GitLab, "gitlab.example.com")]);
        assert_eq!((short.every, short.servers[0].label.as_str()), (60, "GitLab · gitlab.example.com"));
        assert_eq!(parse("{}"), Ok(Config::default()));
    }

    #[test]
    fn reads_every_setting() {
        let s = one(r#"{"forge":"gitlab","host":"git.example.com:8443","label":"Work",
                "runners":"mine","pipelines":["group/web","group/sub/app"]}"#)
        .unwrap();
        assert_eq!((s.label.as_str(), s.auth, s.runners), ("Work", None, Runners::Mine));
        assert_eq!(s.pipelines.name(), "listed");
        let c = parse(r#"{"glab":["wsl.exe","-e","glab"],"find":false,"servers":[{"forge":"gitlab","host":"a"}]}"#);
        assert_eq!(c.map(|c| (c.glab.len(), c.find)), Ok((3, false)));
        assert_eq!(s.pipelines, Pipelines::Projects(vec!["group/web".into(), "group/sub/app".into()]));
        let s = one(r#"{"forge":"gitlab","host":"a.example","auth":"trayward","runners":"all","pipelines":"all"}"#);
        assert_eq!(
            s.map(|s| (s.auth, s.runners, s.pipelines)),
            Ok((Some(Auth::Trayward), Runners::All, Pipelines::All))
        );
        let s = one(r#"{"forge":"gitlab","host":"a.example","runners":"none","pipelines":"member"}"#).unwrap();
        assert_eq!((s.runners, s.pipelines), (Runners::None, Pipelines::Member));
        assert_eq!(parse(r#"{"every":30,"servers":[{"forge":"gitlab","host":"a"}]}"#).unwrap().every, 30);
    }

    #[test]
    fn github_has_names_of_its_own() {
        let github = |rest: &str| one(&format!(r#"{{"forge":"github","host":"GitHub.com"{rest}}}"#));
        let s = github("").unwrap();
        assert_eq!(s, Server::new(Forge::GitHub, GITHUB));
        assert_eq!(s.label, "GitHub");
        assert_eq!(Server::new(Forge::GitHub, "git.example.com").label, "GitHub · git.example.com");
        let s = github(r#","auth":"gh","runners":"none","pipelines":"mine""#).unwrap();
        assert_eq!((s.auth, s.runners, s.pipelines), (Some(Auth::Tool), Runners::None, Pipelines::Mine));
        let s = github(r#","pipelines":["me/app"]"#).unwrap();
        assert_eq!(s.pipelines, Pipelines::Projects(vec!["me/app".into()]));
        for (rest, says) in [
            (r#","auth":"glab""#, "\"gh\""),
            (r#","runners":"all""#, "for GitHub"),
            (r#","pipelines":"member""#, "owner/repository"),
            (r#","pipelines":["group/sub/app"]"#, "owner/repository"),
        ] {
            assert!(github(rest).unwrap_err().contains(says), "{rest}");
        }
        let c = parse(r#"{"gh":["wsl.exe","-e","gh"]}"#).unwrap();
        assert_eq!((c.command(Forge::GitHub).len(), c.command(Forge::GitLab).len()), (3, 0));
        // One of each kind on the same host are two.
        let two = r#"{"servers":[{"forge":"github","host":"a"},{"forge":"gitlab","host":"a"}]}"#;
        assert_eq!(parse(two).unwrap().servers.len(), 2);
    }

    #[test]
    fn says_what_is_wrong_and_where() {
        let bad = |s: &str| parse(s).unwrap_err();
        assert!(bad("{").starts_with("not valid JSON"));
        assert!(bad("[]").contains("object"));
        assert!(bad(r#"{"find":false}"#).contains("servers"));
        assert!(bad(r#"{"find":1}"#).contains("true or false"));
        assert!(bad(r#"{"servers":{}}"#).contains("a list"));
        assert!(bad(r#"{"glab":"wsl glab"}"#).contains("list of texts"));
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
        assert!(row(r#""pipelines":"listed""#).contains("group/project"));
        assert!(one("5").unwrap_err().contains("isn't an object"));
        assert!(one(r#"{"forge":"gitea","host":"a.example"}"#).unwrap_err().contains("\"github\""));
        assert!(one(r#"{"host":"a.example"}"#).unwrap_err().contains("forge"));
        for host in ["", "-x", "https://a.example", "a b", "a/b"] {
            assert!(one(&format!(r#"{{"forge":"gitlab","host":"{host}"}}"#)).unwrap_err().contains("host"), "{host}");
        }
    }
}
