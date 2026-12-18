//! A GNU screen window a session runs in (on Linux): read with `hardcopy`, typed into with
//! `stuff`, through `screen` itself, whatever terminal shows it (or none does). Found from the
//! session's environment (`STY`, `WINDOW`, `SCREENDIR`), and taken only while that screen's
//! server is one of the session's parents ([`holds`]).

use super::pane::plain;

/// What a screen window's script reads and types with ([`super::pane`]): `$s` is the folder of
/// screen's sockets (`-`: screen's own), `$t` the session (`STY`) and window, `<sty>#<window>`.
/// The screen is read into a file of its own (`hardcopy` writes nowhere else) and removed. A
/// text is written with its `\`, `^` and `$` escaped, which `stuff` would read as escapes,
/// control keys and variables.
pub const PRELUDE: &str = r#"y=${t%#*}; x=${t##*#}
[ "$s" = - ] || { SCREENDIR=$s; export SCREENDIR; }
sc() { screen -S "$y" -p "$x" -X "$@"; }
cap() {
  f=$(mktemp) || return 1
  sc hardcopy "$f" && cat "$f"
  o=$?; rm -f "$f"; return $o
}
lit() { sc stuff "$(printf '%s' "$1" | sed 's/[\\^$]/\\&/g')"; }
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

/// The screen window an environment names: its folder of sockets (`-`: screen's own) and
/// `<sty>#<window>`, each plain, as they go to `screen` as arguments.
pub fn named(var: impl Fn(&str) -> Option<String>) -> Option<(String, String)> {
    let sty = var("STY")?;
    let window = var("WINDOW")?;
    let (server, name) = sty.split_once('.')?;
    let sty_ok = !server.is_empty() && server.bytes().all(|b| b.is_ascii_digit()) && plain(name, "");
    let window_ok = !window.is_empty() && window.bytes().all(|b| b.is_ascii_digit());
    let dir = match var("SCREENDIR") {
        Some(dir) if dir.starts_with('/') && !dir.contains("..") && plain(&dir, "") => dir,
        Some(_) => return None,
        None => "-".to_string(),
    };
    (sty_ok && window_ok).then(|| (dir, format!("{sty}#{window}")))
}

/// Whether the screen of `pane` (`<sty>#<window>`) is one of a process's parents (`up`: each
/// one's pid and name, from it upwards): its server's pid is the `STY`'s first part. Another
/// screen's variables, left over, name a server that isn't.
pub fn holds(pane: &str, up: &[(u32, String)]) -> bool {
    let server = pane.split_once('.').and_then(|(pid, _)| pid.parse::<u32>().ok());
    server.is_some_and(|server| up.iter().any(|(pid, name)| *pid == server && name.eq_ignore_ascii_case("screen")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string())
    }

    #[test]
    fn takes_only_a_plain_screen_window() {
        let found = named(env(&[("STY", "1234.pts-0.host"), ("WINDOW", "2")]));
        assert_eq!(found, Some(("-".into(), "1234.pts-0.host#2".into())));
        let dir = named(env(&[("STY", "9.work"), ("WINDOW", "0"), ("SCREENDIR", "/tmp/s")]));
        assert_eq!(dir, Some(("/tmp/s".into(), "9.work#0".into())));
        for no in [
            vec![("STY", "1234.work")],
            vec![("WINDOW", "1")],
            vec![("STY", "work"), ("WINDOW", "1")],
            vec![("STY", ".work"), ("WINDOW", "1")],
            vec![("STY", "12x.work"), ("WINDOW", "1")],
            vec![("STY", "12.a b"), ("WINDOW", "1")],
            vec![("STY", "12.a#b"), ("WINDOW", "1")],
            vec![("STY", "12.$(id)"), ("WINDOW", "1")],
            vec![("STY", "12.work"), ("WINDOW", "1a")],
            vec![("STY", "12.work"), ("WINDOW", "")],
            vec![("STY", "12.work"), ("WINDOW", "1"), ("SCREENDIR", "tmp/s")],
            vec![("STY", "12.work"), ("WINDOW", "1"), ("SCREENDIR", "/tmp/../etc")],
            vec![("STY", "12.work"), ("WINDOW", "1"), ("SCREENDIR", "/tmp/a;b")],
        ] {
            assert_eq!(named(env(&no)), None, "{no:?}");
        }
    }

    #[test]
    fn holds_only_a_session_its_server_is_a_parent_of() {
        let up = [(40, "claude".to_string()), (30, "bash".to_string()), (20, "screen".to_string())];
        assert!(holds("20.work#1", &up));
        assert!(!holds("21.work#1", &up), "another screen's, left over");
        assert!(!holds("30.work#1", &up), "a parent, but no screen");
        assert!(!holds("work#1", &up));
    }
}
