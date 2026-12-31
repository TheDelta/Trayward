//! Linux: processes (`/proc`), local time (the C library's time zone), the display
//! language (`LANGUAGE`, `LC_*`, `LANG`), changes in a folder (inotify), HTTPS and TLS
//! over the system's OpenSSL (as a client and, for the web companion, as a server with the
//! certificates and keys Trayward makes, `cert.rs`), secrets in the desktop's Secret Service,
//! the PC's addresses (`net.rs`), randomness and SHA-256 (OpenSSL's too). Window titles come from
//! `other.rs` (none: only the GNOME extension and the desktop see them).

use super::ProcEntry;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub mod cert;
pub mod http;

/// What the core says of this system: its name, where its programs are, how a tool is installed.
pub mod system {
    use std::path::PathBuf;

    /// Its name, as the storage page calls this PC's own Claude Code folder.
    pub fn name() -> String {
        "Linux".to_string()
    }

    /// VS Code's main programs, by the name the process list has for them: stable, Insiders.
    pub const VSCODE_PROGRAMS: [&str; 2] = ["code", "code-insiders"];

    /// Where GnuPG is installed when git doesn't say: the system's folders.
    pub fn gpg_folders() -> Vec<PathBuf> {
        ["/usr/bin", "/usr/local/bin"].iter().map(PathBuf::from).collect()
    }

    /// Whether a missing tool is installed with winget (else: from the system's packages).
    pub const WINGET: bool = false;

    /// Where a program `name` would be installed (the demo's made-up tools).
    pub fn program_path(name: &str) -> String {
        format!("/usr/bin/{name}")
    }

    /// The variable that names the user's home folder.
    pub const HOME_VAR: &str = "HOME";

    /// What a program's name may end in, in the order they're tried: nothing.
    pub const PROGRAM_EXTENSIONS: &[&str] = &[""];

    /// The PC's name on the network: the kernel's (a program started from the desktop rarely
    /// has `HOSTNAME` set).
    pub fn host_name() -> Option<String> {
        std::fs::read_to_string("/proc/sys/kernel/hostname").or_else(|_| std::env::var("HOSTNAME")).ok()
    }
}
pub mod net;
pub mod proxy;
pub mod secret;
pub mod tls;

#[allow(dead_code, reason = "Linux takes only the parts it has no own version of (window titles)")]
#[path = "../other.rs"]
mod fallback;

pub use fallback::window_titles;

/// Takes an open file for this program alone (`os::lock_file`); false while another one has it.
pub fn lock(file: &std::fs::File) -> std::io::Result<bool> {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor is an open file's, which `file` keeps open during the call.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let error = std::io::Error::last_os_error();
    if error.kind() == std::io::ErrorKind::WouldBlock { Ok(false) } else { Err(error) }
}

/// Randomness and SHA-256 from the system's OpenSSL, which TLS links anyway.
pub mod crypto {
    /// Fills `out` with random bytes from OpenSSL's generator (seeded by the kernel).
    pub fn random(out: &mut [u8]) -> Result<(), String> {
        openssl::rand::rand_bytes(out).map_err(|e| format!("no random bytes: {e}"))
    }

    /// The SHA-256 hash of `data`.
    pub fn sha256(data: &[u8]) -> Result<[u8; 32], String> {
        Ok(openssl::sha::sha256(data))
    }

