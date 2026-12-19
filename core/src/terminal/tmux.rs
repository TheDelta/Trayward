//! A tmux pane that a session runs in: read and typed into through tmux itself, whatever
//! terminal shows it (or none does). Its scripts run in a [`Shell`]: in WSL from Windows, in
//! the system's own shell on Linux ([`Sh`]). A text goes in an environment variable, never on a
//! command line, which other programs can read.

use super::{Key, PART, Term, Typed};
use crate::i18n::t;
use crate::os::Output;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Where a tmux pane's scripts run: `sh -c <script> sh <args>`, with `env` (whose values
/// never go on a command line), ending within `time`.
pub trait Shell: Send + Sync {
    fn run(&self, script: &str, args: &[&str], env: &[(&str, &str)], time: Duration) -> Result<Output, String>;
}

/// The system's own shell (`/bin/sh`), on Linux and other Unix systems.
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

/// A tmux pane a session runs in: the tmux server's socket and the pane's id (`%3`), and the
/// shell its scripts run in. Each look and each run of keys is one run of tmux (about 150 ms
/// through `wsl.exe`, a few on Linux).
pub struct Tmux<S> {
    shell: S,
    socket: String,
    pane: String,
    /// When it stops: no run starts after it, and none goes on past it, so nothing is typed
    /// after the phone was told it failed (the job's own end).
    until: Instant,
    /// The SHA-256 (hex) of what the checks read of the pane when it was last read, until keys
    /// went to it: keys go only while it still shows that (see [`TMUX_SCRIPT`]).
    seen: Mutex<Option<String>>,
    /// How long its last read took ([`Term::in_time`]).
    cost: Mutex<Option<Duration>>,
}

/// What a run of [`TMUX_SCRIPT`] is taken to take before one was timed.
const TMUX_RUN: Duration = Duration::from_millis(300);

/// Whether `runs` that take `cost` each, and `waits`, end within `left`, with a quarter to spare.
fn fits(cost: Duration, runs: u32, waits: Duration, left: Duration) -> bool {
    let need = cost.saturating_mul(runs).saturating_add(waits);
    need.saturating_add(need / 4) <= left
}

/// The environment variable a text reaches tmux in.
const TMUX_TEXT_VAR: &str = "TRAYWARD_TMUX_TEXT";

