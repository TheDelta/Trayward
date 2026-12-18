//! A pane a session runs in that a program takes keys for and gives its text from outside: a tmux
//! pane ([`super::tmux`]), and on Linux a GNU screen window ([`super::gnu_screen`]), a kitty
//! window ([`super::kitty`]) or a WezTerm pane ([`super::wezterm`]). Each look and each run of
//! keys is one run of a script in a [`Shell`]: the same script for all (`BODY`), with what
//! reads and types in each terminal put in front of it ([`Kind`]). A text goes in an environment
//! variable, never on a command line, which other programs can read.

use super::tmux::{RUN_TIMEOUT, Shell, left};
use super::{Key, PART, Term};
use crate::i18n::t;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The program that shows a pane, and so how its script reads and types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Tmux,
    Screen,
    Kitty,
    WezTerm,
}

impl Kind {
    /// The functions its script reads and types with ([`BODY`]): `cap` writes what it shows,
    /// `lit` types `$1` as it is, `key` presses the key `$1` names (`semi`, `enter`, `escape`,
    /// `up`, `down`, `left`, `right`, `bspace`), `ready` writes `ok` when keys may go to it now.
    fn prelude(self) -> &'static str {
        match self {
            Kind::Tmux => super::tmux::PRELUDE,
            Kind::Screen => super::gnu_screen::PRELUDE,
            Kind::Kitty => super::kitty::PRELUDE,
            Kind::WezTerm => super::wezterm::PRELUDE,
        }
    }

    /// Its whole script: the arguments, what the checks read of a pane, its functions, the keys.
    fn script(self) -> String {
        format!("{HEAD}{}{BODY}", self.prelude())
    }

    /// Why keys didn't go: its pane changed since it was read.
    fn moved(self) -> &'static str {
        match self {
            Kind::Tmux => t("its tmux pane changed before the keys went, so none was pressed"),
            _ => t("its terminal changed before the keys went, so none was pressed"),
        }
    }

    /// Why keys didn't go: it takes none now.
    fn not_ready(self) -> &'static str {
        match self {
            Kind::Tmux => t("its tmux pane is scrolled back (copy mode) or synchronized with other panes"),
            _ => t("its terminal takes no keys right now"),
        }
    }

    /// Why a run failed, when the program said nothing.
    fn not_taken(self) -> &'static str {
        match self {
            Kind::Tmux => t("tmux didn't take it"),
            _ => t("its terminal didn't take it"),
        }
    }
}

/// The environment variable a text reaches the script in.
const TEXT_VAR: &str = "TRAYWARD_TMUX_TEXT";

/// The script's start: with the pane at `$1` (a tmux server's socket, a screen's folder, a
/// kitty's or WezTerm's socket) and `$2` (the pane in it), it waits `$3` seconds after the keys
/// named after `$4` and reads the pane, keys going only while the pane shows what the checks read
/// of it, whose SHA-256 `$4` is (see [`BODY`]). `v` hashes what the checks read of a pane: every
/// row with something on it, but those below the last rule (the input line's footer: a status
/// line, hints, which change by themselves) only as one each, and whether one says a turn runs
/// (Esc stops it); unless the last row ends a dialog, which is read whole.
const HEAD: &str = r#"s=$1; t=$2; w=$3; g=$4; shift 4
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
"#;

