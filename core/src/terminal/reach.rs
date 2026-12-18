//! The pane a session's Claude Code runs in when it's no tmux pane (`tmux::resolve` finds
//! those), on Linux: a GNU screen window, a kitty window or a WezTerm pane, named in its
//! process's environment and checked with that terminal's program, so keys never go to another
//! one. The innermost comes first: a screen in kitty is typed into through screen. Other
//! terminals take no keys from outside.

use super::Typed;
use super::pane::{Kind, Pane};
use super::tmux::{Shell, left};
use super::{gnu_screen, kitty, wezterm};
use crate::i18n::t;
use std::time::Instant;

/// A process's environment, as `/proc/<pid>/environ` holds it: `NAME=value`, each ended by a
/// zero byte.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Env(Vec<(String, String)>);

impl Env {
    pub fn parse(bytes: &[u8]) -> Env {
        let vars = bytes.split(|b| *b == 0).filter_map(|var| {
            let var = String::from_utf8_lossy(var);
            let (name, value) = var.split_once('=')?;
            Some((name.to_string(), value.to_string()))
        });
        Env(vars.collect())
    }

    /// Variable `name`'s value (the first, if it's there twice).
    pub fn var(&self, name: &str) -> Option<String> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone())
    }
}

/// The environment of process `pid`: only a process of this user's (its `/proc` folder is
/// theirs; the kernel shows no other's anyway).
pub fn environ(pid: u32) -> Option<Env> {
    let dir = format!("/proc/{pid}");
    own(&dir).then(|| std::fs::read(format!("{dir}/environ")).ok()).flatten().map(|b| Env::parse(&b))
}

