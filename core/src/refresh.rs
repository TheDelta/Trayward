//! When to ask for the usage, and what a reading changes, for every app the same: the
//! interval and its back-off after rate limits, the server's `Retry-After`, the plan's
//! name every few hours (and a pause after a check that failed), a rest after a refresh
//! by hand, the history the forecast reads. The app keeps one [`Refresh`], runs the
//! requests it asks for (on a thread of its own) and hands it what came back.

use crate::forecast::{self, Sample};
use crate::timefmt;
use crate::usage::{self, FetchError, Usage};
use std::time::Duration;

/// How often the plan's name is asked for: it changes rarely, and the login file's is
/// only updated when signing in.
pub const PLAN_EVERY_SECS: i64 = 6 * 3600;
/// After a plan check that failed, the next comes this much later (not with every
/// refresh, and not only after the usual hours).
pub const PLAN_RETRY_SECS: i64 = 15 * 60;
/// A refresh by hand rests this long before the next: the usage API is rate-limited.
pub const REST: Duration = Duration::from_secs(15);
/// Right after the start, changes were there before it: the apps announce nothing yet
/// (and a warning waits for the next reading rather than be lost at login, before the
/// desktop's notifications are up).
pub const STARTUP_QUIET: Duration = Duration::from_secs(10);

/// When to ask for the usage next.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Refresh {
    /// Rate limits in a row, for the back-off.
    rate_limited: u32,
    /// The server asked to wait: from when, until when (unix seconds).
    held: Option<(i64, i64)>,
    /// When the plan's name was last asked for (or when a failed check counts from).
    plan_checked: Option<i64>,
    /// When a refresh by hand last started (unix milliseconds).
    by_hand: Option<i64>,
}

/// What a reading says about the plan's name.
pub enum Plan {
    /// Not asked for this time.
    NotAsked,
    /// Asked for: its name, or `None` if the check failed.
    Asked(Option<String>),
}

impl Refresh {
    /// Whether the plan's name is due with the next request.
    pub fn plan_due(&self, now: i64) -> bool {
        timefmt::due(self.plan_checked, PLAN_EVERY_SECS, now)
    }

    /// How long the server asked to wait still (seconds); `None` when a request may go now.
    pub fn held_for(&self, now: i64) -> Option<u32> {
        let (from, until) = self.held?;
        // Never longer than the server asked for: a clock set back since (a time sync after
        // sleep, another system booted) would otherwise hold the usage for as long as it went
        // back, and refuse a refresh by hand too.
        let left = (until - now).min(until - from);
        (left > 0).then(|| u32::try_from(left).unwrap_or(u32::MAX))
    }

    /// Whether a refresh by hand may start now (`now_ms`), and if so, notes it.
    pub fn by_hand(&mut self, now_ms: i64) -> bool {
        let rest = REST.as_millis() as i64;
        if self.by_hand.is_some_and(|t| (0..rest).contains(&(now_ms - t))) {
            return false;
        }
        self.by_hand = Some(now_ms);
        true
    }

    /// Takes in what a request brought: the usage (or why not) and the plan's name. Adds
    /// the weekly limit's reading to `history`, and keeps `plan` up to date. Returns how
    /// long to wait before the next request (seconds), from `interval`.
    pub fn fetched(
        &mut self,
        result: &Result<Usage, FetchError>,
        asked: Plan,
        plan: &mut Option<String>,
        history: &mut Vec<Sample>,
        interval: u32,
        now: i64,
    ) -> u32 {
        match asked {
            Plan::Asked(Some(name)) => {
                *plan = Some(name);
                self.plan_checked = Some(now);
            }
            // Failed: the plan stays as it was, and the next try waits a while.
            Plan::Asked(None) => self.plan_checked = Some(now - PLAN_EVERY_SECS + PLAN_RETRY_SECS),
            Plan::NotAsked => {}
        }
        let mut retry_after = None;
        match result {
            Ok(u) => {
                self.rate_limited = 0;
                if let Some(w) = u.weekly {
                    // The percentage fell, or jumped, within its window: likely the plan
                    // changed (a bigger limit, or a smaller one). Its name now, with the
                    // next request.
                    if forecast::plan_may_have_changed(history.last(), w.used, w.resets_at) {
                        self.plan_checked = None;
                    }
                    let sample = Sample { at: now, used: w.used, resets_at: w.resets_at, plan: plan.clone() };
                    forecast::record(history, sample);
                }
            }
            Err(FetchError::RateLimited(after)) => {
                retry_after = *after;
                self.rate_limited += 1;
            }
            Err(_) => self.rate_limited = 0,
        }
        self.held = retry_after.map(|s| (now, now + i64::from(s.min(usage::MAX_RETRY_AFTER_SECS))));
        usage::fetch_wait(interval, self.rate_limited, retry_after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Limit;

    fn usage(used: f64) -> Usage {
        Usage { weekly: Some(Limit { used, resets_at: Some(1_000_000) }), ..Default::default() }
    }

    #[test]
    fn backs_off_after_rate_limits_and_waits_as_asked() {
        let (mut r, mut plan, mut history) = (Refresh::default(), None, Vec::new());
        let limited = Err(FetchError::RateLimited(Some(600)));
        assert_eq!(r.fetched(&limited, Plan::NotAsked, &mut plan, &mut history, 120, 1000), 600);
        assert_eq!(r.held_for(1000), Some(600));
        assert_eq!(r.held_for(1600), None);
        // The clock set back an hour meanwhile: still no longer than the server asked for.
        assert_eq!(r.held_for(1000 - 3600), Some(600));
        assert_eq!(r.held_for(1300), Some(300));
        // Doubled for each in a row.
        assert_eq!(
            r.fetched(&Err(FetchError::RateLimited(None)), Plan::NotAsked, &mut plan, &mut history, 120, 2000),
            480
        );
        assert_eq!(r.held_for(2000), None);
        // A reading ends it.
        assert_eq!(r.fetched(&Ok(usage(10.0)), Plan::NotAsked, &mut plan, &mut history, 120, 3000), 120);
        assert_eq!(history.len(), 1);
    }

    #[test]
    fn asks_for_the_plan_every_few_hours_and_waits_after_a_failure() {
        let (mut r, mut plan, mut history) = (Refresh::default(), None, Vec::new());
        assert!(r.plan_due(0));
        r.fetched(&Ok(usage(10.0)), Plan::Asked(Some("Max".into())), &mut plan, &mut history, 120, 100);
        assert_eq!(plan.as_deref(), Some("Max"));
        assert!(!r.plan_due(100 + 3600) && r.plan_due(100 + PLAN_EVERY_SECS));
        // A failed check: the name stays, the next try in a quarter of an hour, not every refresh.
        r.fetched(&Ok(usage(10.0)), Plan::Asked(None), &mut plan, &mut history, 120, 50_000);
        assert_eq!(plan.as_deref(), Some("Max"));
        assert!(!r.plan_due(50_000 + 120) && r.plan_due(50_000 + PLAN_RETRY_SECS));
        // The weekly percentage fell within its window: the plan may have changed.
        r.fetched(&Ok(usage(2.0)), Plan::NotAsked, &mut plan, &mut history, 120, 50_200);
        assert!(r.plan_due(50_200));
    }

    #[test]
    fn a_refresh_by_hand_rests() {
        let mut r = Refresh::default();
        assert!(r.by_hand(1000));
        assert!(!r.by_hand(1000 + 5_000));
        assert!(r.by_hand(1000 + 15_000));
        // A clock set back doesn't hold it for good.
        assert!(r.by_hand(0));
    }
}
