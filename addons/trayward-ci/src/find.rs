//! Which servers there are: those in the settings file, those Trayward has a token for, and the one
//! each tool is logged in to: glab's default server, and github.com for gh. Only that one: asking
//! a tool about all of its servers would send a token meant for one of them to the others, where a
//! wrapper or an environment variable (`GITLAB_TOKEN`) sets it.

use crate::config::{Auth, Config, GITHUB, Server, valid_host};
use crate::output::Notes;
use crate::tool::program;
use std::path::Path;
use std::time::Duration;
use trayward_core::forge::{self, Forge};
use trayward_core::os;

/// A server that doesn't answer keeps the tool waiting for half a minute.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(45);

/// A server's kind and name.
pub type Host = (Forge, String);

/// A server, and the logins there are for it: at least one.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub server: Server,
    pub logins: Vec<Auth>,
}

impl Known {
    /// The login that's used unless the user picks another: Trayward's token, as it needs nothing more.
    pub fn login(&self) -> Auth {
        self.server.auth.or(self.logins.first().copied()).unwrap_or(Auth::Tool)
    }
}

/// A server this program wrote a file for before, and the logins it knew there.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub host: Host,
    pub logins: Vec<Auth>,
}

/// Puts together what was found: the listed ones first. `tools`: where glab and gh are logged in.
/// `kept`: those of files written before, with their logins, so a login that's locked just now
/// doesn't make its server go away.
///
/// A tool's own login counts only where it was found, or the settings file lists the server: one that
/// was known by Trayward's token alone says so when the token is gone. With the tool's login it could
/// get another server's token (a wrapper or `GITLAB_TOKEN` sets one for all).
pub fn servers(config: &Config, tokens: &[Host], tools: &[Host], kept: &[Kept]) -> Vec<Known> {
    let mut list = config.servers.clone();
    let is = |s: &Server, (forge, host): &Host| s.forge == *forge && s.host == *host;
    if config.find {
        let hosts = tokens.iter().chain(tools).chain(kept.iter().map(|k| &k.host));
        for host in hosts.filter(|(_, h)| valid_host(h)) {
            if !list.iter().any(|s| is(s, host)) {
                list.push(Server::new(host.0, &host.1));
            }
        }
    }
    let known = |server: Server| {
        let this = |host: &Host| is(&server, host);
        let listed = config.servers.iter().any(|s| s.forge == server.forge && s.host == server.host)
            && server.auth != Some(Auth::Trayward);
        let before = kept.iter().any(|k| this(&k.host) && k.logins.contains(&Auth::Tool));
        let mut logins = Vec::new();
        if tokens.iter().any(this) {
            logins.push(Auth::Trayward);
        }
        if listed || before || tools.iter().any(this) {
            logins.push(Auth::Tool);
        }
        if logins.is_empty() {
            logins.push(Auth::Trayward);
        }
        Known { server, logins }
    };
    list.into_iter().map(known).collect()
}

/// The hosts Trayward keeps a token for, by the entries' names: no token is read. While the keyring
/// is locked, those it had one for (`kept`).
pub fn tokens(kept: &[Kept]) -> Vec<Host> {
    let mut hosts = Vec::new();
    for forge in [Forge::GitLab, Forge::GitHub] {
        let start = forge::token_target(forge, "");
        let mut found: Vec<String> =
            os::secret::list(&start).iter().filter_map(|t| Some(t.strip_prefix(&start)?.to_string())).collect();
        if os::secret::locked() {
            let had = kept.iter().filter(|k| k.host.0 == forge && k.logins.contains(&Auth::Trayward));
            found.extend(had.map(|k| k.host.1.clone()));
        }
        found.sort();
        found.dedup();
        hosts.extend(found.into_iter().map(|h| (forge, h)));
    }
    hosts
}

/// What the tool says to `args`, when that worked.
fn say(forge: Forge, command: &[String], args: &[&str]) -> Option<String> {
    let (path, first) = program(forge, command).ok()?;
    let args: Vec<&str> = first.into_iter().chain(args.iter().copied()).collect();
    let out = os::run(path.as_os_str(), &args, LOGIN_TIMEOUT).ok()?;
    (out.complete && out.success).then(|| out.stdout_text())
}

