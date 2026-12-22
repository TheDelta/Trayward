//! A GNU screen window a session runs in (on Linux): read with `hardcopy`, typed into through a
//! register, through `screen` itself, whatever terminal shows it (or none does). Found from the
//! session's environment (`STY`, `SCREENDIR`), and taken only while that screen's server is one
//! of the session's parents and the window's own process is on the session's terminal
//! ([`holds`]); which window it is, screen itself says ([`WINDOW_SCRIPT`]): the number in the
//! environment (`WINDOW`) is the one it started with, and windows can be renumbered.
//!
//! What can't be told from outside: whether the window is scrolled back (copy mode). Keys that
//! go then are taken by copy mode, which ends, and don't reach Claude Code: the checks after the
//! first key see that it didn't show and stop there.

use super::pane::plain;
use crate::os::Ancestor;

/// What a screen window's script reads and types with ([`super::pane`]): `$b` is screen's
/// program, `$s` the folder of screen's sockets (`-`: screen's own), `$t` the session (`STY`)
/// and window, `<sty>#<window>`. The screen is read into a file of its own (`hardcopy` writes
/// nowhere else); a text goes through that file into a register (`T`, whose last part of a
/// text stays in it: screen has no register of a program's own) and from there into the
/// window, as it is: never on a command line, which other programs can read, and with nothing
/// in it read as an escape, a control key or a variable (as `stuff` would). The file is the
/// user's alone, in their runtime folder where there is one, made at the script's start (a read
/// runs in a shell of its own, which would keep a file made there to itself) and removed when
/// the script ends.
/// `screen -X` returns once the server has the command, not once it ran it (tmux's commands
/// wait): a query after each (`-Q`, which waits for its answer, and the server runs them in
/// turn) makes it wait, so a copy is read only once written, and keys are in the window's input
/// before the wait for what the session shows starts. Without it, on a busy PC, a read came
/// back without what was there, or before the keys' echo.
pub const PRELUDE: &str = r#"y=${t%#*}; x=${t##*#}
[ "$s" = - ] || { SCREENDIR=$s; export SCREENDIR; }
sc() { "$b" -S "$y" -p "$x" -X "$@" && "$b" -S "$y" -p "$x" -Q number >/dev/null; }
f=$(mktemp "${XDG_RUNTIME_DIR:-/tmp}/trayward-pane.XXXXXX") || exit 6
trap 'rm -f "$f"' EXIT
trap 'exit 143' HUP INT TERM
cap() { sc hardcopy "$f" && cat "$f"; }
lit() { printf '%s' "$1" > "$f" && sc readreg T "$f" && sc paste T; }
key() {
  case $1 in
    semi) sc stuff ';';;
    enter) sc stuff "$(printf '\r')";;
    escape) sc stuff "$(printf '\033')";;
    up) sc stuff "$(printf '\033[A')";;
    down) sc stuff "$(printf '\033[B')";;
    right) sc stuff "$(printf '\033[C')";;
    left) sc stuff "$(printf '\033[D')";;
    bspace) sc stuff "$(printf '\177')";;
  esac
}
ready() { echo ok; }
"#;

/// In the shell: which screen it is (program `$1`): `Screen version 5.0.3 (build on …)`.
/// Screen 4 ends with an error after saying so: what it said counts.
pub const VERSION_SCRIPT: &str = r#""$1" -v; true"#;

/// The first version screen writes its windows whole in: screen 4's `hardcopy` writes each
/// character's lowest byte alone (`❯` as `o`, `─` as a zero byte), whatever the locale, so no
/// check could read Claude Code's screen there.
pub const READS_SINCE: u32 = 5;

/// In the shell: the number of the window of screen `$3` (program `$1`, its sockets' folder
/// `$2`) that terminal `$4` is, or nothing when none is. Screen names no window's terminal, so
/// the terminal is asked to: the window's title is set to the marker `$5` for a moment, through
/// the terminal itself (as a program in it sets it), screen is asked which window has that
/// title, and the title is put back as it was (the windows' numbers and titles, read before,
/// say what it was). It's put back however the script ends; where the window wasn't found, or its
/// title was a marker left behind, it gets none (screen names it anew).
pub const WINDOW_SCRIPT: &str = r#"b=$1; d=$2; y=$3; t=$4; m=$5
[ "$d" = - ] || { SCREENDIR=$d; export SCREENDIR; }
list() { "$b" -S "$y" -Q windows '%n %t|'; }
o=$(list) || exit 0
case $o in *"$m"*) exit 0;; esac
k=
trap 'printf "\033k%s\033\\" "$k" > "$t"' EXIT
trap 'exit 143' HUP INT TERM
printf '\033k%s\033\\' "$m" > "$t" || exit 0
i=0; a=
while [ $i -lt 40 ]; do
  a=$(list)
  case $a in *" $m|"*) break;; esac
  a=; sleep 0.05; i=$((i+1))
