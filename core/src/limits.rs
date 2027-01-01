//! The weekly limit of one agent: what the settings say of it, and what Trayward keeps of its
//! readings. Claude Code and Codex each have their own of both, so one can split its week by hand
//! and warn early while the other goes by itself: nothing here is shared between them.

use crate::alerts::{FIVE_HOUR_LEVELS, Levels, WEEKLY_LEVELS};
use crate::codex;
use crate::forecast::{self, Budget, DAY_BUDGET_MAX, DayBudgets, LimitWeek, Plan, Sample};
use crate::provider::Provider;
use crate::stats::Offset;
use crate::usage::{Limit, Usage};
use serde::{Deserialize, Serialize};

/// The agents whose weekly limit is split into days, in the order they're shown.
pub const AGENTS: [Provider; 2] = [Provider::Claude, Provider::Codex];

/// What the settings say of one agent's limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// How each day's share of the weekly limit is set.
    pub daily_budget: Budget,
    /// The user's own budgets for some weekdays (Monday first, percent of the week).
    pub day_budgets: Option<DayBudgets>,
    /// The level the weekly limit warns from (percent, 0: never), one of [`WEEKLY_LEVELS`].
    pub warn_weekly: u8,
    /// The 5-hour limit's, one of [`FIVE_HOUR_LEVELS`].
    pub warn_five_hour: u8,
    /// Warn when the pace would use up the weekly limit before it resets.
    pub warn_pace: bool,
    /// Tell when a limit that was nearly used up resets.
    pub notify_free: bool,
    /// On plans without a 5-hour limit, simulate one (a day's share of the week).
    pub simulate_five_hour: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let levels = Levels::default();
        Settings {
            daily_budget: Budget::default(),
            day_budgets: None,
            warn_weekly: levels.weekly,
            warn_five_hour: levels.five_hour,
            warn_pace: levels.pace,
            notify_free: true,
            simulate_five_hour: false,
        }
    }
}

impl Settings {
    /// How the week is split into its days.
    pub fn split(&self) -> (Budget, Option<DayBudgets>) {
        (self.daily_budget, self.day_budgets)
    }

    /// The warnings' levels.
    pub fn levels(&self) -> Levels {
        Levels { weekly: self.warn_weekly, five_hour: self.warn_five_hour, pace: self.warn_pace }
    }

    /// Each one of its choices: one that isn't (a typo by hand) is its default.
    pub fn checked(self) -> Settings {
        let d = Settings::default();
        let one_of = |v: u8, choices: &[u8], default: u8| if choices.contains(&v) { v } else { default };
        Settings {
            warn_weekly: one_of(self.warn_weekly, &WEEKLY_LEVELS, d.warn_weekly),
            warn_five_hour: one_of(self.warn_five_hour, &FIVE_HOUR_LEVELS, d.warn_five_hour),
            // More than the week for one day: the days share the week then.
            day_budgets: self
                .day_budgets
                .filter(|days| days.iter().flatten().all(|v| *v <= DAY_BUDGET_MAX))
                .and_then(forecast::own_budgets),
            ..self
        }
    }
}

/// What's kept of an agent's weekly limit across restarts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// Its readings.
    pub history: Vec<Sample>,
    /// Its windows that are over, with their days, the latest first.
    pub weeks: Vec<LimitWeek>,
}

impl Kept {
    /// What can be read of it in a damaged state file, reading by reading.
    pub(crate) fn readable(v: &serde_json::Value) -> Kept {
        Kept { history: crate::store::items(&v["history"]), weeks: crate::store::items(&v["weeks"]) }
    }

    /// The weekly limit as last read: for a program that only has the state file.
    pub fn latest(&self) -> Option<Limit> {
        self.history.last().map(|s| Limit { used: s.used, resets_at: s.resets_at })
    }

