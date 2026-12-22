//! A proxy for HTTPS (and plain HTTP), as the environment names one: `https_proxy` (or
//! `HTTPS_PROXY`) for `https://`, `http_proxy` for `http://` (lowercase only, as curl reads it: a
//! web server's CGI sets `HTTP_PROXY` from a request's header), then `all_proxy` (or `ALL_PROXY`)
//! for both; `no_proxy` (or `NO_PROXY`) names the hosts reached without one. Windows' WinHTTP
//! finds the system's proxy itself; Linux has none of its own, and these variables are what
//! programs there read (Claude Code too).
//!
//! An `http://` proxy only (the scheme may be left out): an `https://` request goes through it in
//! a tunnel (`CONNECT`), so the proxy sees the host's name and port and nothing else; a plain
//! `http://` one is sent to it whole. A user and password in its address go to it as Basic
//! authentication, and never into an error or a log.

use super::http::Timed;
use crate::web::ranges::within;
use std::io::{self, Read, Write};
use std::net::IpAddr;
use std::time::Instant;

/// A proxy's port when its address names none (curl's).
const DEFAULT_PORT: u16 = 1080;
/// The longest answer to `CONNECT` taken (its status line and headers).
const MAX_ANSWER: usize = 16 * 1024;

/// A proxy to go through: where it is, and its login (Basic, already encoded).
#[derive(Clone, PartialEq, Eq)]
pub struct Proxy {
    pub host: String,
    pub port: u16,
    /// `Basic …` for `Proxy-Authorization`, when its address has a user.
    login: Option<String>,
}

// A login stays out of debug output, as out of errors.
impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let login = if self.login.is_some() { "(login)" } else { "" };
        write!(f, "Proxy({}:{}{login})", self.host, self.port)
    }
}

impl Proxy {
    /// `host:port` as a request's target names it (an IPv6 address in brackets).
    fn address(&self) -> String {
        authority(&self.host, self.port)
    }

    /// The `Proxy-Authorization` header's line, or nothing.
    pub fn login_header(&self) -> String {
        self.login.as_ref().map(|l| format!("Proxy-Authorization: {l}\r\n")).unwrap_or_default()
    }
}

/// `host:port`, an IPv6 address in brackets.
pub fn authority(host: &str, port: u16) -> String {
    if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }
}

/// The proxy for a request to `host` (`secure`: over HTTPS), as the environment (`env`, read by
/// name) says; none when it names none or `no_proxy` names the host. A proxy named in a way that
/// can't be used is an error: going around it could reach what the user meant to go through it.
pub fn for_target(secure: bool, host: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<Option<Proxy>, String> {
    let set = |name: &str| env(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let named = if secure { set("https_proxy").or_else(|| set("HTTPS_PROXY")) } else { set("http_proxy") };
    let Some(address) = named.or_else(|| set("all_proxy")).or_else(|| set("ALL_PROXY")) else { return Ok(None) };
    let bypass = set("no_proxy").or_else(|| set("NO_PROXY")).unwrap_or_default();
    if bypassed(host, &bypass) {
        return Ok(None);
    }
    parse(&address).map(Some)
}

/// The proxy at `address`: `http://user:password@host:port`, the scheme, login and port each
/// optional; `%xx` escapes in the user and password undone.
pub fn parse(address: &str) -> Result<Proxy, String> {
    let rest = match address.split_once("://") {
        None => address,
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => rest,
        Some((scheme, _)) => return Err(format!("a proxy over {scheme}:// isn't supported, only http://")),
    };
    let rest = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (login, place) = match rest.rsplit_once('@') {
        Some((login, place)) => (Some(login), place),
        None => (None, rest),
    };
    let (host, port) = match place.strip_prefix('[') {
        // An IPv6 address, in brackets.
        Some(v6) => {
            let (host, after) = v6.split_once(']').ok_or("the proxy's address can't be read")?;
            (host, after.strip_prefix(':'))
        }
        None => match place.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (place, None),
        },
    };
    let port = match port {
        Some(p) => p.parse::<u16>().ok().filter(|&p| p != 0).ok_or("the proxy's port can't be read")?,
        None => DEFAULT_PORT,
    };
    if host.is_empty() || host.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("the proxy's address can't be read".into());
    }
    let login = login.map(|l| {
        let (user, password) = l.split_once(':').unwrap_or((l, ""));
        let pair = format!("{}:{}", unescaped(user), unescaped(password));
        format!("Basic {}", openssl::base64::encode_block(pair.as_bytes()))
    });
    Ok(Proxy { host: host.to_string(), port, login })
}

