//! The web companion on the app's side: what the settings and the pairing window show
//! of it, and the demo's made-up companion, which never listens and never touches the
//! certificate store. The page it serves is `web_page.rs`; the server, where it listens
//! and when, is the core's (`trayward_core::web`, `companion.rs`); the app talks to it in
//! `app/web.rs`.

use crate::i18n::{f, t};
use crate::pair_window::{self, Shown};
use crate::settings_window::{ActivityRow, DeviceRow, Status, Tone};
use crate::web::activity::{Activity, Entry, Kind};
use crate::web::cert::fingerprint_text;
use crate::web::companion::{CertInfo, Code, Failure, Phase, Report, State, base_url, pair_url};
use crate::web::pairing::{Asking, Device};
use std::net::{IpAddr, SocketAddr};

/// How the web companion stands, for its page's Address card: where it listens, or why
/// it doesn't, in its tone.
pub fn status(state: &State) -> Status {
    match &state.phase {
        Phase::Off | Phase::Starting => Status::new(Tone::Busy, t("Starting…")),
        Phase::Listening(bound) => {
            let urls: Vec<String> = bound.iter().map(|a| base_url(a.ip(), a.port())).collect();
            Status::new(Tone::Good, f("Listening on {0}", &[&urls.join(", ")]))
        }
        Phase::NoNetwork if !state.public.is_empty() => {
            Status::new(Tone::Warn, t("Public network only: not listening. Make it private in Windows' settings."))
        }
        Phase::NoNetwork if !state.global.is_empty() => {
            Status::new(Tone::Warn, t("Only addresses reachable from the internet: not listening"))
        }
        Phase::NoNetwork => Status::new(Tone::Warn, t("No private network: not listening")),
        Phase::Failed(Failure::PortTaken(port)) => Status::bad(f("Port {0} is taken: choose another", &[port])),
        Phase::Failed(Failure::Listen(e)) => Status::bad(f("Can't listen: {0}", &[e])),
        Phase::Failed(Failure::Certificate(e)) => Status::bad(f("The certificate can't be made: {0}", &[e])),
    }
}

/// Whether a phone can pair now: it listens, with a certificate.
pub fn listening(state: &State) -> bool {
    matches!(state.phase, Phase::Listening(_)) && state.cert.is_some()
}

/// The paired devices as the settings list them, the newest first: name, when paired
/// (a date), when last seen (how long ago).
pub fn device_rows(devices: &[Device], now_ms: i64) -> Vec<DeviceRow> {
    let mut sorted: Vec<&Device> = devices.iter().collect();
    sorted.sort_by_key(|d| std::cmp::Reverse(d.paired_at));
    sorted
        .into_iter()
        .map(|d| DeviceRow {
            id: d.id.clone(),
            name: phone(&d.name),
            paired: trayward_core::os::local_date(d.paired_at / 1000),
            seen: seen((now_ms - d.last_seen.max(d.paired_at)) / 1000),
            may_send: d.may_send,
            sent: (d.last_sent > 0).then(|| sent((now_ms - d.last_sent).max(0) / 1000)),
        })
        .collect()
}

/// The activity log as the settings list it, the newest first: who did what (a headline in
/// the words of the PC's bubbles), and when, in which session, why not, how often; in its tone.
pub fn activity_rows(log: &Activity, now_ms: i64) -> Vec<ActivityRow> {
    log.newest().map(|e| activity_row(e, now_ms)).collect()
}

fn activity_row(e: &Entry, now_ms: i64) -> ActivityRow {
    let device = phone(&e.device);
    let headline = match (e.kind, e.done) {
        (Kind::Sent, true) => f("{0} sent: {1}", &[&device, &e.what]),
        (Kind::Sent, false) => f("{0}'s text wasn't sent: {1}", &[&device, &e.what]),
        (Kind::Answered, true) => f("{0} answered: {1}", &[&device, &e.what]),
        (Kind::Answered, false) => f("{0}'s answer wasn't given: {1}", &[&device, &e.what]),
        (Kind::Stopped, true) => f("{0} stopped the turn", &[&device]),
        (Kind::Stopped, false) => f("{0} couldn't stop the turn", &[&device]),
        (Kind::WrongPin, _) => match e.what.parse::<u32>() {
            Ok(1) => f("{0} sent a wrong PIN: 1 try left", &[&device]),
            Ok(left) => f("{0} sent a wrong PIN: {1} tries left", &[&device, &left]),
            Err(_) => f("{0} sent a wrong PIN", &[&device]),
        },
        // How many wrong PINs it took then, if logged; else today's number.
        (Kind::SendTaken, _) => {
            let tries = e.what.parse::<u32>().unwrap_or(crate::web::send::PIN_TRIES);
            f("{0} may no longer send text: {1} wrong PINs", &[&device, &tries])
        }
        (Kind::Pair, true) => f("{0} asked to pair: allowed on the PC", &[&device]),
        (Kind::Pair, false) => f("{0} asked to pair and wasn't", &[&device]),
        (Kind::Other, _) => f("{0}: something a newer version of Trayward logged", &[&device]),
    };
    let when =
        format!("{} {}", trayward_core::os::local_date(e.at / 1000), trayward_core::os::local_time(e.at / 1000, false));
    let mut parts = vec![when];
    // A minute old at most; one from the future (the clock was set back) has its time.
    if (0..60_000).contains(&(now_ms - e.at)) {
        parts[0] = t("just now").to_string();
    }
    if !e.session.is_empty() {
        parts.push(e.session.clone());
    }
    if !e.from.is_empty() {
        parts.push(f("from {0}", &[&e.from]));
    }
    if !e.why.is_empty() {
        parts.push(e.why.clone());
    }
    if e.count > 1 {
        // The same day: its time; since another day: with its date.
        let (first, at) = (e.first / 1000, e.at / 1000);
        let date = trayward_core::os::local_date(first);
        let since = if date == trayward_core::os::local_date(at) {
            trayward_core::os::local_time(first, false)
        } else {
            format!("{date} {}", trayward_core::os::local_time(first, false))
        };
        parts.push(f("{0} times since {1}", &[&e.count, &since]));
    }
    let tone = match (e.kind, e.done) {
        (Kind::WrongPin | Kind::SendTaken, _) => Tone::Bad,
        (Kind::Other, _) => Tone::Info,
        (_, true) => Tone::Good,
        (_, false) => Tone::Warn,
    };
    ActivityRow { headline, detail: parts.join(" · "), tone }
}

