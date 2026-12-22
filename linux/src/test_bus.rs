//! A D-Bus of the tests' own: a private `dbus-daemon` per test, with stand-ins for the desktop's
//! services (notifications, the tray, KWin, Mutter), so what talks to the session's bus is
//! tested without a desktop, and never on the user's own bus.
#![allow(
    clippy::unwrap_used,
    clippy::print_stderr,
    reason = "the tests' support: what fails here fails the test, which says why"
)]

use dbus::Message;
use dbus::blocking::{Connection, LocalConnection};
use dbus::channel::{Channel, MatchingReceiver};
use dbus::message::MatchRule;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// A bus with nothing on it but what the test puts there: no service is started on demand.
const CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;

/// A `dbus-daemon` of the test's, stopped when dropped.
pub struct Bus {
    daemon: Child,
    address: String,
    _config: Dir,
}

/// A folder of the test's own, removed when dropped.
pub struct Dir(PathBuf);

impl Dir {
    pub fn new(name: &str) -> Dir {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("trayward-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Bus {
    /// A new bus; none where `dbus-daemon` isn't installed, and the test then says so and checks
    /// nothing. Where `TRAYWARD_REAL_BUS` says it's there (CI, the .rpm's checks), it fails instead.
    pub fn start() -> Option<Bus> {
        let config = Dir::new("bus");
        let file = config.path().join("bus.conf");
        std::fs::write(&file, CONFIG).unwrap();
        let spawned = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", file.display()))
            .args(["--nofork", "--nopidfile", "--print-address=1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut daemon) = spawned else {
            assert!(
                std::env::var_os("TRAYWARD_REAL_BUS").is_none(),
                "TRAYWARD_REAL_BUS is set, but there's no dbus-daemon"
            );
            eprintln!("no dbus-daemon: this test checks nothing here");
            return None;
        };
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut address).unwrap();
        Some(Bus { daemon, address: address.trim().to_string(), _config: config })
    }

    fn channel(&self) -> Channel {
        let mut channel = Channel::open_private(&self.address).unwrap();
        channel.register().unwrap();
        channel
    }

    /// A connection as the tray's loop has one.
    pub fn local(&self) -> LocalConnection {
        self.channel().into()
    }

    /// A connection to call or serve from another thread.
    pub fn connection(&self) -> Connection {
        self.channel().into()
    }

    /// A stand-in service: `name` taken on a connection of its own, each method call to it handed
    /// to `answer` (with that connection, to send signals too), on a thread until dropped.
    pub fn serve(
        &self,
        name: &str,
        answer: impl Fn(&Message, &Connection) -> Option<Message> + Send + 'static,
    ) -> Service {
        let conn = self.connection();
        conn.request_name(name, false, true, true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            conn.start_receive(
                MatchRule::new_method_call(),
                Box::new(move |msg, conn| {
                    if let Some(reply) = answer(&msg, conn) {
                        let _ = conn.channel().send(reply);
                    }
                    true
                }),
            );
            while !stopped.load(Ordering::Relaxed) {
                let _ = conn.process(Duration::from_millis(10));
            }
        });
        Service { stop, thread: Some(thread) }
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// A stand-in service's thread, stopped when dropped.
pub struct Service {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Service {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The calls a stand-in got, as (member, the call's arguments as text).
pub type Calls = Arc<Mutex<Vec<(String, String)>>>;

/// A stand-in for the desktop's notifications: keeps each call, answers `Notify` with id 7.
pub fn notifications(bus: &Bus) -> (Service, Calls) {
    let calls: Calls = Arc::default();
    let kept = calls.clone();
    let service = bus.serve("org.freedesktop.Notifications", move |msg, _| {
        let member = msg.member().map(|m| m.to_string()).unwrap_or_default();
        kept.lock().unwrap().push((member, format!("{:?}", msg.get_items())));
        Some(msg.method_return().append1(7u32))
    });
    (service, calls)
}

/// Processes `conn`'s messages until `done` says so (a second at most).
pub fn until(conn: &LocalConnection, mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        if done() {
            return true;
        }
        let _ = conn.process(Duration::from_millis(10));
    }
    done()
}

/// Waits until `done` says so (a second at most), for what another thread does.
pub fn wait(mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    done()
}
