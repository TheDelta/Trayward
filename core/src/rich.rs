//! Markdown as the live view shows it: a prompt's or a reply's text read into a small
//! document ([`Doc`]) of blocks (paragraphs, headings, list items, code blocks, block
//! quotes, tables, rules) and the styled spans of their text, for a window to draw.
//! [`pulldown_cmark`] reads the Markdown (CommonMark, with GitHub's tables,
//! strikethrough and task lists).
//!
//! What it shows must load nothing and open nothing:
//!
//! - **Images** are their alt text (or "\[image\]"), never fetched: an image's address
//!   could carry what a prompt injection wanted out.
//! - **HTML**, as a block or inline, is text, shown as it was written.
//! - **Links** are their text, marked as links; the address is kept, to show on
//!   hover and to screen readers, never opened.
//!
//! The work is bounded: the text is cut to [`PARSE_MAX`] characters first (as long as the
//! feed keeps an entry), and the parser never fails: whatever it's given,
//! cut-off or malformed, comes out as some document. Each span of a link carries its
//! address, so a long address over many short spans (`[a*b*c*…](…)`) would make a
//! document far larger than its text: an address is cut to [`LINK_MAX`] characters, and
//! once the spans' addresses add up to [`LINKS_MAX`] bytes, further spans are text only.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// Most characters read of a text: more is left out.
pub const PARSE_MAX: usize = crate::live::TEXT_MAX;

/// Most characters kept of a link's address: more is cut, with a "…".
pub const LINK_MAX: usize = 2_000;

/// Most bytes of addresses the spans of one document carry, added up: past it, a link's
/// spans are text only.
pub const LINKS_MAX: usize = 16_000;

/// How a piece of text looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub strong: bool,
    pub emphasis: bool,
    pub strike: bool,
    /// Inline code: a monospace font.
    pub code: bool,
    /// An image's alt text (or "\[image\]"), in place of the image.
    pub image: bool,
}

/// A piece of text in one style.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: Style,
    /// The address of the link it's in: to show, never to open.
    pub link: Option<String>,
}

/// How a list item is marked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    Bullet,
    /// Its number in an ordered list.
    Number(u64),
    /// A task: done or not.
    Task(bool),
}

/// What a block is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A paragraph (and an HTML block, as text).
    Text(Vec<Span>),
    /// A heading: its level (1 to 6) and text.
    Heading(u8, Vec<Span>),
    /// A list item's first paragraph, with its marker (more paragraphs of it are [`Kind::Text`]).
    Item(Marker, Vec<Span>),
    /// A code block: its language (the first word of its fence's info, "" for none) and its lines.
    Code { lang: String, text: String },
    /// A table's rows, its head first, each a row of cells as plain text.
    Table(Vec<Vec<String>>),
    /// A thematic break (`---`).
    Rule,
}

/// One block, and where it is: how deep in lists, and in how many block quotes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: Kind,
    /// Lists it's in: 0 outside any, 1 in a list's item, 2 in a list inside that…
    pub indent: u16,
    pub quote: u16,
}

/// A text read as Markdown: its blocks in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Doc {
    pub blocks: Vec<Block>,
}

/// A list being read: the next item's number (none for bullets), and the marker of
/// its item whose first text hasn't come yet.
struct List {
    next: Option<u64>,
    pending: Option<Marker>,
}

/// Reads the events into blocks.
#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    /// The spans of the block being read.
    spans: Vec<Span>,
    lists: Vec<List>,
    quote: u16,
    /// Styles open: counts, as they nest (`***a***`).
    strong: u16,
    emphasis: u16,
    strike: u16,
    links: Vec<String>,
    /// The bytes of addresses the spans carry so far (see [`LINKS_MAX`]).
    link_bytes: usize,
    /// Inside an image: its alt text so far.
    image: Option<String>,
    heading: Option<u8>,
    /// Inside a code block: its language and text.
    code: Option<(String, String)>,
    /// Inside a table: its rows, and the cell being read.
    table: Option<Vec<Vec<String>>>,
    cell: Option<String>,
}

impl Builder {
    fn style(&self) -> Style {
        Style {
            strong: self.strong > 0,
            emphasis: self.emphasis > 0,
            strike: self.strike > 0,
            code: false,
            image: false,
        }
    }