/// `text` with its `%xx` escapes undone (as bytes; what isn't UTF-8 after that is kept as it is).
fn unescaped(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let byte = (b == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match byte {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

/// Whether `no_proxy` (a list split by commas or spaces) names `host`: `*` names every host, a
/// name names itself and the names under it (`example.com`, `.example.com`: `a.example.com`
/// too), an address itself, a range (`192.168.0.0/16`, `fd00::/8`) the addresses in it, as curl
/// reads it; a port after an entry is passed over.
pub fn bypassed(host: &str, no_proxy: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_ascii_lowercase();
    let ip = host.parse::<IpAddr>().ok().map(|ip| ip.to_canonical());
    no_proxy.split([',', ' ']).map(str::trim).filter(|e| !e.is_empty()).any(|entry| {
        if entry == "*" {
            return true;
        }
        if let Some((net, len)) = entry.split_once('/') {
            let range = net.parse::<IpAddr>().ok().zip(len.parse::<u8>().ok());
            return ip
                .zip(range)
                .is_some_and(|(ip, (net, len))| len <= if net.is_ipv4() { 32 } else { 128 } && within(ip, net, len));
        }
        // `[::1]:8080`, `host:8080`: the port doesn't count. An IPv6 address alone keeps its colons.
        let entry = match entry.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or_default(),
            None if entry.matches(':').count() == 1 => entry.split(':').next().unwrap_or_default(),
            None => entry,
        };
        let entry = entry.trim_start_matches("*.").trim_start_matches('.').trim_end_matches('.').to_ascii_lowercase();
        !entry.is_empty() && (host == entry || host.ends_with(&format!(".{entry}")))
    })
}

/// A connection to `proxy`, then a tunnel through it to `host`:`port` (`CONNECT`), done before
/// `until`: what's sent over it after is the request's own (TLS's handshake).
pub(super) fn tunnel(proxy: &Proxy, host: &str, port: u16, until: Instant) -> Result<Timed, String> {
    let mut tcp = super::http::connect(&proxy.host, proxy.port, until).map_err(|e| failed(proxy, e))?;
    let target = authority(host, port);
    let ask = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n{}\r\n", proxy.login_header());
    tcp.write_all(ask.as_bytes()).map_err(|e| failed(proxy, e))?;
    let answer = read_answer(&mut tcp, until).map_err(|e| failed(proxy, e))?;
    match status_of(&answer) {
        Some(200..=299) => Ok(tcp),
        Some(407) => Err(format!("the proxy {} wants a login (user and password in its address)", proxy.address())),
        Some(s) => Err(format!("the proxy {} refused the connection ({s})", proxy.address())),
        None => Err(format!("the proxy {} didn't answer as a proxy", proxy.address())),
    }
}

/// The status in a proxy's answer to `CONNECT` (`HTTP/1.1 200 Connection established`).
pub fn status_of(answer: &str) -> Option<u16> {
    answer.split(' ').nth(1).and_then(|s| s.trim().parse().ok())
}

/// A network error on the way to `proxy`, naming it (never its login).
pub(super) fn failed(proxy: &Proxy, e: impl std::fmt::Display) -> String {
    format!("the proxy {}: {e}", proxy.address())
}

/// The proxy's answer to `CONNECT`, up to its empty line: read a byte at a time, so nothing of
/// what follows (the host's own bytes) is taken.
fn read_answer(mut tcp: impl Read, until: Instant) -> io::Result<String> {
    let mut got = Vec::new();
    let mut byte = [0u8; 1];
    while !got.ends_with(b"\r\n\r\n") {
        if Instant::now() >= until || got.len() > MAX_ANSWER {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if tcp.read(&mut byte)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        got.push(byte[0]);
    }
    Ok(String::from_utf8_lossy(&got).into_owned())
}

#[cfg(test)]
pub(super) mod testing {
    //! A proxy on 127.0.0.1 for the tests here and in `http.rs`.

    use super::read_answer;
    use std::io::{self, Write};
    use std::net::TcpStream;
    use std::time::{Duration, Instant};

    /// A proxy on 127.0.0.1: answers `CONNECT` with `status`, then passes the bytes on to the
    /// port it was asked for, both ways. Gives back the `CONNECT` request it got.
    pub fn proxy_serving(status: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let thread = std::thread::spawn(move || {
            let (client, _) = listener.accept().unwrap();
            let asked = read_answer(&client, Instant::now() + Duration::from_secs(5)).unwrap();
            (&client).write_all(format!("HTTP/1.1 {status}\r\n\r\n").as_bytes()).unwrap();
            if status.starts_with("200") {
                let to = asked.split(' ').nth(1).unwrap().to_string();
                let target = TcpStream::connect(to).unwrap();
                let (mut c, mut t) = (client.try_clone().unwrap(), target.try_clone().unwrap());
                let up = std::thread::spawn(move || {
                    let _ = io::copy(&mut c, &mut t);
                    let _ = t.shutdown(std::net::Shutdown::Write);
                });
                let (mut c, mut t) = (client, target);
                let _ = io::copy(&mut t, &mut c);
                let _ = c.shutdown(std::net::Shutdown::Write);
                let _ = up.join();
            }
            asked
        });
        (port, thread)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::proxy_serving;
    use super::*;
    use std::collections::HashMap;
    use std::time::Duration;

    const TUNNEL_TIMEOUT: Duration = Duration::from_secs(30);

    fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let vars: HashMap<String, String> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |name: &str| vars.get(name).cloned()
    }

    fn at(proxy: Option<Proxy>) -> Option<(String, u16)> {
        proxy.map(|p| (p.host, p.port))
    }

    #[test]
    fn reads_the_proxy_the_environment_names_as_curl_does() {
        let some = |host: &str, port| Some((host.to_string(), port));
        let both = env(&[("https_proxy", "http://proxy.corp:3128"), ("http_proxy", "plain.corp:8080")]);
        assert_eq!(at(for_target(true, "api.anthropic.com", &both).unwrap()), some("proxy.corp", 3128));
        assert_eq!(at(for_target(false, "ntfy.home", &both).unwrap()), some("plain.corp", 8080));
        // Upper case for HTTPS, not for HTTP (CGI's HTTP_PROXY comes from a request).
        let upper = env(&[("HTTPS_PROXY", "proxy.corp"), ("HTTP_PROXY", "evil.example:80")]);
        assert_eq!(at(for_target(true, "a.example", &upper).unwrap()), some("proxy.corp", 1080));
        assert_eq!(at(for_target(false, "a.example", &upper).unwrap()), None);
        // all_proxy for both; an empty one is none.
        let all = env(&[("https_proxy", " "), ("ALL_PROXY", "http://all.corp:9")]);
        assert_eq!(at(for_target(true, "a.example", &all).unwrap()), some("all.corp", 9));
        assert_eq!(at(for_target(false, "a.example", &all).unwrap()), some("all.corp", 9));
        assert_eq!(for_target(true, "a.example", &env(&[])).unwrap(), None);
        // Hosts reached without one.
        let bypass = env(&[("https_proxy", "proxy.corp:3128"), ("no_proxy", "localhost,.corp, 10.0.0.5")]);
        assert_eq!(at(for_target(true, "gitlab.corp", &bypass).unwrap()), None);
        assert_eq!(at(for_target(true, "10.0.0.5", &bypass).unwrap()), None);
        assert_eq!(at(for_target(true, "api.anthropic.com", &bypass).unwrap()), some("proxy.corp", 3128));
        // One that can't be used: an error, not around it.
        let socks = env(&[("https_proxy", "socks5://127.0.0.1:1080")]);
        assert!(for_target(true, "a.example", &socks).unwrap_err().contains("socks5"));
    }

    #[test]
    fn reads_the_address_and_login_of_a_proxy() {
        let p = parse("http://me%40corp:p%3Ass@proxy.corp:3128/").unwrap();
        assert_eq!((p.host.as_str(), p.port), ("proxy.corp", 3128));
        // `me@corp:p:ss` in Basic.
        // cspell:disable-next-line
        assert_eq!(p.login_header(), "Proxy-Authorization: Basic bWVAY29ycDpwOnNz\r\n");
        let v6 = parse("[fd00::1]:8080").unwrap();
        assert_eq!((v6.host.as_str(), v6.port, v6.login_header()), ("fd00::1", 8080, String::new()));
        assert_eq!(v6.address(), "[fd00::1]:8080");
        assert_eq!(parse("HTTP://proxy").unwrap().port, 1080);
        for bad in ["https://proxy:443", "proxy:0", "proxy:99999", "proxy:x", "", "http://", "[fd00::1", "a b:1"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        // A login never shows: not in debug output.
        let shown = format!("{:?}", parse("http://me:secret@proxy.corp:3128").unwrap());
        assert!(!shown.contains("secret") && !shown.contains("me:"), "{shown}");
    }

    #[test]
    fn no_proxy_names_hosts_and_the_names_under_them() {
        assert!(bypassed("anything.example", "*"));
        assert!(bypassed("corp", "corp"));
        assert!(bypassed("git.corp", "corp"));
        assert!(bypassed("git.corp", ".corp"));
        assert!(bypassed("git.corp", "*.corp"));
        assert!(bypassed("GIT.Corp.", "corp"));
        assert!(!bypassed("corporate", "corp"));
        assert!(bypassed("localhost", "example.com localhost"));
        assert!(bypassed("10.0.0.5", "10.0.0.5:8080"));
        assert!(bypassed("::1", "::1"));
        assert!(bypassed("[::1]", "[::1]:8080"));
        // Ranges, as curl takes them.
        assert!(bypassed("192.168.1.5", "localhost,192.168.0.0/16"));
        assert!(bypassed("[fd00::5]", "fd00::/8"));
        assert!(bypassed("10.1.2.3", "0.0.0.0/0"));
        for (host, range) in [
            ("192.169.1.5", "192.168.0.0/16"),
            ("nas.home", "192.168.0.0/16"),
            ("192.168.1.5", "192.168.0.0/33"),
            ("192.168.1.5", "192.168.0.0/x"),
            ("192.168.1.5", "fd00::/8"),
        ] {
            assert!(!bypassed(host, range), "{host} {range}");
        }
        assert!(!bypassed("a.example", ""));
        assert!(!bypassed("a.example", ", ,"));
    }

    #[test]
    fn tunnels_through_the_proxy() {
        let (port, proxy) = proxy_serving("200 Connection established");
        let through = parse(&format!("http://me:pw@127.0.0.1:{port}")).unwrap();
        let target = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let target_port = target.local_addr().unwrap().port();
        let served = std::thread::spawn(move || {
            let (mut s, _) = target.accept().unwrap();
            s.write_all(b"hello").unwrap();
        });
        let mut tcp = tunnel(&through, "127.0.0.1", target_port, Instant::now() + TUNNEL_TIMEOUT).unwrap();
        let mut got = String::new();
        tcp.read_to_string(&mut got).unwrap();
        assert_eq!(got, "hello");
        served.join().unwrap();
        // Closed: the proxy's way back to the host ends too.
        drop(tcp);
        let asked = proxy.join().unwrap();
        assert!(asked.starts_with(&format!("CONNECT 127.0.0.1:{target_port} HTTP/1.1\r\n")), "{asked}");
        assert!(asked.contains("Proxy-Authorization: Basic bWU6cHc=\r\n"), "{asked}");
    }

    #[test]
    fn says_why_a_proxy_refused_without_its_login() {
        for (status, says) in [("407 Proxy Authentication Required", "wants a login"), ("403 Forbidden", "refused")] {
            let (port, proxy) = proxy_serving(status);
            let through = parse(&format!("http://me:secret@127.0.0.1:{port}")).unwrap();
            let e = tunnel(&through, "example.com", 443, Instant::now() + TUNNEL_TIMEOUT).unwrap_err();
            assert!(e.contains(says) && e.contains(&format!("127.0.0.1:{port}")), "{e}");
            assert!(!e.contains("secret") && !e.contains("me:"), "{e}");
            proxy.join().unwrap();
        }
        // Nobody there.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let nobody = parse(&format!("http://me:secret@127.0.0.1:{port}")).unwrap();
        let e = tunnel(&nobody, "example.com", 443, Instant::now() + TUNNEL_TIMEOUT).unwrap_err();
        assert!(!e.contains("secret"), "{e}");
    }
}