    /// Whether `signature` (ECDSA P-256, `r` and `s`) of `data`'s SHA-256 hash was made with the
    /// private half of `key` (an uncompressed point).
    pub fn verify(key: &[u8; 65], data: &[u8], signature: &[u8; 64]) -> Result<bool, String> {
        use openssl::{bn, ec, ecdsa::EcdsaSig, nid::Nid};
        let check = || {
            let group = ec::EcGroup::from_curve_name(Nid::X9_62_PRIME256V1)?;
            let mut ctx = bn::BigNumContext::new()?;
            let point = ec::EcPoint::from_bytes(&group, key, &mut ctx)?;
            let key = ec::EcKey::from_public_key(&group, &point)?;
            let (r, s) = signature.split_at(32);
            let (r, s) = (bn::BigNum::from_slice(r)?, bn::BigNum::from_slice(s)?);
            EcdsaSig::from_private_components(r, s)?.verify(&openssl::sha::sha256(data), &key)
        };
        check().map_err(|e: openssl::error::ErrorStack| e.to_string())
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn hashes_and_draws_random_bytes() {
            let hex = crate::os::hex;
            assert_eq!(
                hex(&super::sha256(b"abc").unwrap()),
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            );
            // The same as the plain fallback's, for every length a block boundary touches.
            for len in [0, 1, 55, 56, 63, 64, 65, 1000] {
                let data: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
                assert_eq!(super::sha256(&data), super::super::fallback::crypto::sha256(&data), "{len}");
            }
            let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
            super::random(&mut a).unwrap();
            super::random(&mut b).unwrap();
            assert_ne!(a, b);
        }
    }
}

/// A system library loaded at run time (see `os::sqlite`), by its versioned name
/// (`libsqlite3.so.0`) from the system's library folders.
pub mod library {
    /// A loaded library, unloaded when dropped.
    pub struct Library(std::ptr::NonNull<std::ffi::c_void>);

    impl Library {
        /// The system library `name`, by its name alone: one with a `/` (a file's path) isn't
        /// loaded, so only what the system's library folders hold can run its initialisers.
        pub fn load(name: &str) -> Option<Library> {
            if name.contains('/') {
                return None;
            }
            let name = std::ffi::CString::new(name).ok()?;
            // SAFETY: `name` ends in a nul. Loading runs the library's initialisers, so only
            // a system library is loaded, by a name without a slash: the dynamic linker looks
            // for it in LD_LIBRARY_PATH (the user's own), the exe's RUNPATH (Trayward's build
            // sets none), then the system's library cache and folders, which only root writes.
            let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            std::ptr::NonNull::new(handle).map(Library)
        }

        /// The address of the function `name`; the caller gives it its documented type.
        pub fn symbol(&self, name: &str) -> Option<*const ()> {
            let name = std::ffi::CString::new(name).ok()?;
            // SAFETY: the library is loaded and `name` ends in a nul.
            let f = unsafe { libc::dlsym(self.0.as_ptr(), name.as_ptr()) };
            (!f.is_null()).then_some(f as *const ())
        }

        /// The function `name` as its type `F` (an `unsafe extern "C" fn(…)`): the way a
        /// symbol's address becomes a function. None when it isn't there, or `F` isn't the size
        /// of a function's address.
        ///
        /// # Safety
        ///
        /// `F` is the C type the library documents for `name`, and the function isn't called
        /// after the library is dropped.
        pub unsafe fn function<F: Copy>(&self, name: &str) -> Option<F> {
            let f = self.symbol(name)?;
            if std::mem::size_of::<F>() != std::mem::size_of::<*const ()>() {
                return None;
            }
            // SAFETY: the same size, checked above; that `F` is `name`'s type, and that it isn't
            // called after the library is gone, is the caller's promise.
            Some(unsafe { std::mem::transmute_copy::<*const (), F>(&f) })
        }
    }

    impl Drop for Library {
        fn drop(&mut self) {
            // SAFETY: we loaded it, and nothing of it is used after the drop.
            unsafe { libc::dlclose(self.0.as_ptr()) };
        }
    }
}

/// PATH as it is now: Linux has no place it's kept apart from the processes, so only
/// the one Trayward started with is known.
pub fn current_path() -> Option<std::ffi::OsString> {
    None
}

/// What `/proc/<pid>/stat` says of a process (the reader WSL's sessions use too).
fn stat(pid: u32) -> Option<super::proc_stat::Stat> {
    // Bytes, not text: the kernel cuts a name at 15 bytes, maybe inside a character, and a
    // process whose name isn't UTF-8 is there all the same.
    let bytes = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    super::proc_stat::parse(&String::from_utf8_lossy(&bytes))
}