/// A device's name, or "A phone" when it gave none.
fn phone(name: &str) -> String {
    if name.is_empty() { t("A phone").to_string() } else { name.to_string() }
}

/// When a device was last seen, `secs` ago: "seen just now", "seen 4m ago".
fn seen(secs: i64) -> String {
    if secs < 60 { t("seen just now").to_string() } else { f("seen {0} ago", &[&crate::timefmt::ago(secs)]) }
}

/// When a device last sent text, `secs` ago: "sent just now", "sent 4m ago" (`ago` says
/// "now" under a minute, which "sent {0} ago" can't take).
fn sent(secs: i64) -> String {
    if secs < 60 { t("sent just now").to_string() } else { f("sent {0} ago", &[&crate::timefmt::ago(secs)]) }
}

/// The CA's fingerprint and until when it's valid, for the Certificate card.
/// The fingerprint's first and last four bytes (the pairing window shows all of it), the
/// date with its year.
pub fn cert_line(cert: Option<&CertInfo>) -> Option<(String, String)> {
    cert.map(|c| {
        let full = fingerprint_text(&c.ca_sha256);
        let short = match (full.get(..11), full.get(full.len().saturating_sub(11)..)) {
            (Some(first), Some(last)) => format!("{first}…{last}"),
            _ => full.clone(),
        };
        (short, local_date_with_year(c.ca_not_after))
    })
}

/// The local date of `unix` with its year: the year of the same local day (near New Year,
/// UTC's can be another).
fn local_date_with_year(unix: i64) -> String {
    let local = unix + crate::timefmt::utc_offset(unix);
    let year = crate::timefmt::rfc3339(local).get(..4).unwrap_or_default().to_string();
    format!("{} {year}", trayward_core::os::local_date(unix))
}

/// Where pairing stands while the pairing window is open.
#[derive(Clone, Debug, PartialEq)]
pub enum Pairing {
    /// Asked the server for a code.
    Making,
    Ready(Code),
    /// A phone sent the code and asks to pair.
    Asking(Code, Asking),
    /// Allowed: the phone takes its key (its name) at its next look, by `until` (unix ms).
    Allowed {
        name: String,
        until: i64,
    },
    Denied,
    /// The phone stopped asking before the user answered (it ran out).
    RanOut,
    Failed(String),
    /// A phone paired: its name.
    Paired(String),
}

/// How long an allowed phone has at least to take its key: it looks every second or two.
/// The core keeps the request until then, or until it would have run out if that's later
/// (`Pairing::answer`).
const ALLOWED_MS: i64 = 60_000;

/// Where pairing stands after the PC's user answered the phone asking (at `now_ms`); the
/// same when none asks.
pub fn answered(pairing: Pairing, allow: bool, now_ms: i64) -> Pairing {
    match pairing {
        Pairing::Asking(_, asking) if allow => {
            Pairing::Allowed { name: asking.name, until: asking.expires.max(now_ms + ALLOWED_MS) }
        }
        Pairing::Asking(..) => Pairing::Denied,
        other => other,
    }
}

