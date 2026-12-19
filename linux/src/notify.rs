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
        if let Ok(conn) = Connection::new_session() {
            show_link_on(&conn, &summary, &body, sound, link, open);
        }
    });
}

/// [`show_link`] on `conn`: shows it and waits for its click or its end (an hour at most).
fn show_link_on(conn: &Connection, summary: &str, body: &str, sound: Sound, link: String, open: impl FnOnce(String)) {
    let clean = crate::tray::clean;
    let actions = vec!["default".to_string(), crate::i18n::t("Open").to_string()];
    let Ok(call) = Message::new_method_call(NOTIFICATIONS, NOTIFICATIONS_PATH, NOTIFICATIONS, "Notify") else { return };
    let call =
        call.append3("Trayward", 0u32, "").append3(clean(summary), clean(body), actions).append2(hints(sound), -1i32);
    let Ok(reply) = conn.channel().send_with_reply_and_block(call, Duration::from_secs(5)) else { return };
    // Only the desktop's word counts, as the connection that answered: another program on the bus
    // could send the same signals, to have a link opened.
    let (Ok(id), Some(desktop)) = (reply.read1::<u32>(), reply.sender().map(|s| s.to_string())) else { return };
    for member in ["ActionInvoked", "NotificationClosed"] {
        let mut rule = MatchRule::new_signal(NOTIFICATIONS, member);
        rule.path = Some(NOTIFICATIONS_PATH.into());
        rule.sender = Some(desktop.clone().into());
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
            match clicked(&msg, id, &desktop) {
                Some(true) => return open(link),
                Some(false) => return,
                None => {}
            }
        }
    }
}

/// What `msg` says of notification `id`: clicked (its default action), closed, or nothing; only
/// when the `desktop` sent it (the connection that showed it).
fn clicked(msg: &Message, id: u32, desktop: &str) -> Option<bool> {
    if msg.interface().as_deref() != Some(NOTIFICATIONS) || msg.sender().as_deref() != Some(desktop) {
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
        let signal = |member: &str| {
            let mut m = Message::new_signal(NOTIFICATIONS_PATH, NOTIFICATIONS, member).unwrap();
            m.set_sender(Some(":1.5".into()));
            m
        };
        let click = |m: Message| clicked(&m, 7, ":1.5");
        assert_eq!(click(signal("ActionInvoked").append2(7u32, "default")), Some(true));
        assert_eq!(click(signal("ActionInvoked").append2(7u32, "other")), Some(false));
        assert_eq!(click(signal("ActionInvoked").append2(8u32, "default")), None);
        assert_eq!(click(signal("NotificationClosed").append2(7u32, 2u32)), Some(false));
        assert_eq!(click(signal("NotificationClosed").append2(8u32, 2u32)), None);
        assert_eq!(click(signal("ActivationToken").append2(7u32, "x")), None);
        assert_eq!(click(signal("ActionInvoked")), None);
        // Said by another program than the desktop that showed it, or by nobody: nothing.
        let mut other = signal("ActionInvoked").append2(7u32, "default");
        other.set_sender(Some(":1.9".into()));
        assert_eq!(click(other), None);
        let mut nobody = signal("ActionInvoked").append2(7u32, "default");
        nobody.set_sender(None);
        assert_eq!(click(nobody), None);
    }

    #[test]
    fn asks_the_desktop_to_show_it() {
        use crate::test_bus::{Bus, notifications, wait};
        let Some(bus) = Bus::start() else { return };
        let (_desktop, calls) = notifications(&bus);
        let conn = bus.local();
        show(&conn, "a\0b", "body", Sound::Play(Kind::NeedsYou));
        conn.channel().flush();
        assert!(wait(|| !calls.lock().unwrap().is_empty()));
        let (member, args) = calls.lock().unwrap()[0].clone();
        assert_eq!(member, "Notify");
        assert!(args.contains("\"ab\"") && args.contains("\"body\"") && args.contains("message-new-instant"), "{args}");
    }

    #[test]
    fn a_clicked_notification_opens_its_link_and_a_closed_one_nothing() {
        use crate::test_bus::{Bus, wait};
        use std::sync::{Arc, Mutex};
        let Some(bus) = Bus::start() else { return };
        // The desktop: answers Notify with id 7, and sends a signal of its own when told (`Say`).
        let shown = Arc::new(Mutex::new(0));
        let count = shown.clone();
        let _desktop = bus.serve(NOTIFICATIONS, move |msg, conn| match msg.member().as_deref() {
            Some("Notify") => {
                *count.lock().unwrap() += 1;
                Some(msg.method_return().append1(7u32))
            }
            Some("Say") => {
                let (member, opens): (&str, bool) = msg.read2().unwrap();
                let m = Message::new_signal(NOTIFICATIONS_PATH, NOTIFICATIONS, member).unwrap();
                let m = if opens { m.append2(7u32, "default") } else { m.append2(7u32, 2u32) };
                let _ = conn.channel().send(m);
                Some(msg.method_return())
            }
            _ => None,
        });
        let other = bus.connection();
        for (signal, opens) in [("ActionInvoked", true), ("NotificationClosed", false)] {
            let opened = Arc::new(Mutex::new(None));
            let kept = opened.clone();
            let conn = bus.connection();
            let before = *shown.lock().unwrap();
            let waiting = std::thread::spawn(move || {
                let open = move |url| *kept.lock().unwrap() = Some(url);
                show_link_on(&conn, "!42 merged", "shop", Sound::Silent, "https://example.org/42".into(), open);
            });
            assert!(wait(|| *shown.lock().unwrap() > before));
            // Its matches are set right after the answer.
            std::thread::sleep(Duration::from_millis(100));
            // Another program saying it was clicked: not the desktop, nothing opens.
            let fake = Message::new_signal(NOTIFICATIONS_PATH, NOTIFICATIONS, "ActionInvoked").unwrap();
            other.channel().send(fake.append2(7u32, "default")).unwrap();
            other.channel().flush();
            std::thread::sleep(Duration::from_millis(100));
            assert!(!waiting.is_finished(), "a signal from another program is ignored");
            assert_eq!(*opened.lock().unwrap(), None);
            // The desktop's own.
            let desktop = other.with_proxy(NOTIFICATIONS, NOTIFICATIONS_PATH, Duration::from_secs(2));
            let _: () = desktop.method_call(NOTIFICATIONS, "Say", (signal, opens)).unwrap();
            assert!(wait(|| waiting.is_finished()), "{signal} ends the wait");
            let want = opens.then(|| "https://example.org/42".to_string());
            assert_eq!(*opened.lock().unwrap(), want);
        }
    }
}
