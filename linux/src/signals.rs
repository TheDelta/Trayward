//! Ending on a signal as on Quit: SIGTERM (the desktop logging out, `kill`), SIGINT
//! (Ctrl+C in a terminal) and SIGHUP set a flag the loop checks, so the state is saved
//! before the app ends.

use std::sync::atomic::{AtomicBool, Ordering};

static STOP: AtomicBool = AtomicBool::new(false);

const SIGNALS: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

/// From now on, those signals ask the app to end instead of ending it at once.
pub fn watch() {
    let _ = install();
}

/// Sets the handler for each of [`SIGNALS`], returning what each had before.
fn install() -> [libc::sigaction; 3] {
    SIGNALS.map(|signal| {
        // SAFETY: the handler only stores into an atomic, which is safe in a signal
        // handler; `action` and `old` are our own, zeroed (valid for the C struct), and
        // `action` is filled in before sigaction reads it.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            let mut old: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(signal, &action, &mut old);
            old
        }
    })
}

/// Whether one of the signals came.
pub fn stopping() -> bool {
    STOP.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signal_asks_the_app_to_end() {
        let old = install();
        assert!(!stopping());
        // SAFETY: sends ourselves SIGHUP, which the handler above now takes.
        unsafe { libc::raise(libc::SIGHUP) };
        assert!(stopping());
        // The test binary ends on Ctrl+C again.
        for (signal, old) in SIGNALS.iter().zip(old) {
            // SAFETY: `old` is what sigaction gave back for this signal.
            unsafe { libc::sigaction(*signal, &old, std::ptr::null_mut()) };
        }
    }
}
