//! The server end to end on 127.0.0.1: real certificates (in a store of the test's
//! own, removed afterwards), a real TLS handshake, a client that trusts only the CA.

use super::cert::{self, Certificate};
use super::events::Topic;
use super::pairing::{Memory, Pairing};
use super::router::testing::TestSite;
use super::server::{Config, Limits, Server, StartError};
use crate::os::cert::testing::{TestStore, verify};
use schannel::schannel_cred::{Direction, Protocol, SchannelCred};
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Client = schannel::tls_stream::TlsStream<TcpStream>;

fn localhost() -> IpAddr {
    IpAddr::from([127, 0, 0, 1])
}

/// The address the certificate names: one on a local network (the CA vouches for no
/// other); the connections go to 127.0.0.1 all the same.
const NAMED: &str = "192.168.1.20";

fn certificate(store: &TestStore) -> Certificate {
    let now = crate::os::now_ms() / 1000;
    cert::get_or_create(&store.0, &[NAMED.parse().unwrap()], now).unwrap()
}

/// No devices yet.
fn pairing() -> Arc<Mutex<Pairing>> {
    Arc::new(Mutex::new(Pairing::new(Box::new(Memory::default()))))
}

fn start(certificate: &Certificate, limits: Limits) -> Server {
    let config = Config { addresses: vec![localhost()], port: 0, names: vec!["localhost".into()], limits };
    Server::start(&config, certificate, pairing(), Arc::new(TestSite)).unwrap()
}

fn port(server: &Server) -> u16 {
    server.addresses()[0].port()
}

/// A TLS connection that trusts only the CA `want` (DER): the server's certificate and
/// the certificates sent with it must make a chain to it that Windows accepts for
/// [`NAMED`]. What the server sent goes to `sent`, if given.
fn connect_seeing(port: u16, want: &[u8], sent: Option<Arc<Mutex<Vec<Vec<u8>>>>>) -> io::Result<Client> {
    connect_with(port, want, sent, &[Protocol::Tls12, Protocol::Tls13])
}

/// [`connect_seeing`] with only the TLS versions `protocols`.
fn connect_with(
    port: u16,
    want: &[u8],
    sent: Option<Arc<Mutex<Vec<Vec<u8>>>>>,
    protocols: &[Protocol],
) -> io::Result<Client> {
    let tcp = TcpStream::connect((localhost(), port))?;
    tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
    let cred = SchannelCred::builder().enabled_protocols(protocols).acquire(Direction::Outbound)?;
    let want = want.to_vec();
    schannel::tls_stream::Builder::new()
        .domain("localhost")
        .verify_callback(move |found| {
            let leaf = found.chain().and_then(|chain| chain.get(0)).or_else(|| found.failed_certificate());
            let leaf = leaf.ok_or_else(|| io::Error::other("no certificate"))?;
            let others: Vec<Vec<u8>> = leaf
                .cert_store()
                .map(|store| store.certs().map(|c| c.to_der().to_vec()).filter(|c| c != leaf.to_der()).collect())
                .unwrap_or_default();
            if let Some(sent) = &sent {
                *sent.lock().unwrap() = [vec![leaf.to_der().to_vec()], others.clone()].concat();
            }
            match verify(leaf.to_der(), &others, &want, NAMED) {
                Ok(root) if root == crate::os::sha256(&want).unwrap() => Ok(()),
                _ => Err(io::Error::other("not a certificate of the CA")),
            }
        })
        .connect(cred, tcp)
        .map_err(|e| match e {
            schannel::tls_stream::HandshakeError::Failure(e) => e,
            schannel::tls_stream::HandshakeError::Interrupted(_) => io::ErrorKind::TimedOut.into(),
        })
}

fn connect(port: u16, want: &[u8]) -> io::Result<Client> {
    connect_seeing(port, want, None)
}

/// Everything until the connection ends (or `until` is in it).
fn read_until(stream: &mut impl Read, until: Option<&str>) -> String {
    let mut got = Vec::new();
    let mut chunk = [0u8; 4096];
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => got.extend_from_slice(&chunk[..n]),
        }
        if until.is_some_and(|u| String::from_utf8_lossy(&got).contains(u)) {
            break;
        }
    }
    String::from_utf8_lossy(&got).into_owned()
}

