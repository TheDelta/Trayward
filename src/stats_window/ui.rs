//! The pieces every page is drawn with: cards, tiles, charts, rows and buttons,
//! and how numbers, times and paths are written.

use crate::gfx::{self, Canvas, NORMAL, SEMIBOLD};
use crate::hits::Kind;
use crate::i18n::{self, f, t};
use crate::stats::{self, Activity, DAY, Failure, HOUR, Turn};
use crate::theme::{Color, Palette};
use crate::timefmt;
use crate::transcripts::tokens;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use windows::core::Result;

use super::{A_MONDAY, Action, CHEVRON, Filter, GAP, Hit, NAV_W, Page, SEARCH, View, W, WIDTH, X0, view_h};

/// What kind of control an area that does `action` is, for screen readers (rows of a
/// list say so where they're laid out).
fn kind_of(action: &Action) -> Kind {
    match action {
        Action::Nav(_) => Kind::Tab,
        Action::Open(_) => Kind::Link,
        Action::Reveal(_) => Kind::Row,
        Action::Swap(_)
        | Action::SortSessions(_)
        | Action::SortFiles(_)
        | Action::SortProjects(_)
        | Action::SortWeeks(_)
        | Action::WeeksByReset(_)
        | Action::SortLimits(_)
        | Action::CallsOldestFirst(_) => Kind::Choice,
        Action::Hover => Kind::Info,
        Action::Go(_)
        | Action::Back
        | Action::Export
        | Action::ClearSearch
        | Action::Copy(_)
        | Action::Live(_)
        | Action::AllAgents(_) => Kind::Button,
    }
}

pub(super) struct Tip {
    x: f32,
    y: f32,
    title: String,
    lines: Vec<String>,
}

pub(super) struct Ui<'a> {
    pub(super) c: Option<&'a Canvas<'a>>,
    pub(super) g: std::rc::Rc<gfx::Gfx>,
    pub(super) pal: Palette,
    pub(super) hover: Option<usize>,
    /// Mouse in page coordinates, when over the page.
    pub(super) mouse: Option<(f32, f32)>,
    pub(super) scroll: f32,
    pub(super) scrolls: Cell<bool>,
    pub(super) hits: RefCell<Vec<Hit>>,
    pub(super) zones: RefCell<Vec<[f32; 4]>>,
    pub(super) tip: RefCell<Option<Tip>>,
}

/// One bar of a bar chart.
pub(super) struct Bar {
    pub(super) label: String,
    pub(super) value: f64,
    pub(super) title: String,
    pub(super) lines: Vec<String>,
}

