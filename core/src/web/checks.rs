//! What a request must say about where it's from, before it's routed:
//!
//! - `Host` is one of the server's own names or addresses with its port. A page of
//!   another site whose name was pointed at this PC (DNS rebinding) sends its own name.
//! - A `POST` comes with `Origin`: the server's own origin.
//! - `Sec-Fetch-Site`, when the browser sends it: `same-origin` for the API, the event
//!   streams and the page's files; the page itself may also be opened directly (`none`,
//!   typed in) or from anywhere as a page of its own (a top-level navigation: a camera
//!   app hands the QR code's address to the browser as if from another site), but never
//!   loaded into another site (no frame: the CSP's `frame-ancestors 'none'`, no script).
//!   The page is the same for everyone and holds nothing; what a request may read or
//!   change needs the key, which only goes with requests from the page itself.

use super::http::{Method, Request, Status};
use std::net::IpAddr;

/// The names the server answers to, each with its port: `host:port` as `Host` says it.
#[derive(Clone, Debug, Default)]
pub struct Origins {
    hosts: Vec<String>,
}

impl Origins {
    /// For the host `names` (the PC's name, `localhost`) and `addresses` the page may be
    /// opened under, on `port`.
    pub fn new(names: &[String], addresses: &[IpAddr], port: u16) -> Origins {
        let mut hosts: Vec<String> = Vec::new();
        let named = names.iter().map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty());
        let numbered = addresses.iter().map(|a| match a {
            IpAddr::V4(v4) => v4.to_string(),
            IpAddr::V6(v6) => format!("[{v6}]"),
        });
        for host in named.chain(numbered) {
            let with_port = format!("{host}:{port}");
            if !hosts.contains(&with_port) {
                hosts.push(with_port);
            }
            // The default port goes without saying.
            if port == 443 && !hosts.contains(&host) {
                hosts.push(host);
            }
        }
        Origins { hosts }
    }

    /// Whether `host` (a `Host` header) is one of the server's.
    pub fn host_ok(&self, host: &str) -> bool {
        self.hosts.iter().any(|h| h.eq_ignore_ascii_case(host))
    }

    /// Whether `origin` (an `Origin` header) is the server's own.
    pub fn origin_ok(&self, origin: &str) -> bool {
        origin
            .get(..8)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
            .then(|| origin.get(8..))
            .flatten()
            .is_some_and(|host| self.host_ok(host))
    }
}

/// What a request is for, which decides what it must say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The page and its files: opened directly or by the page itself.
    Page,
    /// The API and the event streams: only by the page itself.
    Api,
}