/// In the shell: with tmux server socket `$1`, in pane `$2`, presses the keys
/// named after `$4` (`text`: the next part of the text of [`TMUX_TEXT_VAR`], which holds one
/// part a line, literally; `semi`: a semicolon, as its key code; `enter`, `escape`, `up`,
/// `down`, `left`, `right`, `bspace`; `gap`: a moment between a text's parts ([`super::PART_GAP`]), after which a pane that ends
/// as a dialog does takes no more keys: it writes `dialog` and ends, 8; `pause`: the moment
/// alone, between the parts of a text for a dialog's field), then, unless `$3` is `-`, waits `$3`
/// seconds and writes the SHA-256 of what the checks read of the pane (`v`, below) on a line,
/// and then what the pane shows. Before any key, the pane must be as its screen was read: not
/// in a mode (copy mode, scrolled back, where keys are tmux's commands), its window's panes not
/// synchronized (keys would go to all of them) and its input not off, else it writes `mode`
/// and ends (8); and, unless `$4` is `-`, showing what it showed when it was read, as far as
/// the checks read it, whose SHA-256 `$4` is (a dialog that came up since would take the keys),
/// else it writes `moved` and ends (8).
///
/// What the checks read (`v`): every row with something on it, but those below the last rule
/// (the input line's footer: a status line, hints, which change by themselves) only as one
/// each, and whether one says a turn runs (Esc stops it); unless the last row ends a dialog,
/// which is read whole.
const TMUX_SCRIPT: &str = r#"s=$1; t=$2; w=$3; g=$4; shift 4
r=$TRAYWARD_TMUX_TEXT
n='
'
v() {
  sed 's/[[:space:]]*$//' | grep -v '^$' | awk '
    { row[NR] = $0 }
    /^(╭|╰)?──────────(─)*(╮|╯)?$/ { last = NR }
    END {
      d = tolower(row[NR]) ~ /esc to cancel/
      for (i = 1; i <= NR; i++)
        if (d || i <= last) print row[i]
        else if (tolower(row[i]) ~ /esc to interrupt/) print "x"
        else print "-"
    }' | sha256sum
}
if [ $# -gt 0 ]; then
  m=$(tmux -S "$s" display-message -p -t "$t" '#{pane_in_mode}#{synchronize-panes}#{pane_input_off}') || exit 6
  [ "$m" = 000 ] || { echo mode; exit 8; }
  if [ "$g" != - ]; then
    h=$(tmux -S "$s" capture-pane -p -t "$t" | v) || exit 6
    [ "${h%% *}" = "$g" ] || { echo moved; exit 8; }
  fi
fi
for k in "$@"; do
  case $k in
    text) p=${r%%"$n"*}; r=${r#*"$n"}; tmux -S "$s" send-keys -t "$t" -l -- "$p" || exit 6;;
    gap) sleep 0.01
      l=$(tmux -S "$s" capture-pane -p -t "$t" | grep -v '^[[:space:]]*$' | tail -n 1)
      case $l in *[Ee]"sc to cancel"*) echo dialog; exit 8;; esac;;
    pause) sleep 0.01;;
    semi) tmux -S "$s" send-keys -t "$t" -H 3b || exit 6;;
    enter) tmux -S "$s" send-keys -t "$t" Enter || exit 6;;
    escape) tmux -S "$s" send-keys -t "$t" Escape || exit 6;;
    up) tmux -S "$s" send-keys -t "$t" Up || exit 6;;
    down) tmux -S "$s" send-keys -t "$t" Down || exit 6;;
    left) tmux -S "$s" send-keys -t "$t" Left || exit 6;;
    right) tmux -S "$s" send-keys -t "$t" Right || exit 6;;
    bspace) tmux -S "$s" send-keys -t "$t" BSpace || exit 6;;
    *) exit 7;;
  esac
done
[ "$w" = "-" ] && exit 0
sleep "$w"
c=$(tmux -S "$s" capture-pane -p -t "$t") || exit 6
h=$(printf '%s\n' "$c" | v)
printf '%s\n%s\n' "${h%% *}" "$c""#;

/// In the shell: the terminals of the tmux clients that show pane `$2`'s session
/// (tmux server socket `$1`), one a line.
pub const CLIENTS_SCRIPT: &str = r#"tmux -S "$1" list-clients -t "$2" -F '#{client_tty}'"#;

