//! Notifications over `org.freedesktop.Notifications`, which every Linux desktop has.

use dbus::arg::PropMap;
use dbus::blocking::LocalConnection;
use std::time::Duration;

/// Shows a notification; its id, if the desktop took it.
pub fn show(conn: &LocalConnection, summary: &str, body: &str) -> Option<u32> {
    let proxy =
        conn.with_proxy("org.freedesktop.Notifications", "/org/freedesktop/Notifications", Duration::from_secs(2));
    let clean = |t: &str| t.replace('\0', "");
    // The desktop entry lets the desktop group them under Trayward.
    let mut hints = PropMap::new();
    hints.insert("desktop-entry".into(), dbus::arg::Variant(Box::new("trayward".to_string())));
    let args = (
        "Trayward",
        0u32,
        "",
        clean(summary),
        clean(body),
        Vec::<String>::new(),
        hints,
        // The desktop's own time.
        -1i32,
    );
    let (id,): (u32,) = proxy.method_call("org.freedesktop.Notifications", "Notify", args).ok()?;
    Some(id)
}
