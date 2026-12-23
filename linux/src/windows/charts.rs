//! The statistics' charts, drawn with cairo in a `gtk::DrawingArea`: bars (what Claude wrote per
//! hour, day or week, a tooltip on each), the week's hours as a heat map, a line (a session's
//! context as it grew), a session's starting context by its parts, and a limit's week's days
//! against their budgets. Their text is in labels
//! around them, never drawn.

use super::plot::{bar_height, scale, shade, slot_at};
use crate::i18n::t;
use adw::prelude::*;
use gtk::cairo;
use std::rc::Rc;
use trayward_core::setup::Part;
use trayward_core::stats_text::StartPart;

/// The bars' and the line's colour: GNOME's blue.
const ACCENT: (f64, f64, f64) = (0.21, 0.52, 0.89);
/// How high a chart is drawn.
const HEIGHT: i32 = 120;
/// A heat map's row.
const HEAT_ROW: i32 = 16;

/// The widget's own text colour, for what's drawn faint (the base line, empty cells).
fn ink(area: &gtk::DrawingArea) -> (f64, f64, f64) {
    let c = area.color();
    (f64::from(c.red()), f64::from(c.green()), f64::from(c.blue()))
}

/// Bars of `values`, each with its tooltip (`tips`), and the first and last bar's names under it.
pub fn bars(values: Vec<f64>, tips: Vec<String>, first: &str, last: &str) -> gtk::Widget {
    let area = gtk::DrawingArea::builder().content_height(HEIGHT).hexpand(true).has_tooltip(true).build();
    let values = Rc::new(values);
    let shown = values.clone();
    area.set_draw_func(move |area, cr, width, height| {
        let (w, h) = (f64::from(width), f64::from(height));
        let n = shown.len().max(1) as f64;
        let max = shown.iter().copied().fold(0.0, f64::max);
        let slot = w / n;
        let gap = (slot * 0.2).min(4.0);
        let (r, g, b) = ink(area);
        cr.set_source_rgba(r, g, b, 0.15);
        cr.rectangle(0.0, h - 1.0, w, 1.0);
        let _ = cr.fill();
        cr.set_source_rgb(ACCENT.0, ACCENT.1, ACCENT.2);
        for (i, v) in shown.iter().enumerate() {
            let bh = bar_height(*v, max, h - 2.0);
            cr.rectangle(i as f64 * slot + gap / 2.0, h - 1.0 - bh, (slot - gap).max(1.0), bh);
        }
        let _ = cr.fill();
    });
    let count = values.len();
    area.connect_query_tooltip(move |area, x, _, _, tip| {
        let i = slot_at(f64::from(x), f64::from(area.width()), count);
        let Some(text) = i.and_then(|i| tips.get(i)) else { return false };
        tip.set_text(Some(text));
        true
    });
    under(&area, first, last)
}

/// A line through `points` (x and y as they come, x growing, both scaled to the area), each with
/// its tooltip (`tip`, by its place), and the first and last point's names under it.
pub fn line(
    points: Vec<(f64, f64)>,
    tip: impl Fn(usize) -> Option<String> + 'static,
    first: &str,
    last: &str,
) -> gtk::Widget {
    let area = gtk::DrawingArea::builder().content_height(HEIGHT).hexpand(true).has_tooltip(true).build();
    let at: Vec<f64> = points.iter().map(|(x, _)| *x).collect();
    area.connect_query_tooltip(move |area, x, _, _, shown| {
        let i = super::plot::nearest(&at, f64::from(area.width()), f64::from(x));
        let Some(text) = i.and_then(&tip) else { return false };
        shown.set_text(Some(&text));
        true
    });
    area.set_draw_func(move |area, cr, width, height| {
        let (w, h) = (f64::from(width), f64::from(height));
        let (r, g, b) = ink(area);
        cr.set_source_rgba(r, g, b, 0.15);
        cr.rectangle(0.0, h - 1.0, w, 1.0);
        let _ = cr.fill();
        let Some(scaled) = scale(&points, w, h - 2.0) else { return };
        cr.set_source_rgb(ACCENT.0, ACCENT.1, ACCENT.2);
        cr.set_line_width(2.0);
        cr.set_line_join(cairo::LineJoin::Round);
        for (i, (x, y)) in scaled.iter().enumerate() {
            if i == 0 { cr.move_to(*x, *y) } else { cr.line_to(*x, *y) }
        }
        let _ = cr.stroke();
    });
    under(&area, first, last)
}

