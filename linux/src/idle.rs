//! How long nobody has used the PC (keyboard, mouse), for away mode: GNOME's own idle
//! monitor (Mutter's), else the screensaver interface KDE Plasma and Xfce answer. When
//! neither does, it isn't known, and away mode doesn't count the user as away. Asked on a
//! thread of its own (the tray's loop never waits for the desktop): [`Watch`].

use dbus::blocking::Connection;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long the desktop may take to answer.
const CALL: Duration = Duration::from_millis(500);
/// How often it's asked while away mode is on: what it says is at most this old.
const EVERY: Duration = Duration::from_secs(2);

/// The idle time as last asked, kept up to date on a thread while switched on.
pub struct Watch {
    switch: Sender<bool>,
    last: Arc<Mutex<Option<(u64, Instant)>>>,
}

impl Watch {
    /// Starts the thread; it asks only while [`Watch::set`] says so.
    pub fn spawn() -> Watch {
        let (switch, switched) = mpsc::channel();
        let last = Arc::new(Mutex::new(None));
        let kept = last.clone();
        std::thread::spawn(move || {
            let (mut on, mut conn) = (false, None);
            loop {
                if on {
                    if conn.is_none() {
                        conn = Connection::new_session().ok();
                    }
                    let read = conn.as_ref().and_then(secs).map(|s| (s, Instant::now()));
                    store(&kept, read);
                }
                match switched.recv_timeout(EVERY) {
                    Ok(now) => {
                        on = now;
                        // Off forgets what it read: switched on again, it isn't known until asked.
                        if !on {
                            store(&kept, None);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Watch { switch, last }
    }

    /// Asks (away mode is on, at once) or not (and forgets the last answer).
    pub fn set(&self, on: bool) {
        if !on {
            store(&self.last, None);
        }
        let _ = self.switch.send(on);
    }

    /// Seconds since the last input, as last asked plus the time since: not known when the
    /// desktop didn't say, or not asked yet.
    pub fn secs(&self) -> Option<u64> {
        let last = self.last.lock().ok().and_then(|l| *l)?;
        Some(last.0 + last.1.elapsed().as_secs())
    }
}

fn store(last: &Mutex<Option<(u64, Instant)>>, read: Option<(u64, Instant)>) {
    if let Ok(mut l) = last.lock() {
        *l = read;
    }
}

/// Seconds since the last input, if the desktop says.
fn secs(conn: &Connection) -> Option<u64> {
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
