//! Windows: processes (ToolHelp, process times), local time and its formats
//! in the user's language, the display language, HTTPS over WinHTTP, TLS
//! over SChannel, certificates and keys (CNG), an exclusive listening port (Winsock),
//! randomness and hashing.

use super::ProcEntry;
use std::collections::HashMap;
use std::path::PathBuf;
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, FILETIME, HANDLE, SYSTEMTIME};
use windows::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::core::{PCWSTR, PWSTR, w};

pub mod cert;
pub mod crypto;

/// What the core says of this system: its name, where its programs are, how a tool is installed.
pub mod system {
    use std::path::PathBuf;

    /// Its name, as the storage page calls this PC's own Claude Code folder next to WSL's.
    pub fn name() -> String {
        "Windows".to_string()
    }

    /// VS Code's main programs, by the name the process list has for them: stable, Insiders.
    pub const VSCODE_PROGRAMS: [&str; 2] = ["Code.exe", "Code - Insiders.exe"];

    /// Where GnuPG is installed when git doesn't say: Gpg4win's folders.
    pub fn gpg_folders() -> Vec<PathBuf> {
        ["ProgramFiles", "ProgramFiles(x86)"]
            .iter()
            .filter_map(std::env::var_os)
            .map(|p| PathBuf::from(p).join("GnuPG").join("bin"))
            .collect()
    }

    /// Whether a missing tool is installed with winget (else: from the system's packages).
    pub const WINGET: bool = true;

    /// Where a program `name` would be installed (the demo's made-up tools).
    pub fn program_path(name: &str) -> String {
        format!(r"C:\Program Files\{name}\{name}.exe")
    }

    /// The variable that names the user's home folder.
    pub const HOME_VAR: &str = "USERPROFILE";

    /// What a program's name may end in, in the order they're tried.
    pub const PROGRAM_EXTENSIONS: &[&str] = &[".exe", ".cmd", ".bat"];

    /// The PC's name on the network, as the system says it.
    pub fn host_name() -> Option<String> {
        std::env::var("COMPUTERNAME").ok()
    }
}
pub mod http;
pub mod net;
pub mod secret;
pub mod tls;

/// PATH as the registry has it now: the user's folders, then the system's (with
/// `%VARIABLES%` expanded). A tool installed after Trayward started is in it,
/// though not in the PATH Trayward got when it started.
pub fn current_path() -> Option<std::ffi::OsString> {
    use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let read = |root: HKEY, key: PCWSTR| -> Option<String> {
        let mut size = 0u32;
        // SAFETY: first the size, then the value into a buffer of that size; both
        // calls get pointers to live values.
        unsafe {
            RegGetValueW(root, key, w!("Path"), RRF_RT_REG_SZ, None, None, Some(&mut size)).ok().ok()?;
            let mut buf = vec![0u16; (size as usize).div_ceil(2)];
            let data = Some(buf.as_mut_ptr().cast());
            RegGetValueW(root, key, w!("Path"), RRF_RT_REG_SZ, None, data, Some(&mut size)).ok().ok()?;
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(buf.get(..len).unwrap_or_default()))
        }
    };
    let user = read(HKEY_CURRENT_USER, w!("Environment"));
    let system = read(HKEY_LOCAL_MACHINE, w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"));
    let both: Vec<String> = [user, system].into_iter().flatten().filter(|p| !p.is_empty()).collect();
    (!both.is_empty()).then(|| both.join(";").into())
}

/// Closes a kernel handle when dropped.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: we own the handle and close it exactly once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn open_process(pid: u32) -> windows::core::Result<OwnedHandle> {
    // SAFETY: plain query-only open; the handle is closed by OwnedHandle.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.map(OwnedHandle)
}

