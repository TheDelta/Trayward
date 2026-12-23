//! Sounds for "a session needs you", "a session is done" and "a session's
//! cache runs out".
//!
//! The built-in sounds are the core's (`chimes.rs`); this plays them, and asks Windows whether
//! the user is busy.

use crate::settings::{SoundChoice, Volume};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_MEMORY, SND_NODEFAULT};
use windows::Win32::UI::Shell::{QUNS_ACCEPTS_NOTIFICATIONS, QUNS_APP, SHQueryUserNotificationState};
use windows::core::{HSTRING, PCWSTR};

/// What a sound announces, and when one plays: the core's.
pub use trayward_core::sounds::Kind;

/// Trayward's own sounds, by kind and number: the core's.
pub use trayward_core::chimes::{descriptions, names};

/// Rendered WAV data per kind, sound number and volume. Entries are never removed: Windows
/// plays them asynchronously straight from this memory.
type Cache = Mutex<HashMap<(Kind, u8, Volume), &'static [u8]>>;

fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn builtin(kind: Kind, n: u8, volume: Volume) -> &'static [u8] {
    let mut c = cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    c.entry((kind, n, volume))
        .or_insert_with(|| Box::leak(trayward_core::chimes::sound(kind, n, volume).into_boxed_slice()))
}

/// Whether sounds and bubbles should wait: the user is presenting, in a
/// full-screen app, or has Windows' "Do not disturb" on.
pub fn quiet() -> bool {
    // SAFETY: plain query.
    let busy = match unsafe { SHQueryUserNotificationState() } {
        Ok(state) => state != QUNS_ACCEPTS_NOTIFICATIONS && state != QUNS_APP,
        Err(_) => false,
    };
    busy || do_not_disturb()
}

/// Windows' "Do not disturb" (Focus assist on Windows 10): the active quiet
/// hours profile, 0 when off. There's no documented API for it; this reads the
/// notification state Windows publishes for the shell (WNF), as other apps do.
/// Unknown (the call fails): not quiet.
fn do_not_disturb() -> bool {
    quiet_hours_profile().is_some_and(|p| p != 0)
}

/// The active quiet hours profile: 0 off, 1 priority only, 2 alarms only.
fn quiet_hours_profile() -> Option<u32> {
    windows::core::link!("ntdll.dll" "system" fn NtQueryWnfStateData(
        state_name: *const u64,
        type_id: *const core::ffi::c_void,
        explicit_scope: *const core::ffi::c_void,
        change_stamp: *mut u32,
        buffer: *mut core::ffi::c_void,
        buffer_size: *mut u32
    ) -> i32);
    const WNF_SHEL_QUIETHOURS_ACTIVE_PROFILE_CHANGED: u64 = 0x0D83_063E_A3BF_1C75;
    let (mut stamp, mut profile, mut size) = (0u32, 0u32, 4u32);
    // SAFETY: the buffer is a u32 of the size passed; the other pointers are
    // optional and null.
    let status = unsafe {
        NtQueryWnfStateData(
            &WNF_SHEL_QUIETHOURS_ACTIVE_PROFILE_CHANGED,
            std::ptr::null(),
            std::ptr::null(),
            &mut stamp,
            (&mut profile as *mut u32).cast(),
            &mut size,
        )
    };
    (status >= 0 && size >= 4).then_some(profile)
}

/// Plays `choice` for `kind`. `preview` plays even when the user is busy.
pub fn play(kind: Kind, choice: &SoundChoice, volume: Volume, preview: bool) {
    if !preview && quiet() {
        return;
    }
    // SAFETY: the WAV memory is 'static; file names are NUL-terminated by HSTRING.
    unsafe {
        let _ = match choice {
            SoundChoice::Off => return,
            SoundChoice::Builtin(n) => {
                let data = builtin(kind, *n, volume);
                PlaySoundW(PCWSTR(data.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT)
            }
            SoundChoice::File(path) => {
                // On a thread: the file is opened and read before the call
                // returns, and it may be on a slow drive.
                let path = HSTRING::from(path.as_str());
                std::thread::spawn(move || {
                    let _ = PlaySoundW(&path, None, SND_FILENAME | SND_ASYNC | SND_NODEFAULT);
                });
                return;
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows 11 publishes the state (Windows Server may not: CI skips it).
    #[test]
    #[ignore]
    fn reads_do_not_disturb() {
        assert!(quiet_hours_profile().is_some());
    }

    /// Each sound is rendered once and kept: Windows plays it from that memory.
    #[test]
    fn keeps_each_rendered_sound() {
        let a = builtin(Kind::NeedsYou, 2, Volume::Quiet);
        assert_eq!(a.get(..4), Some(&b"RIFF"[..]));
        assert!(std::ptr::eq(a, builtin(Kind::NeedsYou, 2, Volume::Quiet)));
        assert!(!std::ptr::eq(a, builtin(Kind::NeedsYou, 2, Volume::Loud)));
    }

    /// Whether to wait is asked of Windows (either answer is fine); off plays nothing.
    #[test]
    fn asks_whether_to_be_quiet() {
        let _ = quiet();
        let _ = do_not_disturb();
        play(Kind::Done, &SoundChoice::Off, Volume::Medium, true);
        play(Kind::Done, &SoundChoice::Off, Volume::Medium, false);
    }
}
