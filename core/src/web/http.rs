//! HTTP/1.1, as little of it as the web companion needs, strictly: a request is
//! `GET` or `POST` to an absolute path, with at most [`HEAD_MAX`] bytes of request line
//! and headers, at most [`HEADERS_MAX`] headers, and a body only for `POST`, with a
//! `Content-Length` of at most [`BODY_MAX`] (no chunked bodies). Anything else is
//! refused with its status, and the connection closes.
//!
//! Every response carries the same security headers ([`SECURITY_HEADERS`]); none allows
//! another site in (no CORS headers, ever).

/// Most bytes of the request line and headers, with the empty line after them.
pub const HEAD_MAX: usize = 8 * 1024;
/// Most headers.
pub const HEADERS_MAX: usize = 50;
/// Most bytes of a request's body: a text sent to a session (`send::TEXT_MAX` characters,
/// up to 4 bytes each) and its JSON.
pub const BODY_MAX: usize = 8 * 1024;

/// What every response says about itself: only its own scripts, styles, images and
/// connections; no plugins; never in a frame; no referrer; its content type as said. No
/// `data:` images (the page has none), and Trusted Types for scripts: an HTML or script
/// sink (`innerHTML` and the like) given a plain string throws, so even a bug can't turn
/// an agent's text into markup. One Trusted Types policy only, `trayward-sw`, which lets
/// the page's service worker's address through and nothing else. No powerful feature (camera, microphone, location, payment,
/// devices and the like: `Permissions-Policy`), and isolated from other sites' windows and
/// requests (`Cross-Origin-Opener-Policy`, `Cross-Origin-Resource-Policy`): defence in
/// depth, the page uses none of it.
///
/// No `Strict-Transport-Security`: with a certificate of its own, a renewed one (a new
/// fingerprint) is a certificate error, and with HSTS the browser offers no way past it,
/// so the page would be locked out until the browser forgot the site. There's no plain
/// HTTP to upgrade from anyway: the port only speaks TLS.
pub const SECURITY_HEADERS: &str = "Content-Security-Policy: default-src 'self'; script-src 'self'; \
style-src 'self'; img-src 'self'; connect-src 'self'; object-src 'none'; frame-ancestors 'none'; \
base-uri 'none'; form-action 'self'; require-trusted-types-for 'script'; trusted-types trayward-sw\r\n\
X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
Permissions-Policy: camera=(), microphone=(), geolocation=(), payment=(), usb=(), serial=(), hid=(), \
midi=(), display-capture=(), xr-spatial-tracking=(), publickey-credentials-get=(), screen-wake-lock=(), \
idle-detection=()\r\nCross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Resource-Policy: same-origin\r\n";

/// A request's method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

/// A response's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    BadRequest,
    Unauthorized,
    Forbidden,
    NotFound,
    MethodNotAllowed,
    Conflict,
    PayloadTooLarge,
    UriTooLong,
    Misdirected,
    TooManyRequests,
    HeadersTooLarge,
    Unavailable,
}

impl Status {
    pub fn code(self) -> u16 {
        match self {
            Status::Ok => 200,
            Status::BadRequest => 400,
            Status::Unauthorized => 401,
            Status::Forbidden => 403,
            Status::NotFound => 404,
            Status::MethodNotAllowed => 405,
            Status::Conflict => 409,
            Status::PayloadTooLarge => 413,
            Status::UriTooLong => 414,
            Status::Misdirected => 421,
            Status::TooManyRequests => 429,
            Status::HeadersTooLarge => 431,
            Status::Unavailable => 503,
        }
    }

    pub fn reason(self) -> &'static str {
        match self {
            Status::Ok => "OK",
            Status::BadRequest => "Bad Request",
            Status::Unauthorized => "Unauthorized",
            Status::Forbidden => "Forbidden",
            Status::NotFound => "Not Found",
            Status::MethodNotAllowed => "Method Not Allowed",
            Status::Conflict => "Conflict",
            Status::PayloadTooLarge => "Content Too Large",
            Status::UriTooLong => "URI Too Long",
            Status::Misdirected => "Misdirected Request",
            Status::TooManyRequests => "Too Many Requests",
            Status::HeadersTooLarge => "Request Header Fields Too Large",
            Status::Unavailable => "Service Unavailable",
        }
    }
}