fn filetime_u64(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

fn creation_time(h: &OwnedHandle) -> Option<u64> {
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // SAFETY: valid handle and out-pointers.
    unsafe { GetProcessTimes(h.0, &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;
    Some(filetime_u64(created))
}

/// The processes that have the file `path` open, as Windows' Restart Manager knows them (it's
/// only asked; it never closes anything here). None when it can't say.
pub fn file_users(path: &std::path::Path) -> Option<Vec<u32>> {
    use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows::Win32::System::RestartManager::{
        CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources, RmStartSession,
    };
    struct Session(u32);
    impl Drop for Session {
        fn drop(&mut self) {
            // SAFETY: the session was started below and is ended once.
            let _ = unsafe { RmEndSession(self.0) };
        }
    }
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    let mut handle = 0u32;
    // SAFETY: the key's buffer has the size the function asks for.
    if unsafe { RmStartSession(&mut handle, None, PWSTR(key.as_mut_ptr())) } != ERROR_SUCCESS {
        return None;
    }
    let session = Session(handle);
    let name = windows::core::HSTRING::from(path);
    // SAFETY: the name outlives the call.
    if unsafe { RmRegisterResources(session.0, Some(&[PCWSTR(name.as_ptr())]), None, None) } != ERROR_SUCCESS {
        return None;
    }
    let mut found = vec![RM_PROCESS_INFO::default(); 8];
    // Another process may open it between two calls: a few tries.
    for _ in 0..3 {
        let (mut needed, mut count, mut why) = (0u32, found.len() as u32, 0u32);
        // SAFETY: `count` says how many entries the buffer holds.
        let r = unsafe { RmGetList(session.0, &mut needed, &mut count, Some(found.as_mut_ptr()), &mut why) };
        if r == ERROR_SUCCESS {
            return Some(found.iter().take(count as usize).map(|p| p.Process.dwProcessId).collect());
        }
        if r != ERROR_MORE_DATA {
            return None;
        }
        found.resize(needed as usize + 4, RM_PROCESS_INFO::default());
    }
    None
}

/// A process's environment: not read on Windows (only Linux's terminals are found by it).
pub fn process_environ(_pid: u32) -> Option<Vec<u8>> {
    None
}

/// A process and its parents with their terminals: Linux's only.
pub fn process_ancestors(_pid: u32) -> Vec<super::Ancestor> {
    Vec::new()
}

/// When the process started (FILETIME ticks). Together with the pid this
/// identifies a process even after Windows reuses the pid.
pub fn process_start_time(pid: u32) -> Option<u64> {
    creation_time(&open_process(pid).ok()?)
}

/// Whether the process `pid` is still running and, if `started` is given,
/// is the same process that started then (not a later one with a reused pid).
/// A process we may not inspect counts as alive when nothing more is known of
/// it. With `started` it doesn't: that came from a process of the user's own,
/// which can be inspected, so this is another one with its pid (after a restart
/// of the PC, a service's).
pub fn process_alive(pid: u32, started: Option<u64>) -> bool {
    if crate::demo::active() && pid >= crate::demo::PID_BASE {
        return true;
    }
    let h = match open_process(pid) {
        Ok(h) => h,
        Err(e) => return started.is_none() && e.code() == ERROR_ACCESS_DENIED.to_hresult(),
    };
    const STILL_ACTIVE: u32 = 259;
    let mut code = 0u32;
    // SAFETY: valid handle and out-pointer.
    if unsafe { GetExitCodeProcess(h.0, &mut code) }.is_err() {
        return true;
    }
    if code != STILL_ACTIVE {
        return false;
    }
    match started {
        Some(s) => creation_time(&h).is_none_or(|c| c == s),
        None => true,
    }
}

/// When the process `pid` started, in unix seconds.
pub fn process_started(pid: u32) -> Option<i64> {
    // FILETIME ticks (100 ns since 1601) to unix seconds.
    process_start_time(pid).map(|t| (t / 10_000_000) as i64 - 11_644_473_600)
}

/// The titles of the visible top-level windows of process `pid`.
pub fn window_titles(pid: u32) -> Vec<String> {
    windows_of(pid).into_iter().map(|(_, title)| title).collect()
}

/// The visible top-level windows of process `pid` that have a title: handle and title.
pub fn windows_of(pid: u32) -> Vec<(isize, String)> {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };
    struct Find {
        pid: u32,
        titles: Vec<(isize, String)>,
    }
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> windows::core::BOOL {
        // SAFETY: `lp` points to the `Find` below, alive for the whole EnumWindows call.
        let find = unsafe { &mut *(lp.0 as *mut Find) };
        let mut owner = 0u32;
        let mut buf = [0u16; 512];
        // SAFETY: plain queries with valid out-pointers; the title comes from
        // the window's cached caption, without sending it a message.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut owner));
            if owner == find.pid && IsWindowVisible(hwnd).as_bool() {
                let len = GetWindowTextW(hwnd, &mut buf);
                if len > 0 {
                    let title = buf.get(..usize::try_from(len).unwrap_or(0)).unwrap_or_default();
                    find.titles.push((hwnd.0 as isize, String::from_utf16_lossy(title)));
                }
            }
        }
        true.into()
    }
    let mut find = Find { pid, titles: Vec::new() };
    // SAFETY: the callback only uses `find` during this call.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut find as *mut Find as isize)) };
    find.titles
}

/// A system library loaded at run time (see `os::sqlite`), from the Windows folder only.
pub mod library {
    use windows::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    use windows::core::{HSTRING, PCSTR};

    /// A loaded library, unloaded when dropped.
    pub struct Library(HMODULE);

    impl Library {
        /// Loads `name` (`winsqlite3.dll`) from System32, never from the exe's folder.
        pub fn load(name: &str) -> Option<Library> {
            // SAFETY: loads a system DLL from System32 only.
            unsafe { LoadLibraryExW(&HSTRING::from(name), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok().map(Library)
        }

        /// The address of the function `name`; the caller gives it its documented type.
        pub fn symbol(&self, name: &str) -> Option<*const ()> {
            let name = std::ffi::CString::new(name).ok()?;
            // SAFETY: the library is loaded and `name` ends in a nul.
            let f = unsafe { GetProcAddress(self.0, PCSTR(name.as_ptr().cast())) }?;
            Some(f as *const ())
        }
    }

    impl Drop for Library {
        fn drop(&mut self) {
            // SAFETY: we loaded it, and nothing of it is used after the drop.
            let _ = unsafe { FreeLibrary(self.0) };
        }
    }
}

/// Full path of a running process's executable.
pub fn process_image(pid: u32) -> Option<PathBuf> {
    let h = open_process(pid).ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: buffer and length describe valid memory.
    unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    Some(PathBuf::from(String::from_utf16_lossy(buf.get(..len as usize)?)))
}

/// A snapshot of all processes: pid -> parent pid and exe name.
pub fn process_table() -> HashMap<u32, ProcEntry> {
    let mut table = HashMap::new();
    // SAFETY: snapshot handle is closed by OwnedHandle; the entry struct is sized correctly.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return table;
        };
        let snap = OwnedHandle(snap);
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap.0, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            table.insert(
                e.th32ProcessID,
                ProcEntry {
                    parent: e.th32ParentProcessID,
                    name: String::from_utf16_lossy(e.szExeFile.get(..len).unwrap_or(&e.szExeFile)),
                },
            );
            ok = Process32NextW(snap.0, &mut e).is_ok();
        }
    }
    table
}

