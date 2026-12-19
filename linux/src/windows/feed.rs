//! What the live view changes in its text when the feed comes again: a whole new text only when
//! what's above the entries changed, else the entries that went at the start are taken out, the
//! ones that stayed are left alone (and with them what's selected and where it's scrolled to),
//! and the rest is added after them. Kept apart from the window (`live.rs`) so it's tested.

use crate::i18n::t;
use trayward_core::live::{Entry, Found, Snapshot};

/// What goes above the entries: how the transcript stands, and whether earlier ones are left out.
pub fn header(snapshot: &Snapshot) -> String {
    let found = match snapshot.found {
        Found::Looking => t("Reading…"),
        Found::Missing => t("No transcript yet: it comes with the session's first prompt."),
        Found::Read if snapshot.entries.is_empty() => t("Nothing written yet."),
        Found::Read => "",
    };
    let earlier =
        if snapshot.earlier { format!("{}\n\n", t("Earlier entries aren't shown here.")) } else { String::new() };
    format!("{found}{earlier}")
}

/// How the entries shown become the new ones: the first `dropped` go, the next `kept` stay as
/// they are, and the new ones from `kept` on are added after them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Update {
    pub dropped: usize,
    pub kept: usize,
}

/// [`Update`] from the entries `shown` to the `new` ones: an entry is the same when it's equal
/// (a call whose result came since isn't, and is drawn again with what follows it). Entries are
/// told apart by their number, which a feed keeps as more come and older ones go.
pub fn update(shown: &[Entry], new: &[Entry]) -> Update {
    let dropped = match new.first() {
        Some(first) => shown.iter().position(|e| e.seq == first.seq).unwrap_or(shown.len()),
        None => shown.len(),
    };
    let rest = shown.get(dropped..).unwrap_or_default();
    let kept = rest.iter().zip(new).take_while(|(a, b)| a == b).count();
    Update { dropped, kept }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::i18n::{self, Choice};
    use trayward_core::live::{Done, What};

    fn entry(seq: u64, text: &str) -> Entry {
        Entry { seq, at: None, what: What::Prompt(text.into()) }
    }

    #[test]
    fn keeps_what_stayed_and_adds_what_came() {
        let shown = [entry(1, "a"), entry(2, "b")];
        // One more: both stay, one added.
        assert_eq!(update(&shown, &[entry(1, "a"), entry(2, "b"), entry(3, "c")]), Update { dropped: 0, kept: 2 });
        // The same: nothing to do.
        assert_eq!(update(&shown, &shown), Update { dropped: 0, kept: 2 });
        // The oldest went (the feed keeps so many): it goes, the other stays.
        assert_eq!(update(&shown, &[entry(2, "b"), entry(3, "c")]), Update { dropped: 1, kept: 1 });
        // A call's result came: it's drawn again, and what follows it.
        let call = |result: Option<&str>| Entry {
            seq: 2,
            at: None,
            what: What::Call {
                tool: "Bash".into(),
                summary: "ls".into(),
                result: result.map(|r| Done { error: false, text: r.into() }),
            },
        };
        assert_eq!(
            update(&[entry(1, "a"), call(None)], &[entry(1, "a"), call(Some("x"))]),
            Update { dropped: 0, kept: 1 }
        );
        // Another feed altogether (none in common), or nothing: all goes.
        assert_eq!(update(&shown, &[entry(7, "x")]), Update { dropped: 2, kept: 0 });
        assert_eq!(update(&shown, &[]), Update { dropped: 2, kept: 0 });
        assert_eq!(update(&[], &shown), Update { dropped: 0, kept: 0 });
    }

    #[test]
    fn says_how_the_transcript_stands_above_the_entries() {
        i18n::set(Choice::English);
        let snapshot = |found, entries: Vec<Entry>, earlier| Snapshot { entries, earlier, found };
        assert_eq!(header(&snapshot(Found::Looking, vec![], false)), "Reading…");
        assert!(header(&snapshot(Found::Missing, vec![], false)).starts_with("No transcript yet"));
        assert_eq!(header(&snapshot(Found::Read, vec![], false)), "Nothing written yet.");
        assert_eq!(header(&snapshot(Found::Read, vec![entry(1, "a")], false)), "");
        assert_eq!(header(&snapshot(Found::Read, vec![entry(1, "a")], true)), "Earlier entries aren't shown here.\n\n");
    }
}
