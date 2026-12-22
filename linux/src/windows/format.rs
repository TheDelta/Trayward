//! Numbers and times as the windows show them, in the user's language.

use crate::i18n::f;
use trayward_core::i18n::{self, Lang};

/// A count with its thousands grouped: `12,345` (German `12.345`).
pub fn count(n: u64) -> String {
    let sep = if i18n::lang() == Lang::De { '.' } else { ',' };
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

/// A length of time: `12m`, `3h 05m`, `2d 4h`.
pub fn duration(secs: i64) -> String {
    let m = secs.max(0) / 60;
    match (m / 1440, (m % 1440) / 60, m % 60) {
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m:02}m"),
        (d, h, _) => f("{0}d {1}h", &[&d, &h]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::i18n::Choice;

    #[test]
    fn groups_thousands_as_the_language_does() {
        i18n::set(Choice::English);
        assert_eq!(count(0), "0");
        assert_eq!(count(999), "999");
        assert_eq!(count(1000), "1,000");
        assert_eq!(count(1_234_567), "1,234,567");
        i18n::set(Choice::German);
        assert_eq!(count(12_345), "12.345");
        i18n::set(Choice::English);
    }

    #[test]
    fn says_how_long() {
        i18n::set(Choice::English);
        assert_eq!(duration(-5), "0m");
        assert_eq!(duration(59), "0m");
        assert_eq!(duration(12 * 60), "12m");
        assert_eq!(duration(3 * 3600 + 5 * 60), "3h 05m");
        assert_eq!(duration(2 * 86_400 + 4 * 3600 + 59), "2d 4h");
        i18n::set(Choice::German);
        assert_eq!(duration(2 * 86_400 + 4 * 3600), "2T 4h");
        i18n::set(Choice::English);
    }
}
