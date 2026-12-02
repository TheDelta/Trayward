//! Which sessions are archived in the Claude Code extension.
//!
//! The extension keeps the ids in its VS Code global state
//! (`hiddenSessionIds`), which VS Code stores in an SQLite database:
//! `%APPDATA%\Code\User\globalStorage\state.vscdb`. It is read, read-only,
//! with the SQLite library that ships with Windows (`winsqlite3.dll`), so the
//! app needs no SQLite of its own. Archived WSL sessions are in the same file.

use serde_json::Value;
use std::collections::HashSet;
use std::ffi::{CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{PCSTR, w};

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
/// While VS Code writes its database (it locks the whole file), a read waits this long.
const BUSY_WAIT_MS: c_int = 500;
const SQLITE_OPEN_READONLY: c_int = 0x1;

type Open = unsafe extern "system" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type Prepare =
    unsafe extern "system" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int;
type Step = unsafe extern "system" fn(*mut c_void) -> c_int;
type ColumnBlob = unsafe extern "system" fn(*mut c_void, c_int) -> *const c_void;
type ColumnBytes = unsafe extern "system" fn(*mut c_void, c_int) -> c_int;
type Finalize = unsafe extern "system" fn(*mut c_void) -> c_int;
type Close = unsafe extern "system" fn(*mut c_void) -> c_int;
type BusyTimeout = unsafe extern "system" fn(*mut c_void, c_int) -> c_int;

/// The system SQLite library, unloaded on drop.
struct Sqlite {
    lib: HMODULE,
    open: Open,
    prepare: Prepare,
    step: Step,
    column_blob: ColumnBlob,
    column_bytes: ColumnBytes,
    finalize: Finalize,
    close: Close,
    busy_timeout: BusyTimeout,
}

impl Sqlite {
    fn load() -> Option<Sqlite> {
        // SAFETY: loads a system DLL from System32 only; the function pointers
        // are transmuted to the documented SQLite C signatures.
        unsafe {
            let lib = LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            macro_rules! sym {
                ($name:literal, $ty:ty) => {
                    match GetProcAddress(lib, PCSTR(concat!($name, "\0").as_ptr())) {
                        Some(f) => std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(f),
                        None => {
                            let _ = FreeLibrary(lib);
                            return None;
                        }
                    }
                };
            }
            Some(Sqlite {
                open: sym!("sqlite3_open_v2", Open),
                prepare: sym!("sqlite3_prepare_v2", Prepare),
                step: sym!("sqlite3_step", Step),
                column_blob: sym!("sqlite3_column_blob", ColumnBlob),
                column_bytes: sym!("sqlite3_column_bytes", ColumnBytes),
                finalize: sym!("sqlite3_finalize", Finalize),
                close: sym!("sqlite3_close", Close),
                busy_timeout: sym!("sqlite3_busy_timeout", BusyTimeout),
                lib,
            })
        }
    }

    /// The first column of the first row of `sql`, as bytes: `Ok(None)` if there's no row
    /// (or it's empty), `Err` if the database couldn't be read (busy beyond the wait, say).
    fn query_one(&self, db_path: &Path, sql: &str) -> Result<Option<Vec<u8>>, ()> {
        let path = CString::new(db_path.to_string_lossy().as_bytes()).map_err(|_| ())?;
        let sql = CString::new(sql).map_err(|_| ())?;
        // SAFETY: SQLite handles are closed/finalized before returning; the
        // column data is copied before the statement is finalized.
        unsafe {
            let mut db = std::ptr::null_mut();
            if (self.open)(path.as_ptr(), &mut db, SQLITE_OPEN_READONLY, std::ptr::null()) != SQLITE_OK {
                (self.close)(db);
                return Err(());
            }
            (self.busy_timeout)(db, BUSY_WAIT_MS);
            let mut stmt = std::ptr::null_mut();
            let mut result = Err(());
            if (self.prepare)(db, sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) == SQLITE_OK {
                result = match (self.step)(stmt) {
                    SQLITE_ROW => {
                        let data = (self.column_blob)(stmt, 0) as *const u8;
                        let len = (self.column_bytes)(stmt, 0);
                        Ok((!data.is_null() && len > 0)
                            .then(|| std::slice::from_raw_parts(data, len as usize).to_vec()))
                    }
                    SQLITE_DONE => Ok(None),
                    _ => Err(()),
                };
            }
            (self.finalize)(stmt);
            (self.close)(db);
            result
        }
    }
}

impl Drop for Sqlite {
    fn drop(&mut self) {
        // SAFETY: we loaded the library and no handles outlive `query_one`.
        let _ = unsafe { FreeLibrary(self.lib) };
    }
}

/// Global state databases of the installed VS Code flavours.
fn databases() -> Vec<PathBuf> {
    let Some(appdata) = std::env::var_os("APPDATA") else { return Vec::new() };
    ["Code", "Code - Insiders"]
        .iter()
        .map(|app| PathBuf::from(&appdata).join(app).join(r"User\globalStorage\state.vscdb"))
        .filter(|p| p.is_file())
        .collect()
}

/// Archived session ids from the extension's global state JSON.
fn archived_in(json: &[u8]) -> HashSet<String> {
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
    let sqlite = Sqlite::load()?;
    archived_in_all(&sqlite, &dbs, "SELECT value FROM ItemTable WHERE key = 'Anthropic.claude-code' COLLATE NOCASE")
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

    /// Windows' own SQLite reads a value (from a database in memory: nothing of VS Code's).
    #[test]
    fn reads_with_the_system_sqlite() {
        let sqlite = Sqlite::load().unwrap();
        let memory = Path::new(":memory:");
        let json = sqlite.query_one(memory, r#"SELECT '{"hiddenSessionIds":["a1","b2"]}'"#).unwrap().unwrap();
        assert_eq!(archived_in(&json).len(), 2);
        assert_eq!(sqlite.query_one(memory, "SELECT x'0102'"), Ok(Some(vec![1, 2])));
        // An empty value, no row: nothing.
        assert_eq!(sqlite.query_one(memory, "SELECT ''"), Ok(None));
        assert_eq!(sqlite.query_one(memory, "SELECT 1 WHERE 0"), Ok(None));
        // A statement that doesn't compile: not read.
        assert_eq!(sqlite.query_one(memory, "SELECT value FROM ItemTable"), Err(()));
        assert_eq!(sqlite.query_one(memory, "SELECT 1\0"), Err(()));
        // One that compiles but fails as it runs (as a database busy beyond the wait): not read.
        assert_eq!(sqlite.query_one(memory, "SELECT abs(-9223372036854775808)"), Err(()));
        // A database that isn't there isn't made (read only).
        let missing = std::env::temp_dir().join(format!("trayward-no-such-{}.vscdb", std::process::id()));
        assert_eq!(sqlite.query_one(&missing, "SELECT 1"), Err(()));
        assert!(!missing.exists());
    }

    /// Every database is read; one that can't be makes the whole answer unknown.
    #[test]
    fn reads_every_database() {
        let sqlite = Sqlite::load().unwrap();
        let two = [PathBuf::from(":memory:"), PathBuf::from(":memory:")];
        let sql = r#"SELECT '{"hiddenSessionIds":["a1"]}'"#;
        assert_eq!(archived_in_all(&sqlite, &two, sql), Some(HashSet::from(["a1".to_string()])));
        assert_eq!(archived_in_all(&sqlite, &two, "SELECT 1 WHERE 0"), Some(HashSet::new()));
        assert_eq!(archived_in_all(&sqlite, &two, "SELECT value FROM ItemTable"), None);
    }
}
