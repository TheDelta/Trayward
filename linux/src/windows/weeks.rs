//! The statistics' weeks, as on Windows: Monday to Sunday, each with what Claude did in it, or the
//! weekly limits' (Claude's and Codex's in one list) from reset to reset, each with what it used, day
//! by day. Each way sorted and saved as CSV on its own.

use super::format::{self, duration};
use super::signs;
use super::statistics;
use crate::i18n::{f, t};
use crate::prefs::Prefs;
use adw::prelude::*;
use trayward_core::alerts::{self, Week};
use trayward_core::export as csv;
use trayward_core::forecast::{self, LimitWeek};
use trayward_core::lists::{LimitSort, WeekSort};
use trayward_core::provider::Provider;
use trayward_core::transcripts::tokens;
use trayward_core::{os, stats, store, timefmt};

/// The weeks, Monday to Sunday and from reset to reset, as of `now`.
pub struct Weeks {
    /// As counted from the transcripts, and those the tray kept (whose transcripts may be gone).
    weeks: Vec<Week>,
    /// Each agent's weekly limit's (of those switched on, Claude's first): the current one as far as
    /// it is, those the tray kept, and those its readings still tell.
    limits: Vec<(Provider, Vec<LimitWeek>)>,
    now: i64,
}

/// The weeks, newest first, both ways. The days of the limit's weeks are split as
/// each agent's settings say.
pub fn count_weeks() -> Weeks {
    let saved = store::read();
    let now = os::now_ms() / 1000;
    Weeks {
        weeks: alerts::all_weeks(
            &saved.weeks,
            stats::weeks(&statistics::roots(), &timefmt::offsets()),
            stats::agent_on,
        ),
        limits: weeks_of_limits(&saved, &Prefs::load(), now),
        now,
    }
}

fn weeks_of_limits(saved: &store::Saved, prefs: &Prefs, now: i64) -> Vec<(Provider, Vec<LimitWeek>)> {
    let (claude, codex) = (saved.usage.and_then(|u| u.weekly), &saved.codex_limits);
    [
        (Provider::Claude, claude, &saved.history, &saved.limit_weeks),
        (Provider::Codex, codex.latest(), &codex.history, &codex.weeks),
    ]
    .into_iter()
    .filter(|(who, ..)| prefs.reads(*who))
    .map(|(who, weekly, readings, kept)| {
        let (split, offset) = (prefs.limits(who).split(), &timefmt::utc_offset);
        let current = forecast::current_limit_week(readings, weekly, now, split, offset);
        (who, forecast::all_limit_weeks(kept, current, readings, now, split, offset))
    })
    .filter(|(_, weeks)| !weeks.is_empty())
    .collect()
}

/// The weeks, as on Windows: Monday to Sunday, each with what Claude did in it, or the weekly
/// limits' from reset to reset, each with what it used, day by day. Each way sorted and saved as
/// CSV on its own.
pub fn weeks_page(w: &Weeks) -> gtk::Widget {
    let limits = if w.limits.is_empty() { no_limit_weeks() } else { limit_weeks(&w.limits, w.now) };
    let page = picked([(t("Monday to Sunday"), calendar_weeks(&w.weeks)), (t("Reset periods"), limits)]);
    page.set_margin_top(18);
    page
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
            .description(t("Sessions show here once there are some."))
            .build()
            .upcast();
    }
    let offers = super::lists::List::plain()
        .sorted(WeekSort::Recent, trayward_core::lists::sort_weeks)
        .saved("weeks", csv::weeks);
    let list = super::lists::page(shown, offers, |w| {
        let title = format!("{} – {}", os::local_date(w.start), os::local_date(w.start + 6 * 86_400));
        let (prompts, sessions) = (format::prompts(w.prompts), format::sessions(w.sessions));
        let worked = f("{0} working time", &[&duration(w.working)]);
        let mut about = [prompts, sessions, worked, stats::dollars(w.cost)].join(" · ");
        let wrote = by_agent(w);
        if wrote.len() > 1 {
            let wrote: Vec<String> = wrote.iter().map(|(who, n)| format!("{} {}", who.name(), tokens(*n))).collect();
            about = format!("{about}\n{}", wrote.join(" · "));
        }
        let row = statistics::row(&title, Some(&about), "");
        row.set_tooltip_text(w.mixed(stats::agent_on));
        row.set_subtitle_lines(3);
        row.add_suffix(&signs::signs(by_agent(w).into_iter().map(|(who, _)| who)));
        row.add_suffix(&statistics::number(&tokens(w.tokens)));
        row
    });
    with_note(t("Monday to Sunday; a week's numbers are saved once it's over"), list)
}

