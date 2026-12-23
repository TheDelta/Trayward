//! VS Code windows, as far as reading goes: which one a session belongs to and
//! its name. Bringing a session's tab to the front is the app's (on Windows,
//! `src/vscode_switch.rs`).
//!
//! Claude Code's VS Code extension writes a lock file per window to
//! `~/.claude/ide/*.lock` listing its workspace folders (for WSL windows, in the
//! distribution's `~/.claude`). The folder that contains the session's working
//! directory tells the window. Its name is what VS Code's `window.title` makes of
//! that folder, or the folder's own name.
//!
//! Paths compare as the system does (`os::PathRules`): on Windows without regard to case and
//! with `\` and `/` alike; elsewhere with case, and a `\` is part of a name; a trailing
//! separator doesn't count.

use crate::os;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// One VS Code window, as Claude Code's extension describes it in its lock file.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeLock {
    /// VS Code's process (on Windows its main one; in WSL the server's, inside Linux).
    pub pid: u32,
    #[serde(default)]
    pub workspace_folders: Vec<String>,
}

/// VS Code's product folders under [`os::config_home`]: the stable and the Insiders build.
pub(crate) const PRODUCTS: [&str; 2] = ["Code", "Code - Insiders"];

/// VS Code's main program, by the name the process list has for it.
const PROGRAMS: [&str; 2] = os::system::VSCODE_PROGRAMS;

/// How this system compares paths (case, separators).
const PATHS: os::PathRules = os::PathRules::HERE;

/// The window (by its lock) and folder holding `cwd`: the deepest matching
/// workspace folder wins. With `single_only`, multi-root windows are skipped
/// (VS Code only focuses a window by folder when that folder is all it has).
pub fn find_folder<'a>(locks: &'a [IdeLock], cwd: &str, single_only: bool) -> Result<(&'a IdeLock, &'a str), String> {
    let mut best: Option<(&IdeLock, &str)> = None;
    let mut multi_root = false;
    for lock in locks {
        for folder in &lock.workspace_folders {
            if !PATHS.contains(folder, cwd) {
                continue;
            }
            if single_only && lock.workspace_folders.len() > 1 {
                multi_root = true;
                continue;
            }
            if best.is_none_or(|(_, f)| PATHS.normalize(folder).len() > PATHS.normalize(f).len()) {
                best = Some((lock, folder));
            }
        }
    }
    best.ok_or_else(|| {
        if multi_root {
            crate::i18n::t("The session's folder is part of a multi-root workspace, which can't be switched to.").into()
        } else {
            crate::i18n::t("No open VS Code window has this session's folder. Was the window closed?").into()
        }
    })
}

/// IDE lock files in `config_dir`. With `check_alive`, locks of VS Code processes
/// that exited are skipped (WSL lock pids can't be checked from Windows).
pub fn read_locks(config_dir: &Path, check_alive: bool) -> Vec<IdeLock> {
    let Ok(entries) = std::fs::read_dir(config_dir.join("ide")) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("lock")))
        .filter_map(|e| {
            let lock = serde_json::from_slice::<IdeLock>(&std::fs::read(e.path()).ok()?).ok()?;
            // A lock left behind by a crash may name a pid another program has by now.
            let written = e.metadata().and_then(|m| m.modified()).ok();
            let written =
                written.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
            let alive = os::process_alive(lock.pid, None) && written.is_none_or(|w| os::started_by(lock.pid, w));
            (!check_alive || alive).then_some(lock)
        })
        .collect()
}

/// The workspace folder holding `cwd`, multi-root windows included.
pub fn workspace_folder(locks: &[IdeLock], cwd: &str) -> Option<String> {
    find_folder(locks, cwd, false).ok().map(|(_, f)| f.to_string())
}

/// Whether any lock names a folder holding `cwd`.
pub fn locked(locks: &[IdeLock], cwd: &str) -> bool {
    locks.iter().any(|l| l.workspace_folders.iter().any(|f| PATHS.contains(f, cwd)))
}

