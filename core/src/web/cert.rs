//! The web companion's certificates: a certificate authority (CA) of Trayward's own on
//! this PC, and the server's certificate it signs. What goes into them (here, as DER)
//! and when new ones are made; making keys, signing with them and keeping them is the
//! system's ([`crate::os::cert`]).
//!
//! Why two: browsers take a CA's certificate only as an issuer, never as a server's own
//! (Firefox refuses it: `MOZILLA_PKIX_ERROR_CA_CERT_USED_AS_END_ENTITY`), and a phone
//! installs a certificate without its key only as a CA ("CA certificate" on Android, a
//! profile on iOS). So the phone installs the CA once (`/certificate.crt`), and the
//! server's certificate, which names the PC's addresses, is made again whenever they
//! change or it runs out, signed by the same CA: the phone keeps trusting it.
//!
//! - **The CA**, "Trayward local CA": valid 2 years; it may sign certificates, but no
//!   CA below it (`CA:true`, path length 0, key usage `keyCertSign` and `cRLSign`, both
//!   critical). Its SHA-256 fingerprint is what the user compares, and stays the same
//!   until it's renewed.
//! - **The server's**, "Trayward web companion": not a CA, `digitalSignature` only (both
//!   critical), for `serverAuth`, with the PC's names and addresses; valid 397 days at
//!   most (the most Apple and browsers take), never past the CA.
//!
//! No name constraints on the CA: ones that would hold it to the PC's own names would
//! need a new CA (and every phone to trust it again) whenever the PC's name or network
//! changes, and private address ranges alone don't constrain host names and would refuse
//! the PC's global IPv6 addresses. The CA's key never leaves the PC (see docs/how-it-works.md).

use crate::os::{self, cert::Stored};
use std::net::IpAddr;

/// The name of the current user's certificate store Trayward keeps them in.
pub const STORE: &str = "Trayward";
/// The CA's name, in its subject and in the store.
pub const CA_NAME: &str = "Trayward local CA";
/// The server certificate's name, in its subject and in the store.
pub const NAME: &str = "Trayward web companion";
/// How long the CA is valid: 2 years. Longer would be easier (a phone installs it once a
/// year or two), but a CA's key is a key to every address on the local networks for as long
/// as it's valid; the server's certificate is renewed by itself in between.
pub const CA_VALID_DAYS: i64 = 730;
/// How long the server's certificate is valid at most: 397 days (Apple and the browsers
/// take no more from public CAs; a CA the user installed isn't held to it, but nothing
/// is lost).
pub const VALID_DAYS: i64 = 397;
/// A certificate valid for less than this long is made anew.
pub const RENEW_DAYS: i64 = 30;

const DAY: i64 = 86_400;

const OID_EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const OID_ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
const OID_COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03];
const OID_UNIT: &[u8] = &[0x55, 0x04, 0x0b];
const OID_SERVER_AUTH: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01];
pub const OID_SUBJECT_KEY_ID: &[u8] = &[0x55, 0x1d, 0x0e];
pub const OID_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x0f];
pub const OID_SUBJECT_ALT_NAME: &[u8] = &[0x55, 0x1d, 0x11];
pub const OID_BASIC_CONSTRAINTS: &[u8] = &[0x55, 0x1d, 0x13];
pub const OID_AUTHORITY_KEY_ID: &[u8] = &[0x55, 0x1d, 0x23];
pub const OID_EXTENDED_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x25];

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

/// A sequence of `parts`.
fn seq(parts: &[Vec<u8>]) -> Vec<u8> {
    der(0x30, &parts.concat())
}

/// A positive integer from big-endian `bytes`, in its shortest form.
fn integer(bytes: &[u8]) -> Vec<u8> {
    let start = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len().saturating_sub(1));
    let mut content: Vec<u8> = bytes.iter().skip(start).copied().collect();
    if content.first().is_none_or(|&b| b & 0x80 != 0) {
        content.insert(0, 0);
    }
    der(0x02, &content)
}

/// A distinguished name: `CN=<common>`, and `OU=<unit>` if there is one.
fn name(common: &str, unit: Option<&str>) -> Vec<u8> {
    let attribute = |oid: &[u8], value: &str| der(0x31, &seq(&[der(0x06, oid), der(0x0c, value.as_bytes())]));
    let mut parts = vec![attribute(OID_COMMON_NAME, common)];
    parts.extend(unit.map(|u| attribute(OID_UNIT, u)));
    seq(&parts)
}

