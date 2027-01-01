//! What Trayward asks of the operating system: processes and their windows' titles, running other
//! programs, reading an SQLite database (`sqlite.rs`), local time, the display language, changes in a folder, HTTPS and TLS (as a client
//! and a server), certificates and keys, listening on a port, randomness and hashing. The logic in
//! this crate goes through here and never calls a system API itself, so
//! another system only needs its own module next to `windows`.
//!
//! - `windows/`: Windows (Win32, WinHTTP, SChannel). What the Windows app runs on.
//! - `linux/`: Linux (`/proc`, inotify, the system's OpenSSL for TLS and certificates, the
//!   Secret Service, the PC's addresses), for the Linux app; window titles, the one part it
//!   has no own version of, are `other.rs`'s.
//! - `other.rs`: plain fallbacks (UTC time, no process details, no HTTPS, TLS or
//!   certificates), so this crate builds on any other system (CI checks FreeBSD); Linux
//!   takes the one it has no own version of from here.
//!
//! What is the same everywhere (the clock, running a program, finding one on
//! PATH, the user's folders) is in this file.

use std::path::PathBuf;

#[cfg(windows)]
#[path = "windows/mod.rs"]
mod platform;

#[cfg(target_os = "linux")]
#[path = "linux/mod.rs"]
mod platform;

#[cfg(not(any(windows, target_os = "linux")))]
#[path = "other.rs"]
mod platform;

mod paths;
pub mod proc_stat;

/// A process on the way up from one to its parents ([`process_ancestors`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ancestor {
    pub pid: u32,
    /// Its name, as the system cuts it (`bash`, `screen`).
    pub name: String,
    /// The terminal it's on, when that's a pseudo terminal (`/dev/pts/3`).
    pub tty: Option<String>,
}

pub mod sqlite;
#[cfg(any(windows, target_os = "linux"))]
mod tls_server;

pub use paths::PathRules;
pub use platform::crypto::{random, sha256, verify};
use platform::current_path;
/// A system library loaded at run time (the Linux app's X11, from libX11 where it's there).
#[cfg(target_os = "linux")]
pub use platform::library;
/// The proxy the environment names (Linux only: WinHTTP finds the system's itself).
#[cfg(target_os = "linux")]
pub use platform::proxy;
pub use platform::{
    DirWatch, background_thread, cert, file_users, http, local_date, local_time, net, process_alive, process_ancestors,
    process_environ, process_image, process_start_time, process_started, process_table, secret, system,
    system_language_is_german, tls, trim_heap, utc_offset, window_titles,
};
#[cfg(windows)]
pub use platform::{ProcessTree, windows_of};

/// A process in [`process_table`].
pub struct ProcEntry {
    pub parent: u32,
    /// Its name: on Windows the executable's file name (`claude.exe`), on Linux the
    /// kernel's name for it, cut to 15 bytes (`claude`, `bash`), which a program can
    /// change and need not be its file's: compare it with a program's name only where that
    /// name is short enough.
    pub name: String,
}

/// One of the PC's own addresses, as its network adapters have it (see `net::addresses`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalAddress {
    pub ip: std::net::IpAddr,
    /// What the network it's on is to the system: private (home, work), a domain's, public.
    pub network: NetworkKind,
    /// An IPv6 address made up for privacy: it changes every day or so.
    pub temporary: bool,
    /// In use: not deprecated, not still being checked or found twice on the network.
    pub preferred: bool,
}

/// What a network is to the system (Windows asks when a network is new whether the PC
/// may be found there: private if so, public if not). Its firewall lets a program be
/// reached on private and domain networks only once the user allowed it there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkKind {
    Private,
    /// A company's network, where the PC signed in to the domain.
    Domain,
    Public,
    /// The system doesn't say (no network list, an adapter it doesn't know).
    Unknown,
}