impl Ui<'_> {
    pub(super) fn text(&self, s: &str, size: f32, bold: bool, max: Option<f32>) -> Result<gfx::Text> {
        self.g.text(s, size, if bold { SEMIBOLD } else { NORMAL }, max)
    }

    /// Registers a clickable area named `name` (what it shows, translated); returns
    /// whether the mouse is on it. Its kind, for screen readers, follows from what it does.
    pub(super) fn hit(&self, x: f32, y: f32, w: f32, h: f32, action: Action, name: impl Into<String>) -> bool {
        let mut hits = self.hits.borrow_mut();
        let mut hit = Hit::new(x, y, w, h, action, self.scrolls.get()).named(name);
        hit.desc.kind = kind_of(&hit.action);
        hits.push(hit);
        self.hover == Some(hits.len() - 1)
    }

    /// Changes what a screen reader says about the area registered last.
    pub(super) fn describe(&self, f: impl FnOnce(&mut crate::hits::Desc)) {
        if let Some(h) = self.hits.borrow_mut().last_mut() {
            f(&mut h.desc);
        }
    }

    /// Registers an area that follows the mouse; returns the mouse if on it.
    pub(super) fn zone(&self, x: f32, y: f32, w: f32, h: f32) -> Option<(f32, f32)> {
        self.zones.borrow_mut().push([x, y, w, h]);
        self.mouse.filter(|&(mx, my)| mx >= x && mx < x + w && my >= y && my < y + h)
    }

    /// Whether something at `y` with height `h` is drawn now (on screen).
    pub(super) fn shown(&self, y: f32, h: f32) -> bool {
        self.c.is_some() && (!self.scrolls.get() || (y + h >= self.scroll && y <= self.scroll + view_h()))
    }

    pub(super) fn tip(&self, x: f32, y: f32, title: String, lines: Vec<String>) {
        if self.c.is_some() {
            *self.tip.borrow_mut() = Some(Tip { x, y, title, lines });
        }
    }

    pub(super) fn draw_tip(&self) -> Result<()> {
        let Some(c) = self.c else { return Ok(()) };
        let Some(tip) = self.tip.borrow_mut().take() else { return Ok(()) };
        let max = 380.0;
        let title = self.g.wrapped(&tip.title, 12.0, SEMIBOLD, max)?;
        let lines = tip.lines.iter().map(|l| self.g.wrapped(l, 12.0, NORMAL, max)).collect::<Result<Vec<_>>>()?;
        let tw = lines.iter().map(|l| l.width).fold(title.width, f32::max) + 24.0;
        let th = title.height + lines.iter().map(|l| l.height + 2.0).sum::<f32>() + 18.0;
        let mut x = tip.x + 14.0;
        if x + tw > WIDTH - 8.0 {
            x = (tip.x - tw - 14.0).max(NAV_W + 4.0);
        }
        let mut y = tip.y - th - 10.0;
        if y < self.scroll + 6.0 {
            y = tip.y + 18.0;
        }
        let pal = self.pal;
        c.fill_round_rect(x, y + 3.0, tw, th, 8.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.22 });
        c.fill_round_rect(x, y, tw, th, 8.0, pal.card_hover);
        c.stroke_round_rect(x + 0.5, y + 0.5, tw - 1.0, th - 1.0, 8.0, 1.0, pal.divider.with_alpha(2.0));
        c.text(&title, x + 12.0, y + 9.0, pal.text);
        let mut ly = y + 9.0 + title.height + 2.0;
        for l in &lines {
            c.text(l, x + 12.0, ly, pal.text_dim);
            ly += l.height + 2.0;
        }
        Ok(())
    }

    /// A rounded card with a title, an optional note and an optional link at
    /// the right; returns the y where its content starts.
    #[allow(clippy::too_many_arguments, reason = "position, size, and three texts")]
    pub(super) fn card(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        title: &str,
        note: &str,
        link: Option<(&str, Action)>,
    ) -> Result<f32> {
        let t = self.text(title, 13.0, true, None)?;
        let mut right = x + w - 16.0;
        if let Some((label, action)) = link {
            let l = self.text(label, 12.0, false, None)?;
            let chev = self.g.glyph(CHEVRON, 9.0)?;
            let lw = l.width + 4.0 + chev.width;
            // Named with its card's title, as the settings' buttons are.
            let name = format!("{label} ({title})");
            let hovered = self.hit(right - lw - 6.0, y + 6.0, lw + 12.0, t.height + 12.0, action, name);
            if let Some(c) = self.c {
                c.fill_round_rect(x, y, w, h, 8.0, self.pal.card);
                if hovered {
                    c.fill_round_rect(right - lw - 6.0, y + 7.0, lw + 12.0, t.height + 10.0, 5.0, self.pal.row_hover);
                }
                let color = if hovered { self.pal.text } else { self.pal.accent };
                c.text(&l, right - lw, y + 12.0 + (t.height - l.height) / 2.0, color);
                c.text(&chev, right - chev.width, y + 12.0 + (t.height - chev.height) / 2.0 + 1.0, color);
            }
            right -= lw + 16.0;
        } else if let Some(c) = self.c {
            c.fill_round_rect(x, y, w, h, 8.0, self.pal.card);
        }
        if let Some(c) = self.c {
            c.text(&t, x + 16.0, y + 12.0, self.pal.text);
            if !note.is_empty() {
                let n = self.text(note, 12.0, false, Some((right - x - 16.0 - t.width - 16.0).max(10.0)))?;
                c.text(&n, right - n.width, y + 12.0 + (t.height - n.height) / 2.0, self.pal.text_dim);
            }
        }
        Ok(y + 12.0 + t.height + 10.0)
    }

    /// A tile with a big number and a label; clickable with an action,
    /// explained in a tooltip with a tip.
    fn tile(&self, x: f32, y: f32, w: f32, h: f32, t: &Tile) -> Result<()> {
        let clickable = t.action.is_some();
        let explained = t.tip.is_some() || t.change.is_some();
        let name = format!("{}: {}", t.label, t.value);
        let hovered = match (&t.action, explained) {
            (Some(a), _) => self.hit(x, y, w, h, a.clone(), name),
            (None, true) => self.hit(x, y, w, h, Action::Hover, name),
            _ => false,
        };
        if clickable || explained {
            let help = t.tip.clone().unwrap_or_default();
            self.describe(|d| d.help = help);
        }
        let Some(c) = self.c else { return Ok(()) };
        let tx = x + if t.accent.is_some() { 24.0 } else { 16.0 };
        // A clickable tile's chevron sits on the number's row, which is short: the
        // label below keeps the tile's width.
        let chev = if clickable { Some(self.g.glyph(CHEVRON, 9.0)?) } else { None };
        let value_w = chev.as_ref().map_or(w - 30.0, |chev| x + w - 12.0 - chev.width - 8.0 - tx);
        let v = self.text(&t.value, 22.0, true, Some(value_w.max(10.0)))?;
        let l = self.text(&t.label, 12.0, false, Some(w - 30.0))?;
        c.fill_round_rect(x, y, w, h, 8.0, if hovered { self.pal.card_hover } else { self.pal.card });
        if let Some(a) = t.accent {
            c.fill_round_rect(x + 12.0, y + 12.0, 3.0, h - 24.0, 1.5, a);
        }
        c.text(&v, tx, y + 12.0, self.pal.text);
        c.text(&l, tx, y + 14.0 + v.height, if clickable { self.pal.accent } else { self.pal.text_dim });
        if let Some((pct, _)) = &t.change {
            // Neutral colour: more isn't better or worse by itself.
            let text = match *pct {
                p if p.abs() < 1.0 => i18n::t("= same as before").to_string(),
                p => format!("{} {:.0}%", if p > 0.0 { "▲" } else { "▼" }, p.abs().min(999.0)),
            };
            let d = self.text(&text, 11.0, false, Some(w - 30.0))?;
            c.text(&d, tx, y + 16.0 + v.height + l.height, self.pal.text_dim.with_alpha(0.85));
        }
        if let Some(chev) = chev {
            let color = if hovered { self.pal.text } else { self.pal.text_dim.with_alpha(0.7) };
            c.text(&chev, x + w - 12.0 - chev.width, y + 12.0 + (v.height - chev.height) / 2.0 + 1.0, color);
        }
        if hovered && explained {
            let mut lines: Vec<String> = t.tip.iter().cloned().collect();
            if let Some((pct, what)) = &t.change {
                let pct_text = format!("{:.0}", pct.abs());
                lines.push(match *pct {
                    p if p.abs() < 1.0 => f("About the same as {0}.", &[what]),
                    p if p > 0.0 => f("{0}% more than {1}.", &[&pct_text, what]),
                    _ => f("{0}% less than {1}.", &[&pct_text, what]),
                });
            }
            self.tip(x + w / 2.0, y + 6.0, format!("{} {}", t.value, t.label), lines);
        }
        Ok(())
    }

    /// Vertical bars with labels underneath; the hovered bar shows its tooltip.
    pub(super) fn bars(&self, x: f32, y: f32, w: f32, h: f32, items: &[Bar], highlight: Option<usize>) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let mouse = self.zone(x, y, w, h);
        let Some(c) = self.c else { return Ok(()) };
        let max = items.iter().map(|b| b.value).fold(0.0, f64::max).max(1.0);
        let (label_h, value_h) = (18.0, 16.0);
        let chart_h = h - label_h - value_h;
        let step = w / items.len() as f32;
        let bar_w = (step * 0.56).clamp(2.0, 40.0);
        let hovered = mouse.map(|(mx, _)| (((mx - x) / step) as usize).min(items.len() - 1));
        let mut tip = None;
        for (i, b) in items.iter().enumerate() {
            let cx = x + step * (i as f32 + 0.5);
            let bh = (chart_h * (b.value / max) as f32).max(if b.value > 0.0 { 3.0 } else { 0.0 });
            let top = y + value_h + chart_h - bh;
            let over = hovered == Some(i);
            let lit = over || highlight == Some(i);
            if over {
                c.fill_round_rect(cx - step / 2.0, y, step, value_h + chart_h + 4.0, 5.0, self.pal.row_hover);
                tip = Some((cx, top, b));
            }
            c.fill_round_rect(
                cx - bar_w / 2.0,
                y + value_h,
                bar_w,
                chart_h,
                4.0f32.min(bar_w / 2.0),
                self.pal.track.with_alpha(0.5),
            );
            if bh > 0.0 {
                let color = if lit { self.pal.accent } else { self.pal.accent.with_alpha(0.55) };
                c.fill_round_rect(cx - bar_w / 2.0, top, bar_w, bh, 4.0f32.min(bh / 2.0).min(bar_w / 2.0), color);
            }
            if b.value > 0.0 && items.len() <= 14 {
                let t = self.text(&tokens(b.value as u64), 11.0, lit, None)?;
                c.text(
                    &t,
                    cx - t.width / 2.0,
                    top - t.height - 1.0,
                    if lit { self.pal.text } else { self.pal.text_dim },
                );
            }
            if !b.label.is_empty() {
                let t = self.text(&b.label, 11.0, lit, None)?;
                let tx = (cx - t.width / 2.0).clamp(x - 6.0, x + w + 6.0 - t.width);
                c.text(&t, tx, y + h - label_h + 3.0, if lit { self.pal.text } else { self.pal.text_dim });
            }
        }
        if let Some((cx, top, b)) = tip {
            self.tip(cx, top, b.title.clone(), b.lines.clone());
        }
        Ok(())
    }

    /// A ranked list: name, a bar for the share of the largest, and the value.
    /// Rows with an action are clickable.
    #[allow(clippy::too_many_arguments, reason = "position, width, items, rows, and two closures")]
    pub(super) fn ranked(
        &self,
        x: f32,
        y: f32,
        w: f32,
        items: &[(String, f64)],
        rows: usize,
        fmt: impl Fn(f64) -> String,
        action: impl Fn(&str) -> Option<Action>,
    ) -> Result<f32> {
        let max = items.first().map_or(1.0, |(_, v)| v.max(1.0));
        let mut y = y;
        if items.is_empty() {
            if let Some(c) = self.c {
                let t = self.text(t("Nothing yet."), 12.0, false, None)?;
                c.text(&t, x, y, self.pal.text_dim);
            }
            return Ok(y + 22.0);
        }
        // One track length for every row (up to the widest number), so the bars compare.
        let mut value_w = 0.0f32;
        if self.c.is_some() {
            for (_, v) in items.iter().take(rows) {
                value_w = value_w.max(self.text(&fmt(*v), 12.0, true, None)?.width);
            }
        }
        for (name, v) in items.iter().take(rows) {
            let said = || format!("{name}: {}", fmt(*v));
            let hovered = action(name).is_some_and(|a| self.hit(x - 8.0, y - 3.0, w + 16.0, 22.0, a, said()));
            if let Some(c) = self.c {
                let value = self.text(&fmt(*v), 12.0, true, None)?;
                let name_t = self.text(name, 12.0, false, Some(w * 0.42))?;
                if hovered {
                    c.fill_round_rect(x - 8.0, y - 3.0, w + 16.0, 22.0, 5.0, self.pal.row_hover);
                }
                let bar_x = x + w * 0.45;
                let bar_w = w - (w * 0.45) - value_w - 10.0;
                c.text(&name_t, x, y, if hovered { self.pal.accent } else { self.pal.text });
                let mid = y + name_t.height / 2.0;
                c.fill_round_rect(bar_x, mid - 3.0, bar_w, 6.0, 3.0, self.pal.track.with_alpha(0.6));
                c.fill_round_rect(bar_x, mid - 3.0, (bar_w * (*v / max) as f32).max(6.0), 6.0, 3.0, self.pal.accent);
                c.text(&value, x + w - value.width, y, self.pal.text_dim);
            }
            y += 22.0;
        }
        Ok(y)
    }

    /// An area chart of `raw` points over `span` (x) and 0..`y_max`; the
    /// point nearest the mouse shows its tooltip.
    #[allow(clippy::too_many_arguments, reason = "position, size, data, scales, colour, tooltip")]
    pub(super) fn area_chart(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        raw: &[(i64, f64)],
        span: (i64, i64),
        y_max: f64,
        color: Color,
        tip: &dyn Fn(i64, f64) -> (String, Vec<String>),
    ) {
        let mouse = self.zone(x - 4.0, y, w + 8.0, h);
        let Some(c) = self.c else { return };
        for i in 1..4 {
            c.fill_rect(x, y + h * i as f32 / 4.0, w, 1.0, self.pal.divider);
        }
        if raw.is_empty() {
            return;
        }
        let pts: Vec<(f32, f32)> =
            normalize(raw, span.0, span.1, y_max).iter().map(|&(px, py)| (x + px * w, y + h - py * h)).collect();
        if pts.len() >= 2 {
            c.area(&pts, y + h, y, color.with_alpha(0.35), color.with_alpha(0.0));
            c.polyline(&pts, 1.8, color);
        }
        if let Some((mx, _)) = mouse {
            let width = (span.1 - span.0).max(1);
            let t = span.0 + ((mx - x) / w * width as f32) as i64;
            if let Some(&(pt, pv)) = raw.iter().min_by_key(|(at, _)| (at - t).abs()) {
                let px = x + w * ((pt - span.0) as f32 / width as f32).clamp(0.0, 1.0);
                let py = y + h - h * (pv / y_max.max(1e-9)).clamp(0.0, 1.0) as f32;
                c.fill_rect(px - 0.5, y, 1.0, h, self.pal.text_dim.with_alpha(0.5));
                c.fill_circle(px, py, 5.5, self.pal.card);
                c.fill_circle(px, py, 3.5, color);
                let (title, lines) = tip(pt, pv);
                self.tip(px, py, title, lines);
            }
        }
    }

    /// Prompts and replies by weekday and hour; returns the y below it.
    pub(super) fn heatmap(&self, x: f32, y: f32, w: f32, heat: &[[u32; 24]]) -> Result<f32> {
        let (label_w, gap, cell_h) = (40.0, 3.0, 18.0);
        let cell_w = (w - label_w - gap * 23.0) / 24.0;
        let grid_h = 7.0 * (cell_h + gap);
        let mouse = self.zone(x + label_w, y, w - label_w, grid_h);
        let bottom = y + grid_h + 18.0;
        let Some(c) = self.c else { return Ok(bottom) };
        let max = heat.iter().flatten().copied().max().unwrap_or(0).max(1);
        let cell = mouse.map(|(mx, my)| {
            ((((my - y) / (cell_h + gap)) as usize).min(6), (((mx - x - label_w) / (cell_w + gap)) as usize).min(23))
        });
        for (d, row) in heat.iter().enumerate().take(7) {
            let cy = y + d as f32 * (cell_h + gap);
            let name = self.text(&timefmt::weekday(A_MONDAY + d as i64 * DAY), 11.0, false, None)?;
            c.text(&name, x, cy + (cell_h - name.height) / 2.0, self.pal.text_dim);
            for (hr, &v) in row.iter().enumerate() {
                let cx = x + label_w + hr as f32 * (cell_w + gap);
                let color = if v == 0 {
                    self.pal.track.with_alpha(0.35)
                } else {
                    self.pal.accent.with_alpha(0.18 + 0.82 * (v as f32 / max as f32))
                };
                c.fill_round_rect(cx, cy, cell_w, cell_h, 3.0, color);
                if cell == Some((d, hr)) {
                    c.stroke_round_rect(cx - 1.0, cy - 1.0, cell_w + 2.0, cell_h + 2.0, 4.0, 1.5, self.pal.text);
                }
            }
        }
        for hr in (0..24).step_by(3) {
            let t = self.text(&format!("{hr}:00"), 11.0, false, None)?;
            c.text(&t, x + label_w + hr as f32 * (cell_w + gap), y + grid_h + 2.0, self.pal.text_dim);
        }
        if let Some((d, hr)) = cell {
            // The grid is 7 × 24 by the core's making; anything else counts as nothing.
            let v = heat.get(d).and_then(|row| row.get(hr)).copied().unwrap_or(0);
            let day = timefmt::weekday(A_MONDAY + d as i64 * DAY);
            let cx = x + label_w + hr as f32 * (cell_w + gap) + cell_w / 2.0;
            let what = match v {
                0 => t("Nothing").to_string(),
                1 => t("1 prompt or reply").to_string(),
                n => f("{0} prompts and replies", &[&n]),
            };
            self.tip(cx, y + d as f32 * (cell_h + gap), format!("{day} {hr}:00–{}:00", hr + 1), vec![what]);
        }
        Ok(bottom)
    }

    /// A pill button ending at `right`; returns its width.
    pub(super) fn button(&self, right: f32, y: f32, glyph: char, label: &str, action: Action) -> Result<f32> {
        let t = self.text(label, 12.0, false, None)?;
        let g = self.g.glyph(glyph, 13.0)?;
        let w = 12.0 + g.width + 6.0 + t.width + 12.0;
        let h = 30.0;
        let x = right - w;
        let hovered = self.hit(x, y, w, h, action, label);
        if let Some(c) = self.c {
            c.fill_round_rect(x, y, w, h, 6.0, if hovered { self.pal.card_hover } else { self.pal.card });
            c.stroke_round_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 6.0, 1.0, self.pal.divider);
            c.text(&g, x + 12.0, y + (h - g.height) / 2.0 + 1.0, self.pal.text);
            c.text(&t, x + 12.0 + g.width + 6.0, y + (h - t.height) / 2.0, self.pal.text);
        }
        Ok(w)
    }

    /// The search field of list pages, ending at `right`; typing anywhere
    /// goes into it. Returns its width.
    pub(super) fn search_box(&self, right: f32, y: f32, text: &str) -> Result<f32> {
        let (w, h) = (220.0, 30.0);
        let x = right - w;
        let clear =
            (!text.is_empty()).then(|| self.hit(right - 30.0, y, 30.0, h, Action::ClearSearch, t("Clear the search")));
        if let Some(c) = self.c {
            let pal = self.pal;
            c.fill_round_rect(x, y, w, h, 6.0, pal.card);
            let stroke = if text.is_empty() { pal.divider } else { pal.accent };
            c.stroke_round_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 6.0, 1.0, stroke);
            let g = self.g.glyph(SEARCH, 12.0)?;
            c.text(&g, x + 10.0, y + (h - g.height) / 2.0 + 1.0, pal.text_dim);
            let tx = x + 10.0 + g.width + 8.0;
            if text.is_empty() {
                let t = self.text(t("Type to search"), 12.0, false, None)?;
                c.text(&t, tx, y + (h - t.height) / 2.0, pal.text_dim);
            } else {
                let t = self.text(text, 12.0, false, Some(w - (tx - x) - 36.0))?;
                c.text(&t, tx, y + (h - t.height) / 2.0, pal.text);
                c.fill_rect(tx + t.width + 1.0, y + 8.0, 1.0, h - 16.0, pal.text);
                let x_mark = self.text("✕", 11.0, false, None)?;
                let color = if clear == Some(true) { pal.text } else { pal.text_dim };
                c.text(&x_mark, right - 15.0 - x_mark.width / 2.0, y + (h - x_mark.height) / 2.0, color);
            }
        }
        Ok(w)
    }

    /// "Sort by" and small pills; returns the y below them.
    pub(super) fn sort_row(&self, y: f32, label: &str, items: &[(String, bool, Action)]) -> Result<f32> {
        let h = 26.0;
        let l = self.text(label, 12.0, false, None)?;
        if let Some(c) = self.c {
            c.text(&l, X0, y + (h - l.height) / 2.0, self.pal.text_dim);
        }
        let mut x = X0 + l.width + 12.0;
        for (text, selected, action) in items {
            let t = self.text(text, 12.0, *selected, None)?;
            let w = t.width + 20.0;
            let hovered = self.hit(x, y, w, h, action.clone(), text.as_str());
            self.describe(|d| (d.state, d.help) = (Some(*selected), label.to_string()));
            if let Some(c) = self.c {
                let pal = self.pal;
                if *selected {
                    c.fill_round_rect(x, y, w, h, 6.0, pal.accent.with_alpha(0.18));
                    c.stroke_round_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 6.0, 1.0, pal.accent);
                } else if hovered {
                    c.fill_round_rect(x, y, w, h, 6.0, pal.row_hover.with_alpha(1.5));
                }
                let fg = if *selected { pal.accent } else { pal.text };
                c.text(&t, x + 10.0, y + (h - t.height) / 2.0, fg);
            }
            x += w + 4.0;
        }
        Ok(y + h + GAP)
    }

    /// Filter chips, wrapping; returns the y below them.
    pub(super) fn chips(&self, x: f32, y: f32, w: f32, items: &[(String, bool, Action)]) -> Result<f32> {
        let (h, gap) = (28.0, 8.0);
        let (mut cx, mut cy) = (x, y);
        for (label, selected, action) in items {
            let t = self.text(label, 12.0, *selected, None)?;
            let cw = t.width + 24.0;
            if cx + cw > x + w && cx > x {
                cx = x;
                cy += h + gap;
            }
            let hovered = self.hit(cx, cy, cw, h, action.clone(), label.as_str());
            self.describe(|d| d.state = Some(*selected));
            if let Some(c) = self.c {
                let (bg, fg) = match (selected, hovered) {
                    (true, _) => (self.pal.accent, self.pal.on_accent),
                    (false, true) => (self.pal.card_hover, self.pal.text),
                    (false, false) => (self.pal.card, self.pal.text),
                };
                c.fill_round_rect(cx, cy, cw, h, h / 2.0, bg);
                c.text(&t, cx + 12.0, cy + (h - t.height) / 2.0, fg);
            }
            cx += cw + gap;
        }
        Ok(cy + h + GAP)
    }

    /// A segmented control ending at `right`.
    pub(super) fn segmented(&self, right: f32, y: f32, items: &[(&str, bool, Action)]) -> Result<()> {
        let texts = items.iter().map(|(l, s, _)| self.text(l, 12.0, *s, None)).collect::<Result<Vec<_>>>()?;
        let total: f32 = texts.iter().map(|t| t.width + 24.0).sum::<f32>() + 6.0;
        let h = 30.0;
        let mut x = right - total;
        if let Some(c) = self.c {
            c.fill_round_rect(x, y, total, h, h / 2.0, self.pal.card);
        }
        x += 3.0;
        for ((label, selected, action), t) in items.iter().zip(&texts) {
            let sw = t.width + 24.0;
            let hovered = self.hit(x, y + 3.0, sw, h - 6.0, action.clone(), *label);
            self.describe(|d| d.state = Some(*selected));
            if let Some(c) = self.c {
                if *selected {
                    c.fill_round_rect(x, y + 3.0, sw, h - 6.0, (h - 6.0) / 2.0, self.pal.accent);
                } else if hovered {
                    c.fill_round_rect(x, y + 3.0, sw, h - 6.0, (h - 6.0) / 2.0, self.pal.row_hover.with_alpha(1.5));
                }
                let fg = if *selected { self.pal.on_accent } else { self.pal.text };
                c.text(t, x + 12.0, y + (h - t.height) / 2.0, fg);
            }
            x += sw;
        }
        Ok(())
    }
}

