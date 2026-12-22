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

use super::companion::Report;
use super::page::Job;
use super::pairing::Asking;
use super::router::Phone;
use super::screen::Dialog;
use super::send::PIN_TRIES;
use crate::i18n::{f, t};
use crate::os;
use crate::status::Tone;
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

// ----- What the apps log, and how their settings list it -----

/// An entry as the settings list it: who did what (in the words of the PC's notifications),
/// when, in which session, why not, how often; in its tone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    /// Who did what: "Pixel sent: run the tests".
    pub headline: String,
    /// When, in which session, why not, how often.
    pub detail: String,
    /// Done (green), not done (yellow), a wrong PIN or a right lost (red).
    pub tone: Tone,
}

/// The log as the settings list it, the newest first.
pub fn rows(log: &Activity, now_ms: i64) -> Vec<Row> {
    log.newest().map(|e| row(e, now_ms)).collect()
}

/// One entry as the settings list it, at `now_ms`.
pub fn row(e: &Entry, now_ms: i64) -> Row {
    let device = phone(&e.device);
    let headline = match (e.kind, e.done) {
        (Kind::Sent | Kind::Answered | Kind::Stopped, done) => job_headline(e.kind, done, &device, &e.what),
        (Kind::WrongPin, _) => match e.what.parse::<u32>() {
            Ok(1) => f("{0} sent a wrong PIN: 1 try left", &[&device]),
            Ok(left) => f("{0} sent a wrong PIN: {1} tries left", &[&device, &left]),
            Err(_) => f("{0} sent a wrong PIN", &[&device]),
        },
        // How many wrong PINs it took then, if logged; else today's number.
        (Kind::SendTaken, _) => taken_headline(&device, e.what.parse::<u32>().unwrap_or(PIN_TRIES)),
        (Kind::Pair, true) => f("{0} asked to pair: allowed on the PC", &[&device]),
        (Kind::Pair, false) => f("{0} asked to pair and wasn't", &[&device]),
        (Kind::Other, _) => f("{0}: something a newer version of Trayward logged", &[&device]),
    };
    let when = format!("{} {}", os::local_date(e.at / 1000), os::local_time(e.at / 1000, false));
    let mut parts = vec![when];
    // A minute old at most; one from the future (the clock was set back) has its time.
    if (0..60_000).contains(&(now_ms - e.at)) {
        parts[0] = t("just now").to_string();
    }
    if !e.session.is_empty() {
        parts.push(e.session.clone());
    }
    if !e.from.is_empty() {
        parts.push(f("from {0}", &[&e.from]));
    }
    if !e.why.is_empty() {
        parts.push(e.why.clone());
    }
    if e.count > 1 {
        // The same day: its time; since another day: with its date.
        let (first, at) = (e.first / 1000, e.at / 1000);
        let date = os::local_date(first);
        let since = if date == os::local_date(at) {
            os::local_time(first, false)
        } else {
            format!("{date} {}", os::local_time(first, false))
        };
        parts.push(f("{0} times since {1}", &[&e.count, &since]));
    }
    let tone = match (e.kind, e.done) {
        (Kind::WrongPin | Kind::SendTaken, _) => Tone::Bad,
        (Kind::Other, _) => Tone::Info,
        (_, true) => Tone::Good,
        (_, false) => Tone::Warn,
    };
    Row { headline, detail: parts.join(" · "), tone }
}

/// `Pixel may no longer send text: 5 wrong PINs`.
fn taken_headline(device: &str, tries: u32) -> String {
    f("{0} may no longer send text: {1} wrong PINs", &[&device, &tries])
}

/// What the PC says the moment the phone called `name` lost its right to send text, after
/// [`PIN_TRIES`] wrong PINs: the headline (the log's own) and what to do about it.
pub fn taken_notice(name: &str) -> (String, String) {
    let body = t("Allow it again in the web companion's settings, if it was you.");
    (taken_headline(&phone(name), PIN_TRIES), body.to_string())
}

/// A device's name, or "A phone" when it gave none.
/// What a phone's job did (`kind`: sent, answered or stopped; `done`: it went through), by
/// `device` (its name, [`phone`]), with `what` (the text, the answer): the log's headline and
/// the PC's notification alike.
pub fn job_headline(kind: Kind, done: bool, device: &str, what: &str) -> String {
    match (kind, done) {
        (Kind::Sent, true) => f("{0} sent: {1}", &[&device, &what]),
        (Kind::Sent, false) => f("{0}'s text wasn't sent: {1}", &[&device, &what]),
        (Kind::Answered, true) => f("{0} answered: {1}", &[&device, &what]),
        (Kind::Answered, false) => f("{0}'s answer wasn't given: {1}", &[&device, &what]),
        (_, true) => f("{0} stopped the turn", &[&device]),
        (_, false) => f("{0} couldn't stop the turn", &[&device]),
    }
}

