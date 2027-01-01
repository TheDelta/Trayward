//! Session tracking is a set of hooks in Claude Code's user settings
//! (`~/.claude/settings.json`) that run this exe in hook mode. This module
//! adds, updates and removes exactly those entries and leaves everything
//! else in the file as it was. The same for Codex's hooks (`~/.codex/hooks.json`), which Codex
//! runs only once the user trusted them there ([`codex`]).

pub mod codex;

use crate::hook;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// Hook events we listen to, and whether each runs asynchronously.
/// Tool events fire on every tool call, so they must not slow Claude down;
/// the rest are rare and run in order, so the app sees them in sequence.
const EVENTS: &[(&str, bool)] = &[
    ("SessionStart", false),
    ("UserPromptSubmit", false),
    ("Notification", false),
    ("PostToolUse", true),
    ("PostToolUseFailure", true),
    ("Stop", false),
    ("SubagentStart", false),
    ("SubagentStop", false),
    ("SessionEnd", false),
];

/// Seconds Claude Code waits for the hook at most. It normally takes a few ms.
const TIMEOUT_SECS: u64 = 10;

/// Whose hooks: each agent has its file, its events and its way to write a hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Agent {
    Claude,
    Codex,
}

impl Agent {
    fn events(self) -> &'static [(&'static str, bool)] {
        match self {
            Agent::Claude => EVENTS,
            Agent::Codex => codex::EVENTS,
        }
    }

    fn is_ours(self, handler: &Value) -> bool {
        match self {
            Agent::Claude => handler["args"].as_array().is_some_and(|a| a.len() == 1 && a[0] == hook::ARG),
            Agent::Codex => codex::is_ours(handler),
        }
    }

    fn handler(self, exe: &str, event: &str, is_async: bool) -> Value {
        let mut h = match self {
            Agent::Claude => json!({ "type": "command", "command": exe, "args": [hook::ARG], "timeout": TIMEOUT_SECS }),
            Agent::Codex => codex::handler(exe, event),
        };
        if is_async {
            h["async"] = Value::Bool(true);
        }
        h
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Off,
    On,
    /// Some of our hooks are there but not all, or they point to another exe.
    Outdated,
}

/// Our handlers under one event.
fn ours_in(agent: Agent, settings: &Value, event: &str) -> Vec<Value> {
    settings["hooks"][event]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .filter(|h| agent.is_ours(h))
        .cloned()
        .collect()
}

pub fn state(settings: &Value, exe: &str) -> State {
    state_of(Agent::Claude, settings, exe)
}

fn state_of(agent: Agent, settings: &Value, exe: &str) -> State {
    let mut any = false;
    let mut all = true;
    for &(event, is_async) in agent.events() {
        let ours = ours_in(agent, settings, event);
        any |= !ours.is_empty();
        all &= ours.len() == 1 && ours[0] == agent.handler(exe, event, is_async);
    }
    // Leftovers under events we no longer use also make it outdated.
    let stray = settings["hooks"].as_object().is_some_and(|m| {
        m.keys().any(|k| !agent.events().iter().any(|(e, _)| e == k) && !ours_in(agent, settings, k).is_empty())
    });
    match (any || stray, all && !stray) {
        (_, true) => State::On,
        (false, _) => State::Off,
        (true, false) => State::Outdated,
    }
}

/// Removes all of our handlers. Groups, events and the `hooks` object that
/// only became empty because of that are dropped too; anything that was
/// already empty is the user's and stays.
pub fn remove(settings: &mut Value) {
    remove_of(Agent::Claude, settings);
}

