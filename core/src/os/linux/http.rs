//! A minimal HTTPS client: HTTP/1.1 over a TCP connection, TLS from `tls.rs` (the
//! system's OpenSSL). One request per connection (`Connection: close`). Like WinHTTP on
//! Windows it follows no redirect: a request and its login header reach the host they
//! were meant for and no other. Unlike there, no proxy is used.

use super::tls;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub use crate::os::Response;

/// Responses larger than this are cut off; the usage API returns a few hundred bytes.
const MAX_BODY: usize = 1 << 20;
/// The longest response head (status line and headers) taken.
const MAX_HEAD: usize = 64 * 1024;
/// How long connecting, and then each read and write, may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IO_TIMEOUT: Duration = Duration::from_secs(15);

/// `GET https://{host}{path}` with the given extra request headers.
pub fn get(host: &str, path: &str, headers: &[(&str, &str)]) -> Result<Response, String> {
    request("GET", (host, 443, true), path, headers, &[], &|| Ok(tls::client()?.build()))
}

/// `POST https://{host}:{port}{path}` with a body; `http://` when `secure` is false (only
/// a push address the user chose, on their own network).
pub fn post(
    (host, port, secure): (&str, u16, bool),
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Result<Response, String> {
    request("POST", (host, port, secure), path, headers, body, &|| Ok(tls::client()?.build()))
}

fn net_err(e: impl std::fmt::Display) -> String {
    format!("Network error: {e}")
}

/// Whether `text` may go into a request's head: no line breaks or other control
/// characters, which would end a header and start another.
fn plain(text: &str) -> bool {
    !text.chars().any(char::is_control)
}

/// A request; over TLS by the connector `tls` makes (the client's settings: `tls::client`).
fn request(
    method: &str,
    (host, port, secure): (&str, u16, bool),
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    tls: &dyn Fn() -> io::Result<openssl::ssl::SslConnector>,
) -> Result<Response, String> {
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
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: trayward/0.1\r\nConnection: close\r\n\
         Content-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        head += &format!("{k}: {v}\r\n");
    }
    head += "\r\n";
    let mut message = head.into_bytes();
    message.extend_from_slice(body);

    let tcp = connect(host, port)?;
    if secure {
        let mut stream = tls::connect_with(&tls().map_err(net_err)?, tcp, host).map_err(net_err)?;
        exchange(&mut stream, &message)
    } else {
        exchange(&mut &tcp, &message)
    }
}

/// A connection to `host` at `port`: each of its addresses in turn, each for up to
/// [`CONNECT_TIMEOUT`].
fn connect(host: &str, port: u16) -> Result<TcpStream, String> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no address for the host");
    for addr in (host, port).to_socket_addrs().map_err(net_err)? {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(tcp) => {
                tcp.set_read_timeout(Some(IO_TIMEOUT)).map_err(net_err)?;
                tcp.set_write_timeout(Some(IO_TIMEOUT)).map_err(net_err)?;
                return Ok(tcp);
            }
            Err(e) => last = e,
        }
    }
    Err(net_err(last))
}