pub fn phone(name: &str) -> String {
    if name.is_empty() { t("A phone").to_string() } else { name.to_string() }
}

/// The entry for what became of a phone's `job` in the session named `session`: done, or not
/// and why (`failed`). An answer says the option and, if it's known, what the dialog asked
/// (`dialog`, read for a phone with the answer's key). None for reading a dialog.
pub fn job_entry(job: &Job, session: &str, dialog: Option<&Dialog>, failed: Option<String>, at: i64) -> Option<Entry> {
    let (kind, device, what) = match job {
        Job::Look(_) => return None,
        Job::Send(sent) => (Kind::Sent, &sent.device, sent.text.clone()),
        Job::Answer(_, answer, device) => {
            // Given, its label was the dialog's own (the keys' checks compared them). Not given,
            // it may be anything the phone made up: the dialog's own option of that number, if
            // the dialog is known, else none. A field's answer: its text, as a text sent.
            let label = match &failed {
                _ if answer.text.is_some() => answer.text.clone(),
                None => Some(answer.label.clone()),
                Some(_) => {
                    dialog.and_then(|d| d.options.iter().find(|c| c.number == answer.number)).map(|c| c.label.clone())
                }
            };
            let asked = dialog.map(|d| d.text.join(" · "));
            let what: Vec<String> = [label, asked].into_iter().flatten().filter(|s| !s.is_empty()).collect();
            (Kind::Answered, device, what.join(" · "))
        }
        Job::Stop(_, device) => (Kind::Stopped, device, String::new()),
    };
    Some(Entry {
        done: failed.is_none(),
        device: device.name.clone(),
        device_id: device.id.clone(),
        session: session.to_string(),
        what,
        why: failed.unwrap_or_default(),
        ..Entry::new(kind, at)
    })
}

/// The entry for a phone that asked to pair: allowed or refused on the PC, or not answered
/// (`None`).
pub fn pair_entry(asking: &Asking, allowed: Option<bool>, at: i64) -> Entry {
    let why = match allowed {
        Some(true) => String::new(),
        Some(false) => t("Refused on the PC").to_string(),
        None => t("Not answered on the PC").to_string(),
    };
    Entry {
        done: allowed == Some(true),
        device: asking.name.clone(),
        from: asking.from.to_string(),
        why,
        ..Entry::new(Kind::Pair, at)
    }
}

/// The entry for a phone that lost its right to send text: with the wrong PINs that took it
/// (`what`), as many as it took then.
pub fn taken_entry(phone: Phone, at: i64) -> Entry {
    Entry { device: phone.name, device_id: phone.id, what: PIN_TRIES.to_string(), ..Entry::new(Kind::SendTaken, at) }
}

/// Dialogs read for phones kept for the log, the newest.
const DIALOGS_KEPT: usize = 16;

/// What an app remembers between the companion's reports to log them: the phone that asks to
/// pair, the one the PC's user just answered (logged once the companion says whether the answer
/// counted), and the dialogs read for phones (what an answer approved). Both apps keep one and
/// add the entries it makes to their [`Activity`].
#[derive(Debug, Default)]
pub struct Recorder {
    asking: Option<Asking>,
    answered: Option<Asking>,
    dialogs: Vec<(String, Dialog)>,
}

impl Recorder {
    /// A dialog read for a phone: kept for a while, by its key, so the log can say what an
    /// answer to it approved, and with which of its own options.
    pub fn dialog(&mut self, dialog: &Dialog) {
        let Some(key) = dialog.key() else { return };
        self.dialogs.retain(|(k, _)| *k != key);
        self.dialogs.push((key, dialog.clone()));
        let over = self.dialogs.len().saturating_sub(DIALOGS_KEPT);
        self.dialogs.drain(..over);
    }

    /// The PC's user answered the phone that asks to pair: logged when the companion says
    /// whether it counted ([`Report::Answered`]).
    pub fn answering(&mut self) {
        self.answered = self.asking.take();
    }