done
[ -n "$a" ] || exit 0
p=${a%%" $m|"*}; e=${a#*" $m|"}
n=${p##*|}
k=${o#"$p "}; k=${k%"|$e"}
[ "$p $k|$e" = "$o" ] || k=
case $k in trayward-*) k=;; esac
echo "$n""#;

/// The major version in what [`VERSION_SCRIPT`] wrote (`Screen version 4.09.01 (GNU) …`).
pub fn major(said: &str) -> Option<u32> {
    let (_, rest) = said.split_once("Screen version ")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The window's number in what [`WINDOW_SCRIPT`] wrote: digits alone.
pub fn window(said: &str) -> Option<String> {
    let said = said.trim();
    (!said.is_empty() && said.len() <= 6 && said.bytes().all(|b| b.is_ascii_digit())).then(|| said.to_string())
}

/// The screen an environment names: its folder of sockets (`-`: screen's own) and its session
/// (`STY`: the server's pid, a dot, its name), each plain, as they go to `screen` as arguments.
/// The name has no `/`: screen reads `owner/name` as another user's session.
pub fn named(var: impl Fn(&str) -> Option<String>) -> Option<(String, String)> {
    let sty = var("STY")?;
    let (server, name) = sty.split_once('.')?;
    let name_ok = !name.contains('/') && plain(name, "");
    let sty_ok = !server.is_empty() && server.bytes().all(|b| b.is_ascii_digit()) && name_ok;
    let dir = match var("SCREENDIR") {
        Some(dir) if dir.starts_with('/') && !dir.contains("..") && plain(&dir, "") => dir,
        Some(_) => return None,
        None => "-".to_string(),
    };
    sty_ok.then_some((dir, sty))
}

/// Whether screen `sty` holds a session on terminal `tty` in one of its windows: its server
/// (the `STY`'s first part) is one of the session's parents (`up`, from it upwards), and the
/// process the server started for that window is on the session's terminal. Another screen's
/// variables, left over, name a server that isn't a parent; a session on a terminal of its own
/// inside the window (an editor's terminal, `script`) isn't on the window's.
pub fn holds(sty: &str, tty: &str, up: &[Ancestor]) -> bool {
    let server = sty.split_once('.').and_then(|(pid, _)| pid.parse::<u32>().ok());
    let Some(at) = up.iter().position(|p| Some(p.pid) == server && p.name.eq_ignore_ascii_case("screen")) else {
        return false;
    };
    // The one below the server: the window's own process.
    at.checked_sub(1).and_then(|own| up.get(own)).is_some_and(|own| own.tty.as_deref() == Some(tty))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string())
    }

    #[test]
    fn takes_only_a_plain_screen() {
        // The window's number isn't taken from the environment: screen says which it is.
        let found = named(env(&[("STY", "1234.pts-0.host"), ("WINDOW", "2")]));
        assert_eq!(found, Some(("-".into(), "1234.pts-0.host".into())));
        let dir = named(env(&[("STY", "9.work"), ("SCREENDIR", "/tmp/s")]));
        assert_eq!(dir, Some(("/tmp/s".into(), "9.work".into())));
        for no in [
            vec![("WINDOW", "1")],
            vec![("STY", "work")],
            vec![("STY", ".work")],
            vec![("STY", "12x.work")],
            vec![("STY", "12.a b")],
            vec![("STY", "12.a#b")],
            vec![("STY", "12.$(id)")],
            vec![("STY", "12.other/work")],
            vec![("STY", "12.work"), ("SCREENDIR", "tmp/s")],
            vec![("STY", "12.work"), ("SCREENDIR", "/tmp/../etc")],
            vec![("STY", "12.work"), ("SCREENDIR", "/tmp/a;b")],
        ] {
            assert_eq!(named(env(&no)), None, "{no:?}");
        }
    }

    #[test]
    fn reads_which_screen_and_which_window_it_is() {
        assert_eq!(major("Screen version 4.09.01 (GNU) 20-Aug-23\n"), Some(4));
        assert_eq!(major("Screen version 5.0.3 (build on 2026-11-27 00:00:00) \n"), Some(5));
        assert_eq!(major("Screen version 10.1"), Some(10));
        assert_eq!(major(""), None);
        assert_eq!(major("screen: command not found"), None);
        assert_eq!(major("Screen version x.1"), None);
        assert_eq!(window("3\n").as_deref(), Some("3"));
        assert_eq!(window(" 12 ").as_deref(), Some("12"));
        for no in ["", "\n", "3 (work)", "-1", "1234567", "No screen session found."] {
            assert_eq!(window(no), None, "{no:?}");
        }
    }

    #[test]
    fn holds_only_a_session_on_a_window_of_its_own() {
        let p = |pid: u32, name: &str, tty: &str| Ancestor { pid, name: name.into(), tty: Some(tty.into()) };
        let up = [p(40, "claude", "/dev/pts/5"), p(30, "bash", "/dev/pts/5"), p(20, "screen", "/dev/pts/1")];
        assert!(holds("20.work", "/dev/pts/5", &up));
        assert!(!holds("21.work", "/dev/pts/5", &up), "another screen's, left over");
        assert!(!holds("30.work", "/dev/pts/5", &up), "a parent, but no screen");
        assert!(!holds("work", "/dev/pts/5", &up));
        // On a terminal of its own inside the window (an editor's, `script`): not the window's.
        let nested =
            [p(40, "claude", "/dev/pts/9"), p(35, "nvim", "/dev/pts/5"), p(30, "bash", "/dev/pts/5"), up[2].clone()];
        assert!(!holds("20.work", "/dev/pts/9", &nested));
        // Screen itself as the session's parent with nothing between: no window's process.
        assert!(!holds("20.work", "/dev/pts/1", &[p(20, "screen", "/dev/pts/1")]));
        let unknown = [Ancestor { tty: None, ..up[0].clone() }, Ancestor { tty: None, ..up[1].clone() }, up[2].clone()];
        assert!(!holds("20.work", "/dev/pts/5", &unknown), "a terminal that isn't known is no match");
    }
}
