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
    let up = ancestors(pid);
    for (kind, place, pane) in named(&env) {
        if holds(shell, (kind, &place, &pane), (pid, tty, &up), until)? {
            return Ok(Pane::of(kind, shell.clone(), place, pane, until));
        }
    }
    Err(Typed::Unreachable)
}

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

    /// The terminals' own programs, for real: a Python program in Claude Code's place draws its
    /// input line (or a dialog, or a turn running) and logs what it reads, raw; each terminal's
    /// pane is found from its environment, then typed into, read and answered as a phone would.
    /// Each runs only where its program is installed (and kitty only with Xvfb), on servers and
    /// sockets of the test's own.
    #[cfg(target_os = "linux")]
    mod real {
        use super::*;
        use crate::terminal::tmux::Sh;
        use crate::terminal::{PART, answer_checked, dialog_of, stop_checked, type_checked};
        use crate::web::router::Answer;
        use std::path::{Path, PathBuf};
        use std::process::Command;

        /// The stand-in for Claude Code: `log mode draft`; writes its pid to `<log>.ready` once
        /// it reads its keys.
        const FAKE: &str = r#"import json, os, select, sys, tty
log, mode, typed = sys.argv[1], sys.argv[2], sys.argv[3]
rule = "─" * 60
working = mode == "working"
def draw():
    first, *more = typed.split("\n")
    footer = "  ⏸ manual mode on · esc to interrupt" if working else "  ? for shortcuts"
    rows = "".join(f"  {m}\r\n" for m in more)
    sys.stdout.write(f"\x1b[2J\x1b[H● Done.\r\n{rule}\r\n❯ {first}\r\n{rows}{rule}\r\n{footer}")
    sys.stdout.flush()
if mode == "dialog":
    sys.stdout.write(f"\x1b[2J\x1b[H● Done.\r\n{rule}\r\n Bash command\r\n rm -f probe.txt\r\n Do you want to proceed?\r\n")
    sys.stdout.write(" ❯ 1. Yes\r\n   2. Yes, and don't ask again for rm commands\r\n   3. No\r\n Esc to cancel · Tab to amend")
    sys.stdout.flush()
else:
    draw()
tty.setraw(0)
with open(log + ".ready", "w") as f:
    f.write(str(os.getpid()))
while True:
    data = os.read(0, 4096).decode("utf-8", "replace")
    with open(log, "a") as f:
        f.write(json.dumps(data) + "\n")
    if mode == "dialog":
        typed, mode = "", "line"
        draw()
        continue
    for c in data:
        if working and c == "\x1b":
            working = False
        elif c == "\x7f":
            typed = typed[:-1]
        elif c != "\r":
            typed += c
        elif typed.endswith("\\"):
            typed = typed[:-1] + "\n"
        else:
            typed = ""
    draw()
"#;

        fn installed(program: &str) -> bool {
            let found = crate::os::find_program(program).is_some();
            if !found {
                eprintln!("no {program}: this test checks nothing here");
            }
            found
        }

        /// A folder of the test's own, removed after it.
        struct Dir(PathBuf);

        impl Dir {
            fn new(name: &str) -> Dir {
                let dir = std::env::temp_dir().join(format!("trayward-{name}-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
                }
                Dir(dir)
            }
            fn at(&self, name: &str) -> String {
                self.0.join(name).to_string_lossy().into_owned()
            }
        }

        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        /// Waits for the fake to read its keys: its pid.
        fn ready(log: &str) -> u32 {
            let ready = format!("{log}.ready");
            for _ in 0..150 {
                if let Some(pid) = std::fs::read_to_string(&ready).ok().and_then(|p| p.trim().parse().ok()) {
                    std::thread::sleep(Duration::from_millis(300));
                    return pid;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            panic!("the fake didn't start");
        }

        /// What the fake read, one read a line, and forgets it.
        fn read(log: &str) -> Vec<String> {
            std::thread::sleep(Duration::from_millis(500));
            let got = std::fs::read_to_string(log).unwrap_or_default();
            let _ = std::fs::remove_file(log);
            got.lines().map(|l| serde_json::from_str::<String>(l).unwrap()).collect()
        }

        /// The fake's pane, found as the tray finds it: from its environment, checked with its
        /// terminal's program.
        fn found(pid: u32, kind: Kind) -> Pane<Sh> {
            let tty = std::fs::read_link(format!("/proc/{pid}/fd/0")).unwrap().to_string_lossy().into_owned();
            let pane = find(&Sh, pid, &tty, Instant::now() + Duration::from_secs(60)).unwrap();
            assert_eq!(pane.kind(), kind);
            pane
        }

        /// What a phone might send: quotes, a variable, an emoji, escapes, semicolons, two lines.
        const TEXT: &str = "it's \"$HOME\" 🎉 `x` ^M \\n; a long line goes in parts;\nand a second line;";
        /// The same without the emoji, which screen can't type.
        const BMP_TEXT: &str = "it's \"$HOME\" ✓ grüße `x` ^M \\n; a long line goes in parts;\nand a second line;";

        /// Types `text`, reads, answers and stops in a fake started in each mode by `start`
        /// (which returns its log and something that ends it when dropped).
        fn works<G>(kind: Kind, text: &str, start: impl Fn(&str, &str, &str) -> (String, G)) {
            let (log, end) = start("line", "", "a");
            let pane = found(ready(&log), kind);
            assert_eq!(type_checked(&pane, text, None), Typed::Sent);
            let got = read(&log);
            assert_eq!(got.last().map(String::as_str), Some("\r"), "Enter on its own: {got:?}");
            assert_eq!(got[..got.len() - 1].concat(), text.replace('\n', "\\\r"));
            assert!(got.iter().all(|read| read.chars().count() <= PART), "in parts: {got:?}");
            drop(end);
            // A draft: the first key, taken back with Backspace.
            let (log, end) = start("line", "half a thought", "b");
            let pane = found(ready(&log), kind);
            assert_eq!((type_checked(&pane, "hi", None), read(&log).concat()), (Typed::Draft, "h\u{7f}".into()));
            drop(end);
            // A dialog: read, and answered with its number alone.
            let (log, end) = start("dialog", "", "c");
            let pane = found(ready(&log), kind);
            let shown = dialog_of(&pane).unwrap().expect("a dialog");
            assert_eq!(read(&log), Vec::<String>::new(), "reading presses nothing");
            let no = shown.answers().iter().find(|c| c.label == "No").map(|c| c.number).unwrap();
            let answer = Answer { number: no, label: "No".into(), key: shown.key().unwrap(), text: None, tab: None };
            assert_eq!(answer_checked(&pane, &answer, None), Typed::Sent);
            assert_eq!(read(&log), [no.to_string()]);
            drop(end);
            // A turn running: no text, and Esc alone stops it.
            let (log, end) = start("working", "", "d");
            let pane = found(ready(&log), kind);
            assert_eq!(type_checked(&pane, "hi", None), Typed::Busy);
            assert_eq!(stop_checked(&pane), Typed::Sent);
            assert_eq!(read(&log), ["\u{1b}"]);
            drop(end);
        }

        /// Ends a process when dropped.
        struct Ends(Box<dyn FnMut()>);

        impl Drop for Ends {
            fn drop(&mut self) {
                (self.0)();
            }
        }

        fn script(dir: &Dir) -> String {
            let path = dir.at("fake.py");
            std::fs::write(&path, FAKE).unwrap();
            path
        }

        #[test]
        fn works_in_a_screen_window() {
            if !installed("screen") || !installed("python3") {
                return;
            }
            let dir = Dir::new("screen");
            let fake = script(&dir);
            let sockets = dir.at("sockets");
            std::fs::create_dir(&sockets).unwrap();
            set_mode(&sockets, 0o700);
            // Screen 4 (Ubuntu 24.04's) copies its window cut to a byte a character: found, and
            // refused with why, nothing read or typed.
            let version = Command::new("screen").arg("-v").output().unwrap();
            if gnu_screen::major(&String::from_utf8_lossy(&version.stdout)) < Some(gnu_screen::READS_SINCE) {
                let (log, end) = start_screen(&fake, &sockets, &dir, "line", "", "old");
                let pid = ready(&log);
                let tty = std::fs::read_link(format!("/proc/{pid}/fd/0")).unwrap().to_string_lossy().into_owned();
                let found = find(&Sh, pid, &tty, Instant::now() + Duration::from_secs(60));
                assert!(matches!(&found, Err(Typed::Failed(why)) if why.contains("version 5")), "{:?}", found.err());
                assert_eq!(read(&log), Vec::<String>::new());
                drop(end);
                return;
            }
            // Screen keeps characters in 16 bits: a text with an emoji isn't typed at all.
            let (log, end) = start_screen(&fake, &sockets, &dir, "line", "", "e");
            let pane = found(ready(&log), Kind::Screen);
            let refused = type_checked(&pane, "hi 🎉", None);
            assert!(matches!(&refused, Typed::Failed(why) if why.contains("emoji")), "{refused:?}");
            assert_eq!(read(&log), Vec::<String>::new());
            drop(end);
            works(Kind::Screen, BMP_TEXT, |mode, draft, n| start_screen(&fake, &sockets, &dir, mode, draft, n));
        }

        /// Starts the fake in a screen of the test's own (its sockets in `sockets`).
        fn start_screen(fake: &str, sockets: &str, dir: &Dir, mode: &str, draft: &str, n: &str) -> (String, Ends) {
            let log = dir.at(&format!("{n}.log"));
            let name = format!("trayward-test-{n}");
            let started = Command::new("screen")
                .args(["-S", &name, "-d", "-m", "python3", fake, &log, mode, draft])
                .env("SCREENDIR", sockets)
                .status()
                .unwrap();
            assert!(started.success());
            let sockets = sockets.to_string();
            let end = Ends(Box::new(move || {
                let _ = Command::new("screen").args(["-S", &name, "-X", "quit"]).env("SCREENDIR", &sockets).status();
            }));
            (log, end)
        }

        fn set_mode(path: &str, mode: u32) {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        }

        #[test]
        fn works_in_a_wezterm_pane() {
            if !installed("wezterm") || !installed("wezterm-mux-server") || !installed("python3") {
                return;
            }
            let dir = Dir::new("wezterm");
            let fake = script(&dir);
            let socket = dir.at("wez.sock");
            let config = dir.at("wezterm.lua");
            std::fs::write(
                &config,
                format!("return {{ unix_domains = {{ {{ name = 't', socket_path = '{socket}' }} }} }}"),
            )
            .unwrap();
            let runtime = dir.at("run");
            std::fs::create_dir(&runtime).unwrap();
            set_mode(&runtime, 0o700);
            let server = Command::new("wezterm-mux-server")
                .arg("--daemonize")
                .env("WEZTERM_CONFIG_FILE", &config)
                .env("XDG_RUNTIME_DIR", &runtime)
                .status()
                .unwrap();
            assert!(server.success());
            for _ in 0..50 {
                if Path::new(&socket).exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let cli = |args: &[&str]| {
                Command::new("wezterm")
                    .args(["cli", "--no-auto-start"])
                    .args(args)
                    .env("WEZTERM_UNIX_SOCKET", &socket)
                    .env("XDG_RUNTIME_DIR", &runtime)
                    .output()
                    .unwrap()
            };
            let _server = Ends(Box::new({
                let runtime = runtime.clone();
                let socket = socket.clone();
                move || {
                    // The server ends with its last pane.
                    let list = Command::new("wezterm")
                        .args(["cli", "--no-auto-start", "list", "--format", "json"])
                        .env("WEZTERM_UNIX_SOCKET", &socket)
                        .env("XDG_RUNTIME_DIR", &runtime)
                        .output();
                    let panes: Vec<serde_json::Value> =
                        list.ok().and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or_default();
                    for pane in panes.iter().filter_map(|p| p.get("pane_id")?.as_u64()) {
                        let _ = Command::new("wezterm")
                            .args(["cli", "--no-auto-start", "kill-pane", "--pane-id", &pane.to_string()])
                            .env("WEZTERM_UNIX_SOCKET", &socket)
                            .env("XDG_RUNTIME_DIR", &runtime)
                            .status();
                    }
                }
            }));
            works(Kind::WezTerm, TEXT, |mode, draft, n| {
                let log = dir.at(&format!("{n}.log"));
                let out = cli(&["spawn", "--new-window", "--", "python3", &fake, &log, mode, draft]);
                let pane = String::from_utf8_lossy(&out.stdout).trim().to_string();
                assert!(pane.parse::<u32>().is_ok(), "{out:?}");
                let (socket, runtime) = (socket.clone(), runtime.clone());
                let end = Ends(Box::new(move || {
                    let _ = Command::new("wezterm")
                        .args(["cli", "--no-auto-start", "kill-pane", "--pane-id", &pane])
                        .env("WEZTERM_UNIX_SOCKET", &socket)
                        .env("XDG_RUNTIME_DIR", &runtime)
                        .status();
                }));
                (log, end)
            });
        }

        #[test]
        fn works_in_a_kitty_window() {
            if !installed("kitty") || !installed("kitten") || !installed("Xvfb") || !installed("python3") {
                return;
            }
            let dir = Dir::new("kitty");
            let fake = script(&dir);
            // A display of the test's own.
            let display = format!(":{}", 200 + std::process::id() % 500);
            let mut xvfb = Command::new("Xvfb")
                .args([display.as_str(), "-screen", "0", "1280x800x24"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            std::thread::sleep(Duration::from_millis(800));
            let _xvfb = Ends(Box::new(move || {
                let _ = xvfb.kill();
                let _ = xvfb.wait();
            }));
            works(Kind::Kitty, TEXT, |mode, draft, n| {
                let log = dir.at(&format!("{n}.log"));
                let listen = format!("unix:{}", dir.at(&format!("kitty-{n}")));
                let mut kitty = Command::new("kitty")
                    .args([
                        "--config",
                        "NONE",
                        "-o",
                        "linux_display_server=x11",
                        "-o",
                        "allow_remote_control=socket-only",
                    ])
                    .args(["-o", &format!("listen_on={listen}"), "python3", &fake, &log, mode, draft])
                    .env_remove("WAYLAND_DISPLAY")
                    .env("DISPLAY", &display)
                    .env("LIBGL_ALWAYS_SOFTWARE", "1")
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap();
                let end = Ends(Box::new(move || {
                    let _ = kitty.kill();
                    let _ = kitty.wait();
                }));
                (log, end)
            });
        }
    }
}
