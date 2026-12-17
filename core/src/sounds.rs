//! When a sound plays: what each announces, and the rules both apps follow before playing
//! one. Not while the user held them back (sounds muted, notifications snoozed), and one
//! of a kind not again within [`GAP`]: several sessions done at once make one sound. Which
//! sound and how it's played are the app's (Windows: its own sounds; Linux: the desktop's
//! sound theme).

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// What a sound announces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    NeedsYou,
    Done,
    /// A waiting session's prompt cache is about to run out.
    Cache,
}

/// How long a kind of sound stays quiet after it played.
pub const GAP: Duration = Duration::from_secs(2);

/// When each kind last played.
#[derive(Debug, Default)]
pub struct Gate {
    played: HashMap<Kind, Instant>,
}

impl Gate {
    /// Whether `kind` plays now, counted as played if so: never while `held` (muted or
    /// snoozed), and not within [`GAP`] of the last of its kind.
    pub fn pass(&mut self, kind: Kind, held: bool) -> bool {
        if held || self.played.get(&kind).is_some_and(|t| t.elapsed() < GAP) {
            return false;
        }
        self.played.insert(kind, Instant::now());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_plays_once_in_a_while_and_never_when_held() {
        let mut gate = Gate::default();
        assert!(!gate.pass(Kind::Done, true));
        assert!(gate.pass(Kind::Done, false));
        // Another session done a moment later: one sound for both.
        assert!(!gate.pass(Kind::Done, false));
        // Another kind has its own time.
        assert!(gate.pass(Kind::NeedsYou, false));
        // Played long enough ago: again.
        gate.played.insert(Kind::Done, Instant::now().checked_sub(GAP * 2).unwrap());
        assert!(gate.pass(Kind::Done, false));
    }
}
