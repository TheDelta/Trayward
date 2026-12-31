//! Plain fallbacks: the whole platform on any system but Windows and Linux (CI checks it
//! for FreeBSD), so the logic builds there; and the one part Linux takes from here (window
//! titles). A real port replaces these with the system's own APIs (see
//! ROADMAP.md, "Other operating systems").
//!
//! - Processes: a `/proc`, where the system has one, tells whether one runs; nothing else is known.
//! - Time: UTC, in English.
//! - HTTPS, TLS and certificates: not available. Listening: std's own.
//! - Randomness from `/dev/urandom`; SHA-256 in plain Rust.

use super::ProcEntry;
use std::collections::HashMap;
use std::path::PathBuf;

/// What the core says of this system: its name, where its programs are, how a tool is installed.
pub mod system {
    use std::path::PathBuf;

    /// Its name, as the storage page calls this PC's own Claude Code folder: the system's own.
    pub fn name() -> String {
        let os = std::env::consts::OS;
        let mut chars = os.chars();
        chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
    }

    /// VS Code's main programs, by the name the process list has for them: stable, Insiders.
    pub const VSCODE_PROGRAMS: [&str; 2] = ["code", "code-insiders"];

    /// Where GnuPG is installed when git doesn't say: the usual Unix folders, and Homebrew's.
    pub fn gpg_folders() -> Vec<PathBuf> {
        ["/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"].iter().map(PathBuf::from).collect()
    }

    /// Whether a missing tool is installed with winget (else: from the system's packages).
    pub const WINGET: bool = false;

    /// Where a program `name` would be installed (the demo's made-up tools).
    pub fn program_path(name: &str) -> String {
        format!("/usr/local/bin/{name}")
    }

    /// The variable that names the user's home folder.
    pub const HOME_VAR: &str = "HOME";

    /// What a program's name may end in, in the order they're tried: nothing.
    pub const PROGRAM_EXTENSIONS: &[&str] = &[""];

    /// The PC's name on the network, as the environment says it.
    pub fn host_name() -> Option<String> {
        std::env::var("HOSTNAME").ok()
    }
}

/// Takes an open file for this program alone: not known here how, so everyone gets it.
pub fn lock(_file: &std::fs::File) -> std::io::Result<bool> {
    Ok(true)
}

/// The processes that have a file open: not known here.
pub fn file_users(_path: &std::path::Path) -> Option<Vec<u32>> {
    None
}

/// A process's environment: not read here.
pub fn process_environ(_pid: u32) -> Option<Vec<u8>> {
    None
}

/// A process and its parents: not known here.
pub fn process_ancestors(_pid: u32) -> Vec<crate::os::Ancestor> {
    Vec::new()
}

/// When the process started: unknown here.
pub fn process_start_time(_pid: u32) -> Option<u64> {
    None
}

/// Whether the process `pid` runs. Unknown counts as yes, as on Windows for a
/// process that may not be inspected.
pub fn process_alive(pid: u32, _started: Option<u64>) -> bool {
    if crate::demo::active() && pid >= crate::demo::PID_BASE {
        return true;
    }
    let proc = std::path::Path::new("/proc");
    !proc.is_dir() || proc.join(pid.to_string()).exists()
}

/// When the process started, in unix seconds: unknown here.
pub fn process_started(_pid: u32) -> Option<i64> {
    None
}

/// The titles of a process's windows: none known here (nor on Linux, where a
/// Wayland desktop doesn't tell one program another's windows).
pub fn window_titles(_pid: u32) -> Vec<String> {
    Vec::new()
}

/// A system library loaded at run time (see `os::sqlite`): none here.
pub mod library {
    /// Never loaded here.
    pub struct Library;

    impl Library {
        pub fn load(_name: &str) -> Option<Library> {
            None
        }

        pub fn symbol(&self, _name: &str) -> Option<*const ()> {
            None
        }
    }
}

/// The executable of a running process: unknown here.
pub fn process_image(_pid: u32) -> Option<PathBuf> {
    None
}

/// All processes: none known here.
pub fn process_table() -> HashMap<u32, ProcEntry> {
    HashMap::new()
}

pub fn trim_heap() {}

/// Changes in a folder: not told here, so whoever waits looks again after the time.
pub struct DirWatch;

impl DirWatch {
    /// Never available here: the caller looks at the folder now and then instead.
    pub fn new(_dir: &std::path::Path) -> Option<Self> {
        None
    }

