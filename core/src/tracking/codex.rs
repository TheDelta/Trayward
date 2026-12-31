//! Trayward's hooks in Codex's own file (`~/.codex/hooks.json`): what they are, whether they're
//! there, and whether the user trusted them. Codex skips a hook until its user trusted it (at its
//! start, or with `/hooks`), and keeps that in its `config.toml`, which is only read here.

use super::{Agent, State};
use crate::hook;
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

/// How the hooks of `program` stand in Codex's folder `home`.
pub fn current(home: &Path, program: &str) -> Hooks {
    let Ok(file) = super::read(&path(home)) else { return Hooks::default() };
    let state = super::state_of(Agent::Codex, &file, program);
    if state != State::On {
        return Hooks { state, trusted: false };
    }
    let config = std::fs::read_to_string(home.join("config.toml")).unwrap_or_default();
    Hooks { state, trusted: trusted(&file, &config) }
}

/// Adds the hooks to Codex's file, or removes them.
pub fn set(home: &Path, on: bool, program: &str) -> Result<(), String> {
    super::set_in(Agent::Codex, home, path(home), on, program)
}

/// Whether Codex's settings (`config`, its config.toml) have each of our hooks in `file` as
/// trusted: `[hooks.state."…/hooks.json:stop:0:0"]` with a `trusted_hash`. Whether the hash is
/// still right only Codex knows; a changed hook it shows for review itself.
fn trusted(file: &Value, config: &str) -> bool {
    EVENTS.iter().all(|(event, _)| {
        let Some((group, index)) = place(file, event) else { return false };
        let key = format!("hooks.json:{}:{group}:{index}", label(event));
        config.match_indices(&key).any(|(at, key)| {
            let rest = config.get(at + key.len()..).unwrap_or_default();
            // To the next hook's or the next table.
            let own = rest.split("\n[").next().and_then(|r| r.split("hooks.json:").next()).unwrap_or_default();
            own.starts_with(['"', '\'']) && own.contains("trusted_hash")
        })
    })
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
        let _ = trusted(&file, config);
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

        // Trusted once each of them is, not when one that's the user's own is.
        let state = |event: &str, group: usize| {
            format!("[hooks.state.'C:\\x\\.codex\\hooks.json:{event}:{group}:0']\ntrusted_hash = \"sha256:1\"\n\n")
        };
        let four = ["user_prompt_submit", "permission_request", "post_tool_use", "interrupt"].map(|e| state(e, 0));
        std::fs::write(home.join("config.toml"), four.concat() + &state("stop", 0)).unwrap();
        assert!(!current(&home, "/bin/t").trusted);
        let off = "[hooks.state.\"/x/hooks.json:stop:1:0\"]\nenabled = false\n[other]\ntrusted_hash = 1\n";
        assert!(!trusted(&file, &(four.concat() + off)));
        std::fs::write(home.join("config.toml"), four.concat() + &state("stop", 1)).unwrap();
        assert_eq!(current(&home, "/bin/t"), Hooks { state: State::On, trusted: true });

        set(&home, false, "").unwrap();
        assert_eq!(read(), theirs);
        let _ = std::fs::remove_dir_all(home);
    }
}