/// The user's home folder: `%USERPROFILE%` on Windows, `$HOME` elsewhere. The agents
/// keep their files under it (`.claude`, `.codex`, `.copilot`).
pub fn home() -> Option<PathBuf> {
    std::env::var_os(system::HOME_VAR).filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// The folder Trayward keeps its own files in (its state, kept statistics, the user's
/// extensions): `%LOCALAPPDATA%\Trayward` on Windows; elsewhere `$XDG_DATA_HOME/trayward`,
/// which is `~/.local/share/trayward` unless set otherwise.
pub fn data_dir() -> Option<PathBuf> {
    data_dir_in(cfg!(windows), |name| std::env::var_os(name))
}

/// [`data_dir`] on Windows (`windows`) or elsewhere, with the environment `var` gives.
fn data_dir_in(windows: bool, var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    let name = if windows { "Trayward" } else { "trayward" };
    Some(user_dir(windows, ("LOCALAPPDATA", "XDG_DATA_HOME"), &[".local", "share"], var)?.join(name))
}

/// A folder of the user's: on Windows the variable `vars.0` names; elsewhere `vars.1` (an XDG
/// Base Directory variable), else `under_home` in `$HOME`. A relative path in the XDG variable
/// is no setting (the specification says so).
fn user_dir(
    windows: bool,
    vars: (&str, &str),
    under_home: &[&str],
    var: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let set = |name: &str| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if windows {
        return set(vars.0);
    }
    let xdg = set(vars.1).filter(|d| d.is_absolute());
    xdg.or_else(|| Some(under_home.iter().fold(set("HOME")?, |dir, part| dir.join(part))))
}

/// Where programs keep the user's settings: `%APPDATA%` on Windows; elsewhere
/// `$XDG_CONFIG_HOME`, which is `~/.config` unless set otherwise. VS Code's are in its
/// `Code` folder there.
pub fn config_home() -> Option<PathBuf> {
    config_home_in(cfg!(windows), |name| std::env::var_os(name))
}

/// [`config_home`] on Windows (`windows`) or elsewhere, with the environment `var` gives.
fn config_home_in(windows: bool, var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    user_dir(windows, ("APPDATA", "XDG_CONFIG_HOME"), &[".config"], var)
}

/// The PC's name on the network, in lower case, if it has one.
pub fn host_name() -> Option<String> {
    let name = system::host_name()?;
    let name = name.trim().to_ascii_lowercase();
    (!name.is_empty()).then_some(name)
}

/// What an HTTPS request got back (see [`http`]).
pub struct Response {
    pub status: u32,
    pub body: Vec<u8>,
    /// The `Retry-After` header in seconds, when the server sent one as a number.
    pub retry_after: Option<u32>,
}

use system::PROGRAM_EXTENSIONS;

/// Whether the process `pid` started no later than `unix_secs` (a few seconds of slack). A
/// file that names a pid (a lock) was written by that process only if so: the systems reuse
/// pids. Unknown counts as yes.
pub fn started_by(pid: u32, unix_secs: i64) -> bool {
    process_started(pid).is_none_or(|s| s <= unix_secs.saturating_add(5))
}

/// Current time as unix milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// A steady clock for waits: the time since some moment, whatever the wall clock is set to, and
/// running on while the PC sleeps (`Instant` stands still then on Linux, not on Windows).
pub fn steady() -> std::time::Duration {
    #[cfg(target_os = "linux")]
    if let Some(up) = platform::since_boot() {
        return up;
    }
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed()
}

/// What a program run with [`run`] left behind.
pub struct Output {
    /// It ended by itself with exit code 0.
    pub success: bool,
    /// It ended by itself and all it wrote was read. When not (it took too
    /// long and was stopped, or a program it started holds its output open),
    /// `stdout` and `stderr` hold what came until then.
    pub complete: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

/// The most a program run with [`run`] may write to one of its outputs: far more than any
/// of the tools answers, and no more than Trayward should hold.
const MAX_OUTPUT: usize = 8 << 20;

/// Runs a command-line tool without a console window and returns what it
/// wrote, or why it couldn't be started. One that takes longer than
/// `timeout` is stopped (see [`Output::complete`]). Blocking: never on the UI
/// thread. `program` should be a full path (see [`find_program`]).
///
/// Its output is read on threads while it runs: a tool that writes more than
/// a pipe holds would otherwise wait forever for someone to read, and a
/// program it started may keep the pipe open after it ended. One that writes
/// more than 8 MB (`MAX_OUTPUT`) is stopped.
pub fn run(program: &std::ffi::OsStr, args: &[&str], timeout: std::time::Duration) -> Result<Output, String> {
    run_env(program, args, &[], timeout)
}

/// [`run`] with environment variables of its own on top of Trayward's (a token
/// for `glab` or `gh`: never on the command line, which other programs can read).
pub fn run_env(
    program: &std::ffi::OsStr,
    args: &[&str],
    env: &[(&str, &str)],
    timeout: std::time::Duration,
) -> Result<Output, String> {
    let started = std::time::Instant::now();
    let output = run_started(program, args, env, timeout, |_| {});
    // Only which program: its arguments can name projects.
    let name = || std::path::Path::new(program).file_stem().unwrap_or(program).to_string_lossy().into_owned();
    let took = started.elapsed().as_millis();
    // A tool that can't be started or watched, until it can: each on its own.
    crate::log::outcome(&format!("programs ({})", name()), &output);
    match &output {
        Err(_) => {}
        // It took too long, wrote too much, or what it started still holds its output.
        Ok(out) if !out.complete => {
            crate::log::info("programs", &format!("{} didn't finish: given up after {took} ms", name()));
        }
        Ok(_) => crate::log::debug("programs", || format!("{} took {took} ms", name())),
    }
    output
}

/// [`run_env`], telling `started` the program's process id as soon as it runs (to let
/// that one process, and no other, do something).
pub fn run_started(
    program: &std::ffi::OsStr,
    args: &[&str],
    env: &[(&str, &str)],
    timeout: std::time::Duration,
    started: impl FnOnce(u32),
) -> Result<Output, String> {
    run_watched(program, args, env, timeout, started, None)
}

/// [`run`] for a program that's asked over its input: it's sent `questions`, and its input stays
/// open until `answered` says of its output so far that the answer is there. Then it's closed,
/// at which such a program ends by itself.
pub fn run_talk(
    program: &std::ffi::OsStr,
    args: &[&str],
    timeout: std::time::Duration,
    questions: &str,
    answered: impl Fn(&[u8]) -> bool,
) -> Result<Output, String> {
    run_watched(program, args, &[], timeout, |_| {}, Some((questions, &answered)))
}

/// What a pipe gave so far, and a signal once it's closed.
type Pipe = (std::sync::Arc<std::sync::Mutex<Vec<u8>>>, std::sync::mpsc::Receiver<()>);

/// Reads a program's output on a thread of its own. `too_much`: it gave more than it may.
fn read_pipe(
    pipe: Option<impl std::io::Read + Send + 'static>,
    too_much: &std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Pipe {
    let (got, (tx, rx)) = (std::sync::Arc::<std::sync::Mutex<Vec<u8>>>::default(), std::sync::mpsc::channel());
    let Some(mut pipe) = pipe else {
        let _ = tx.send(());
        return (got, rx);
    };
    let (shared, too_much) = (got.clone(), too_much.clone());
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        while let Ok(n) = pipe.read(&mut chunk) {
            if n == 0 {
                break;
            }
            let read = chunk.get(..n).unwrap_or_default();
            let mut got = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if got.len() + read.len() > MAX_OUTPUT {
                too_much.store(true, std::sync::atomic::Ordering::Relaxed);
                return;
            }
            got.extend_from_slice(read);
        }
        let _ = tx.send(());
    });
    (got, rx)
}

/// What a program is sent, and whether its output has the answer.
type Talk<'a> = (&'a str, &'a dyn Fn(&[u8]) -> bool);

fn run_watched(
    program: &std::ffi::OsStr,
    args: &[&str],
    env: &[(&str, &str)],
    timeout: std::time::Duration,
    started: impl FnOnce(u32),
    talk: Option<Talk>,
) -> Result<Output, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use std::time::{Duration, Instant};
    let name = std::path::Path::new(program).file_stem().unwrap_or(program).to_string_lossy().into_owned();
    let mut command = Command::new(program);
    let stdin = if talk.is_some() { Stdio::piped() } else { Stdio::null() };
    command.args(args).envs(env.iter().copied()).stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
        // Not Trayward's own folder (often Downloads): a `.cmd` wrapper would look there first
        // for the programs it names.
        if let Some(folder) = system_program("cmd.exe").as_deref().and_then(std::path::Path::parent) {
            command.current_dir(folder);
        }
    }
    // A process group of its own, led by it: what it starts is in it too, and is
    // stopped with it (`ProcessTree`).
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(|e| format!("{name}: {e}"))?;
    // What it starts goes with it when it's stopped (a `.cmd` wrapper's program, which
    // would otherwise run on, holding the pipes).
    let tree = platform::ProcessTree::of(&child);
    started(child.id());
    let stop = |child: &mut std::process::Child| {
        if let Some(tree) = &tree {
            tree.stop();
        }
        let _ = child.kill();
        let _ = child.wait();
    };
    let too_much = Arc::new(AtomicBool::new(false));
    let (stdout, stderr) = (read_pipe(child.stdout.take(), &too_much), read_pipe(child.stderr.take(), &too_much));
    // A few lines, which the pipe holds: this doesn't wait for the program to read them.
    let mut input = child.stdin.take();
    if let (Some(pipe), Some((questions, _))) = (&mut input, talk) {
        // It ended already: its output says why.
        let _ = pipe.write_all(questions.as_bytes()).and_then(|()| pipe.flush());
    }
    let start = Instant::now();
    let status = loop {
        let so_far = || stdout.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if input.is_some() && talk.is_some_and(|(_, answered)| answered(&so_far())) {
            input = None;
        }
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if start.elapsed() < timeout && !too_much.load(Relaxed) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Ok(None) => break None,
            Err(e) => {
                stop(&mut child);
                return Err(format!("{name}: {e}"));
            }
        }
    };
    if status.is_none() {
        stop(&mut child);
    }
    // Ended: its output is all there once the pipes close (unless something it started holds them).
    let left = || match status {
        Some(_) => timeout.saturating_sub(start.elapsed()).max(Duration::from_millis(200)),
        None => Duration::from_millis(200),
    };
    let closed = [&stdout, &stderr].map(|(_, done)| done.recv_timeout(left()).is_ok());
    let take = |(got, _): &Pipe| std::mem::take(&mut *got.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
    Ok(Output {
        success: status.is_some_and(|s| s.success()),
        complete: status.is_some() && closed == [true, true],
        stdout: take(&stdout),
        stderr: take(&stderr),
    })
}

