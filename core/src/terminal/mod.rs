//! Keys in a session's terminal: the checks before and after each key Trayward presses there
//! for a phone or the live view, the same for every terminal it reaches ([`Term`]: a console on
//! Windows, a tmux pane in WSL or on Linux, [`tmux`]; on Linux also a GNU screen, kitty or
//! WezTerm pane, [`reach`]).
//!
//! It types only when nobody used the PC for a moment ([`AT_PC`], [`Pc`]) and the screen shows
//! Claude Code's input line empty, and presses Enter only when the line then shows the text
//! whole and the PC still wasn't used (`web::screen` reads the screen); a dialog is answered
//! only while it's the one the answer is for, a turn stopped only while one runs. Else nothing
//! is pressed, and it says why ([`Typed`]).

pub mod gnu_screen;
pub mod jobs;
pub mod kitty;
pub mod live;
pub mod pane;
pub mod reach;
pub mod tmux;
pub mod wezterm;

use crate::web::router::Answer;
use crate::web::screen::{self, Dialog, DialogKind, Line};
use std::time::{Duration, Instant};

/// Someone at the PC: how long nobody has used its keyboard or mouse.
pub trait Pc {
    /// None: not known (the desktop doesn't say), which counts as in use.
    fn idle(&self) -> Option<Duration>;
}

/// Whether someone used the PC less than [`AT_PC`] ago, or it isn't known.
fn in_use(pc: &dyn Pc) -> bool {
    pc.idle().is_none_or(|idle| idle < AT_PC)
}

/// Whether someone used the PC since `since` (or it isn't known): it's been idle for less.
fn used_since(pc: &dyn Pc, since: Instant) -> bool {
    pc.idle().is_none_or(|idle| idle < since.elapsed())
}

/// After an answer's key, how often and how far apart the helper looks whether its dialog
/// went (1.5 seconds in all): only then was it taken.
pub const ANSWER_LOOKS: u32 = 6;

pub const ANSWER_LOOK_GAP: Duration = Duration::from_millis(250);

/// How long typing gets.
pub const TYPE_TIMEOUT: Duration = Duration::from_secs(10);

/// The pause between the text and Enter: both at once look like a paste to Claude Code,
/// which keeps a pasted Enter as a line break, and the text would wait there unsent. It's
/// also the time Claude Code gets to show the text, before the screen is read again.
pub const ENTER_AFTER: Duration = Duration::from_millis(400);

/// Someone used the PC's keyboard or mouse less than this ago: they may be typing in that
/// terminal, and a text would go in with theirs. Nothing is typed.
pub const AT_PC: Duration = Duration::from_secs(10);

/// The text goes in parts of this many characters, a moment apart, as fast typing would:
/// a long text at once may look like a paste to Claude Code, which then shows it folded
/// away, not as typed.
pub const PART: usize = 16;

/// The moment between the parts.
pub const PART_GAP: Duration = Duration::from_millis(10);

/// Before a line break's Enter, and after it: time for Claude Code to show the line.
pub const LINE_LOOK: Duration = Duration::from_millis(150);

/// Tests that type into a real terminal: whether `terminal`'s can run here, which takes
/// `programs`. Where one is missing the test checks nothing, and says so; unless the environment
/// names the terminal as one that's here (`TRAYWARD_REAL_TERMINALS=tmux,kitty`, as CI and the
/// Linux check set it): then it fails, so that a test can't pass there without having run.
#[cfg(any(test, feature = "testing"))]
#[allow(clippy::print_stderr, reason = "a test's note of what it left out, read in its output")]
pub fn real_terminal(terminal: &str, programs: &[&str]) -> bool {
    let Some(missing) = programs.iter().find(|program| crate::os::find_program(program).is_none()) else {
        return true;
    };
    assert!(!named_real(terminal), "{terminal} is named in TRAYWARD_REAL_TERMINALS, but {missing} isn't installed");
    eprintln!("SKIPPED: no {missing}, so nothing is typed into {terminal} here");
    false
}

/// Whether the environment names `terminal` as one whose real test must run here
/// ([`real_terminal`]).
#[cfg(any(test, feature = "testing"))]
pub fn named_real(terminal: &str) -> bool {
    std::env::var("TRAYWARD_REAL_TERMINALS").is_ok_and(|named| named.split(',').any(|name| name.trim() == terminal))
}

/// What became of a text the helper was to type, and the word it writes for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Typed {
    /// Typed and sent (Enter pressed): `typed`.
    Sent,
    /// The session has no console to attach to (any more): `gone`.
    Gone,
    /// Someone used the PC a moment ago ([`AT_PC`]): nothing typed. `in_use`.
    InUse,
    /// Claude Code's input line holds a text already: nothing typed. `draft`.
    Draft,
    /// No empty input line on the screen (a menu or dialog in its place): nothing typed.
    /// `unseen`.
    Unseen,
    /// Typed, but the line didn't show it whole, or the PC was used meanwhile: not sent,
    /// it waits in the input line. `unsent`. (An answer: its key pressed, but the dialog is
    /// still there.)
    Unsent,
    /// No dialog a phone can answer on the screen: `none`.
    NoDialog,
    /// Not the dialog the answer was for, or not an option a phone may pick: `changed`.
    Changed,
    /// No turn running to stop: `idle`.
    Idle,
    /// A turn runs (its footer says Esc stops it), and a dialog it brings up would take the
    /// keys: nothing typed. `busy`.
    Busy,
    /// Its terminal is no console on Windows (one of VS Code's WSL window): `unreachable`.
    Unreachable,
    /// It couldn't be typed, and why: `failed <why>`.
    Failed(String),
}

impl Typed {
    pub fn line(&self) -> String {
        match self {
            Typed::Sent => "typed".into(),
            Typed::Gone => "gone".into(),
            Typed::InUse => "in_use".into(),
            Typed::Draft => "draft".into(),
            Typed::Unseen => "unseen".into(),
            Typed::Unsent => "unsent".into(),
            Typed::NoDialog => "none".into(),
            Typed::Changed => "changed".into(),
            Typed::Idle => "idle".into(),
            Typed::Busy => "busy".into(),
            Typed::Unreachable => "unreachable".into(),
            Typed::Failed(why) => format!("failed {why}"),
        }
    }

    /// What the helper wrote. Nothing at all means it ended before it could write: its
    /// console closed while it was attached, so the terminal is gone.
    pub fn parse(text: &str) -> Typed {
        match text.trim() {
            "typed" => Typed::Sent,
            "gone" | "" => Typed::Gone,
            "in_use" => Typed::InUse,
            "draft" => Typed::Draft,
            "unseen" => Typed::Unseen,
            "unsent" => Typed::Unsent,
            "none" => Typed::NoDialog,
            "changed" => Typed::Changed,
            "idle" => Typed::Idle,
            "busy" => Typed::Busy,
            "unreachable" => Typed::Unreachable,
            other => Typed::Failed(other.strip_prefix("failed ").unwrap_or(other).to_string()),
        }
    }
}