/// Gives memory freed on the process heap back to Windows.
pub fn trim_heap() {
    use windows::Win32::System::Memory::{GetProcessHeap, HEAP_FLAGS, HeapCompact};
    // SAFETY: the process heap, which lives as long as the process.
    unsafe {
        if let Ok(heap) = GetProcessHeap() {
            HeapCompact(heap, HEAP_FLAGS(0));
        }
    }
}

/// Changes in a folder (files added, removed, renamed or written), told by
/// Windows: a thread waiting on it costs nothing until something changes.
pub struct DirWatch(HANDLE);

impl DirWatch {
    /// Watches `dir` (not its subfolders); `None` if it can't be watched.
    pub fn new(dir: &std::path::Path) -> Option<Self> {
        use windows::Win32::Storage::FileSystem::{
            FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
            FindFirstChangeNotificationW,
        };
        let path = windows::core::HSTRING::from(dir.as_os_str());
        let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
        // SAFETY: a valid wide string; the handle is closed in Drop.
        unsafe { FindFirstChangeNotificationW(&path, false, what) }.ok().map(Self)
    }

    /// Waits up to `timeout` for a change: whether one came, or `None` once the folder
    /// can't be watched any more (gone, say): watch it anew.
    pub fn wait(&self, timeout: std::time::Duration) -> Option<bool> {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::Storage::FileSystem::FindNextChangeNotification;
        use windows::Win32::System::Threading::WaitForSingleObject;
        let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: our own change handle, open until Drop.
        if unsafe { WaitForSingleObject(self.0, ms) } != WAIT_OBJECT_0 {
            return Some(false);
        }
        // SAFETY: as above; asks for the next change. Without it the handle stays
        // signalled: every wait would end at once.
        unsafe { FindNextChangeNotification(self.0) }.ok().map(|()| true)
    }
}

