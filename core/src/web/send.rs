//! Sending text from a paired phone to a session (experimental, off by default): what the
//! server checks before the app types anything. Text a session takes runs with that
//! session's permissions, so this is the one way the page changes anything on the PC, and
//! it's fenced in:
//!
//! - **Off by default**: on only while the user switched it on and set a PIN on the PC
//!   ([`Sending::configure`]). Switched off, every device loses its right.
//! - **A right per device** (`Device::may_send`): given on the PC, never by pairing; gone
//!   with the device.
//! - **A PIN** ([`Pin`]): the phone sends it ([`Sending::unlock`]) and may then send for
//!   [`UNLOCK_MINUTES`] minutes. [`PIN_TRIES`] wrong ones in a row take the device's right
//!   away: a guesser gets five tries, then the PC's user has to give it again. Browsers
//!   only offer fingerprints and passkeys (WebAuthn) to a site with a domain name, never
//!   an address, so it's a PIN, which the phone's password manager may keep behind its
//!   fingerprint.
//! - **Plain text, one line** ([`clean`]): no keys but Enter, no control characters, at
//!   most [`TEXT_MAX`] characters, and nothing Claude Code takes as a command (`!` runs a
//!   shell command without the model, `/` and `#` are its commands).
//! - **One send per [`GAP_MS`]** per device.
//!
//! Where the text goes (a session in a terminal on this PC, waiting for a prompt) is the
//! app's to check ([`super::router::Site::send`]); it shows every send on the PC.

use super::pairing::{base64url, from_base64url, invisible_format, same};
use crate::os;
use std::collections::HashMap;

/// How long a right PIN lets a device send.
pub const UNLOCK_MINUTES: i64 = 10;
/// Wrong PINs in a row before the device's right is taken away.
pub const PIN_TRIES: u32 = 5;
/// The shortest and longest PIN, in characters.
pub const PIN_MIN: usize = 6;
pub const PIN_MAX: usize = 64;
/// Most characters of a text.
pub const TEXT_MAX: usize = 1000;
/// At most this many lines.
pub const LINES_MAX: usize = 20;
/// The least time between two sends of a device.
pub const GAP_MS: i64 = 5_000;
/// Between two reads of a dialog by one device (ms).
pub const LOOK_GAP_MS: i64 = 1_000;
/// Hash rounds for a PIN: a little work for each guess at a stolen hash.
const ROUNDS: u32 = 10_000;

const MINUTE_MS: i64 = 60_000;

/// A PIN as kept: a random salt and the salted hash, never the PIN itself.
#[derive(Clone, PartialEq, Eq)]
pub struct Pin {
    salt: [u8; 16],
    hash: [u8; 32],
}

impl std::fmt::Debug for Pin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pin(…)")
    }
}

/// Why a PIN can't be the PIN.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadPin {
    /// Shorter than [`PIN_MIN`] or longer than [`PIN_MAX`] characters.
    Length,
    /// It has control characters (a line break, a tab).
    Characters,
    /// No random numbers or hash from the system.
    Failed,
}

impl Pin {
    /// The PIN `pin`, with a new salt.
    pub fn new(pin: &str) -> Result<Pin, BadPin> {
        if !(PIN_MIN..=PIN_MAX).contains(&pin.chars().count()) {
            return Err(BadPin::Length);
        }
        if pin.chars().any(|c| c.is_control() || invisible_format(c)) {
            return Err(BadPin::Characters);
        }
        let mut salt = [0u8; 16];
        os::random(&mut salt).map_err(|_| BadPin::Failed)?;
        let hash = stretch(&salt, pin).ok_or(BadPin::Failed)?;
        Ok(Pin { salt, hash })
    }

    /// Whether `pin` is this PIN (compared in constant time).
    pub fn matches(&self, pin: &str) -> bool {
        stretch(&self.salt, pin).is_some_and(|hash| same(&hash, &self.hash))
    }

