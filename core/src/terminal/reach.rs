//! The pane a session's Claude Code runs in when it's no tmux pane (`tmux::resolve` finds
//! those), on Linux: a GNU screen window, a kitty window or a WezTerm pane, named in its
//! process's environment and confirmed with that terminal's program, so keys never go to
//! another one: the pane must be on the session's own terminal, not only around it (a session
//! on a terminal of its own inside the pane, an editor's or `script`'s, is passed over). The
//! innermost comes first: a screen in kitty is typed into through screen. Other terminals take
//! no keys from outside.

use super::Typed;
use super::pane::{Kind, Pane, Shell, left};
use super::{gnu_screen, kitty, wezterm};
use crate::i18n::{f, t};
use crate::os::{self, Ancestor};
use std::time::Instant;

/// A process's environment, as the system holds it (`os::process_environ`): `NAME=value`, each
/// ended by a zero byte.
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

/// A pane an environment names: which terminal's, where its program reaches it (`place`: a
/// screen's folder of sockets, a kitty's or WezTerm's socket) and which one there (`pane`; a
/// screen's session, whose window screen says). Each checked by its module: plain, as they go to
/// the terminal's program as arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub kind: Kind,
    pub place: String,
    pub pane: String,
}

/// The session's process as a terminal is asked about it: its pid, the terminal it's on
/// (`/dev/pts/3`), and it and its parents, upwards.
#[derive(Clone, Copy, Debug)]
pub struct Process<'a> {
    pub pid: u32,
    pub tty: &'a str,
    pub up: &'a [Ancestor],
}

/// Why no pane was found for a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Missing {
    /// It runs in no terminal that takes keys from outside.
    Unreachable,
    /// It runs in one that can't be used, and why: that stays so while the session runs (GNU
    /// screen 4, a terminal whose program isn't installed).
    Refused(String),
    /// Finding out failed, and why (a program didn't answer in time): asked again later.
    Failed(String),
}

impl From<Missing> for Typed {
    fn from(missing: Missing) -> Typed {
        match missing {
            Missing::Unreachable => Typed::Unreachable,
            Missing::Refused(why) | Missing::Failed(why) => Typed::Failed(why),
        }
    }
}

/// The panes an environment names, innermost first: a screen, a kitty window, a WezTerm pane.
pub fn named(env: &Env) -> Vec<Named> {
    let var = |name: &str| env.var(name);
    let found = [
        (Kind::Screen, gnu_screen::named(var)),
        (Kind::Kitty, kitty::named(var)),
        (Kind::WezTerm, wezterm::named(var)),
    ];
    found.into_iter().filter_map(|(kind, at)| at.map(|(place, pane)| Named { kind, place, pane })).collect()
}

/// What a terminal's program says (`script`, with `args`), asked by `until`: a failure if it
/// didn't answer in time (asked again later); an empty answer if it ran but failed (remote
/// control off, no such session): not this terminal.
fn asked(shell: &impl Shell, script: &str, args: &[&str], until: Instant) -> Result<String, Missing> {
    let late = || Missing::Failed(t("it took too long").to_string());
    let time = left(until).ok_or_else(late)?;
    let out = shell.run(script, args, &[], time).map_err(Missing::Failed)?;
    if !out.complete {
        return Err(late());
    }
    Ok(if out.success { out.stdout_text() } else { String::new() })
}

/// The pane keys go to, if the terminal `named` (read and typed into by `program`) confirms
/// that the session `on` runs there, on its own terminal; none when it doesn't. A screen's
/// window is the one screen says the session's terminal is (found with `marker`, a title no
/// window has); a screen 4 window is the session's but can't be read: refused, with why.
fn confirmed(
    shell: &impl Shell,
    named: &Named,
    program: &str,
    on: &Process<'_>,
    marker: &str,
    until: Instant,
) -> Result<Option<String>, Missing> {
    let Named { kind, place, pane } = named;
    Ok(match kind {
        Kind::Screen if !gnu_screen::holds(pane, on.tty, on.up) => None,
        Kind::Screen => match gnu_screen::major(&asked(shell, gnu_screen::VERSION_SCRIPT, &[program], until)?) {
            Some(major) if major >= gnu_screen::READS_SINCE => {
                let args = [program, place.as_str(), pane.as_str(), on.tty, marker];
                let window = gnu_screen::window(&asked(shell, gnu_screen::WINDOW_SCRIPT, &args, until)?);
                window.map(|window| format!("{pane}#{window}"))
            }
            Some(_) => {
                return Err(Missing::Refused(
                    t("typing into GNU screen needs version 5 or newer: version 4 can't show its window's text")
                        .to_string(),
                ));
            }
            None => None,
        },
        Kind::Kitty => {
            let ls = asked(shell, kitty::LS_SCRIPT, &[program, place], until)?;
            kitty::holds(&ls, pane, on).then(|| pane.clone())
        }
        Kind::WezTerm => {
            let list = asked(shell, wezterm::LIST_SCRIPT, &[program, place], until)?;
            wezterm::holds(&list, pane, on.tty).then(|| pane.clone())
        }
        Kind::Tmux => None,
    })
}