    /// Waits the whole time; nothing is told.
    pub fn wait(&self, timeout: std::time::Duration) -> Option<bool> {
        std::thread::sleep(timeout);
        Some(false)
    }
}

/// A program and what it starts: here only the program itself is stopped.
pub struct ProcessTree;

impl ProcessTree {
    pub fn of(_child: &std::process::Child) -> Option<Self> {
        None
    }

    pub fn stop(&self) {}
}

pub fn background_thread() {}

/// UTC.
pub fn utc_offset(_unix: i64) -> i64 {
    0
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];

/// The date as `d MMM`, e.g. `11 Nov` (UTC).
pub fn local_date(unix: i64) -> String {
    // "2026-11-11T…" from the RFC 3339 form.
    let iso = crate::timefmt::rfc3339(unix);
    let month: usize = iso.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    let day: u32 = iso.get(8..10).and_then(|d| d.parse().ok()).unwrap_or(1);
    format!("{day} {}", MONTHS.get(month.saturating_sub(1)).unwrap_or(&"Jan"))
}

/// The time as `14:10`, or `Thu 14:10` with the weekday (UTC).
pub fn local_time(unix: i64, with_day: bool) -> String {
    let iso = crate::timefmt::rfc3339(unix);
    let time = iso.get(11..16).unwrap_or_default();
    if with_day {
        // 1970-01-01 was a Thursday.
        let day = WEEKDAYS.get(unix.div_euclid(86_400).rem_euclid(7) as usize).unwrap_or(&"");
        format!("{day} {time}")
    } else {
        time.to_string()
    }
}

/// The display language is German: `LANG` says so.
pub fn system_language_is_german() -> bool {
    std::env::var("LANG").is_ok_and(|l| l.starts_with("de"))
}

/// HTTPS: not available here yet.
pub mod http {
    pub use crate::os::Response;

    const MISSING: &str = "HTTPS isn't available on this system yet";

    pub fn get(_host: &str, _path: &str, _headers: &[(&str, &str)]) -> Result<Response, String> {
        Err(MISSING.into())
    }

    pub fn post(
        _to: (&str, u16, bool),
        _path: &str,
        _headers: &[(&str, &str)],
        _body: &[u8],
    ) -> Result<Response, String> {
        Err(MISSING.into())
    }
}

/// TLS: not available here yet.
pub mod tls {
    use std::io::{self, Read, Write};
    use std::net::TcpStream;

    /// A TLS connection; it can't be made here.
    pub struct TlsStream(TcpStream);

    impl TlsStream {
        pub fn connect(_tcp: TcpStream, _host: &str) -> io::Result<TlsStream> {
            Err(io::Error::other("TLS isn't available on this system yet"))
        }
    }

    /// The server's side of a TLS connection; it can't be made here.
    pub struct ServerStream(TcpStream);

    impl ServerStream {
        pub fn accept(
            _tcp: TcpStream,
            _cred: &ServerCred,
            _until: std::time::Instant,
            _go_on: impl Fn() -> bool,
        ) -> io::Result<ServerStream> {
            Err(io::Error::other("TLS isn't available on this system yet"))
        }

        pub fn set_deadline(&mut self, _until: std::time::Instant) {}

        pub fn close(&mut self) {}
    }

    impl Read for ServerStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for ServerStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    /// A server's credentials: none can be made here.
    #[derive(Clone)]
    pub struct ServerCred;

    impl ServerCred {
        pub fn new(_cert: &super::cert::Stored) -> io::Result<ServerCred> {
            Err(io::Error::other("TLS isn't available on this system yet"))
        }
    }

    impl Read for TlsStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for TlsStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
}

/// PATH as it is now: only the one Trayward started with is known here.
pub fn current_path() -> Option<std::ffi::OsString> {
    None
}

/// Secrets: no store here, so nothing is kept.
pub mod secret {
    pub fn read(_target: &str) -> Option<String> {
        None
    }

    pub fn write(_target: &str, _user: &str, _secret: &str) -> Result<(), String> {
        Err("no credential store on this system".into())
    }

    pub fn delete(_target: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn list(_prefix: &str) -> Vec<String> {
        Vec::new()
    }

    /// Nothing is locked away here.
    pub fn locked() -> bool {
        false
    }

    pub fn unlock() -> Result<bool, String> {
        Ok(true)
    }
}

/// Certificates: none can be made or kept here yet.
pub mod cert {
    const MISSING: &str = "certificates aren't available on this system yet";