    /// As text, to keep: `v1:<salt>:<hash>`.
    pub fn to_text(&self) -> String {
        format!("v1:{}:{}", base64url(&self.salt), base64url(&self.hash))
    }

    /// Read back from [`Pin::to_text`]'s text; `None` if it isn't one.
    pub fn from_text(text: &str) -> Option<Pin> {
        let rest = text.strip_prefix("v1:")?;
        let (salt, hash) = rest.split_once(':')?;
        Some(Pin { salt: from_base64url(salt)?.try_into().ok()?, hash: from_base64url(hash)?.try_into().ok()? })
    }
}

/// The salted hash of `pin`, [`ROUNDS`] times over.
fn stretch(salt: &[u8; 16], pin: &str) -> Option<[u8; 32]> {
    let mut first = salt.to_vec();
    first.extend_from_slice(pin.as_bytes());
    let mut hash = os::sha256(&first).ok();
    super::pairing::wipe(first);
    for _ in 1..ROUNDS {
        let mut next = salt.to_vec();
        next.extend_from_slice(&hash?);
        hash = os::sha256(&next).ok();
    }
    hash
}

/// Why a text can't be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadText {
    /// Nothing (left) to send.
    Empty,
    /// More than [`TEXT_MAX`] characters, or [`LINES_MAX`] lines.
    Long,
    /// It doesn't start with a letter, a digit, a quote, a bracket or `@` ([`first_ok`]): it
    /// could be one of Claude Code's commands or shortcuts (`!` runs a shell command, `/`, `#`,
    /// `&`, `?` and others do things of their own).
    Command,
}

/// Whether a text may start with `c`: a letter or a digit (of any script), a quote, an
/// opening bracket or `@` (a file named in a prompt). Anything else might be one of Claude
/// Code's commands or shortcuts, now or in a later version: allowed, not refused, is the list
/// that can't grow by itself.
pub fn first_ok(c: char) -> bool {
    c.is_alphanumeric() || "\"'([{<@«»“„‘‚¿¡".contains(c)
}

/// The text as it's typed: up to [`LINES_MAX`] lines (each without control characters or
/// invisible ones that change how it looks, runs of spaces as one, and without a backslash at
/// its end, which Claude Code takes as a line break of its own), no empty line at the start
/// or the end, one at most between others; at most [`TEXT_MAX`] characters in all, and it
/// starts as a prompt does ([`first_ok`]).
pub fn clean(text: &str) -> Result<String, BadText> {
    let text = text.replace(['\u{2028}', '\u{2029}'], "\n");
    let mut lines: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let flat: String =
            line.chars().filter(|&c| !invisible_format(c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
        let words = flat.split_whitespace().collect::<Vec<_>>().join(" ");
        let line = words.trim_end_matches(|c: char| c == '\\' || c.is_whitespace()).to_string();
        if line.is_empty() && lines.last().is_none_or(String::is_empty) {
            continue;
        }
        lines.push(line);
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    if lines.is_empty() {
        return Err(BadText::Empty);
    }
    let text = lines.join("\n");
    if lines.len() > LINES_MAX || text.chars().count() > TEXT_MAX {
        return Err(BadText::Long);
    }
    if !text.chars().next().is_some_and(first_ok) {
        return Err(BadText::Command);
    }
    Ok(text)
}

/// What a device may do now: the page asks (`GET /api/me`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Sending is switched off on the PC.
    Off,
    /// On, but this device has no right to.
    No,
    /// It has the right, and needs to send the PIN.
    Pin,
    /// It may send until then (unix ms).
    Open(i64),
}

impl Access {
    pub fn key(self) -> &'static str {
        match self {
            Access::Off => "off",
            Access::No => "no",
            Access::Pin => "pin",
            Access::Open(_) => "open",
        }
    }
}

/// What a PIN the phone sent did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unlocked {
    /// Right: it may send until then (unix ms).
    Open(i64),
    /// Wrong, with this many tries left.
    Wrong(u32),
    /// Wrong for the last time: its right is gone.
    Taken,
    /// It may not send at all ([`Access::Off`] or [`Access::No`]).
    Closed(Access),
    /// A PIN of this device is being checked already: one at a time, so tries sent at once
    /// can't get past [`PIN_TRIES`].
    Checking,
}