/// What the pairing window shows of `pairing` at `now_ms`.
pub fn pair_model(
    dark: bool,
    pairing: &Pairing,
    cert: Option<&CertInfo>,
    address: &str,
    now_ms: i64,
) -> pair_window::Model {
    let shown = match pairing {
        Pairing::Making => Shown::Making,
        Pairing::Ready(code) if code.expires_at > now_ms => {
            Shown::Code { url: code.url.clone(), left: (code.expires_at - now_ms + 999) / 1000 }
        }
        Pairing::Ready(_) => Shown::Expired,
        Pairing::Asking(_, asking) if asking.expires > now_ms => Shown::Asking {
            name: phone(&asking.name),
            from: asking.from.to_string(),
            check: asking.check.clone(),
            left: (asking.expires - now_ms + 999) / 1000,
        },
        Pairing::Allowed { name, until } if *until > now_ms => Shown::Allowed(phone(name)),
        Pairing::Asking(..) | Pairing::Allowed { .. } | Pairing::RanOut => Shown::Expired,
        Pairing::Denied => Shown::Denied,
        Pairing::Failed(why) => Shown::Failed(why.clone()),
        Pairing::Paired(name) => Shown::Paired(phone(name)),
    };
    // The code's own certificate, else what's known.
    let cert = match pairing {
        Pairing::Ready(code) | Pairing::Asking(code, _) => Some(code.cert),
        _ => cert.copied(),
    };
    let address = match pairing {
        Pairing::Ready(code) | Pairing::Asking(code, _) => code.address.clone(),
        _ => address.to_string(),
    };
    let print = |sha: Option<[u8; 32]>| sha.map(|s| fingerprint_text(&s)).unwrap_or_default();
    pair_window::Model {
        dark,
        shown,
        address,
        ca: print(cert.map(|c| c.ca_sha256)),
        server: print(cert.map(|c| c.server_sha256)),
    }
}

/// The name of a device in `devices` that isn't in `known` (it just paired), if any.
pub fn newly_paired(known: &[String], devices: &[Device]) -> Option<String> {
    devices.iter().find(|d| !known.contains(&d.id)).map(|d| phone(&d.name))
}

/// Where pairing stands after the companion's `report`, from `pairing` (`None`: the
/// window is closed), with `known` the devices paired before; and whether the code is to
/// be cancelled (a phone paired with it).
///
/// - It stopped listening while a code was asked for or shown, or a phone asked: the code
///   is no good.
/// - A phone that sent the code asks to pair: the user is asked; no longer asking (run out)
///   before the user answered, or the answer came too late for it: over.
/// - A device that wasn't there before, while a code is shown or a phone was allowed: it
///   paired with it.
/// - A code (or why there's none) while one was asked for, or in place of the one shown: the
///   server answers the app's asks in order, each new code cancelling the one before, so the
///   last reply is the code that's valid (asked twice, the first one shown was cancelled
///   already). One that comes after the window closed is dropped.
pub fn after(pairing: Option<Pairing>, report: &Report, known: &[String]) -> (Option<Pairing>, bool) {
    let stopped = || Pairing::Failed(t("The web companion isn't listening").to_string());
    match (pairing, report) {
        (
            Some(Pairing::Making | Pairing::Ready(_) | Pairing::Asking(..) | Pairing::Allowed { .. }),
            Report::State(s),
        ) if !listening(s) => (Some(stopped()), false),
        (Some(Pairing::Ready(code)), Report::Asking(Some(asking))) => {
            (Some(Pairing::Asking(code, asking.clone())), false)
        }
        (Some(Pairing::Asking(..)), Report::Asking(None)) => (Some(Pairing::RanOut), false),
        // Answered too late: the phone had stopped asking, so the answer changed nothing.
        (Some(Pairing::Allowed { .. } | Pairing::Denied), Report::Answered { counted: false, .. }) => {
            (Some(Pairing::RanOut), false)
        }
        (Some(pairing @ (Pairing::Ready(_) | Pairing::Allowed { .. })), Report::Devices(devices)) => {
            match newly_paired(known, devices) {
                Some(name) => (Some(Pairing::Paired(name)), true),
                None => (Some(pairing), false),
            }
        }
        (Some(Pairing::Making | Pairing::Ready(_)), Report::Code(Ok(code))) => {
            (Some(Pairing::Ready(code.clone())), false)
        }
        // The core's "not listening", in words of the app's; the system's reasons as they are.
        (Some(Pairing::Making | Pairing::Ready(_)), Report::Code(Err(why))) if why == "not listening" => {
            (Some(stopped()), false)
        }
        (Some(Pairing::Making | Pairing::Ready(_)), Report::Code(Err(why))) => {
            (Some(Pairing::Failed(why.clone())), false)
        }
        (pairing, _) => (pairing, false),
    }
}

/// The page's address while it listens (the one the QR code would have).
pub fn address(state: &State) -> String {
    match &state.phase {
        Phase::Listening(bound) => {
            crate::web::companion::main_address(bound).map(|a| base_url(a.ip(), a.port())).unwrap_or_default()
        }
        _ => String::new(),
    }
}

// ---------- the demo: made up, nothing listens ----------

/// The demo's made-up address.
pub const DEMO_ADDRESS: [u8; 4] = [192, 168, 1, 20];