/// A key Trayward presses in a session's terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key<'a> {
    /// Text, typed as it is (no line break in it), in parts; none after a dialog came up,
    /// which would take them (a digit picks an option).
    Text(&'a str),
    /// Text typed into a dialog's field (no line break in it), in parts: a dialog shows, the
    /// one it's for.
    Field(&'a str),
    Enter,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Backspace,
}

/// A terminal Trayward reads and presses keys in: on Windows the console its helper is attached
/// to, or a pane a program types into from outside, tmux in WSL or on Linux, screen, kitty or
/// WezTerm on Linux ([`pane::Pane`]). The checks before and after each key are the same for
/// every one (`type_checked` and the others).
pub trait Term {
    /// What it shows now: its visible rows, top to bottom.
    fn screen(&self) -> std::io::Result<Vec<String>>;

    /// Presses `keys`, one after the other.
    fn press(&self, keys: &[Key<'_>]) -> std::io::Result<()>;

    /// Presses `keys`, waits `wait` for the session to draw what they did, and reads the
    /// screen.
    fn press_look(&self, keys: &[Key<'_>], wait: Duration) -> std::io::Result<Vec<String>> {
        self.press(keys)?;
        std::thread::sleep(wait);
        self.screen()
    }

    /// Whether `runs` key presses and screen reads, with `waits` between them, end in the time
    /// it has: a console's helper what's left of its [`TYPE_TIMEOUT`] (it starts only in time
    /// to use it all), a tmux pane what's left of its job. `parts`: how many parts the text goes in
    /// besides, for a terminal whose program is started for each.
    fn in_time(&self, cost: TypingCost) -> bool;
}

/// Stops the turn the session in `term` works on: Esc, if it shows a turn running (its
/// footer says Esc stops it, and no dialog is in its input line's place, which Esc would
/// refuse); then it looks whether the turn stopped. Not held back while the PC is in use:
/// stopping takes nothing away that's typed there.
pub fn stop_checked(term: &impl Term) -> Typed {
    let Ok(rows) = term.screen() else { return Typed::Unseen };
    if !screen::working(&rows) {
        return Typed::Idle;
    }
    // A draft in the line: Esc would close its suggestions, or switch vim's mode, instead.
    if matches!(screen::input_line(&rows), Line::Holds(_)) {
        return Typed::Draft;
    }
    if let Err(e) = term.press(&[Key::Escape]) {
        return Typed::Failed(e.to_string());
    }
    // Stopped once the screen shows no turn running: one that can't be read shows nothing.
    let mut read = false;
    for _ in 0..ANSWER_LOOKS {
        std::thread::sleep(ANSWER_LOOK_GAP);
        match term.screen() {
            Ok(rows) if !screen::working(&rows) => return Typed::Sent,
            Ok(_) => read = true,
            Err(_) => {}
        }
    }
    if read { Typed::Unsent } else { unread() }
}

/// After a key, the screen couldn't be read: whether the key was taken isn't known.
fn unread() -> Typed {
    Typed::Failed(crate::i18n::t("its screen couldn't be read after the key").to_string())
}

/// The screen after a key, looked at a few times if it can't be read at once ([`unread`]).
fn screen_after(term: &impl Term) -> Result<Vec<String>, Typed> {
    for n in 0..ANSWER_LOOKS {
        if n > 0 {
            std::thread::sleep(ANSWER_LOOK_GAP);
        }
        if let Ok(rows) = term.screen() {
            return Ok(rows);
        }
    }
    Err(unread())
}

/// The dialog `term` shows that a phone can answer; none when there's none.
pub fn dialog_of(term: &impl Term) -> Result<Option<Dialog>, Typed> {
    term.screen().map(|rows| screen::dialog(&rows)).map_err(|e| Typed::Failed(e.to_string()))
}

/// [`dialog_of`] as the helper writes it: `dialog <JSON>`, or `none`.
pub fn look_line(term: &impl Term) -> String {
    match dialog_of(term) {
        Ok(Some(dialog)) => match serde_json::to_string(&dialog) {
            Ok(json) => format!("{DIALOG} {json}"),
            Err(e) => Typed::Failed(e.to_string()).line(),
        },
        Ok(None) => Typed::NoDialog.line(),
        Err(typed) => typed.line(),
    }
}

/// Answers the dialog `term` shows with `answer`, if it may: nobody used the PC for `at_pc`
/// (none: not asked, for a test), the dialog is the one the answer is for (its key), and the
/// option is one a phone may pick, with that label. An option goes by its number key (in a
/// question, the cursor moved to it first); `Submit`
/// (of a question that ticks several) by ↓ to it and Enter; a question's field by ↓ to it, the
/// text typed in and, once it shows there whole, Enter. Then it looks whether the
/// dialog took it: still the same, its cursor where it was, the key wasn't taken (`Unsent`).
pub fn answer_checked(term: &impl Term, answer: &Answer, at_pc: Option<&dyn Pc>) -> Typed {
    if at_pc.is_some_and(in_use) {
        return Typed::InUse;
    }
    let rows = match term.screen() {
        Ok(rows) => rows,
        Err(e) => return Typed::Failed(e.to_string()),
    };
    let Some(shown) = screen::dialog(&rows) else { return Typed::NoDialog };
    if let Some(tab) = answer.tab {
        return to_tab(term, &rows, &shown, answer, tab);
    }
    let picks = shown.answers().into_iter().find(|c| c.number == answer.number && c.label == answer.label).cloned();
    // A text for the field, and only for it.
    let picks = picks.filter(|c| c.typed == answer.text.is_some());
    let (Some(choice), true) = (picks, shown.key().as_deref() == Some(answer.key.as_str())) else {
        return Typed::Changed;
    };
    // What the dialog is just before the last key, and its cursor: taken, either changes.
    let (before, at) = match (&answer.text, choice.number) {
        (Some(text), number) => match fill(term, &rows, &shown, number, text, at_pc) {
            Ok(before) => before,
            Err(typed) => return typed,
        },
        (None, screen::SUBMIT) => match move_to(term, &rows, &shown, screen::SUBMIT) {
            Ok(_) => (shown.key(), Some(screen::SUBMIT)),
            Err(typed) => return typed,
        },
        (None, number) => {
            let Some(digit) = char::from_digit(number, 10) else { return Typed::Changed };
            // In a question the cursor goes to the option first: on its field a digit is typed
            // into it, on Submit it does nothing.
            let rows = match shown.kind {
                DialogKind::Question => match move_to(term, &rows, &shown, number) {
                    Ok(rows) => rows,
                    Err(typed) => return typed,
                },
                DialogKind::Permission => rows,
            };
            if let Err(e) = term.press(&[Key::Text(&digit.to_string())]) {
                return Typed::Failed(e.to_string());
            }
            (shown.key(), screen::cursor(&rows))
        }
    };
    if choice.number == screen::SUBMIT || answer.text.is_some() {
        if let Err(e) = term.press(&[Key::Enter]) {
            return Typed::Failed(e.to_string());
        }
    }
    // Taken: gone, or another (the next question, an option ticked), or its cursor moved on.
    // Claude Code may take a moment to show it, so look a few times. A screen that can't be
    // read shows nothing taken.
    let mut read = false;
    for _ in 0..ANSWER_LOOKS {
        std::thread::sleep(ANSWER_LOOK_GAP);
        let Ok(rows) = term.screen() else { continue };
        read = true;
        if screen::dialog(&rows).and_then(|d| d.key()) != before || screen::cursor(&rows) != at {
            return Typed::Sent;
        }
    }
    if read { Typed::Unsent } else { unread() }
}

/// Goes to tab `tab` of several questions at once (`shown`, read from `rows`), if it's the
/// tab `answer` says and the dialog the one it's for: the cursor to the first option first (on a
/// field's text the arrows would move in it), then ← as many times as there are tabs (they stop
/// at the first: which one shows isn't read, a terminal's colour says), and → to it. Gone to,
/// once a dialog shows after.
fn to_tab(term: &impl Term, rows: &[String], shown: &Dialog, answer: &Answer, tab: u32) -> Typed {
    let index = usize::try_from(tab).unwrap_or(usize::MAX);
    let named = shown.tabs.get(index).is_some_and(|t| t.label == answer.label);
    if !named || shown.key().as_deref() != Some(answer.key.as_str()) {
        return Typed::Changed;
    }
    if let Err(typed) = move_to(term, rows, shown, 1) {
        return typed;
    }
    let mut keys = vec![Key::Left; shown.tabs.len()];
    keys.extend(std::iter::repeat_n(Key::Right, index));
    match term.press_look(&keys, LINE_LOOK) {
        Ok(rows) if screen::dialog(&rows).is_some() => Typed::Sent,
        Ok(_) => Typed::Unsent,
        Err(e) => Typed::Failed(e.to_string()),
    }
}

/// Moves the cursor of `shown`, read from `rows`, to option `number` ([`screen::SUBMIT`] for
/// `Submit`) with ↓ or ↑: the screen then, once it shows the same dialog with its cursor there;
/// else why not (the cursor moved, nothing else: `Unsent`).
fn move_to(term: &impl Term, rows: &[String], shown: &Dialog, number: u32) -> Result<Vec<String>, Typed> {
    let place = |n: Option<u32>| n.and_then(|n| shown.options.iter().position(|c| c.number == n));
    let (Some(from), Some(to)) = (place(screen::cursor(rows)), place(Some(number))) else {
        return Err(Typed::Unseen);
    };
    if from == to {
        return Ok(rows.to_vec());
    }
    let key = if to > from { Key::Down } else { Key::Up };
    let keys = vec![key; from.abs_diff(to)];
    let after = term.press_look(&keys, LINE_LOOK).map_err(|e| Typed::Failed(e.to_string()))?;
    let same = screen::dialog(&after).and_then(|d| d.key()) == shown.key();
    if same && screen::cursor(&after) == Some(number) { Ok(after) } else { Err(Typed::Unsent) }
}

/// Types `text` into the field of `shown` (option `number`, its last), read from `rows`: the
/// cursor moved there ([`move_to`]), the text typed, and the screen read; Enter is left to the
/// caller, if the field shows the text whole, the rest of the dialog is as it was and the PC
/// wasn't used (`at_pc`). What the dialog is then, and its cursor (on the field); else why not:
/// before any key, why; after, what was typed waits in the field (`Unsent`).
fn fill(
    term: &impl Term,
    rows: &[String],
    shown: &Dialog,
    number: u32,
    text: &str,
    at_pc: Option<&dyn Pc>,
) -> Result<(Option<String>, Option<u32>), Typed> {
    // All of it in the time it has, or nothing: the arrows, the text, Enter, their looks.
    if !term.in_time(typing_cost(text).and(1, LINE_LOOK)) {
        return Err(Typed::Failed(crate::i18n::t("it would take too long to type, so nothing was typed").to_string()));
    }
    let before = Instant::now();
    let rows = move_to(term, rows, shown, number)?;
    let held = term.press_look(&[Key::Field(text)], ENTER_AFTER).map_err(|_| Typed::Unsent)?;
    // The same dialog but for the field: what it asks, and its other options.
    let others = |d: &Dialog| -> Vec<(u32, String)> {
        d.options.iter().filter(|c| c.number != number).map(|c| (c.number, c.label.clone())).collect()
    };
    let now = screen::dialog(&held);
    let same = now.as_ref().is_some_and(|d| d.text == shown.text && others(d) == others(shown));
    let used = at_pc.is_some_and(|pc| used_since(pc, before));
    if !same || used || !screen::field_shows(&held, number, text) || screen::cursor(&held) != screen::cursor(&rows) {
        return Err(Typed::Unsent);
    }
    Ok((now.and_then(|d| d.key()), Some(number)))
}

/// What typing `text` takes ([`type_checked`]): its runs of keys and screen reads, and the
/// waits between them. Each line break: its line and its Enter, each looked at; then the last
/// line, Enter, a look.
pub fn typing_cost(text: &str) -> TypingCost {
    let breaks = u32::try_from(text.matches('\n').count()).unwrap_or(u32::MAX);
    let parts = u32::try_from(text.chars().count() / PART).unwrap_or(u32::MAX);
    let waits = LINE_LOOK
        .saturating_mul(breaks.saturating_mul(2))
        .saturating_add(ENTER_AFTER.saturating_mul(2))
        .saturating_add(PART_GAP.saturating_mul(parts.saturating_mul(2)));
    TypingCost { runs: breaks.saturating_mul(2).saturating_add(3), parts, waits }
}

/// What typing takes: runs of keys and screen reads, the text's parts after each run's first (each
/// typed and looked at within a run), and the waits between them all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypingCost {
    pub runs: u32,
    pub parts: u32,
    pub waits: Duration,
}

impl TypingCost {
    /// With `runs` more, and `waits`.
    fn and(self, runs: u32, waits: Duration) -> TypingCost {
        TypingCost { runs: self.runs.saturating_add(runs), waits: self.waits.saturating_add(waits), ..self }
    }
}

/// Types `text` into `term` and presses Enter, if it may: nobody used the PC for `at_pc`
/// (none: not asked, for a test), the screen shows Claude Code's input line empty; Enter
/// only when the line then shows the text whole and the PC wasn't used.
pub fn type_checked(term: &impl Term, text: &str, at_pc: Option<&dyn Pc>) -> Typed {
    if at_pc.is_some_and(in_use) {
        return Typed::InUse;
    }
    let sent = held_line(term).and_then(|held| {
        // All of it in the time it has, or nothing: cut off by its end, it would wait half typed.
        // A line that holds something: a key and Backspace more, each looked at ([`Typing::replace`]).
        let cost = typing_cost(text);
        let cost = if held.is_some() { cost.and(2, LINE_LOOK.saturating_mul(2)) } else { cost };
        if !term.in_time(cost) {
            let why = crate::i18n::t("it would take too long to type, so nothing was typed");
            return Err(Typed::Failed(why.to_string()));
        }
        let typing = Typing { term, at_pc, before: Instant::now() };
        let replaced = match held {
            Some(held) => typing.replace(&held, text)?,
            None => 0,
        };
        let shown = typing.lines(text, replaced)?;
        typing.send(&shown, text)
    });
    sent.map_or_else(|why| why, |()| Typed::Sent)
}

/// What Claude Code's input line in `term` holds before anything is typed (none: it's empty), or
/// why nothing may be.
fn held_line(term: &impl Term) -> Result<Option<String>, Typed> {
    // A turn that runs can bring up a dialog any moment, which would take the rest of the
    // keys (a digit picks an option): none typed then, whatever the session list said. A
    // screen that can't be read says why, not that something else showed.
    let rows = term.screen().map_err(|e| Typed::Failed(e.to_string()))?;
    if screen::working(&rows) {
        return Err(Typed::Busy);
    }
    // A dialog on the screen takes the keys (a digit picks an option), whatever else shows.
    if screen::dialog(&rows).is_some() {
        return Err(Typed::Unseen);
    }
    match screen::input_line(&rows) {
        Line::Empty => Ok(None),
        Line::Holds(held) => Ok(Some(held)),
        Line::Unseen => Err(Typed::Unseen),
    }
}

/// Whether the input line shows `text`, and no dialog came up.
fn line_shows(rows: &[String], text: &str) -> bool {
    screen::dialog(rows).is_none() && screen::shows(rows, text)
}

/// A run of keys that failed: before any key went in (`keyed`), why; after, what was typed waits in
/// the input line, unsent (whatever the failed run says of its own keys).
/// Stopped by its time limit, some may have gone in as well.
fn keys_failed(e: &std::io::Error, keyed: bool) -> Typed {
    if keyed || e.kind() == std::io::ErrorKind::TimedOut { Typed::Unsent } else { Typed::Failed(e.to_string()) }
}

/// A text on its way into a terminal: each step presses keys and looks at what they did; the first
/// that isn't as expected ends it, saying how things stand then.
struct Typing<'a, T: Term> {
    term: &'a T,
    at_pc: Option<&'a dyn Pc>,
    /// When it began: the PC used since then ends it.
    before: Instant,
}

impl<T: Term> Typing<'_, T> {
    fn used(&self) -> bool {
        self.at_pc.is_some_and(|pc| used_since(pc, self.before))
    }

    /// Types the text's first character into a line that holds something; how many went in.
    ///
    /// What the line holds may be the prompt Claude Code suggests after a turn, drawn faint (which a
    /// console's screen doesn't tell from text): a key typed replaces it whole. A draft gets the
    /// key where its cursor is, taken back with Backspace: nothing typed, as the draft says.
    fn replace(&self, held: &str, text: &str) -> Result<usize, Typed> {
        let first = text.chars().next().map(String::from).ok_or(Typed::Draft)?;
        let rows = self.term.press_look(&[Key::Text(&first)], LINE_LOOK).map_err(|e| keys_failed(&e, false))?;
        if line_shows(&rows, &first) {
            return if self.used() { Err(Typed::Unsent) } else { Ok(1) };
        }
        Err(match self.term.press_look(&[Key::Backspace], LINE_LOOK) {
            Ok(rows) if screen::shows(&rows, held) => Typed::Draft,
            _ => Typed::Unsent,
        })
    }

    /// Types `text` line by line, without the `replaced` characters that are in already; the
    /// screen after the last one.
    ///
    /// A line break as Claude Code takes one typed: a backslash, then Enter; that Enter checked as
    /// the last one is (no dialog came up, the line shows what was typed, the PC wasn't used), and
    /// afterwards the line must still hold it: broken, not sent.
    fn lines(&self, text: &str, replaced: usize) -> Result<Vec<String>, Typed> {
        let lines: Vec<&str> = text.split('\n').collect();
        let last = lines.len().saturating_sub(1);
        let mut typed = String::new();
        let mut shown = Vec::new();
        for (n, line) in lines.iter().enumerate() {
            if n > 0 {
                self.break_line(&typed)?;
                typed.push('\n');
            }
            typed.push_str(line);
            // The first line without what replaced a suggestion. The first run of keys is the
            // first line's: any later one comes after keys went in.
            let keys: String = line.chars().skip(if n == 0 { replaced } else { 0 }).collect();
            let failed = |e: std::io::Error| keys_failed(&e, n > 0 || replaced > 0);
            if n == last {
                shown = self.term.press_look(&[Key::Text(&keys)], ENTER_AFTER).map_err(failed)?;
                continue;
            }
            let keyed = format!("{keys}\\");
            let rows = self.term.press_look(&[Key::Text(&keyed)], LINE_LOOK).map_err(failed)?;
            if !line_shows(&rows, &format!("{typed}\\")) || self.used() {
                return Err(Typed::Unsent);
            }
        }
        Ok(shown)
    }

    /// Enter for a line break, after `typed` and its backslash.
    fn break_line(&self, typed: &str) -> Result<(), Typed> {
        let rows = self.term.press_look(&[Key::Enter], LINE_LOOK).map_err(|e| keys_failed(&e, true))?;
        if line_shows(&rows, typed) {
            return Ok(());
        }
        // The line is empty again: that Enter sent what was typed before it as a prompt.
        if screen::dialog(&rows).is_none() && screen::input_line(&rows) == Line::Empty {
            let why = "Enter for a line break sent the text before it as a prompt, so the rest wasn't typed";
            return Err(Typed::Failed(crate::i18n::t(why).to_string()));
        }
        Err(Typed::Unsent)
    }

    /// Presses the Enter that sends `text`, when the line (`shown`) has it whole.
    fn send(&self, shown: &[String], text: &str) -> Result<(), Typed> {
        // Still no dialog: one that came up meanwhile would take Enter as its first option.
        if !line_shows(shown, text) || self.used() {
            return Err(Typed::Unsent);
        }
        // Sent, the line is empty again (or the session shows something else now). The text
        // still there: Enter went elsewhere (a suggestion list took it), it waits unsent.
        self.term.press(&[Key::Enter]).map_err(|e| keys_failed(&e, true))?;
        std::thread::sleep(ENTER_AFTER);
        // Another text there is no draft of the text's: a suggestion for the next prompt.
        if screen::shows(&screen_after(self.term)?, text) { Err(Typed::Unsent) } else { Ok(()) }
    }
}

/// What keys were pressed for, so [`typed_why`] says what wasn't done in its words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// A text typed and sent.
    Text,
    /// A dialog's option picked.
    Answer,
    /// A turn stopped (Esc).
    Stop,
}