#[cfg(unix)]
fn own(dir: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(dir), std::fs::metadata("/proc/self")) {
        (Ok(it), Ok(me)) => it.uid() == me.uid(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn own(_: &str) -> bool {
    false
}

/// Process `pid` and its parents, upwards: each one's pid and name (as `/proc/<pid>/stat` says;
/// 64 at most).
pub fn ancestors(pid: u32) -> Vec<(u32, String)> {
    let mut up = Vec::new();
    let mut at = pid;
    while at > 1 && up.len() < 64 {
        let Some(stat) =
            std::fs::read_to_string(format!("/proc/{at}/stat")).ok().and_then(|s| crate::os::proc_stat::parse(&s))
        else {
            break;
        };
        up.push((at, stat.name));
        at = stat.parent;
    }
    up
}

/// The panes an environment names, innermost first: a screen window, a kitty window, a WezTerm
/// pane (each its place and the pane there).
pub fn named(env: &Env) -> Vec<(Kind, String, String)> {
    let var = |name: &str| env.var(name);
    let found = [
        (Kind::Screen, gnu_screen::named(var)),
        (Kind::Kitty, kitty::named(var)),
        (Kind::WezTerm, wezterm::named(var)),
    ];
    found.into_iter().filter_map(|(kind, at)| at.map(|(place, pane)| (kind, place, pane))).collect()
}

/// What a terminal's program says of its panes: `None` if it didn't answer in time (asked again
/// later); an empty answer if it ran but failed (remote control off, not installed): not this
/// terminal.
fn asked(shell: &impl Shell, script: &str, place: &str, until: Instant) -> Result<String, Typed> {
    let late = || Typed::Failed(t("it took too long").to_string());
    let time = left(until).ok_or_else(late)?;
    let out = shell.run(script, &[place], &[], time).map_err(Typed::Failed)?;
    if !out.complete {
        return Err(late());
    }
    Ok(if out.success { out.stdout_text() } else { String::new() })
}

/// Whether the pane `kind` names at `place` is process `pid`'s, on terminal `tty`, with its
/// parents `up`. A screen 4 window is the session's but can't be read: that says so.
fn holds(
    shell: &impl Shell,
    (kind, place, pane): (Kind, &str, &str),
    (pid, tty, up): (u32, &str, &[(u32, String)]),
    until: Instant,
) -> Result<bool, Typed> {
    Ok(match kind {
        Kind::Screen if !gnu_screen::holds(pane, up) => false,
        Kind::Screen => match gnu_screen::major(&asked(shell, gnu_screen::VERSION_SCRIPT, place, until)?) {
            Some(major) if major >= gnu_screen::READS_SINCE => true,
            Some(_) => {
                return Err(Typed::Failed(
                    t("typing into GNU screen needs version 5 or newer: version 4 can't show its window's text")
                        .to_string(),
                ));
            }
            None => false,
        },
        Kind::Kitty => kitty::holds(&asked(shell, kitty::LS_SCRIPT, place, until)?, pane, pid, up),
        Kind::WezTerm => wezterm::holds(&asked(shell, wezterm::LIST_SCRIPT, place, until)?, pane, tty),
        Kind::Tmux => false,
    })
}

/// The pane process `pid` (on terminal `tty`) runs in, if it's a screen window, a kitty window or
/// a WezTerm pane its program confirms, found by `until`: unreachable when none is, failed when a
/// program didn't answer in time.
pub fn find<S: Shell + Clone>(shell: &S, pid: u32, tty: &str, until: Instant) -> Result<Pane<S>, Typed> {
    let env = environ(pid).ok_or(Typed::Unreachable)?;
    found_in(shell, &env, (pid, tty, &ancestors(pid)), until)
}

/// The first pane `env` names that its terminal confirms is process `pid`'s (on terminal `tty`,
/// with its parents `up`): [`find`] with what it read of `/proc`.
fn found_in<S: Shell + Clone>(
    shell: &S,
    env: &Env,
    (pid, tty, up): (u32, &str, &[(u32, String)]),
    until: Instant,
) -> Result<Pane<S>, Typed> {
    for (kind, place, pane) in named(env) {
        if holds(shell, (kind, &place, &pane), (pid, tty, up), until)? {
            return Ok(Pane::of(kind, shell.clone(), place, pane, until));
        }
    }
    Err(Typed::Unreachable)
}

/// The terminals' real programs, where they're installed (a file of its own: CI has only some).
#[cfg(test)]
#[cfg(target_os = "linux")]
#[path = "reach_real.rs"]
mod real;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os::Output;
    use std::time::Duration;

    #[test]
    fn reads_an_environment() {
        let env = Env::parse(b"A=1\0STY=12.work\0EMPTY=\0LONE\0A=2\0B=x=y\0");
        assert_eq!(env.var("A").as_deref(), Some("1"));
        assert_eq!(env.var("EMPTY").as_deref(), Some(""));
        assert_eq!(env.var("B").as_deref(), Some("x=y"));
        assert_eq!(env.var("LONE"), None);
        assert_eq!(Env::parse(b""), Env::default());
    }

    #[test]
    fn names_the_innermost_pane_first() {
        let env = Env::parse(
            b"KITTY_WINDOW_ID=3\0KITTY_LISTEN_ON=unix:/tmp/k\0STY=12.work\0WINDOW=1\0WEZTERM_PANE=2\0WEZTERM_UNIX_SOCKET=/tmp/w\0",
        );
        let kinds: Vec<Kind> = named(&env).into_iter().map(|(kind, ..)| kind).collect();
        assert_eq!(kinds, [Kind::Screen, Kind::Kitty, Kind::WezTerm]);
        assert_eq!(named(&Env::parse(b"TERM=xterm\0")), []);
    }

    /// A shell that answers each script as told.
    #[derive(Clone)]
    struct Says(Option<(bool, bool, &'static str)>);

    impl Shell for Says {
        fn run(&self, _: &str, _: &[&str], _: &[(&str, &str)], _: Duration) -> Result<Output, String> {
            let (success, complete, said) = self.0.ok_or("no shell")?;
            Ok(Output { success, complete, stdout: said.as_bytes().to_vec(), stderr: Vec::new() })
        }
    }

    #[test]
    fn asks_the_terminal_whether_the_pane_is_the_sessions() {
        let until = Instant::now() + Duration::from_secs(5);
        let up = [(250, "claude".to_string())];
        let kitty = (Kind::Kitty, "unix:/tmp/k", "2");
        let ls = r#"[{"tabs": [{"windows": [{"id": 2, "pid": 9, "foreground_processes": [{"pid": 250}]}]}]}]"#;
        let session = (250, "/dev/pts/3", &up[..]);
        assert_eq!(holds(&Says(Some((true, true, ls))), kitty, session, until), Ok(true));
        assert_eq!(holds(&Says(Some((false, true, ls))), kitty, session, until), Ok(false), "remote control off");
        assert!(matches!(holds(&Says(Some((true, false, ls))), kitty, session, until), Err(Typed::Failed(_))));
        assert!(matches!(holds(&Says(None), kitty, session, until), Err(Typed::Failed(_))));
        let late = Instant::now();
        assert!(matches!(holds(&Says(Some((true, true, ls))), kitty, session, late), Err(Typed::Failed(_))));
        let wez = (Kind::WezTerm, "/tmp/w", "4");
        let list = r#"[{"pane_id": 4, "tty_name": "/dev/pts/3"}]"#;
        assert_eq!(holds(&Says(Some((true, true, list))), wez, session, until), Ok(true));
        let screen = (Kind::Screen, "-", "250.work#0");
        assert_eq!(holds(&Says(None), screen, session, until), Ok(false), "asks no program: 250 isn't screen");
        // A screen that's a parent: asked which one it is; screen 4 can't be read.
        let up = [(250, "claude".to_string()), (200, "screen".to_string())];
        let (screen, session) = ((Kind::Screen, "-", "200.work#0"), (250, "/dev/pts/3", &up[..]));
        let five = Says(Some((
            true,
            true,
            "Screen version 5.0.3 (build on 2026-11-27 00:00:00)
",
        )));
        assert_eq!(holds(&five, screen, session, until), Ok(true));
        let four = Says(Some((
            true,
            true,
            "Screen version 4.09.01 (GNU) 20-Aug-23
",
        )));
        assert!(matches!(holds(&four, screen, session, until), Err(Typed::Failed(why)) if why.contains("version 5")));
        assert_eq!(holds(&Says(Some((true, true, "what?"))), screen, session, until), Ok(false));
        assert_eq!(holds(&Says(Some((false, true, ""))), screen, session, until), Ok(false), "no screen to ask");
        assert!(matches!(holds(&Says(Some((true, false, ""))), screen, session, until), Err(Typed::Failed(_))));
        assert_eq!(holds(&Says(None), (Kind::Tmux, "/tmp/t", "%1"), session, until), Ok(false));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_only_its_own_users_processes() {
        let me = std::process::id();
        assert!(environ(me).is_some_and(|env| env.var("PATH").is_some() || env.var("HOME").is_some()));
        let up = ancestors(me);
        assert_eq!(up.first().map(|(pid, _)| *pid), Some(me));
        assert!(up.len() >= 2, "{up:?}");
        // No such process; and this process names no terminal of these.
        assert_eq!(environ(u32::MAX), None);
        let never = std::env::vars().any(|(n, _)| ["STY", "KITTY_WINDOW_ID", "WEZTERM_PANE"].contains(&n.as_str()));
        if !never {
            let found = find(&Says(None), me, "/dev/pts/0", Instant::now() + Duration::from_secs(5));
            assert!(matches!(found, Err(Typed::Unreachable)));
        }
    }

    /// No process's environment or parents where there's no `/proc` of it (on Windows, none).
    #[test]
    fn reads_nothing_of_a_missing_process() {
        assert_eq!(environ(u32::MAX), None);
        assert_eq!(ancestors(u32::MAX), Vec::new());
        #[cfg(not(unix))]
        assert_eq!(environ(std::process::id()), None, "no /proc to read");
    }

    /// The pane an environment names, taken when its terminal confirms it, the innermost first;
    /// one a terminal denies is passed over, and one that didn't answer in time is a failure.
    #[test]
    fn takes_the_first_pane_its_terminal_confirms() {
        let until = Instant::now() + Duration::from_secs(5);
        let kind = |found: Result<Pane<Says>, Typed>| found.map(|pane| pane.kind());
        let up = [(250, "claude".to_string()), (200, "screen".to_string())];
        let session = (250, "/dev/pts/3", &up[..]);
        let kitty = Env::parse(b"KITTY_WINDOW_ID=2\0KITTY_LISTEN_ON=unix:/tmp/k\0");
        let ls = r#"[{"tabs": [{"windows": [{"id": 2, "pid": 9, "foreground_processes": [{"pid": 250}]}]}]}]"#;
        assert_eq!(kind(found_in(&Says(Some((true, true, ls))), &kitty, session, until)), Ok(Kind::Kitty));
        let other = r#"[{"tabs": [{"windows": [{"id": 5, "pid": 9, "foreground_processes": [{"pid": 250}]}]}]}]"#;
        let denied = found_in(&Says(Some((true, true, other))), &kitty, session, until);
        assert!(matches!(denied, Err(Typed::Unreachable)), "another window");
        assert!(matches!(found_in(&Says(Some((true, false, ls))), &kitty, session, until), Err(Typed::Failed(_))));
        let wez = Env::parse(b"WEZTERM_PANE=4\0WEZTERM_UNIX_SOCKET=/tmp/w\0");
        let list = r#"[{"pane_id": 4, "tty_name": "/dev/pts/3"}]"#;
        assert_eq!(kind(found_in(&Says(Some((true, true, list))), &wez, session, until)), Ok(Kind::WezTerm));
        let elsewhere = r#"[{"pane_id": 4, "tty_name": "/dev/pts/7"}]"#;
        let denied = found_in(&Says(Some((true, true, elsewhere))), &wez, session, until);
        assert!(matches!(denied, Err(Typed::Unreachable)), "another terminal");
        // A screen inside kitty: the screen, as it's the innermost (screen 5 says so).
        let both = Env::parse(b"KITTY_WINDOW_ID=2\0KITTY_LISTEN_ON=unix:/tmp/k\0STY=200.work\0WINDOW=0\0");
        let five = Says(Some((true, true, "Screen version 5.0.3 (build on 2026-11-27 00:00:00)\n")));
        assert_eq!(kind(found_in(&five, &both, session, until)), Ok(Kind::Screen));
        assert!(matches!(found_in(&Says(None), &Env::default(), session, until), Err(Typed::Unreachable)));
    }
}