/// The demo's companion: listening on a made-up address, with made-up certificates.
pub fn demo_state(port: u16) -> State {
    let at = SocketAddr::new(IpAddr::from(DEMO_ADDRESS), port);
    State { phase: Phase::Listening(vec![at]), public: Vec::new(), global: Vec::new(), cert: Some(demo_cert()) }
}

/// Made-up fingerprints, valid two years (the CA) and a year (the server's).
fn demo_cert() -> CertInfo {
    let mut ca = [0u8; 32];
    let mut server = [0u8; 32];
    for (i, (c, s)) in ca.iter_mut().zip(server.iter_mut()).enumerate() {
        *c = (i as u8).wrapping_mul(37).wrapping_add(0x3f);
        *s = (i as u8).wrapping_mul(53).wrapping_add(0xa1);
    }
    let now = trayward_core::os::now_ms() / 1000;
    CertInfo {
        ca_sha256: ca,
        ca_not_after: now + 730 * 86_400,
        server_sha256: server,
        server_not_after: now + 397 * 86_400,
    }
}

/// The demo's two made-up phones.
pub fn demo_devices(now_ms: i64) -> Vec<Device> {
    let day = 86_400_000;
    let phone = |id: &str, name: &str, paired: i64, seen: i64| Device {
        id: id.into(),
        name: name.into(),
        key_hash: String::new(),
        paired_at: now_ms - paired,
        last_seen: now_ms - seen,
        ..Device::default()
    };
    vec![phone("d1", "Pixel 9", 12 * day, 4 * 60_000), phone("d2", "iPad", 40 * day, 3 * day)]
}

/// The demo's made-up activity log: a few texts, an answer, a stop, a wrong PIN, a request
/// to pair.
pub fn demo_activity(now_ms: i64) -> Activity {
    let min = 60_000;
    let entry = |kind, ago: i64, done: bool| Entry { done, device: "Pixel 9".into(), ..Entry::new(kind, now_ms - ago) };
    let mut log = Activity::default();
    for e in [
        Entry { device: "iPad".into(), from: "192.168.1.31".into(), ..entry(Kind::Pair, 3 * 24 * 60 * min, true) },
        Entry { what: "2".into(), ..entry(Kind::WrongPin, 26 * 60 * min, false) },
        Entry {
            session: "web-shop".into(),
            what: "run the tests and fix what fails".into(),
            ..entry(Kind::Sent, 95 * min, true)
        },
        Entry {
            session: "web-shop".into(),
            what: "Yes · Bash command · npm test".into(),
            ..entry(Kind::Answered, 80 * min, true)
        },
        Entry {
            session: "api".into(),
            what: "also update the changelog".into(),
            why: t("The session was working on a turn, so nothing was typed.").into(),
            ..entry(Kind::Sent, 40 * min, false)
        },
        Entry { session: "api".into(), ..entry(Kind::Stopped, 12 * min, true) },
    ] {
        log.add(e, now_ms);
    }
    log
}

/// A made-up pairing code for the demo's QR code: it pairs nothing.
pub fn demo_code(port: u16, now_ms: i64) -> Code {
    let cert = demo_cert();
    let ip = IpAddr::from(DEMO_ADDRESS);
    Code {
        url: pair_url(ip, port, "demo-code-pairs-nothing"),
        address: base_url(ip, port),
        expires_at: now_ms + crate::web::pairing::CODE_MINUTES * 60_000,
        cert,
    }
}