/// A starting context's parts' colours, GNOME's, told apart on light and dark.
fn part_color(part: Part) -> (f64, f64, f64, f64) {
    match part {
        Part::System => (0.21, 0.52, 0.89, 1.0),
        Part::Skills => (0.57, 0.25, 0.67, 1.0),
        Part::Mcp => (0.13, 0.65, 0.63, 1.0),
        Part::Agents => (0.18, 0.76, 0.49, 1.0),
        Part::Instructions => (0.90, 0.38, 0.0, 1.0),
        Part::Memory => (0.90, 0.65, 0.04, 1.0),
        // Everything else: grey.
        Part::Rest => (0.5, 0.5, 0.5, 0.5),
    }
}

/// A session's starting context, as on Windows: a bar of its parts, and a line for each with its
/// colour, name, size and share.
pub fn parts(parts: &[StartPart]) -> gtk::Widget {
    let area = gtk::DrawingArea::builder().content_height(10).hexpand(true).build();
    let shares: Vec<f64> = parts.iter().map(|p| p.share).collect();
    let colors: Vec<_> = parts.iter().map(|p| part_color(p.part)).collect();
    area.set_draw_func(move |_, cr, width, height| {
        for (at, (r, g, b, a)) in super::plot::segments(&shares, f64::from(width)).into_iter().zip(&colors) {
            let Some((x, w)) = at else { continue };
            cr.set_source_rgba(*r, *g, *b, *a);
            cr.rectangle(x, 0.0, w, f64::from(height));
            let _ = cr.fill();
        }
    });
    let lines = gtk::Grid::builder().column_spacing(12).row_spacing(6).build();
    for (row, p) in (0..).zip(parts) {
        let dot = gtk::DrawingArea::builder().content_width(10).content_height(10).valign(gtk::Align::Center).build();
        let (r, g, b, a) = part_color(p.part);
        dot.set_draw_func(move |_, cr, width, height| {
            let (w, h) = (f64::from(width), f64::from(height));
            cr.set_source_rgba(r, g, b, a);
            cr.arc(w / 2.0, h / 2.0, w.min(h) / 2.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        });
        let name = gtk::Label::builder().label(p.name).xalign(0.0).hexpand(true).build();
        let size = gtk::Label::builder().label(&p.size).xalign(1.0).build();
        size.add_css_class("numeric");
        let share = gtk::Label::builder().label(p.percent()).xalign(1.0).width_chars(4).build();
        share.add_css_class("numeric");
        share.add_css_class("dim-label");
        lines.attach(&dot, 0, row, 1, 1);
        lines.attach(&name, 1, row, 1, 1);
        lines.attach(&size, 2, row, 1, 1);
        lines.attach(&share, 3, row, 1, 1);
    }
    let all = padded(12);
    all.append(&area);
    all.append(&lines);
    all.upcast()
}

/// When in the week Claude was busy: a row per weekday (Monday first), a cell per hour, darker
/// the busier.
pub fn heat(rows: &[[u32; 24]]) -> gtk::Widget {
    let days = [t("Mon"), t("Tue"), t("Wed"), t("Thu"), t("Fri"), t("Sat"), t("Sun")];
    let names = gtk::Box::new(gtk::Orientation::Vertical, 0);
    for day in days.iter().take(rows.len()) {
        let label = gtk::Label::builder().label(*day).xalign(0.0).height_request(HEAT_ROW).build();
        label.add_css_class("caption");
        label.add_css_class("dim-label");
        names.append(&label);
    }
    let rows: Vec<[u32; 24]> = rows.to_vec();
    let height = HEAT_ROW * i32::try_from(rows.len()).unwrap_or(7);
    let area = gtk::DrawingArea::builder().content_height(height).hexpand(true).build();
    area.set_draw_func(move |area, cr, width, _| {
        let max = rows.iter().flatten().copied().max().unwrap_or(0);
        let cell = f64::from(width) / 24.0;
        let (r, g, b) = ink(area);
        for (day, hours) in rows.iter().enumerate() {
            for (hour, n) in hours.iter().enumerate() {
                let share = shade(*n, max);
                if share > 0.0 {
                    cr.set_source_rgba(ACCENT.0, ACCENT.1, ACCENT.2, share);
                } else {
                    cr.set_source_rgba(r, g, b, 0.06);
                }
                let y = day as f64 * f64::from(HEAT_ROW);
                cr.rectangle(hour as f64 * cell + 1.0, y + 1.0, (cell - 2.0).max(1.0), f64::from(HEAT_ROW) - 2.0);
                let _ = cr.fill();
            }
        }
    });
    let chart = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    chart.append(&names);
    chart.append(&area);
    under(&chart, "0:00", "23:00")
}

/// Within a day's budget: GNOME's green.
const WITHIN: (f64, f64, f64) = (0.18, 0.76, 0.49);
/// Over it: GNOME's yellow.
const OVER: (f64, f64, f64) = (0.90, 0.65, 0.04);
/// A day's segment in a limit's week.
const SEGMENT: (f64, f64, f64) = (24.0, 3.0, 6.0);

/// A limit's week's days, as on Windows: a segment each, filled by what its day used of its budget
/// (green within it, yellow over it, darker beyond it), today outlined, and each day's weekday,
/// date and use in its tooltip.
pub fn days(week: &trayward_core::forecast::LimitWeek, now: i64) -> gtk::Widget {
    let (seg_w, gap, seg_h) = SEGMENT;
    let width = 7.0 * seg_w + 6.0 * gap;
    let area = gtk::DrawingArea::builder()
        .content_width(width as i32)
        .content_height(seg_h as i32 + 4)
        .valign(gtk::Align::Center)
        .has_tooltip(true)
        .build();
    let days = week.days;
    area.set_draw_func(move |area, cr, _, _| {
        let (r, g, b) = ink(area);
        for (i, d) in days.iter().enumerate() {
            let x = i as f64 * (seg_w + gap);
            let y = 2.0;
            cr.set_source_rgba(r, g, b, 0.15);
            cr.rectangle(x, y, seg_w, seg_h);
            let _ = cr.fill();
            let fill = d.fill();
            let (cr_, cg, cb) = if d.over() { OVER } else { WITHIN };
            if fill > 0.0 {
                cr.set_source_rgb(cr_, cg, cb);
                cr.rectangle(x, y, (seg_w * fill.min(1.0)).max(2.0), seg_h);
                let _ = cr.fill();
            }
            // Over its budget: the part beyond it darker, from where the budget ends.
            if d.over() && fill > 1.0 {
                let from = seg_w / fill;
                cr.set_source_rgb(cr_ * 0.65, cg * 0.65, cb * 0.65);
                cr.rectangle(x + from, y, seg_w - from, seg_h);
                let _ = cr.fill();
            }
            if (d.begin..d.end).contains(&now) {
                let (ar, ag, ab) = if d.over() { OVER } else { ACCENT };
                cr.set_source_rgb(ar, ag, ab);
                cr.set_line_width(1.0);
                cr.rectangle(x - 1.5, y - 1.5, seg_w + 3.0, seg_h + 3.0);
                let _ = cr.stroke();
            }
        }
    });
    area.connect_query_tooltip(move |_, x, _, _, tip| {
        let Some(d) = slot_at(f64::from(x) + gap / 2.0, width + gap, 7).and_then(|i| days.get(i)) else {
            return false;
        };
        let (title, line) = trayward_core::lists::limit_day_tip(d, now);
        tip.set_text(Some(&format!("{title}\n{line}")));
        true
    });
    area.upcast()
}

/// `chart` with `first` under its left edge and `last` under its right.
fn under(chart: &impl IsA<gtk::Widget>, first: &str, last: &str) -> gtk::Widget {
    let names = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    for (text, align) in [(first, 0.0), (last, 1.0)] {
        let label = gtk::Label::builder().label(text).xalign(align).hexpand(true).build();
        label.add_css_class("caption");
        label.add_css_class("dim-label");
        names.append(&label);
    }
    let all = padded(4);
    all.append(chart);
    all.append(&names);
    all.upcast()
}

/// A column with room around it, `spacing` between what it holds.
fn padded(spacing: i32) -> gtk::Box {
    let all = gtk::Box::new(gtk::Orientation::Vertical, spacing);
    all.set_margin_top(12);
    all.set_margin_bottom(12);
    all.set_margin_start(12);
    all.set_margin_end(12);
    all
}
