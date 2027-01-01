//! When the limit bubbles come and what the taskbar counts down: the
//! decisions, apart from the app so they can be tested.
//!
//! - Warnings: the weekly limit at the chosen level and at 95 %, the 5-hour
//!   limit at its level, and a pace that would use up the week early; each
//!   once per limit window.
//! - Free again: a limit that was at 80 % or more has just reset.
//! - Countdown: the time until a limit resets, once it's at the chosen level.

use crate::forecast::{self, Sample};
use crate::i18n;
use crate::provider::Provider;
use crate::timefmt;
use crate::usage::{Limit, Usage};

/// The start of the local week (Monday 00:00) that `t` is in, as unix seconds;
/// `offset` is the local time's offset from UTC in seconds.
pub fn week_start(t: i64, offset: i64) -> i64 {
    let day = (t + offset).div_euclid(86_400);
    // 1970-01-01 was a Thursday: Monday is 3 days later in the week.
    let monday = day - (day + 3).rem_euclid(7);
    monday * 86_400 - offset
}

/// The start of the local week `t` is in, where local time's offset changes
/// over the year (`offset` at a time): by that Monday's own offset. On the
/// Sunday the clocks change, the offset of `t` itself is an hour off.
pub fn week_of(t: i64, offset: &dyn Fn(i64) -> i64) -> i64 {
    // Which day its Monday is goes by the time's own offset; when that day
    // starts, by the offset at its start.
    let day = (t + offset(t)).div_euclid(86_400);
    let monday = (day - (day + 3).rem_euclid(7)) * 86_400;
    monday - offset(monday - offset(t))
}

/// The start of the week after the one that starts at `week` (a week with a
/// clock change has an hour less or more than 168).
pub fn next_week(week: i64, offset: &dyn Fn(i64) -> i64) -> i64 {
    week_of(week + 7 * 86_400 + 12 * 3600, offset)
}

/// A week, as the weekly summary tells it and the statistics list it. Saved in
/// the state file once the week is over: a missing field is its default.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Week {
    /// Its Monday, 00:00 local time (unix seconds).
    pub start: i64,
    /// Sessions with a prompt or a reply in it.
    pub sessions: u32,
    pub prompts: u32,
    /// Tokens the agents wrote.
    pub tokens: u64,
    /// What the tokens would cost at API prices (dollars).
    pub cost: f64,
    /// How long the agents worked (seconds).
    pub working: i64,
    /// What each agent did of it, the one that wrote the most first. None in weeks saved before
    /// this was counted.
    pub agents: Vec<AgentWeek>,
}

/// One agent's part of a [`Week`].
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AgentWeek {
    /// Whose it is ([`Provider::key`]).
    pub agent: String,
    pub sessions: u32,
    pub prompts: u32,
    pub tokens: u64,
    pub cost: f64,
    pub working: i64,
}

impl AgentWeek {
    /// The parts of a week `uses` counted.
    pub fn of(uses: &[crate::stats::AgentUse]) -> Vec<AgentWeek> {
        let mut parts: Vec<AgentWeek> = uses
            .iter()
            .map(|u| AgentWeek {
                agent: u.agent.key().to_string(),
                sessions: u.sessions,
                prompts: u.prompts,
                tokens: u.output,
                cost: u.cost,
                working: u.working,
            })
            .collect();
        parts.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.agent.cmp(&b.agent)));
        parts
    }

    /// Whose it is; none for an agent only a newer version knows.
    pub fn who(&self) -> Option<Provider> {
        Provider::of_key(&self.agent)
    }
}

impl Week {
    /// What the agents that are `on` did of it; `None` if that's nothing. A week saved
    /// before the agents were told apart can't be split any more: most of it is Claude Code's, so
    /// it's left out while that's off, else whole ([`Week::mixed`] says so).
    fn only(&self, on: impl Fn(Provider) -> bool) -> Option<Week> {
        if self.agents.is_empty() {
            return on(Provider::Claude).then(|| self.clone());
        }
        let agents: Vec<AgentWeek> = self.agents.iter().filter(|a| a.who().is_none_or(&on)).cloned().collect();
        if agents.len() == self.agents.len() {
            return Some(self.clone());
        }
        (!agents.is_empty()).then(|| Week {
            start: self.start,
            sessions: agents.iter().map(|a| a.sessions).sum(),
            prompts: agents.iter().map(|a| a.prompts).sum(),
            tokens: agents.iter().map(|a| a.tokens).sum(),
            cost: agents.iter().map(|a| a.cost).sum(),
            working: agents.iter().map(|a| a.working).sum(),
            agents,
        })
    }

    /// Whether this count of a week found more than `other` did: a later count
    /// can (a WSL distribution that wasn't running then), and one made after
    /// transcripts were deleted finds less. The same numbers with the agents told apart are
    /// more, too: a week saved before they were gets them.
    pub fn more_than(&self, other: &Week) -> bool {
        let split = !self.agents.is_empty() && other.agents.is_empty();
        self.tokens > other.tokens
            || self.prompts > other.prompts
            || (split && (self.tokens, self.prompts) == (other.tokens, other.prompts))
    }
}

impl Week {
    /// What to say of a week that may count agents that aren't `on`: it was saved before they were
    /// told apart.
    pub fn mixed(&self, on: impl Fn(Provider) -> bool) -> Option<&'static str> {
        let all_on = [Provider::Claude, Provider::Codex, Provider::Copilot].into_iter().all(on);
        (self.agents.is_empty() && self.prompts > 0 && !all_on)
            .then(|| i18n::t("Saved before agents were counted apart: may include one that's off now"))
    }
}

