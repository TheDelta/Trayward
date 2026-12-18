//! Notifications over `org.freedesktop.Notifications`, which every Linux desktop has. A
//! sound goes with one as a name from the desktop's sound theme (the freedesktop sound
//! naming), which the desktop plays; when the core's rules say no sound, it's asked for
//! none.

use dbus::Message;
use dbus::arg::{PropMap, Variant};
use dbus::blocking::LocalConnection;
use dbus::channel::Sender;
use trayward_core::sounds::Kind;

/// The installed desktop file's name: the desktop groups the notifications under it.
const DESKTOP_ENTRY: &str = "io.github.thedelta.Trayward";

/// What a notification sounds like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    /// As the desktop does it for any notification (a limit warning).
    Desktop,
    /// This kind's sound from the sound theme.
    Play(Kind),
    /// None: sounds are off, or another notification of the moment had it.
    Silent,
}

/// The sound theme's name for a kind.
fn theme_name(kind: Kind) -> &'static str {
    match kind {
        Kind::NeedsYou => "message-new-instant",
        Kind::Done => "complete",
        Kind::Cache => "dialog-warning",
    }
}

/// The notification's hints: its desktop entry and its sound.
fn hints(sound: Sound) -> PropMap {
    let mut hints = PropMap::new();
    hints.insert("desktop-entry".into(), Variant(Box::new(DESKTOP_ENTRY.to_string())));
    match sound {
        Sound::Desktop => {}
        Sound::Play(kind) => {
            hints.insert("sound-name".into(), Variant(Box::new(theme_name(kind).to_string())));
        }
        Sound::Silent => {
            hints.insert("suppress-sound".into(), Variant(Box::new(true)));
        }
    }
    hints
}

/// Shows a notification. Sent without waiting for the desktop's answer: the loop that
/// sends it also answers the tray.
pub fn show(conn: &LocalConnection, summary: &str, body: &str, sound: Sound) {
    let call = Message::new_method_call(
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
        "Notify",
    );
    let Ok(call) = call else { return };
    let clean = crate::tray::clean;
    let mut call = call
        .append3("Trayward", 0u32, "")
        .append3(clean(summary), clean(body), Vec::<String>::new())
        // The desktop's own time.
        .append2(hints(sound), -1i32);
    call.set_no_reply(true);
    let _ = conn.send(call);
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbus::arg::RefArg;

    #[test]
    fn a_sound_is_a_name_from_the_theme_or_none() {
        let text = |h: &PropMap, key: &str| h.get(key).and_then(|v| v.0.as_str().map(str::to_string));
        let played = hints(Sound::Play(Kind::NeedsYou));
        assert_eq!(text(&played, "sound-name").as_deref(), Some("message-new-instant"));
        assert_eq!(text(&played, "desktop-entry").as_deref(), Some(DESKTOP_ENTRY));
        assert_eq!(text(&hints(Sound::Play(Kind::Done)), "sound-name").as_deref(), Some("complete"));
        let silent = hints(Sound::Silent);
        assert_eq!(silent.get("suppress-sound").and_then(|v| v.0.as_i64()), Some(1));
        assert!(!silent.contains_key("sound-name"));
        assert_eq!(hints(Sound::Desktop).len(), 1);
    }
}