/// A request that passed the parser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    /// The path, percent-decoded once: starts with `/`, no `.` or `..` segments, no
    /// control characters or backslashes.
    pub path: String,
    /// What followed `?`, as sent.
    pub query: String,
    /// The headers, names in lower case, values trimmed.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// The header `name` (lower case), if sent.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// Whether the client asked to close the connection after this request.
    pub fn wants_close(&self) -> bool {
        self.header("connection").is_some_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case("close")))
    }
}

/// What [`parse`] made of the bytes so far.
#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    /// Not a whole request yet: read more.
    Incomplete,
    /// A request, and how many bytes it took.
    Done(Request, usize),
    /// Not a request this server takes: answer with this, and close.
    Bad(Status),
}

/// Headers sent at most once: a second one is a request smuggled or confused.
const SINGLE: [&str; 7] =
    ["host", "content-length", "content-type", "origin", "cookie", "sec-fetch-site", "connection"];

/// Reads one request from the start of `buf`.
pub fn parse(buf: &[u8]) -> Parsed {
    let window = buf.get(..HEAD_MAX).unwrap_or(buf);
    let found = find(window, b"\r\n\r\n");
    // The head's lines end in CRLF: a CR or LF alone is refused at once (the body may have them).
    let head_part = found.and_then(|end| window.get(..end + 4)).unwrap_or(window);
    for (i, &b) in head_part.iter().enumerate() {
        let bare_lf = b == b'\n' && (i == 0 || head_part.get(i - 1) != Some(&b'\r'));
        let bare_cr = b == b'\r' && head_part.get(i + 1).is_some_and(|&n| n != b'\n');
        if bare_lf || bare_cr {
            return Parsed::Bad(Status::BadRequest);
        }
    }
    let Some(end) = found else {
        if buf.len() < HEAD_MAX {
            return Parsed::Incomplete;
        }
        return Parsed::Bad(if find(window, b"\r\n").is_some() { Status::HeadersTooLarge } else { Status::UriTooLong });
    };
    let Some(head) = window.get(..end).and_then(|h| std::str::from_utf8(h).ok()) else {
        return Parsed::Bad(Status::BadRequest);
    };
    let mut lines = head.split("\r\n");
    let (method, path, query) = match request_line(lines.next().unwrap_or_default()) {
        Ok(parts) => parts,
        Err(status) => return Parsed::Bad(status),
    };
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        if headers.len() == HEADERS_MAX {
            return Parsed::Bad(Status::HeadersTooLarge);
        }
        match header(line) {
            Some((name, value)) if !(SINGLE.contains(&name.as_str()) && headers.iter().any(|(n, _)| *n == name)) => {
                headers.push((name, value));
            }
            _ => return Parsed::Bad(Status::BadRequest),
        }
    }
    let get = |name: &str| headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    if get("host").is_none_or(str::is_empty) || get("transfer-encoding").is_some() {
        return Parsed::Bad(Status::BadRequest);
    }
    let length = match get("content-length") {
        None => None,
        Some(v) if v.is_empty() || v.len() > 9 || !v.bytes().all(|b| b.is_ascii_digit()) => {
            return Parsed::Bad(if v.len() > 9 && v.bytes().all(|b| b.is_ascii_digit()) {
                Status::PayloadTooLarge
            } else {
                Status::BadRequest
            });
        }
        Some(v) => v.parse::<usize>().ok(),
    };
    let length = match (method, length) {
        (_, Some(n)) if n > BODY_MAX => return Parsed::Bad(Status::PayloadTooLarge),
        (Method::Post, None) => return Parsed::Bad(Status::BadRequest),
        (Method::Get, Some(n)) if n > 0 => return Parsed::Bad(Status::BadRequest),
        (_, n) => n.unwrap_or(0),
    };
    let start = end + 4;
    let Some(body) = buf.get(start..start + length) else { return Parsed::Incomplete };
    Parsed::Done(Request { method, path, query, headers, body: body.to_vec() }, start + length)
}