/// Whether two weeks' starts are the same week: after the PC's time zone changed, a week's
/// Monday 00:00 is hours from where it was.
fn same_week(a: i64, b: i64) -> bool {
    (a - b).abs() < 86_400
}

/// How many weeks are saved (ten years).
const WEEKS_KEPT: usize = 520;

/// Right after the start, changes were there before it: the apps announce nothing yet
/// (and a warning waits for the next reading rather than be lost at login, before the
/// desktop's notifications are up).
pub const STARTUP_QUIET: std::time::Duration = std::time::Duration::from_secs(10);

/// Puts counts of weeks into the saved ones (`saved`, the latest first): a week
/// that is over (it started before `this_week`) and has prompts is saved when
/// it's new, and replaced when the new count found more. Returns whether
/// anything changed.
pub fn save_weeks(saved: &mut Vec<Week>, counted: &[Week], this_week: i64) -> bool {
    let mut changed = merge_same(saved);
    for week in counted.iter().filter(|w| w.start < this_week && w.prompts > 0) {
        match saved.iter_mut().find(|s| same_week(s.start, week.start)) {
            Some(s) if week.more_than(s) => *s = week.clone(),
            Some(_) => continue,
            None => saved.push(week.clone()),
        }
        changed = true;
    }
    if changed {
        saved.sort_by_key(|w| std::cmp::Reverse(w.start));
        saved.truncate(WEEKS_KEPT);
    }
    changed
}

/// Weeks saved twice (before they were told apart by [`same_week`]) become one: the count that
/// found more. Returns whether there were any.
fn merge_same(saved: &mut Vec<Week>) -> bool {
    let before = saved.len();
    let mut merged: Vec<Week> = Vec::with_capacity(before);
    for week in saved.drain(..) {
        match merged.iter_mut().find(|m| same_week(m.start, week.start)) {
            Some(m) if week.more_than(m) => *m = week,
            Some(_) => {}
            None => merged.push(week),
        }
    }
    *saved = merged;
    saved.len() != before
}

/// What the statistics list: every week that was counted now or saved before,
/// the latest first. Of a week that is both, the count that found more, from where the
/// week starts now. Only what the agents that are `on` did, as the count has it too.
pub fn all_weeks(saved: &[Week], counted: Vec<Week>, on: impl Fn(Provider) -> bool) -> Vec<Week> {
    let mut all = counted;
    for s in saved.iter().filter_map(|s| s.only(&on)) {
        match all.iter_mut().find(|w| same_week(w.start, s.start)) {
            Some(w) if w.more_than(&s) => {}
            Some(w) => *w = Week { start: w.start, ..s },
            None => all.push(s),
        }
    }
    all.sort_by_key(|w| std::cmp::Reverse(w.start));
    all
}

/// The weekly summary's headline and detail; None for a week without prompts.
pub fn week_text(w: &Week) -> Option<(String, String)> {
    (w.prompts > 0).then(|| {
        (
            match (w.prompts, crate::transcripts::tokens(w.tokens)) {
                (1, tokens) => i18n::f("Your week: 1 prompt, {0} tokens", &[&tokens]),
                (prompts, tokens) => i18n::f("Your week: {0} prompts, {1} tokens", &[&prompts, &tokens]),
            },
            i18n::f("{0} API value · {1} working", &[&crate::stats::dollars(w.cost), &timefmt::countdown(w.working)]),
        )
    })
}

/// Copilot's monthly limit's warnings that are due at `t`: at the weekly limit's warning
/// level (`level`, 0: none) and at 95 %, once per month each (with [`take_fresh`]). `reset`:
/// when the month ends.
pub fn copilot_warnings(limit: Limit, reset: i64, level: u8, t: i64) -> Vec<Warning> {
    let used = limit.used_at(t);
    let steps: &[u8] = match level {
        0 => &[],
        l if l < 95 => &[95, l],
        _ => &[95],
    };
    steps
        .iter()
        .filter(|th| used >= f64::from(**th))
        .map(|th| Warning {
            key: format!("copilot{th}"),
            reset,
            headline: i18n::f("Copilot's monthly limit at {0} %", &[&format!("{used:.0}")]),
            detail: i18n::f("Resets {0}", &[&timefmt::local_time(reset, true)]),
        })
        .collect()
}

/// When on Monday the weekly summary comes (local time).
const SUMMARY_AT: i64 = 8 * 3600;
/// When the demo's summary comes, after its start.
const DEMO_SUMMARY_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

/// The week whose summary is due at `t` (its Monday), once per week: from Monday 08:00
/// local time, unless it was given for that week already (`given`). The demo's comes
/// once it has `run` half a minute.
pub fn summary_due(t: i64, offset: &dyn Fn(i64) -> i64, given: Option<i64>, run: std::time::Duration) -> Option<i64> {
    // (By that Monday's own offset: on the Sunday the clocks change, today's is an hour off.)
    let monday = week_of(t, offset);
    let due = if crate::demo::active() { run >= DEMO_SUMMARY_AFTER } else { t >= monday + SUMMARY_AT };
    (due && !given.is_some_and(|g| same_week(g, monday))).then_some(monday)
}

