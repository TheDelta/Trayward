//! The live view's dialog on the tray's side: while a live view (`trayward-gtk live <id>`) is
//! open, it asks the tray every second (`App1.Look`); while its session waits for the user in
//! tmux, the tray reads the dialog there (again every few seconds, the core's rules in
//! `trayward_core::terminal::live`) and tells the window what it asks and which options it may
//! pick (`App1.State`). A pick (`App1.Answer`) presses its key, if the dialog is still the one
//! read. The user is at the PC: no waiting for the keyboard to rest.

use std::time::{Duration, Instant};
use trayward_core::os;
use trayward_core::terminal::live::{Dialogs, Pick};
use trayward_core::web::screen::Dialog;

/// A live view that hasn't asked for this long is closed.
const ASKED_WITHIN: Duration = Duration::from_secs(3);

/// What the tray keeps of the live view's dialog: which window asked, and the core's
/// [`Dialogs`].
#[derive(Default)]
pub struct Live {
    /// The session whose live view asked last, and when.
    asked: Option<(String, Instant)>,
    dialogs: Dialogs,
}

impl Live {
    /// The live view of session `id` asked.
    pub fn asked(&mut self, id: String) {
        self.asked = Some((id, Instant::now()));
    }

    /// The session whose live view is open, if one asked lately.
    pub fn following(&self) -> Option<&str> {
        self.asked.as_ref().filter(|(_, at)| at.elapsed() < ASKED_WITHIN).map(|(id, _)| id.as_str())
    }

    /// Whether session `id`'s dialog is to be read now ([`Dialogs::start_look`]).
    pub fn start_look(&mut self, id: &str, waits: bool, pressing: bool) -> Option<u64> {
        self.dialogs.start_look(id, waits, pressing, os::now_ms())
    }

    /// The dialog read in session `id` ([`Dialogs::read`]).
    pub fn read(&mut self, id: String, dialog: Option<Dialog>, started: u64, pressing: bool) {
        self.dialogs.read(id, dialog, started, pressing, os::now_ms());
    }

    /// Keys were pressed in session `id`: what was read there may be gone.
    pub fn pressed(&mut self, id: &str) {
        self.dialogs.pressed(id);
    }

    /// What a pick of option `number` in session `id`'s live view does ([`Dialogs::pick`]).
    pub fn pick(&mut self, id: &str, number: u32, reachable: bool, pressing: bool) -> Pick {
        self.dialogs.pick(id, number, reachable, pressing)
    }

    /// What the window shows of the followed session's dialog (it `waits` for the user or
    /// not): `{"id", "text": [...], "options": [[number, label], ...]}`, or null.
    pub fn json(&self, waits: bool) -> serde_json::Value {
        let Some(id) = self.following() else { return serde_json::Value::Null };
        let (text, options) = self.dialogs.choices(id, waits);
        if options.is_empty() {
            return serde_json::Value::Null;
        }
        serde_json::json!({ "id": id, "text": text, "options": options })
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
        // No window asked: nothing to show.
        assert!(live.json(true).is_null());
        live.asked("s1".into());
        assert_eq!(live.following(), Some("s1"));
        // It doesn't wait: nothing is read.
        assert_eq!(live.start_look("s1", false, false), None);
        let started = live.start_look("s1", true, false).unwrap();
        // One read at a time.
        assert_eq!(live.start_look("s1", true, false), None);
        live.read("s1".into(), Some(permission()), started, false);
        let shown = live.json(true);
        assert_eq!(shown["id"], "s1");
        assert_eq!(shown["options"], serde_json::json!([[1, "Yes"], [3, "No"]]), "nothing that lasts");
        // Not again right away.
        assert_eq!(live.start_look("s1", true, false), None);
        // A pick of an option it doesn't offer shows what was read; one it does presses.
        assert_eq!(live.pick("s1", 2, true, false), Pick::Show);
        let Pick::Press(answer) = live.pick("s1", 3, true, false) else { panic!("pressed") };
        assert_eq!(answer.label, "No");
        assert!(live.json(true).is_null(), "what was read goes with the answer");
    }

    #[test]
    fn a_read_from_before_keys_were_pressed_is_dropped() {
        let mut live = Live::default();
        live.asked("s1".into());
        let started = live.start_look("s1", true, false).unwrap();
        live.pressed("s1");
        live.read("s1".into(), Some(permission()), started, false);
        assert!(live.json(true).is_null());
        // Keys pressed now: the same.
        let started = live.start_look("s1", true, false).unwrap();
        live.read("s1".into(), Some(permission()), started, true);
        assert!(live.json(true).is_null());
        // Out of reach: what was read goes, to be read again.
        let started = live.start_look("s1", true, false).unwrap();
        live.read("s1".into(), Some(permission()), started, false);
        assert_eq!(live.pick("s1", 1, false, false), Pick::Forget);
        assert!(live.json(true).is_null());
    }
}
