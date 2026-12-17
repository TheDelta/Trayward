//! How long nobody has used the PC (keyboard, mouse), for away mode: GNOME's own idle
//! monitor (Mutter's), else the screensaver interface KDE Plasma and Xfce answer. When
//! neither does, it isn't known, and away mode doesn't count the user as away.

use dbus::blocking::LocalConnection;
use std::time::Duration;

/// How long the desktop may take to answer.
const CALL: Duration = Duration::from_millis(500);

/// Seconds since the last input, if the desktop says.
pub fn secs(conn: &LocalConnection) -> Option<u64> {
    let mutter = conn.with_proxy("org.gnome.Mutter.IdleMonitor", "/org/gnome/Mutter/IdleMonitor/Core", CALL);
    let gnome: Result<(u64,), _> = mutter.method_call("org.gnome.Mutter.IdleMonitor", "GetIdletime", ());
    if let Ok((ms,)) = gnome {
        return Some(ms / 1000);
    }
    let saver = conn.with_proxy("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver", CALL);
    let other: Result<(u32,), _> = saver.method_call("org.freedesktop.ScreenSaver", "GetSessionIdleTime", ());
    other.ok().map(|(n,)| screensaver_secs(n, &std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()))
}

/// The screensaver interface's idle time in seconds: KDE Plasma answers in milliseconds
/// (KIdleTime's), the others in seconds as the interface was meant.
fn screensaver_secs(n: u32, desktop: &str) -> u64 {
    if desktop.split(':').any(|d| d.eq_ignore_ascii_case("KDE")) { u64::from(n) / 1000 } else { u64::from(n) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kde_answers_in_milliseconds() {
        assert_eq!(screensaver_secs(90_000, "KDE"), 90);
        assert_eq!(screensaver_secs(90, "XFCE"), 90);
        assert_eq!(screensaver_secs(90, ""), 90);
    }
}
