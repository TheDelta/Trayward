//! The web companion's certificate: what goes into it (here, as DER) and when a new one
//! is made. Making it and keeping its key is the system's ([`crate::os::cert`]).
//!
//! It signs itself, so no browser trusts it at first: the phone shows a warning once,
//! with the certificate's SHA-256 fingerprint to compare with the one Trayward shows,
//! or the user installs the certificate on the phone (`/certificate.crt`). For that it
//! says it's a certificate authority (`CA:true`): Android only installs a certificate
//! without a key as a "CA certificate", and refuses one without the flag. So that it
//! can't vouch for anything else, it may not sign certificates (its key usage is
//! `digitalSignature` only, no `keyCertSign`) and no chain may hang below it (path
//! length 0).

use crate::os::{self, CertTemplate};
use std::net::IpAddr;

/// The name of the current user's certificate store Trayward keeps it in.
pub const STORE: &str = "Trayward";
/// Its name, in its subject and in the store.
pub const NAME: &str = "Trayward web companion";
/// How long it's valid: two years (Apple takes at most 825 days).
pub const VALID_DAYS: i64 = 730;
/// A certificate valid for less than this long is made anew.
pub const RENEW_DAYS: i64 = 30;

const DAY: i64 = 86_400;
const OID_SUBJECT_ALT_NAME: &str = "2.5.29.17";
const OID_BASIC_CONSTRAINTS: &str = "2.5.29.19";
const OID_KEY_USAGE: &str = "2.5.29.15";
const OID_EXTENDED_KEY_USAGE: &str = "2.5.29.37";

/// A name the certificate is valid for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AltName {
    Dns(String),
    Ip(IpAddr),
}

/// The names to put in: `hosts` that are valid host names (lower case), the
/// `addresses`, and always `localhost` and 127.0.0.1; each once.
pub fn names(hosts: &[String], addresses: &[IpAddr]) -> Vec<AltName> {
    let mut out: Vec<AltName> = Vec::new();
    let dns = hosts.iter().map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase()).chain(["localhost".into()]);
    for host in dns.filter(|h| host_name_ok(h)) {
        let name = AltName::Dns(host);
        if !out.contains(&name) {
            out.push(name);
        }
    }
    for ip in addresses.iter().copied().chain([IpAddr::from([127, 0, 0, 1])]) {
        let name = AltName::Ip(ip);
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// A host name a certificate can hold: letters, digits and hyphens in labels of at most
/// 63, at most 253 in all.
fn host_name_ok(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// What a new certificate for `names` holds, valid from a day before `now` (a phone's
/// clock may be behind) for [`VALID_DAYS`].
pub fn template(names: &[AltName], now: i64) -> CertTemplate {
    let ca_without_chain = der(0x30, &[der(0x01, &[0xff]), der(0x02, &[0])].concat());
    // A bit string: 7 bits unused, the first (digitalSignature) set.
    let key_usage = der(0x03, &[0x07, 0x80]);
    // id-kp-serverAuth, 1.3.6.1.5.5.7.3.1.
    let server_auth = der(0x30, &der(0x06, &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01]));
    CertTemplate {
        subject: subject(NAME),
        extensions: vec![
            (OID_SUBJECT_ALT_NAME, false, alt_names(names)),
            (OID_BASIC_CONSTRAINTS, true, ca_without_chain),
            (OID_KEY_USAGE, true, key_usage),
            (OID_EXTENDED_KEY_USAGE, false, server_auth),
        ],
        not_before: now - DAY,
        not_after: now + VALID_DAYS * DAY,
        name: NAME.into(),
    }
}

/// A DER value: its tag, its length, its content.
fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = content.len();
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = (len as u32).to_be_bytes();
        let used: Vec<u8> = bytes.into_iter().skip_while(|&b| b == 0).collect();
        out.push(0x80 | used.len() as u8);
        out.extend(used);
    }
    out.extend_from_slice(content);
    out
}

/// A distinguished name with only a common name: `CN=<name>`.
fn subject(name: &str) -> Vec<u8> {
    let common_name = [der(0x06, &[0x55, 0x04, 0x03]), der(0x0c, name.as_bytes())].concat();
    der(0x30, &der(0x31, &der(0x30, &common_name)))
}

/// The subject alternative names extension's value.
fn alt_names(names: &[AltName]) -> Vec<u8> {
    let each: Vec<Vec<u8>> = names
        .iter()
        .map(|n| match n {
            AltName::Dns(host) => der(0x82, host.as_bytes()),
            AltName::Ip(IpAddr::V4(ip)) => der(0x87, &ip.octets()),
            AltName::Ip(IpAddr::V6(ip)) => der(0x87, &ip.octets()),
        })
        .collect();
    der(0x30, &each.concat())
}

