//! A minimal HTTPS client: HTTP/1.1 over a TCP connection, TLS from `tls.rs` (the
//! system's OpenSSL). One request per connection (`Connection: close`). Like WinHTTP on
//! Windows it follows no redirect: a request and its login header reach the host they
//! were meant for and no other. A proxy the environment names is used (`proxy.rs`), as
//! WinHTTP uses the system's. A whole exchange (connecting, the proxy's tunnel, TLS's handshake,
//! the request, the answer) has a time limit of its own, besides each read's and write's
//! ([`Timed`]), so a server that sends its answer a byte at a time can't keep a thread for long,
//! over TLS neither; only looking up the host's name has the system's. What came is read once,
//! not again with each part that comes. Unlike WinHTTP, no certificate's revocation is checked
//! (OpenSSL doesn't ask the authorities' lists by itself).

use super::{proxy, tls};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

pub use crate::os::Response;

/// Responses larger than this are cut off; the usage API returns a few hundred bytes.
const MAX_BODY: usize = 1 << 20;
/// The longest response head (status line and headers) taken.
const MAX_HEAD: usize = 64 * 1024;
/// How long connecting, and then each read and write, may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IO_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a whole exchange may take: connecting, the request and its answer.
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(60);

/// The proxy for a request to `host` (`secure`: HTTPS), as the environment names one.
fn proxy_for(secure: bool, host: &str) -> Result<Option<proxy::Proxy>, String> {
    proxy::for_target(secure, host, &|name| std::env::var(name).ok()).map_err(net_err)
}

/// `GET https://{host}{path}` with the given extra request headers.
pub fn get(host: &str, path: &str, headers: &[(&str, &str)]) -> Result<Response, String> {
    let via = proxy_for(true, host)?;
    request("GET", (host, 443, true), path, headers, &[], (&|| Ok(tls::client()?.build()), via.as_ref()))
}

/// `POST https://{host}:{port}{path}` with a body; `http://` when `secure` is false (only
/// a push address the user chose, on their own network).
pub fn post(
    (host, port, secure): (&str, u16, bool),
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Result<Response, String> {
    let via = proxy_for(secure, host)?;
    request("POST", (host, port, secure), path, headers, body, (&|| Ok(tls::client()?.build()), via.as_ref()))
}

fn net_err(e: impl std::fmt::Display) -> String {
    format!("Network error: {e}")
}

/// Whether `text` may go into a request's head: no line breaks or other control
/// characters, which would end a header and start another.
fn plain(text: &str) -> bool {
    !text.chars().any(char::is_control)
}

/// How a request goes: over TLS by the connector the function makes (the client's settings:
/// `tls::client`), and through a proxy or not.
type Route<'a> = (&'a dyn Fn() -> io::Result<openssl::ssl::SslConnector>, Option<&'a proxy::Proxy>);

/// A request, the way `route` says.
fn request(
    method: &str,
    (host, port, secure): (&str, u16, bool),
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    (tls, via): Route<'_>,
) -> Result<Response, String> {
    let until = Instant::now() + EXCHANGE_TIMEOUT;
    let fields = headers.iter().flat_map(|(k, v)| [*k, *v]);
    if host.is_empty() || !path.starts_with('/') || ![host, path].into_iter().chain(fields).all(plain) {
        return Err(net_err("not a request that can be sent"));
    }
    let default_port = if secure { 443 } else { 80 };
    let host_header = match (host.contains(':'), port == default_port) {
        (true, true) => format!("[{host}]"),
        (true, false) => format!("[{host}]:{port}"),
        (false, true) => host.to_string(),
        (false, false) => format!("{host}:{port}"),
    };
    // Plain HTTP through a proxy is sent to it whole, the host's address as its target (HTTPS goes
    // through a tunnel, which the proxy doesn't read).
    let (target, login) = match via {
        Some(p) if !secure => (format!("http://{host_header}{path}"), p.login_header()),
        _ => (path.to_string(), String::new()),
    };
    let mut head = format!(
        "{method} {target} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: trayward/0.1\r\nConnection: close\r\n\
         {login}Content-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        head += &format!("{k}: {v}\r\n");
    }
    head += "\r\n";
    let mut message = head.into_bytes();
    message.extend_from_slice(body);

    let tcp = match via {
        Some(p) if secure => proxy::tunnel(p, host, port, until).map_err(net_err)?,
        Some(p) => connect(&p.host, p.port, until).map_err(|e| net_err(proxy::failed(p, e)))?,
        None => connect(host, port, until).map_err(net_err)?,
    };
    if secure {
        let mut stream = tls::handshake(&tls().map_err(net_err)?, tcp, host).map_err(net_err)?;
        exchange(&mut stream, &message, until)
    } else {
        let mut tcp = tcp;
        exchange(&mut tcp, &message, until)
    }
}

/// A connection whose reads and writes wait [`IO_TIMEOUT`] at most, and from `until` on not at
/// all: they say `WouldBlock`. That holds in the middle of a TLS record too, where OpenSSL reads on
/// by itself while bytes come: a server that sent one now and then would keep it reading for hours.
#[derive(Debug)]
pub(super) struct Timed {
    tcp: TcpStream,
    until: Instant,
}

impl Timed {
    /// How long the next read or write may wait.
    fn wait(&self) -> io::Result<Duration> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(io::ErrorKind::WouldBlock.into()) } else { Ok(left.min(IO_TIMEOUT)) }
    }
}

