//! TLS over a TCP connection: the system's OpenSSL through the `openssl` crate, TLS 1.2
//! or 1.3.
//!
//! - As a client, for `mqtts://` and HTTPS (`http.rs`): the server's certificate is
//!   checked by OpenSSL, its chain against the system's certificate authorities and its
//!   name against the host. Unlike on Windows, whether it was revoked isn't asked.
//! - As a server, for the web companion: TLS 1.3 only, with the certificate and key
//!   Trayward made (`cert.rs`).

use crate::os::tls_server::{Polled, Session};
use openssl::ssl::{HandshakeError, SslAcceptor, SslConnector, SslMethod, SslStream, SslVersion};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Instant;

/// The server's side of a TLS connection (the same on every system: `os::tls_server`).
pub type ServerStream = crate::os::tls_server::ServerStream<SslStream<Polled>>;

impl Session for SslStream<Polled> {
    fn polled(&mut self) -> &mut Polled {
        self.get_mut()
    }

    fn close(&mut self) {
        let _ = self.shutdown();
    }
}

impl ServerStream {
    /// Makes the server's side of the handshake over `tcp`, until `until`, while `go_on()`
    /// says so (asked each time a read waited).
    pub fn accept(
        tcp: TcpStream,
        cred: &ServerCred,
        until: Instant,
        go_on: impl Fn() -> bool,
    ) -> io::Result<ServerStream> {
        let mut made = cred.0.accept(Polled { tcp, until: Some(until) });
        loop {
            match made {
                Ok(stream) => return Ok(crate::os::tls_server::ServerStream(stream)),
                Err(HandshakeError::SetupFailure(e)) => return Err(io::Error::other(e)),
                Err(HandshakeError::Failure(m)) => return Err(io::Error::other(m.into_error())),
                Err(HandshakeError::WouldBlock(_)) if Instant::now() >= until || !go_on() => {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                Err(HandshakeError::WouldBlock(mid)) => made = mid.handshake(),
            }
        }
    }
}

/// A server's credentials: its certificate and key, for `ServerStream::accept`.
#[derive(Clone)]
pub struct ServerCred(Arc<SslAcceptor>);

impl ServerCred {
    pub fn new(cert: &super::cert::Stored) -> io::Result<ServerCred> {
        // TLS 1.3 only, as on Windows.
        let mut b = SslAcceptor::mozilla_modern_v5(SslMethod::tls_server()).map_err(io::Error::other)?;
        b.set_min_proto_version(Some(SslVersion::TLS1_3)).map_err(io::Error::other)?;
        b.set_private_key(cert.key()).map_err(io::Error::other)?;
        b.set_certificate(cert.cert()).map_err(io::Error::other)?;
        b.check_private_key().map_err(io::Error::other)?;
        Ok(ServerCred(Arc::new(b.build())))
    }
}

/// A TLS connection. Reads and writes plain bytes; what goes over the wire is encrypted.
pub struct TlsStream(SslStream<TcpStream>);

impl TlsStream {
    /// Makes the TLS handshake with `host` over `tcp` and checks its certificate.
    pub fn connect(tcp: TcpStream, host: &str) -> io::Result<TlsStream> {
        connect_with(&client()?.build(), tcp, host)
    }
}

/// A client's TLS settings: TLS 1.2 or newer, the system's certificate authorities.
pub(super) fn client() -> io::Result<openssl::ssl::SslConnectorBuilder> {
    let mut builder = SslConnector::builder(SslMethod::tls_client()).map_err(io::Error::other)?;
    builder.set_min_proto_version(Some(SslVersion::TLS1_2)).map_err(io::Error::other)?;
    Ok(builder)
}

/// The TLS handshake with `host` over `tcp` by `connector`, its certificate checked.
pub(super) fn connect_with(connector: &SslConnector, tcp: TcpStream, host: &str) -> io::Result<TlsStream> {
    handshake(connector, tcp, host).map(TlsStream)
}

/// [`connect_with`] over any stream (`http.rs`'s, which has a time limit).
pub(super) fn handshake<S: Read + Write>(connector: &SslConnector, stream: S, host: &str) -> io::Result<SslStream<S>> {
    // The name is checked by the connector (and sent for SNI).
    connector.connect(host, stream).map_err(|e| match e {
        HandshakeError::SetupFailure(e) => io::Error::other(e),
        HandshakeError::Failure(m) => io::Error::other(m.into_error()),
        // Only a stream at its time limit stops in the middle.
        HandshakeError::WouldBlock(_) => io::ErrorKind::TimedOut.into(),
    })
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

#[cfg(test)]
pub(super) mod testing {
    //! A TLS server on 127.0.0.1 with a certificate of its own CA, for the tests here
    //! and in `http.rs`.

    use openssl::asn1::Asn1Time;
    use openssl::bn::BigNum;
    use openssl::ec::{EcGroup, EcKey};
    use openssl::hash::MessageDigest;
    use openssl::nid::Nid;
    use openssl::pkey::{PKey, Private};
    use openssl::ssl::{SslAcceptor, SslMethod};
    use openssl::x509::extension::{BasicConstraints, SubjectAlternativeName};
    use openssl::x509::{X509, X509NameBuilder};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;

    /// A connection that writes a byte at a time, with a pause after each, once it has one.
    struct Slow(TcpStream, Option<Duration>);

    impl Read for Slow {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(out)
        }
    }

    impl Write for Slow {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            let Some(pause) = self.1 else { return self.0.write(data) };
            std::thread::sleep(pause);
            self.0.write(data.get(..1).unwrap_or(data))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.0.flush()
        }
    }

