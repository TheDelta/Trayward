//! The terminals' own programs, for real: a Python program in Claude Code's place draws its
//! input line (or a dialog, or a turn running) and logs what it reads, raw; each terminal's
//! pane is found from its environment, then typed into, read and answered as a phone would.
//! Each runs only where its program is installed (and kitty only with Xvfb), on servers and
//! sockets of the test's own; where the environment names a terminal as one that's here
//! (`TRAYWARD_REAL_TERMINALS`, see [`real_terminal`]), its test fails rather than checks nothing.

use super::*;
use crate::terminal::pane::Sh;
use crate::terminal::{PART, answer_checked, dialog_of, named_real, real_terminal, stop_checked, type_checked};
use crate::web::router::Answer;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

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

/// What finding the fake's pane says when none is found.
fn missing(pid: u32) -> Option<Missing> {
    let tty = std::fs::read_link(format!("/proc/{pid}/fd/0")).unwrap().to_string_lossy().into_owned();
    find(&Sh, pid, &tty, Instant::now() + Duration::from_secs(60)).err()
}

/// The command that runs the fake on a terminal of its own inside the pane it's started in (as
/// an editor's terminal or `script` would): the pane's terminal isn't the fake's then.
fn nested(fake: &str, log: &str) -> Vec<String> {
    let inner = "import pty, sys; pty.spawn(sys.argv[1:])";
    ["python3", "-c", inner, "python3", fake, log, "line", ""].map(String::from).to_vec()
}

/// What a phone might send: quotes, a variable, an emoji, escapes, semicolons, two lines.
const TEXT: &str = "it's \"$HOME\" 🎉 `x` ^M \\n; a long line goes in parts;\nand a second line;";
/// The same without the emoji, which a screen window can't show.
const BMP_TEXT: &str = "it's \"$HOME\" ✓ grüße `x` ^M \\n; a long line goes in parts;\nand a second line;";

/// Types `text`, reads, answers and stops in a fake started in each mode by `start`
/// (which returns its log and something that ends it when dropped).
fn works<G>(kind: Kind, text: &str, start: impl Fn(&str, &str, &str) -> (String, G)) {
    let (log, end) = start("line", "", "a");
    let pane = found(ready(&log), kind);
    let typed = type_checked(&pane, text, None);
    let got = read(&log);
    assert_eq!(typed, Typed::Sent, "{got:?}");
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
    if !real_terminal("screen", &["screen", "python3"]) {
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
        assert!(!named_real("screen5"), "screen 5 is named in TRAYWARD_REAL_TERMINALS, but screen here is older");
        let (log, end) = start_screen(&fake, &sockets, &dir, "line", "", "old");
        let refused = missing(ready(&log));
        assert!(matches!(&refused, Some(Missing::Refused(why)) if why.contains("version 5")), "{refused:?}");
        assert_eq!(read(&log), Vec::<String>::new());
        drop(end);
        return;
    }
    // Screen keeps a window's characters in 16 bits: a text with an emoji isn't typed at all.
    let (log, end) = start_screen(&fake, &sockets, &dir, "line", "", "e");
    let pane = found(ready(&log), Kind::Screen);
    let refused = type_checked(&pane, "hi 🎉", None);
    assert!(matches!(&refused, Typed::Failed(why) if why.contains("emoji")), "{refused:?}");
    assert_eq!(read(&log), Vec::<String>::new());
    drop(end);
    works(Kind::Screen, BMP_TEXT, |mode, draft, n| start_screen(&fake, &sockets, &dir, mode, draft, n));
    let screen = |name: &str, args: &[&str]| {
        let ran = Command::new("screen")
            .args(["-S", name])
            .args(args)
            .env("SCREENDIR", &sockets)
            .env("LC_ALL", "C.UTF-8")
            .status()
            .unwrap();
        assert!(ran.success(), "{args:?}");
    };
    // The windows renumbered since the fake started (its environment still says window 0): the
    // text goes to the window the fake is in, not to the one with its old number.
    let (log, end) = start_screen(&fake, &sockets, &dir, "line", "", "n");
    let pid = ready(&log);
    let other = dir.at("other.log");
    screen("trayward-test-n", &["-X", "screen", "-t", "other", "python3", &fake, &other, "line", ""]);
    ready(&other);
    screen("trayward-test-n", &["-p", "0", "-X", "number", "1"]);
    let pane = found(pid, Kind::Screen);
    assert!(pane.pane().ends_with("#1"), "{}", pane.pane());
    assert_eq!(type_checked(&pane, "to the right one", None), Typed::Sent);
    assert_eq!(read(&log).concat(), "to the right one\r");
    assert_eq!(read(&other), Vec::<String>::new(), "nothing went to the other window");
    // Its title is as it was: the marker it was found by is gone.
    let titles = Command::new("screen")
        .args(["-S", "trayward-test-n", "-Q", "windows", "%n %t|"])
        .env("SCREENDIR", &sockets)
        .output()
        .unwrap();
    let titles = String::from_utf8_lossy(&titles.stdout).into_owned();
    assert!(titles.contains("0 other|") && !titles.contains("trayward-"), "{titles}");
    drop(end);
    // On a terminal of its own inside the window: keys would go to the program around it.
    let log = dir.at("nested.log");
    let inside = nested(&fake, &log);
    let inside: Vec<&str> = inside.iter().map(String::as_str).collect();
    screen("trayward-test-x", &[&["-d", "-m"][..], &inside[..]].concat());
    let sockets = sockets.clone();
    let _end = Ends(Box::new(move || {
        let _ =
            Command::new("screen").args(["-S", "trayward-test-x", "-X", "quit"]).env("SCREENDIR", &sockets).status();
    }));
    assert_eq!(missing(ready(&log)), Some(Missing::Unreachable));
    assert_eq!(read(&log), Vec::<String>::new());
}

