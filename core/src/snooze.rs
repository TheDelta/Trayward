//! Notifications held back for a while: the choices both apps' menus offer, and until when.

use crate::i18n::{f, t};
use crate::timefmt;

/// Snooze for: label (translated where it's shown) and minutes (0: until 8:00 tomorrow).
pub const CHOICES: [(&str, i64); 4] =
    [("30 minutes", 30), ("1 hour", 60), ("2 hours", 120), ("Until tomorrow morning", 0)];

/// When a snooze of `minutes` from `now` ends (0: at 8:00 next).
pub fn until(minutes: i64, now: i64) -> i64 {
    match minutes {
        0 => timefmt::next_local(now, 8),
        minutes => now + minutes * 60,
    }
}

/// The menu's words over the choices.
pub fn title() -> &'static str {
    t("Snooze notifications")
}

/// The menu's entry that ends a snooze until `until`.
pub fn resume_line(until: i64) -> String {
    f("Snoozed until {0}: resume", &[&timefmt::local_time(until, true)])
}

/// A tooltip's row: its label, and until when.
pub fn row(until: i64) -> (&'static str, String) {
    (t("Snoozed"), f("until {0}", &[&timefmt::local_time(until, true)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_after_its_minutes_or_in_the_morning() {
        let now = 1_794_490_000;
        assert_eq!(until(30, now), now + 1800);
        let morning = until(0, now);
        assert!(morning > now && morning <= now + 25 * 3600);
        crate::i18n::set(crate::i18n::Choice::English);
        assert!(resume_line(morning).starts_with("Snoozed until "));
        let (label, line) = row(morning);
        assert!(label == "Snoozed" && line.starts_with("until "));
        assert_eq!(title(), "Snooze notifications");
    }
}