    /// The client's settings, trusting the test's own certificate authority `ca` too.
    pub fn trusting(ca: &X509) -> openssl::ssl::SslConnector {
        let mut builder = super::client().unwrap();
        builder.cert_store_mut().add_cert(ca.clone()).unwrap();
        builder.build()
    }

    fn key() -> PKey<Private> {
        let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
        PKey::from_ec_key(EcKey::generate(&group).unwrap()).unwrap()
    }

    fn cert(name: &str, key: &PKey<Private>, issuer: Option<(&X509, &PKey<Private>)>) -> X509 {
        let mut subject = X509NameBuilder::new().unwrap();
        subject.append_entry_by_nid(Nid::COMMONNAME, name).unwrap();
        let subject = subject.build();
        let mut b = X509::builder().unwrap();
        b.set_version(2).unwrap();
        b.set_serial_number(&BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap()).unwrap();
        b.set_subject_name(&subject).unwrap();
        b.set_issuer_name(issuer.map_or(&*subject, |(ca, _)| ca.subject_name())).unwrap();
        b.set_pubkey(key).unwrap();
        b.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
        b.set_not_after(&Asn1Time::days_from_now(1).unwrap()).unwrap();
        match issuer {
            None => b.append_extension(BasicConstraints::new().critical().ca().build().unwrap()).unwrap(),
            Some(_) => {
                let names = SubjectAlternativeName::new().dns(name).build(&b.x509v3_context(None, None)).unwrap();
                b.append_extension(names).unwrap();
            }
        }
        b.sign(issuer.map_or(key, |(_, k)| k), MessageDigest::sha256()).unwrap();
        b.build()
    }

    /// A CA and a TLS server for `localhost` signed by it, which answers one connection
    /// with `answer` after reading the request's head. Gives back the CA, the port and
    /// what the server received.
    pub fn serve(answer: &'static [u8]) -> (X509, u16, std::thread::JoinHandle<Vec<u8>>) {
        serve_slowly(answer, None)
    }

