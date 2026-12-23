//! Bringing a session's tab in VS Code to the front (Windows). Which window holds a
//! session, and its name, are the core's (`trayward_core::vscode`).
//!
//! 1. Claude Code's VS Code extension writes a lock file per window to
//!    `~/.claude/ide/*.lock` listing its workspace folders (for WSL windows,
//!    in the distribution's `~/.claude`). The folder that contains the
//!    session's working directory tells us the window.
//! 2. Starting VS Code's exe with that folder (or, for WSL, its
//!    `vscode-remote://wsl+<distro>/…` URI) makes VS Code focus the window that
//!    already has it open.
//! 3. `<scheme>://anthropic.claude-code/open?session=<id>` then makes the
//!    extension reveal that session's tab in the focused window.
//!
//! The URI goes to whichever VS Code window is active, and the extension opens
//! a second copy of a session it doesn't have, so step 3 only runs once the
//! right window is known to be in front.

use crate::vscode::{IdeLock, find_folder, folder_by_window, locked, main_pid, read_locks, user_window_title};
use crate::{registry, win};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, GetForegroundWindow, GetWindowThreadProcessId,
};

/// What to switch to, copied from the session.
#[derive(Clone, Debug)]
pub struct Target {
    pub session_id: String,
    pub cwd: String,
    /// VS Code's main process, if a hook reported it.
    pub ide_pid: Option<u32>,
    /// WSL distribution, or `None` for Windows.
    pub distro: Option<String>,
}

/// The URI scheme of this VS Code build (`vscode`, `vscode-insiders`, `cursor`…),
/// read from its `product.json`.
fn url_scheme(exe: &Path) -> String {
    url_protocol(exe).unwrap_or_else(|| "vscode".into())
}

/// The `urlProtocol` in the `product.json` next to `exe`: only VS Code and
/// the editors built on it have one.
fn url_protocol(exe: &Path) -> Option<String> {
    let dir = exe.parent().unwrap_or(Path::new("."));
    let mut candidates = vec![dir.join("resources\\app\\product.json")];
    // Newer builds keep resources in a per-version subfolder.
    if let Ok(entries) = std::fs::read_dir(dir) {
        candidates.extend(entries.flatten().map(|e| e.path().join("resources\\app\\product.json")));
    }
    candidates
        .iter()
        .filter_map(|p| std::fs::read(p).ok())
        .filter_map(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .find_map(|v| v["urlProtocol"].as_str().map(str::to_string))
}

/// The exe of the process `pid`, if it is VS Code (or an editor built on it).
/// The pid comes from a lock file or a hook and may be another program's by
/// now: nothing else is ever started with a session's folder.
fn vscode_exe(pid: u32) -> Result<PathBuf, String> {
    win::process_image(pid)
        .filter(|exe| url_protocol(exe).is_some())
        .ok_or_else(|| crate::i18n::t("Can't find VS Code's exe.").to_string())
}

fn valid_session_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// `vscode-remote://wsl+<distro><folder>`, percent-encoding what URIs don't allow.
fn wsl_folder_uri(distro: &str, folder: &str) -> String {
    let encode = |s: &str, keep_slash: bool| -> String {
        s.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
                b'/' if keep_slash => "/".into(),
                _ => format!("%{b:02X}"),
            })
            .collect()
    };
    format!("vscode-remote://wsl+{}{}", encode(distro, false), encode(folder, true))
}

/// Starts VS Code's exe like a second instance: it hands the arguments to the
/// running VS Code and exits. Environment variables that would redirect it
/// (e.g. when this app was started from a VS Code terminal) are cleared.
fn launch(exe: &Path, args: &[&str]) -> Result<Child, String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd.creation_flags(CREATE_NO_WINDOW);
    for (key, _) in std::env::vars_os() {
        let k = key.to_string_lossy().to_uppercase();
        if k.starts_with("VSCODE_") || k.starts_with("ELECTRON_") {
            cmd.env_remove(&key);
        }
    }
    cmd.spawn().map_err(|e| crate::i18n::f("Couldn't start VS Code: {0}", &[&e]))
}

fn wait(mut child: Child, timeout: Duration) {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
}