fn remove_of(agent: Agent, settings: &mut Value) {
    let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) else { return };
    let mut emptied_events = Vec::new();
    for (event, groups) in hooks.iter_mut() {
        let Some(groups) = groups.as_array_mut() else { continue };
        let before = groups.len();
        groups.retain_mut(|group| {
            let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) else { return true };
            let n = list.len();
            list.retain(|h| !agent.is_ours(h));
            !(list.is_empty() && n > 0)
        });
        if groups.is_empty() && before > 0 {
            emptied_events.push(event.clone());
        }
    }
    for event in &emptied_events {
        hooks.shift_remove(event);
    }
    if hooks.is_empty() && !emptied_events.is_empty() {
        if let Some(obj) = settings.as_object_mut() {
            obj.shift_remove("hooks");
        }
    }
}

/// Adds our handlers, or brings those there up to date in their places.
pub fn add(settings: &mut Value, exe: &str) {
    add_of(Agent::Claude, settings, exe);
}

/// Brings our handlers in `hooks` up to date where they are, and says under which events: Codex
/// knows a hook it may run by its place, the user's own after ours too.
fn renew(agent: Agent, hooks: &mut Map<String, Value>, exe: &str) -> Vec<&'static str> {
    let mut there = Vec::new();
    for &(event, is_async) in agent.events() {
        let groups = hooks.get_mut(event).and_then(Value::as_array_mut).into_iter().flatten();
        let lists = groups.filter_map(|g| g.get_mut("hooks").and_then(Value::as_array_mut));
        if let Some(first) = lists.flatten().find(|h| agent.is_ours(h)) {
            *first = agent.handler(exe, event, is_async);
            there.push(event);
        }
    }
    there
}

fn add_of(agent: Agent, settings: &mut Value, exe: &str) {
    // One each and none elsewhere: brought up to date where they are, so nothing moves.
    let mut renewed = settings.clone();
    let hooks = renewed.get_mut("hooks").and_then(Value::as_object_mut);
    let there = hooks.map(|hooks| renew(agent, hooks, exe)).unwrap_or_default();
    if only_once(agent, &renewed) {
        *settings = renewed;
        add_missing(agent, settings, exe, |event| !there.contains(&event));
    } else {
        remove_of(agent, settings);
        add_missing(agent, settings, exe, |_| true);
    }
}

/// Whether each event has one handler of ours at most, and no event we don't use has any.
fn only_once(agent: Agent, settings: &Value) -> bool {
    settings.get("hooks").and_then(Value::as_object).is_some_and(|hooks| {
        hooks.keys().all(|event| {
            let used = agent.events().iter().any(|(e, _)| e == event);
            ours_in(agent, settings, event).len() <= usize::from(used)
        })
    })
}

/// Adds our handlers under the events `missing` names, each at the end.
fn add_missing(agent: Agent, settings: &mut Value, exe: &str, missing: impl Fn(&str) -> bool) {
    if !settings.is_object() {
        *settings = Value::Object(Map::new());
    }
    let Some(settings) = settings.as_object_mut() else { return };
    let hooks = settings.entry("hooks").or_insert_with(|| Value::Object(Map::new()));
    if !hooks.is_object() {
        *hooks = Value::Object(Map::new());
    }
    let Some(hooks) = hooks.as_object_mut() else { return };
    for &(event, is_async) in agent.events().iter().filter(|(event, _)| missing(event)) {
        let groups = hooks.entry(event).or_insert_with(|| Value::Array(Vec::new()));
        if !groups.is_array() {
            *groups = Value::Array(Vec::new());
        }
        if let Some(groups) = groups.as_array_mut() {
            groups.push(json!({ "hooks": [agent.handler(exe, event, is_async)] }));
        }
    }
}

// ---------- the settings file ----------

pub fn settings_path(config_dir: &Path) -> PathBuf {
    config_dir.join("settings.json")
}

fn read(path: &Path) -> Result<Value, String> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(json!({})),
        // Some editors put a byte order mark first.
        Ok(text) => serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("{} isn't valid JSON ({e}). Fix it first; it was left unchanged.", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(crate::i18n::f("Can't read {0}: {1}", &[&path.display(), &e])),
    }
}