impl Read for Timed {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.tcp.set_read_timeout(Some(self.wait()?))?;
        self.tcp.read(out)
    }
}

impl Write for Timed {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.tcp.set_write_timeout(Some(self.wait()?))?;
        self.tcp.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

/// Whether `e` is a time limit's: a socket's, or [`Timed`]'s.
fn timed_out(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock)
}

/// A connection to `host` at `port`: each of its addresses in turn, each for up to
/// [`CONNECT_TIMEOUT`], all of it until `until`.
pub(super) fn connect(host: &str, port: u16, until: Instant) -> io::Result<Timed> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no address for the host");
    for addr in (host, port).to_socket_addrs()? {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match TcpStream::connect_timeout(&addr, left.min(CONNECT_TIMEOUT)) {
            Ok(tcp) => return Ok(Timed { tcp, until }),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Sends the request and reads the response, until it's whole or the server closes, before
/// `until`.
fn exchange(stream: &mut (impl Read + Write), message: &[u8], until: Instant) -> Result<Response, String> {
    let sent = stream.write_all(message).and_then(|()| stream.flush());
    sent.map_err(|e| if timed_out(&e) { net_err("the request couldn't be sent in time") } else { net_err(e) })?;
    let mut answer = Answer::default();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        if Instant::now() >= until {
            return Err(net_err("no answer in time"));
        }
        let closed = match stream.read(&mut chunk) {
            Ok(0) => true,
            Ok(n) => {
                answer.got.extend_from_slice(chunk.get(..n).unwrap_or_default());
                false
            }
            Err(e) if timed_out(&e) => return Err(net_err("no answer in time")),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // Most often a TLS server that closes without saying so first. A body whose
            // length is known must still be whole (`parse`), so a dropped connection is
            // an error, as with WinHTTP.
            Err(_) => true,
        };
        let end = if answer.got.len() >= MAX_HEAD + MAX_BODY {
            End::Full
        } else if closed {
            End::Closed
        } else {
            End::Open
        };
        if let Some(response) = answer.step(end)? {
            return Ok(response);
        }
    }
}

/// How far reading a response got, for [`parse`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum End {
    /// More may come.
    Open,
    /// The server closed: what came is all there is.
    Closed,
    /// As much came as is taken: the rest is cut off.
    Full,
}

/// The response in `got`, once it's whole; `None` while more is to come. A connection
/// that ends before a body whose length is known is whole is an error; a body without
/// one ends with the connection. (All of it at once: for the tests and the fuzzer; a connection
/// reads it as it comes, `Answer`.)
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) fn parse(got: &[u8], end: End) -> Result<Option<Response>, String> {
    Answer { got: got.to_vec(), ..Answer::default() }.step(end)
}

