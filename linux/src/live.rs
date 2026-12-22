//! The live views' dialogs on the tray's side: while a live view (`trayward-gtk live <id>`) is
//! open, it asks the tray every second (`App1.Look`); while its session waits for the user in
//! a terminal keys reach (tmux, GNU screen, kitty, WezTerm), the tray reads the dialog there
//! (again every few seconds, the core's rules in `trayward_core::terminal::live`) and tells the
//! window what it asks and which options it may pick (`App1.State`). A pick (`App1.Answer`)
//! presses its key, if the dialog is still the one read and the one the window showed. The user
//! is at the PC: no waiting for the keyboard to rest. Each open live view has its own: two open
//! at once don't take each other's dialog.

use std::collections::HashMap;
use std::time::{Duration, Instant};
use trayward_core::os;
use trayward_core::terminal::live::{Dialogs, Pick};
use trayward_core::web::screen::Dialog;

/// A live view that hasn't asked for this long is closed.
const ASKED_WITHIN: Duration = Duration::from_secs(3);

/// What the tray keeps of the live views' dialogs: for each session whose live view asked, when
/// it last did, and the core's [`Dialogs`] of it.
#[derive(Default)]
pub struct Live {
    open: HashMap<String, (Instant, Dialogs)>,
}

impl Live {
    /// The live view of session `id` asked; those that stopped asking are forgotten.
    pub fn asked(&mut self, id: String) {
        self.open.retain(|_, (at, _)| at.elapsed() < ASKED_WITHIN);
        self.open.entry(id).or_insert_with(|| (Instant::now(), Dialogs::default())).0 = Instant::now();
    }

    /// The sessions whose live view is open (asked lately), in a steady order.
    pub fn following(&self) -> Vec<String> {
        let mut ids: Vec<String> =
            self.open.iter().filter(|(_, (at, _))| at.elapsed() < ASKED_WITHIN).map(|(id, _)| id.clone()).collect();
        ids.sort();
        ids
    }

    /// Whether session `id`'s dialog is to be read now ([`Dialogs::start_look`]).
    pub fn start_look(&mut self, id: &str, waits: bool, pressing: bool) -> Option<u64> {
        self.open.get_mut(id)?.1.start_look(id, waits, pressing, os::now_ms())
    }

    /// The dialog read in session `id` ([`Dialogs::read`]).
    pub fn read(&mut self, id: String, dialog: Option<Dialog>, started: u64, pressing: bool) {
        if let Some((_, dialogs)) = self.open.get_mut(&id) {
            dialogs.read(id, dialog, started, pressing, os::now_ms());
        }
    }

    /// Keys were pressed in session `id`: what was read there may be gone.
    pub fn pressed(&mut self, id: &str) {
        if let Some((_, dialogs)) = self.open.get_mut(id) {
            dialogs.pressed(id);
        }
    }

    /// What a pick of option `number` in session `id`'s live view does, the window having shown
    /// the dialog keyed `shown` ([`Dialogs::pick`]); nothing for a live view that isn't open.
    pub fn pick(&mut self, id: &str, number: u32, shown: Option<&str>, reachable: bool, pressing: bool) -> Pick {
        match self.open.get_mut(id) {
            Some((_, dialogs)) => dialogs.pick(id, number, shown, reachable, pressing),
            None => Pick::Show,
        }
    }