/// What the summary for the week starting `monday` tells, from `start` to `end`: the
/// week before, from its own Monday 00:00. The demo's last 7 days: its sessions are of
/// this week.
pub fn summary_span(monday: i64, t: i64, offset: &dyn Fn(i64) -> i64) -> (i64, i64) {
    if crate::demo::active() { (t - 7 * 86_400, t) } else { (week_of(monday - 3 * 86_400, offset), monday) }
}

/// Counts a week (from `start` to `end`) from the transcripts under `roots`, as the
/// summary tells it and the statistics keep it. Reads files: on a thread of its own.
pub fn count_week(
    roots: &[crate::registry::Source],
    (start, end): (i64, i64),
    offset: &dyn Fn(i64) -> i64,
    archived: &std::collections::HashSet<String>,
) -> Week {
    let o = crate::stats::overview(roots, start, end, offset, archived);
    let s = &o.summary;
    Week {
        start,
        sessions: o.sessions,
        prompts: s.prompts,
        tokens: s.output(),
        cost: s.total_cost(),
        working: s.working_secs(),
        agents: AgentWeek::of(&o.agents),
    }
}

/// A limit warning that is due.
#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    /// Which warning ("weekly80", "5h90", "pace"); with `reset`, it shows once.
    pub key: String,
    /// The window it's about (its reset time).
    pub reset: i64,
    pub headline: String,
    pub detail: String,
}

/// The weekly limit's warning levels both apps offer (percent; 0: none).
pub const WEEKLY_LEVELS: [u8; 4] = [0, 70, 80, 90];
/// The 5-hour limit's.
pub const FIVE_HOUR_LEVELS: [u8; 4] = [0, 75, 90, 95];

/// The warning levels (Settings → Limits); 0 is off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Levels {
    pub weekly: u8,
    pub five_hour: u8,
    pub pace: bool,
}

impl Default for Levels {
    /// What the apps start with: the weekly limit at 80 % (and 95 %), the 5-hour limit at
    /// 90 %, and the pace.
    fn default() -> Self {
        Levels { weekly: 80, five_hour: 90, pace: true }
    }
}

/// Forgets the warnings (and "free again") of windows that reset over an hour before `t`:
/// what's kept stays small, and a new window warns again.
pub fn forget_reset(warned: &mut Vec<(String, i64)>, t: i64) {
    warned.retain(|(_, reset)| *reset > t - 3600);
}

/// Notes the limits in `free` as announced free again.
pub fn mark_freed(warned: &mut Vec<(String, i64)>, free: &[Freed]) {
    warned.extend(free.iter().map(|f| (f.key.to_string(), f.reset)));
}

/// The key of a warning about `who`'s limit, as the state keeps it: Claude's are from before there
/// were others, and have no name in front.
fn key_of(who: Provider, what: &str) -> String {
    match who {
        Provider::Claude => what.to_string(),
        _ => format!("{}-{what}", who.key()),
    }
}

/// The warnings due at `t` about `who`'s limits, the most urgent first.
pub fn warnings(who: Provider, u: &Usage, levels: Levels, history: &[Sample], t: i64) -> Vec<Warning> {
    let mut due = Vec::new();
    let name = who.short_name();
    if let Some(w) = u.weekly {
        let used = w.used_at(t);
        if let Some(reset) = w.resets_at {
            let when = timefmt::local_time(reset, true);
            let steps: &[u8] = match levels.weekly {
                0 => &[],
                l if l < 95 => &[95, l],
                _ => &[95],
            };
            for &th in steps {
                if used >= f64::from(th) {
                    due.push(Warning {
                        key: key_of(who, &format!("weekly{th}")),
                        reset,
                        headline: i18n::f("{0}'s weekly limit at {1} %", &[&name, &format!("{used:.0}")]),
                        detail: i18n::f("Resets {0}", &[&when]),
                    });
                }
            }
            let plan = forecast::plan(history, used, reset, t);
            // Only by the week's own pace, as `Plan::standing`: right after a reset the
            // forecast is the past weeks', and the warning comes once per window.
            if let (Some(full), true) = (plan.full_at, plan.this_week && used < 95.0 && levels.pace) {
                due.push(Warning {
                    key: key_of(who, "pace"),
                    reset,
                    headline: i18n::f("{0}'s weekly limit could run out early", &[&name]),
                    detail: i18n::f(
                        "At this pace, around {0} (resets {1})",
                        &[&timefmt::local_time(full, true), &when],
                    ),
                });
            }
        }
    }
    if let (Some(f), level) = (u.five_hour, levels.five_hour) {
        let used = f.used_at(t);
        if let (true, Some(reset)) = (level > 0 && used >= f64::from(level), f.resets_at) {
            due.push(Warning {
                key: key_of(who, &format!("5h{level}")),
                reset,
                headline: i18n::f("{0}'s 5-hour limit at {1} %", &[&name, &format!("{used:.0}")]),
                detail: i18n::f("Resets {0}", &[&timefmt::local_time(reset, false)]),
            });
        }
    }
    due
}

/// Whether this warning was shown for this window already (reset times can
/// shift a little between readings).
fn shown(warned: &[(String, i64)], key: &str, reset: i64) -> bool {
    warned.iter().any(|(k, r)| k == key && (r - reset).abs() < 3600)
}