    /// A kept certificate: there are none here.
    pub struct Stored;

    impl Stored {
        pub fn der(&self) -> &[u8] {
            &[]
        }

        pub fn not_after(&self) -> i64 {
            0
        }

        pub fn sign(&self, _data: &[u8]) -> Result<[u8; 64], String> {
            Err(MISSING.into())
        }
    }

    /// A new key: none can be made here.
    pub struct NewKey;

    impl NewKey {
        pub fn public_point(&self) -> Result<[u8; 65], String> {
            Err(MISSING.into())
        }

        pub fn sign(&self, _data: &[u8]) -> Result<[u8; 64], String> {
            Err(MISSING.into())
        }
    }

    pub fn new_key(_prefix: &str) -> Result<NewKey, String> {
        Err(MISSING.into())
    }

    pub fn keep(_store: &str, _der: &[u8], _key: NewKey, _name: &str) -> Result<Stored, String> {
        Err(MISSING.into())
    }

    pub fn load(_store: &str, _name: &str) -> Result<Option<Stored>, String> {
        Err(MISSING.into())
    }

    /// Nothing is kept here, so there's nothing to remove.
    pub fn prune(_store: &str, _name: &str, _keeping: &Stored) -> Result<(), String> {
        Ok(())
    }

    pub fn delete_store(_store: &str) -> Result<(), String> {
        Ok(())
    }
}

/// Listening on a TCP port: std's listener (on Unix-like systems a port another socket
/// listens on can't be bound again unless both say `SO_REUSEPORT`).
pub mod net {
    use std::io;
    use std::net::{SocketAddr, TcpListener};

    pub fn listen(addr: SocketAddr) -> io::Result<TcpListener> {
        TcpListener::bind(addr)
    }

    /// None known: the web companion has nowhere to listen.
    pub fn addresses() -> Vec<crate::os::LocalAddress> {
        Vec::new()
    }
}

/// Randomness and hashing.
pub mod crypto {
    use std::io::Read;

    /// Fills `out` with random bytes from the system's generator.
    pub fn random(out: &mut [u8]) -> Result<(), String> {
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(out))
            .map_err(|e| format!("no random bytes: {e}"))
    }

    /// Nothing here checks signatures: none counts.
    pub fn verify(_: &[u8; 65], _: &[u8], _: &[u8; 64]) -> Result<bool, String> {
        Err("signatures can't be checked on this system".into())
    }

    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    /// The SHA-256 hash of `data` (FIPS 180-4).
    pub fn sha256(data: &[u8]) -> Result<[u8; 32], String> {
        let mut h: [u32; 8] =
            [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
        let mut padded = data.to_vec();
        padded.push(0x80);
        while padded.len() % 64 != 56 {
            padded.push(0);
        }
        padded.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_be_bytes());
        for block in padded.chunks_exact(64) {
            let mut w = [0u32; 64];
            for (i, word) in block.chunks_exact(4).enumerate() {
                if let (Some(slot), Ok(bytes)) = (w.get_mut(i), <[u8; 4]>::try_from(word)) {
                    *slot = u32::from_be_bytes(bytes);
                }
            }
            for i in 16..64 {
                let (a, b) = (w[i - 15], w[i - 2]);
                let s0 = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
                let s1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
                w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
            for (k, wi) in K.iter().zip(w) {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ (!e & g);
                let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(*k).wrapping_add(wi);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let t2 = s0.wrapping_add(maj);
                (hh, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
            }
            for (slot, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
                *slot = slot.wrapping_add(v);
            }
        }
        let mut out = [0u8; 32];
        for (chunk, v) in out.chunks_exact_mut(4).zip(h) {
            chunk.copy_from_slice(&v.to_be_bytes());
        }
        Ok(out)
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn hashes_and_draws_random_bytes() {
            let hex = crate::os::hex;
            let cases: [(&[u8], &str); 3] = [
                (b"", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
                (b"abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
                (
                    // cspell:disable-next-line
                    b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                    "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
                ),
            ];
            for (data, want) in cases {
                assert_eq!(hex(&super::sha256(data).unwrap()), want);
            }
            let million = vec![b'a'; 1_000_000];
            assert_eq!(
                hex(&super::sha256(&million).unwrap()),
                "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
            );
            let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
            super::random(&mut a).unwrap();
            super::random(&mut b).unwrap();
            assert_ne!(a, b);
        }
    }
}