/// A program of Windows itself (`wsl.exe`, `explorer.exe`), by its full path
/// in the Windows folder: never a file of that name next to Trayward's exe or
/// in the working folder.
pub fn system_program(name: &str) -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()));
    [root.join("System32").join(name), root.join(name)].into_iter().find(|p| p.is_file())
}

/// A tool the user installed (`git`, `gh`, `glab`), by its full path from
/// the folders in PATH: the one Trayward started with, then PATH as it is now
/// (a tool installed since is found without restarting Trayward). Windows would
/// look in the folder of Trayward's exe (often Downloads) first, and in the
/// working folder: not here. Elsewhere the exe's folder is searched as PATH says:
/// a package puts Trayward in `/usr/bin`, next to the tools it runs, and a Unix
/// shell never looks next to a program by itself.
pub fn find_program(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let own = exe.as_deref().and_then(std::path::Path::parent).filter(|_| cfg!(windows));
    let started: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    // The registry's PATH only when the one Trayward started with has no match,
    // and only its folders that weren't searched already.
    find_in(name, &mut started.iter().cloned(), own).or_else(|| {
        let now = current_path()?;
        find_in(name, &mut std::env::split_paths(&now).filter(|dir| !started.contains(dir)), own)
    })
}

/// `name` in the first of `dirs` that has it as a program, passing over relative
/// folders and `skip` (the exe's own folder, on Windows).
fn find_in(name: &str, dirs: &mut dyn Iterator<Item = PathBuf>, skip: Option<&std::path::Path>) -> Option<PathBuf> {
    dirs.filter(|dir| dir.is_absolute() && skip != Some(dir.as_path()))
        .flat_map(|dir| PROGRAM_EXTENSIONS.iter().map(move |ext| dir.join(format!("{name}{ext}"))))
        .find(|p| runnable(p))
}

