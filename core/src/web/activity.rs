//! The web companion's activity log: what phones did and tried on the PC (texts sent, dialogs
//! answered, turns stopped, wrong PINs, rights lost, requests to pair), for the PC's user to
//! look back on: after a phone was lost, say, or to see what was sent while they were away.
//!
//! What it keeps is the PC's alone, kept in the app's state (`store`), shown in its settings,
//! and never sent anywhere: not to a phone (a stolen one mustn't read what others sent), nor
//! over MQTT or a push. And not more than it needs:
//!
//! - **A text's start only** ([`QUOTE`] characters, as the PC's bubble shows it): a text can
//!   hold a password. (Claude Code keeps the whole of it in its transcript anyway.)
//! - **For a while only:** the last [`KEPT`] entries, none older than [`KEPT_DAYS`] days.
//! - **Shown as it is:** invisible format characters (bidi controls, zero-width ones) come as
//!   their code points, line breaks as `⏎`, so nothing reads otherwise than it was
//!   ([`super::screen::marked`]).
//! - **Repeats** right after each other (the same thing from the same phone, within
//!   [`MERGE_MS`]) are one entry, counted: they can't push the others out. So are a phone's
//!   failures one after another, one entry per kind (the newest's text and reason), whatever
//!   they said: a phone failing on purpose, with a new text each time, can't either. (A
//!   failed answer says the dialog's own option, never the label the phone sent: the app's.)
//!   A phone is told apart by its device's id, not the name it chose (two can be "iPhone"),
//!   and a request to pair, from a phone not paired yet, by where it came from too.
//!
//! It's a record for the user, not proof: anything that runs as the user can change the
//! state file it's kept in (docs/settings.md says so).

use serde::{Deserialize, Serialize};

/// Entries kept at most: older ones go.
pub const KEPT: usize = 200;
/// Days an entry is kept at most.
pub const KEPT_DAYS: i64 = 30;
/// A text's characters kept at most (the rest is cut, with `…`).
pub const QUOTE: usize = 80;
/// A device or session name's characters kept at most.
const NAME: usize = 60;
/// A reason's characters kept at most.
const WHY: usize = 200;
/// The same entry again within this long (ms) of the last one is counted on it.
pub const MERGE_MS: i64 = 60 * 60 * 1000;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// What a phone did or tried.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Sent a session a text (`done`: typed and sent).
    #[default]
    Sent,
    /// Answered a session's dialog (`done`: its key was taken).
    Answered,
    /// Stopped a session's turn (`done`: it stopped).
    Stopped,
    /// Sent a wrong PIN.
    WrongPin,
    /// Lost its right to send text: too many wrong PINs.
    SendTaken,
    /// Asked to pair (`done`: the PC's user allowed it; not: refused, or didn't answer).
    Pair,
    /// One a later version knows: kept, shown as it can be.
    #[serde(other)]
    Other,
}

/// One thing a phone did or tried.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// When (unix milliseconds); for repeats, the last one.
    pub at: i64,
    /// For repeats, the first one (else as `at`).
    pub first: i64,
    pub kind: Kind,
    /// It went through: sent, answered, stopped, allowed.
    pub done: bool,
    /// The phone's name.
    pub device: String,
    /// The paired device's id (none for a request to pair): which phone it was, when two have
    /// the same name. Never shown.
    pub device_id: String,
    /// The session's name, if it was for one.
    pub session: String,
    /// What it sent (the text's start), picked (the option, and what the dialog asked), or
    /// how many tries are left.
    pub what: String,
    /// Why it didn't go through.
    pub why: String,
    /// Where it came from (an address; for a request to pair).
    pub from: String,
    /// How many times, for repeats (at least 1).
    pub count: u32,
}

impl Entry {
    /// An entry for `kind` at `at`, once.
    pub fn new(kind: Kind, at: i64) -> Entry {
        Entry { at, first: at, kind, count: 1, ..Entry::default() }
    }

    /// The same thing as `other`, when and how often aside.
    fn same(&self, other: &Entry) -> bool {
        self.same_phone(other)
            && (self.kind, self.done, &self.session, &self.what, &self.why)
                == (other.kind, other.done, &other.session, &other.what, &other.why)
    }

    /// From the same phone as `other`: the same device (by its id, and its name), from the
    /// same address (a request to pair's).
    fn same_phone(&self, other: &Entry) -> bool {
        (&self.device_id, &self.device, &self.from) == (&other.device_id, &other.device, &other.from)
    }

