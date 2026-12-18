//! A tmux pane that a session runs in: read and typed into through tmux itself, whatever
//! terminal shows it (or none does). Its scripts run in a [`Shell`]: in WSL from Windows, in
//! the system's own shell on Linux ([`Sh`]). A text goes in an environment variable, never on a
//! command line, which other programs can read.

use super::Typed;
pub use super::pane::Pane;
use crate::i18n::t;
use crate::os::Output;
use std::time::{Duration, Instant};

/// Where a tmux pane's scripts run: `sh -c <script> sh <args>`, with `env` (whose values
/// never go on a command line), ending within `time`.
pub trait Shell: Send + Sync {
    fn run(&self, script: &str, args: &[&str], env: &[(&str, &str)], time: Duration) -> Result<Output, String>;
}

/// The system's own shell (`/bin/sh`), on Linux and other Unix systems.
#[derive(Clone, Copy, Debug)]
pub struct Sh;

impl Shell for Sh {
    fn run(&self, script: &str, args: &[&str], env: &[(&str, &str)], time: Duration) -> Result<Output, String> {
        let mut all = vec!["-c", script, "sh"];
        all.extend_from_slice(args);
        crate::os::run_env(std::ffi::OsStr::new("/bin/sh"), &all, env, time)
    }
}

/// How long one script gets, at most.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a script gets, to end by `until`: [`RUN_TIMEOUT`] at most, none when it's past.
pub fn left(until: Instant) -> Option<Duration> {
    Some(until.saturating_duration_since(Instant::now()).min(RUN_TIMEOUT)).filter(|d| !d.is_zero())
}

/// A tmux pane a session runs in: the tmux server's socket and the pane's id (`%3`), read and
/// typed into through tmux ([`PRELUDE`]).
pub type Tmux<S> = Pane<S>;

/// What a tmux pane's script reads and types with ([`super::pane`]): `$s` is the server's
/// socket, `$t` the pane. Keys go only while the pane isn't in a mode (copy mode, scrolled back,
/// where keys are tmux's commands), its window's panes aren't synchronized (keys would go to all
/// of them) and its input isn't off. A semicolon goes as its key code: tmux takes an argument
/// that ends in one as the end of its command.
pub const PRELUDE: &str = r#"cap() { tmux -S "$s" capture-pane -p -t "$t"; }
lit() { tmux -S "$s" send-keys -t "$t" -l -- "$1"; }
key() {
  case $1 in
    semi) tmux -S "$s" send-keys -t "$t" -H 3b;;
    enter) tmux -S "$s" send-keys -t "$t" Enter;;
    escape) tmux -S "$s" send-keys -t "$t" Escape;;
    up) tmux -S "$s" send-keys -t "$t" Up;;
    down) tmux -S "$s" send-keys -t "$t" Down;;
    left) tmux -S "$s" send-keys -t "$t" Left;;
    right) tmux -S "$s" send-keys -t "$t" Right;;
    bspace) tmux -S "$s" send-keys -t "$t" BSpace;;
  esac
}
ready() {
  o=$(tmux -S "$s" display-message -p -t "$t" '#{pane_in_mode}#{synchronize-panes}#{pane_input_off}') || return 1
  if [ "$o" = 000 ]; then echo ok; else echo no; fi
}
"#;

/// In the shell: the terminals of the tmux clients that show pane `$2`'s session (tmux server
/// socket `$1`), one a line.
pub const CLIENTS_SCRIPT: &str = r#"tmux -S "$1" list-clients -t "$2" -F '#{client_tty}'"#;

/// Whether `said` names a tmux pane ([`TTY_SCRIPT`]'s `tmux <socket> <pane>`): the socket an
/// absolute path of plain characters, the pane `%` and digits. They're passed to tmux as
/// arguments, never into a script.
fn tmux_target(said: &str) -> Option<(String, String)> {
    let (socket, pane) = said.strip_prefix("tmux ")?.rsplit_once(' ')?;
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"/._-".contains(&b);
    let socket_ok = socket.starts_with('/') && !socket.contains("..") && socket.bytes().all(plain);
    let pane_ok = pane.strip_prefix('%').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    (socket_ok && pane_ok).then(|| (socket.to_string(), pane.to_string()))
}

