//! The weeks page: every week from Monday to Sunday, or the weekly limit's weeks
//! from reset to reset.

use crate::alerts::Week;
use crate::forecast;
use crate::i18n::{f, t};
use crate::stats;
use crate::timefmt;
use crate::transcripts::tokens;
use windows::core::Result;

use super::lists::{indices, sort_items};
use super::ui::{Ui, duration, header, num, plural};
use super::{Action, DOWNLOAD, LimitSort, Order, View, W, WeekSort, X0, csv, memo};

/// Every week, the latest first: what the weekly summary says of it. This week
/// is counted as far as it is; weeks that are over show as they were saved.
pub(super) fn weeks_page(ui: &Ui, v: &View, l: &[Week], y: f32) -> Result<f32> {
    let by_reset = v.order.weeks_by_reset;
    let subtitle = if by_reset {
        f(
            "{0} · {1}",
            &[
                &plural(v.m.limit_weeks.len() as u64, "{0} week", "{0} weeks"),
                &t("from reset to reset: the weekly limit's use, day by day"),
            ],
        )
    } else {
        f(
            "{0} · {1}",
            &[
                &plural(l.len() as u64, "{0} week", "{0} weeks"),
                &t("Monday to Sunday; a week's numbers are saved once it's over"),
            ],
        )
    };
    ui.button(X0 + W, y + 2.0, DOWNLOAD, "CSV", Action::Export)?;
    let mut y = header(ui, y, W - 150.0, t("Weeks"), &subtitle)?;
    let chips = [
        (t("Monday to Sunday").to_string(), !by_reset, Action::WeeksByReset(false)),
        (t("Reset periods").to_string(), by_reset, Action::WeeksByReset(true)),
    ];
    y = ui.chips(X0, y, W, &chips)?;
    if by_reset {
        return limit_weeks_list(ui, v, y);
    }
    let o = v.order;
    let sorts = sort_items(&WeekSort::ALL, o.weeks, o.weeks_desc, WeekSort::label, Action::SortWeeks);
    y = ui.sort_row(y, t("Sort by"), &sorts)?;
    let offsets = timefmt::offsets();
    let this_week = crate::alerts::week_of(v.m.now, &offsets);
    let picked = memo(&("weeks", format!("{:?}", v.order)), || indices(l, &week_rows(l, &v.order)));
    for w in picked.iter().filter_map(|i| l.get(*i)) {
        week_row(ui, (X0, y, W), w, this_week, o.weeks, &offsets)?;
        y += 50.0;
    }
    Ok(y)
}

/// The limit's weeks, from reset to reset: what each used, its busiest day, how
/// many of its days went over their budgets, and its days as segments.
fn limit_weeks_list(ui: &Ui, v: &View, mut y: f32) -> Result<f32> {
    let l = &v.m.limit_weeks;
    let o = v.order;
    let sorts = sort_items(&LimitSort::ALL, o.limits, o.limits_desc, LimitSort::label, Action::SortLimits);
    y = ui.sort_row(y, t("Sort by"), &sorts)?;
    if l.is_empty() {
        let note = ui.text(t("No weekly limit data yet."), 12.0, false, None)?;
        if let Some(c) = ui.c {
            c.text(&note, X0 + 10.0, y + 8.0, ui.pal.text_dim);
        }
        return Ok(y + 8.0 + note.height);
    }
    for w in limit_rows(l, &o) {
        limit_week_row(ui, (X0, y, W), w, v.m.now, o.limits)?;
        y += 50.0;
    }
    Ok(y)
}

/// The limit's weeks in the order the list shows them (and the CSV has them).
/// Equal ones: the latest first, whichever way the sort goes.
pub(super) fn limit_rows<'a>(l: &'a [forecast::LimitWeek], order: &Order) -> Vec<&'a forecast::LimitWeek> {
    let mut rows: Vec<&forecast::LimitWeek> = l.iter().collect();
    let busiest = |w: &forecast::LimitWeek| w.busiest().and_then(|d| d.used).unwrap_or(0.0);
    rows.sort_by(|a, b| {
        let o = match order.limits {
            LimitSort::Recent => a.resets_at.cmp(&b.resets_at),
            LimitSort::Used => a.used.total_cmp(&b.used),
            LimitSort::Busiest => busiest(a).total_cmp(&busiest(b)),
            LimitSort::DaysOver => a.days_over().cmp(&b.days_over()),
        };
        let o = if order.limits_desc { o.reverse() } else { o };
        o.then(b.resets_at.cmp(&a.resets_at))
    });
    rows
}