/// Why a device can't send now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    /// Switched off, no right, or the PIN is due: as [`Access`] says.
    Access(Access),
    /// It sent a moment ago: again in this many seconds.
    Soon(u64),
}

/// A device's PIN and sends, while the server runs.
#[derive(Clone, Copy, Debug, Default)]
struct Held {
    open_until: i64,
    wrong: u32,
    last_sent: Option<i64>,
    last_look: Option<i64>,
    last_answer: Option<i64>,
    /// A PIN of it is being checked ([`Sending::begin_unlock`]).
    checking: bool,
}

/// Whether sending is on, the PIN, and each device's unlock (see the module's documentation).
/// Which devices have the right is theirs to say (`Device::may_send`); the pairing holds this.
#[derive(Default)]
pub struct Sending {
    pin: Option<Pin>,
    held: HashMap<String, Held>,
}

impl Sending {
    /// On with `pin`, or off (`None`). A new PIN (or none) locks every device again.
    pub fn configure(&mut self, pin: Option<Pin>) {
        if self.pin != pin {
            self.held.clear();
        }
        self.pin = pin;
    }

    pub fn on(&self) -> bool {
        self.pin.is_some()
    }

    /// Whether `pin` is the PIN it has (none: sending is off).
    pub fn has(&self, pin: Option<&Pin>) -> bool {
        self.pin.as_ref() == pin
    }

    /// What device `id` may do now; `allowed`: it has the right.
    pub fn access(&self, id: &str, allowed: bool, now: i64) -> Access {
        if !self.on() {
            Access::Off
        } else if !allowed {
            Access::No
        } else {
            match self.held.get(id) {
                Some(h) if h.open_until > now => Access::Open(h.open_until),
                _ => Access::Pin,
            }
        }
    }

    /// Device `id`'s wrong PINs in a row so far (kept with the device, so a restart doesn't
    /// give new tries; [`Sending::seed_wrong`] brings them back).
    pub fn wrong(&self, id: &str) -> u32 {
        self.held.get(id).map_or(0, |h| h.wrong)
    }

    /// Device `id` had `wrong` wrong PINs in a row before (as kept), while on.
    pub fn seed_wrong(&mut self, id: &str, wrong: u32) {
        if self.on() && wrong > 0 {
            self.held.entry(id.to_string()).or_default().wrong = wrong.min(PIN_TRIES - 1);
        }
    }

    /// Device `id` (with the right: `allowed`) sends `pin`. On [`Unlocked::Taken`] the
    /// caller takes its right away.
    pub fn unlock(&mut self, id: &str, allowed: bool, pin: &str, now: i64) -> Unlocked {
        match self.begin_unlock(id, allowed, now) {
            Ok(kept) => {
                let right = kept.matches(pin);
                self.finish_unlock(id, allowed, &kept, right, now)
            }
            Err(unlocked) => unlocked,
        }
    }

    /// Device `id` (with the right: `allowed`) sends a PIN: the PIN to compare it with
    /// ([`Pin::matches`], slow on purpose: outside any lock the server's requests share), then
    /// [`Sending::finish_unlock`]. One at a time per device.
    pub fn begin_unlock(&mut self, id: &str, allowed: bool, now: i64) -> Result<Pin, Unlocked> {
        let Some(kept) = self.pin.clone().filter(|_| allowed) else {
            return Err(Unlocked::Closed(self.access(id, allowed, now)));
        };
        let held = self.held.entry(id.to_string()).or_default();
        if held.checking {
            return Err(Unlocked::Checking);
        }
        held.checking = true;
        Ok(kept)
    }