/// The limit a warning is about: its key without the step (`weekly95` → `weekly`).
fn limit_of(key: &str) -> &str {
    key.trim_end_matches(|c: char| c.is_ascii_digit())
}

/// The first due warning not shown yet. It and every other due one of its limit
/// count as shown from now on, so a lower step doesn't follow a higher one; another
/// limit's stay due and come next time (one bubble at a time).
pub fn take_fresh(due: Vec<Warning>, warned: &mut Vec<(String, i64)>) -> Option<Warning> {
    let fresh: Vec<Warning> = due.into_iter().filter(|w| !shown(warned, &w.key, w.reset)).collect();
    let first = fresh.first()?;
    let limit = limit_of(&first.key);
    for w in fresh.iter().filter(|w| limit_of(&w.key) == limit) {
        warned.push((w.key.clone(), w.reset));
    }
    fresh.into_iter().next()
}

/// A limit that was nearly used up and has just reset (within ten minutes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Freed {
    /// Whose limit.
    pub who: Provider,
    pub key: &'static str,
    pub weekly: bool,
    pub reset: i64,
}

/// A limit used to this level (percent) before its reset is worth telling about after it.
const FREE_BELOW: f64 = 80.0;

/// `who`'s limits that are free again at `t` and weren't announced yet.
pub fn freed(who: Provider, u: &Usage, warned: &[(String, i64)], t: i64) -> Vec<Freed> {
    let mut out = Vec::new();
    let keys = match who {
        Provider::Claude => ["free-weekly", "free-5h"],
        Provider::Codex => ["codex-free-weekly", "codex-free-5h"],
        // Its one limit is a month's, which is free again with the month.
        Provider::Copilot => return out,
    };
    for (key, weekly, limit) in [(keys[0], true, u.weekly), (keys[1], false, u.five_hour)] {
        let Some(reset) = limit.filter(|l| l.used >= FREE_BELOW).and_then(|l| l.resets_at) else { continue };
        // (`shown`: the reading right after the reset can still say the old window,
        // with its reset time a little off.)
        if reset <= t && t - reset < 600 && !shown(warned, key, reset) {
            out.push(Freed { who, key, weekly, reset });
        }
    }
    out
}

/// Limits that got free again while notifications were held back (snoozed, Do not disturb):
/// told once that's over, if they're still free then. The fresh numbers fetched meanwhile
/// no longer say that a limit was nearly used up. One for each agent.
#[derive(Debug, Default)]
pub struct Held(Vec<Freed>);

impl Held {
    /// What to tell now of the limits `free` (as [`freed`] found them) and of those kept: none
    /// while `quiet`, which keeps them.
    pub fn due(&mut self, free: Vec<Freed>, u: &Usage, quiet: bool, t: i64) -> Vec<Freed> {
        for one in free {
            self.0.retain(|h| h.key != one.key);
            self.0.push(one);
        }
        if quiet {
            return Vec::new();
        }
        let still_free = |one: &Freed| {
            let limit = if one.weekly { u.weekly } else { u.five_hour };
            limit.is_some_and(|l| l.used_at(t) < FREE_BELOW)
        };
        std::mem::take(&mut self.0).into_iter().filter(still_free).collect()
    }
}

/// The bubble for `who`'s limits that are free again: its headline, and the line under it.
pub fn freed_text(who: Provider, freed: &[Freed]) -> (String, String) {
    let headline = match freed {
        [one] if one.weekly => "{0}'s weekly limit is free again",
        [_] => "{0}'s 5-hour limit is free again",
        _ => "{0}'s weekly and 5-hour limits are free again",
    };
    let name = who.short_name();
    (i18n::f(headline, &[&name]), i18n::f("Back to work, {0} is ready.", &[&name]))
}

/// Choices for the level a limit's countdown shows from (percent, 0: off).
pub const COUNTDOWN_AT: [u8; 4] = [0, 90, 95, 100];