/// Fits `points` into 0..1 on both axes; `y_max` is the top of the scale.
fn normalize(points: &[(i64, f64)], x_min: i64, x_max: i64, y_max: f64) -> Vec<(f32, f32)> {
    let span = (x_max - x_min).max(1) as f64;
    let at =
        |&(t, v): &(i64, f64)| ((((t - x_min) as f64) / span) as f32, (v / y_max.max(1e-9)).clamp(0.0, 1.0) as f32);
    // At most a few hundred stretches: more don't show at this size. Of each, its
    // lowest and highest point, in their order (a peak, a compaction's drop), and
    // the very last point, so the line reaches the end.
    let step = (points.len() / 300).max(1);
    let by_value = |a: &(usize, &(i64, f64)), b: &(usize, &(i64, f64))| a.1.1.total_cmp(&b.1.1);
    let mut keep = Vec::new();
    for (n, stretch) in points.chunks(step).enumerate() {
        let lowest = stretch.iter().enumerate().min_by(by_value);
        let highest = stretch.iter().enumerate().max_by(by_value);
        let (Some((low, _)), Some((high, _))) = (lowest, highest) else { continue };
        keep.push(n * step + low.min(high));
        if low != high {
            keep.push(n * step + low.max(high));
        }
    }
    if let Some(end) = points.len().checked_sub(1).filter(|end| keep.last() != Some(end)) {
        keep.push(end);
    }
    keep.iter().filter_map(|&i| points.get(i)).map(at).collect()
}

