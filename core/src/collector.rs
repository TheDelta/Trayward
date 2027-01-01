//! Background thread that gathers everything about sessions that means
//! reading files (some of them over the slow WSL share): the session lists of
//! this PC and of running WSL distributions, transcripts, and the names of
//! VS Code windows. The app asks for a pass ([`Request`]) and gets a [`Snapshot`].
//! WSL is read on a thread of its own (`Wsl`): its share can hang, and the sessions on
//! this PC don't wait for it.

use crate::registry::{self, Source};
use crate::sessions::Listed;
use crate::transcripts::{Scanner, Stats};
use crate::vscode;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// A session the app already knows (e.g. from hooks), so its transcript is
/// read even when it isn't in a session list.
#[derive(Clone, Debug)]
pub struct Known {
    pub id: String,
    pub cwd: String,
    pub distro: Option<String>,
}

/// Result of one pass.
#[derive(Debug, Default)]
pub struct Snapshot {
    /// Running sessions from all session lists.
    pub listed: Vec<Listed>,
    /// When the session lists were read (unix ms): what they say is as of then.
    pub listed_at_ms: i64,
    /// WSL distributions that are running.
    pub wsl_running: Vec<String>,
    /// Running distributions whose session lists were read successfully.
    pub wsl_scanned: Vec<String>,
    /// Transcript stats that changed.
    pub stats: Vec<(String, Stats)>,
    /// VS Code window names that changed.
    pub workspaces: Vec<(String, Option<String>)>,
    /// VS Code's exe, when it was looked up in this pass.
    pub vscode_exe: Option<PathBuf>,
    /// Sessions archived in the Claude Code extension, when read in this pass.
    pub archived: Option<std::collections::HashSet<String>>,
    /// The GPG signing key's cache, when checked in this pass.
    pub gpg: Option<crate::gpg::Reading>,
    /// How the GPG key timer's setup stands, when looked at in this pass.
    pub gpg_check: Option<crate::gpg::Check>,
}

/// How often the GPG agent is asked (it starts a small program).
const GPG_EVERY: Duration = Duration::from_secs(30);
/// How often the signing setup (git config, keys) is looked up again.
const GPG_SETUP_EVERY: Duration = Duration::from_secs(10 * 60);

/// How often running WSL distributions are looked up (it starts `wsl.exe`).
const WSL_EVERY: Duration = Duration::from_secs(15);
/// How often a distribution without sessions is looked into. WSL stops a
/// distribution about 15 seconds after its last process ended, and looking into
/// its files counts as use: read every pass, an unused one would never stop.
const WSL_QUIET_EVERY: Duration = Duration::from_secs(30);
/// How long a pass waits for what WSL's thread reads. What comes later is in the next one.
const WSL_WAIT: Duration = Duration::from_secs(5);
/// How long a transcript that wasn't found in any config folder isn't looked for.
const LOOK_AGAIN: Duration = Duration::from_secs(30);
/// How long a window name is reused before reading settings again.
const NAME_TTL: Duration = Duration::from_secs(30);

struct Collector {
    /// This PC's config folder; none for WSL's own collector, which reads nothing else.
    config_dir: Option<PathBuf>,
    scanner: Scanner,
    wsl_checked: Option<Instant>,
    wsl_sources: Vec<Source>,
    wsl_running: Vec<String>,
    /// When each running distribution was last looked into, and whether it had sessions then.
    wsl_looked: HashMap<String, (Instant, bool)>,
    /// The distributions this pass may read: asked a moment ago and running.
    wsl_now: Vec<String>,
    names: HashMap<(Option<String>, String), (Instant, Option<String>)>,
    /// Which config folder a session's transcript is in, where there are
    /// several (none: not found when last looked).
    session_configs: HashMap<String, (Option<PathBuf>, Instant)>,
    reported_names: HashMap<String, Option<String>>,
    gpg_setup: Option<(Instant, Result<crate::gpg::Setup, crate::gpg::Missing>)>,
    gpg_checked: Option<Instant>,
    /// While the GPG key timer is off: when git and GnuPG were last looked up.
    gpg_found: Option<Instant>,
}

impl Collector {
    fn new(config_dir: Option<&Path>) -> Self {
        Collector {
            config_dir: config_dir.map(Path::to_path_buf),
            scanner: Scanner::default(),
            wsl_checked: None,
            wsl_sources: Vec::new(),
            wsl_running: Vec::new(),
            wsl_looked: HashMap::new(),
            wsl_now: Vec::new(),
            names: HashMap::new(),
            session_configs: HashMap::new(),
            reported_names: HashMap::new(),
            gpg_setup: None,
            gpg_checked: None,
            gpg_found: None,
        }
    }

    /// Claude Code's config folders on this PC or in a distribution. A
    /// distribution can have two: root's and a user's. None of a distribution
    /// this pass doesn't read.
    fn configs_for(&self, distro: Option<&str>) -> Vec<PathBuf> {
        match distro {
            None => self.config_dir.iter().cloned().collect(),
            Some(d) if !self.wsl_now.iter().any(|n| n == d) => Vec::new(),
            Some(d) => self
                .wsl_sources
                .iter()
                .filter(|s| s.distro.as_deref() == Some(d))
                .map(|s| s.config_dir.clone())
                .collect(),
        }
    }

    /// Whether a running distribution is looked into in this pass.
    fn looks_into(&self, distro: &str, known: &[Known]) -> bool {
        let last = self.wsl_looked.get(distro).map(|(at, sessions)| (at.elapsed(), *sessions));
        look_now(last, known.iter().any(|k| k.distro.as_deref() == Some(distro)))
    }

