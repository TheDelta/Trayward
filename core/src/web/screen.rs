//! What a terminal shows of Claude Code's input line, so a phone's text is only typed into
//! an empty one and only sent when it shows there whole (see [`super::send`]); and of the
//! dialogs it shows while a session waits for the user, so a phone can answer one
//! ([`dialog`], below).
//!
//! The app reads the terminal's visible rows (`terminal.rs`) and asks
//! [`input_line`] before typing: the line must be empty, else the text would go in with
//! what's there (a draft of the user's), or into whatever else has the keys (a menu, a
//! dialog, a search). After typing, [`shows`] says whether the line holds exactly the text:
//! only then is Enter pressed. Anything not recognised counts as not empty: a Claude Code
//! that draws its line differently refuses texts rather than typing them somewhere else.
//!
//! Claude Code draws its input line between two rules across the terminal (`────`; the top
//! one ends in the session's name when it has one: `──── Game ─`), the prompt sign (`❯`,
//! earlier `>`) first, and wraps a long text onto indented rows below it. Earlier versions
//! drew a box around it (`╭─╮`, `│ > … │`, `╰─╯`); both are read. Below it the footer, and
//! while background work runs, a panel of it (`● main`, `◯ general-purpose …`).

/// What the input line holds, as read from the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// Nothing: a text can be typed.
    Empty,
    /// A text: a draft, or what Claude Code shows faint in an empty line (the prompt it suggests
    /// after a turn, the hint before a session's first prompt, `Try "…"`), which a console's
    /// screen doesn't tell from a draft: the first key typed does (`terminal.rs`).
    Holds(String),
    /// No input line found (a menu or dialog in its place, or a terminal that shows
    /// something else).
    Unseen,
}

/// The prompt signs Claude Code starts its input line with.
const PROMPTS: [char; 2] = ['❯', '>'];
/// A rule is at least this many `─`: shorter ones are text (a table, a quote).
const RULE_MIN: usize = 10;

/// A row that's an edge Claude Code draws: a rule (`────`, or a box's top or bottom, `╭──╮`,
/// `╰──╯`) from the terminal's first column. Its name, if it ends in one (`──── Game ─`, the
/// top edge of the input line of a session with a name), else `""`. One that's indented is
/// text: what a session shows of a command or a reply is indented, and its author (the model)
/// could draw a rule there to fake a line's or a dialog's edge.
fn edge(row: &str) -> Option<&str> {
    if row.starts_with(char::is_whitespace) {
        return None;
    }
    rule_shape(row.trim_end().trim_start_matches(['╭', '╰']).trim_end_matches(['╮', '╯']))
}

/// A plain rule, no name in it: the edges but the input line's top.
fn rule(row: &str) -> bool {
    edge(row) == Some("")
}

/// `row` as a rule: at least [`RULE_MIN`] `─`, and nothing else but, near its end, a name
/// between spaces with `─` after it (`──── Game Development ─`). The name, or `""`.
fn rule_shape(row: &str) -> Option<&str> {
    let name = row.trim_start_matches('─');
    if row.chars().count() - name.chars().count() < RULE_MIN {
        return None;
    }
    if name.is_empty() {
        return Some("");
    }
    let rest = name.strip_prefix(' ')?;
    let inner = rest.trim_end_matches('─');
    let named = inner.strip_suffix(' ').filter(|n| inner.len() < rest.len() && !n.trim().is_empty());
    named.map(str::trim)
}

/// Whether row `at` of `rows` is an edge across the whole terminal (as wide as its widest
/// row, give or take a column): the edges Claude Code draws are, a rule in text isn't. Only
/// `named` may it end in a name, whose characters beyond ASCII count as two columns: some
/// (CJK, emoji) take two, and tmux gives them once (a console may give them once per cell,
/// and then they only count more).
fn across(rows: &[String], at: usize, named: bool) -> bool {
    let widest = rows.iter().map(|r| r.trim_end().chars().count()).max().unwrap_or(0);
    rows.get(at).and_then(|r| Some((r, edge(r)?))).is_some_and(|(r, name)| {
        let columns = r.trim_end().chars().count() + name.chars().filter(|c| !c.is_ascii()).count();
        (named || name.is_empty()) && columns + 1 >= widest
    })
}

/// How many rows with something on them Claude Code shows below its input line at most
/// (its footer: the mode, hints, a status line), not counting its panel of background work.
pub const FOOTER_MAX: usize = 6;

/// The footer's hint that background work runs, after which its panel follows.
const MANAGE: &str = "↓ to manage";

/// The rows below the input line that are its footer: those with something on them, without
/// the panel of background work Claude Code shows right below the hint that it runs (`↓ to
/// manage`, the last row that has it): a row each, `● main`, `◯ general-purpose  waiting on 1
/// shell · …`, one run of them. What they say (an agent's description) is the model's, not
/// Claude Code's footer.
fn footer(below: &[String]) -> Vec<&String> {
    let item = |row: &str| {
        let rest = row.strip_prefix("  ").and_then(|r| r.strip_prefix(['●', '◯', '◉', '◎']));
        rest.is_some_and(|r| r.starts_with(' ') && !r.trim().is_empty())
    };
    let hint = below.iter().rposition(|r| r.split('·').any(|part| part.trim() == MANAGE));
    let mut panel = hint.map_or(0..0, |h| h + 1..h + 1);
    for row in below.get(panel.end..).unwrap_or_default() {
        if !row.trim().is_empty() && !item(row) {
            break;
        }
        panel.end += 1;
    }
    let rows = below.iter().enumerate().filter(|(at, r)| !r.trim().is_empty() && !panel.contains(at));
    rows.map(|(_, r)| r).collect()
}

/// A row inside the box, without its sides (`│`).
fn inside(row: &str) -> &str {
    let row = row.trim();
    let row = row.strip_prefix('│').unwrap_or(row);
    row.strip_suffix('│').unwrap_or(row).trim_end()
}

/// What the input line holds. `rows` are the terminal's visible rows, top to bottom.
///
/// The line is the last pair of rules across the terminal and what's between them, starting
/// with the prompt sign, with no more than its footer below it.
pub fn input_line(rows: &[String]) -> Line {
    // Its bottom a plain rule, its top one that may end in the session's name.
    let Some(bottom) = (0..rows.len()).rev().find(|&at| across(rows, at, false)) else { return Line::Unseen };
    let Some(top) = (0..bottom).rev().find(|&at| across(rows, at, true)) else { return Line::Unseen };
    if footer(rows.get(bottom + 1..).unwrap_or_default()).len() > FOOTER_MAX {
        return Line::Unseen;
    }
    let Some(first) = rows.get(top + 1).filter(|_| top + 1 < bottom) else { return Line::Unseen };
    let Some(rest) = inside(first).trim_start().strip_prefix(PROMPTS) else { return Line::Unseen };
    let more = rows.get(top + 2..bottom).unwrap_or_default();
    let text: Vec<&str> =
        std::iter::once(rest).chain(more.iter().map(|r| inside(r))).map(str::trim).filter(|t| !t.is_empty()).collect();
    let text = text.join(" ");
    let text = without_ide_note(&text);
    if text.is_empty() { Line::Empty } else { Line::Holds(text.to_string()) }
}