pub(super) fn duration(secs: i64) -> String {
    let m = secs.max(0) / 60;
    match (m / 1440, (m % 1440) / 60, m % 60) {
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m:02}m"),
        (d, h, _) => f("{0}d {1}h", &[&d, &h]),
    }
}

pub(super) fn percent(v: Option<f64>) -> String {
    v.map_or("–".into(), |v| format!("{:.0}%", v * 100.0))
}

/// A count in at most five characters.
pub(super) fn num(n: u64) -> String {
    if n < 10_000 { n.to_string() } else { tokens(n) }
}

/// `n` in the template `one` or `many`, e.g. `"{0} file"` and `"{0} files"`.
pub(super) fn plural(n: u64, one: &'static str, many: &'static str) -> String {
    f(if n == 1 { one } else { many }, &[&num(n)])
}

/// A point in time, with as much date as it needs.
pub(super) fn when(t: i64, now: i64) -> String {
    if now - t > 6 * DAY {
        format!("{} {}", timefmt::local_date(t), timefmt::local_time(t, false))
    } else {
        timefmt::local_time(t, now - t > 20 * HOUR)
    }
}

/// A path as Windows can open it (Linux paths of WSL sessions included).
pub(super) fn local_path(path: &str, distro: Option<&String>) -> PathBuf {
    match distro {
        Some(d) if path.starts_with('/') => crate::registry::wsl_path(d, path),
        _ => PathBuf::from(path),
    }
}