/// The processes of this user that have the file `path` open, from their `/proc/<pid>/fd`.
/// None when the file isn't there or `/proc` can't be read.
pub fn file_users(path: &Path) -> Option<Vec<u32>> {
    let path = std::fs::canonicalize(path).ok()?;
    let pids = std::fs::read_dir("/proc").ok()?.flatten();
    let pids = pids.filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
    // Another user's can't be read, and count as not having it.
    let has = |pid: &u32| {
        let open = std::fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten();
        open.into_iter().any(|fd| std::fs::read_link(fd.path()).is_ok_and(|to| to == path))
    };
    Some(pids.filter(has).collect())
}

/// The environment of process `pid` as `/proc` holds it (`NAME=value`, each ended by a zero
/// byte): only a process of this user's (its `/proc` folder is theirs; the kernel shows no
/// other's anyway).
pub fn process_environ(pid: u32) -> Option<Vec<u8>> {
    use std::os::unix::fs::MetadataExt;
    let dir = format!("/proc/{pid}");
    let own = match (std::fs::metadata(&dir), std::fs::metadata("/proc/self")) {
        (Ok(it), Ok(me)) => it.uid() == me.uid(),
        _ => false,
    };
    own.then(|| std::fs::read(format!("{dir}/environ")).ok()).flatten()
}

/// Process `pid` and its parents, upwards (64 at most): each one's name and the terminal it's
/// on.
pub fn process_ancestors(pid: u32) -> Vec<super::Ancestor> {
    let mut up = Vec::new();
    let mut at = pid;
    while at > 1 && up.len() < 64 {
        let Some(stat) = stat(at) else { break };
        up.push(super::Ancestor { pid: at, tty: stat.pty(), name: stat.name });
        at = stat.parent;
    }
    up
}

/// When the process started (clock ticks since the PC started). Together with the pid
/// this identifies a process even after Linux reuses the pid.
pub fn process_start_time(pid: u32) -> Option<u64> {
    stat(pid).map(|s| s.started)
}

/// Whether the process `pid` is still running and, if `started` is given, is the same
/// process that started then (not a later one with a reused pid). One that ended but
/// wasn't waited for yet (a zombie) has ended.
pub fn process_alive(pid: u32, started: Option<u64>) -> bool {
    if crate::demo::active() && pid >= crate::demo::PID_BASE {
        return true;
    }
    if pid == 0 {
        return false;
    }
    match stat(pid) {
        Some(s) => s.alive(started),
        // Hidden from us (`/proc` mounted with `hidepid`): alive while nothing more is known.
        None => started.is_none() && Path::new(&format!("/proc/{pid}")).exists(),
    }
}

/// The PC's start as unix seconds (`btime` in `/proc/stat`).
fn boot_time() -> Option<i64> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    text.lines().find_map(|l| l.strip_prefix("btime ")).and_then(|t| t.trim().parse().ok())
}

/// Clock ticks per second, the unit of a process's start.
fn ticks_per_second() -> u64 {
    // SAFETY: a plain query without pointers.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    u64::try_from(ticks).ok().filter(|&t| t > 0).unwrap_or(100)
}

/// When the process `pid` started, in unix seconds.
pub fn process_started(pid: u32) -> Option<i64> {
    let (ticks, boot) = process_start_time(pid).zip(boot_time())?;
    Some(boot.saturating_add(i64::try_from(ticks / ticks_per_second()).unwrap_or(i64::MAX)))
}

/// Full path of a running process's executable: only the user's own processes say.
pub fn process_image(pid: u32) -> Option<PathBuf> {
    let link = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    // A program replaced on disk while it runs (an update) still names its old path.
    match link.to_str().and_then(|l| l.strip_suffix(" (deleted)")) {
        Some(path) => Some(PathBuf::from(path)),
        None => Some(link),
    }
}

/// A snapshot of all processes: pid -> parent pid and name (`bash`, `claude`; the
/// kernel's name of it, at most 15 bytes).
pub fn process_table() -> HashMap<u32, ProcEntry> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return HashMap::new() };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter_map(|pid| stat(pid).map(|s| (pid, ProcEntry { parent: s.parent, name: s.name })))
        .collect()
}