/// Whether `path` is a file that can be run: on Unix, one with an execute bit
/// (a shell passes over a plain file of that name too).
fn runnable(path: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Whether the file at `path` is gone. One that can't be read now (no right to, or its drive isn't
/// there) isn't: it can come back.
pub fn gone(path: &std::path::Path) -> bool {
    let missing = std::fs::metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let root = path.ancestors().last().filter(|root| !root.as_os_str().is_empty());
    missing && root.is_none_or(std::path::Path::is_dir)
}

/// Writes a file whole: to `temp` beside it first, then renamed over the old one, so nobody reads
/// half of it. It's on disk before that: a power cut right after the rename must not leave an
/// empty file. On Unix it can be read as the old one could; a new one only by the user.
pub fn replace_file(path: &std::path::Path, temp: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let written = create_private(temp).and_then(|mut f| {
        #[cfg(unix)]
        if let Ok(old) = std::fs::metadata(path) {
            f.set_permissions(old.permissions())?;
        }
        std::io::Write::write_all(&mut f, bytes)?;
        f.sync_all()
    });
    written.and_then(|()| std::fs::rename(temp, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(temp);
    })
}

/// Creates (or empties) a file that on Unix only the user can read. (On Windows a file is as its
/// folder says: the user's own, in their profile.)
pub fn create_private(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let file = options.mode(0o600).open(path)?;
        // One left there by an interrupted write has the mode it had.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        Ok(file)
    }
    #[cfg(not(unix))]
    options.open(path)
}

