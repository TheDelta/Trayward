//! Markdown for a push service that renders it (Gotify, asked to with its
//! `client::display` extra): the agent's reply keeps its formatting, but nothing in
//! it may make the phone load anything, and cutting it to the service's limit
//! mustn't garble it.
//!
//! - **Images** become links: `![alt](url)` is `[alt](url)` (an empty alt shows 🖼),
//!   reference-style ones alike. Showing the push never fetches an image, whose
//!   address could carry what a prompt injection wanted out. Links stay links:
//!   they load nothing until tapped.
//! - **HTML** stays text: a `<` that starts a tag (`<img`, `</div`, `<!--`) is
//!   escaped. Autolinks (`<https://…>`) stay. Entities (`&nbsp;`, `&lt;`) stay too:
//!   Markdown shows them as the character they stand for, never as HTML.
//! - **`<br>`** (`<br/>`, `<br />`, any case), which agents put into table cells,
//!   breaks the line, as it would in HTML: a hard break (two spaces and a line
//!   break), or ` · ` in a table's row, where a line break would end the table
//!   (`line_break`). What follows a break doesn't start a block (a fence, a heading).
//! - **Code** stays as it is: in fenced code blocks and code spans nothing is
//!   changed (`vec![1]` keeps its `!`). Where it's unclear whether a backtick opens
//!   a code span (one without its closing one on the same line), the text after it
//!   counts as text: an image there becomes a link rather than slip through.
//! - **The cut** keeps the reply's end ([`tail`]), starting at a line's start or
//!   between words ([`push::boundary`]). Starting inside a fenced code
//!   block, its opening line comes again first; a block left open at the end is
//!   closed. A cut inside a fence's own line starts after it.
//! - **The push's own line** (a session's name and state) is text: what would be
//!   markup in it is escaped ([`escape_line`]).
//! - **Where the reading above and a renderer's could differ**, the text is written so
//!   that they don't: line ends are `\n` only (a lone `\r` ends a line in Markdown), a
//!   fence's line starts at the line's start (indented, it could belong to a list's
//!   item, which a line further left ends), an autolink with a backtick in it is text.
//! - **A backstop:** what comes out is read again with pulldown-cmark, every extension
//!   on. Should it still find an image or HTML there, every `![` and every `<` is
//!   escaped, code included, so that a case the hand-written reading
//!   misses shows as text instead of loading.

use std::borrow::Cow;

use crate::push;

/// The text with its line ends as `\n`: Markdown ends a line at `\r\n` and at a lone
/// `\r` too, which reading it by `\n` alone would miss.
fn unix_lines(text: &str) -> Cow<'_, str> {
    if text.contains('\r') { Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n")) } else { Cow::Borrowed(text) }
}

/// Whether a renderer would load something for the text or show HTML from it: an
/// image, an HTML block or inline HTML as pulldown-cmark reads it, every extension on.
pub(crate) fn loads(text: &str) -> bool {
    use pulldown_cmark::{Event, Options, Parser, Tag};
    Parser::new_ext(text, Options::all())
        .any(|e| matches!(e, Event::Start(Tag::Image { .. }) | Event::Html(_) | Event::InlineHtml(_)))
}

/// The text with every `![` and every `<` escaped, code included (where the escapes
/// show): what goes out when [`safe`]'s result still [`loads`]. `!\[` opens neither an
/// image nor a link, whatever comes before it; `&lt;` shows a `<` and is never HTML.
fn escape_all(text: &str) -> String {
    text.replace("![", "!\\[").replace('<', "&lt;")
}

/// An open fenced code block: its fence's character and length, and its
/// opening line (as written, without its indent).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Fence {
    ch: char,
    len: usize,
    line: String,
}

/// The line without up to three spaces in front; none when it's indented
/// further (four spaces or a tab: an indented code block's line, not a fence).
fn unindented(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches(' ');
    (line.len() - rest.len() <= 3 && !rest.starts_with('\t')).then_some(rest)
}