/// Writes through a temporary file and a rename, so Claude Code never
/// reads a half-written file.
fn write(path: &Path, value: &Value) -> Result<(), String> {
    let mut text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    text.push('\n');
    let tmp = path.with_extension(format!("json.trayward-{}.tmp", std::process::id()));
    crate::os::replace_file(path, &tmp, text.as_bytes())
        .map_err(|e| crate::i18n::f("Can't write {0}: {1}", &[&path.display(), &e]))
}

pub fn exe_path() -> Result<String, String> {
    std::env::current_exe()
        .map(|p| p.display().to_string())
        .map_err(|e| crate::i18n::f("Can't find this app's exe: {0}", &[&e]))
}

pub fn current(config_dir: &Path) -> State {
    exe_path().map_or(State::Off, |exe| current_for(config_dir, &exe))
}

/// [`current`] for the hooks of `program` (another program than this one: the Linux app's
/// settings window asks for its tray's).
pub fn current_for(config_dir: &Path, program: &str) -> State {
    read(&settings_path(config_dir)).map_or(State::Off, |v| state(&v, program))
}

/// Turns tracking on or off by editing the settings file.
pub fn set(config_dir: &Path, on: bool) -> Result<(), String> {
    // Removing needs no program: off works also when this exe's path can't be found.
    let program = if on { exe_path()? } else { String::new() };
    set_for(config_dir, on, &program)
}

/// [`set`], with the hooks running `program` (the Linux app's tray, from its settings window).
pub fn set_for(config_dir: &Path, on: bool, program: &str) -> Result<(), String> {
    set_in(Agent::Claude, config_dir, settings_path(config_dir), on, program)
}

fn set_in(agent: Agent, dir: &Path, path: PathBuf, on: bool, program: &str) -> Result<(), String> {
    // The file itself, where the settings are a link to it (dotfiles): the
    // rename would otherwise put a plain file in the link's place.
    // A link to nothing (its dotfiles not there yet) is left alone too.
    let linked = std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink());
    let path = if linked {
        std::fs::canonicalize(&path).map_err(|_| {
            let to = std::fs::read_link(&path).map(|t| t.display().to_string()).unwrap_or_default();
            crate::i18n::f("{0} links to {1}, which isn't there; it was left unchanged.", &[&path.display(), &to])
        })?
    } else {
        path
    };
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // Read, change, write; again if something else changed the file meanwhile.
    for _ in 0..3 {
        let before = read(&path)?;
        let mut v = before.clone();
        if let Some(what) = unexpected_in(agent, &v) {
            return Err(format!("{}: {what}; it was left unchanged.", path.display()));
        }
        if on {
            add_of(agent, &mut v, program);
        } else {
            remove_of(agent, &mut v);
        }
        if v == before {
            return Ok(());
        }
        if read(&path)? == before {
            return write(&path, &v);
        }
    }
    Err(format!("{} keeps changing; it was left unchanged.", path.display()))
}

#[cfg(any(test, feature = "fuzzing"))]
pub(crate) fn unexpected(settings: &Value) -> Option<String> {
    unexpected_in(Agent::Claude, settings)
}

