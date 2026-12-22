//! How long the GPG key that signs git commits stays unlocked.
//!
//! gpg-agent caches the passphrase: each use restarts a timer of
//! `default-cache-ttl` seconds, and after `max-cache-ttl` seconds from
//! unlocking it is forgotten regardless. The agent tells whether the key is
//! cached, but not how long is left, so the app estimates it from when it saw
//! the key get unlocked and when commits were last signed (see `app/mod.rs`).
//!
//! Everything runs GnuPG's own tools (the ones git is set up to use) with
//! no window, on the collector thread, each with a time limit. Trayward
//! only asks: it never signs, never starts the agent, never asks for the
//! passphrase.

use crate::i18n::{f, t};
use crate::timefmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// GnuPG's defaults, used when the agent doesn't report its settings.
const DEFAULT_CACHE_TTL: u64 = 600;
const MAX_CACHE_TTL: u64 = 7200;

/// How long one of GnuPG's tools may take: a hung agent mustn't stop the collector.
const TIMEOUT: Duration = Duration::from_secs(5);

/// How much of the end of a reflog is read for the last signed commit.
const REFLOG_TAIL: u64 = 16 * 1024;

/// The signing setup, found once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setup {
    /// Folder with gpg, gpg-connect-agent and gpgconf (`.exe` on Windows).
    bin: PathBuf,
    /// Keygrip of the key that signs.
    grip: String,
    /// Seconds a passphrase stays cached after its last use.
    pub default_ttl: u64,
    /// Seconds a passphrase stays cached at most.
    pub max_ttl: u64,
}

/// What gpg-agent says about the signing key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Agent {
    /// The agent's process id (a new one means it was restarted and forgot everything).
    pub pid: Option<u32>,
    pub cached: bool,
}

/// What the collector saw of the GPG signing key: what the timer is told.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub cached: bool,
    /// The agent's process id, while one runs.
    pub agent: Option<u32>,
    /// When the agent started (unix seconds): the key can't have been unlocked before.
    pub agent_started: Option<i64>,
    pub default_ttl: u64,
    pub max_ttl: u64,
    /// Latest signed commit in the repositories of the known sessions (unix seconds).
    pub last_commit: Option<i64>,
}

/// The signing key's state as shown: unlocked or not, and roughly how long it stays so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Countdown {
    pub unlocked: bool,
    /// Seconds left, when it can be estimated.
    pub left: Option<i64>,
    /// The full time one signature keeps it unlocked.
    pub total: i64,
    /// `left` is a lower bound: when it was unlocked isn't known.
    pub at_least: bool,
}

/// The timer is shown as ending (amber) in its last minutes.
pub const ENDING_SECS: i64 = 5 * 60;

impl Countdown {
    /// `GPG key unlocked`, or locked.
    pub fn label(&self) -> &'static str {
        if self.unlocked { t("GPG key unlocked") } else { t("GPG key locked") }
    }

    /// How long it stays so: `locks in about 23m`, or what the next commit asks.
    pub fn note(&self) -> String {
        match (self.unlocked, self.left) {
            (true, Some(left)) if self.at_least => f("stays so for at least {0}", &[&timefmt::countdown(left)]),
            (true, Some(left)) => f("locks in about {0}", &[&timefmt::countdown(left)]),
            (true, None) => t("for now").to_string(),
            (false, _) => t("asks for the passphrase on the next commit").to_string(),
        }
    }

    /// In its last minutes.
    pub fn ending(&self) -> bool {
        self.unlocked && self.left.is_some_and(|l| l <= ENDING_SECS)
    }
}

/// What is known about the GPG signing key's cache.
#[derive(Debug, Default)]
pub struct Timer {
    reading: Option<Reading>,
    /// When the key was seen to get unlocked (unix seconds).
    unlocked_at: Option<i64>,
    /// The agent and when it unlocked the key, kept in `state.json` so a
    /// restart of Trayward doesn't forget it.
    saved: Option<(u32, i64)>,
}

impl Timer {
    /// A timer that knows what the last run saved: the agent and when it unlocked the key.
    pub fn new(saved: Option<(u32, i64)>) -> Timer {
        Timer { saved, ..Timer::default() }
    }

