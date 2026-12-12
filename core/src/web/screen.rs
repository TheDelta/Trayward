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
//! Claude Code draws its input line between two rules across the terminal (`────`), the
//! prompt sign (`❯`, earlier `>`) first, and wraps a long text onto indented rows below it.
//! Earlier versions drew a box around it (`╭─╮`, `│ > … │`, `╰─╯`); both are read.

/// What the input line holds, as read from the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// Nothing: a text can be typed.
    Empty,
    /// A text: a draft, or the hint Claude Code shows in an empty line before a session's
    /// first prompt (`Try "…"`), which can't be told from a draft (the cursor may sit at a
    /// draft's start too), so it counts as one.
    Holds(String),
    /// No input line found (a menu or dialog in its place, or a terminal that shows
    /// something else).
    Unseen,
}

/// The prompt signs Claude Code starts its input line with.
const PROMPTS: [char; 2] = ['❯', '>'];
/// A rule is at least this many `─`: shorter ones are text (a table, a quote).
const RULE_MIN: usize = 10;

/// A row that's only a rule: `────`, or a box's top or bottom (`╭──╮`, `╰──╯`), from the
/// terminal's first column. One that's indented is text: what a session shows of a command
/// or a reply is indented, and its author (the model) could draw a rule there to fake a
/// line's or a dialog's edge.
fn rule(row: &str) -> bool {
    if row.starts_with(char::is_whitespace) {
        return false;
    }
    let row = row.trim_end().trim_start_matches(['╭', '╰']).trim_end_matches(['╮', '╯']);
    row.chars().count() >= RULE_MIN && row.chars().all(|c| c == '─')
}

/// Whether row `at` of `rows` is a rule across the whole terminal (as wide as its widest
/// row, give or take a column): the edges Claude Code draws are, a rule in text isn't.
fn across(rows: &[String], at: usize) -> bool {
    let width = |r: &String| r.trim_end().chars().count();
    let widest = rows.iter().map(width).max().unwrap_or(0);
    rows.get(at).is_some_and(|r| rule(r) && width(r) + 1 >= widest)
}

/// How many rows with something on them Claude Code shows below its input line at most
/// (its footer: the mode, hints, a status line).
pub const FOOTER_MAX: usize = 6;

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
    let mut rules = (0..rows.len()).rev().filter(|&at| across(rows, at));
    let (Some(bottom), Some(top)) = (rules.next(), rules.next()) else { return Line::Unseen };
    let below = rows.get(bottom + 1..).unwrap_or_default();
    if below.iter().filter(|r| !r.trim().is_empty()).count() > FOOTER_MAX {
        return Line::Unseen;
    }
    let Some(first) = rows.get(top + 1).filter(|_| top + 1 < bottom) else { return Line::Unseen };
    let Some(rest) = inside(first).trim_start().strip_prefix(PROMPTS) else { return Line::Unseen };
    let more = rows.get(top + 2..bottom).unwrap_or_default();
    let text: Vec<&str> =
        std::iter::once(rest).chain(more.iter().map(|r| inside(r))).map(str::trim).filter(|t| !t.is_empty()).collect();
    if text.is_empty() { Line::Empty } else { Line::Holds(text.join(" ")) }
}

/// What Claude Code's footer (below its input line) says while a turn runs, and Esc stops it.
const INTERRUPT: &str = "esc to interrupt";

/// Whether the session shows a turn running that Esc stops: its footer, below an input line
/// read as [`input_line`] reads it (and no dialog in its place), says so.
pub fn working(rows: &[String]) -> bool {
    if input_line(rows) == Line::Unseen || dialog(rows).is_some() {
        return false;
    }
    let bottom = (0..rows.len()).rev().find(|&at| across(rows, at));
    let footer = bottom.and_then(|at| rows.get(at + 1..)).unwrap_or_default();
    // As one of Claude Code's own `·`-separated parts, not inside other text (a status line
    // of the user's can show what a session says).
    footer.iter().any(|r| r.split('·').any(|part| part.trim().eq_ignore_ascii_case(INTERRUPT)))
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

/// A dialog Claude Code shows while a session waits for the user.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Dialog {
    /// A permission or a question.
    pub kind: DialogKind,
    /// What it shows above its options, row by row (the command, the file, the question).
    pub text: Vec<String>,
    /// Its options, numbered from 1.
    pub options: Vec<Choice>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DialogKind {
    /// A tool may run: Yes, its lasting variants, No.
    Permission,
    /// The session asks the user to pick (with "Type something" added, and in some versions
    /// "Chat about this").
    Question,
}

/// One of a dialog's options: its number (the key that picks it) and what it says.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Choice {
    pub number: u32,
    pub label: String,
}

/// The row a dialog ends with: what its keys do (in lower case: Claude Code writes it either
/// way, `Esc to cancel · Tab to amend`, `↑/↓ to navigate · enter to select · esc to cancel`).
const DIALOG_END: &str = "esc to cancel";
/// The options Claude Code adds to a question: they need typing, not a pick. The first always,
/// the second only in some versions.
const QUESTION_EXTRAS: [&str; 2] = ["Type something", "Chat about this"];

/// A row that's an option: `❯ 1. Yes`, `  2. No`; its number and label.
fn option(row: &str) -> Option<Choice> {
    option_at(row).map(|(choice, _)| choice)
}