/// `unix` as X.509 has it: UTCTime until 2049, GeneralizedTime after.
fn time(unix: i64) -> Vec<u8> {
    let digits: String = crate::timefmt::rfc3339(unix).chars().filter(|c| !matches!(c, '-' | 'T' | ':')).collect();
    let year: i64 = digits.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0);
    match digits.get(2..) {
        Some(short) if (1950..2050).contains(&year) => der(0x17, short.as_bytes()),
        _ => der(0x18, digits.as_bytes()),
    }
}

/// An X.509 time read back (unix seconds).
fn read_time(tag: u8, content: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(content).ok()?;
    let full = match (tag, text.len()) {
        (0x17, 13) => {
            let year: i64 = text.get(..2)?.parse().ok()?;
            format!("{}{text}", if year < 50 { "20" } else { "19" })
        }
        (0x18, 15) => text.to_string(),
        _ => return None,
    };
    let part = |a: usize, b: usize| full.get(a..b);
    let rfc = format!(
        "{}-{}-{}T{}:{}:{}{}",
        part(0, 4)?,
        part(4, 6)?,
        part(6, 8)?,
        part(8, 10)?,
        part(10, 12)?,
        part(12, 14)?,
        full.get(14..).filter(|z| *z == "Z")?
    );
    crate::timefmt::parse_rfc3339(&rfc)
}

/// An ECDSA signature as X.509 holds it (DER: the integers `r` and `s`), from `r` and `s`
/// side by side as the system makes them.
fn ecdsa_der(raw: &[u8; 64]) -> Vec<u8> {
    let (r, s) = raw.split_at(32);
    seq(&[integer(r), integer(s)])
}

/// A key's id (RFC 7093: the first 160 bits of its public key's SHA-256).
fn key_id(point: &[u8]) -> Result<[u8; 20], String> {
    let hash = os::sha256(point)?;
    let mut id = [0u8; 20];
    for (to, from) in id.iter_mut().zip(hash) {
        *to = from;
    }
    Ok(id)
}

