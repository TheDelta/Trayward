//! The server: listening on the addresses it's given, TLS only, a thread per
//! connection, never the UI thread.
//!
//! - It listens on its port alone ([`crate::os::net::listen`]): no other program can bind
//!   the same address and port while it runs and take its connections over.
//! - One thread accepts connections on every address, looking every [`TICK`].
//! - Each connection has a thread of its own: the TLS handshake (a failed one just
//!   closes it), then up to [`Limits::requests`] requests (keep-alive), or one event
//!   stream (its first event what the topic is now), which runs until the connection,
//!   the device or the server ends. The
//!   handshake and each request get [`Limits::handshake`] and [`Limits::request`] in
//!   all, so one that dribbles in byte by byte is cut off too: its reads wait at most
//!   [`POLL`], then the thread looks at the time and whether the server stops.
//! - At most [`Limits::connections`] connections and [`Limits::streams`] streams: a
//!   connection beyond them is closed at once, a stream refused with 503.
//! - Paired devices not seen for [`pairing::INACTIVE_DAYS`] days are removed, and their
//!   streams ended: on start, and every [`pairing::EXPIRY_CHECK_MINUTES`] minutes (a device
//!   with a stream open counts as seen).
//! - [`Server::stop`] closes the listeners, ends every stream and shuts down every
//!   connection's socket, so their threads end at once.

use super::cert::Certificate;
use super::checks::Origins;
use super::events::{Hub, Topic};
use super::http::{self, Parsed, Request, Response, Status};
use super::pairing::{self, Device, Pairing, Secret};
use super::router::{self, Context, Route, Site};
use crate::os::tls::{ServerCred, ServerStream};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The port it listens on unless told otherwise.
pub const PORT: u16 = 47832;
/// How often the accepting thread looks for connections and a stop.
pub const TICK: Duration = Duration::from_millis(50);
/// How long a connection's read waits before its thread looks at the time and a stop.
pub const POLL: Duration = Duration::from_millis(100);

/// What the server may take on.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Connections open at once.
    pub connections: usize,
    /// Event streams open at once.
    pub streams: usize,
    /// Time for the TLS handshake.
    pub handshake: Duration,
    /// Time for a request to come in whole (also the most a kept-alive connection idles).
    pub request: Duration,
    /// Time for an answer (or an event) to be taken by the client.
    pub write: Duration,
    /// Requests on one connection.
    pub requests: usize,
    /// How often a stream says it's alive.
    pub heartbeat: Duration,
    /// Events waiting for one stream before it's dropped.
    pub queue: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            connections: 16,
            streams: 8,
            handshake: Duration::from_secs(10),
            request: Duration::from_secs(10),
            write: Duration::from_secs(10),
            requests: 8,
            heartbeat: Duration::from_secs(15),
            queue: 16,
        }
    }
}

/// Where and how to listen.
#[derive(Clone, Debug)]
pub struct Config {
    /// The addresses to listen on: the PC's own on the local network (never all of
    /// them, `0.0.0.0`, unless the app passes that).
    pub addresses: Vec<IpAddr>,
    /// The port; 0 for any free one (tests).
    pub port: u16,
    /// Host names the page may be opened under besides the addresses (the PC's name).
    pub names: Vec<String>,
    pub limits: Limits,
}

/// Why the server didn't start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartError {
    /// No address to listen on.
    NoAddress,
    /// The port is taken (by another program, or another Trayward).
    PortTaken(u16),
    /// Listening failed otherwise.
    Listen(String),
    /// The certificate can't be used.
    Certificate(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::NoAddress => f.write_str("no address to listen on"),
            StartError::PortTaken(port) => write!(f, "port {port} is taken"),
            StartError::Listen(e) => write!(f, "can't listen: {e}"),
            StartError::Certificate(e) => write!(f, "the certificate can't be used: {e}"),
        }
    }
}

