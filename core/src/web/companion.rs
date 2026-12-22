//! The web companion as the app runs it: where it listens, when it starts and stops, and
//! the paired devices it keeps. A thread of its own ([`spawn`]) takes the app's commands
//! and reports back; the UI thread never waits for it.
//!
//! - **Private networks only** ([`networks`]): the server listens on the PC's own
//!   addresses on networks Windows calls private or a domain's, never on a public one
//!   (a café's, a hotel's) and never on all addresses at once; and of those only on the
//!   ones in a local range ([`super::local_range`]: never a global IPv6 address the
//!   internet may reach). IPv4 and IPv6 (but not link-local addresses, nor the temporary
//!   IPv6 ones made up for privacy, which change every day).
//! - **Following the network**: looked at again every [`PROBE`]; when the private
//!   addresses change, the server starts again on the new ones (with a server
//!   certificate made anew when it doesn't name them: `cert::get_or_create`), at once the
//!   first time and then at most once a [`RESTART_GAP_MS`], so a network whose addresses
//!   keep changing doesn't start it over and over. The pairing's lockout stays.
//! - **Its lifecycle** ([`Companion`]): off, starting, listening, no private network, or
//!   failed (the port is taken, the certificate can't be made); started again when the
//!   port, the network or the certificate changes. The system side (the addresses, the
//!   certificate, the server) is a [`Backend`], so the steps are tested without one.
//! - **The paired devices** live in the app's state file: the app hands them over at the
//!   start and gets every change back ([`Report::Devices`]), to save.

use super::cert::{self, Certificate};
use super::pairing::{self, Asking, Device, Devices, Pairing};
use super::router::{Phone, Site};
use super::send::Pin;
use super::server::{Config, Limits, Server, StartError};
use crate::os::{LocalAddress, NetworkKind};
use std::net::{IpAddr, SocketAddr};
use std::sync::mpsc::{RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// How often the network is looked at again while the web companion is on.
pub const PROBE: Duration = Duration::from_secs(10);
/// How long after a start the network made, another one waits (milliseconds).
pub const RESTART_GAP_MS: i64 = 60_000;
/// How often an address that couldn't be listened on is tried again.
const RETRIES: u8 = 3;
/// How long stopping waits for the server's threads (on the companion's thread).
const STOP_WAIT: Duration = Duration::from_secs(2);
/// The ports the user may choose: none of the system's own (below 1024).
pub const PORTS: std::ops::RangeInclusive<u16> = 1024..=65535;

/// Text that's overwritten when dropped: a pairing code, in the address of the QR code.
#[derive(Clone, PartialEq, Eq)]
pub struct Wiped(String);

impl Wiped {
    pub fn new(text: String) -> Wiped {
        Wiped(text)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Wiped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Wiped(…)")
    }
}

impl Drop for Wiped {
    fn drop(&mut self) {
        pairing::wipe(std::mem::take(&mut self.0).into_bytes());
    }
}

/// The PC's addresses the web companion may listen on, and the others it found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Networks {
    /// On a private or a domain network: listened on. IPv4 first.
    pub private: Vec<IpAddr>,
    /// On a public network, or one the system doesn't know: never listened on.
    pub public: Vec<IpAddr>,
    /// On a private network, but not in a local range (a global IPv6 address, a public
    /// IPv4 one): never listened on.
    pub global: Vec<IpAddr>,
}

/// Sorts the PC's addresses `found` into those to listen on and those not: only
/// addresses others on the network can reach (not loopback, link-local, multicast or
/// unspecified), in use, not temporary; each once, IPv4 before IPv6. Listened on: those
/// on a private network in a local range ([`super::local_range`]).
pub fn networks(found: &[LocalAddress]) -> Networks {
    let mut out = Networks::default();
    for a in found.iter().filter(|a| reachable(a.ip) && a.preferred && !a.temporary) {
        let list = match a.network {
            NetworkKind::Private | NetworkKind::Domain if super::local_range(a.ip) => &mut out.private,
            NetworkKind::Private | NetworkKind::Domain => &mut out.global,
            NetworkKind::Public | NetworkKind::Unknown => &mut out.public,
        };
        if !list.contains(&a.ip) {
            list.push(a.ip);
        }
    }
    // An address on a private network and (through another adapter) a public one: private.
    let private = out.private.clone();
    out.public.retain(|ip| !private.contains(ip));
    for list in [&mut out.private, &mut out.public, &mut out.global] {
        list.sort_by_key(|ip| (ip.is_ipv6(), *ip));
    }
    out
}

/// Whether another device on the network can reach `ip`.
fn reachable(ip: IpAddr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => !v4.is_link_local() && !v4.is_broadcast(),
        // fe80::/10, and IPv4 in IPv6.
        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) != 0xfe80 && v6.to_ipv4_mapped().is_none(),
    }
}

/// Where the page is: `https://` and the address (IPv6 in brackets) with the port.
pub fn base_url(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v4) => format!("https://{v4}:{port}"),
        IpAddr::V6(v6) => format!("https://[{v6}]:{port}"),
    }
}

/// What the QR code holds: the page, with the pairing code in its fragment, which the
/// browser never sends to the server. The page takes it from there. (No fingerprint to
/// compare on the page: before the phone trusts the certificate, a page in between could
/// show any.)
pub fn pair_url(ip: IpAddr, port: u16, code: &str) -> Wiped {
    Wiped(format!("{}/#pair={code}", base_url(ip, port)))
}

/// The address to show and put into the QR code: the first IPv4 one the server listens
/// on, else the first.
pub fn main_address(bound: &[SocketAddr]) -> Option<SocketAddr> {
    bound.iter().find(|a| a.is_ipv4()).or(bound.first()).copied()
}

/// What the certificates are, for the settings and the pairing window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CertInfo {
    /// The CA's SHA-256 fingerprint (what a phone installs), and until when it's valid
    /// (unix seconds).
    pub ca_sha256: [u8; 32],
    pub ca_not_after: i64,
    /// The server certificate's (what a browser's warning shows), and until when.
    pub server_sha256: [u8; 32],
    pub server_not_after: i64,
}

impl CertInfo {
    fn of(c: &Certificate) -> CertInfo {
        CertInfo {
            ca_sha256: c.sha256(),
            ca_not_after: c.ca_not_after(),
            server_sha256: c.server_sha256(),
            server_not_after: c.not_after(),
        }
    }
}

/// Why it doesn't listen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Another program (or another Trayward) has the port.
    PortTaken(u16),
    Listen(String),
    /// The certificate couldn't be made or used.
    Certificate(String),
}

impl Failure {
    /// What the settings say of it.
    pub fn text(&self) -> String {
        match self {
            Failure::PortTaken(port) => crate::i18n::f("Port {0} is taken: choose another", &[port]),
            Failure::Listen(e) => crate::i18n::f("Can't listen: {0}", &[e]),
            Failure::Certificate(e) => crate::i18n::f("The certificate can't be made: {0}", &[e]),
        }
    }
}

impl From<StartError> for Failure {
    fn from(e: StartError) -> Failure {
        match e {
            StartError::PortTaken(port) => Failure::PortTaken(port),
            StartError::Certificate(e) => Failure::Certificate(e),
            StartError::Listen(e) => Failure::Listen(e),
            // Not asked to start without one.
            StartError::NoAddress => Failure::Listen(e.to_string()),
        }
    }
}

