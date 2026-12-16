//! Reading one value from an SQLite database, read-only, with the system's own SQLite:
//! `winsqlite3.dll`, which ships with Windows, or `libsqlite3.so.0` on Linux. Trayward
//! brings no SQLite of its own; where there's none, nothing is read.

use super::platform::library::Library;
use std::ffi::{CString, c_char, c_int, c_void};
use std::path::Path;

/// The system's SQLite library.
#[cfg(windows)]
const LIBRARY: &str = "winsqlite3.dll";
#[cfg(not(windows))]
const LIBRARY: &str = "libsqlite3.so.0";

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
/// While another program writes the database (it locks the whole file), a read waits this long.
const BUSY_WAIT_MS: c_int = 500;
const SQLITE_OPEN_READONLY: c_int = 0x1;

// SQLite's C functions ("system" is the C convention everywhere but 32-bit Windows,
// where winsqlite3.dll uses stdcall).
type Open = unsafe extern "system" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type Prepare =
    unsafe extern "system" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int;
type Step = unsafe extern "system" fn(*mut c_void) -> c_int;
type ColumnBlob = unsafe extern "system" fn(*mut c_void, c_int) -> *const c_void;
type ColumnBytes = unsafe extern "system" fn(*mut c_void, c_int) -> c_int;
type Finalize = unsafe extern "system" fn(*mut c_void) -> c_int;
type Close = unsafe extern "system" fn(*mut c_void) -> c_int;
type BusyTimeout = unsafe extern "system" fn(*mut c_void, c_int) -> c_int;

/// The system's SQLite, unloaded when dropped.
pub struct Sqlite {
    open: Open,
    prepare: Prepare,
    step: Step,
    column_blob: ColumnBlob,
    column_bytes: ColumnBytes,
    finalize: Finalize,
    close: Close,
    busy_timeout: BusyTimeout,
    // Last: dropped after nothing can call into it any more.
    _lib: Library,
}

impl Sqlite {
    /// The system's SQLite, if it has one with every function needed.
    pub fn load() -> Option<Sqlite> {
        let lib = Library::load(LIBRARY)?;
        macro_rules! sym {
            ($name:literal, $ty:ty) => {
                // SAFETY: SQLite's exported function of that name has the documented C
                // signature `$ty`; the pointer is valid while `lib` is loaded.
                unsafe { std::mem::transmute::<*const (), $ty>(lib.symbol($name)?) }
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
            _lib: lib,
        })
    }

    /// The first column of the first row of `sql`, as bytes: `Ok(None)` if there's no row
    /// (or it's empty), `Err` if the database couldn't be read (busy beyond the wait, say).
    /// The database is opened read-only: one that isn't there isn't made.
    #[allow(clippy::result_unit_err, reason = "why it failed doesn't matter: the value is unknown either way")]
    pub fn query_one(&self, db_path: &Path, sql: &str) -> Result<Option<Vec<u8>>, ()> {
        // The path as SQLite takes it: its bytes on Unix, UTF-8 on Windows (a path that
        // isn't valid there can't be opened, rather than another one).
        #[cfg(unix)]
        let path = CString::new(std::os::unix::ffi::OsStrExt::as_bytes(db_path.as_os_str())).map_err(|_| ())?;
        #[cfg(not(unix))]
        let path = CString::new(db_path.to_str().ok_or(())?).map_err(|_| ())?;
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
                        let data = (self.column_blob)(stmt, 0).cast::<u8>();
                        let len = usize::try_from((self.column_bytes)(stmt, 0)).unwrap_or(0);
                        Ok((!data.is_null() && len > 0).then(|| std::slice::from_raw_parts(data, len).to_vec()))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The system's own SQLite reads a value (from a database in memory: nothing of
    /// anyone's). A system without one (none on this one) reads nothing at all.
    #[test]
    fn reads_with_the_system_sqlite() {
        let loaded = Sqlite::load();
        assert!(loaded.is_some() || !cfg!(windows), "Windows has winsqlite3.dll");
        let Some(sqlite) = loaded else { return };
        let memory = Path::new(":memory:");
        assert_eq!(sqlite.query_one(memory, "SELECT x'0102'"), Ok(Some(vec![1, 2])));
        assert_eq!(sqlite.query_one(memory, "SELECT 'hey'"), Ok(Some(b"hey".to_vec())));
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
}