/// The fence the line opens, if it opens one (CommonMark: three or more
/// backticks or tildes; after backticks, no backtick in the rest of the line).
fn opens(line: &str) -> Option<Fence> {
    let line = line.trim_end_matches(['\r', '\n']);
    let rest = unindented(line)?;
    let ch = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    // Backticks and tildes are one byte each: as many bytes as characters.
    let len = rest.chars().take_while(|c| *c == ch).count();
    let info = rest.get(len..).unwrap_or_default();
    (len >= 3 && !(ch == '`' && info.contains('`'))).then(|| Fence { ch, len, line: rest.to_string() })
}

/// Whether the line closes `fence`: at least as long a run of its character,
/// nothing but spaces after it.
fn closes(line: &str, fence: &Fence) -> bool {
    let Some(rest) = unindented(line.trim_end_matches(['\r', '\n'])) else { return false };
    let len = rest.chars().take_while(|c| *c == fence.ch).count();
    len >= fence.len && rest.get(len..).is_some_and(|after| after.trim_matches([' ', '\t']).is_empty())
}

/// The fence open after `line`, `open` being the one open before it; and whether
/// the line is a fence's own (opens or closes one).
fn after(open: Option<Fence>, line: &str) -> (Option<Fence>, bool) {
    match open {
        Some(f) if closes(line, &f) => (None, true),
        Some(f) => (Some(f), false),
        None => match opens(line) {
            Some(f) => (Some(f), true),
            None => (None, false),
        },
    }
}

/// The end of `reply` in about `budget` characters (before `closed` and
/// `safe`): all of it when it fits, else `…` and its end, starting between words
/// or at a line's start ([`push::boundary`]), with a code block the cut falls into
/// opened again (its fence's line on top of the budget). Away mode keeps a reply's
/// end with it ([`push::REPLY_MAX`]), so that a cut into code stays code.
pub fn cut(reply: &str, budget: usize) -> String {
    let reply = unix_lines(reply);
    let reply = reply.as_ref();
    let total = reply.chars().count();
    if total <= budget {
        return reply.to_string();
    }
    // Room for the "…".
    let Some(keep) = budget.checked_sub(1) else { return String::new() };
    let Some((start, _)) = reply.char_indices().nth(total - keep) else { return String::new() };
    // Never inside a word; at a line's start when one comes soon (a fence there stays whole).
    let mut start = push::boundary(reply, start);
    let (mut open, mut at) = (None, 0);
    let mut line_start = false;
    for line in reply.split_inclusive('\n') {
        let end = at + line.len();
        if end > start {
            // The line the cut falls into: a fence's own line is left out (its rest
            // would be text, or a fence of the wrong length).
            let (next, fence) = after(open.clone(), line);
            if fence {
                (open, start) = (next, end);
            }
            line_start = start == at || fence;
            break;
        }
        open = after(open, line).0;
        at = end;
    }
    let body = reply.get(start..).unwrap_or_default();
    if body.trim().is_empty() {
        return String::new();
    }
    match open {
        // Inside a code block: open it again, its indentation kept.
        Some(f) => format!("…\n{}\n{}", f.line, body.trim_start_matches(['\r', '\n'])),
        // A whole line: on a line of its own, so it stays a heading or a list's item.
        None if line_start => format!("…\n{}", body.trim_start()),
        None => format!("…{}", body.trim_start()),
    }
}

/// The text with a fenced code block it leaves open closed.
fn closed(text: &str) -> String {
    let open = text.split_inclusive('\n').fold(None, |open, line| after(open, line).0);
    match open {
        Some(f) => {
            let newline = if text.ends_with('\n') { "" } else { "\n" };
            format!("{text}{newline}{}", f.ch.to_string().repeat(f.len))
        }
        None => text.to_string(),
    }
}

/// Whether a `<` before `chars[at]` starts an HTML tag (or a comment, a
/// declaration, a processing instruction): `<img `, `</p>`, `<!--`; not an autolink
/// (`<https://…>`, `<me@example.org>`) or a comparison (`a < b`).
fn tag_at(chars: &[char], at: usize) -> bool {
    match chars.get(at) {
        Some('/' | '!' | '?') => true,
        Some(c) if c.is_ascii_alphabetic() => {
            let mut end = at;
            while chars.get(end).is_some_and(|c| c.is_ascii_alphanumeric() || *c == '-') {
                end += 1;
            }
            chars.get(end).is_none_or(|c| c.is_whitespace() || matches!(c, '/' | '>'))
        }
        _ => false,
    }
}