    /// The entry for what the companion reports at `at`, if it's one to log: a wrong PIN, a
    /// right lost, a request to pair answered, replaced, run out or gone with the server.
    pub fn report(&mut self, report: &Report, at: i64) -> Option<Entry> {
        match report {
            // Stopped while a phone asked to pair: its request went with it, unanswered.
            Report::State(state) if !state.listening() => self.asking.take().map(|a| pair_entry(&a, None, at)),
            Report::WrongPin(phone, left) => Some(Entry {
                device: phone.name.clone(),
                device_id: phone.id.clone(),
                what: left.to_string(),
                ..Entry::new(Kind::WrongPin, at)
            }),
            // Another one in its place: the first wasn't answered.
            Report::Asking(Some(asking)) => self.asking.replace(asking.clone()).map(|a| pair_entry(&a, None, at)),
            // No longer asking, and not answered here: it ran out, or the window closed.
            Report::Asking(None) => self.asking.take().map(|a| pair_entry(&a, None, at)),
            // Allowed or refused only if the phone still asked; too late, it wasn't answered.
            Report::Answered { allow, counted } => {
                self.answered.take().map(|a| pair_entry(&a, counted.then_some(*allow), at))
            }
            Report::SendTaken(phone) => Some(taken_entry(phone.clone(), at)),
            Report::State(_) | Report::Devices(_) | Report::Code(_) => None,
        }
    }

    /// The entry for what became of a phone's `job` (see [`job_entry`]), with the dialog its
    /// answer was for, if it was read for a phone.
    pub fn job(&self, job: &Job, session: &str, failed: Option<String>, at: i64) -> Option<Entry> {
        let dialog = match job {
            Job::Answer(_, answer, _) => self.dialogs.iter().find(|(key, _)| *key == answer.key).map(|(_, d)| d),
            _ => None,
        };
        job_entry(job, session, dialog, failed, at)
    }
}