/// What every thread of the server shares.
struct Shared {
    stopped: AtomicBool,
    /// The open connections' sockets, to shut down when stopping (so a write waiting
    /// on a client that takes nothing ends too).
    conns: Mutex<HashMap<u64, TcpStream>>,
    next: AtomicU64,
    hub: Arc<Hub>,
    pairing: Mutex<Pairing>,
    site: Arc<dyn Site>,
    origins: Origins,
    limits: Limits,
    /// The CA's certificate (DER), served to install.
    certificate: Vec<u8>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The web companion's server, running until stopped (or dropped).
pub struct Server {
    shared: Arc<Shared>,
    accepting: Option<JoinHandle<()>>,
    bound: Vec<SocketAddr>,
}

impl Server {
    /// Listens on `config`'s addresses with `certificate`, the devices `pairing` knows
    /// (removing those not seen for long), and the page and answers `site` gives.
    pub fn start(
        config: &Config,
        certificate: &Certificate,
        mut pairing: Pairing,
        site: Arc<dyn Site>,
    ) -> Result<Server, StartError> {
        if config.addresses.is_empty() {
            return Err(StartError::NoAddress);
        }
        let cred = ServerCred::new(certificate.stored()).map_err(|e| StartError::Certificate(e.to_string()))?;
        let mut listeners = Vec::new();
        let mut port = config.port;
        for &address in &config.addresses {
            let listener = crate::os::net::listen(SocketAddr::new(address, port)).map_err(|e| match e.kind() {
                std::io::ErrorKind::AddrInUse => StartError::PortTaken(port),
                _ => StartError::Listen(e.to_string()),
            })?;
            listener.set_nonblocking(true).map_err(|e| StartError::Listen(e.to_string()))?;
            if port == 0 {
                port = listener.local_addr().map_err(|e| StartError::Listen(e.to_string()))?.port();
            }
            listeners.push(listener);
        }
        let bound = listeners.iter().filter_map(|l| l.local_addr().ok()).collect();
        // No stream is open yet: nothing to end.
        pairing.expire(crate::os::now_ms());
        let shared = Arc::new(Shared::new(
            Origins::new(&config.names, &config.addresses, port),
            pairing,
            site,
            config.limits,
            certificate.ca_der().to_vec(),
        ));
        shared.site.attach(&shared.hub);
        let accepting = {
            let shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("trayward-web".into())
                .spawn(move || shared.accept(&listeners, &cred))
                .map_err(|e| StartError::Listen(e.to_string()))?
        };
        Ok(Server { shared, accepting: Some(accepting), bound })
    }

    /// Where it listens (with the port, also when any free one was asked for).
    pub fn addresses(&self) -> &[SocketAddr] {
        &self.bound
    }

    /// Hands `payload` (JSON) to every stream of `topic`; how many got it.
    pub fn publish(&self, topic: &Topic, payload: &[u8]) -> usize {
        self.shared.hub.publish(topic, payload)
    }

    /// How many streams follow `topic`.
    pub fn following(&self, topic: &Topic) -> usize {
        self.shared.hub.following(topic)
    }

    /// A new pairing code, to show in the QR code (see [`Pairing::start`]).
    pub fn start_pairing(&self) -> Result<Secret, String> {
        lock(&self.shared.pairing).start(crate::os::now_ms())
    }

    /// Closes the open pairing code.
    pub fn cancel_pairing(&self) {
        lock(&self.shared.pairing).cancel();
    }

    /// The paired devices.
    pub fn devices(&self) -> Vec<Device> {
        lock(&self.shared.pairing).devices().to_vec()
    }

    /// Removes the device `id`, ending its streams; whether it was there.
    pub fn revoke(&self, id: &str) -> bool {
        let removed = lock(&self.shared.pairing).revoke(id);
        self.shared.hub.drop_device(id);
        removed
    }

    /// Removes every device, ending every stream.
    pub fn revoke_all(&self) {
        let ids: Vec<String> = self.devices().into_iter().map(|d| d.id).collect();
        lock(&self.shared.pairing).revoke_all();
        for id in ids {
            self.shared.hub.drop_device(&id);
        }
    }

    /// Stops: closes the listeners (within a [`TICK`]), every stream and every
    /// connection. Returns at once; see [`Server::wait`].
    pub fn stop(&self) {
        self.shared.stop();
    }