impl Drop for DirWatch {
    fn drop(&mut self) {
        use windows::Win32::Storage::FileSystem::FindCloseChangeNotification;
        // SAFETY: our own change handle, closed exactly once.
        let _ = unsafe { FindCloseChangeNotification(self.0) };
    }
}

// SAFETY: a change handle may be waited on and closed from any thread.
unsafe impl Send for DirWatch {}

/// A program and what it starts (the program a `.cmd` wrapper runs, say), in a job
/// object: stopped together when it takes too long. What it started before it was
/// put in isn't in it: it's put in right after it starts.
pub struct ProcessTree(HANDLE);

impl ProcessTree {
    /// `child` and what it starts from now on; `None` if Windows won't.
    pub fn of(child: &std::process::Child) -> Option<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
        // SAFETY: an unnamed job with default security; closed in Drop.
        let tree = Self(unsafe { CreateJobObjectW(None, PCWSTR::null()) }.ok()?);
        // SAFETY: both handles are open: the job's ours, the child's until it's waited for.
        unsafe { AssignProcessToJobObject(tree.0, HANDLE(child.as_raw_handle())) }.ok()?;
        Some(tree)
    }

    /// From now on it ends with this program, however that ends: once nobody holds the job, Windows
    /// ends what's in it. Whether that worked.
    pub fn end_with_us(&self) -> bool {
        use windows::Win32::System::JobObjects::{
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = u32::try_from(size_of_val(&limits)).unwrap_or(0);
        // SAFETY: our own job handle; the pointer is to `limits`, of the size given, only read.
        unsafe { SetInformationJobObject(self.0, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size) }
            .is_ok()
    }

    /// Ends every process in it.
    pub fn stop(&self) {
        use windows::Win32::System::JobObjects::TerminateJobObject;
        // SAFETY: our own job handle, open until Drop.
        let _ = unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        // SAFETY: our own job handle, closed exactly once. Closing it ends what's in it only after
        // `end_with_us`.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Lowers the calling thread's CPU and disk priority, for long background work.
pub fn background_thread() {
    // SAFETY: the pseudo handle of the calling thread.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
}

/// `unix` (seconds) as a FILETIME (100 ns since 1601); out of its range, its first or last time.
fn filetime(unix: i64) -> FILETIME {
    let ticks = (unix.saturating_add(11_644_473_600).max(0) as u64).saturating_mul(10_000_000);
    FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 }
}

/// Offset of local time from UTC at `unix`, in seconds (e.g. 3600 in CET).
pub fn utc_offset(unix: i64) -> i64 {
    let ft = filetime(unix);
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: pointers refer to live stack values.
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err()
            || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err()
        {
            return 0;
        }
    }
    let l = |v: u16| i64::from(v);
    let local_secs = crate::timefmt::days_from_civil(l(local.wYear), l(local.wMonth), l(local.wDay)) * 86_400
        + l(local.wHour) * 3600
        + l(local.wMinute) * 60
        + l(local.wSecond);
    local_secs.saturating_sub(unix)
}

/// The local date as `d MMM`, e.g. `11 Nov` (month names in the user's language).
pub fn local_date(unix: i64) -> String {
    let ft = filetime(unix);
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    let mut buf = [0u16; 64];
    // SAFETY: all pointers refer to live stack values; buffers are sized.
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err()
            || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err()
        {
            return String::new();
        }
        let n =
            GetDateFormatEx(locale(), Default::default(), Some(&local), w!("d MMM"), Some(&mut buf), PCWSTR::null());
        written(&buf, n)
    }
}

/// What a Windows call wrote into `buf`: `n` characters, the last of them the end mark.
fn written(buf: &[u16], n: i32) -> String {
    let text = usize::try_from(n).ok().and_then(|n| buf.get(..n.checked_sub(1)?));
    String::from_utf16_lossy(text.unwrap_or_default())
}