/// What each agent wrote in a week, the one that wrote the most first; none in a week kept before
/// this was counted.
fn by_agent(week: &Week) -> Vec<(Provider, u64)> {
    week.agents.iter().filter_map(|a| Some((a.who()?, a.tokens))).collect()
}

fn no_limit_weeks() -> gtk::Widget {
    adw::StatusPage::builder()
        .icon_name("x-office-calendar-symbolic")
        .title(t("No weekly limit data yet."))
        .description(t("They show once Trayward has read the weekly limit."))
        .build()
        .upcast()
}

/// The agents' weekly limits' weeks in one list, from reset to reset, the latest first: whose each
/// is, what it used, its busiest day, how many of its days went over their budgets, and its days as
/// segments.
fn limit_weeks(limits: &[(Provider, Vec<LimitWeek>)], now: i64) -> gtk::Widget {
    // Of several agents, each line of the file says whose it is.
    let several = limits.len() > 1;
    let kind = if matches!(limits, [(Provider::Codex, _)]) { "codex-limit-weeks" } else { "limit-weeks" };
    let offers =
        super::lists::List::plain().sorted(LimitSort::Recent, sort_limits).saved(kind, move |rows: &[&OneWeek]| {
            if several {
                return csv::agents_limit_weeks(&rows.iter().map(|(who, w)| (*who, w)).collect::<Vec<_>>());
            }
            csv::limit_weeks(&rows.iter().map(|(_, w)| w).collect::<Vec<_>>())
        });
    let all: Vec<OneWeek> = limits.iter().flat_map(|(who, weeks)| weeks.iter().map(|w| (*who, w.clone()))).collect();
    let list = super::lists::page(all, offers, move |(who, w)| {
        use trayward_core::lists::{busiest_day, limit_week_dates, limit_week_note};
        let days = f("busiest day {0} · days over {1}", &[&busiest_day(w), &w.days_over()]);
        let row = statistics::row(&limit_week_dates(w), Some(&format!("{}\n{days}", limit_week_note(w, now))), "");
        row.set_subtitle_lines(2);
        row.add_prefix(&signs::sign(*who));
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

/// An agent's limit's week.
type OneWeek = (Provider, LimitWeek);

/// Sorts a list of them as the core does.
fn sort_limits(rows: &mut [&OneWeek], by: LimitSort, desc: bool) {
    let all = rows.to_vec();
    let mut sorted: Vec<_> = all.iter().map(|(who, w)| (*who, w)).collect();
    trayward_core::lists::sort_agents_limit_weeks(&mut sorted, by, desc);
    for (slot, (_, week)) in rows.iter_mut().zip(sorted) {
        if let Some(row) = all.iter().find(|(_, w)| std::ptr::eq(w, week)) {
            *slot = row;
        }
    }
}

/// `pages`, one shown at a time: linked buttons with their names over them to pick by.
fn picked(pages: [(&str, gtk::Widget); 2]) -> gtk::Widget {
    let stack = gtk::Stack::new();
    let ways = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    ways.add_css_class("linked");
    ways.set_halign(gtk::Align::Center);
    let mut first: Option<gtk::ToggleButton> = None;
    for (label, page) in pages {
        stack.add_child(&page);
        let button = gtk::ToggleButton::with_label(label);
        button.set_group(first.as_ref());
        let stack = stack.clone();
        button.connect_toggled(move |b| {
            if b.is_active() {
                stack.set_visible_child(&page);
            }
        });
        ways.append(&button);
        first.get_or_insert(button);
    }
    if let Some(b) = &first {
        b.set_active(true);
    }
    let all = gtk::Box::new(gtk::Orientation::Vertical, 0);
    all.append(&ways);
    all.append(&stack);
    all.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::forecast::{Budget, Sample};
    use trayward_core::limits::Kept;
    use trayward_core::usage::{Limit, Usage};

    /// Each agent's weeks by its own readings and its own split; none of one that's off or that
    /// was never read.
    #[test]
    fn each_agents_limit_has_its_own_weeks() {
        let now = 1_800_000_000;
        let reading = |used, resets_at| Sample { at: now - 60, used, resets_at: Some(resets_at), plan: None };
        let (claude, codex) = (now + 2 * 86_400, now + 4 * 86_400);
        let saved = store::Saved {
            usage: Some(Usage { weekly: Some(Limit { used: 30.0, resets_at: Some(claude) }), ..Usage::default() }),
            history: vec![reading(30.0, claude)],
            codex_limits: Kept { history: vec![reading(70.0, codex)], weeks: Vec::new() },
            ..store::Saved::default()
        };
        let by_hand = Prefs { codex_daily_budget: Budget::Even, ..Prefs::default() };
        let of = |p: &Prefs| -> Vec<(Provider, i64, f64)> {
            let weeks = weeks_of_limits(&saved, p, now);
            weeks.iter().map(|(who, weeks)| (*who, weeks[0].resets_at, weeks[0].used)).collect()
        };
        assert_eq!(of(&by_hand), [(Provider::Claude, claude, 30.0), (Provider::Codex, codex, 70.0)]);
        assert_eq!(of(&Prefs { claude: false, ..Prefs::default() }), [(Provider::Codex, codex, 70.0)]);
        assert!(weeks_of_limits(&store::Saved::default(), &by_hand, now).is_empty());
        let charts = statistics::weeks_under_way(&saved, &by_hand, now);
        assert_eq!(
            charts.iter().map(|(who, c)| (*who, c.reset)).collect::<Vec<_>>(),
            [(Provider::Claude, Some(claude)), (Provider::Codex, Some(codex)),]
        );
        // A week that's over isn't the one under way.
        assert_eq!(statistics::weeks_under_way(&saved, &by_hand, claude + 1).len(), 1);
    }

    /// Both agents' weeks in one list, in one order; a calendar week says what each agent wrote.
    #[test]
    fn the_weeks_show_every_agent() {
        let week = |who, resets_at, used| (who, LimitWeek { resets_at, used, ..LimitWeek::default() });
        let all =
            [week(Provider::Claude, 300, 10.0), week(Provider::Claude, 100, 90.0), week(Provider::Codex, 200, 50.0)];
        let order = |by, desc| {
            let mut rows: Vec<&OneWeek> = all.iter().collect();
            sort_limits(&mut rows, by, desc);
            rows.iter().map(|(who, w)| (*who, w.resets_at)).collect::<Vec<_>>()
        };
        let (claude, codex) = (Provider::Claude, Provider::Codex);
        assert_eq!(order(LimitSort::Recent, true), [(claude, 300), (codex, 200), (claude, 100)]);
        assert_eq!(order(LimitSort::Recent, false), [(claude, 100), (codex, 200), (claude, 300)]);
        let part = |agent: &str, tokens| alerts::AgentWeek { agent: agent.into(), tokens, ..Default::default() };
        let w = Week { agents: vec![part("codex", 9), part("claude", 4), part("newer", 1)], ..Week::default() };
        assert_eq!(by_agent(&w), [(codex, 9), (claude, 4)], "none this version doesn't know");
        assert!(by_agent(&Week::default()).is_empty());
    }
}