/// For tests here and elsewhere: a code as the server would make it.
#[cfg(test)]
pub fn test_code(now_ms: i64) -> Code {
    Code {
        url: crate::web::companion::Wiped::new("https://192.168.1.20:47832/#pair=x&ca=00".into()),
        address: "https://192.168.1.20:47832".into(),
        expires_at: now_ms + 300_000,
        cert: CertInfo::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn says_where_it_listens_or_why_not() {
        i18n::set(Choice::English);
        let state = |phase: Phase, public: &[&str]| State {
            phase,
            public: public.iter().map(|ip| ip.parse().unwrap()).collect(),
            global: Vec::new(),
            cert: Some(CertInfo::default()),
        };
        let bound = vec!["192.168.1.20:47832".parse().unwrap(), "[fd00::20]:47832".parse().unwrap()];
        let listening = state(Phase::Listening(bound), &[]);
        assert_eq!(
            status(&listening),
            Status::new(Tone::Good, "Listening on https://192.168.1.20:47832, https://[fd00::20]:47832")
        );
        assert!(super::listening(&listening));
        assert_eq!(address(&listening), "https://192.168.1.20:47832");
        assert!(!super::listening(&State { cert: None, ..listening.clone() }));
        for (phase, public, tone, text) in [
            (Phase::Off, &[][..], Tone::Busy, "Starting…"),
            (Phase::Starting, &[], Tone::Busy, "Starting…"),
            (
                Phase::NoNetwork,
                &["172.20.0.1"],
                Tone::Warn,
                "Public network only: not listening. Make it private in Windows' settings.",
            ),
            (Phase::NoNetwork, &[], Tone::Warn, "No private network: not listening"),
            (Phase::Failed(Failure::PortTaken(47832)), &[], Tone::Bad, "Port 47832 is taken: choose another"),
            (Phase::Failed(Failure::Listen("denied".into())), &[], Tone::Bad, "Can't listen: denied"),
            (
                Phase::Failed(Failure::Certificate("no key".into())),
                &[],
                Tone::Bad,
                "The certificate can't be made: no key",
            ),
        ] {
            let s = state(phase, public);
            assert_eq!(status(&s), Status::new(tone, text));
            assert!(!super::listening(&s));
            assert_eq!(address(&s), "");
        }
        // On a private network, but with global addresses only: not listened on, and why.
        let global = State { global: vec!["2001:db8::5".parse().unwrap()], ..state(Phase::NoNetwork, &[]) };
        assert_eq!(
            status(&global),
            Status::new(Tone::Warn, "Only addresses reachable from the internet: not listening")
        );
        // In German.
        i18n::set(Choice::German);
        assert_ne!(status(&state(Phase::NoNetwork, &[])).text, "No private network: not listening");
        i18n::set(Choice::English);
    }

    #[test]
    fn lists_the_devices_newest_first() {
        i18n::set(Choice::English);
        let rows = device_rows(&demo_devices(NOW), NOW);
        assert_eq!(rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Pixel 9", "iPad"]);
        assert_eq!((rows[0].seen.as_str(), rows[1].seen.as_str()), ("seen 4m ago", "seen 3d ago"));
        assert!(!rows[0].paired.is_empty());
        // Without a name, never seen: since pairing.
        let nameless = Device { id: "x".into(), paired_at: NOW - 7_200_000, ..Device::default() };
        let rows = device_rows(&[nameless], NOW);
        assert_eq!((rows[0].name.as_str(), rows[0].seen.as_str()), ("A phone", "seen 2h ago"));
        let now = Device { last_seen: NOW - 5_000, ..Device::default() };
        assert_eq!(device_rows(&[now], NOW)[0].seen, "seen just now");
        assert!(device_rows(&[], NOW).is_empty());
    }

    /// When a device last sent text: never, just now (not "sent now ago"), minutes ago; in
    /// English and German.
    #[test]
    fn says_when_a_device_last_sent() {
        let at = |last_sent: i64| {
            let d = Device { paired_at: NOW - 7_200_000, last_sent, may_send: true, ..Device::default() };
            device_rows(&[d], NOW).remove(0).sent
        };
        i18n::set(Choice::English);
        assert_eq!(at(0), None, "never");
        assert_eq!(at(NOW - 5_000).as_deref(), Some("sent just now"));
        assert_eq!(at(NOW + 5_000).as_deref(), Some("sent just now"), "the clock set back");
        assert_eq!(at(NOW - 240_000).as_deref(), Some("sent 4m ago"));
        i18n::set(Choice::German);
        assert_eq!(at(NOW - 5_000).as_deref(), Some("gerade eben gesendet"));
        assert!(at(NOW - 240_000).is_some_and(|s| s.starts_with("vor ") && s.ends_with(" gesendet")));
        i18n::set(Choice::English);
    }

    #[test]
    fn the_pairing_window_counts_down_and_says_what_happened() {
        let cert = CertInfo { ca_sha256: [0xab; 32], server_sha256: [0xcd; 32], ..CertInfo::default() };
        let code = Code { cert, ..test_code(NOW) };
        let m = pair_model(true, &Pairing::Ready(code.clone()), None, "", NOW + 60_500);
        assert_eq!(m.shown, Shown::Code { url: code.url.clone(), left: 240 });
        assert_eq!(m.address, "https://192.168.1.20:47832");
        assert!(m.ca.starts_with("AB:AB:") && m.server.starts_with("CD:CD:") && m.ca.len() == 95);
        assert_eq!(pair_model(true, &Pairing::Ready(code.clone()), None, "", NOW + 300_000).shown, Shown::Expired);
        let known = Some(&cert);
        let m = pair_model(false, &Pairing::Making, known, "https://x:1", NOW);
        assert_eq!((m.shown, m.address.as_str(), m.dark), (Shown::Making, "https://x:1", false));
        assert_eq!(pair_model(true, &Pairing::Failed("why".into()), None, "", NOW).shown, Shown::Failed("why".into()));
        let m = pair_model(true, &Pairing::Paired("Pixel".into()), None, "", NOW);
        assert_eq!((m.shown, m.ca.as_str()), (Shown::Paired("Pixel".into()), ""));
        // Which device is new.
        let devices = demo_devices(NOW);
        assert_eq!(newly_paired(&["d2".into()], &devices), Some("Pixel 9".into()));
        assert_eq!(newly_paired(&["d1".into(), "d2".into()], &devices), None);
    }

    /// A phone that gave itself no name is "A phone" in the pairing window, as in the lists:
    /// asking, allowed, paired; in English and German.
    #[test]
    fn a_phone_without_a_name_is_a_phone() {
        let code = test_code(NOW);
        let asking = Asking {
            name: String::new(),
            from: "192.168.1.30".parse().unwrap(),
            expires: NOW + 60_000,
            check: "1".into(),
        };
        let nameless = Device { id: "new".into(), ..Device::default() };
        for (lang, a_phone) in [(Choice::English, "A phone"), (Choice::German, "Ein Handy")] {
            i18n::set(lang);
            let shown = |p: &Pairing| pair_model(true, p, None, "", NOW).shown;
            let asked = Pairing::Asking(code.clone(), asking.clone());
            assert!(matches!(shown(&asked), Shown::Asking { name, .. } if name == a_phone));
            let allowed = answered(asked, true, NOW);
            assert_eq!(shown(&allowed), Shown::Allowed(a_phone.into()));
            let paired = newly_paired(&[], std::slice::from_ref(&nameless));
            assert_eq!(paired.as_deref(), Some(a_phone));
            assert_eq!(shown(&Pairing::Paired(String::new())), Shown::Paired(a_phone.into()));
        }
        i18n::set(Choice::English);
    }

    /// What the companion reports moves pairing on: a code comes, a phone pairs, the
    /// companion stops listening; nothing while the window is closed.
    #[test]
    fn pairing_follows_what_the_companion_reports() {
        i18n::set(Choice::English);
        let code = test_code(NOW);
        let known = vec!["d2".to_string()];
        let ready = Some(Pairing::Ready(code.clone()));
        // A code for the window that asked; why there's none.
        let got = after(Some(Pairing::Making), &Report::Code(Ok(code.clone())), &known);
        assert_eq!(got, (ready.clone(), false));
        let why = after(Some(Pairing::Making), &Report::Code(Err("no random numbers".into())), &known);
        assert_eq!(why, (Some(Pairing::Failed("no random numbers".into())), false));
        let stopped = Some(Pairing::Failed("The web companion isn't listening".into()));
        assert_eq!(
            after(Some(Pairing::Making), &Report::Code(Err("not listening".into())), &known),
            (stopped.clone(), false)
        );
        // A code for a window that closed: dropped.
        assert_eq!(after(None, &Report::Code(Ok(code.clone())), &known), (None, false));
        // Asked twice (New code twice, or the window closed and opened again before the first
        // came): the server cancelled the first code making the second, so the second replaces it.
        let second = Code {
            url: crate::web::companion::Wiped::new("https://192.168.1.20:47832/#pair=y".into()),
            ..code.clone()
        };
        let (first, _) = after(Some(Pairing::Making), &Report::Code(Ok(code.clone())), &known);
        assert_eq!(
            after(first.clone(), &Report::Code(Ok(second.clone())), &known),
            (Some(Pairing::Ready(second)), false)
        );
        let failed = after(first.clone(), &Report::Code(Err("no random numbers".into())), &known);
        assert_eq!(failed, (Some(Pairing::Failed("no random numbers".into())), false), "the first is cancelled too");
        // A phone asks, is allowed, paired: a late code changes none of it.
        for state in [Pairing::Denied, Pairing::Paired("Pixel".into()), Pairing::RanOut] {
            assert_eq!(after(Some(state.clone()), &Report::Code(Ok(code.clone())), &known).0, Some(state));
        }
        // A phone pairs: its name, and the code is cancelled; a device list without a new one: nothing.
        let devices = demo_devices(NOW);
        assert_eq!(
            after(ready.clone(), &Report::Devices(devices.clone()), &known),
            (Some(Pairing::Paired("Pixel 9".into())), true)
        );
        let all = vec!["d1".to_string(), "d2".to_string()];
        assert_eq!(after(ready.clone(), &Report::Devices(devices.clone()), &all), (ready.clone(), false));
        assert_eq!(after(Some(Pairing::Making), &Report::Devices(devices), &known).0, Some(Pairing::Making));
        // It stops listening: the code is no good; listening on, nothing changes.
        let off = Report::State(State::default());
        assert_eq!(after(ready.clone(), &off, &known), (stopped.clone(), false));
        assert_eq!(after(Some(Pairing::Making), &off, &known), (stopped, false));
        assert_eq!(after(ready.clone(), &Report::State(demo_state(47832)), &known), (ready, false));
        let paired = Some(Pairing::Paired("Pixel".into()));
        assert_eq!(after(paired.clone(), &off, &known), (paired, false));
        // A phone asks: the user is asked, and answers (or it runs out first).
        let asking = Asking {
            name: "Pixel 9".into(),
            from: "192.168.1.30".parse().unwrap(),
            expires: NOW + 120_000,
            check: "482 913".into(),
        };
        let (got, _) = after(Some(Pairing::Ready(code.clone())), &Report::Asking(Some(asking.clone())), &known);
        assert_eq!(got, Some(Pairing::Asking(code.clone(), asking.clone())));
        let m = pair_model(true, got.as_ref().unwrap(), None, "", NOW + 30_000);
        let shown =
            Shown::Asking { name: "Pixel 9".into(), from: "192.168.1.30".into(), check: "482 913".into(), left: 90 };
        assert_eq!(m.shown, shown);
        assert_eq!(m.address, "https://192.168.1.20:47832");
        assert_eq!(pair_model(true, got.as_ref().unwrap(), None, "", NOW + 120_000).shown, Shown::Expired);
        assert_eq!(after(got.clone(), &Report::Asking(None), &known).0, Some(Pairing::RanOut));
        assert_eq!(
            after(got.clone(), &off, &known).0,
            Some(Pairing::Failed("The web companion isn't listening".into()))
        );
        let allowed = answered(got.clone().unwrap(), true, NOW);
        // The request had two minutes left: the phone has them to take its key, as in the core.
        assert_eq!(allowed, Pairing::Allowed { name: "Pixel 9".into(), until: NOW + 120_000 });
        assert_eq!(pair_model(true, &allowed, None, "", NOW).shown, Shown::Allowed("Pixel 9".into()));
        let later = NOW + ALLOWED_MS + 30_000;
        assert_eq!(pair_model(true, &allowed, None, "", later).shown, Shown::Allowed("Pixel 9".into()));
        assert_eq!(pair_model(true, &allowed, None, "", NOW + 120_000).shown, Shown::Expired);
        // Seconds before it would have run out: a minute from the answer.
        let late = answered(got.clone().unwrap(), true, NOW + 110_000);
        assert_eq!(late, Pairing::Allowed { name: "Pixel 9".into(), until: NOW + 110_000 + ALLOWED_MS });
        assert_eq!(answered(got.clone().unwrap(), false, NOW), Pairing::Denied);
        assert_eq!(pair_model(true, &Pairing::Denied, None, "", NOW).shown, Shown::Denied);
        assert_eq!(answered(Pairing::Making, true, NOW), Pairing::Making, "none asks");
        // The answer came too late (the request had run out): over, whatever it was.
        let late = |allow| Report::Answered { allow, counted: false };
        assert_eq!(after(Some(allowed.clone()), &late(true), &known).0, Some(Pairing::RanOut));
        assert_eq!(after(Some(Pairing::Denied), &late(false), &known).0, Some(Pairing::RanOut));
        let counted = Report::Answered { allow: true, counted: true };
        assert_eq!(after(Some(allowed.clone()), &counted, &known).0, Some(allowed.clone()));
        // Allowed, its answer and the new device come: paired.
        let (got, cancel) = after(Some(allowed.clone()), &Report::Asking(None), &known);
        assert_eq!((got, cancel), (Some(allowed.clone()), false));
        let devices = demo_devices(NOW);
        assert_eq!(
            after(Some(allowed), &Report::Devices(devices), &known),
            (Some(Pairing::Paired("Pixel 9".into())), true)
        );
    }

    /// The demo's companion: made up, a private address, a QR code that pairs nothing.
    #[test]
    fn the_demo_makes_everything_up() {
        let s = demo_state(47832);
        assert!(listening(&s));
        assert_eq!(address(&s), "https://192.168.1.20:47832");
        let code = demo_code(47832, NOW);
        assert_eq!(code.url.expose(), "https://192.168.1.20:47832/#pair=demo-code-pairs-nothing");
        assert_eq!(code.expires_at, NOW + 300_000);
        assert_eq!(Some(code.cert.ca_sha256), s.cert.map(|c| c.ca_sha256));
        assert_eq!(demo_devices(NOW).len(), 2);
        let (fingerprint, until) = cert_line(s.cert.as_ref()).unwrap();
        let full = fingerprint_text(&s.cert.unwrap().ca_sha256);
        let (first, last) = (full.get(..11).unwrap(), full.get(84..).unwrap());
        assert_eq!(fingerprint, format!("{first}…{last}"));
        assert_eq!(until, local_date_with_year(s.cert.unwrap().ca_not_after));
        assert_eq!(cert_line(None), None);
    }

    /// The year is the local day's, also when UTC is in another year already (or still).
    #[test]
    fn a_date_near_new_year_has_its_local_year() {
        // 2026-12-31T23:30:00Z and 2027-01-01T00:30:00Z: one of them is another year locally
        // east or west of UTC.
        for unix in [1_798_759_800, 1_798_763_400] {
            let local = unix + crate::timefmt::utc_offset(unix);
            let year = if local < 1_798_761_600 { "2026" } else { "2027" };
            let shown = local_date_with_year(unix);
            assert!(shown.ends_with(&format!(" {year}")), "{shown}");
            assert_eq!(shown, format!("{} {year}", trayward_core::os::local_date(unix)));
        }
    }

    /// The log as the settings list it: the newest first, in the bubbles' words, its tone; when,
    /// where, from where, why not, how often.
    #[test]
    fn lists_the_activity_newest_first() {
        let now = 1_800_000_000_000;
        let rows = activity_rows(&demo_activity(now), now);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].headline, "Pixel 9 stopped the turn");
        assert_eq!(rows[0].tone, Tone::Good);
        assert!(rows[0].detail.ends_with(" · api"), "{}", rows[0].detail);
        let refused = &rows[1];
        assert_eq!(refused.headline, "Pixel 9's text wasn't sent: also update the changelog");
        assert_eq!(refused.tone, Tone::Warn);
        assert!(refused.detail.ends_with("The session was working on a turn, so nothing was typed."));
        assert!(rows[2].headline.starts_with("Pixel 9 answered: Yes · Bash command"));
        let wrong = &rows[4];
        assert_eq!((wrong.headline.as_str(), wrong.tone), ("Pixel 9 sent a wrong PIN: 2 tries left", Tone::Bad));
        let paired = &rows[5];
        assert_eq!(paired.headline, "iPad asked to pair: allowed on the PC");
        assert!(paired.detail.ends_with(" · from 192.168.1.31"), "{}", paired.detail);
        // A minute old at most: just now. Repeats: how often, since when.
        let mut log = Activity::default();
        let pin = |at| Entry { device: String::new(), what: "x".into(), ..Entry::new(Kind::WrongPin, at) };
        log.add(pin(now - 600_000), now);
        log.add(pin(now - 30_000), now);
        let row = &activity_rows(&log, now)[0];
        assert_eq!(row.headline, "A phone sent a wrong PIN");
        // The same day: the time alone, no weekday.
        let since = trayward_core::os::local_time((now - 600_000) / 1000, false);
        assert_eq!(row.detail, format!("just now · 2 times since {since}"));
        // From the future (the clock was set back): its date and time, not "just now".
        let ahead = activity_row(&pin(now + 3_600_000), now);
        assert!(!ahead.detail.starts_with("just now"), "{}", ahead.detail);
        let when = trayward_core::os::local_time((now + 3_600_000) / 1000, false);
        assert!(ahead.detail.ends_with(&when), "{}", ahead.detail);
        // Since another day: with its date.
        let first = now - 48 * 3_600_000;
        let row = activity_row(&Entry { count: 9, first, ..pin(now) }, now);
        let date = trayward_core::os::local_date(first / 1000);
        assert!(row.detail.contains(&format!("9 times since {date} ")), "{}", row.detail);
        // Not paired; a kind a newer version logged; lost the right.
        for (kind, done, headline, tone) in [
            (Kind::Pair, false, "P asked to pair and wasn't", Tone::Warn),
            (Kind::Other, false, "P: something a newer version of Trayward logged", Tone::Info),
            (Kind::SendTaken, false, "P may no longer send text: 5 wrong PINs", Tone::Bad),
            (Kind::WrongPin, false, "P sent a wrong PIN", Tone::Bad),
            (Kind::Stopped, false, "P couldn't stop the turn", Tone::Warn),
            (Kind::Answered, false, "P's answer wasn't given: No", Tone::Warn),
            (Kind::Sent, true, "P sent: No", Tone::Good),
        ] {
            let e = Entry { done, device: "P".into(), what: "No".into(), ..Entry::new(kind, now) };
            let row = activity_row(&e, now);
            assert_eq!((row.headline.as_str(), row.tone), (headline, tone), "{kind:?}");
        }
        // One try left: singular. Lost the right after the number of tries logged with it.
        for (kind, what, headline) in [
            (Kind::WrongPin, "1", "P sent a wrong PIN: 1 try left"),
            (Kind::WrongPin, "0", "P sent a wrong PIN: 0 tries left"),
            (Kind::SendTaken, "3", "P may no longer send text: 3 wrong PINs"),
            (Kind::SendTaken, "", "P may no longer send text: 5 wrong PINs"),
        ] {
            let e = Entry { device: "P".into(), what: what.into(), ..Entry::new(kind, now) };
            assert_eq!(activity_row(&e, now).headline, headline, "{kind:?} {what:?}");
        }
    }

    #[test]
    fn lists_the_activity_in_german() {
        crate::i18n::set(crate::i18n::Choice::German);
        let now = 1_800_000_000_000;
        let rows = activity_rows(&demo_activity(now), now);
        assert_eq!(rows[0].headline, "Pixel 9 hat den Durchgang gestoppt", "the bubble's own words");
        assert_eq!(rows[4].headline, "Pixel 9 sandte eine falsche PIN: noch 2 Versuche");
        let pin = |what: &str| Entry { device: "P".into(), what: what.into(), ..Entry::new(Kind::WrongPin, now) };
        assert_eq!(activity_row(&pin("1"), now).headline, "P sandte eine falsche PIN: noch 1 Versuch");
        let taken = Entry { device: "P".into(), what: "3".into(), ..Entry::new(Kind::SendTaken, now) };
        assert_eq!(activity_row(&taken, now).headline, "P darf keinen Text mehr senden: 3 falsche PINs");
        crate::i18n::set(crate::i18n::Choice::English);
    }
}