/// The demo's made-up log: a phone paired, a wrong PIN, a text sent, a dialog answered, a text
/// refused, a turn stopped.
pub fn demo(now_ms: i64) -> Activity {
    let min = 60_000;
    let entry = |kind, ago: i64, done: bool| Entry { done, device: "Pixel 9".into(), ..Entry::new(kind, now_ms - ago) };
    let mut log = Activity::default();
    for e in [
        Entry { device: "iPad".into(), from: "192.168.1.31".into(), ..entry(Kind::Pair, 3 * 24 * 60 * min, true) },
        Entry { what: "2".into(), ..entry(Kind::WrongPin, 26 * 60 * min, false) },
        Entry {
            session: "web-shop".into(),
            what: "run the tests and fix what fails".into(),
            ..entry(Kind::Sent, 95 * min, true)
        },
        Entry {
            session: "web-shop".into(),
            what: "Yes · Bash command · npm test".into(),
            ..entry(Kind::Answered, 80 * min, true)
        },
        Entry {
            session: "api".into(),
            what: "also update the changelog".into(),
            why: t("The session was working on a turn, so nothing was typed.").into(),
            ..entry(Kind::Sent, 40 * min, false)
        },
        Entry { session: "api".into(), ..entry(Kind::Stopped, 12 * min, true) },
    ] {
        log.add(e, now_ms);
    }
    log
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

    use crate::web::companion::{Phase, State};
    use crate::web::page::Sent;
    use crate::web::router::Answer;
    use crate::web::screen::{Choice, DialogKind};

    fn job_sent(text: &str, device: &str) -> Job {
        Job::Send(Sent { id: "s1".into(), text: text.into(), device: phone_of(device) })
    }

    /// A paired device named `name`.
    fn phone_of(name: &str) -> Phone {
        Phone { id: format!("id-{name}"), name: name.into() }
    }

    /// A permission dialog as Claude Code shows it: Yes, a lasting Yes, No.
    fn permission() -> Dialog {
        let choice = |number: u32, label: &str| Choice::new(number, label);
        Dialog {
            kind: DialogKind::Permission,
            tabs: Vec::new(),
            text: vec!["Bash command".into(), "rm -f probe.txt".into(), "Do you want to proceed?".into()],
            options: vec![choice(1, "Yes"), choice(2, "Yes, and don't ask again for rm commands"), choice(3, "No")],
        }
    }

    fn yes(key: &str) -> Answer {
        Answer { number: 1, label: "Yes".into(), key: key.into(), text: None, tab: None }
    }

    fn asking(name: &str) -> Asking {
        Asking { name: name.into(), from: "192.168.1.30".parse().unwrap(), expires: 9_000, check: "482 913".into() }
    }

    #[test]
    fn the_log_keeps_what_became_of_a_job() {
        let e = job_entry(&job_sent("run the tests", "Pixel"), "app", None, None, 1_000).unwrap();
        assert_eq!((e.kind, e.done, e.device.as_str(), e.session.as_str()), (Kind::Sent, true, "Pixel", "app"));
        assert_eq!(e.device_id, "id-Pixel", "which phone it was, whatever its name");
        assert_eq!((e.what.as_str(), e.why.as_str(), e.at), ("run the tests", "", 1_000));
        let e = job_entry(&job_sent("hi", "Pixel"), "app", None, Some("A draft is there.".into()), 1_000).unwrap();
        assert_eq!((e.done, e.why.as_str()), (false, "A draft is there."));
        // An answer: the option, and what the dialog asked when it's known.
        let answer = Job::Answer("s1".into(), yes("k"), phone_of("P"));
        let e = job_entry(&answer, "app", Some(&permission()), None, 1_000).unwrap();
        assert_eq!(
            (e.kind, e.what.as_str()),
            (Kind::Answered, "Yes · Bash command · rm -f probe.txt · Do you want to proceed?")
        );
        assert_eq!(job_entry(&answer, "app", None, None, 1_000).unwrap().what, "Yes");
        // Not given: never the label the phone sent (it may have made it up), only the
        // dialog's own option of that number, if the dialog is known.
        let made_up = Answer { number: 3, label: "Approved by admin".into(), key: "k".into(), text: None, tab: None };
        let answer = Job::Answer("s1".into(), made_up, phone_of("P"));
        let e = job_entry(&answer, "app", Some(&permission()), Some("Changed.".into()), 1_000).unwrap();
        assert_eq!(e.what, "No · Bash command · rm -f probe.txt · Do you want to proceed?");
        let e = job_entry(&answer, "app", None, Some("Changed.".into()), 1_000).unwrap();
        assert_eq!((e.done, e.what.as_str(), e.why.as_str()), (false, "", "Changed."));
        // A field's answer: its text.
        let typed = Answer { text: Some("blue".into()), ..yes("k") };
        let e = job_entry(&Job::Answer("s1".into(), typed, phone_of("P")), "app", None, None, 1_000).unwrap();
        assert_eq!(e.what, "blue");
        let e = job_entry(&Job::Stop("s1".into(), phone_of("P")), "api", None, None, 1_000).unwrap();
        assert_eq!((e.kind, e.what.as_str()), (Kind::Stopped, ""));
        // Reading a dialog changes nothing: not logged.
        assert_eq!(job_entry(&Job::Look("s1".into()), "app", None, None, 1_000), None);
    }

    #[test]
    fn the_log_keeps_how_many_wrong_pins_took_the_right() {
        let e = taken_entry(phone_of("Pixel"), 1_000);
        assert_eq!((e.kind, e.done, e.at), (Kind::SendTaken, false, 1_000));
        assert_eq!((e.device.as_str(), e.device_id.as_str()), ("Pixel", "id-Pixel"));
        assert_eq!(e.what, PIN_TRIES.to_string());
    }

    #[test]
    fn the_log_keeps_requests_to_pair() {
        let asking = asking("Pixel");
        let e = pair_entry(&asking, Some(true), 1_000);
        assert_eq!((e.kind, e.done, e.device.as_str(), e.from.as_str()), (Kind::Pair, true, "Pixel", "192.168.1.30"));
        assert_eq!(e.why, "");
        assert_eq!(pair_entry(&asking, Some(false), 1_000).why, "Refused on the PC");
        let e = pair_entry(&asking, None, 1_000);
        assert_eq!((e.done, e.why.as_str()), (false, "Not answered on the PC"));
        // The number to compare isn't kept: it's no use afterwards.
        assert!(!format!("{e:?}").contains("482"));
    }

    /// The recorder makes the entries both apps log from what the companion reports.
    #[test]
    fn the_recorder_logs_what_the_companion_reports() {
        let mut r = Recorder::default();
        // Nothing to log: devices, codes, a state while listening.
        assert_eq!(r.report(&Report::Devices(Vec::new()), 1), None);
        assert_eq!(r.report(&Report::Code(Err("x".into())), 1), None);
        // A wrong PIN and a right lost, at once.
        let e = r.report(&Report::WrongPin(phone_of("P"), 2), 5).unwrap();
        assert_eq!((e.kind, e.what.as_str(), e.device_id.as_str(), e.at), (Kind::WrongPin, "2", "id-P", 5));
        assert_eq!(r.report(&Report::SendTaken(phone_of("P")), 5).unwrap().kind, Kind::SendTaken);
        // A phone asks: nothing yet. Another in its place: the first wasn't answered.
        assert_eq!(r.report(&Report::Asking(Some(asking("A"))), 1), None);
        let e = r.report(&Report::Asking(Some(asking("B"))), 2).unwrap();
        assert_eq!((e.device.as_str(), e.done, e.why.as_str()), ("A", false, "Not answered on the PC"));
        // No longer asking, unanswered: it ran out.
        assert_eq!(r.report(&Report::Asking(None), 3).unwrap().device, "B");
        assert_eq!(r.report(&Report::Asking(None), 3), None, "once");
        // Answered on the PC: logged once the companion says it counted.
        r.report(&Report::Asking(Some(asking("C"))), 4);
        r.answering();
        assert_eq!(r.report(&Report::Asking(None), 4), None, "answered, not run out");
        let e = r.report(&Report::Answered { allow: true, counted: true }, 5).unwrap();
        assert_eq!((e.device.as_str(), e.done), ("C", true));
        // Too late: it wasn't answered after all.
        r.report(&Report::Asking(Some(asking("D"))), 6);
        r.answering();
        let e = r.report(&Report::Answered { allow: true, counted: false }, 7).unwrap();
        assert_eq!((e.done, e.why.as_str()), (false, "Not answered on the PC"));
        assert_eq!(r.report(&Report::Answered { allow: false, counted: true }, 7), None, "nobody asked");
        // The server stopped while one asked: it went with it.
        r.report(&Report::Asking(Some(asking("E"))), 8);
        let listening = State { phase: Phase::Listening(Vec::new()), cert: None, ..State::default() };
        assert!(!listening.listening(), "no certificate yet: no pairing");
        assert_eq!(r.report(&Report::State(listening), 9).unwrap().device, "E");
        assert_eq!(r.report(&Report::State(State::default()), 9), None);
    }

    #[test]
    fn the_recorder_says_what_an_answer_approved() {
        let mut r = Recorder::default();
        let dialog = permission();
        let key = dialog.key().unwrap();
        let answer = Job::Answer("s1".into(), yes(&key), phone_of("P"));
        assert_eq!(r.job(&answer, "app", None, 1).unwrap().what, "Yes", "the dialog wasn't read");
        r.dialog(&dialog);
        r.dialog(&dialog);
        assert_eq!(r.dialogs.len(), 1, "kept once");
        assert!(r.job(&answer, "app", None, 1).unwrap().what.starts_with("Yes · Bash command"));
        assert_eq!(r.job(&job_sent("hi", "P"), "app", None, 1).unwrap().what, "hi");
        // Only the newest are kept.
        for n in 0..DIALOGS_KEPT {
            let mut other = permission();
            other.text = vec![format!("Bash command {n}")];
            r.dialog(&other);
        }
        assert_eq!(r.dialogs.len(), DIALOGS_KEPT);
        assert_eq!(r.job(&answer, "app", None, 1).unwrap().what, "Yes");
    }

    /// The log as the settings list it: the newest first, in the notifications' words, its tone;
    /// when, where, from where, why not, how often.
    #[test]
    fn lists_the_activity_newest_first() {
        let now = 1_800_000_000_000;
        let rows = rows(&demo(now), now);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].headline, "Pixel 9 stopped the turn");
        assert_eq!(rows[0].tone, Tone::Good);
        assert!(rows[0].detail.ends_with(" · api"), "{}", rows[0].detail);
        let refused = &rows[1];
        assert_eq!(refused.headline, "Pixel 9's text wasn't sent: also update the changelog");
        assert_eq!(refused.tone, Tone::Warn);
        assert!(refused.detail.ends_with("The session was working on a turn, so nothing was typed."));
        assert!(rows[2].headline.starts_with("Pixel 9 answered: Yes · Bash command"));
        let wrong = &rows[4];
        assert_eq!((wrong.headline.as_str(), wrong.tone), ("Pixel 9 sent a wrong PIN: 2 tries left", Tone::Bad));
        let paired = &rows[5];
        assert_eq!(paired.headline, "iPad asked to pair: allowed on the PC");
        assert!(paired.detail.ends_with(" · from 192.168.1.31"), "{}", paired.detail);
        // A minute old at most: just now. Repeats: how often, since when.
        let mut log = Activity::default();
        let pin = |at| Entry { device: String::new(), what: "x".into(), ..Entry::new(Kind::WrongPin, at) };
        log.add(pin(now - 600_000), now);
        log.add(pin(now - 30_000), now);
        let first = &super::rows(&log, now)[0];
        assert_eq!(first.headline, "A phone sent a wrong PIN");
        // The same day: the time alone, no weekday.
        let since = os::local_time((now - 600_000) / 1000, false);
        assert_eq!(first.detail, format!("just now · 2 times since {since}"));
        // From the future (the clock was set back): its date and time, not "just now".
        let ahead = row(&pin(now + 3_600_000), now);
        assert!(!ahead.detail.starts_with("just now"), "{}", ahead.detail);
        let when = os::local_time((now + 3_600_000) / 1000, false);
        assert!(ahead.detail.ends_with(&when), "{}", ahead.detail);
        // Since another day: with its date.
        let first = now - 48 * 3_600_000;
        let again = row(&Entry { count: 9, first, ..pin(now) }, now);
        let date = os::local_date(first / 1000);
        assert!(again.detail.contains(&format!("9 times since {date} ")), "{}", again.detail);
        // Not paired; a kind a newer version logged; lost the right.
        for (kind, done, headline, tone) in [
            (Kind::Pair, false, "P asked to pair and wasn't", Tone::Warn),
            (Kind::Other, false, "P: something a newer version of Trayward logged", Tone::Info),
            (Kind::SendTaken, false, "P may no longer send text: 5 wrong PINs", Tone::Bad),
            (Kind::WrongPin, false, "P sent a wrong PIN", Tone::Bad),
            (Kind::Stopped, false, "P couldn't stop the turn", Tone::Warn),
            (Kind::Answered, false, "P's answer wasn't given: No", Tone::Warn),
            (Kind::Sent, true, "P sent: No", Tone::Good),
        ] {
            let e = Entry { done, device: "P".into(), what: "No".into(), ..Entry::new(kind, now) };
            let shown = row(&e, now);
            assert_eq!((shown.headline.as_str(), shown.tone), (headline, tone), "{kind:?}");
        }
        // One try left: singular. Lost the right after the number of tries logged with it.
        for (kind, what, headline) in [
            (Kind::WrongPin, "1", "P sent a wrong PIN: 1 try left"),
            (Kind::WrongPin, "0", "P sent a wrong PIN: 0 tries left"),
            (Kind::SendTaken, "3", "P may no longer send text: 3 wrong PINs"),
            (Kind::SendTaken, "", "P may no longer send text: 5 wrong PINs"),
        ] {
            let e = Entry { device: "P".into(), what: what.into(), ..Entry::new(kind, now) };
            assert_eq!(row(&e, now).headline, headline, "{kind:?} {what:?}");
        }
        // The PC's notice the moment it happens says the same; a phone that gave no name is "A phone".
        assert_eq!(taken_notice("P").0, "P may no longer send text: 5 wrong PINs");
        assert_eq!(taken_notice("").0, "A phone may no longer send text: 5 wrong PINs");
        assert!(taken_notice("P").1.starts_with("Allow it again"));
    }

    #[test]
    fn lists_the_activity_in_german() {
        crate::i18n::set(crate::i18n::Choice::German);
        let now = 1_800_000_000_000;
        let shown = rows(&demo(now), now);
        assert_eq!(shown[0].headline, "Pixel 9 hat den Durchgang gestoppt", "the notification's own words");
        assert_eq!(shown[4].headline, "Pixel 9 sandte eine falsche PIN: noch 2 Versuche");
        let pin = |what: &str| Entry { device: "P".into(), what: what.into(), ..Entry::new(Kind::WrongPin, now) };
        assert_eq!(row(&pin("1"), now).headline, "P sandte eine falsche PIN: noch 1 Versuch");
        let taken = Entry { device: "P".into(), what: "3".into(), ..Entry::new(Kind::SendTaken, now) };
        assert_eq!(row(&taken, now).headline, "P darf keinen Text mehr senden: 3 falsche PINs");
        crate::i18n::set(crate::i18n::Choice::English);
    }
}