/// The server a tool has its login for, and whether it's logged in there: asking that is a request
/// to the server.
#[derive(Debug)]
pub struct ToolDefault {
    pub forge: Forge,
    host: Option<String>,
    /// None: not known yet.
    login: Option<bool>,
}

impl ToolDefault {
    /// glab's by its settings, github.com for gh: no server is asked.
    pub fn read(forge: Forge, config: &Config) -> ToolDefault {
        let command = config.command(forge);
        let host = match forge {
            _ if !config.find => None,
            Forge::GitLab => say(forge, command, &["config", "get", "host"]).and_then(|t| host_of(&t)),
            Forge::GitHub => program(forge, command).ok().map(|_| GITHUB.to_string()),
        };
        ToolDefault { forge, host, login: None }
    }

    /// The server, when the tool is logged in there. It's asked once, and not at all where that's known
    /// from before (`kept`), nor while the server may not be asked (`may_ask`): later then.
    pub fn logged_in(&mut self, command: &[String], kept: &[Kept], may_ask: impl Fn(&Host) -> bool) -> Option<Host> {
        let host = (self.forge, self.host.clone()?);
        if self.login.is_none() {
            if kept.iter().any(|k| k.host == host && k.logins.contains(&Auth::Tool)) {
                self.login = Some(true);
            } else if may_ask(&host) {
                self.login = Some(say(self.forge, command, &["auth", "status", "--hostname", &host.1]).is_some());
            }
        }
        self.login.filter(|yes| *yes).map(|_| host)
    }
}

/// The host in what `glab config get host` says; it may be written as an address.
fn host_of(text: &str) -> Option<String> {
    let host = text.trim().trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
    let host = host.to_ascii_lowercase();
    valid_host(&host).then_some(host)
}

