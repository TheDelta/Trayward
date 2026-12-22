//! The statistics' charts, drawn with cairo in a `gtk::DrawingArea`: bars (what Claude wrote per
//! hour, day or week, a tooltip on each), the week's hours as a heat map, a line (a session's
//! context as it grew), and a limit's week's days against their budgets. Their text is in labels
//! around them, never drawn.

use crate::i18n::t;
use adw::prelude::*;
use gtk::cairo;
use std::rc::Rc;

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

/// The height of `value` against `max` in `height` pixels: at least a pixel for any value.
pub fn bar_height(value: f64, max: f64, height: f64) -> f64 {
    if value <= 0.0 || max <= 0.0 {
        return 0.0;
    }
    (value / max * height).clamp(1.0, height)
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

/// Which of `count` slots across `width` pixels `x` is in.
pub fn slot_at(x: f64, width: f64, count: usize) -> Option<usize> {
    if count == 0 || width <= 0.0 || x < 0.0 || x >= width {
        return None;
    }
    Some(((x / width * count as f64) as usize).min(count - 1))
}

/// A line through `points` (x and y as they come, both scaled to the area), and the first and
/// last point's names under it.
pub fn line(points: Vec<(f64, f64)>, first: &str, last: &str) -> gtk::Widget {
    let area = gtk::DrawingArea::builder().content_height(HEIGHT).hexpand(true).build();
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

/// `points` scaled into `width` × `height` pixels (y down, from 0 at the bottom); none for
/// fewer than two.
pub fn scale(points: &[(f64, f64)], width: f64, height: f64) -> Option<Vec<(f64, f64)>> {
    if points.len() < 2 {
        return None;
    }
    let (x0, x1) = points.iter().fold((f64::MAX, f64::MIN), |(a, b), (x, _)| (a.min(*x), b.max(*x)));
    let top = points.iter().map(|(_, y)| *y).fold(0.0, f64::max);
    let span = (x1 - x0).max(1.0);
    let top = top.max(1.0);
    Some(points.iter().map(|(x, y)| ((x - x0) / span * width, height - y / top * height + 1.0)).collect())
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

/// How dark a heat cell of `n` is against the busiest `max`: from 0.25 for one, 1 for the busiest.
pub fn shade(n: u32, max: u32) -> f64 {
    if n == 0 || max == 0 {
        return 0.0;
    }
    0.25 + 0.75 * f64::from(n) / f64::from(max)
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
    let all = gtk::Box::new(gtk::Orientation::Vertical, 4);
    all.set_margin_top(12);
    all.set_margin_bottom(12);
    all.set_margin_start(12);
    all.set_margin_end(12);
    all.append(chart);
    all.append(&names);
    all.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_and_cells_are_sized_against_the_largest() {
        assert_eq!(bar_height(50.0, 100.0, 120.0), 60.0);
        // Anything is seen, nothing isn't drawn.
        assert_eq!(bar_height(0.001, 100.0, 120.0), 1.0);
        assert_eq!(bar_height(0.0, 100.0, 120.0), 0.0);
        assert_eq!(bar_height(5.0, 0.0, 120.0), 0.0);
        assert_eq!(shade(0, 9), 0.0);
        assert_eq!(shade(9, 9), 1.0);
        assert!(shade(1, 9) > 0.25 && shade(1, 9) < 0.4);
        assert_eq!(shade(3, 0), 0.0);
    }

    #[test]
    fn finds_the_bar_under_the_pointer() {
        assert_eq!(slot_at(0.0, 100.0, 4), Some(0));
        assert_eq!(slot_at(99.9, 100.0, 4), Some(3));
        assert_eq!(slot_at(50.0, 100.0, 4), Some(2));
        assert_eq!(slot_at(100.0, 100.0, 4), None);
        assert_eq!(slot_at(-1.0, 100.0, 4), None);
        assert_eq!(slot_at(10.0, 100.0, 0), None);
    }

    #[test]
    fn scales_a_line_into_the_area() {
        let points = [(1000.0, 0.0), (1500.0, 50.0), (2000.0, 100.0)];
        let scaled = scale(&points, 200.0, 100.0).unwrap();
        assert_eq!(scaled, [(0.0, 101.0), (100.0, 51.0), (200.0, 1.0)]);
        assert_eq!(scale(&points[..1], 200.0, 100.0), None);
    }
}