/// Why a text wasn't sent, a dialog not answered or a turn not stopped (`press`), for the
/// user (none: it was).
pub fn typed_why(press: Press, typed: &Typed) -> Option<String> {
    let t = |text| Some(crate::i18n::t(text).to_string());
    let text = press == Press::Text;
    match typed {
        Typed::Sent => None,
        Typed::Gone => t("The terminal of this session is gone: the session has ended."),
        Typed::InUse if text => t("The PC was in use a moment ago, so nothing was typed."),
        Typed::InUse => t("The PC was in use a moment ago, so nothing was pressed."),
        Typed::Draft if text => t("The session's input line holds a text already, so nothing was typed."),
        Typed::Draft => t("The session's input line holds a text, so nothing was pressed."),
        Typed::Unseen if text => t(
            "Claude Code's input line wasn't showing in the session's terminal (a question or menu in its place?), so nothing was typed.",
        ),
        Typed::Unseen => t("The session's terminal couldn't be read, so nothing was pressed."),
        Typed::Unsent => match press {
            Press::Text => {
                t("Typed, but not sent: the input line didn't show it whole, or the PC was used. It waits there.")
            }
            Press::Answer => t("The option's key was pressed, but the dialog is still there."),
            Press::Stop => t("Esc was pressed, but the turn still runs."),
        },
        Typed::NoDialog => t("The session shows no dialog that can be answered from a phone."),
        Typed::Changed => t("The session's dialog isn't the one the phone answered any more, so nothing was pressed."),
        Typed::Idle => t("The session showed no turn running, so nothing was pressed."),
        Typed::Busy => t("The session was working on a turn, so nothing was typed."),
        Typed::Unreachable => t("Its terminal can't be typed into or read from here. Started in tmux, it can."),
        Typed::Failed(why) => Some(type_failed(why)),
    }
}

