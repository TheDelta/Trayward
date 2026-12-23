//! The settings' Limits page, as on Windows: the warnings and their levels, when a limit counts
//! down, which limits show, and how the week is split into its days (`forecast.rs` in the core).

use super::settings::Settings;
use crate::i18n::{f, t};
use crate::prefs::{COUNTDOWN_AT, Prefs, WARN_FIVE_HOUR, WARN_WEEKLY};
use adw::prelude::*;
use std::rc::Rc;
use trayward_core::forecast::{Budget, DAY_BUDGET_MAX, DayBudgets, budgets_line, own_budgets};
use trayward_core::status::Tone;
use trayward_core::timefmt;

/// A percentage as a choice: `80 %`, or Off for 0.
pub(super) fn level(v: u8) -> String {
    if v == 0 { t("Off").to_string() } else { format!("{v} %") }
}

/// The page.
pub fn page(s: &Settings) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.add(&warnings(s));
    page.add(&shown(s));
    page.add(&budget(s));
    page
}

fn warnings(s: &Settings) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(t("Notifications")).build();
    group.add(&s.choice(
        t("Weekly limit"),
        t("A notification at this level, and again at 95 %"),
        &WARN_WEEKLY,
        |p| p.warn_weekly,
        level,
        |p, v| p.warn_weekly = v,
    ));
    group.add(&s.choice(
        t("5-hour limit"),
        t("A notification at this level"),
        &WARN_FIVE_HOUR,
        |p| p.warn_five_hour,
        level,
        |p, v| p.warn_five_hour = v,
    ));
    group.add(&s.switch(
        t("Pace"),
        t("A notification when your pace would use up the week before it resets"),
        |p| p.warn_pace,
        |p, v| p.warn_pace = v,
    ));
    group.add(&s.switch(
        t("Free again"),
        t("A notification when a limit that was at 80 % or more resets"),
        |p| p.notify_free,
        |p, v| p.notify_free = v,
    ));
    group.add(&s.switch(
        t("Weekly summary"),
        t("A notification on Monday morning about last week"),
        |p| p.week_summary,
        |p, v| p.week_summary = v,
    ));
    group
}

fn shown(s: &Settings) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(t("What's shown")).build();
    group.add(&s.choice(
        t("Countdown"),
        t("In the top bar, the time until the reset instead of the percentage, from this level"),
        &COUNTDOWN_AT,
        |p| p.countdown_at,
        level,
        |p, v| p.countdown_at = v,
    ));
    group.add(&s.switch(t("Fable limit"), t("Shown when your plan has one"), |p| p.fable, |p, v| p.fable = v));
    group.add(&s.switch(
        t("Simulate a 5-hour limit"),
        t("On plans without one: a day's share of the week"),
        |p| p.simulate_five_hour,
        |p, v| p.simulate_five_hour = v,
    ));
    group
}

/// The daily budget: adaptive or even, and the days with a budget of their own.
fn budget(s: &Settings) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(t("Daily budget"))
        .description(t("How the weekly limit is split into its days, in the flyout and for the pace"))
        .build();
    group.add(&s.choice(
        t("Days"),
        t("Adaptive: what a day leaves goes to the days after it. Even: a seventh each."),
        &[Budget::Adaptive, Budget::Even],
        |p| p.daily_budget,
        |b| {
            match b {
                Budget::Adaptive => t("Adaptive"),
                Budget::Even => t("Even"),
            }
            .to_string()
        },
        |p, v| p.daily_budget = v,
    ));
    group.add(&own_days(s));
    group
}

/// A percentage typed for a day: none when it's empty (the day shares the rest), an error when it's
/// no number up to 100.
fn typed(text: &str) -> Result<Option<u8>, ()> {
    match text.trim().trim_end_matches('%').trim() {
        "" => Ok(None),
        n => n.parse().ok().filter(|n| *n <= DAY_BUDGET_MAX).map(Some).ok_or(()),
    }
}

/// `budgets` with day `d` (0: Monday) set to `value`.
fn with_day(budgets: Option<DayBudgets>, d: usize, value: Option<u8>) -> Option<DayBudgets> {
    let mut days = budgets.unwrap_or_default();
    if let Some(day) = days.get_mut(d) {
        *day = value;
    }
    own_budgets(days)
}