/// Gives memory freed on the heap back to the system.
pub fn trim_heap() {
    #[cfg(target_env = "gnu")]
    // SAFETY: glibc's own call; it only releases memory nothing uses.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Changes in a folder (files added, removed, renamed or written), told by inotify: a
/// thread waiting on it costs nothing until something changes.
pub struct DirWatch(std::os::fd::OwnedFd);

/// What a change in a folder can be. The folder itself gone or moved ends the watch.
const WATCHED: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_MODIFY
    | libc::IN_CLOSE_WRITE
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;
/// The watch is gone: the folder was removed or moved, or its file system unmounted.
const ENDED: u32 = libc::IN_IGNORED | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_UNMOUNT;

impl DirWatch {
    /// Watches `dir` (not its subfolders); `None` if it can't be watched.
    pub fn new(dir: &Path) -> Option<Self> {
        use std::os::fd::FromRawFd;
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        // SAFETY: a new descriptor, owned by OwnedFd from here on.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        if fd < 0 {
            return None;
        }
        // SAFETY: `fd` is open and ours alone.
        let watch = Self(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) });
        // SAFETY: our descriptor and a valid C string.
        let added = unsafe { libc::inotify_add_watch(fd, path.as_ptr(), WATCHED | libc::IN_ONLYDIR) };
        (added >= 0).then_some(watch)
    }

    /// Waits up to `timeout` for a change: whether one came, or `None` once the folder
    /// can't be watched any more (gone, say): watch it anew.
    pub fn wait(&self, timeout: std::time::Duration) -> Option<bool> {
        use std::os::fd::AsRawFd;
        let fd = self.0.as_raw_fd();
        let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let ms = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
        // SAFETY: one pollfd that lives through the call.
        if unsafe { libc::poll(&mut poll, 1, ms) } <= 0 {
            return Some(false);
        }
        let mut masks = 0u32;
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: our descriptor and a buffer of the length given.
            let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            let Ok(n) = usize::try_from(n) else { break };
            if n == 0 {
                break;
            }
            masks |= event_masks(buf.get(..n).unwrap_or_default());
        }
        if masks & ENDED != 0 { None } else { Some(true) }
    }
}

/// The masks of the inotify events in `buf`, together: each event is a 16-byte head
/// (watch, mask, cookie, length of the name) and its name.
fn event_masks(buf: &[u8]) -> u32 {
    let mut masks = 0;
    let mut rest = buf;
    while let (Some(mask), Some(len)) = (rest.get(4..8), rest.get(12..16)) {
        let word = |b: &[u8]| <[u8; 4]>::try_from(b).map_or(0, u32::from_ne_bytes);
        masks |= word(mask);
        let Some(next) = usize::try_from(word(len)).ok().and_then(|l| rest.get(16 + l..)) else { break };
        rest = next;
    }
    masks
}

/// A program and what it starts, in a process group of its own (`os::run` starts it
/// so): stopped together when it takes too long.
pub struct ProcessTree(libc::pid_t);

impl ProcessTree {
    /// `child`'s group, which `os::run` made with the child as its leader.
    pub fn of(child: &std::process::Child) -> Option<Self> {
        libc::pid_t::try_from(child.id()).ok().filter(|&pid| pid > 0).map(Self)
    }

    /// Ends every process in it. Called before the child is waited for: its pid, and so
    /// the group's, can't have been given to another process yet.
    pub fn stop(&self) {
        // SAFETY: a plain call without pointers.
        let _ = unsafe { libc::killpg(self.0, libc::SIGKILL) };
    }
}

/// Lowers the calling thread's CPU priority, for long background work.
pub fn background_thread() {
    // SAFETY: a plain query without pointers.
    let Ok(thread) = libc::id_t::try_from(unsafe { libc::gettid() }) else { return };
    // SAFETY: as above; on Linux the priority is the thread's own.
    let _ = unsafe { libc::setpriority(libc::PRIO_PROCESS, thread, 10) };
}

unsafe extern "C" {
    /// POSIX's: reads the time zone (`TZ`, `/etc/localtime`) again. The `libc` crate
    /// has no binding for it; glibc's `localtime_r` reads it only once.
    fn tzset();
}