/// How it stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Switched off (or not started yet).
    #[default]
    Off,
    /// Making the certificate, starting the server.
    Starting,
    /// Listening on these addresses (with the port).
    Listening(Vec<SocketAddr>),
    /// The PC has no address on a private network.
    NoNetwork,
    Failed(Failure),
}

/// What the app shows of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub phase: Phase,
    /// The addresses on public networks, which it doesn't listen on.
    pub public: Vec<IpAddr>,
    /// The addresses on private networks outside the local ranges, which it doesn't
    /// listen on either.
    pub global: Vec<IpAddr>,
    /// The certificates, once made (or read) this run.
    pub cert: Option<CertInfo>,
}

impl State {
    /// It listens, with a certificate: a phone can pair now.
    pub fn listening(&self) -> bool {
        matches!(self.phase, Phase::Listening(_)) && self.cert.is_some()
    }
}

/// A pairing code, ready for the QR code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    /// The address with the code ([`pair_url`]).
    pub url: Wiped,
    /// The page's address without it.
    pub address: String,
    /// When the code runs out (unix milliseconds).
    pub expires_at: i64,
    pub cert: CertInfo,
}

/// What the companion tells the app.
#[derive(Debug)]
pub enum Report {
    State(State),
    /// The paired devices changed (paired, removed, seen): to save.
    Devices(Vec<Device>),
    /// A new pairing code, or why there's none.
    Code(Result<Code, String>),
    /// A phone that sent the code asks to pair, for the PC's user to allow ([`Command::Answer`]);
    /// `None` when it no longer does.
    Asking(Option<Asking>),
    /// What became of the PC's user's answer ([`Command::Answer`]): it counted (the phone
    /// still asked), or came too late (the request ran out, or the server stopped) and changed
    /// nothing.
    Answered {
        allow: bool,
        counted: bool,
    },
    /// The device sent a wrong PIN, with this many tries left.
    WrongPin(Phone, u32),
    /// The device lost its right to send text: too many wrong PINs.
    SendTaken(Phone),
}

/// What the app tells the companion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// On or off, and the port; starts, stops or starts again as needed.
    Configure {
        on: bool,
        port: u16,
    },
    /// A new pairing code (in place of an open one).
    Pair,
    /// The pairing window closed: the code is no good any more.
    CancelPair,
    /// The PC's user allows the phone asking to pair, or not.
    Answer(bool),
    /// Removes a paired device (by its id), or all of them.
    Revoke(String),
    RevokeAll,
    /// Sending text from phones on, with the PIN, or off (`None`: every device loses its
    /// right to).
    Sending(Option<Pin>),
    /// Gives a device (by its id) the right to send text, or takes it back.
    MaySend(String, bool),
    /// A new CA and server certificate: every phone has to trust the new one.
    Renew,
    /// Removes every device, the certificates and their keys, and switches off.
    Forget,
    /// Stops the server and ends the thread (the app exits).
    Stop,
}

/// What the companion needs from the system: the PC's addresses, the certificates, the
/// server. [`System`] is the real one.
pub trait Backend {
    /// The PC's own addresses now.
    fn addresses(&mut self) -> Vec<LocalAddress>;
    /// The PC's name(s) for the certificate and the page's host names.
    fn names(&self) -> Vec<String>;
    /// The certificates for `names` and `addresses`, made anew where needed (all new
    /// with `renew`), kept for [`Backend::start`].
    fn certificate(&mut self, names: &[String], addresses: &[IpAddr], renew: bool) -> Result<CertInfo, String>;
    /// Starts the server with the certificates last made and the devices `devices`
    /// keeps; where it listens.
    fn start(&mut self, config: &Config, devices: Box<dyn Devices>) -> Result<Vec<SocketAddr>, StartError>;
    /// Stops the server, if it runs, and waits a moment for its threads.
    fn stop(&mut self);
    /// A new pairing code from the running server.
    fn start_pairing(&mut self) -> Result<pairing::Secret, String>;
    fn cancel_pairing(&mut self);
    /// The PC's user answered the phone asking to pair; whether one still asked (else the
    /// answer changed nothing).
    fn answer_pairing(&mut self, allow: bool) -> bool;
    /// Removes a device from the running server (its streams end); whether it was there.
    fn revoke(&mut self, id: &str) -> bool;
    fn revoke_all(&mut self);
    /// Sending text on with the PIN, or off, on the running server.
    fn configure_sending(&mut self, pin: Option<Pin>);
    /// Gives a device the right to send, or takes it back, on the running server; whether it
    /// changed.
    fn allow_send(&mut self, id: &str, allow: bool) -> bool;
    /// Removes the certificates and their keys.
    fn delete_certificate(&mut self) -> Result<(), String>;
}

/// The paired devices as the app keeps them: the list, and every change reported.
#[derive(Clone)]
pub struct Kept {
    list: Arc<Mutex<Vec<Device>>>,
    post: Arc<dyn Fn(Report) + Send + Sync>,
}

impl Kept {
    pub fn new(devices: Vec<Device>, post: Arc<dyn Fn(Report) + Send + Sync>) -> Kept {
        Kept { list: Arc::new(Mutex::new(devices)), post }
    }

