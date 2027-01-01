//! What the flyout says beyond its numbers, the same in both apps' (Windows' own drawing,
//! `src/flyout.rs`, and GNOME's, `linux/src/flyout.rs`): the week's forecast, what a day of the
//! weekly bar used of its budget, how many sessions stand how, a prompt cache's time left.

use crate::extensions::{Extension, State, Value};
use crate::forecast;
use crate::forge::{Change, Checks};
use crate::i18n::{f, t};
use crate::sessions::Status;
use crate::timefmt;

/// The colour of a tooltip's line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Dim,
    Good,
    Warn,
    Bad,
}

/// A percentage of the week with one decimal (days use a few percent).
pub fn pct(v: f64) -> String {
    format!("{v:.1}%")
}

/// A number with one decimal, without a trailing ".0".
pub fn dec(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map_or_else(|| s.clone(), str::to_string)
}

/// What the tooltip of day `i` of the weekly bar says: its name, and when it
/// runs if that isn't midnight to midnight; its budget; what it used, green
/// within the budget (with what it saved), yellow over today's pace, red over
/// the budget; then the week after it: what the days up to it saved or
/// overspent together, against an even spread.
pub fn day_tip(plan: &forecast::Plan, i: usize, name: &str) -> (String, String, Vec<(String, Tone)>) {
    let d = plan.days[i];
    let title = if i == plan.today { f("{0} · today", &[&name]) } else { name.to_string() };
    // A day with hours of the day before or after it (the reset isn't at midnight): when it runs.
    let note = if (d.end - d.begin - 86_400).abs() > 3600 {
        let begin = timefmt::local_time(d.begin, true);
        let begin = begin.strip_prefix(name).map_or(begin.as_str(), str::trim_start);
        format!("({} – {})", begin, timefmt::local_time(d.end, true))
    } else {
        String::new()
    };
    let mut lines = vec![(f("Daily budget {0} of the week", &[&pct(d.budget)]), Tone::Dim)];
    match (d.used, i.cmp(&plan.today)) {
        (_, std::cmp::Ordering::Greater) if plan.budget == forecast::Budget::Adaptive => {
            lines.push((t("Like today's until today ends, then from what's left").to_string(), Tone::Dim));
        }
        (_, std::cmp::Ordering::Greater) => {}
        (Some(used), _) => {
            let fast = i == plan.today && plan.today_over_pace();
            let ink = match (d.over(), fast) {
                (true, _) => Tone::Bad,
                (false, true) => Tone::Warn,
                (false, false) => Tone::Good,
            };
            let used_line = if d.over() {
                f("Used {0} ({1} over its budget)", &[&pct(used), &pct(used - d.budget)])
            } else if i == plan.today {
                f("Used {0} ({1} left for today)", &[&pct(used), &pct(d.budget - used)])
            } else if used < d.budget - 0.05 {
                f("Used {0} ({1} under its budget)", &[&pct(used), &pct(d.budget - used)])
            } else {
                f("Used {0}", &[&pct(used)])
            };
            lines.push((used_line, ink));
            if fast && !d.over() {
                let ahead = d.ahead(plan.now).unwrap_or(0.0);
                lines.push((f("Over pace: {0} more than even by now", &[&pct(ahead)]), Tone::Warn));
            }
            if let Some(week) = plan.week_after(i) {
                // Rounds to 0.0 %: on pace.
                let even = week.abs() < 0.05;
                let mut line = match (i == plan.today, even, week > 0.0) {
                    (false, true, _) => t("Week after this day: on pace").to_string(),
                    (false, false, false) => f("Week after this day: {0} under pace", &[&pct(-week)]),
                    (false, false, true) => f("Week after this day: {0} over pace", &[&pct(week)]),
                    (true, true, _) => t("Week so far: on pace").to_string(),
                    (true, false, false) => f("Week so far: {0} under pace", &[&pct(-week)]),
                    (true, false, true) => f("Week so far: {0} over pace", &[&pct(week)]),
                };
                // Over its budget, but the days before had saved enough.
                if d.over() && week < 0.05 {
                    line = f("{0}, evened out", &[&line]);
                }
                let ink = match (even, week > 0.0) {
                    (true, _) => Tone::Dim,
                    (false, false) => Tone::Good,
                    (false, true) => Tone::Warn,
                };
                lines.push((line, ink));
            }
            // Why today isn't green, though it keeps to its budget.
            if let Some(at) = plan.runs_out_at().filter(|_| i == plan.today) {
                lines.push((f("At this week's pace: 100% {0}", &[&timefmt::local_time(at, true)]), Tone::Warn));
            }
        }
        (None, _) => lines.push((t("Use unknown: no reading from before the day began").to_string(), Tone::Dim)),
    }
    (title, note, lines)
}

