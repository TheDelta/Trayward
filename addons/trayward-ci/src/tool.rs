//! Asking a server through its own command-line tool, `glab` or `gh`: with the tool's login, or
//! with the token the user gave Trayward. And reading what it writes with `--include`: the answer's
//! status and headers, then its body.

use crate::config::Auth;
use crate::status::{Failure, other};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;
use trayward_core::forge::{self, Forge};
use trayward_core::os;

/// A request that takes longer is given up.
const TIMEOUT: Duration = Duration::from_secs(40);

/// The program `command` names, and its first arguments; without one the forge's tool from PATH.
pub fn program(forge: Forge, command: &[String]) -> Result<(PathBuf, Vec<&str>), String> {
    let (name, first) = match command.split_first() {
        Some((name, first)) => (name.as_str(), first),
        None => (forge::program(forge), Default::default()),
    };
    let path = os::find_program(name.strip_suffix(".exe").unwrap_or(name));
    Ok((path.ok_or_else(|| format!("{name}: program not found"))?, first.iter().map(String::as_str).collect()))
}

/// A server, asked through its tool.
pub struct Tool<'a> {
    forge: Forge,
    host: &'a str,
    /// The program and its first arguments; none of its own: the tool from PATH.
    command: &'a [String],
    token: Option<String>,
}

impl<'a> Tool<'a> {
    pub fn new(forge: Forge, host: &'a str, auth: Auth, command: &'a [String]) -> Result<Tool<'a>, Failure> {
        match auth {
            Auth::Tool => Ok(Tool { forge, host, command, token: None }),
            // The token goes to the tool itself, and to no other program.
            Auth::Trayward => {
                let token = os::secret::read(&forge::token_target(forge, host));
                let missing = || {
                    let locked = os::secret::locked();
                    let why = if locked {
                        "the keyring with Trayward's token is locked"
                    } else {
                        "Trayward has no token for it (Settings → GitLab and GitHub)"
                    };
                    other(why)
                };
                Ok(Tool { forge, host, command: &[], token: Some(token.ok_or_else(missing)?) })
            }
        }
    }

    /// `glab api <args>` or `gh api <args>`: the server's answer, whatever it says.
    pub fn api(&self, args: &[&str]) -> Result<Answer, Failure> {
        let (program, mut all) = program(self.forge, self.command).map_err(other)?;
        // --include: the answer's status and headers come first (a rate limit says how long).
        all.extend(["api", "--hostname", self.host, "--include"]);
        all.extend(args);
        let token = self.token.as_deref();
        let env = token.map(|t| forge::token_env(self.forge, self.host, t)).unwrap_or_default();
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let out = os::run_env(program.as_os_str(), &all, &env, TIMEOUT);
        let out = out.map_err(|e| self.hide(other(e)))?;
        if !out.complete {
            return Err(other("no answer in time"));
        }
        Answer::read(&out.stdout_text(), &out.stderr_text()).map_err(|e| self.hide(e))
    }

    /// `failure` without a token in it.
    pub fn hide(&self, failure: Failure) -> Failure {
        match failure {
            Failure::Other(text) => Failure::Other(forge::redact(&text, self.token.as_deref())),
            limited @ Failure::Limited(_) => limited,
        }
    }
}

/// A server's answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub status: u16,
    head: String,
    /// Null when it isn't JSON.
    pub body: Value,
}

impl Answer {
    /// The answer in what the tool wrote, or why there's none.
    pub fn read(stdout: &str, stderr: &str) -> Result<Answer, Failure> {
        // Without a status line there was no answer: the tool says why, on its last line.
        let said = || {
            let line = stderr.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("no answer");
            other(line.strip_prefix("glab: ").or_else(|| line.strip_prefix("gh: ")).unwrap_or(line))
        };
        let text = stdout.replace("\r\n", "\n");
        // One without a body may end with its headers.
        let (head, body) = text.split_once("\n\n").unwrap_or((text.trim_end(), ""));
        if !head.starts_with("HTTP/") {
            return Err(said());
        }
        let status = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or_else(said)?;
        // The first JSON value only: the tool may add its own line to it.
        let body = serde_json::Deserializer::from_str(body).into_iter::<Value>().next().and_then(Result::ok);
        Ok(Answer { status, head: head.to_string(), body: body.unwrap_or_default() })
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        let lines = self.head.lines().filter_map(|l| l.split_once(':'));
        lines.filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim()).next()
    }

    /// A header that is a number.
    pub fn number(&self, name: &str) -> Option<i64> {
        self.header(name)?.parse().ok()
    }

    /// The failure this answer is, with the server's `message`, if it has one.
    pub fn failure(&self, message: Option<&str>) -> Failure {
        let status = self.status;
        match status {
            401 => other(format!("{status}: not logged in, or the token is no longer valid")),
            _ => other(format!("{status}: {}", message.unwrap_or("no reason given"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_an_answer() {
        let a = Answer::read("HTTP/2.0 200 OK\r\nETag: W/\"ab:c\"\r\nX-Left: 12\r\n\r\n{\"a\":1}gh: more", "").unwrap();
        assert_eq!((a.status, a.body.clone()), (200, json!({ "a": 1 })));
        assert_eq!((a.header("etag"), a.number("x-left"), a.number("etag")), (Some("W/\"ab:c\""), Some(12), None));
        let a = Answer::read("HTTP/2.0 304 Not Modified\r\nETag: x\r\n", "gh: HTTP 304").unwrap();
        assert_eq!((a.status, a.header("ETag"), &a.body), (304, Some("x"), &Value::Null));
        assert_eq!(
            Answer::read("", "\nlocked: github isn't unlocked\n\n"),
            Err(other("locked: github isn't unlocked"))
        );
        assert_eq!(Answer::read("", "gh: no such host"), Err(other("no such host")));
        assert_eq!(Answer::read("HTTP/2.0 huh\n\n{}", ""), Err(other("no answer")));
        assert_eq!(Answer::read("Welcome\n\nHTTP/2.0 200 OK", ""), Err(other("no answer")));
    }

    #[test]
    fn a_program_that_is_not_there_says_so() {
        let command = ["trayward-no-such-program.exe".to_string(), "gh".into()];
        let tool = Tool::new(Forge::GitHub, "github.com", Auth::Tool, &command).ok().unwrap();
        assert_eq!(tool.api(&["user"]), Err(other("trayward-no-such-program.exe: program not found")));
        let secret = Tool { token: Some("mine-0123".into()), ..tool };
        assert_eq!(secret.hide(other("bad mine-0123, ghp_abc")), other("bad [token], [token]"));
    }
}
