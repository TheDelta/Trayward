//! Notifications over `org.freedesktop.Notifications`, which every Linux desktop has. A
//! sound goes with one as a name from the desktop's sound theme (the freedesktop sound
//! naming), which the desktop plays; when the core's rules say no sound, it's asked for
//! none.

use dbus::Message;
use dbus::arg::{PropMap, Variant};
use dbus::blocking::{Connection, LocalConnection};
use dbus::channel::Sender;
use dbus::message::MatchRule;
use std::time::{Duration, Instant};
use trayward_core::sounds::Kind;

const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
/// How long a clickable notification is waited on: the desktop may keep it that long.
const CLICK_WAIT: Duration = Duration::from_secs(3600);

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

/// Shows a notification that calls `open` with `link` when it's clicked (its default action), as
/// a request's on Windows. The desktop says so only to the connection that asked: a connection of
/// its own, on a thread that waits until the notification is closed (an hour at most).
pub fn show_link(
    summary: String,
    body: String,
    sound: Sound,
    link: String,
    open: impl FnOnce(String) + Send + 'static,
) {
    std::thread::spawn(move || {
        let Ok(conn) = Connection::new_session() else { return };
        let clean = crate::tray::clean;
        let actions = vec!["default".to_string(), crate::i18n::t("Open").to_string()];
        let proxy = conn.with_proxy(NOTIFICATIONS, NOTIFICATIONS_PATH, Duration::from_secs(5));
        let args = ("Trayward", 0u32, "", clean(&summary), clean(&body), actions, hints(sound), -1i32);
        let Ok((id,)): Result<(u32,), _> = proxy.method_call(NOTIFICATIONS, "Notify", args) else { return };
        for member in ["ActionInvoked", "NotificationClosed"] {
            let mut rule = MatchRule::new_signal(NOTIFICATIONS, member);
            rule.path = Some(NOTIFICATIONS_PATH.into());
            if conn.add_match_no_cb(&rule.match_str()).is_err() {
                return;
            }
        }
        let until = Instant::now() + CLICK_WAIT;
        while Instant::now() < until {
            if conn.channel().read_write(Some(Duration::from_secs(5))).is_err() {
                return;
            }
            while let Some(msg) = conn.channel().pop_message() {
                match clicked(&msg, id) {
                    Some(true) => return open(link),
                    Some(false) => return,
                    None => {}
                }
            }
        }
    });
}

/// What `msg` says of notification `id`: clicked (its default action), closed, or nothing.
fn clicked(msg: &Message, id: u32) -> Option<bool> {
    if msg.interface().as_deref() != Some(NOTIFICATIONS) {
        return None;
    }
    match msg.member().as_deref() {
        Some("ActionInvoked") => match msg.read2::<u32, &str>() {
            Ok((of, action)) if of == id => Some(action == "default"),
            _ => None,
        },
        Some("NotificationClosed") => msg.read1::<u32>().ok().filter(|of| *of == id).map(|_| false),
        _ => None,
    }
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
    #[test]
    fn a_click_is_its_default_action_on_it() {
        let signal = |member: &str| Message::new_signal(NOTIFICATIONS_PATH, NOTIFICATIONS, member).unwrap();
        assert_eq!(clicked(&signal("ActionInvoked").append2(7u32, "default"), 7), Some(true));
        assert_eq!(clicked(&signal("ActionInvoked").append2(7u32, "other"), 7), Some(false));
        assert_eq!(clicked(&signal("ActionInvoked").append2(8u32, "default"), 7), None);
        assert_eq!(clicked(&signal("NotificationClosed").append2(7u32, 2u32), 7), Some(false));
        assert_eq!(clicked(&signal("NotificationClosed").append2(8u32, 2u32), 7), None);
        assert_eq!(clicked(&signal("ActivationToken").append2(7u32, "x"), 7), None);
        assert_eq!(clicked(&signal("ActionInvoked"), 7), None);
    }
}