    /// Device `id`'s PIN, compared with `kept` (as [`Sending::begin_unlock`] gave it), was
    /// `right` or not. Another PIN set meanwhile (or none, or its right gone): it unlocks
    /// nothing and counts as no try.
    pub fn finish_unlock(&mut self, id: &str, allowed: bool, kept: &Pin, right: bool, now: i64) -> Unlocked {
        if let Some(held) = self.held.get_mut(id) {
            held.checking = false;
        }
        if !allowed || !self.has(Some(kept)) {
            return Unlocked::Closed(self.access(id, allowed, now));
        }
        let held = self.held.entry(id.to_string()).or_default();
        if right {
            held.wrong = 0;
            held.open_until = now + UNLOCK_MINUTES * MINUTE_MS;
            return Unlocked::Open(held.open_until);
        }
        held.wrong += 1;
        held.open_until = 0;
        if held.wrong >= PIN_TRIES {
            self.held.remove(id);
            Unlocked::Taken
        } else {
            Unlocked::Wrong(PIN_TRIES - held.wrong)
        }
    }

    /// Whether device `id` (with the right: `allowed`) may send now.
    pub fn may_send(&self, id: &str, allowed: bool, now: i64) -> Result<(), Closed> {
        match self.access(id, allowed, now) {
            Access::Open(_) => {}
            other => return Err(Closed::Access(other)),
        }
        match self.held.get(id).and_then(|h| h.last_sent) {
            Some(at) if now >= at && now - at < GAP_MS => {
                Err(Closed::Soon(((GAP_MS - (now - at)) as u64).div_ceil(1000)))
            }
            _ => Ok(()),
        }
    }

    /// Device `id` sends at `now`: the gap to its next text starts. When it sent before
    /// (for [`Sending::give_back`]).
    pub fn sent(&mut self, id: &str, now: i64) -> Option<i64> {
        self.held.entry(id.to_string()).or_default().last_sent.replace(now)
    }

    /// Device `id`'s text wasn't taken after all (the session couldn't take one): its gap
    /// counts from `before` again, as [`Sending::sent`] returned it.
    pub fn give_back(&mut self, id: &str, before: Option<i64>) {
        if let Some(held) = self.held.get_mut(id) {
            held.last_sent = before;
        }
    }

    /// Device `id` reads a dialog now, if it didn't a moment ago ([`LOOK_GAP_MS`]: each read
    /// starts a process on the PC); else in how many seconds it may.
    pub fn look(&mut self, id: &str, now: i64) -> Result<(), u64> {
        once_a_second(&mut self.held.entry(id.to_string()).or_default().last_look, now)
    }

    /// Device `id` answers a dialog now, if it didn't a moment ago ([`LOOK_GAP_MS`] too: each
    /// answer starts a process and shows a notification on the PC); else in how many seconds.
    pub fn answering(&mut self, id: &str, now: i64) -> Result<(), u64> {
        once_a_second(&mut self.held.entry(id.to_string()).or_default().last_answer, now)
    }

    /// Forgets device `id`'s unlock (its right was taken back, or it was removed).
    pub fn forget(&mut self, id: &str) {
        self.held.remove(id);
    }
}

