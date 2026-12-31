//! Runs the add-on `trayward-ci` while its switch is on: finds `trayward-ci.exe` next to Trayward's
//! exe, checks that it's the one this version's release signed, starts it without a window and ends
//! it with Trayward. When, and what the settings say, is the core's (`trayward_core::addon`).

use crate::i18n::{f, t};
use crate::{app, self_update};
use std::fs::File;
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use trayward_core::addon::{EXE, Host, Runner, State};
use trayward_core::os::{self, ProcessTree};
use windows::Win32::Foundation::{ERROR_ACCESS_DISABLED_BY_POLICY, ERROR_VIRUS_INFECTED};
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

const TICK: Duration = Duration::from_secs(1);
/// Smart App Control's refusal (`ERROR_SYSTEM_INTEGRITY_POLICY_VIOLATION`).
const BLOCKED: i32 = 4551;
/// The most that's read of what it wrote as an error.
const MAX_SAID: u64 = 4096;

/// Runs it while `on`, on a thread of its own; `send` gets how it stands when that changes.
pub fn spawn(send: impl Fn(State) + Send + 'static, on: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        os::background_thread();
        let mut runner = Runner::default();
        let mut addon = Addon::new();
        let mut last = State::default();
        loop {
            let state = runner.tick(on.load(Ordering::Relaxed), os::steady(), &mut addon);
            if state != last {
                last = state.clone();
                send(state);
            }
            std::thread::sleep(TICK);
        }
    });
}

/// It as it runs, with what it started: dropped, or when Trayward ends, all of it ends.
struct Running {
    child: Child,
    tree: ProcessTree,
}

impl Running {
    fn stop(&mut self) {
        self.tree.stop();
        let _ = self.child.wait();
    }
}

struct Addon {
    exe: PathBuf,
    /// Trayward's own folder, where the release's signed text is kept.
    kept: Option<PathBuf>,
    running: Option<Running>,
}

impl Addon {
    fn new() -> Addon {
        let exe = std::env::current_exe().unwrap_or_default().with_file_name(EXE);
        Addon { exe, kept: os::data_dir(), running: None }
    }
}

impl Host for Addon {
    fn stamp(&self) -> Option<(SystemTime, u64)> {
        let file = std::fs::metadata(&self.exe).ok().filter(std::fs::Metadata::is_file)?;
        Some((file.modified().ok()?, file.len()))
    }

    fn start(&mut self) -> Result<(), String> {
        let kept = self.kept.as_deref().ok_or_else(|| t("Trayward's folder wasn't found").to_string())?;
        let get = &os::http::download;
        let named = self_update::release_file(app::VERSION, EXE, self_update::KEYS, kept, get)?;
        self.running = Some(launch(&self.exe, &named, &[])?);
        Ok(())
    }

    fn ended(&mut self) -> Option<(Option<i32>, String)> {
        let running = self.running.as_mut()?;
        let status = running.child.try_wait().ok()??;
        // What it started may still hold the pipe: that ends first.
        running.stop();
        let mut said = Vec::new();
        if let Some(pipe) = running.child.stderr.take() {
            let _ = pipe.take(MAX_SAID).read_to_end(&mut said);
        }
        self.running = None;
        Some((status.code(), String::from_utf8_lossy(&said).into_owned()))
    }

    fn stop(&mut self) {
        if let Some(mut running) = self.running.take() {
            running.stop();
        }
    }
}

/// The file, open so that nobody can change, replace or rename it meanwhile, if it's the one that
/// was signed.
fn held(exe: &Path, named: &self_update::Named) -> Result<File, String> {
    let cannot = |e: std::io::Error| f("Couldn't read {0}: {1}", &[&EXE, &e]);
    let mut file = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0).open(exe).map_err(cannot)?;
    let mut bytes = Vec::new();
    // One byte more than it should have: a longer file isn't read whole.
    let most = u64::try_from(named.size).unwrap_or(u64::MAX).saturating_add(1);
    (&mut file).take(most).read_to_end(&mut bytes).map_err(cannot)?;
    if named.is(&bytes) {
        Ok(file)
    } else {
        Err(f("Not started: {0} isn't the one released with Trayward {1}", &[&EXE, &app::VERSION]))
    }
}

