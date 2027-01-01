//! Trayward's hooks in Codex's own file (`~/.codex/hooks.json`): what they are, whether they're
//! there, and whether the user trusted them. Codex skips a hook until its user trusted it (at its
//! start, or with `/hooks`), and keeps that in its `config.toml`, which is only read here.

use super::{Agent, State};
use crate::hook;
use crate::i18n::t;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The events listened to, and whether each runs asynchronously: a prompt, an approval asked
/// for, a tool that's through (the approval was given), the turn's end.
pub(super) const EVENTS: &[(&str, bool)] = &[
    ("UserPromptSubmit", false),
    ("PermissionRequest", false),
    ("PostToolUse", true),
    ("Stop", false),
    ("Interrupt", false),
];

/// Seconds Codex waits for a hook at most; it takes no more than 3 for `Interrupt`.
const TIMEOUT_SECS: u64 = 10;
const INTERRUPT_SECS: u64 = 3;

/// How the hooks stand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hooks {
    pub state: State,
    /// The user trusted them in Codex: without that, Codex doesn't run them.
    pub trusted: bool,
}

/// What the flyout says of the hooks while a Codex session goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hint {
    /// They're off, and the session asks the user for approvals: until the user puts it away.
    Off,
    /// They're on, but Codex doesn't run them yet.
    Trust,
    Repair,
}

impl Hint {
    /// `hint`: the user didn't put [`Hint::Off`] away.
    pub fn of(codex: &crate::codex::Snapshot, hint: bool) -> Option<Hint> {
        if codex.sessions.iter().all(|s| s.status == crate::sessions::Status::Idle) {
            return None;
        }
        match codex.hooks {
            Hooks { state: State::Off, .. } => (hint && codex.asks).then_some(Hint::Off),
            Hooks { state: State::Outdated, .. } => Some(Hint::Repair),
            Hooks { trusted, .. } => (!trusted).then_some(Hint::Trust),
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Hint::Off => t("See when Codex needs your approval"),
            Hint::Trust => t("Enter /hooks in Codex to trust the hooks"),
            Hint::Repair => t("Repair Codex hooks"),
        }
    }
}

pub fn path(home: &Path) -> PathBuf {
    home.join("hooks.json")
}

/// The command line that runs `exe` in hook mode. Codex hands it to the session's shell: cmd or
/// PowerShell on Windows, which quote a program's path differently, so one with spaces goes
/// through cmd's `call`, which both read the same.
fn command(exe: &str) -> String {
    let arg = format!("{} {}", hook::ARG, hook::CODEX);
    let plain = |c: char| c.is_alphanumeric() || matches!(c, '/' | '.' | '_' | '-');
    if cfg!(windows) {
        if exe.chars().all(|c| plain(c) || matches!(c, '\\' | ':')) {
            format!("{exe} {arg}")
        } else {
            format!("cmd /d /c call \"{exe}\" {arg}")
        }
    } else if exe.chars().all(plain) {
        format!("{exe} {arg}")
    } else {
        format!("'{}' {arg}", exe.replace('\'', "'\\''"))
    }
}

pub(super) fn is_ours(handler: &Value) -> bool {
    let words: Option<Vec<&str>> = handler["command"].as_str().map(|c| c.split_whitespace().rev().take(2).collect());
    words.is_some_and(|w| w == [hook::CODEX, hook::ARG])
}

pub(super) fn handler(exe: &str, event: &str) -> Value {
    let timeout = if event == "Interrupt" { INTERRUPT_SECS } else { TIMEOUT_SECS };
    json!({ "type": "command", "command": command(exe), "timeout": timeout })
}

/// The program a command of ours runs ([`command`], undone).
fn program_of(command: &str) -> Option<PathBuf> {
    let run = command.trim().strip_suffix(hook::CODEX)?.trim_end().strip_suffix(hook::ARG)?.trim();
    let run = run.strip_prefix("cmd /d /c call ").unwrap_or(run);
    let quoted = |q: char| run.strip_prefix(q).and_then(|r| r.strip_suffix(q));
    let path = quoted('"').map(str::to_string).or_else(|| quoted('\'').map(|p| p.replace("'\\''", "'")));
    Some(PathBuf::from(path.unwrap_or_else(|| run.to_string())))
}

