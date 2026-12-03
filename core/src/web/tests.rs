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
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Client = schannel::tls_stream::TlsStream<TcpStream>;

fn localhost() -> IpAddr {
    IpAddr::from([127, 0, 0, 1])
}

fn certificate(store: &TestStore) -> Certificate {
    let now = crate::os::now_ms() / 1000;
    cert::get_or_create(&store.0, &["localhost".into()], &[localhost()], now).unwrap()
}

fn start(certificate: &Certificate, limits: Limits) -> Server {
    let config = Config { addresses: vec![localhost()], port: 0, names: vec!["localhost".into()], limits };
    let pairing = Pairing::new(Box::new(Memory::default()));
    Server::start(&config, certificate, pairing, Arc::new(TestSite)).unwrap()
}

fn port(server: &Server) -> u16 {
    server.addresses()[0].port()
}

/// A TLS connection that trusts only the CA `want` (DER): the server's certificate and
/// the certificates sent with it must make a chain to it that Windows accepts for
/// `localhost`. What the server sent goes to `sent`, if given.
fn connect_seeing(port: u16, want: &[u8], sent: Option<Arc<Mutex<Vec<Vec<u8>>>>>) -> io::Result<Client> {
    let tcp = TcpStream::connect((localhost(), port))?;
    tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
    let cred =
        SchannelCred::builder().enabled_protocols(&[Protocol::Tls12, Protocol::Tls13]).acquire(Direction::Outbound)?;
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
            match verify(leaf.to_der(), &others, &want, "localhost") {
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

    // Pairing gives a key, in a cookie.
    let code = server.start_pairing().unwrap();
    let body = format!(r#"{{"code":"{}","name":"Test phone"}}"#, code.expose());
    let paired = request(
        port,
        want,
        &format!(
            "POST /pair HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: https://localhost:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    assert!(paired.starts_with("HTTP/1.1 200 OK\r\n"), "{paired}");
    let cookie = paired.split("Set-Cookie: ").nth(1).and_then(|c| c.split(';').next()).unwrap().to_string();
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
    let again = Server::start(&config, &certificate, Pairing::new(Box::new(Memory::default())), Arc::new(TestSite));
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
    let restarted = Server::start(&config, &certificate, Pairing::new(Box::new(Memory::default())), Arc::new(TestSite));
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
    let refused = Server::start(&none, &certificate, Pairing::new(Box::new(Memory::default())), Arc::new(TestSite));
    assert_eq!(refused.err(), Some(StartError::NoAddress));
}