/// Opens the file `path` (made if it isn't there) for this program alone, as a sign that it runs:
/// None while another one has it. It's free again when the file is dropped or the program ends,
/// however it ends; the file itself stays.
pub fn lock_file(path: &std::path::Path) -> std::io::Result<Option<std::fs::File>> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::ERROR_SHARING_VIOLATION;
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
        match options.open(path) {
            Ok(file) => Ok(Some(file)),
            Err(e) if e.raw_os_error() == i32::try_from(ERROR_SHARING_VIOLATION.0).ok() => Ok(None),
            Err(e) => Err(e),
        }
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(path)?;
        Ok(platform::lock(&file)?.then_some(file))
    }
}

/// Creates a folder and those above it that aren't there: on Unix, only the user's.
pub fn create_private_dir(path: &std::path::Path) -> std::io::Result<()> {
    let mut dir = std::fs::DirBuilder::new();
    dir.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
    dir.create(path)
}

/// Bytes as lowercase hex digits, two to a byte (a hash, a random name).
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().flat_map(|b| [b >> 4, b & 15]).filter_map(|d| char::from_digit(u32::from(d), 16)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    /// A file that isn't for everyone (Claude Code's settings can hold a key) stays so.
    #[test]
    fn gone_only_where_its_drive_is() {
        let here = std::env::current_exe().unwrap();
        assert!(!gone(&here));
        assert!(gone(&here.with_file_name("trayward-not-there")) && gone(&here.with_file_name("no/such/folder")));
        #[cfg(windows)]
        if let Some(free) = ('D'..='Z').map(|d| PathBuf::from(format!("{d}:\\"))).find(|d| !d.is_dir()) {
            assert!(!gone(&free.join("trayward.exe")), "its drive isn't there now");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_file_is_read_by_who_could_before() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("trayward-replace-{}", std::process::id()));
        create_private_dir(&dir).unwrap();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        let (path, temp) = (dir.join("a.json"), dir.join("a.tmp"));
        replace_file(&path, &temp, b"1").unwrap();
        assert_eq!(mode(&path), 0o600, "a new one");
        for kept in [0o600, 0o640, 0o644] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(kept)).unwrap();
            // Left behind by an interrupted write, readable by all.
            std::fs::write(&temp, b"old").unwrap();
            replace_file(&path, &temp, b"2").unwrap();
            assert_eq!((mode(&path), std::fs::read(&path).unwrap()), (kept, b"2".to_vec()));
        }
        assert!(!temp.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writes_bytes_as_hex() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
        assert_eq!(hex(&[]), "");
    }
    use std::time::{Duration, Instant};

    /// The Cargo that builds the tests: a harmless program that is surely there.
    fn cargo() -> &'static OsStr {
        OsStr::new(env!("CARGO"))
    }

    /// A program that answers on its input: closed once the answer is there, it ends by itself;
    /// without an answer it's stopped when its time is up.
    #[test]
    fn talks_to_a_program() {
        // Both write what they read, and end with their input.
        let program = if cfg!(windows) { system_program("sort.exe") } else { find_program("cat") }.unwrap();
        let talk = |secs: u64, done: bool| {
            run_talk(program.as_os_str(), &[], std::time::Duration::from_secs(secs), "one\ntwo\n", |_| done).unwrap()
        };
        let out = talk(20, true);
        assert!(out.success && out.complete);
        assert_eq!(out.stdout_text().lines().collect::<Vec<_>>(), ["one", "two"]);
        let out = talk(1, false);
        assert!(!out.success && !out.complete);
    }

    #[test]
    fn runs_a_program_and_reads_what_it_wrote() {
        let out = run(cargo(), &["--version"], Duration::from_secs(60)).unwrap();
        assert!(out.success && out.complete, "{}", out.stderr_text());
        assert!(out.stdout_text().starts_with("cargo "));
        // Failing: its exit code and what it said.
        let out = run(cargo(), &["--no-such-option-anywhere"], Duration::from_secs(60)).unwrap();
        assert!(!out.success && out.complete);
        assert!(!out.stderr_text().is_empty());
        // Not there: why, with its name.
        let err = run(OsStr::new("no-such-program-anywhere"), &[], Duration::from_secs(5)).err().unwrap();
        assert!(err.starts_with("no-such-program-anywhere: "), "{err}");
    }

    /// A program that prints an environment variable, and one that takes a while.
    #[cfg(windows)]
    fn shell(print: &str) -> (PathBuf, Vec<String>) {
        (system_program("cmd.exe").unwrap(), vec!["/C".into(), format!("echo %{print}%")])
    }
    #[cfg(not(windows))]
    fn shell(print: &str) -> (PathBuf, Vec<String>) {
        (PathBuf::from("/bin/sh"), vec!["-c".into(), format!("echo ${print}")])
    }
    #[cfg(windows)]
    fn slow() -> (PathBuf, Vec<&'static str>) {
        // Pings this PC itself, once a second: nothing leaves it.
        (system_program("ping.exe").unwrap(), vec!["-n", "30", "127.0.0.1"])
    }
    #[cfg(not(windows))]
    fn slow() -> (PathBuf, Vec<&'static str>) {
        (PathBuf::from("/bin/sleep"), vec!["30"])
    }

    #[test]
    fn hands_over_environment_variables() {
        let (program, args) = shell("TRAYWARD_TEST_VALUE");
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let env = [("TRAYWARD_TEST_VALUE", "made-up-value")];
        let out = run_env(program.as_os_str(), &args, &env, Duration::from_secs(30)).unwrap();
        assert_eq!(out.stdout_text().trim(), "made-up-value");
    }

    #[test]
    fn stops_a_program_that_takes_too_long() {
        let (program, args) = slow();
        let started = Instant::now();
        let out = run(program.as_os_str(), &args, Duration::from_millis(300)).unwrap();
        assert!(!out.success && !out.complete);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    /// A program a wrapper started (cmd.exe here, as for a `.cmd` file) is stopped with it.
    #[cfg(windows)]
    #[test]
    fn stops_what_a_program_started_too() {
        let pings = || -> std::collections::HashSet<u32> {
            let table = process_table();
            // Not the ones other tests start themselves.
            table
                .into_iter()
                .filter(|(_, p)| p.name.eq_ignore_ascii_case("ping.exe") && p.parent != std::process::id())
                .map(|(pid, _)| pid)
                .collect()
        };
        let before = pings();
        let cmd = system_program("cmd.exe").unwrap();
        let out = run(cmd.as_os_str(), &["/C", "ping -n 30 127.0.0.1"], Duration::from_millis(500)).unwrap();
        assert!(!out.complete);
        std::thread::sleep(Duration::from_millis(500));
        let left: Vec<u32> = pings().difference(&before).copied().collect();
        assert!(left.is_empty(), "still running: {left:?}");
    }

    /// A tool that never stops writing is stopped long before its time is up.
    #[test]
    fn stops_a_program_that_writes_too_much() {
        let start = std::time::Instant::now();
        #[cfg(windows)]
        let (shell, args) = (system_program("cmd.exe").unwrap(), ["/C", "for /L %i in (0,0,1) do @type shell32.dll"]);
        #[cfg(not(windows))]
        let (shell, args) = (PathBuf::from("/bin/sh"), ["-c", "yes"]);
        let out = run(shell.as_os_str(), &args, Duration::from_secs(60)).unwrap();
        assert!(!out.complete && out.stdout.len() <= MAX_OUTPUT);
        assert!(start.elapsed() < Duration::from_secs(40));
    }

    /// A tool doesn't start in the folder Trayward runs in.
    #[cfg(windows)]
    #[test]
    fn runs_a_program_in_the_windows_folder() {
        let cmd = system_program("cmd.exe").unwrap();
        let out = run(cmd.as_os_str(), &["/C", "cd"], Duration::from_secs(20)).unwrap();
        assert!(cmd.parent().unwrap().as_os_str().eq_ignore_ascii_case(out.stdout_text().trim()));
    }

    /// A program a shell started in the background is stopped with it (its process group).
    #[cfg(target_os = "linux")]
    #[test]
    fn stops_what_a_program_started_too() {
        let sh = std::ffi::OsStr::new("/bin/sh");
        let out = run(sh, &["-c", "sleep 30 & echo $!; wait"], Duration::from_millis(500)).unwrap();
        assert!(!out.complete);
        let pid: u32 = out.stdout_text().trim().parse().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(!process_alive(pid, None), "still running: {pid}");
    }

    #[test]
    fn knows_the_users_folders() {
        assert!(home().is_some_and(|h| h.is_absolute()));
        let data = data_dir().unwrap();
        assert!(data.is_absolute() && data.ends_with(if cfg!(windows) { "Trayward" } else { "trayward" }), "{data:?}");
    }

    #[test]
    fn finds_the_data_folder_on_each_system() {
        let env = |set: &'static [(&'static str, &'static str)]| {
            move |name: &str| set.iter().find(|(k, _)| *k == name).map(|(_, v)| std::ffi::OsString::from(v))
        };
        let windows = data_dir_in(true, env(&[("LOCALAPPDATA", "C:/Users/u/AppData/Local")])).unwrap();
        assert!(windows.ends_with("Trayward"));
        assert_eq!(data_dir_in(true, env(&[("LOCALAPPDATA", "")])), None);
        let home = env(&[("HOME", "/home/u")]);
        assert_eq!(data_dir_in(false, home), Some(PathBuf::from("/home/u/.local/share/trayward")));
        // Absolute as the system running the test reads it.
        const DATA: &str = if cfg!(windows) { "C:/data" } else { "/data" };
        let xdg = env(&[("HOME", "/home/u"), ("XDG_DATA_HOME", DATA)]);
        assert_eq!(data_dir_in(false, xdg), Some(PathBuf::from(DATA).join("trayward")));
        // A relative XDG_DATA_HOME is no setting; without HOME, no folder.
        let relative = env(&[("HOME", "/home/u"), ("XDG_DATA_HOME", "data")]);
        assert_eq!(data_dir_in(false, relative), Some(PathBuf::from("/home/u/.local/share/trayward")));
        assert_eq!(data_dir_in(false, env(&[])), None);
    }

    #[test]
    fn finds_the_settings_folder_on_each_system() {
        let env = |set: &'static [(&'static str, &'static str)]| {
            move |name: &str| set.iter().find(|(k, _)| *k == name).map(|(_, v)| std::ffi::OsString::from(v))
        };
        let windows = config_home_in(true, env(&[("APPDATA", "C:/Users/u/AppData/Roaming")]));
        assert_eq!(windows, Some(PathBuf::from("C:/Users/u/AppData/Roaming")));
        assert_eq!(config_home_in(true, env(&[("APPDATA", "")])), None);
        let home = env(&[("HOME", "/home/u")]);
        assert_eq!(config_home_in(false, home), Some(PathBuf::from("/home/u/.config")));
        const CONFIG: &str = if cfg!(windows) { "C:/config" } else { "/config" };
        let xdg = env(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", CONFIG)]);
        assert_eq!(config_home_in(false, xdg), Some(PathBuf::from(CONFIG)));
        let relative = env(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "config")]);
        assert_eq!(config_home_in(false, relative), Some(PathBuf::from("/home/u/.config")));
        assert_eq!(config_home_in(false, env(&[])), None);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_locked_file_is_one_programs_alone() {
        let path = std::env::temp_dir().join(format!("trayward-lock-{}", std::process::id()));
        let held = lock_file(&path).unwrap();
        assert!(held.is_some());
        assert!(lock_file(&path).unwrap().is_none(), "taken");
        drop(held);
        assert!(lock_file(&path).unwrap().is_some(), "free again");
        std::fs::remove_file(&path).unwrap();
        assert!(lock_file(&path.join("no-such-folder").join("lock")).is_err(), "not the same as taken");
    }

    #[test]
    fn finds_programs_by_their_whole_path() {
        assert!(find_program("no-such-program-anywhere").is_none());
        assert!(find_program("cargo").is_none_or(|p| p.is_absolute() && p.is_file()));
        assert!(system_program("no-such-program-anywhere.exe").is_none());
        #[cfg(windows)]
        assert!(system_program("cmd.exe").is_some_and(|p| p.is_absolute()));
        assert!(now_ms() > 1_700_000_000_000);
    }

    /// The exe's own folder is passed over on Windows only (a package's `/usr/bin` holds the
    /// tools too); on Unix a file without an execute bit isn't a program.
    #[test]
    fn finds_a_program_next_to_its_own_exe_except_on_windows() {
        let dir = std::env::temp_dir().join(format!("trayward-find-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ext = PROGRAM_EXTENSIONS[0];
        let tool = dir.join(format!("tw-tool{ext}"));
        std::fs::write(&tool, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(dir.join("tw-plain"), "").unwrap();
            assert_eq!(find_in("tw-plain", &mut [dir.clone()].into_iter(), None), None, "not runnable");
        }
        let skip = cfg!(windows).then_some(dir.as_path());
        let found = find_in("tw-tool", &mut [dir.clone()].into_iter(), skip);
        if cfg!(windows) {
            assert_eq!(found, None, "Windows never runs a file next to Trayward's exe");
        } else {
            assert_eq!(found, Some(tool.clone()), "a package's /usr/bin holds the tools too");
        }
        assert_eq!(find_in("tw-tool", &mut [PathBuf::from("relative")].into_iter(), None), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A file this process has open is found as its own; one nobody has open has no users.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn finds_who_has_a_file_open() {
        let path = std::env::temp_dir().join(format!("trayward-users-{}.txt", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        assert!(file_users(&path).unwrap().contains(&std::process::id()));
        drop(file);
        assert!(!file_users(&path).unwrap().contains(&std::process::id()));
        let _ = std::fs::remove_file(&path);
    }
}