/// Local wall-clock time in the user's format, optionally with the weekday:
/// `14:10` or `Thu 14:10`.
pub fn local_time(unix: i64, with_day: bool) -> String {
    let ft = filetime(unix);
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    let mut buf = [0u16; 64];
    let mut out = String::new();
    // SAFETY: all pointers refer to live stack values; buffers are sized.
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err()
            || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err()
        {
            return out;
        }
        if with_day {
            let n =
                GetDateFormatEx(locale(), Default::default(), Some(&local), w!("ddd"), Some(&mut buf), PCWSTR::null());
            if n > 1 {
                out = written(&buf, n) + " ";
            }
        }
        let n = GetTimeFormatEx(locale(), TIME_NOSECONDS, Some(&local), PCWSTR::null(), Some(&mut buf));
        out += &written(&buf, n);
    }
    out
}

/// The locale for dates and times: the user's own with the system language,
/// else one that matches the chosen language.
fn locale() -> PCWSTR {
    use crate::i18n::Choice;
    match crate::i18n::choice() {
        Choice::System => PCWSTR::null(),
        Choice::English => w!("en-GB"),
        Choice::German => w!("de-DE"),
    }
}

/// Windows' display language is German.
pub fn system_language_is_german() -> bool {
    // SAFETY: plain query.
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    // The primary language is the low 10 bits; 0x07 is German.
    id & 0x3FF == 0x07
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};
    use crate::os::started_by;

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
        assert_eq!(
            process_image(me).and_then(|p| p.file_name().map(ToOwned::to_owned)),
            exe.file_name().map(Into::into)
        );
        let table = process_table();
        let own = table.get(&me).unwrap();
        assert!(exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case(&own.name)), "{}", own.name);
        assert!(table.contains_key(&own.parent) || own.parent != 0);
        trim_heap();
        std::thread::spawn(background_thread).join().unwrap();
    }

    #[test]
    fn a_process_that_ended_is_not_alive() {
        let mut child = std::process::Command::new(env!("CARGO"))
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        // Still known to Windows (the handle is open), but ended.
        assert!(!process_alive(pid, None));
        drop(child);
        // The idle process is no process to open; an unknown start counts as yes.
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
        drop(watch);
        assert!(DirWatch::new(&dir.join("not-there")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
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
        let noon = 1_794_398_400; // 2026-11-11T12:00:00Z
        let offset = utc_offset(noon);
        assert!(offset % 900 == 0 && offset.abs() <= 14 * 3600, "{offset}");
        for choice in [Choice::English, Choice::German, Choice::System] {
            i18n::set(choice);
            let date = local_date(noon);
            assert!(date.starts_with("11") || date.starts_with("12"), "{date}");
            let time = local_time(noon, false);
            assert!(time.chars().any(|c| c.is_ascii_digit()), "{time}");
            let with_day = local_time(noon, true);
            assert!(with_day.ends_with(&time) && with_day.len() > time.len(), "{with_day}");
        }
        i18n::set(Choice::English);
        assert!(local_date(noon).contains("Nov"));
        // A time Windows can't take: nothing, rather than a wrong date.
        let far = 1_000_000_000_000;
        assert_eq!((utc_offset(far), local_date(far), local_time(far, true)), (0, String::new(), String::new()));
        let _ = system_language_is_german();
    }

    #[test]
    fn reads_what_windows_wrote() {
        let buf = [u16::from(b'1'), u16::from(b'4'), 0, 0];
        assert_eq!(written(&buf, 3), "14");
        assert_eq!(written(&buf, 0), "");
        assert_eq!(written(&buf, 9), "");
        assert_eq!(filetime_u64(FILETIME { dwLowDateTime: 2, dwHighDateTime: 1 }), (1 << 32) | 2);
    }

    /// PATH from the registry: the system's folders are in it, their variables expanded.
    #[test]
    fn reads_path_as_it_is_now() {
        let path = super::current_path().unwrap().to_string_lossy().to_lowercase();
        assert!(path.contains(r"\system32"), "{path}");
        assert!(!path.contains("%system"), "{path}");
    }
}