/// A percentage of the week with one decimal.
fn pct(v: f64) -> String {
    format!("{v:.1}%")
}

/// One of the limit's weeks: its dates, then its days as segments, each filled by
/// what its day used of its budget (green within it, yellow over it, darker
/// beyond it; pointing at one says how much), then its numbers.
fn limit_week_row(
    ui: &Ui,
    (x, y, w): (f32, f32, f32),
    week: &forecast::LimitWeek,
    now: i64,
    sort: LimitSort,
) -> Result<()> {
    let h = 48.0;
    let col_w = 96.0;
    let (seg_w, seg_gap, seg_h) = (24.0, 3.0, 6.0);
    let bar_w = 7.0 * seg_w + 6.0 * seg_gap;
    let text_w = w - 20.0 - 3.0 * col_w - bar_w - 36.0;
    let bar_x = x + 10.0 + text_w + 12.0;
    // The days follow the mouse, also while the row is off screen (the layout).
    let mouse = ui.zone(bar_x - seg_gap, y, bar_w + 2.0 * seg_gap, h);
    if !ui.shown(y, h) {
        return Ok(());
    }
    let Some(c) = ui.c else { return Ok(()) };
    let pal = ui.pal;
    let busiest = week.busiest().filter(|d| d.used.is_some_and(|u| u > 0.0));
    let cols = [
        (LimitSort::Used, t("used"), format!("{:.0}%", week.used)),
        (
            LimitSort::Busiest,
            t("busiest day"),
            busiest.map_or_else(
                || "–".to_string(),
                |d| format!("{} {}", timefmt::weekday(d.begin + (d.end - d.begin) / 2), pct(d.used.unwrap_or(0.0))),
            ),
        ),
        (LimitSort::DaysOver, t("days over"), week.days_over().to_string()),
    ];
    let start = week.resets_at - forecast::WEEK;
    let dates = format!("{} – {}", timefmt::local_date(start), timefmt::local_date(week.resets_at));
    let title = ui.text(&dates, 13.0, true, Some(text_w))?;
    c.text(&title, x + 10.0, y + 7.0, pal.text);
    let mut sub = Vec::new();
    if week.resets_at > now {
        sub.push(t("This week").to_string());
    } else if week.resets_at > now - forecast::WEEK {
        sub.push(t("Last week").to_string());
    }
    sub.push(f("resets {0}", &[&timefmt::local_time(week.resets_at, true)]));
    let sub = ui.text(&sub.join(" · "), 12.0, false, Some(text_w))?;
    c.text(&sub, x + 10.0, y + 9.0 + title.height, pal.text_dim);
    // The days: a segment each, its weekday's letter under it; today outlined.
    let seg_y = y + 14.0;
    for (i, d) in week.days.iter().enumerate() {
        let sx = bar_x + i as f32 * (seg_w + seg_gap);
        c.fill_round_rect(sx, seg_y, seg_w, seg_h, seg_h / 2.0, pal.track);
        let over = d.over();
        let fill = match (d.used, d.budget > 0.0) {
            (Some(u), true) => (u / d.budget) as f32,
            (Some(u), false) if u > 0.0 => 1.0,
            _ => 0.0,
        };
        let color = if over { pal.warn } else { pal.done };
        if fill > 0.0 {
            c.fill_round_rect(sx, seg_y, (seg_w * fill.min(1.0)).max(seg_h), seg_h, seg_h / 2.0, color);
        }
        // Over its budget: the part beyond it darker, from where the budget ends.
        if over && fill > 1.0 {
            let from = sx + seg_w / fill;
            c.push_clip(from, seg_y, sx + seg_w - from + 1.0, seg_h);
            c.fill_round_rect(sx, seg_y, seg_w, seg_h, seg_h / 2.0, color.darker(0.35));
            c.pop_clip();
        }
        if (d.begin..d.end).contains(&now) {
            let ring = if over { pal.warn } else { pal.accent };
            c.stroke_round_rect(sx - 1.5, seg_y - 1.5, seg_w + 3.0, seg_h + 3.0, (seg_h + 3.0) / 2.0, 1.0, ring);
        }
        let name = timefmt::weekday(d.begin + (d.end - d.begin) / 2);
        let letter = ui.text(&name.chars().next().map(String::from).unwrap_or_default(), 10.0, false, None)?;
        c.text(
            &letter,
            sx + (seg_w - letter.width) / 2.0,
            seg_y + seg_h + 3.0,
            if over { pal.warn } else { pal.text_dim },
        );
        if mouse.is_some_and(|(mx, _)| mx >= sx - seg_gap / 2.0 && mx < sx + seg_w + seg_gap / 2.0) {
            let title = format!("{name} {}", timefmt::local_date(d.begin + (d.end - d.begin) / 2));
            let line = match d.used {
                Some(u) => f("Used {0} of its {1}", &[&pct(u), &pct(d.budget)]),
                None if d.begin > now => f("Budget {0}", &[&pct(d.budget)]),
                None => t("No readings").to_string(),
            };
            ui.tip(sx + seg_w / 2.0, y + h, title, vec![line]);
        }
    }
    for (i, (by, label, value)) in cols.iter().enumerate() {
        let right = x + w - 10.0 - (cols.len() - 1 - i) as f32 * col_w;
        let vt = ui.text(value, 13.0, true, None)?;
        let lt = ui.text(label, 11.0, false, None)?;
        c.text(&vt, right - vt.width, y + 7.0, pal.text);
        c.text(&lt, right - lt.width, y + 9.0 + vt.height, if *by == sort { pal.accent } else { pal.text_dim });
    }
    Ok(())
}