    /// The config folder a session's transcript is in: of several, the one
    /// that has it (remembered once found), else the first.
    fn config_of(&mut self, id: &str, cwd: &str, distro: Option<&str>) -> Option<PathBuf> {
        let configs = self.configs_for(distro);
        if configs.len() > 1 {
            match self.session_configs.get(id) {
                Some((Some(known), _)) => return Some(known.clone()),
                // Looked for recently and not found (a new session): only where its folder says.
                Some((None, at)) if at.elapsed() < LOOK_AGAIN => {
                    let direct = |c: &&PathBuf| crate::transcripts::find_direct(c, id, cwd).is_some();
                    let Some(found) = configs.iter().find(direct).cloned() else { return configs.into_iter().next() };
                    self.session_configs.insert(id.to_string(), (Some(found.clone()), Instant::now()));
                    return Some(found);
                }
                _ => {}
            }
            let found = configs.iter().find(|c| crate::transcripts::find(c, id, cwd).is_some()).cloned();
            self.session_configs.insert(id.to_string(), (found.clone(), Instant::now()));
            if found.is_some() {
                return found;
            }
        }
        configs.into_iter().next()
    }

    /// Name of the VS Code window holding `cwd`. `user_template` gives the user's own
    /// `window.title`: asked only when the name is looked up again.
    fn window_name(
        &mut self,
        distro: Option<&str>,
        cwd: &str,
        user_template: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        let key = (distro.map(str::to_string), cwd.to_string());
        if let Some((at, name)) = self.names.get(&key) {
            if at.elapsed() < NAME_TTL {
                return name.clone();
            }
        }
        let user_template = user_template();
        let user_template = user_template.as_deref();
        let locks: Vec<vscode::IdeLock> =
            self.configs_for(distro).iter().flat_map(|c| vscode::read_locks(c, distro.is_none())).collect();
        let folder = match distro {
            None => vscode::local_folder(&locks, cwd, user_template),
            Some(_) => vscode::workspace_folder(&locks, cwd),
        };
        let name = folder.map(|f| {
            let path = match distro {
                None => PathBuf::from(&f),
                Some(d) => registry::wsl_path(d, &f),
            };
            vscode::window_name(&path, user_template)
        });
        self.names.insert(key, (Instant::now(), name.clone()));
        name
    }

    /// The GPG key timer's reading and how its setup stands, when looked at in
    /// this pass. Switched off, nothing is run: git and GnuPG are only looked up,
    /// now and then.
    fn gpg_pass(&mut self, req: &Request, known: &[Known]) -> (Option<crate::gpg::Reading>, Option<crate::gpg::Check>) {
        if !req.gpg {
            self.gpg_checked = None;
            if !req.force && self.gpg_found.is_some_and(|t| t.elapsed() < GPG_SETUP_EVERY) {
                return (None, None);
            }
            self.gpg_found = Some(Instant::now());
            let check = if crate::demo::active() { crate::demo::gpg_check(false) } else { crate::gpg::found() };
            return (None, Some(check));
        }
        self.gpg_found = None;
        // (Not in the demo: it would run the user's git and gpg.)
        if crate::demo::active() {
            return (None, Some(crate::demo::gpg_check(true)));
        }
        match self.gpg(req.force, known) {
            Some((reading, check)) => (reading, Some(check)),
            None => (None, None),
        }
    }

    /// Checks the signing key's cache, now and then: the reading, if there's a
    /// key to watch, and how the setup stands.
    fn gpg(&mut self, force: bool, known: &[Known]) -> Option<(Option<crate::gpg::Reading>, crate::gpg::Check)> {
        use crate::gpg::{Check, Missing};
        if !force && self.gpg_checked.is_some_and(|t| t.elapsed() < GPG_EVERY) {
            return None;
        }
        self.gpg_checked = Some(Instant::now());
        if force || self.gpg_setup.as_ref().is_none_or(|(t, _)| t.elapsed() >= GPG_SETUP_EVERY) {
            let found = crate::gpg::detect();
            // Still signing but the key couldn't be looked up just now: keep the last setup.
            let previous = self.gpg_setup.take().and_then(|(_, s)| s.ok());
            let setup = found.or_else(|why| previous.filter(|_| crate::gpg::signs()).ok_or(why));
            self.gpg_setup = Some((Instant::now(), setup));
        }
        let setup = match &self.gpg_setup.as_ref()?.1 {
            Ok(setup) => setup,
            Err(why) => return Some((None, Check::Missing(*why))),
        };
        let Some(agent) = crate::gpg::agent(setup) else {
            return Some((None, Check::Missing(Missing::Agent)));
        };
        let check = Check::Ready { running: agent.pid.is_some(), cached: agent.cached };
        // Commits in this PC's repositories are signed by this agent; WSL has its own.
        let last_commit = known
            .iter()
            .filter(|k| k.distro.is_none() && !k.cwd.is_empty())
            .filter_map(|k| crate::gpg::last_commit(Path::new(&k.cwd)))
            .max();
        let reading = crate::gpg::Reading {
            cached: agent.cached,
            agent: agent.pid,
            agent_started: agent.pid.and_then(crate::os::process_started),
            default_ttl: setup.default_ttl,
            max_ttl: setup.max_ttl,
            last_commit,
        };
        Some((Some(reading), check))
    }

    /// A pass; `forget`: every transcript is read anew.
    fn pass_anew(&mut self, req: &Request, forget: bool) -> Snapshot {
        if forget {
            self.scanner = Scanner::default();
        }
        self.pass(req)
    }