/// The time until each limit resets (e.g. "2h 10m"), once it's used to the
/// level `at` (0: never); whole minutes, so the widget redraws once a minute.
pub fn countdowns(limits: [Option<Limit>; 2], at: u8, t: i64) -> [Option<String>; 2] {
    limits.map(|l| {
        let l = l?;
        let reset = l.resets_at?;
        (at > 0 && l.used_at(t) >= f64::from(at) && reset > t).then(|| timefmt::countdown(reset - t))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forgets_old_windows_and_notes_what_was_free_again() {
        let mut warned = vec![("weekly80".to_string(), 1000), ("5h90".to_string(), 10_000)];
        forget_reset(&mut warned, 1000 + 3600);
        assert_eq!(warned, [("5h90".to_string(), 10_000)]);
        mark_freed(&mut warned, &[Freed { who: Provider::Claude, key: "free-5h", weekly: false, reset: 20_000 }]);
        assert_eq!(warned.last(), Some(&("free-5h".to_string(), 20_000)));
        let d = Levels::default();
        assert_eq!((d.weekly, d.five_hour, d.pace), (80, 90, true));
    }

    #[test]
    fn tells_after_the_quiet_what_is_still_free() {
        let old = Usage { five_hour: Some(Limit { used: 95.0, resets_at: Some(T) }), ..usage(Some(40.0), None) };
        let fresh = |used| Usage { five_hour: Some(Limit { used, resets_at: Some(T + 5 * HOUR) }), ..old };
        let mut held = Held::default();
        // The limit resets while it's quiet: kept, once, also with fresh numbers since.
        for t in [T + 1, T + 2] {
            assert!(held.due(freed(Provider::Claude, &old, &[], t), &old, true, t).is_empty());
        }
        assert!(
            held.due(freed(Provider::Claude, &fresh(10.0), &[], T + HOUR), &fresh(10.0), true, T + HOUR).is_empty()
        );
        let told = held.due(Vec::new(), &fresh(10.0), false, T + 2 * HOUR);
        assert_eq!(told.iter().map(|f| f.key).collect::<Vec<_>>(), ["free-5h"]);
        assert!(held.due(Vec::new(), &fresh(10.0), false, T + 2 * HOUR).is_empty(), "told once");
        // Used up again meanwhile: nothing to tell.
        held.due(freed(Provider::Claude, &old, &[], T + 1), &old, true, T + 1);
        assert!(held.due(Vec::new(), &fresh(90.0), false, T + 2 * HOUR).is_empty());
        // Not quiet: at once.
        assert_eq!(held.due(freed(Provider::Claude, &old, &[], T + 1), &old, false, T + 1).len(), 1);
    }

    const T: i64 = 1_794_490_000;
    const HOUR: i64 = 3600;

    fn usage(weekly: Option<f64>, five_hour: Option<f64>) -> Usage {
        Usage {
            weekly: weekly.map(|used| Limit { used, resets_at: Some(T + 50 * HOUR) }),
            five_hour: five_hour.map(|used| Limit { used, resets_at: Some(T + 2 * HOUR) }),
            fable: None,
        }
    }

    const LEVELS: Levels = Levels { weekly: 80, five_hour: 90, pace: false };

    fn keys(w: &[Warning]) -> Vec<&str> {
        w.iter().map(|w| w.key.as_str()).collect()
    }

    #[test]
    fn warns_at_the_levels() {
        assert!(warnings(Provider::Claude, &usage(Some(79.0), Some(89.0)), LEVELS, &[], T).is_empty());
        assert_eq!(keys(&warnings(Provider::Claude, &usage(Some(85.0), None), LEVELS, &[], T)), ["weekly80"]);
        assert_eq!(
            keys(&warnings(Provider::Claude, &usage(Some(96.0), Some(91.0)), LEVELS, &[], T)),
            ["weekly95", "weekly80", "5h90"]
        );
        let w = &warnings(Provider::Claude, &usage(Some(85.0), None), LEVELS, &[], T)[0];
        assert_eq!(w.headline, "Claude's weekly limit at 85 %");
        // Off, and a level of 95 (no second step).
        let off = Levels { weekly: 0, five_hour: 0, pace: false };
        assert!(warnings(Provider::Claude, &usage(Some(99.0), Some(99.0)), off, &[], T).is_empty());
        let high = Levels { weekly: 95, ..LEVELS };
        assert_eq!(keys(&warnings(Provider::Claude, &usage(Some(97.0), None), high, &[], T)), ["weekly95"]);
    }

    #[test]
    fn each_warning_shows_once_per_window() {
        let mut warned = Vec::new();
        let first = take_fresh(warnings(Provider::Claude, &usage(Some(96.0), None), LEVELS, &[], T), &mut warned);
        assert_eq!(first.map(|w| w.key), Some("weekly95".into()));
        // Both steps count as shown: 80 % doesn't follow.
        assert!(
            take_fresh(warnings(Provider::Claude, &usage(Some(96.0), None), LEVELS, &[], T + 60), &mut warned)
                .is_none()
        );
        // The next window warns again.
        let next =
            Usage { weekly: Some(Limit { used: 85.0, resets_at: Some(T + 220 * HOUR) }), five_hour: None, fable: None };
        assert!(take_fresh(warnings(Provider::Claude, &next, LEVELS, &[], T), &mut warned).is_some());
    }

    /// The same limits of two agents: each warns and is free again on its own, named.
    #[test]
    fn each_agent_warns_on_its_own() {
        let u = usage(Some(96.0), None);
        let mut warned = Vec::new();
        let claude = take_fresh(warnings(Provider::Claude, &u, LEVELS, &[], T), &mut warned).unwrap();
        let codex = take_fresh(warnings(Provider::Codex, &u, LEVELS, &[], T), &mut warned).unwrap();
        assert_eq!((claude.key.as_str(), codex.key.as_str()), ("weekly95", "codex-weekly95"));
        assert_eq!(codex.headline, "Codex's weekly limit at 96 %");
        assert!(take_fresh(warnings(Provider::Codex, &u, LEVELS, &[], T), &mut warned).is_none());
        assert_eq!(limit_of("codex-5h90"), "codex-5h");
        let reset = T - 60;
        let full = Usage { weekly: Some(Limit { used: 97.0, resets_at: Some(reset) }), ..Usage::default() };
        let mut told = Vec::new();
        mark_freed(&mut told, &freed(Provider::Claude, &full, &[], T));
        assert!(freed(Provider::Claude, &full, &told, T).is_empty());
        assert_eq!(freed(Provider::Codex, &full, &told, T).len(), 1);
        assert!(freed(Provider::Copilot, &full, &[], T).is_empty());
    }

    /// Two limits due in one reading: the second comes with the next one, not never.
    #[test]
    fn another_limits_warning_comes_next() {
        let u = usage(Some(85.0), Some(92.0));
        let mut warned = Vec::new();
        let first = take_fresh(warnings(Provider::Claude, &u, LEVELS, &[], T), &mut warned).map(|w| w.key);
        let second = take_fresh(warnings(Provider::Claude, &u, LEVELS, &[], T + 120), &mut warned).map(|w| w.key);
        let mut both = [first.unwrap(), second.unwrap()];
        both.sort();
        assert!(both[0].starts_with("5h") && both[1] == "weekly80", "{both:?}");
        assert!(take_fresh(warnings(Provider::Claude, &u, LEVELS, &[], T + 240), &mut warned).is_none());
        assert_eq!(limit_of("weekly95"), "weekly");
        assert_eq!(limit_of("5h90"), "5h");
        assert_eq!(limit_of("pace"), "pace");
    }

    #[test]
    fn warns_about_the_pace() {
        // 60 % used two days into the week: the week runs out early.
        let reset = T + 5 * 24 * HOUR;
        let history: Vec<Sample> = (0..=48)
            .map(|h| Sample {
                at: T - (48 - h) * HOUR,
                used: 60.0 * h as f64 / 48.0,
                resets_at: Some(reset),
                plan: None,
            })
            .collect();
        let u = Usage { weekly: Some(Limit { used: 60.0, resets_at: Some(reset) }), five_hour: None, fable: None };
        assert!(warnings(Provider::Claude, &u, LEVELS, &history, T).is_empty()); // pace warnings off
        let on = Levels { pace: true, ..LEVELS };
        assert_eq!(keys(&warnings(Provider::Claude, &u, on, &history, T)), ["pace"]);
    }

    #[test]
    fn the_pace_warning_waits_for_the_weeks_own_pace() {
        // Past weeks used 25 % a day; this one reset an hour ago, 2 % used so far.
        let before = T - HOUR;
        let mut history: Vec<Sample> = (0..=96)
            .map(|h| Sample {
                at: before - (96 - h) * HOUR,
                used: 100.0 * h as f64 / 96.0,
                resets_at: Some(before),
                plan: None,
            })
            .collect();
        let reset = before + 7 * 24 * HOUR;
        history.push(Sample { at: T - 30 * 60, used: 1.0, resets_at: Some(reset), plan: None });
        history.push(Sample { at: T, used: 2.0, resets_at: Some(reset), plan: None });
        let u = Usage { weekly: Some(Limit { used: 2.0, resets_at: Some(reset) }), five_hour: None, fable: None };
        let on = Levels { pace: true, ..LEVELS };
        assert!(crate::forecast::plan(&history, 2.0, reset, T).full_at.is_some(), "the past weeks' pace runs out");
        assert!(warnings(Provider::Claude, &u, on, &history, T).is_empty(), "but that's not this week's");
    }

    #[test]
    fn tells_when_a_limit_is_free_again() {
        let reset = T - 120;
        let full = Usage { weekly: None, five_hour: Some(Limit { used: 97.0, resets_at: Some(reset) }), fable: None };
        let found = freed(Provider::Claude, &full, &[], T);
        assert_eq!(found, [Freed { who: Provider::Claude, key: "free-5h", weekly: false, reset }]);
        assert_eq!(freed_text(Provider::Claude, &found).0, "Claude's 5-hour limit is free again");
        // Announced already, too long ago, or never nearly used up: nothing.
        assert!(freed(Provider::Claude, &full, &[("free-5h".into(), reset)], T).is_empty());
        assert!(freed(Provider::Claude, &full, &[], T + 3600).is_empty());
        let low = Usage { weekly: None, five_hour: Some(Limit { used: 50.0, resets_at: Some(reset) }), fable: None };
        assert!(freed(Provider::Claude, &low, &[], T).is_empty());
        let both = [Freed { who: Provider::Claude, key: "free-weekly", weekly: true, reset }, found[0]];
        assert_eq!(freed_text(Provider::Codex, &both).0, "Codex's weekly and 5-hour limits are free again");
    }

    #[test]
    fn finds_the_week() {
        // Thursday 2026-11-12 10:00 UTC; Monday 2026-11-09 00:00 UTC.
        let thursday = 1_794_477_600;
        let monday = 1_794_182_400;
        assert_eq!(week_start(thursday, 0), monday);
        assert_eq!(week_start(monday, 0), monday);
        // Sunday 23:00 local is still the week before.
        assert_eq!(week_start(monday - 3600, 0), monday - 7 * 86_400);
        // An hour east of UTC: local midnight is an hour earlier.
        assert_eq!(week_start(thursday, 3600), monday - 3600);
    }

    #[test]
    fn a_week_with_a_clock_change_starts_at_its_own_midnight() {
        // Central Europe: two hours east of UTC until Sunday 2026-10-25 01:00 UTC, then one.
        let change = 1_792_890_000;
        let offset = |t: i64| if t < change { 7200 } else { 3600 };
        // Monday 2026-10-19 00:00 and Monday 2026-10-26 00:00, local time.
        let (monday, next) = (1_792_360_800, 1_792_969_200);
        assert_eq!(next - monday, 169 * HOUR);
        // Sunday noon, after the change: its week started while the clocks were an hour ahead.
        let noon = change + 10 * HOUR;
        assert_eq!(week_of(noon, &offset), monday);
        assert_eq!(week_of(monday, &offset), monday);
        assert_eq!(week_of(next - 1, &offset), monday);
        assert_eq!(week_of(next, &offset), next);
        assert_eq!(next_week(monday, &offset), next);
        assert_eq!(next_week(next, &offset), next + 168 * HOUR);
    }

    #[test]
    fn saves_weeks_that_are_over() {
        // (Weeks named by their number, not by where they start.)
        let week = |n: i64, prompts: u32, tokens: u64| Week {
            start: n * 7 * 86_400 / 100,
            prompts,
            tokens,
            ..Week::default()
        };
        let save_weeks = |saved: &mut Vec<Week>, counted: &[Week], n: i64| save_weeks(saved, counted, n * 6048);
        let mut saved = Vec::new();
        // This week (it starts at 300) isn't over, and a week without prompts isn't saved.
        assert!(save_weeks(&mut saved, &[week(300, 9, 900), week(200, 5, 500), week(100, 0, 0)], 300));
        assert_eq!(saved, [week(200, 5, 500)]);
        assert!(!save_weeks(&mut saved, &[week(200, 5, 500)], 300));
        // Counted again with its transcripts gone: what was saved stays. With more found: that.
        assert!(!save_weeks(&mut saved, &[week(200, 2, 100)], 300));
        assert!(save_weeks(&mut saved, &[week(200, 6, 500), week(100, 1, 10)], 300));
        assert_eq!(saved, [week(200, 6, 500), week(100, 1, 10)]);
        // The list: this week as counted, the others whichever found more, the latest first.
        let all = all_weeks(&saved, vec![week(300, 9, 900), week(200, 2, 100), week(50, 4, 40)], |_| true);
        assert_eq!(all, [week(300, 9, 900), week(200, 6, 500), week(100, 1, 10), week(50, 4, 40)]);
        assert_eq!(all_weeks(&saved, vec![week(200, 6, 700)], |_| true)[0], week(200, 6, 700));
        // Read from a state file of a version that saved less of a week.
        let old: Week = serde_json::from_str(r#"{"start":200,"prompts":5}"#).unwrap();
        assert_eq!(old, Week { start: 200, prompts: 5, ..Week::default() });
    }

    /// A week saved before the agents were told apart gets them from the same count, not from one
    /// that found less.
    #[test]
    fn a_saved_week_learns_which_agent_did_what() {
        use crate::stats::AgentUse;
        let part = |agent, output| AgentUse { agent, sessions: 1, prompts: 2, output, cost: 0.5, working: 60 };
        let agents = AgentWeek::of(&[part(Provider::Claude, 100), part(Provider::Codex, 400)]);
        assert_eq!(
            agents.iter().map(AgentWeek::who).collect::<Vec<_>>(),
            [Some(Provider::Codex), Some(Provider::Claude)]
        );
        let old = Week { start: 200, prompts: 4, tokens: 500, ..Week::default() };
        let new = Week { agents, ..old.clone() };
        assert!(new.more_than(&old) && !old.more_than(&new) && !new.more_than(&new));
        let mut saved = vec![old.clone()];
        assert!(save_weeks(&mut saved, std::slice::from_ref(&new), 7 * 86_400 * 2));
        assert_eq!(saved, std::slice::from_ref(&new));
        assert!(!Week { tokens: 300, ..new.clone() }.more_than(&old));
        // Kept in the state file; an agent of a newer version is none this one knows.
        let text = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<Week>(&text).unwrap(), new);
        assert_eq!(AgentWeek { agent: "other".into(), ..AgentWeek::default() }.who(), None);
    }

    /// A saved week shows only what the agents that are on did, and stays saved whole.
    #[test]
    fn saved_weeks_leave_out_agents_that_are_off() {
        use crate::stats::AgentUse;
        let part = |agent, prompts| AgentUse { agent, sessions: 1, prompts, output: 100, cost: 0.5, working: 60 };
        let claude = Week { start: 0, sessions: 1, prompts: 8, tokens: 100, cost: 0.5, working: 60, ..Week::default() };
        let both = Week {
            sessions: 2,
            prompts: 10,
            tokens: 200,
            cost: 1.0,
            working: 120,
            agents: AgentWeek::of(&[part(Provider::Claude, 8), part(Provider::Codex, 2)]),
            ..claude.clone()
        };
        let codex_only = |who| who == Provider::Codex;
        // The count, without Claude too, doesn't bring its numbers back.
        let codex = Week { prompts: 2, agents: AgentWeek::of(&[part(Provider::Codex, 2)]), ..claude.clone() };
        for counted in [vec![], vec![codex.clone()]] {
            assert_eq!(all_weeks(std::slice::from_ref(&both), counted, codex_only), std::slice::from_ref(&codex));
        }
        assert_eq!(all_weeks(std::slice::from_ref(&both), vec![], |_| true), [both]);
        // From before they were told apart: Claude Code's, mostly.
        assert!(all_weeks(std::slice::from_ref(&claude), vec![], codex_only).is_empty());
        let told = |w: &Week, codex| w.mixed(|who| who != Provider::Codex || codex).is_some();
        assert!(told(&claude, false) && !told(&claude, true) && !told(&codex, false));
        assert_eq!(all_weeks(std::slice::from_ref(&claude), vec![], |w| w == Provider::Claude), [claude]);
    }

    /// After a trip to another time zone every week's Monday starts at another time: still the
    /// same weeks, listed, saved and summed up once.
    #[test]
    fn another_time_zone_makes_no_new_weeks() {
        let monday = 1_793_577_600;
        let week = |start: i64, prompts: u32| Week { start, prompts, ..Week::default() };
        let mut saved = vec![week(monday, 5)];
        let moved = monday - 9 * HOUR;
        assert!(!save_weeks(&mut saved, &[week(moved, 5)], monday + 7 * 86_400));
        assert_eq!(saved, [week(monday, 5)]);
        // Listed from where it starts now, with the count that found more.
        assert_eq!(all_weeks(&saved, vec![week(moved, 3)], |_| true), [week(moved, 5)]);
        // Saved twice by an earlier version: once from now on.
        let mut twice = vec![week(monday, 5), week(moved, 6), week(monday - 7 * 86_400, 1)];
        assert!(save_weeks(&mut twice, &[], monday));
        assert_eq!(twice, [week(moved, 6), week(monday - 7 * 86_400, 1)]);
        // The summary given for it doesn't come again.
        let east = |_: i64| 9 * HOUR;
        let run = std::time::Duration::ZERO;
        assert_eq!(summary_due(monday + 9 * HOUR, &east, Some(monday), run), None);
    }

    #[test]
    fn sums_up_the_week() {
        assert!(week_text(&Week::default()).is_none());
        let w = Week { prompts: 74, tokens: 843_000, cost: 50.55, working: 7 * 3600 + 48 * 60, ..Week::default() };
        let (head, detail) = week_text(&w).unwrap();
        assert_eq!(head, "Your week: 74 prompts, 843k tokens");
        assert!(detail.contains("$50.55") && detail.ends_with("7h 48m working"), "{detail}");
    }

    #[test]
    fn copilot_warns_at_the_weekly_level_and_95() {
        let reset = T + 10 * 86_400;
        let at = |used: f64| Limit { used, resets_at: Some(reset) };
        assert!(copilot_warnings(at(70.0), reset, 80, T).is_empty());
        let keys = |w: Vec<Warning>| w.into_iter().map(|w| w.key).collect::<Vec<_>>();
        assert_eq!(keys(copilot_warnings(at(81.0), reset, 80, T)), ["copilot80"]);
        // The higher one first: it's the one shown.
        assert_eq!(keys(copilot_warnings(at(96.0), reset, 80, T)), ["copilot95", "copilot80"]);
        assert!(copilot_warnings(at(96.0), reset, 0, T).is_empty());
        assert_eq!(copilot_warnings(at(96.0), reset, 80, T)[0].headline, "Copilot's monthly limit at 96 %");
    }

    #[test]
    fn the_summary_comes_on_monday_morning_once() {
        let run = std::time::Duration::ZERO;
        // Monday 2026-11-02 00:00 UTC.
        let monday = 1_793_577_600;
        let utc = |_: i64| 0;
        assert_eq!(summary_due(monday + 8 * HOUR - 1, &utc, None, run), None);
        assert_eq!(summary_due(monday + 8 * HOUR, &utc, None, run), Some(monday));
        assert_eq!(summary_due(monday + 3 * 86_400, &utc, None, run), Some(monday));
        // Given for this week already; last week's doesn't count.
        assert_eq!(summary_due(monday + 9 * HOUR, &utc, Some(monday), run), None);
        assert_eq!(summary_due(monday + 9 * HOUR, &utc, Some(monday - 7 * 86_400), run), Some(monday));
        // An hour east of UTC: local midnight is an hour earlier.
        let east = |_: i64| 3600;
        assert_eq!(summary_due(monday + 7 * HOUR, &east, None, run), Some(monday - HOUR));
        // It tells the week before, from its own Monday.
        assert_eq!(summary_span(monday, monday + 9 * HOUR, &utc), (monday - 7 * 86_400, monday));
    }

    /// A week of transcripts, counted as the summary tells it.
    #[test]
    fn counts_a_week_from_transcripts() {
        let dir = std::env::temp_dir().join(format!("trayward-alerts-week-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let project = dir.join("projects").join("-home-u-shop");
        std::fs::create_dir_all(&project).unwrap();
        let line = |ts: &str, text: &str| {
            format!(r#"{{"type":"user","timestamp":"{ts}","message":{{"role":"user","content":"{text}"}}}}"#)
        };
        // Two prompts in the week, one after it.
        let lines = [
            line("2026-11-03T09:00:00Z", "Fix the bug"),
            line("2026-11-04T09:00:00Z", "And the test"),
            line("2026-11-10T09:00:00Z", "Next week"),
        ];
        std::fs::write(project.join("a.jsonl"), lines.join("\n") + "\n").unwrap();
        let roots = [crate::registry::Source { distro: None, config_dir: dir.clone() }];
        let monday = 1_793_577_600;
        let week = count_week(&roots, (monday, monday + 7 * 86_400), &|_| 0, &Default::default());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((week.start, week.sessions, week.prompts), (monday, 1, 2));
    }

    #[test]
    fn counts_down_near_the_limit() {
        let near = Some(Limit { used: 96.0, resets_at: Some(T + 2 * HOUR + 10 * 60) });
        let far = Some(Limit { used: 40.0, resets_at: Some(T + HOUR) });
        assert_eq!(countdowns([near, far], 95, T), [Some("2h 10m".to_string()), None]);
        assert_eq!(countdowns([near, far], 0, T), [None, None]);
        // Reset already: nothing to count down.
        assert_eq!(countdowns([near, None], 95, T + 3 * HOUR), [None, None]);
    }
}