/// In the shell: whether process `$1` is still the one (its name `$3`, and its
/// start time `$2` in clock ticks, if known); with `$4` (keys are to go to it), `behind`
/// unless it's in front in its terminal (not stopped, its process group the terminal's
/// foreground one: not suspended with Ctrl+Z, another program started there after it); then
/// where its terminal is: `tmux <socket>
/// <pane>` if it runs in a tmux pane (its `TMUX` and `TMUX_PANE`, and that pane's terminal is
/// its own), else `vscode` if it runs under VS Code's server (a terminal of VS Code's WSL
/// window, which is no console on Windows), else its terminal (the first of its standard
/// files that is one). `gone` when it's not that process any more, or it has no terminal: a
/// failure to run it (WSL busy, too slow) is no answer, and never taken for one.
pub const TTY_SCRIPT: &str = r#"p=$1; s=$2; c=$3; k=$4
[ "$(cat /proc/$p/comm 2>/dev/null)" = "$c" ] || { echo gone; exit 0; }
t=$(sed 's/.*) //' /proc/$p/stat | cut -d' ' -f20)
[ -z "$s" ] || [ "$t" = "$s" ] || { echo gone; exit 0; }
if [ -n "$k" ]; then
  set -- $(sed 's/.*) //' /proc/$p/stat)
  case $1 in T|t) echo behind; exit 0;; esac
  [ "$3" = "$6" ] || { echo behind; exit 0; }
fi
e=$(tr '\0' '\n' < /proc/$p/environ 2>/dev/null)
m=$(printf '%s\n' "$e" | sed -n 's/^TMUX=\([^,]*\),.*/\1/p' | head -n 1)
n=$(printf '%s\n' "$e" | sed -n 's/^TMUX_PANE=//p' | head -n 1)
if [ -n "$m" ] && [ -n "$n" ] && [ -S "$m" ]; then
  y=$(tmux -S "$m" display-message -p -t "$n" '#{pane_tty}' 2>/dev/null)
  for f in 0 1 2; do
    [ -n "$y" ] && [ "$(readlink /proc/$p/fd/$f)" = "$y" ] && { echo "tmux $m $n"; exit 0; }
  done