/// The limit's weeks as CSV, in the list's order: each week's start, reset, what
/// it used and how many days went over, then each day's start, budget and use.
pub(super) fn limit_csv(l: &[forecast::LimitWeek], order: &Order) -> (String, String) {
    let t = |at: i64| timefmt::rfc3339(at);
    let mut head: Vec<String> = ["week_start", "resets_at", "used_percent", "days_over"].map(String::from).to_vec();
    for d in 1..=7 {
        head.extend([format!("day{d}_start"), format!("day{d}_budget_percent"), format!("day{d}_used_percent")]);
    }
    let head: Vec<&str> = head.iter().map(String::as_str).collect();
    let rows = limit_rows(l, order).into_iter().map(|w| {
        let mut row =
            vec![t(w.resets_at - forecast::WEEK), t(w.resets_at), format!("{:.1}", w.used), w.days_over().to_string()];
        for d in &w.days {
            row.extend([t(d.begin), format!("{:.2}", d.budget), d.used.map(|u| format!("{u:.2}")).unwrap_or_default()]);
        }
        row
    });
    ("limit-weeks".to_string(), csv(&head, rows))
}

/// The weeks in the order the list shows them (and the CSV has them). Equal ones:
/// the latest first, whichever way the sort goes.
pub(super) fn week_rows<'a>(l: &'a [Week], order: &Order) -> Vec<&'a Week> {
    let mut rows: Vec<&Week> = l.iter().collect();
    rows.sort_by(|a, b| {
        let o = match order.weeks {
            WeekSort::Recent => a.start.cmp(&b.start),
            WeekSort::Sessions => a.sessions.cmp(&b.sessions),
            WeekSort::Prompts => a.prompts.cmp(&b.prompts),
            WeekSort::Tokens => a.tokens.cmp(&b.tokens),
            WeekSort::Cost => a.cost.total_cmp(&b.cost),
            WeekSort::Working => a.working.cmp(&b.working),
        };
        let o = if order.weeks_desc { o.reverse() } else { o };
        o.then(b.start.cmp(&a.start))
    });
    rows
}