/// The servers this program wrote a file for in Trayward's folder, by the files' names.
pub fn kept(dir: &Path) -> Vec<Kept> {
    let ours = |name: &str| name.starts_with("trayward-ci-") && name.ends_with(".json");
    let files = std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok);
    let mut paths: Vec<_> = files.filter(|f| f.file_name().to_str().is_some_and(ours)).map(|f| f.path()).collect();
    paths.sort();
    let notes = |path| Some(Notes::read(&std::fs::read_to_string(path).ok()?));
    let known = paths.into_iter().filter_map(notes).filter(|n| valid_host(&n.host));
    known.map(|n| Kept { host: (n.forge, n.host), logins: n.logins }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Pipelines, parse};
    use Forge::{GitHub, GitLab};

    fn hosts(list: &[Known]) -> Vec<(&str, &[Auth])> {
        list.iter().map(|k| (k.server.host.as_str(), k.logins.as_slice())).collect()
    }

    fn lab(host: &str) -> Host {
        (GitLab, host.to_string())
    }

    fn was(host: &str, logins: &[Auth]) -> Kept {
        Kept { host: lab(host), logins: logins.to_vec() }
    }

    #[test]
    fn finds_the_servers_there_is_a_login_for() {
        use Auth::{Tool, Trayward};
        let none = Config::default();
        assert_eq!(servers(&none, &[], &[], &[]), []);
        let tokens = [lab("a.example"), lab("b.example"), lab("not a host")];
        let kept = [was("b.example", &[Trayward]), was("c.example", &[Tool])];
        let list = servers(&none, &tokens, &[lab("a.example")], &kept);
        let want: [(&str, &[Auth]); 3] =
            [("a.example", &[Trayward, Tool]), ("b.example", &[Trayward]), ("c.example", &[Tool])];
        assert_eq!(hosts(&list), want);
        assert_eq!((list[0].login(), list[2].login()), (Trayward, Tool));
        // glab's login was there before, and is locked now.
        let kept = [was("a.example", &[Trayward, Tool])];
        assert_eq!(hosts(&servers(&none, &[lab("a.example")], &[], &kept)), [("a.example", &[Trayward, Tool][..])]);
        // Trayward's token is gone, or its keyring isn't there yet: never glab's login instead,
        // which could send another server's token there.
        let kept = [was("a.example", &[Trayward]), was("b.example", &[])];
        let want: [(&str, &[Auth]); 2] = [("a.example", &[Trayward]), ("b.example", &[Trayward])];
        assert_eq!(hosts(&servers(&none, &[], &[], &kept)), want);
        assert_eq!(hosts(&servers(&none, &[], &[lab("a.example")], &kept))[0], ("a.example", &[Tool][..]));
    }

    /// A login of one kind is none of the other's, on the same host too.
    #[test]
    fn github_and_gitlab_are_kept_apart() {
        let hub = |host: &str| (GitHub, host.to_string());
        let list = servers(&Config::default(), &[lab("a.example")], &[hub("a.example"), hub(GITHUB)], &[]);
        let forges: Vec<Forge> = list.iter().map(|k| k.server.forge).collect();
        assert_eq!(forges, [GitLab, GitHub, GitHub]);
        assert_eq!((list[0].logins.as_slice(), list[1].logins.as_slice()), (&[Auth::Trayward][..], &[Auth::Tool][..]));
        assert_eq!(list[2].server.label, "GitHub");
    }

    #[test]
    fn the_settings_file_comes_first() {
        let config = |rest: &str| {
            let one = r#"{"forge":"gitlab","host":"b.example","auth":"glab","pipelines":["g/web"]}"#;
            parse(&format!(r#"{{{rest}"servers":[{one}]}}"#)).unwrap()
        };
        let tokens = [lab("a.example"), lab("b.example")];
        let list = servers(&config(""), &tokens, &[], &[]);
        assert_eq!(hosts(&list).iter().map(|(h, _)| *h).collect::<Vec<_>>(), ["b.example", "a.example"]);
        assert_eq!((list[0].login(), list[0].logins.len()), (Auth::Tool, 2));
        assert_eq!(list[0].server.pipelines, Pipelines::Projects(vec!["g/web".into()]));
        assert_eq!(servers(&config(r#""find":false,"#), &tokens, &[lab("c.example")], &[]).len(), 1);
    }

    #[test]
    fn reads_the_default_server_of_each_tool() {
        assert_eq!(host_of("GitLab.example.com\n").as_deref(), Some("gitlab.example.com"));
        assert_eq!(host_of("https://gitlab.example.com/\n").as_deref(), Some("gitlab.example.com"));
        assert_eq!((host_of(""), host_of("-x"), host_of("two words")), (None, None, None));
        let gone = vec!["trayward-no-such-program".to_string()];
        let config = Config { glab: gone.clone(), gh: gone, ..Config::default() };
        assert_eq!((ToolDefault::read(GitLab, &config).host, ToolDefault::read(GitHub, &config).host), (None, None));
        // Any program that's there: that gh is says where it asks.
        let there = if cfg!(windows) { "cmd" } else { "sh" };
        let config = Config { gh: vec![there.into()], ..config };
        assert_eq!(ToolDefault::read(GitHub, &config).host.as_deref(), Some(GITHUB));
        assert_eq!(ToolDefault::read(GitHub, &Config { find: false, ..config }).host, None);
    }

    /// Whether a tool is logged in is asked of the server: not when it's known, nor while the server
    /// is switched off or wants to be left alone.
    #[test]
    fn a_server_that_may_not_be_asked_is_not() {
        let gone = ["trayward-no-such-program".to_string()];
        let new = || ToolDefault { forge: GitLab, host: Some("a.example".into()), login: None };
        let kept = [was("a.example", &[Auth::Tool])];
        assert_eq!(new().logged_in(&gone, &kept, |_| panic!("known already")), Some(lab("a.example")));
        let mut later = new();
        assert_eq!(later.logged_in(&gone, &[], |_| false), None);
        assert_eq!(later.login, None);
        assert_eq!(later.logged_in(&gone, &[], |h| *h == lab("a.example")), None);
        assert_eq!(later.login, Some(false));
        assert_eq!(later.logged_in(&gone, &[], |_| panic!("asked once")), None);
        assert_eq!(ToolDefault { host: None, ..new() }.logged_in(&gone, &kept, |_| true), None);
    }
}