/// `unix` as local time: the C library's broken-down time, with the zone the system
/// has now (`TZ`, `/etc/localtime`). `None` out of its range.
#[allow(clippy::useless_conversion, reason = "`time_t` is `i32` on 32-bit Linux")]
fn local(unix: i64) -> Option<libc::tm> {
    let time = libc::time_t::try_from(unix).ok()?;
    // SAFETY: tzset reads `TZ` through getenv, which only races with a setenv or unsetenv on
    // another thread. Trayward's own code sets none (`std::env::set_var` is never called); GTK
    // unsets two of its own when it opens the display, at the start of `trayward-gtk`, before
    // any of its windows asks for a time. It runs each time, so a change of zone shows at once.
    // localtime_r writes into our own `tm`, which is plain data: all zeroes is valid.
    unsafe {
        tzset();
        let mut tm: libc::tm = std::mem::zeroed();
        (!libc::localtime_r(&time, &mut tm).is_null()).then_some(tm)
    }
}

/// Offset of local time from UTC at `unix`, in seconds (e.g. 3600 in CET).
#[allow(clippy::useless_conversion, reason = "`c_long` is `i32` on 32-bit Linux")]
pub fn utc_offset(unix: i64) -> i64 {
    local(unix).map_or(0, |tm| i64::from(tm.tm_gmtoff))
}

/// The month's name as Windows writes it (`MMM`), in the user's language.
fn month(tm: &libc::tm) -> &'static str {
    use crate::i18n::t;
    let names = [
        t("Jan"),
        t("Feb"),
        t("Mar"),
        t("Apr"),
        t("May"),
        t("Jun"),
        t("Jul"),
        t("Aug"),
        t("Sep"),
        t("Oct"),
        t("Nov"),
        t("Dec"),
    ];
    usize::try_from(tm.tm_mon).ok().and_then(|m| names.get(m).copied()).unwrap_or_default()
}

/// The weekday's name as Windows writes it (`ddd`), in the user's language.
fn weekday(tm: &libc::tm) -> &'static str {
    use crate::i18n::t;
    let names = [t("Sun"), t("Mon"), t("Tue"), t("Wed"), t("Thu"), t("Fri"), t("Sat")];
    usize::try_from(tm.tm_wday).ok().and_then(|d| names.get(d).copied()).unwrap_or_default()
}

/// The local date as `d MMM`, e.g. `11 Nov` (month names in the user's language).
pub fn local_date(unix: i64) -> String {
    let Some(tm) = local(unix) else { return String::new() };
    format!("{} {}", tm.tm_mday, month(&tm))
}

/// The time since the PC started, the time it slept counted too.
pub fn since_boot() -> Option<std::time::Duration> {
    let mut at = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: it writes only to `at`, which lives through the call.
    let read = unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &raw mut at) } == 0;
    let (secs, nanos) = (u64::try_from(at.tv_sec).ok()?, u32::try_from(at.tv_nsec).ok()?);
    read.then(|| std::time::Duration::new(secs, nanos))
}

/// Local wall-clock time, optionally with the weekday: `14:10` or `Thu 14:10`.
pub fn local_time(unix: i64, with_day: bool) -> String {
    let Some(tm) = local(unix) else { return String::new() };
    let time = format!("{:02}:{:02}", tm.tm_hour, tm.tm_min);
    if !with_day {
        return time;
    }
    format!("{} {time}", weekday(&tm))
}

/// The display language is German, as gettext picks it: the locale is the first of
/// `LC_ALL`, `LC_MESSAGES` and `LANG` that is set (`de_DE.UTF-8`), and `LANGUAGE`
/// (`de:en`) goes before it, unless the locale is C, which speaks English.
pub fn system_language_is_german() -> bool {
    language_is_german(|name| std::env::var(name).ok())
}