/// Reads a subject alternative names extension's value: its host names and addresses
/// (other kinds are skipped); `None` if it isn't one.
pub fn read_alt_names(value: &[u8]) -> Option<Vec<AltName>> {
    let (tag, mut rest, after) = read(value)?;
    if tag != 0x30 || !after.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    while !rest.is_empty() {
        let (tag, content, after) = read(rest)?;
        match tag {
            0x82 => out.push(AltName::Dns(String::from_utf8(content.to_vec()).ok()?)),
            0x87 => {
                let ip = match content.len() {
                    4 => IpAddr::from(<[u8; 4]>::try_from(content).ok()?),
                    16 => IpAddr::from(<[u8; 16]>::try_from(content).ok()?),
                    _ => return None,
                };
                out.push(AltName::Ip(ip));
            }
            _ => {}
        }
        rest = after;
    }
    Some(out)
}

/// One DER value at the start of `data`: its tag, its content, and what follows it.
fn read(data: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = data.split_first()?;
    let (&first, mut rest) = rest.split_first()?;
    let len = if first < 0x80 {
        usize::from(first)
    } else {
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 4 {
            return None;
        }
        let (bytes, after) = rest.split_at_checked(count)?;
        rest = after;
        bytes.iter().fold(0usize, |n, &b| (n << 8) | usize::from(b))
    };
    let (content, after) = rest.split_at_checked(len)?;
    Some((tag, content, after))
}

