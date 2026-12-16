//! TLS over a TCP connection: Windows' own SChannel through the `schannel` crate (the
//! one `native-tls` uses on Windows): TLS 1.2 or 1.3 as a client, 1.3 only as a server.
//!
//! - As a client, for `mqtts://`: the server's certificate is checked by Windows: its
//!   chain against the certificate store and its name against the host (the crate),
//!   and whether it was revoked, asking the certificate authority where it can be
//!   reached (`revoked`).
//! - As a server, for the web companion: with the server certificate of Trayward's own
//!   CA (`cert.rs`, `web::cert`); clients show no certificate of their own. SChannel
//!   sends only that certificate: it adds a chain only from the system's stores, and the
//!   CA is in Trayward's own (the phone has it installed, or warns). TLS 1.3 only: its
//!   cipher suites are all AEAD with forward secrecy, where 1.2 would take the system's
//!   default suites, CBC ones among them; the phones' browsers all speak it (Chrome on
//!   Android, Safari since iOS 12.2).

use schannel::RawPointer;
use schannel::schannel_cred::{Direction, Protocol, SchannelCred};
use schannel::tls_stream::{Builder, CertValidationResult, HandshakeError};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::Instant;
use windows::Win32::Foundation::CRYPT_E_REVOKED;
use windows::Win32::Security::Cryptography::{
    CERT_CHAIN_CONTEXT, CERT_CHAIN_PARA, CERT_CHAIN_REVOCATION_ACCUMULATIVE_TIMEOUT,
    CERT_CHAIN_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT, CERT_CONTEXT, CERT_TRUST_IS_REVOKED, CertFreeCertificateChain,
    CertGetCertificateChain, HCERTSTORE,
};

/// How long asking whether a certificate was revoked may take, in all (milliseconds).
const REVOCATION_WAIT_MS: u32 = 10_000;

/// A TLS connection. Reads and writes plain bytes; what goes over the wire is encrypted.
pub struct TlsStream(schannel::tls_stream::TlsStream<TcpStream>);

impl TlsStream {
    /// Makes the TLS handshake with `host` over `tcp` and checks its certificate.
    pub fn connect(tcp: TcpStream, host: &str) -> io::Result<TlsStream> {
        let cred = SchannelCred::builder()
            .enabled_protocols(&[Protocol::Tls12, Protocol::Tls13])
            .acquire(Direction::Outbound)?;
        let stream = Builder::new().domain(host).verify_callback(checked).connect(cred, tcp).map_err(|e| match e {
            HandshakeError::Failure(e) => e,
            // Only a socket that doesn't wait stops in the middle; this one waits, up to its time limit.
            HandshakeError::Interrupted(_) => io::ErrorKind::TimedOut.into(),
        })?;
        Ok(TlsStream(stream))
    }
}

/// The server's side of a TLS connection. Its reads wait at most the socket's read time
/// limit, then say `WouldBlock` (what was read so far is kept): the caller looks at
/// the time and whether to stop, and reads on. (On Windows, a socket shut down from
/// another thread doesn't wake a read waiting on it: the reading thread has to look.)
/// Past its deadline ([`ServerStream::set_deadline`]) a read says `WouldBlock` at once.
pub struct ServerStream(schannel::tls_stream::TlsStream<Polled>);

/// A TCP stream whose reads that run out of time say `WouldBlock`, and from its deadline
/// on read nothing more. The deadline holds also in the middle of a TLS record, where
/// SChannel reads on by itself while bytes come: a client that sends one now and then
/// would otherwise keep it reading.
struct Polled {
    tcp: TcpStream,
    until: Option<Instant>,
}

impl Read for Polled {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.until.is_some_and(|until| Instant::now() >= until) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.tcp.read(out).map_err(|e| match e.kind() {
            io::ErrorKind::TimedOut => io::ErrorKind::WouldBlock.into(),
            _ => e,
        })
    }
}