/// Where `needle` first is in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// `GET /path?query HTTP/1.1`: the method, the decoded path, the query.
fn request_line(line: &str) -> Result<(Method, String, String), Status> {
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version), None) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Status::BadRequest);
    };
    if version != "HTTP/1.1" {
        return Err(Status::BadRequest);
    }
    let method = match method {
        "GET" => Method::Get,
        "POST" => Method::Post,
        other if !other.is_empty() && other.bytes().all(|b| b.is_ascii_uppercase()) => {
            return Err(Status::MethodNotAllowed);
        }
        _ => return Err(Status::BadRequest),
    };
    // An absolute path, nothing else: no `http://host/…`, no `*`, no `//host`.
    if !target.starts_with('/') || target.starts_with("//") || !target.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Status::BadRequest);
    }
    if target.contains('#') {
        return Err(Status::BadRequest);
    }
    let (raw, query) = target.split_once('?').unwrap_or((target, ""));
    let path = decode(raw).ok_or(Status::BadRequest)?;
    let clean = !path.bytes().any(|b| b.is_ascii_control() || b == b'\\')
        && path.split('/').all(|segment| segment != "." && segment != "..");
    if !clean {
        return Err(Status::BadRequest);
    }
    Ok((method, path, query.to_string()))
}

/// `%xx` decoded, once; `None` if an escape is broken or the result isn't UTF-8.
fn decode(raw: &str) -> Option<String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut bytes = raw.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hi = (bytes.next()? as char).to_digit(16)?;
            let lo = (bytes.next()? as char).to_digit(16)?;
            out.push((hi * 16 + lo) as u8);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

/// `Name: value`: the name in lower case (a token), the value trimmed (visible ASCII,
/// spaces and tabs). A line starting with a space or tab (an old folded header) isn't one.
fn header(line: &str) -> Option<(String, String)> {
    let (name, value) = line.split_once(':')?;
    let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
    if name.is_empty() || !name.bytes().all(token) {
        return None;
    }
    let value = value.trim_matches([' ', '\t']);
    if !value.bytes().all(|b| b == b'\t' || (b' '..=b'~').contains(&b)) {
        return None;
    }
    Some((name.to_ascii_lowercase(), value.to_string()))
}

/// A response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: Status,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    /// Headers of its own (`Set-Cookie`, `Retry-After`).
    pub headers: Vec<(&'static str, String)>,
    /// Never kept by the browser (API answers, errors); else checked again each time.
    pub no_store: bool,
    /// It hands over a secret (a device's key): wiped once sent.
    pub secret: bool,
}

impl Response {
    /// A status without content of its own (its reason as text).
    pub fn error(status: Status) -> Response {
        let mut response = Response {
            status,
            content_type: "text/plain; charset=utf-8",
            body: format!("{}\n", status.reason()).into_bytes(),
            headers: Vec::new(),
            no_store: true,
            secret: false,
        };
        if status == Status::MethodNotAllowed {
            response.headers.push(("Allow", "GET, POST".into()));
        }
        response
    }

    /// An API answer.
    pub fn json(body: Vec<u8>) -> Response {
        Response {
            status: Status::Ok,
            content_type: "application/json",
            body,
            headers: Vec::new(),
            no_store: true,
            secret: false,
        }
    }

    /// A file of the page.
    pub fn file(content_type: &'static str, body: Vec<u8>) -> Response {
        Response { status: Status::Ok, content_type, body, headers: Vec::new(), no_store: false, secret: false }
    }

    /// The response as sent; `close` says the connection closes after it. Made in one buffer of
    /// its size, never grown: a secret in a header or the body (a device's key) leaves no copy
    /// in a buffer given up on the way, and the one returned can be wiped.
    pub fn to_bytes(&self, close: bool) -> Vec<u8> {
        let code = self.status.code().to_string();
        let length = self.body.len().to_string();
        let mut parts: Vec<&[u8]> = vec![
            b"HTTP/1.1 ",
            code.as_bytes(),
            b" ",
            self.status.reason().as_bytes(),
            b"\r\nContent-Type: ",
            self.content_type.as_bytes(),
            b"\r\nContent-Length: ",
            length.as_bytes(),
            b"\r\nCache-Control: ",
            if self.no_store { b"no-store" } else { b"no-cache" },
            b"\r\n",
            SECURITY_HEADERS.as_bytes(),
        ];
        for (name, value) in &self.headers {
            parts.extend([name.as_bytes(), b": ", value.as_bytes(), b"\r\n"]);
        }
        parts.push(if close { b"Connection: close\r\n\r\n" } else { b"\r\n" });
        parts.push(&self.body);
        let mut out = Vec::with_capacity(parts.iter().map(|p| p.len()).sum());
        for part in parts {
            out.extend_from_slice(part);
        }
        out
    }
}