    /// Takes in what Codex reported of its limits (on the `plan` it named), and saves the windows
    /// that are over, split as `split` says. Codex repeats its last report until it's used again:
    /// only a newer one is a reading. Returns whether anything changed.
    pub fn note_codex(
        &mut self,
        l: &codex::Limits,
        plan: Option<&str>,
        now: i64,
        split: (Budget, Option<DayBudgets>),
        offset: Offset,
    ) -> bool {
        // (A clock that was ahead when the last one was written would hold back all that follow.)
        let newer = self.history.last().is_none_or(|last| l.at > last.at || last.at > now);
        let Some(w) = l.weekly.filter(|_| newer && l.at <= now) else { return false };
        // Another window began: the one before is saved first, while its readings are still kept.
        let other = self.history.last().is_some_and(|last| !forecast::same_window(last.resets_at, w.resets_at));
        let ended = other && self.save_ended(now, split, offset);
        let before = self.history.len();
        let sample = Sample { at: l.at, used: w.used, resets_at: w.resets_at, plan: plan.map(str::to_string) };
        let last = self.history.last().cloned();
        forecast::record(&mut self.history, sample);
        let recorded = self.history.len() != before || self.history.last() != last.as_ref();
        self.save_ended(now, split, offset) || recorded || ended
    }

    /// Saves the windows that are over with their days as `split` says, before the settings or the
    /// next readings change them. Returns whether anything changed.
    pub fn save_ended(&mut self, now: i64, split: (Budget, Option<DayBudgets>), offset: Offset) -> bool {
        forecast::save_limit_weeks(&mut self.weeks, &self.history, now, split, offset)
    }
}

impl codex::Limits {
    /// As the usage that forecasts and warnings go by.
    pub fn usage(&self) -> Usage {
        Usage { five_hour: self.five_hour, weekly: self.weekly, fable: None }
    }
}