pub(super) fn file_name(path: &str) -> &str {
    path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(path)
}

pub(super) fn parent(path: &str) -> &str {
    let p = path.trim_end_matches(['\\', '/']);
    p.rsplit_once(['\\', '/']).map_or("", |(folder, _)| folder)
}

pub(super) fn bucket_title(t: i64, bucket: i64) -> String {
    let mid = t + 12 * HOUR;
    match bucket {
        HOUR => format!("{} – {}", timefmt::local_time(t, true), timefmt::local_time(t + HOUR, false)),
        DAY => format!("{} {}", timefmt::weekday(mid), timefmt::local_date(mid)),
        _ => f("Week of {0}", &[&timefmt::local_date(mid)]),
    }
}

pub(super) fn bucket_label(t: i64, bucket: i64, i: usize, n: usize) -> String {
    let mid = t + 12 * HOUR;
    let every = |k: usize| (n - 1 - i) % k.max(1) == 0;
    match bucket {
        HOUR if i % 3 == 0 => timefmt::local_time(t, false),
        DAY if n <= 7 => timefmt::weekday(mid),
        DAY if every(n.div_ceil(7)) => timefmt::local_date(mid),
        b if b > DAY && every(n.div_ceil(7)) => timefmt::local_date(mid),
        _ => String::new(),
    }
}