/// What Claude Code shows of the editor it's connected to (VS Code), at the start of its input
/// line: `[⧉ In notes.md]`, `[⧉ Selected 3 lines from notes.md]`. Claude Code puts it there itself
/// and sends it with the prompt as context; no one typed it, so it's no draft: what follows it is
/// the line. The note ends at the first `]` followed by a space or the end (a file's name may
/// hold one).
fn without_ide_note(text: &str) -> &str {
    let Some(note) = text.strip_prefix("[⧉") else { return text };
    let end = note.char_indices().find(|&(at, c)| {
        c == ']' && note.get(at + 1..).is_some_and(|after| after.is_empty() || after.starts_with(' '))
    });
    match end.and_then(|(at, _)| note.get(at + 1..)) {
        Some(after) => after.trim(),
        None => text,
    }
}

/// What Claude Code's footer (below its input line) says while a turn runs, and Esc stops it.
const INTERRUPT: &str = "esc to interrupt";

/// Whether the session shows a turn running that Esc stops: its footer, below an input line
/// read as [`input_line`] reads it (and no dialog in its place), says so.
pub fn working(rows: &[String]) -> bool {
    if input_line(rows) == Line::Unseen || dialog(rows).is_some() {
        return false;
    }
    let bottom = (0..rows.len()).rev().find(|&at| across(rows, at, false));
    let below = bottom.and_then(|at| rows.get(at + 1..)).unwrap_or_default();
    // As one of Claude Code's own `·`-separated parts, not inside other text (a status line
    // of the user's can show what a session says), nor in its panel of background work.
    footer(below).iter().any(|r| r.split('·').any(|part| part.trim().eq_ignore_ascii_case(INTERRUPT)))
}

/// Whether the input line holds `text`, as typed: the same characters, whatever the rows
/// it wrapped onto (spaces aren't compared: a wrapped row loses the one it broke at).
pub fn shows(rows: &[String], text: &str) -> bool {
    match input_line(rows) {
        Line::Holds(held) => same(&held, text),
        Line::Empty | Line::Unseen => false,
    }
}

/// `a` and `b` alike but for spaces. As a console is read, a character as wide as two
/// columns may show twice (once per cell), so a repeat right after it counts once; and one
/// beyond the BMP (an emoji) may come back as `�`, once or per half, so those and `�` are
/// all one placeholder, and a run of them counts once.
fn same(a: &str, b: &str) -> bool {
    const ANY: char = '\u{FFFD}';
    fn cells(text: &str) -> Vec<char> {
        let mut out: Vec<char> = Vec::new();
        for c in text.chars().filter(|c| !c.is_whitespace()) {
            let c = if u32::from(c) > 0xFFFF { ANY } else { c };
            if out.last() == Some(&c) && (wide(c) || c == ANY) {
                continue;
            }
            out.push(c);
        }
        out
    }
    cells(a) == cells(b)
}

/// A character a terminal shows two columns wide (East Asian wide and full-width ranges,
/// and pictographs such as emoji): roughly, for [`same`]'s repeats.
fn wide(c: char) -> bool {
    matches!(u32::from(c),
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1F64F | 0x1F900..=0x1F9FF | 0x20000..=0x3FFFD)
}

// ---------- dialogs ----------
//
// While a session waits for the user, Claude Code shows a dialog in place of its input line:
// a permission to give (a command to run, a file to edit) or a question (its AskUserQuestion
// tool). It starts below a rule across the terminal, lists its options numbered (`❯ 1. Yes`,
// a description indented below some), and ends with a hint row (`Esc to cancel · …`). A
// number key picks its option at once. [`dialog`] reads it, so a phone can be shown it and
// answer with one of the options a phone may pick ([`Dialog::answers`]); the answer is
// pressed only while the same dialog shows ([`Dialog::key`]).
//
// A question has more (as Claude Code 2.1 shows it): its last option is a field to type an
// answer of one's own into (`Type something else`, reached with ↓, which a text then
// replaces: [`field`]); one that takes several options ticks them with their number keys
// (`[ ]`, `[✔]`) and ends with `Submit`, not numbered (reached with ↓, [`cursor`]); several
// questions at once show as tabs (`Ask  Color ✔  Size  Submit`), one question each, a number
// key going on to the next, and last the answers given with `1. Submit answers`.

/// A dialog Claude Code shows while a session waits for the user.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Dialog {
    /// A permission or a question.
    pub kind: DialogKind,
    /// What it shows above its options, row by row (the command, the file, the question).
    pub text: Vec<String>,
    /// Its options, numbered from 1; a question that ticks several ends with [`SUBMIT`] (0).
    pub options: Vec<Choice>,
    /// Several questions at once: their tabs (from its first row), the last `Submit`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<Tab>,
}

/// One of the tabs of several questions at once: what it says, and whether it's answered.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Tab {
    pub label: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DialogKind {
    /// A tool may run: Yes, its lasting variants, No.
    #[default]
    Permission,
    /// The session asks the user to pick (with "Type something" added, and in some versions
    /// "Chat about this").
    Question,
}

/// One of a dialog's options: its number (the key that picks it) and what it says.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Choice {
    pub number: u32,
    pub label: String,
    /// A question's field for an answer of one's own, while it's empty: answered with a text,
    /// typed into it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub typed: bool,
}

impl Choice {
    pub fn new(number: u32, label: &str) -> Choice {
        Choice { number, label: label.to_string(), typed: false }
    }
}

/// The number a question that ticks several options gives its `Submit` (which has none: it's
/// reached with ↓ and pressed with Enter); one of several questions at once says `Next` there,
/// and goes on to the next.
pub const SUBMIT: u32 = 0;
/// What `Submit` says; the last of a question's tabs too.
const SUBMIT_LABEL: &str = "Submit";
/// What the row says in its place in one of several questions.
const NEXT_LABEL: &str = "Next";
/// The boxes of the options to tick: not ticked, ticked (✔ as Claude Code 2.1 draws it, ✓ too).
const BOXES: [&str; 3] = ["[ ] ", "[✔] ", "[✓] "];