/// The start of an event stream (`text/event-stream`): it runs until the connection
/// closes. `retry` tells the browser to come back after 5 s if it breaks.
pub fn event_stream_head() -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\n{SECURITY_HEADERS}\
         Connection: close\r\n\r\nretry: 5000\n\n"
    )
    .into_bytes()
}

/// One event of a stream: `payload`'s lines as `data:` lines.
pub fn event(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 16);
    for line in payload.split(|&b| b == b'\n') {
        out.extend_from_slice(b"data: ");
        out.extend_from_slice(line.strip_suffix(b"\r").unwrap_or(line));
        out.push(b'\n');
    }
    out.push(b'\n');
    out
}

/// A comment that keeps a stream (and the connections on the way) open.
pub const HEARTBEAT: &[u8] = b": heartbeat\n\n";

#[cfg(test)]
mod tests {
    use super::*;

    fn done(text: &str) -> Request {
        match parse(text.as_bytes()) {
            Parsed::Done(request, used) => {
                assert_eq!(used, text.len());
                request
            }
            other => panic!("{other:?} for {text:?}"),
        }
    }

    fn bad(text: &[u8]) -> Status {
        match parse(text) {
            Parsed::Bad(status) => status,
            other => panic!("{other:?} for {:?}", String::from_utf8_lossy(text)),
        }
    }

    #[test]
    fn reads_a_get_and_a_post() {
        let get = done("GET /api/live/abc-1?x=%41 HTTP/1.1\r\nHost: pc:47832\r\nCookie: a=b\r\nX-Empty:\r\n\r\n");
        assert_eq!((get.method, get.path.as_str(), get.query.as_str()), (Method::Get, "/api/live/abc-1", "x=%41"));
        assert_eq!(
            (get.header("host"), get.header("cookie"), get.header("x-empty")),
            (Some("pc:47832"), Some("a=b"), Some(""))
        );
        assert!(get.body.is_empty() && !get.wants_close());
        let post =
            done("POST /pair HTTP/1.1\r\nHOST: pc\r\ncontent-length: 4\r\nConnection: keep-alive, Close\r\n\r\nabcd");
        assert_eq!((post.method, post.body.as_slice()), (Method::Post, &b"abcd"[..]));
        assert!(post.wants_close());
        // A body may have line ends of any kind.
        let json = done("POST /pair HTTP/1.1\r\nHost: pc\r\nContent-Length: 5\r\n\r\n{\n\r}\n");
        assert_eq!(json.body, b"{\n\r}\n");
        // Content-Length 0: fine, also on GET.
        done("POST /pair HTTP/1.1\r\nHost: pc\r\nContent-Length: 0\r\n\r\n");
        done("GET / HTTP/1.1\r\nHost: pc\r\nContent-Length: 0\r\n\r\n");
        // Two requests at once: one at a time.
        let two = b"GET /a HTTP/1.1\r\nHost: pc\r\n\r\nGET /b HTTP/1.1\r\nHost: pc\r\n\r\n";
        let Parsed::Done(first, used) = parse(two) else { panic!() };
        assert_eq!(first.path, "/a");
        assert!(matches!(parse(two.get(used..).unwrap()), Parsed::Done(r, _) if r.path == "/b"));
    }

    #[test]
    fn waits_for_the_rest() {
        let whole = b"POST /pair HTTP/1.1\r\nHost: pc\r\nContent-Length: 3\r\n\r\n123";
        for cut in 0..whole.len() {
            assert_eq!(parse(whole.get(..cut).unwrap()), Parsed::Incomplete, "{cut}");
        }
        assert!(matches!(parse(whole), Parsed::Done(..)));
    }

    #[test]
    fn decodes_the_path_once() {
        assert_eq!(done("GET /a%20b/%25%32%65 HTTP/1.1\r\nHost: pc\r\n\r\n").path, "/a b/%2e");
        assert_eq!(done("GET /%C3%A4%2fx HTTP/1.1\r\nHost: pc\r\n\r\n").path, "/ä/x");
        for target in [
            "/%2e%2e/secret",
            "/a/../b",
            "/a/./b",
            "/..",
            "/%2E",
            "/a%2F..%2Fb",
            "/%zz",
            "/%4",
            "/%",
            "/%ff",
            "/%00",
            "/a%5cb",
            "/a%0Ab",
        ] {
            assert_eq!(
                bad(format!("GET {target} HTTP/1.1\r\nHost: pc\r\n\r\n").as_bytes()),
                Status::BadRequest,
                "{target}"
            );
        }
        // A file named with dots is fine.
        assert_eq!(done("GET /a..b/.c HTTP/1.1\r\nHost: pc\r\n\r\n").path, "/a..b/.c");
    }

