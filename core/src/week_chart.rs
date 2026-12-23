//! The weekly limit drawn over its week: the readings of the week under way, the weeks before
//! it to compare with, and what the chart says about them. Both apps draw it from this.

use crate::forecast::{Sample, WEEK};
use crate::i18n::{f, t};
use crate::os;

/// Readings whose resets are this close (in seconds) are of the same week.
const SAME_RESET: i64 = 3600;
/// Most earlier weeks a chart shows.
const EARLIER: usize = 3;
/// An earlier week says how it stood at a time only with a reading this close to it.
const NEAR: i64 = 6 * 3600;

/// The weekly limit over its week.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WeekChart {
    /// When the week under way ends; none without a reading that says so.
    pub reset: Option<i64>,
    /// Percent used as of the latest reading.
    pub used: Option<f64>,
    /// The week's readings: when, and percent used.
    pub samples: Vec<(i64, f64)>,
    /// The weeks before it, the latest first, at most three: each one's readings by the seconds
    /// into its week.
    pub earlier: Vec<Vec<(i64, f64)>>,
}

impl WeekChart {
    /// The chart of the week that ends at `reset`, from the limit's readings.
    pub fn of(history: &[Sample], reset: Option<i64>) -> WeekChart {
        let used = history.last().map(|s| s.used);
        let Some(reset) = reset else { return WeekChart { used, ..WeekChart::default() } };
        let mut earlier: Vec<(i64, Vec<(i64, f64)>)> = Vec::new();
        for s in history {
            let Some(r) = s.resets_at.filter(|r| *r < reset - SAME_RESET) else { continue };
            if s.at < r - WEEK || s.at > r {
                continue;
            }
            let point = (s.at - (r - WEEK), s.used);
            match earlier.iter_mut().find(|(r0, _)| (r0 - r).abs() < SAME_RESET) {
                Some((_, points)) => points.push(point),
                None => earlier.push((r, vec![point])),
            }
        }
        earlier.sort_by_key(|(r, _)| std::cmp::Reverse(*r));
        earlier.truncate(EARLIER);
        let of_week = |s: &&Sample| s.at >= reset - WEEK && s.resets_at.is_some_and(|r| (r - reset).abs() < SAME_RESET);
        WeekChart {
            reset: Some(reset),
            used,
            samples: history.iter().filter(of_week).map(|s| (s.at, s.used)).collect(),
            earlier: earlier.into_iter().map(|(_, points)| points).collect(),
        }
    }

    /// How it stands: `42% now · last week ended at 71%`.
    pub fn note(&self) -> String {
        let now = self.used.map(|used| f("{0}% now", &[&format!("{used:.0}")]));
        let last = self.earlier.first().and_then(|points| points.iter().max_by_key(|(into, _)| *into));
        let last = last.map(|(_, used)| f("last week ended at {0}%", &[&format!("{used:.0}")]));
        now.into_iter().chain(last).collect::<Vec<_>>().join(" · ")
    }

    /// What the chart says about the reading of `used` percent at `at`: against an even pace,
    /// and against the earlier weeks at that time.
    pub fn lines(&self, at: i64, used: f64) -> Vec<String> {
        let mut lines = vec![f("{0}% used", &[&format!("{used:.0}")])];
        let Some(reset) = self.reset else { return lines };
        let into = at - (reset - WEEK);
        let even = into as f64 / WEEK as f64 * 100.0;
        lines.push(f("{0}% at an even pace", &[&format!("{even:.0}")]));
        for (i, points) in self.earlier.iter().enumerate() {
            let near = points.iter().min_by_key(|(o, _)| (o - into).abs()).filter(|(o, _)| (o - into).abs() <= NEAR);
            if let Some((_, used)) = near {
                let ago = if i == 0 { t("last week").to_string() } else { f("{0} weeks ago", &[&(i + 1)]) };
                lines.push(format!("{ago}: {used:.0}%"));
            }
        }
        lines
    }

    /// What its lines are.
    pub fn legend(&self) -> &'static str {
        if self.earlier.is_empty() {
            t("diagonal: even pace over the week")
        } else {
            t("diagonal: even pace · grey: earlier weeks")
        }
    }

    /// When the week ends: `resets Thu 14:10`.
    pub fn end(&self) -> String {
        self.reset.map(|r| f("resets {0}", &[&os::local_time(r, true)])).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};

    const RESET: i64 = 1_790_000_000;

    fn sample(weeks_ago: i64, into: i64, used: f64) -> Sample {
        let r = RESET - weeks_ago * WEEK;
        // Resets of the week under way differ by seconds.
        let off = if weeks_ago == 0 { into % 7 } else { 0 };
        Sample { at: r - WEEK + into, used, resets_at: Some(r + off), plan: None }
    }

    #[test]
    fn puts_readings_in_their_weeks() {
        i18n::set(Choice::English);
        let day = 86_400;
        let history = [
            sample(5, day, 10.0),
            sample(4, day, 20.0),
            sample(2, day, 30.0),
            sample(1, day, 15.0),
            sample(1, 6 * day, 71.0),
            Sample { at: RESET - WEEK, used: 1.0, resets_at: None, plan: None },
            sample(0, day, 12.0),
            sample(0, 2 * day, 42.0),
        ];
        let chart = WeekChart::of(&history, Some(RESET));
        assert_eq!(chart.samples, [(RESET - 6 * day, 12.0), (RESET - 5 * day, 42.0)]);
        assert_eq!(chart.earlier, [vec![(day, 15.0), (6 * day, 71.0)], vec![(day, 30.0)], vec![(day, 20.0)]]);
        assert_eq!(chart.note(), "42% now · last week ended at 71%");
        let lines = chart.lines(RESET - 6 * day, 12.0);
        let earlier = ["last week: 15%", "2 weeks ago: 30%", "3 weeks ago: 20%"];
        assert_eq!(lines, [&["12% used", "14% at an even pace"], &earlier[..]].concat());
        // Nothing near that time in any week before.
        assert_eq!(chart.lines(RESET - 4 * day, 50.0).len(), 2);
        assert_eq!(chart.legend(), "diagonal: even pace · grey: earlier weeks");
        assert!(chart.end().starts_with("resets "));
    }

    #[test]
    fn without_a_week_there_is_little_to_say() {
        i18n::set(Choice::English);
        let chart = WeekChart::of(&[], None);
        assert_eq!(chart, WeekChart::default());
        assert_eq!((chart.note().as_str(), chart.end().as_str()), ("", ""));
        assert_eq!(chart.legend(), "diagonal: even pace over the week");
        let one = WeekChart::of(&[sample(0, 5, 3.0)], None);
        assert_eq!((one.note().as_str(), one.lines(0, 3.0).len()), ("3% now", 1));
    }
}