/// Where a terminal's program is installed: its whole path (`os::find_program`).
fn installed(name: &str) -> Option<String> {
    os::find_program(name).map(|path| path.to_string_lossy().into_owned())
}

/// A title no window has: what a screen window is found by.
fn marker() -> String {
    let mut bytes = [0u8; 8];
    if os::random(&mut bytes).is_err() {
        // No randomness: the time and this process, which no window is named after either.
        bytes = (os::now_ms().unsigned_abs() ^ u64::from(std::process::id()).rotate_left(40)).to_le_bytes();
    }
    format!("trayward-{}", os::hex(&bytes))
}

/// The pane process `pid` (on terminal `tty`) runs in, if it's a screen window, a kitty window or
/// a WezTerm pane its program confirms, found by `until`; else why not.
pub fn find<S: Shell + Clone>(shell: &S, pid: u32, tty: &str, until: Instant) -> Result<Pane<S>, Missing> {
    let env = os::process_environ(pid).map(|bytes| Env::parse(&bytes)).ok_or(Missing::Unreachable)?;
    let up = os::process_ancestors(pid);
    found_in(shell, &env, &Process { pid, tty, up: &up }, (installed, &marker()), until)
}

/// The first pane `env` names that its terminal confirms is the session's (`on`): [`find`] with
/// what it read of the system, where the terminals' programs are (`installed`) and the marker.
/// A terminal whose program isn't installed is passed over; if no other is the session's, that's
/// why it's refused.
fn found_in<S: Shell + Clone>(
    shell: &S,
    env: &Env,
    on: &Process<'_>,
    (installed, marker): (fn(&str) -> Option<String>, &str),
    until: Instant,
) -> Result<Pane<S>, Missing> {
    let mut refused = None;
    for named in named(env) {
        let Some(program) = installed(named.kind.program()) else {
            let why = f("{0} isn't installed, which Trayward types into this terminal with", &[&named.kind.program()]);
            refused.get_or_insert(why);
            continue;
        };
        if let Some(pane) = confirmed(shell, &named, &program, on, marker, until)? {
            return Ok(Pane::of(named.kind, shell.clone(), named.place, pane, until).by(Some(program)));
        }
    }
    Err(refused.map_or(Missing::Unreachable, Missing::Refused))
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
        let kinds: Vec<Kind> = named(&env).into_iter().map(|named| named.kind).collect();
        assert_eq!(kinds, [Kind::Screen, Kind::Kitty, Kind::WezTerm]);
        assert_eq!(named(&Env::parse(b"TERM=xterm\0")), []);
    }

    /// What a script was answered with: whether it ran well, to its end, and what it wrote.
    type Answer = (bool, bool, &'static str);

    /// A shell that answers each script as told: by a word the script has in it, the first
    /// that fits; no answer for a script: it can't run.
    #[derive(Clone)]
    struct Says(Vec<(&'static str, Answer)>);

    impl Says {
        /// Every script gets the same answer.
        fn all(answer: Answer) -> Says {
            Says(vec![("", answer)])
        }
    }

    impl Shell for Says {
        fn run(&self, script: &str, _: &[&str], _: &[(&str, &str)], _: Duration) -> Result<Output, String> {
            let (_, (success, complete, said)) =
                self.0.iter().find(|(word, _)| script.contains(word)).ok_or("no shell")?;
            Ok(Output { success: *success, complete: *complete, stdout: said.as_bytes().to_vec(), stderr: Vec::new() })
        }
    }

    fn up(all: &[(u32, &str, &str)]) -> Vec<Ancestor> {
        all.iter()
            .map(|(pid, name, tty)| Ancestor { pid: *pid, name: name.to_string(), tty: Some(tty.to_string()) })
            .collect()
    }

    const FIVE: Answer = (true, true, "Screen version 5.0.3 (build on 2026-11-27 00:00:00)\n");
    const FOUR: Answer = (true, true, "Screen version 4.09.01 (GNU) 20-Aug-23\n");
    const LS: &str = r#"[{"tabs": [{"windows": [{"id": 2, "pid": 9, "foreground_processes": [{"pid": 250}]}]}]}]"#;

    #[test]
    fn asks_the_terminal_whether_the_pane_is_the_sessions() {
        let until = Instant::now() + Duration::from_secs(5);
        let parents = up(&[(250, "claude", "/dev/pts/3")]);
        let on = Process { pid: 250, tty: "/dev/pts/3", up: &parents };
        let ask =
            |shell: &Says, named: &Named, on: &Process<'_>, until| confirmed(shell, named, "/bin/x", on, "m", until);
        let kitty = Named { kind: Kind::Kitty, place: "unix:/tmp/k".into(), pane: "2".into() };
        assert_eq!(ask(&Says::all((true, true, LS)), &kitty, &on, until), Ok(Some("2".into())));
        assert_eq!(ask(&Says::all((false, true, LS)), &kitty, &on, until), Ok(None), "remote control off");
        assert!(matches!(ask(&Says::all((true, false, LS)), &kitty, &on, until), Err(Missing::Failed(_))));
        assert!(matches!(ask(&Says(Vec::new()), &kitty, &on, until), Err(Missing::Failed(_))));
        let late = Instant::now();
        assert!(matches!(ask(&Says::all((true, true, LS)), &kitty, &on, late), Err(Missing::Failed(_))));
        let wez = Named { kind: Kind::WezTerm, place: "/tmp/w".into(), pane: "4".into() };
        let list = r#"[{"pane_id": 4, "tty_name": "/dev/pts/3"}]"#;
        assert_eq!(ask(&Says::all((true, true, list)), &wez, &on, until), Ok(Some("4".into())));
        let screen = Named { kind: Kind::Screen, place: "-".into(), pane: "250.work".into() };
        assert_eq!(ask(&Says(Vec::new()), &screen, &on, until), Ok(None), "asks no program: 250 isn't screen");
        let tmux = Named { kind: Kind::Tmux, place: "/tmp/t".into(), pane: "%1".into() };
        assert_eq!(ask(&Says(Vec::new()), &tmux, &on, until), Ok(None));
    }

    /// A screen that's a parent, with the window's own process on the session's terminal: asked
    /// which screen it is (screen 4 can't be read), and which window the terminal is.
    #[test]
    fn asks_screen_which_window_the_sessions_terminal_is() {
        let until = Instant::now() + Duration::from_secs(5);
        let parents = up(&[(250, "claude", "/dev/pts/3"), (220, "bash", "/dev/pts/3"), (200, "screen", "/dev/pts/1")]);
        let on = Process { pid: 250, tty: "/dev/pts/3", up: &parents };
        let screen = Named { kind: Kind::Screen, place: "-".into(), pane: "200.work".into() };
        let ask = |shell: &Says| confirmed(shell, &screen, "/usr/bin/screen", &on, "trayward-1", until);
        // The window screen says, whatever the environment's number was.
        let third = Says(vec![("-Q windows", (true, true, "3\n")), ("-v", FIVE)]);
        assert_eq!(ask(&third), Ok(Some("200.work#3".into())));
        // No window has the terminal (the marker never showed), or screen said something else.
        let none = Says(vec![("-Q windows", (true, true, "")), ("-v", FIVE)]);
        assert_eq!(ask(&none), Ok(None));
        let odd = Says(vec![("-Q windows", (true, true, "3 (work)\n")), ("-v", FIVE)]);
        assert_eq!(ask(&odd), Ok(None));
        let slow = Says(vec![("-Q windows", (true, false, "")), ("-v", FIVE)]);
        assert!(matches!(ask(&slow), Err(Missing::Failed(_))));
        // Screen 4: the session's, refused for good with why, before any window is asked for.
        let four = Says(vec![("-v", FOUR)]);
        assert!(matches!(ask(&four), Err(Missing::Refused(why)) if why.contains("version 5")));
        assert_eq!(ask(&Says(vec![("-v", (true, true, "what?"))])), Ok(None));
        assert_eq!(ask(&Says(vec![("-v", (false, true, ""))])), Ok(None), "no screen to ask");
        assert!(matches!(ask(&Says(vec![("-v", (true, false, ""))])), Err(Missing::Failed(_))));
        // On a terminal of its own inside the window: no program is asked.
        let nested = Process { tty: "/dev/pts/9", ..on };
        assert_eq!(confirmed(&Says(Vec::new()), &screen, "/usr/bin/screen", &nested, "m", until), Ok(None));
        // The scripts get the program by its path, and the marker; the text of no session.
        assert!(gnu_screen::WINDOW_SCRIPT.contains("-Q windows") && gnu_screen::VERSION_SCRIPT.contains("-v"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_only_its_own_users_processes() {
        let me = std::process::id();
        let never = std::env::vars().any(|(n, _)| ["STY", "KITTY_WINDOW_ID", "WEZTERM_PANE"].contains(&n.as_str()));
        if !never {
            let found = find(&Says(Vec::new()), me, "/dev/pts/0", Instant::now() + Duration::from_secs(5));
            assert!(matches!(found, Err(Missing::Unreachable)));
        }
        let gone = find(&Says(Vec::new()), u32::MAX, "/dev/pts/0", Instant::now() + Duration::from_secs(5));
        assert!(matches!(gone, Err(Missing::Unreachable)), "no such process");
    }

    #[test]
    fn says_why_none_was_found_as_typing_would() {
        assert_eq!(Typed::from(Missing::Unreachable), Typed::Unreachable);
        assert_eq!(Typed::from(Missing::Refused("old".into())), Typed::Failed("old".into()));
        assert_eq!(Typed::from(Missing::Failed("late".into())), Typed::Failed("late".into()));
        // A marker no window is named: this app's name and sixteen hex digits, new each time.
        let (a, b) = (marker(), marker());
        assert!(
            a.strip_prefix("trayward-")
                .is_some_and(|hex| hex.len() == 16 && hex.bytes().all(|c| c.is_ascii_hexdigit()))
        );
        assert_ne!(a, b);
    }

    /// The pane an environment names, taken when its terminal confirms it, the innermost first;
    /// one a terminal denies is passed over, and one that didn't answer in time is a failure.
    #[test]
    fn takes_the_first_pane_its_terminal_confirms() {
        let until = Instant::now() + Duration::from_secs(5);
        let all: fn(&str) -> Option<String> = |name| Some(format!("/usr/bin/{name}"));
        let found = |shell: &Says, env: &Env, on: &Process<'_>| {
            found_in(shell, env, on, (all, "trayward-1"), until).map(|pane| (pane.kind(), pane.pane().to_string()))
        };
        let parents = up(&[(250, "claude", "/dev/pts/3"), (220, "bash", "/dev/pts/3"), (200, "screen", "/dev/pts/1")]);
        let on = Process { pid: 250, tty: "/dev/pts/3", up: &parents };
        let kitty = Env::parse(b"KITTY_WINDOW_ID=2\0KITTY_LISTEN_ON=unix:/tmp/k\0");
        assert_eq!(found(&Says::all((true, true, LS)), &kitty, &on), Ok((Kind::Kitty, "2".into())));
        let other = r#"[{"tabs": [{"windows": [{"id": 5, "pid": 9, "foreground_processes": [{"pid": 250}]}]}]}]"#;
        assert_eq!(found(&Says::all((true, true, other)), &kitty, &on), Err(Missing::Unreachable), "another window");
        assert!(matches!(found(&Says::all((true, false, LS)), &kitty, &on), Err(Missing::Failed(_))));
        let wez = Env::parse(b"WEZTERM_PANE=4\0WEZTERM_UNIX_SOCKET=/tmp/w\0");
        let list = r#"[{"pane_id": 4, "tty_name": "/dev/pts/3"}]"#;
        assert_eq!(found(&Says::all((true, true, list)), &wez, &on), Ok((Kind::WezTerm, "4".into())));
        let elsewhere = r#"[{"pane_id": 4, "tty_name": "/dev/pts/7"}]"#;
        assert_eq!(
            found(&Says::all((true, true, elsewhere)), &wez, &on),
            Err(Missing::Unreachable),
            "another terminal"
        );
        // A screen inside kitty: the screen, as it's the innermost, in the window screen names.
        let both = Env::parse(b"KITTY_WINDOW_ID=2\0KITTY_LISTEN_ON=unix:/tmp/k\0STY=200.work\0WINDOW=0\0");
        let screen = Says(vec![("-Q windows", (true, true, "1\n")), ("-v", FIVE), ("", (true, true, LS))]);
        assert_eq!(found(&screen, &both, &on), Ok((Kind::Screen, "200.work#1".into())));
        assert_eq!(found(&Says(Vec::new()), &Env::default(), &on), Err(Missing::Unreachable));
        // A terminal whose program isn't installed is passed over: the next one that is, or why.
        let no_screen: fn(&str) -> Option<String> = |name| (name != "screen").then(|| format!("/usr/bin/{name}"));
        let through_kitty = found_in(&Says::all((true, true, LS)), &both, &on, (no_screen, "m"), until);
        assert_eq!(through_kitty.map(|pane| pane.kind()), Ok(Kind::Kitty));
        let nothing: fn(&str) -> Option<String> = |_| None;
        let refused =
            found_in(&Says::all((true, true, LS)), &kitty, &on, (nothing, "m"), until).map(|pane| pane.kind());
        assert!(matches!(&refused, Err(Missing::Refused(why)) if why.contains("kitten")), "{refused:?}");
    }
}