    fn indent(&self) -> u16 {
        u16::try_from(self.lists.len()).unwrap_or(u16::MAX)
    }

    /// Adds text in `style` to what's being read: an image's alt text, a table's cell,
    /// a code block, or the block's spans (joined to the last one when it looks the same).
    fn text(&mut self, text: &str, style: Style) {
        if let Some(alt) = &mut self.image {
            alt.push_str(text);
            return;
        }
        if let Some(cell) = &mut self.cell {
            cell.push_str(text);
            return;
        }
        if let Some((_, code)) = &mut self.code {
            code.push_str(text);
            return;
        }
        if text.is_empty() {
            return;
        }
        let link = self.links.last();
        match self.spans.last_mut() {
            Some(last) if last.style == style && last.link.as_ref() == link => last.text.push_str(text),
            _ => {
                // A new span: its address counts, and past the budget it's left out.
                let link = link.filter(|l| self.link_bytes + l.len() <= LINKS_MAX).cloned();
                self.link_bytes += link.as_ref().map_or(0, String::len);
                self.spans.push(Span { text: text.to_string(), style, link });
            }
        }
    }

    /// Ends the block being read: its spans become a heading, a list item (when its
    /// list's item has no text yet) or a paragraph. Space at its ends is left out.
    fn flush(&mut self) {
        let mut spans = std::mem::take(&mut self.spans);
        if let Some(first) = spans.first_mut() {
            first.text = first.text.trim_start().to_string();
        }
        if let Some(last) = spans.last_mut() {
            last.text = last.text.trim_end().to_string();
        }
        spans.retain(|s| !s.text.is_empty());
        if spans.is_empty() {
            return;
        }
        let kind = match (self.heading, self.lists.last_mut().and_then(|l| l.pending.take())) {
            (Some(level), _) => Kind::Heading(level, spans),
            (None, Some(marker)) => Kind::Item(marker, spans),
            (None, None) => Kind::Text(spans),
        };
        self.push(kind);
    }