fn foreground_pid() -> u32 {
    let mut pid = 0u32;
    // SAFETY: plain queries with a valid out-pointer.
    unsafe {
        let hwnd = GetForegroundWindow();
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

/// Switches to the session. Blocking; run it off the UI thread.
/// `config_dir` is Claude Code's config folder on Windows.
pub fn switch_to(config_dir: &Path, target: &Target) -> Result<(), String> {
    if !valid_session_id(&target.session_id) {
        return Err(crate::i18n::t("Unexpected session id.").into());
    }
    let (main_pid, exe, folder_arg): (u32, PathBuf, Vec<String>) = match &target.distro {
        None => {
            let locks: Vec<IdeLock> = read_locks(config_dir, true)
                .into_iter()
                .filter(|l| target.ide_pid.is_none_or(|p| p == l.pid))
                .collect();
            let (pid, folder) = if locked(&locks, &target.cwd) {
                let (lock, folder) = find_folder(&locks, &target.cwd, true)?;
                (lock.pid, folder.to_string())
            } else {
                // No lock: find the window by its title.
                let missing = find_folder(&locks, &target.cwd, true).err().unwrap_or_default();
                let pid = target.ide_pid.filter(|p| vscode_exe(*p).is_ok()).or_else(main_pid).ok_or(missing.clone())?;
                let folder = folder_by_window(
                    pid,
                    &target.cwd,
                    user_window_title(&vscode_exe(pid)?.to_string_lossy()).as_deref(),
                )
                .ok_or(missing)?;
                (pid, folder)
            };
            (pid, vscode_exe(pid)?, vec![folder])
        }
        Some(distro) => {
            let locks: Vec<IdeLock> =
                registry::wsl_sources(distro).iter().flat_map(|s| read_locks(&s.config_dir, false)).collect();
            let (_, folder) = find_folder(&locks, &target.cwd, true)?;
            // WSL locks name the VS Code server inside Linux; the window belongs to VS Code on Windows.
            let pid = main_pid().ok_or(crate::i18n::t("VS Code isn't running."))?;
            (pid, vscode_exe(pid)?, vec!["--folder-uri".into(), wsl_folder_uri(distro, folder)])
        }
    };

    // We were just clicked, so we may hand the foreground on to VS Code.
    // SAFETY: plain call; failure only means VS Code may flash instead.
    let _ = unsafe { AllowSetForegroundWindow(main_pid) };
    let args: Vec<&str> = folder_arg.iter().map(String::as_str).collect();
    wait(launch(&exe, &args)?, Duration::from_secs(10));

    // Wait until a VS Code window is in front and give VS Code a moment to
    // register which window is active before handing it the URI.
    let start = Instant::now();
    while foreground_pid() != main_pid {
        if start.elapsed() > Duration::from_secs(3) {
            return Err(crate::i18n::t("VS Code didn't come to the front.").into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(350));

    let url = format!("{}://anthropic.claude-code/open?session={}", url_scheme(&exe), target.session_id);
    wait(launch(&exe, &["--open-url", "--", &url])?, Duration::from_secs(10));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_wsl_uris() {
        assert_eq!(wsl_folder_uri("Ubuntu", "/home/user/my dev"), "vscode-remote://wsl+Ubuntu/home/user/my%20dev");
    }

    #[test]
    fn validates_session_ids() {
        assert!(valid_session_id("f8c204e9-e61a-4ee6-8037-3c078f9b9953"));
        assert!(!valid_session_id(""));
        assert!(!valid_session_id("abc&prompt=rm"));
    }

    /// A folder of its own in the temp folder, removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!("trayward-vscode-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A pid no process has (Windows' pids are multiples of 4).
    const NO_PROCESS: u32 = u32::MAX - 2;

    #[test]
    fn reads_the_url_scheme_of_an_editor() {
        let dir = TempDir::new("product");
        let exe = dir.0.join("Code.exe");
        // None: VS Code's own.
        assert_eq!(url_protocol(&exe), None);
        assert_eq!(url_scheme(&exe), "vscode");
        // Newer builds keep it in a folder per version.
        let versioned = dir.0.join(r"1a2b3c\resources\app");
        std::fs::create_dir_all(&versioned).unwrap();
        std::fs::write(versioned.join("product.json"), r#"{"nameShort":"Code","urlProtocol":"vscode-insiders"}"#)
            .unwrap();
        assert_eq!(url_scheme(&exe), "vscode-insiders");
        let direct = dir.0.join(r"resources\app");
        std::fs::create_dir_all(&direct).unwrap();
        std::fs::write(direct.join("product.json"), r#"{"urlProtocol":"cursor"}"#).unwrap();
        assert_eq!(url_scheme(&exe), "cursor");
        // This test isn't VS Code; a process that isn't there neither.
        assert!(vscode_exe(std::process::id()).is_err());
        assert!(vscode_exe(NO_PROCESS).is_err());
    }

    #[test]
    fn switches_only_to_a_session_id() {
        let target = Target { session_id: "x&y".into(), cwd: r"c:\dev".into(), ide_pid: None, distro: None };
        assert!(switch_to(Path::new("nowhere"), &target).unwrap_err().contains("session id"));
        // The window in front belongs to some process (none in a session without a desktop).
        let _ = foreground_pid();
    }

    /// A folder no VS Code window holds (no lock, no window with its name): nothing is
    /// started, it says so.
    #[test]
    fn says_when_no_window_holds_the_folder() {
        let dir = TempDir::new("no-window");
        let cwd = dir.0.join("not-open-anywhere").display().to_string();
        let target = Target { session_id: "f8c2-04e9".into(), cwd, ide_pid: Some(NO_PROCESS), distro: None };
        assert!(switch_to(&dir.0, &target).is_err());
    }

    /// The helper VS Code is started as: waited for while it runs, stopped when it
    /// takes too long.
    #[test]
    fn waits_for_what_it_started() {
        let cmd = trayward_core::os::system_program("cmd.exe").unwrap();
        let started = Instant::now();
        wait(launch(&cmd, &["/c", "exit 0"]).unwrap(), Duration::from_secs(10));
        assert!(started.elapsed() < Duration::from_secs(10));
        // Pings for seconds: stopped after a moment.
        let started = Instant::now();
        wait(launch(&cmd, &["/c", "ping -n 30 127.0.0.1"]).unwrap(), Duration::from_millis(200));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(launch(&missing_program(), &[]).is_err());
    }

    fn missing_program() -> PathBuf {
        std::env::temp_dir().join(format!("trayward-no-program-{}.exe", std::process::id()))
    }
}