pub(super) fn activity_lines(a: &Activity) -> Vec<String> {
    let mut lines = vec![if a.agent_output > 0 {
        f("{0} tokens written ({1} by agents)", &[&tokens(a.output + a.agent_output), &tokens(a.agent_output)])
    } else {
        f("{0} tokens written", &[&tokens(a.output)])
    }];
    lines.push(format!(
        "{} · {}",
        plural(a.prompts.into(), "{0} prompt", "{0} prompts"),
        plural(a.replies.into(), "{0} reply", "{0} replies")
    ));
    if a.tool_calls > 0 {
        let failed = if a.errors > 0 { format!(" · {}", f("{0} failed", &[&a.errors])) } else { String::new() };
        lines.push(format!("{}{failed}", plural(a.tool_calls.into(), "{0} tool call", "{0} tool calls")));
    }
    if a.cost > 0.0 {
        lines.push(f("≈ {0} at API prices", &[&stats::dollars(a.cost)]));
    }
    lines
}

/// A turn's length: `45s`, `3m 10s`, `1h 05m`.
pub(super) fn turn_time(secs: i64) -> String {
    match secs.max(0) {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {:02}s", s / 60, s % 60),
        s => duration(s),
    }
}

/// A turn in a list; with a session, clicking opens it.
fn turn_row(ui: &Ui, now: i64, x: f32, y: f32, w: f32, t: &Turn, session: Option<(&str, &str)>) -> Result<()> {
    let h = 44.0;
    let action = session.map_or(Action::Hover, |(id, _)| Action::Go(Page::Session(id.to_string())));
    let hovered = ui.hit(x, y, w, h, action, f("Turn of {0}", &[&turn_time(t.secs)]));
    let help = match session {
        Some((_, title)) => format!("{} · {title}", t.prompt),
        None => t.prompt.clone(),
    };
    ui.describe(|d| (d.kind, d.help) = (if session.is_some() { Kind::Row } else { Kind::Info }, help));
    if !ui.shown(y, h) {
        return Ok(());
    }
    let Some(c) = ui.c else { return Ok(()) };
    let pal = ui.pal;
    if hovered {
        c.fill_round_rect(x, y, w, h, 6.0, pal.row_hover);
    }
    let d = ui.text(&turn_time(t.secs), 14.0, true, None)?;
    c.text(&d, x + 10.0, y + (h - d.height) / 2.0, pal.text);
    let tx = x + 100.0;
    let prompt = ui.text(&t.prompt, 13.0, false, Some(x + w - 10.0 - tx))?;
    c.text(&prompt, tx, y + 5.0, if hovered { pal.accent } else { pal.text });
    let mut sub = when(t.at, now);
    if let Some((_, title)) = session {
        sub = format!("{sub} · {title}");
    }
    let sub = ui.text(&sub, 12.0, false, Some(x + w - 10.0 - tx))?;
    c.text(&sub, tx, y + 7.0 + prompt.height, pal.text_dim);
    if hovered {
        let mx = ui.mouse.map_or(tx, |(mx, _)| mx);
        ui.tip(mx, y + 2.0, f("Turn of {0}", &[&turn_time(t.secs)]), vec![t.prompt.clone()]);
    }
    Ok(())
}