    fn pass(&mut self, req: &Request) -> Snapshot {
        let mut vscode_exe = None;
        let mut archived = None;
        let due = req.force || self.wsl_checked.is_none_or(|t| t.elapsed() >= WSL_EVERY);
        if due {
            if self.config_dir.is_some() {
                // (Not in the demo: it shows nothing of the user's, not even which VS Code runs.)
                vscode_exe = (!crate::demo::active()).then(vscode::running_exe).flatten();
                archived = crate::vscode_state::archived_sessions();
            }
            self.wsl_checked = Some(Instant::now());
        }
        // The demo reads nothing of the user's, whatever is switched on in it.
        let wsl = req.wsl && !crate::demo::active();
        // Which distributions run is asked now and then, to find new ones, and before
        // every pass that would read one: reading a stopped one would start it again.
        self.wsl_now.clear();
        if wsl && (due || self.wsl_running.iter().any(|d| self.looks_into(d, &req.known))) {
            // Couldn't be asked (wsl.exe slow or failing): the last answer stays,
            // rather than every WSL session being dropped, but nothing is read
            // from a distribution that may have stopped since.
            if let Some(running) = registry::wsl_running() {
                self.wsl_looked.retain(|d, _| running.contains(d));
                self.wsl_sources.retain(|s| s.distro.as_ref().is_some_and(|d| running.contains(d)));
                for d in &running {
                    // (A refresh the user asked for looks into all of them.)
                    if !req.force && !self.looks_into(d, &req.known) {
                        continue;
                    }
                    // Its config folders: looked for now and then while it has
                    // sessions, and every time it's looked into while it has none.
                    if due || !self.wsl_looked.get(d).is_some_and(|(_, sessions)| *sessions) {
                        self.wsl_sources.retain(|s| s.distro.as_deref() != Some(d));
                        self.wsl_sources.extend(registry::wsl_sources(d));
                    }
                    self.wsl_now.push(d.clone());
                }
                self.wsl_running = running;
            }
        }
        if !wsl {
            self.wsl_running.clear();
            self.wsl_sources.clear();
            self.wsl_looked.clear();
        }
        self.read(req, vscode_exe, archived)
    }

    /// Reads the session lists, transcripts and window names: this PC's, and those
    /// of the distributions this pass may read (`wsl_now`).
    fn read(
        &mut self,
        req: &Request,
        vscode_exe: Option<PathBuf>,
        archived: Option<std::collections::HashSet<String>>,
    ) -> Snapshot {
        // (Claude Code switched off: the sessions the app still has are let go of.)
        let known = if req.claude { req.known.as_slice() } else { &[] };
        let here = self.config_dir.clone().filter(|_| req.claude);
        let here = here.map(|config_dir| Source { distro: None, config_dir });
        let listed_at_ms = crate::os::now_ms();
        let mut listed = here.and_then(|s| registry::list(&s)).unwrap_or_default();
        let mut scanned: Vec<String> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        for source in &self.wsl_sources {
            let distro = source.distro.clone().unwrap_or_default();
            if !self.wsl_now.contains(&distro) {
                continue;
            }
            match registry::list(source) {
                Some(l) => listed.extend(l),
                None => failed.push(distro.clone()),
            }
            if !scanned.contains(&distro) {
                scanned.push(distro);
            }
        }
        scanned.retain(|d| !failed.contains(d));
        for d in &self.wsl_now {
            // A list that couldn't be read for a moment says nothing new.
            let before = self.wsl_looked.get(d).is_some_and(|(_, sessions)| *sessions);
            let sessions = listed.iter().any(|l| l.distro.as_deref() == Some(d)) || (failed.contains(d) && before);
            self.wsl_looked.insert(d.clone(), (Instant::now(), sessions));
        }

        // Transcripts of listed sessions and of other sessions the app knows.
        let mut targets: Vec<(String, String, Option<String>)> =
            listed.iter().map(|l| (l.id.clone(), l.cwd.clone(), l.distro.clone())).collect();
        for k in known {
            if !targets.iter().any(|(id, _, _)| id == &k.id) {
                targets.push((k.id.clone(), k.cwd.clone(), k.distro.clone()));
            }
        }
        self.session_configs.retain(|id, _| targets.iter().any(|(t, _, _)| t == id));
        let mut with_config: Vec<(String, String, PathBuf)> = Vec::new();
        for (id, cwd, d) in &targets {
            if let Some(config) = self.config_of(id, cwd, d.as_deref()) {
                with_config.push((id.clone(), cwd.clone(), config));
            }
        }
        self.scanner.retain(|id| targets.iter().any(|(t, _, _)| t == id));
        let stats = if req.transcripts && req.claude {
            self.scanner.scan(&with_config)
        } else {
            // Switched off: the app dropped what it had, so everything read so far is
            // forgotten here too and reported anew once it's switched on again.
            self.scanner = Scanner::default();
            Vec::new()
        };

        // The demo's window names don't follow the user's own `window.title`.
        let user_template = || (!crate::demo::active()).then(vscode::running_window_title).flatten();
        let mut workspaces = Vec::new();
        for (id, cwd, distro) in &targets {
            let name = self.window_name(distro.as_deref(), cwd, user_template);
            if self.reported_names.get(id) != Some(&name) {
                self.reported_names.insert(id.clone(), name.clone());
                workspaces.push((id.clone(), name));
            }
        }
        self.reported_names.retain(|id, _| targets.iter().any(|(t, _, _)| t == id));

        let (gpg, gpg_check) = if self.config_dir.is_some() { self.gpg_pass(req, &req.known) } else { (None, None) };
        Snapshot {
            listed,
            listed_at_ms,
            wsl_running: self.wsl_running.clone(),
            wsl_scanned: scanned,
            stats,
            workspaces,
            vscode_exe,
            archived,
            gpg,
            gpg_check,
        }
    }
}