/// Starts the fake in a screen of the test's own (its sockets in `sockets`).
fn start_screen(fake: &str, sockets: &str, dir: &Dir, mode: &str, draft: &str, n: &str) -> (String, Ends) {
    let log = dir.at(&format!("{n}.log"));
    let name = format!("trayward-test-{n}");
    // In a UTF-8 locale, as a user's session starts: its window's copy is in the session's own
    // encoding, whatever the asking program's (under rpmbuild's %check there's no locale at all).
    let started = Command::new("screen")
        .args(["-S", &name, "-d", "-m", "python3", fake, &log, mode, draft])
        .env("SCREENDIR", sockets)
        .env("LC_ALL", "C.UTF-8")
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
    if !real_terminal("wezterm", &["wezterm", "wezterm-mux-server", "python3"]) {
        return;
    }
    let dir = Dir::new("wezterm");
    let fake = script(&dir);
    let socket = dir.at("wez.sock");
    let config = dir.at("wezterm.lua");
    std::fs::write(&config, format!("return {{ unix_domains = {{ {{ name = 't', socket_path = '{socket}' }} }} }}"))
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
    if !real_terminal("kitty", &["kitty", "kitten", "Xvfb", "python3"]) {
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
            .args(["--config", "NONE", "-o", "linux_display_server=x11", "-o", "allow_remote_control=socket-only"])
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
    // On a terminal of its own inside the window: keys would go to the program around it.
    let log = dir.at("nested.log");
    let inside = nested(&fake, &log);
    let listen = format!("unix:{}", dir.at("kitty-nested"));
    let mut kitty = Command::new("kitty")
        .args(["--config", "NONE", "-o", "linux_display_server=x11", "-o", "allow_remote_control=socket-only"])
        .args(["-o", &format!("listen_on={listen}")])
        .args(&inside)
        .env_remove("WAYLAND_DISPLAY")
        .env("DISPLAY", &display)
        .env("LIBGL_ALWAYS_SOFTWARE", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let _end = Ends(Box::new(move || {
        let _ = kitty.kill();
        let _ = kitty.wait();
    }));
    assert_eq!(missing(ready(&log)), Some(Missing::Unreachable));
    assert_eq!(read(&log), Vec::<String>::new());
}