    /// Stops and waits up to `timeout` until every thread has ended (the port is free
    /// again); whether they did. Blocks: never on the UI thread.
    pub fn wait(mut self, timeout: Duration) -> bool {
        self.stop();
        let until = Instant::now() + timeout;
        if let Some(accepting) = self.accepting.take() {
            while !accepting.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
            if !accepting.is_finished() {
                return false;
            }
            let _ = accepting.join();
        }
        while !lock(&self.shared.conns).is_empty() {
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Shared {
    fn new(origins: Origins, pairing: Pairing, site: Arc<dyn Site>, limits: Limits, certificate: Vec<u8>) -> Shared {
        Shared {
            stopped: AtomicBool::new(false),
            conns: Mutex::new(HashMap::new()),
            next: AtomicU64::new(0),
            hub: Arc::new(Hub::new(limits.queue)),
            pairing: Mutex::new(pairing),
            site,
            origins,
            limits,
            certificate,
        }
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.hub.close();
        self.site.detach(&self.hub);
        for socket in lock(&self.conns).values() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    /// Devices with a stream open were seen; those not seen for long are removed, and
    /// their streams ended (also of those [`Pairing::authenticate`] removed).
    fn sweep(&self, now: i64) {
        let streaming = self.hub.devices();
        let gone = {
            let mut pairing = lock(&self.pairing);
            pairing.seen(&streaming, now);
            pairing.expire(now)
        };
        for id in gone {
            self.hub.drop_device(&id);
        }
    }

    /// The accepting thread: new connections, until stopped.
    fn accept(self: &Arc<Self>, listeners: &[TcpListener], cred: &ServerCred) {
        let every = Duration::from_secs(pairing::EXPIRY_CHECK_MINUTES as u64 * 60);
        let mut swept = Instant::now();
        while !self.stopped() {
            if swept.elapsed() >= every {
                swept = Instant::now();
                self.sweep(crate::os::now_ms());
            }
            let mut busy = false;
            for listener in listeners {
                if let Ok((socket, peer)) = listener.accept() {
                    busy = true;
                    self.admit(socket, peer.ip(), cred);
                }
            }
            if !busy {
                std::thread::sleep(TICK);
            }
        }
        // The listeners close when the caller drops them, right after.
        self.stop();
    }

    /// Takes a connection on, on a thread of its own, if there's room.
    fn admit(self: &Arc<Self>, socket: TcpStream, from: IpAddr, cred: &ServerCred) {
        let mut conns = lock(&self.conns);
        if conns.len() >= self.limits.connections || socket.set_nonblocking(false).is_err() {
            return;
        }
        let Ok(watch) = socket.try_clone() else { return };
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        conns.insert(id, watch);
        drop(conns);
        let shared = Arc::clone(self);
        let cred = cred.clone();
        let started = std::thread::Builder::new().name("trayward-web-connection".into()).spawn(move || {
            shared.connection(socket, from, &cred);
            lock(&shared.conns).remove(&id);
        });
        if started.is_err() {
            lock(&self.conns).remove(&id);
        }
    }

    /// One connection: the handshake, then its requests.
    fn connection(&self, socket: TcpStream, from: IpAddr, cred: &ServerCred) {
        if socket.set_read_timeout(Some(POLL)).is_err() {
            return;
        }
        let _ = socket.set_write_timeout(Some(self.limits.write));
        let _ = socket.set_nodelay(true);
        let until = Instant::now() + self.limits.handshake;
        let Ok(mut tls) = ServerStream::accept(socket, cred, || !self.stopped() && Instant::now() < until) else {
            return;
        };
        self.serve(&mut tls, from);
        tls.close();
    }

    /// The requests of one connection, over `stream` (TLS, or memory in tests).
    fn serve(&self, stream: &mut impl ReadWrite, from: IpAddr) {
        let mut buf = Vec::new();
        for n in 0..self.limits.requests.max(1) {
            let until = Instant::now() + self.limits.request;
            let request = match read_request(stream, &mut buf, || !self.stopped() && Instant::now() < until) {
                Ok(request) => request,
                Err(Some(status)) => {
                    let _ = stream.write_all(&Response::error(status).to_bytes(true));
                    return;
                }
                Err(None) => return,
            };
            if self.stopped() {
                return;
            }
            let last = n + 1 >= self.limits.requests || request.wants_close();
            let cx = Context {
                origins: &self.origins,
                pairing: &self.pairing,
                site: &*self.site,
                certificate: &self.certificate,
                from,
                now: crate::os::now_ms(),
            };
            let route = router::route(&request, &cx);
            pairing::wipe(request.body);
            // Devices its key check found inactive: their streams end too.
            let expired = lock(&self.pairing).take_expired();
            for id in expired {
                self.hub.drop_device(&id);
            }
            match route {
                Route::Respond(response) => {
                    let bytes = response.to_bytes(last);
                    let sent = stream.write_all(&bytes).and_then(|()| stream.flush()).is_ok();
                    if response.secret {
                        pairing::wipe(bytes);
                        response.headers.into_iter().for_each(|(_, v)| pairing::wipe(v.into_bytes()));
                    }
                    if !sent || last {
                        return;
                    }
                }
                Route::Stream(topic, device) => {
                    self.stream(stream, topic, &device);
                    return;
                }
            }
        }
    }

    /// An event stream: what `topic` is now, then its events as they come, and a
    /// heartbeat between them.
    fn stream(&self, stream: &mut impl ReadWrite, topic: Topic, device: &str) {
        let Some(subscription) = self.hub.subscribe(topic.clone(), device, self.limits.streams) else {
            let _ = stream.write_all(&Response::error(Status::Unavailable).to_bytes(true));
            return;
        };
        // Removed since its key was checked (before it subscribed, so its streams were
        // ended without this one): no stream.
        if !lock(&self.pairing).devices().iter().any(|d| d.id == device) {
            let _ = stream.write_all(&Response::error(Status::Unauthorized).to_bytes(true));
            return;
        }
        // First what it is now (subscribed before: nothing published since is missed).
        let now = match &topic {
            Topic::Status => Some(self.site.status()),
            Topic::Live(id) => self.site.live(id),
        };
        let mut head = http::event_stream_head();
        head.extend(now.map(|payload| http::event(&payload)).unwrap_or_default());
        if stream.write_all(&head).and_then(|()| stream.flush()).is_err() {
            return;
        }
        loop {
            let out = match subscription.events.recv_timeout(self.limits.heartbeat) {
                Ok(payload) => http::event(&payload),
                Err(RecvTimeoutError::Timeout) => http::HEARTBEAT.to_vec(),
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if self.stopped() || stream.write_all(&out).and_then(|()| stream.flush()).is_err() {
                return;
            }
        }
    }
}

/// A connection's stream: TLS, or memory in tests.
trait ReadWrite: Read + Write {}
impl<T: Read + Write> ReadWrite for T {}

/// The next request from `stream`; `Err(Some(status))` for one that's refused,
/// `Err(None)` when the connection ended or broke, or when a read waited (`WouldBlock`)
/// and `go_on()` says no more (out of time, or stopping).
fn read_request(
    stream: &mut impl Read,
    buf: &mut Vec<u8>,
    go_on: impl Fn() -> bool,
) -> Result<Request, Option<Status>> {
    let mut chunk = [0u8; 2048];
    loop {
        match http::parse(buf) {
            Parsed::Done(request, used) => {
                buf.drain(..used.min(buf.len()));
                return Ok(request);
            }
            Parsed::Bad(status) => return Err(Some(status)),
            Parsed::Incomplete => {}
        }
        match stream.read(&mut chunk) {
            Ok(n) if n > 0 => buf.extend_from_slice(chunk.get(..n).unwrap_or_default()),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && go_on() => {}
            _ => return Err(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::pairing::{COOKIE, Memory};
    use crate::web::router::testing::TestSite;
    use std::io::Cursor;

    /// A connection in memory: what the client sent, and what the server wrote.
    struct Duplex {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Read for Duplex {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for Duplex {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.output.write(data)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn shared(limits: Limits) -> Shared {
        Shared::new(
            Origins::new(&["pc".into()], &[], 47832),
            Pairing::new(Box::new(Memory::default())),
            Arc::new(TestSite),
            limits,
            vec![0x30, 0],
        )
    }

    fn serve(shared: &Shared, input: &str) -> String {
        let mut duplex = Duplex { input: Cursor::new(input.as_bytes().to_vec()), output: Vec::new() };
        shared.serve(&mut duplex, "192.168.1.30".parse().unwrap());
        String::from_utf8(duplex.output).unwrap()
    }

    #[test]
    fn answers_requests_one_after_another() {
        let s = shared(Limits::default());
        let out = serve(
            &s,
            "GET / HTTP/1.1\r\nHost: pc:47832\r\n\r\nGET /api/status HTTP/1.1\r\nHost: pc:47832\r\nConnection: close\r\n\r\nGET / HTTP/1.1\r\nHost: pc:47832\r\n\r\n",
        );
        let answers: Vec<&str> = out.split("HTTP/1.1 ").skip(1).collect();
        assert_eq!(answers.len(), 2, "{out}");
        assert!(answers[0].starts_with("200 OK") && answers[0].ends_with("page"));
        assert!(answers[1].starts_with("401 Unauthorized") && answers[1].contains("Connection: close"));
        // A refused request ends the connection with its status.
        let out = serve(&s, "GET /../x HTTP/1.1\r\nHost: pc:47832\r\n\r\nGET / HTTP/1.1\r\nHost: pc:47832\r\n\r\n");
        assert!(out.starts_with("HTTP/1.1 400 Bad Request\r\n") && out.matches("HTTP/1.1").count() == 1);
        // Cut off in the middle: nothing.
        assert_eq!(serve(&s, "GET / HTTP/1.1\r\nHost: pc"), "");
    }

    #[test]
    fn keeps_a_connection_for_a_few_requests() {
        let s = shared(Limits { requests: 2, ..Limits::default() });
        let out = serve(&s, &"GET / HTTP/1.1\r\nHost: pc:47832\r\n\r\n".repeat(3));
        assert_eq!(out.matches("HTTP/1.1 200").count(), 2);
        assert_eq!(out.matches("Connection: close").count(), 1);
    }

    #[test]
    fn a_stream_beyond_the_limit_is_refused() {
        let s = shared(Limits { streams: 0, ..Limits::default() });
        let code = lock(&s.pairing).start(crate::os::now_ms()).unwrap();
        let body = format!(r#"{{"code":"{}"}}"#, code.expose());
        let pair = format!(
            "POST /pair HTTP/1.1\r\nHost: pc:47832\r\nOrigin: https://pc:47832\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let out = serve(&s, &pair);
        let cookie = out.split("Set-Cookie: ").nth(1).and_then(|c| c.split(';').next()).unwrap();
        assert!(cookie.starts_with(COOKIE));
        let out = serve(&s, &format!("GET /api/events HTTP/1.1\r\nHost: pc:47832\r\nCookie: {cookie}\r\n\r\n"));
        assert!(out.starts_with("HTTP/1.1 503"), "{out}");
    }

    #[test]
    fn a_stream_ends_when_the_server_stops() {
        let s = Arc::new(shared(Limits { heartbeat: Duration::from_millis(20), ..Limits::default() }));
        // A device removed after its key was checked gets no stream.
        let mut duplex = Duplex { input: Cursor::new(Vec::new()), output: Vec::new() };
        s.stream(&mut duplex, Topic::Status, "removed");
        assert!(duplex.output.starts_with(b"HTTP/1.1 401") && s.hub.open() == 0);
        let now = crate::os::now_ms();
        let code = lock(&s.pairing).start(now).unwrap();
        let (device, _) = lock(&s.pairing).pair("192.168.1.30".parse().unwrap(), code.expose(), "x", now).unwrap();
        let mut duplex = Duplex { input: Cursor::new(Vec::new()), output: Vec::new() };
        let stopper = {
            let s = Arc::clone(&s);
            std::thread::spawn(move || {
                let until = Instant::now() + Duration::from_secs(5);
                while s.hub.open() == 0 && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
                s.hub.publish(&Topic::Status, b"{\"n\":1}");
                std::thread::sleep(Duration::from_millis(60));
                s.stop();
            })
        };
        s.stream(&mut duplex, Topic::Status, &device.id);
        stopper.join().unwrap();
        let out = String::from_utf8(duplex.output).unwrap();
        assert!(
            out.contains("text/event-stream") && out.contains("data: {\"n\":1}\n\n") && out.contains(": heartbeat"),
            "{out}"
        );
        assert_eq!(s.hub.open(), 0);
    }

    /// A client that sends a byte now and then, never a whole request.
    struct Dribble(usize);

    impl Read for Dribble {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0 += 1;
            match buf.first_mut() {
                Some(b) if self.0 % 2 == 0 => {
                    *b = b'G';
                    Ok(1)
                }
                _ => Err(std::io::ErrorKind::WouldBlock.into()),
            }
        }
    }

    #[test]
    fn removes_devices_not_seen_for_long_and_ends_their_streams() {
        let s = shared(Limits::default());
        let now = crate::os::now_ms();
        let pair = |s: &Shared, name: &str| {
            let code = lock(&s.pairing).start(now).unwrap();
            lock(&s.pairing).pair("192.168.1.30".parse().unwrap(), code.expose(), name, now).unwrap()
        };
        let (watching, _) = pair(&s, "watching");
        let (idle, _) = pair(&s, "idle");
        let watching_stream = s.hub.subscribe(Topic::Status, &watching.id, 8).unwrap();
        let idle_stream = s.hub.subscribe(Topic::Status, &idle.id, 8).unwrap();
        let limit = pairing::INACTIVE_DAYS * 86_400_000;
        // A device whose stream is open is seen; one whose stream is gone isn't.
        s.sweep(now + limit / 2);
        drop(idle_stream);
        s.sweep(now + limit - 1);
        assert_eq!(lock(&s.pairing).devices().len(), 2);
        s.sweep(now + limit / 2 + limit);
        let left: Vec<String> = lock(&s.pairing).devices().iter().map(|d| d.name.clone()).collect();
        assert_eq!(left, ["watching"]);
        assert_eq!(s.hub.devices(), [watching.id.as_str()]);
        drop(watching_stream);
        // One a key check removed: its stream ends after that request.
        let s = shared(Limits::default());
        let (asking, key) = pair(&s, "asking");
        let stream = s.hub.subscribe(Topic::Status, &asking.id, 8).unwrap();
        let cookie = format!("{}={}", pairing::COOKIE, key.expose());
        assert_eq!(
            lock(&s.pairing).authenticate("192.168.1.30".parse().unwrap(), Some(&cookie), now + limit),
            pairing::Auth::Refused(pairing::Refused::Wrong)
        );
        assert_eq!(s.hub.open(), 1);
        serve(&s, "GET / HTTP/1.1\r\nHost: pc:47832\r\n\r\n");
        assert!(stream.events.recv().is_err());
    }

    #[test]
    fn cuts_off_what_runs_out_of_time() {
        let mut buf = Vec::new();
        let until = Instant::now() + Duration::from_millis(50);
        let started = Instant::now();
        let got = read_request(&mut Dribble(0), &mut buf, || Instant::now() < until);
        assert_eq!(got.err(), Some(None));
        assert!(started.elapsed() < Duration::from_secs(2) && !buf.is_empty());
        // Stopping ends it too.
        let s = shared(Limits::default());
        s.stop();
        let mut duplex =
            Duplex { input: Cursor::new(b"GET / HTTP/1.1\r\nHost: pc:47832\r\n\r\n".to_vec()), output: Vec::new() };
        s.serve(&mut duplex, "192.168.1.30".parse().unwrap());
        assert!(duplex.output.is_empty());
        assert_eq!(StartError::PortTaken(1).to_string(), "port 1 is taken");
        for e in [StartError::NoAddress, StartError::Listen("x".into()), StartError::Certificate("y".into())] {
            assert!(!e.to_string().is_empty());
        }
    }
}