/// Whether a running distribution is looked into now: always while it has
/// sessions (listed when it was last looked into, `last`, or known to the app),
/// else only every [`WSL_QUIET_EVERY`], so that one nobody uses can stop.
fn look_now(last: Option<(Duration, bool)>, known_there: bool) -> bool {
    match last {
        None => true,
        Some((ago, sessions)) => sessions || known_there || ago >= WSL_QUIET_EVERY,
    }
}

/// WSL's collector on its thread, as the passes see it.
struct Wsl {
    ask: Sender<(Request, bool)>,
    got: Receiver<Snapshot>,
    /// Asked, and not answered yet.
    busy: bool,
    /// Asked in this pass: only then its answer is waited for (a share that hangs would hold up
    /// every pass otherwise).
    asked: bool,
    /// Wanted of the next pass it does: look for distributions right away, and read every
    /// transcript anew. (Kept while it's busy.)
    force: bool,
    forget: bool,
    /// The distributions that ran when it last answered.
    running: Vec<String>,
}

impl Wsl {
    /// Its thread; `pass` reads WSL (the tests' own takes as long as they like).
    fn spawn(mut pass: impl FnMut(&Request, bool) -> Snapshot + Send + 'static) -> Wsl {
        let (ask, asked) = channel::<(Request, bool)>();
        let (answer, got) = channel();
        std::thread::spawn(move || {
            while let Ok((req, forget)) = asked.recv() {
                if answer.send(pass(&req, forget)).is_err() {
                    return;
                }
            }
        });
        Wsl { ask, got, busy: false, asked: false, force: false, forget: false, running: Vec::new() }
    }

    /// Asks for a pass, unless the last one still runs; returns that one's answer if it came late.
    fn start(&mut self, req: &Request, forget: bool) -> Option<Snapshot> {
        self.force |= req.force;
        self.forget |= forget;
        let mut late = if self.busy { self.got.try_recv().ok() } else { None };
        self.busy &= late.is_none();
        if let Some(late) = late.as_mut().filter(|_| self.forget) {
            // Read anew in this pass: the app dropped what it had.
            late.stats.clear();
        }
        self.asked = !self.busy;
        if self.asked {
            let known = req.known.iter().filter(|k| k.distro.is_some()).cloned().collect();
            let req = Request { known, force: self.force, gpg: false, ..*req };
            self.busy = self.ask.send((req, self.forget)).is_ok();
            (self.force, self.forget) = (false, false);
        }
        late
    }

    /// Adds what WSL has to `snapshot`, this PC's: the answer to this pass if it comes within
    /// `wait`, else the `late` one of the pass before. With neither, its sessions stay as they are
    /// (a distribution that runs and wasn't read says nothing about them).
    fn join(&mut self, snapshot: &mut Snapshot, late: Option<Snapshot>, wsl: bool, wait: Duration) {
        let wait = if self.asked { wait } else { Duration::ZERO };
        let now = if self.busy { self.got.recv_timeout(wait).ok() } else { None };
        self.busy &= now.is_none();
        let lists_now = now.is_some();
        for (part, lists) in [(late, !lists_now), (now, true)] {
            let Some(part) = part else { continue };
            // What changed is told once: from both of them.
            snapshot.stats.extend(part.stats);
            snapshot.workspaces.extend(part.workspaces);
            self.running = part.wsl_running;
            if lists && wsl {
                snapshot.listed.extend(part.listed);
                snapshot.listed_at_ms = snapshot.listed_at_ms.min(part.listed_at_ms);
                snapshot.wsl_scanned = part.wsl_scanned;
            }
        }
        snapshot.wsl_running = if wsl { self.running.clone() } else { Vec::new() };
    }
}

/// A request to the collector: the sessions the app knows, and whether to
/// look for WSL distributions right away (manual refresh).
#[derive(Clone)]
pub struct Request {
    /// Read Claude Code's sessions: off, nothing of its files is (the GPG key's cache still is).
    pub claude: bool,
    pub known: Vec<Known>,
    pub force: bool,
    /// Read transcripts (titles, tokens, cache timers).
    pub transcripts: bool,
    /// Look for sessions in running WSL distributions.
    pub wsl: bool,
    /// Check the GPG signing key's cache.
    pub gpg: bool,
}

/// Of the requests waiting (`first` and those after it), what the next pass does: only the
/// newest matters, but a forced one stays forced. And whether transcripts (or Claude Code) were
/// switched off in any of them: the app dropped what it had of them then, so all of it is read anew.
fn newest(first: Request, waiting: impl Iterator<Item = Request>) -> (Request, bool) {
    let off = |r: &Request| !(r.transcripts && r.claude);
    let forget = off(&first);
    waiting.fold((first, forget), |(req, forget), newer| {
        let force = req.force || newer.force;
        let forget = forget || off(&newer);
        (Request { force, ..newer }, forget)
    })
}

