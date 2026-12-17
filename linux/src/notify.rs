//! Notifications over `org.freedesktop.Notifications`, which every Linux desktop has.

use dbus::Message;
use dbus::arg::{PropMap, Variant};
use dbus::blocking::LocalConnection;
use dbus::channel::Sender;

/// Shows a notification. Sent without waiting for the desktop's answer: the loop that
/// sends it also answers the tray.
pub fn show(conn: &LocalConnection, summary: &str, body: &str) {
    let call = Message::new_method_call(
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
        "Notify",
    );
    let Ok(call) = call else { return };
    // The desktop entry lets the desktop group them under Trayward.
    let mut hints = PropMap::new();
    hints.insert("desktop-entry".into(), Variant(Box::new("trayward".to_string())));
    let clean = crate::tray::clean;
    let mut call = call
        .append3("Trayward", 0u32, "")
        .append3(clean(summary), clean(body), Vec::<String>::new())
        // The desktop's own time.
        .append2(hints, -1i32);
    call.set_no_reply(true);
    let _ = conn.send(call);
}