    /// As it's kept: every text as [`clean`] makes it, each to its length.
    fn cleaned(self) -> Entry {
        Entry {
            device: clean(&self.device, NAME),
            session: clean(&self.session, NAME),
            what: clean(&self.what, QUOTE),
            why: clean(&self.why, WHY),
            from: clean(&self.from, NAME),
            count: self.count.max(1),
            first: if self.first == 0 { self.at } else { self.first },
            ..self
        }
    }
}

/// `text` as the log keeps and shows it: invisible format characters as their code points,
/// line breaks (`\n`, `\r\n`, `\r`) as `⏎`, other control characters left out, runs of spaces
/// as one, and cut to `max` characters (with `…`), never inside a code point's mark.
pub fn clean(text: &str, max: usize) -> String {
    // Each character as it shows: itself, or an invisible one's mark.
    let mut pieces: Vec<String> = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let piece = match c {
            '\r' if chars.peek() == Some(&'\n') => continue,
            '\r' | '\n' => "⏎".to_string(),
            c if super::pairing::invisible_format(c) => super::screen::marked(c.encode_utf8(&mut [0; 4])),
            c if c.is_whitespace() => " ".to_string(),
            c if c.is_control() => continue,
            c => c.to_string(),
        };
        if piece == " " && matches!(pieces.last().map(String::as_str), None | Some(" ")) {
            continue;
        }
        pieces.push(piece);
    }
    if pieces.last().is_some_and(|p| p == " ") {
        pieces.pop();
    }
    let mut out = String::new();
    let mut shown = 0;
    for piece in &pieces {
        shown += piece.chars().count();
        if shown > max {
            return format!("{}…", out.trim_end());
        }
        out.push_str(piece);
    }
    out
}

/// The log: its entries, the oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Activity {
    pub entries: Vec<Entry>,
}

impl Activity {
    /// Adds `entry` (cleaned): counted on the last one if it's the same thing within
    /// [`MERGE_MS`]. A failure is counted on the same phone's last failure of its kind, whatever
    /// its text or reason, if only that phone's failures came since (`failed_like`):
    /// a phone can't push the others out by failing on purpose with ever new texts. Then drops
    /// what's too old or too many, as of `now`.
    pub fn add(&mut self, entry: Entry, now: i64) {
        let entry = entry.cleaned();
        let within = |last: &Entry| (0..MERGE_MS).contains(&(entry.at - last.at));
        match self.entries.last_mut() {
            Some(last) if last.same(&entry) && within(last) => {
                last.at = entry.at;
                last.count = last.count.saturating_add(entry.count);
            }
            _ => match self.failed_like(&entry) {
                // The newest's details (and so at the end, where the newest go), since the first.
                Some(at) => {
                    let earlier = self.entries.remove(at);
                    let count = earlier.count.saturating_add(entry.count);
                    self.entries.push(Entry { first: earlier.first, count, ..entry });
                }
                None => self.entries.push(entry),
            },
        }
        self.prune(now);
    }

    /// For a failure, where the same phone's last failure of the same kind is, within
    /// [`MERGE_MS`], if every entry after it is that phone's failure too.
    fn failed_like(&self, entry: &Entry) -> Option<usize> {
        if entry.done {
            return None;
        }
        let mut run = self.entries.iter().enumerate().rev().take_while(|(_, e)| !e.done && e.same_phone(entry));
        let (at, last) = run.find(|(_, e)| e.kind == entry.kind)?;
        (0..MERGE_MS).contains(&(entry.at - last.at)).then_some(at)
    }