/// Why the text couldn't be typed, for the user.
fn type_failed(e: impl std::fmt::Display) -> String {
    crate::i18n::f("Couldn't type into the terminal: {0}", &[&e.to_string()])
}

/// What the helper's line starts with when it read a dialog.
pub const DIALOG: &str = "dialog";

#[cfg(test)]
mod tests {
    use super::*;

    /// A PC someone uses right now.
    struct Busy;

    impl Pc for Busy {
        fn idle(&self) -> Option<Duration> {
            Some(Duration::ZERO)
        }
    }

    /// A PC nobody used since `since`, or whose idle time isn't known.
    struct Rested(Option<Instant>);

    impl Pc for Rested {
        fn idle(&self) -> Option<Duration> {
            self.0.map(|since| since.elapsed() + AT_PC)
        }
    }

    #[test]
    fn someone_at_the_pc_or_not_known_holds_keys_back() {
        assert!(in_use(&Busy) && in_use(&Rested(None)));
        let now = Instant::now();
        assert!(!in_use(&Rested(Some(now))));
        assert!(!used_since(&Rested(Some(now)), now) && used_since(&Busy, now) && used_since(&Rested(None), now));
        // Typed with nobody at the PC: sent; not known: nothing typed.
        let fake = Fake::new(Claude::default());
        assert_eq!(type_checked(&fake, "hi", Some(&Rested(Some(now)))), Typed::Sent);
        let fake = Fake::new(Claude::default());
        assert_eq!(type_checked(&fake, "hi", Some(&Rested(None))), Typed::InUse);
        assert!(fake.pressed().is_empty());
    }

    /// The helper's words for what became of a text, both ways.
    #[test]
    fn says_what_became_of_a_text() {
        for typed in [
            Typed::Sent,
            Typed::Gone,
            Typed::InUse,
            Typed::Draft,
            Typed::Unseen,
            Typed::Unsent,
            Typed::NoDialog,
            Typed::Changed,
            Typed::Idle,
            Typed::Busy,
            Typed::Unreachable,
            Typed::Failed("Access is denied.".into()),
        ] {
            assert_eq!(Typed::parse(&format!("{}\r\n", typed.line())), typed);
            for press in [Press::Text, Press::Answer, Press::Stop] {
                assert_eq!(typed_why(press, &typed).is_none(), typed == Typed::Sent);
            }
        }
        // Nothing written: it ended with its console.
        assert_eq!(Typed::parse(""), Typed::Gone);
    }