/// How a body ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    /// It has none (204, 304).
    None,
    /// After this many bytes.
    Length(usize),
    /// In chunks, the last one empty.
    Chunked,
    /// When the server closes.
    Closed,
}

/// A response's head, once it came: its status, `Retry-After`, how its body ends and where it
/// starts.
#[derive(Clone, Copy, Debug)]
struct Head {
    status: u32,
    retry_after: Option<u32>,
    framing: Framing,
    body_at: usize,
}

/// A response as it comes in: what came (`got`), and how far it was read, so each part that
/// comes is read once (a server sending a byte at a time costs no more than one sending it all).
#[derive(Default)]
struct Answer {
    got: Vec<u8>,
    /// Where the head being looked for starts (after interim answers), and how far its end was
    /// looked for.
    head_from: usize,
    scanned: usize,
    head: Option<Head>,
    chunks: Chunks,
}

impl Answer {
    /// The response, once it's whole given `end`; `None` while more is to come.
    fn step(&mut self, end: End) -> Result<Option<Response>, String> {
        let head = match self.head {
            Some(head) => head,
            None => match self.read_head(end)? {
                Some(head) => head,
                None => return Ok(None),
            },
        };
        // What came of a body that isn't whole yet: more to wait for, cut off, or too little.
        // (Copied only when it's given back, not for each part that comes.)
        let partial = |body: &dyn Fn() -> Vec<u8>| match end {
            End::Open => Ok(None),
            End::Full => Ok(Some(body())),
            End::Closed => Err(net_err("the connection ended before the whole answer came")),
        };
        let rest = self.got.get(head.body_at..).unwrap_or_default();
        let body = match head.framing {
            Framing::None => Some(Vec::new()),
            Framing::Chunked => {
                self.chunks.read(&self.got);
                let body = || self.chunks.body(&self.got);
                if self.chunks.done { Some(body()) } else { partial(&body)? }
            }
            Framing::Length(length) => match rest.get(..length) {
                Some(body) => Some(body.to_vec()),
                None => partial(&|| rest.to_vec())?,
            },
            Framing::Closed => (end != End::Open).then(|| rest.to_vec()),
        };
        Ok(body.map(|mut body| {
            body.truncate(MAX_BODY);
            Response { status: head.status, body, retry_after: head.retry_after }
        }))
    }

    /// Looks for the head's end where it wasn't looked for yet; reads it once it came, passing
    /// over interim answers (100 Continue: a loop, as a server may send any number of them).
    fn read_head(&mut self, end: End) -> Result<Option<Head>, String> {
        loop {
            // The end may have begun in what was looked at last time: three bytes back.
            let from = self.scanned.saturating_sub(3).max(self.head_from);
            let found = self.got.get(from..).and_then(|g| g.windows(4).position(|w| w == b"\r\n\r\n"));
            let Some(at) = found.map(|p| from + p) else {
                self.scanned = self.got.len();
                if end != End::Open || self.got.len() - self.head_from > MAX_HEAD {
                    return Err(net_err("the server's answer isn't HTTP"));
                }
                return Ok(None);
            };
            let head = String::from_utf8_lossy(self.got.get(self.head_from..at).unwrap_or_default()).into_owned();
            let body_at = at + 4;
            let status = head
                .split("\r\n")
                .next()
                .unwrap_or_default()
                .strip_prefix("HTTP/1.")
                .and_then(|s| s.get(2..))
                .and_then(|s| s.split(' ').next())
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|s| (100..1000).contains(s))
                .ok_or_else(|| net_err("the server's answer isn't HTTP"))?;
            if status < 200 {
                self.head_from = body_at;
                self.scanned = body_at;
                continue;
            }
            let header = |name: &str| {
                head.split("\r\n").skip(1).find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
                })
            };
            let chunked = header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
            let framing = if status == 204 || status == 304 {
                Framing::None
            } else if chunked {
                Framing::Chunked
            } else if let Some(length) = header("content-length").and_then(|v| v.parse::<usize>().ok()) {
                Framing::Length(length)
            } else {
                Framing::Closed
            };
            let retry_after = header("retry-after").and_then(|v| v.parse::<u32>().ok());
            let read = Head { status, retry_after, framing, body_at };
            self.head = Some(read);
            self.chunks = Chunks { at: body_at, ..Chunks::default() };
            return Ok(Some(read));
        }
    }
}

