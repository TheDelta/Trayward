//! Updating itself (Settings → About): the exe on disk is swapped for the new one, and the old one
//! stays until the new one runs. What a release has to show first is the core's (`self_update`).
//!
//! A running exe can be renamed but not replaced. So the new one is written next to it, the
//! running one is renamed to `trayward.update-old.exe`, and the new one takes its name. The old
//! one is then started once more, as a helper without a window ([`ARG`]): it waits until the app
//! has ended, starts the new version and watches it. When that doesn't come up (it crashes, or
//! Windows blocks it: Smart App Control does that to unsigned programs), the helper puts the old
//! exe back and starts that, which says so in the settings.

use crate::app;
use crate::i18n::f;
use crate::self_update::{self, Named, Place};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The argument Trayward starts the helper with: then the version, then what the app itself was
/// started with. Only this same version ever reads it.
pub const ARG: &str = "trayward-update";
/// The argument the old version is started with again when the new one didn't come up: then the
/// new one's version.
const FAILED: &str = "trayward-update-failed";

/// This process's end of the pipe to the helper. A static is never dropped, so the pipe closes when
/// the process ends and not before: that's what the helper waits for.
static HELPERS: Mutex<Vec<ChildStdin>> = Mutex::new(Vec::new());

/// The exe, and the names of the new and the old one next to it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Files {
    exe: PathBuf,
    new: PathBuf,
    old: PathBuf,
}

impl Files {
    fn of(exe: &Path) -> Files {
        let beside = |what: &str| {
            let stem = exe.file_stem().unwrap_or_default().to_string_lossy();
            exe.with_file_name(format!("{stem}.update-{what}.exe"))
        };
        Files { exe: exe.to_path_buf(), new: beside("new"), old: beside("old") }
    }

    fn mine() -> Option<Files> {
        std::env::current_exe().ok().map(|exe| Files::of(&exe))
    }
}

/// A new version, checked and written next to the exe, ready to take its place.
#[derive(Debug)]
pub struct Ready {
    pub version: String,
    named: Named,
    files: Files,
}

/// How updating itself stands.
#[derive(Default)]
pub struct State {
    /// Downloading right now; whether the user asked for it (else it waits for a quiet moment).
    pub busy: Option<bool>,
    pub ready: Option<Ready>,
    /// Why the last try failed.
    pub error: Option<String>,
    /// The version last tried by itself, and when.
    pub tried: Option<(String, Instant)>,
    /// What an update before left behind was looked for.
    pub tidied: bool,
}

/// How this copy gets its updates. Looked up once: it asks the disk.
pub fn place() -> Place {
    static PLACE: std::sync::OnceLock<Place> = std::sync::OnceLock::new();
    *PLACE.get_or_init(|| {
        let Some(files) = Files::mine() else { return Place::Locked };
        // Links followed: winget starts it through one.
        let real = std::fs::canonicalize(&files.exe).unwrap_or_else(|_| files.exe.clone());
        let writable = !crate::demo::active() && can_write(&files.new);
        Place::of(&real.to_string_lossy(), writable)
    })
}

/// Whether files can be made in the folder of `path` (which isn't there yet, or left over).
fn can_write(path: &Path) -> bool {
    let probe = path.with_extension("probe");
    let made = std::fs::File::create(&probe).is_ok();
    made && std::fs::remove_file(&probe).is_ok()
}

/// Whether the settings offer updating from here (the demo shows how that looks).
pub fn offered() -> bool {
    crate::demo::active() || (self_update::ready() && place() == Place::Own)
}

/// What the settings say when it isn't offered, and why.
pub fn why_not() -> Option<String> {
    if crate::demo::active() || !self_update::ready() { None } else { self_update::why_not(place()) }
}

/// Downloads `version`, checks it and writes it next to the exe (blocking).
pub fn fetch(version: &str) -> Result<Ready, String> {
    let (named, exe) = self_update::download(version, self_update::KEYS, &trayward_core::os::http::download)?;
    let files = Files::mine().ok_or_else(|| cannot_write(&"?"))?;
    write(&files, &exe)?;
    Ok(Ready { version: version.to_string(), named, files })
}

