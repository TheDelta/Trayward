//! The live view's dialog, the same on Windows and Linux: what's read of a session's dialog while
//! it waits for you, which of its options the window offers (as a phone may: one-time Yes and No,
//! a question's own), and what a click on one does. The user is at the PC: an answer picked there
//! doesn't wait for the keyboard to rest, but goes only to the dialog that was read.

use super::jobs::lately;
use crate::web::router::Answer;
use crate::web::screen::Dialog;

/// The dialog the live view read last.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveRead {
    /// The session it was read in.
    pub id: String,
    /// The dialog; none found.
    pub dialog: Option<Dialog>,
    /// When (unix ms).
    pub at: i64,
}

impl LiveRead {
    pub fn new(id: impl Into<String>, dialog: Option<Dialog>, at: i64) -> LiveRead {
        LiveRead { id: id.into(), dialog, at }
    }

    /// The dialog, if it was read in session `id`.
    fn of(&self, id: &str) -> Option<&Dialog> {
        self.dialog.as_ref().filter(|_| self.id == id)
    }
}

/// Whether the live view read session `id`'s dialog less than [`LIVE_LOOK_GAP_MS`] ago.
pub fn read_lately(read: Option<&LiveRead>, id: &str, now: i64) -> bool {
    read.is_some_and(|r| r.id == id && lately(r.at, now, LIVE_LOOK_GAP_MS))
}

/// What the live view shows of session `id`'s dialog while it `waits` for you, from what was
/// `read`: its text, and the options that can be picked there (as a phone may: one-time Yes
/// and No, a question's own, Submit; not a question's field, typed into in the terminal).
/// Nothing for another session's, or once it doesn't wait.
pub fn live_choices(read: Option<&LiveRead>, id: &str, waits: bool) -> (Vec<String>, Vec<(u32, String)>) {
    match read.and_then(|r| r.of(id)) {
        Some(dialog) if waits => {
            let picks = dialog.answers().into_iter().filter(|c| !c.typed);
            (dialog.text.clone(), picks.map(|c| (c.number, c.label.clone())).collect())
        }
        _ => (Vec::new(), Vec::new()),
    }
}

/// The answer option `number`, picked in the live view of session `id`, gives: for the dialog
/// that was `read` there (its key goes along, so the helper presses nothing if another one
/// shows by then), if it's one of the options that can be picked there.
pub fn live_answer(read: &LiveRead, id: &str, number: u32) -> Option<Answer> {
    let dialog = read.of(id)?;
    let choice = dialog.answers().into_iter().find(|c| c.number == number && !c.typed)?;
    Some(Answer { number, label: choice.label.clone(), key: dialog.key()?, text: None, tab: None })
}

/// Whether a dialog read for the live view, started at read generation `started`, is kept
/// now (generation `now`): not if keys were pressed in its session since (it may be gone, and
/// what it showed with it), nor while they are (`pressing`).
pub fn read_current(started: u64, now: u64, pressing: bool) -> bool {
    started == now && !pressing
}

/// Whether the live view reads session `id`'s dialog now: not while a read is under way
/// (`looking`), nor while keys are pressed in it (`pressing`: what's read then may be gone a
/// moment later), nor again within [`LIVE_LOOK_GAP_MS`] of the last read.
pub fn look_due(read: Option<&LiveRead>, id: &str, now: i64, looking: bool, pressing: bool) -> bool {
    !looking && !pressing && !read_lately(read, id, now)
}

/// What a click on option `number` in session `id`'s live view does.
#[derive(Debug, PartialEq, Eq)]
pub enum Pick {
    /// Presses the option's key.
    Press(Answer),
    /// Nothing: the dialog read has no such option, or isn't the one the window showed (it
    /// showed an older one); the window shows what was read.
    Show,
    /// Nothing now: its terminal can't be reached any more, or other keys are pressed in it.
    /// What was read goes (and its options with it), and it's read again once it can be.
    Forget,
}

/// [`Pick`] for option `number` of the dialog `read` in session `id`'s live view, its terminal
/// `reachable`, keys `pressing` in it or not. `shown`: the key of the dialog the window showed
/// when it says (Linux's window, a second behind what was read): another one read since gets
/// nothing pressed, though its option of that number may mean something else.
pub fn live_pick(
    read: Option<&LiveRead>,
    id: &str,
    number: u32,
    shown: Option<&str>,
    reachable: bool,
    pressing: bool,
) -> Pick {
    let answer = read.and_then(|read| live_answer(read, id, number));
    match answer.filter(|a| shown.is_none_or(|key| a.key == key)) {
        None => Pick::Show,
        Some(answer) if reachable && !pressing => Pick::Press(answer),
        Some(_) => Pick::Forget,
    }
}

/// While the live view's session waits for you and no dialog was found in its terminal, how
/// long until it's read again (ms).
pub const LIVE_LOOK_GAP_MS: i64 = 3_000;