/// The longest line a chunk's size may take (its hex digits and any `;extensions`).
const MAX_CHUNK_LINE: usize = 4096;

/// A chunked body read as it comes: the chunks read whole so far, and where the next starts.
#[derive(Default)]
struct Chunks {
    /// Where the next chunk's size line starts in the response.
    at: usize,
    body: Vec<u8>,
    /// The last chunk (size 0) came, or the body is as long as is taken.
    done: bool,
    /// What came can't be read as chunks: no more is read of it.
    broken: bool,
}

impl Chunks {
    /// Reads the chunks that came whole since the last time (each chunk is its size in hex,
    /// perhaps with `;extensions`, a line break, its data and a line break).
    fn read(&mut self, got: &[u8]) {
        while !self.done && !self.broken {
            let rest = got.get(self.at..).unwrap_or_default();
            let Some(line_end) = rest.windows(2).take(MAX_CHUNK_LINE).position(|w| w == b"\r\n") else {
                self.broken = rest.len() > MAX_CHUNK_LINE;
                return;
            };
            let line = String::from_utf8_lossy(rest.get(..line_end).unwrap_or_default());
            let size = line.split(';').next().unwrap_or_default().trim();
            let Ok(size) = usize::from_str_radix(size, 16) else {
                self.broken = true;
                return;
            };
            if size == 0 {
                self.done = true;
                return;
            }
            let data_start = line_end + 2;
            let Some(data) = data_start.checked_add(size).and_then(|end| rest.get(data_start..end)) else { return };
            self.body.extend_from_slice(data);
            if self.body.len() > MAX_BODY {
                self.done = true;
                return;
            }
            self.at += data_start + size + 2;
        }
    }

    /// The body so far (whole once [`Chunks::done`]): the chunks read whole, then what came of the
    /// one cut off (once more can't come, what came is all there is).
    fn body(&self, got: &[u8]) -> Vec<u8> {
        let mut body = self.body.clone();
        if !self.done && !self.broken {
            let rest = got.get(self.at..).unwrap_or_default();
            if let Some(line_end) = rest.windows(2).position(|w| w == b"\r\n") {
                body.extend_from_slice(rest.get(line_end + 2..).unwrap_or_default());
            }
        }
        body
    }
}