/// The weekly limit split into its days as `s` says, when its reset is known and still to come.
pub fn week_plan(history: &[Sample], weekly: Option<Limit>, s: &Settings, now: i64, offset: Offset) -> Option<Plan> {
    let w = weekly?;
    let reset = w.resets_at.filter(|r| *r > now)?;
    Some(forecast::plan_with(history, w.used_at(now), reset, now, s.split(), offset))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forecast::{DEFAULT_SPLIT, WEEK};

    const NOW: i64 = 1_800_000_000;
    const HOUR: i64 = 3600;

    fn limits(at: i64, used: f64, reset: i64) -> codex::Limits {
        codex::Limits { five_hour: None, weekly: Some(Limit { used, resets_at: Some(reset) }), at }
    }

    #[test]
    fn a_codex_report_is_one_reading() {
        let reset = NOW + 3 * 86_400;
        let mut kept = Kept::default();
        let note = |k: &mut Kept, l: codex::Limits, now| k.note_codex(&l, Some("Plus"), now, DEFAULT_SPLIT, &|_| 0);
        assert!(note(&mut kept, limits(NOW, 20.0, reset), NOW));
        // The same one again, and an older one: nothing new.
        assert!(!note(&mut kept, limits(NOW, 20.0, reset), NOW + HOUR));
        assert!(!note(&mut kept, limits(NOW - HOUR, 18.0, reset), NOW + HOUR));
        // One from the future is no reading.
        assert!(!note(&mut kept, limits(NOW + 9 * HOUR, 50.0, reset), NOW + HOUR));
        assert!(note(&mut kept, limits(NOW + HOUR, 24.0, reset), NOW + HOUR));
        assert_eq!(kept.history.iter().map(|s| s.used).collect::<Vec<_>>(), [20.0, 24.0]);
        assert_eq!(kept.history[0].plan.as_deref(), Some("Plus"));
        assert_eq!(kept.latest(), Some(Limit { used: 24.0, resets_at: Some(reset) }));
        // Without a weekly limit there's nothing to keep.
        assert!(!note(&mut kept, codex::Limits { weekly: None, ..limits(NOW + 2 * HOUR, 0.0, reset) }, NOW + 3 * HOUR));
        // A clock that was ahead once doesn't hold back the readings after it.
        kept.history.push(Sample { at: NOW + 99 * HOUR, used: 25.0, resets_at: Some(reset), plan: None });
        assert!(note(&mut kept, limits(NOW + 4 * HOUR, 30.0, reset), NOW + 4 * HOUR));
    }

    #[test]
    fn a_codex_week_that_ended_is_saved() {
        let (first, second) = (NOW + HOUR, NOW + HOUR + WEEK);
        let mut kept = Kept::default();
        kept.note_codex(&limits(NOW, 64.0, first), None, NOW, DEFAULT_SPLIT, &|_| 0);
        assert!(kept.weeks.is_empty());
        let later = first + HOUR;
        kept.note_codex(&limits(later, 1.0, second), None, later, DEFAULT_SPLIT, &|_| 0);
        assert_eq!(kept.weeks.iter().map(|w| (w.resets_at, w.used)).collect::<Vec<_>>(), [(first, 64.0)]);
    }

    /// Budgets changed between a window's end and Codex's next report: it keeps the days it had.
    /// Nor is it lost when the next report is months later.
    #[test]
    fn an_ended_week_keeps_its_budgets() {
        let first = NOW + HOUR;
        let mut kept = Kept::default();
        kept.note_codex(&limits(NOW, 64.0, first), None, NOW, DEFAULT_SPLIT, &|_| 0);
        let mut late = kept.clone();
        assert!(kept.save_ended(first + HOUR, DEFAULT_SPLIT, &|_| 0));
        let days = kept.weeks[0].days;
        let by_hand = (Budget::Even, Some([Some(40), None, None, None, None, None, None]));
        let later = first + 3 * 86_400;
        kept.note_codex(&limits(later, 1.0, later + WEEK), None, later, by_hand, &|_| 0);
        assert_eq!((kept.weeks.len(), &kept.weeks[0].days), (1, &days));
        let later = first + 12 * WEEK;
        assert!(late.note_codex(&limits(later, 1.0, later + WEEK), None, later, DEFAULT_SPLIT, &|_| 0));
        assert_eq!(late.weeks.iter().map(|w| w.used).collect::<Vec<_>>(), [64.0]);
    }

    /// An unused window whose reset moves along with the clock is no week after the other.
    #[test]
    fn an_idle_window_that_moves_makes_no_weeks() {
        let mut kept = Kept::default();
        for h in 0..30 {
            let at = NOW + h * HOUR;
            kept.note_codex(&limits(at, 0.0, at + WEEK), None, at, DEFAULT_SPLIT, &|_| 0);
        }
        let reset = NOW + 30 * HOUR + WEEK;
        kept.note_codex(&limits(NOW + 31 * HOUR, 12.0, reset), None, NOW + 31 * HOUR, DEFAULT_SPLIT, &|_| 0);
        kept.save_ended(reset + HOUR, DEFAULT_SPLIT, &|_| 0);
        assert_eq!(kept.weeks.iter().map(|w| (w.resets_at, w.used)).collect::<Vec<_>>(), [(reset, 12.0)]);
    }

    /// Two agents with the same readings, one split by hand and one by itself: each its own days.
    #[test]
    fn each_agent_splits_its_own_week() {
        // A Monday, 00:00 UTC.
        let start = 1_793_577_600;
        let (now, reset) = (start + 12 * HOUR, start + WEEK);
        let weekly = Some(Limit { used: 5.0, resets_at: Some(reset) });
        let by_hand =
            Settings { day_budgets: Some([Some(40), None, None, None, None, None, None]), ..Settings::default() };
        let plan = |s: &Settings| week_plan(&[], weekly, s, now, &|_| 0).unwrap();
        assert_eq!(plan(&by_hand).days[0].budget, 40.0);
        assert!((plan(&Settings::default()).days[0].budget - 100.0 / 7.0).abs() < 0.01);
        // No plan without a limit, or once it has reset.
        assert!(week_plan(&[], None, &by_hand, now, &|_| 0).is_none());
        assert!(week_plan(&[], weekly, &by_hand, reset, &|_| 0).is_none());
    }

    #[test]
    fn a_level_that_is_no_choice_is_the_default() {
        let odd = Settings {
            warn_weekly: 81,
            warn_five_hour: 1,
            day_budgets: Some([Some(101), None, None, None, None, None, None]),
            notify_free: false,
            ..Settings::default()
        };
        assert_eq!(odd.checked(), Settings { notify_free: false, ..Settings::default() });
        let fine = Settings { warn_weekly: 0, warn_five_hour: 95, ..Settings::default() };
        assert_eq!(fine.checked(), fine);
    }

    #[test]
    fn a_damaged_part_loses_only_itself() {
        let v = serde_json::json!({
            "history": [{"at": 1, "used": 5.0, "resets_at": null}, {"at": "x"}],
            "weeks": [{"resets_at": 9, "used": 3.0}, 7],
        });
        let kept = Kept::readable(&v);
        assert_eq!((kept.history.len(), kept.weeks.len()), (1, 1));
        assert_eq!(Kept::readable(&serde_json::Value::Null), Kept::default());
    }
}