/// Sends the request and reads the response, until it's whole or the server closes.
fn exchange(stream: &mut (impl Read + Write), message: &[u8]) -> Result<Response, String> {
    stream.write_all(message).and_then(|()| stream.flush()).map_err(net_err)?;
    let mut got = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        let closed = match stream.read(&mut chunk) {
            Ok(0) => true,
            Ok(n) => {
                got.extend_from_slice(chunk.get(..n).unwrap_or_default());
                false
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {
                return Err(net_err("no answer in time"));
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // Most often a TLS server that closes without saying so first. A body whose
            // length is known must still be whole (`parse`), so a dropped connection is
            // an error, as with WinHTTP.
            Err(_) => true,
        };
        let end = if got.len() >= MAX_HEAD + MAX_BODY {
            End::Full
        } else if closed {
            End::Closed
        } else {
            End::Open
        };
        if let Some(response) = parse(&got, end)? {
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
/// one ends with the connection.
pub(crate) fn parse(mut got: &[u8], end: End) -> Result<Option<Response>, String> {
    // Interim answers (100 Continue) come before the real one: a loop, as a server may
    // send any number of them.
    let (status, head, rest) = loop {
        let Some(at) = got.windows(4).position(|w| w == b"\r\n\r\n") else {
            if end != End::Open || got.len() > MAX_HEAD {
                return Err(net_err("the server's answer isn't HTTP"));
            }
            return Ok(None);
        };
        let head = String::from_utf8_lossy(got.get(..at).unwrap_or_default());
        let rest = got.get(at + 4..).unwrap_or_default();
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
        if status >= 200 {
            break (status, head, rest);
        }
        got = rest;
    };
    // What came of a body that isn't whole yet: more to wait for, cut off, or too little.
    let partial = |body: Vec<u8>| match end {
        End::Open => Ok(None),
        End::Full => Ok(Some(body)),
        End::Closed => Err(net_err("the connection ended before the whole answer came")),
    };
    let header = |name: &str| {
        head.split("\r\n").skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
        })
    };
    let retry_after = header("retry-after").and_then(|v| v.parse::<u32>().ok());
    let chunked = header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let length = header("content-length").and_then(|v| v.parse::<usize>().ok());
    let body = if status == 204 || status == 304 {
        Some(Vec::new())
    } else if chunked {
        match dechunk(rest) {
            (body, true) => Some(body),
            (body, false) => partial(body)?,
        }
    } else if let Some(length) = length {
        match rest.get(..length) {
            Some(body) => Some(body.to_vec()),
            None => partial(rest.to_vec())?,
        }
    } else {
        (end != End::Open).then(|| rest.to_vec())
    };
    Ok(body.map(|mut body| {
        body.truncate(MAX_BODY);
        Response { status, body, retry_after }
    }))
}

/// A chunked body's data, and whether its last chunk came: each chunk is its size in
/// hex (perhaps with `;extensions`), a line break, its data and a line break.
fn dechunk(mut rest: &[u8]) -> (Vec<u8>, bool) {
    let mut body = Vec::new();
    loop {
        let Some(line_end) = rest.windows(2).position(|w| w == b"\r\n") else { return (body, false) };
        let line = String::from_utf8_lossy(rest.get(..line_end).unwrap_or_default());
        let size = line.split(';').next().unwrap_or_default().trim();
        let Ok(size) = usize::from_str_radix(size, 16) else { return (body, false) };
        if size == 0 {
            return (body, true);
        }
        let data_start = line_end + 2;
        let Some(data) = data_start.checked_add(size).and_then(|end| rest.get(data_start..end)) else {
            // Cut off in the middle of a chunk: what came of it.
            body.extend_from_slice(rest.get(data_start..).unwrap_or_default());
            return (body, false);
        };
        body.extend_from_slice(data);
        if body.len() > MAX_BODY {
            return (body, true);
        }
        rest = rest.get(data_start + size + 2..).unwrap_or_default();
    }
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

    fn post_to(port: u16, secure: bool) -> Result<Response, String> {
        post(("127.0.0.1", port, secure), "/push?to=me", &[("X-Test", "yes"), ("Content-Type", "text/plain")], b"hello")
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
        let r = request("GET", ("localhost", port, true), "/api/oauth/usage", &[], &[], &trusting).unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &b"{}"[..]));
        let got = String::from_utf8(server.join().unwrap()).unwrap();
        assert!(got.starts_with("GET /api/oauth/usage HTTP/1.1\r\n"), "{got}");
        // Without trusting its CA: refused.
        let (_, port, server) = tls::testing::serve(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        assert!(request("GET", ("localhost", port, true), "/", &[], &[], &|| Ok(tls::client()?.build())).is_err());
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
