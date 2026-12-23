//! Notifications over `org.freedesktop.Notifications`, which every Linux desktop has. A
//! sound goes with one as a name from the desktop's sound theme (the freedesktop sound
//! naming), which the desktop plays; when the core's rules say no sound, it's asked for
//! none.

use dbus::Message;
use dbus::arg::{PropMap, Variant};
use dbus::blocking::{Connection, LocalConnection};
use dbus::channel::Sender;
use dbus::message::MatchRule;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};
use trayward_core::sounds::Kind;

const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
/// How long a clickable notification is waited on: the desktop may keep it that long.
const CLICK_WAIT: Duration = Duration::from_secs(3600);

/// The installed desktop file's name: the desktop groups the notifications under it.
const DESKTOP_ENTRY: &str = "io.github.thedelta.Trayward";

/// Whether the desktop reads a notification's body as markup (its `body-markup` capability):
/// not asked yet, yes or no.
static MARKUP: AtomicU8 = AtomicU8::new(NOT_ASKED);
const NOT_ASKED: u8 = 0;
const READS_MARKUP: u8 = 1;
const PLAIN: u8 = 2;

/// Asks the desktop, once and on a thread of its own, whether it reads a body as markup (GNOME
/// Shell and KDE Plasma do): what a session or a merge request is called goes into bodies, and as
/// markup a `<` would cut it off, and a tag in it could become a link the desktop opens.
pub fn learn_markup() {
    std::thread::spawn(|| {
        if let Some(markup) = Connection::new_session().ok().and_then(|conn| reads_markup(&conn)) {
            MARKUP.store(if markup { READS_MARKUP } else { PLAIN }, Ordering::Relaxed);
        }
    });
}

/// Whether the desktop on `conn` reads a body as markup; `None` if it didn't say.
fn reads_markup(conn: &Connection) -> Option<bool> {
    let desktop = conn.with_proxy(NOTIFICATIONS, NOTIFICATIONS_PATH, Duration::from_secs(5));
    let (capabilities,): (Vec<String>,) = desktop.method_call(NOTIFICATIONS, "GetCapabilities", ()).ok()?;
    Some(capabilities.iter().any(|c| c == "body-markup"))
}

/// A body as it's sent: escaped for a desktop that reads markup, and while that isn't known yet
/// (one that doesn't would show `&lt;` for `<` until it said so: the safe side).
fn body(text: &str) -> String {
    body_for(text, MARKUP.load(Ordering::Relaxed) != PLAIN)
}

/// [`body`] for a desktop that reads markup or not.
fn body_for(text: &str, markup: bool) -> String {
    let text = crate::tray::clean(text);
    if markup { escape(&text) } else { text }
}

/// `text` as markup that shows it as it is: `&`, `<` and `>` as entities (the notification
/// specification's markup and KDE's rich text read these).
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// What a notification sounds like.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sound {
    /// As the desktop does it for any notification (a limit warning).
    Desktop,
    /// This kind's sound from the sound theme.
    Play(Kind),
    /// This file.
    File(PathBuf),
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
        Sound::File(path) => {
            hints.insert("sound-file".into(), Variant(Box::new(path.to_string_lossy().into_owned())));
        }
        Sound::Silent => {
            hints.insert("suppress-sound".into(), Variant(Box::new(true)));
        }
    }
    hints
}

/// The desktop's `Notify` call: Trayward's, a new one (no id to replace), no icon; the summary
/// plain text for every desktop, the body as the desktop reads it ([`body`]); `actions` as pairs
/// of a key and its label; shown for the desktop's own time.
fn notify_call(summary: &str, body: &str, actions: Vec<String>, sound: Sound) -> Option<Message> {
    let call = Message::new_method_call(NOTIFICATIONS, NOTIFICATIONS_PATH, NOTIFICATIONS, "Notify").ok()?;
    let text = (crate::tray::clean(summary), self::body(body), actions);
    Some(call.append3("Trayward", 0u32, "").append3(text.0, text.1, text.2).append2(hints(sound), -1i32))
}

/// Shows a notification. Sent without waiting for the desktop's answer: the loop that
/// sends it also answers the tray.
pub fn show(conn: &LocalConnection, summary: &str, body: &str, sound: Sound) {
    let Some(mut call) = notify_call(summary, body, Vec::new(), sound) else { return };
    call.set_no_reply(true);
    let _ = conn.send(call);
}

/// Shows a notification from a program without a loop of its own (the settings window, to try a
/// sound), on a thread.
pub fn show_once(summary: String, body: String, sound: Sound) {
    std::thread::spawn(move || {
        let (Ok(conn), Some(call)) = (Connection::new_session(), notify_call(&summary, &body, Vec::new(), sound))
        else {
            return;
        };
        // Waited for: the connection ends with this thread, and an unsent call with it.
        let _ = conn.channel().send_with_reply_and_block(call, Duration::from_secs(5));
    });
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
    let actions = vec!["default".to_string(), crate::i18n::t("Open").to_string()];
    let Some(call) = notify_call(summary, body, actions, sound) else { return };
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
    fn a_body_shows_as_it_is_where_the_desktop_reads_markup() {
        // A prompt, a merge request's title: shown whole, no tag of theirs taken as markup.
        let title = "fix Vec<String> & <a href=\"file:///etc\">this</a>\0";
        assert_eq!(body_for(title, true), "fix Vec&lt;String&gt; &amp; &lt;a href=\"file:///etc\"&gt;this&lt;/a&gt;");
        assert_eq!(body_for(title, false), "fix Vec<String> & <a href=\"file:///etc\">this</a>");
        assert_eq!(escape("a < b && c > d"), "a &lt; b &amp;&amp; c &gt; d");
        assert_eq!(escape("plain"), "plain");
    }

    #[test]
    fn learns_whether_the_desktop_reads_markup() {
        use crate::test_bus::Bus;
        let Some(bus) = Bus::start() else { return };
        let conn = bus.connection();
        // No desktop: nothing learnt.
        assert_eq!(reads_markup(&conn), None);
        for (capabilities, markup) in [(vec!["body", "body-markup", "actions"], true), (vec!["body", "actions"], false)]
        {
            let caps: Vec<String> = capabilities.into_iter().map(str::to_string).collect();
            let desktop = bus.serve(NOTIFICATIONS, move |msg, _| match msg.member().as_deref() {
                Some("GetCapabilities") => Some(msg.method_return().append1(caps.clone())),
                _ => None,
            });
            assert_eq!(reads_markup(&conn), Some(markup));
            drop(desktop);
            std::thread::sleep(Duration::from_millis(100));
        }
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