/// `keys` as one run of [`TMUX_SCRIPT`]: its words, and the text its `text` words type, one
/// part a line. A text goes in parts of [`PART`] characters a moment apart, as on a console:
/// at once, a long one looks like a paste to Claude Code, which shows it folded away. Semicolons
/// at a part's end go as their key code: tmux takes an argument that ends in one as the end of
/// its command (and `\;` as `;`).
fn tmux_keys(keys: &[Key<'_>]) -> (Vec<&'static str>, String) {
    let (mut words, mut text) = (Vec::new(), String::new());
    for key in keys {
        match key {
            Key::Text(line) | Key::Field(line) => {
                // Between a field's parts only a moment: a dialog shows, the one it's for.
                let gap = if matches!(key, Key::Field(_)) { "pause" } else { "gap" };
                let chars: Vec<char> = line.chars().collect();
                for (n, part) in chars.chunks(PART).enumerate() {
                    if n > 0 {
                        words.push(gap);
                    }
                    let part: String = part.iter().collect();
                    let body = part.trim_end_matches(';');
                    if !body.is_empty() {
                        words.push("text");
                        text.push_str(body);
                        text.push('\n');
                    }
                    words.extend(std::iter::repeat_n("semi", part.len() - body.len()));
                }
            }
            Key::Enter => words.push("enter"),
            Key::Escape => words.push("escape"),
            Key::Up => words.push("up"),
            Key::Down => words.push("down"),
            Key::Left => words.push("left"),
            Key::Right => words.push("right"),
            Key::Backspace => words.push("bspace"),
        }
    }
    (words, text)
}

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

impl<S: Shell> Tmux<S> {
    pub fn new(shell: S, socket: String, pane: String, until: Instant) -> Self {
        Tmux { shell, socket, pane, until, seen: Mutex::new(None), cost: Mutex::new(None) }
    }

    /// A pane [`TTY_SCRIPT`] named: as [`resolved`] took it.
    pub fn shell(&self) -> &S {
        &self.shell
    }

    /// The server's socket, for a test's own `tmux` commands.
    #[cfg(test)]
    fn socket(&self) -> &str {
        &self.socket
    }

    /// The pane, for a test's own `tmux` commands.
    #[cfg(test)]
    fn pane(&self) -> &str {
        &self.pane
    }

    pub fn until(&self) -> Instant {
        self.until
    }

    /// What the pane showed when it was last read (none: keys went since, or not read).
    fn seen(&self) -> MutexGuard<'_, Option<String>> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One run of [`TMUX_SCRIPT`]: `words`, `text`, and then the pane's rows after `wait`
    /// (none: not read). With `guard`, keys go only while the pane shows what it showed when
    /// it was last read.
    fn run(&self, words: &[&str], text: Option<&str>, wait: Option<Duration>, guard: bool) -> std::io::Result<String> {
        let failed = |why: &str| std::io::Error::other(why.to_string());
        let reads = wait.is_some();
        let wait = wait.map_or_else(|| "-".to_string(), |w| format!("{:.2}", w.as_secs_f64()));
        let moved = || failed(t("its tmux pane changed before the keys went, so none was pressed"));
        // Guarded, but not read since keys went (or never): nothing to hold it to, so no keys.
        let seen = if guard { self.seen().clone().ok_or_else(moved)? } else { "-".to_string() };
        if !words.is_empty() {
            *self.seen() = None;
        }
        let mut args = vec![self.socket.as_str(), &self.pane, &wait, &seen];
        args.extend_from_slice(words);
        let env: Vec<(&str, &str)> = text.map(|t| vec![(TMUX_TEXT_VAR, t)]).unwrap_or_default();
        let time = left(self.until).ok_or_else(|| failed(t("it took too long")))?;
        let began = Instant::now();
        let out = self.shell.run(TMUX_SCRIPT, &args, &env, time).map_err(|e| failed(&e))?;
        // A read alone (no keys, no wait), timed: what a run takes.
        if words.is_empty() && wait == "0.00" {
            *self.cost.lock().unwrap_or_else(PoisonError::into_inner) = Some(began.elapsed());
        }
        if !out.success {
            match out.stdout_text().trim() {
                "mode" => {
                    return Err(failed(t(
                        "its tmux pane is scrolled back (copy mode) or synchronized with other panes",
                    )));
                }
                "moved" => return Err(moved()),
                "dialog" => return Err(failed(t("a dialog came up while it typed"))),
                _ => {}
            }
            let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(failed(if why.is_empty() { t("tmux didn't take it") } else { &why }));
        }
        let said = out.stdout_text();
        if !reads {
            return Ok(said);
        }
        // Read: what the checks read of it, hashed, on a line of its own before the rows.
        let (hash, rows) = said.split_once('\n').unwrap_or((said.as_str(), ""));
        let hash = hash.trim();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(failed(t("tmux didn't take it")));
        }
        *self.seen() = Some(hash.to_string());
        Ok(rows.to_string())
    }

    /// The run `keys` take, reading the pane after `wait` (none: not read): what it showed.
    /// It goes only while the pane shows what it showed when it was read (Esc alone, which
    /// stops a turn, goes anyway: the screen moves while one runs, and Esc picks nothing in a
    /// dialog).
    fn keys(&self, keys: &[Key<'_>], wait: Option<Duration>) -> std::io::Result<String> {
        let (words, text) = tmux_keys(keys);
        let guard = !matches!(keys, [Key::Escape]);
        self.run(&words, Some(text.as_str()).filter(|t| !t.is_empty()), wait, guard)
    }

    /// The terminals of the tmux clients that show this pane's session.
    pub fn clients(&self) -> Vec<String> {
        let args = [self.socket.as_str(), &self.pane];
        let out = self.shell.run(CLIENTS_SCRIPT, &args, &[], RUN_TIMEOUT).map(|o| o.stdout_text());
        out.unwrap_or_default().lines().map(str::trim).filter(|t| is_pty(t)).map(str::to_string).collect()
    }
}

/// Rows as tmux writes a pane: one a line, without the spaces at their ends.
fn pane_rows(said: &str) -> Vec<String> {
    said.lines().map(|l| l.trim_end().to_string()).collect()
}

impl<S: Shell> Term for Tmux<S> {
    fn screen(&self) -> std::io::Result<Vec<String>> {
        self.run(&[], None, Some(Duration::ZERO), false).map(|said| pane_rows(&said))
    }

    fn press(&self, keys: &[Key<'_>]) -> std::io::Result<()> {
        self.keys(keys, None).map(|_| ())
    }

    fn press_look(&self, keys: &[Key<'_>], wait: Duration) -> std::io::Result<Vec<String>> {
        self.keys(keys, Some(wait)).map(|said| pane_rows(&said))
    }

    fn in_time(&self, runs: u32, waits: Duration) -> bool {
        let cost = self.cost.lock().unwrap_or_else(PoisonError::into_inner).unwrap_or(TMUX_RUN);
        fits(cost, runs, waits, self.until.saturating_duration_since(Instant::now()))
    }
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
    use crate::terminal::{
        ENTER_AFTER, LINE_LOOK, TYPE_TIMEOUT, answer_checked, dialog_of, stop_checked, type_checked,
    };
    use crate::web::router::Answer;

    /// A shell that runs nothing.
    struct Nowhere;

    impl Shell for Nowhere {
        fn run(&self, _: &str, _: &[&str], _: &[(&str, &str)], _: Duration) -> Result<Output, String> {
            Err("not here".into())
        }
    }

    /// Keys as a run of tmux: texts in parts, one a line, semicolons at a part's end as their
    /// key code.
    #[test]
    fn presses_keys_in_tmux_runs() {
        let words = |keys: &[Key<'_>]| tmux_keys(keys);
        let run = |words: &[&'static str], text: &str| (words.to_vec(), text.to_string());
        assert_eq!(words(&[Key::Text("hi")]), run(&["text"], "hi\n"));
        assert_eq!(words(&[Key::Enter, Key::Escape]), run(&["enter", "escape"], ""));
        assert_eq!(words(&[Key::Text("ls;;")]), run(&["text", "semi", "semi"], "ls\n"));
        assert_eq!(words(&[Key::Text(";")]), run(&["semi"], ""));
        assert_eq!(words(&[Key::Text("a\\;")]), run(&["text", "semi"], "a\\\n"));
        assert_eq!(words(&[Key::Text("")]), run(&[], ""));
        assert_eq!(words(&[Key::Text("a"), Key::Enter, Key::Text("b")]), run(&["text", "enter", "text"], "a\nb\n"));
        // A long text in parts, a moment apart; a part that ends in a semicolon as any other text.
        let long = "grüße 🎉 one two three four five six seven";
        let parts = ["grüße 🎉 one two ", "three four five ", "six seven", ""].join("\n");
        assert_eq!(words(&[Key::Text(long)]), run(&["text", "gap", "text", "gap", "text"], &parts));
        // Into a dialog's field: only a moment between its parts, no look for a dialog.
        assert_eq!(words(&[Key::Field(long)]), run(&["text", "pause", "text", "pause", "text"], &parts));
        let arrows = [Key::Down, Key::Up, Key::Left, Key::Right, Key::Backspace];
        assert_eq!(words(&arrows), run(&["down", "up", "left", "right", "bspace"], ""));
        let semi = format!("{};b", "a".repeat(PART - 1));
        assert_eq!(
            words(&[Key::Text(&semi)]),
            run(&["text", "semi", "gap", "text"], &format!("{}\nb\n", "a".repeat(PART - 1)))
        );
    }

    /// Typing in a tmux pane starts only if it can end in time: each run starts the shell.
    #[test]
    fn types_into_tmux_only_what_fits_its_time() {
        let ms = Duration::from_millis;
        assert!(fits(ms(200), 3, ms(800), ms(2_000)));
        assert!(!fits(ms(200), 3, ms(800), ms(1_500)), "a quarter to spare");
        // Twenty lines at about 300 ms a run: more than a phone's text has.
        assert!(!fits(ms(300), 41, LINE_LOOK * 38 + ENTER_AFTER * 2, TYPE_TIMEOUT));
        assert!(!fits(Duration::MAX, u32::MAX, Duration::MAX, TYPE_TIMEOUT));
        let tmux = Tmux::new(Nowhere, "/tmp/s".into(), "%1".into(), Instant::now() + ms(1_000));
        assert!(!tmux.in_time(3, ms(800)), "untimed, a run is taken to take {TMUX_RUN:?}");
        *tmux.cost.lock().unwrap() = Some(ms(10));
        assert!(tmux.in_time(3, ms(700)));
    }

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
        assert_eq!(pane_rows("a  \r\nb\n"), ["a", "b"]);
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

    /// Types into, reads, answers and stops a session in a real tmux pane (on Windows, in WSL's
    /// Ubuntu): a Python
    /// program draws Claude Code's input line (or a dialog, or a turn running) and logs what it
    /// reads, raw. Text with quotes, a `$`, emoji and a semicolon at its end arrives as typed,
    /// a line break as a backslash and Enter, Enter on its own. Needs tmux and Python (on
    /// Windows, a running Ubuntu with them); run by hand (`cargo test -p trayward-core tmux_pane --
    /// --ignored`).
    #[test]
    #[ignore = "starts tmux; needs tmux and Python (on Windows, in a running Ubuntu in WSL)"]
    fn works_in_a_tmux_pane() {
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
            TestShell.run(copy, &[t.socket(), t.pane()], &[], Duration::from_secs(20)).unwrap();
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
            TestShell.run(key, &[t.socket(), t.pane()], &[], Duration::from_secs(20)).unwrap();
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
tmux new-session -d -s "$n" -x 100 -y 30 python3 -c "$@" || exit 1
i=0; while [ ! -e "$l.ready" ] && [ $i -lt 50 ]; do sleep 0.1; i=$((i+1)); done
sleep 0.2
tmux display-message -p -t "$n" '#{socket_path} #{pane_id}'"#;
        let said = sh(start, &[&name, &log, fake, &log, mode, draft]);
        let (socket, pane) = said.trim().rsplit_once(' ').map(|(s, p)| (s.to_string(), p.to_string())).unwrap();
        let tmux = Tmux::new(TestShell, socket, pane, Instant::now() + Duration::from_secs(60));
        let said = work(&tmux);
        std::thread::sleep(Duration::from_millis(500));
        let read = sh(r#"cat "$2"; tmux kill-session -t "$1"; rm -f "$2" "$2.ready""#, &[&name, &log]);
        let got = read.lines().map(|l| serde_json::from_str::<String>(l).unwrap()).collect();
        (got, said)
    }
}