    pub fn devices(&self) -> Vec<Device> {
        self.list.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Devices for Kept {
    fn load(&mut self) -> Vec<Device> {
        self.devices()
    }

    fn save(&mut self, devices: &[Device]) {
        *self.list.lock().unwrap_or_else(PoisonError::into_inner) = devices.to_vec();
        (self.post)(Report::Devices(devices.to_vec()));
    }

    fn asking(&mut self, asking: Option<&Asking>) {
        (self.post)(Report::Asking(asking.cloned()));
    }

    fn pin_wrong(&mut self, device: &Device, left: u32) {
        (self.post)(Report::WrongPin(Phone { id: device.id.clone(), name: device.name.clone() }, left));
    }

    fn send_taken(&mut self, device: &Device) {
        (self.post)(Report::SendTaken(Phone { id: device.id.clone(), name: device.name.clone() }));
    }
}

/// The web companion's lifecycle (see the module's documentation), on `B`.
pub struct Companion<B: Backend> {
    backend: B,
    kept: Kept,
    on: bool,
    port: u16,
    /// The private addresses it was started on, while it runs.
    running: Option<Vec<IpAddr>>,
    /// Not every address could be listened on (one that wasn't usable yet): it's tried again this
    /// many times, then left until the network changes, as each start ends the phones' streams.
    retries: u8,
    /// The network when it last looked, so a failure is tried again only when it changes.
    seen: Option<Networks>,
    /// When the network last started it (unix ms), so it doesn't again too soon.
    restarted: Option<i64>,
    /// The certificates, once made (or read).
    cert: Option<CertInfo>,
    /// Sending text from phones: on with this PIN, or off.
    pin: Option<Pin>,
    /// What the app was told last.
    state: State,
}

impl<B: Backend> Companion<B> {
    /// Off, with the devices the app kept.
    pub fn new(backend: B, kept: Kept) -> Companion<B> {
        Companion {
            backend,
            kept,
            on: false,
            port: super::server::PORT,
            running: None,
            retries: 0,
            seen: None,
            restarted: None,
            cert: None,
            pin: None,
            state: State::default(),
        }
    }

    /// How it stands now.
    pub fn state(&self) -> &State {
        &self.state
    }

    fn post(&self, report: Report) {
        (self.kept.post)(report);
    }

    /// Takes `phase` and the addresses of `nets` it doesn't listen on (with the
    /// certificates as they are) and tells the app, if anything changed.
    fn set(&mut self, phase: Phase, nets: &Networks) {
        let next = State { phase, public: nets.public.clone(), global: nets.global.clone(), cert: self.cert };
        if next != self.state {
            self.state = next;
            self.post(Report::State(self.state.clone()));
        }
    }

    /// Does what the app asked; false to end (Stop).
    pub fn handle(&mut self, command: Command, now: i64) -> bool {
        match command {
            Command::Configure { on, port } => {
                let changed = on != self.on || port != self.port;
                (self.on, self.port) = (on, port);
                if changed {
                    self.apply(false);
                }
            }
            Command::Pair => {
                let code = self.pair(now);
                self.post(Report::Code(code));
            }
            Command::CancelPair => self.backend.cancel_pairing(),
            Command::Answer(allow) => {
                let counted = self.running.is_some() && self.backend.answer_pairing(allow);
                self.post(Report::Answered { allow, counted });
            }
            Command::Revoke(id) => {
                if self.running.is_none() || !self.backend.revoke(&id) {
                    let mut devices = self.kept.devices();
                    let before = devices.len();
                    devices.retain(|d| d.id != id);
                    if devices.len() != before {
                        self.kept.save(&devices);
                    }
                }
            }
            Command::RevokeAll => {
                if !self.kept.devices().is_empty() {
                    if self.running.is_some() {
                        self.backend.revoke_all();
                    }
                    if !self.kept.devices().is_empty() {
                        self.kept.save(&[]);
                    }
                }
            }
            Command::Sending(pin) => {
                if pin.is_none() && self.kept.devices().iter().any(|d| d.may_send) {
                    if self.running.is_some() {
                        self.backend.configure_sending(None);
                    }
                    // Not running (or a server that kept no rights): the kept list too.
                    let mut devices = self.kept.devices();
                    if devices.iter().any(|d| d.may_send) {
                        devices.iter_mut().for_each(|d| d.may_send = false);
                        self.kept.save(&devices);
                    }
                }
                if self.running.is_some() {
                    self.backend.configure_sending(pin.clone());
                }
                self.pin = pin;
            }
            Command::MaySend(id, allow) => {
                // Given only while on, and on the running server (which checks it).
                if self.running.is_some() {
                    self.backend.allow_send(&id, allow);
                } else if !allow {
                    let mut devices = self.kept.devices();
                    if let Some(d) = devices.iter_mut().find(|d| d.id == id && d.may_send) {
                        d.may_send = false;
                        self.kept.save(&devices);
                    }
                }
            }
            Command::Renew => {
                if self.running.is_some() {
                    self.apply(true);
                } else {
                    // Not listening: made now, for the next start. If it can't be (none made
                    // yet names an address, or no key can be made), it stays as it was: it's
                    // off or has no network, not failed; the next start makes one, or says why
                    // it can't.
                    let names = self.backend.names();
                    if let Ok(info) = self.backend.certificate(&names, &[], true) {
                        self.cert = Some(info);
                        let phase = self.state.phase.clone();
                        let nets = Networks {
                            public: self.state.public.clone(),
                            global: self.state.global.clone(),
                            ..Networks::default()
                        };
                        self.set(phase, &nets);
                    }
                }
            }
            Command::Forget => {
                self.stop();
                self.on = false;
                if !self.kept.devices().is_empty() {
                    self.kept.save(&[]);
                }
                let _ = self.backend.delete_certificate();
                self.cert = None;
                self.seen = None;
                self.set(Phase::Off, &Networks::default());
            }
            Command::Stop => {
                self.stop();
                return false;
            }
        }
        true
    }

    /// Looks at the network (and the certificate) again: starts again when the private
    /// addresses changed (not within [`RESTART_GAP_MS`] of the last time they did) or the
    /// server certificate runs out soon. `now` in unix ms.
    pub fn probe(&mut self, now: i64) {
        if !self.on {
            return;
        }
        let nets = networks(&self.backend.addresses());
        let expiring = self
            .cert
            .is_some_and(|c| self.running.is_some() && c.server_not_after - now / 1000 < cert::RENEW_DAYS * 86_400);
        let moved = match &self.running {
            Some(addresses) => *addresses != nets.private,
            // Not running (no network, or it failed): tried again when the network changed.
            None => self.seen.as_ref() != Some(&nets),
        };
        // Not again within the gap (unless the clock was set back), so addresses that keep
        // changing (router advertisements) don't start it over and over: each start makes a
        // server certificate when the addresses are new. Until then it stays as it is, and
        // a later look still finds the change.
        let again = !moved && self.retries > 0;
        let due = self.restarted.is_none_or(|at| now < at || now >= at.saturating_add(RESTART_GAP_MS));
        if expiring || ((moved || again) && due) {
            if moved || again {
                self.restarted = Some(now);
            }
            let left = self.retries.saturating_sub(1);
            self.start(nets, false);
            if again {
                self.retries = self.retries.min(left);
            }
        } else if !moved && (nets.public != self.state.public || nets.global != self.state.global) {
            let phase = self.state.phase.clone();
            self.set(phase, &nets);
            self.seen = Some(nets);
        }
    }

    /// Stops, then starts as the settings and the network say (all new certificates with `renew`).
    fn apply(&mut self, renew: bool) {
        if !self.on {
            self.stop();
            self.seen = None;
            self.set(Phase::Off, &Networks::default());
            return;
        }
        let nets = networks(&self.backend.addresses());
        self.start(nets, renew);
    }

    /// Starts on the private addresses of `nets` (after stopping), or says why not.
    fn start(&mut self, nets: Networks, renew: bool) {
        self.stop();
        self.retries = 0;
        self.seen = Some(nets.clone());
        if nets.private.is_empty() {
            self.set(Phase::NoNetwork, &nets);
            return;
        }
        self.set(Phase::Starting, &nets);
        let names = self.backend.names();
        match self.backend.certificate(&names, &nets.private, renew) {
            Ok(info) => self.cert = Some(info),
            Err(e) => {
                self.set(Phase::Failed(Failure::Certificate(e)), &nets);
                return;
            }
        }
        let config = Config { addresses: nets.private.clone(), port: self.port, names, limits: Limits::default() };
        match self.backend.start(&config, Box::new(self.kept.clone())) {
            Ok(bound) => {
                if bound.len() < nets.private.len() {
                    self.retries = RETRIES;
                }
                self.backend.configure_sending(self.pin.clone());
                self.set(Phase::Listening(bound), &nets);
                self.running = Some(nets.private);
            }
            Err(e) => {
                if matches!(e, StartError::NoAddress) {
                    self.retries = RETRIES;
                }
                self.set(Phase::Failed(e.into()), &nets);
            }
        }
    }

    fn stop(&mut self) {
        if self.running.take().is_some() {
            self.backend.cancel_pairing();
            self.backend.stop();
        }
    }

    /// A new pairing code, while it listens.
    fn pair(&mut self, now: i64) -> Result<Code, String> {
        let (Phase::Listening(bound), Some(cert)) = (&self.state.phase, self.cert) else {
            return Err("not listening".into());
        };
        let main = main_address(bound).ok_or("not listening")?;
        let code = self.backend.start_pairing()?;
        Ok(Code {
            url: pair_url(main.ip(), main.port(), code.expose()),
            address: base_url(main.ip(), main.port()),
            expires_at: now + pairing::CODE_MINUTES * 60_000,
            cert,
        })
    }
}

/// The real [`Backend`]: the PC's addresses, the certificates in a store of the user's,
/// the server.
pub struct System {
    store: String,
    site: Arc<dyn Site>,
    certificate: Option<Certificate>,
    server: Option<Server>,
    /// The last start's pairing, kept for the next one, so starting again (another
    /// network) doesn't end the lockout of one who guessed at codes.
    pairing: Option<Arc<Mutex<Pairing>>>,
    /// Where the PC's addresses come from: the system's adapters (a test's own list).
    addresses: fn() -> Vec<LocalAddress>,
}

impl System {
    /// With the certificates in `store` (`cert::STORE`) and the page `site` gives.
    pub fn new(store: &str, site: Arc<dyn Site>) -> System {
        System {
            store: store.into(),
            site,
            certificate: None,
            server: None,
            pairing: None,
            addresses: crate::os::net::addresses,
        }
    }
}

impl Backend for System {
    fn addresses(&mut self) -> Vec<LocalAddress> {
        (self.addresses)()
    }

    fn names(&self) -> Vec<String> {
        crate::os::host_name().into_iter().collect()
    }

    // The certificate names no host name: the CA may vouch for none (`cert`).
    fn certificate(&mut self, _: &[String], addresses: &[IpAddr], renew: bool) -> Result<CertInfo, String> {
        let now = crate::os::now_ms() / 1000;
        self.certificate = None;
        let c = if renew {
            cert::renew(&self.store, addresses, now)?
        } else {
            cert::get_or_create(&self.store, addresses, now)?
        };
        let info = CertInfo::of(&c);
        self.certificate = Some(c);
        Ok(info)
    }

    fn start(&mut self, config: &Config, mut devices: Box<dyn Devices>) -> Result<Vec<SocketAddr>, StartError> {
        let c = self.certificate.as_ref().ok_or(StartError::Certificate("none made".into()))?;
        // The last pairing, while its devices are the ones kept (none was paired or removed,
        // nor a right to send taken, while it was stopped); else a new one, which forgets lockouts and counts. When each
        // was last seen doesn't count: it's saved only now and then.
        fn same(ours: &[Device], kept: &[Device]) -> bool {
            ours.len() == kept.len()
                && ours
                    .iter()
                    .zip(kept)
                    .all(|(a, b)| a.id == b.id && a.key_hash == b.key_hash && a.may_send == b.may_send)
        }
        let kept = devices.load();
        let pairing = match self.pairing.take() {
            Some(p) if same(p.lock().unwrap_or_else(PoisonError::into_inner).devices(), &kept) => p,
            _ => Arc::new(Mutex::new(Pairing::new(devices))),
        };
        let started = Server::start(config, c, Arc::clone(&pairing), Arc::clone(&self.site));
        self.pairing = Some(pairing);
        let server = started?;
        let bound = server.addresses().to_vec();
        self.server = Some(server);
        Ok(bound)
    }

    fn stop(&mut self) {
        if let Some(server) = self.server.take() {
            server.wait(STOP_WAIT);
        }
    }

    fn start_pairing(&mut self) -> Result<pairing::Secret, String> {
        self.server.as_ref().ok_or("not listening")?.start_pairing()
    }

    fn cancel_pairing(&mut self) {
        if let Some(server) = &self.server {
            server.cancel_pairing();
        }
    }

    fn answer_pairing(&mut self, allow: bool) -> bool {
        self.server.as_ref().is_some_and(|s| s.answer_pairing(allow))
    }

    fn revoke(&mut self, id: &str) -> bool {
        self.server.as_ref().is_some_and(|s| s.revoke(id))
    }

    fn revoke_all(&mut self) {
        if let Some(server) = &self.server {
            server.revoke_all();
        }
    }

    fn configure_sending(&mut self, pin: Option<Pin>) {
        if let Some(server) = &self.server {
            server.configure_sending(pin);
        }
    }

    fn allow_send(&mut self, id: &str, allow: bool) -> bool {
        self.server.as_ref().is_some_and(|s| s.allow_send(id, allow))
    }

    fn delete_certificate(&mut self) -> Result<(), String> {
        self.certificate = None;
        self.pairing = None;
        cert::delete(&self.store)
    }
}

/// Starts the companion's thread on `backend`, with the devices the app kept; what it
/// reports goes to `post` (from that thread and the server's). Off until configured.
pub fn spawn<B: Backend + Send + 'static>(
    backend: B,
    devices: Vec<Device>,
    post: impl Fn(Report) + Send + Sync + 'static,
) -> Sender<Command> {
    let (tx, rx) = std::sync::mpsc::channel();
    let kept = Kept::new(devices, Arc::new(post));
    let _ = std::thread::Builder::new().name("trayward-web-companion".into()).spawn(move || {
        crate::os::background_thread();
        let mut companion = Companion::new(backend, kept);
        loop {
            match rx.recv_timeout(PROBE) {
                Ok(command) => {
                    if !companion.handle(command, crate::os::now_ms()) {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => companion.probe(crate::os::now_ms()),
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        companion.stop();
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, channel};

    const NOW: i64 = 1_800_000_000_000;

    fn at(ip: &str, network: NetworkKind) -> LocalAddress {
        LocalAddress { ip: ip.parse().unwrap(), network, temporary: false, preferred: true }
    }

    fn ips(list: &[&str]) -> Vec<IpAddr> {
        list.iter().map(|ip| ip.parse().unwrap()).collect()
    }

    #[test]
    fn listens_only_on_private_networks() {
        use NetworkKind::*;
        let found = [
            at("192.168.1.20", Private),
            at("fd00::20", Private),
            at("10.0.0.5", Domain),
            at("172.20.0.1", Public),
            at("100.64.1.2", Unknown),
            // Not reachable from the network, or not for long.
            at("127.0.0.1", Private),
            at("::1", Private),
            at("169.254.10.1", Private),
            at("fe80::1", Private),
            at("224.0.0.1", Private),
            at("0.0.0.0", Private),
            at("255.255.255.255", Private),
            at("::ffff:192.168.1.21", Private),
            LocalAddress { temporary: true, ..at("2001:db8::99", Private) },
            LocalAddress { preferred: false, ..at("192.168.1.22", Private) },
            // Twice, and on a public network through another adapter: private.
            at("192.168.1.20", Private),
            at("10.0.0.5", Public),
            // On a private network, but outside the local ranges: not listened on.
            at("2001:db8::5", Private),
            at("203.0.113.7", Domain),
            at("100.64.0.9", Private),
        ];
        let n = networks(&found);
        assert_eq!(n.private, ips(&["10.0.0.5", "192.168.1.20", "fd00::20"]));
        assert_eq!(n.public, ips(&["100.64.1.2", "172.20.0.1"]));
        assert_eq!(n.global, ips(&["100.64.0.9", "203.0.113.7", "2001:db8::5"]));
        assert_eq!(networks(&[]), Networks::default());
    }

    #[test]
    fn the_qr_code_holds_the_page_with_the_code_in_its_fragment() {
        let url = pair_url("192.168.1.20".parse().unwrap(), 47832, "c0De-_x");
        assert_eq!(url.expose(), "https://192.168.1.20:47832/#pair=c0De-_x");
        // What's sent to the server ends before the '#'.
        assert_eq!(url.expose().split('#').next(), Some("https://192.168.1.20:47832/"));
        let v6 = pair_url("fd00::20".parse().unwrap(), 50000, "x");
        assert_eq!(v6.expose(), "https://[fd00::20]:50000/#pair=x");
        // Never in debug output.
        assert_eq!(format!("{url:?}"), "Wiped(…)");
        assert_eq!(url.clone(), url);
        let bound: Vec<SocketAddr> = vec!["[fd00::20]:1".parse().unwrap(), "10.0.0.5:2".parse().unwrap()];
        assert_eq!(main_address(&bound), Some("10.0.0.5:2".parse().unwrap()));
        assert_eq!(main_address(&bound[..1]), Some(bound[0]));
        assert_eq!(main_address(&[]), None);
    }

    #[test]
    fn start_errors_say_why() {
        assert_eq!(Failure::from(StartError::PortTaken(80)), Failure::PortTaken(80));
        assert_eq!(Failure::from(StartError::Certificate("x".into())), Failure::Certificate("x".into()));
        assert_eq!(Failure::from(StartError::Listen("y".into())), Failure::Listen("y".into()));
        assert!(matches!(Failure::from(StartError::NoAddress), Failure::Listen(e) if !e.is_empty()));
    }

    /// What the fake system was asked, and how it answers.
    #[derive(Default)]
    struct World {
        addresses: Vec<LocalAddress>,
        /// The port that's taken, and whether the certificate fails.
        taken: Option<u16>,
        /// Addresses nothing can listen on yet.
        unusable: Vec<IpAddr>,
        cert_fails: bool,
        /// Until when the server certificate is valid (unix seconds).
        server_until: i64,
        /// Certificates made so far (each with its own fingerprint).
        made: u8,
        /// The PC's user answers after the phone stopped asking.
        late: bool,
        log: Vec<String>,
        /// The running server's devices.
        devices: Option<Box<dyn Devices>>,
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<World>>);

    impl Fake {
        fn world(&self) -> std::sync::MutexGuard<'_, World> {
            self.0.lock().unwrap()
        }

        fn log(&self) -> Vec<String> {
            std::mem::take(&mut self.world().log)
        }
    }

    impl Backend for Fake {
        fn addresses(&mut self) -> Vec<LocalAddress> {
            self.world().addresses.clone()
        }

        fn names(&self) -> Vec<String> {
            vec!["pc".into()]
        }

        fn certificate(&mut self, _: &[String], addresses: &[IpAddr], renew: bool) -> Result<CertInfo, String> {
            let mut w = self.world();
            w.log.push(format!("certificate {addresses:?} renew={renew}"));
            if w.cert_fails {
                return Err("no key".into());
            }
            if renew || w.made == 0 {
                w.made += 1;
            }
            let until = if w.server_until == 0 { NOW / 1000 + 300 * 86_400 } else { w.server_until };
            Ok(CertInfo {
                ca_sha256: [w.made; 32],
                ca_not_after: 0,
                server_sha256: [w.made + 100; 32],
                server_not_after: until,
            })
        }

        fn start(&mut self, config: &Config, devices: Box<dyn Devices>) -> Result<Vec<SocketAddr>, StartError> {
            let mut w = self.world();
            w.log.push(format!("start {:?} {}", config.addresses, config.port));
            if w.taken == Some(config.port) {
                return Err(StartError::PortTaken(config.port));
            }
            w.devices = Some(devices);
            let usable = config.addresses.iter().filter(|ip| !w.unusable.contains(ip));
            let bound: Vec<_> = usable.map(|ip| SocketAddr::new(*ip, config.port)).collect();
            if bound.is_empty() { Err(StartError::NoAddress) } else { Ok(bound) }
        }

        fn stop(&mut self) {
            let mut w = self.world();
            w.log.push("stop".into());
            w.devices = None;
        }

        fn start_pairing(&mut self) -> Result<pairing::Secret, String> {
            self.world().log.push("pair".into());
            let mut p = Pairing::new(Box::new(pairing::Memory::default()));
            p.start(NOW)
        }

        fn cancel_pairing(&mut self) {
            self.world().log.push("cancel".into());
        }

        fn answer_pairing(&mut self, allow: bool) -> bool {
            let mut w = self.world();
            w.log.push(format!("answer {allow}"));
            !w.late
        }

        fn revoke(&mut self, id: &str) -> bool {
            let mut w = self.world();
            w.log.push(format!("revoke {id}"));
            let Some(store) = w.devices.as_mut() else { return false };
            let mut list = store.load();
            let before = list.len();
            list.retain(|d| d.id != id);
            store.save(&list);
            list.len() != before
        }

        fn revoke_all(&mut self) {
            let mut w = self.world();
            w.log.push("revoke all".into());
            if let Some(store) = w.devices.as_mut() {
                store.save(&[]);
            }
        }

        fn configure_sending(&mut self, pin: Option<Pin>) {
            let mut w = self.world();
            // Each start passes it on: said only when on, or when it takes rights.
            let Some(store) = w.devices.as_mut() else { return };
            let mut list = store.load();
            if pin.is_some() {
                w.log.push("sending on".into());
            } else if list.iter().any(|d| d.may_send) {
                list.iter_mut().for_each(|d| d.may_send = false);
                store.save(&list);
                w.log.push("sending off".into());
            }
        }

        fn allow_send(&mut self, id: &str, allow: bool) -> bool {
            let mut w = self.world();
            w.log.push(format!("may send {id} {allow}"));
            let Some(store) = w.devices.as_mut() else { return false };
            let mut list = store.load();
            let Some(d) = list.iter_mut().find(|d| d.id == id && d.may_send != allow) else { return false };
            d.may_send = allow;
            store.save(&list);
            true
        }

        fn delete_certificate(&mut self) -> Result<(), String> {
            self.world().log.push("delete certificate".into());
            Ok(())
        }
    }

    fn device(id: &str) -> Device {
        Device {
            id: id.into(),
            name: format!("Phone {id}"),
            key_hash: "00".repeat(32),
            paired_at: NOW,
            last_seen: NOW,
            ..Device::default()
        }
    }

    fn companion(addresses: Vec<LocalAddress>) -> (Companion<Fake>, Fake, Receiver<Report>) {
        let fake = Fake::default();
        fake.world().addresses = addresses;
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let kept = Kept::new(vec![device("a"), device("b")], Arc::new(move |r| drop(tx.lock().unwrap().send(r))));
        (Companion::new(fake.clone(), kept), fake, rx)
    }

    /// The states reported since the last look.
    fn phases(rx: &Receiver<Report>) -> Vec<Phase> {
        rx.try_iter().filter_map(|r| if let Report::State(s) = r { Some(s.phase) } else { None }).collect()
    }

    fn listening(list: &[&str], port: u16) -> Phase {
        Phase::Listening(ips(list).into_iter().map(|ip| SocketAddr::new(ip, port)).collect())
    }

    fn on(port: u16) -> Command {
        Command::Configure { on: true, port }
    }

    #[test]
    fn starts_on_the_private_addresses_and_stops() {
        let (mut c, fake, rx) =
            companion(vec![at("192.168.1.20", NetworkKind::Private), at("172.20.0.1", NetworkKind::Public)]);
        assert!(c.handle(on(47832), NOW));
        assert_eq!(phases(&rx), [Phase::Starting, listening(&["192.168.1.20"], 47832)]);
        assert_eq!(c.state().public, ips(&["172.20.0.1"]));
        assert_eq!(c.state().cert.map(|c| c.ca_sha256), Some([1; 32]));
        assert_eq!(fake.log(), ["certificate [192.168.1.20] renew=false", "start [192.168.1.20] 47832"]);
        // The same again: nothing to do.
        c.handle(on(47832), NOW);
        assert!(fake.log().is_empty() && phases(&rx).is_empty());
        // Another port: again, there.
        c.handle(on(50000), NOW);
        assert_eq!(fake.log()[..2], ["cancel", "stop"]);
        assert_eq!(phases(&rx), [Phase::Starting, listening(&["192.168.1.20"], 50000)]);
        // Off: stopped.
        c.handle(Command::Configure { on: false, port: 50000 }, NOW);
        assert_eq!(fake.log(), ["cancel", "stop"]);
        assert_eq!(phases(&rx), [Phase::Off]);
        // Off, nothing is looked at.
        c.probe(NOW);
        assert!(fake.log().is_empty());
        // Stop ends it.
        assert!(!c.handle(Command::Stop, NOW));
    }

    #[test]
    fn follows_the_network() {
        let (mut c, fake, rx) = companion(vec![at("172.20.0.1", NetworkKind::Public)]);
        c.handle(on(47832), NOW);
        // Public only: not listening, and it says so.
        assert_eq!(phases(&rx), [Phase::NoNetwork]);
        assert_eq!(c.state().public, ips(&["172.20.0.1"]));
        assert!(fake.log().is_empty());
        c.probe(NOW);
        assert!(fake.log().is_empty() && phases(&rx).is_empty(), "the same network: nothing");
        // Home: it starts.
        fake.world().addresses = vec![at("192.168.1.20", NetworkKind::Private)];
        c.probe(NOW);
        assert_eq!(phases(&rx), [Phase::Starting, listening(&["192.168.1.20"], 47832)]);
        assert!(c.state().public.is_empty());
        fake.log();
        // A public network comes along: said, nothing restarted.
        fake.world().addresses.push(at("172.20.0.1", NetworkKind::Public));
        c.probe(NOW);
        assert!(fake.log().is_empty());
        assert_eq!(phases(&rx), [listening(&["192.168.1.20"], 47832)]);
        assert_eq!(c.state().public, ips(&["172.20.0.1"]));
        // Another private address: started again on both, with a certificate for them; not
        // within a minute of the last time the network started it.
        fake.world().addresses.push(at("fd00::20", NetworkKind::Private));
        c.probe(NOW + 10_000);
        assert!(fake.log().is_empty() && phases(&rx).is_empty());
        c.probe(NOW + RESTART_GAP_MS);
        assert_eq!(
            fake.log(),
            [
                "cancel",
                "stop",
                "certificate [192.168.1.20, fd00::20] renew=false",
                "start [192.168.1.20, fd00::20] 47832"
            ]
        );
        assert_eq!(phases(&rx), [Phase::Starting, listening(&["192.168.1.20", "fd00::20"], 47832)]);
        // A global address on the private network: said, nothing restarted.
        fake.world().addresses.push(at("2001:db8::5", NetworkKind::Private));
        c.probe(NOW + RESTART_GAP_MS + 10_000);
        assert!(fake.log().is_empty());
        assert_eq!(c.state().global, ips(&["2001:db8::5"]));
        phases(&rx);
        // Gone from the network: stopped, and it says so.
        fake.world().addresses.clear();
        c.probe(NOW + 2 * RESTART_GAP_MS);
        assert_eq!(fake.log(), ["cancel", "stop"]);
        assert_eq!(phases(&rx), [Phase::NoNetwork]);
        assert!(c.state().global.is_empty());
        // Global addresses only: not listening, and it says why.
        fake.world().addresses = vec![at("2001:db8::5", NetworkKind::Private)];
        c.probe(NOW + 3 * RESTART_GAP_MS);
        assert!(fake.log().is_empty());
        assert_eq!((c.state().phase.clone(), c.state().global.clone()), (Phase::NoNetwork, ips(&["2001:db8::5"])));
    }

    /// An address that wasn't usable when the server started is tried again, a few times.
    #[test]
    fn an_address_not_usable_yet_is_tried_again() {
        let both = vec![at("192.168.1.20", NetworkKind::Private), at("fd00::20", NetworkKind::Private)];
        let (mut c, fake, rx) = companion(both);
        fake.world().unusable = ips(&["192.168.1.20", "fd00::20"]);
        c.handle(on(47832), NOW);
        assert!(matches!(phases(&rx).last(), Some(Phase::Failed(_))), "none yet");
        fake.world().unusable = ips(&["fd00::20"]);
        c.probe(NOW + 10_000);
        assert_eq!(phases(&rx), [Phase::Starting, listening(&["192.168.1.20"], 47832)]);
        fake.world().unusable.clear();
        c.probe(NOW + 20_000);
        assert!(phases(&rx).is_empty(), "not within a minute");
        c.probe(NOW + 10_000 + RESTART_GAP_MS);
        assert_eq!(phases(&rx), [Phase::Starting, listening(&["192.168.1.20", "fd00::20"], 47832)]);
        fake.log();
        c.probe(NOW + 10 * RESTART_GAP_MS);
        assert!(fake.log().is_empty(), "all are listened on");
        // One that never is: given up on after a few tries.
        fake.world().unusable = ips(&["fd00::20"]);
        c.handle(on(47833), NOW + 11 * RESTART_GAP_MS);
        fake.log();
        let mut starts = 0;
        for n in 12..30 {
            c.probe(NOW + n * RESTART_GAP_MS);
            starts += fake.log().iter().filter(|l| l.starts_with("start")).count();
        }
        assert_eq!(starts, usize::from(RETRIES));
    }

    #[test]
    fn addresses_that_keep_changing_start_it_again_once_a_minute() {
        let (mut c, fake, rx) = companion(vec![at("192.168.1.20", NetworkKind::Private)]);
        c.handle(on(47832), NOW);
        fake.log();
        // Another unique local address at every look (rogue router advertisements).
        let mut starts = Vec::new();
        for n in 1..=18 {
            fake.world().addresses =
                vec![at("192.168.1.20", NetworkKind::Private), at(&format!("fd00::{n}"), NetworkKind::Private)];
            c.probe(NOW + n * 10_000);
            if fake.log().iter().any(|l| l.starts_with("start")) {
                starts.push(n);
            }
        }
        // The first at once, then once a minute.
        assert_eq!(starts, [1, 7, 13]);
        // Once it settles: on what's there, within the minute.
        c.probe(NOW + 19 * 10_000);
        assert_eq!(fake.log().last().map(String::as_str), Some("start [192.168.1.20, fd00::18] 47832"));
        assert_eq!(c.state().phase, listening(&["192.168.1.20", "fd00::18"], 47832));
        phases(&rx);
        // The clock set back: not held up.
        fake.world().addresses.pop();
        c.probe(NOW);
        assert_eq!(c.state().phase, listening(&["192.168.1.20"], 47832));
    }

    #[test]
    fn a_failure_is_tried_again_when_something_changes() {
        let (mut c, fake, rx) = companion(vec![at("192.168.1.20", NetworkKind::Private)]);
        fake.world().taken = Some(47832);
        c.handle(on(47832), NOW);
        assert_eq!(phases(&rx), [Phase::Starting, Phase::Failed(Failure::PortTaken(47832))]);
        fake.log();
        // Not again and again while nothing changed.
        c.probe(NOW);
        assert!(fake.log().is_empty());
        // Another port works.
        c.handle(on(47833), NOW);
        assert_eq!(phases(&rx), [Phase::Starting, listening(&["192.168.1.20"], 47833)]);
        fake.log();
        // The certificate can't be made: said, not started.
        fake.world().cert_fails = true;
        fake.world().addresses.push(at("10.0.0.5", NetworkKind::Domain));
        c.probe(NOW);
        assert_eq!(phases(&rx), [Phase::Starting, Phase::Failed(Failure::Certificate("no key".into()))]);
        assert!(!fake.log().iter().any(|l| l.starts_with("start")));
        // The network changes: tried again (a minute after the last start it made).
        fake.world().cert_fails = false;
        fake.world().addresses.pop();
        c.probe(NOW + RESTART_GAP_MS);
        assert_eq!(phases(&rx), [Phase::Starting, listening(&["192.168.1.20"], 47833)]);
    }

    #[test]
    fn a_server_certificate_that_runs_out_soon_is_made_anew() {
        let (mut c, fake, rx) = companion(vec![at("192.168.1.20", NetworkKind::Private)]);
        fake.world().server_until = NOW / 1000 + 40 * 86_400;
        c.handle(on(47832), NOW);
        phases(&rx);
        fake.log();
        c.probe(NOW);
        assert!(fake.log().is_empty());
        // Ten days later: within the 30 days, started again (the certificate made anew).
        fake.world().server_until = NOW / 1000 + 400 * 86_400;
        c.probe(NOW + 11 * 86_400_000);
        assert_eq!(fake.log()[2], "certificate [192.168.1.20] renew=false");
    }

    #[test]
    fn tells_the_app_who_asks_to_pair() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut kept = Kept::new(Vec::new(), Arc::new(move |r| tx.send(r).unwrap()));
        let asking = Asking {
            name: "Pixel".into(),
            from: "192.168.1.30".parse().unwrap(),
            expires: NOW,
            check: "482 913".into(),
        };
        kept.asking(Some(&asking));
        kept.asking(None);
        let told: Vec<_> =
            rx.try_iter().filter_map(|r| if let Report::Asking(a) = r { Some(a) } else { None }).collect();
        assert_eq!(told, [Some(asking), None]);
    }

    /// Sending text: the PIN goes to every server started, rights are given on the running
    /// one, and switching off takes them all, running or not.
    #[test]
    fn passes_sending_on_to_the_server() {
        let (mut c, fake, rx) = companion(vec![at("192.168.1.20", NetworkKind::Private)]);
        let pin = Pin::new("471100").unwrap();
        // Not running: kept for the start; a right can't be given.
        c.handle(Command::Sending(Some(pin.clone())), NOW);
        c.handle(Command::MaySend("a".into(), true), NOW);
        assert!(fake.log().is_empty());
        assert!(c.kept.devices().iter().all(|d| !d.may_send));
        c.handle(on(47832), NOW);
        assert!(fake.log().ends_with(&["start [192.168.1.20] 47832".into(), "sending on".into()]));
        c.handle(Command::MaySend("a".into(), true), NOW);
        assert_eq!(fake.log(), ["may send a true"]);
        assert!(c.kept.devices().iter().any(|d| d.id == "a" && d.may_send));
        // Off while running: on the server.
        c.handle(Command::Sending(None), NOW);
        assert_eq!(fake.log(), ["sending off"]);
        assert!(c.kept.devices().iter().all(|d| !d.may_send));
        // Stopped with a right kept: taken back, and switched off, from the kept list.
        c.handle(Command::Sending(Some(pin)), NOW);
        c.handle(Command::MaySend("b".into(), true), NOW);
        c.handle(Command::Configure { on: false, port: 47832 }, NOW);
        c.handle(Command::MaySend("b".into(), false), NOW);
        assert!(c.kept.devices().iter().all(|d| !d.may_send));
        c.handle(on(47832), NOW);
        c.handle(Command::MaySend("b".into(), true), NOW);
        c.handle(Command::Configure { on: false, port: 47832 }, NOW);
        c.handle(Command::Sending(None), NOW);
        assert!(c.kept.devices().iter().all(|d| !d.may_send));
        let _ = rx.try_iter().count();
        // A device out of PIN tries: the app hears its name.
        let (tx, rx) = channel();
        let mut kept = Kept::new(Vec::new(), Arc::new(move |r| tx.send(r).unwrap()));
        kept.send_taken(&device("a"));
        assert!(matches!(rx.try_recv(), Ok(Report::SendTaken(p)) if p.name == "Phone a" && !p.id.is_empty()));
        // A wrong PIN, for the log: the name and the tries left.
        kept.pin_wrong(&device("a"), 3);
        assert!(matches!(rx.try_recv(), Ok(Report::WrongPin(p, 3)) if p.name == "Phone a"));
    }

    #[test]
    fn pairs_only_while_listening() {
        let (mut c, fake, rx) = companion(vec![]);
        c.handle(Command::Pair, NOW);
        let code = rx.try_iter().find_map(|r| if let Report::Code(c) = r { Some(c) } else { None });
        assert_eq!(code.map(Result::err), Some(Some("not listening".into())));
        fake.world().addresses = vec![at("fd00::20", NetworkKind::Private), at("192.168.1.20", NetworkKind::Private)];
        c.handle(on(47832), NOW);
        c.handle(Command::Pair, NOW);
        let code = rx.try_iter().find_map(|r| if let Report::Code(c) = r { Some(c) } else { None }).unwrap().unwrap();
        assert!(code.url.expose().starts_with("https://192.168.1.20:47832/#pair="), "IPv4 first");
        assert_eq!(code.address, "https://192.168.1.20:47832");
        assert_eq!(code.expires_at, NOW + 5 * 60_000);
        assert_eq!(code.cert.server_sha256, [101; 32]);
        // The app hears whether an answer counted: the phone still asked, or not any more.
        let answered = |rx: &Receiver<Report>| {
            rx.try_iter()
                .find_map(|r| if let Report::Answered { allow, counted } = r { Some((allow, counted)) } else { None })
        };
        c.handle(Command::Answer(true), NOW);
        assert_eq!(fake.log().last().map(String::as_str), Some("answer true"));
        assert_eq!(answered(&rx), Some((true, true)));
        fake.world().late = true;
        c.handle(Command::Answer(false), NOW);
        assert_eq!(answered(&rx), Some((false, false)));
        c.handle(Command::CancelPair, NOW);
        assert_eq!(fake.log().last().map(String::as_str), Some("cancel"));
        // Not listening: nobody asks.
        fake.world().late = false;
        c.handle(Command::Configure { on: false, port: 47832 }, NOW);
        fake.log();
        c.handle(Command::Answer(true), NOW);
        assert!(fake.log().is_empty());
        assert_eq!(answered(&rx), Some((true, false)));
    }

    /// The devices reported since the last look (their ids).
    fn devices(rx: &Receiver<Report>) -> Vec<Vec<String>> {
        rx.try_iter()
            .filter_map(|r| if let Report::Devices(d) = r { Some(d.into_iter().map(|d| d.id).collect()) } else { None })
            .collect()
    }

    #[test]
    fn removes_devices_running_or_not() {
        let (mut c, fake, rx) = companion(vec![at("192.168.1.20", NetworkKind::Private)]);
        // Not running: from the list the app keeps.
        c.handle(Command::Revoke("a".into()), NOW);
        assert_eq!(devices(&rx), [["b"]]);
        c.handle(Command::Revoke("nobody".into()), NOW);
        assert!(devices(&rx).is_empty());
        // Running: through the server (which saves through the same list).
        c.handle(on(47832), NOW);
        let mut phone = device("c");
        phone.name = "Pixel".into();
        fake.world().devices.as_mut().unwrap().save(&[device("b"), phone]);
        assert_eq!(devices(&rx), [["b", "c"]]);
        c.handle(Command::Revoke("b".into()), NOW);
        assert_eq!(devices(&rx), [["c"]]);
        assert!(fake.log().contains(&"revoke b".to_string()));
        c.handle(Command::RevokeAll, NOW);
        assert_eq!(devices(&rx), [Vec::<String>::new()]);
        // None left: nothing to say.
        c.handle(Command::RevokeAll, NOW);
        assert!(devices(&rx).is_empty());
        assert_eq!(c.kept.devices(), []);
    }

    #[test]
    fn renews_the_certificate_and_forgets_everything() {
        let (mut c, fake, rx) = companion(vec![]);
        // Not listening (no network): made now, said.
        c.handle(on(47832), NOW);
        c.handle(Command::Renew, NOW);
        assert_eq!(fake.log(), ["certificate [] renew=true"]);
        assert_eq!(c.state().cert.map(|c| c.ca_sha256), Some([1; 32]));
        // Failing while not listening (none made yet names an address): it still has no
        // network, not a failure; the next start makes one or says why not.
        phases(&rx);
        fake.world().cert_fails = true;
        c.handle(Command::Renew, NOW);
        assert_eq!(c.state().phase, Phase::NoNetwork);
        assert!(phases(&rx).is_empty());
        // Off, the same.
        c.handle(Command::Configure { on: false, port: 47832 }, NOW);
        c.handle(Command::Renew, NOW);
        assert_eq!(c.state().phase, Phase::Off);
        c.handle(on(47832), NOW);
        fake.world().cert_fails = false;
        // Listening: started again with new ones.
        fake.world().addresses = vec![at("192.168.1.20", NetworkKind::Private)];
        c.probe(NOW);
        fake.log();
        c.handle(Command::Renew, NOW);
        assert_eq!(fake.log()[2], "certificate [192.168.1.20] renew=true");
        assert_eq!(c.state().cert.map(|c| c.ca_sha256), Some([2; 32]));
        assert_eq!(c.state().phase, listening(&["192.168.1.20"], 47832));
        phases(&rx);
        // Forget: stopped, no devices, no certificate, off.
        c.handle(Command::Forget, NOW);
        assert_eq!(fake.log(), ["cancel", "stop", "delete certificate"]);
        assert_eq!(c.state(), &State::default());
        assert_eq!(devices(&rx), [Vec::<String>::new()]);
        // The network changes: it stays off.
        c.probe(NOW);
        assert!(fake.log().is_empty());
        // Again, with nothing left: only said once.
        c.handle(Command::Forget, NOW);
        assert!(devices(&rx).is_empty() && phases(&rx).is_empty());
    }

    #[test]
    fn its_thread_takes_commands_and_reports() {
        let fake = Fake::default();
        fake.world().addresses = vec![at("192.168.1.20", NetworkKind::Private)];
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let commands = spawn(fake.clone(), vec![device("a")], move |r| drop(tx.lock().unwrap().send(r)));
        commands.send(on(47832)).unwrap();
        let wait = |want: &dyn Fn(&Report) -> bool| {
            rx.recv_timeout(Duration::from_secs(5)).into_iter().chain(rx.iter()).any(|r| want(&r))
        };
        assert!(wait(&|r| matches!(r, Report::State(State { phase: Phase::Listening(_), .. }))));
        commands.send(Command::Revoke("a".into())).unwrap();
        assert!(wait(&|r| matches!(r, Report::Devices(_))));
        // Stop: the server stops, the thread ends (its end of the channel goes).
        commands.send(Command::Stop).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while commands.send(Command::CancelPair).is_ok() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(commands.send(Command::CancelPair).is_err());
        assert!(fake.log().contains(&"stop".to_string()));
    }

    /// The real system's side on 127.0.0.1 only: certificates in a store of the test's
    /// own, a server, pairing, removing; nothing on the network.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn the_system_makes_certificates_and_runs_the_server() {
        use crate::os::cert::testing::TestStore;
        let store = TestStore::new("companion");
        let mut system = System::new(&store.0, Arc::new(super::super::router::testing::TestSite));
        assert!(system.start_pairing().is_err(), "no server");
        assert!(!system.revoke("x"));
        system.revoke_all();
        system.cancel_pairing();
        assert!(!system.answer_pairing(true), "no server");
        let local = ips(&["127.0.0.1"]);
        let config = Config { addresses: local.clone(), port: 0, names: system.names(), limits: Limits::default() };
        assert!(matches!(system.start(&config, Box::new(pairing::Memory::default())), Err(StartError::Certificate(_))));
        // A certificate for an address on a local network (127.0.0.1 can't be in one).
        assert!(system.certificate(&system.names(), &local, false).is_err());
        let lan = ips(&["192.168.1.20"]);
        let first = system.certificate(&system.names(), &lan, false).unwrap();
        assert_eq!(system.certificate(&system.names(), &lan, false).unwrap().ca_sha256, first.ca_sha256);
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let kept = Kept::new(vec![device("a")], Arc::new(move |r| drop(tx.lock().unwrap().send(r))));
        let bound = system.start(&config, Box::new(kept.clone())).unwrap();
        assert!(bound.len() == 1 && bound[0].ip() == local[0] && bound[0].port() != 0);
        let code = system.start_pairing().unwrap();
        assert_eq!(code.expose().len(), 22);
        assert!(!system.answer_pairing(true), "nobody asks");
        system.cancel_pairing();
        // Started again (another network): the same pairing, with its lockout.
        let first_pairing = system.pairing.clone().unwrap();
        system.stop();
        system.start(&config, Box::new(kept.clone())).unwrap();
        assert!(Arc::ptr_eq(&first_pairing, system.pairing.as_ref().unwrap()));
        assert!(system.revoke("a"));
        assert!(matches!(rx.try_recv(), Ok(Report::Devices(d)) if d.is_empty()));
        system.revoke_all();
        system.stop();
        system.stop();
        // The devices changed while it was stopped: a new pairing, with them as they are now.
        *kept.list.lock().unwrap() = vec![device("b")];
        system.start(&config, Box::new(kept.clone())).unwrap();
        assert!(!Arc::ptr_eq(&first_pairing, system.pairing.as_ref().unwrap()));
        assert_eq!(system.server.as_ref().unwrap().devices().len(), 1);
        system.stop();
        // Renewed: another CA.
        let renewed = system.certificate(&system.names(), &[], true).unwrap();
        assert_ne!(renewed.ca_sha256, first.ca_sha256);
        system.delete_certificate().unwrap();
        assert!(system.addresses().iter().all(|a| !a.ip.is_loopback()), "the loopback adapter is left out");
    }
}