/// The keys, after the terminal's functions ([`Kind::prelude`]): presses those named after `$4`
/// (`text`: the next part of the text of [`TEXT_VAR`], which holds one part a line, literally;
/// `semi`: a semicolon, as its key code; `enter`, `escape`, `up`, `down`, `left`, `right`,
/// `bspace`; `gap`: a moment between a text's parts ([`super::PART_GAP`]), after which a pane
/// that ends as a dialog does takes no more keys: it writes `dialog` and ends, 8; `pause`: the
/// moment alone, between the parts of a text for a dialog's field), then, unless `$3` is `-`,
/// waits `$3` seconds and writes the SHA-256 of what the checks read of the pane (`v`) on a line,
/// and then what the pane shows. Before any key, the pane must take keys (`ready`: a tmux pane
/// not in a mode, scrolled back, where keys are tmux's commands, nor synchronized, nor its input
/// off), else it writes `mode` and ends (8); and, unless `$4` is `-`, show what it showed when it
/// was read, as far as the checks read it (a dialog that came up since would take the keys), else
/// it writes `moved` and ends (8).
const BODY: &str = r#"if [ $# -gt 0 ]; then
  m=$(ready) || exit 6
  [ "$m" = ok ] || { echo mode; exit 8; }
  if [ "$g" != - ]; then
    h=$(cap | v) || exit 6
    [ "${h%% *}" = "$g" ] || { echo moved; exit 8; }
  fi
fi
for k in "$@"; do
  case $k in
    text) p=${r%%"$n"*}; r=${r#*"$n"}; lit "$p" || exit 6;;
    gap) sleep 0.01
      l=$(cap | grep -v '^[[:space:]]*$' | tail -n 1)
      case $l in *[Ee]"sc to cancel"*) echo dialog; exit 8;; esac;;
    pause) sleep 0.01;;
    semi|enter|escape|up|down|left|right|bspace) key "$k" || exit 6;;
    *) exit 7;;
  esac
done
[ "$w" = "-" ] && exit 0
sleep "$w"
c=$(cap) || exit 6
h=$(printf '%s\n' "$c" | v)
printf '%s\n%s\n' "${h%% *}" "$c""#;

/// A pane a session runs in: which program shows it, where (`place`: a tmux server's socket, a
/// screen's folder, a kitty's or WezTerm's socket) and which one there (`pane`), and the shell
/// its scripts run in. Each look and each run of keys is one run of its script (about 150 ms
/// through `wsl.exe`, a few on Linux).
pub struct Pane<S> {
    shell: S,
    kind: Kind,
    place: String,
    pane: String,
    /// When it stops: no run starts after it, and none goes on past it, so nothing is typed
    /// after the phone was told it failed (the job's own end).
    until: Instant,
    /// The SHA-256 (hex) of what the checks read of the pane when it was last read, until keys
    /// went to it: keys go only while it still shows that (see [`BODY`]).
    seen: Mutex<Option<String>>,
    /// How long its last read took ([`Term::in_time`]).
    cost: Mutex<Option<Duration>>,
}

/// What a run of a pane's script is taken to take before one was timed.
pub(crate) const RUN: Duration = Duration::from_millis(300);

/// Whether `runs` that take `cost` each, and `waits`, end within `left`, with a quarter to spare.
pub(crate) fn fits(cost: Duration, runs: u32, waits: Duration, left: Duration) -> bool {
    let need = cost.saturating_mul(runs).saturating_add(waits);
    need.saturating_add(need / 4) <= left
}