fi
q=$p
for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16; do
  q=$(sed 's/.*) //' /proc/$q/stat 2>/dev/null | cut -d' ' -f2)
  [ -n "$q" ] && [ "$q" -gt 1 ] || break
  case "$(tr '\0' ' ' < /proc/$q/cmdline 2>/dev/null)" in *.vscode-server/*) echo vscode; exit 0;; esac
done
for f in 0 1 2; do
  case "$(readlink /proc/$p/fd/$f)" in /dev/pts/*) readlink /proc/$p/fd/$f; exit 0;; esac
done
echo gone"#;

/// Where a session's terminal is ([`TTY_SCRIPT`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Resolved {
    /// A Linux terminal (`/dev/pts/N`): from Windows, a console may show it.
    Tty(String),
    /// A tmux pane: the server's socket, the pane's id.
    Tmux(String, String),
    /// A terminal of VS Code's server (its WSL or remote window).
    VsCode,
}

/// Where [`TTY_SCRIPT`] said the terminal is.
pub fn resolved(said: &str) -> Result<Resolved, Typed> {
    let said = said.trim();
    if said == "gone" {
        return Err(Typed::Gone);
    }
    if said == "behind" {
        return Err(Typed::Failed(
            t(
                "Claude Code isn't the program in front in its terminal (suspended with Ctrl+Z, or another one runs there)",
            )
            .to_string(),
        ));
    }
    if said == "vscode" {
        return Ok(Resolved::VsCode);
    }
    if let Some((socket, pane)) = tmux_target(said) {
        return Ok(Resolved::Tmux(socket, pane));
    }
    if is_pty(said) {
        return Ok(Resolved::Tty(said.to_string()));
    }
    // Not an answer of the script's: found out again later.
    Err(Typed::Failed(t("its terminal wasn't found").to_string()))
}

/// Where the terminal of process `pid` (named `comm`, started at `started` in clock ticks) is,
/// asked through `shell` by `until`; gone if it's not that process any more. With `keys`
/// (they're to go to it), it must be the program in front in its terminal.
pub fn resolve(
    shell: &impl Shell,
    pid: u32,
    started: Option<u64>,
    comm: &str,
    keys: bool,
    until: Instant,
) -> Result<Resolved, Typed> {
    let (pid, started) = (pid.to_string(), started.map(|s| s.to_string()).unwrap_or_default());
    let time = left(until).ok_or_else(|| Typed::Failed(t("it took too long").to_string()))?;
    let args = [pid.as_str(), &started, comm, if keys { "keys" } else { "" }];
    resolved(&ran(&shell.run(TTY_SCRIPT, &args, &[], time).map_err(Typed::Failed)?)?)
}

/// What a script wrote, if it ran to its end: stopped because it took too long, or failed, is
/// no answer (never a terminal that's gone, which the scripts say themselves).
fn ran(out: &Output) -> Result<String, Typed> {
    if !out.complete {
        return Err(Typed::Failed(t("it took too long").to_string()));
    }
    if !out.success {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(Typed::Failed(if why.is_empty() { t("tmux didn't take it").to_string() } else { why }));
    }
    Ok(out.stdout_text())
}

/// Whether `tty` is a Linux pseudo terminal's path (`/dev/pts/<n>`): the one place the
/// marker is written to.
pub fn is_pty(tty: &str) -> bool {
    tty.strip_prefix("/dev/pts/").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{Key, PART, Term, answer_checked, dialog_of, stop_checked, type_checked};
    use crate::web::router::Answer;

    #[test]
    fn takes_only_a_plain_tmux_pane() {
        let pane = |socket: &str, pane: &str| Some((socket.to_string(), pane.to_string()));
        assert_eq!(tmux_target("tmux /tmp/tmux-1000/default %3"), pane("/tmp/tmux-1000/default", "%3"));
        assert_eq!(tmux_target("tmux /tmp/tmux-1000/my_work.1 %12"), pane("/tmp/tmux-1000/my_work.1", "%12"));
        for no in [
            "tmux /tmp/tmux-1000/default 3",
            "tmux /tmp/tmux-1000/default %",
            "tmux /tmp/tmux-1000/default %3x",
            "tmux tmp/default %3",
            "tmux /tmp/../etc/default %3",
            "tmux /tmp/a;b %3",
            "tmux /tmp/a$(id) %3",
            "tmux %3",
            "/dev/pts/3",
            "vscode",
            "",
        ] {
            assert_eq!(tmux_target(no), None, "{no}");
        }
        assert_eq!(crate::terminal::pane::pane_rows("a  \r\nb\n"), ["a", "b"]);
    }

    /// Where the real tmux test runs: the system's shell, or on Windows Ubuntu in WSL (its text
    /// through `WSLENV`, as the app's own `Wsl` does).
    #[cfg(not(windows))]
    use Sh as TestShell;

    #[cfg(windows)]
    struct TestShell;

    #[cfg(windows)]
    impl Shell for TestShell {
        fn run(&self, script: &str, args: &[&str], env: &[(&str, &str)], time: Duration) -> Result<Output, String> {
            let wsl = crate::os::system_program("wsl.exe").ok_or("wsl.exe")?;
            let mut all = vec!["-d", "Ubuntu", "-e", "sh", "-c", script, "sh"];
            all.extend_from_slice(args);
            let names: Vec<String> = env.iter().map(|(name, _)| format!("{name}/u")).collect();
            let wslenv = names.join(":");
            let mut env = env.to_vec();
            if !env.is_empty() {
                env.push(("WSLENV", &wslenv));
            }
            crate::os::run_env(wsl.as_os_str(), &all, &env, time)
        }
    }

    /// How many tmux sessions the tests started, for each a name of its own.
    static PANES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// Types into, reads, answers and stops a session in a real tmux pane, on a tmux server of its
    /// own (on Windows, in WSL's Ubuntu): a Python program draws Claude Code's input line (or a dialog, or a turn running) and logs what it
    /// reads, raw. Text with quotes, a `$`, emoji and a semicolon at its end arrives as typed,
    /// a line break as a backslash and Enter, Enter on its own. Needs tmux and Python (on
    /// Windows, a running Ubuntu with them, so run there by hand: `cargo test -p trayward-core
    /// tmux_pane -- --ignored`); elsewhere it checks nothing where they aren't installed.
    #[test]
    #[cfg_attr(windows, ignore = "starts tmux in a running Ubuntu in WSL; needs tmux and Python there")]
    fn works_in_a_tmux_pane() {
        #[cfg(not(windows))]
        if crate::os::find_program("tmux").is_none() || crate::os::find_program("python3").is_none() {
            eprintln!("no tmux or python3: this test checks nothing here");
            return;
        }
        let text = "it's \"$HOME\" 🎉 `x`; a long line goes in parts;\nand a second line;";
        let (got, typed) = in_tmux("line", "", |t| type_checked(t, text, None));
        assert_eq!(typed, Typed::Sent, "{got:?}");
        assert_eq!(got.last().map(String::as_str), Some("\r"), "Enter on its own: {got:?}");
        assert_eq!(got[..got.len() - 1].concat(), text.replace('\n', "\\\r"));
        // In parts, as typed: not at once, as a paste.
        assert!(got.iter().all(|read| read.chars().count() <= PART), "{got:?}");
        // A draft: the first key, taken back with Backspace (DEL in a terminal).
        let (got, typed) = in_tmux("line", "half a thought", |t| type_checked(t, "hi", None));
        assert_eq!((typed, got.concat()), (Typed::Draft, "h\u{7f}".to_string()));
        // A status line that changes by itself below the input line holds nothing up.
        let (got, typed) = in_tmux("ticking", "", |t| type_checked(t, "one\ntwo", None));
        assert_eq!(typed, Typed::Sent, "{got:?}");
        assert_eq!(got.concat(), "one\\\rtwo\r");
        // A dialog: read, and answered with its number alone.
        let (got, shown) = in_tmux("dialog", "", dialog_of);
        assert!(got.is_empty(), "reading presses nothing: {got:?}");
        let shown = shown.unwrap().expect("a dialog");
        let no = shown.answers().iter().find(|c| c.label == "No").map(|c| c.number).unwrap();
        let answer = Answer { number: no, label: "No".into(), key: shown.key().unwrap(), text: None, tab: None };
        let (got, typed) = in_tmux("dialog", "", |t| answer_checked(t, &answer, None));
        assert_eq!((typed, got), (Typed::Sent, vec![no.to_string()]));
        // A turn running: Esc alone.
        let (got, typed) = in_tmux("working", "", stop_checked);
        assert_eq!((typed, got), (Typed::Sent, vec!["\u{1b}".to_string()]));
        // Scrolled back (copy mode): the keys would be tmux's commands, so none is pressed.
        let (got, typed) = in_tmux("line", "", |t| {
            let copy = r#"tmux -S "$1" copy-mode -t "$2""#;
            TestShell.run(copy, &[t.place(), t.pane()], &[], Duration::from_secs(20)).unwrap();
            type_checked(t, "hi", None)
        });
        assert!(matches!(&typed, Typed::Failed(why) if why.contains("copy mode")), "{typed:?}");
        assert_eq!(got, Vec::<String>::new());
        // A turn running: no text, as a dialog it brings up would take the keys.
        let (got, typed) = in_tmux("working", "", |t| type_checked(t, "hi", None));
        assert_eq!((typed, got), (Typed::Busy, Vec::<String>::new()));
        // The pane changed after it was read (here a key from elsewhere): no keys, none without
        // a read either.
        let (got, said) = in_tmux("line", "", |t| {
            let unread = t.press(&[Key::Text("a")]).unwrap_err().to_string();
            t.screen().unwrap();
            let key = r#"tmux -S "$1" send-keys -t "$2" x"#;
            TestShell.run(key, &[t.place(), t.pane()], &[], Duration::from_secs(20)).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            (unread, t.press(&[Key::Text("hi")]).unwrap_err().to_string())
        });
        assert!(said.0.contains("changed") && said.1.contains("changed"), "{said:?}");
        assert_eq!(got, ["x"]);
    }

    /// Starts a Python program in a new tmux session showing an input line holding
    /// `draft` (`line`; `ticking`: with a status line that changes by itself), a permission
    /// dialog (`dialog`) or a turn running (`working`), runs
    /// `work` on its pane, and returns what the program read (one read a line) and what `work`
    /// said.
    fn in_tmux<R>(mode: &str, draft: &str, work: impl FnOnce(&Tmux<TestShell>) -> R) -> (Vec<String>, R) {
        let sh = |script: &str, args: &[&str]| {
            TestShell.run(script, args, &[], Duration::from_secs(20)).unwrap().stdout_text()
        };
        let name =
            format!("trayward-test-{}-{}", std::process::id(), PANES.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
        let log = format!("/tmp/{name}.log");
        let fake = r#"import json, os, select, sys, termios, tty
log, mode, typed = sys.argv[1], sys.argv[2], sys.argv[3]
rule = "─" * 60
working = mode == "working"
tick = 0
def draw():
    first, *more = typed.split("\n")
    footer = "  ⏸ manual mode on · esc to interrupt" if working else "  ? for shortcuts"
    if mode == "ticking":
        footer += f"\r\n  🕒 {tick}"
    rows = "".join(f"  {m}\r\n" for m in more)
    sys.stdout.write(f"\x1b[2J\x1b[H● Done.\r\n{rule}\r\n❯ {first}\r\n{rows}{rule}\r\n{footer}")
    sys.stdout.flush()
if mode == "dialog":
    sys.stdout.write(f"● Done.\r\n{rule}\r\n Bash command\r\n rm -f probe.txt\r\n Do you want to proceed?\r\n")
    sys.stdout.write(" ❯ 1. Yes\r\n   2. Yes, and don't ask again for rm commands\r\n   3. No\r\n Esc to cancel · Tab to amend")
    sys.stdout.flush()
else:
    draw()
tty.setraw(0)
open(log + ".ready", "w").close()
while True:
    # A status line that changes by itself, as a clock in it would.
    if mode == "ticking" and not select.select([0], [], [], 0.05)[0]:
        tick += 1
        draw()
        continue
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
        let start = r#"n=$1; l=$2; shift 2
tmux -L "$n" -f /dev/null new-session -d -s "$n" -x 100 -y 30 python3 -c "$@" || exit 1
i=0; while [ ! -e "$l.ready" ] && [ $i -lt 50 ]; do sleep 0.1; i=$((i+1)); done
sleep 0.2
tmux -L "$n" display-message -p -t "$n" '#{socket_path} #{pane_id}'"#;
        let said = sh(start, &[&name, &log, fake, &log, mode, draft]);
        let (socket, pane) = said.trim().rsplit_once(' ').map(|(s, p)| (s.to_string(), p.to_string())).unwrap();
        let tmux = Tmux::new(TestShell, socket, pane, Instant::now() + Duration::from_secs(60));
        let said = work(&tmux);
        std::thread::sleep(Duration::from_millis(500));
        let read = sh(r#"cat "$2"; tmux -L "$1" kill-server; rm -f "$2" "$2.ready""#, &[&name, &log]);
        let got = read.lines().map(|l| serde_json::from_str::<String>(l).unwrap()).collect();
        (got, said)
    }
}