    /// What's worth keeping in the state file: the agent and when it unlocked the key.
    pub fn saved(&self) -> Option<(u32, i64)> {
        self.saved
    }

    /// Takes a new reading; true when what's worth saving changed.
    pub fn update(&mut self, r: Reading, now: i64) -> bool {
        let was = self.reading.as_ref().map(|r| (r.cached, r.agent));
        self.unlocked_at = match (was, r.cached) {
            (_, false) => None,
            // Seen getting unlocked.
            (Some((false, _)), true) => Some(now),
            // A new agent that's already unlocked: it happened since the last look.
            (Some((true, agent)), true) if agent != r.agent => Some(now),
            (Some((true, _)), true) => self.unlocked_at,
            // The first look after start: the last run may have seen the
            // unlocking, by this same agent.
            // (Not a pid that Windows gave to a newer agent started after it.)
            (None, true) => self
                .saved
                .filter(|&(pid, at)| {
                    Some(pid) == r.agent && now - at < r.max_ttl as i64 && r.agent_started.is_none_or(|s| s <= at)
                })
                .map(|(_, at)| at),
        };
        let saved = r.agent.zip(self.unlocked_at);
        self.reading = Some(r);
        let changed = saved != self.saved;
        self.saved = saved;
        changed
    }

    /// The key's state as shown. The agent doesn't say how long is left:
    /// each signature restarts a `default_ttl` timer and `max_ttl` caps the
    /// whole time, so the last signature is taken to be the last commit.
    pub fn view(&self, now: i64) -> Option<Countdown> {
        let r = self.reading.as_ref()?;
        if !r.cached {
            return Some(Countdown { unlocked: false, left: None, total: r.default_ttl as i64, at_least: false });
        }
        let last_use = match (self.unlocked_at, r.last_commit) {
            (Some(u), Some(c)) => Some(u.max(c)),
            (Some(u), None) => Some(u),
            (None, c) => c,
        };
        let (default_ttl, max_ttl) = (r.default_ttl as i64, r.max_ttl as i64);
        let idle_deadline = last_use.map(|t| t + default_ttl);
        // Unlocked at an unknown time: not before the agent started, so the
        // hard limit is at least that far away.
        let at_least = self.unlocked_at.is_none();
        let hard_deadline = self.unlocked_at.or(r.agent_started).map(|t| t + max_ttl);
        // The deadline that comes first, and the length of its window (for the bar).
        let (deadline, total, hard) = match (idle_deadline, hard_deadline) {
            (Some(a), Some(b)) if b < a => (Some(b), max_ttl, true),
            (Some(a), _) => (Some(a), default_ttl, false),
            (None, Some(b)) => (Some(b), max_ttl, true),
            (None, None) => (None, default_ttl, false),
        };
        // Still unlocked past the estimate: it was used in a way we can't see.
        let left = deadline.map(|d| d - now).filter(|left| *left > 0);
        Some(Countdown { unlocked: true, left, total, at_least: at_least && hard })
    }
}

/// Why there's no signing setup to watch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// git isn't in PATH.
    Git,
    /// git doesn't sign commits (`commit.gpgsign`).
    NotSigning,
    /// git signs, but not with GnuPG (`gpg.format` is `ssh` or `x509`).
    OtherFormat,
    /// GnuPG's tools aren't found.
    GnuPg,
    /// GnuPG has no key git signs with.
    Key,
    /// gpg-agent didn't answer about the key.
    Agent,
}

/// How the GPG key timer's setup stands, for the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// The timer is off: only whether git and GnuPG are installed (looked up, nothing run).
    Found { git: bool, gpg: bool },
    /// Switched on, but there's nothing to watch.
    Missing(Missing),
    /// Switched on and watching: whether gpg-agent runs, and whether it has the key unlocked.
    Ready { running: bool, cached: bool },
}

/// Whether git and GnuPG are installed: looked up, not run.
pub fn found() -> Check {
    Check::Found { git: crate::os::find_program("git").is_some(), gpg: bin_of(program_folder("gpg")).is_some() }
}

