//! The statistics' weeks, as on Windows: Monday to Sunday, each with what Claude did in it, or the
//! weekly limit's from reset to reset, each with what it used, day by day. Each way sorted and
//! saved as CSV on its own.

use super::format::{self, duration};
use super::statistics;
use crate::i18n::{f, t};
use adw::prelude::*;
use trayward_core::alerts::{self, Week};
use trayward_core::export as csv;
use trayward_core::forecast::{self, LimitWeek};
use trayward_core::lists::{LimitSort, WeekSort};
use trayward_core::transcripts::tokens;
use trayward_core::{os, stats, store, timefmt};

/// The weeks, Monday to Sunday and from reset to reset, as of `now`.
pub struct Weeks {
    /// As counted from the transcripts, and those the tray kept (whose transcripts may be gone).
    weeks: Vec<Week>,
    /// The weekly limit's: the current one as far as it is, those the tray kept, and those its
    /// readings still tell.
    limits: Vec<LimitWeek>,
    now: i64,
}

/// The weeks, newest first, both ways. The days of the limit's weeks are split as on Windows by
/// default (what's left spread over the days to come).
pub fn count_weeks() -> Weeks {
    let saved = store::read();
    let now = os::now_ms() / 1000;
    let split = forecast::DEFAULT_SPLIT;
    let weekly = saved.usage.and_then(|u| u.weekly);
    let current = forecast::current_limit_week(&saved.history, weekly, now, split, &timefmt::utc_offset);
    Weeks {
        weeks: alerts::all_weeks(&saved.weeks, stats::weeks(&statistics::roots(), &timefmt::offsets())),
        limits: forecast::all_limit_weeks(
            &saved.limit_weeks,
            current,
            &saved.history,
            now,
            split,
            &timefmt::utc_offset,
        ),
        now,
    }
}

/// The weeks, as on Windows: Monday to Sunday, each with what Claude did in it, or the weekly
/// limit's from reset to reset, each with what it used, day by day. Each way sorted and saved as
/// CSV on its own.
pub fn weeks_page(w: &Weeks) -> gtk::Widget {
    let stack = gtk::Stack::new();
    stack.add_named(&calendar_weeks(&w.weeks), Some("weeks"));
    stack.add_named(&limit_weeks(&w.limits, w.now), Some("limits"));
    let ways = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    ways.add_css_class("linked");
    ways.set_halign(gtk::Align::Center);
    ways.set_margin_top(18);
    let mut first: Option<gtk::ToggleButton> = None;
    for (name, label) in [("weeks", t("Monday to Sunday")), ("limits", t("Reset periods"))] {
        let button = gtk::ToggleButton::with_label(label);
        button.set_group(first.as_ref());
        let stack = stack.clone();
        button.connect_toggled(move |b| {
            if b.is_active() {
                stack.set_visible_child_name(name);
            }
        });
        ways.append(&button);
        first.get_or_insert(button);
    }
    if let Some(b) = &first {
        b.set_active(true);
    }
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.append(&ways);
    page.append(&stack);
    page.upcast()
}

/// What a way of counting the weeks says it is, over its `list`.
fn with_note(text: &str, list: gtk::Widget) -> gtk::Widget {
    let label = gtk::Label::builder().label(text).wrap(true).justify(gtk::Justification::Center).build();
    label.add_css_class("dim-label");
    label.set_margin_top(12);
    let both = gtk::Box::new(gtk::Orientation::Vertical, 0);
    both.append(&label);
    both.append(&list);
    both.upcast()
}

/// Every week, Monday to Sunday, the latest first: what the weekly summary says of it.
fn calendar_weeks(weeks: &[Week]) -> gtk::Widget {
    // Every week, as on Windows: one nothing was done in has its line too.
    let shown = weeks.to_vec();
    if shown.is_empty() {
        return adw::StatusPage::builder()
            .icon_name("x-office-calendar-symbolic")
            .title(t("No weeks yet"))
            .description(t("Claude Code's sessions show here once there are some."))
            .build()
            .upcast();
    }
    let offers = super::lists::List::plain()
        .sorted(WeekSort::Recent, trayward_core::lists::sort_weeks)
        .saved("weeks", csv::weeks);
    let list = super::lists::page(shown, offers, |w| {
        let title = format!("{} – {}", os::local_date(w.start), os::local_date(w.start + 6 * 86_400));
        let (prompts, sessions) = (format::prompts(w.prompts), format::sessions(w.sessions));
        let worked = f("Claude worked {0}", &[&duration(w.working)]);
        let about = [prompts, sessions, worked, stats::dollars(w.cost)].join(" · ");
        statistics::row(&title, Some(&about), &tokens(w.tokens))
    });
    with_note(t("Monday to Sunday; a week's numbers are saved once it's over"), list)
}

/// The weekly limit's weeks, from reset to reset, the latest first: what each used, its busiest
/// day, how many of its days went over their budgets, and its days as segments.
fn limit_weeks(limits: &[LimitWeek], now: i64) -> gtk::Widget {
    if limits.is_empty() {
        return adw::StatusPage::builder()
            .icon_name("x-office-calendar-symbolic")
            .title(t("No weekly limit data yet."))
            .description(t("They show once Trayward has read the weekly limit."))
            .build()
            .upcast();
    }
    let offers = super::lists::List::plain()
        .sorted(LimitSort::Recent, trayward_core::lists::sort_limit_weeks)
        .saved("limit-weeks", csv::limit_weeks);
    let list = super::lists::page(limits.to_vec(), offers, move |w| {
        use trayward_core::lists::{busiest_day, limit_week_dates, limit_week_note};
        let days = f("busiest day {0} · days over {1}", &[&busiest_day(w), &w.days_over()]);
        let row = statistics::row(&limit_week_dates(w), Some(&format!("{}\n{days}", limit_week_note(w, now))), "");
        row.set_subtitle_lines(2);
        row.add_suffix(&super::charts::days(w, now));
        let used = gtk::Label::new(Some(&format!("{:.0}%", w.used)));
        used.add_css_class("numeric");
        used.set_width_chars(5);
        used.set_xalign(1.0);
        used.set_tooltip_text(Some(t("used")));
        row.add_suffix(&used);
        row
    });
    with_note(t("From reset to reset: the weekly limit's use, day by day"), list)
}