/// What in the settings isn't shaped as the agent writes it, where our
/// entries go. Such a file is the user's to fix: nothing of theirs is replaced.
fn unexpected_in(agent: Agent, settings: &Value) -> Option<String> {
    if !settings.is_object() {
        return Some("it doesn't contain a JSON object".into());
    }
    let hooks = &settings["hooks"];
    if hooks.is_null() {
        return None;
    }
    let Some(hooks) = hooks.as_object() else { return Some("\"hooks\" isn't an object".into()) };
    agent
        .events()
        .iter()
        .find(|(event, _)| hooks.get(*event).is_some_and(|groups| !groups.is_array()))
        .map(|(event, _)| format!("\"hooks.{event}\" isn't a list"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = "C:\\apps\\trayward.exe";

    #[test]
    fn add_then_remove_restores_original() {
        let original = json!({
            "model": "opus",
            "hooks": {
                "Stop": [{ "hooks": [{ "type": "command", "command": "notify-send done" }] }]
            },
            "permissions": { "allow": [] }
        });
        let mut v = original.clone();
        assert_eq!(state(&v, EXE), State::Off);
        add(&mut v, EXE);
        assert_eq!(state(&v, EXE), State::On);
        // The user's own Stop hook is untouched and still first.
        assert_eq!(v["hooks"]["Stop"][0]["hooks"][0]["command"], "notify-send done");
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(v["hooks"]["PostToolUse"][0]["hooks"][0]["async"], true);
        assert_eq!(v["hooks"]["Stop"][1]["hooks"][0].get("async"), None);
        remove(&mut v);
        assert_eq!(v, original);
        // Key order is kept too.
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["model", "hooks", "permissions"]);
    }

    #[test]
    fn remove_drops_empty_hooks_object() {
        let mut v = json!({ "a": 1 });
        add(&mut v, EXE);
        remove(&mut v);
        assert_eq!(v, json!({ "a": 1 }));
    }

    #[test]
    fn remove_keeps_users_own_empty_entries() {
        let original = json!({ "hooks": { "PreCompact": [], "Stop": [{ "hooks": [] }] } });
        let mut v = original.clone();
        add(&mut v, EXE);
        remove(&mut v);
        assert_eq!(v, original);
    }

    #[test]
    fn add_is_idempotent() {
        let mut once = json!({});
        add(&mut once, EXE);
        let mut twice = once.clone();
        add(&mut twice, EXE);
        assert_eq!(once, twice);
    }

    #[test]
    fn detects_moved_exe_and_partial_installs() {
        let mut v = json!({});
        add(&mut v, "C:\\old\\trayward.exe");
        assert_eq!(state(&v, EXE), State::Outdated);
        let mut partial = json!({});
        add(&mut partial, EXE);
        partial["hooks"].as_object_mut().unwrap().remove("Stop");
        assert_eq!(state(&partial, EXE), State::Outdated);
        let mut stray = json!({});
        add(&mut stray, EXE);
        stray["hooks"]["PreCompact"] = json!([{ "hooks": [Agent::Claude.handler(EXE, "", false)] }]);
        assert_eq!(state(&stray, EXE), State::Outdated);
        add(&mut stray, EXE);
        assert_eq!(state(&stray, EXE), State::On);
    }

    #[test]
    fn leaves_settings_it_does_not_understand_alone() {
        assert_eq!(unexpected(&json!({})), None);
        assert_eq!(unexpected(&json!({"hooks": {"Stop": [], "Other": "x"}})), None);
        assert!(unexpected(&json!([1])).is_some());
        assert!(unexpected(&json!({"hooks": "soon"})).unwrap().contains("hooks"));
        assert!(unexpected(&json!({"hooks": {"Stop": {"a": 1}}})).unwrap().contains("hooks.Stop"));
    }

    #[test]
    fn tolerates_odd_shapes() {
        let mut v = json!({ "hooks": { "Stop": "nonsense", "Foo": [{ "matcher": "x" }] } });
        add(&mut v, EXE);
        assert_eq!(state(&v, EXE), State::On);
        // Groups without a hooks list belong to the user and stay.
        assert_eq!(v["hooks"]["Foo"], json!([{ "matcher": "x" }]));
        remove(&mut v);
        assert_eq!(v["hooks"]["Foo"], json!([{ "matcher": "x" }]));
        // Not an object at all, or hooks that aren't one: ours go in all the same.
        let mut list = json!([1, 2]);
        add(&mut list, EXE);
        assert_eq!(state(&list, EXE), State::On);
        let mut odd = json!({ "hooks": 5 });
        add(&mut odd, EXE);
        assert_eq!(state(&odd, EXE), State::On);
        // Nothing to remove from where there are no hooks.
        let mut none = json!({ "hooks": "x" });
        remove(&mut none);
        assert_eq!(none, json!({ "hooks": "x" }));
    }

    fn config_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trayward-tracking-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn switches_tracking_in_a_settings_file() {
        crate::i18n::set(crate::i18n::Choice::English);
        let dir = config_dir("switch");
        // No folder, no file yet: off, and switching off changes nothing.
        assert_eq!(current(&dir), State::Off);
        set(&dir, false).unwrap();
        assert!(!settings_path(&dir).exists());
        set(&dir, true).unwrap();
        assert_eq!(current(&dir), State::On);
        // Switched on again: nothing to write.
        set(&dir, true).unwrap();
        let text = std::fs::read_to_string(settings_path(&dir)).unwrap();
        assert!(text.ends_with("}\n") && text.contains(hook::ARG));
        set(&dir, false).unwrap();
        assert_eq!(current(&dir), State::Off);
        assert_eq!(std::fs::read_to_string(settings_path(&dir)).unwrap(), "{}\n");
        // No temporary file is left behind.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_settings_as_editors_leave_them() {
        let dir = config_dir("editors");
        std::fs::create_dir_all(&dir).unwrap();
        let path = settings_path(&dir);
        std::fs::write(&path, "  \n").unwrap();
        assert_eq!(read(&path), Ok(json!({})));
        std::fs::write(&path, "\u{feff}{\"model\": \"opus\"}").unwrap();
        set(&dir, true).unwrap();
        let v = read(&path).unwrap();
        assert_eq!((v["model"].as_str(), state(&v, &exe_path().unwrap())), (Some("opus"), State::On));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn leaves_a_settings_file_it_cannot_use_alone() {
        crate::i18n::set(crate::i18n::Choice::English);
        let dir = config_dir("broken");
        std::fs::create_dir_all(&dir).unwrap();
        let path = settings_path(&dir);
        // Not JSON: unchanged, with a word why.
        std::fs::write(&path, "{ cut off").unwrap();
        assert!(set(&dir, true).unwrap_err().contains("isn't valid JSON"));
        assert_eq!(current(&dir), State::Off);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ cut off");
        // Hooks Claude Code wouldn't write.
        std::fs::write(&path, r#"{"hooks": {"Stop": "x"}}"#).unwrap();
        assert!(set(&dir, true).unwrap_err().contains("hooks.Stop"));
        // A folder where the file should be: it can't be read.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir_all(&path).unwrap();
        assert!(set(&dir, true).unwrap_err().starts_with("Can't read"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_settings_file_that_cannot_be_written_stays() {
        crate::i18n::set(crate::i18n::Choice::English);
        let dir = config_dir("unwritable");
        // Where the file would go, its folder is a file.
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        std::fs::write(&dir, b"").unwrap();
        assert!(set(&dir, true).is_err());
        let err = write(&dir.join("settings.json"), &json!({})).unwrap_err();
        assert!(err.starts_with("Can't write"), "{err}");
        assert!(exe_path().unwrap().contains("trayward_core"));
        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    fn writes_through_a_link_to_the_file_it_points_to() {
        let dir = config_dir("link");
        let real = dir.join("dotfiles").join("claude-settings.json");
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&real, "{}").unwrap();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&real, settings_path(&dir));
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&real, settings_path(&dir));
        // Windows makes links only in developer mode or as an administrator (as in CI).
        if cfg!(unix) || std::env::var_os("CI").is_some() {
            linked.as_ref().unwrap();
        }
        if linked.is_ok() {
            set(&dir, true).unwrap();
            assert!(std::fs::symlink_metadata(settings_path(&dir)).unwrap().file_type().is_symlink());
            assert!(std::fs::read_to_string(&real).unwrap().contains(hook::ARG));
            // A link to a file that isn't there stays a link, and nothing is made.
            std::fs::remove_file(&real).unwrap();
            assert!(set(&dir, false).unwrap_err().contains("isn't there"));
            assert!(std::fs::symlink_metadata(settings_path(&dir)).unwrap().file_type().is_symlink());
            assert!(!real.exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