/// What an app keeps of the live view's dialog: the one read last, whether a read is under way,
/// and a count of the times keys were pressed (a read started before one is dropped).
#[derive(Debug, Default)]
pub struct Dialogs {
    read: Option<LiveRead>,
    looking: bool,
    reads: u64,
}

impl Dialogs {
    /// Whether session `id`'s dialog is to be read now (it `waits` for the user, keys `pressing`
    /// in it or not, at `now`, unix ms); if so, a read starts: the number it's to come back with.
    /// One that doesn't wait any more forgets what was read.
    pub fn start_look(&mut self, id: &str, waits: bool, pressing: bool, now: i64) -> Option<u64> {
        if !waits {
            self.read = None;
            return None;
        }
        if !look_due(self.read.as_ref(), id, now, self.looking, pressing) {
            return None;
        }
        self.looking = true;
        Some(self.reads)
    }

    /// The dialog read in session `id` (none found) at `now` by the read numbered `started`;
    /// kept unless keys were or are pressed there meanwhile ([`read_current`]). Whether it was.
    pub fn read(&mut self, id: String, dialog: Option<Dialog>, started: u64, pressing: bool, now: i64) -> bool {
        self.looking = false;
        let current = read_current(started, self.reads, pressing);
        if current {
            self.read = Some(LiveRead { id, dialog, at: now });
        }
        current
    }

    /// Keys were pressed in session `id`: what was read there may be gone. Whether it was
    /// dropped.
    pub fn pressed(&mut self, id: &str) -> bool {
        self.reads = self.reads.wrapping_add(1);
        let dropped = self.read.as_ref().is_some_and(|r| r.id == id);
        if dropped {
            self.read = None;
        }
        dropped
    }

    /// What a pick of option `number` in session `id`'s live view does ([`live_pick`]: the
    /// dialog the window `shown` when it says, its terminal `reachable`, keys `pressing` in it or
    /// not). Pressing it, or forgetting what was read, drops what was read.
    pub fn pick(&mut self, id: &str, number: u32, shown: Option<&str>, reachable: bool, pressing: bool) -> Pick {
        let pick = live_pick(self.read.as_ref(), id, number, shown, reachable, pressing);
        if pick != Pick::Show {
            self.read = None;
        }
        pick
    }

    /// What the live view shows of session `id`'s dialog while it `waits` ([`live_choices`]).
    pub fn choices(&self, id: &str, waits: bool) -> (Vec<String>, Vec<(u32, String)>) {
        live_choices(self.read.as_ref(), id, waits)
    }

