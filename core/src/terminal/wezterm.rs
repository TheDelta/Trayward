//! A WezTerm pane a session runs in (on Linux), read and typed into through `wezterm cli`, which
//! talks to WezTerm over the socket it names to the programs in it (`WEZTERM_UNIX_SOCKET`, with
//! `WEZTERM_PANE`). Taken only while WezTerm says that pane's terminal is the session's
//! ([`holds`]).

use super::pane::plain;

/// What a WezTerm pane's script reads and types with ([`super::pane`]): `$b` is WezTerm's
/// program, `$s` its socket, `$t` the pane's id. A text goes through standard input, not as a paste (which
/// Claude Code would show folded away); keys as the bytes a terminal sends for them.
pub const PRELUDE: &str = r#"wz() { WEZTERM_UNIX_SOCKET=$s "$b" cli --no-auto-start "$@"; }
cap() { wz get-text --pane-id "$t"; }
lit() { printf '%s' "$1" | wz send-text --no-paste --pane-id "$t"; }
key() {
  case $1 in
    semi) lit ';';;
    enter) lit "$(printf '\r')";;
    escape) lit "$(printf '\033')";;
    up) lit "$(printf '\033[A')";;
    down) lit "$(printf '\033[B')";;
    right) lit "$(printf '\033[C')";;
    left) lit "$(printf '\033[D')";;
    bspace) lit "$(printf '\177')";;
  esac
}
ready() { echo ok; }
"#;

/// In the shell: WezTerm's panes (its program `$1`, its socket `$2`), as JSON.
pub const LIST_SCRIPT: &str = r#"WEZTERM_UNIX_SOCKET=$2 "$1" cli --no-auto-start list --format json"#;

/// The WezTerm pane an environment names: WezTerm's socket and the pane's id, each plain, as
/// they go to `wezterm` as arguments.
pub fn named(var: impl Fn(&str) -> Option<String>) -> Option<(String, String)> {
    let pane = var("WEZTERM_PANE")?;
    let socket = var("WEZTERM_UNIX_SOCKET")?;
    let socket_ok = socket.starts_with('/') && !socket.contains("..") && plain(&socket, "");
    let pane_ok = !pane.is_empty() && pane.bytes().all(|b| b.is_ascii_digit());
    (socket_ok && pane_ok).then_some((socket, pane))
}

/// Whether WezTerm's panes (`list`, as [`LIST_SCRIPT`] writes them) have pane `pane` on
/// terminal `tty`, the session's.
pub fn holds(list: &str, pane: &str, tty: &str) -> bool {
    let Ok(serde_json::Value::Array(panes)) = serde_json::from_str(list) else {
        return false;
    };
    let pane: Option<u64> = pane.parse().ok();
    panes.iter().any(|p| {
        p.get("pane_id").and_then(serde_json::Value::as_u64) == pane
            && p.get("tty_name").and_then(serde_json::Value::as_str) == Some(tty)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string())
    }

    #[test]
    fn takes_only_a_plain_wezterm_pane() {
        let found = named(env(&[("WEZTERM_PANE", "4"), ("WEZTERM_UNIX_SOCKET", "/run/user/1000/wezterm/gui-sock-9")]));
        assert_eq!(found, Some(("/run/user/1000/wezterm/gui-sock-9".into(), "4".into())));
        for no in [
            vec![("WEZTERM_PANE", "4")],
            vec![("WEZTERM_UNIX_SOCKET", "/tmp/w")],
            vec![("WEZTERM_PANE", "4"), ("WEZTERM_UNIX_SOCKET", "tmp/w")],
            vec![("WEZTERM_PANE", "4"), ("WEZTERM_UNIX_SOCKET", "/tmp/../w")],
            vec![("WEZTERM_PANE", "4"), ("WEZTERM_UNIX_SOCKET", "/tmp/a;b")],
            vec![("WEZTERM_PANE", "x"), ("WEZTERM_UNIX_SOCKET", "/tmp/w")],
            vec![("WEZTERM_PANE", ""), ("WEZTERM_UNIX_SOCKET", "/tmp/w")],
        ] {
            assert_eq!(named(env(&no)), None, "{no:?}");
        }
    }

    #[test]
    fn holds_only_the_pane_on_the_sessions_terminal() {
        let list = r#"[{"pane_id": 0, "tty_name": "/dev/pts/2"}, {"pane_id": 4, "tty_name": "/dev/pts/7"}]"#;
        assert!(holds(list, "4", "/dev/pts/7"));
        assert!(!holds(list, "4", "/dev/pts/2"), "another pane's terminal");
        assert!(!holds(list, "5", "/dev/pts/7"), "no such pane");
        assert!(!holds("not json", "4", "/dev/pts/7"));
        assert!(!holds(r#"[{"pane_id": 4}]"#, "4", "/dev/pts/7"));
    }
}