/// A new serial number: 128 random bits, positive, with no leading zero.
fn serial() -> Result<[u8; 16], String> {
    let mut serial = [0u8; 16];
    os::random(&mut serial)?;
    if let Some(first) = serial.first_mut() {
        *first = (*first & 0x7f) | 0x40;
    }
    Ok(serial)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What a certificate holds.
struct Fields<'a> {
    serial: [u8; 16],
    issuer: &'a [u8],
    subject: &'a [u8],
    not_before: i64,
    not_after: i64,
    point: &'a [u8; 65],
    /// The OID, whether it's critical, and the value (DER).
    extensions: Vec<(&'static [u8], bool, Vec<u8>)>,
}

/// The certificate: its fields, signed by `sign` (ECDSA with SHA-256).
fn certificate(fields: &Fields<'_>, sign: impl FnOnce(&[u8]) -> Result<[u8; 64], String>) -> Result<Vec<u8>, String> {
    let algorithm = seq(&[der(0x06, OID_ECDSA_SHA256)]);
    let public_key = seq(&[
        seq(&[der(0x06, OID_EC_PUBLIC_KEY), der(0x06, OID_P256)]),
        der(0x03, &[&[0u8][..], fields.point].concat()),
    ]);
    let extensions: Vec<Vec<u8>> = fields
        .extensions
        .iter()
        .map(|(oid, critical, value)| {
            let mut parts = vec![der(0x06, oid)];
            if *critical {
                parts.push(der(0x01, &[0xff]));
            }
            parts.push(der(0x04, value));
            seq(&parts)
        })
        .collect();
    let tbs = seq(&[
        der(0xa0, &der(0x02, &[2])),
        integer(&fields.serial),
        algorithm.clone(),
        fields.issuer.to_vec(),
        seq(&[time(fields.not_before), time(fields.not_after)]),
        fields.subject.to_vec(),
        public_key,
        der(0xa3, &seq(&extensions)),
    ]);
    let signature = ecdsa_der(&sign(&tbs)?);
    Ok(seq(&[tbs, algorithm, der(0x03, &[&[0u8][..], &signature].concat())]))
}

/// A new CA for the key with the public key `point`, valid from a day before `now` (a
/// phone's clock may be behind) for [`CA_VALID_DAYS`], signed by its own key.
fn ca(
    point: &[u8; 65],
    serial: [u8; 16],
    now: i64,
    sign: impl FnOnce(&[u8]) -> Result<[u8; 64], String>,
) -> Result<Vec<u8>, String> {
    let id = key_id(point)?;
    // Its id in the name too: a phone that still has an earlier one tells them apart.
    let subject = name(CA_NAME, Some(&hex(id.get(..8).unwrap_or_default())));
    let fields = Fields {
        serial,
        issuer: &subject,
        subject: &subject,
        not_before: now - DAY,
        not_after: now + CA_VALID_DAYS * DAY,
        point,
        extensions: vec![
            // CA, and none below it (path length 0).
            (OID_BASIC_CONSTRAINTS, true, seq(&[der(0x01, &[0xff]), der(0x02, &[0])])),
            // keyCertSign and cRLSign (bits 5 and 6; one bit unused).
            (OID_KEY_USAGE, true, der(0x03, &[0x01, 0x06])),
            (OID_SUBJECT_KEY_ID, false, der(0x04, &id)),
        ],
    };
    certificate(&fields, sign)
}

/// A new server certificate for `names` and the key with the public key `point`, signed
/// by the CA `issuer` (parsed): valid from a day before `now` for [`VALID_DAYS`], but no
/// longer than the CA.
fn server(
    point: &[u8; 65],
    serial: [u8; 16],
    issuer: &Parsed<'_>,
    names: &[AltName],
    now: i64,
    sign: impl FnOnce(&[u8]) -> Result<[u8; 64], String>,
) -> Result<Vec<u8>, String> {
    let ca_id = issuer.extension(OID_SUBJECT_KEY_ID).and_then(|e| read(e.value)).map(|(_, id, _)| id);
    let ca_id = ca_id.ok_or("the CA has no key id")?;
    let subject = name(NAME, None);
    let fields = Fields {
        serial,
        issuer: issuer.subject,
        subject: &subject,
        not_before: (now - DAY).max(issuer.not_before),
        not_after: (now + VALID_DAYS * DAY).min(issuer.not_after),
        point,
        extensions: vec![
            (OID_SUBJECT_ALT_NAME, false, alt_names(names)),
            // Not a CA.
            (OID_BASIC_CONSTRAINTS, true, seq(&[])),
            // digitalSignature (bit 0; seven bits unused).
            (OID_KEY_USAGE, true, der(0x03, &[0x07, 0x80])),
            (OID_EXTENDED_KEY_USAGE, false, seq(&[der(0x06, OID_SERVER_AUTH)])),
            (OID_AUTHORITY_KEY_ID, false, seq(&[der(0x80, ca_id)])),
        ],
    };
    certificate(&fields, sign)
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

/// The whole value (tag and length too) at the start of `data`, and what follows it.
fn read_whole(data: &[u8]) -> Option<(&[u8], &[u8])> {
    let (_, _, after) = read(data)?;
    Some((data.get(..data.len() - after.len())?, after))
}

/// The next value of `data` if it has the tag `want`: its content, and what follows.
fn expect(data: &[u8], want: u8) -> Option<(&[u8], &[u8])> {
    let (tag, content, after) = read(data)?;
    (tag == want).then_some((content, after))
}

/// An extension of a certificate.
#[derive(Debug, PartialEq, Eq)]
pub struct Extension<'a> {
    pub oid: &'a [u8],
    pub critical: bool,
    pub value: &'a [u8],
}

/// A certificate, read back: what Trayward makes (ECDSA P-256, version 3).
#[derive(Debug)]
pub struct Parsed<'a> {
    /// What's signed (DER, whole).
    pub tbs: &'a [u8],
    pub serial: &'a [u8],
    /// The issuer's and the subject's names (DER, whole).
    pub issuer: &'a [u8],
    pub subject: &'a [u8],
    /// Valid from and until (unix seconds).
    pub not_before: i64,
    pub not_after: i64,
    /// The public key: an uncompressed point.
    pub point: &'a [u8],
    pub extensions: Vec<Extension<'a>>,
    /// The signature (DER: `r` and `s`).
    pub signature: &'a [u8],
}

