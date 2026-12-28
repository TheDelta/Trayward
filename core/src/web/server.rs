//! The server: listening on the addresses it's given, TLS only, a thread per
//! connection, never the UI thread.
//!
//! - It listens on its port alone ([`crate::os::net::listen`]): no other program can bind
//!   the same address and port while it runs and take its connections over.
//! - One thread accepts connections on every address, looking every [`TICK`]; only from
//!   the local ranges ([`super::local_range`], or this PC itself): others are closed at once.
//! - Each connection has a thread of its own: the TLS handshake (a failed one just
//!   closes it), then up to [`Limits::requests`] requests (keep-alive), or one event
//!   stream (its first event what the topic is now), which runs until the connection,
//!   the device or the server ends. The
//!   handshake and each request get [`Limits::handshake`] and [`Limits::request`] in
//!   all, a deadline: its reads wait at most [`POLL`], and after every read, whatever it
//!   got, the thread looks at the time and whether the server stops, so one that
//!   dribbles in byte by byte is cut off too (also in the middle of a TLS record: past the
//!   deadline, the socket reads nothing more).
//! - At most [`Limits::connections`] connections, [`Limits::per_peer`] of them from one
//!   device (an IPv6 one counted by its `/64`), and [`Limits::streams`] streams: a
//!   connection beyond them is closed at once, a stream refused with 503. A paired device
//!   that opens more than [`Limits::per_device_streams`] streams has its oldest ended, so one
//!   can't hold them all.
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
use super::ranges;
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
    /// Connections open at once from one device ([`ranges::peer`]).
    pub per_peer: usize,
    /// Event streams open at once.
    pub streams: usize,
    /// Event streams open at once for one paired device: one more ends its oldest.
    pub per_device_streams: usize,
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
            // A browser opens up to 6 at once, and a closed event stream counts until its next
            // heartbeat: room for a reload. One device still holds half the connections at most.
            per_peer: 8,
            streams: 8,
            // The page keeps a status and a live view's stream open, and one it left behind
            // counts until its next heartbeat.
            per_device_streams: 4,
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
    /// on a client that takes nothing ends too), and who each is from ([`ranges::peer`]).
    conns: Mutex<HashMap<u64, (TcpStream, IpAddr)>>,
    next: AtomicU64,
    hub: Arc<Hub>,
    /// The devices and pairing: the companion's, kept from one start to the next (so its
    /// lockout stays).
    pairing: Arc<Mutex<Pairing>>,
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
        pairing: Arc<Mutex<Pairing>>,
        site: Arc<dyn Site>,
    ) -> Result<Server, StartError> {
        if config.addresses.is_empty() {
            return Err(StartError::NoAddress);
        }
        let cred = ServerCred::new(certificate.stored()).map_err(|e| StartError::Certificate(e.to_string()))?;
        let mut listeners = Vec::new();
        let mut port = config.port;
        for &address in &config.addresses {
            let listener = match crate::os::net::listen(SocketAddr::new(address, port)) {
                Ok(listener) => listener,
                // An address that went away since it was listed, or isn't usable yet (an IPv6 one
                // still being checked): the others are listened on all the same.
                Err(e) if e.kind() == std::io::ErrorKind::AddrNotAvailable => continue,
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => return Err(StartError::PortTaken(port)),
                Err(e) => return Err(StartError::Listen(e.to_string())),
            };
            listener.set_nonblocking(true).map_err(|e| StartError::Listen(e.to_string()))?;
            if port == 0 {
                port = listener.local_addr().map_err(|e| StartError::Listen(e.to_string()))?.port();
            }
            listeners.push(listener);
        }
        if listeners.is_empty() {
            return Err(StartError::NoAddress);
        }
        let bound = listeners.iter().filter_map(|l| l.local_addr().ok()).collect();
        // No stream is open yet: nothing to end.
        lock(&pairing).expire(crate::os::now_ms());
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

    /// The PC's user answered the phone asking to pair; whether one asked (see
    /// [`Pairing::answer`]).
    pub fn answer_pairing(&self, allow: bool) -> bool {
        lock(&self.shared.pairing).answer(allow, crate::os::now_ms())
    }

    /// Sending text from phones on with `pin`, or off (see [`Pairing::configure_sending`]).
    pub fn configure_sending(&self, pin: Option<crate::web::send::Pin>) {
        lock(&self.shared.pairing).configure_sending(pin);
    }

    /// Gives device `id` the right to send, or takes it back; whether it changed.
    pub fn allow_send(&self, id: &str, allow: bool) -> bool {
        lock(&self.shared.pairing).allow_send(id, allow)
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
        self.shared.revoke_all();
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
    fn new(
        origins: Origins,
        pairing: Arc<Mutex<Pairing>>,
        site: Arc<dyn Site>,
        limits: Limits,
        certificate: Vec<u8>,
    ) -> Shared {
        Shared {
            stopped: AtomicBool::new(false),
            conns: Mutex::new(HashMap::new()),
            next: AtomicU64::new(0),
            hub: Arc::new(Hub::new(limits.queue)),
            pairing,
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
        for (socket, _) in lock(&self.conns).values() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    /// Removes every device and ends every stream: all of them, also one of a device
    /// that paired a moment ago (pairing waits for the lock; a stream that comes after
    /// finds its device gone).
    fn revoke_all(&self) {
        let mut pairing = lock(&self.pairing);
        pairing.revoke_all();
        self.hub.drop_all();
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

    /// Takes a connection on, on a thread of its own, if it's from a local range and
    /// there's room ([`admits`]).
    fn admit(self: &Arc<Self>, socket: TcpStream, from: IpAddr, cred: &ServerCred) {
        let mut conns = lock(&self.conns);
        if !admits(&self.limits, conns.values().map(|(_, peer)| *peer), from) || socket.set_nonblocking(false).is_err()
        {
            return;
        }
        let Ok(watch) = socket.try_clone() else { return };
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        conns.insert(id, (watch, ranges::peer(from)));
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
        let Ok(mut tls) = ServerStream::accept(socket, cred, until, || !self.stopped()) else {
            return;
        };
        self.serve(&mut tls, from);
        tls.close();
    }

    /// The requests of one connection, over `stream` (TLS, or memory in tests).
    fn serve(&self, stream: &mut impl ReadWrite, from: IpAddr) {
        let mut buf = ReadBuf::new();
        for n in 0..self.limits.requests.max(1) {
            let until = Instant::now() + self.limits.request;
            stream.deadline(until);
            let request = match read_request(stream, &mut buf, || !self.stopped() && Instant::now() < until) {
                Ok(request) => request,
                Err(Some(status)) => {
                    let _ = stream.write_all(&Response::error(status).to_bytes(true));
                    return;
                }
                Err(None) => return,
            };
            if self.stopped() {
                wipe_request(request);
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
            wipe_request(request);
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
                        pairing::wipe(response.body);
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
        let (max, own) = (self.limits.streams, self.limits.per_device_streams);
        let Some(subscription) = self.hub.subscribe(topic.clone(), device, max, own) else {
            let _ = stream.write_all(&Response::error(Status::Unavailable).to_bytes(true));
            return;
        };
        // Removed since its key was checked (before it subscribed, so its streams were
        // ended without this one): no stream.
        if !lock(&self.pairing).devices().iter().any(|d| d.id == device) {
            let _ = stream.write_all(&Response::error(Status::Unauthorized).to_bytes(true));
            return;
        }
        // First what it is now (subscribed before: nothing published since is missed). A
        // session gone since it was routed: 404, as when it was asked for, never a stream that
        // shows nothing until a heartbeat.
        let now = match &topic {
            Topic::Status => self.site.status(),
            Topic::Live(id) => match self.site.live(id) {
                Some(live) => live,
                None => {
                    let _ = stream.write_all(&Response::error(Status::NotFound).to_bytes(true));
                    return;
                }
            },
        };
        let mut head = http::event_stream_head();
        head.extend(http::event(&now));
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
trait ReadWrite: Read + Write {
    /// From `until` on, reads get nothing more (they say `WouldBlock` at once).
    fn deadline(&mut self, _until: Instant) {}
}

impl ReadWrite for ServerStream {
    fn deadline(&mut self, until: Instant) {
        self.set_deadline(until);
    }
}

/// Whether a connection from `from` may come in, with the connections from `open` (each
/// one's [`ranges::peer`]) open already: from a local range ([`super::local_range`]) or
/// this PC itself (loopback: the server never listens there, but its tests do), and
/// within [`Limits::connections`] and [`Limits::per_peer`].
fn admits(limits: &Limits, open: impl Iterator<Item = IpAddr>, from: IpAddr) -> bool {
    let ip = from.to_canonical();
    if !super::local_range(ip) && !ip.is_loopback() {
        return false;
    }
    let peer = ranges::peer(ip);
    let (all, same) = open.fold((0, 0), |(all, same), p| (all + 1, same + usize::from(p == peer)));
    all < limits.connections && same < limits.per_peer
}

/// The next request from `stream`; `Err(Some(status))` for one that's refused,
/// `Err(None)` when the connection ended or broke, or when `go_on()` says no more (out of
/// time, or stopping): asked after every read, whatever it got, so a client that sends a
/// byte now and then is cut off too.
fn read_request(
    stream: &mut impl Read,
    buf: &mut Vec<u8>,
    go_on: impl Fn() -> bool,
) -> Result<Request, Option<Status>> {
    let mut chunk = [0u8; READ];
    loop {
        match http::parse(buf) {
            Parsed::Done(request, used) => {
                let left = shift_out(buf, used);
                buf.truncate(left);
                return Ok(request);
            }
            Parsed::Bad(status) => return Err(Some(status)),
            Parsed::Incomplete => {}
        }
        if !go_on() {
            return Err(None);
        }
        let read = stream.read(&mut chunk);
        if let Ok(n) = read {
            buf.extend_from_slice(chunk.get(..n).unwrap_or_default());
            // What it read may hold a key or a PIN: no copy stays behind on the stack.
            chunk.fill(0);
            std::hint::black_box(&chunk);
        }
        match read {
            Ok(n) if n > 0 => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            _ => return Err(None),
        }
    }
}

/// How much a connection's read takes at a time.
const READ: usize = 2048;

/// Takes the first `used` bytes (a request read whole) out of `bytes`: what follows moves to
/// the front, and every byte behind it is zeroed, so no copy of the request stays. How many
/// are left.
fn shift_out(bytes: &mut [u8], used: usize) -> usize {
    let used = used.min(bytes.len());
    bytes.copy_within(used.., 0);
    let left = bytes.len() - used;
    if let Some(rest) = bytes.get_mut(left..) {
        rest.fill(0);
    }
    left
}

/// Wipes what a request holds that may be secret: its body (a PIN, a pairing code or ticket)
/// and its headers' values (the cookie with the device's key).
fn wipe_request(request: Request) {
    pairing::wipe(request.body);
    request.headers.into_iter().for_each(|(_, v)| pairing::wipe(v.into_bytes()));
}

/// A connection's read buffer: room for the largest request and a read more, so it's never
/// moved elsewhere (leaving a copy behind), and wiped whole, its spare room too, when dropped:
/// what was read holds keys, PINs, codes and tickets.
struct ReadBuf(Vec<u8>);

impl ReadBuf {
    fn new() -> ReadBuf {
        ReadBuf(Vec::with_capacity(http::HEAD_MAX + http::BODY_MAX + 2 * READ))
    }
}

impl std::ops::Deref for ReadBuf {
    type Target = Vec<u8>;
    fn deref(&self) -> &Vec<u8> {
        &self.0
    }
}

impl std::ops::DerefMut for ReadBuf {
    fn deref_mut(&mut self) -> &mut Vec<u8> {
        &mut self.0
    }
}

impl Drop for ReadBuf {
    fn drop(&mut self) {
        let mut buf = std::mem::take(&mut self.0);
        buf.resize(buf.capacity(), 0);
        pairing::wipe(buf);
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

    impl ReadWrite for Duplex {}

    fn shared(limits: Limits) -> Shared {
        Shared::new(
            Origins::new(&["pc".into()], &[], 47832),
            Arc::new(Mutex::new(Pairing::new(Box::new(Memory::default())))),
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
    fn a_request_read_leaves_no_copy_behind() {
        let mut bytes = *b"POST /api/unlock\r\n\r\n4711GET /";
        let left = shift_out(&mut bytes, 24);
        assert_eq!(bytes.get(..left), Some(&b"GET /"[..]));
        assert!(bytes.get(left..).is_some_and(|rest| rest.iter().all(|&b| b == 0)), "{bytes:?}");
        // All of it, or more than there is: nothing left, all zeroed.
        let mut bytes = *b"GET / HTTP/1.1";
        assert_eq!(shift_out(&mut bytes, 99), 0);
        assert_eq!(bytes, [0; 14]);
        // Read whole, the next one waits in the buffer, which is never moved elsewhere.
        let mut buf = ReadBuf::new();
        let mut input = Cursor::new(b"GET /a HTTP/1.1\r\nHost: pc\r\n\r\nGET /b HTTP/1.1\r\n".to_vec());
        let room = buf.capacity();
        let request = read_request(&mut input, &mut buf, || true).unwrap();
        assert_eq!((request.path.as_str(), buf.as_slice()), ("/a", &b"GET /b HTTP/1.1\r\n"[..]));
        assert_eq!(buf.capacity(), room);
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
        let now = crate::os::now_ms();
        let code = lock(&s.pairing).start(now).unwrap();
        let (_, key) = lock(&s.pairing).pair("192.168.1.30".parse().unwrap(), code.expose(), "x", now).unwrap();
        let cookie = format!("{COOKIE}={}", key.expose());
        assert!(cookie.starts_with(COOKIE));
        let out = serve(&s, &format!("GET /api/events HTTP/1.1\r\nHost: pc:47832\r\nCookie: {cookie}\r\n\r\n"));
        assert!(out.starts_with("HTTP/1.1 503"), "{out}");
    }

    /// A phone that follows a stream: once that started, something is published, and at the first
    /// heartbeat the server stops. Nothing here waits, so a busy PC changes nothing.
    struct Phone<'a> {
        server: &'a Shared,
        output: Vec<u8>,
    }

    impl Read for Phone<'_> {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            Ok(0)
        }
    }

    impl Write for Phone<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.output.is_empty() {
                self.server.hub.publish(&Topic::Status, b"{\"n\":1}");
            } else if buf == http::HEARTBEAT {
                self.server.stop();
            }
            self.output.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl ReadWrite for Phone<'_> {}

    #[test]
    fn a_stream_ends_when_the_server_stops() {
        let s = shared(Limits { heartbeat: Duration::from_millis(20), ..Limits::default() });
        // A device removed after its key was checked gets no stream.
        let mut duplex = Duplex { input: Cursor::new(Vec::new()), output: Vec::new() };
        s.stream(&mut duplex, Topic::Status, "removed");
        assert!(duplex.output.starts_with(b"HTTP/1.1 401") && s.hub.open() == 0);
        let now = crate::os::now_ms();
        let code = lock(&s.pairing).start(now).unwrap();
        let (device, _) = lock(&s.pairing).pair("192.168.1.30".parse().unwrap(), code.expose(), "x", now).unwrap();
        // A session whose live view went since the request was routed: 404, no stream.
        let mut duplex = Duplex { input: Cursor::new(Vec::new()), output: Vec::new() };
        s.stream(&mut duplex, Topic::Live("gone".into()), &device.id);
        assert!(duplex.output.starts_with(b"HTTP/1.1 404") && s.hub.open() == 0);
        let mut phone = Phone { server: &s, output: Vec::new() };
        s.stream(&mut phone, Topic::Status, &device.id);
        let out = String::from_utf8(phone.output).unwrap();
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
        let watching_stream = s.hub.subscribe(Topic::Status, &watching.id, 8, 4).unwrap();
        let idle_stream = s.hub.subscribe(Topic::Status, &idle.id, 8, 4).unwrap();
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
        let stream = s.hub.subscribe(Topic::Status, &asking.id, 8, 4).unwrap();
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

    /// A client that sends a byte every few milliseconds, forever: its reads never wait.
    struct Trickle;

    impl Read for Trickle {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            std::thread::sleep(Duration::from_millis(5));
            match buf.first_mut() {
                Some(b) => {
                    *b = b'G';
                    Ok(1)
                }
                None => Ok(0),
            }
        }
    }

    #[test]
    fn cuts_off_a_client_whose_reads_never_wait() {
        let mut buf = Vec::new();
        let until = Instant::now() + Duration::from_millis(100);
        let started = Instant::now();
        assert_eq!(read_request(&mut Trickle, &mut buf, || Instant::now() < until).err(), Some(None));
        assert!(started.elapsed() < Duration::from_secs(2) && !buf.is_empty());
        // A whole request read already (sent with the one before) is taken, also when the
        // time is up.
        let mut buf = b"GET / HTTP/1.1\r\nHost: pc\r\n\r\n".to_vec();
        assert!(read_request(&mut Trickle, &mut buf, || false).is_ok());
    }

    #[test]
    fn admits_local_peers_a_few_connections_each() {
        let limits = Limits::default();
        let ip = |text: &str| -> IpAddr { text.parse().unwrap() };
        let full = vec![ip("192.168.1.30"); limits.per_peer];
        // One more from the same device: refused; from another one: in.
        assert!(admits(&limits, full.iter().skip(1).copied(), ip("192.168.1.30")));
        assert!(!admits(&limits, full.iter().copied(), ip("192.168.1.30")));
        assert!(!admits(&limits, full.iter().copied(), ip("::ffff:192.168.1.30")));
        assert!(admits(&limits, full.iter().copied(), ip("192.168.1.31")));
        // IPv6: by its /64.
        let v6 = vec![ranges::peer(ip("fd00::1:2")); limits.per_peer];
        assert!(!admits(&limits, v6.iter().copied(), ip("fd00::3:4")));
        assert!(admits(&limits, v6.iter().copied(), ip("fd00:0:0:1::1")));
        // Never from outside the local ranges (this PC itself is fine).
        for outside in ["2001:db8::5", "8.8.8.8", "100.64.1.2", "169.254.1.1", "fe80::1", "::ffff:8.8.8.8"] {
            assert!(!admits(&limits, std::iter::empty(), ip(outside)), "{outside}");
        }
        for inside in ["10.1.2.3", "172.16.0.9", "fd12::1", "127.0.0.1", "::1"] {
            assert!(admits(&limits, std::iter::empty(), ip(inside)), "{inside}");
        }
        // And within the connections in all.
        let many: Vec<IpAddr> = (0..16).map(|n| IpAddr::from([10, 0, 0, n])).collect();
        assert!(!admits(&limits, many.iter().copied(), ip("10.0.1.1")));
        assert!(admits(&limits, many[1..].iter().copied(), ip("10.0.1.1")));
    }

    #[test]
    fn removing_every_device_ends_every_stream() {
        let s = shared(Limits::default());
        let now = crate::os::now_ms();
        let code = lock(&s.pairing).start(now).unwrap();
        let (device, _) = lock(&s.pairing).pair("192.168.1.30".parse().unwrap(), code.expose(), "x", now).unwrap();
        let hub = Arc::clone(&s.hub);
        let paired = hub.subscribe(Topic::Status, &device.id, 8, 4).unwrap();
        // One the list doesn't have (yet, or any more): ended too.
        let other = hub.subscribe(Topic::Live("s".into()), "paired-in-between", 8, 4).unwrap();
        s.revoke_all();
        assert!(lock(&s.pairing).devices().is_empty() && hub.open() == 0);
        assert!(paired.events.recv().is_err() && other.events.recv().is_err());
        // New streams still come (and are checked against the list).
        assert!(hub.subscribe(Topic::Status, "new", 8, 4).is_some());
    }
}
