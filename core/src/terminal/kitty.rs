//! A kitty window a session runs in (on Linux), read and typed into through kitty's remote
//! control (`kitten @`): only where the user switched it on, with kitty listening on a socket
//! (`allow_remote_control` and `listen_on` in `kitty.conf`), which kitty names to the programs
//! in it (`KITTY_LISTEN_ON`, with `KITTY_WINDOW_ID`). Taken only while kitty says the session's
//! process is in front in that window, or the window's own process is its parent on the same
//! terminal ([`holds`]).

use super::pane::plain;
use super::reach::Process;

/// What a kitty window's script reads and types with ([`super::pane`]): `$b` is kitty's
/// `kitten`, `$s` kitty's socket (`unix:…`), `$t` the window's id. A text goes through standard
/// input, which kitty takes as it is (as an argument, it would read escapes in it).
pub const PRELUDE: &str = r#"kc() { "$b" @ --to "$s" "$@"; }
cap() { kc get-text --match "id:$t"; }
lit() { printf '%s' "$1" | kc send-text --match "id:$t" --stdin; }
key() {
  case $1 in
    semi) lit ';';;
    bspace) kc send-key --match "id:$t" backspace;;
    *) kc send-key --match "id:$t" "$1";;
  esac
}
ready() { echo ok; }
"#;

/// In the shell: kitty's windows (`kitten` is `$1`, kitty's socket `$2`), as JSON.
pub const LS_SCRIPT: &str = r#""$1" @ --to "$2" ls"#;

/// The kitty window an environment names: kitty's socket (a Unix socket's path, or an abstract
/// one's name) and the window's id, each plain, as they go to `kitten` as arguments.
pub fn named(var: impl Fn(&str) -> Option<String>) -> Option<(String, String)> {
    let window = var("KITTY_WINDOW_ID")?;
    let socket = var("KITTY_LISTEN_ON")?;
    let at = socket.strip_prefix("unix:")?;
    let socket_ok = match at.strip_prefix('@') {
        Some(name) => plain(name, ""),
        None => at.starts_with('/') && !at.contains("..") && plain(at, ""),
    };
    let window_ok = !window.is_empty() && window.bytes().all(|b| b.is_ascii_digit());
    (socket_ok && window_ok).then_some((socket, window))
}

/// Whether kitty's windows (`ls`, as [`LS_SCRIPT`] writes them) have window `window` with the
/// session's process in front in it (kitty lists the processes in front on the window's own
/// terminal), or with one of its parents as the window's own process, on the session's terminal
/// (a turn's command may be in front for a moment). A session on a terminal of its own inside
/// the window (an editor's terminal, `script`) is neither: keys would go to the program around
/// it.
pub fn holds(ls: &str, window: &str, session: &Process<'_>) -> bool {
    let Ok(serde_json::Value::Array(os_windows)) = serde_json::from_str(ls) else {
        return false;
    };
    let window: Option<u64> = window.parse().ok();
    let tabs = os_windows.iter().filter_map(|w| w.get("tabs")?.as_array()).flatten();
    let windows = tabs.filter_map(|tab| tab.get("windows")?.as_array()).flatten();
    windows.filter(|w| w.get("id").and_then(serde_json::Value::as_u64) == window).any(|w| {
        let pids = |v: &serde_json::Value| v.get("pid").and_then(serde_json::Value::as_u64);
        let front = w.get("foreground_processes").and_then(serde_json::Value::as_array);
        let in_front = front.is_some_and(|f| f.iter().filter_map(pids).any(|p| p == u64::from(session.pid)));
        let own = pids(w).and_then(|own| session.up.iter().find(|parent| u64::from(parent.pid) == own));
        in_front || own.is_some_and(|own| own.tty.as_deref() == Some(session.tty))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os::Ancestor;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string())
    }

    #[test]
    fn takes_only_a_plain_kitty_window() {
        let found = named(env(&[("KITTY_WINDOW_ID", "3"), ("KITTY_LISTEN_ON", "unix:/tmp/kitty-1000")]));
        assert_eq!(found, Some(("unix:/tmp/kitty-1000".into(), "3".into())));
        let abstract_socket = named(env(&[("KITTY_WINDOW_ID", "1"), ("KITTY_LISTEN_ON", "unix:@kitty-12")]));
        assert_eq!(abstract_socket, Some(("unix:@kitty-12".into(), "1".into())));
        for no in [
            vec![("KITTY_WINDOW_ID", "3")],
            vec![("KITTY_LISTEN_ON", "unix:/tmp/k")],
            vec![("KITTY_WINDOW_ID", "3"), ("KITTY_LISTEN_ON", "tcp:localhost:12345")],
            vec![("KITTY_WINDOW_ID", "3"), ("KITTY_LISTEN_ON", "unix:tmp/k")],
            vec![("KITTY_WINDOW_ID", "3"), ("KITTY_LISTEN_ON", "unix:/tmp/../k")],
            vec![("KITTY_WINDOW_ID", "3"), ("KITTY_LISTEN_ON", "unix:/tmp/a b")],
            vec![("KITTY_WINDOW_ID", "3"), ("KITTY_LISTEN_ON", "unix:@")],
            vec![("KITTY_WINDOW_ID", "3x"), ("KITTY_LISTEN_ON", "unix:/tmp/k")],
            vec![("KITTY_WINDOW_ID", ""), ("KITTY_LISTEN_ON", "unix:/tmp/k")],
        ] {
            assert_eq!(named(env(&no)), None, "{no:?}");
        }
    }

    #[test]
    fn holds_only_a_window_the_session_is_in() {
        let ls = r#"[{"id": 1, "tabs": [{"windows": [
            {"id": 1, "pid": 100, "foreground_processes": [{"pid": 100}]},
            {"id": 2, "pid": 200, "foreground_processes": [{"pid": 250}]}
        ]}]}]"#;
        let p = |pid: u32, name: &str, tty: &str| Ancestor { pid, name: name.into(), tty: Some(tty.into()) };
        let up = [p(250, "claude", "/dev/pts/3"), p(200, "bash", "/dev/pts/3")];
        let session = Process { pid: 250, tty: "/dev/pts/3", up: &up };
        assert!(holds(ls, "2", &session), "in front in it");
        let behind = [p(999, "claude", "/dev/pts/3"), p(200, "bash", "/dev/pts/3")];
        let behind = Process { pid: 999, tty: "/dev/pts/3", up: &behind };
        assert!(holds(ls, "2", &behind), "its window's own process is a parent, on its terminal");
        // On a terminal of its own inside the window (an editor's, `script`): the keys would go
        // to the program around it.
        let nested = [p(999, "claude", "/dev/pts/9"), p(300, "nvim", "/dev/pts/3"), p(200, "bash", "/dev/pts/3")];
        assert!(!holds(ls, "2", &Process { pid: 999, tty: "/dev/pts/9", up: &nested }));
        assert!(!holds(ls, "1", &session), "another window");
        assert!(!holds(ls, "3", &session), "no such window");
        assert!(!holds("not json", "2", &session));
        assert!(!holds(r#"{"tabs": []}"#, "2", &session));
        assert!(!holds(r#"[{"tabs": [{"windows": [{"id": 2}]}]}]"#, "2", &session));
    }
}