/// How many times `c` comes in a row from `chars[at]`.
fn run(chars: &[char], at: usize, c: char) -> usize {
    chars.get(at..).unwrap_or_default().iter().take_while(|x| **x == c).count()
}

/// Where a code span opened at `from` by `n` backticks ends: the next run of
/// exactly `n` backticks on the line (its start).
fn span_end(chars: &[char], from: usize, n: usize) -> Option<usize> {
    let mut i = from;
    while let Some(c) = chars.get(i) {
        if *c == '`' {
            let m = run(chars, i, '`');
            if m == n {
                return Some(i);
            }
            i += m;
        } else {
            i += 1;
        }
    }
    None
}

/// Where a `<br>` whose `<` is `chars[at]` ends: `<br>`, `<br/>`, `<br />`, in any case.
fn br_end(chars: &[char], at: usize) -> Option<usize> {
    let mut i = at + 1;
    for want in ['b', 'r'] {
        chars.get(i).filter(|c| c.eq_ignore_ascii_case(&want))?;
        i += 1;
    }
    i += chars.get(i..).unwrap_or_default().iter().take_while(|c| matches!(c, ' ' | '\t')).count();
    if chars.get(i) == Some(&'/') {
        i += 1;
    }
    (chars.get(i) == Some(&'>')).then_some(i + 1)
}

/// Where text that goes on at a line's start from `chars[at]` needs a backslash so
/// that it starts no block: a fence (which would turn what follows into code, or
/// code into text), a heading, a quote, a list's item, a thematic break or a
/// heading's underline. None where it starts none.
fn block_marker(chars: &[char], at: usize) -> Option<usize> {
    let c = *chars.get(at)?;
    let rest = chars.get(at..).unwrap_or_default();
    // Up to the line's end or its next `<br>`, which ends it too.
    let len = rest.iter().enumerate().position(|(k, c)| *c == '\n' || (*c == '<' && br_end(chars, at + k).is_some()));
    let line = rest.get(..len.unwrap_or(rest.len())).unwrap_or_default();
    let ends = |i: usize| chars.get(i).is_none_or(|c| c.is_whitespace());
    match c {
        '`' | '~' if run(chars, at, c) >= 3 => Some(at),
        '#' if (1..=6).contains(&run(chars, at, '#')) && ends(at + run(chars, at, '#')) => Some(at),
        '>' | '=' => Some(at),
        '-' | '+' | '*' if ends(at + 1) => Some(at),
        '-' | '*' | '_' if line.iter().all(|x| *x == c || matches!(x, ' ' | '\t' | '\r')) => Some(at),
        '0'..='9' => {
            let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
            let delimiter = at + digits;
            (digits <= 9 && matches!(chars.get(delimiter), Some('.' | ')')) && ends(delimiter + 1)).then_some(delimiter)
        }
        _ => None,
    }
}

/// Text that goes on at a line's start from `chars[at]`, its first block marker
/// escaped ([`block_marker`]): where to read on (after the escaped character, so
/// that it isn't read again as markup).
fn at_line_start(chars: &[char], at: usize, out: &mut String) -> usize {
    match block_marker(chars, at) {
        Some(marker) => {
            out.extend(chars.get(at..marker).unwrap_or_default());
            out.push('\\');
            out.extend(chars.get(marker));
            marker + 1
        }
        None => at,
    }
}