/// Whether `request` may go on; if not, the status to refuse it with.
pub fn check(request: &Request, origins: &Origins, kind: Kind) -> Result<(), Status> {
    if !request.header("host").is_some_and(|h| origins.host_ok(h)) {
        return Err(Status::Misdirected);
    }
    if request.method == Method::Post && !request.header("origin").is_some_and(|o| origins.origin_ok(o)) {
        return Err(Status::Forbidden);
    }
    let site_ok = matches!(
        (request.header("sec-fetch-site"), kind, request.method),
        (None | Some("same-origin"), ..) | (Some("none"), Kind::Page, Method::Get)
    );
    // The page opened as a page of its own, from wherever (a QR code's app, a link).
    let navigated = matches!((kind, request.method), (Kind::Page, Method::Get))
        && request.header("sec-fetch-mode") == Some("navigate")
        && request.header("sec-fetch-dest") == Some("document");
    if site_ok || navigated { Ok(()) } else { Err(Status::Forbidden) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origins() -> Origins {
        Origins::new(
            &["Desk-PC".into(), "localhost".into(), " ".into(), "desk-pc".into()],
            &["192.168.1.20".parse().unwrap(), "fd00::5".parse().unwrap()],
            47832,
        )
    }

    fn request(method: Method, headers: &[(&str, &str)]) -> Request {
        Request {
            method,
            path: "/".into(),
            query: String::new(),
            headers: headers.iter().map(|(n, v)| ((*n).into(), (*v).into())).collect(),
            body: Vec::new(),
        }
    }

    #[test]
    fn knows_its_own_names() {
        let o = origins();
        for good in ["desk-pc:47832", "DESK-PC:47832", "localhost:47832", "192.168.1.20:47832", "[fd00::5]:47832"] {
            assert!(o.host_ok(good), "{good}");
        }
        for bad in [
            "desk-pc",
            "desk-pc:47833",
            "evil.example:47832",
            "desk-pc.:47832",
            "192.168.1.21:47832",
            "fd00::5:47832",
            "",
            ":47832",
            "desk-pc:47832 ",
        ] {
            assert!(!o.host_ok(bad), "{bad}");
        }
        assert!(o.origin_ok("https://desk-pc:47832") && o.origin_ok("HTTPS://192.168.1.20:47832"));
        for bad in ["http://desk-pc:47832", "https://evil:47832", "null", "https://desk-pc:47832/", "https:/", ""] {
            assert!(!o.origin_ok(bad), "{bad}");
        }
        // On 443 the port may go unsaid.
        let default = Origins::new(&["pc".into()], &[], 443);
        assert!(default.host_ok("pc") && default.host_ok("pc:443") && default.origin_ok("https://pc"));
    }

    /// Every combination of method, kind, Host, Origin and Sec-Fetch-Site.
    #[test]
    fn checks_where_a_request_is_from() {
        let o = origins();
        let own = Some("https://desk-pc:47832");
        type Case<'a> = (Method, Kind, Option<&'a str>, Option<&'a str>, Option<&'a str>, Result<(), Status>);
        let cases: &[Case<'_>] = &[
            // Host first, whatever else.
            (Method::Get, Kind::Page, None, None, None, Err(Status::Misdirected)),
            (Method::Get, Kind::Page, Some("evil:47832"), None, Some("same-origin"), Err(Status::Misdirected)),
            (Method::Post, Kind::Api, Some("evil:47832"), own, None, Err(Status::Misdirected)),
            // The page: directly or by itself.
            (Method::Get, Kind::Page, Some("desk-pc:47832"), None, None, Ok(())),
            (Method::Get, Kind::Page, Some("desk-pc:47832"), None, Some("none"), Ok(())),
            (Method::Get, Kind::Page, Some("desk-pc:47832"), None, Some("same-origin"), Ok(())),
            (Method::Get, Kind::Page, Some("desk-pc:47832"), None, Some("same-site"), Err(Status::Forbidden)),
            (Method::Get, Kind::Page, Some("desk-pc:47832"), None, Some("cross-site"), Err(Status::Forbidden)),
            // The API: only by the page.
            (Method::Get, Kind::Api, Some("desk-pc:47832"), None, None, Ok(())),
            (Method::Get, Kind::Api, Some("desk-pc:47832"), None, Some("same-origin"), Ok(())),
            (Method::Get, Kind::Api, Some("desk-pc:47832"), None, Some("none"), Err(Status::Forbidden)),
            (Method::Get, Kind::Api, Some("desk-pc:47832"), None, Some("cross-site"), Err(Status::Forbidden)),
            (Method::Get, Kind::Api, Some("desk-pc:47832"), None, Some("same-site"), Err(Status::Forbidden)),
            // A POST: its own origin, and nothing from elsewhere.
            (Method::Post, Kind::Api, Some("desk-pc:47832"), own, None, Ok(())),
            (Method::Post, Kind::Api, Some("desk-pc:47832"), own, Some("same-origin"), Ok(())),
            (Method::Post, Kind::Api, Some("desk-pc:47832"), own, Some("none"), Err(Status::Forbidden)),
            (Method::Post, Kind::Api, Some("desk-pc:47832"), own, Some("cross-site"), Err(Status::Forbidden)),
            (Method::Post, Kind::Page, Some("desk-pc:47832"), own, Some("none"), Err(Status::Forbidden)),
            (Method::Post, Kind::Api, Some("desk-pc:47832"), None, None, Err(Status::Forbidden)),
            (Method::Post, Kind::Api, Some("desk-pc:47832"), Some("null"), None, Err(Status::Forbidden)),
            (Method::Post, Kind::Api, Some("desk-pc:47832"), Some("https://evil:47832"), None, Err(Status::Forbidden)),
            (
                Method::Post,
                Kind::Api,
                Some("desk-pc:47832"),
                Some("http://desk-pc:47832"),
                None,
                Err(Status::Forbidden),
            ),
            // Another of its own names as the origin: still its own.
            (Method::Post, Kind::Api, Some("desk-pc:47832"), Some("https://192.168.1.20:47832"), None, Ok(())),
        ];
        for (method, kind, host, origin, site, want) in cases {
            let mut headers = Vec::new();
            for (name, value) in [("host", host), ("origin", origin), ("sec-fetch-site", site)] {
                if let Some(value) = value {
                    headers.push((name, *value));
                }
            }
            let got = check(&request(*method, &headers), &o, *kind);
            assert_eq!(got, *want, "{method:?} {kind:?} {host:?} {origin:?} {site:?}");
        }
    }

    /// The page opened as a page of its own from wherever: a camera app hands the QR code's
    /// address to the browser as from another site. Not its files, not the API, not a frame.
    #[test]
    fn the_page_opens_from_anywhere_as_a_page() {
        let o = origins();
        fn with<'a>(site: &'a str, mode: &'a str, dest: &'a str) -> [(&'a str, &'a str); 4] {
            [("host", "desk-pc:47832"), ("sec-fetch-site", site), ("sec-fetch-mode", mode), ("sec-fetch-dest", dest)]
        }
        for site in ["cross-site", "same-site", "none"] {
            let page = request(Method::Get, &with(site, "navigate", "document"));
            assert_eq!(check(&page, &o, Kind::Page), Ok(()), "{site}");
            assert_eq!(check(&page, &o, Kind::Api), Err(Status::Forbidden), "{site}");
        }
        for (mode, dest) in [("navigate", "iframe"), ("no-cors", "script"), ("cors", "empty"), ("navigate", "")] {
            let other = request(Method::Get, &with("cross-site", mode, dest));
            assert_eq!(check(&other, &o, Kind::Page), Err(Status::Forbidden), "{mode} {dest}");
        }
        let post = request(Method::Post, &with("cross-site", "navigate", "document"));
        assert_eq!(check(&post, &o, Kind::Page), Err(Status::Forbidden));
    }
}