/// `cwd`, or the nearest folder above it, that is open in a VS Code window:
/// VS Code has it among its windows' folders (`open`), and a window's title
/// names it (`name_of` gives a folder's window name). For when no lock names
/// the folder: Claude Code's extension sometimes loses its lock files while
/// the window stays open (seen when a window updates the extension while
/// others keep the old one). A title alone isn't enough: another window's
/// title can name a folder of the same name, or a file named like it.
fn folder_by_title(cwd: &str, titles: &[String], open: &[String], name_of: impl Fn(&Path) -> String) -> Option<String> {
    let mut dir = Some(Path::new(cwd));
    while let Some(d) = dir.filter(|d| d.file_name().is_some()) {
        let path = d.to_string_lossy();
        if open.iter().any(|f| PATHS.same(f, &path)) {
            let name = name_of(d);
            if titles.iter().any(|t| title_is(t, &name)) {
                return Some(path.into_owned());
            }
        }
        dir = d.parent();
    }
    None
}

/// The folders of VS Code's windows on this PC, as VS Code records them in its
/// `storage.json` to restore them. It keeps the record while it runs, so a window
/// just closed may still be in it: the window's title confirms it.
fn window_folders() -> Vec<String> {
    let Some(config) = os::config_home() else { return Vec::new() };
    let mut folders = Vec::new();
    for product in PRODUCTS {
        let file = config.join(product).join("User").join("globalStorage").join("storage.json");
        let Ok(v) = std::fs::read(&file).map(|b| serde_json::from_slice::<serde_json::Value>(&b).unwrap_or_default())
        else {
            continue;
        };
        let state = &v["windowsState"];
        let windows =
            state["openedWindows"].as_array().into_iter().flatten().chain(std::iter::once(&state["lastActiveWindow"]));
        folders.extend(windows.filter_map(|w| w["folder"].as_str()).filter_map(file_uri_path));
    }
    folders
}

/// A `file://` URI's path: `file:///c%3A/dev/app` → `c:\dev\app` on Windows,
/// `file:///home/u/app` → `/home/u/app` elsewhere; `None` for other URIs (remote windows).
pub(crate) fn file_uri_path(uri: &str) -> Option<String> {
    let path = String::from_utf8(crate::percent::decoded(uri.strip_prefix("file:///")?)).ok()?;
    Some(PATHS.from_file_uri(&path))
}

/// The folder of the open VS Code window holding `cwd` on this PC, found by the
/// window titles of VS Code's main process `pid` (none where the system doesn't
/// tell them, see [`os::window_titles`]).
pub fn folder_by_window(pid: u32, cwd: &str, user_template: Option<&str>) -> Option<String> {
    let titles = os::window_titles(pid);
    if titles.is_empty() {
        return None;
    }
    folder_by_title(cwd, &titles, &window_folders(), |d| window_name(d, user_template))
}

/// The folder of the open VS Code window holding `cwd` on this PC (not in WSL),
/// from its lock or, without one, from the window titles.
pub fn local_folder(locks: &[IdeLock], cwd: &str, user_template: Option<&str>) -> Option<String> {
    if locked(locks, cwd) {
        return workspace_folder(locks, cwd);
    }
    folder_by_window(main_pid()?, cwd, user_template)
}

// ---------- window names ----------

/// The string value of `"key"` in a settings file. VS Code settings allow
/// comments and trailing commas, so this looks for the key instead of parsing
/// the whole file.
pub(crate) fn setting_string(text: &str, key: &str) -> Option<String> {
    let quoted = format!("\"{key}\"");
    // Every place the key stands: what's before it, and what follows.
    for (at, _) in text.match_indices(&quoted) {
        let (Some(before), Some(after)) = (text.get(..at), text.get(at + quoted.len()..)) else { continue };
        let line = before.rsplit_once('\n').map_or(before, |(_, line)| line);
        if line.contains("//") {
            continue; // commented out
        }
        let Some(value) = after.trim_start().strip_prefix(':').map(str::trim_start) else { continue };
        if !value.starts_with('"') {
            continue;
        }
        // Find the closing quote, skipping escaped characters.
        let bytes = value.as_bytes();
        let mut i = 1;
        while let Some(&b) = bytes.get(i).filter(|&&b| b != b'"') {
            i += if b == b'\\' { 2 } else { 1 };
        }
        return serde_json::from_str::<String>(value.get(..=i)?).ok();
    }
    None
}