    /// Claude Code in a terminal, as the checks see it: its input line or a permission dialog,
    /// a turn running or not, what each key does there; and what can go wrong meanwhile.
    #[derive(Default)]
    struct Claude {
        /// What the input line holds.
        line: String,
        /// A turn runs: the footer says Esc stops it.
        working: bool,
        /// A permission dialog shows in the input line's place.
        dialog: bool,
        /// A question shows in the input line's place (instead of a permission).
        question: Option<Question>,
        /// The arrows move no cursor.
        stuck_arrows: bool,
        /// The prompt Claude Code suggests, shown in the line while it's empty: a key replaces it.
        suggestion: Option<String>,
        /// What it shows of the editor it's connected to, at the line's start (`[⧉ In a.md]`).
        ide_note: Option<String>,
        /// The keys pressed, as text: a text as typed, `⏎` for Enter, `⎋` for Esc.
        pressed: Vec<String>,
        /// What Enter sent.
        sent: Vec<String>,
        /// A dialog comes up after this many presses (a turn a notification started).
        dialog_after: Option<usize>,
        /// The line shows only the first character of what's typed (keys lost).
        loses_keys: bool,
        /// Enter goes elsewhere (a suggestion list): the line keeps its text.
        eats_enter: bool,
        /// The dialog stays whatever is pressed.
        keeps_dialog: bool,
        /// Esc doesn't stop the turn.
        keeps_working: bool,
        /// The screen can't be read.
        broken: bool,
        /// The screen can't be read once this many keys were pressed.
        blind_after: Option<usize>,
        /// What the keys would take is more than the time it has.
        slow: bool,
        /// Keys can't be pressed once this many were.
        stuck_after: Option<usize>,
        /// Enter after a backslash sends the line, the backslash too, as Enter does elsewhere.
        breaks_send: bool,
        /// What the keys were asked to fit in: runs, and waits.
        asked: std::cell::Cell<Option<(u32, Duration)>>,
    }

    /// A question (AskUserQuestion) as Claude Code 2.1 shows it: its own options, then the
    /// field to type into; one that ticks several ends with Submit.
    #[derive(Clone, Debug, Default)]
    struct Question {
        options: Vec<&'static str>,
        /// It ticks several: boxes, and Submit.
        several: bool,
        /// Which are ticked: its own options, then the field.
        ticked: Vec<bool>,
        /// What's typed into the field.
        field: String,
        /// The row the cursor is on: an option, the field, Submit.
        cursor: usize,
        /// One of several questions: how many (tabs, and Submit after them), and the one shown.
        tabs: usize,
        tab: usize,
    }

    impl Question {
        fn new(options: &[&'static str], several: bool) -> Question {
            Question {
                options: options.to_vec(),
                several,
                ticked: vec![false; options.len() + 1],
                ..Question::default()
            }
        }

        /// The field's row (and, plus one, its number).
        fn field_at(&self) -> usize {
            self.options.len()
        }

        fn rows(&self) -> Vec<String> {
            let mut rows = vec![" Ask · Pick".to_string(), String::new(), " Which?".into(), String::new()];
            if self.tabs > 0 {
                let names: Vec<String> = (1..=self.tabs).map(|n| format!("Q{n}")).collect();
                rows[0] = format!("  Ask  {}   Submit", names.join("   "));
                rows[2] = format!(" Which? ({})", names.get(self.tab).map_or("Submit", String::as_str));
            }
            let mark = |at: usize| if self.cursor == at { "❯" } else { " " };
            let field = if self.field.is_empty() { "Type something else" } else { self.field.as_str() };
            for (at, label) in self.options.iter().copied().chain([field]).enumerate() {
                let tick = match (self.several, self.ticked.get(at)) {
                    (false, _) => "",
                    (true, Some(true)) => "[✔] ",
                    (true, _) => "[ ] ",
                };
                rows.push(format!("  {} {}. {tick}{label}", mark(at), at + 1));
            }
            if self.several {
                rows.push(format!("  {}    Submit", mark(self.field_at() + 1)));
            }
            rows.push(String::new());
            rows.push("  ↑/↓ to navigate · enter to select · esc to cancel".into());
            rows
        }

        /// What `key` does: the answer it gave, if it gave one.
        fn press(&mut self, key: &Key<'_>, c: &Claude) -> Option<String> {
            let field = self.field_at();
            let last = field + usize::from(self.several);
            match key {
                Key::Left if !c.stuck_arrows => self.tab = self.tab.saturating_sub(1),
                Key::Right if !c.stuck_arrows => self.tab = (self.tab + 1).min(self.tabs),
                Key::Up if !c.stuck_arrows => self.cursor = self.cursor.saturating_sub(1),
                Key::Down if !c.stuck_arrows => self.cursor = (self.cursor + 1).min(last),
                Key::Text(t) | Key::Field(t) if self.cursor == field => {
                    let typed: String = if c.loses_keys { t.chars().take(1).collect() } else { (*t).to_string() };
                    self.field.push_str(&typed);
                    if let Some(tick) = self.ticked.get_mut(field) {
                        *tick = true;
                    }
                }
                // On Submit a digit does nothing.
                Key::Text(_) | Key::Field(_) if self.several && self.cursor == last => {}
                Key::Text(t) | Key::Field(t) => {
                    let n = t.parse::<usize>().ok().filter(|n| (1..=field + 1).contains(n))?;
                    if self.several {
                        if let Some(tick) = self.ticked.get_mut(n - 1) {
                            *tick = !*tick;
                        }
                    } else if n - 1 == field {
                        self.cursor = field;
                    } else {
                        return self.options.get(n - 1).map(|o| (*o).to_string());
                    }
                }
                Key::Enter if self.several && self.cursor == field => self.cursor = last,
                Key::Enter if self.several && self.cursor == last => {
                    let mut all: Vec<&str> = self.options.clone();
                    all.push(&self.field);
                    let ticked = all.iter().zip(&self.ticked).filter(|(_, t)| **t).map(|(o, _)| *o);
                    return Some(ticked.collect::<Vec<_>>().join(", "));
                }
                Key::Enter if !self.several && self.cursor == field => {
                    return Some(self.field.clone()).filter(|f| !f.is_empty());
                }
                Key::Enter if !self.several => return self.options.get(self.cursor).map(|o| (*o).to_string()),
                _ => {}
            }
            None
        }
    }

    /// [`Claude`] as a [`Term`]: rows as Claude Code draws them, keys as it takes them.
    struct Fake(std::cell::RefCell<Claude>);

    impl Fake {
        fn new(claude: Claude) -> Fake {
            Fake(std::cell::RefCell::new(claude))
        }

        fn pressed(&self) -> Vec<String> {
            self.0.borrow().pressed.clone()
        }
    }

    impl Term for Fake {
        fn screen(&self) -> std::io::Result<Vec<String>> {
            let c = self.0.borrow();
            if c.broken || c.blind_after.is_some_and(|n| c.pressed.len() >= n) {
                return Err(std::io::Error::other("no screen"));
            }
            let rule = "─".repeat(60);
            let mut rows = vec!["● Done.".to_string(), rule.clone()];
            if let Some(question) = &c.question {
                rows.extend(question.rows());
                return Ok(rows);
            }
            if c.dialog {
                for row in [
                    " Bash command",
                    " rm -f probe.txt",
                    " Do you want to proceed?",
                    " ❯ 1. Yes",
                    "   2. Yes, and don't ask again for rm commands",
                    "   3. No",
                    " Esc to cancel · Tab to amend",
                ] {
                    rows.push(row.into());
                }
                return Ok(rows);
            }
            let shown = match &c.suggestion {
                Some(suggestion) if c.line.is_empty() => suggestion.clone(),
                _ => c.line.clone(),
            };
            let mut lines = shown.split('\n');
            let note = c.ide_note.as_ref().map_or(String::new(), |n| format!("{n} "));
            rows.push(format!("❯ {note}{}", lines.next().unwrap_or_default()));
            rows.extend(lines.map(|l| format!("  {l}")));
            rows.push(rule);
            rows.push(if c.working { "  ⏸ manual mode on · esc to interrupt" } else { "  ? for shortcuts" }.into());
            Ok(rows)
        }