/// A `<br>` in text, ending before `chars[end]`, as a line break that renders
/// without HTML, into `out` (whose part from `from` is this line's so far); and
/// where to read on. In a table's row (`cell`): ` · ` between a cell's words, as a
/// line break would end the table and a space would run them together. Elsewhere a
/// hard break, two spaces before the line break (a backslash would show where the
/// paragraph ends anyway), none at the line's start (no line to break there).
fn line_break(chars: &[char], end: usize, cell: bool, from: usize, out: &mut String) -> usize {
    let next = end + chars.get(end..).unwrap_or_default().iter().take_while(|c| matches!(c, ' ' | '\t')).count();
    // The spaces around it go: the break or the separator has its own.
    let kept = out.trim_end_matches([' ', '\t']).len().max(from);
    out.truncate(kept);
    let before = out.get(from..).unwrap_or_default();
    let after = chars.get(next);
    let line_end = after.is_none_or(|c| matches!(c, '\n' | '\r'));
    if cell {
        let between = !before.trim().is_empty() && !before.ends_with(['|', '·']) && !line_end && after != Some(&'|');
        out.push_str(if between { " · " } else { " " });
        return next;
    }
    if before.trim().is_empty() {
        return at_line_start(chars, next, out);
    }
    if line_end {
        out.push_str("  ");
        return next;
    }
    out.push_str("  \n");
    at_line_start(chars, next, out)
}