    #[test]
    fn refuses_odd_request_lines() {
        for line in [
            "GET http://pc/ HTTP/1.1",
            "GET * HTTP/1.1",
            "GET //evil/ HTTP/1.1",
            "GET relative HTTP/1.1",
            "GET / HTTP/1.0",
            "GET / HTTP/2",
            "GET /  HTTP/1.1",
            "GET / HTTP/1.1 extra",
            "GET /",
            "get / HTTP/1.1",
            "GET /#frag HTTP/1.1",
            "GET /\u{e4} HTTP/1.1",
            "",
            " GET / HTTP/1.1",
        ] {
            assert_eq!(bad(format!("{line}\r\nHost: pc\r\n\r\n").as_bytes()), Status::BadRequest, "{line}");
        }
        for method in ["PUT", "DELETE", "OPTIONS", "HEAD", "TRACE", "CONNECT", "PATCH"] {
            assert_eq!(bad(format!("{method} / HTTP/1.1\r\nHost: pc\r\n\r\n").as_bytes()), Status::MethodNotAllowed);
        }
        // Not UTF-8 at all.
        assert_eq!(bad(b"GET /\xff HTTP/1.1\r\nHost: pc\r\n\r\n"), Status::BadRequest);
    }

    #[test]
    fn refuses_odd_headers() {
        for headers in [
            "",
            "Host:",
            "Host: pc\r\nHost: pc",
            "Host: pc\r\n Folded: yes",
            "Host: pc\r\n\tFolded: yes",
            "Host: pc\r\nNo colon",
            "Host: pc\r\n: empty name",
            "Host: pc\r\nBad Name: x",
            "Host: pc\r\nX: caf\u{e9}",
            "Host: pc\r\nX: a\u{1}b",
            "Host: pc\r\nTransfer-Encoding: chunked",
            "Host: pc\r\nContent-Length: 1\r\nContent-Length: 1",
            "Host: pc\r\nContent-Length: -1",
            "Host: pc\r\nContent-Length: 1.0",
            "Host: pc\r\nContent-Length: ",
            "Host: pc\r\nContent-Length: 2",
            "Host: pc\r\nOrigin: a\r\nOrigin: b",
            "Host: pc\r\nCookie: a\r\nCookie: b",
        ] {
            assert_eq!(bad(format!("GET / HTTP/1.1\r\n{headers}\r\n\r\n").as_bytes()), Status::BadRequest, "{headers}");
        }
        // Repeating another header is fine.
        assert_eq!(done("GET / HTTP/1.1\r\nHost: pc\r\nAccept: a\r\nAccept: b\r\n\r\n").headers.len(), 3);
        // Bare CR or LF anywhere.
        for text in
            [&b"GET / HTTP/1.1\nHost: pc\r\n\r\n"[..], b"GET / HTTP/1.1\r\nHost: pc\n\n", b"\n", b"GET /\r HTTP/1.1"]
        {
            assert_eq!(bad(text), Status::BadRequest);
        }
        assert_eq!(parse(b"GET / HTTP/1.1\r"), Parsed::Incomplete);
    }

    #[test]
    fn a_post_needs_a_small_body() {
        assert_eq!(bad(b"POST /pair HTTP/1.1\r\nHost: pc\r\n\r\n"), Status::BadRequest);
        let at =
            format!("POST /pair HTTP/1.1\r\nHost: pc\r\nContent-Length: {BODY_MAX}\r\n\r\n{}", "x".repeat(BODY_MAX));
        assert_eq!(done(&at).body.len(), BODY_MAX);
        let over = format!("POST /pair HTTP/1.1\r\nHost: pc\r\nContent-Length: {}\r\n\r\n", BODY_MAX + 1);
        assert_eq!(bad(over.as_bytes()), Status::PayloadTooLarge);
        assert_eq!(
            bad(b"POST /pair HTTP/1.1\r\nHost: pc\r\nContent-Length: 99999999999999999999\r\n\r\n"),
            Status::PayloadTooLarge
        );
    }