/// A row that's an option, and the column its number is in (an option's other rows, and a
/// label wrapped onto them, are indented further).
fn option_at(row: &str) -> Option<(Choice, usize)> {
    let column = row.chars().position(|c| !c.is_whitespace() && c != '❯')?;
    let rest = row.trim_start();
    let rest = rest.strip_prefix('❯').unwrap_or(rest).trim_start();
    let (number, label) = rest.split_once(". ")?;
    let number = number.parse::<u32>().ok().filter(|n| (1..=9).contains(n) && number.len() == 1)?;
    let label = label.trim();
    (!label.is_empty()).then(|| (Choice { number, label: label.to_string() }, column))
}

/// A row that looks like a rule, wherever it starts: inside a dialog, something drawn to look
/// like its edge.
fn rule_like(row: &str) -> bool {
    let row = row.trim();
    row.chars().count() >= RULE_MIN && row.chars().all(|c| c == '─')
}

/// The dialog on the screen, if there's one a phone can be shown: one question or one
/// permission, its options numbered 1 to 9. A question with several parts (tabs to
/// `Submit`) or one that takes several options (`[ ]`) isn't: none.
///
/// It's read from the bottom: the last row with something on it says what the keys do,
/// above it the options (the last run that starts at 1, numbered in order, their numbers
/// in one column), above them what it asks, up to a rule across the terminal from its first
/// column. Anything that doesn't fit (a rule inside what it asks, options out of line, the
/// same label twice) is read as no dialog: what the model wrote (a command, a reply, an
/// option's label) can't be made to look like a dialog's edge or options.
pub fn dialog(rows: &[String]) -> Option<Dialog> {
    let end = rows.iter().rposition(|r| !r.trim().is_empty())?;
    if !rows.get(end)?.to_lowercase().contains(DIALOG_END) {
        return None;
    }
    let first = (0..end).rev().find(|&at| rows.get(at).and_then(|r| option(r)).is_some_and(|c| c.number == 1))?;
    let mut options: Vec<Choice> = Vec::new();
    let mut column = None;
    for (choice, at) in rows.get(first..end)?.iter().filter_map(|r| option_at(r)) {
        if *column.get_or_insert(at) != at || options.iter().any(|c| c.label == choice.label) {
            return None;
        }
        options.push(choice);
    }
    if options.iter().enumerate().any(|(at, c)| c.number as usize != at + 1) {
        return None;
    }
    let top = (0..first).rev().find(|&at| rows.get(at).is_some_and(|r| rule(r)))?;
    let asks = rows.get(top + 1..first)?;
    if !across(rows, top) || asks.iter().any(|r| rule_like(r)) {
        return None;
    }
    let text: Vec<String> =
        asks.iter().map(|r| r.trim().to_string()).filter(|r| !r.is_empty() && !r.chars().all(|c| c == '╌')).collect();
    let several = text.iter().any(|r| r.contains("Submit"));
    let boxes = options.iter().any(|c| c.label.starts_with("[ ]") || c.label.starts_with("[✔]"));
    if several || boxes || text.is_empty() {
        return None;
    }
    // A question ends with Claude Code's extras, in their order (the second only in some
    // versions), and has them nowhere else.
    let extra = |c: &Choice| QUESTION_EXTRAS.iter().position(|e| c.label.starts_with(e));
    let extras: Vec<Option<usize>> = options.iter().map(extra).collect();
    let question = match extras.as_slice() {
        [own @ .., Some(0), Some(1)] | [own @ .., Some(0)] if !own.is_empty() && own.iter().all(Option::is_none) => {
            true
        }
        all if all.iter().all(Option::is_none) => false,
        _ => return None,
    };
    let kind = if question { DialogKind::Question } else { DialogKind::Permission };
    // Shown as they are: a bidi control in a command would make it read otherwise where it's
    // shown (the phone, the live view) than in the terminal, where it runs.
    let text = text.iter().map(|r| marked(r)).collect();
    let options = options.into_iter().map(|c| Choice { label: marked(&c.label), ..c }).collect();
    Some(Dialog { kind, text, options })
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
    /// options (not those that need typing).
    pub fn answers(&self) -> Vec<&Choice> {
        self.options
            .iter()
            .filter(|c| match self.kind {
                DialogKind::Permission => c.label == "Yes" || c.label == "No" || c.label.starts_with("No,"),
                DialogKind::Question => !QUESTION_EXTRAS.iter().any(|extra| c.label.starts_with(extra)),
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
        Some(hash.iter().map(|b| format!("{b:02x}")).collect())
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
        let answers: Vec<(u32, &str)> = d.answers().iter().map(|c| (c.number, c.label.as_str())).collect();
        assert_eq!(answers, [(1, "1"), (2, "2"), (3, "3")]);
        // The footer in either case, with or without the second extra.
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

    #[test]
    fn leaves_out_what_a_phone_cant_answer() {
        // Several questions (tabs to Submit), or several options to tick.
        assert_eq!(dialog(&question("←  ☐ Fruit  ☐ Colors  ✔ Submit  →", &["Apple", "Pear"])), None);
        assert_eq!(dialog(&question(" ☐ Colors", &["[ ] Red", "[ ] Blue"])), None);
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
        assert_eq!(option("❯ 3. No"), Some(Choice { number: 3, label: "No".into() }));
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