impl Write for Polled {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.tcp.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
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
        let mut made = Builder::new().accept(cred.0.clone(), Polled { tcp, until: Some(until) });
        loop {
            match made {
                Ok(stream) => return Ok(ServerStream(stream)),
                Err(HandshakeError::Failure(e)) => return Err(e),
                Err(HandshakeError::Interrupted(_)) if Instant::now() >= until || !go_on() => {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                Err(HandshakeError::Interrupted(mid)) => made = mid.handshake(),
            }
        }
    }

    /// From `until` on, reads get nothing more: they say `WouldBlock` at once.
    pub fn set_deadline(&mut self, until: Instant) {
        self.0.get_mut().until = Some(until);
    }

    /// Ends the connection the TLS way (a close notification), before it closes.
    pub fn close(&mut self) {
        let _ = self.0.shutdown();
    }
}

impl Read for ServerStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
    }
}

impl Write for ServerStream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// A server's credentials: its certificate and key, for [`ServerStream::accept`].
#[derive(Clone)]
pub struct ServerCred(SchannelCred);

impl ServerCred {
    pub fn new(cert: &super::cert::Stored) -> io::Result<ServerCred> {
        // TLS 1.3 only. (The crate asks for it through `SCH_CREDENTIALS`, which leaves out
        // every protocol not named here.)
        let cred = SchannelCred::builder()
            .enabled_protocols(&[Protocol::Tls13])
            .cert(cert.context().clone())
            .acquire(Direction::Inbound)?;
        Ok(ServerCred(cred))
    }
}

/// What Windows found about the server's certificate, and whether it was revoked.
fn checked(found: CertValidationResult) -> io::Result<()> {
    found.result()?;
    let leaf = found.chain().and_then(|chain| chain.get(0));
    // SAFETY: the certificate stays valid while `leaf` holds it.
    match leaf.map(|cert| unsafe { cert.as_ptr() } as *const CERT_CONTEXT) {
        Some(cert) if revoked(cert) => Err(io::Error::from_raw_os_error(CRYPT_E_REVOKED.0)),
        _ => Ok(()),
    }
}

/// Whether the certificate `cert` (with its chain, but not the root) was revoked. The
/// crate only looks at what Windows already knows; this asks the certificate
/// authority. Where that can't be found out (offline, a broker's own certificate
/// authority without lists), it wasn't.
fn revoked(cert: *const CERT_CONTEXT) -> bool {
    let para = CERT_CHAIN_PARA {
        cbSize: std::mem::size_of::<CERT_CHAIN_PARA>() as u32,
        dwUrlRetrievalTimeout: REVOCATION_WAIT_MS,
        ..Default::default()
    };
    let mut chain: *mut CERT_CHAIN_CONTEXT = std::ptr::null_mut();
    // SAFETY: `cert` is a valid certificate; the chain made is read once and freed.
    unsafe {
        // The certificates the server sent with it, for the chain.
        let sent = (*cert).hCertStore;
        let built = CertGetCertificateChain(
            None,
            cert,
            None,
            (!sent.is_invalid()).then_some(HCERTSTORE(sent.0)),
            &para,
            CERT_CHAIN_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT | CERT_CHAIN_REVOCATION_ACCUMULATIVE_TIMEOUT,
            None,
            &mut chain,
        );
        // (None if no chain was made.)
        let Some(made) = chain.as_ref().filter(|_| built.is_ok()) else { return false };
        let status = made.TrustStatus.dwErrorStatus;
        CertFreeCertificateChain(chain);
        status & CERT_TRUST_IS_REVOKED != 0
    }
}

impl Read for TlsStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
    }
}