        fn press(&self, keys: &[Key<'_>]) -> std::io::Result<()> {
            let mut c = self.0.borrow_mut();
            if c.stuck_after.is_some_and(|n| c.pressed.len() >= n) {
                return Err(std::io::Error::other("no keys"));
            }
            for key in keys {
                c.pressed.push(match key {
                    Key::Text(t) | Key::Field(t) => (*t).to_string(),
                    Key::Enter => "⏎".into(),
                    Key::Escape => "⎋".into(),
                    Key::Up => "↑".into(),
                    Key::Down => "↓".into(),
                    Key::Left => "←".into(),
                    Key::Right => "→".into(),
                    Key::Backspace => "⌫".into(),
                });
                if let Some(mut question) = c.question.take() {
                    match question.press(key, &c) {
                        Some(answer) if !c.keeps_dialog => c.sent.push(answer),
                        _ => c.question = Some(question),
                    }
                    continue;
                }
                match key {
                    Key::Text(t) if c.dialog => c.dialog = c.keeps_dialog || !t.chars().all(|d| d.is_ascii_digit()),
                    Key::Escape if c.dialog => c.dialog = c.keeps_dialog,
                    Key::Text(t) if c.loses_keys => c.line.extend(t.chars().take(1)),
                    Key::Text(t) => c.line.push_str(t),
                    // A backslash before Enter: a new line, as in Claude Code.
                    Key::Enter if c.line.ends_with('\\') && !c.breaks_send => {
                        c.line.pop();
                        c.line.push('\n');
                    }
                    Key::Enter if !c.eats_enter => {
                        let line = std::mem::take(&mut c.line);
                        c.sent.push(line);
                    }
                    Key::Escape if !c.keeps_working => c.working = false,
                    // A draft's cursor at its end.
                    Key::Backspace => {
                        c.line.pop();
                    }
                    Key::Field(_) | Key::Enter | Key::Escape | Key::Up | Key::Down | Key::Left | Key::Right => {}
                }
                if c.dialog_after == Some(c.pressed.len()) {
                    c.dialog = true;
                }
            }
            Ok(())
        }

        fn in_time(&self, cost: TypingCost) -> bool {
            let c = self.0.borrow();
            c.asked.set(Some((cost.runs, cost.waits)));
            !c.slow
        }
    }

    /// A text goes only if all of it can be typed in the time there is: else none of it.
    #[test]
    fn types_nothing_that_would_end_half_typed() {
        let fake = Fake::new(Claude { slow: true, ..Claude::default() });
        let typed = type_checked(&fake, "one\ntwo", None);
        assert!(matches!(&typed, Typed::Failed(why) if why.contains("too long")), "{typed:?}");
        assert!(fake.pressed().is_empty());
        // Each line break: its line and Enter, looked at; the last line, Enter and a look.
        let fake = Fake::new(Claude::default());
        assert_eq!(type_checked(&fake, "one\ntwo\nthree", None), Typed::Sent);
        assert_eq!(fake.0.borrow().asked.get(), Some((7, LINE_LOOK * 4 + ENTER_AFTER * 2)));
    }