fn day_text(p: &Prefs, d: usize) -> String {
    p.day_budgets.and_then(|b| b.get(d).copied().flatten()).map(|v| v.to_string()).unwrap_or_default()
}

/// The days' own budgets: a field for each weekday, and all automatic again.
fn own_days(s: &Settings) -> adw::ExpanderRow {
    /// A Monday at noon: the weekdays' names, whatever the time zone.
    const A_MONDAY: i64 = 4 * 86_400 + 12 * 3600;
    let all = adw::ExpanderRow::builder().title(t("Days of their own")).build();
    let warns = gtk::Image::from_icon_name("dialog-warning-symbolic");
    warns.add_css_class("warning");
    all.add_suffix(&warns);
    let auto = gtk::Button::builder().label(t("All automatic")).valign(gtk::Align::Center).build();
    let (row, icon, button) = (all.downgrade(), warns.downgrade(), auto.downgrade());
    let say: Rc<dyn Fn(&Prefs)> = Rc::new(move |p| {
        if let (Some(row), Some(icon), Some(button)) = (row.upgrade(), icon.upgrade(), button.upgrade()) {
            let line = budgets_line(p.day_budgets);
            icon.set_visible(line.tone == Tone::Warn);
            button.set_sensitive(p.day_budgets.is_some());
            // The core's line for none is about "Adaptive", which is a row of its own here.
            let none = p.day_budgets.is_none();
            row.set_subtitle(if none { t("None set: each shares the week") } else { &line.text });
        }
    });
    say(&s.get());
    let mut fields = Vec::new();
    for d in 0..7 {
        let name = timefmt::weekday(A_MONDAY + i64::try_from(d).unwrap_or(0) * 86_400);
        let field = adw::EntryRow::builder()
            .title(f("{0}: percent of the week; empty: shares the rest", &[&name]))
            .text(day_text(&s.get(), d))
            .input_purpose(gtk::InputPurpose::Digits)
            .show_apply_button(true)
            .build();
        let (me, say) = (s.clone(), say.clone());
        field.connect_apply(move |field| {
            let Ok(value) = typed(&field.text()) else {
                field.add_css_class("error");
                me.toast(&f("A number from 0 to {0}, or nothing", &[&DAY_BUDGET_MAX]));
                return;
            };
            field.remove_css_class("error");
            let (back, again, kept) = (field.downgrade(), say.clone(), me.clone());
            me.change(
                |p| p.day_budgets = with_day(p.day_budgets, d, value),
                move || {
                    if let Some(field) = back.upgrade() {
                        field.set_text(&day_text(&kept.get(), d));
                    }
                    again(&kept.get());
                },
            );
            say(&me.get());
        });
        all.add_row(&field);
        fields.push(field);
    }
    let me = s.clone();
    auto.connect_clicked(move |_| {
        let (again, kept, back) = (say.clone(), me.clone(), fields.clone());
        me.change(
            |p| p.day_budgets = None,
            move || {
                for (d, field) in back.iter().enumerate() {
                    field.set_text(&day_text(&kept.get(), d));
                }
                again(&kept.get());
            },
        );
        for field in &fields {
            field.remove_css_class("error");
            field.set_text("");
        }
        say(&me.get());
    });
    all.add_suffix(&auto);
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::i18n::{self, Choice};

    #[test]
    fn names_the_levels() {
        i18n::set(Choice::English);
        assert_eq!((level(0).as_str(), level(80).as_str()), ("Off", "80 %"));
        i18n::set(Choice::German);
        assert_eq!(level(0), "Aus");
        i18n::set(Choice::English);
    }

    #[test]
    fn a_days_budget_is_a_percentage_or_nothing() {
        assert_eq!(typed(" 20 % "), Ok(Some(20)));
        assert_eq!((typed(""), typed("0"), typed("100")), (Ok(None), Ok(Some(0)), Ok(Some(100))));
        assert!(["101", "-1", "a", "1.5"].iter().all(|bad| typed(bad).is_err()));
        let one = with_day(None, 5, Some(0));
        assert_eq!(one, Some([None, None, None, None, None, Some(0), None]));
        assert_eq!(with_day(one, 5, None), None, "the last one gone: all share again");
        assert_eq!(day_text(&Prefs { day_budgets: one, ..Prefs::default() }, 5), "0");
        assert_eq!(day_text(&Prefs::default(), 5), "");
    }
}