/// A SHA-256 fingerprint as people compare it: `AB:CD:…`.
pub fn fingerprint_text(sha256: &[u8; 32]) -> String {
    sha256.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// The web companion's certificate, with a key that stays on this PC.
pub struct Certificate {
    stored: os::cert::Stored,
    sha256: [u8; 32],
}

impl Certificate {
    fn new(stored: os::cert::Stored) -> Result<Self, String> {
        let sha256 = os::sha256(stored.der())?;
        Ok(Self { stored, sha256 })
    }

    /// The certificate as DER: what the handshake sends, and what a phone installs.
    pub fn der(&self) -> &[u8] {
        self.stored.der()
    }

    /// Its SHA-256 fingerprint.
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    /// Until when it's valid (unix seconds).
    pub fn not_after(&self) -> i64 {
        self.stored.not_after()
    }

    /// The names it's valid for.
    pub fn names(&self) -> Vec<AltName> {
        self.stored.extension(OID_SUBJECT_ALT_NAME).and_then(|v| read_alt_names(&v)).unwrap_or_default()
    }

    /// Whether it's valid for all of `hosts` and `addresses` (the PC's address may have
    /// changed since it was made: then the phone warns about the name too, until it's
    /// renewed).
    pub fn covers(&self, hosts: &[String], addresses: &[IpAddr]) -> bool {
        let has = self.names();
        names(hosts, addresses).iter().all(|n| has.contains(n))
    }

    pub(crate) fn stored(&self) -> &os::cert::Stored {
        &self.stored
    }
}

/// The certificate in `store`, or a new one for `hosts` and `addresses` when there's
/// none or it runs out within [`RENEW_DAYS`]. One that doesn't cover the names is kept
/// (see [`Certificate::covers`]): a new one is a new fingerprint for every phone.
pub fn get_or_create(store: &str, hosts: &[String], addresses: &[IpAddr], now: i64) -> Result<Certificate, String> {
    if let Some(stored) = os::cert::load(store)? {
        if stored.not_after() - now >= RENEW_DAYS * DAY {
            return Certificate::new(stored);
        }
    }
    renew(store, hosts, addresses, now)
}

/// A new key and certificate in place of the old ones: every phone sees a new
/// fingerprint (and one that installed the old certificate needs the new one).
pub fn renew(store: &str, hosts: &[String], addresses: &[IpAddr], now: i64) -> Result<Certificate, String> {
    os::cert::delete(store)?;
    Certificate::new(os::cert::create(store, &template(&names(hosts, addresses), now))?)
}

/// Removes the certificate and its key (when the web companion is switched off for good).
pub fn delete(store: &str) -> Result<(), String> {
    os::cert::delete(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn names_are_valid_and_each_once() {
        let hosts = ["Desk-PC".to_string(), "desk-pc.".into(), "bad name".into(), "-x".into(), String::new()];
        let got = names(&hosts, &[ip("192.168.1.20"), ip("fd00::5"), ip("127.0.0.1")]);
        assert_eq!(
            got,
            [
                AltName::Dns("desk-pc".into()),
                AltName::Dns("localhost".into()),
                AltName::Ip(ip("192.168.1.20")),
                AltName::Ip(ip("fd00::5")),
                AltName::Ip(ip("127.0.0.1")),
            ]
        );
        assert!(host_name_ok("a.b-c.d1"));
        let long = "a".repeat(64);
        assert!(!host_name_ok(&long) && !host_name_ok("a..b") && !host_name_ok("x-") && !host_name_ok("ä"));
        assert!(!host_name_ok(&["a"; 130].join(".")));
    }

    #[test]
    fn writes_and_reads_alt_names() {
        let all = names(&["pc".into()], &[ip("10.0.0.2"), ip("fe80::1")]);
        let value = alt_names(&all);
        assert_eq!(
            value,
            [
                &b"\x30\x2d\x82\x02pc\x82\x09localhost\x87\x04\x0a\x00\x00\x02\x87\x10\xfe\x80"[..],
                &[0; 13],
                &[1, 0x87, 4, 127, 0, 0, 1],
            ]
            .concat()
        );
        assert_eq!(read_alt_names(&value), Some(all));
        // Other kinds (an e-mail address) are skipped; anything malformed is nothing.
        assert_eq!(read_alt_names(b"\x30\x03\x81\x01a"), Some(vec![]));
        for bad in
            [&b""[..], b"\x31\x00", b"\x30\x00\x00", b"\x30\x03\x87\x01\x00", b"\x30\x02\x82\x01\xff", b"\x30\x85"]
        {
            assert_eq!(read_alt_names(bad), None, "{bad:?}");
        }
        assert_eq!(read_alt_names(b"\x30\x80"), None);
    }

    #[test]
    fn long_values_have_long_lengths() {
        assert_eq!(der(0x04, &[7; 0x7f]).get(..2), Some(&[0x04, 0x7f][..]));
        assert_eq!(der(0x04, &[7; 0x80]).get(..3), Some(&[0x04, 0x81, 0x80][..]));
        let big = der(0x04, &[7; 0x1234]);
        assert_eq!(big.get(..4), Some(&[0x04, 0x82, 0x12, 0x34][..]));
        assert_eq!(read(&big).map(|(t, c, rest)| (t, c.len(), rest.len())), Some((4, 0x1234, 0)));
    }

    #[test]
    fn the_template_says_what_it_may_do() {
        let t = template(&names(&[], &[]), 1_000_000_000);
        assert_eq!((t.not_before, t.not_after), (1_000_000_000 - DAY, 1_000_000_000 + 730 * DAY));
        assert_eq!(t.subject, b"\x30\x21\x31\x1f\x30\x1d\x06\x03\x55\x04\x03\x0c\x16Trayward web companion");
        let ext = |oid: &str| t.extensions.iter().find(|e| e.0 == oid).map(|e| (e.1, e.2.clone()));
        assert_eq!(ext(OID_BASIC_CONSTRAINTS), Some((true, b"\x30\x06\x01\x01\xff\x02\x01\x00".to_vec())));
        assert_eq!(ext(OID_KEY_USAGE), Some((true, b"\x03\x02\x07\x80".to_vec())));
        assert_eq!(ext(OID_EXTENDED_KEY_USAGE).map(|e| e.1.len()), Some(12));
        assert_eq!(fingerprint_text(&[0xab; 32]).len(), 32 * 3 - 1);
        assert!(fingerprint_text(&[0x0f; 32]).starts_with("0F:0F:"));
    }

    /// Made, kept, found again, renewed and removed, in a store of the test's own.
    #[cfg(windows)]
    #[test]
    fn keeps_and_renews_its_certificate() {
        let store = crate::os::cert::testing::TestStore::new("web");
        let now = crate::os::now_ms() / 1000;
        let hosts = ["desk-pc".to_string()];
        let lan = [ip("192.168.1.20")];
        let first = get_or_create(&store.0, &hosts, &lan, now).unwrap();
        assert_eq!(first.sha256(), crate::os::sha256(first.der()).unwrap());
        assert!(first.covers(&hosts, &lan) && first.covers(&[], &[]));
        assert!(!first.covers(&hosts, &[ip("192.168.1.21")]));
        assert_eq!(first.names().len(), 4);
        assert!((first.not_after() - (now + 730 * DAY)).abs() < 5);
        // Found again: the same.
        let again = get_or_create(&store.0, &[], &[], now).unwrap();
        assert_eq!(again.sha256(), first.sha256());
        // Running out soon: a new one.
        let later = get_or_create(&store.0, &hosts, &lan, now + 710 * DAY).unwrap();
        assert_ne!(later.sha256(), first.sha256());
        let renewed = renew(&store.0, &hosts, &[ip("192.168.1.21")], now).unwrap();
        assert_ne!(renewed.sha256(), later.sha256());
        assert!(renewed.covers(&hosts, &[ip("192.168.1.21")]));
        delete(&store.0).unwrap();
        assert!(os::cert::load(&store.0).unwrap().is_none());
    }
}
