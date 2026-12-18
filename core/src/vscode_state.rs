//! Which sessions are archived in the Claude Code extension.
//!
//! The extension keeps the ids in its VS Code global state
//! (`hiddenSessionIds`), which VS Code stores in an SQLite database:
//! `state.vscdb` in its `User/globalStorage` folder (under `%APPDATA%\Code` on
//! Windows, `~/.config/Code` on Linux). It is read, read-only, with the system's
//! own SQLite (`os::sqlite`). Archived WSL sessions are in the same file.

use crate::os::sqlite::Sqlite;
use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;

/// The extension's global state in VS Code's database.
const QUERY: &str = "SELECT value FROM ItemTable WHERE key = 'Anthropic.claude-code' COLLATE NOCASE";

/// Global state databases of the installed VS Code flavours.
fn databases() -> Vec<PathBuf> {
    let Some(config) = crate::os::config_home() else { return Vec::new() };
    ["Code", "Code - Insiders"]
        .iter()
        .map(|app| config.join(app).join("User").join("globalStorage").join("state.vscdb"))
        .filter(|p| p.is_file())
        .collect()
}

/// Archived session ids from the extension's global state JSON.
pub(crate) fn archived_in(json: &[u8]) -> HashSet<String> {
    serde_json::from_slice::<Value>(json)
        .ok()
        .and_then(|v| v.get("hiddenSessionIds").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect()
}

/// Session ids archived in the Claude Code extension, or `None` if they
/// couldn't be read, from every database there is (then nothing should change: one
/// that was busy would leave its archived sessions out).
pub fn archived_sessions() -> Option<HashSet<String>> {
    if crate::demo::active() {
        return Some(HashSet::new());
    }
    let dbs = databases();
    if dbs.is_empty() {
        return None;
    }
    archived_in_all(&Sqlite::load()?, &dbs, QUERY)
}

/// The archived session ids `sql` reads from every database in `dbs`, or `None` if one
/// of them couldn't be read.
fn archived_in_all(sqlite: &Sqlite, dbs: &[PathBuf], sql: &str) -> Option<HashSet<String>> {
    let mut all = HashSet::new();
    for db in dbs {
        if let Some(json) = sqlite.query_one(db, sql).ok()? {
            all.extend(archived_in(&json));
        }
    }
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_archived_ids() {
        let json = br#"{"hiddenSessionIds":["a","b",3],"other":1}"#;
        let ids = archived_in(json);
        assert_eq!(ids.len(), 2);
        assert!(ids.contains("a") && ids.contains("b"));
        assert!(archived_in(b"{}").is_empty());
        assert!(archived_in(b"garbage").is_empty());
    }

    /// Every database is read; one that can't be makes the whole answer unknown.
    #[test]
    fn reads_every_database() {
        let loaded = Sqlite::load();
        assert!(loaded.is_some() || !cfg!(windows), "Windows has winsqlite3.dll");
        let Some(sqlite) = loaded else { return };
        let two = [PathBuf::from(":memory:"), PathBuf::from(":memory:")];
        let sql = r#"SELECT '{"hiddenSessionIds":["a1"]}'"#;
        assert_eq!(archived_in_all(&sqlite, &two, sql), Some(HashSet::from(["a1".to_string()])));
        assert_eq!(archived_in_all(&sqlite, &two, "SELECT 1 WHERE 0"), Some(HashSet::new()));
        assert_eq!(archived_in_all(&sqlite, &two, "SELECT value FROM ItemTable"), None);
    }
}