fn cannot_write(e: &dyn std::fmt::Display) -> String {
    f("Couldn't write the new version: {0}", &[&e])
}

fn write(files: &Files, exe: &[u8]) -> Result<(), String> {
    // On disk before it's used: `replace_file` syncs it.
    trayward_core::os::replace_file(&files.new, &files.new.with_extension("part"), exe).map_err(|e| cannot_write(&e))
}

impl Ready {
    /// Puts the new exe in the old one's place. When that fails, everything is as before.
    pub fn swap(&self) -> Result<(), String> {
        let Files { exe, new, old } = &self.files;
        // Still the file that was checked, however long ago that was.
        if !std::fs::read(new).is_ok_and(|bytes| self.named.is(&bytes)) {
            return Err(cannot_write(&crate::i18n::t("the downloaded file changed")));
        }
        std::fs::rename(exe, old).map_err(|e| cannot_write(&e))?;
        std::fs::rename(new, exe).map_err(|e| {
            let _ = std::fs::rename(old, exe);
            cannot_write(&e)
        })
    }

    /// Starts the helper that starts the new version once this process has ended. When that
    /// fails, the old exe is back.
    pub fn hand_over(&self) -> Result<(), String> {
        let args = std::env::args().skip(1).filter(|a| a == "--demo");
        let started = start(&self.files.old, [ARG.to_string(), self.version.clone()].into_iter().chain(args), true);
        match started {
            Ok(mut helper) => {
                HELPERS.lock().unwrap_or_else(PoisonError::into_inner).extend(helper.stdin.take());
                Ok(())
            }
            Err(e) => {
                put_back(&self.files);
                Err(cannot_write(&e))
            }
        }
    }
}