/// How the hooks of `program` stand in Codex's folder `home`.
pub fn current(home: &Path, program: &str) -> Hooks {
    let Ok(file) = super::read(&path(home)) else { return Hooks::default() };
    let state = super::state_of(Agent::Codex, &file, program);
    if state != State::On {
        return Hooks { state, trusted: false };
    }
    let config = std::fs::read_to_string(home.join("config.toml")).unwrap_or_default();
    Hooks { state, trusted: trusted(&path(home), &file, &config) }
}

/// Adds the hooks to Codex's file, or removes them.
pub fn set(home: &Path, on: bool, program: &str) -> Result<(), String> {
    super::set_in(Agent::Codex, home, path(home), on, program)
}

/// Brings the hooks up to date at the start: `program` moved here, or a newer version listens to
/// more. They're left to another copy that's still there: each change has Codex ask its user to
/// trust them again, also the change back.
pub fn repair(home: &Path, program: &str) {
    let Ok(file) = super::read(&path(home)) else { return };
    if super::state_of(Agent::Codex, &file, program) != State::Outdated {
        return;
    }
    let ours = EVENTS.iter().flat_map(|(event, _)| super::ours_in(Agent::Codex, &file, event));
    let elsewhere = ours
        .filter_map(|h| program_of(h["command"].as_str()?))
        .any(|other| other != Path::new(program) && !crate::os::gone(&other));
    if !elsewhere {
        let set = set(home, true, program);
        crate::log::state("codex hooks", set.is_err().then_some("they couldn't be pointed at where this exe is now"));
    }
}

/// Whether Codex's settings (`config`, its config.toml) have each of our hooks in `file` (at `at`) as
/// trusted: `[hooks.state."…/hooks.json:stop:0:0"]` with the hash of the hook as it is now, and
/// not switched off. Codex doesn't run one that changed since.
fn trusted(at: &Path, file: &Value, config: &str) -> bool {
    EVENTS.iter().all(|(event, _)| {
        let Some((group, index)) = place(file, event) else { return false };
        let key = format!("{}:{}:{group}:{index}", at.display(), label(event));
        let hook = &file["hooks"][event][group]["hooks"][index];
        let Some(hash) = trust_hash(event, hook) else { return false };
        states(config).any(|(name, own)| {
            let off = own.lines().any(|l| l.split_once('=').is_some_and(|(k, v)| is(k, "enabled") && is(v, "false")));
            crate::os::PathRules::HERE.same(&name, &key) && own.contains(&hash) && !off
        })
    })
}

fn is(text: &str, what: &str) -> bool {
    text.trim() == what
}

/// Codex's states of hooks in its settings: each one's key and its lines.
fn states(config: &str) -> impl Iterator<Item = (String, &str)> {
    config.split("\n[").filter_map(|table| {
        let (name, own) = table.trim_start_matches('[').split_once('\n')?;
        let name = name.trim().strip_prefix("hooks.state.")?.strip_suffix(']')?;
        // A TOML key in quotes: as it is in single ones, with escapes in double ones.
        let key = match name.strip_prefix('\'') {
            Some(raw) => raw.strip_suffix('\'')?.to_string(),
            None => serde_json::from_str(name).ok()?,
        };
        Some((key, own))
    })
}

/// The hash by which Codex knows a hook it may run: SHA-256 over the hook as JSON with sorted keys
/// (its `hook_hash`, `hooks/src/engine/discovery.rs`).
fn trust_hash(event: &str, hook: &Value) -> Option<String> {
    let identity = json!({
        "event_name": label(event),
        "hooks": [{
            "async": hook["async"] == true,
            "command": hook["command"],
            "timeout": hook["timeout"],
            "type": "command",
        }],
    });
    let hash = crate::os::sha256(identity.to_string().as_bytes()).ok()?;
    Some(hash.iter().fold("sha256:".to_string(), |text, b| format!("{text}{b:02x}")))
}