/// The row a dialog ends with: what its keys do (in lower case: Claude Code writes it either
/// way, `Esc to cancel · Tab to amend`, `↑/↓ to navigate · enter to select · esc to cancel`).
const DIALOG_END: &str = "esc to cancel";
/// The options Claude Code adds to a question: the field for an answer of one's own (typed
/// into, not picked), and in some versions one that leaves the question to chat (never offered).
const QUESTION_EXTRAS: [&str; 2] = ["Type something", "Chat about this"];

/// An option's label without its box (`[ ] `, `[✔] `): what it says.
fn unboxed(label: &str) -> &str {
    BOXES.iter().find_map(|b| label.strip_prefix(b)).unwrap_or(label)
}

/// The column of a row's first character but the cursor (`❯`) and spaces.
fn column(row: &str) -> Option<usize> {
    row.chars().position(|c| !c.is_whitespace() && c != '❯')
}

/// Whether a row has the cursor (`❯`) at its start.
fn has_cursor(row: &str) -> bool {
    row.trim_start().starts_with('❯')
}

/// A row that's an option: `❯ 1. Yes`, `  2. No`; its number and label.
fn option(row: &str) -> Option<Choice> {
    option_at(row).map(|(choice, _)| choice)
}

/// A row that's an option, and the column its number is in (an option's other rows, and a
/// label wrapped onto them, are indented further).
fn option_at(row: &str) -> Option<(Choice, usize)> {
    let column = column(row)?;
    let rest = row.trim_start();
    let rest = rest.strip_prefix('❯').unwrap_or(rest).trim_start();
    let (number, label) = rest.split_once(". ")?;
    let number = number.parse::<u32>().ok().filter(|n| (1..=9).contains(n) && number.len() == 1)?;
    let label = label.trim();
    (!label.is_empty()).then(|| (Choice::new(number, label), column))
}

/// A row that looks like a rule, wherever it starts: inside a dialog, something drawn to look
/// like its edge.
fn rule_like(row: &str) -> bool {
    rule_shape(row.trim()).is_some()
}

/// The dialog on the screen, if there's one a phone can be shown: a permission or a question,
/// its options numbered 1 to 9 (a question that ticks several with `Submit` after them).
///
/// It's read from the bottom: the last row with something on it says what the keys do,
/// above it the options (the last run that starts at 1, numbered in order, their numbers
/// in one column), above them what it asks, up to a rule across the terminal from its first
/// column. Anything that doesn't fit (a rule inside what it asks, options out of line, the
/// same label twice, something but `Submit` in its place after them) is read as no dialog:
/// what the model wrote (a command, a reply, an option's label) can't be made to look like a
/// dialog's edge or options.
pub fn dialog(rows: &[String]) -> Option<Dialog> {
    read(rows).map(|r| r.dialog)
}

/// The option the dialog on the screen has its cursor (`❯`) on: its number, [`SUBMIT`] for
/// `Submit`; none without a dialog, or a cursor.
pub fn cursor(rows: &[String]) -> Option<u32> {
    read(rows)?.cursor
}

/// Whether the dialog on the screen shows `text` in option `number`, its last (a question's
/// field, typed into): the same characters, whatever rows it wrapped onto (as [`shows`]).
pub fn field_shows(rows: &[String], number: u32, text: &str) -> bool {
    read(rows).is_some_and(|r| r.last.as_ref().is_some_and(|(n, held)| *n == number && same(held, text)))
}

/// A dialog as read from the screen ([`dialog`]), with the option its cursor is on, and its
/// last numbered option's number and what it says, the rows it wrapped onto too.
struct Reading {
    dialog: Dialog,
    cursor: Option<u32>,
    last: Option<(u32, String)>,
}

/// The first row of a question that asks several at once: its tabs, `Submit` the last.
fn tabs(row: &str) -> bool {
    row.trim_end_matches(['→', ' ']).ends_with(SUBMIT_LABEL)
}

/// The tabs of that row (`Ask  Color ✔   Size   Submit`; earlier `←  ☐ Fruit  ✔ Submit  →`):
/// apart by two spaces or more, without `Ask` and the arrows; answered with a ✔ after (or a
/// mark before) them.
fn tab_list(row: &str) -> Vec<Tab> {
    let row = row.trim().trim_start_matches(['←', ' ']).trim_end_matches(['→', ' ']);
    let mut parts: Vec<&str> = row.split("  ").map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.first() == Some(&"Ask") {
        parts.remove(0);
    }
    parts
        .into_iter()
        .map(|part| {
            let (label, done) = match part.strip_suffix(['✔', '✓']).or_else(|| part.strip_prefix(['✔', '☒'])) {
                Some(label) => (label.trim(), true),
                None => (part.trim_start_matches('☐').trim(), false),
            };
            Tab { label: marked(label), done }
        })
        .collect()
}

/// The rows of a dialog's options, as they're read.
#[derive(Default)]
struct Listed {
    options: Vec<Choice>,
    /// The option the cursor is at.
    cursor: Option<u32>,
    /// The last option's rows: its label and the rows it wrapped onto, up to an empty one.
    last: Vec<String>,
    /// The row that sends what's ticked, and what it says (`Submit`, `Next`).
    submit: Option<String>,
}

/// The options in `rows`, numbered from 1, all in one column; none if anything there is in the way.
fn listed(rows: &[String]) -> Option<Listed> {
    let mut found = Listed::default();
    let mut at_column = None;
    let mut last_open = false;
    for row in rows {
        if let Some((choice, at)) = option_at(row) {
            let twice = found.options.iter().any(|c| c.label == choice.label);
            if *at_column.get_or_insert(at) != at || twice || found.submit.is_some() {
                return None;
            }
            if has_cursor(row) {
                found.cursor = Some(choice.number);
            }
            found.last = vec![unboxed(&choice.label).to_string()];
            last_open = true;
            found.options.push(choice);
            continue;
        }
        let text = row.trim().trim_start_matches('❯').trim();
        if text.is_empty() {
            last_open = false;
        } else if found.submit.is_some() {
            // Nothing but the end after Submit.
            return None;
        } else if [SUBMIT_LABEL, NEXT_LABEL].contains(&text) && at_column.is_some_and(|at| column(row) == Some(at + 3))
        {
            found.submit = Some(text.to_string());
            last_open = false;
            if has_cursor(row) {
                found.cursor = Some(SUBMIT);
            }
        } else if last_open {
            found.last.push(text.to_string());
        }
    }
    let in_order = found.options.iter().enumerate().all(|(at, c)| c.number as usize == at + 1);
    in_order.then_some(found)
}