/// A chunked body's data, and whether its last chunk came (all of `rest` at once).
#[cfg(test)]
fn dechunk(rest: &[u8]) -> (Vec<u8>, bool) {
    let mut chunks = Chunks::default();
    chunks.read(rest);
    (chunks.body(rest), chunks.done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A server on 127.0.0.1 that answers one request with `answer` and gives back
    /// what it received. `read` says whether it waits for the whole request first.
    fn serve(answer: &'static str, read: bool) -> (u16, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            if read {
                loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    got.extend_from_slice(buf.get(..n).unwrap_or_default());
                    let text = String::from_utf8_lossy(&got).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        if n == 0 {
                            break;
                        }
                        continue;
                    };
                    let length = head
                        .lines()
                        .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")))
                        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if n == 0 || body.len() >= length {
                        break;
                    }
                }
            }
            s.write_all(answer.as_bytes()).unwrap();
            String::from_utf8_lossy(&got).into_owned()
        });
        (port, server)
    }

    /// The client's own TLS settings.
    fn plain_tls() -> io::Result<openssl::ssl::SslConnector> {
        Ok(tls::client()?.build())
    }

    /// A push to 127.0.0.1, straight there: no proxy the test's environment may name.
    fn post_to(port: u16, secure: bool) -> Result<Response, String> {
        let headers = [("X-Test", "yes"), ("Content-Type", "text/plain")];
        request("POST", ("127.0.0.1", port, secure), "/push?to=me", &headers, b"hello", (&plain_tls, None))
    }

    #[test]
    fn sends_the_request_and_reads_the_answer() {
        let (port, server) = serve("HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nthanks!", true);
        let r = post_to(port, false).unwrap();
        assert_eq!((r.status, r.body.as_slice(), r.retry_after), (200, &b"thanks!"[..], None));
        let got = server.join().unwrap();
        assert!(got.starts_with("POST /push?to=me HTTP/1.1\r\n"), "{got}");
        assert!(got.contains(&format!("Host: 127.0.0.1:{port}\r\n")), "{got}");
        assert!(got.contains("X-Test: yes\r\n") && got.contains("Content-Length: 5\r\n"), "{got}");
        assert!(got.ends_with("\r\n\r\nhello"), "{got}");
    }

    #[test]
    fn reads_how_long_to_wait() {
        let (port, server) =
            serve("HTTP/1.1 429 Too Many Requests\r\nRetry-After: 30\r\nContent-Length: 0\r\n\r\n", true);
        let r = post_to(port, false).unwrap();
        assert_eq!((r.status, r.retry_after), (429, Some(30)));
        server.join().unwrap();
        // A date instead of seconds: none.
        let date = "HTTP/1.1 503 Busy\r\nRetry-After: Wed, 21 Oct 2026 07:28:00 GMT\r\nContent-Length: 0\r\n\r\n";
        let (port, server) = serve(date, true);
        let r = post_to(port, false).unwrap();
        assert_eq!((r.status, r.retry_after), (503, None));
        server.join().unwrap();
    }

    /// The request and its headers go to the host they were meant for and nowhere else.
    #[test]
    fn follows_no_redirect() {
        let (port, server) =
            serve("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/elsewhere\r\nContent-Length: 0\r\n\r\n", true);
        assert_eq!(post_to(port, false).unwrap().status, 302);
        server.join().unwrap();
    }

    #[test]
    fn says_why_it_failed() {
        // Nobody listens there.
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert!(post_to(port, false).err().is_some_and(|e| e.starts_with("Network error")));
        // HTTPS to a server that only speaks plain HTTP.
        let (port, server) = serve("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", false);
        assert!(post_to(port, true).err().is_some_and(|e| e.starts_with("Network error")));
        server.join().unwrap();
        // Not HTTP at all.
        let (port, server) = serve("SSH-2.0-something\r\n", true);
        assert!(post_to(port, false).err().is_some_and(|e| e.contains("isn't HTTP")));
        server.join().unwrap();
    }

    /// A line break in a header would start a header of its own: nothing is sent.
    #[test]
    fn sends_nothing_that_would_split_a_header() {
        let bad = [("X-Test", "yes\r\nX-Other: no")];
        assert!(post(("127.0.0.1", 9, false), "/", &bad, b"").is_err());
        assert!(post(("127.0.0.1\r\nX: y", 9, false), "/", &[], b"").is_err());
        assert!(post(("127.0.0.1", 9, false), "no-slash", &[], b"").is_err());
        assert!(get("", "/", &[]).is_err());
    }

    #[test]
    fn reads_an_answer_over_tls() {
        let (ca, port, server) = tls::testing::serve(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
        let trusting = || Ok(tls::testing::trusting(&ca));
        let r = request("GET", ("localhost", port, true), "/api/oauth/usage", &[], &[], (&trusting, None)).unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &b"{}"[..]));
        let got = String::from_utf8(server.join().unwrap()).unwrap();
        assert!(got.starts_with("GET /api/oauth/usage HTTP/1.1\r\n"), "{got}");
        // Without trusting its CA: refused.
        let (_, port, server) = tls::testing::serve(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        let plain = || Ok(tls::client()?.build());
        assert!(request("GET", ("localhost", port, true), "/", &[], &[], (&plain, None)).is_err());
        server.join().unwrap();
    }

    #[test]
    fn reads_every_way_a_body_can_end() {
        let done = |text: &[u8]| parse(text, End::Open).unwrap().map(|r| (r.status, r.body));
        // Its length said.
        assert_eq!(done(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nhey"), Some((200, b"hey".to_vec())));
        assert_eq!(done(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nhe"), None);
        // In chunks, with an extension and trailers.
        let chunked =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3;x=y\r\nhey\r\n4\r\n you\r\n0\r\nX: 1\r\n\r\n";
        assert_eq!(done(chunked), Some((200, b"hey you".to_vec())));
        assert_eq!(done(chunked.get(..60).unwrap()), None);
        // Until the server closes.
        assert_eq!(done(b"HTTP/1.0 200 OK\r\n\r\nall of it"), None);
        let closed = parse(b"HTTP/1.0 200 OK\r\n\r\nall of it", End::Closed).unwrap().unwrap();
        assert_eq!(closed.body, b"all of it");
        // Cut off: by the connection, an error; by the limit, what came.
        let short = b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nall of";
        assert!(parse(short, End::Closed).is_err());
        assert_eq!(parse(short, End::Full).unwrap().unwrap().body, b"all of");
        let unfinished = chunked.get(..60).unwrap();
        assert!(parse(unfinished, End::Closed).is_err());
        let cut = parse(unfinished, End::Full).unwrap().unwrap().body;
        assert!(!cut.is_empty() && b"hey you".starts_with(&cut), "{cut:?}");
        // None at all.
        assert_eq!(done(b"HTTP/1.1 204 No Content\r\n\r\n"), Some((204, Vec::new())));
        // An interim answer first.
        assert_eq!(
            done(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n"),
            Some((201, vec![]))
        );
        // Any number of them, without the stack growing.
        let mut many = b"HTTP/1.1 100 Continue\r\n\r\n".repeat(100_000);
        many.extend_from_slice(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        assert_eq!(done(&many), Some((200, b"ok".to_vec())));
        // Not yet a head; a head that isn't HTTP.
        assert_eq!(done(b"HTTP/1.1 200 OK\r\n"), None);
        assert!(parse(b"HTTP/1.1 200 OK\r\n", End::Closed).is_err());
        assert!(parse(b"HTTP/2 200\r\n\r\n", End::Open).is_err());
        assert!(parse(b"HTTP/1.1 abc OK\r\n\r\n", End::Open).is_err());
    }

    /// A server sending its answer in the smallest parts reads as one sending it at once, each
    /// part read once.
    #[test]
    fn reads_an_answer_that_comes_a_byte_at_a_time() {
        let answers: [&[u8]; 4] = [
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 5\r\nRetry-After: 9\r\n\r\nhello",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3;x\r\nhey\r\n4\r\n you\r\n0\r\n\r\n",
            b"HTTP/1.1 204 No Content\r\n\r\n",
            b"HTTP/1.0 200 OK\r\n\r\nuntil it closes",
        ];
        for whole in answers {
            let mut answer = Answer::default();
            let mut done = None;
            for (i, byte) in whole.iter().enumerate() {
                answer.got.push(*byte);
                let end = if i + 1 == whole.len() { End::Closed } else { End::Open };
                if let Some(r) = answer.step(end).unwrap() {
                    done = Some(r);
                    break;
                }
            }
            let at_once = parse(whole, End::Closed).unwrap().unwrap();
            let done = done.unwrap();
            assert_eq!(
                (done.status, &done.body, done.retry_after),
                (at_once.status, &at_once.body, at_once.retry_after)
            );
        }
        // A size line that never ends: not read without end.
        let mut endless = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        endless.extend(std::iter::repeat_n(b'1', 2 * MAX_CHUNK_LINE));
        assert!(parse(&endless, End::Closed).is_err());
        assert_eq!(parse(&endless, End::Full).unwrap().unwrap().body, b"");
    }

    /// A server that answers a byte at a time, slowly: the exchange ends at its time limit,
    /// whatever each read does.
    #[test]
    fn gives_up_on_an_answer_that_takes_too_long() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            for byte in b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n".iter().cycle().take(40) {
                if s.write_all(&[*byte]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let started = Instant::now();
        let until = started + Duration::from_millis(300);
        let mut tcp = connect("127.0.0.1", port, until).unwrap();
        let r = exchange(&mut tcp, b"GET / HTTP/1.1\r\n\r\n", until);
        assert_eq!(r.err().as_deref(), Some("Network error: no answer in time"));
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        drop(tcp);
        server.join().unwrap();
    }

    /// The same over TLS, where the bytes are of one record: OpenSSL reads on by itself until it has
    /// it whole, and the exchange still ends at its time limit.
    #[test]
    fn gives_up_on_a_tls_record_that_takes_too_long() {
        let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        let (ca, port, server) = tls::testing::serve_slowly(answer, Some(Duration::from_millis(50)));
        let started = Instant::now();
        let until = started + Duration::from_millis(900);
        let tcp = connect("localhost", port, until).unwrap();
        let mut stream = tls::handshake(&tls::testing::trusting(&ca), tcp, "localhost").unwrap();
        let r = exchange(&mut stream, b"GET / HTTP/1.1\r\n\r\n", until);
        assert_eq!(r.err().as_deref(), Some("Network error: no answer in time"));
        assert!(started.elapsed() < Duration::from_millis(1500), "{:?}", started.elapsed());
        drop(stream);
        server.join().unwrap();
        // Past its end already: nothing is connected to.
        assert_eq!(connect("127.0.0.1", port, started).unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    /// A proxy nobody runs is named in the error, once.
    #[test]
    fn names_a_proxy_nobody_runs() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let via = proxy::parse(&format!("http://me:secret@127.0.0.1:{port}")).unwrap();
        for secure in [false, true] {
            let e = request("GET", ("a.example", 443, secure), "/", &[], &[], (&plain_tls, Some(&via))).err().unwrap();
            assert!(e.starts_with(&format!("Network error: the proxy 127.0.0.1:{port}: ")), "{e}");
            assert!(e.matches("Network error").count() == 1 && !e.contains("secret"), "{e}");
        }
    }

    /// Plain HTTP through a proxy: the request goes to it whole, the host's address its target,
    /// with the proxy's login; nothing goes to the host itself.
    #[test]
    fn sends_plain_http_through_a_proxy() {
        let (port, proxy) = serve("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok", true);
        let via = proxy::parse(&format!("http://me:pw@127.0.0.1:{port}")).unwrap();
        let r = request("POST", ("ntfy.home", 8080, false), "/topic", &[], b"hi", (&plain_tls, Some(&via))).unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &b"ok"[..]));
        let got = proxy.join().unwrap();
        assert!(got.starts_with("POST http://ntfy.home:8080/topic HTTP/1.1\r\n"), "{got}");
        assert!(got.contains("Host: ntfy.home:8080\r\n") && got.contains("Proxy-Authorization: Basic bWU6cHc=\r\n"));
    }

    /// HTTPS through a proxy: a tunnel to the host, TLS with the host itself (its certificate
    /// checked); the proxy sees the host's name and port, and no login of the request's.
    #[test]
    fn reads_an_answer_over_tls_through_a_proxy() {
        let (ca, port, server) = tls::testing::serve(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
        let (proxy_port, proxy) = proxy::testing::proxy_serving("200 Connection established");
        let via = proxy::parse(&format!("127.0.0.1:{proxy_port}")).unwrap();
        let trusting = || Ok(tls::testing::trusting(&ca));
        let login = [("Authorization", "Bearer secret")];
        let r = request("GET", ("localhost", port, true), "/api", &login, &[], (&trusting, Some(&via))).unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &b"{}"[..]));
        assert!(String::from_utf8(server.join().unwrap()).unwrap().contains("Authorization: Bearer secret"));
        let asked = proxy.join().unwrap();
        assert!(asked.starts_with(&format!("CONNECT localhost:{port} HTTP/1.1\r\n")), "{asked}");
        assert!(!asked.contains("secret"), "{asked}");
    }

    #[test]
    fn reads_chunks_cut_off_anywhere() {
        let whole = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(dechunk(whole), (b"hello world".to_vec(), true));
        for cut in 0..whole.len() {
            let (body, last) = dechunk(whole.get(..cut).unwrap());
            assert!(b"hello world".starts_with(&body), "{cut}");
            assert!(!last || cut >= 24, "{cut}");
        }
        assert_eq!(dechunk(b"zz\r\nhey"), (Vec::new(), false));
        assert_eq!(dechunk(b"ffffffffffffffff\r\nhey"), (b"hey".to_vec(), false));
    }
}
