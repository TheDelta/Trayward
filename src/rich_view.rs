//! Draws a Markdown document as the core reads it (`rich::Doc`): paragraphs and
//! headings with bold, italic, struck-through and monospace ranges, list items with
//! their bullets or numbers, code blocks on a background of their own, block quotes
//! with a bar on their left, tables in columns, rules. Lays out and draws in one
//! function ([`render`]), like the windows, from cached text layouts.
//!
//! Nothing in it can be clicked: a link is underlined text in the accent colour, its
//! address only shown (the window draws it on hover, see [`Link`]); an image is its alt
//! text, never loaded.

use crate::gfx::{self, Canvas, Gfx, NORMAL, Run, SEMIBOLD};
use crate::rich::{Doc, Kind, Marker, Span};
use crate::theme::{Color, Palette};
use windows::core::Result;

/// The text's size (DIPs).
pub const SIZE: f32 = 13.0;
/// Between blocks, and more above a heading.
const GAP: f32 = 6.0;
const HEADING_GAP: f32 = 4.0;
/// How far a list in a list, and a block quote, goes in.
const LIST_INDENT: f32 = 18.0;
const QUOTE_INDENT: f32 = 12.0;
/// Deeper lists and quotes go no further in: the text keeps its room.
const DEPTH_MAX: u16 = 4;
/// A code block's text: its size, and its distance from the block's edge.
const CODE_SIZE: f32 = 12.0;
const CODE_PAD: f32 = 8.0;
/// A table's text, the room around it in a cell, and a column's widest before it wraps.
const CELL_SIZE: f32 = 12.5;
const CELL_PAD: f32 = 6.0;
const CELL_MAX: f32 = 260.0;
/// The narrowest a column gets.
const CELL_MIN: f32 = 8.0;

/// Where a link's text is drawn (a rectangle per line it's on), and its address.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub url: String,
}