/// Which of a question's extras an option is.
fn extra(c: &Choice) -> Option<usize> {
    QUESTION_EXTRAS.iter().position(|e| unboxed(&c.label).starts_with(e))
}

/// Whether `options` are a question's (else a permission's); none if they're neither's. `asks_more`:
/// it asks several, or ticks several.
///
/// A question ends with Claude Code's extras, in their order (the second only in some
/// versions), and has them nowhere else. Without them, it's a question if it asks several
/// (its tabs; the last shows the answers) or ticks several (its field filled in), unless it
/// starts with Yes: a permission does, and what decides its kind is never only a row of
/// text (the dialog's first, which shows tabs) the model may have written.
fn is_question(options: &[Choice], asks_more: bool) -> Option<bool> {
    let extras: Vec<Option<usize>> = options.iter().map(extra).collect();
    match extras.as_slice() {
        [own @ .., Some(0), Some(1)] | [own @ .., Some(0)] if !own.is_empty() && own.iter().all(Option::is_none) => {
            Some(true)
        }
        all if all.iter().all(Option::is_none) => Some(asks_more && options.first().is_some_and(|c| c.label != "Yes")),
        _ => None,
    }
}

fn read(rows: &[String]) -> Option<Reading> {
    let end = rows.iter().rposition(|r| !r.trim().is_empty())?;
    if !rows.get(end)?.to_lowercase().contains(DIALOG_END) {
        return None;
    }
    let first = (0..end).rev().find(|&at| rows.get(at).and_then(|r| option(r)).is_some_and(|c| c.number == 1))?;
    let Listed { mut options, cursor, last, submit } = listed(rows.get(first..end)?)?;
    let top = (0..first).rev().find(|&at| rows.get(at).is_some_and(|r| rule(r)))?;
    let asks = rows.get(top + 1..first)?;
    if !across(rows, top, false) || asks.iter().any(|r| rule_like(r)) {
        return None;
    }
    let text: Vec<String> =
        asks.iter().map(|r| r.trim().to_string()).filter(|r| !r.is_empty() && !r.chars().all(|c| c == '╌')).collect();
    let several = tabs(text.first()?);
    let boxes = options.iter().any(|c| BOXES.iter().any(|b| c.label.starts_with(b)));
    // Submit only ends a question that ticks several.
    if submit.is_some() && !boxes {
        return None;
    }
    let question = is_question(&options, several || boxes)?;
    let kind = if question { DialogKind::Question } else { DialogKind::Permission };
    // The field: a question's last option, while it says what it's for (empty).
    if let Some(field) = options.last_mut().filter(|c| question && extra(c) == Some(0)) {
        field.typed = true;
    }
    let last = options.last().map(|c| (c.number, last.join(" ")));
    if let Some(submit) = submit {
        options.push(Choice::new(SUBMIT, &submit));
    }
    // Shown as they are: a bidi control in a command would make it read otherwise where it's
    // shown (the phone, the live view) than in the terminal, where it runs.
    let text: Vec<String> = text.iter().map(|r| marked(r)).collect();
    let options = options.into_iter().map(|c| Choice { label: marked(&c.label), ..c }).collect();
    let tabs = if several && question { text.first().map(|r| tab_list(r)).unwrap_or_default() } else { Vec::new() };
    Some(Reading { dialog: Dialog { kind, text, options, tabs }, cursor, last })
}