/// A kind of failure with how often it happened.
#[allow(clippy::too_many_arguments, reason = "position, width, data, state, action")]
pub(super) fn failure_row(
    ui: &Ui,
    now: i64,
    x: f32,
    y: f32,
    w: f32,
    f: &Failure,
    selected: bool,
    action: Action,
) -> Result<()> {
    let h = 44.0;
    let hovered = ui.hit(x, y, w, h, action, format!("{}× {}", num(f.count.into()), f.signature));
    ui.describe(|d| d.state = Some(selected));
    if !ui.shown(y, h) {
        return Ok(());
    }
    let Some(c) = ui.c else { return Ok(()) };
    let pal = ui.pal;
    if selected {
        c.fill_round_rect(x, y, w, h, 6.0, pal.crit.with_alpha(0.14));
    } else if hovered {
        c.fill_round_rect(x, y, w, h, 6.0, pal.row_hover);
    }
    let n = ui.text(&format!("{}×", num(f.count.into())), 14.0, true, None)?;
    c.text(&n, x + 10.0, y + (h - n.height) / 2.0, pal.crit);
    let tx = x + 70.0;
    let sig = ui.text(&f.signature, 13.0, false, Some(x + w - 10.0 - tx))?;
    c.text(&sig, tx, y + 5.0, if hovered { pal.accent } else { pal.text });
    let sub = ui.text(
        &format!("{} · {}", i18n::f("last {0}", &[&when(f.example.at, now)]), f.example.detail),
        12.0,
        false,
        Some(x + w - 10.0 - tx),
    )?;
    c.text(&sub, tx, y + 7.0 + sig.height, pal.text_dim);
    if hovered {
        let mut lines = vec![f.example.detail.clone()];
        if let Some(e) = &f.example.error {
            lines.push(i18n::f("Error: {0}", &[e]));
        }
        let mx = ui.mouse.map_or(tx, |(mx, _)| mx);
        ui.tip(mx, y + 2.0, format!("{}× {}", f.count, f.signature), lines);
    }
    Ok(())
}

/// A card listing turns; returns the y below it.
pub(super) fn turns_card(ui: &Ui, v: &View, y: f32, rows: &[(&Turn, Option<(&str, &str)>)]) -> Result<f32> {
    if rows.is_empty() {
        return Ok(y);
    }
    let h = 12.0 + 18.0 + 10.0 + rows.len() as f32 * 46.0 + 8.0;
    let cy = ui.card(X0, y, W, h, t("Longest turns"), t("from a prompt to its last step"), None)?;
    let mut ry = cy - 4.0;
    for (t, session) in rows {
        turn_row(ui, v.m.now, X0 + 6.0, ry, W - 12.0, t, *session)?;
        ry += 46.0;
    }
    Ok(y + h + GAP)
}

/// A card with the most frequent failures; returns the y below it.
pub(super) fn failures_card(ui: &Ui, v: &View, y: f32, list: &[Failure], page: &dyn Fn(Filter) -> Page) -> Result<f32> {
    if list.is_empty() {
        return Ok(y);
    }
    let h = 12.0 + 18.0 + 10.0 + list.len() as f32 * 46.0 + 8.0;
    let all = Action::Go(page(Filter::Failed));
    let cy = ui.card(X0, y, W, h, t("Common failures"), t("alike errors grouped"), Some((t("All failures"), all)))?;
    let mut ry = cy - 4.0;
    for f in list {
        let action = Action::Go(page(Filter::Error(f.signature.clone())));
        failure_row(ui, v.m.now, X0 + 6.0, ry, W - 12.0, f, false, action)?;
        ry += 46.0;
    }
    Ok(y + h + GAP)
}

/// Title and subtitle; returns the y below them.
pub(super) fn header(ui: &Ui, y: f32, w: f32, title: &str, subtitle: &str) -> Result<f32> {
    let t = ui.text(title, 22.0, true, Some(w))?;
    let s = ui.text(subtitle, 13.0, false, Some(W))?;
    if let Some(c) = ui.c {
        c.text(&t, X0, y, ui.pal.text);
        c.text(&s, X0, y + 2.0 + t.height, ui.pal.text_dim);
    }
    Ok(y + 2.0 + t.height + s.height + 16.0)
}