/// The fixed start of a `window.title` template: text and the folder name,
/// up to the first part that changes with the open file. `"🚀 Shop | ${activeEditorShort}…"`
/// gives `🚀 Shop`; `"🧩 ${rootName}${separator}…"` gives `🧩 my-app`.
pub(crate) fn title_prefix(template: &str, root: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = template;
    loop {
        let Some((text, after)) = rest.split_once("${") else {
            out.push_str(rest);
            break;
        };
        out.push_str(text);
        let Some((variable, then)) = after.split_once('}') else { break };
        match variable {
            "rootName" | "rootNameShort" | "folderName" => out.push_str(root),
            _ => break,
        }
        rest = then;
    }
    let trimmed = out.trim().trim_end_matches(|c: char| c.is_whitespace() || "|-–—·:•".contains(c)).trim_end();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// The folder under [`os::config_home`] of the editor whose program is `program` (its file or
/// path): VS Code's, or that of an editor built on it.
fn product_of(program: &str) -> &'static str {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program).to_ascii_lowercase();
    match name.strip_suffix(".exe").unwrap_or(&name) {
        "code - insiders" | "code-insiders" => "Code - Insiders",
        "cursor" => "Cursor",
        "windsurf" => "Windsurf",
        "vscodium" | "codium" => "VSCodium",
        _ => "Code",
    }
}

/// The user-level `window.title` of the editor whose program is `program`, if set.
pub fn user_window_title(program: &str) -> Option<String> {
    let file = os::config_home()?.join(product_of(program)).join("User").join("settings.json");
    setting_string(&std::fs::read_to_string(file).ok()?, "window.title")
}

/// What VS Code calls the window of `folder` (a path to it this PC can read): the
/// fixed part of its `window.title`, or the folder name.
pub fn window_name(folder: &Path, user_template: Option<&str>) -> String {
    let root = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let workspace = std::fs::read_to_string(crate::demo::on_disk(folder).join(".vscode").join("settings.json"))
        .ok()
        .and_then(|t| setting_string(&t, "window.title"));
    workspace.as_deref().or(user_template).and_then(|t| title_prefix(t, &root)).unwrap_or(root)
}

// ---------- VS Code's processes ----------

/// VS Code's main process among the processes `table`: one named `program` whose
/// parent isn't the same program.
pub fn main_process(table: &std::collections::HashMap<u32, os::ProcEntry>, program: &str) -> Option<u32> {
    table
        .iter()
        .filter(|(_, e)| e.name.eq_ignore_ascii_case(program))
        .find(|(_, e)| table.get(&e.parent).is_none_or(|p| !p.name.eq_ignore_ascii_case(program)))
        .map(|(pid, _)| *pid)
}

/// The running VS Code's main process on this PC.
pub fn main_pid() -> Option<u32> {
    let table = os::process_table();
    PROGRAMS.iter().find_map(|program| main_process(&table, program))
}

/// The running VS Code's user-level `window.title`, if set (the stable one's while none runs).
pub fn running_window_title() -> Option<String> {
    let table = os::process_table();
    let running = PROGRAMS.iter().find(|program| main_process(&table, program).is_some());
    user_window_title(running.or(PROGRAMS.first())?)
}

/// Path of the running VS Code's program.
pub fn running_exe() -> Option<PathBuf> {
    os::process_image(main_pid()?)
}

// ---------- window titles ----------

/// Whether a VS Code window title belongs to the window named `name` (the
/// start of a custom `window.title`, or the folder in VS Code's default
/// "file - folder - Visual Studio Code").
pub fn title_is(title: &str, name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && (title.strip_prefix(name).is_some_and(|rest| {
            // A whole name: not the start of a longer one.
            rest.chars().next().is_none_or(char::is_whitespace)
        }) || title.split(" - ").any(|p| p.split(" [").next().unwrap_or(p).trim() == name))
}

/// A finished session not looked at yet, as far as matching it to a window goes.
pub struct Unseen<'a> {
    pub id: &'a str,
    /// Its VS Code window's name, or the folder.
    pub window: &'a str,
    /// The conversation's title, if any.
    pub title: Option<&'a str>,
}

