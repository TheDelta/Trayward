//! How long nobody has used the PC (keyboard, mouse), for away mode and before keys go into a
//! session for a phone: GNOME's own idle monitor (Mutter's), else the screensaver interface KDE
//! Plasma and Xfce answer. When neither does, it isn't known: away mode doesn't count the user
//! as away, and no keys go. Asked on a thread of its own (the tray's loop never waits for the
//! desktop): [`Watch`]; for keys, on the job's thread, at each check ([`Pc`]).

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
                    let read = conn.as_ref().and_then(idle).map(|d| (d.as_secs(), Instant::now()));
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

/// The PC as the desktop says, for the checks before each key (`trayward_core::terminal`): a
/// connection of its own, on the job's thread.
pub struct Pc(Option<Connection>);

impl Default for Pc {
    fn default() -> Pc {
        Pc(Connection::new_session().ok())
    }
}

impl trayward_core::terminal::Pc for Pc {
    fn idle(&self) -> Option<Duration> {
        self.0.as_ref().and_then(idle)
    }
}

/// The time since the last input, if the desktop says.
fn idle(conn: &Connection) -> Option<Duration> {
    let mutter = conn.with_proxy("org.gnome.Mutter.IdleMonitor", "/org/gnome/Mutter/IdleMonitor/Core", CALL);
    let gnome: Result<(u64,), _> = mutter.method_call("org.gnome.Mutter.IdleMonitor", "GetIdletime", ());
    if let Ok((ms,)) = gnome {
        return Some(Duration::from_millis(ms));
    }
    let saver = conn.with_proxy("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver", CALL);
    let other: Result<(u32,), _> = saver.method_call("org.freedesktop.ScreenSaver", "GetSessionIdleTime", ());
    other.ok().map(|(n,)| screensaver_idle(n, &std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()))
}

/// The screensaver interface's idle time: KDE Plasma answers in milliseconds (KIdleTime's), the
/// others in seconds as the interface was meant.
fn screensaver_idle(n: u32, desktop: &str) -> Duration {
    if desktop.split(':').any(|d| d.eq_ignore_ascii_case("KDE")) {
        Duration::from_millis(u64::from(n))
    } else {
        Duration::from_secs(u64::from(n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_nothing_until_asked_and_forgets_when_switched_off() {
        let watch = Watch::spawn();
        assert_eq!(watch.secs(), None, "not asked yet");
        // What was read, a little while ago: that plus the time since.
        store(&watch.last, Some((30, Instant::now() - Duration::from_secs(5))));
        assert!(watch.secs().is_some_and(|s| (35..=36).contains(&s)), "{:?}", watch.secs());
        watch.set(false);
        assert_eq!(watch.secs(), None, "off forgets it at once");
    }

    #[test]
    fn kde_answers_in_milliseconds() {
        let secs = Duration::from_secs;
        assert_eq!(screensaver_idle(90_000, "KDE"), secs(90));
        assert_eq!(screensaver_idle(90, "XFCE"), secs(90));
        assert_eq!(screensaver_idle(90, ""), secs(90));
    }

    #[test]
    fn asks_gnome_else_the_screensaver_else_nobody() {
        use crate::test_bus::Bus;
        let Some(bus) = Bus::start() else { return };
        assert_eq!(idle(&bus.connection()), None, "nobody answers: not known");
        let saver = bus.serve("org.freedesktop.ScreenSaver", |msg, _| Some(msg.method_return().append1(4u32)));
        let said = idle(&bus.connection()).unwrap();
        assert!(said == Duration::from_secs(4) || said == Duration::from_millis(4), "{said:?}");
        drop(saver);
        let _mutter = bus.serve("org.gnome.Mutter.IdleMonitor", |msg, _| Some(msg.method_return().append1(1500u64)));
        assert_eq!(idle(&bus.connection()), Some(Duration::from_millis(1500)));
        let pc = Pc(Some(bus.connection()));
        assert_eq!(trayward_core::terminal::Pc::idle(&pc), Some(Duration::from_millis(1500)));
        assert_eq!(trayward_core::terminal::Pc::idle(&Pc(None)), None);
    }
}
