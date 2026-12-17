//! Ending on a signal as on Quit: SIGTERM (the desktop logging out, `kill`), SIGINT
//! (Ctrl+C in a terminal) and SIGHUP set a flag the loop checks, so the state is saved
//! before the app ends.

use std::sync::atomic::{AtomicBool, Ordering};

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

/// From now on, those signals ask the app to end instead of ending it at once.
pub fn watch() {
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: the handler only stores into an atomic, which is safe in a signal
        // handler; `action` is our own, zeroed (valid for the C struct) and filled in
        // before sigaction reads it.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }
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
        watch();
        assert!(!stopping());
        // SAFETY: sends ourselves SIGHUP, which the handler above now takes.
        unsafe { libc::raise(libc::SIGHUP) };
        assert!(stopping());
    }
}