impl Parsed<'_> {
    /// The extension `oid`, if it has it.
    pub fn extension(&self, oid: &[u8]) -> Option<&Extension<'_>> {
        self.extensions.iter().find(|e| e.oid == oid)
    }

    /// The names it's valid for.
    pub fn names(&self) -> Vec<AltName> {
        self.extension(OID_SUBJECT_ALT_NAME).and_then(|e| read_alt_names(e.value)).unwrap_or_default()
    }

    /// Its key's id, or (`authority`) its issuer's.
    pub fn key_id(&self, authority: bool) -> Option<&[u8]> {
        if authority {
            let (inner, _) = expect(self.extension(OID_AUTHORITY_KEY_ID)?.value, 0x30)?;
            expect(inner, 0x80).map(|(id, _)| id)
        } else {
            expect(self.extension(OID_SUBJECT_KEY_ID)?.value, 0x04).map(|(id, _)| id)
        }
    }
}

/// Reads a certificate (DER); `None` if it isn't one this module could have made.
pub fn parse(der: &[u8]) -> Option<Parsed<'_>> {
    let (cert, rest) = expect(der, 0x30)?;
    if !rest.is_empty() {
        return None;
    }
    let (tbs, rest) = read_whole(cert)?;
    let (tbs_content, _) = expect(tbs, 0x30)?;
    let (_, rest) = expect(rest, 0x30)?;
    let (signature, rest) = expect(rest, 0x03)?;
    let signature = signature.strip_prefix(&[0])?;
    if !rest.is_empty() {
        return None;
    }
    let (version, rest) = expect(tbs_content, 0xa0)?;
    if version != [0x02, 0x01, 0x02] {
        return None;
    }
    let (serial, rest) = expect(rest, 0x02)?;
    let (_, rest) = expect(rest, 0x30)?;
    let (issuer, rest) = read_whole(rest).filter(|(name, _)| name.first() == Some(&0x30))?;
    let (validity, rest) = expect(rest, 0x30)?;
    let (from_tag, from, after) = read(validity)?;
    let (until_tag, until, _) = read(after)?;
    let (subject, rest) = read_whole(rest).filter(|(name, _)| name.first() == Some(&0x30))?;
    let (key_info, rest) = expect(rest, 0x30)?;
    let (_, after) = expect(key_info, 0x30)?;
    let (key, _) = expect(after, 0x03)?;
    let point = key.strip_prefix(&[0])?;
    let mut extensions = Vec::new();
    if let Some((wrapped, _)) = expect(rest, 0xa3) {
        let (mut list, _) = expect(wrapped, 0x30)?;
        while !list.is_empty() {
            let (one, after) = expect(list, 0x30)?;
            let (oid, mut fields) = expect(one, 0x06)?;
            let mut critical = false;
            if let Some((flag, after)) = expect(fields, 0x01) {
                critical = flag == [0xff];
                fields = after;
            }
            let (value, _) = expect(fields, 0x04)?;
            extensions.push(Extension { oid, critical, value });
            list = after;
        }
    }
    Some(Parsed {
        tbs,
        serial,
        issuer,
        subject,
        not_before: read_time(from_tag, from)?,
        not_after: read_time(until_tag, until)?,
        point,
        extensions,
        signature,
    })
}