    /// Drops entries older than [`KEPT_DAYS`] days, and the oldest beyond [`KEPT`]; whether
    /// any went. (Also while nothing is added: the app calls it now and then.)
    pub fn prune(&mut self, now: i64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| now - e.at < KEPT_DAYS * DAY_MS);
        let over = self.entries.len().saturating_sub(KEPT);
        self.entries.drain(..over);
        self.entries.len() != before
    }

    /// The entries, the newest first.
    pub fn newest(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().rev()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Forgets every entry (the user cleared the log).
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000_000;

    fn sent(at: i64, what: &str) -> Entry {
        Entry {
            done: true,
            device: "Pixel".into(),
            session: "app".into(),
            what: what.into(),
            ..Entry::new(Kind::Sent, at)
        }
    }

    #[test]
    fn keeps_a_texts_start_only() {
        let mut log = Activity::default();
        log.add(sent(T0, &"ä".repeat(QUOTE + 20)), T0);
        let what = &log.entries[0].what;
        assert_eq!(what.chars().count(), QUOTE + 1, "cut at {QUOTE} characters, not bytes, and …");
        assert!(what.ends_with('…'));
        assert_eq!(clean(&"x".repeat(QUOTE), QUOTE), "x".repeat(QUOTE), "no … when it fits");
    }

    #[test]
    fn shows_what_was_sent_as_it_was() {
        // A bidi control or a zero-width character shows; a line break as ⏎; other control
        // characters (an escape sequence's) go; spaces as one.
        assert_eq!(clean("rm \u{202E}txt.exe", 80), "rm ⟨U+202E⟩txt.exe");
        assert_eq!(clean("a\u{200B}b", 80), "a⟨U+200B⟩b");
        assert_eq!(clean("one\ntwo", 80), "one⏎two");
        assert_eq!(clean("one\r\ntwo\rthree", 80), "one⏎two⏎three");
        // Cut before a mark, never inside it: its code point stays whole, or goes.
        assert_eq!(clean(&format!("{}\u{202E}", "x".repeat(57)), 60), format!("{}…", "x".repeat(57)));
        assert_eq!(clean("ab\u{202E}", 10), "ab⟨U+202E⟩");
        assert_eq!(clean("\u{1b}[31m red\u{7}", 80), "[31m red");
        assert_eq!(clean("  a \t  b  ", 80), "a b");
        // Names too: a device can't name itself into another's look.
        let mut log = Activity::default();
        log.add(Entry { device: "Pixel\u{202E}".into(), ..sent(T0, "hi") }, T0);
        assert_eq!(log.entries[0].device, "Pixel⟨U+202E⟩");
    }

    #[test]
    fn counts_repeats_right_after_each_other() {
        let mut log = Activity::default();
        let wrong = |at| Entry { device: "Pixel".into(), what: "4".into(), ..Entry::new(Kind::WrongPin, at) };
        log.add(wrong(T0), T0);
        log.add(wrong(T0 + 1000), T0 + 1000);
        log.add(wrong(T0 + 2000), T0 + 2000);
        assert_eq!(log.len(), 1);
        let e = &log.entries[0];
        assert_eq!((e.count, e.first, e.at), (3, T0, T0 + 2000));
        // Something else in between, or an hour later: an entry of its own.
        log.add(sent(T0 + 3000, "hi"), T0 + 3000);
        log.add(wrong(T0 + 4000), T0 + 4000);
        log.add(wrong(T0 + 4000 + MERGE_MS), T0 + 4000 + MERGE_MS);
        assert_eq!(log.entries.iter().map(|e| e.count).collect::<Vec<_>>(), [3, 1, 1, 1]);
        // Another phone, session, text or outcome isn't the same.
        let mut log = Activity::default();
        log.add(sent(T0, "hi"), T0);
        log.add(Entry { device: "Other".into(), ..sent(T0, "hi") }, T0);
        log.add(Entry { done: false, why: "Busy.".into(), ..sent(T0, "hi") }, T0);
        log.add(sent(T0, "ho"), T0);
        assert_eq!(log.len(), 4);
    }

    #[test]
    fn a_phone_failing_on_purpose_cant_push_the_others_out() {
        let mut log = Activity::default();
        log.add(sent(T0, "kept"), T0);
        let failed = |kind, at, what: &str| Entry {
            device: "Pixel".into(),
            session: format!("s{at}"),
            what: what.into(),
            why: format!("why {at}"),
            ..Entry::new(kind, at)
        };
        // A new text, answer and stop each time, failing: one entry per kind, counted.
        for i in 0..(KEPT as i64 * 2) {
            let kind = [Kind::Sent, Kind::Answered, Kind::Stopped][(i % 3) as usize];
            log.add(failed(kind, T0 + 1 + i, &format!("made up {i}")), T0 + 1 + i);
        }
        assert_eq!(log.len(), 4);
        assert_eq!(log.entries[0].what, "kept");
        let last = KEPT as i64 * 2 - 1;
        let e = log.newest().next().unwrap();
        // The newest's details, since the first of its kind.
        assert_eq!(
            (e.kind, e.what.clone(), e.why.clone()),
            (Kind::Sent, format!("made up {last}"), format!("why {}", T0 + 1 + last))
        );
        assert_eq!((e.first, e.at, e.session.clone()), (T0 + 1, T0 + 1 + last, format!("s{}", T0 + 1 + last)));
        assert_eq!(log.entries.iter().map(|e| e.count).sum::<u32>(), 1 + KEPT as u32 * 2);
        // Another phone's entry, or one that went through, in between: entries of their own.
        log.add(Entry { done: true, ..failed(Kind::Sent, T0 + 1_000, "hi") }, T0 + 1_000);
        log.add(failed(Kind::Sent, T0 + 1_001, "again"), T0 + 1_001);
        log.add(Entry { device: "Other".into(), ..failed(Kind::Sent, T0 + 1_002, "x") }, T0 + 1_002);
        log.add(failed(Kind::Sent, T0 + 1_003, "and again"), T0 + 1_003);
        assert_eq!(log.len(), 8);
        // An hour after the last of its kind: one of its own.
        log.add(failed(Kind::Sent, T0 + 1_003 + MERGE_MS, "later"), T0 + 1_003 + MERGE_MS);
        assert_eq!(log.newest().next().map(|e| e.count), Some(1));
    }

    /// Two phones of the same name, or two requests to pair from different addresses, are
    /// entries of their own: which one it was isn't lost.
    #[test]
    fn tells_phones_of_the_same_name_apart() {
        let mut log = Activity::default();
        let wrong = |id: &str, at| Entry {
            device: "iPhone".into(),
            device_id: id.into(),
            what: "4".into(),
            ..Entry::new(Kind::WrongPin, at)
        };
        log.add(wrong("a1", T0), T0);
        log.add(wrong("b2", T0 + 1), T0 + 1);
        log.add(wrong("a1", T0 + 2), T0 + 2);
        assert_eq!(
            log.entries.iter().map(|e| (e.device_id.as_str(), e.count)).collect::<Vec<_>>(),
            [("a1", 1), ("b2", 1), ("a1", 1)]
        );
        // The same one again, right after: counted.
        log.add(wrong("a1", T0 + 3), T0 + 3);
        assert_eq!((log.len(), log.newest().next().map(|e| e.count)), (3, Some(2)));
        let mut log = Activity::default();
        let refused = |from: &str, at| Entry {
            device: "Pixel".into(),
            from: from.into(),
            why: format!("Refused {at}"),
            ..Entry::new(Kind::Pair, at)
        };
        log.add(refused("192.168.1.30", T0), T0);
        log.add(refused("192.168.1.66", T0 + 1), T0 + 1);
        log.add(refused("192.168.1.66", T0 + 2), T0 + 2);
        let kept: Vec<_> = log.entries.iter().map(|e| (e.from.as_str(), e.count)).collect();
        assert_eq!(kept, [("192.168.1.30", 1), ("192.168.1.66", 2)]);
    }

    #[test]
    fn keeps_the_newest_for_a_while() {
        let mut log = Activity::default();
        for i in 0..(KEPT as i64 + 50) {
            log.add(sent(T0 + i, &format!("text {i}")), T0 + i);
        }
        assert_eq!(log.len(), KEPT);
        assert_eq!(log.newest().next().map(|e| e.what.as_str()), Some("text 249"));
        assert_eq!(log.entries[0].what, "text 50", "the oldest went");
        // 30 days later, all of them go.
        assert!(!log.prune(T0 + 1000), "nothing went");
        assert!(log.prune(T0 + KEPT_DAYS * DAY_MS + 1000));
        assert!(log.is_empty());
        // One a day: those within 30 days stay.
        let mut log = Activity::default();
        for day in 0..40 {
            log.add(sent(T0 + day * DAY_MS, &format!("day {day}")), T0 + day * DAY_MS);
        }
        assert_eq!(log.len(), KEPT_DAYS as usize);
        assert_eq!(log.entries[0].what, "day 10");
        log.clear();
        assert!(log.is_empty());
    }

    #[test]
    fn reads_what_it_wrote_and_what_a_later_version_writes() {
        let mut log = Activity::default();
        log.add(sent(T0, "hi"), T0);
        log.add(Entry { from: "192.168.1.30".into(), ..Entry::new(Kind::Pair, T0) }, T0);
        let json = serde_json::to_value(&log).unwrap();
        assert_eq!(serde_json::from_value::<Activity>(json).unwrap(), log);
        // A kind it doesn't know, fields it doesn't know or misses: read all the same.
        let later = serde_json::json!({"entries": [{"at": T0, "kind": "teleported", "extra": 1}, {"kind": "sent"}]});
        let read: Activity = serde_json::from_value(later).unwrap();
        assert_eq!(read.entries.iter().map(|e| e.kind).collect::<Vec<_>>(), [Kind::Other, Kind::Sent]);
    }
}