/// The colour of day `i`'s part of the weekly bar, in both styles: the day by itself,
/// green within its budget, yellow over it, red over it on a week that runs out. Today is
/// yellow too when it's ahead of its pace, or the week's pace uses the limit up before the
/// reset. Not the week's pace for all of them: a day before that kept to its budget stays green.
pub fn day_tone(plan: &forecast::Plan, i: usize) -> Tone {
    let over = plan.days[i].over();
    if over && plan.standing() == forecast::Pace::Out {
        Tone::Bad
    } else if over || (i == plan.today && (plan.today_over_pace() || plan.runs_out_at().is_some())) {
        Tone::Warn
    } else {
        Tone::Good
    }
}

/// Where in a day's part of the weekly bar its budget ends, 0 to 1, when it used more:
/// in both styles a day over its budget is filled to what it used.
pub fn over_from(d: &forecast::Day) -> Option<f32> {
    d.used.filter(|u| d.over() && *u > 0.0).map(|u| (d.budget.max(0.0) / u).clamp(0.0, 1.0) as f32)
}

/// The colour of today's use next to the weekly limit's name: yellow from 90 %
/// of its daily budget or over its pace, red over its budget.
pub fn today_tone(plan: &forecast::Plan) -> Tone {
    let d = plan.today_day();
    if d.over() {
        Tone::Bad
    } else if plan.today_over_pace() || d.share().is_some_and(|s| s >= 90.0) {
        Tone::Warn
    } else {
        Tone::Dim
    }
}

/// The colour of how the week stands: green on an even pace, yellow over it,
/// red when it runs out before the reset.
pub fn pace_tone(p: forecast::Pace) -> Tone {
    match p {
        forecast::Pace::Under => Tone::Good,
        forecast::Pace::Over => Tone::Warn,
        forecast::Pace::Out => Tone::Bad,
    }
}

/// Today's use of its budget, for the tooltip, and whether that's too much (over the budget, or
/// over its pace by now): `3.2 % of 14 % daily budget`.
pub fn day_budget(plan: &forecast::Plan) -> (String, bool) {
    let day = plan.today_day();
    let pct = |v: f64| if v < 9.95 { format!("{v:.1} %") } else { format!("{v:.0} %") };
    let fast = plan.today_over_pace();
    let budget = pct(day.budget);
    let line = match day.used {
        Some(used) if day.over() => {
            f("{0} of {1} daily budget · {2} over", &[&pct(used), &budget, &pct(used - day.budget)])
        }
        Some(used) if fast => f("{0} of {1} daily budget · over pace", &[&pct(used), &budget]),
        Some(used) => f("{0} of {1} daily budget", &[&pct(used), &budget]),
        None => f("{0} daily budget", &[&budget]),
    };
    (line, day.over() || fast)
}

/// The forecast under the weekly bar, with the pace whose colour it takes
/// (none: plain): this week's use per day and where it ends at the reset, or,
/// early in the week, the past weeks'.
pub fn prediction(plan: &forecast::Plan) -> (String, Option<forecast::Pace>) {
    use forecast::Pace;
    let Some(pace) = plan.pace else {
        return (t("Prediction: after a few hours of history").to_string(), None);
    };
    let rate = dec(pace);
    let head = if plan.this_week {
        f("Prediction: {0}%/day", &[&rate])
    } else {
        f("Prediction: ~{0}%/day (past weeks)", &[&rate])
    };
    let (line, tone) = match (plan.full_at, plan.at_reset) {
        (Some(full), _) => (
            f("{0} · 100% {1}", &[&head, &timefmt::local_time(full, true)]),
            Some(if plan.this_week { plan.standing().max(Pace::Over) } else { Pace::Over }),
        ),
        (None, Some(at)) => (f("{0} · ~{1}% at the reset", &[&head, &format!("{at:.0}")]), None),
        (None, None) => (head, None),
    };
    match (plan.this_week, plan.past_pace) {
        (true, Some(past)) => (f("{0} (past weeks: ~{1}%/day)", &[&line, &dec(past)]), tone),
        _ => (line, tone),
    }
}