/// A SHA-256 fingerprint as people compare it: `AB:CD:…`.
pub fn fingerprint_text(sha256: &[u8; 32]) -> String {
    sha256.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// The web companion's certificates: the CA (what a phone installs) and the server's (what
/// the handshake sends), with keys that stay on this PC.
pub struct Certificate {
    ca: Stored,
    server: Stored,
    sha256: [u8; 32],
    server_sha256: [u8; 32],
}

impl Certificate {
    fn new(ca: Stored, server: Stored) -> Result<Self, String> {
        let sha256 = os::sha256(ca.der())?;
        let server_sha256 = os::sha256(server.der())?;
        Ok(Self { ca, server, sha256, server_sha256 })
    }

    /// The CA as DER: what a phone installs (`/certificate.crt`).
    pub fn ca_der(&self) -> &[u8] {
        self.ca.der()
    }

    /// The CA's SHA-256 fingerprint: what the user compares. It stays the same when the
    /// server's certificate is made again.
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    /// Until when the CA is valid (unix seconds).
    pub fn ca_not_after(&self) -> i64 {
        self.ca.not_after()
    }

    /// The server's certificate as DER: what the handshake sends.
    pub fn der(&self) -> &[u8] {
        self.server.der()
    }

    /// The server certificate's SHA-256 fingerprint: what a browser that doesn't trust the
    /// CA shows on its warning (the handshake sends only the server's certificate). It
    /// changes whenever the server's certificate is made again.
    pub fn server_sha256(&self) -> [u8; 32] {
        self.server_sha256
    }

    /// Until when the server's certificate is valid (unix seconds).
    pub fn not_after(&self) -> i64 {
        self.server.not_after()
    }

    /// The names the server's certificate is valid for.
    pub fn names(&self) -> Vec<AltName> {
        parse(self.server.der()).map(|p| p.names()).unwrap_or_default()
    }

    /// Whether it's valid for all of `hosts` and `addresses` (when the PC's addresses
    /// change, [`get_or_create`] makes a new one).
    pub fn covers(&self, hosts: &[String], addresses: &[IpAddr]) -> bool {
        let has = self.names();
        names(hosts, addresses).iter().all(|n| has.contains(n))
    }

    /// The server's certificate, for TLS.
    pub(crate) fn stored(&self) -> &Stored {
        &self.server
    }
}

/// The certificates in `store`, made anew where needed:
///
/// - a new CA (and so a new server certificate) when there's none or it runs out within
///   [`RENEW_DAYS`]: every phone has to trust the new one;
/// - a new server certificate, signed by the same CA, when there's none, it runs out
///   within [`RENEW_DAYS`], it doesn't name all of `hosts` and `addresses`, or it isn't
///   the CA's: a phone that trusts the CA trusts it too.
///
/// What they replace is removed with its key.
pub fn get_or_create(store: &str, hosts: &[String], addresses: &[IpAddr], now: i64) -> Result<Certificate, String> {
    let ca = match os::cert::load(store, CA_NAME)? {
        Some(ca) if ca.not_after() - now >= RENEW_DAYS * DAY && parse(ca.der()).is_some() => ca,
        _ => {
            os::cert::delete_store(store)?;
            make_ca(store, now)?
        }
    };
    let wanted = names(hosts, addresses);
    let server = match os::cert::load(store, NAME)? {
        Some(server) if fits(&server, &ca, &wanted, now) => server,
        _ => issue(store, &ca, &wanted, now)?,
    };
    os::cert::prune(store, NAME, &server)?;
    os::cert::prune(store, CA_NAME, &ca)?;
    Certificate::new(ca, server)
}

/// Whether `server` can go on: valid for [`RENEW_DAYS`] more, signed by `ca`, for all of
/// `wanted`.
fn fits(server: &Stored, ca: &Stored, wanted: &[AltName], now: i64) -> bool {
    let (Some(server_der), Some(ca_der)) = (parse(server.der()), parse(ca.der())) else { return false };
    let has = server_der.names();
    server.not_after() - now >= RENEW_DAYS * DAY
        && server_der.issuer == ca_der.subject
        && server_der.key_id(true).is_some_and(|id| ca_der.key_id(false) == Some(id))
        && wanted.iter().all(|n| has.contains(n))
}

/// A new CA, kept in `store`.
fn make_ca(store: &str, now: i64) -> Result<Stored, String> {
    let key = os::cert::new_key(CA_NAME)?;
    let der = ca(&key.public_point()?, serial()?, now, |tbs| key.sign(tbs))?;
    os::cert::keep(store, &der, key, CA_NAME)
}

/// A new server certificate for `names`, signed by `ca`, kept in `store`.
fn issue(store: &str, ca: &Stored, names: &[AltName], now: i64) -> Result<Stored, String> {
    let issuer = parse(ca.der()).ok_or("the CA can't be read")?;
    let key = os::cert::new_key(NAME)?;
    let der = server(&key.public_point()?, serial()?, &issuer, names, now, |tbs| ca.sign(tbs))?;
    os::cert::keep(store, &der, key, NAME)
}

/// A new CA and server certificate in place of the old ones: every phone has to trust
/// the new CA (one that installed the old one installs the new one).
pub fn renew(store: &str, hosts: &[String], addresses: &[IpAddr], now: i64) -> Result<Certificate, String> {
    os::cert::delete_store(store)?;
    get_or_create(store, hosts, addresses, now)
}

/// Removes the certificates and their keys (when the web companion is switched off for good).
pub fn delete(store: &str) -> Result<(), String> {
    os::cert::delete_store(store)
}

/// For tests of the system's certificates (`os::cert`).
#[cfg(test)]
#[cfg(windows)]
pub(crate) mod testing {
    /// A CA's certificate for `key`, valid until `not_after`.
    pub fn self_signed(key: &crate::os::cert::NewKey, not_after: i64) -> Vec<u8> {
        let now = not_after - super::CA_VALID_DAYS * super::DAY;
        super::ca(&key.public_point().unwrap(), super::serial().unwrap(), now, |tbs| key.sign(tbs)).unwrap()
    }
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
    fn integers_times_and_signatures() {
        assert_eq!(integer(&[0, 0, 5]), [2, 1, 5]);
        assert_eq!(integer(&[0, 0x80]), [2, 2, 0, 0x80]);
        assert_eq!(integer(&[0x81, 1]), [2, 3, 0, 0x81, 1]);
        assert_eq!(integer(&[0, 0]), [2, 1, 0]);
        assert_eq!(integer(&[]), [2, 1, 0]);
        let mut raw = [0u8; 64];
        raw[0] = 0x80;
        raw[63] = 1;
        let sig = ecdsa_der(&raw);
        assert_eq!(sig.get(..5), Some(&[0x30, 0x26, 0x02, 0x21, 0x00][..]));
        assert!(sig.ends_with(&[0x02, 0x01, 0x01]));
        // 2026-12-03 12:00:00 UTC and 2050-01-01: UTCTime, then GeneralizedTime.
        assert_eq!(time(1_796_299_200), b"\x17\x0d261203120000Z");
        assert_eq!(time(2_524_608_000), b"\x18\x0f20500101000000Z");
        assert_eq!(time(-631_152_000), der(0x17, b"500101000000Z"));
        for unix in [1_796_299_200, 2_524_608_000, -631_152_000, 0] {
            let t = time(unix);
            assert_eq!(read(&t).and_then(|(tag, c, _)| read_time(tag, c)), Some(unix), "{unix}");
        }
        assert_eq!(read_time(0x17, b"991231235959Z"), Some(946_684_799));
        for (tag, bad) in [
            (0x17, &b"2612031200Z"[..]),
            (0x18, b"261203120000Z"),
            (0x17, b"26120312000aZ"),
            (0x17, b"261203120000X"),
            (0x04, b"261203120000Z"),
            (0x17, b"\xff"),
        ] {
            assert_eq!(read_time(tag, bad), None, "{bad:?}");
        }
    }

    /// A key that isn't one: a made-up point, a fixed signature.
    const POINT: [u8; 65] = [4; 65];

    fn fake_sign(_: &[u8]) -> Result<[u8; 64], String> {
        Ok([0x11; 64])
    }

    #[test]
    fn the_ca_says_what_it_may_do() {
        let now = 1_796_299_200;
        let der = ca(&POINT, [0x40; 16], now, fake_sign).unwrap();
        let ca = parse(&der).unwrap();
        assert_eq!(ca.issuer, ca.subject);
        assert_eq!((ca.not_before, ca.not_after), (now - DAY, now + 730 * DAY));
        assert_eq!(ca.serial, [0x40; 16]);
        assert_eq!(ca.point, POINT);
        assert_eq!(ca.signature, ecdsa_der(&[0x11; 64]));
        let id = key_id(&POINT).unwrap();
        let unit = hex(&id[..8]);
        assert_eq!(ca.subject, name(CA_NAME, Some(&unit)));
        assert!(String::from_utf8_lossy(ca.subject).contains("Trayward local CA"));
        let ext = |oid| ca.extension(oid).map(|e| (e.critical, e.value.to_vec()));
        assert_eq!(ext(OID_BASIC_CONSTRAINTS), Some((true, b"\x30\x06\x01\x01\xff\x02\x01\x00".to_vec())));
        assert_eq!(ext(OID_KEY_USAGE), Some((true, b"\x03\x02\x01\x06".to_vec())));
        assert_eq!(ca.key_id(false), Some(&id[..]));
        assert_eq!(ca.extensions.len(), 3);
        assert!(ca.extension(OID_EXTENDED_KEY_USAGE).is_none() && ca.key_id(true).is_none());
        // A failed signature: no certificate.
        assert!(super::ca(&POINT, [0x40; 16], now, |_| Err("no".into())).is_err());
    }

    #[test]
    fn the_server_certificate_is_the_cas_and_no_ca() {
        let now = 1_796_299_200;
        let ca_der = ca(&POINT, [0x40; 16], now, fake_sign).unwrap();
        let issuer = parse(&ca_der).unwrap();
        let all = names(&["desk-pc".into()], &[ip("192.168.1.20")]);
        let mut point = POINT;
        point[1] = 5;
        let der = server(&point, [0x41; 16], &issuer, &all, now, fake_sign).unwrap();
        let cert = parse(&der).unwrap();
        assert_eq!(cert.issuer, issuer.subject);
        assert_eq!(cert.subject, name(NAME, None));
        assert_eq!((cert.not_before, cert.not_after), (now - DAY, now + 397 * DAY));
        assert_eq!(cert.names(), all);
        assert_eq!(cert.key_id(true), issuer.key_id(false));
        assert!(cert.key_id(false).is_none());
        let ext = |oid| cert.extension(oid).map(|e| (e.critical, e.value.to_vec()));
        assert_eq!(ext(OID_BASIC_CONSTRAINTS), Some((true, b"\x30\x00".to_vec())));
        assert_eq!(ext(OID_KEY_USAGE), Some((true, b"\x03\x02\x07\x80".to_vec())));
        assert_eq!(
            ext(OID_EXTENDED_KEY_USAGE),
            Some((false, b"\x30\x0a\x06\x08\x2b\x06\x01\x05\x05\x07\x03\x01".to_vec()))
        );
        assert_eq!(ext(OID_SUBJECT_ALT_NAME).map(|e| e.0), Some(false));
        // Never past the CA, never before it.
        let late = server(&point, [0x41; 16], &issuer, &all, now + 3600 * DAY, fake_sign).unwrap();
        assert_eq!(parse(&late).unwrap().not_after, issuer.not_after);
        let early = server(&point, [0x41; 16], &issuer, &all, now - DAY, fake_sign).unwrap();
        assert_eq!(parse(&early).unwrap().not_before, issuer.not_before);
        // A CA without a key id signs nothing.
        let mut bare = parse(&ca_der).unwrap();
        bare.extensions.clear();
        assert!(server(&point, [0x41; 16], &bare, &all, now, fake_sign).is_err());
    }

    #[test]
    fn reads_only_certificates() {
        let der = ca(&POINT, [0x40; 16], 1_796_299_200, fake_sign).unwrap();
        assert!(parse(&der).is_some());
        // Every cut is refused, and so is anything after it.
        for len in 0..der.len() {
            assert!(parse(der.get(..len).unwrap()).is_none(), "{len}");
        }
        assert!(parse(&[der.as_slice(), &[0]].concat()).is_none());
        // Without extensions: read, with none.
        let fields = Fields {
            serial: [0x40; 16],
            issuer: &name("x", None),
            subject: &name("x", None),
            not_before: 0,
            not_after: 1,
            point: &POINT,
            extensions: vec![],
        };
        let plain = certificate(&fields, fake_sign).unwrap();
        assert!(parse(&plain).is_some_and(|p| p.extensions.is_empty() && p.names().is_empty()));
        // Another version, or another value where one is expected: refused.
        let mut v2 = der.clone();
        let at = v2.windows(5).position(|w| w == [0xa0, 0x03, 0x02, 0x01, 0x02]).unwrap();
        v2[at + 4] = 1;
        assert!(parse(&v2).is_none());
        let mut tagged = der.clone();
        tagged[at + 5] = 0x04;
        assert!(parse(&tagged).is_none());
        // One OpenSSL made (an ECDSA certificate that signs itself): read the same way.
        let openssl = parse(include_bytes!("../../../fuzz/seeds/web/certificate.der")).unwrap();
        assert_eq!(openssl.issuer, openssl.subject);
        assert_eq!((openssl.point.len(), openssl.not_after), (65, 4_949_630_704));
        assert!(openssl.extension(OID_BASIC_CONSTRAINTS).is_some_and(|e| e.critical));
        assert_eq!(fingerprint_text(&[0xab; 32]).len(), 32 * 3 - 1);
        assert!(fingerprint_text(&[0x0f; 32]).starts_with("0F:0F:"));
    }

    /// Made, kept, found again, made again where needed, and removed, in a store of the
    /// test's own; the chain checked as Windows checks a server's, trusting only the CA.
    #[cfg(windows)]
    #[test]
    fn keeps_its_ca_and_makes_the_server_certificate_again() {
        use crate::os::cert::testing::{TestStore, key_exists, key_of, verify};
        let store = TestStore::new("web");
        let now = crate::os::now_ms() / 1000;
        let hosts = ["desk-pc".to_string()];
        let lan = [ip("192.168.1.20")];
        let first = get_or_create(&store.0, &hosts, &lan, now).unwrap();
        assert_eq!(first.sha256(), crate::os::sha256(first.ca_der()).unwrap());
        assert_eq!(first.server_sha256(), crate::os::sha256(first.der()).unwrap());
        assert!(first.covers(&hosts, &lan) && first.covers(&[], &[]));
        assert!(!first.covers(&hosts, &[ip("192.168.1.21")]));
        assert_eq!(first.names().len(), 4);
        assert!((first.not_after() - (now + 397 * DAY)).abs() < 5);
        assert!((first.ca_not_after() - (now + 730 * DAY)).abs() < 5);
        // Signed as it says: a chain Windows trusts, with only the CA as a root.
        for host in ["localhost", "desk-pc", "192.168.1.20", "127.0.0.1"] {
            assert_eq!(verify(first.der(), &[], first.ca_der(), host), Ok(first.sha256()), "{host}");
        }
        assert!(verify(first.der(), &[], first.ca_der(), "other-pc").is_err());
        assert!(verify(first.ca_der(), &[], first.ca_der(), "localhost").is_err(), "the CA is no server");
        let server_key = key_of(&store.0, first.der()).unwrap();
        let ca_key = key_of(&store.0, first.ca_der()).unwrap();
        // Found again: the same.
        let again = get_or_create(&store.0, &[], &[], now).unwrap();
        assert_eq!((again.sha256(), again.der()), (first.sha256(), first.der()));
        // A new address: a new server certificate from the same CA; the old one is gone.
        let moved = get_or_create(&store.0, &hosts, &[ip("192.168.1.21")], now).unwrap();
        assert_eq!((moved.sha256(), moved.ca_der()), (first.sha256(), first.ca_der()));
        assert_ne!(moved.der(), first.der());
        assert!(moved.covers(&hosts, &[ip("192.168.1.21")]));
        assert_eq!(verify(moved.der(), &[], first.ca_der(), "192.168.1.21"), Ok(first.sha256()));
        assert!(!key_exists(&server_key) && key_exists(&ca_key));
        // Running out soon: the same again.
        let later = get_or_create(&store.0, &hosts, &[ip("192.168.1.21")], now + 370 * DAY).unwrap();
        assert_eq!(later.sha256(), first.sha256());
        assert_ne!(later.der(), moved.der());
        // The CA running out: a new one, and a new server certificate with it.
        let old_ca = get_or_create(&store.0, &hosts, &lan, now + 3630 * DAY).unwrap();
        assert_ne!(old_ca.sha256(), first.sha256());
        assert!(!key_exists(&ca_key));
        // Renewed: a new CA.
        let renewed = renew(&store.0, &hosts, &lan, now).unwrap();
        assert_ne!(renewed.sha256(), old_ca.sha256());
        assert!(verify(renewed.der(), &[], first.ca_der(), "localhost").is_err(), "not the old CA's");
        assert_eq!(verify(renewed.der(), &[], renewed.ca_der(), "localhost"), Ok(renewed.sha256()));
        let keys = [key_of(&store.0, renewed.der()).unwrap(), key_of(&store.0, renewed.ca_der()).unwrap()];
        delete(&store.0).unwrap();
        assert!(os::cert::load(&store.0, CA_NAME).unwrap().is_none());
        assert!(keys.iter().all(|k| !key_exists(k)));
    }
}