/// `text` with each invisible format character (a bidi control, a zero-width one: see
/// `pairing::invisible_format`) shown as its code point, `⟨U+202E⟩`: what's shown of a
/// command reads as it runs, neither reordered nor with hidden parts.
pub fn marked(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if super::pairing::invisible_format(c) {
            out.push_str(&format!("⟨U+{:04X}⟩", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    out
}

impl Dialog {
    /// The options a phone may pick: a permission's one-time Yes and its No (never one that
    /// lasts, as "Yes, and don't ask again", nor one that switches modes); a question's own
    /// options, its field (answered with a text: [`Choice::typed`]) and `Submit`, but not one
    /// that leaves it to chat.
    pub fn answers(&self) -> Vec<&Choice> {
        self.options
            .iter()
            .filter(|c| match self.kind {
                DialogKind::Permission => c.label == "Yes" || c.label == "No" || c.label.starts_with("No,"),
                DialogKind::Question => {
                    let says = unboxed(&c.label);
                    c.typed || !QUESTION_EXTRAS.iter().any(|extra| says.starts_with(extra))
                }
            })
            .collect()
    }

    /// What tells this dialog from another: a hash of what it shows (its text and options),
    /// as hex. The phone sends it back with its answer, which is pressed only while the
    /// dialog on the screen has the same.
    pub fn key(&self) -> Option<String> {
        let mut all = self.text.join("\n");
        for c in &self.options {
            all.push_str(&format!("\n{}. {}", c.number, c.label));
        }
        let hash = crate::os::sha256(all.as_bytes()).ok()?;
        Some(crate::os::hex(&hash))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str) -> Vec<String> {
        text.lines().map(String::from).collect()
    }

    const RULE: &str =
        "────────────────────────────────────────────────────────────────────────────────────────────────────";

    /// Claude Code's input line today: between two rules, the footer below.
    fn screen(line: &[&str]) -> Vec<String> {
        let mut out = vec!["● Done.".to_string(), String::new(), RULE.to_string()];
        out.extend(line.iter().map(|r| (*r).to_string()));
        out.push(RULE.to_string());
        out.push("  ⏵⏵ auto mode on (shift+tab to cycle)".into());
        out
    }

    #[test]
    fn reads_an_empty_input_line() {
        assert_eq!(input_line(&screen(&["❯ "])), Line::Empty);
        assert_eq!(input_line(&screen(&["❯"])), Line::Empty);
        // An older Claude Code: a box around it.
        let boxed = rows(
            "╭────────────────────────╮\n│ >                      │\n╰────────────────────────╯\n  ? for shortcuts",
        );
        assert_eq!(input_line(&boxed), Line::Empty);
    }

    #[test]
    fn reads_what_the_input_line_holds() {
        let held = |line: &[&str]| input_line(&screen(line));
        assert_eq!(held(&["❯ half a thought"]), Line::Holds("half a thought".into()));
        // A hint can't be told from a draft (the cursor may be at a draft's start): one too.
        assert_eq!(held(&["❯ Try \"fix lint errors\""]), Line::Holds("Try \"fix lint errors\"".into()));
        // Wrapped onto a second row.
        assert_eq!(held(&["❯ a long", "  text"]), Line::Holds("a long text".into()));
        let boxed = rows("╭──────────────╮\n│ > draft      │\n╰──────────────╯");
        assert_eq!(input_line(&boxed), Line::Holds("draft".into()));
    }

    /// Claude Code's note of what's open in the editor it's connected to: no draft, whatever
    /// its file's name; what's typed after it is the line.
    #[test]
    fn reads_past_the_editors_note() {
        let held = |line: &[&str]| input_line(&screen(line));
        assert_eq!(held(&["❯ [⧉ In review-2026-12-12.md]"]), Line::Empty);
        assert_eq!(held(&["❯ [⧉ Selected 3 lines from a]b.md] "]), Line::Empty);
        assert_eq!(held(&["❯ [⧉ In notes.md] hello there"]), Line::Holds("hello there".into()));
        assert!(shows(&screen(&["❯ [⧉ In notes.md] hello"]), "hello"));
        // Not the note: a draft as typed, and one never closed.
        assert_eq!(held(&["❯ [x] [⧉ In notes.md]"]), Line::Holds("[x] [⧉ In notes.md]".into()));
        assert_eq!(held(&["❯ [⧉ In notes.md"]), Line::Holds("[⧉ In notes.md".into()));
    }

    /// As Claude Code 2.1 shows a session with a name and background work (read from a real
    /// one): the name at the end of the top rule; a status line, the mode, and a panel of what
    /// runs in the background below.
    #[test]
    fn reads_a_named_line_with_background_work() {
        let named = |line: &str, panel: &[&str]| {
            let mut out = vec!["✻ Baked for 7s · 1 shell still running".to_string(), String::new()];
            out.push(format!("{} Game Development ─", "─".repeat(81)));
            out.extend([line.to_string(), RULE.into()]);
            out.extend(["  Opus 5.5 | Ctx: 65.5k".to_string(), "  Session: s1".into(), "  $1.00".into()]);
            out.push("  ⏵⏵ auto mode on · 1 shell · ⧉ 3 · ↓ to manage".into());
            out.push(String::new());
            out.extend(panel.iter().map(|r| (*r).to_string()));
            out
        };
        let panel = ["  ● main", "  ◯ general-purpose  waiting on 1 shell · Settings · since Tuesday 7:10 PM"];
        assert_eq!(input_line(&named("❯ ", &panel)), Line::Empty);
        assert_eq!(input_line(&named("❯ draft", &panel)), Line::Holds("draft".into()));
        let many: Vec<String> = (0..12).map(|n| format!("  ◯ Explore  agent {n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(input_line(&named("❯ ", &many)), Line::Empty);
        // Anything else below the panel counts as footer; so does a panel without the hint.
        let other: Vec<&str> = many.iter().copied().chain(["  a", "  b", "  c"]).collect();
        assert_eq!(input_line(&named("❯ ", &other)), Line::Unseen);
        // Only one run right below the hint: items further down, after other rows, count.
        let split: Vec<&str> = panel.iter().copied().chain(["  x"]).chain(many.iter().copied()).collect();
        assert_eq!(input_line(&named("❯ ", &split)), Line::Unseen);
        // An agent's description is no footer: it doesn't say a turn runs.
        let said = ["  ◯ general-purpose  waiting · esc to interrupt · since 7:10 PM"];
        assert!(!working(&named("❯ ", &said)));
        let mut busy = named("❯ ", &said);
        busy.insert(busy.len() - 3, "  esc to interrupt".into());
        assert!(working(&busy));
        // A name in wide characters: tmux gives each once, two columns wide.
        let mut wide_name = named("❯ ", &panel);
        wide_name[2] = format!("{} 游戏开发 ─", "─".repeat(90));
        assert_eq!(input_line(&wide_name), Line::Empty);
        let mut no_hint = screen(&["❯ "]);
        no_hint.extend((0..=FOOTER_MAX).map(|n| format!("  ◯ agent {n}")));
        assert_eq!(input_line(&no_hint), Line::Unseen);
        // A name needs its spaces and an end of `─`; one that's indented is text.
        assert_eq!(edge(&format!("{} a b ─", "─".repeat(20))), Some("a b"));
        assert_eq!(edge(&format!("╭{} a ─╮", "─".repeat(20))), Some("a"));
        assert!(!rule(&format!("{} a ─", "─".repeat(20))), "a plain rule has no name");
        for no in [" a", " a ", "a ─", " ─", "  ─", " a─"] {
            assert_eq!(edge(&format!("{}{no}", "─".repeat(20))), None, "{no:?}");
        }
        assert_eq!(edge(&format!("─── a {}", "─".repeat(20))), None);
        assert_eq!(edge(&format!("  {} a ─", "─".repeat(20))), None);
        assert!(rule_like(&format!("  {} a ─", "─".repeat(20))));
        // Only the top edge has a name: a named rule below the line is no bottom edge.
        let mut named_bottom = named("❯ ", &panel);
        let at = named_bottom.iter().rposition(|r| r == RULE).unwrap();
        named_bottom[at] = format!("{} x ─", "─".repeat(96));
        assert_eq!(input_line(&named_bottom), Line::Unseen);
        // Emoji are two columns wide too, beyond what `wide` knows.
        let mut emoji = named("❯ ", &panel);
        emoji[2] = format!("{} 🚀🚀☕✨ Launch ─", "─".repeat(82));
        assert_eq!(input_line(&emoji), Line::Empty);
    }

    #[test]
    fn sees_no_input_line_where_there_is_none() {
        // A dialog or a menu in its place: options, no prompt sign right below the rule.
        let dialog = screen(&[" Do you want to make this edit?", " ❯ 1. Yes", "   2. No"]);
        assert_eq!(input_line(&dialog), Line::Unseen);
        // One rule, or none: not Claude Code's line.
        assert_eq!(input_line(&rows(&format!("{RULE}\n❯ \n"))), Line::Unseen);
        assert_eq!(input_line(&rows("PS C:\\> \n")), Line::Unseen);
        assert_eq!(input_line(&[]), Line::Unseen);
        // Two rules with nothing between them; short dashes are text.
        assert_eq!(input_line(&rows(&format!("{RULE}\n{RULE}"))), Line::Unseen);
        assert_eq!(input_line(&rows("─────\n❯ \n─────")), Line::Unseen);
    }

    /// What the model writes (a command shown in a dialog, a reply) is indented: rules there
    /// are text, so it can't fake an empty input line; nor can a short rule, or one with
    /// more than a footer below it.
    #[test]
    fn a_rule_the_model_draws_is_no_edge() {
        let fake = format!("  {}", "─".repeat(90));
        let mut dialog = vec![RULE.to_string(), " Bash command".into(), fake.clone(), "  ❯ ".into(), fake];
        dialog.extend([" Do you want to proceed?".into(), " ❯ 1. Yes".into(), " Esc to cancel".into()]);
        assert_eq!(input_line(&dialog), Line::Unseen);
        // At the first column, but not across the terminal (a reply is wider).
        let short = "─".repeat(30);
        let narrow =
            ["● a reply that is wider than the rules below it, as wide as the terminal".to_string(), short.clone()];
        let narrow: Vec<String> = narrow.into_iter().chain(["❯ ".to_string(), short]).collect();
        assert_eq!(input_line(&narrow), Line::Unseen);
        // Something else below the line than a footer: not Claude Code's line.
        let mut below = screen(&["❯ "]);
        below.extend((0..=FOOTER_MAX).map(|n| format!("  line {n}")));
        assert_eq!(input_line(&below), Line::Unseen);
    }

    #[test]
    fn says_whether_the_line_shows_the_text() {
        let text = "fix the failing test in parser.rs";
        assert!(shows(&screen(&["❯ fix the failing test in", "  parser.rs"]), text));
        assert!(!shows(&screen(&["❯ draft fix the failing test in parser.rs"]), text));
        assert!(!shows(&screen(&["❯ fix the failing"]), text));
        assert!(!shows(&screen(&["❯ "]), text));
        assert!(!shows(&rows("nothing here"), text));
        // Wide characters may come back once per cell.
        assert!(shows(&screen(&["❯ 中中文文 ok 🎉🎉"]), "中文 ok 🎉"));
        // An emoji may come back as `�`, once or per half.
        assert!(shows(&screen(&["❯ grüße � world"]), "grüße 🎉 world"));
        assert!(shows(&screen(&["❯ grüße �� world"]), "grüße 🎉 world"));
        assert!(!shows(&screen(&["❯ grüße � world"]), "grüße world"));
        assert!(!shows(&screen(&["❯ aa"]), "a"), "narrow repeats are text");
    }

    /// A permission dialog as Claude Code 2.1 shows it (read from a real one).
    fn permission() -> Vec<String> {
        [
            "❯ Run this shell command: rm -f probe.txt",
            "  ⎿  $ rm -f probe.txt",
            RULE,
            " Bash command",
            " Tip: auto mode handles these prompts for you — choose \"switch to auto mode\" below",
            " Remove a probe file if it exists",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            " rm -f probe.txt",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. Yes, and always allow access to C:\\code\\app from this project",
            "   3. Yes, and switch to auto mode · auto mode handles these prompts for you",
            "   4. No",
            " Esc to cancel · Tab to amend",
            "",
        ]
        .iter()
        .map(|r| (*r).to_string())
        .collect()
    }

    /// A question (AskUserQuestion), as Claude Code 2.1 shows it.
    fn question(tabs: &str, options: &[&str]) -> Vec<String> {
        let mut out = vec!["● 1. An earlier list".to_string(), "  2. in a reply".into(), RULE.into(), tabs.into()];
        out.push("Which fruit?".into());
        for (n, o) in options.iter().enumerate() {
            out.push(format!("{} {}. {o}", if n == 0 { "❯" } else { " " }, n + 1));
            out.push(format!("     Pick {o}"));
        }
        let n = options.len();
        out.extend([format!("  {}. Type something.", n + 1), RULE.into(), format!("  {}. Chat about this", n + 2)]);
        out.push("Enter to select · ↑/↓ to navigate · Esc to cancel".into());
        out
    }

    #[test]
    fn reads_a_permission_dialog() {
        let d = dialog(&permission()).unwrap();
        assert_eq!(d.kind, DialogKind::Permission);
        assert_eq!(d.text.first().map(String::as_str), Some("Bash command"));
        assert!(d.text.iter().any(|r| r == "rm -f probe.txt"));
        assert_eq!(d.text.last().map(String::as_str), Some("Do you want to proceed?"));
        assert_eq!(d.options.len(), 4);
        // Only the one-time Yes and the No: nothing that lasts or switches modes.
        let answers: Vec<(u32, &str)> = d.answers().iter().map(|c| (c.number, c.label.as_str())).collect();
        assert_eq!(answers, [(1, "Yes"), (4, "No")]);
        let key = d.key().unwrap();
        assert_eq!(key.len(), 64);
        // Another command: another key.
        let mut other = permission();
        other[7] = " rm -rf build".into();
        assert_ne!(dialog(&other).unwrap().key().unwrap(), key);
        // A bidi control or a zero-width character shows: the command reads as it runs.
        let mut hidden = permission();
        hidden[7] = " rm -f probe.txt \u{202E}txt.\u{2066}x\u{200B}y".into();
        hidden[11] = "   2. Ye\u{200B}s".into();
        let d = dialog(&hidden).unwrap();
        assert!(d.text.iter().any(|r| r == "rm -f probe.txt ⟨U+202E⟩txt.⟨U+2066⟩x⟨U+200B⟩y"), "{:?}", d.text);
        // An option that only looks like Yes isn't one a phone is offered.
        assert_eq!(d.options.get(1).map(|c| c.label.as_str()), Some("Ye⟨U+200B⟩s"));
        assert_eq!(d.answers().iter().map(|c| c.number).collect::<Vec<_>>(), [1, 4]);
    }

    #[test]
    fn reads_a_question() {
        let d = dialog(&question(" ☐ Fruit", &["Apple", "Pear"])).unwrap();
        assert_eq!(d.kind, DialogKind::Question);
        assert_eq!(d.text, ["☐ Fruit", "Which fruit?"]);
        // Its own options, not those that need typing; a numbered list above isn't one.
        let answers: Vec<&str> = d.answers().iter().map(|c| c.label.as_str()).collect();
        assert_eq!(answers, ["Apple", "Pear"]);
        assert_eq!(d.options.last().map(|c| c.number), Some(4));
    }

    /// A question as a later Claude Code shows it (read from a real one, in tmux): the footer in
    /// lower case, and "Type something else" the one extra.
    fn question_lower() -> Vec<String> {
        [
            "❯ Ask me a test question with the AskUserQuestion tool, three options to pick",
            "  from.",
            "",
            RULE,
            " Ask · Test",
            "",
            " Test question: which number do you pick?",
            "",
            " ❯ 1. 1",
            "      Pick option one.",
            "   2. 2",
            "      Pick option two.",
            "   3. 3",
            "      Pick option three.",
            "   4. Type something else",
            "",
            " ↑/↓ to navigate · enter to select · esc to cancel",
            "",
        ]
        .iter()
        .map(|r| (*r).to_string())
        .collect()
    }

    #[test]
    fn reads_a_question_with_one_extra_and_a_lower_case_footer() {
        let d = dialog(&question_lower()).unwrap();
        assert_eq!(d.kind, DialogKind::Question);
        assert_eq!(d.text, ["Ask · Test", "Test question: which number do you pick?"]);
        let answers: Vec<(u32, &str, bool)> =
            d.answers().iter().map(|c| (c.number, c.label.as_str(), c.typed)).collect();
        assert_eq!(answers, [(1, "1", false), (2, "2", false), (3, "3", false), (4, "Type something else", true)]);
        // The footer in either case, with or without the second extra (then the field isn't
        // the last option: not offered).
        let mut upper = question_lower();
        upper[16] = " ↑/↓ to navigate · Enter to select · Esc to cancel".into();
        assert_eq!(dialog(&upper).map(|d| d.kind), Some(DialogKind::Question));
        let mut both = question_lower();
        both.insert(15, "   5. Chat about this".into());
        assert_eq!(dialog(&both).map(|d| d.answers().len()), Some(3));
        // The extras out of order, or the second alone: no dialog.
        let mut swapped = question_lower();
        swapped[14] = "   4. Chat about this".into();
        assert_eq!(dialog(&swapped), None);
        swapped.insert(15, "   5. Type something else".into());
        assert_eq!(dialog(&swapped), None);
        // A footer that doesn't say Esc cancels: no dialog.
        let mut other = question_lower();
        other[16] = " ↑/↓ to navigate · enter to select".into();
        assert_eq!(dialog(&other), None);
    }

    /// Rows as Claude Code 2.1.348 draws a dialog (read from a real one, in tmux): the prompt
    /// above, a rule, then `rows`.
    fn drawn(rows: &[&str]) -> Vec<String> {
        let mut out = vec!["❯ Use the AskUserQuestion tool once".to_string(), String::new(), RULE.into()];
        out.extend(rows.iter().map(|r| (*r).to_string()));
        out
    }

    /// A question with a field: the cursor on it, empty, then with a text that wraps.
    #[test]
    fn reads_a_questions_field_and_its_cursor() {
        let mut rows = [
            "  Ask · Your pick",
            "",
            "  Which number do you pick?",
            "",
            "  ❯ 1. 1",
            "       Option 1",
            "    2. 2",
            "       Option 2",
            "    3. 3",
            "       Option 3",
            "    4. Type something else",
            "",
            "  ↑/↓ to navigate · enter to select · esc to cancel",
        ];
        let d = dialog(&drawn(&rows)).unwrap();
        assert_eq!(d.kind, DialogKind::Question);
        let field: Vec<(u32, bool)> = d.answers().iter().map(|c| (c.number, c.typed)).collect();
        assert_eq!(field, [(1, false), (2, false), (3, false), (4, true)]);
        assert_eq!(cursor(&drawn(&rows)), Some(1));
        assert!(field_shows(&drawn(&rows), 4, "Type something else"));
        // ↓ three times: the cursor on the field, the same dialog.
        rows[4] = "    1. 1";
        rows[10] = "  ❯ 4. Type something else";
        rows[12] = "  ↑/↓ to navigate · enter to submit · ctrl+g to edit in VS Code · esc to cancel";
        assert_eq!(cursor(&drawn(&rows)), Some(4));
        assert_eq!(dialog(&drawn(&rows)).unwrap().key(), d.key());
        // A text typed: wrapped onto the next row; not the field any more (no longer empty).
        let mut typed = drawn(&rows);
        typed[13] = "  ❯ 4. my own: 42 and a much longer tail so that the answer wraps onto the next row of the".into();
        typed.insert(14, "       terminal".into());
        let text = "my own: 42 and a much longer tail so that the answer wraps onto the next row of the terminal";
        assert!(field_shows(&typed, 4, text));
        assert!(!field_shows(&typed, 4, "my own: 42"));
        assert!(!field_shows(&typed, 3, text), "only the last option's");
        assert!(dialog(&typed).unwrap().options.iter().all(|c| !c.typed));
    }

    /// A question that ticks several: number keys tick, the field too, Submit (not numbered)
    /// sends them.
    #[test]
    fn reads_a_question_that_ticks_several() {
        let mut rows = vec![
            "  Ask · Fruits",
            "",
            "  Which fruits do you like?",
            "",
            "  ❯ 1. [ ] Apple",
            "           Crisp and sweet",
            "    2. [✔] Pear",
            "           Soft, juicy",
            "    3. [ ] Type something else",
            "       Submit",
            "",
            "  ↑/↓ to navigate · space to toggle · esc to cancel",
        ];
        let d = dialog(&drawn(&rows)).unwrap();
        assert_eq!(d.kind, DialogKind::Question);
        let answers: Vec<(u32, &str, bool)> =
            d.answers().iter().map(|c| (c.number, c.label.as_str(), c.typed)).collect();
        assert_eq!(
            answers,
            [
                (1, "[ ] Apple", false),
                (2, "[✔] Pear", false),
                (3, "[ ] Type something else", true),
                (0, "Submit", false)
            ]
        );
        // The cursor on Submit; the field filled in and ticked: an option as the others.
        rows[4] = "    1. [ ] Apple";
        rows[8] = "    3. [✔] 7 kiwis";
        rows[9] = "  ❯    Submit";
        assert_eq!(cursor(&drawn(&rows)), Some(SUBMIT));
        let d = dialog(&drawn(&rows)).unwrap();
        assert_eq!(d.kind, DialogKind::Question);
        assert!(field_shows(&drawn(&rows), 3, "7 kiwis"));
        assert_eq!(d.answers().len(), 4);
        // Something after Submit, or Submit indented as a description is: no dialog.
        let mut after = rows.clone();
        after.insert(10, "    4. [ ] Plum");
        assert_eq!(dialog(&drawn(&after)), None);
        let mut indented = rows.clone();
        indented[9] = "           Submit";
        assert_eq!(dialog(&drawn(&indented)).map(|d| d.options.len()), Some(3), "a description, not Submit");
        // Submit below options that tick nothing: no dialog.
        let plain = [
            "  Ask · Pick",
            "  Which?",
            "  ❯ 1. One",
            "    2. Type something else",
            "       Submit",
            "  esc to cancel",
        ];
        assert_eq!(dialog(&drawn(&plain)), None);
    }

    /// Several questions at once: tabs, one question each; last the answers, to submit.
    #[test]
    fn reads_several_questions_tab_by_tab() {
        let tab = [
            "  Ask  Color ✔   Size   Submit",
            "",
            "  Which size do you pick?",
            "",
            "  ❯ 1. Small",
            "       A compact size",
            "    2. Large",
            "       A roomy, full size",
            "    3. Type something else",
            "",
            "  ↑/↓ to navigate · ←/→ to switch · enter to select · esc to cancel",
        ];
        let d = dialog(&drawn(&tab)).unwrap();
        assert_eq!(d.kind, DialogKind::Question);
        assert_eq!(d.answers().iter().map(|c| c.number).collect::<Vec<_>>(), [1, 2, 3]);
        // Its tabs, to go to: answered ones ticked.
        let tabs: Vec<(&str, bool)> = d.tabs.iter().map(|t| (t.label.as_str(), t.done)).collect();
        assert_eq!(tabs, [("Color", true), ("Size", false), ("Submit", false)]);
        let older = dialog(&question("←  ☐ Fruit  ☒ Colors  ✔ Submit  →", &["Apple", "Pear"])).unwrap();
        let tabs: Vec<(&str, bool)> = older.tabs.iter().map(|t| (t.label.as_str(), t.done)).collect();
        assert_eq!(tabs, [("Fruit", false), ("Colors", true), ("Submit", true)]);
        // One question: no tabs.
        assert!(dialog(&question_lower()).unwrap().tabs.is_empty());
        let review = [
            "  Ask  Color ✔   Size ✔   Submit",
            "",
            "  Color:  Blue",
            "  Size:   Small",
            "",
            "  ❯ 1. Submit answers",
            "    2. Cancel",
            "",
            "  ↑/↓ to navigate · ←/→ to switch · enter to select · esc to cancel",
        ];
        let d = dialog(&drawn(&review)).unwrap();
        assert_eq!(d.kind, DialogKind::Question);
        let answers: Vec<&str> = d.answers().iter().map(|c| c.label.as_str()).collect();
        assert_eq!(answers, ["Submit answers", "Cancel"]);
        // A part that ticks several: Next in Submit's place, going on to the next part.
        let ticks = [
            "  Ask  Fruits ✔   Weather   Submit",
            "  Which fruits do you like?",
            "    1. [ ] Apple",
            "           Crisp and sweet",
            "    2. [✓] Banana",
            "           Soft and creamy",
            "    3. [ ] Type something else",
            "  ❯    Next",
            "  ↑/↓ to navigate · enter to confirm · esc to cancel",
        ];
        let d = dialog(&drawn(&ticks)).unwrap();
        assert_eq!(d.kind, DialogKind::Question);
        let answers: Vec<(u32, &str, bool)> =
            d.answers().iter().map(|c| (c.number, c.label.as_str(), c.typed)).collect();
        assert_eq!(
            answers,
            [
                (1, "[ ] Apple", false),
                (2, "[✓] Banana", false),
                (3, "[ ] Type something else", true),
                (0, "Next", false)
            ]
        );
        assert_eq!(cursor(&drawn(&ticks)), Some(SUBMIT));
        assert!(field_shows(&drawn(&ticks), 3, "Type something else"), "Next isn't the field's");
        // A permission whose first row ends as tabs do (written by the model): still a
        // permission, its lasting option not offered.
        let mut fake = permission();
        fake[3] = " Bash command: Submit".into();
        let d = dialog(&fake).unwrap();
        assert_eq!(d.kind, DialogKind::Permission);
        assert_eq!(d.answers().iter().map(|c| c.number).collect::<Vec<_>>(), [1, 4]);
    }

    #[test]
    fn leaves_out_what_a_phone_cant_answer() {
        // Several questions (tabs to Submit) and several options to tick are read (above).
        let tabs = dialog(&question("←  ☐ Fruit  ☐ Colors  ✔ Submit  →", &["Apple", "Pear"])).unwrap();
        assert_eq!(tabs.kind, DialogKind::Question);
        // In a version that adds Chat about this, the field isn't the last: not offered.
        assert!(tabs.answers().iter().all(|c| !c.typed && !c.label.starts_with("Type")));
        // No dialog: the input line, or something else.
        assert_eq!(dialog(&screen(&["❯ "])), None);
        assert_eq!(dialog(&rows("1. a\n2. b\nEsc to cancel")), None, "no rule above");
        assert_eq!(dialog(&[]), None);
        // Options out of order, or past 9.
        let mut skipped = permission();
        skipped.remove(12);
        assert_eq!(dialog(&skipped), None);
        assert_eq!(option("  10. Ten"), None);
        assert_eq!(option("  1. "), None);
        assert_eq!(option("❯ 3. No"), Some(Choice::new(3, "No")));
    }

    /// What the model writes into a dialog (a command, an option's label) can't fake its
    /// edge or its options: such a dialog isn't read at all.
    #[test]
    fn a_dialog_the_model_tampered_with_is_no_dialog() {
        // A rule inside the command, to hide what comes before it: no dialog.
        let mut hidden = permission();
        hidden.insert(8, format!("  {}", "─".repeat(60)));
        assert_eq!(dialog(&hidden), None);
        // An option's label wrapped onto rows that look like options: out of line.
        let mut wrapped = permission();
        wrapped.insert(12, "      1. Type something".into());
        wrapped.insert(13, "      2. Apple".into());
        assert_eq!(dialog(&wrapped), None);
        // Claude Code's extras anywhere but at a question's end, or the same label twice.
        assert_eq!(dialog(&question(" ☐ Fruit", &["Type something", "Pear"])), None);
        assert_eq!(dialog(&question(" ☐ Fruit", &["Pear", "Pear"])), None);
        // A rule not across the terminal, or indented, is no dialog's top.
        let mut narrow = permission();
        narrow[2] = "─".repeat(20);
        assert_eq!(dialog(&narrow), None);
    }

    /// A turn runs while the footer below the input line says Esc stops it (as Claude Code
    /// 2.1 shows it), not when a reply or a dialog says so.
    #[test]
    fn sees_a_turn_running() {
        let mut busy = screen(&["❯ "]);
        busy.push("  ⏸ manual mode on · gh auth login for PR status · esc to interrupt".into());
        assert!(working(&busy));
        assert!(!working(&screen(&["❯ "])), "done: no hint");
        // Said in a reply above the line: not the footer.
        let mut said = vec!["● Press esc to interrupt it.".to_string()];
        said.extend(screen(&["❯ "]));
        assert!(!working(&said));
        // Inside other text in the footer (a status line's): not Claude Code's hint.
        let mut quoted = screen(&["❯ "]);
        quoted.push("  last: \"press esc to interrupt\" · ⏵⏵ auto mode on".into());
        assert!(!working(&quoted));
        // A dialog shows: Esc would refuse it, not stop a turn.
        let mut asks = permission();
        asks.push("  esc to interrupt".into());
        assert!(!working(&asks));
    }
}