    /// The key of the dialog read in session `id` ([`Dialog::key`]), for a window that says which
    /// one it showed when an option is picked.
    pub fn key(&self, id: &str) -> Option<String> {
        self.read.as_ref().and_then(|r| r.of(id)).and_then(Dialog::key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::jobs::SESSION_GAP_MS;
    use crate::web::screen::{Choice, DialogKind};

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

    #[test]
    fn the_live_view_offers_only_what_a_phone_may_pick() {
        let read = LiveRead::new("s1", Some(permission()), 1_000);
        let (text, options) = live_choices(Some(&read), "s1", true);
        assert_eq!(text.last().map(String::as_str), Some("Do you want to proceed?"));
        assert_eq!(options, [(1, "Yes".to_string()), (3, "No".to_string())], "nothing that lasts");
        // Another session's dialog, one that doesn't wait any more, or none found: nothing.
        let none = (Vec::new(), Vec::new());
        assert_eq!(live_choices(Some(&read), "s2", true), none);
        assert_eq!(live_choices(Some(&read), "s1", false), none);
        assert_eq!(live_choices(Some(&LiveRead::new("s1", None, 1_000)), "s1", true), none);
        assert_eq!(live_choices(None, "s1", true), none);
    }

    #[test]
    fn the_live_view_answers_only_the_dialog_it_read() {
        let read = LiveRead::new("s1", Some(permission()), 1_000);
        let answer = live_answer(&read, "s1", 3).unwrap();
        assert_eq!((answer.number, answer.label.as_str()), (3, "No"));
        // The key of what was read goes along: the helper presses nothing for another dialog.
        assert_eq!(Some(answer.key), permission().key());
        // An option a phone may not pick, one there isn't, another session, none read: nothing.
        assert!(live_answer(&read, "s1", 2).is_none());
        assert!(live_answer(&read, "s1", 7).is_none());
        assert!(live_answer(&read, "s2", 1).is_none());
        assert!(live_answer(&LiveRead::new("s1", None, 1_000), "s1", 1).is_none());
    }

    #[test]
    fn the_live_view_reads_a_dialog_again_after_a_while() {
        let read = LiveRead::new("s1", None, 10_000);
        assert!(read_lately(Some(&read), "s1", 10_000 + LIVE_LOOK_GAP_MS - 1));
        assert!(!read_lately(Some(&read), "s1", 10_000 + LIVE_LOOK_GAP_MS));
        assert!(!read_lately(Some(&read), "s2", 10_000));
        assert!(!read_lately(None, "s1", 10_000));
        // The clock went back: not read lately, or it would wait until the clock caught up.
        assert!(!read_lately(Some(&read), "s1", 10_000 - 60_000));
        assert!(lately(10_000, 10_000, SESSION_GAP_MS) && lately(10_000, 10_000 + SESSION_GAP_MS - 1, SESSION_GAP_MS));
        assert!(!lately(10_000, 10_000 + SESSION_GAP_MS, SESSION_GAP_MS));
        assert!(!lately(10_000, 9_999, SESSION_GAP_MS));
        assert!(!lately(i64::MAX, i64::MIN, SESSION_GAP_MS));
        // Not while a read is under way, nor while keys are pressed in it (the live view's own
        // answer, a phone's): the dialog would come back a moment before it goes.
        let later = 10_000 + LIVE_LOOK_GAP_MS;
        assert!(look_due(Some(&read), "s1", later, false, false));
        assert!(!look_due(Some(&read), "s1", later, true, false));
        assert!(!look_due(Some(&read), "s1", later, false, true));
        assert!(!look_due(Some(&read), "s1", 10_000, false, false));
        assert!(look_due(None, "s1", 10_000, false, false));
    }

    /// A read started before keys were pressed, and back after they were, shows what may be
    /// gone: dropped, as one back while they are.
    #[test]
    fn the_live_view_drops_a_dialog_read_before_keys_went() {
        assert!(read_current(4, 4, false));
        assert!(!read_current(4, 5, false), "keys pressed since it started");
        assert!(!read_current(4, 4, true), "keys pressed now");
    }

    #[test]
    fn the_live_view_presses_only_what_it_can_now() {
        let read = LiveRead::new("s1", Some(permission()), 1_000);
        let Pick::Press(answer) = live_pick(Some(&read), "s1", 1, None, true, false) else { panic!("pressed") };
        assert_eq!((answer.number, answer.label.as_str()), (1, "Yes"));
        // An option the dialog read hasn't (an older window): it shows what was read.
        assert_eq!(live_pick(Some(&read), "s1", 2, None, true, false), Pick::Show);
        assert_eq!(live_pick(None, "s1", 1, None, true, false), Pick::Show);
        // Out of reach, or other keys pressed in it: what was read goes, to be read again.
        assert_eq!(live_pick(Some(&read), "s1", 1, None, false, false), Pick::Forget);
        assert_eq!(live_pick(Some(&read), "s1", 1, None, true, true), Pick::Forget);
        // The window says which dialog it showed: pressed for that one only.
        let key = permission().key().unwrap();
        assert!(matches!(live_pick(Some(&read), "s1", 1, Some(&key), true, false), Pick::Press(_)));
        assert_eq!(live_pick(Some(&read), "s1", 1, Some("another dialog"), true, false), Pick::Show);
    }

    #[test]
    fn dialogs_keep_what_was_read_until_keys_go() {
        let mut d = Dialogs::default();
        // It doesn't wait: nothing read, nothing kept.
        assert_eq!(d.start_look("s1", false, false, 0), None);
        let started = d.start_look("s1", true, false, 0).unwrap();
        // One read at a time.
        assert_eq!(d.start_look("s1", true, false, 0), None);
        assert!(d.read("s1".into(), Some(permission()), started, false, 1_000));
        assert_eq!(d.choices("s1", true).1, [(1, "Yes".to_string()), (3, "No".to_string())]);
        assert_eq!(d.key("s1"), permission().key());
        assert_eq!(d.key("s2"), None);
        // Not again a moment later; after the gap, yes.
        assert_eq!(d.start_look("s1", true, false, 1_000 + LIVE_LOOK_GAP_MS - 1), None);
        let again = d.start_look("s1", true, false, 1_000 + LIVE_LOOK_GAP_MS).unwrap();
        // Keys went meanwhile: that read is dropped, and so is what was read.
        assert!(d.pressed("s1"));
        assert!(!d.read("s1".into(), Some(permission()), again, false, 5_000));
        assert!(d.choices("s1", true).1.is_empty());
        assert!(!d.pressed("s2"));
        // A pick presses what was read, once.
        let started = d.start_look("s1", true, false, 9_000).unwrap();
        d.read("s1".into(), Some(permission()), started, false, 9_000);
        assert_eq!(d.pick("s1", 2, None, true, false), Pick::Show);
        assert!(matches!(d.pick("s1", 1, None, true, false), Pick::Press(_)));
        assert_eq!(d.pick("s1", 1, None, true, false), Pick::Show);
        // The session doesn't wait any more: forgotten.
        let started = d.start_look("s1", true, false, 20_000).unwrap();
        d.read("s1".into(), Some(permission()), started, false, 20_000);
        assert_eq!(d.start_look("s1", false, false, 30_000), None);
        assert!(d.choices("s1", true).1.is_empty());
    }
}