fn start(exe: &Path, args: impl IntoIterator<Item = String>, piped: bool) -> std::io::Result<Child> {
    Command::new(exe)
        .args(args)
        .stdin(if piped { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// The old exe under its own name again. The new one may be locked for a moment (a virus scanner
/// reads it): tried for a few seconds.
fn put_back(files: &Files) -> bool {
    for _ in 0..50 {
        // Out of the way first: renaming works where deleting doesn't yet.
        let _ = std::fs::rename(&files.exe, &files.new);
        if !files.exe.exists() && std::fs::rename(&files.old, &files.exe).is_ok() {
            let _ = std::fs::remove_file(&files.new);
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// How long the helper waits: for the app to end, for the new one's window, and how long that
/// one has to stay up.
struct Limits {
    end: Duration,
    start: Duration,
    settle: Duration,
}

const LIMITS: Limits =
    Limits { end: Duration::from_secs(60), start: Duration::from_secs(30), settle: Duration::from_secs(10) };

/// A program the helper started, as it watches it.
trait Watched {
    /// Whether its (hidden) control window is there.
    fn shows(&self) -> bool;
    /// Whether it ended, and if so, whether in good order (closed by the user, say).
    fn ended(&mut self) -> Option<bool>;
    fn stop(&mut self);
    /// How long ago it was started.
    fn age(&self) -> Duration;
    /// Waits a moment before the next look.
    fn pause(&mut self);
}

struct App {
    child: Child,
    started: Instant,
    demo: bool,
}

impl Watched for App {
    fn shows(&self) -> bool {
        app::control_windows(self.demo).contains(&self.child.id())
    }

    fn ended(&mut self) -> Option<bool> {
        self.child.try_wait().ok().flatten().map(|status| status.success())
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn age(&self) -> Duration {
        self.started.elapsed()
    }

    fn pause(&mut self) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether `app` comes up: its window shows in time, and it stays. One that never shows is
/// stopped.
fn comes_up(app: &mut impl Watched, limits: &Limits) -> bool {
    let mut shown: Option<Duration> = None;
    loop {
        if shown.is_none() && app.shows() {
            shown = Some(app.age());
        }
        if let Some(in_order) = app.ended() {
            return in_order && shown.is_some();
        }
        match shown {
            Some(at) if app.age().saturating_sub(at) >= limits.settle => return true,
            None if app.age() >= limits.start => {
                app.stop();
                return false;
            }
            _ => app.pause(),
        }
    }
}

/// The helper: `args` are the version and what the app was started with. Its exe is the old
/// one's, renamed.
pub fn helper(args: &[String]) -> i32 {
    let (Some((version, app_args)), Some(files)) = (args.split_first(), from_old()) else { return 2 };
    // The app's end closes this pipe.
    let (done, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
        let _ = done.send(());
    });
    if ended.recv_timeout(LIMITS.end).is_err() {
        // It's still running, so nothing can be started: the exe of what runs is put back.
        put_back(&files);
        return 1;
    }
    let demo = app_args.first().is_some_and(|a| a == "--demo");
    let new = start(&files.exe, app_args.iter().cloned(), false);
    if new.is_ok_and(|child| comes_up(&mut App { child, started: Instant::now(), demo }, &LIMITS)) {
        return 0;
    }
    if !put_back(&files) {
        return 1;
    }
    let again = app_args.iter().cloned().chain([FAILED.to_string(), version.clone()]);
    i32::from(start(&files.exe, again, false).is_err())
}

/// The files, seen from the helper: it runs as the old exe under its new name.
fn from_old() -> Option<Files> {
    let me = std::env::current_exe().ok()?;
    let stem = me.file_name()?.to_str()?.strip_suffix(".update-old.exe")?;
    let files = Files::of(&me.with_file_name(format!("{stem}.exe")));
    (files.old == me).then_some(files)
}

/// The version that was installed and didn't come up, when this start is the way back from it.
pub fn failed(args: impl Iterator<Item = String>) -> Option<String> {
    let mut args = args.skip_while(|a| a != FAILED);
    args.next()?;
    args.next().filter(|version| crate::update::version(version).is_some())
}

/// Why `version` isn't installed, for the settings.
pub fn came_back(version: &str) -> String {
    f("{0} didn't start, so the old version is back", &[&version])
}

/// Deletes what an update left next to the exe; whether there was an old version, so whether this
/// is a new one that runs now. The helper may still be running from it: then nothing happens, and
/// the next start sees to it.
pub fn tidy() -> bool {
    Files::mine().is_some_and(|files| tidy_files(&files))
}

fn tidy_files(files: &Files) -> bool {
    let _ = std::fs::remove_file(&files.new);
    files.old.exists() && std::fs::remove_file(&files.old).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own with an exe in it, gone afterwards.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> (Folder, Files) {
            let dir = std::env::temp_dir().join(format!("trayward-updater-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let files = Files::of(&dir.join("trayward.exe"));
            std::fs::write(&files.exe, "old").unwrap();
            (Folder(dir), files)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn ready(files: &Files, bytes: &[u8]) -> Ready {
        let sha256 = trayward_core::os::hex(&trayward_core::os::sha256(bytes).unwrap());
        Ready { version: "9.1.0".into(), named: Named { sha256, size: bytes.len() }, files: files.clone() }
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    #[test]
    fn swaps_and_puts_back() {
        let (_folder, files) = Folder::new("swap");
        assert!(can_write(&files.new));
        write(&files, b"new").unwrap();
        ready(&files, b"new").swap().unwrap();
        assert_eq!((read(&files.exe), read(&files.old), files.new.exists()), ("new".into(), "old".into(), false));
        assert!(put_back(&files));
        assert_eq!((read(&files.exe), files.old.exists(), files.new.exists()), ("old".into(), false, false));
        // Again, and this time it stays.
        write(&files, b"new").unwrap();
        ready(&files, b"new").swap().unwrap();
        assert!(tidy_files(&files) && !tidy_files(&files));
        assert_eq!((read(&files.exe), files.old.exists()), ("new".into(), false));
    }

    #[test]
    fn a_file_changed_since_the_check_is_not_installed() {
        let (_folder, files) = Folder::new("changed");
        write(&files, b"bad").unwrap();
        assert!(ready(&files, b"new").swap().is_err());
        std::fs::remove_file(&files.new).unwrap();
        assert!(ready(&files, b"new").swap().is_err());
        assert_eq!((read(&files.exe), files.old.exists()), ("old".into(), false));
    }

    /// The old exe can be renamed while it runs, which the whole swap rests on; a helper that
    /// can't be started leaves everything as it was.
    #[test]
    fn swaps_a_running_exe() {
        let (_folder, files) = Folder::new("running");
        let system = trayward_core::os::system_program("ping.exe").unwrap();
        std::fs::copy(system, &files.exe).unwrap();
        let mut running = Command::new(&files.exe)
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        write(&files, b"new").unwrap();
        let ready = ready(&files, b"new");
        ready.swap().unwrap();
        assert_eq!(read(&files.exe), "new");
        // In use: it can't be deleted yet, and says so.
        assert!(!tidy_files(&files));
        assert!(put_back(&files));
        running.kill().unwrap();
        running.wait().unwrap();
        // An "old exe" that is no program at all.
        std::fs::write(&files.exe, "no program").unwrap();
        write(&files, b"new").unwrap();
        ready.swap().unwrap();
        assert!(ready.hand_over().is_err());
        assert_eq!((read(&files.exe), files.old.exists()), ("no program".into(), false));
    }

    /// A program that shows its window and ends after so many seconds. Its time is made up: a busy
    /// PC changes nothing.
    struct Fake {
        age: u32,
        shows_at: u32,
        ends: Option<(u32, bool)>,
        stopped: bool,
    }

    impl Watched for Fake {
        fn shows(&self) -> bool {
            self.age >= self.shows_at
        }
        fn ended(&mut self) -> Option<bool> {
            self.ends.filter(|(at, _)| self.age >= *at).map(|(_, in_order)| in_order)
        }
        fn stop(&mut self) {
            self.stopped = true;
        }
        fn age(&self) -> Duration {
            Duration::from_secs(self.age.into())
        }
        fn pause(&mut self) {
            self.age += 1;
        }
    }

    #[test]
    fn knows_whether_the_new_version_came_up() {
        let never = u32::MAX;
        for (shows_at, ends, up, stopped, after) in [
            (0, None, true, false, 10),
            (29, None, true, false, 39),
            // It never shows: stopped.
            (never, None, false, true, 30),
            // It ends before it shows, whatever it says; it crashes after; the user closes it.
            (never, Some((1, true)), false, false, 1),
            (0, Some((9, false)), false, false, 9),
            (0, Some((9, true)), true, false, 9),
        ] {
            let mut fake = Fake { age: 0, shows_at, ends, stopped: false };
            let came_up = comes_up(&mut fake, &LIMITS);
            assert_eq!((came_up, fake.stopped, fake.age), (up, stopped, after), "{shows_at} {ends:?}");
        }
    }

    #[test]
    fn reads_that_an_update_failed() {
        let args = |all: &[&str]| failed(all.iter().map(ToString::to_string));
        assert_eq!(args(&[FAILED, "9.1.0"]).as_deref(), Some("9.1.0"));
        assert_eq!(args(&["--demo", FAILED, "9.1.0"]).as_deref(), Some("9.1.0"));
        for other in [&["--demo"][..], &[], &[FAILED], &[FAILED, "x"], &["9.1.0"]] {
            assert_eq!(args(other), None);
        }
        crate::i18n::set(crate::i18n::Choice::English);
        assert!(came_back("9.1.0").starts_with("9.1.0 didn't start"));
        // Not started as the old exe: there's nothing to help with.
        assert_eq!((from_old(), helper(&["9.1.0".into()]), helper(&[])), (None, 2, 2));
    }
}