    /// [`serve`], the answer's record sent a byte at a time with `pause` after each.
    pub fn serve_slowly(
        answer: &'static [u8],
        pause: Option<Duration>,
    ) -> (X509, u16, std::thread::JoinHandle<Vec<u8>>) {
        let (ca_key, server_key) = (key(), key());
        let ca = cert("Trayward test CA", &ca_key, None);
        let server = cert("localhost", &server_key, Some((&ca, &ca_key)));
        let mut acceptor = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls_server()).unwrap();
        acceptor.set_private_key(&server_key).unwrap();
        acceptor.set_certificate(&server).unwrap();
        let acceptor = acceptor.build();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let thread = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            let Ok(mut tls) = acceptor.accept(Slow(tcp, None)) else { return Vec::new() };
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                match tls.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => got.extend_from_slice(buf.get(..n).unwrap_or_default()),
                }
            }
            tls.get_mut().1 = pause;
            if tls.write_all(answer).is_ok() {
                let _ = tls.shutdown();
            }
            got
        });
        (ca, port, thread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`connect_with`] the client's settings, trusting a test's own certificate authority too.
    fn connect_trusting(tcp: TcpStream, host: &str, ca: &openssl::x509::X509) -> io::Result<TlsStream> {
        connect_with(&testing::trusting(ca), tcp, host)
    }

    fn tcp(port: u16) -> TcpStream {
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        tcp.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        tcp
    }

    #[test]
    fn talks_to_a_server_it_trusts() {
        let (ca, port, server) = testing::serve(b"hello back");
        let mut tls = connect_trusting(tcp(port), "localhost", &ca).unwrap();
        tls.write_all(b"hello\r\n\r\n").unwrap();
        tls.flush().unwrap();
        let mut got = Vec::new();
        let _ = tls.read_to_end(&mut got);
        assert_eq!(got, b"hello back");
        assert_eq!(server.join().unwrap(), b"hello\r\n\r\n");
    }

    #[test]
    fn refuses_a_certificate_it_cant_trust() {
        // Not signed by an authority the system knows.
        let (_, port, server) = testing::serve(b"");
        assert!(TlsStream::connect(tcp(port), "localhost").is_err());
        server.join().unwrap();
        // Trusted, but for another name.
        let (ca, port, server) = testing::serve(b"");
        assert!(connect_trusting(tcp(port), "example.org", &ca).is_err());
        server.join().unwrap();
    }

    /// The web companion's server side: Trayward's own CA and server certificate (in a store
    /// of the test's own), TLS 1.3, and a client that trusts only that CA.
    #[test]
    fn serves_with_its_own_certificate() {
        use crate::os::cert::testing::TestStore;
        let store = TestStore::new("tls");
        let now = crate::os::now_ms() / 1000;
        let named: std::net::IpAddr = "192.168.1.20".parse().unwrap();
        let certificate = crate::web::cert::get_or_create(&store.0, &[named], now).unwrap();
        let cred = ServerCred::new(certificate.stored()).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(std::time::Duration::from_millis(100))).unwrap();
            let until = Instant::now() + std::time::Duration::from_secs(10);
            let mut tls = ServerStream::accept(socket, &cred, until, || true).unwrap();
            let mut got = [0u8; 5];
            let deadline = Instant::now() + std::time::Duration::from_secs(10);
            let mut read = 0;
            while read < got.len() && Instant::now() < deadline {
                match tls.read(&mut got[read..]) {
                    Ok(n) => read += n,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(e) => panic!("{e}"),
                }
            }
            tls.write_all(b"hello back").unwrap();
            tls.close();
            got
        });
        let ca = openssl::x509::X509::from_der(certificate.ca_der()).unwrap();
        let mut tls = connect_trusting(tcp(port), "192.168.1.20", &ca).unwrap();
        assert_eq!(tls.0.ssl().version_str(), "TLSv1.3");
        tls.write_all(b"hello").unwrap();
        let mut back = Vec::new();
        let _ = tls.read_to_end(&mut back);
        assert_eq!(back, b"hello back");
        assert_eq!(&server.join().unwrap(), b"hello");
    }
}