/// Checks the file and starts it, without a window.
fn launch(exe: &Path, named: &self_update::Named, args: &[&str]) -> Result<Running, String> {
    // Until it runs, which locks the file by itself.
    let _held = held(exe, named)?;
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|e| refused(&e))?;
    match ProcessTree::of(&child).filter(ProcessTree::end_with_us) {
        Some(tree) => Ok(Running { child, tree }),
        None => {
            // It would run on after Trayward: rather not at all.
            let _ = child.kill();
            let _ = child.wait();
            Err(f("Couldn't start {0}: {1}", &[&EXE, &std::io::Error::last_os_error()]))
        }
    }
}

/// Why Windows didn't start it.
fn refused(e: &std::io::Error) -> String {
    let policy = [ERROR_ACCESS_DISABLED_BY_POLICY.0, ERROR_VIRUS_INFECTED.0].map(|code| i32::try_from(code).ok());
    if e.raw_os_error() == Some(BLOCKED) || policy.contains(&e.raw_os_error()) {
        return f("Windows blocks {0} (Smart App Control or a virus scanner)", &[&EXE]);
    }
    f("Couldn't start {0}: {1}", &[&EXE, e])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::self_update::Named;

    /// A copy of a Windows program under the add-on's name, in a folder of its own.
    struct Copy(PathBuf);

    impl Copy {
        fn of(program: &str, test: &str) -> (Copy, Named) {
            let dir = std::env::temp_dir().join(format!("trayward-ci-addon-{test}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let exe = dir.join(EXE);
            std::fs::copy(os::system_program(program).unwrap(), &exe).unwrap();
            let bytes = std::fs::read(&exe).unwrap();
            let named = Named { sha256: os::hex(&os::sha256(&bytes).unwrap()), size: bytes.len() };
            (Copy(exe), named)
        }
    }

    impl Drop for Copy {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    fn addon(exe: &Path, running: Option<Running>) -> Addon {
        Addon { exe: exe.to_path_buf(), kept: None, running }
    }

    #[test]
    fn starts_and_ends_the_signed_file() {
        let (copy, named) = Copy::of("ping.exe", "ends");
        let running = launch(&copy.0, &named, &["-n", "60", "127.0.0.1"]).unwrap();
        let pid = running.child.id();
        let mut host = addon(&copy.0, Some(running));
        assert!(host.ended().is_none() && host.stamp().is_some());
        host.stop();
        assert!(host.running.is_none() && !os::process_alive(pid, None));
        // As when Trayward ends: only the job's handle goes.
        let Running { mut child, tree } = launch(&copy.0, &named, &["-n", "60", "127.0.0.1"]).unwrap();
        assert!(child.try_wait().unwrap().is_none());
        drop(tree);
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while child.try_wait().unwrap().is_none() {
            assert!(std::time::Instant::now() < until, "it runs on");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn hands_on_how_it_ended() {
        let (copy, named) = Copy::of("cmd.exe", "ended");
        let running = launch(&copy.0, &named, &["/d", "/c", "echo why it failed 1>&2 & exit 3"]).unwrap();
        let mut host = addon(&copy.0, Some(running));
        host.running.as_mut().unwrap().child.wait().unwrap();
        let (code, said) = host.ended().unwrap();
        assert_eq!((code, said.trim()), (Some(3), "why it failed"));
        assert!(host.ended().is_none());
    }

    #[test]
    fn starts_no_other_file() {
        crate::i18n::set(crate::i18n::Choice::English);
        let (copy, named) = Copy::of("ping.exe", "other");
        let why = |named: &Named| launch(&copy.0, named, &[]).err().unwrap();
        assert!(why(&Named { sha256: "ab".repeat(32), ..named.clone() }).starts_with("Not started"));
        assert!(why(&Named { size: named.size - 1, ..named.clone() }).starts_with("Not started"));
        // Checked, it can be neither changed nor replaced until it runs.
        let file = held(&copy.0, &named).unwrap();
        assert!(std::fs::write(&copy.0, "MZ").is_err() && std::fs::remove_file(&copy.0).is_err());
        assert!(std::fs::rename(&copy.0, copy.0.with_extension("old")).is_err());
        drop(file);
        std::fs::write(&copy.0, "no program").unwrap();
        let text = Named { sha256: os::hex(&os::sha256(b"no program").unwrap()), size: 10 };
        assert!(why(&text).starts_with("Couldn't start"));
        std::fs::remove_file(&copy.0).unwrap();
        assert!(why(&named).starts_with("Couldn't read") && addon(&copy.0, None).stamp().is_none());
        assert!(refused(&std::io::Error::from_raw_os_error(BLOCKED)).starts_with("Windows blocks"));
    }
}