fn language_is_german(var: impl Fn(&str) -> Option<String>) -> bool {
    let set = |name: &str| var(name).filter(|v| !v.is_empty());
    let Some(locale) = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|name| set(name)) else {
        return false;
    };
    if locale == "C" || locale == "POSIX" || locale.starts_with("C.") {
        return false;
    }
    set("LANGUAGE").unwrap_or(locale).starts_with("de")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};
    use crate::os::started_by;

    /// A process's environment and its parents are read for this user's processes only; none
    /// for one that isn't there.
    #[test]
    fn reads_its_own_environment_and_parents() {
        let me = std::process::id();
        let environ = process_environ(me).unwrap();
        assert!(environ.split(|b| *b == 0).any(|var| var.starts_with(b"PATH=") || var.starts_with(b"HOME=")));
        let up = process_ancestors(me);
        assert_eq!(up.first().map(|p| p.pid), Some(me));
        assert!(up.len() >= 2 && up.iter().all(|p| !p.name.is_empty()), "{up:?}");
        assert!(up.windows(2).all(|pair| pair[0].pid != pair[1].pid));
        assert_eq!(process_environ(u32::MAX), None);
        assert_eq!(process_ancestors(u32::MAX), Vec::new());
        // Another user's process (the first one, root's, unless the tests run as root): not read.
        if std::fs::metadata("/proc/self").map(|m| std::os::unix::fs::MetadataExt::uid(&m)).unwrap_or(0) != 0 {
            assert_eq!(process_environ(1), None);
        }
    }

    #[test]
    fn knows_its_own_process() {
        let me = std::process::id();
        let started = process_start_time(me).unwrap();
        assert!(process_alive(me, None) && process_alive(me, Some(started)));
        // Its pid with another start time: another process.
        assert!(!process_alive(me, Some(started + 1)));
        let now = crate::os::now_ms() / 1000;
        assert!(started_by(me, now) && !started_by(me, now - 400 * 86_400));
        let exe = std::env::current_exe().unwrap();
        assert_eq!(process_image(me), Some(exe.clone()));
        let table = process_table();
        let own = table.get(&me).unwrap();
        let name = exe.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(&own.name), "{} {name}", own.name);
        assert!(table.contains_key(&own.parent));
        trim_heap();
        std::thread::spawn(background_thread).join().unwrap();
    }

    /// A system library by its name loads; a file by its path never does.
    #[test]
    fn loads_system_libraries_by_name_only() {
        assert!(library::Library::load("libc.so.6").is_some());
        assert!(library::Library::load("/usr/lib64/libc.so.6").is_none());
        assert!(library::Library::load("./libc.so.6").is_none());
        let libc = library::Library::load("libc.so.6").unwrap();
        // SAFETY: getpid's C type; called while `libc` is loaded.
        let getpid = unsafe { libc.function::<unsafe extern "C" fn() -> libc::pid_t>("getpid") }.unwrap();
        // SAFETY: as above.
        assert_eq!(unsafe { getpid() }, libc::pid_t::try_from(std::process::id()).unwrap());
        // SAFETY: never called: refused, not the size of a function's address.
        assert!(unsafe { libc.function::<u8>("getpid") }.is_none());
        // SAFETY: never called: not there.
        assert!(unsafe { libc.function::<unsafe extern "C" fn()>("no_such_function_here") }.is_none());
    }

    #[test]
    fn a_process_that_ended_is_not_alive() {
        let mut child = std::process::Command::new("/bin/sh").args(["-c", "exit 0"]).spawn().unwrap();
        let pid = child.id();
        // Ended but not waited for: a zombie, not alive.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while process_alive(pid, None) && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!process_alive(pid, None));
        child.wait().unwrap();
        assert!(!process_alive(pid, None));
        assert!(!process_alive(0, None));
        assert!(started_by(0, 0));
        assert!(process_image(0).is_none());
    }

    #[test]
    fn tells_a_change_in_a_folder() {
        let dir = std::env::temp_dir().join(format!("trayward-folder-watch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let watch = DirWatch::new(&dir).unwrap();
        assert_eq!(watch.wait(std::time::Duration::from_millis(20)), Some(false));
        std::fs::write(dir.join("new.txt"), b"x").unwrap();
        assert_eq!(watch.wait(std::time::Duration::from_secs(10)), Some(true));
        // The folder itself gone: the watch has ended.
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(watch.wait(std::time::Duration::from_secs(10)), None);
        assert!(DirWatch::new(&dir.join("not-there")).is_none());
        // A file is no folder to watch.
        assert!(DirWatch::new(Path::new("/proc/self/stat")).is_none());
    }

    #[test]
    fn reads_inotify_events() {
        let event = |mask: u32, name: &[u8]| {
            let mut e = Vec::new();
            for word in [1u32, mask, 0, name.len() as u32] {
                e.extend_from_slice(&word.to_ne_bytes());
            }
            e.extend_from_slice(name);
            e
        };
        let mut buf = event(libc::IN_CREATE, b"new.txt\0");
        buf.extend(event(libc::IN_MODIFY, b""));
        assert_eq!(event_masks(&buf), libc::IN_CREATE | libc::IN_MODIFY);
        // Cut off in a name: its head counts; in a head: it doesn't.
        assert_eq!(event_masks(buf.get(..20).unwrap()), libc::IN_CREATE);
        assert_eq!(event_masks(buf.get(..8).unwrap()), 0);
        assert_eq!(event_masks(&[]), 0);
    }

    /// Times from outside (a transcript, an answer) can be anything: no overflow.
    #[test]
    fn times_out_of_range_are_no_overflow() {
        for unix in [i64::MIN, -11_644_473_601, i64::MAX] {
            let _ = (utc_offset(unix), local_date(unix), local_time(unix, true));
        }
    }

    #[test]
    fn local_time_in_each_language() {
        let noon = 1_794_398_400; // 2026-11-11T12:00:00Z, a Wednesday
        let offset = utc_offset(noon);
        assert!(offset % 900 == 0 && offset.abs() <= 14 * 3600, "{offset}");
        for choice in [Choice::English, Choice::German, Choice::System] {
            i18n::set(choice);
            let date = local_date(noon);
            assert!(date.starts_with("11") || date.starts_with("12"), "{date}");
            let time = local_time(noon, false);
            assert!(time.len() == 5 && time.chars().any(|c| c.is_ascii_digit()), "{time}");
            let with_day = local_time(noon, true);
            assert!(with_day.ends_with(&time) && with_day.len() > time.len(), "{with_day}");
        }
        i18n::set(Choice::English);
        if offset == 0 {
            assert_eq!((local_date(noon), local_time(noon, true)), ("11 Nov".into(), "Wed 12:00".into()));
            i18n::set(Choice::German);
            assert_eq!(local_time(noon, true), "Mi 12:00");
            assert_eq!(local_date(noon + 120 * 86_400), "11 Mär");
            i18n::set(Choice::English);
        }
        assert!(local_date(noon).contains("Nov"));
    }

    #[test]
    fn knows_the_display_language() {
        let vars = |set: &'static [(&'static str, &'static str)]| {
            move |name: &str| set.iter().find(|(k, _)| *k == name).map(|(_, v)| (*v).to_string())
        };
        assert!(language_is_german(vars(&[("LANG", "de_DE.UTF-8")])));
        assert!(language_is_german(vars(&[("LANGUAGE", "de:en"), ("LANG", "en_US.UTF-8")])));
        // The first one set wins; an empty one is no setting.
        assert!(!language_is_german(vars(&[("LC_ALL", "en_GB.UTF-8"), ("LANG", "de_DE.UTF-8")])));
        assert!(language_is_german(vars(&[("LANGUAGE", ""), ("LC_MESSAGES", "de_AT.UTF-8")])));
        assert!(!language_is_german(vars(&[])));
        // As gettext: LANGUAGE counts only with a locale other than C.
        assert!(!language_is_german(vars(&[("LANGUAGE", "de"), ("LC_ALL", "C")])));
        assert!(!language_is_german(vars(&[("LANGUAGE", "de"), ("LANG", "C.UTF-8")])));
        assert!(!language_is_german(vars(&[("LANGUAGE", "de")])));
        let _ = system_language_is_german();
    }

    #[test]
    fn path_as_it_is_now_is_the_one_it_started_with() {
        assert!(current_path().is_none());
    }
}