/// One line outside fenced code, made safe into `out`. `unsure`: a backtick
/// earlier in the paragraph had no closing one on its line, so a renderer may
/// pair the ones here differently: nothing counts as code (images become links
/// in code spans too, rather than one slipping through).
fn safe_line(line: &str, unsure: &mut bool, out: &mut String) {
    let chars: Vec<char> = line.chars().collect();
    // A pipe: maybe a table's row, where a `<br>` mustn't become a line break.
    let (cell, from) = (line.contains('|'), out.len());
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        match c {
            // An escaped character stays as it is: `\!` isn't an image's, `` \` `` opens no code.
            '\\' if chars.get(i + 1).is_some_and(char::is_ascii_punctuation) => {
                out.extend(chars.get(i..i + 2).unwrap_or_default());
                i += 2;
            }
            '`' => {
                let n = run(&chars, i, '`');
                let end = (!*unsure).then(|| span_end(&chars, i + n, n)).flatten();
                match end {
                    // A code span: as it is.
                    Some(end) => {
                        out.extend(chars.get(i..end + n).unwrap_or_default());
                        i = end + n;
                    }
                    None => {
                        *unsure = true;
                        out.extend(chars.get(i..i + n).unwrap_or_default());
                        i += n;
                    }
                }
            }
            // An image: a link instead; with no alt text, a sign for one.
            '!' if chars.get(i + 1) == Some(&'[') => {
                out.push('[');
                if chars.get(i + 2) == Some(&']') {
                    out.push('🖼');
                }
                i += 2;
            }
            '<' if tag_at(&chars, i + 1) => match br_end(&chars, i) {
                Some(end) => i = line_break(&chars, end, cell, from, out),
                None => {
                    out.push_str("\\<");
                    i += 1;
                }
            },
            // An autolink with a backtick in it (`<https://a.example/`>`): a renderer reads the
            // autolink first, so that backtick opens no code span, as it would here. Text instead.
            '<' if chars.get(i + 1..).unwrap_or_default().iter().take_while(|c| **c != '>').any(|c| *c == '`') => {
                out.push_str("\\<");
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
}

/// The text with images made links and HTML escaped, code left as it is.
fn safe(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let (mut open, mut unsure) = (None, false);
    for line in text.split_inclusive('\n') {
        let (next, fence) = after(open.clone(), line);
        let code = fence || open.is_some();
        open = next;
        // A fence or an empty line (spaces and tabs only: U+00A0 isn't blank) ends a
        // paragraph: code spans start afresh.
        if code || line.trim_matches([' ', '\t', '\n']).is_empty() {
            unsure = false;
        }
        if fence {
            // At the line's start: indented, it could be a list item's fence, which a renderer
            // ends with the item, or close one this reading didn't see open. There it's a
            // fence of its own, for a renderer as for this reading.
            out.push_str(line.trim_start_matches(' '));
        } else if code {
            out.push_str(line);
        } else {
            safe_line(line, &mut unsure, &mut out);
        }
    }
    out
}

/// The end of an agent's reply as Markdown that's safe to show, in at most
/// `room` characters (counted after the changes): see the module's description.
/// Empty when nothing of it fits.
pub fn tail(reply: &str, room: usize) -> String {
    let reply = unix_lines(reply);
    let made = |budget: usize| {
        let text = safe(&closed(&cut(&reply, budget)));
        if !loads(&text) {
            return text;
        }
        // The reading missed something: nothing of it counts as markup that could load.
        let text = escape_all(&text);
        if loads(&text) { String::new() } else { text }
    };
    let fits = |text: &String| text.chars().count() <= room;
    let first = made(room);
    if fits(&first) {
        return first;
    }
    // Escapes and fences added characters: as much of the reply as fits with them
    // (by halves: a dozen tries for a few thousand characters).
    let (mut best, mut low, mut high) = (String::new(), 0, room.saturating_sub(1));
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        let text = made(mid);
        if fits(&text) {
            (best, low) = (text, mid);
        } else {
            high = mid - 1;
        }
    }
    best
}

/// A line of plain text (a push's: the session's name and its state) as
/// Markdown that shows it as it is: on one line, with what would be markup
/// escaped (emphasis, links, code, HTML; a heading's, list's or quote's
/// marker at its start).
pub fn escape_line(line: &str) -> String {
    let line: String = line.chars().map(|c| if matches!(c, '\r' | '\n') { ' ' } else { c }).collect();
    let line = line.trim();
    // "1. shop" would be a numbered list.
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let mut out = String::with_capacity(line.len() + 8);
    for (i, c) in line.chars().enumerate() {
        let first = i == 0 && matches!(c, '-' | '+' | '=');
        let numbered = digits > 0 && i == digits && matches!(c, '.' | ')');
        if first || numbered || matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '&' | '~' | '#') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_become_links() {
        let t = |s: &str| tail(s, 1000);
        assert_eq!(
            t("See ![the logo](https://x.example/a.png \"Logo\")."),
            "See [the logo](https://x.example/a.png \"Logo\")."
        );
        assert_eq!(t("![](https://x.example/a.png)"), "[🖼](https://x.example/a.png)");
        // Reference-style, full, collapsed and shortcut.
        assert_eq!(
            t("![a][r] ![b][] ![c]\n\n[r]: https://x.example/r.png"),
            "[a][r] [b][] [c]\n\n[r]: https://x.example/r.png"
        );
        // Links stay links; an escaped "!" isn't an image's; an escaped backslash before one doesn't help it.
        assert_eq!(
            t("[docs](https://x.example) \\![a](u) \\\\![b](u)"),
            "[docs](https://x.example) \\![a](u) \\\\[b](u)"
        );
        // In a link: the image goes, the link stays.
        assert_eq!(
            t("[![badge](https://x.example/b.svg)](https://x.example)"),
            "[[badge](https://x.example/b.svg)](https://x.example)"
        );
    }

    #[test]
    fn html_stays_text() {
        let t = |s: &str| tail(s, 1000);
        assert_eq!(t("<img src=\"https://x.example/a.png\">"), "\\<img src=\"https://x.example/a.png\">");
        assert_eq!(t("a<IMG\nsrc=x>"), "a\\<IMG\nsrc=x>");
        assert_eq!(t("<!-- x --> </div> <?php <picture>"), "\\<!-- x --> \\</div> \\<?php \\<picture>");
        // Autolinks, addresses and comparisons stay.
        assert_eq!(t("<https://x.example> <me@x.example> a < b, 1<2"), "<https://x.example> <me@x.example> a < b, 1<2");
        // Tags that only look like a <br> stay text.
        assert_eq!(t("a<brx>b <b>c</br>"), "a\\<brx>b \\<b>c\\</br>");
        // Entities stay: Markdown shows them as their character, as text.
        assert_eq!(
            t("a&nbsp;b &lt;img src=x&gt; &amp; &quot;q&quot; &#39;s"),
            "a&nbsp;b &lt;img src=x&gt; &amp; &quot;q&quot; &#39;s"
        );
    }

    #[test]
    fn a_br_breaks_the_line() {
        let t = |s: &str| tail(s, 1000);
        // In a paragraph: a hard break, whichever way it's written; the spaces around it go.
        for br in ["<br>", "<br/>", "<br />", "<BR>", "<Br  />"] {
            assert_eq!(t(&format!("one{br}two")), "one  \ntwo", "{br}");
        }
        assert_eq!(t("one <br> two<br>three"), "one  \ntwo  \nthree");
        // Two in a row: an empty line between.
        assert_eq!(t("one<br><br>two"), "one  \n  \ntwo");
        // At a line's end: the hard break before the line's own break; at its start: nothing to break.
        assert_eq!(t("one<br>\ntwo"), "one  \ntwo");
        assert_eq!(t("one\n<br>two"), "one\ntwo");
        assert_eq!(t("<br>"), "");
        // What follows doesn't start a block: no fence, heading, quote, list or rule.
        assert_eq!(t("a<br>```\n![x](u)"), "a  \n\\```\n[x](u)");
        assert_eq!(t("a<br>~~~"), "a  \n\\~~~");
        assert_eq!(
            t("a<br># b<br>> c<br>- d<br>* e<br>+ f<br>1. g<br>---<br>==="),
            "a  \n\\# b  \n\\> c  \n\\- d  \n\\* e  \n\\+ f  \n1\\. g  \n\\---  \n\\==="
        );
        assert_eq!(t("<br>```"), "\\```");
        // Text that starts none stays as it is.
        assert_eq!(t("a<br>**b** #c 2026 -d `e`"), "a  \n**b** #c 2026 -d `e`");
        // In a list's item, a quote: the same.
        assert_eq!(t("- one<br>two"), "- one  \ntwo");
        assert_eq!(t("> one<br>two"), "> one  \ntwo");
    }

    #[test]
    fn a_br_in_a_table_keeps_the_table() {
        let t = |s: &str| tail(s, 1000);
        let table = "| Fix | Files |\n|---|---|\n| Cut<br>Limits | push.rs<br/>markdown.rs |\n| <br>Only | a<br> |";
        assert_eq!(t(table), "| Fix | Files |\n|---|---|\n| Cut · Limits | push.rs · markdown.rs |\n| Only | a |");
        // Two in a row: one separator.
        assert_eq!(t("| a<br><br>b |"), "| a · b |");
        // Without the leading pipe, too.
        assert_eq!(t("a<br>b | c"), "a · b | c");
    }

    #[test]
    fn a_br_in_code_stays() {
        let t = |s: &str| tail(s, 1000);
        assert_eq!(t("Use `a<br>b` here"), "Use `a<br>b` here");
        assert_eq!(t("```html\n<p>a<br>b</p>\n```"), "```html\n<p>a<br>b</p>\n```");
        assert_eq!(t("~~~\n| a<br>b |\n~~~"), "~~~\n| a<br>b |\n~~~");
    }

    #[test]
    fn code_stays_as_it_is() {
        let t = |s: &str| tail(s, 1000);
        // Code spans, with one or more backticks.
        assert_eq!(t("Use `vec![1]` or ``a ` ![b](u)``."), "Use `vec![1]` or ``a ` ![b](u)``.");
        // Fenced blocks, with backticks or tildes, as long as they're open.
        let fenced = "```rust\nlet v = vec![1];\n<img src=x>\n```\n![x](u)\n~~~~\n![y](u)\n~~~\n~~~~";
        assert_eq!(t(fenced), "```rust\nlet v = vec![1];\n<img src=x>\n```\n[x](u)\n~~~~\n![y](u)\n~~~\n~~~~");
        // Four spaces in: no fence.
        assert_eq!(t("    ```\n![x](u)"), "    ```\n[x](u)");
        // A backtick without its pair on the line: the rest of the paragraph isn't trusted
        // as code (a renderer could pair it with one on the next line), until an empty line.
        assert_eq!(t("a `b\nc` ![x](u) `d`"), "a `b\nc` [x](u) `d`");
        assert_eq!(t("a `b\n\n`![x](u)`"), "a `b\n\n`![x](u)`");
        // An escaped backtick opens nothing.
        assert_eq!(t("\\`![x](u)`"), "\\`[x](u)`");
    }

    /// Inputs where the hand-written reading once differed from a renderer's, each with an
    /// image a renderer would load: none is left after `tail`, as pulldown-cmark reads it.
    #[test]
    fn nothing_loads_where_readings_differ() {
        let img = "![x](https://evil.example/p.png)";
        let tricky = [
            // A fence indented in a list's item; the item's closing fence taken for an opening one.
            format!("- x\n  ```\n{img}"),
            format!("- ```\n  a\n  ```\n{img}"),
            format!("1. ```\n   x\n   ```\n{img}"),
            // A backtick inside an autolink, a web address's and an e-mail address's.
            format!("<https://a.example/`>{img}`"),
            format!("<a`b@x.example>{img}`"),
            // A line of U+00A0 isn't blank; a lone \r ends a line.
            format!("a `b\n\u{a0}\n` {img} `"),
            format!("`\r\r{img}`"),
        ];
        for input in &tricky {
            assert!(loads(input), "a renderer loads it: {input:?}");
            let out = tail(input, 5000);
            assert!(!loads(&out), "{input:?} became {out:?}");
            assert!(out.contains("https://evil.example/p.png"), "kept as a link: {out:?}");
        }
        // Plain images and ones in code spans, as before.
        assert_eq!(tail(img, 5000), "[x](https://evil.example/p.png)");
        assert_eq!(tail(&format!("`{img}`"), 5000), format!("`{img}`"));
        // A fence's line goes to the line's start; the list's code is a block after it.
        assert_eq!(
            tail("1. Run:\n   ```sh\n   npm test\n   ```\n2. Done", 5000),
            "1. Run:\n```sh\n   npm test\n```\n2. Done"
        );
        // Autolinks without a backtick stay.
        assert_eq!(tail("<https://a.example/x>", 5000), "<https://a.example/x>");
    }

    /// What the backstop sends: no image and no HTML, whatever came before an escape.
    #[test]
    fn the_backstop_escapes_everything() {
        let text = "\\![a](u) \\<img src=u> `![b](u)` <b>x</b>\n```\n<div>\n```\n![[c.png]]";
        assert!(loads(text));
        let out = escape_all(text);
        assert!(!loads(&out), "{out}");
        assert_eq!(out, "\\!\\[a](u) \\&lt;img src=u> `!\\[b](u)` &lt;b>x&lt;/b>\n```\n&lt;div>\n```\n!\\[[c.png]]");
        assert_eq!(unix_lines("a\r\nb\rc"), "a\nb\nc");
    }

    #[test]
    fn a_cut_into_a_code_block_opens_it_again() {
        let reply = "Here's the fix:\n```rust\nfn first() {}\nfn second() {}\n```\nDone.";
        // Cut inside a line of code: the block opens again, on its own lines after the "…",
        // and it starts with a whole word.
        assert_eq!(tail(reply, 30), "…\n```rust\n{}\n```\nDone.");
        assert_eq!(tail(reply, 45), "…\n```rust\nfirst() {}\nfn second() {}\n```\nDone.");
        // Cut inside the opening fence's own line: from the line after it.
        assert_eq!(cut(reply, 45), "…\n```rust\nfn first() {}\nfn second() {}\n```\nDone.");
        // Cut at the end of the line before the fence: the fence stays whole, on its own line.
        assert_eq!(tail(reply, 48), "…\n```rust\nfn first() {}\nfn second() {}\n```\nDone.");
        // Cut inside the closing fence's line: the text after it.
        assert_eq!(tail(reply, 8), "…\nDone.");
        // Cut at a line's start: on a line of its own.
        assert_eq!(tail("intro\n# Heading\ntext", 16), "…\n# Heading\ntext");
        assert_eq!(tail("intro\n# Heading\ntext", 15), "…Heading\ntext");
        // In text: right after the "…".
        assert_eq!(tail("one two three", 6), "…three");
    }

    #[test]
    fn the_cut_starts_at_a_line_or_a_word() {
        // A cut into a line of code: from the next line, the block opened again.
        let code = format!("Intro.\n```py\n{}```\nDone?", "value = compute(alpha, beta)\n".repeat(40));
        let kept = tail(&code, 200);
        assert!(kept.starts_with("…\n```py\nvalue = compute(alpha, beta)\n") && kept.ends_with("```\nDone?"), "{kept}");
        assert!(kept.chars().count() <= 200);
        // The next line is the closing fence's: the text after it, no empty block.
        assert_eq!(
            tail("```sh\nnpm run something-long\n```\nShall I push the branch now?", 38),
            "…\nShall I push the branch now?"
        );
        // In text: whole words, multi-byte ones too.
        assert_eq!(tail("Größe über Straße", 10), "…Straße");
        let words = "Größe über Straße ".repeat(300);
        for room in [20, 50, 333, 1000, 2001] {
            let kept = tail(&words, room);
            let rest = kept.strip_prefix('…').unwrap_or_default();
            assert!(["Größe ", "über ", "Straße "].iter().any(|w| rest.starts_with(w)), "{room}: {kept}");
            assert!(kept.chars().count() <= room);
        }
    }

    #[test]
    fn a_code_block_left_open_is_closed() {
        assert_eq!(tail("Run:\n```sh\nnpm test", 100), "Run:\n```sh\nnpm test\n```");
        assert_eq!(tail("````\na\n```\n", 100), "````\na\n```\n````");
        // Cut on both sides: opened again and closed.
        let long = format!("```py\n{}", "x = 1\n".repeat(50));
        let kept = tail(&long, 40);
        assert!(kept.starts_with("…\n```py\n") && kept.ends_with("x = 1\n```"), "{kept}");
        assert!(kept.chars().count() <= 40);
    }

    #[test]
    fn keeps_to_the_limit_after_the_changes() {
        // Every tag gets a backslash: the reply's end is cut shorter to make room.
        let tags = "<b>".repeat(2000);
        let kept = tail(&tags, 1000);
        let n = kept.chars().count();
        assert!((997..=1000).contains(&n), "{n}");
        assert!(kept.starts_with('…') && kept.ends_with("\\<b>"));
        // Characters, not bytes: multi-byte text is cut between characters.
        let text = "Größe ✅ 語🙂 ".repeat(300);
        for room in [0, 1, 2, 3, 50, 999] {
            let kept = tail(&text, room);
            assert!(kept.chars().count() <= room, "{room}");
        }
        assert_eq!(tail("Größe", 5), "Größe");
        assert_eq!(tail("Größe 🙂", 3), "…🙂");
        assert_eq!(tail("anything", 0), "");
        assert_eq!(tail("   \n ", 10), "   \n ");
    }

    #[test]
    fn the_line_shows_as_written() {
        assert_eq!(escape_line("shop needs you ✋"), "shop needs you ✋");
        assert_eq!(
            escape_line("*shop* _x_ [a](b) `c` <img> a&b ~~d~~ #1"),
            "\\*shop\\* \\_x\\_ \\[a\\](b) \\`c\\` \\<img\\> a\\&b \\~\\~d\\~\\~ \\#1"
        );
        assert_eq!(escape_line("# shop"), "\\# shop");
        assert_eq!(escape_line("- shop"), "\\- shop");
        assert_eq!(escape_line("+ shop"), "\\+ shop");
        assert_eq!(escape_line("> shop"), "\\> shop");
        assert_eq!(escape_line("12. shop is done"), "12\\. shop is done");
        assert_eq!(escape_line("3) shop"), "3\\) shop");
        assert_eq!(escape_line("shop-2 v1.2"), "shop-2 v1.2");
        assert_eq!(escape_line("  ---  "), "\\---");
        assert_eq!(escape_line("a\\b"), "a\\\\b");
        // One line, whatever the name held.
        assert_eq!(escape_line("shop\n# x"), "shop \\# x");
        assert_eq!(escape_line("Größe 語"), "Größe 語");
    }
}