    #[test]
    fn types_only_into_an_empty_input_line() {
        let fake = Fake::new(Claude::default());
        assert_eq!(type_checked(&fake, "run the tests", None), Typed::Sent);
        assert_eq!(fake.pressed(), ["run the tests", "⏎"], "the text, then Enter on its own");
        assert_eq!(fake.0.borrow().sent, ["run the tests"]);
        // Several lines: each but the last ends in a backslash and Enter, as Claude Code takes
        // a line break typed.
        let fake = Fake::new(Claude::default());
        assert_eq!(type_checked(&fake, "one\ntwo\nthree", None), Typed::Sent);
        assert_eq!(fake.pressed(), ["one\\", "⏎", "two\\", "⏎", "three", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["one\ntwo\nthree"]);
        // Nothing pressed: a turn running, a dialog in its place, no screen (and why: not taken
        // for something else in the line's place).
        for (claude, typed) in [
            (Claude { working: true, ..Claude::default() }, Typed::Busy),
            (Claude { dialog: true, ..Claude::default() }, Typed::Unseen),
            (Claude { broken: true, ..Claude::default() }, Typed::Failed("no screen".into())),
        ] {
            let fake = Fake::new(claude);
            assert_eq!(type_checked(&fake, "hi", None), typed);
            assert!(fake.pressed().is_empty(), "{typed:?}: {:?}", fake.pressed());
        }
    }

    /// A line that holds something: the prompt Claude Code suggests after a turn (drawn faint,
    /// which a console doesn't tell), which the first key replaces, or a draft, which gets it
    /// back with Backspace, as it was; the note of the editor it's connected to is neither.
    #[test]
    fn types_over_a_suggestion_but_not_into_a_draft() {
        let suggests = || Claude { suggestion: Some("give me another test question".into()), ..Claude::default() };
        let fake = Fake::new(suggests());
        assert_eq!(type_checked(&fake, "run the tests", None), Typed::Sent);
        assert_eq!(fake.pressed(), ["r", "un the tests", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["run the tests"]);
        // A text of several lines, one of one character.
        let fake = Fake::new(suggests());
        assert_eq!(type_checked(&fake, "o\ntwo", None), Typed::Sent);
        assert_eq!(fake.pressed(), ["o", "\\", "⏎", "two", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["o\ntwo"]);
        // A draft: the key taken back, the draft as it was, nothing sent.
        let fake = Fake::new(Claude { line: "half a thought".into(), ..Claude::default() });
        assert_eq!(type_checked(&fake, "hi", None), Typed::Draft);
        assert_eq!(fake.pressed(), ["h", "⌫"]);
        assert_eq!(fake.0.borrow().line, "half a thought");
        assert!(fake.0.borrow().sent.is_empty());
        // The editor's note at the line's start: no draft, the text typed after it.
        let fake = Fake::new(Claude { ide_note: Some("[⧉ In review.md]".into()), ..Claude::default() });
        assert_eq!(type_checked(&fake, "hi", None), Typed::Sent);
        assert_eq!(fake.pressed(), ["hi", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["hi"]);
        // Not in its time: nothing, either way.
        let fake = Fake::new(Claude { slow: true, ..suggests() });
        assert!(matches!(type_checked(&fake, "hi", None), Typed::Failed(_)));
        assert!(fake.pressed().is_empty());
    }

    /// Keys that fail after others went in: what was typed waits in the line, unsent; it isn't
    /// told of as nothing pressed. Before any: why.
    #[test]
    fn keys_that_fail_after_a_text_leave_it_unsent() {
        // The first line's run: nothing went in.
        let fake = Fake::new(Claude { stuck_after: Some(0), ..Claude::default() });
        assert_eq!(type_checked(&fake, "one\ntwo", None), Typed::Failed("no keys".into()));
        assert!(fake.pressed().is_empty());
        // A line break's Enter, the next line, the last Enter.
        for (after, text, pressed) in
            [(1, "one\ntwo", &["one\\"][..]), (2, "one\ntwo", &["one\\", "⏎"][..]), (1, "hi", &["hi"][..])]
        {
            let fake = Fake::new(Claude { stuck_after: Some(after), ..Claude::default() });
            assert_eq!(type_checked(&fake, text, None), Typed::Unsent, "{text:?} after {after}");
            assert_eq!(fake.pressed(), pressed);
            assert!(fake.0.borrow().sent.is_empty());
        }
    }

    /// Enter for a line break that sends the line instead: said so, not taken for a text that
    /// waits typed, and nothing more is typed.
    #[test]
    fn a_line_break_that_sends_is_told_of() {
        let fake = Fake::new(Claude { breaks_send: true, ..Claude::default() });
        let typed = type_checked(&fake, "one\ntwo", None);
        assert!(matches!(&typed, Typed::Failed(why) if why.contains("as a prompt")), "{typed:?}");
        assert_eq!(fake.pressed(), ["one\\", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["one\\"]);
    }

    #[test]
    fn a_dialog_that_comes_up_while_typing_gets_no_enter() {
        // After the text: Enter would pick the dialog's first option (Yes).
        let fake = Fake::new(Claude { dialog_after: Some(1), ..Claude::default() });
        assert_eq!(type_checked(&fake, "hi", None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["hi"]);
        // After a line of several: no Enter for its line break either.
        let fake = Fake::new(Claude { dialog_after: Some(1), ..Claude::default() });
        assert_eq!(type_checked(&fake, "one\ntwo", None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["one\\"]);
        // After a line break's Enter: nothing more.
        let fake = Fake::new(Claude { dialog_after: Some(2), ..Claude::default() });
        assert_eq!(type_checked(&fake, "one\ntwo", None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["one\\", "⏎"]);
    }

    #[test]
    fn sends_only_what_the_line_shows_whole() {
        // Keys lost on the way: the line isn't the text, so it isn't sent.
        let fake = Fake::new(Claude { loses_keys: true, ..Claude::default() });
        assert_eq!(type_checked(&fake, "hello", None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["hello"]);
        let fake = Fake::new(Claude { loses_keys: true, ..Claude::default() });
        assert_eq!(type_checked(&fake, "one\ntwo", None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["one\\"]);
        // Enter went elsewhere: the text waits in the line, unsent.
        let fake = Fake::new(Claude { eats_enter: true, ..Claude::default() });
        assert_eq!(type_checked(&fake, "hello", None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["hello", "⏎"]);
        assert!(fake.0.borrow().sent.is_empty());
    }

    #[test]
    fn nothing_is_pressed_while_someone_uses_the_pc() {
        // Nobody can have rested that long.
        let fake = Fake::new(Claude { dialog: true, working: true, ..Claude::default() });
        let answer = Answer { number: 1, label: "Yes".into(), key: "k".into(), text: None, tab: None };
        assert_eq!(answer_checked(&fake, &answer, Some(&Busy)), Typed::InUse);
        let fake = Fake::new(Claude::default());
        assert_eq!(type_checked(&fake, "hi", Some(&Busy)), Typed::InUse);
        assert!(fake.pressed().is_empty());
    }

    /// The fake's dialog, read as the helper reads it.
    fn shown() -> Dialog {
        let fake = Fake::new(Claude { dialog: true, ..Claude::default() });
        dialog_of(&fake).unwrap().unwrap()
    }

    #[test]
    fn answers_only_the_dialog_the_answer_is_for() {
        let key = shown().key().unwrap();
        let answer = |number: u32, label: &str, key: &str| Answer {
            number,
            label: label.into(),
            key: key.into(),
            text: None,
            tab: None,
        };
        let fake = Fake::new(Claude { dialog: true, ..Claude::default() });
        assert_eq!(answer_checked(&fake, &answer(3, "No", &key), None), Typed::Sent);
        assert_eq!(fake.pressed(), ["3"], "the number alone");
        // Nothing pressed: another dialog's answer, an option that lasts, a label that isn't the
        // option's, an option there isn't.
        for wrong in [
            answer(3, "No", &"0".repeat(64)),
            answer(2, "Yes, and don't ask again for rm commands", &key),
            answer(3, "Yes", &key),
            answer(9, "No", &key),
        ] {
            let fake = Fake::new(Claude { dialog: true, ..Claude::default() });
            assert_eq!(answer_checked(&fake, &wrong, None), Typed::Changed, "{wrong:?}");
            assert!(fake.pressed().is_empty());
        }
        // No dialog (any more), or no screen.
        let fake = Fake::new(Claude::default());
        assert_eq!(answer_checked(&fake, &answer(3, "No", &key), None), Typed::NoDialog);
        let fake = Fake::new(Claude { broken: true, ..Claude::default() });
        assert!(matches!(answer_checked(&fake, &answer(3, "No", &key), None), Typed::Failed(_)));
        assert!(fake.pressed().is_empty());
        // The key pressed, but the dialog stays: not taken.
        let fake = Fake::new(Claude { dialog: true, keeps_dialog: true, ..Claude::default() });
        assert_eq!(answer_checked(&fake, &answer(1, "Yes", &key), None), Typed::Unsent);
        assert_eq!(fake.pressed(), ["1"]);
    }

    /// An answer to option `number` of question `q` as the helper reads it (its label, the
    /// dialog's key), with `text` for its field.
    fn question_answer(q: &Question, number: u32, text: Option<&str>) -> Answer {
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        let d = dialog_of(&fake).unwrap().unwrap();
        let label = d.options.iter().find(|c| c.number == number).map(|c| c.label.clone()).unwrap_or_default();
        Answer { number, label, key: d.key().unwrap(), text: text.map(String::from), tab: None }
    }

    #[test]
    fn answers_a_question_by_its_number_its_field_or_submit() {
        // An option: the cursor to it, its number.
        let q = Question::new(&["One", "Two"], false);
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        assert_eq!(answer_checked(&fake, &question_answer(&q, 2, None), None), Typed::Sent);
        assert_eq!(fake.pressed(), ["↓", "2"]);
        assert_eq!(fake.0.borrow().sent, ["Two"]);
        // The field: ↓ to it, the text, Enter.
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        assert_eq!(answer_checked(&fake, &question_answer(&q, 3, Some("7 of my own")), None), Typed::Sent);
        assert_eq!(fake.pressed(), ["↓", "↓", "7 of my own", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["7 of my own"]);
        // Ticking several: a number ticks, the field too (its Enter goes on to Submit), and
        // Submit sends them: each answer one step, the dialog read again in between.
        let q = Question::new(&["Apple", "Pear"], true);
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        assert_eq!(answer_checked(&fake, &question_answer(&q, 1, None), None), Typed::Sent);
        let ticked = fake.0.borrow().question.clone().unwrap();
        assert_eq!(answer_checked(&fake, &question_answer(&ticked, 3, Some("Kiwi")), None), Typed::Sent);
        let filled = fake.0.borrow().question.clone().unwrap();
        assert_eq!(filled.cursor, 3, "on Submit");
        // Ticked from Submit, where a digit does nothing: the cursor goes up to it first.
        assert_eq!(answer_checked(&fake, &question_answer(&filled, 2, None), None), Typed::Sent);
        let more = fake.0.borrow().question.clone().unwrap();
        assert_eq!(answer_checked(&fake, &question_answer(&more, screen::SUBMIT, None), None), Typed::Sent);
        assert_eq!(fake.pressed(), ["1", "↓", "↓", "Kiwi", "⏎", "↑", "↑", "2", "↓", "↓", "⏎"]);
        assert_eq!(fake.0.borrow().sent, ["Apple, Pear, Kiwi"]);
        // Submit from the first option: ↓ to it.
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        assert_eq!(answer_checked(&fake, &question_answer(&q, screen::SUBMIT, None), None), Typed::Sent);
        assert_eq!(fake.pressed(), ["↓", "↓", "↓", "⏎"]);
    }

    /// Several questions at once: any tab gone to, back too: the cursor to the first option, ←
    /// as many as there are tabs (they stop at the first), → to it.
    #[test]
    fn goes_to_any_tab_of_several_questions() {
        let q = Question { tabs: 3, tab: 2, cursor: 2, ..Question::new(&["One", "Two"], false) };
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        let d = dialog_of(&fake).unwrap().unwrap();
        let labels: Vec<(&str, bool)> = d.tabs.iter().map(|t| (t.label.as_str(), t.done)).collect();
        assert_eq!(labels, [("Q1", false), ("Q2", false), ("Q3", false), ("Submit", false)]);
        let to = |tab: u32, label: &str| Answer {
            label: label.into(),
            key: d.key().unwrap(),
            tab: Some(tab),
            ..Answer::default()
        };
        assert_eq!(answer_checked(&fake, &to(1, "Q2"), None), Typed::Sent);
        assert_eq!(fake.pressed(), ["↑", "↑", "←", "←", "←", "←", "→"]);
        assert_eq!(fake.0.borrow().question.as_ref().map(|q| q.tab), Some(1));
        // Another tab's label, or another dialog's: nothing pressed.
        let fake = Fake::new(Claude { question: Some(q.clone()), ..Claude::default() });
        assert_eq!(answer_checked(&fake, &to(1, "Q3"), None), Typed::Changed);
        assert_eq!(answer_checked(&fake, &to(9, "Q2"), None), Typed::Changed);
        assert!(fake.pressed().is_empty());
        // No tabs: no tab to go to.
        let one = Question::new(&["One"], false);
        let fake = Fake::new(Claude { question: Some(one), ..Claude::default() });
        let key = dialog_of(&fake).unwrap().unwrap().key().unwrap();
        assert_eq!(answer_checked(&fake, &Answer { key, ..to(0, "Q1") }, None), Typed::Changed);
    }

    /// A text goes into a question's field only as the checks allow, Enter only once it
    /// shows there whole.
    #[test]
    fn types_into_a_questions_field_only_as_checked() {
        let q = Question::new(&["One", "Two"], false);
        let field = |claude: Claude, answer: &Answer| {
            let fake = Fake::new(Claude { question: Some(q.clone()), ..claude });
            let typed = answer_checked(&fake, answer, None);
            let sent = fake.0.borrow().sent.clone();
            (typed, fake.pressed(), sent)
        };
        let mine = question_answer(&q, 3, Some("mine"));
        // A text for an option, none for the field: nothing pressed.
        for wrong in [question_answer(&q, 1, Some("mine")), question_answer(&q, 3, None)] {
            assert_eq!(field(Claude::default(), &wrong), (Typed::Changed, vec![], vec![]), "{wrong:?}");
        }
        // The cursor doesn't get there: no text.
        let stuck = field(Claude { stuck_arrows: true, ..Claude::default() }, &mine);
        assert_eq!(stuck, (Typed::Unsent, vec!["↓".into(), "↓".into()], vec![]));
        // Keys lost: the field doesn't show the text whole, no Enter.
        let lost = field(Claude { loses_keys: true, ..Claude::default() }, &mine);
        assert_eq!(lost, (Typed::Unsent, vec!["↓".into(), "↓".into(), "mine".into()], vec![]));
        // Enter not taken: the text waits there.
        let kept = field(Claude { keeps_dialog: true, ..Claude::default() }, &mine);
        assert_eq!(kept.0, Typed::Unsent);
        assert_eq!(kept.1.last().map(String::as_str), Some("⏎"));
        // Not in its time: nothing.
        let (typed, pressed, _) = field(Claude { slow: true, ..Claude::default() }, &mine);
        assert!(matches!(&typed, Typed::Failed(why) if why.contains("too long")), "{typed:?}");
        assert!(pressed.is_empty());
    }

    #[test]
    fn reads_a_dialog_as_the_helper_writes_it() {
        let said = look_line(&Fake::new(Claude { dialog: true, ..Claude::default() }));
        let json = said.strip_prefix("dialog ").unwrap();
        assert_eq!(serde_json::from_str::<Dialog>(json).unwrap(), shown());
        assert_eq!(look_line(&Fake::new(Claude::default())), "none");
        assert!(look_line(&Fake::new(Claude { broken: true, ..Claude::default() })).starts_with("failed "));
    }

    #[test]
    fn stops_only_a_running_turn() {
        let fake = Fake::new(Claude { working: true, ..Claude::default() });
        assert_eq!(stop_checked(&fake), Typed::Sent);
        assert_eq!(fake.pressed(), ["⎋"], "Esc alone");
        // Nothing pressed: no turn running, a draft Esc would act on, a dialog Esc would
        // refuse, no screen.
        for (claude, typed) in [
            (Claude::default(), Typed::Idle),
            (Claude { working: true, line: "half".into(), ..Claude::default() }, Typed::Draft),
            (Claude { working: true, dialog: true, ..Claude::default() }, Typed::Idle),
            (Claude { broken: true, ..Claude::default() }, Typed::Unseen),
        ] {
            let fake = Fake::new(claude);
            assert_eq!(stop_checked(&fake), typed);
            assert!(fake.pressed().is_empty(), "{typed:?}");
        }
        // Esc pressed, but the turn runs on.
        let fake = Fake::new(Claude { working: true, keeps_working: true, ..Claude::default() });
        assert_eq!(stop_checked(&fake), Typed::Unsent);
        assert_eq!(fake.pressed(), ["⎋"]);
    }

    /// A screen that can't be read after the key says nothing about it: not taken for done.
    #[test]
    fn a_key_is_done_only_as_the_screen_shows_it() {
        let unread = |typed: &Typed| matches!(typed, Typed::Failed(why) if why.contains("after the key"));
        let fake = Fake::new(Claude { working: true, blind_after: Some(1), ..Claude::default() });
        let stopped = stop_checked(&fake);
        assert!(unread(&stopped), "{stopped:?}");
        assert_eq!(fake.pressed(), ["⎋"]);
        let key = shown().key().unwrap();
        let fake = Fake::new(Claude { dialog: true, blind_after: Some(1), ..Claude::default() });
        let answered =
            answer_checked(&fake, &Answer { number: 3, label: "No".into(), key, text: None, tab: None }, None);
        assert!(unread(&answered), "{answered:?}");
        assert_eq!(fake.pressed(), ["3"]);
        // Enter pressed, but whether it sent the text isn't known.
        let fake = Fake::new(Claude { blind_after: Some(2), ..Claude::default() });
        let typed = type_checked(&fake, "hi", None);
        assert!(unread(&typed), "{typed:?}");
        assert_eq!(fake.pressed(), ["hi", "⏎"]);
    }

    /// An answer or a stop isn't told of as text typed.
    #[test]
    fn says_why_in_words_of_what_was_pressed() {
        let why = |press, typed: Typed| typed_why(press, &typed).unwrap_or_default();
        assert_eq!(
            why(Press::Text, Typed::Unsent),
            "Typed, but not sent: the input line didn't show it whole, or the PC was used. It waits there."
        );
        assert_eq!(why(Press::Answer, Typed::Unsent), "The option's key was pressed, but the dialog is still there.");
        assert_eq!(why(Press::Stop, Typed::Unsent), "Esc was pressed, but the turn still runs.");
        assert_eq!(why(Press::Stop, Typed::Draft), "The session's input line holds a text, so nothing was pressed.");
        assert_eq!(why(Press::Stop, Typed::Unseen), "The session's terminal couldn't be read, so nothing was pressed.");
        assert_eq!(why(Press::Answer, Typed::InUse), "The PC was in use a moment ago, so nothing was pressed.");
        assert_eq!(why(Press::Text, Typed::InUse), "The PC was in use a moment ago, so nothing was typed.");
        for press in [Press::Answer, Press::Stop] {
            for typed in [Typed::InUse, Typed::Draft, Typed::Unseen, Typed::Unsent] {
                assert!(!why(press, typed.clone()).contains("typed"), "{press:?} {typed:?}");
            }
        }
    }
}
