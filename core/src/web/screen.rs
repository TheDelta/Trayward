//! What a terminal shows of Claude Code's input line, so a phone's text is only typed into
//! an empty one and only sent when it shows there whole (see [`super::send`]).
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
pub const FOOTER_MAX: usize = 4;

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
        below.extend((0..5).map(|n| format!("  line {n}")));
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
}