/// Starts the collector. Each request triggers a pass whose [`Snapshot`] goes to `send`.
pub fn spawn(config_dir: &Path, send: impl Fn(Snapshot) + Send + 'static) -> Sender<Request> {
    let (tx, rx) = channel::<Request>();
    let mut c = Collector::new(Some(config_dir));
    std::thread::spawn(move || {
        // From the first time WSL is read.
        let mut wsl: Option<Wsl> = None;
        while let Ok(first) = rx.recv() {
            let (req, forget) = newest(first, rx.try_iter());
            // Only Claude Code's sessions are looked for in WSL.
            let req = Request { wsl: req.wsl && req.claude, ..req };
            if req.wsl && wsl.is_none() {
                let mut there = Collector::new(None);
                wsl = Some(Wsl::spawn(move |req, forget| there.pass_anew(req, forget)));
            }
            send(both(&mut wsl, &req, forget, WSL_WAIT, |req| c.pass_anew(req, forget)));
        }
    });
    tx
}

/// A pass over this PC (`here`) and, at the same time, over WSL.
fn both(
    wsl: &mut Option<Wsl>,
    req: &Request,
    forget: bool,
    wait: Duration,
    here: impl FnOnce(&Request) -> Snapshot,
) -> Snapshot {
    let late = wsl.as_mut().and_then(|w| w.start(req, forget));
    let known = req.known.iter().filter(|k| k.distro.is_none()).cloned().collect();
    let mut snapshot = here(&Request { known, wsl: false, ..*req });
    if let Some(w) = wsl {
        // Switched off, there's nothing to wait for.
        w.join(&mut snapshot, late, req.wsl, if req.wsl { wait } else { Duration::ZERO });
    }
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_distribution_without_sessions_is_left_alone_in_between() {
        let secs = Duration::from_secs;
        // Never looked into: now.
        assert!(look_now(None, false));
        // It had sessions, or the app still shows one of its: every pass.
        assert!(look_now(Some((secs(2), true)), false));
        assert!(look_now(Some((secs(2), false)), true));
        // None: not again before WSL had the time to stop it.
        assert!(!look_now(Some((secs(2), false)), false));
        assert!(!look_now(Some((secs(29), false)), false));
        assert!(look_now(Some((secs(30), false)), false));
    }

    /// A folder of its own in the temp folder, removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!("trayward-collector-{name}-{}", std::process::id()));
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

    fn known(id: &str, distro: Option<&str>) -> Known {
        Known { id: id.into(), cwd: "/home/u/app".into(), distro: distro.map(str::to_string) }
    }

    /// Windows' config folder, and a distribution's two (root's and a user's), the
    /// latter only while this pass may read it.
    #[test]
    fn finds_the_config_folder_of_a_session() {
        let dir = TempDir::new("configs");
        let windows = dir.0.join("windows");
        let (root, user) = (dir.0.join("root"), dir.0.join("user"));
        let mut c = Collector::new(Some(&windows));
        c.wsl_sources = vec![
            Source { distro: Some("Ubuntu".into()), config_dir: root.clone() },
            Source { distro: Some("Ubuntu".into()), config_dir: user.clone() },
            Source { distro: Some("Debian".into()), config_dir: dir.0.join("other") },
        ];
        assert_eq!(c.configs_for(None), std::slice::from_ref(&windows));
        // Not read in this pass: none.
        assert!(c.configs_for(Some("Ubuntu")).is_empty());
        assert_eq!(c.config_of("a", "/home/u/app", Some("Ubuntu")), None);
        c.wsl_now = vec!["Ubuntu".into()];
        assert_eq!(c.configs_for(Some("Ubuntu")), [root.clone(), user.clone()]);
        assert_eq!(c.config_of("w", r"c:\dev\app", None), Some(windows));
        // Not found in either: the first, and not looked for again for a while.
        assert_eq!(c.config_of("a", "/home/u/app", Some("Ubuntu")), Some(root.clone()));
        assert!(matches!(c.session_configs.get("a"), Some((None, _))));
        // Found in the user's: remembered.
        let transcript = user.join("projects").join("-home-u-app").join("b.jsonl");
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        std::fs::write(&transcript, "{}\n").unwrap();
        assert_eq!(c.config_of("b", "/home/u/app", Some("Ubuntu")), Some(user.clone()));
        std::fs::remove_file(&transcript).unwrap();
        assert_eq!(c.config_of("b", "/home/u/app", Some("Ubuntu")), Some(user.clone()));
        // Written since (a new session's first prompt), where its folder says: found at once.
        let first = user.join("projects").join("-home-u-app").join("new.jsonl");
        assert_eq!(c.config_of("new", "/home/u/app", Some("Ubuntu")), Some(root.clone()));
        std::fs::write(&first, "{}\n").unwrap();
        assert_eq!(c.config_of("new", "/home/u/app", Some("Ubuntu")), Some(user));
        // Looked for long ago: again.
        c.session_configs.insert("a".into(), (None, Instant::now().checked_sub(LOOK_AGAIN * 2).unwrap()));
        assert_eq!(c.config_of("a", "/home/u/app", Some("Ubuntu")), Some(root));
    }

    #[test]
    fn looks_into_a_distribution_while_it_has_sessions() {
        let mut c = Collector::new(Some(Path::new("nowhere")));
        assert!(c.looks_into("Ubuntu", &[]));
        c.wsl_looked.insert("Ubuntu".into(), (Instant::now(), false));
        assert!(!c.looks_into("Ubuntu", &[known("x", Some("Debian")), known("y", None)]));
        assert!(c.looks_into("Ubuntu", &[known("x", Some("Ubuntu"))]));
        c.wsl_looked.insert("Ubuntu".into(), (Instant::now(), true));
        assert!(c.looks_into("Ubuntu", &[]));
    }

    /// A window's name, from the lock of a VS Code window (here: this test's
    /// process, which runs), kept for a while.
    #[test]
    fn names_the_window_of_a_session() {
        let dir = TempDir::new("names");
        let config = dir.0.join(".claude");
        let app = dir.0.join("my-app");
        std::fs::create_dir_all(config.join("ide")).unwrap();
        std::fs::create_dir_all(&app).unwrap();
        let lock = serde_json::json!({ "pid": std::process::id(), "workspaceFolders": [app.display().to_string()] });
        std::fs::write(config.join("ide").join("1.lock"), lock.to_string()).unwrap();
        let mut c = Collector::new(Some(&config));
        let cwd = app.join("src").display().to_string();
        assert_eq!(c.window_name(None, &cwd, || None).as_deref(), Some("my-app"));
        assert_eq!(c.window_name(None, &cwd, || Some("🧩 ${rootName}".into())).as_deref(), Some("my-app"), "kept");
        c.names.clear();
        assert_eq!(c.window_name(None, &cwd, || Some("🧩 ${rootName}".into())).as_deref(), Some("🧩 my-app"));
        // A distribution this pass doesn't read: no locks, no name.
        assert_eq!(c.window_name(Some("Ubuntu"), "/home/u/app", || None), None);
        // An old name is looked up again.
        let old = Instant::now().checked_sub(NAME_TTL * 2).unwrap();
        c.names.insert((None, cwd.clone()), (old, Some("old".into())));
        assert_eq!(c.window_name(None, &cwd, || None).as_deref(), Some("my-app"));
    }

    /// The GPG key timer: nothing is run again before it's due.
    #[test]
    fn asks_about_the_gpg_key_only_when_due() {
        let mut c = Collector::new(Some(Path::new("nowhere")));
        let req = |gpg, force| Request { claude: true, known: Vec::new(), force, transcripts: false, wsl: false, gpg };
        // Off, looked up a moment ago.
        c.gpg_found = Some(Instant::now());
        c.gpg_checked = Some(Instant::now());
        assert_eq!(c.gpg_pass(&req(false, false), &[]), (None, None));
        assert!(c.gpg_checked.is_none());
        // On, asked a moment ago.
        c.gpg_checked = Some(Instant::now());
        assert_eq!(c.gpg_pass(&req(true, false), &[]), (None, None));
        assert!(c.gpg_found.is_none());
        assert!(c.gpg(false, &[]).is_none());
    }

    fn request(known: Vec<Known>, transcripts: bool) -> Request {
        Request { claude: true, known, force: false, transcripts, wsl: false, gpg: false }
    }

    /// This PC's session list with one session that runs (this test's process), a
    /// transcript of it, a session only the app knows, and two distributions this
    /// pass may read: one whose list can't be read, one without sessions.
    #[test]
    fn reads_the_session_lists_transcripts_and_window_names() {
        let dir = TempDir::new("read");
        let config = dir.0.join("windows");
        let cwd = dir.0.join("shop").display().to_string();
        std::fs::create_dir_all(config.join("sessions")).unwrap();
        let entry = serde_json::json!({
            "pid": std::process::id(), "sessionId": "running", "cwd": cwd, "kind": "interactive", "status": "busy"
        });
        std::fs::write(config.join("sessions").join("1.json"), entry.to_string()).unwrap();
        let transcript = config.join("projects").join(crate::transcripts::project_folder(&cwd)).join("running.jsonl");
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let prompt =
            r#"{"type":"user","timestamp":"2026-11-11T14:10:00Z","message":{"role":"user","content":"Fix the bug"}}"#;
        std::fs::write(&transcript, format!("{prompt}\n")).unwrap();
        let empty = dir.0.join("empty-list");
        std::fs::create_dir_all(empty.join("sessions")).unwrap();

        let mut c = Collector::new(Some(&config));
        c.wsl_sources = vec![
            Source { distro: Some("Ubuntu".into()), config_dir: dir.0.join("no-list") },
            Source { distro: Some("Debian".into()), config_dir: empty },
            Source { distro: Some("Alpine".into()), config_dir: dir.0.join("not-read") },
        ];
        c.wsl_now = vec!["Ubuntu".into(), "Debian".into()];
        c.wsl_looked.insert("Ubuntu".into(), (Instant::now(), true));
        // Not the GPG key timer: it was looked up a moment ago.
        c.gpg_found = Some(Instant::now());
        let only_known = Known { id: "known".into(), cwd: cwd.clone(), distro: None };
        let req = request(vec![only_known.clone(), known("running", None)], true);

        let s = c.read(&req, None, None);
        assert_eq!(s.listed.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["running"]);
        assert!(s.listed_at_ms > 0);
        // Ubuntu's list couldn't be read: not counted as read, and it keeps its sessions
        // (a list that failed for a moment says nothing new); Debian has none.
        assert_eq!(s.wsl_scanned, ["Debian"]);
        assert_eq!(c.wsl_looked.get("Ubuntu").map(|(_, s)| *s), Some(true));
        assert_eq!(c.wsl_looked.get("Debian").map(|(_, s)| *s), Some(false));
        assert!(!c.wsl_looked.contains_key("Alpine"));
        // Both sessions' transcripts were looked for, the one there read.
        let ids = |s: &Snapshot| s.stats.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&s), ["running", "known"]);
        assert!(s.stats[0].1.last_prompt_at.is_some());
        assert_eq!(s.stats[1].1, Stats::default());
        // No VS Code window holds them.
        assert_eq!(s.workspaces, [("running".to_string(), None), ("known".to_string(), None)]);
        assert_eq!((s.gpg, s.gpg_check), (None, None));

        // Nothing changed: nothing new to report.
        let again = c.read(&req, None, None);
        assert!(again.stats.is_empty() && again.workspaces.is_empty());
        // Transcripts switched off: nothing read, and all of it reported again later.
        assert!(c.read(&request(req.known.clone(), false), None, None).stats.is_empty());
        assert_eq!(ids(&c.read(&req, None, None)), ["running", "known"]);
        // A session the app no longer knows is forgotten.
        c.read(&request(Vec::new(), true), None, None);
        assert!(!c.reported_names.contains_key("known"));
        assert!(c.reported_names.contains_key("running"));
    }

    /// Transcripts switched off and on again before a pass came: what was read is forgotten all
    /// the same, since the app dropped it.
    /// WSL's share hangs: this PC's sessions come all the same, nothing is said about WSL's, and
    /// what it reads after all is in a later pass, once.
    #[test]
    fn a_hung_wsl_holds_nothing_up() {
        let listed = |id: &str, distro: Option<&str>| Listed {
            id: id.into(),
            pid: 1,
            started: None,
            cwd: String::new(),
            name: None,
            state: crate::sessions::ListedState::Idle,
            shell: false,
            state_at_ms: 0,
            entrypoint: None,
            distro: distro.map(str::to_string),
            started_ms: None,
        };
        let there = move |n: i64| Snapshot {
            listed: vec![listed("w", Some("Ubuntu"))],
            listed_at_ms: n,
            wsl_running: vec!["Ubuntu".into()],
            wsl_scanned: vec!["Ubuntu".into()],
            stats: vec![(format!("read {n}"), Stats::default())],
            ..Snapshot::default()
        };
        let (go, held) = channel::<()>();
        let (tell, asked) = channel();
        let mut n = 0;
        let mut wsl = Some(Wsl::spawn(move |req: &Request, forget| {
            let _ = tell.send((req.known.len(), req.force, forget));
            let _ = held.recv();
            n += 1;
            there(n)
        }));
        let known = vec![known("here", None), known("there", Some("Ubuntu"))];
        let req = |wsl, force| Request { wsl, force, ..request(known.clone(), true) };
        let here = |req: &Request| {
            assert!(!req.wsl && req.known.iter().all(|k| k.id == "here"));
            Snapshot { listed_at_ms: 100, ..Snapshot::default() }
        };
        let (short, long) = (Duration::from_millis(1), Duration::from_secs(30));
        let ids = |s: &Snapshot| s.stats.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();

        // It answers in time: all in one.
        go.send(()).unwrap();
        let s = both(&mut wsl, &req(true, false), false, long, here);
        assert_eq!((s.listed.len(), s.listed_at_ms, ids(&s)), (1, 1, vec!["read 1".to_string()]));
        assert_eq!((s.wsl_running.clone(), s.wsl_scanned.clone()), (vec!["Ubuntu".to_string()], s.wsl_running));
        assert_eq!(asked.recv(), Ok((1, false, false)));

        // It hangs: it runs, but wasn't read. It isn't asked again meanwhile.
        for force in [false, true] {
            let s = both(&mut wsl, &req(true, force), false, short, here);
            assert_eq!((s.listed.len(), s.wsl_running.len(), s.wsl_scanned.len(), ids(&s).len()), (0, 1, 0, 0));
        }
        assert_eq!(asked.recv(), Ok((1, false, false)));
        assert!(asked.try_recv().is_err());

        // It goes on: the late answer and the new one, asked for with what was wanted meanwhile.
        go.send(()).unwrap();
        while wsl.as_mut().is_some_and(|w| w.busy) {
            let w = wsl.as_mut().unwrap();
            if let Ok(late) = w.got.recv_timeout(long) {
                // (Put back as if it had come between two passes.)
                w.busy = false;
                go.send(()).unwrap();
                let mut s = Snapshot { listed_at_ms: 100, ..Snapshot::default() };
                assert!(w.start(&req(true, false), false).is_none());
                w.join(&mut s, Some(late), true, long);
                assert_eq!((s.listed.len(), s.listed_at_ms), (1, 3), "the lists of the newer one only");
                assert_eq!(ids(&s), ["read 2", "read 3"], "what changed, of both");
            }
        }
        assert_eq!(asked.recv(), Ok((1, true, false)), "the refresh that was asked for while it hung");

        // Late again, and switched off by then: nothing of WSL.
        let s = both(&mut wsl, &req(true, false), false, short, here);
        assert!(s.listed.is_empty());
        let s = both(&mut wsl, &req(false, false), true, long, here);
        assert_eq!((s.listed.len(), s.wsl_running.len(), s.wsl_scanned.len()), (0, 0, 0));
        assert!(wsl.is_some_and(|w| w.forget), "still to be read anew");
    }

    #[test]
    fn requests_that_waited_become_one() {
        let forced = Request { force: true, ..request(vec![known("a", None)], true) };
        let (req, forget) = newest(forced, [request(Vec::new(), true)].into_iter());
        assert!(req.force && req.known.is_empty() && !forget);
        let (req, forget) =
            newest(request(Vec::new(), true), [false, true].map(|t| request(Vec::new(), t)).into_iter());
        assert!(req.transcripts && !req.force && forget);
        assert!(newest(request(Vec::new(), false), std::iter::empty()).1);
    }

    /// WSL doesn't answer for a pass: what was read of its sessions stays, and only what's new
    /// is read with the next one.
    #[test]
    fn keeps_what_was_read_while_wsl_does_not_answer() {
        let dir = TempDir::new("wsl-silent");
        let user = dir.0.join("user");
        let transcript = user.join("projects").join("-home-u-app").join("a.jsonl");
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let line = |id: &str| {
            format!(r#"{{"type":"assistant","message":{{"id":"{id}","usage":{{"output_tokens":5}}}}}}"#) + "\n"
        };
        std::fs::write(&transcript, line("m1")).unwrap();
        let mut c = Collector::new(Some(&dir.0.join("windows")));
        c.wsl_sources = vec![Source { distro: Some("Ubuntu".into()), config_dir: user }];
        c.gpg_found = Some(Instant::now());
        let req = request(vec![known("a", Some("Ubuntu"))], true);
        let out = |s: &Snapshot| s.stats.first().map(|(_, s)| s.output_tokens);
        c.wsl_now = vec!["Ubuntu".into()];
        assert_eq!(out(&c.read(&req, None, None)), Some(5));
        c.wsl_now.clear();
        assert_eq!(out(&c.read(&req, None, None)), None);
        c.wsl_now = vec!["Ubuntu".into()];
        assert_eq!(out(&c.read(&req, None, None)), None, "nothing new, nothing read again");
        // Gone from the app: forgotten.
        c.read(&request(Vec::new(), true), None, None);
        assert_eq!(out(&c.read(&req, None, None)), Some(5));
    }

    /// WSL switched off: what the collector knew of the distributions goes.
    #[test]
    fn forgets_the_distributions_when_wsl_is_off() {
        let dir = TempDir::new("no-wsl");
        let mut c = Collector::new(Some(&dir.0));
        c.wsl_running = vec!["Ubuntu".into()];
        c.wsl_sources = vec![Source { distro: Some("Ubuntu".into()), config_dir: dir.0.join("u") }];
        c.wsl_looked.insert("Ubuntu".into(), (Instant::now(), true));
        // VS Code and WSL were asked a moment ago: not again in this pass.
        c.wsl_checked = Some(Instant::now());
        c.gpg_found = Some(Instant::now());
        let s = c.pass(&request(Vec::new(), false));
        assert!(s.listed.is_empty() && s.wsl_running.is_empty() && s.wsl_scanned.is_empty());
        assert_eq!((s.vscode_exe, s.archived), (None, None));
        assert!(c.wsl_sources.is_empty() && c.wsl_looked.is_empty());
    }

    /// The thread answers each request with a pass.
    #[test]
    fn answers_a_request_with_a_snapshot() {
        let dir = TempDir::new("spawn");
        let (tx, rx) = channel();
        let collector = spawn(&dir.0, move |s| {
            let _ = tx.send(s);
        });
        collector.send(request(vec![known("a", None)], true)).unwrap();
        let s = rx.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(s.listed.is_empty());
        assert_eq!(s.workspaces, [("a".to_string(), None)]);
    }

    /// The GPG key timer: what is reported when there's no key to watch, and
    /// that only git and GnuPG are looked up while it's off.
    #[test]
    fn reports_how_the_gpg_setup_stands() {
        use crate::gpg::{Check, Missing};
        let mut c = Collector::new(Some(Path::new("nowhere")));
        // The setup was looked up a moment ago: git doesn't sign.
        c.gpg_setup = Some((Instant::now(), Err(Missing::NotSigning)));
        let on = Request { claude: true, known: Vec::new(), force: false, transcripts: false, wsl: false, gpg: true };
        assert_eq!(c.gpg_pass(&on, &[]), (None, Some(Check::Missing(Missing::NotSigning))));
        assert!(c.gpg_checked.is_some());
        // Off: looked up, not run.
        let off = Request { gpg: false, ..on };
        assert!(matches!(c.gpg_pass(&off, &[]), (None, Some(Check::Found { .. }))));
        assert!(c.gpg_checked.is_none() && c.gpg_found.is_some());
    }

    /// WSL on this PC (Windows): passes every two seconds for a
    /// minute and a half, and prints which run and which were read. To see that a
    /// stopped one stays stopped: `cargo test wsl_on_this_pc -- --ignored --nocapture`,
    /// and `wsl --terminate <distribution>` while it runs.
    #[test]
    #[ignore]
    fn wsl_on_this_pc() {
        // No Windows sessions: a folder that doesn't exist.
        let nowhere = std::env::temp_dir().join(format!("trayward-collector-{}", std::process::id()));
        let mut c = Collector::new(Some(&nowhere));
        let req = Request { claude: true, known: Vec::new(), force: false, transcripts: false, wsl: true, gpg: false };
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(90) {
            let s = c.pass(&req);
            println!(
                "{:>3} s: running {:?}, read {:?}, sessions {}",
                started.elapsed().as_secs(),
                s.wsl_running,
                s.wsl_scanned,
                s.listed.len()
            );
            std::thread::sleep(Duration::from_secs(2));
        }
    }

    /// A share that hangs holds up the pass that asked, not every one after it.
    #[test]
    fn a_hung_wsl_is_waited_for_once() {
        let (free, held) = channel::<()>();
        let mut wsl = Wsl::spawn(move |_, _| {
            let _ = held.recv();
            Snapshot::default()
        });
        let req = Request { wsl: true, ..request(Vec::new(), true) };
        let wait = Duration::from_millis(300);
        for hangs_since in 0..3 {
            let late = wsl.start(&req, false);
            assert!(late.is_none());
            let began = std::time::Instant::now();
            wsl.join(&mut Snapshot::default(), late, true, wait);
            assert_eq!(began.elapsed() >= wait, hangs_since == 0, "pass {hangs_since}");
        }
        drop(free);
    }
}