impl Write for TlsStream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use windows::Win32::Security::Cryptography::{
        CRYPT_STRING_BASE64HEADER, CertCreateCertificateContext, CertFreeCertificateContext, CryptStringToBinaryA,
        X509_ASN_ENCODING,
    };

    /// A server on 127.0.0.1 that sends `answer` to the first connection, then hangs up.
    fn serve(answer: &'static [u8]) -> (TcpStream, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let _ = s.write_all(answer);
        });
        let tcp = TcpStream::connect(addr).unwrap();
        tcp.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        (tcp, server)
    }

    /// A server that hangs up, or answers in plain text instead of TLS: no connection.
    #[test]
    fn refuses_anything_but_tls() {
        let (tcp, server) = serve(b"");
        server.join().unwrap();
        assert!(TlsStream::connect(tcp, "localhost").is_err());
        let (tcp, server) = serve(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        let refused = TlsStream::connect(tcp, "localhost");
        server.join().unwrap();
        assert!(refused.is_err());
    }

    /// A self-signed certificate made for this test (its key thrown away): no revocation
    /// lists, and valid until 2126.
    const SELF_SIGNED: &str = "-----BEGIN CERTIFICATE-----
MIIBhjCCAS2gAwIBAgIUPgEW8Bj3VsyIQ1jk3eyEM6ZQX9kwCgYIKoZIzj0EAwIw
GDEWMBQGA1UEAwwNVHJheXdhcmQgdGVzdDAgFw0yNjExMzAwOTI1MDRaGA8yMTI2
MTEwNjA5MjUwNFowGDEWMBQGA1UEAwwNVHJheXdhcmQgdGVzdDBZMBMGByqGSM49
AgEGCCqGSM49AwEHA0IABKfFtM/Sce0Hn/PolPYn+604GqXFFdeOmeysniWdfI5I
OiUhnUyhOUzG57gYlKoY7q6cp4GuZ0URft+Tl2wjQ3WjUzBRMB0GA1UdDgQWBBTH
8et8vIoblzEZ1fIVufBUo5P2LjAfBgNVHSMEGDAWgBTH8et8vIoblzEZ1fIVufBU
o5P2LjAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49BAMCA0cAMEQCIG99ZBJonF7S
QTl/YsYka5vJa4qaoT86rZUK6ZW/aYeWAiBkjJBmEOnW42UptLFhQC4IMJO5kHfm
/Ln7Mil1rwT/hg==
-----END CERTIFICATE-----";

    /// A certificate whose revocation can't be checked (self-signed, without lists): not
    /// revoked. (Not one of Windows' own: the ones it distrusts count as revoked.)
    #[test]
    fn a_certificate_without_lists_is_not_revoked() {
        let mut der = vec![0u8; 1024];
        let mut len = der.len() as u32;
        // SAFETY: the buffer's length is passed with it; the certificate is freed below.
        unsafe {
            CryptStringToBinaryA(
                SELF_SIGNED.as_bytes(),
                CRYPT_STRING_BASE64HEADER,
                Some(der.as_mut_ptr()),
                &mut len,
                None,
                None,
            )
            .unwrap();
            der.truncate(len as usize);
            let cert = CertCreateCertificateContext(X509_ASN_ENCODING, &der);
            assert!(!cert.is_null());
            assert!(!revoked(cert));
            let _ = CertFreeCertificateContext(Some(cert));
        }
    }

    /// A real TLS connection, to the host the update check talks to anyway: the
    /// handshake (TLS 1.3 there, with session tickets after it), the certificate
    /// check, and a request and its answer.
    #[test]
    #[ignore = "needs the network"]
    fn talks_tls() {
        let tcp = TcpStream::connect(("api.github.com", 443)).unwrap();
        tcp.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        let mut tls = TlsStream::connect(tcp, "api.github.com").unwrap();
        tls.write_all(
            b"GET /zen HTTP/1.1\r\nHost: api.github.com\r\nUser-Agent: trayward-test\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
        let mut answer = Vec::new();
        let _ = tls.read_to_end(&mut answer);
        let text = String::from_utf8_lossy(&answer);
        assert!(text.starts_with("HTTP/1.1 200"), "{}", text.chars().take(200).collect::<String>());
        // A name that doesn't match the certificate is refused.
        let tcp = TcpStream::connect(("api.github.com", 443)).unwrap();
        assert!(TlsStream::connect(tcp, "not-github.example").is_err());
        // A revoked certificate is refused.
        let tcp = TcpStream::connect(("revoked.badssl.com", 443)).unwrap();
        tcp.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        let refused = TlsStream::connect(tcp, "revoked.badssl.com").err().map(|e| e.raw_os_error());
        assert_eq!(refused, Some(Some(CRYPT_E_REVOKED.0)));
    }
}
