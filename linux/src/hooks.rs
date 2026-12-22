//! Claude Code's hooks on Linux: the hook mode (`trayward trayward-hook`, which Claude Code
//! runs for each event, `trayward_core::hook`) hands its message to the running app over a
//! Unix socket in the user's runtime folder (`$XDG_RUNTIME_DIR/trayward/hook.sock`), where
//! the Windows app takes a `WM_COPYDATA`.
//!
//! Only the user can reach that folder (the system makes it theirs alone, 0700), and both
//! ends check the other: the app takes messages only from the user's own processes, and the
//! hook sends only to a Trayward that runs from its own program, so no other program
//! listening there is handed the sessions' folders and prompts.

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;
use trayward_core::hook::{self, HookMessage};
use trayward_core::{os, tracking};

/// How Claude Code's hooks (in its folder `config_dir`) stand for this app's tray program: on,
/// off, or naming another program (moved since they were added).
pub fn state(config_dir: &Path) -> tracking::State {
    crate::program::tray().map_or(tracking::State::Off, |tray| tracking::current_for(config_dir, &tray))
}

/// How long either end waits for the other.
const WAIT: Duration = Duration::from_secs(2);

/// The socket in `runtime` (the value of `$XDG_RUNTIME_DIR`): none without one, or with one
/// that isn't a whole path.
fn socket_in(runtime: Option<&OsStr>) -> Option<PathBuf> {
    let dir = Path::new(runtime?);
    dir.is_absolute().then(|| dir.join("trayward").join("hook.sock"))
}

/// This login's socket.
pub fn socket() -> Option<PathBuf> {
    socket_in(std::env::var_os("XDG_RUNTIME_DIR").as_deref())
}

/// The process at the other end of `stream`: its id and its user's.
fn peer(stream: &UnixStream) -> Option<(u32, u32)> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt writes at most `len` bytes into `cred`, a ucred of that size that
    // lives through the call; the descriptor is the stream's own, open while it's borrowed.
    let r = unsafe {
        libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &mut len)
    };
    let whole = len as usize == std::mem::size_of::<libc::ucred>();
    (r == 0 && whole).then(|| (u32::try_from(cred.pid).unwrap_or(0), cred.uid))
}

/// This process's user.
fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and can't fail.
    unsafe { libc::getuid() }
}

/// Hands a hook's message to the running app (hook mode, see `trayward_core::hook::run`);
/// nothing when it isn't running.
pub fn send(bytes: &[u8]) {
    if let Some(path) = socket() {
        send_to(&path, bytes);
    }
}

fn send_to(path: &Path, bytes: &[u8]) {
    let Ok(mut stream) = UnixStream::connect(path) else { return };
    // The app must be this program (it runs from the exe the hooks name), and the user's.
    // When the listener's program can't be read, nothing is sent: what a hook carries (a
    // session's folder, its prompt) goes to Trayward or nowhere.
    let Some((pid, user)) = peer(&stream) else { return };
    if user != uid() {
        return;
    }
    let ours = os::process_image(std::process::id());
    if ours.is_none() || os::process_image(pid) != ours {
        return;
    }
    let _ = stream.set_write_timeout(Some(WAIT));
    let _ = stream.write_all(bytes);
}

/// The listening socket; dropping it removes the socket's file.
pub struct Listener {
    path: PathBuf,
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Listens on this login's socket and gives each message that comes to `take`, on a thread
/// of its own.
pub fn listen(take: impl Fn(HookMessage) + Send + 'static) -> Result<Listener, String> {
    let path =
        socket().ok_or_else(|| crate::i18n::t("The login's runtime folder (XDG_RUNTIME_DIR) isn't set").to_string())?;
    listen_at(path, take)
}

fn listen_at(path: PathBuf, take: impl Fn(HookMessage) + Send + 'static) -> Result<Listener, String> {
    let dir = path.parent().ok_or_else(|| crate::i18n::t("The hooks' socket has no folder").to_string())?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| e.to_string())?;
    // Left by a Trayward that didn't end cleanly: only one runs (its name on the bus).
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).map_err(|e| e.to_string())?;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    let ours = Listener { path };
    let me = uid();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if let Some(m) = receive(stream, me) {
                take(m);
            }
        }
    });
    Ok(ours)
}

/// The message on `stream`, if it's from user `me` and one.
fn receive(stream: UnixStream, me: u32) -> Option<HookMessage> {
    if peer(&stream)?.1 != me {
        return None;
    }
    stream.set_read_timeout(Some(WAIT)).ok()?;
    let mut bytes = Vec::new();
    // One more than is taken, to tell a message that's too long.
    stream.take(hook::MAX_MESSAGE as u64 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > hook::MAX_MESSAGE {
        return None;
    }
    serde_json::from_slice::<HookMessage>(&bytes).ok().filter(|m| hook::valid_session_id(&m.session_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn the_socket_is_in_the_runtime_folder() {
        let s = socket_in(Some(OsStr::new("/run/user/1000")));
        assert_eq!(s, Some(PathBuf::from("/run/user/1000/trayward/hook.sock")));
        assert_eq!(socket_in(None), None);
        assert_eq!(socket_in(Some(OsStr::new("run/user"))), None);
        assert_eq!(socket_in(Some(OsStr::new(""))), None);
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trayward-hooks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_hooks_stand_as_they_name_this_program() {
        let dir = folder("state");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(state(&dir), tracking::State::Off);
        let me = crate::program::tray().unwrap();
        tracking::set_for(&dir, true, &me).unwrap();
        assert_eq!(state(&dir), tracking::State::On);
        // Added for a program somewhere else: to be updated.
        tracking::set_for(&dir, true, "/opt/elsewhere/trayward").unwrap();
        assert_eq!(state(&dir), tracking::State::Outdated);
        tracking::set_for(&dir, false, &me).unwrap();
        assert_eq!(state(&dir), tracking::State::Off);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hook_reaches_the_app_and_nothing_else_does() {
        let dir = folder("reach");
        let path = dir.join("trayward").join("hook.sock");
        let (sent, got) = channel();
        let listener = listen_at(path.clone(), move |m| {
            let _ = sent.send(m);
        })
        .unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir.join("trayward")), 0o700);
        assert_eq!(mode(&path), 0o600);

        let m = HookMessage { event: "Stop".into(), session_id: "abc-1".into(), ..HookMessage::default() };
        send_to(&path, &serde_json::to_vec(&m).unwrap());
        assert_eq!(got.recv_timeout(Duration::from_secs(5)).unwrap(), m);

        // Not JSON, an id that could be a path, too long: dropped, the next one still comes.
        send_to(&path, b"not json");
        let bad = HookMessage { session_id: "../x".into(), ..m.clone() };
        send_to(&path, &serde_json::to_vec(&bad).unwrap());
        send_to(&path, &vec![b' '; hook::MAX_MESSAGE + 1]);
        let next = HookMessage { event: "SessionEnd".into(), ..m };
        send_to(&path, &serde_json::to_vec(&next).unwrap());
        assert_eq!(got.recv_timeout(Duration::from_secs(5)).unwrap(), next);
        assert!(got.try_recv().is_err());

        // Gone with the listener: a hook then sends nothing, and waits for nothing.
        drop(listener);
        assert!(!path.exists());
        send_to(&path, b"{}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_socket_left_behind_is_replaced() {
        let dir = folder("stale");
        let path = dir.join("hook.sock");
        std::fs::create_dir_all(&dir).unwrap();
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        let listener = listen_at(path.clone(), |_| {});
        assert!(listener.is_ok());
        drop(listener);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