/// "1 agent", "3 agents": a session's subagents where there's little room (the taskbar).
pub fn agents_label(n: usize) -> String {
    if n == 1 { t("1 agent").to_string() } else { f("{0} agents", &[&n]) }
}

/// "1 subagent", "3 subagents": the badge of a session's row.
pub fn subagents_label(n: usize) -> String {
    if n == 1 { t("1 subagent").to_string() } else { f("{0} subagents", &[&n]) }
}

/// Time left on a cache: `52m`, then `4:09` in the last ten minutes.
pub fn cache_time(secs: i64) -> String {
    if secs > crate::sessions::CACHE_WARN_SECS {
        format!("{}m", (secs + 59) / 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

/// `n` in the text for one or for several. Where English has the same words for both, the one for
/// several ends with a space: it's a text of its own for the translation (German "arbeitet",
/// "arbeiten").
fn one_or_many(one: &'static str, many: &'static str, n: usize) -> String {
    f(if n == 1 { one } else { many }, &[&n]).trim_end().to_string()
}

/// A provider's limits in one line, for its collapsed section: `Weekly 41% · 5-hour 18%`, a single
/// one without its name; and the highest of them, which colours the line.
pub fn limits_line(limits: &[(&str, f64)]) -> (String, f64) {
    let line = match limits {
        [(_, used)] => format!("{}%", used.round()),
        _ => limits.iter().map(|(name, used)| format!("{name} {}%", used.round())).collect::<Vec<_>>().join(" · "),
    };
    (line, limits.iter().map(|(_, used)| *used).fold(0.0, f64::max))
}

/// The user's own requests in one line, for their collapsed section: `4 open · 1 failed`.
pub fn changes_line(list: &[Change]) -> (String, Tone) {
    let open = f("{0} open", &[&list.len()]);
    match list.iter().filter(|c| c.checks == Some(Checks::Failed)).count() {
        0 => (open, Tone::Dim),
        n => (format!("{open} · {}", f("{0} failed", &[&n])), Tone::Bad),
    }
}

/// What a collapsed extension still says, each part with its state: that it's out of date; else, when
/// its first row is of numbers, those, as they sum it up (a CI server's `2 pending`, `6 running`); else
/// how many of its rows failed, or need a look. Nothing when all is well.
pub fn extension_line(e: &Extension, now: i64) -> Vec<(String, State)> {
    if let Some(stale) = e.stale_note(now) {
        return vec![(stale, State::Warn)];
    }
    if let Some(Value::Counts(counts)) = e.flyout.first().map(|r| &r.value) {
        return counts.iter().map(|c| (c.text(), c.shown_state())).collect();
    }
    let of = |state: State| -> u64 {
        let rows = e.flyout.iter().map(|r| match &r.value {
            Value::Counts(counts) => counts.iter().filter(|c| c.shown_state() == state).map(|c| c.value).sum(),
            // A heading sums up its rows, which are counted themselves.
            Value::Group(_) => 0,
            _ => u64::from(r.state == state),
        });
        rows.fold(0, u64::saturating_add)
    };
    match (of(State::Bad), of(State::Warn)) {
        (0, 0) => Vec::new(),
        (0, 1) => vec![(t("1 needs a look").to_string(), State::Warn)],
        (0, n) => vec![(f("{0} need a look", &[&n]), State::Warn)],
        (n, _) => vec![(f("{0} failed", &[&n]), State::Bad)],
    }
}

/// The tooltip's "Sessions" row: how those that aren't idle stand, in the states the flyout shows.
pub fn active(sessions: impl IntoIterator<Item = (Status, usize)>) -> String {
    let said = counts(sessions.into_iter().filter(|(s, _)| *s != Status::Idle));
    if said.is_empty() { t("None active").to_string() } else { said }
}

/// How many sessions stand how, for the heading above them, each with the state it shows and how
/// many subagents it has running: `1 needs you · 2 working + 3 subagents · 1 idle`. The subagents of
/// all sessions are with those that work, also of one that's done or waits for the user.
pub fn counts(sessions: impl IntoIterator<Item = (Status, usize)>) -> String {
    let sessions: Vec<(Status, usize)> = sessions.into_iter().collect();
    let count = |s: Status| sessions.iter().filter(|r| r.0 == s).count();
    let subagents: usize = sessions.iter().map(|r| r.1).sum();
    // One and several: the verb changes in German ("braucht" / "brauchen").
    let parts: Vec<String> = [
        (Status::NeedsInput, "{0} needs you", "{0} need you"),
        (Status::Working, "{0} working", "{0} working "),
        (Status::Done, "{0} done", "{0} done "),
        (Status::Idle, "{0} idle", "{0} idle "),
    ]
    .iter()
    .filter_map(|&(s, one, many)| {
        let n = count(s);
        let said = (n > 0).then(|| one_or_many(one, many, n));
        match said {
            _ if s != Status::Working || subagents == 0 => said,
            Some(working) => Some(format!("{working} + {}", subagents_label(subagents))),
            None => Some(one_or_many("{0} subagent working", "{0} subagents working", subagents)),
        }
    })
    .collect();
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn writes_numbers_with_one_decimal() {
        assert_eq!(dec(14.46), "14.5");
        assert_eq!(dec(15.0), "15");
        assert_eq!(dec(0.04), "0");
        assert_eq!(pct(14.0), "14.0%");
    }

    #[test]
    fn says_the_prediction_in_one_line() {
        i18n::set(Choice::English);
        let mut plan = forecast::plan(&[], 46.0, NOW + 30 * 3600, NOW);
        plan.pace = Some(7.26);
        plan.this_week = true;
        plan.past_pace = Some(6.0);
        plan.at_reset = Some(55.4);
        plan.full_at = None;
        assert_eq!(prediction(&plan), ("Prediction: 7.3%/day · ~55% at the reset (past weeks: ~6%/day)".into(), None));
        // Early in the week, by the past weeks' pace: nothing to compare with.
        plan.this_week = false;
        assert_eq!(prediction(&plan).0, "Prediction: ~7.3%/day (past weeks) · ~55% at the reset");
        plan.pace = None;
        assert_eq!(prediction(&plan).0, "Prediction: after a few hours of history");
    }

    #[test]
    fn day_tips_say_the_use_in_green_yellow_or_red() {
        i18n::set(Choice::English);
        let mut plan = forecast::plan(&[], 46.0, NOW + 30 * 3600, NOW);
        let today = plan.today;
        // Today half over, with a budget of 15 %: 7.5 % would be even by now.
        plan.days[today].begin = NOW - 12 * 3600;
        plan.days[today].end = NOW + 12 * 3600;
        plan.days[today].budget = 15.0;
        plan.days[today].used = Some(8.0);
        let (_, _, lines) = day_tip(&plan, today, "Fri");
        assert_eq!(lines[1], ("Used 8.0% (7.0% left for today)".into(), Tone::Good));
        plan.days[today].used = Some(10.0);
        let (_, _, lines) = day_tip(&plan, today, "Fri");
        assert_eq!(lines[1], ("Used 10.0% (5.0% left for today)".into(), Tone::Warn));
        assert_eq!(lines[2], ("Over pace: 2.5% more than even by now".into(), Tone::Warn));
        plan.days[today].used = Some(16.0);
        let (_, _, lines) = day_tip(&plan, today, "Fri");
        assert_eq!(lines[1], ("Used 16.0% (1.0% over its budget)".into(), Tone::Bad));
    }

    /// Today within its budget on a week whose pace uses the limit up before the reset: yellow, and
    /// its tooltip says why.
    #[test]
    fn today_warns_when_the_week_runs_out() {
        i18n::set(Choice::English);
        let mut plan = forecast::plan(&[], 46.0, NOW + 30 * 3600, NOW);
        let today = plan.today;
        plan.days[today].budget = 9.0;
        plan.days[today].used = Some(0.5);
        plan.days[1].used = Some(1.0);
        (plan.this_week, plan.full_at) = (true, None);
        assert_eq!(day_tone(&plan, today), Tone::Good);
        plan.full_at = Some(NOW + 20 * 3600);
        assert_eq!((day_tone(&plan, today), day_tone(&plan, 1)), (Tone::Warn, Tone::Good));
        let said = |plan: &forecast::Plan, i| day_tip(plan, i, "Fri").2.pop().unwrap().0;
        assert!(said(&plan, today).starts_with("At this week's pace: 100% "));
        assert!(!said(&plan, 1).contains("100%"));
        // The past weeks' pace alone says nothing of this one.
        plan.this_week = false;
        assert_eq!(day_tone(&plan, today), Tone::Good);
    }

    #[test]
    fn day_tips_carry_what_days_saved_over_the_week() {
        i18n::set(Choice::English);
        let mut plan = forecast::plan(&[], 46.0, NOW + 30 * 3600, NOW);
        // Each day its even share; day 0 uses 1 % less, day 1 2 % less, day 2 2 % more.
        let mut week = 0.0;
        for (i, diff) in [-1.0, -2.0, 2.0].into_iter().enumerate() {
            let d = &mut plan.days[i];
            d.budget = 100.0 * (d.end - d.begin) as f64 / (7 * 86_400) as f64;
            d.before = Some(week);
            d.used = Some(d.budget + diff);
            week += d.budget + diff;
        }
        let (_, _, lines) = day_tip(&plan, 1, "Tue");
        assert!(lines[1].0.ends_with("(2.0% under its budget)") && lines[1].1 == Tone::Good);
        assert_eq!(lines[2], ("Week after this day: 3.0% under pace".into(), Tone::Good));
        let (_, _, lines) = day_tip(&plan, 2, "Wed");
        assert!(lines[1].0.ends_with("(2.0% over its budget)") && lines[1].1 == Tone::Bad);
        assert_eq!(lines[2], ("Week after this day: 1.0% under pace, evened out".into(), Tone::Good));
        // Day 2 uses 4 % more: more than the days before saved.
        plan.days[2].used = plan.days[2].used.map(|u| u + 2.0);
        let (_, _, lines) = day_tip(&plan, 2, "Wed");
        assert_eq!(lines[2], ("Week after this day: 1.0% over pace".into(), Tone::Warn));
    }

    #[test]
    fn a_day_off_midnight_says_when_it_runs() {
        let mut plan = forecast::plan(&[], 46.0, NOW + 30 * 3600, NOW);
        plan.days[1].begin = plan.days[1].end - 86_400;
        assert_eq!(day_tip(&plan, 1, "Tue").1, "");
        plan.days[1].begin = plan.days[1].end - 26 * 3600;
        let (_, note, _) = day_tip(&plan, 1, "Tue");
        assert!(note.starts_with('(') && note.contains(" – ") && note.ends_with(')'), "{note}");
    }

    #[test]
    fn todays_budget_in_one_line() {
        i18n::set(Choice::English);
        let mut plan = forecast::plan(&[], 46.0, NOW + 30 * 3600, NOW);
        let today = plan.today;
        plan.days[today].begin = NOW - 12 * 3600;
        plan.days[today].end = NOW + 12 * 3600;
        plan.days[today].budget = 15.0;
        let mut said = |used| {
            plan.days[today].used = used;
            day_budget(&plan)
        };
        assert_eq!(said(Some(3.2)), ("3.2 % of 15 % daily budget".into(), false));
        assert_eq!(said(Some(10.0)), ("10 % of 15 % daily budget · over pace".into(), true));
        assert_eq!(said(Some(16.0)), ("16 % of 15 % daily budget · 1.0 % over".into(), true));
        assert_eq!(said(None), ("15 % daily budget".into(), false));
    }

    #[test]
    fn counts_and_names() {
        i18n::set(Choice::English);
        assert_eq!((agents_label(1), agents_label(3)), ("1 agent".to_string(), "3 agents".to_string()));
        assert_eq!((subagents_label(1), subagents_label(3)), ("1 subagent".to_string(), "3 subagents".to_string()));
        assert_eq!((cache_time(3000), cache_time(249)), ("50m".to_string(), "4:09".to_string()));
        let all = [Status::NeedsInput, Status::Working, Status::Done, Status::Working, Status::Idle, Status::Done];
        assert_eq!(counts(all.map(|s| (s, 0))), "1 needs you · 2 working · 2 done · 1 idle");
        assert_eq!(counts([(Status::NeedsInput, 0); 2]), "2 need you");
        assert_eq!(counts([]), "");
    }

    #[test]
    fn collapsed_sections_say_what_matters_most() {
        i18n::set(Choice::English);
        assert_eq!(limits_line(&[("Weekly", 41.2), ("5-hour", 87.6)]), ("Weekly 41% · 5-hour 88%".into(), 87.6));
        assert_eq!(limits_line(&[("Premium requests", 25.0)]), ("25%".into(), 25.0));
        let change = |checks| Change {
            forge: crate::forge::Forge::GitHub,
            number: 1,
            title: "Fix the login".into(),
            url: "https://example.com/1".into(),
            project: "acme/shop".into(),
            state: crate::forge::State::Open,
            draft: false,
            checks,
            checks_at: 0,
            updated: 0,
            branch: String::new(),
        };
        let (passed, failed) = (change(Some(Checks::Passed)), change(Some(Checks::Failed)));
        assert_eq!(changes_line(&[passed.clone(), change(None)]), ("2 open".into(), Tone::Dim));
        assert_eq!(changes_line(&[passed, failed]), ("2 open · 1 failed".into(), Tone::Bad));

        let extension = |rows: &str| {
            let file = format!(r#"{{"version":1,"id":"a","label":"CI","stale_after":60,"flyout":[{rows}]}}"#);
            crate::extensions::parse(&file, NOW).unwrap()
        };
        let line = |rows: &str| extension_line(&extension(rows), NOW);
        let said = |parts: &[(&str, State)]| parts.iter().map(|(t, s)| (t.to_string(), *s)).collect::<Vec<_>>();
        let (ok, warn) = (
            r#"{"label":"a","type":"text","value":"x","state":"ok"}"#,
            r#"{"label":"b","type":"text","value":"x","state":"warn"}"#,
        );
        assert_eq!(line(ok), said(&[]));
        assert_eq!(line(&format!("{ok},{warn}")), said(&[("1 needs a look", State::Warn)]));
        assert_eq!(line(&format!("{warn},{warn}")), said(&[("2 need a look", State::Warn)]));
        // What failed comes first; a count counts as many as it says, a heading not at all.
        let counts = r#"{"label":"c","type":"counts","value":[{"label":"failed","value":3,"state":"bad"},
            {"label":"waiting","value":0,"state":"warn"}]}"#;
        let group = r#"{"label":"g","type":"group","value":"x","state":"bad"}"#;
        assert_eq!(line(&format!("{group},{counts},{warn}")), said(&[("3 failed", State::Bad)]));
        // First of all, the numbers are its own summary: as they are, a 0 grey.
        let summary = said(&[("3 failed", State::Bad), ("0 waiting", State::Off)]);
        assert_eq!(line(&format!("{counts},{warn}")), summary);
        let old = extension_line(&extension(ok), NOW + 7200);
        assert_eq!(old, said(&[("Not updated for 2h", State::Warn)]));
    }

    #[test]
    fn counts_the_subagents_with_those_that_work() {
        i18n::set(Choice::English);
        // A done session's subagents work on, and so do those of one that waits for the user.
        let all = [(Status::Working, 2), (Status::Working, 0), (Status::Done, 1), (Status::NeedsInput, 0)];
        assert_eq!(counts(all), "1 needs you · 2 working + 3 subagents · 1 done");
        assert_eq!(counts([(Status::Working, 1)]), "1 working + 1 subagent");
        // Only subagents work.
        assert_eq!(counts([(Status::Done, 1), (Status::Idle, 0)]), "1 subagent working · 1 done · 1 idle");
        assert_eq!(counts([(Status::Done, 2)]), "2 subagents working · 1 done");
    }

    #[test]
    fn the_tooltip_leaves_idle_sessions_out() {
        i18n::set(Choice::English);
        let all = [Status::Idle, Status::Done, Status::Working, Status::Working].map(|s| (s, 0));
        assert_eq!(active(all), "2 working · 1 done");
        assert_eq!(active([(Status::Idle, 0), (Status::Working, 3)]), "1 working + 3 subagents");
        assert_eq!((active([(Status::Idle, 0)]), active([])), ("None active".into(), "None active".into()));
    }
}