    #[test]
    fn limits_the_head() {
        let head = |headers: usize, pad: usize| {
            let mut text = format!("GET /{} HTTP/1.1\r\nHost: pc\r\n", "a".repeat(pad));
            for i in 1..headers {
                text += &format!("X-{i}: v\r\n");
            }
            text + "\r\n"
        };
        assert_eq!(done(&head(HEADERS_MAX, 0)).headers.len(), HEADERS_MAX);
        assert_eq!(bad(head(HEADERS_MAX + 1, 0).as_bytes()), Status::HeadersTooLarge);
        // Exactly HEAD_MAX bytes with the empty line: taken; one more: refused.
        let base = head(1, 0).len();
        let at = head(1, HEAD_MAX - base);
        assert_eq!(at.len(), HEAD_MAX);
        assert!(matches!(parse(at.as_bytes()), Parsed::Done(..)));
        assert_eq!(bad(head(1, HEAD_MAX - base + 1).as_bytes()), Status::HeadersTooLarge);
        // A request line that doesn't end within the limit.
        assert_eq!(bad(format!("GET /{}", "a".repeat(HEAD_MAX)).as_bytes()), Status::UriTooLong);
        assert_eq!(parse(format!("GET /{}", "a".repeat(HEAD_MAX - 6)).as_bytes()), Parsed::Incomplete);
    }

    #[test]
    fn responses_carry_the_security_headers() {
        let text = String::from_utf8(Response::json(b"{}".to_vec()).to_bytes(false)).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n"));
        assert!(text.contains("Cache-Control: no-store\r\n") && text.ends_with("\r\n\r\n{}"));
        assert!(text.contains("Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; require-trusted-types-for 'script'; trusted-types trayward-sw\r\n"));
        assert!(text.contains("X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n"));
        assert!(text.contains("Permissions-Policy: camera=(), microphone=(), geolocation=()"));
        assert!(
            text.contains("Cross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Resource-Policy: same-origin\r\n")
        );
        assert!(!text.contains("Access-Control") && !text.contains("Strict-Transport") && !text.contains("Connection"));
        let page = String::from_utf8(Response::file("text/html", vec![]).to_bytes(true)).unwrap();
        assert!(page.contains("Cache-Control: no-cache\r\n") && page.ends_with("Connection: close\r\n\r\n"));
        let not_allowed = String::from_utf8(Response::error(Status::MethodNotAllowed).to_bytes(true)).unwrap();
        assert!(
            not_allowed.starts_with("HTTP/1.1 405 Method Not Allowed\r\n")
                && not_allowed.contains("Allow: GET, POST\r\n")
        );
        // A secret's response: made in one buffer of its size, the header and body where they go.
        let mut secret = Response::json(b"{\"a\":1}".to_vec());
        secret.headers.push(("Set-Cookie", "k=secret".into()));
        let bytes = secret.to_bytes(true);
        assert_eq!(bytes.capacity(), bytes.len());
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("\r\nSet-Cookie: k=secret\r\nConnection: close\r\n\r\n{\"a\":1}"), "{text}");
        for status in [
            Status::Ok,
            Status::BadRequest,
            Status::Unauthorized,
            Status::Forbidden,
            Status::NotFound,
            Status::MethodNotAllowed,
            Status::Conflict,
            Status::PayloadTooLarge,
            Status::UriTooLong,
            Status::Misdirected,
            Status::TooManyRequests,
            Status::HeadersTooLarge,
            Status::Unavailable,
        ] {
            let text = String::from_utf8(Response::error(status).to_bytes(true)).unwrap();
            assert!(text.starts_with(&format!("HTTP/1.1 {} {}\r\n", status.code(), status.reason())));
        }
    }

    #[test]
    fn writes_events() {
        assert_eq!(event(b"{\"a\":1}"), b"data: {\"a\":1}\n\n");
        assert_eq!(event(b"{\r\n\"a\":1\n}"), b"data: {\ndata: \"a\":1\ndata: }\n\n");
        let head = String::from_utf8(event_stream_head()).unwrap();
        assert!(head.contains("Content-Type: text/event-stream\r\n") && head.ends_with("\r\n\r\nretry: 5000\n\n"));
        assert!(head.contains("nosniff"));
    }
}