    /// What the open live views show of their sessions' dialogs (`waits`: whether a session waits
    /// for the user): none for a session without options to pick.
    pub fn dialogs(&self, waits: impl Fn(&str) -> bool) -> Vec<crate::state::Dialog> {
        self.following()
            .into_iter()
            .filter_map(|id| {
                let (_, dialogs) = self.open.get(&id)?;
                let (text, options) = dialogs.choices(&id, waits(&id));
                let key = dialogs.key(&id).unwrap_or_default();
                (!options.is_empty()).then_some(crate::state::Dialog { id, text, options, key })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::web::screen::{Choice, DialogKind};

    fn permission() -> Dialog {
        Dialog {
            kind: DialogKind::Permission,
            tabs: Vec::new(),
            text: vec!["Bash command".into(), "Do you want to proceed?".into()],
            options: vec![Choice::new(1, "Yes"), Choice::new(2, "Yes, and don't ask again"), Choice::new(3, "No")],
        }
    }

    #[test]
    fn reads_and_answers_only_while_the_window_asks() {
        let mut live = Live::default();
        // No window asked: nothing to show, nothing to read or press.
        assert!(live.dialogs(|_| true).is_empty());
        assert_eq!(live.start_look("s1", true, false), None);
        assert_eq!(live.pick("s1", 1, None, true, false), Pick::Show);
        live.asked("s1".into());
        assert_eq!(live.following(), ["s1"]);
        // It doesn't wait: nothing is read.
        assert_eq!(live.start_look("s1", false, false), None);
        let started = live.start_look("s1", true, false).unwrap();
        // One read at a time.
        assert_eq!(live.start_look("s1", true, false), None);
        live.read("s1".into(), Some(permission()), started, false);
        let shown = live.dialogs(|_| true);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].id, "s1");
        assert_eq!(shown[0].options, [(1, "Yes".to_string()), (3, "No".to_string())], "nothing that lasts");
        assert_eq!(Some(shown[0].key.clone()), permission().key());
        assert!(live.dialogs(|_| false).is_empty(), "once it doesn't wait");
        // Not again right away.
        assert_eq!(live.start_look("s1", true, false), None);
        // A pick of an option it doesn't offer, or under another dialog than the one read, shows
        // what was read; one it offers, under the dialog read, presses.
        assert_eq!(live.pick("s1", 2, None, true, false), Pick::Show);
        assert_eq!(live.pick("s1", 3, Some("an older dialog"), true, false), Pick::Show);
        let Pick::Press(answer) = live.pick("s1", 3, Some(&shown[0].key), true, false) else { panic!("pressed") };
        assert_eq!(answer.label, "No");
        assert!(live.dialogs(|_| true).is_empty(), "what was read goes with the answer");
    }

    /// Two live views open: each keeps its own session's dialog.
    #[test]
    fn two_live_views_keep_their_own_dialogs() {
        let mut live = Live::default();
        live.asked("a".into());
        live.asked("b".into());
        assert_eq!(live.following(), ["a", "b"]);
        let a = live.start_look("a", true, false).unwrap();
        // b doesn't wait: what a read stays.
        assert_eq!(live.start_look("b", false, false), None);
        live.read("a".into(), Some(permission()), a, false);
        let b = live.start_look("b", true, false).unwrap();
        live.read("b".into(), None, b, false);
        let shown = live.dialogs(|_| true);
        assert_eq!(shown.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["a"]);
        // Keys pressed in b leave a's dialog alone.
        live.pressed("b");
        assert_eq!(live.dialogs(|_| true).len(), 1);
    }

    #[test]
    fn a_read_from_before_keys_were_pressed_is_dropped() {
        let mut live = Live::default();
        live.asked("s1".into());
        let started = live.start_look("s1", true, false).unwrap();
        live.pressed("s1");
        live.read("s1".into(), Some(permission()), started, false);
        assert!(live.dialogs(|_| true).is_empty());
        // Keys pressed now: the same.
        let started = live.start_look("s1", true, false).unwrap();
        live.read("s1".into(), Some(permission()), started, true);
        assert!(live.dialogs(|_| true).is_empty());
        // Out of reach: what was read goes, to be read again.
        let started = live.start_look("s1", true, false).unwrap();
        live.read("s1".into(), Some(permission()), started, false);
        assert_eq!(live.pick("s1", 1, None, false, false), Pick::Forget);
        assert!(live.dialogs(|_| true).is_empty());
    }
}