    fn push(&mut self, kind: Kind) {
        let (indent, quote) = (self.indent(), self.quote);
        self.blocks.push(Block { kind, indent, quote });
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Emphasis => self.emphasis += 1,
            Tag::Strong => self.strong += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link { dest_url, .. } => self.links.push(match dest_url.char_indices().nth(LINK_MAX) {
                Some((end, _)) => format!("{}…", dest_url.get(..end).unwrap_or_default()),
                None => dest_url.to_string(),
            }),
            Tag::Image { .. } => self.image = Some(self.image.take().unwrap_or_default()),
            // Other inline tags (sub- and superscript aren't switched on): their text as it is.
            Tag::Superscript | Tag::Subscript => {}
            Tag::Heading { level, .. } => {
                self.flush();
                self.heading = Some(heading_level(level));
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or_default().to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((lang, String::new()));
            }
            Tag::List(first) => {
                self.flush();
                self.lists.push(List { next: first, pending: None });
            }
            Tag::Item => {
                self.flush();
                if let Some(list) = self.lists.last_mut() {
                    list.pending = Some(match list.next {
                        Some(n) => Marker::Number(n),
                        None => Marker::Bullet,
                    });
                    list.next = list.next.map(|n| n.saturating_add(1));
                }
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quote = self.quote.saturating_add(1);
            }
            Tag::Table(_) => {
                self.flush();
                self.table = Some(Vec::new());
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(rows) = &mut self.table {
                    rows.push(Vec::new());
                }
            }
            Tag::TableCell => self.cell = Some(String::new()),
            // Paragraphs, HTML blocks and what else holds blocks: a new block starts.
            _ => self.flush(),
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Emphasis => self.emphasis = self.emphasis.saturating_sub(1),
            TagEnd::Strong => self.strong = self.strong.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link => {
                self.links.pop();
            }
            TagEnd::Image => {
                let alt = self.image.take().unwrap_or_default();
                let alt = alt.trim();
                let alt = if alt.is_empty() { crate::i18n::t("[image]") } else { alt };
                let style = Style { image: true, ..self.style() };
                self.text(alt, style);
            }
            TagEnd::Superscript | TagEnd::Subscript => {}
            TagEnd::Heading(_) => {
                self.flush();
                self.heading = None;
            }
            TagEnd::CodeBlock => {
                if let Some((lang, mut text)) = self.code.take() {
                    text.truncate(text.trim_end().len());
                    self.push(Kind::Code { lang, text });
                }
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Item => {
                self.flush();
                // An item without text of its own (`- ` alone, or a list in a list at once) shows no marker.
                if let Some(list) = self.lists.last_mut() {
                    list.pending = None;
                }
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote = self.quote.saturating_sub(1);
            }
            TagEnd::TableCell => {
                if let (Some(cell), Some(row)) = (self.cell.take(), self.table.as_mut().and_then(|t| t.last_mut())) {
                    row.push(cell.trim().to_string());
                }
            }
            TagEnd::Table => {
                if let Some(rows) = self.table.take().filter(|r| !r.is_empty()) {
                    self.push(Kind::Table(rows));
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {}
            _ => self.flush(),
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => self.text(&t, self.style()),
            Event::Code(t) => self.text(&t, Style { code: true, ..self.style() }),
            // HTML is text, shown as written: nothing of it is run or loaded.
            Event::Html(t) | Event::InlineHtml(t) => self.text(&t, self.style()),
            // Line breaks as written: what the user typed on lines of its own stays so.
            Event::SoftBreak | Event::HardBreak => self.text("\n", self.style()),
            Event::Rule => {
                self.flush();
                self.push(Kind::Rule);
            }
            Event::TaskListMarker(done) => {
                if let Some(list) = self.lists.last_mut() {
                    list.pending = Some(Marker::Task(done));
                }
            }
            // Footnotes and math aren't switched on: their text as it is.
            Event::FootnoteReference(t) | Event::InlineMath(t) | Event::DisplayMath(t) => {
                self.text(&t, self.style());
            }
        }
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// `text` as a document: at most its first [`PARSE_MAX`] characters.
pub fn parse(text: &str) -> Doc {
    let text = match text.char_indices().nth(PARSE_MAX) {
        Some((end, _)) => text.get(..end).unwrap_or(text),
        None => text,
    };
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut b = Builder::default();
    for event in Parser::new_ext(text, options) {
        b.event(event);
    }
    // What a cut-off text left open ends here.
    if let Some((lang, mut text)) = b.code.take() {
        text.truncate(text.trim_end().len());
        b.push(Kind::Code { lang, text });
    }
    b.flush();
    Doc { blocks: b.blocks }
}

impl Kind {
    /// The text spans of a paragraph, heading or item; none for the others.
    pub fn spans(&self) -> &[Span] {
        match self {
            Kind::Text(s) | Kind::Heading(_, s) | Kind::Item(_, s) => s,
            _ => &[],
        }
    }
}

impl Doc {
    /// Its text without the markup, for screen readers: a block per line, an ordered
    /// list's numbers kept, a table's cells by commas.
    pub fn plain(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        for b in &self.blocks {
            let joined = || b.kind.spans().iter().map(|s| s.text.as_str()).collect::<String>();
            lines.push(match &b.kind {
                Kind::Text(_) | Kind::Heading(..) | Kind::Item(Marker::Bullet, _) => joined(),
                Kind::Item(Marker::Number(n), _) => format!("{n}. {}", joined()),
                Kind::Item(Marker::Task(done), _) => format!("{} {}", if *done { "☑" } else { "☐" }, joined()),
                Kind::Code { text, .. } => text.clone(),
                Kind::Table(rows) => rows.iter().map(|r| r.join(", ")).collect::<Vec<_>>().join("\n"),
                Kind::Rule => continue,
            });
        }
        lines.join("\n")
    }

    /// The links' addresses, each once, in order.
    pub fn links(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for s in self.blocks.iter().flat_map(|b| b.kind.spans()) {
            if let Some(link) = s.link.as_deref().filter(|l| !l.is_empty() && !out.contains(l)) {
                out.push(link);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(text: &str) -> Span {
        Span { text: text.into(), ..Span::default() }
    }

    fn styled(text: &str, style: Style) -> Span {
        Span { text: text.into(), style, link: None }
    }

    fn block(kind: Kind) -> Block {
        Block { kind, indent: 0, quote: 0 }
    }

    fn kinds(text: &str) -> Vec<Kind> {
        parse(text).blocks.into_iter().map(|b| b.kind).collect()
    }

    #[test]
    fn reads_each_kind_of_block() {
        let doc = parse(
            "# Title\n\nSome text\non two lines.\n\n### Smaller\n\n```rust title\nfn main() {}\n```\n\n    indented\n\n---\n\n| a | b |\n|---|--:|\n| 1 | **2** |\n| x |\n",
        );
        assert_eq!(
            doc.blocks,
            [
                block(Kind::Heading(1, vec![span("Title")])),
                block(Kind::Text(vec![span("Some text\non two lines.")])),
                block(Kind::Heading(3, vec![span("Smaller")])),
                block(Kind::Code { lang: "rust".into(), text: "fn main() {}".into() }),
                block(Kind::Code { lang: String::new(), text: "indented".into() }),
                block(Kind::Rule),
                block(Kind::Table(vec![
                    vec!["a".into(), "b".into()],
                    vec!["1".into(), "2".into()],
                    vec!["x".into(), String::new()]
                ])),
            ]
        );
        assert_eq!(doc.plain(), "Title\nSome text\non two lines.\nSmaller\nfn main() {}\nindented\na, b\n1, 2\nx, ");
    }

    #[test]
    fn reads_each_kind_of_span() {
        let strong = Style { strong: true, ..Style::default() };
        let both = Style { strong: true, emphasis: true, ..Style::default() };
        assert_eq!(
            kinds("Plain **bold *both*** _it_ ~~gone~~ `x < 1` end  \nnext"),
            [Kind::Text(vec![
                span("Plain "),
                styled("bold ", strong),
                styled("both", both),
                span(" "),
                styled("it", Style { emphasis: true, ..Style::default() }),
                span(" "),
                styled("gone", Style { strike: true, ..Style::default() }),
                span(" "),
                styled("x < 1", Style { code: true, ..Style::default() }),
                span(" end\nnext"),
            ])]
        );
    }

    /// Links keep their address, to show; images are their alt text, never loaded.
    /// A long address over many short spans doesn't multiply: each address is cut, and the
    /// spans' addresses add up to a budget, past which they're text.
    #[test]
    fn a_links_address_is_bounded() {
        let address = format!("https://x.example/{}", "a".repeat(10_000));
        let words: String = (0..2_500).map(|i| if i % 2 == 0 { "a*b*" } else { "c" }).collect();
        let doc = parse(&format!("[{words}]({address})"));
        let spans: Vec<&Span> = doc.blocks.iter().flat_map(|b| b.kind.spans()).collect();
        assert!(spans.len() > 1_000, "{}", spans.len());
        let bytes: usize = spans.iter().filter_map(|s| s.link.as_ref()).map(String::len).sum();
        assert!(bytes <= LINKS_MAX, "{bytes}");
        let first = spans.first().and_then(|s| s.link.as_deref()).unwrap_or_default();
        assert_eq!(first.chars().count(), LINK_MAX + 1);
        assert!(first.ends_with('…') && first.starts_with("https://x.example/aaa"));
        // The text is all there.
        assert_eq!(doc.plain().matches('a').count(), 1_250);
        // Short links stay as they are.
        assert_eq!(parse("[a](https://x.example/b) [c](https://x.example/b)").links(), ["https://x.example/b"]);
    }

    #[test]
    fn links_are_text_and_images_their_alt_text() {
        crate::i18n::set(crate::i18n::Choice::English);
        let doc = parse(
            "See [the docs](https://example.com/a?b=1) and ![a chart](https://evil.example/x.png?leak=secret) ![](x.png) [![logo](l.png)](https://example.com/a?b=1) <https://auto.example>",
        );
        let spans = doc.blocks[0].kind.spans();
        let link = |t: &str| spans.iter().find(|s| s.text == t).and_then(|s| s.link.clone());
        assert_eq!(link("the docs").as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(link("https://auto.example").as_deref(), Some("https://auto.example"));
        let image = Style { image: true, ..Style::default() };
        assert!(spans.contains(&styled("a chart", image)));
        assert!(spans.contains(&styled("[image]", image)));
        assert_eq!(spans.iter().find(|s| s.text == "logo").map(|s| (s.style, s.link.is_some())), Some((image, true)));
        // No image address anywhere.
        assert!(!format!("{doc:?}").contains("evil.example"));
        assert_eq!(doc.links(), ["https://example.com/a?b=1", "https://auto.example"]);
        assert_eq!(doc.plain(), "See the docs and a chart [image] logo https://auto.example");
        // Its own word in German.
        crate::i18n::set(crate::i18n::Choice::German);
        assert!(parse("![](x.png)").plain().contains(crate::i18n::t("[image]")));
        assert_ne!(crate::i18n::t("[image]"), "[image]");
        crate::i18n::set(crate::i18n::Choice::English);
    }

    /// HTML is shown as written, a block or inline.
    #[test]
    fn html_is_text() {
        assert_eq!(
            kinds(
                "<div onclick=\"x()\">\n<img src=\"https://evil.example/x.png\">\n</div>\n\nA <b>bold</b> <script>alert(1)</script>"
            ),
            [
                Kind::Text(vec![span("<div onclick=\"x()\">\n<img src=\"https://evil.example/x.png\">\n</div>")]),
                Kind::Text(vec![span("A <b>bold</b> <script>alert(1)</script>")]),
            ]
        );
    }

    #[test]
    fn reads_lists_nested_and_in_quotes() {
        let doc = parse(
            "- one\n- two\n  1. first\n  2. second\n     more of it\n\n     its paragraph\n- [x] done\n- [ ] open\n\n> quoted\n> > deeper\n>\n> - in a list\n\n7. seven\n8. eight\n",
        );
        let items: Vec<(Kind, u16, u16)> = doc.blocks.iter().map(|b| (b.kind.clone(), b.indent, b.quote)).collect();
        assert_eq!(
            items,
            [
                (Kind::Item(Marker::Bullet, vec![span("one")]), 1, 0),
                (Kind::Item(Marker::Bullet, vec![span("two")]), 1, 0),
                (Kind::Item(Marker::Number(1), vec![span("first")]), 2, 0),
                (Kind::Item(Marker::Number(2), vec![span("second\nmore of it")]), 2, 0),
                (Kind::Text(vec![span("its paragraph")]), 2, 0),
                (Kind::Item(Marker::Task(true), vec![span("done")]), 1, 0),
                (Kind::Item(Marker::Task(false), vec![span("open")]), 1, 0),
                (Kind::Text(vec![span("quoted")]), 0, 1),
                (Kind::Text(vec![span("deeper")]), 0, 2),
                (Kind::Item(Marker::Bullet, vec![span("in a list")]), 1, 1),
                (Kind::Item(Marker::Number(7), vec![span("seven")]), 1, 0),
                (Kind::Item(Marker::Number(8), vec![span("eight")]), 1, 0),
            ]
        );
        assert!(doc.plain().contains("1. first\n2. second\nmore of it\n"));
        assert!(doc.plain().contains("☑ done\n☐ open"));
        // An item with nothing but a list: no marker of its own.
        assert_eq!(
            parse("- - a\n-\n").blocks,
            [Block { kind: Kind::Item(Marker::Bullet, vec![span("a")]), indent: 2, quote: 0 }]
        );
    }

    /// Cut off or malformed: some document, never a panic.
    #[test]
    fn takes_cut_and_malformed_markdown() {
        assert_eq!(kinds("```py\nprint(1)\n"), [Kind::Code { lang: "py".into(), text: "print(1)".into() }]);
        assert_eq!(kinds("**bold and"), [Kind::Text(vec![span("**bold and")])]);
        assert_eq!(kinds("[text](http://a.example"), [Kind::Text(vec![span("[text](http://a.example")])]);
        assert_eq!(kinds("| a | b |\n|---"), [Kind::Text(vec![span("| a | b |\n|---")])]);
        assert_eq!(kinds(""), []);
        assert_eq!(kinds("  \n\n "), []);
        for odd in [
            "> > > > > > > > > > > > > > > > > >",
            "- - - - - - - - -",
            "[x]: <",
            "`",
            "~~~",
            "<!--",
            "\u{0}*\u{FFFD}*",
            "1. ",
            "|-|\n|-|",
            "# ",
            "![",
            "***",
        ] {
            let _ = parse(odd).plain();
        }
        let deep = format!("{}text", "> ".repeat(3_000));
        let doc = parse(&deep);
        assert!(doc.blocks.iter().all(|b| usize::from(b.quote) <= PARSE_MAX));
        // A long text: only its first PARSE_MAX characters.
        let long = "ä".repeat(PARSE_MAX * 2);
        assert_eq!(parse(&long).plain().chars().count(), PARSE_MAX);
    }
}