/// A number on the pages' tile rows.
pub(super) struct Tile {
    value: String,
    label: String,
    accent: Option<Color>,
    action: Option<Action>,
    tip: Option<String>,
    /// Change against the period before, in percent, and what that period is.
    change: Option<(f64, String)>,
}

/// A tile; `label` is translated.
pub(super) fn tile(value: String, label: &'static str) -> Tile {
    Tile { value, label: t(label).to_string(), accent: None, action: None, tip: None, change: None }
}

/// The change from `before` to `now` in percent, if there was something before.
fn change(now: f64, before: f64) -> Option<f64> {
    (before > 0.0).then(|| (now - before) / before * 100.0)
}

impl Tile {
    pub(super) fn accent(self, accent: Option<Color>) -> Tile {
        Tile { accent, ..self }
    }

    pub(super) fn go(self, action: Option<Action>) -> Tile {
        Tile { action, ..self }
    }

    pub(super) fn tip(self, tip: String) -> Tile {
        Tile { tip: Some(tip), ..self }
    }

    /// Compares with the period before, when there is one.
    pub(super) fn versus(self, compare: Option<(f64, f64, &str)>) -> Tile {
        let change = compare.and_then(|(now, before, what)| change(now, before).map(|c| (c, what.to_string())));
        Tile { change, ..self }
    }
}

pub(super) fn tiles(ui: &Ui, y: f32, items: &[Tile]) -> Result<f32> {
    let n = items.len() as f32;
    let tw = (W - GAP * (n - 1.0)) / n;
    // Taller when a tile compares with the period before, which takes a line.
    let h = if items.iter().any(|t| t.change.is_some()) { 92.0 } else { 76.0 };
    for (i, t) in items.iter().enumerate() {
        ui.tile(X0 + i as f32 * (tw + GAP), y, tw, h, t)?;
    }
    Ok(y + h + GAP)
}

/// Widths of a two-column row.
pub(super) fn columns() -> (f32, f32, f32) {
    let left_w = (W - GAP) * 0.58;
    (left_w, X0 + left_w + GAP, W - GAP - left_w)
}

pub(super) fn list_card_h(rows: usize) -> f32 {
    12.0 + 18.0 + 10.0 + rows.max(1) as f32 * 22.0 + 8.0
}

/// A card of rows, each a label and its value; `empty` when there are none.
pub(super) fn rows_card(
    ui: &Ui,
    at: (f32, f32, f32, f32),
    title: &str,
    empty: &str,
    rows: &[(&str, String)],
) -> Result<()> {
    let (x, y, w, h) = at;
    let cy = ui.card(x, y, w, h, title, "", None)?;
    let Some(c) = ui.c else { return Ok(()) };
    if rows.is_empty() {
        let n = ui.text(empty, 12.0, false, None)?;
        c.text(&n, x + 16.0, cy, ui.pal.text_dim);
        return Ok(());
    }
    let mut ly = cy;
    for (label, value) in rows {
        let l = ui.text(label, 12.0, false, None)?;
        let v = ui.text(value, 12.0, true, Some(w - 48.0 - l.width))?;
        c.text(&l, x + 16.0, ly, ui.pal.text_dim);
        c.text(&v, x + w - 16.0 - v.width, ly, ui.pal.text);
        ly += 26.0;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_points() {
        let pts = normalize(&[(0, 0.0), (50, 50.0), (100, 200.0)], 0, 100, 100.0);
        assert_eq!(pts, vec![(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)]);
        // 900 replies: thinned, but the peak, the drop after it and the end stay.
        let mut many: Vec<(i64, f64)> = (0..900).map(|i| (i, 10.0)).collect();
        many[301] = (301, 90.0);
        many[302] = (302, 1.0);
        let pts = normalize(&many, 0, 899, 100.0);
        assert!(pts.len() <= 601, "{}", pts.len());
        assert!(pts.contains(&(301.0 / 899.0, 0.9)));
        assert!(pts.contains(&(302.0 / 899.0, 0.01)));
        assert_eq!(pts.last(), Some(&(1.0, 0.1)));
        assert!(pts.windows(2).all(|w| w[0].0 <= w[1].0), "in order");
    }

    #[test]
    fn formats_durations() {
        crate::i18n::set(crate::i18n::Choice::English);
        assert_eq!(duration(90), "1m");
        assert_eq!(duration(3 * 3600 + 5 * 60), "3h 05m");
        assert_eq!(duration(2 * 86_400 + 3600), "2d 1h");
    }

    #[test]
    fn splits_paths() {
        assert_eq!(file_name("C:\\a\\b.rs"), "b.rs");
        assert_eq!(parent("C:\\a\\b.rs"), "C:\\a");
        assert_eq!(file_name("/home/x/y.txt"), "y.txt");
        assert_eq!(parent("y.txt"), "");
    }

    #[test]
    fn compares_periods() {
        assert_eq!(change(120.0, 100.0), Some(20.0));
        assert_eq!(change(50.0, 100.0), Some(-50.0));
        assert_eq!(change(5.0, 0.0), None);
    }

    #[test]
    fn formats_turns() {
        assert_eq!(turn_time(45), "45s");
        assert_eq!(turn_time(190), "3m 10s");
        assert_eq!(turn_time(3900), "1h 05m");
    }

    #[test]
    fn counts_compactly() {
        assert_eq!(num(9999), "9999");
        assert_eq!(num(12_345), "12k");
        crate::i18n::set(crate::i18n::Choice::English);
        assert_eq!(plural(1, "{0} file", "{0} files"), "1 file");
        assert_eq!(plural(2, "{0} file", "{0} files"), "2 files");
    }
}