/// Now, if `last` is [`LOOK_GAP_MS`] ago or more (and then it's now); else in how many seconds.
fn once_a_second(last: &mut Option<i64>, now: i64) -> Result<(), u64> {
    match *last {
        Some(at) if now >= at && now - at < LOOK_GAP_MS => Err(((LOOK_GAP_MS - (now - at)) as u64).div_ceil(1000)),
        _ => {
            *last = Some(now);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000_000;

    #[test]
    fn a_pin_is_kept_as_a_salted_hash() {
        let pin = Pin::new("471100").unwrap();
        assert!(pin.matches("471100"));
        assert!(!pin.matches("4712") && !pin.matches("") && !pin.matches("47110"));
        let text = pin.to_text();
        assert!(text.starts_with("v1:") && !text.contains("471100"));
        assert_eq!(Pin::from_text(&text), Some(pin.clone()));
        assert_eq!(format!("{pin:?}"), "Pin(…)");
        // The same PIN twice: another salt, another hash.
        assert_ne!(Pin::new("471100").unwrap(), pin);
        for bad in ["", "v1:", "v1:AAAA", "v2:AAAA:AAAA", "v1:AAAA:AAAA", "v1:!!:??"] {
            assert_eq!(Pin::from_text(bad), None, "{bad}");
        }
        assert_eq!(Pin::new("123"), Err(BadPin::Length));
        assert_eq!(Pin::new(&"1".repeat(PIN_MAX + 1)), Err(BadPin::Length));
        assert_eq!(Pin::new("1234\n56"), Err(BadPin::Characters));
        assert_eq!(Pin::new("1234\u{200B}56"), Err(BadPin::Characters));
        assert!(Pin::new("Grüne Wiese 7").unwrap().matches("Grüne Wiese 7"));
    }

    #[test]
    fn text_goes_as_one_plain_line() {
        assert_eq!(clean("  Fix the\r\n\ttest,  please \n"), Ok("Fix the\ntest, please".into()));
        // Lines: no empty ones around them, one at most between them, no backslash at an end.
        assert_eq!(clean("\n\nOne \\\n\n\n\nTwo\u{2028}three\n\n"), Ok("One\n\nTwo\nthree".into()));
        assert_eq!(clean(&"a\n".repeat(LINES_MAX)), Ok(["a"; LINES_MAX].join("\n")));
        assert_eq!(clean(&"a\n".repeat(LINES_MAX + 1)), Err(BadText::Long));
        assert_eq!(clean("Run it\n/clear later"), Ok("Run it\n/clear later".into()), "only the start counts");
        assert_eq!(clean("a\u{1b}[2Jb"), Ok("a [2Jb".into()), "no escape sequences");
        assert_eq!(clean("a\u{202E}b\u{200B}c"), Ok("abc".into()), "nothing invisible");
        assert_eq!(clean("go on \\\\ \n"), Ok("go on".into()), "no line break at the end");
        assert_eq!(clean("C:\\temp\\ is fine"), Ok("C:\\temp\\ is fine".into()));
        assert_eq!(clean(" \n\u{7}"), Err(BadText::Empty));
        assert_eq!(clean("\\"), Err(BadText::Empty));
        assert_eq!(clean(&"ä".repeat(TEXT_MAX)).map(|t| t.chars().count()), Ok(TEXT_MAX));
        assert_eq!(clean(&"a".repeat(TEXT_MAX + 1)), Err(BadText::Long));
        for command in ["!rm -rf ~", " /clear", "#remember", "\n! ls", "& run it there", "?", "-x", "*", "~/x"] {
            assert_eq!(clean(command), Err(BadText::Command), "{command:?}");
        }
        for fine in ["Fix it", "42 tests", "\"quoted\" text", "(maybe) later", "@src/main.rs fix", "Größe", "日本語"]
        {
            assert_eq!(clean(fine), Ok(fine.to_string()), "{fine:?}");
        }
        assert_eq!(clean("Run /clear? No."), Ok("Run /clear? No.".into()));
    }

    #[test]
    fn a_device_sends_with_its_right_and_the_pin() {
        let mut s = Sending::default();
        // Off: nothing, whatever the device.
        assert_eq!(s.access("a", true, T0), Access::Off);
        assert_eq!(s.unlock("a", true, "471100", T0), Unlocked::Closed(Access::Off));
        assert_eq!(s.may_send("a", true, T0), Err(Closed::Access(Access::Off)));
        s.configure(Some(Pin::new("471100").unwrap()));
        assert!(s.on());
        // Without the right: no PIN helps.
        assert_eq!(s.access("a", false, T0), Access::No);
        assert_eq!(s.unlock("a", false, "471100", T0), Unlocked::Closed(Access::No));
        // With it: the PIN first.
        assert_eq!(s.access("a", true, T0), Access::Pin);
        assert_eq!(s.may_send("a", true, T0), Err(Closed::Access(Access::Pin)));
        let until = T0 + UNLOCK_MINUTES * MINUTE_MS;
        assert_eq!(s.unlock("a", true, "471100", T0), Unlocked::Open(until));
        assert_eq!(s.access("a", true, T0 + 1), Access::Open(until));
        assert_eq!(s.access("b", true, T0 + 1), Access::Pin, "each device its own");
        // One send per gap.
        assert_eq!(s.may_send("a", true, T0 + 1), Ok(()));
        s.sent("a", T0 + 1);
        assert_eq!(s.may_send("a", true, T0 + 1_000), Err(Closed::Soon(5)));
        assert_eq!(s.may_send("a", true, T0 + 1_001), Err(Closed::Soon(4)));
        assert_eq!(s.may_send("a", true, T0 + 1 + GAP_MS), Ok(()));
        // The unlock runs out.
        assert_eq!(s.may_send("a", true, until), Err(Closed::Access(Access::Pin)));
        // The right taken back on the PC, given again: the PIN again.
        s.forget("a");
        assert_eq!(s.access("a", true, T0 + 2), Access::Pin);
        // A new PIN locks everyone again; the old one no longer works.
        s.unlock("a", true, "471100", T0);
        s.configure(Some(Pin::new("081500").unwrap()));
        assert_eq!(s.access("a", true, T0 + 1), Access::Pin);
        assert_eq!(s.unlock("a", true, "471100", T0), Unlocked::Wrong(PIN_TRIES - 1));
        // Off again.
        s.configure(None);
        assert_eq!(s.access("a", true, T0), Access::Off);
    }

    #[test]
    fn wrong_pins_take_the_right_away() {
        let mut s = Sending::default();
        s.configure(Some(Pin::new("471100").unwrap()));
        assert!(matches!(s.unlock("a", true, "471100", T0), Unlocked::Open(_)));
        // A wrong one locks it again at once.
        assert_eq!(s.unlock("a", true, "0000", T0), Unlocked::Wrong(PIN_TRIES - 1));
        assert_eq!(s.access("a", true, T0), Access::Pin);
        // A right one in between starts the count over.
        assert!(matches!(s.unlock("a", true, "471100", T0), Unlocked::Open(_)));
        for left in (1..PIN_TRIES).rev() {
            assert_eq!(s.unlock("a", true, "0000", T0), Unlocked::Wrong(left));
        }
        assert_eq!(s.unlock("a", true, "0000", T0), Unlocked::Taken);
        // Another device's count is its own.
        assert!(matches!(s.unlock("b", true, "471100", T0), Unlocked::Open(_)));
    }

    /// A PIN is compared outside the lock: one at a time per device, and a PIN changed
    /// meanwhile unlocks nothing.
    #[test]
    fn a_pin_is_checked_one_at_a_time() {
        let mut s = Sending::default();
        s.configure(Some(Pin::new("471100").unwrap()));
        let kept = s.begin_unlock("a", true, T0).unwrap();
        // Tries sent at once can't add up to more than PIN_TRIES.
        assert_eq!(s.begin_unlock("a", true, T0).err(), Some(Unlocked::Checking));
        assert!(s.begin_unlock("b", true, T0).is_ok(), "each device its own");
        assert_eq!(s.finish_unlock("a", true, &kept, false, T0), Unlocked::Wrong(PIN_TRIES - 1));
        // Done: the next one may come.
        let kept = s.begin_unlock("a", true, T0).unwrap();
        s.configure(Some(Pin::new("081500").unwrap()));
        assert_eq!(s.finish_unlock("a", true, &kept, true, T0), Unlocked::Closed(Access::Pin));
        assert_eq!(s.wrong("a"), 0, "no try counted");
        let kept = s.begin_unlock("a", true, T0).unwrap();
        // Its right taken meanwhile: nothing either.
        assert_eq!(s.finish_unlock("a", false, &kept, true, T0), Unlocked::Closed(Access::No));
        assert!(matches!(s.unlock("a", true, "081500", T0), Unlocked::Open(_)));
        assert_eq!(s.begin_unlock("a", false, T0).err(), Some(Unlocked::Closed(Access::No)));
    }
}