/// Where our hook is under `event`: its group's number, and its own in the group.
fn place(file: &Value, event: &str) -> Option<(usize, usize)> {
    file["hooks"][event].as_array()?.iter().enumerate().find_map(|(g, group)| {
        let i = group["hooks"].as_array()?.iter().position(is_ours)?;
        Some((g, i))
    })
}

/// An event's name in Codex's settings: `PostToolUse` is `post_tool_use`.
fn label(event: &str) -> String {
    let mut out = String::new();
    for c in event.chars() {
        if c.is_ascii_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// The fuzzer's: added to any file Codex could have, they're all there; removed, none is.
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) fn fuzz(file: &Value, config: &str) {
    if super::unexpected_in(Agent::Codex, file).is_none() {
        let mut file = file.clone();
        super::add_of(Agent::Codex, &mut file, "trayward");
        assert!(super::state_of(Agent::Codex, &file, "trayward") == State::On);
        let _ = trusted(Path::new("hooks.json"), &file, config);
        super::remove_of(Agent::Codex, &mut file);
        assert!(super::state_of(Agent::Codex, &file, "trayward") == State::Off);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_with_spaces_runs_in_every_shell() {
        if cfg!(windows) {
            assert_eq!(command(r"C:\bin\trayward.exe"), r"C:\bin\trayward.exe trayward-hook codex");
            let spaced = command(r"C:\my tools\trayward.exe");
            assert_eq!(spaced, "cmd /d /c call \"C:\\my tools\\trayward.exe\" trayward-hook codex");
        } else {
            assert_eq!(command("/usr/bin/trayward"), "/usr/bin/trayward trayward-hook codex");
            assert_eq!(command("/my tools/it's"), r"'/my tools/it'\''s' trayward-hook codex");
        }
        assert!(is_ours(&handler("/a b/trayward", "Stop")));
        assert!(!is_ours(&json!({"command": "echo trayward-hook"})) && !is_ours(&json!({"type": "mcp_tool"})));
    }

    /// Added next to the user's own hooks, trusted, and removed without a trace.
    #[test]
    fn goes_into_its_file_and_out_again() {
        let home = std::env::temp_dir().join(format!("trayward-codex-hooks-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let theirs =
            json!({"description": "mine", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "beep"}]}]}});
        std::fs::write(path(&home), theirs.to_string()).unwrap();
        let read = || super::super::read(&path(&home)).unwrap();
        assert_eq!(current(&home, "/bin/t"), Hooks::default());

        set(&home, true, "/bin/t").unwrap();
        assert_eq!(current(&home, "/bin/t"), Hooks { state: State::On, trusted: false });
        assert_eq!(current(&home, "/elsewhere/t").state, State::Outdated);
        let file = read();
        assert_eq!((place(&file, "Stop"), place(&file, "Interrupt")), (Some((1, 0)), Some((0, 0))));
        assert_eq!(file["hooks"]["PostToolUse"][0]["hooks"][0]["async"], true);
        assert_eq!(file["hooks"]["Interrupt"][0]["hooks"][0]["timeout"], 3);

        // Trusted once each of them is as it is now, not when one that's the user's own is.
        let at = path(&home).display().to_string();
        let state = |event: &str, group: usize, exe: &str| {
            let hook = Agent::Codex.handler(exe, event, event == "PostToolUse");
            let (name, hash) = (label(event), trust_hash(event, &hook).unwrap());
            format!("[hooks.state.'{at}:{name}:{group}:0']\ntrusted_hash = \"{hash}\"\n\n")
        };
        let four = |exe: &str| {
            ["UserPromptSubmit", "PermissionRequest", "PostToolUse", "Interrupt"].map(|e| state(e, 0, exe)).concat()
        };
        let trusts = |config: String| trusted(&path(&home), &file, &config);
        assert!(!trusts(four("/bin/t") + &state("Stop", 0, "/bin/t")));
        assert!(trusts("model = \"x\"\n\n".to_string() + &four("/bin/t") + &state("Stop", 1, "/bin/t")));
        assert!(!trusts(four("/bin/t") + &state("Stop", 1, "/old/t")), "trusted as it was before");
        assert!(!trusts(four("/bin/t") + state("Stop", 1, "/bin/t").trim_end() + "\nenabled = false\n"));
        // Keys in double quotes have their backslashes doubled; a project's own file is another.
        let all = four("/bin/t") + &state("Stop", 1, "/bin/t");
        let double = all.replace('\\', "\\\\").replace('\'', "\"");
        assert!(trusts(double));
        assert!(!trusts(all.replace(&at, "/project/.codex/hooks.json")));
        std::fs::write(home.join("config.toml"), all).unwrap();
        assert_eq!(current(&home, "/bin/t"), Hooks { state: State::On, trusted: true });

        set(&home, false, "").unwrap();
        assert_eq!(read(), theirs);
        let _ = std::fs::remove_dir_all(home);
    }

    /// The hash as Codex makes it, worked out apart from this code.
    #[test]
    fn knows_the_hash_codex_makes_of_a_hook() {
        let hook = json!({"type": "command", "command": "/bin/t trayward-hook codex", "timeout": 10});
        assert_eq!(
            trust_hash("Stop", &hook).unwrap(),
            "sha256:d554e15d0d32f5010200278e7c033de04785e3f4e54947f26b934feafd780f38"
        );
    }

    #[test]
    fn hints_at_hooks_only_while_codex_is_used() {
        use crate::sessions::Status;
        let snap = |state, trusted, status, asks| {
            let session = crate::codex::Session {
                id: "codex:a".into(),
                cwd: String::new(),
                title: String::new(),
                status,
                since: 0,
                model: None,
                context_tokens: 0,
                cache_until: None,
                reply: None,
            };
            crate::codex::Snapshot {
                sessions: vec![session],
                hooks: Hooks { state, trusted },
                asks,
                ..Default::default()
            }
        };
        let off = snap(State::Off, false, Status::Working, true);
        assert_eq!((Hint::of(&off, true), Hint::of(&off, false)), (Some(Hint::Off), None), "until it's put away");
        assert_eq!(Hint::of(&snap(State::Off, false, Status::Working, false), true), None, "its reviewer answers");
        assert_eq!(Hint::of(&snap(State::Off, false, Status::Idle, true), true), None);
        assert_eq!(Hint::of(&crate::codex::Snapshot::default(), true), None);
        assert_eq!(Hint::of(&snap(State::On, false, Status::Done, false), false), Some(Hint::Trust));
        assert_eq!(Hint::of(&snap(State::On, true, Status::Done, true), true), None);
        assert_eq!(Hint::of(&snap(State::Outdated, false, Status::Done, false), false), Some(Hint::Repair));
    }

    /// A copy that's gone is replaced; one that's still there keeps its hooks, and the user's own
    /// hooks keep their places.
    #[test]
    fn repairs_only_what_is_gone() {
        let home = std::env::temp_dir().join(format!("trayward-codex-repair-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let other = home.join("its other copy");
        std::fs::write(&other, "x").unwrap();
        let other = other.display().to_string();
        for exe in [other.as_str(), "/bin/t", "/it's/t", r"C:\a b\t.exe"] {
            assert_eq!(program_of(&command(exe)), Some(PathBuf::from(exe)));
        }
        set(&home, true, &other).unwrap();
        let mut file = super::super::read(&path(&home)).unwrap();
        let theirs = json!({"hooks": [{"type": "command", "command": "beep"}]});
        file["hooks"]["Stop"].as_array_mut().unwrap().push(theirs.clone());
        std::fs::write(path(&home), file.to_string()).unwrap();
        repair(&home, "/new/t");
        assert_eq!(current(&home, &other).state, State::On, "left to the other copy");
        std::fs::remove_file(&other).unwrap();
        repair(&home, "/new/t");
        assert_eq!(current(&home, "/new/t").state, State::On);
        let file = super::super::read(&path(&home)).unwrap();
        assert_eq!((place(&file, "Stop"), &file["hooks"]["Stop"][1]), (Some((0, 0)), &theirs));
        let _ = std::fs::remove_dir_all(home);
    }
}
