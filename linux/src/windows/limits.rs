//! The settings' Limits page, as on Windows: whose limits the top bar shows, when a limit counts
//! down, and for each agent that's switched on, apart from the other's (`limits.rs` in the core): the
//! warnings and their levels, and how its week is split into its days (`forecast.rs`).

use super::settings::Settings;
use crate::i18n::{f, t};
use crate::prefs::{COUNTDOWN_AT, Prefs, TopBar, WARN_FIVE_HOUR, WARN_WEEKLY};
use adw::prelude::*;
use std::rc::Rc;
use trayward_core::forecast::{Budget, DAY_BUDGET_MAX, DayBudgets, budgets_line, own_budgets};
use trayward_core::limits::AGENTS;
use trayward_core::provider::Provider;
use trayward_core::status::Tone;
use trayward_core::timefmt;

/// An agent's own settings.
type Own = trayward_core::limits::Settings;

/// A percentage as a choice: `80 %`, or Off for 0.
pub(super) fn level(v: u8) -> String {
    if v == 0 { t("Off").to_string() } else { format!("{v} %") }
}

/// The page.
pub fn page(s: &Settings) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    page.add(&shown(s));
    for who in AGENTS {
        for group in [warnings(s, who), budget(s, who)] {
            s.visible_while(&group, move |p| p.reads(who));
            page.add(&group);
        }
    }
    page
}

/// A switch for one of `who`'s own settings.
fn own_switch(
    s: &Settings,
    who: Provider,
    (title, subtitle): (&str, &str),
    get: fn(&Own) -> bool,
    set: fn(&mut Own, bool),
) -> adw::SwitchRow {
    s.switch(title, subtitle, move |p| get(&p.limits(who)), move |p, v| p.change_limits(who, |l| set(l, v)))
}

/// A choice for one of `who`'s own settings.
fn own_choice<T: Copy + PartialEq + 'static>(
    s: &Settings,
    who: Provider,
    (title, subtitle): (&str, &str),
    choices: &'static [T],
    name: fn(T) -> String,
    get: fn(&Own) -> T,
    set: fn(&mut Own, T),
) -> adw::ComboRow {
    let change = move |p: &mut Prefs, v| p.change_limits(who, |l| set(l, v));
    s.choice(title, subtitle, choices, move |p| get(&p.limits(who)), name, change)
}

/// When `who`'s limits warn.
fn warnings(s: &Settings, who: Provider) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(f("{0}: notifications", &[&who.short_name()])).build();
    group.add(&own_choice(
        s,
        who,
        (t("Weekly limit"), t("A notification at this level, and again at 95 %")),
        &WARN_WEEKLY,
        level,
        |l| l.warn_weekly,
        |l, v| l.warn_weekly = v,
    ));
    group.add(&own_choice(
        s,
        who,
        (t("5-hour limit"), t("A notification at this level")),
        &WARN_FIVE_HOUR,
        level,
        |l| l.warn_five_hour,
        |l, v| l.warn_five_hour = v,
    ));
    group.add(&own_switch(
        s,
        who,
        (t("Pace"), t("A notification when your pace would use up the week before it resets")),
        |l| l.warn_pace,
        |l, v| l.warn_pace = v,
    ));
    group.add(&own_switch(
        s,
        who,
        (t("Free again"), t("A notification when a limit that was at 80 % or more resets")),
        |l| l.notify_free,
        |l, v| l.notify_free = v,
    ));
    group
}

/// What the agents share.
fn shown(s: &Settings) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(t("What's shown")).build();
    let top = s.choice(
        t("In the top bar"),
        t("Whose limits the icon and the numbers next to it show; with both, the icon shows Claude's"),
        &TopBar::ALL,
        |p| p.top_bar,
        |top| {
            match top {
                TopBar::All => t("Claude and Codex"),
                TopBar::Claude => Provider::Claude.short_name(),
                TopBar::Codex => Provider::Codex.short_name(),
            }
            .to_string()
        },
        |p, v| p.top_bar = v,
    );
    // One alone is what shows.
    s.visible_while(&top, |p| AGENTS.iter().all(|who| p.reads(*who)));
    group.add(&top);
    group.add(&s.choice(
        t("Countdown"),
        t("In the top bar, the time until the reset instead of the percentage, from this level"),
        &COUNTDOWN_AT,
        |p| p.countdown_at,
        level,
        |p, v| p.countdown_at = v,
    ));
    let fable = s.switch(t("Fable limit"), t("Shown when your plan has one"), |p| p.fable, |p, v| p.fable = v);
    s.visible_while(&fable, |p| p.claude);
    group.add(&fable);
    group.add(&s.switch(
        t("Weekly summary"),
        t("A notification on Monday morning about last week"),
        |p| p.week_summary,
        |p, v| p.week_summary = v,
    ));
    group
}

/// `who`'s daily budget: adaptive or even, and the days with a budget of their own.
fn budget(s: &Settings, who: Provider) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(f("{0}: daily budget", &[&who.short_name()]))
        .description(t("How the weekly limit is split into its days, in the flyout and for the pace"))
        .build();
    group.add(&own_choice(
        s,
        who,
        (t("Days"), t("Adaptive: what a day leaves goes to the days after it. Even: a seventh each.")),
        &[Budget::Adaptive, Budget::Even],
        |b| {
            match b {
                Budget::Adaptive => t("Adaptive"),
                Budget::Even => t("Even"),
            }
            .to_string()
        },
        |l| l.daily_budget,
        |l, v| l.daily_budget = v,
    ));
    group.add(&own_days(s, who));
    group.add(&own_switch(
        s,
        who,
        (t("Simulate a 5-hour limit"), t("On plans without one: a day's share of the week")),
        |l| l.simulate_five_hour,
        |l, v| l.simulate_five_hour = v,
    ));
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

fn day_text(p: &Prefs, who: Provider, d: usize) -> String {
    p.limits(who).day_budgets.and_then(|b| b.get(d).copied().flatten()).map(|v| v.to_string()).unwrap_or_default()
}

/// `who`'s days' own budgets: a field for each weekday, and all automatic again.
fn own_days(s: &Settings, who: Provider) -> adw::ExpanderRow {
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
            let days = p.limits(who).day_budgets;
            let line = budgets_line(days);
            icon.set_visible(line.tone == Tone::Warn);
            button.set_sensitive(days.is_some());
            // The core's line for none is about "Adaptive", which is a row of its own here.
            let none = days.is_none();
            row.set_subtitle(if none { t("None set: each shares the week") } else { &line.text });
        }
    });
    say(&s.get());
    let mut fields = Vec::new();
    for d in 0..7 {
        let name = timefmt::weekday(A_MONDAY + i64::try_from(d).unwrap_or(0) * 86_400);
        let field = adw::EntryRow::builder()
            .title(f("{0}: percent of the week; empty: shares the rest", &[&name]))
            .text(day_text(&s.get(), who, d))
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
                |p| p.change_limits(who, |l| l.day_budgets = with_day(l.day_budgets, d, value)),
                move || {
                    if let Some(field) = back.upgrade() {
                        field.set_text(&day_text(&kept.get(), who, d));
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
            |p| p.change_limits(who, |l| l.day_budgets = None),
            move || {
                for (d, field) in back.iter().enumerate() {
                    field.set_text(&day_text(&kept.get(), who, d));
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
        // Each agent's are its own.
        let p = Prefs { codex_day_budgets: one, ..Prefs::default() };
        assert_eq!((day_text(&p, Provider::Codex, 5).as_str(), day_text(&p, Provider::Claude, 5).as_str()), ("0", ""));
    }
}