/// One request on a connection of its own, and the whole answer.
fn request(port: u16, want: &[u8], text: &str) -> String {
    let mut tls = connect(port, want).unwrap();
    tls.write_all(text.as_bytes()).unwrap();
    read_until(&mut tls, None)
}

fn get(port: u16, want: &[u8], path: &str, cookie: Option<&str>) -> String {
    let cookie = cookie.map(|c| format!("Cookie: {c}\r\n")).unwrap_or_default();
    request(port, want, &format!("GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\n{cookie}Connection: close\r\n\r\n"))
}

/// A `POST` of the page's own (its origin, JSON) with a device's cookie.
fn post(port: u16, want: &[u8], path: &str, cookie: &str, body: &str) -> String {
    request(
        port,
        want,
        &format!(
            "POST {path} HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: https://localhost:{port}\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    )
}

/// Waits (up to a few seconds) until `done`.
fn poll(mut done: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

#[test]
fn serves_paired_devices_over_tls() {
    let store = TestStore::new("server");
    let certificate = certificate(&store);
    let want = certificate.ca_der();
    let limits = Limits { heartbeat: Duration::from_millis(100), ..Limits::default() };
    let server = start(&certificate, limits);
    let port = port(&server);

    // The handshake sends the server's certificate (SChannel adds only what it finds in
    // the system's stores: not the CA, which the phone has installed or doesn't trust).
    let sent = Arc::new(Mutex::new(Vec::new()));
    drop(connect_seeing(port, want, Some(Arc::clone(&sent))).unwrap());
    let sent = sent.lock().unwrap().clone();
    assert_eq!(sent.first().map(Vec::as_slice), Some(certificate.der()));
    assert!(sent.iter().skip(1).all(|c| c == want), "nothing but the CA with it");

    // The page: to anyone, with the security headers.
    let page = get(port, want, "/", None);
    assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
    assert!(
        page.contains("Content-Security-Policy: default-src 'self';")
            && page.contains("X-Content-Type-Options: nosniff")
    );
    assert!(page.ends_with("<!doctype html>page"));
    // The CA's certificate, to install.
    let crt = get(port, want, "/certificate.crt", None);
    assert!(
        crt.starts_with("HTTP/1.1 200 OK\r\n")
            && crt.contains(&format!("Content-Length: {}\r\n", want.len()))
            && crt.contains("Content-Type: application/x-x509-ca-cert\r\n")
    );

    // The API: not without a key.
    assert!(get(port, want, "/api/status", None).starts_with("HTTP/1.1 401"));

    // Pairing (allowed on the PC) gives a key, in a cookie.
    let cookie = pair_as(&server, port, want, "Test phone");
    assert_eq!(server.devices().len(), 1);
    assert_eq!(server.devices()[0].name, "Test phone");

    // With it: the API answers.
    let status = get(port, want, "/api/status", Some(&cookie));
    assert!(status.starts_with("HTTP/1.1 200 OK\r\n") && status.ends_with(r#"{"limits":[]}"#), "{status}");

    // An event stream: what's published, and a heartbeat.
    let mut events = connect(port, want).unwrap();
    events
        .write_all(
            format!("GET /api/live/s-1/events HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: {cookie}\r\n\r\n")
                .as_bytes(),
        )
        .unwrap();
    let head = read_until(&mut events, Some("retry: 5000\n\n"));
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n") && head.contains("text/event-stream"), "{head}");
    let topic = Topic::Live("s-1".into());
    assert!(poll(|| server.following(&topic) == 1));
    assert_eq!(server.publish(&topic, br#"{"entries":[1]}"#), 1);
    assert!(read_until(&mut events, Some("data: {\"entries\":[1]}\n\n")).contains("data: {\"entries\":[1]}"));
    assert!(read_until(&mut events, Some(": heartbeat\n\n")).contains(": heartbeat"));

    // Removed: the stream ends, the key no longer works.
    let id = server.devices()[0].id.clone();
    assert!(server.revoke(&id));
    let rest = read_until(&mut events, None);
    assert!(!rest.contains("data:"), "{rest}");
    assert!(poll(|| server.following(&topic) == 0));
    assert!(get(port, want, "/api/status", Some(&cookie)).starts_with("HTTP/1.1 401"));

    // Another host name (DNS rebinding): refused.
    let wrong = request(port, want, "GET / HTTP/1.1\r\nHost: evil.example:47832\r\nConnection: close\r\n\r\n");
    assert!(wrong.starts_with("HTTP/1.1 421"), "{wrong}");

    // TLS 1.3 only: a client that speaks 1.2 at most gets no connection.
    assert!(connect_with(port, want, None, &[Protocol::Tls13]).is_ok());
    assert!(connect_with(port, want, None, &[Protocol::Tls12]).is_err());

    // Trayward's own TLS client (MQTT's) trusts only what Windows trusts: not this CA.
    let tcp = TcpStream::connect((localhost(), port)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert!(crate::os::tls::TlsStream::connect(tcp, "localhost").is_err());

    // Plain HTTP to the TLS port: no answer, closed.
    let mut plain = TcpStream::connect((localhost(), port)).unwrap();
    plain.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    plain.write_all(format!("GET / HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n").as_bytes()).unwrap();
    assert!(!read_until(&mut plain, None).contains("HTTP/1.1"));

    // The same port, by anyone: taken, also with SO_REUSEADDR (it's bound exclusively).
    assert!(TcpListener::bind((localhost(), port)).is_err());
    assert!(crate::os::net::testing::listen_reusing((localhost(), port).into()).is_err());
    let config = Config { addresses: vec![localhost()], port, names: vec![], limits: Limits::default() };
    let again = Server::start(&config, &certificate, pairing(), Arc::new(TestSite));
    assert_eq!(again.err(), Some(StartError::PortTaken(port)));

    // Stopping ends everything at once: an idle connection, a stream, the listener.
    let mut idle = connect(port, want).unwrap();
    let code = server.start_pairing().unwrap();
    let body = format!(r#"{{"code":"{}"}}"#, code.expose());
    let mut keep = connect(port, want).unwrap();
    keep.write_all(
        format!(
            "POST /pair HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: https://localhost:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}GET /api/events HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n",
            body.len()
        )
        .as_bytes(),
    )
    .unwrap();
    // (The second request has no cookie: 401, and the connection stays for more.)
    let answers = read_until(&mut keep, Some("HTTP/1.1 401"));
    assert!(answers.starts_with("HTTP/1.1 200") && answers.contains("HTTP/1.1 401"), "{answers}");
    let started = Instant::now();
    assert!(server.wait(Duration::from_secs(2)));
    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
    assert_eq!(read_until(&mut idle, None), "");
    assert_eq!(read_until(&mut keep, None), "");
    assert!(TcpStream::connect((localhost(), port)).is_err());
    // Started again on the same port at once (its closed connections waiting out TIME_WAIT
    // don't keep it taken).
    let config = Config { addresses: vec![localhost()], port, names: vec![], limits: Limits::default() };
    let restarted = Server::start(&config, &certificate, pairing(), Arc::new(TestSite));
    assert!(restarted.unwrap().wait(Duration::from_secs(2)));
}

#[test]
fn limits_connections_and_their_time() {
    let store = TestStore::new("limits");
    let certificate = certificate(&store);
    let limits = Limits { connections: 1, handshake: Duration::from_millis(300), ..Limits::default() };
    let server = start(&certificate, limits);
    let port = port(&server);
    // One connection that never says hello: it's cut off after its time.
    let mut slow = TcpStream::connect((localhost(), port)).unwrap();
    slow.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    // A second one at the same time: closed at once.
    std::thread::sleep(Duration::from_millis(100));
    let mut second = TcpStream::connect((localhost(), port)).unwrap();
    second.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let started = Instant::now();
    assert_eq!(read_until(&mut second, None), "");
    assert!(started.elapsed() < Duration::from_millis(250), "{:?}", started.elapsed());
    let started = Instant::now();
    assert_eq!(read_until(&mut slow, None), "");
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    // Then there's room again.
    assert!(poll(|| connect(port, certificate.ca_der()).is_ok()));
    // A client that trusts another CA doesn't get through.
    let other = TestStore::new("other");
    assert!(connect(port, self::certificate(&other).ca_der()).is_err());
    assert!(server.wait(Duration::from_secs(2)));
    // Nothing to listen on.
    let none = Config { addresses: vec![], port: 0, names: vec![], limits: Limits::default() };
    let refused = Server::start(&none, &certificate, pairing(), Arc::new(TestSite));
    assert_eq!(refused.err(), Some(StartError::NoAddress));
    // An address the PC doesn't have (any more): the others are listened on; none of them, nothing.
    let gone: IpAddr = "192.0.2.1".parse().unwrap();
    let names = vec!["localhost".into()];
    let some = Config { addresses: vec![gone, localhost()], port: 0, names: names.clone(), limits: Limits::default() };
    let started = Server::start(&some, &certificate, pairing(), Arc::new(TestSite)).unwrap();
    assert_eq!(started.addresses().iter().map(SocketAddr::ip).collect::<Vec<_>>(), [localhost()]);
    started.stop();
    let only = Config { addresses: vec![gone], port: 0, names, limits: Limits::default() };
    let refused = Server::start(&only, &certificate, pairing(), Arc::new(TestSite));
    assert_eq!(refused.err(), Some(StartError::NoAddress));
}

/// Sends `bytes` to `tcp` one at a time, every 40 ms (less than a read waits), until the
/// server closes the connection; how long that took.
fn dribble(mut tcp: TcpStream, bytes: impl Iterator<Item = u8>) -> Duration {
    let started = Instant::now();
    for byte in bytes {
        if tcp.write_all(&[byte]).is_err() || started.elapsed() > Duration::from_secs(10) {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    started.elapsed()
}

#[test]
fn cuts_off_clients_that_dribble_and_holds_each_to_a_few_connections() {
    let store = TestStore::new("dribble");
    let certificate = certificate(&store);
    let want = certificate.ca_der();
    let limits =
        Limits { handshake: Duration::from_millis(400), request: Duration::from_millis(400), ..Limits::default() };
    let server = start(&certificate, limits);
    let port = port(&server);
    // A hello that never ends (a TLS record 16 KB long, a byte at a time): cut off after
    // its time, though a byte comes before each read would wait.
    let tcp = TcpStream::connect((localhost(), port)).unwrap();
    let hello = [0x16, 0x03, 0x01, 0x40, 0x00].into_iter().chain(std::iter::repeat(0));
    let took = dribble(tcp, hello);
    assert!(took > Duration::from_millis(300) && took < Duration::from_secs(3), "{took:?}");
    // After the handshake, a request that never ends: in whole records, a byte each…
    let mut tls = connect(port, want).unwrap();
    let started = Instant::now();
    let mut cut = false;
    while started.elapsed() < Duration::from_secs(10) {
        if tls.write_all(b"G").is_err() {
            cut = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let took = started.elapsed();
    assert!(cut && took > Duration::from_millis(200) && took < Duration::from_secs(3), "{took:?}");
    // …and one record, a byte at a time.
    let tls = connect(port, want).unwrap();
    let record = [0x17, 0x03, 0x03, 0x40, 0x00].into_iter().chain(std::iter::repeat(0));
    let took = dribble(tls.get_ref().try_clone().unwrap(), record);
    assert!(took > Duration::from_millis(200) && took < Duration::from_secs(3), "{took:?}");
    drop(tls);
    assert!(server.wait(Duration::from_secs(2)));

    // As many connections from one device as it may have; one more is closed at once.
    let server = start(&certificate, Limits::default());
    let port = self::port(&server);
    let mut open = Vec::new();
    for _ in 0..Limits::default().per_peer {
        open.push(connect(port, want).unwrap());
    }
    let mut one_more = TcpStream::connect((localhost(), port)).unwrap();
    one_more.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let started = Instant::now();
    assert_eq!(read_until(&mut one_more, None), "");
    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
    // One closes: room for another.
    drop(open.pop());
    assert!(poll(|| connect(port, want).is_ok()));
    drop(open);
    assert!(server.wait(Duration::from_secs(2)));
}

/// Pairs a phone with `server` (on `port`): its cookie.
fn pair(server: &Server, port: u16, want: &[u8]) -> String {
    pair_as(server, port, want, "Phone")
}

/// Pairs a phone named `name` with `server` (on `port`), the PC allowing it: its cookie.
fn pair_as(server: &Server, port: u16, want: &[u8], name: &str) -> String {
    let post = |body: &str| {
        request(
            port,
            want,
            &format!(
                "POST /pair HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: https://localhost:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
    };
    let code = server.start_pairing().unwrap();
    let asked = post(&format!(r#"{{"code":"{}","name":"{name}"}}"#, code.expose()));
    assert!(asked.starts_with("HTTP/1.1 200 OK\r\n") && !asked.contains("Set-Cookie"), "{asked}");
    let ticket = format!(r#"{{"ticket":"{}"}}"#, json_of(&asked)["ticket"].as_str().unwrap());
    assert!(server.answer_pairing(true));
    let paired = post(&ticket);
    assert!(paired.starts_with("HTTP/1.1 200 OK\r\n"), "{paired}");
    paired.split("Set-Cookie: ").nth(1).and_then(|c| c.split(';').next()).unwrap().to_string()
}

/// The JSON of an answer, or of the last event in what was read.
fn json_of(answer: &str) -> serde_json::Value {
    let body = match answer.rsplit("data: ").next() {
        Some(event) if answer.contains("data: ") => event.split("\n\n").next().unwrap_or_default(),
        _ => answer.split("\r\n\r\n").nth(1).unwrap_or_default(),
    };
    serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {answer}"))
}

/// An event stream of `path`, open: the stream and the first event.
fn follow(port: u16, want: &[u8], path: &str, cookie: &str) -> (Client, serde_json::Value) {
    let mut events = connect(port, want).unwrap();
    events
        .write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: {cookie}\r\n\r\n").as_bytes())
        .unwrap();
    let first = read_until(&mut events, Some("}\n\n"));
    assert!(first.contains("text/event-stream"), "{first}");
    (events, json_of(&first))
}

/// The app's page end to end: pair, the status, an event when it changes, a session's
/// live view and its events; nothing of a session without one.
#[test]
fn the_page_shows_paired_phones_the_status_and_live_views() {
    use super::data::{self, FeedJson, Session, Status};
    use super::page::{Page, testing::FILES};
    use crate::live::{Entry, Found, Snapshot, What};
    use crate::provider::Provider;
    use crate::sessions::Status as State;

    let store = TestStore::new("page");
    let certificate = certificate(&store);
    let want = certificate.ca_der();
    let page = Arc::new(Page::new(FILES));
    let session = |id: &str, provider: Provider, state: State| Session {
        id: id.into(),
        provider,
        title: format!("Session {id}"),
        project: "shop".into(),
        state,
        since: 1_800_000_000,
        waiting: None,
        details: String::new(),
        urgent: false,
        agents: 0,
        watching: None,
        cache_until: None,
        live: provider == Provider::Claude,
        terminal: provider == Provider::Claude,
    };
    let status = |state: State| {
        data::status_json(&Status {
            sessions: vec![session("s-1", Provider::Claude, state), session("c-1", Provider::Codex, State::Idle)],
            ..Status::default()
        })
    };
    let texts = serde_json::json!({ "lang": "en", "text": { "sessions": "Sessions" } });
    page.set_status(status(State::Working), texts.clone());
    let config =
        Config { addresses: vec![localhost()], port: 0, names: vec!["localhost".into()], limits: Limits::default() };
    let server = Server::start(&config, &certificate, pairing(), Arc::clone(&page) as _).unwrap();
    let port = port(&server);

    // Before pairing: the page and its texts, not the data.
    assert!(get(port, want, "/", None).ends_with("<!doctype html>page"));
    assert_eq!(json_of(&get(port, want, "/text.json", None)), texts);
    assert!(get(port, want, "/api/status", None).starts_with("HTTP/1.1 401"));
    let cookie = pair(&server, port, want);

    // The status, then its events: what it is now first, then each change.
    let status_now = json_of(&get(port, want, "/api/status", Some(&cookie)));
    assert_eq!(
        (status_now["sessions"][0]["state"].clone(), status_now["text"].clone()),
        (serde_json::json!("working"), texts["text"].clone())
    );
    let (mut events, first) = follow(port, want, "/api/events", &cookie);
    assert_eq!(first["sessions"][0]["state"], "working");
    assert!(poll(|| page.following(&Topic::Status) == 1));
    let changed = page.set_status(status(State::NeedsInput), texts.clone());
    assert_eq!(changed, ["s-1"]);
    assert_eq!(page.publish(&Topic::Status), 1);
    let next = json_of(&read_until(&mut events, Some("needs_you")));
    assert_eq!(next["sessions"][0]["state"], "needs_you");

    // A live view: of the Claude Code session only.
    let live = json_of(&get(port, want, "/api/live/s-1", Some(&cookie)));
    assert_eq!((live["id"].clone(), live["found"].clone()), (serde_json::json!("s-1"), serde_json::json!("looking")));
    assert!(get(port, want, "/api/live/c-1", Some(&cookie)).starts_with("HTTP/1.1 404"));
    let (mut feed_events, first) = follow(port, want, "/api/live/s-1/events", &cookie);
    assert_eq!(first["state"], "needs_you");
    let topic = Topic::Live("s-1".into());
    assert!(poll(|| page.following(&topic) == 1));
    let snapshot = Snapshot {
        entries: vec![Entry { seq: 1, at: None, what: What::Reply("**Done**".into()) }],
        earlier: false,
        found: Found::Read,
    };
    page.set_feed("s-1", Some(FeedJson::default().json(&snapshot)));
    assert_eq!(page.publish(&topic), 1);
    let feed = json_of(&read_until(&mut feed_events, Some("\"found\":\"read\"")));
    assert_eq!(
        feed["entries"][0]["doc"]["blocks"][0]["spans"][0],
        serde_json::json!({ "text": "Done", "strong": true })
    );
    assert_eq!(json_of(&get(port, want, "/api/live/s-1", Some(&cookie)))["entries"][0]["seq"], 1);

    // Sending text: off, then on with a PIN and this phone's right; the app gets it once the
    // session waits for a prompt.
    let sent = Arc::new(Mutex::new(Vec::new()));
    let into = Arc::clone(&sent);
    page.set_sender(Box::new(move |job| {
        into.lock().unwrap().push(job);
        Ok(super::page::Done::Sent)
    }));
    let say = |text: &str| post(port, want, "/api/live/s-1/send", &cookie, &format!(r#"{{"text":"{text}"}}"#));
    assert!(say("hi").starts_with("HTTP/1.1 403"));
    server.configure_sending(Some(super::send::Pin::new("471100").unwrap()));
    let id = server.devices()[0].id.clone();
    assert!(server.allow_send(&id, true));
    assert_eq!(json_of(&get(port, want, "/api/me", Some(&cookie)))["send"], "pin");
    let unlocked = post(port, want, "/api/unlock", &cookie, r#"{"pin":"471100"}"#);
    assert_eq!(json_of(&unlocked)["send"], "open");
    assert!(say("hi").starts_with("HTTP/1.1 409"), "it needs you: busy");
    page.set_status(status(State::Idle), texts.clone());
    let ok = say("Run the tests");
    assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
    let got = sent.lock().unwrap().clone();
    let device = super::router::Phone { id, name: "Phone".into() };
    let sent = super::page::Sent { id: "s-1".into(), text: "Run the tests".into(), device };
    assert_eq!(got, [super::page::Job::Send(sent)]);

    // Stopped: the page publishes nothing more.
    assert!(server.wait(Duration::from_secs(2)));
    assert_eq!((page.following(&Topic::Status), page.publish(&Topic::Status)), (0, 0));
}
