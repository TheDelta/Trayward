//! When to ask for the usage, and what a reading changes, for every app the same: the
//! interval and its back-off after rate limits, the server's `Retry-After`, the plan's
//! name every few hours (and a pause after a check that failed), a rest after a refresh
//! by hand, the history the forecast reads. The app keeps one [`Refresh`], runs the
//! requests it asks for (on a thread of its own) and hands it what came back.

use crate::forecast::{self, Sample};
use crate::os;
use crate::timefmt;
use crate::usage::{self, FetchError, Usage};
use std::time::Duration;

/// How often the usage can be asked for (seconds), in both apps.
pub const INTERVALS: [u32; 5] = [60, 120, 300, 600, 900];

/// How often the session lists are read again, in seconds: the choices.
pub const SESSION_POLLS: [u32; 3] = [2, 5, 10];
/// How often the plan's name is asked for: it changes rarely, and the login file's is
/// only updated when signing in.
pub const PLAN_EVERY_SECS: i64 = 6 * 3600;
/// After a plan check that failed, the next comes this much later (not with every
/// refresh, and not only after the usual hours).
pub const PLAN_RETRY_SECS: i64 = 15 * 60;
/// A refresh by hand rests this long before the next: the usage API is rate-limited.
pub const REST: Duration = Duration::from_secs(15);

/// When to ask for the usage next.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Refresh {
    /// Rate limits in a row, for the back-off.
    rate_limited: u32,
    /// The server asked to wait: until then on the steady clock ([`os::steady`]), so a clock set
    /// forward or back (a time sync after sleep, another system booted) neither ends the wait
    /// before the server's time nor holds the usage longer, and sleep counts.
    held: Option<Duration>,
    /// After a rate limit, when the next request is due by the back-off (on the steady clock too):
    /// what starts on its own waits for it, a refresh by hand doesn't.
    backoff: Option<Duration>,
    /// When the plan's name was last asked for (or when a failed check counts from).
    plan_checked: Option<i64>,
    /// When a refresh by hand last started (unix milliseconds).
    by_hand: Option<i64>,
}

/// What a reading says about the plan's name.
#[derive(Clone, Debug, PartialEq, Eq)]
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

    /// How long the server asked to wait still (seconds, rounded up); `None` when a request
    /// may go now.
    pub fn held_for(&self) -> Option<u32> {
        self.held_for_at(os::steady())
    }

    fn held_for_at(&self, at: Duration) -> Option<u32> {
        left(self.held, at)
    }

    /// How long after rate limits the next request waits still (seconds, rounded up), when the app
    /// wants one before its time: Claude Code was switched on again. `None` when it may go now.
    pub fn backs_off_for(&self) -> Option<u32> {
        left(self.held.max(self.backoff), os::steady())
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
        let at = os::steady();
        self.held = retry_after.map(|s| at + Duration::from_secs(u64::from(s.min(usage::MAX_RETRY_AFTER_SECS))));
        let wait = usage::fetch_wait(interval, self.rate_limited, retry_after);
        self.backoff = (self.rate_limited > 0).then(|| at + Duration::from_secs(u64::from(wait)));
        wait
    }
}

/// The seconds left at `at` until `until`, rounded up; `None` once it's over.
fn left(until: Option<Duration>, at: Duration) -> Option<u32> {
    let left = until?.saturating_sub(at);
    let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    (secs > 0).then(|| u32::try_from(secs).unwrap_or(u32::MAX))
}

/// How often a limit that another program is asked for (Codex's, Copilot's) is asked again.
const ASK_EVERY: Duration = Duration::from_secs(5 * 60);
/// After a failure, this much later, doubling with each in a row up to [`ASK_RETRY_MAX`] (no such
/// plan, logged out, offline: no point asking every minute).
const ASK_RETRY: Duration = Duration::from_secs(60);
const ASK_RETRY_MAX: Duration = Duration::from_secs(30 * 60);

/// How long to wait before asking such a program again, after `failures` failures in a row.
pub(crate) fn ask_after(failures: u32) -> Duration {
    match failures {
        0 => ASK_EVERY,
        n => ASK_RETRY.saturating_mul(1 << (n - 1).min(10)).min(ASK_RETRY_MAX),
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
    fn asks_less_often_while_it_fails() {
        assert_eq!(ask_after(0), ASK_EVERY);
        assert_eq!(ask_after(1), Duration::from_secs(60));
        assert_eq!(ask_after(2), Duration::from_secs(120));
        assert_eq!(ask_after(5), Duration::from_secs(960));
        assert_eq!(ask_after(6), ASK_RETRY_MAX);
        assert_eq!(ask_after(99), ASK_RETRY_MAX);
    }

    #[test]
    fn backs_off_after_rate_limits_and_waits_as_asked() {
        let (mut r, mut plan, mut history) = (Refresh::default(), None, Vec::new());
        let limited = Err(FetchError::RateLimited(Some(600)));
        assert_eq!(r.fetched(&limited, Plan::NotAsked, &mut plan, &mut history, 120, 1000), 600);
        // On the steady clock, whatever the wall clock does meanwhile.
        let from = r.held.unwrap() - Duration::from_secs(600);
        assert_eq!(r.held_for_at(from), Some(600));
        assert_eq!(r.held_for_at(from + Duration::from_millis(300_500)), Some(300));
        assert_eq!(r.held_for_at(from + Duration::from_secs(600)), None);
        assert!(r.held_for().is_some_and(|s| s <= 600));
        // Doubled for each in a row.
        assert_eq!(
            r.fetched(&Err(FetchError::RateLimited(None)), Plan::NotAsked, &mut plan, &mut history, 120, 2000),
            480
        );
        assert_eq!(r.held_for(), None);
        // The server named no time: a refresh by hand may go, what starts on its own waits.
        assert!(r.backs_off_for().is_some_and(|s| (470..=480).contains(&s)));
        // A reading ends it.
        assert_eq!(r.fetched(&Ok(usage(10.0)), Plan::NotAsked, &mut plan, &mut history, 120, 3000), 120);
        assert_eq!(history.len(), 1);
        assert_eq!(r.backs_off_for(), None);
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
