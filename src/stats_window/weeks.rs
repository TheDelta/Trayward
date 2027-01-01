//! The weeks page: every week from Monday to Sunday, or the weekly limit's weeks
//! from reset to reset.

use crate::alerts::{AgentWeek, Week};
use crate::forecast;
use crate::i18n::{f, t};
use crate::provider::Provider;
use crate::stats;
use crate::timefmt;
use crate::transcripts::tokens;
use windows::core::Result;

use super::lists::{indices, sort_items};
use super::ui::{Ui, duration, header, num, plural};
use super::{Action, AgentLimits, DOWNLOAD, LimitSort, MARK_W, Order, View, W, WeekSort, X0, memo};
use trayward_core::lists;
use trayward_core::lists::Order as _;

/// Every week, the latest first: what the weekly summary says of it. This week
/// is counted as far as it is; weeks that are over show as they were saved.
pub(super) fn weeks_page(ui: &Ui, v: &View, l: &[Week], y: f32) -> Result<f32> {
    let by_reset = v.order.weeks_by_reset;
    let weeks: usize = v.m.limits.iter().map(|l| l.weeks.len()).sum();
    let subtitle = if by_reset {
        f(
            "{0} · {1}",
            &[
                &plural(weeks as u64, "{0} week", "{0} weeks"),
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
    let sorts = sort_items(WeekSort::ORDERS, o.weeks, o.weeks_desc, WeekSort::label, Action::SortWeeks);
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
/// many of its days went over their budgets, and its days as segments. Every agent's in one
/// list, each with its agent's sign.
fn limit_weeks_list(ui: &Ui, v: &View, mut y: f32) -> Result<f32> {
    let o = v.order;
    let sorts = sort_items(LimitSort::ORDERS, o.limits, o.limits_desc, LimitSort::label, Action::SortLimits);
    y = ui.sort_row(y, t("Sort by"), &sorts)?;
    let rows = limit_rows(&v.m.limits, &o);
    if rows.is_empty() {
        let note = ui.text(t("No weekly limit data yet."), 12.0, false, None)?;
        if let Some(c) = ui.c {
            c.text(&note, X0 + 10.0, y + 8.0, ui.pal.text_dim);
        }
        return Ok(y + 8.0 + note.height);
    }
    for (who, w) in rows {
        limit_week_row(ui, (X0, y, W), (who, w), v.m.now, o.limits)?;
        y += 50.0;
    }
    Ok(y)
}

/// The limit's weeks in the order the list shows them (and the CSV has them).
pub(super) fn limit_rows<'a>(l: &'a [AgentLimits], order: &Order) -> Vec<(Provider, &'a forecast::LimitWeek)> {
    let mut rows: Vec<_> = l.iter().flat_map(|l| l.weeks.iter().map(|w| (l.who, w))).collect();
    lists::sort_agents_limit_weeks(&mut rows, order.limits, order.limits_desc);
    rows
}

/// One of the limit's weeks: its dates, then its days as segments, each filled by
/// what its day used of its budget (green within it, yellow over it, darker
/// beyond it; pointing at one says how much), then its numbers.
fn limit_week_row(
    ui: &Ui,
    (x, y, w): (f32, f32, f32),
    (who, week): (Provider, &forecast::LimitWeek),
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
    let cols = [
        (LimitSort::Used, t("used"), format!("{:.0}%", week.used)),
        (LimitSort::Busiest, t("busiest day"), lists::busiest_day(week)),
        (LimitSort::DaysOver, t("days over"), week.days_over().to_string()),
    ];
    let title = ui.text(&lists::limit_week_dates(week), 13.0, true, Some(text_w - MARK_W))?;
    ui.mark(who, x + 10.0, y + 7.0 + title.height / 2.0)?;
    c.text(&title, x + 10.0 + MARK_W, y + 7.0, pal.text);
    let sub = ui.text(&lists::limit_week_note(week, now), 12.0, false, Some(text_w - MARK_W))?;
    c.text(&sub, x + 10.0 + MARK_W, y + 9.0 + title.height, pal.text_dim);
    // The days: a segment each, its weekday's letter under it; today outlined.
    let seg_y = y + 14.0;
    for (i, d) in week.days.iter().enumerate() {
        let sx = bar_x + i as f32 * (seg_w + seg_gap);
        c.fill_round_rect(sx, seg_y, seg_w, seg_h, seg_h / 2.0, pal.track);
        let over = d.over();
        let fill = d.fill() as f32;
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
        let name = timefmt::weekday(d.middle());
        let letter = ui.text(&name.chars().next().map(String::from).unwrap_or_default(), 10.0, false, None)?;
        c.text(
            &letter,
            sx + (seg_w - letter.width) / 2.0,
            seg_y + seg_h + 3.0,
            if over { pal.warn } else { pal.text_dim },
        );
        if mouse.is_some_and(|(mx, _)| mx >= sx - seg_gap / 2.0 && mx < sx + seg_w + seg_gap / 2.0) {
            let (title, line) = lists::limit_day_tip(d, now);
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

/// The limits' weeks as CSV, in the list's order (the core's `export`), and the file's name, made as
/// every list's is. Of several agents, each line says whose it is.
pub(super) fn limit_csv(l: &[AgentLimits], order: &Order, now: i64) -> (String, String) {
    use trayward_core::export as csv;
    let rows = limit_rows(l, order);
    let text = match l {
        [_, _, ..] => csv::agents_limit_weeks(&rows),
        _ => csv::limit_weeks(&rows.iter().map(|(_, w)| *w).collect::<Vec<_>>()),
    };
    let list = if matches!(l, [one] if one.who == Provider::Codex) { "codex-limit-weeks" } else { "limit-weeks" };
    (csv::file_name(list, now), text)
}

/// The weeks in the order the list shows them (and the CSV has them).
pub(super) fn week_rows<'a>(l: &'a [Week], order: &Order) -> Vec<&'a Week> {
    let mut rows: Vec<&Week> = l.iter().collect();
    lists::sort_weeks(&mut rows, order.weeks, order.weeks_desc);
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
    let mouse = ui.zone(x, y, w, h);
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
        (WeekSort::Working, t("Time working"), duration(week.working)),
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
    let sub = ui.text(sub, 12.0, false, None)?;
    let sub_y = y + 9.0 + title.height;
    c.text(&sub, x + 10.0, sub_y, pal.text_dim);
    // Each agent's sign and, of several, the tokens it wrote.
    let mut ax = x + 10.0 + if sub.width > 0.0 { sub.width + 10.0 } else { 0.0 };
    let parts: Vec<_> = week.agents.iter().filter_map(|a| Some((a.who()?, a))).collect();
    for (who, a) in &parts {
        let wrote = if parts.len() > 1 { tokens(a.tokens) } else { String::new() };
        let wrote = ui.text(&wrote, 12.0, false, None)?;
        // (As many as there's room for: pointing at the week tells all of them.)
        if ax + MARK_W + wrote.width > x + 10.0 + text_w {
            break;
        }
        ax += ui.mark(*who, ax, sub_y + sub.height / 2.0)?;
        c.text(&wrote, ax, sub_y, pal.text_dim);
        ax += wrote.width + 10.0;
    }
    if mouse.is_some() && !parts.is_empty() {
        let line = |(who, a): &(Provider, &AgentWeek)| {
            let prompts = plural(a.prompts.into(), "{0} prompt", "{0} prompts");
            format!(
                "{}: {prompts} · {} · {}",
                who.name(),
                f("{0} tokens", &[&tokens(a.tokens)]),
                stats::dollars(a.cost)
            )
        };
        ui.tip(x + 10.0, y + h, t("By agent").to_string(), parts.iter().map(line).collect());
    } else if let Some(note) = week.mixed(stats::agent_on).filter(|_| mouse.is_some()) {
        ui.tip(x + 10.0, y + h, note.to_string(), Vec::new());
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
