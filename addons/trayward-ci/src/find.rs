//! Which servers there are: those in the settings file, those Trayward has a token for, and glab's
//! default one when it's logged in there. Only that one: asking glab about all of its servers would
//! send a token meant for one of them to the others, where a wrapper or `GITLAB_TOKEN` sets it.

use crate::config::{Auth, Config, Server, valid_host};
use crate::gitlab::program;
use crate::output::Notes;
use std::path::Path;
use std::time::Duration;
use trayward_core::forge::{self, Forge};
use trayward_core::os;

/// A server that doesn't answer keeps glab waiting for half a minute.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(45);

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
    pub host: String,
    pub logins: Vec<Auth>,
}

/// Puts together what was found: the listed ones first. `kept`: those of files written before,
/// with their logins, so a login that's locked just now doesn't make its server go away.
///
/// glab's own login counts only where it was found, or the settings file lists the server: one that
/// was known by Trayward's token alone says so when the token is gone. With glab's login it could
/// get another server's token (a wrapper or `GITLAB_TOKEN` sets one for all).
pub fn servers(config: &Config, tokens: &[String], glab: Option<&str>, kept: &[Kept]) -> Vec<Known> {
    let mut list = config.servers.clone();
    if config.find {
        let hosts = tokens.iter().map(String::as_str).chain(glab).chain(kept.iter().map(|k| k.host.as_str()));
        for host in hosts.filter(|h| valid_host(h)) {
            if !list.iter().any(|s| s.host == host) {
                list.push(Server::new(host));
            }
        }
    }
    let known = |server: Server| {
        let host = server.host.as_str();
        let listed = config.servers.iter().any(|s| s.host == host) && server.auth != Some(Auth::Trayward);
        let before = kept.iter().any(|k| k.host == host && k.logins.contains(&Auth::Tool));
        let mut logins = Vec::new();
        if tokens.iter().any(|h| h == host) {
            logins.push(Auth::Trayward);
        }
        if listed || before || glab == Some(host) {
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
pub fn tokens(kept: &[Kept]) -> Vec<String> {
    let start = forge::token_target(Forge::GitLab, "");
    let mut hosts: Vec<String> =
        os::secret::list(&start).iter().filter_map(|t| Some(t.strip_prefix(&start)?.to_string())).collect();
    if os::secret::locked() {
        hosts.extend(kept.iter().filter(|k| k.logins.contains(&Auth::Trayward)).map(|k| k.host.clone()));
    }
    hosts.sort();
    hosts.dedup();
    hosts
}

/// What `command` says to `args`, when that worked.
fn glab(command: &[String], args: &[&str]) -> Option<String> {
    let (path, first) = program(command).ok()?;
    let args: Vec<&str> = first.into_iter().chain(args.iter().copied()).collect();
    let out = os::run(path.as_os_str(), &args, LOGIN_TIMEOUT).ok()?;
    (out.complete && out.success).then(|| out.stdout_text())
}

/// glab's default server, and whether it's logged in there: asking that is a request to the server.
#[derive(Debug, Default)]
pub struct GlabDefault {
    host: Option<String>,
    /// None: not known yet.
    login: Option<bool>,
}

impl GlabDefault {
    /// By glab's settings: no server is asked.
    pub fn read(command: &[String]) -> GlabDefault {
        GlabDefault { host: glab(command, &["config", "get", "host"]).and_then(|t| host_of(&t)), login: None }
    }

    /// The server, when glab is logged in there. It's asked once, and not at all where that's known
    /// from before (`kept`), nor while the server may not be asked (`may_ask`): later then.
    pub fn logged_in(&mut self, command: &[String], kept: &[Kept], may_ask: impl Fn(&str) -> bool) -> Option<&str> {
        let host = self.host.as_deref()?;
        if self.login.is_none() {
            if kept.iter().any(|k| k.host == host && k.logins.contains(&Auth::Tool)) {
                self.login = Some(true);
            } else if may_ask(host) {
                self.login = Some(glab(command, &["auth", "status", "--hostname", host]).is_some());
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
    known.map(|n| Kept { host: n.host, logins: n.logins }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Pipelines, parse};

    fn hosts(list: &[Known]) -> Vec<(&str, &[Auth])> {
        list.iter().map(|k| (k.server.host.as_str(), k.logins.as_slice())).collect()
    }

    #[test]
    fn finds_the_servers_there_is_a_login_for() {
        use Auth::{Tool, Trayward};
        let none = Config::default();
        assert_eq!(servers(&none, &[], None, &[]), []);
        let tokens = ["a.example".to_string(), "b.example".into(), "not a host".into()];
        let was = |host: &str, logins: &[Auth]| Kept { host: host.into(), logins: logins.to_vec() };
        let kept = [was("b.example", &[Trayward]), was("c.example", &[Tool])];
        let list = servers(&none, &tokens, Some("a.example"), &kept);
        let want: [(&str, &[Auth]); 3] =
            [("a.example", &[Trayward, Tool]), ("b.example", &[Trayward]), ("c.example", &[Tool])];
        assert_eq!(hosts(&list), want);
        assert_eq!((list[0].login(), list[2].login()), (Trayward, Tool));
        // glab's login was there before, and is locked now.
        let kept = [was("a.example", &[Trayward, Tool])];
        assert_eq!(hosts(&servers(&none, &["a.example".into()], None, &kept)), [("a.example", &[Trayward, Tool][..])]);
        // Trayward's token is gone, or its keyring isn't there yet: never glab's login instead,
        // which could send another server's token there.
        let kept = [was("a.example", &[Trayward]), was("b.example", &[])];
        let want: [(&str, &[Auth]); 2] = [("a.example", &[Trayward]), ("b.example", &[Trayward])];
        assert_eq!(hosts(&servers(&none, &[], None, &kept)), want);
        assert_eq!(hosts(&servers(&none, &[], Some("a.example"), &kept))[0], ("a.example", &[Tool][..]));
    }

    #[test]
    fn the_settings_file_comes_first() {
        let config = |rest: &str| {
            let one = r#"{"forge":"gitlab","host":"b.example","auth":"glab","pipelines":["g/web"]}"#;
            parse(&format!(r#"{{{rest}"servers":[{one}]}}"#)).unwrap()
        };
        let tokens = ["a.example".to_string(), "b.example".into()];
        let list = servers(&config(""), &tokens, None, &[]);
        assert_eq!(hosts(&list).iter().map(|(h, _)| *h).collect::<Vec<_>>(), ["b.example", "a.example"]);
        assert_eq!((list[0].login(), list[0].logins.len()), (Auth::Tool, 2));
        assert_eq!(list[0].server.pipelines, Pipelines::Projects(vec!["g/web".into()]));
        assert_eq!(servers(&config(r#""find":false,"#), &tokens, Some("c.example"), &[]).len(), 1);
    }

    #[test]
    fn reads_the_default_server_of_glab() {
        assert_eq!(host_of("GitLab.example.com\n").as_deref(), Some("gitlab.example.com"));
        assert_eq!(host_of("https://gitlab.example.com/\n").as_deref(), Some("gitlab.example.com"));
        assert_eq!((host_of(""), host_of("-x"), host_of("two words")), (None, None, None));
        assert_eq!(GlabDefault::read(&["trayward-no-such-program".into()]).host, None);
    }

    /// Whether glab is logged in is asked of the server: not when it's known, nor while the server
    /// is switched off or wants to be left alone.
    #[test]
    fn a_server_that_may_not_be_asked_is_not() {
        let gone = ["trayward-no-such-program".to_string()];
        let new = || GlabDefault { host: Some("a.example".into()), login: None };
        let kept = [Kept { host: "a.example".into(), logins: vec![Auth::Tool] }];
        assert_eq!(new().logged_in(&gone, &kept, |_| panic!("known already")), Some("a.example"));
        let mut later = new();
        assert_eq!(later.logged_in(&gone, &[], |_| false), None);
        assert_eq!(later.login, None);
        assert_eq!(later.logged_in(&gone, &[], |h| h == "a.example"), None);
        assert_eq!(later.login, Some(false));
        assert_eq!(later.logged_in(&gone, &[], |_| panic!("asked once")), None);
        assert_eq!(GlabDefault::default().logged_in(&gone, &kept, |_| true), None);
    }
}