/// `keys` as one run of the script: its words, and the text its `text` words type, one part a
/// line. A text goes in parts of [`PART`] characters a moment apart, as on a console: at once, a
/// long one looks like a paste to Claude Code, which shows it folded away. Semicolons at a part's
/// end go as their key code: tmux takes an argument that ends in one as the end of its command
/// (and `\;` as `;`).
pub(crate) fn words_of(keys: &[Key<'_>]) -> (Vec<&'static str>, String) {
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

impl<S: Shell> Pane<S> {
    /// A tmux pane: the server's socket, the pane's id (`%3`).
    pub fn new(shell: S, socket: String, pane: String, until: Instant) -> Self {
        Pane::of(Kind::Tmux, shell, socket, pane, until)
    }

    /// A pane of `kind` at `place`, the one there named `pane`; both checked by its module
    /// before, as they go to its program as arguments.
    pub fn of(kind: Kind, shell: S, place: String, pane: String, until: Instant) -> Self {
        Pane { shell, kind, place, pane, until, seen: Mutex::new(None), cost: Mutex::new(None) }
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn shell(&self) -> &S {
        &self.shell
    }

    /// Where its program is (a tmux server's socket, …), for a test's own commands.
    #[cfg(test)]
    pub(crate) fn place(&self) -> &str {
        &self.place
    }

    /// The pane at its place, for a test's own commands.
    #[cfg(test)]
    pub(crate) fn pane(&self) -> &str {
        &self.pane
    }

    pub fn until(&self) -> Instant {
        self.until
    }

    /// What the pane showed when it was last read (none: keys went since, or not read).
    fn seen(&self) -> MutexGuard<'_, Option<String>> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The terminals of the tmux clients that show this pane's session (a tmux pane's only).
    pub fn clients(&self) -> Vec<String> {
        if self.kind != Kind::Tmux {
            return Vec::new();
        }
        let args = [self.place.as_str(), &self.pane];
        let out = self.shell.run(super::tmux::CLIENTS_SCRIPT, &args, &[], RUN_TIMEOUT).map(|o| o.stdout_text());
        let ttys = out.unwrap_or_default();
        ttys.lines().map(str::trim).filter(|t| super::tmux::is_pty(t)).map(str::to_string).collect()
    }

    /// One run of the script: `words`, `text`, and then the pane's rows after `wait` (none: not
    /// read). With `guard`, keys go only while the pane shows what it showed when it was last
    /// read.
    fn run(&self, words: &[&str], text: Option<&str>, wait: Option<Duration>, guard: bool) -> std::io::Result<String> {
        let failed = |why: &str| std::io::Error::other(why.to_string());
        let reads = wait.is_some();
        let wait = wait.map_or_else(|| "-".to_string(), |w| format!("{:.2}", w.as_secs_f64()));
        let moved = || failed(self.kind.moved());
        // Guarded, but not read since keys went (or never): nothing to hold it to, so no keys.
        let seen = if guard { self.seen().clone().ok_or_else(moved)? } else { "-".to_string() };
        if !words.is_empty() {
            *self.seen() = None;
        }
        let mut args = vec![self.place.as_str(), &self.pane, &wait, &seen];
        args.extend_from_slice(words);
        let env: Vec<(&str, &str)> = text.map(|t| vec![(TEXT_VAR, t)]).unwrap_or_default();
        let time = left(self.until).ok_or_else(|| failed(t("it took too long")))?;
        let began = Instant::now();
        let out = self.shell.run(&self.kind.script(), &args, &env, time).map_err(|e| failed(&e))?;
        // A read alone (no keys, no wait), timed: what a run takes.
        if words.is_empty() && wait == "0.00" {
            *self.cost.lock().unwrap_or_else(PoisonError::into_inner) = Some(began.elapsed());
        }
        if !out.success {
            match out.stdout_text().trim() {
                "mode" => return Err(failed(self.kind.not_ready())),
                "moved" => return Err(moved()),
                "dialog" => return Err(failed(t("a dialog came up while it typed"))),
                _ => {}
            }
            let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(failed(if why.is_empty() { self.kind.not_taken() } else { &why }));
        }
        let said = out.stdout_text();
        if !reads {
            return Ok(said);
        }
        // Read: what the checks read of it, hashed, on a line of its own before the rows.
        let (hash, rows) = said.split_once('\n').unwrap_or((said.as_str(), ""));
        let hash = hash.trim();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(failed(self.kind.not_taken()));
        }
        *self.seen() = Some(hash.to_string());
        Ok(rows.to_string())
    }

    /// The run `keys` take, reading the pane after `wait` (none: not read): what it showed.
    /// It goes only while the pane shows what it showed when it was read (Esc alone, which
    /// stops a turn, goes anyway: the screen moves while one runs, and Esc picks nothing in a
    /// dialog).
    fn keys(&self, keys: &[Key<'_>], wait: Option<Duration>) -> std::io::Result<String> {
        let (words, text) = words_of(keys);
        // Screen keeps a character in 16 bits: one past them (an emoji) would arrive broken.
        if self.kind == Kind::Screen && text.chars().any(|c| u32::from(c) > 0xFFFF) {
            return Err(std::io::Error::other(t("GNU screen can't type emoji and other characters like them")));
        }
        let guard = !matches!(keys, [Key::Escape]);
        self.run(&words, Some(text.as_str()).filter(|t| !t.is_empty()), wait, guard)
    }
}

/// Rows as a pane's program writes them: one a line, without the spaces at their ends.
pub(crate) fn pane_rows(said: &str) -> Vec<String> {
    said.lines().map(|l| l.trim_end().to_string()).collect()
}

impl<S: Shell> Term for Pane<S> {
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
        let cost = self.cost.lock().unwrap_or_else(PoisonError::into_inner).unwrap_or(RUN);
        fits(cost, runs, waits, self.until.saturating_duration_since(Instant::now()))
    }
}

/// Whether `text` is made of plain characters only (letters, digits, `/._-`, and the `extra`
/// ones), so it can go to a terminal's program as an argument as it is.
pub(crate) fn plain(text: &str, extra: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c) || extra.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os::Output;

    /// A shell that runs nothing.
    pub(crate) struct Nowhere;

    impl Shell for Nowhere {
        fn run(&self, _: &str, _: &[&str], _: &[(&str, &str)], _: Duration) -> Result<Output, String> {
            Err("not here".into())
        }
    }

    /// Keys as a run of the script: texts in parts, one a line, semicolons at a part's end as
    /// their key code.
    #[test]
    fn presses_keys_in_runs() {
        let words = |keys: &[Key<'_>]| words_of(keys);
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

    /// Typing in a pane starts only if it can end in time: each run starts the shell.
    #[test]
    fn types_only_what_fits_its_time() {
        use crate::terminal::{ENTER_AFTER, LINE_LOOK, TYPE_TIMEOUT};
        let ms = Duration::from_millis;
        assert!(fits(ms(200), 3, ms(800), ms(2_000)));
        assert!(!fits(ms(200), 3, ms(800), ms(1_500)), "a quarter to spare");
        // Twenty lines at about 300 ms a run: more than a phone's text has.
        assert!(!fits(ms(300), 41, LINE_LOOK * 38 + ENTER_AFTER * 2, TYPE_TIMEOUT));
        assert!(!fits(Duration::MAX, u32::MAX, Duration::MAX, TYPE_TIMEOUT));
        let pane = Pane::new(Nowhere, "/tmp/s".into(), "%1".into(), Instant::now() + ms(1_000));
        assert!(!pane.in_time(3, ms(800)), "untimed, a run is taken to take {RUN:?}");
        *pane.cost.lock().unwrap() = Some(ms(10));
        assert!(pane.in_time(3, ms(700)));
    }

    /// Every terminal's script has the functions the keys use, and says the same things.
    #[test]
    fn each_terminal_reads_and_types_with_the_same_script() {
        for kind in [Kind::Tmux, Kind::Screen, Kind::Kitty, Kind::WezTerm] {
            let script = kind.script();
            for function in ["cap()", "lit()", "key()", "ready()"] {
                assert!(script.contains(function), "{kind:?}: {function}");
            }
            assert!(script.starts_with(HEAD) && script.ends_with(BODY), "{kind:?}");
            for why in [kind.moved(), kind.not_ready(), kind.not_taken()] {
                assert!(!why.is_empty());
            }
        }
        assert!(Kind::Tmux.moved().contains("tmux") && !Kind::Kitty.moved().contains("tmux"));
        let nowhere = Pane::of(Kind::Kitty, Nowhere, "unix:/tmp/k".into(), "1".into(), Instant::now());
        assert_eq!(nowhere.clients(), Vec::<String>::new(), "only tmux has clients");
        assert_eq!(nowhere.kind(), Kind::Kitty);
        // Its time is up: nothing runs.
        let late = nowhere.screen().unwrap_err().to_string();
        assert_eq!(late, t("it took too long"));
    }

    /// A pane's program answers with what's not a read: not taken, said why, or a mode.
    #[test]
    fn says_why_a_run_failed() {
        struct Says(bool, String, &'static str);
        impl Shell for Says {
            fn run(&self, _: &str, _: &[&str], _: &[(&str, &str)], _: Duration) -> Result<Output, String> {
                let (stdout, stderr) = (self.1.clone().into_bytes(), self.2.as_bytes().to_vec());
                Ok(Output { success: self.0, complete: true, stdout, stderr })
            }
        }
        let until = Instant::now() + Duration::from_secs(5);
        let pane = |says: Says| Pane::of(Kind::WezTerm, says, "/tmp/w".into(), "3".into(), until);
        let why =
            |ok: bool, out: &str, err: &'static str| pane(Says(ok, out.into(), err)).screen().unwrap_err().to_string();
        assert_eq!(why(false, "", ""), t("its terminal didn't take it"));
        assert_eq!(why(false, "", "no such pane"), "no such pane");
        assert_eq!(why(false, "mode\n", ""), t("its terminal takes no keys right now"));
        assert_eq!(why(false, "moved\n", ""), t("its terminal changed before the keys went, so none was pressed"));
        assert_eq!(why(false, "dialog\n", ""), t("a dialog came up while it typed"));
        assert_eq!(why(true, "not a hash\nrow", ""), t("its terminal didn't take it"));
        let hash = "a".repeat(64);
        let read = pane(Says(true, format!("{hash}\n❯ hi  \nrow\n"), ""));
        assert_eq!(read.screen().unwrap(), ["❯ hi", "row"]);
        // Read, so keys may go (the script holds them to that read); not read: none.
        assert!(read.press(&[Key::Enter]).is_ok());
        assert!(read.press(&[Key::Enter]).is_err(), "keys went since: read again first");
        assert!(read.press(&[Key::Escape]).is_ok(), "Esc alone goes anyway");
    }

    /// A tmux pane's clients are the terminals its program names (only real ones); a screen
    /// window types no emoji, before any run; a shell that can't run says so.
    #[test]
    fn asks_tmux_for_its_clients_and_screen_for_no_emoji() {
        struct Clients;
        impl Shell for Clients {
            fn run(&self, _: &str, _: &[&str], _: &[(&str, &str)], _: Duration) -> Result<Output, String> {
                let stdout = b"/dev/pts/3\n not a tty \n/dev/pts/12\n".to_vec();
                Ok(Output { success: true, complete: true, stdout, stderr: Vec::new() })
            }
        }
        let until = Instant::now() + Duration::from_secs(5);
        let tmux = Pane::new(Clients, "/tmp/s".into(), "%1".into(), until);
        assert_eq!(tmux.clients(), ["/dev/pts/3", "/dev/pts/12"]);
        assert_eq!((tmux.place(), tmux.pane(), tmux.until()), ("/tmp/s", "%1", until));
        let screen = Pane::of(Kind::Screen, Nowhere, "-".into(), "200.work#0".into(), until);
        let _: &Nowhere = screen.shell();
        let emoji = screen.press(&[Key::Text("hi 🎉")]).unwrap_err().to_string();
        assert_eq!(emoji, t("GNU screen can't type emoji and other characters like them"));
        assert_eq!(screen.screen().unwrap_err().to_string(), "not here");
    }

    #[test]
    fn takes_only_plain_arguments() {
        assert!(plain("/tmp/kitty.sock-123", ""));
        assert!(plain("unix:@kitty", ":@"));
        for no in ["", "a b", "a;b", "$(id)", "a\nb", "`x`"] {
            assert!(!plain(no, ":@"), "{no:?}");
        }
    }
}