impl Link {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Spans as one text: its styled runs, and the ranges drawn differently (in UTF-16
/// code units, as DirectWrite counts).
#[derive(Default)]
struct Styled {
    text: String,
    runs: Vec<Run>,
    links: Vec<(u32, u32, String)>,
    images: Vec<(u32, u32)>,
    code: Vec<(u32, u32)>,
}

fn styled(spans: &[Span]) -> Styled {
    let mut s = Styled::default();
    let mut at = 0u32;
    for span in spans {
        let len = u32::try_from(span.text.encode_utf16().count()).unwrap_or(u32::MAX);
        s.text.push_str(&span.text);
        let st = span.style;
        let link = span.link.is_some();
        if st.strong || st.emphasis || st.strike || st.code || st.image || link {
            s.runs.push(Run {
                start: at,
                len,
                bold: st.strong,
                italic: st.emphasis || st.image,
                strike: st.strike,
                underline: link,
                mono: st.code,
            });
        }
        if let Some(url) = &span.link {
            s.links.push((at, len, url.clone()));
        }
        if st.image {
            s.images.push((at, len));
        }
        if st.code {
            s.code.push((at, len));
        }
        at = at.saturating_add(len);
    }
    s
}

/// What blocks are drawn with.
struct Ctx<'a, 'c> {
    g: &'a Gfx,
    c: Option<&'a Canvas<'c>>,
    pal: &'a Palette,
    links: Option<&'a mut Vec<Link>>,
}

impl Ctx<'_, '_> {
    /// A paragraph, heading or list item's text at (x, y), `w` wide, in a font of `size`
    /// (semibold or not); its height.
    fn spans(&mut self, spans: &[Span], (size, bold): (f32, bool), x: f32, y: f32, w: f32, ink: Color) -> Result<f32> {
        let s = styled(spans);
        let weight = if bold { SEMIBOLD } else { NORMAL };
        let t = self.g.rich(&s.text, size, weight, false, &s.runs, w)?;
        if let Some(links) = self.links.as_deref_mut() {
            for (start, len, url) in &s.links {
                for (rx, ry, rw, rh) in t.ranges(*start, *len) {
                    links.push(Link { x: x + rx, y: y + ry, w: rw, h: rh, url: url.clone() });
                }
            }
        }
        if let Some(c) = self.c {
            // Inline code on a light background of its own.
            for &(start, len) in &s.code {
                for (rx, ry, rw, rh) in t.ranges(start, len) {
                    c.fill_round_rect(x + rx - 2.0, y + ry, rw + 4.0, rh, 3.0, self.pal.wash(self.pal.text, 0.08));
                }
            }
            let mut colored: Vec<(u32, u32, Color)> =
                s.links.iter().map(|(start, len, _)| (*start, *len, self.pal.accent)).collect();
            colored.extend(s.images.iter().map(|&(start, len)| (start, len, self.pal.text_dim)));
            c.text_colored(&t, x, y, ink, &colored);
        }
        Ok(t.height)
    }

    /// A list item's marker at (x, y) (a bullet by how deep its list is): its width.
    fn marker(&self, marker: Marker, depth: u16, x: f32, y: f32, ink: Color) -> Result<f32> {
        let t = match marker {
            Marker::Bullet => {
                let bullet = match depth % 3 {
                    1 => "•",
                    2 => "◦",
                    _ => "▪",
                };
                self.g.text(bullet, SIZE, NORMAL, None)?
            }
            Marker::Number(n) => self.g.text(&format!("{n}."), SIZE, NORMAL, None)?,
            // Windows' icon font: a box, ticked or not.
            Marker::Task(done) => self.g.glyph(if done { '\u{E73A}' } else { '\u{E739}' }, 12.0)?,
        };
        if let Some(c) = self.c {
            let dy = if matches!(marker, Marker::Task(_)) { 3.0 } else { 0.0 };
            c.text(&t, x, y + dy, if matches!(marker, Marker::Number(_)) { ink } else { self.pal.text_dim });
        }
        Ok(t.width)
    }

    /// A code block: its language above its lines, monospace, wrapped where a line is
    /// longer than the room (nothing is cut off).
    fn code(&self, lang: &str, text: &str, x: f32, y: f32, w: f32, ink: Color) -> Result<f32> {
        let inner = (w - 2.0 * CODE_PAD).max(20.0);
        let label = (!lang.is_empty()).then(|| self.g.text(lang, 10.5, NORMAL, Some(inner))).transpose()?;
        let t = self.g.rich(text, CODE_SIZE, NORMAL, true, &[], inner)?;
        let label_h = label.as_ref().map_or(0.0, |l| l.height + 2.0);
        let h = 6.0 + label_h + t.height + 6.0;
        if let Some(c) = self.c {
            c.fill_round_rect(x, y, w, h, 6.0, self.pal.wash(self.pal.text, 0.06));
            c.stroke_round_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 6.0, 1.0, self.pal.divider);
            if let Some(l) = &label {
                c.text(l, x + CODE_PAD, y + 6.0, self.pal.text_dim);
            }
            c.text(&t, x + CODE_PAD, y + 6.0 + label_h, ink);
        }
        Ok(h)
    }

    /// A table: its columns as wide as their widest cell (up to [`CELL_MAX`]), narrower
    /// in proportion where they don't fit; a cell's text wraps in its column.
    fn table(&self, rows: &[Vec<String>], x: f32, y: f32, w: f32, ink: Color) -> Result<f32> {
        let all = rows.iter().map(Vec::len).max().unwrap_or(0);
        if all == 0 {
            return Ok(0.0);
        }
        // With more columns than there's room for: those that fit, then "…" for the rest.
        let cols = all.min(((w / (CELL_MIN + 2.0 * CELL_PAD)) as usize).max(1));
        let cell = |row: &[String], j: usize| -> String {
            if all > cols && j + 1 == cols { "…".into() } else { row.get(j).cloned().unwrap_or_default() }
        };
        let weight = |row: usize| if row == 0 { SEMIBOLD } else { NORMAL };
        let mut widths = vec![CELL_MIN; cols];
        for (r, row) in rows.iter().enumerate() {
            for (j, width) in widths.iter_mut().enumerate() {
                *width = width.max(self.g.text(&cell(row, j), CELL_SIZE, weight(r), None)?.width.min(CELL_MAX));
            }
        }
        let room = (w - cols as f32 * 2.0 * CELL_PAD).max(cols as f32 * CELL_MIN);
        let total: f32 = widths.iter().sum();
        if total > room {
            // Each keeps the least; what's over is shared in proportion, and fills the room exactly.
            let least = cols as f32 * CELL_MIN;
            let share = ((room - least) / (total - least)).max(0.0);
            widths.iter_mut().for_each(|width| *width = CELL_MIN + (*width - CELL_MIN) * share);
        }
        let table_w = widths.iter().sum::<f32>() + cols as f32 * 2.0 * CELL_PAD;
        let mut row_y = y;
        for (r, row) in rows.iter().enumerate() {
            let mut cells = Vec::with_capacity(cols);
            for (j, width) in widths.iter().enumerate() {
                cells.push(self.g.wrapped(&cell(row, j), CELL_SIZE, weight(r), *width)?);
            }
            let row_h = cells.iter().map(|t| t.height).fold(0.0, f32::max) + 8.0;
            if let Some(c) = self.c {
                if r == 0 {
                    c.fill_rect(x, row_y, table_w, row_h, self.pal.wash(self.pal.text, 0.05));
                } else {
                    c.fill_rect(x, row_y, table_w, 1.0, self.pal.divider);
                }
                let mut cx = x;
                for (t, width) in cells.iter().zip(&widths) {
                    c.text(t, cx + CELL_PAD, row_y + 4.0, ink);
                    cx += width + 2.0 * CELL_PAD;
                }
            }
            row_y += row_h;
        }
        if let Some(c) = self.c {
            let mut cx = x;
            for width in widths.iter().take(cols - 1) {
                cx += width + 2.0 * CELL_PAD;
                c.fill_rect(cx, y, 1.0, row_y - y, self.pal.divider);
            }
            c.stroke_round_rect(x + 0.5, y + 0.5, table_w - 1.0, row_y - y - 1.0, 4.0, 1.0, self.pal.divider);
        }
        Ok(row_y - y)
    }
}

fn heading_size(level: u8) -> f32 {
    match level {
        1 => 17.0,
        2 => 15.5,
        3 => 14.0,
        _ => SIZE,
    }
}

/// Lays out (and with a canvas draws) `doc` with its top-left corner at (x, y), `width`
/// wide, its text in `ink` (a block quote's dimmer); returns its height. Where its links
/// are goes to `links`, when given.
#[allow(clippy::too_many_arguments, reason = "where and how wide, like the canvas's own calls, plus the links")]
pub fn render(
    c: Option<&Canvas>,
    pal: &Palette,
    doc: &Doc,
    x: f32,
    y: f32,
    width: f32,
    ink: Color,
    links: Option<&mut Vec<Link>>,
) -> Result<f32> {
    let g = gfx::get()?;
    let mut ctx = Ctx { g: &g, c, pal, links };
    let mut cy = y;
    let mut prev_quote = 0u16;
    for (i, b) in doc.blocks.iter().enumerate() {
        if i > 0 {
            cy += GAP + if matches!(b.kind, Kind::Heading(..)) { HEADING_GAP } else { 0.0 };
        }
        let quote = b.quote.min(DEPTH_MAX);
        let indent = b.indent.min(DEPTH_MAX);
        let qx = x + f32::from(quote) * QUOTE_INDENT;
        let bx = qx + f32::from(indent) * LIST_INDENT;
        let bw = (x + width - bx).max(40.0);
        let ink = if quote > 0 { pal.text_dim } else { ink };
        let h = match &b.kind {
            Kind::Text(spans) => ctx.spans(spans, (SIZE, false), bx, cy, bw, ink)?,
            Kind::Heading(level, spans) => ctx.spans(spans, (heading_size(*level), true), bx, cy, bw, ink)?,
            Kind::Item(marker, spans) => {
                // The marker in the room the list goes in by; a wide number pushes its text on.
                let mx = bx - LIST_INDENT;
                let mw = ctx.marker(*marker, b.indent, mx, cy, ink)?;
                let tx = mx + LIST_INDENT.max(mw + 5.0);
                ctx.spans(spans, (SIZE, false), tx, cy, (x + width - tx).max(40.0), ink)?
            }
            Kind::Code { lang, text } => ctx.code(lang, text, bx, cy, bw, ink)?,
            Kind::Table(rows) => ctx.table(rows, bx, cy, bw, ink)?,
            Kind::Rule => {
                if let Some(c) = c {
                    c.fill_rect(bx, cy + 4.0, bw, 1.0, pal.divider);
                }
                9.0
            }
        };
        // Each quote it's in: a bar on the left, joined to the one above it.
        if let Some(c) = c {
            for q in 0..quote {
                let top = if i > 0 && prev_quote > q { cy - GAP } else { cy };
                c.fill_round_rect(x + f32::from(q) * QUOTE_INDENT, top, 3.0, cy + h - top, 1.5, pal.text_dim);
            }
        }
        prev_quote = quote;
        cy += h;
    }
    Ok(cy - y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich;
    use crate::theme;

    const EVERYTHING: &str = "# Plan\n\nSome **bold**, *italic*, ~~gone~~ and `code`, a [link](https://example.com/docs) and ![a chart](https://x.example/c.png).\n\n## Steps\n\n1. First\n2. Second\n   - nested\n     - deeper\n       - deepest\n         - beyond\n- [x] done\n- [ ] open\n\n> A quote\n> > deeper\n\n```rust\nfn main() { println!(\"a very long line that has to wrap somewhere in a narrow window\"); }\n```\n\n| File | Lines | Note |\n|---|--:|---|\n| `a.rs` | 12 | a long note that wraps in a narrow column |\n| b.rs |\n\n---\n\n<div>html</div>\n";

    /// Every kind of block, in light and dark, wide and narrow: drawn, as high as laid
    /// out, within its width; the links found where they're drawn.
    #[test]
    fn draws_every_kind_of_block() {
        let doc = rich::parse(EVERYTHING);
        for pal in [theme::LIGHT, theme::DARK] {
            for width in [520.0, 140.0] {
                let mut links = Vec::new();
                let h = render(None, &pal, &doc, 10.0, 20.0, width, pal.text, Some(&mut links)).unwrap();
                assert!(h > 300.0, "{h}");
                assert!(!links.is_empty() && links.iter().all(|l| l.url == "https://example.com/docs"));
                assert!(links.iter().all(|l| l.x >= 10.0 && l.x + l.w <= 10.0 + width + 0.5 && l.y >= 20.0));
                let mut drawn = None;
                let px = gfx::testing::offscreen(width as i32 + 20, h as i32 + 40, 96.0, |c| {
                    drawn = render(Some(c), &pal, &doc, 10.0, 20.0, width, pal.text, None).ok();
                })
                .unwrap();
                assert!(gfx::testing::drew(&px));
                assert_eq!(drawn, Some(h), "drawn as high as laid out");
            }
        }
        // Nothing: no height.
        assert_eq!(render(None, &theme::DARK, &Doc::default(), 0.0, 0.0, 300.0, theme::DARK.text, None).unwrap(), 0.0);
        // Narrower: taller.
        let wide = render(None, &theme::DARK, &doc, 0.0, 0.0, 520.0, theme::DARK.text, None).unwrap();
        let narrow = render(None, &theme::DARK, &doc, 0.0, 0.0, 140.0, theme::DARK.text, None).unwrap();
        assert!(narrow > wide);
    }

    /// More columns than there's room for: those that fit, and nothing past the entry's edge.
    #[test]
    fn a_table_with_many_columns_stays_in_its_entry() {
        let row = |cell: &str| format!("|{}\n", format!(" {cell} |").repeat(40));
        let doc = rich::parse(&(row("name") + &row("---") + &row("value")));
        let (x, w, room) = (10, 200, 300);
        let mut h = 0.0;
        let px = gfx::testing::offscreen(room, 400, 96.0, |c| {
            h = render(Some(c), &theme::DARK, &doc, x as f32, 0.0, w as f32, theme::DARK.text, None).unwrap();
        })
        .unwrap();
        assert!(h > 0.0 && gfx::testing::drew(&px));
        let past = |p: usize| (p % room as usize) > (x + w) as usize;
        let outside: Vec<usize> = px
            .chunks_exact(4)
            .enumerate()
            .filter(|(p, c)| past(*p) && gfx::testing::drew(c))
            .map(|(p, _)| p % room as usize)
            .collect();
        assert_eq!(outside, Vec::<usize>::new());
    }

    #[test]
    fn styles_each_span() {
        let doc = rich::parse("a **b** *c* ~~d~~ `e` [f](u) ![g](i) ä😀");
        let s = styled(doc.blocks[0].kind.spans());
        assert_eq!(s.text, "a b c d e f g ä😀");
        let at = |t: &str| s.text.split_once(t).unwrap().0.encode_utf16().count() as u32;
        let run = |t: &str| s.runs.iter().find(|r| r.start == at(t)).copied().unwrap();
        assert!(run("b").bold && run("c").italic && run("d").strike && run("e").mono);
        assert!(run("f").underline && run("g").italic);
        assert_eq!(s.links, [(at("f"), 1, "u".to_string())]);
        assert_eq!((s.images.clone(), s.code.clone()), (vec![(at("g"), 1)], vec![(at("e"), 1)]));
        // UTF-16: the emoji counts two.
        assert_eq!(s.text.encode_utf16().count(), 17);
    }
}