/// The finished sessions the VS Code window titled `title` shows, when that
/// is clear: the one whose conversation the title names (its tab is active),
/// or the only one in that window. A window with several gives none, since
/// which tab was looked at isn't known.
pub fn seen_in<'a>(title: &str, unseen: &[Unseen<'a>]) -> Vec<&'a str> {
    let here: Vec<&Unseen> = unseen.iter().filter(|u| title_is(title, u.window)).collect();
    let named: Vec<&str> = here
        .iter()
        .filter(|u| u.title.is_some_and(|t| !t.trim().is_empty() && title.contains(t.trim())))
        .map(|u| u.id)
        .collect();
    match (named.is_empty(), here.as_slice()) {
        (false, _) => named,
        (true, [only]) => vec![only.id],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lock(pid: u32, folders: &[&str]) -> IdeLock {
        IdeLock { pid, workspace_folders: folders.iter().map(|f| here(f)).collect() }
    }

    /// A Windows path as this system writes it: on Linux `c:\dev\app` is `/c/dev/app` (a `\`
    /// isn't a separator there). Other paths stay as they are.
    fn here(path: &str) -> String {
        let drive = path.as_bytes().get(1) == Some(&b':');
        if cfg!(windows) || !drive {
            path.to_string()
        } else {
            format!("/{}", path.replace(':', "").replace(r"\", "/"))
        }
    }

    #[test]
    fn matches_window_titles() {
        assert!(title_is("📊 my-app | README.md (main)", "📊 my-app"));
        assert!(title_is("README.md - my-app - Visual Studio Code", "my-app"));
        assert!(title_is("notes.md - infrastructure [WSL: Ubuntu] (main)", "infrastructure"));
        assert!(!title_is("README.md - my-app-old - Visual Studio Code", "my-app"));
        assert!(!title_is("anything", " "));
        assert!(!title_is("📊 my-app-old | x (main)", "📊 my-app"));
    }

    #[test]
    fn finds_the_session_a_window_shows() {
        let u = |id, window, title| Unseen { id, window, title };
        let one = [u("a", "shop", Some("Fix the cart")), u("b", "api", None)];
        assert_eq!(seen_in("shop | cart.rs (main)", &one), ["a"]);
        assert!(seen_in("docs | x.md", &one).is_empty());
        // Two in one window: only the one its title names.
        let two = [u("a", "shop", Some("Fix the cart")), u("c", "shop", Some("Add a test"))];
        assert!(seen_in("shop | cart.rs (main)", &two).is_empty());
        assert_eq!(seen_in("shop | Fix the cart (main)", &two), ["a"]);
    }

    #[test]
    fn picks_deepest_single_folder_window() {
        let locks =
            [lock(1, &["c:\\dev"]), lock(2, &["c:/dev/tools/my-app/"]), lock(3, &["c:\\dev\\tools\\my-app-old"])];
        let (l, f) = find_folder(&locks, &here("c:\\dev\\tools\\my-app\\src"), true).unwrap();
        assert_eq!((l.pid, f), (2, here("c:/dev/tools/my-app/").as_str()));
        let (l, _) = find_folder(&locks, &here("c:\\dev\\other"), true).unwrap();
        assert_eq!(l.pid, 1);
        let linux = [lock(4, &["/home/user/dev/infrastructure"])];
        assert!(find_folder(&linux, "/home/user/dev/infrastructure/terraform", true).is_ok());
    }

    #[test]
    fn rejects_prefix_lookalikes_and_multi_root() {
        let locks = [lock(1, &["c:\\dev\\app"])];
        assert!(find_folder(&locks, &here("c:\\dev\\application"), true).is_err());
        let multi = [lock(1, &["c:\\a", "c:\\b"])];
        let err = find_folder(&multi, &here("c:\\a"), true).unwrap_err();
        assert!(err.contains("multi-root"));
        assert_eq!(workspace_folder(&multi, &here("c:\\a\\x")), Some(here("c:\\a")));
    }

    #[test]
    fn tells_whether_a_lock_names_the_folder() {
        let locks = [lock(1, &["c:\\dev\\app"]), lock(2, &["c:\\a", "c:\\b"])];
        assert!(locked(&locks, &here("c:\\dev\\app\\src")));
        assert!(locked(&locks, &here("c:/b")));
        assert!(!locked(&locks, &here("c:\\dev\\application")));
        assert!(!locked(&[], &here("c:\\dev\\app")));
    }

    /// Windows' paths: on Linux, `c:\dev` is one file name.
    #[cfg(windows)]
    #[test]
    fn finds_the_folder_by_window_title_without_a_lock() {
        let folder_name = |d: &Path| d.file_name().unwrap().to_string_lossy().into_owned();
        let titles = |t: &[&str]| t.iter().map(std::string::ToString::to_string).collect::<Vec<_>>();
        // VS Code's default title, and a custom one.
        let open = titles(&["main.rs - my-app - Visual Studio Code", "🚀 Shop | cart.rs (main)"]);
        let folders = titles(&[r"C:\dev\my-app", r"c:\web\shop", r"c:\dev"]);
        let find =
            |cwd: &str, t: &[String], name_of: &dyn Fn(&Path) -> String| folder_by_title(cwd, t, &folders, name_of);
        assert_eq!(find(r"c:\dev\my-app", &open, &folder_name).as_deref(), Some(r"c:\dev\my-app"));
        // A session started in a subfolder: the nearest open folder above it.
        assert_eq!(find(r"c:\dev\my-app\src\ui", &open, &folder_name).as_deref(), Some(r"c:\dev\my-app"));
        let custom = |d: &Path| if folder_name(d) == "shop" { "🚀 Shop".to_string() } else { folder_name(d) };
        assert_eq!(find(r"c:\web\shop", &open, &custom).as_deref(), Some(r"c:\web\shop"));
        // No window: none, and no similar names or drive roots.
        assert_eq!(find(r"c:\dev\my-app-old", &open, &folder_name), None);
        assert_eq!(find(r"c:\dev\other", &open, &folder_name), None);
        assert_eq!(find(r"c:\", &titles(&["c: - Visual Studio Code"]), &folder_name), None);
        assert_eq!(find(r"c:\dev\my-app", &[], &folder_name), None);
        // A window of another folder of the same name isn't this one: VS Code doesn't have this folder open.
        assert_eq!(find(r"x:\old\my-app", &open, &folder_name), None);
        // Nor is a window whose open file is named like the folder.
        let file = titles(&["dev.md - notes - Visual Studio Code"]);
        assert_eq!(find(r"c:\dev\tools", &file, &folder_name), None);
    }

    #[test]
    fn finds_the_folder_by_window_title_on_linux_paths() {
        let folder_name = |d: &Path| d.file_name().unwrap().to_string_lossy().into_owned();
        let open = vec!["main.rs - my-app - Visual Studio Code".to_string()];
        let folders = vec!["/home/u/my-app".to_string()];
        let found = folder_by_title("/home/u/my-app/src", &open, &folders, folder_name);
        assert_eq!(found.as_deref(), Some("/home/u/my-app"));
        assert_eq!(folder_by_title("/home/u/other", &open, &folders, folder_name), None);
    }

    // cspell:ignore Cber Bubuntu
    #[test]
    fn reads_folders_of_file_uris() {
        if cfg!(windows) {
            assert_eq!(file_uri_path("file:///c%3A/dev/my%20app").as_deref(), Some(r"c:\dev\my app"));
            assert_eq!(file_uri_path("file:///c%3A/Users/u/%C3%BCber").as_deref(), Some(r"c:\Users\u\über"));
            assert_eq!(file_uri_path("file:///c%3A/bad%"), Some(r"c:\bad%".to_string()));
        } else {
            assert_eq!(file_uri_path("file:///home/u/my%20app").as_deref(), Some("/home/u/my app"));
            assert_eq!(file_uri_path("file:///home/u/%C3%BCber").as_deref(), Some("/home/u/über"));
            assert_eq!(file_uri_path("file:///bad%"), Some("/bad%".to_string()));
        }
        assert_eq!(file_uri_path("vscode-remote://wsl%2Bubuntu/home/u"), None);
    }

    #[test]
    fn reads_window_title_setting() {
        let text = "{\n  // comment \"window.title\": \"no\"\n  \"editor.x\": 1,\n  \"window.title\": \"🚀 Shop | ${activeEditorShort} \\\"q\\\"\",\n}";
        assert_eq!(setting_string(text, "window.title").as_deref(), Some("🚀 Shop | ${activeEditorShort} \"q\""));
        assert_eq!(setting_string("{}", "window.title"), None);
    }

    #[test]
    fn takes_the_fixed_part_of_titles() {
        assert_eq!(
            title_prefix("🚀 Shop | ${activeEditorShort}${separator}${rootName}", "x").as_deref(),
            Some("🚀 Shop")
        );
        assert_eq!(
            title_prefix("🧩 ${rootName}${separator}${activeEditorShort}", "my-app").as_deref(),
            Some("🧩 my-app")
        );
        assert_eq!(title_prefix("${dirty}${activeEditorShort}${separator}${rootName}", "x"), None);
        assert_eq!(title_prefix("Fixed name", "x").as_deref(), Some("Fixed name"));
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

    /// A pid no process has (Windows' pids are multiples of 4; Linux's stay far below).
    const NO_PROCESS: u32 = u32::MAX - 2;

    #[test]
    fn reads_the_lock_files() {
        let config = TempDir::new("locks");
        let ide = config.0.join("ide");
        std::fs::create_dir_all(&ide).unwrap();
        let me = std::process::id();
        let write = |name: &str, text: String| std::fs::write(ide.join(name), text).unwrap();
        let app = serde_json::to_string(&here(r"c:\dev\app")).unwrap();
        write("1.lock", format!(r#"{{"pid":{me},"workspaceFolders":[{app}],"ideName":"VS Code"}}"#));
        write("2.LOCK", format!(r#"{{"pid":{NO_PROCESS},"workspaceFolders":["c:\\dev\\gone"]}}"#));
        // Without folders, broken, or not a lock file: as far as it can be read.
        write("3.lock", format!(r#"{{"pid":{me}}}"#));
        write("4.lock", "{not json".into());
        write("5.json", format!(r#"{{"pid":{me},"workspaceFolders":["c:\\x"]}}"#));
        let pids = |locks: &[IdeLock]| {
            let mut pids: Vec<u32> = locks.iter().map(|l| l.pid).collect();
            pids.sort_unstable();
            pids
        };
        // Every lock (WSL's pids can't be checked), or those of processes that run.
        assert_eq!(pids(&read_locks(&config.0, false)), [me, me, NO_PROCESS]);
        let alive = read_locks(&config.0, true);
        assert_eq!(pids(&alive), [me, me]);
        assert!(alive.iter().any(|l| l.workspace_folders.is_empty()));
        // A lock names the folder: its window's folder, from the lock.
        assert_eq!(local_folder(&alive, &here(r"c:\dev\app\src"), None), Some(here(r"c:\dev\app")));
        // No lock folder at all.
        assert!(read_locks(&config.0.join("nowhere"), false).is_empty());
    }

    #[test]
    fn names_a_window_after_its_title_setting() {
        let dir = TempDir::new("names");
        let folder = dir.0.join("my-app");
        std::fs::create_dir_all(folder.join(".vscode")).unwrap();
        // No setting: the folder's name, or the start of the user's template.
        assert_eq!(window_name(&folder, None), "my-app");
        assert_eq!(window_name(&folder, Some("🧩 ${rootName}${separator}${activeEditorShort}")), "🧩 my-app");
        assert_eq!(window_name(&folder, Some("${activeEditorShort}")), "my-app");
        // The workspace's own setting wins.
        std::fs::write(
            folder.join(".vscode").join("settings.json"),
            r#"{ "window.title": "🚀 Shop | ${activeEditorShort}", }"#,
        )
        .unwrap();
        assert_eq!(window_name(&folder, Some("${rootName}")), "🚀 Shop");
        // A path without a folder's name.
        assert_eq!(window_name(&folder.join(".."), None), "");
    }

    #[test]
    fn finds_the_main_process_of_vs_code() {
        let entry = |parent, exe: &str| os::ProcEntry { parent, name: exe.into() };
        let table: std::collections::HashMap<u32, os::ProcEntry> = [
            (1, entry(0, "explorer.exe")),
            (7, entry(1, "Code.exe")),
            (8, entry(7, "Code.exe")),
            (9, entry(8, "code.EXE")),
            (20, entry(1, "Code - Insiders.exe")),
        ]
        .into_iter()
        .collect();
        assert_eq!(main_process(&table, "Code.exe"), Some(7));
        assert_eq!(main_process(&table, "Code - Insiders.exe"), Some(20));
        assert_eq!(main_process(&table, "Cursor.exe"), None);
        // A parent that's gone: it's the main one.
        let orphan = [(9, entry(5, "Code.exe"))].into_iter().collect();
        assert_eq!(main_process(&orphan, "Code.exe"), Some(9));
        for (program, product) in [
            ("Code.exe", "Code"),
            (r"C:\apps\Microsoft VS Code Insiders\Code - Insiders.exe", "Code - Insiders"),
            ("/usr/share/code-insiders/code-insiders", "Code - Insiders"),
            ("cursor", "Cursor"),
            ("Windsurf.exe", "Windsurf"),
            ("VSCodium.exe", "VSCodium"),
            ("something", "Code"),
        ] {
            assert_eq!(product_of(program), product);
        }
        // A VS Code that runs is found by its processes (only looked up).
        assert!(running_exe().is_none_or(|exe| exe.is_absolute()));
    }

    #[test]
    fn says_why_no_window_was_found() {
        crate::i18n::set(crate::i18n::Choice::English);
        let none = find_folder(&[], r"c:\dev", false).unwrap_err();
        assert!(none.contains("Was the window closed?"), "{none}");
        assert_eq!(workspace_folder(&[], r"c:\dev"), None);
    }
}