/// The days of the week that starts at `start`, e.g. `9 Nov – 15 Nov`, with the
/// year when it isn't this one (`this_week` starts the current week).
fn week_days(start: i64, this_week: i64, offsets: &dyn Fn(i64) -> i64) -> String {
    let end = crate::alerts::next_week(start, offsets);
    let days = format!("{} – {}", timefmt::local_date(start), timefmt::local_date(end - 1));
    // Local time's year, read off the date as text.
    let year = |t: i64| timefmt::rfc3339(t + offsets(t)).chars().take(4).collect::<String>();
    if year(end - 1) == year(this_week) { days } else { format!("{days} {}", year(end - 1)) }
}

/// A week in the list; `this_week` is the current week's start. The column the
/// list is sorted by has its label in the accent colour.
fn week_row(
    ui: &Ui,
    (x, y, w): (f32, f32, f32),
    week: &Week,
    this_week: i64,
    sort: WeekSort,
    offsets: &dyn Fn(i64) -> i64,
) -> Result<()> {
    let h = 48.0;
    if !ui.shown(y, h) {
        return Ok(());
    }
    let Some(c) = ui.c else { return Ok(()) };
    let pal = ui.pal;
    let cols = [
        (WeekSort::Sessions, t("sessions"), num(week.sessions.into())),
        (WeekSort::Prompts, t("prompts"), num(week.prompts.into())),
        (WeekSort::Tokens, t("tokens"), tokens(week.tokens)),
        (WeekSort::Cost, t("API value"), stats::dollars(week.cost)),
        (WeekSort::Working, t("Claude worked"), duration(week.working)),
    ];
    let col_w = 92.0;
    let text_w = w - 20.0 - cols.len() as f32 * col_w - 12.0;
    let title = ui.text(&week_days(week.start, this_week, offsets), 13.0, true, Some(text_w))?;
    c.text(&title, x + 10.0, y + 7.0, pal.text);
    let sub = if week.start == this_week {
        t("This week")
    } else if crate::alerts::next_week(week.start, offsets) == this_week {
        t("Last week")
    } else {
        ""
    };
    let sub = ui.text(sub, 12.0, false, Some(text_w))?;
    c.text(&sub, x + 10.0, y + 9.0 + title.height, pal.text_dim);
    for (i, (by, label, value)) in cols.iter().enumerate() {
        let right = x + w - 10.0 - (cols.len() - 1 - i) as f32 * col_w;
        let vt = ui.text(value, 13.0, true, None)?;
        let lt = ui.text(label, 11.0, false, None)?;
        c.text(&vt, right - vt.width, y + 7.0, pal.text);
        c.text(&lt, right - lt.width, y + 9.0 + vt.height, if *by == sort { pal.accent } else { pal.text_dim });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats_window::{Data, Page, export};

    #[test]
    fn sorts_weeks() {
        let week = |start: i64, prompts: u32, cost: f64| Week { start, prompts, cost, ..Week::default() };
        let l = [week(10, 5, 1.0), week(30, 9, 0.5), week(20, 5, 3.0)];
        let starts = |weeks: WeekSort, desc: bool| {
            week_rows(&l, &Order { weeks, weeks_desc: desc, ..Order::default() })
                .iter()
                .map(|w| w.start)
                .collect::<Vec<_>>()
        };
        assert_eq!(starts(WeekSort::Recent, true), [30, 20, 10]);
        assert_eq!(starts(WeekSort::Recent, false), [10, 20, 30]);
        // Equal prompts: the latest first, either way.
        assert_eq!(starts(WeekSort::Prompts, true), [30, 20, 10]);
        assert_eq!(starts(WeekSort::Prompts, false), [20, 10, 30]);
        assert_eq!(starts(WeekSort::Cost, true), [20, 10, 30]);
        // The CSV has them in the list's order.
        let order = Order { weeks: WeekSort::Cost, ..Order::default() };
        let (_, text) = export(&Page::Weeks, &Data::Weeks(l.to_vec()), "", &order, 0).unwrap();
        let first = text.lines().nth(1).unwrap_or_default().to_string();
        assert!(first.contains(",3.0000,"), "{first}");
    }
}