/// Runs a tool and returns its output, if it ended in time and succeeded.
/// One that takes too long is stopped.
fn run(exe: &Path, args: &[&str]) -> Option<String> {
    let out = crate::os::run(exe.as_os_str(), args, TIMEOUT).ok()?;
    (out.success && out.complete).then(|| out.stdout_text())
}

fn git_config(key: &str) -> Option<String> {
    git_config_as(key, None)
}

/// A git setting read as `kind` (`bool`: git's own reading, "true" or "false",
/// whatever was written: yes, on, 1, a bare key).
fn git_config_as(key: &str, kind: Option<&str>) -> Option<String> {
    let git = crate::os::find_program("git")?;
    let kind = kind.map(|k| format!("--type={k}"));
    let mut args = vec!["config", "--global"];
    args.extend(kind.as_deref());
    args.extend(["--get", key]);
    run(&git, &args).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Whether git, set up so (`commit.gpgsign`, `gpg.format`), signs commits with GPG.
fn signing_with(gpgsign: Option<&str>, format: Option<&str>) -> Result<(), Missing> {
    // git's booleans: true, yes, on or 1 (any case).
    let on = |v: &str| ["true", "yes", "on", "1"].iter().any(|t| v.trim().eq_ignore_ascii_case(t));
    if !gpgsign.is_some_and(on) {
        return Err(Missing::NotSigning);
    }
    if format.is_some_and(|f| f != "openpgp") {
        return Err(Missing::OtherFormat);
    }
    Ok(())
}

/// Whether git signs commits with GPG, or why not.
fn signing() -> Result<(), Missing> {
    if crate::os::find_program("git").is_none() {
        return Err(Missing::Git);
    }
    signing_with(git_config_as("commit.gpgsign", Some("bool")).as_deref(), git_config("gpg.format").as_deref())
}

/// Whether git signs commits with GPG.
pub fn signs() -> bool {
    signing().is_ok()
}

/// The folder of git's `gpg.program`: of a whole path, or of a name as PATH has
/// it. Never one that depends on where Trayward was started (a name alone would
/// be looked for in the working folder, and next to Trayward's exe).
fn program_folder(program: &str) -> Option<PathBuf> {
    let path = Path::new(program);
    let exe = if path.is_absolute() {
        path.to_path_buf()
    } else if path.components().count() == 1 {
        let name = path.file_stem()?.to_str()?;
        crate::os::find_program(name)?
    } else {
        return None;
    };
    exe.parent().filter(|dir| dir.is_absolute()).map(Path::to_path_buf)
}

/// Where GnuPG's tools are: next to git's `gpg.program`, or the usual install folders.
fn find_bin() -> Option<PathBuf> {
    bin_of(git_config("gpg.program").and_then(|p| program_folder(&p)))
}

/// A GnuPG tool's file name here: `gpg.exe` on Windows, `gpg` elsewhere.
fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// Where GnuPG is installed when git doesn't say: Gpg4win's folders on Windows, the system's
/// elsewhere.
fn usual_folders() -> Vec<PathBuf> {
    if cfg!(windows) {
        ["ProgramFiles", "ProgramFiles(x86)"]
            .iter()
            .filter_map(std::env::var_os)
            .map(|p| PathBuf::from(p).join("GnuPG").join("bin"))
            .collect()
    } else {
        ["/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"].iter().map(PathBuf::from).collect()
    }
}

/// The first of `configured` and the usual install folders that has GnuPG's tools.
fn bin_of(configured: Option<PathBuf>) -> Option<PathBuf> {
    configured.into_iter().chain(usual_folders()).find(|dir| dir.join(exe("gpg-connect-agent")).is_file())
}

/// The current value of a gpg-agent option from `gpgconf --list-options`
/// (field 10), else its default (field 8).
fn agent_option(listing: &str, name: &str) -> Option<u64> {
    let line = listing.lines().find(|l| l.split(':').next() == Some(name))?;
    let fields: Vec<&str> = line.split(':').collect();
    [fields.get(9), fields.get(7)].into_iter().flatten().find_map(|v| v.parse().ok())
}

/// Keygrip of the signing key in `gpg --with-colons --with-keygrip` output:
/// the first key or subkey whose own capabilities include signing.
fn signing_grip(listing: &str) -> Option<String> {
    let mut can_sign = false;
    for line in listing.lines() {
        let f: Vec<&str> = line.split(':').collect();
        match f.first() {
            Some(&"sec" | &"ssb" | &"pub" | &"sub") => can_sign = f.get(11).is_some_and(|caps| caps.contains('s')),
            Some(&"grp") if can_sign => {
                return f.get(9).map(std::string::ToString::to_string).filter(|g| !g.is_empty());
            }
            _ => {}
        }
    }
    None
}

/// Finds the signing setup, if git signs commits with GPG; else what's missing.
pub fn detect() -> Result<Setup, Missing> {
    signing()?;
    let bin = find_bin().ok_or(Missing::GnuPg)?;
    // A configured key is looked up among the public keys, which needs no agent;
    // otherwise the first secret key, or, with no agent running to tell the secret
    // keys, the key of git's user.email (whom git signs as then). No GnuPG tool may
    // start an agent: only the user does.
    let gpg = bin.join(exe("gpg"));
    let public = |who: &str| {
        // After "--": a value starting with "-" is a key, not an option.
        run(&gpg, &["--no-autostart", "--list-keys", "--with-keygrip", "--with-colons", "--", who])
    };
    let grip = match git_config("user.signingkey") {
        Some(k) => public(&k).as_deref().and_then(signing_grip),
        None => run(&gpg, &["--no-autostart", "--list-secret-keys", "--with-keygrip", "--with-colons"])
            .as_deref()
            .and_then(signing_grip)
            .or_else(|| public(&git_config("user.email")?).as_deref().and_then(signing_grip)),
    }
    .ok_or(Missing::Key)?;
    let options = run(&bin.join(exe("gpgconf")), &["--list-options", "gpg-agent"]).unwrap_or_default();
    Ok(Setup {
        default_ttl: agent_option(&options, "default-cache-ttl").unwrap_or(DEFAULT_CACHE_TTL),
        max_ttl: agent_option(&options, "max-cache-ttl").unwrap_or(MAX_CACHE_TTL),
        bin,
        grip,
    })
}

/// Reads `gpg-connect-agent "GETINFO pid" "KEYINFO <grip>"` output. Nothing
/// at all: no agent runs, so nothing is cached. None: the agent doesn't know the key.
fn agent_in(output: &str) -> Option<Agent> {
    if !output.lines().any(|l| l.starts_with("OK") || l.starts_with("ERR")) {
        return Some(Agent { pid: None, cached: false });
    }
    let pid = output.lines().find_map(|l| l.strip_prefix("D ")).and_then(|p| p.trim().parse().ok());
    let keyinfo = output.lines().find(|l| l.starts_with("S KEYINFO "))?;
    Some(Agent { pid, cached: keyinfo.split_whitespace().nth(6) == Some("1") })
}

/// What the agent says about the signing key now. It isn't started if it
/// isn't running.
pub fn agent(setup: &Setup) -> Option<Agent> {
    let keyinfo = format!("KEYINFO {}", setup.grip);
    let tool = setup.bin.join(exe("gpg-connect-agent"));
    agent_in(&run(&tool, &["--no-autostart", "GETINFO pid", &keyinfo, "/bye"])?)
}

/// Whether a reflog message is for something git signs: a commit, a merge,
/// a cherry-pick or a rebased commit (not a checkout, reset or fast-forward).
fn signs_entry(msg: &str) -> bool {
    let kind = msg.split(':').next().unwrap_or_default();
    if msg.contains("Fast-forward") {
        return false;
    }
    kind.starts_with("commit")
        || kind.starts_with("cherry-pick")
        || kind.starts_with("merge")
        || (kind.contains("rebase")
            && ["(pick)", "(reword)", "(squash)", "(fixup)", "(edit)"].iter().any(|k| kind.contains(k)))
        || (kind.starts_with("pull") && msg.contains("Merge made"))
}

/// The time of the last signed entry in a reflog
/// (`<old> <new> <name> <<email>> <unix time> <zone>\t<message>`).
fn last_signed_in(reflog: &str) -> Option<i64> {
    reflog.lines().rev().find_map(|line| {
        let (head, msg) = line.split_once('\t')?;
        if !signs_entry(msg) {
            return None;
        }
        let mut words = head.rsplit(' ');
        words.next()?; // the time zone
        words.next()?.parse().ok()
    })
}

/// When git last signed something in the repository containing `dir`, from
/// its HEAD reflog (`.git/logs/HEAD`). Unix seconds.
pub fn last_commit(dir: &Path) -> Option<i64> {
    use std::io::{Seek, SeekFrom};
    let mut d = Some(dir);
    while let Some(p) = d {
        let git = p.join(".git");
        if git.exists() {
            // A worktree's .git is a file pointing at its git dir.
            let git_dir = if git.is_file() {
                let text = std::fs::read_to_string(&git).ok()?;
                // Relative to the folder it's in (submodules, some worktrees); an absolute one stays.
                p.join(text.trim().strip_prefix("gitdir:")?.trim())
            } else {
                git
            };
            let mut file = std::fs::File::open(git_dir.join("logs").join("HEAD")).ok()?;
            let len = file.metadata().ok()?.len();
            file.seek(SeekFrom::Start(len.saturating_sub(REFLOG_TAIL))).ok()?;
            let mut tail = Vec::new();
            file.read_to_end(&mut tail).ok()?;
            return last_signed_in(&String::from_utf8_lossy(&tail));
        }
        d = p.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpg_program_is_never_relative_to_the_working_folder() {
        let dir = std::env::temp_dir().join("GnuPG").join("bin");
        let whole = dir.join("gpg.exe");
        assert_eq!(program_folder(&whole.to_string_lossy()), Some(dir));
        assert_eq!(program_folder("tools/gpg.exe"), None);
        // A name alone: where PATH has it, if anywhere.
        assert!(program_folder("gpg").is_none_or(|dir| dir.is_absolute()));
        assert!(program_folder("no-such-program-anywhere").is_none());
    }

    #[test]
    fn says_why_there_is_no_gpg_signing() {
        assert_eq!(signing_with(Some("true"), None), Ok(()));
        assert_eq!(signing_with(Some("TRUE"), Some("openpgp")), Ok(()));
        // git takes yes, on and 1 as true too.
        assert_eq!(signing_with(Some("yes"), None), Ok(()));
        assert_eq!(signing_with(Some("1"), None), Ok(()));
        assert_eq!(signing_with(Some("On"), None), Ok(()));
        assert_eq!(signing_with(Some("0"), None), Err(Missing::NotSigning));
        assert_eq!(signing_with(None, None), Err(Missing::NotSigning));
        assert_eq!(signing_with(Some("false"), Some("openpgp")), Err(Missing::NotSigning));
        assert_eq!(signing_with(Some("true"), Some("ssh")), Err(Missing::OtherFormat));
    }

    #[test]
    fn reads_agent_options() {
        let listing = "default-cache-ttl:24:0:expire cached PINs after N seconds:3:3:N:600::1800\n\
                       max-cache-ttl:24:2:set maximum PIN cache lifetime to N seconds:3:3:N:7200::\n";
        assert_eq!(agent_option(listing, "default-cache-ttl"), Some(1800));
        assert_eq!(agent_option(listing, "max-cache-ttl"), Some(7200));
        assert_eq!(agent_option(listing, "nope"), None);
    }

    #[test]
    fn finds_the_signing_keygrip() {
        let listing = "sec:u:255:22:DCA0:1:::u:::scESC:::+:::ed25519:::0:\n\
                       fpr:::::::::50C6:\n\
                       grp:::::::::65015B:\n\
                       ssb:u:255:18:7764:1::::::e:::+:::cv25519::\n\
                       fpr:::::::::03D5:\n\
                       grp:::::::::3FD6CB:\n";
        assert_eq!(signing_grip(listing).as_deref(), Some("65015B"));
        // A signing subkey wins when the primary key can't sign.
        let sub = listing.replace("scESC", "cC").replace(":e:::+", ":s:::+");
        assert_eq!(signing_grip(&sub).as_deref(), Some("3FD6CB"));
        // Public key listings have the same shape.
        let public = listing.replace("sec:", "pub:").replace("ssb:", "sub:");
        assert_eq!(signing_grip(&public).as_deref(), Some("65015B"));
        assert_eq!(signing_grip(""), None);
    }

    #[test]
    fn reads_the_agent() {
        let cached = "D 93580\nOK\nS KEYINFO 65015B D - - 1 P - - -\nOK\n";
        assert_eq!(agent_in(cached), Some(Agent { pid: Some(93580), cached: true }));
        let locked = "D 93580\nOK\nS KEYINFO 65015B D - - - P - - -\nOK\n";
        assert_eq!(agent_in(locked), Some(Agent { pid: Some(93580), cached: false }));
        // No agent running (the notice goes to stderr): nothing is cached.
        assert_eq!(agent_in(""), Some(Agent { pid: None, cached: false }));
        // The agent doesn't know the key.
        assert_eq!(agent_in("D 93580\nOK\nERR 67108891 Not found <GPG Agent>\n"), None);
    }

    #[test]
    fn finds_the_last_signature_in_the_reflog() {
        let line = |time: i64, msg: &str| format!("aaa bbb Alex <a@example.com> {time} +0100\t{msg}\n");
        let log = [
            line(100, "commit (initial): first"),
            line(200, "commit: second"),
            line(300, "checkout: moving from main to fix"),
            line(400, "pull: Fast-forward"),
            line(500, "reset: moving to HEAD~1"),
        ]
        .concat();
        assert_eq!(last_signed_in(&log), Some(200));
        for (msg, signed) in [
            ("commit (amend): second", true),
            ("rebase (pick): third", true),
            ("rebase -i (reword): fourth", true),
            ("pull --rebase (pick): fifth", true),
            ("rebase (finish): returning to refs/heads/fix", false),
            ("rebase (start): checkout main", false),
            ("cherry-pick: sixth", true),
            ("merge fix: Merge made by the 'ort' strategy.", true),
            ("merge fix: Fast-forward", false),
            ("pull: Merge made by the 'ort' strategy.", true),
        ] {
            let expected = if signed { Some(600) } else { Some(200) };
            assert_eq!(last_signed_in(&format!("{log}{}", line(600, msg))), expected, "{msg}");
        }
        // A line cut off while written is skipped.
        assert_eq!(last_signed_in(&format!("{log}aaa bbb Alex <a@exa")), Some(200));
        assert_eq!(last_signed_in(""), None);
    }

    #[test]
    fn finds_the_last_signature_of_a_repository() {
        let base = std::env::temp_dir().join(format!("trayward-gpg-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let line = |time: i64, msg: &str| format!("aaa bbb Alex <a@example.com> {time} +0100\t{msg}\n");
        // A long reflog: only its end is read, from inside some line.
        let repo = base.join("repo");
        let logs = repo.join(".git").join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let mut log = line(100, "commit: first").repeat(1_000);
        log += &line(900, "commit: last");
        assert!(log.len() as u64 > REFLOG_TAIL);
        std::fs::write(logs.join("HEAD"), &log).unwrap();
        std::fs::create_dir_all(repo.join("src").join("deep")).unwrap();
        assert_eq!(last_commit(&repo.join("src").join("deep")), Some(900));
        // A worktree: its `.git` file points at its own folder, relative to it.
        let wt = base.join("wt");
        let wt_git = repo.join(".git").join("worktrees").join("wt");
        std::fs::create_dir_all(wt_git.join("logs")).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: ../repo/.git/worktrees/wt\n").unwrap();
        std::fs::write(wt_git.join("logs").join("HEAD"), line(700, "commit (amend): x")).unwrap();
        assert_eq!(last_commit(&wt), Some(700));
        // A `.git` file that isn't one, and a repository without a reflog.
        let odd = base.join("odd");
        std::fs::create_dir_all(&odd).unwrap();
        std::fs::write(odd.join(".git"), "something else").unwrap();
        assert_eq!(last_commit(&odd), None);
        let fresh = base.join("fresh");
        std::fs::create_dir_all(fresh.join(".git")).unwrap();
        assert_eq!(last_commit(&fresh), None);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn finds_the_gpg_tools_where_git_says() {
        let dir = std::env::temp_dir().join(format!("trayward-gpg-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Without its tools the folder isn't GnuPG's.
        assert_ne!(bin_of(Some(dir.clone())), Some(dir.clone()));
        std::fs::write(dir.join(exe("gpg-connect-agent")), b"").unwrap();
        assert_eq!(bin_of(Some(dir.clone())), Some(dir.clone()));
        // Looked up only: whatever is installed, it's told without running anything.
        assert!(matches!(found(), Check::Found { .. }));
        // A tool that can't be started tells nothing: the agent of a setup without one.
        let setup = Setup { bin: dir.clone(), grip: "65015B".into(), default_ttl: 600, max_ttl: 7200 };
        assert_eq!(agent(&setup), None);
        assert_eq!(run(&dir.join("gpg.exe"), &["--version"]), None);
        // One that runs: its output (Cargo, as harmless as it gets).
        assert!(run(Path::new(env!("CARGO")), &["--version"]).is_some_and(|v| v.starts_with("cargo ")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real setup on this PC: the agent, the key's state and this repository's last signed commit.
    #[test]
    #[ignore = "needs GnuPG and git set up to sign"]
    fn reads_the_real_setup() {
        let setup = detect().expect("git signs with GPG");
        let started = std::time::Instant::now();
        let agent = agent(&setup);
        let signed = last_commit(Path::new(env!("CARGO_MANIFEST_DIR")));
        println!(
            "ttl {}/{} s, agent {agent:?} in {:?}, last signed {signed:?}",
            setup.default_ttl,
            setup.max_ttl,
            started.elapsed()
        );
        assert!(agent.is_some() && signed.is_some());
    }

    fn reading(cached: bool, agent: Option<u32>) -> Reading {
        Reading { cached, agent, agent_started: None, default_ttl: 600, max_ttl: 7200, last_commit: None }
    }

    #[test]
    fn gpg_timer_counts_from_the_unlocking() {
        let mut g = Timer::default();
        assert!(!g.update(reading(false, Some(7)), 1000));
        assert!(!g.view(1000).unwrap().unlocked);
        // Unlocked: the 10 minutes run from now, and that's worth saving.
        assert!(g.update(reading(true, Some(7)), 1030));
        assert_eq!(g.saved, Some((7, 1030)));
        assert_eq!(g.view(1100).unwrap().left, Some(530));
        // A commit restarts the 10 minutes; the 2 hours still count from unlocking.
        g.update(Reading { last_commit: Some(8000), ..reading(true, Some(7)) }, 8000);
        let v = g.view(8100).unwrap();
        assert_eq!((v.left, v.total), (Some(130), 7200));
        // Locked again: nothing to save.
        assert!(g.update(reading(false, Some(7)), 9000));
        assert_eq!(g.saved, None);
    }

    #[test]
    fn gpg_timer_remembers_across_restarts() {
        // The last run saw agent 7 unlock the key at 1000.
        let fresh = || Timer { saved: Some((7, 1000)), ..Timer::default() };
        let mut g = fresh();
        assert!(!g.update(reading(true, Some(7)), 2000));
        assert_eq!(g.view(2000).unwrap().left, None, "10 minutes after unlocking, nothing signed: past the estimate");
        let mut g = fresh();
        g.update(Reading { max_ttl: 28_800, default_ttl: 28_800, ..reading(true, Some(7)) }, 2000);
        assert_eq!(g.view(2000).unwrap().left, Some(27_800));
        // Another agent: the saved time is someone else's.
        let mut g = fresh();
        g.update(reading(true, Some(8)), 2000);
        assert_eq!(g.unlocked_at, None);
        // Unknown, but the agent started at 1500: at least until 1500 + 2 hours.
        let mut g = Timer::default();
        g.update(Reading { agent_started: Some(1500), ..reading(true, Some(7)) }, 2000);
        let v = g.view(2000).unwrap();
        assert_eq!((v.left, v.at_least), (Some(6700), true));
        // A saved time from before the agent started belongs to an older agent with the same pid.
        let mut g = fresh();
        g.update(Reading { agent_started: Some(1500), ..reading(true, Some(7)) }, 2000);
        assert_eq!(g.unlocked_at, None);
        // An agent restarted between two looks and already unlocked again.
        let mut g = Timer::default();
        g.update(reading(true, Some(7)), 1000);
        g.update(reading(true, Some(9)), 1030);
        assert_eq!(g.unlocked_at, Some(1030));
    }
}
