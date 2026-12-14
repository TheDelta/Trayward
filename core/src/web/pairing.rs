//! Pairing a phone and recognising it again, without passwords:
//!
//! 1. Trayward shows a QR code with a one-time code ([`Pairing::start`]): 128 random
//!    bits, valid for [`CODE_MINUTES`] minutes, for one phone, at most one at a time.
//!    Wrong tries don't end it: too many to guess it, and anyone on the network could
//!    otherwise end every code the user shows (they count towards the lockouts).
//! 2. The phone sends it (`POST /pair`, with a name for itself) and asks to pair
//!    ([`Pairing::ask`]): the code is used up, and the phone gets a ticket (128 random
//!    bits) to ask with again.
//! 3. The PC asks its user ([`Pairing::answer`]): "Pixel 8 (192.168.1.30) wants to pair",
//!    with a number of 6 random digits that the phone shows too ([`Asking::check`]): the
//!    same on both means it's the phone in the user's hand asking. A code someone else
//!    saw, photographed or caught on the way pairs nothing unless the user allows it. The
//!    request waits [`ASK_MINUTES`] minutes at most.
//! 4. Allowed, the phone's next look with its ticket ([`Pairing::claim`]) gets a key of
//!    its own (256 random bits) once, in a cookie only the browser holds (`HttpOnly`,
//!    `Secure`, `SameSite=Strict`, `__Host-`).
//! 5. Every request after that is recognised by that key: Trayward keeps only its
//!    SHA-256 hash (never the key), and compares hashes in constant time.
//!
//! Each phone can be removed on its own, or all at once; one not seen for
//! [`INACTIVE_DAYS`] days is removed by itself ([`Pairing::expire`]). Wrong codes and unknown keys
//! count against the address they came from: after [`FAILURES_MAX`] within
//! [`WINDOW_MINUTES`] minutes it's refused for [`LOCKOUT_MINUTES`] minutes, and after
//! [`GLOBAL_FAILURES_MAX`] from anywhere, pairing is closed for that long. A known key
//! always works: guessing one is hopeless, so a lockout would only let others lock a
//! phone out. The key of a device removed since Trayward started isn't a guess either: it's
//! refused without counting (its phone, still holding the cookie, would otherwise lock its
//! own address out of pairing again), and the refusal tells the browser to forget it
//! ([`CLEAR_COOKIE`]).

use super::send::{Access, Closed, Pin, Sending, Unlocked};
use crate::os;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::IpAddr;

/// How long a pairing code is valid.
pub const CODE_MINUTES: i64 = 5;
/// How long a phone that sent the right code waits for the PC's answer.
pub const ASK_MINUTES: i64 = 2;
/// Failures from one address within [`WINDOW_MINUTES`] before it's locked out.
pub const FAILURES_MAX: u32 = 5;
/// Failures from all addresses within [`WINDOW_MINUTES`] before pairing is closed.
pub const GLOBAL_FAILURES_MAX: u32 = 50;
pub const WINDOW_MINUTES: i64 = 10;
pub const LOCKOUT_MINUTES: i64 = 10;
/// Addresses whose failures are kept; when there are more, pairing closes.
const ADDRESSES_MAX: usize = 1024;
/// Most characters of a device's name.
pub const NAME_MAX: usize = 40;
/// The cookie that holds a device's key.
pub const COOKIE: &str = "__Host-trayward";
/// The `Set-Cookie` header's value that has the browser forget a key that's refused.
pub const CLEAR_COOKIE: &str = "__Host-trayward=; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=0";
/// How many removed devices' key hashes are kept (in memory only), not to count as failures.
const RETIRED_MAX: usize = 64;
/// How long the browser keeps it: 400 days, the most browsers take.
pub const COOKIE_DAYS: i64 = 400;
/// A device's "last seen" is saved when it moved this far (not on every request).
const SEEN_SAVE_MS: i64 = 10 * 60_000;
/// A paired device not seen for this many days is removed: a phone that was lost, sold
/// or reset doesn't keep a way in for good. (Its cookie lasts longer: [`COOKIE_DAYS`].)
pub const INACTIVE_DAYS: i64 = 90;
/// How often inactive devices are looked for, at most (besides on start).
pub const EXPIRY_CHECK_MINUTES: i64 = 60;

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * MINUTE_MS;

/// A secret (a pairing code or a device's key) as text: overwritten when dropped,
/// never shown in debug output.
pub struct Secret(String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The text itself, moved out (no copy): whoever takes it wipes it.
    pub fn into_inner(mut self) -> String {
        std::mem::take(&mut self.0)
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        // Base64 is ASCII: zeros keep it valid UTF-8 while it's wiped.
        let bytes = std::mem::take(&mut self.0).into_bytes();
        wipe(bytes);
    }
}

/// Overwrites `bytes` before they're freed.
pub(crate) fn wipe(mut bytes: Vec<u8>) {
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

/// Whether `a` and `b` are the same, taking as long whichever byte differs.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let diff = a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y));
    std::hint::black_box(diff) == 0
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// URL-safe base64 without padding.
pub fn base64url(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (u32::from(b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            let index = ((n >> (18 - 6 * i)) & 63) as usize;
            out.push(char::from(ALPHABET.get(index).copied().unwrap_or(b'A')));
        }
    }
    out
}

/// URL-safe base64 without padding, read back strictly (no padding, no other
/// characters, unused bits zero).
pub fn from_base64url(text: &str) -> Option<Vec<u8>> {
    if text.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    for chunk in text.as_bytes().chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            let value = ALPHABET.iter().position(|&a| a == c)? as u32;
            n |= value << (18 - 6 * i);
        }
        let bytes = n.to_be_bytes();
        let keep = chunk.len() - 1;
        // What's left over of the last character must be zero: one spelling per value.
        if bytes.iter().skip(1 + keep).any(|&b| b != 0) {
            return None;
        }
        out.extend(bytes.iter().skip(1).take(keep));
    }
    Some(out)
}

/// A paired phone (or other device), as kept.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Device {
    /// Its own id (random, 16 hex digits), to remove it by.
    pub id: String,
    /// The name it gave itself.
    pub name: String,
    /// The SHA-256 hash of its key, as hex; the key itself is never kept.
    pub key_hash: String,
    /// When it was paired and last seen (unix milliseconds).
    pub paired_at: i64,
    pub last_seen: i64,
    /// It may send text to sessions (given on the PC; see [`super::send`]).
    pub may_send: bool,
    /// When it last did (unix milliseconds; 0: never).
    pub last_sent: i64,
    /// Wrong PINs in a row it sent (kept, so a restart of Trayward gives no new tries).
    pub pin_wrong: u32,
}

/// Where the paired devices are kept: the app's state, or memory in tests.
pub trait Devices: Send {
    fn load(&mut self) -> Vec<Device>;
    fn save(&mut self, devices: &[Device]);
    /// A phone asks to pair (or no longer does: answered, cancelled, run out).
    fn asking(&mut self, _asking: Option<&Asking>) {}
    /// `device` sent a wrong PIN, with `left` tries left.
    fn pin_wrong(&mut self, _device: &Device, _left: u32) {}
    /// `device` lost its right to send: too many wrong PINs.
    fn send_taken(&mut self, _device: &Device) {}
}

/// Devices kept in memory only.
#[derive(Default)]
pub struct Memory(pub std::sync::Arc<std::sync::Mutex<Vec<Device>>>);

impl Devices for Memory {
    fn load(&mut self) -> Vec<Device> {
        self.0.lock().map(|d| d.clone()).unwrap_or_default()
    }

    fn save(&mut self, devices: &[Device]) {
        if let Ok(mut kept) = self.0.lock() {
            *kept = devices.to_vec();
        }
    }
}

/// Why pairing or a key was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The code or key is wrong (or the code ran out).
    Wrong,
    /// Too many failures: try again after this many seconds.
    Locked(u64),
    /// No random numbers or hash from the system.
    Failed,
}

/// Who a request is from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Auth {
    /// A paired device, by its id.
    Device(String),
    /// No key sent.
    None,
    Refused(Refused),
}

/// A phone that sent the right code and waits for the PC's answer, as the PC shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asking {
    /// The name it gave itself.
    pub name: String,
    /// Where it asks from.
    pub from: IpAddr,
    /// Until when it waits (unix milliseconds).
    pub expires: i64,
    /// A number the phone and the PC both show, to compare: 6 random digits, as `482 913`.
    pub check: String,
}

/// The one request to pair that may be open.
struct Pending {
    /// The SHA-256 hash of the phone's ticket.
    ticket: [u8; 32],
    asking: Asking,
    /// The PC's answer, once given.
    answer: Option<bool>,
}

/// The one pairing code that may be open.
struct Code {
    hash: [u8; 32],
    expires: i64,
}

/// Failures within a window, and a lockout.
#[derive(Clone, Copy, Default)]
struct Count {
    since: i64,
    failures: u32,
    locked_until: i64,
}

impl Count {
    /// One more failure at `now`; locks when it's the `max`th within the window.
    fn fail(&mut self, now: i64, max: u32) {
        if now - self.since > WINDOW_MINUTES * MINUTE_MS {
            self.since = now;
            self.failures = 0;
        }
        self.failures += 1;
        if self.failures >= max {
            self.locked_until = now + LOCKOUT_MINUTES * MINUTE_MS;
            self.failures = 0;
        }
    }

    /// Seconds left of its lockout, if locked.
    fn locked(&self, now: i64) -> Option<u64> {
        (self.locked_until > now).then(|| ((self.locked_until - now) as u64).div_ceil(1000))
    }

    fn stale(&self, now: i64) -> bool {
        self.locked(now).is_none() && now - self.since > WINDOW_MINUTES * MINUTE_MS
    }
}

/// Pairing codes, paired devices and failures.
pub struct Pairing {
    store: Box<dyn Devices>,
    devices: Vec<Device>,
    code: Option<Code>,
    pending: Option<Pending>,
    per_address: HashMap<IpAddr, Count>,
    global: Count,
    /// When inactive devices were last looked for.
    checked: i64,
    /// Devices removed as inactive whose streams aren't ended yet ([`Pairing::take_expired`]).
    expired: Vec<String>,
    /// The key hashes of devices removed since the start, newest last: their phones' cookies
    /// are refused without counting as failures.
    retired: Vec<String>,
    /// Sending text from phones: on or off, the PIN, each device's unlock.
    sending: Sending,
}

impl Pairing {
    /// With the devices `store` keeps.
    pub fn new(mut store: Box<dyn Devices>) -> Pairing {
        let devices = store.load();
        Pairing {
            store,
            devices,
            code: None,
            pending: None,
            per_address: HashMap::new(),
            global: Count::default(),
            checked: i64::MIN,
            expired: Vec::new(),
            retired: Vec::new(),
            sending: Sending::default(),
        }
    }

    /// Removes the devices not seen for [`INACTIVE_DAYS`] days: the ids of those, and of
    /// any removed since the last call (by [`Pairing::authenticate`]), whose streams to end.
    pub fn expire(&mut self, now: i64) -> Vec<String> {
        let gone = self.remove_inactive(now);
        let mut all = self.take_expired();
        all.extend(gone);
        all
    }

    /// The devices removed as inactive since the last call, whose streams to end.
    pub fn take_expired(&mut self) -> Vec<String> {
        std::mem::take(&mut self.expired)
    }

    /// The devices `ids` (with a stream open) were seen at `now`.
    pub fn seen(&mut self, ids: &[String], now: i64) {
        let mut save = false;
        for device in self.devices.iter_mut().filter(|d| ids.contains(&d.id)) {
            save |= now.saturating_sub(device.last_seen) >= SEEN_SAVE_MS;
            device.last_seen = device.last_seen.max(now);
        }
        if save {
            self.store.save(&self.devices);
        }
    }

    /// Removes the inactive devices; their ids.
    fn remove_inactive(&mut self, now: i64) -> Vec<String> {
        self.checked = now;
        let mut gone = Vec::new();
        let mut hashes = Vec::new();
        self.devices.retain(|d| {
            let keep = !inactive(d, now);
            if !keep {
                gone.push(d.id.clone());
                hashes.push(d.key_hash.clone());
            }
            keep
        });
        self.retire(hashes);
        if !gone.is_empty() {
            self.store.save(&self.devices);
        }
        gone
    }

    /// A new pairing code, in place of any open one; Trayward shows it (in the QR
    /// code) and forgets it: only its hash is kept.
    pub fn start(&mut self, now: i64) -> Result<Secret, String> {
        self.cancel();
        let mut bytes = [0u8; 16];
        os::random(&mut bytes)?;
        let code = Secret(base64url(&bytes));
        bytes.fill(0);
        self.code = Some(Code { hash: os::sha256(code.expose().as_bytes())?, expires: now + CODE_MINUTES * MINUTE_MS });
        Ok(code)
    }

    /// Closes the open pairing code and request (the window showing them closed).
    pub fn cancel(&mut self) {
        self.code = None;
        self.drop_pending();
    }

    /// Forgets the open request; the PC stops showing it if it waited for an answer.
    fn drop_pending(&mut self) {
        if self.pending.take().is_some_and(|p| p.answer.is_none()) {
            self.store.asking(None);
        }
    }

    /// Whether a pairing code is open.
    pub fn code_open(&self, now: i64) -> bool {
        self.code.as_ref().is_some_and(|c| c.expires > now)
    }

    /// The paired devices.
    pub fn devices(&self) -> &[Device] {
        &self.devices
    }

    /// The device at `from` sent `code` and named itself `name`: it asks to pair, and
    /// the PC is told ([`Devices::asking`]). The ticket it asks with again ([`Pairing::claim`]),
    /// and the number to show ([`Asking::check`]).
    pub fn ask(&mut self, from: IpAddr, code: &str, name: &str, now: i64) -> Result<(Secret, String), Refused> {
        let at = bucket(from);
        if let Some(secs) = self.locked(at, now) {
            return Err(Refused::Locked(secs));
        }
        if let Some(secs) = self.global.locked(now) {
            return Err(Refused::Locked(secs));
        }
        let hash = os::sha256(code.as_bytes()).map_err(|_| Refused::Failed)?;
        let right = self.code.as_ref().is_some_and(|c| c.expires > now && same(&c.hash, &hash));
        if !right {
            if self.code.as_ref().is_some_and(|c| c.expires <= now) {
                self.code = None;
            }
            self.fail(at, now);
            return Err(Refused::Wrong);
        }
        self.code = None;
        let mut bytes = [0u8; 16];
        os::random(&mut bytes).map_err(|_| Refused::Failed)?;
        let ticket = Secret(base64url(&bytes));
        bytes.fill(0);
        let hash = os::sha256(ticket.expose().as_bytes()).map_err(|_| Refused::Failed)?;
        let check = check_number().map_err(|_| Refused::Failed)?;
        self.per_address.remove(&at);
        let asking = Asking {
            name: clean_name(name),
            from: from.to_canonical(),
            expires: now + ASK_MINUTES * MINUTE_MS,
            check: check.clone(),
        };
        self.store.asking(Some(&asking));
        self.pending = Some(Pending { ticket: hash, asking, answer: None });
        Ok((ticket, check))
    }

    /// The PC's user answered the open request: allowed, or not. Whether one waited.
    pub fn answer(&mut self, allow: bool, now: i64) -> bool {
        let Some(p) = self.pending.as_mut().filter(|p| p.answer.is_none() && p.asking.expires > now) else {
            return false;
        };
        p.answer = Some(allow);
        // Time for the phone's next look, however late the answer came.
        p.asking.expires = p.asking.expires.max(now + MINUTE_MS);
        self.store.asking(None);
        true
    }

    /// The device at `from` asks again with its `ticket`: nothing yet (no answer), or,
    /// allowed, the device as kept and its key (to hand over once, in the cookie).
    /// Refused when it wasn't allowed, ran out, or isn't the device that asked.
    pub fn claim(&mut self, from: IpAddr, ticket: &str, now: i64) -> Result<Option<(Device, Secret)>, Refused> {
        let at = bucket(from);
        if let Some(secs) = self.locked(at, now) {
            return Err(Refused::Locked(secs));
        }
        let hash = os::sha256(ticket.as_bytes()).map_err(|_| Refused::Failed)?;
        let Some((answer, expires, name)) = self
            .pending
            .as_ref()
            .filter(|p| same(&p.ticket, &hash) && bucket(p.asking.from) == at)
            .map(|p| (p.answer, p.asking.expires, p.asking.name.clone()))
        else {
            self.fail(at, now);
            return Err(Refused::Wrong);
        };
        if expires <= now {
            self.drop_pending();
            return Err(Refused::Wrong);
        }
        match answer {
            None => Ok(None),
            Some(false) => {
                self.pending = None;
                Err(Refused::Wrong)
            }
            Some(true) => {
                self.pending = None;
                self.add(&name, now).map(Some)
            }
        }
    }

    /// Pairs a new device named `name`: the device as kept, and its key.
    fn add(&mut self, name: &str, now: i64) -> Result<(Device, Secret), Refused> {
        let mut key = [0u8; 32];
        let mut id = [0u8; 8];
        os::random(&mut key).and_then(|()| os::random(&mut id)).map_err(|_| Refused::Failed)?;
        let key_hash = os::sha256(&key).map_err(|_| Refused::Failed);
        let secret = Secret(base64url(&key));
        key.fill(0);
        let device = Device {
            id: id.iter().map(|b| format!("{b:02x}")).collect(),
            name: name.to_string(),
            key_hash: hex(&key_hash?),
            paired_at: now,
            last_seen: now,
            may_send: false,
            last_sent: 0,
            pin_wrong: 0,
        };
        self.devices.push(device.clone());
        self.store.save(&self.devices);
        Ok((device, secret))
    }

    /// Asks, is allowed and claims at once (tests).
    #[cfg(test)]
    pub(crate) fn pair(&mut self, from: IpAddr, code: &str, name: &str, now: i64) -> Result<(Device, Secret), Refused> {
        let (ticket, _) = self.ask(from, code, name, now)?;
        self.answer(true, now);
        self.claim(from, ticket.expose(), now)?.ok_or(Refused::Failed)
    }

    /// Who sent a request from `from` with the `Cookie` header `cookie`.
    pub fn authenticate(&mut self, from: IpAddr, cookie: Option<&str>, now: i64) -> Auth {
        let Some(key) = cookie.and_then(cookie_value) else { return Auth::None };
        if now.saturating_sub(self.checked) >= EXPIRY_CHECK_MINUTES * MINUTE_MS {
            let gone = self.remove_inactive(now);
            self.expired.extend(gone);
        }
        let from = bucket(from);
        let hash = from_base64url(key).filter(|k| k.len() == 32).map(|mut k| {
            let hash = os::sha256(&k);
            k.fill(0);
            hash
        });
        let hash = match hash {
            Some(Ok(hash)) => Some(hash),
            Some(Err(_)) => return Auth::Refused(Refused::Failed),
            None => None,
        };
        // Every device is compared, found or not: as long either way.
        let mut found = None;
        if let Some(hash) = hash {
            let hash = hex(&hash);
            for (i, device) in self.devices.iter().enumerate() {
                if same(device.key_hash.as_bytes(), hash.as_bytes()) {
                    found = Some(i);
                }
            }
        }
        let Some(device) = found.and_then(|i| self.devices.get_mut(i)) else {
            // A removed device's: not a guess.
            if let Some(hash) = hash.map(|h| hex(&h)) {
                let mut retired = false;
                for old in &self.retired {
                    retired |= same(old.as_bytes(), hash.as_bytes());
                }
                if retired {
                    return Auth::Refused(Refused::Wrong);
                }
            }
            if let Some(secs) = self.locked(from, now) {
                return Auth::Refused(Refused::Locked(secs));
            }
            self.fail(from, now);
            return Auth::Refused(Refused::Wrong);
        };
        // Inactive since the last look: removed now, not let in once more.
        if inactive(device, now) {
            let id = device.id.clone();
            self.revoke(&id);
            self.expired.push(id);
            return Auth::Refused(Refused::Wrong);
        }
        let save = now - device.last_seen >= SEEN_SAVE_MS;
        device.last_seen = device.last_seen.max(now);
        let id = device.id.clone();
        if save {
            self.store.save(&self.devices);
        }
        Auth::Device(id)
    }

    /// Removes the device `id`; whether it was there.
    pub fn revoke(&mut self, id: &str) -> bool {
        self.sending.forget(id);
        let hashes = self.devices.iter().filter(|d| d.id == id).map(|d| d.key_hash.clone()).collect();
        self.retire(hashes);
        let before = self.devices.len();
        self.devices.retain(|d| d.id != id);
        let removed = self.devices.len() != before;
        if removed {
            self.store.save(&self.devices);
        }
        removed
    }

    /// Removes every device.
    pub fn revoke_all(&mut self) {
        for device in &self.devices {
            self.sending.forget(&device.id);
        }
        let hashes = self.devices.iter().map(|d| d.key_hash.clone()).collect();
        self.retire(hashes);
        self.devices.clear();
        self.store.save(&self.devices);
    }

    /// The paired device `id`.
    pub fn device(&self, id: &str) -> Option<&Device> {
        self.devices.iter().find(|d| d.id == id)
    }

    /// Sending text from phones on with `pin`, or off (`None`): switched off from on, every
    /// device loses its right to. A pairing that never had it on (a server just started,
    /// before the app's PIN came) takes nothing away.
    ///
    /// The wrong PINs devices sent count on from where they were (a server just started, the
    /// same PIN given again), but not past a new PIN, or switching off: those start every
    /// count anew.
    pub fn configure_sending(&mut self, pin: Option<Pin>) {
        if pin.is_none() && self.sending.on() && self.devices.iter().any(|d| d.may_send) {
            self.devices.iter_mut().for_each(|d| d.may_send = false);
            self.store.save(&self.devices);
        }
        let fresh = !self.sending.on();
        let changed = !self.sending.has(pin.as_ref());
        self.sending.configure(pin);
        if fresh && self.sending.on() {
            for d in &self.devices {
                self.sending.seed_wrong(&d.id, d.pin_wrong);
            }
        } else if changed && self.devices.iter().any(|d| d.pin_wrong > 0) {
            self.devices.iter_mut().for_each(|d| d.pin_wrong = 0);
            self.store.save(&self.devices);
        }
    }

    /// Gives device `id` the right to send (only while sending is on), or takes it back;
    /// whether it changed. Either way its PIN is due again.
    pub fn allow_send(&mut self, id: &str, allow: bool) -> bool {
        if allow && !self.sending.on() {
            return false;
        }
        let Some(device) = self.devices.iter_mut().find(|d| d.id == id && d.may_send != allow) else { return false };
        device.may_send = allow;
        // Its PIN anew: the wrong ones it sent so far don't count any more, after a restart neither.
        device.pin_wrong = 0;
        self.sending.forget(id);
        self.store.save(&self.devices);
        true
    }

    fn allowed(&self, id: &str) -> bool {
        self.device(id).is_some_and(|d| d.may_send)
    }

    /// What device `id` may do now ([`Access`]).
    pub fn access(&self, id: &str, now: i64) -> Access {
        self.sending.access(id, self.allowed(id), now)
    }

    /// Device `id` sends `pin`: wrong, the app is told (for its log); wrong for the last time,
    /// its right is gone, and the app told that.
    pub fn unlock(&mut self, id: &str, pin: &str, now: i64) -> Unlocked {
        match self.begin_unlock(id, now) {
            Ok(kept) => {
                let right = kept.matches(pin);
                self.finish_unlock(id, &kept, right, now)
            }
            Err(unlocked) => unlocked,
        }
    }

    /// Device `id` sends a PIN: what to compare it with, outside the lock that holds this
    /// (comparing takes a while on purpose); then [`Pairing::finish_unlock`]. One at a time
    /// per device.
    pub fn begin_unlock(&mut self, id: &str, now: i64) -> Result<Pin, Unlocked> {
        self.sending.begin_unlock(id, self.allowed(id), now)
    }

    /// Device `id`'s PIN, compared with `kept`, was `right` or not: as [`Pairing::unlock`].
    pub fn finish_unlock(&mut self, id: &str, kept: &Pin, right: bool, now: i64) -> Unlocked {
        let unlocked = self.sending.finish_unlock(id, self.allowed(id), kept, right, now);
        let wrong = self.sending.wrong(id);
        let Some(device) = self.devices.iter_mut().find(|d| d.id == id) else { return unlocked };
        let taken = unlocked == Unlocked::Taken;
        let changed = taken || device.pin_wrong != wrong;
        device.may_send &= !taken;
        device.pin_wrong = wrong;
        let device = device.clone();
        if changed {
            self.store.save(&self.devices);
        }
        // Told every time, whatever was kept before.
        match unlocked {
            Unlocked::Wrong(left) => self.store.pin_wrong(&device, left),
            Unlocked::Taken => self.store.send_taken(&device),
            _ => {}
        }
        unlocked
    }

    /// Whether device `id` may send now.
    pub fn may_send(&self, id: &str, now: i64) -> Result<(), Closed> {
        self.sending.may_send(id, self.allowed(id), now)
    }

    /// Device `id` sends now, if it may: its gap to the next text starts, so a second
    /// request can't slip in while this one is typed. What [`Pairing::not_sent`] takes
    /// if the session can't take it.
    pub fn start_send(&mut self, id: &str, now: i64) -> Result<Option<i64>, Closed> {
        self.may_send(id, now)?;
        Ok(self.sending.sent(id, now))
    }

    /// Device `id` reads a dialog now, if it didn't a moment ago; else in how many seconds.
    pub fn look(&mut self, id: &str, now: i64) -> Result<(), u64> {
        self.sending.look(id, now)
    }

    /// Device `id` answers a dialog now, if it didn't a moment ago; else in how many seconds.
    pub fn answering(&mut self, id: &str, now: i64) -> Result<(), u64> {
        self.sending.answering(id, now)
    }

    /// Device `id`'s text went nowhere (the session couldn't take one, nothing was typed):
    /// its gap counts from `before` again.
    pub fn not_sent(&mut self, id: &str, before: Option<i64>) {
        self.sending.give_back(id, before);
    }

    /// Device `id`'s text was typed and sent at `now` (for the device list).
    pub fn sent(&mut self, id: &str, now: i64) {
        if let Some(device) = self.devices.iter_mut().find(|d| d.id == id) {
            device.last_sent = now;
            self.store.save(&self.devices);
        }
    }

    /// Keeps the key hashes of removed devices (the newest [`RETIRED_MAX`]).
    fn retire(&mut self, hashes: Vec<String>) {
        self.retired.extend(hashes);
        let over = self.retired.len().saturating_sub(RETIRED_MAX);
        self.retired.drain(..over);
    }

    /// Seconds `from` is still locked out for, if it is.
    fn locked(&self, from: IpAddr, now: i64) -> Option<u64> {
        self.per_address.get(&from).and_then(|c| c.locked(now))
    }

    /// A failure from `from`.
    fn fail(&mut self, from: IpAddr, now: i64) {
        self.global.fail(now, GLOBAL_FAILURES_MAX);
        if !self.per_address.contains_key(&from) && self.per_address.len() >= ADDRESSES_MAX {
            self.per_address.retain(|_, c| !c.stale(now));
            if self.per_address.len() >= ADDRESSES_MAX {
                // Failures from more addresses than can be followed: close pairing.
                self.global.locked_until = now + LOCKOUT_MINUTES * MINUTE_MS;
                return;
            }
        }
        self.per_address.entry(from).or_default().fail(now, FAILURES_MAX);
    }
}

/// 6 random digits to compare, as `482 913`: every number as likely (no modulo bias).
fn check_number() -> Result<String, String> {
    const ROOM: u32 = 1_000_000;
    // The largest multiple of ROOM a u32 holds: draws from there up are drawn again.
    let fair = u32::MAX - u32::MAX % ROOM;
    loop {
        let mut bytes = [0u8; 4];
        os::random(&mut bytes)?;
        let n = u32::from_le_bytes(bytes);
        if n < fair {
            return Ok(check_text(n % ROOM));
        }
    }
}

/// `n` (below a million) as the number to compare: two groups of 3 digits, `482 913`.
fn check_text(n: u32) -> String {
    format!("{:03} {:03}", n / 1000 % 1000, n % 1000)
}

/// Whether `device` wasn't seen for [`INACTIVE_DAYS`] days at `now`.
fn inactive(device: &Device, now: i64) -> bool {
    now.saturating_sub(device.last_seen.max(device.paired_at)) >= INACTIVE_DAYS * DAY_MS
}

/// Where failures are counted: an IPv4 address, or an IPv6 address's network (its
/// first 64 bits: one device can pick any address in it).
fn bucket(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let mut octets = v6.octets();
                octets.iter_mut().skip(8).for_each(|b| *b = 0);
                IpAddr::from(octets)
            }
        },
        v4 => v4,
    }
}

/// The key in a `Cookie` header, if it has one.
fn cookie_value(header: &str) -> Option<&str> {
    header.split(';').find_map(|pair| pair.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

/// The `Set-Cookie` header's value that hands `key` over, made in a buffer of its size (never
/// grown, so no copy of the key is left behind).
pub fn set_cookie(key: &Secret) -> Secret {
    let rest = format!("; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age={}", COOKIE_DAYS * 86_400);
    let mut out = String::with_capacity(COOKIE.len() + 1 + key.expose().len() + rest.len());
    out.push_str(COOKIE);
    out.push('=');
    out.push_str(key.expose());
    out.push_str(&rest);
    Secret(out)
}

/// A device's name as kept: one line of at most [`NAME_MAX`] printable characters, with
/// nothing invisible that changes how it looks.
fn clean_name(name: &str) -> String {
    let flat: String =
        name.chars().filter(|&c| !invisible_format(c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    // Line and paragraph separators (U+2028, U+2029) are whitespace: one space, as a tab is.
    let words: Vec<&str> = flat.split_whitespace().collect();
    words.join(" ").chars().take(NAME_MAX).collect::<String>().trim_end().to_string()
}

/// Unicode's invisible format characters (general category Cf, which std doesn't know),
/// so a name can't fake its look in the device list: bidi controls (U+061C, LRM and RLM,
/// the embeddings and overrides U+202A-202E, the isolates U+2066-2069), zero-width ones
/// (U+200B-200D, the word joiner and invisible operators U+2060-2064, the BOM U+FEFF),
/// the soft hyphen, the Mongolian vowel separator, the deprecated U+206A-206F,
/// interlinear annotations and tags. A ZWJ inside an emoji goes too: it shows as its parts.
pub(crate) fn invisible_format(c: char) -> bool {
    matches!(c,
        '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const T0: i64 = 1_800_000_000_000;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn pairing() -> (Pairing, Arc<Mutex<Vec<Device>>>) {
        let kept = Arc::new(Mutex::new(Vec::new()));
        (Pairing::new(Box::new(Memory(kept.clone()))), kept)
    }

    fn cookie(key: &Secret) -> String {
        format!("other=1; {COOKIE}={}", key.expose())
    }

    #[test]
    fn base64url_both_ways() {
        for len in 0..40usize {
            let data: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
            let text = base64url(&data);
            assert_eq!(text.len(), (len * 4).div_ceil(3));
            assert!(!text.contains(['+', '/', '=']));
            assert_eq!(from_base64url(&text), Some(data));
        }
        assert_eq!(base64url(b"\xfb\xff"), "-_8");
        for bad in ["A", "AB=", "AB+C", "A B", "-_9", "ä", "AAAAA"] {
            assert_eq!(from_base64url(bad), None, "{bad}");
        }
    }

    #[test]
    fn compares_in_constant_time() {
        assert!(same(b"abc", b"abc") && same(b"", b""));
        assert!(!same(b"abc", b"abd") && !same(b"abc", b"ab") && !same(b"xbc", b"abc"));
    }

    #[test]
    fn a_code_pairs_one_device_once() {
        let (mut p, kept) = pairing();
        assert!(!p.code_open(T0));
        let code = p.start(T0).unwrap();
        assert_eq!(code.expose().len(), 22);
        assert_eq!(format!("{code:?}"), "Secret(…)");
        assert!(p.code_open(T0));
        let (device, key) = p.pair(ip("192.168.1.30"), code.expose(), "  Pixel\t8\n  phone ", T0 + 1000).unwrap();
        assert_eq!((device.name.as_str(), device.paired_at, device.id.len()), ("Pixel 8 phone", T0 + 1000, 16));
        assert_eq!(key.expose().len(), 43);
        // Kept: the hash of the key, never the key.
        let stored = kept.lock().unwrap().clone();
        assert_eq!(stored, std::slice::from_ref(&device));
        let json = serde_json::to_string(&stored).unwrap();
        assert!(!json.contains(key.expose()) && !json.contains(code.expose()));
        assert_eq!(device.key_hash, hex(&os::sha256(&from_base64url(key.expose()).unwrap()).unwrap()));
        // Used: gone.
        assert!(!p.code_open(T0 + 1000));
        assert_eq!(p.pair(ip("192.168.1.31"), code.expose(), "x", T0 + 2000).err(), Some(Refused::Wrong));
        // The key works, from anywhere.
        assert_eq!(p.authenticate(ip("10.0.0.9"), Some(&cookie(&key)), T0 + 3000), Auth::Device(device.id.clone()));
        // Found again after a restart.
        let mut again = Pairing::new(Box::new(Memory(kept)));
        assert_eq!(again.authenticate(ip("10.0.0.9"), Some(&cookie(&key)), T0), Auth::Device(device.id));
        let cookie_header = set_cookie(&key);
        assert_eq!(
            cookie_header.expose(),
            format!("__Host-trayward={}; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=34560000", key.expose())
        );
        // Made in a buffer of its size, and moved out whole.
        assert_eq!(cookie_header.0.capacity(), cookie_header.0.len());
        let expected = cookie_header.expose().to_string();
        assert_eq!(cookie_header.into_inner(), expected);
    }

    #[test]
    fn pairs_only_what_the_pc_allows() {
        /// What the PC was told about requests to pair.
        #[derive(Clone, Default)]
        struct Told(Arc<Mutex<Vec<Option<Asking>>>>);
        impl Devices for Told {
            fn load(&mut self) -> Vec<Device> {
                Vec::new()
            }
            fn save(&mut self, _: &[Device]) {}
            fn asking(&mut self, asking: Option<&Asking>) {
                self.0.lock().unwrap().push(asking.cloned());
            }
        }
        let told = Told::default();
        let last = || told.0.lock().unwrap().last().cloned();
        let mut p = Pairing::new(Box::new(told.clone()));
        let phone = ip("::ffff:192.168.1.30");
        let code = p.start(T0).unwrap();
        let (ticket, check) = p.ask(phone, code.expose(), " Pixel ", T0).unwrap();
        let asking = Asking {
            name: "Pixel".into(),
            from: ip("192.168.1.30"),
            expires: T0 + ASK_MINUTES * MINUTE_MS,
            check: check.clone(),
        };
        assert_eq!(last(), Some(Some(asking)));
        // The number to compare: 6 digits, in two groups.
        assert!(
            check.len() == 7
                && check.chars().enumerate().all(|(i, c)| if i == 3 { c == ' ' } else { c.is_ascii_digit() })
        );
        // The code is used up; the ticket waits for an answer.
        assert!(!p.code_open(T0));
        assert_eq!(p.claim(phone, ticket.expose(), T0 + 1000).unwrap().map(|(d, _)| d), None);
        // Not from elsewhere, and not with another ticket.
        assert_eq!(p.claim(ip("192.168.1.31"), ticket.expose(), T0).err(), Some(Refused::Wrong));
        assert_eq!(p.claim(phone, "wrong", T0).err(), Some(Refused::Wrong));
        assert!(p.devices().is_empty());
        // Allowed: the next look pairs it, once.
        assert!(p.answer(true, T0 + 2000) && !p.answer(true, T0 + 2000));
        assert_eq!(last(), Some(None));
        let (device, _) = p.claim(phone, ticket.expose(), T0 + 3000).unwrap().unwrap();
        assert_eq!(device.name, "Pixel");
        assert_eq!(p.claim(phone, ticket.expose(), T0 + 4000).err(), Some(Refused::Wrong));
        // Denied: refused, and nothing paired.
        let code = p.start(T0).unwrap();
        let (ticket, _) = p.ask(phone, code.expose(), "Other", T0).unwrap();
        assert!(p.answer(false, T0));
        assert_eq!(p.claim(phone, ticket.expose(), T0).err(), Some(Refused::Wrong));
        assert_eq!(p.devices().len(), 1);
        // Unanswered: it runs out, and the PC stops asking.
        let code = p.start(T0).unwrap();
        let (ticket, _) = p.ask(phone, code.expose(), "Late", T0).unwrap();
        let out = T0 + ASK_MINUTES * MINUTE_MS;
        assert!(!p.answer(true, out));
        assert_eq!(p.claim(phone, ticket.expose(), out).err(), Some(Refused::Wrong));
        assert_eq!(last(), Some(None));
        // Allowed at the last moment: still time for the phone's next look.
        let code = p.start(T0).unwrap();
        let (ticket, _) = p.ask(phone, code.expose(), "Just", T0).unwrap();
        assert!(p.answer(true, out - 1));
        assert!(p.claim(phone, ticket.expose(), out + 1000).unwrap().is_some());
        // A new code or a closed window ends an open request.
        let code = p.start(T0).unwrap();
        let (ticket, _) = p.ask(phone, code.expose(), "Gone", T0).unwrap();
        p.cancel();
        assert_eq!(last(), Some(None));
        assert!(!p.answer(true, T0));
        assert_eq!(p.claim(phone, ticket.expose(), T0).err(), Some(Refused::Wrong));
        assert_eq!(p.devices().len(), 2);
    }

    #[test]
    fn a_code_runs_out() {
        let (mut p, _) = pairing();
        let code = p.start(T0).unwrap();
        let expired = T0 + CODE_MINUTES * MINUTE_MS;
        assert!(p.code_open(expired - 1) && !p.code_open(expired));
        assert_eq!(p.pair(ip("192.168.1.30"), code.expose(), "x", expired).err(), Some(Refused::Wrong));
        assert!(p.code.is_none());
        // A new code replaces the old one; cancelling closes it.
        let old = p.start(T0).unwrap();
        let new = p.start(T0).unwrap();
        assert_eq!(p.pair(ip("192.168.1.30"), old.expose(), "x", T0).err(), Some(Refused::Wrong));
        p.cancel();
        assert_eq!(p.pair(ip("192.168.1.31"), new.expose(), "x", T0).err(), Some(Refused::Wrong));
    }

    #[test]
    fn wrong_tries_leave_a_code_open() {
        let (mut p, _) = pairing();
        let code = p.start(T0).unwrap();
        // Wrong tries from different addresses (none of them locked out): someone else on the
        // network can't end the code the user's phone is about to send.
        for i in 0..10 {
            assert_eq!(p.pair(ip(&format!("192.168.1.{i}")), "wrong", "x", T0).err(), Some(Refused::Wrong));
        }
        assert!(p.code_open(T0));
        assert!(p.pair(ip("192.168.1.99"), code.expose(), "x", T0).is_ok());
    }

    /// A removed phone that still holds its cookie doesn't lock its own address out of
    /// pairing again; a key never handed out still counts.
    #[test]
    fn a_removed_devices_key_is_no_failure() {
        let (mut p, _) = pairing();
        let phone = ip("192.168.1.40");
        let mut keys = Vec::new();
        for name in ["one", "two", "three"] {
            let code = p.start(T0).unwrap();
            keys.push(p.pair(phone, code.expose(), name, T0).unwrap());
        }
        let [(one, one_key), (_, two_key), (_, three_key)] = keys.try_into().ok().unwrap();
        assert!(p.revoke(&one.id));
        p.revoke_all();
        for _ in 0..FAILURES_MAX * 2 {
            for key in [&one_key, &two_key, &three_key] {
                assert_eq!(p.authenticate(phone, Some(&cookie(key)), T0), Auth::Refused(Refused::Wrong));
            }
        }
        let code = p.start(T0).unwrap();
        let (_, again) = p.pair(phone, code.expose(), "one", T0).unwrap();
        assert!(matches!(p.authenticate(phone, Some(&cookie(&again)), T0), Auth::Device(_)));
        // Removed as inactive: the same.
        let later = T0 + INACTIVE_DAYS * DAY_MS;
        assert_eq!(p.expire(later).len(), 1);
        for _ in 0..FAILURES_MAX {
            assert_eq!(p.authenticate(phone, Some(&cookie(&again)), later), Auth::Refused(Refused::Wrong));
        }
        let code = p.start(later).unwrap();
        assert!(p.pair(phone, code.expose(), "one", later).is_ok());
        // Only the newest are kept.
        for _ in 0..RETIRED_MAX {
            p.retire(vec![String::new()]);
        }
        assert_eq!(p.retired.len(), RETIRED_MAX);
        for _ in 0..FAILURES_MAX {
            p.authenticate(phone, Some(&cookie(&one_key)), later);
        }
        assert!(matches!(p.authenticate(phone, Some(&cookie(&one_key)), later), Auth::Refused(Refused::Locked(_))));
    }

    #[test]
    fn locks_out_an_address_that_keeps_failing() {
        let (mut p, _) = pairing();
        let bad = ip("192.168.1.66");
        for _ in 0..FAILURES_MAX {
            assert_eq!(p.authenticate(bad, Some(&format!("{COOKIE}=nope")), T0), Auth::Refused(Refused::Wrong));
        }
        let code = p.start(T0).unwrap();
        let lockout = (LOCKOUT_MINUTES * 60) as u64;
        assert_eq!(p.pair(bad, code.expose(), "x", T0).err(), Some(Refused::Locked(lockout)));
        assert_eq!(
            p.authenticate(bad, Some(&format!("{COOKIE}=nope")), T0 + 1000),
            Auth::Refused(Refused::Locked(lockout - 1))
        );
        // Its whole IPv6 network goes with it, not its neighbours.
        let six = ip("fd00:1:2:3::1");
        for _ in 0..FAILURES_MAX {
            p.authenticate(six, Some(&format!("{COOKIE}=x")), T0);
        }
        assert!(matches!(
            p.authenticate(ip("fd00:1:2:3::99"), Some(&format!("{COOKIE}=x")), T0),
            Auth::Refused(Refused::Locked(_))
        ));
        assert_eq!(
            p.authenticate(ip("fd00:1:2:4::1"), Some(&format!("{COOKIE}=x")), T0),
            Auth::Refused(Refused::Wrong)
        );
        // Others pair meanwhile; and after the lockout, so does it.
        let (_, key) = p.pair(ip("192.168.1.67"), code.expose(), "x", T0).unwrap();
        // A known key works even from a locked-out address.
        assert!(matches!(p.authenticate(bad, Some(&cookie(&key)), T0), Auth::Device(_)));
        let later = T0 + LOCKOUT_MINUTES * MINUTE_MS;
        let code = p.start(later).unwrap();
        assert!(p.pair(bad, code.expose(), "x", later).is_ok());
        // Failures spread out over more than the window don't add up.
        let slow = ip("192.168.1.70");
        for i in 0..(FAILURES_MAX * 2) {
            let at = T0 + i64::from(i) * (WINDOW_MINUTES * MINUTE_MS / 2 + 1);
            assert_eq!(p.authenticate(slow, Some(&format!("{COOKIE}=x")), at), Auth::Refused(Refused::Wrong), "{i}");
        }
    }

    #[test]
    fn closes_pairing_after_many_failures_anywhere() {
        let (mut p, _) = pairing();
        let code = p.start(T0).unwrap();
        for i in 0..GLOBAL_FAILURES_MAX {
            p.authenticate(ip(&format!("10.0.{}.{}", i / 200, i % 200)), Some(&format!("{COOKIE}=x")), T0);
        }
        assert!(matches!(p.pair(ip("10.9.9.9"), code.expose(), "x", T0), Err(Refused::Locked(_))));
        // Too many addresses to follow: closed too.
        let (mut p, _) = pairing();
        for i in 0..ADDRESSES_MAX as u32 {
            let at = T0 + i64::from(i) * (WINDOW_MINUTES * MINUTE_MS / 40);
            p.authenticate(IpAddr::from((0x0a00_0000 + i).to_be_bytes()), Some(&format!("{COOKIE}=x")), at);
        }
        assert!(p.per_address.len() <= ADDRESSES_MAX);
        let (mut p, _) = pairing();
        for i in 0..=ADDRESSES_MAX as u32 {
            p.per_address.insert(
                IpAddr::from((0x0b00_0000 + i).to_be_bytes()),
                Count { since: T0, failures: 1, locked_until: 0 },
            );
        }
        let code = p.start(T0).unwrap();
        p.authenticate(ip("12.0.0.1"), Some(&format!("{COOKIE}=x")), T0);
        assert!(matches!(p.pair(ip("12.0.0.2"), code.expose(), "x", T0), Err(Refused::Locked(_))));
    }

    #[test]
    fn no_key_is_no_failure() {
        let (mut p, _) = pairing();
        for header in [None, Some(""), Some("other=1"), Some("__Host-trayward_x=1"), Some("trayward=abc")] {
            assert_eq!(p.authenticate(ip("192.168.1.5"), header, T0), Auth::None, "{header:?}");
        }
        assert!(p.per_address.is_empty());
        // A key of the wrong length or spelling is a wrong one.
        assert_eq!(p.authenticate(ip("192.168.1.5"), Some(&format!("{COOKIE}=")), T0), Auth::Refused(Refused::Wrong));
        assert_eq!(
            p.authenticate(ip("192.168.1.5"), Some(&format!("{COOKIE}={}", base64url(&[1; 31]))), T0),
            Auth::Refused(Refused::Wrong)
        );
    }

    #[test]
    fn revokes_one_or_all() {
        let (mut p, kept) = pairing();
        let mut keys = Vec::new();
        for name in ["a", "b", "c"] {
            let code = p.start(T0).unwrap();
            keys.push(p.pair(ip("192.168.1.30"), code.expose(), name, T0).unwrap());
        }
        assert_eq!(p.devices().len(), 3);
        assert!(p.revoke(&keys[0].0.id) && !p.revoke(&keys[0].0.id));
        assert_eq!(kept.lock().unwrap().len(), 2);
        assert_eq!(p.authenticate(ip("192.168.1.30"), Some(&cookie(&keys[0].1)), T0), Auth::Refused(Refused::Wrong));
        assert!(matches!(p.authenticate(ip("192.168.1.30"), Some(&cookie(&keys[1].1)), T0), Auth::Device(_)));
        p.revoke_all();
        assert!(p.devices().is_empty() && kept.lock().unwrap().is_empty());
        assert_eq!(p.authenticate(ip("192.168.1.31"), Some(&cookie(&keys[2].1)), T0), Auth::Refused(Refused::Wrong));
    }

    #[test]
    fn saves_last_seen_now_and_then() {
        let (mut p, kept) = pairing();
        let code = p.start(T0).unwrap();
        let (device, key) = p.pair(ip("192.168.1.30"), code.expose(), "x", T0).unwrap();
        p.authenticate(ip("192.168.1.30"), Some(&cookie(&key)), T0 + 1000);
        assert_eq!(p.devices()[0].last_seen, T0 + 1000);
        assert_eq!(kept.lock().unwrap()[0].last_seen, T0);
        p.authenticate(ip("192.168.1.30"), Some(&cookie(&key)), T0 + 1000 + SEEN_SAVE_MS);
        assert_eq!(kept.lock().unwrap()[0].last_seen, T0 + 1000 + SEEN_SAVE_MS);
        assert_eq!(device.last_seen, T0);
    }

    #[test]
    fn removes_devices_not_seen_for_long() {
        let (mut p, kept) = pairing();
        let pair = |p: &mut Pairing, name: &str, at: i64| {
            let code = p.start(at).unwrap();
            p.pair(ip("192.168.1.30"), code.expose(), name, at).unwrap()
        };
        let (old, old_key) = pair(&mut p, "old", T0);
        let (busy, busy_key) = pair(&mut p, "busy", T0);
        let (streaming, _) = pair(&mut p, "streaming", T0);
        let limit = INACTIVE_DAYS * DAY_MS;
        // Seen: by a request, or by a stream that's open.
        p.authenticate(ip("192.168.1.30"), Some(&cookie(&busy_key)), T0 + limit / 2);
        p.seen(std::slice::from_ref(&streaming.id), T0 + limit / 2);
        p.seen(&["unknown".into()], T0 + limit / 2);
        assert_eq!(kept.lock().unwrap()[2].last_seen, T0 + limit / 2);
        // Not yet.
        assert!(p.expire(T0 + limit - 1).is_empty());
        assert_eq!(p.devices().len(), 3);
        // The one not seen for 90 days: gone, and kept so.
        assert_eq!(p.expire(T0 + limit), [old.id.as_str()]);
        assert_eq!(p.devices().len(), 2);
        assert_eq!(kept.lock().unwrap().len(), 2);
        assert_eq!(
            p.authenticate(ip("192.168.1.30"), Some(&cookie(&old_key)), T0 + limit),
            Auth::Refused(Refused::Wrong)
        );
        // The others, 90 days after they were last seen, at their next request: refused
        // and removed at once (though the hourly look isn't due).
        let later = T0 + limit / 2 + limit;
        assert!(p.expire(later - 1).is_empty());
        assert_eq!(p.authenticate(ip("192.168.1.30"), Some(&cookie(&busy_key)), later), Auth::Refused(Refused::Wrong));
        assert_eq!(p.take_expired(), [busy.id.as_str()]);
        assert!(p.take_expired().is_empty());
        assert_eq!(p.devices().len(), 1);
        // The hourly look, on any request: removes the rest, to end their streams.
        let much_later = later + EXPIRY_CHECK_MINUTES * MINUTE_MS;
        assert_eq!(
            p.authenticate(ip("192.168.1.31"), Some(&format!("{COOKIE}=x")), much_later),
            Auth::Refused(Refused::Wrong)
        );
        assert!(p.devices().is_empty() && kept.lock().unwrap().is_empty());
        assert_eq!(p.expire(much_later), [streaming.id]);
        // A device kept without a "last seen" counts from when it was paired.
        let device = Device { id: "a".into(), paired_at: T0, ..Device::default() };
        assert!(!inactive(&device, T0 + limit - 1) && inactive(&device, T0 + limit));
    }

    #[test]
    fn names_are_one_short_line() {
        assert_eq!(clean_name(&"x".repeat(100)).chars().count(), NAME_MAX);
        assert_eq!(clean_name("a\u{0}b\u{1b}[31m"), "a b [31m");
        assert_eq!(clean_name(&format!("{}  b", "a".repeat(NAME_MAX - 1))), "a".repeat(NAME_MAX - 1));
        assert_eq!(clean_name(""), "");
        // Nothing invisible that changes how it looks: bidi controls, zero-width and other
        // format characters go; line and paragraph separators are a space.
        assert_eq!(clean_name("Pixel \u{202E}7gnp.exe"), "Pixel 7gnp.exe");
        assert_eq!(clean_name("\u{2066}i\u{200B}Pho\u{200D}ne\u{2069}\u{FEFF}"), "iPhone");
        assert_eq!(clean_name("a\u{61C}\u{200E}\u{200F}\u{202A}\u{AD}\u{2060}\u{206F}\u{E0041}b"), "ab");
        assert_eq!(clean_name("a\u{2028}b\u{2029}c"), "a b c");
        assert_eq!(clean_name("\u{202E}\u{200B}"), "");
        assert_eq!(clean_name("Müller's café 📱"), "Müller's café 📱");
        assert_eq!(bucket(ip("::ffff:10.1.2.3")), ip("10.1.2.3"));
        assert_eq!(bucket(ip("fd00:1:2:3:4:5:6:7")), ip("fd00:1:2:3::"));
    }

    #[test]
    fn the_number_to_compare_is_two_groups_of_three() {
        assert_eq!(check_text(482_913), "482 913");
        assert_eq!(check_text(7), "000 007");
        assert_eq!(check_text(1_000), "001 000");
        assert_eq!(check_text(999_999), "999 999");
    }

    /// A server just started hears "off" before the app's PIN comes: the rights stay.
    /// Switched off from on, they go.
    #[test]
    fn only_switching_off_takes_the_rights() {
        let kept = std::sync::Arc::new(std::sync::Mutex::new(vec![Device {
            id: "a".into(),
            may_send: true,
            ..Device::default()
        }]));
        let mut p = Pairing::new(Box::new(Memory(std::sync::Arc::clone(&kept))));
        p.configure_sending(None);
        assert!(p.devices()[0].may_send && kept.lock().unwrap()[0].may_send);
        p.configure_sending(Some(crate::web::send::Pin::new("471100").unwrap()));
        assert!(p.devices()[0].may_send);
        p.configure_sending(None);
        assert!(!p.devices()[0].may_send && !kept.lock().unwrap()[0].may_send);
    }

    /// Wrong PINs count on across a restart (a new pairing from the kept devices); a right
    /// PIN, or a new one, starts the count anew.
    #[test]
    fn wrong_pins_count_on_after_a_restart() {
        use crate::web::send::{Pin, Unlocked};
        let pin = || Some(Pin::new("471100").unwrap());
        let a = Device { id: "a".into(), may_send: true, ..Device::default() };
        let kept = std::sync::Arc::new(std::sync::Mutex::new(vec![a]));
        let started = |kept: &std::sync::Arc<std::sync::Mutex<Vec<Device>>>| {
            let mut p = Pairing::new(Box::new(Memory(std::sync::Arc::clone(kept))));
            p.configure_sending(pin());
            p
        };
        let mut p = started(&kept);
        assert_eq!(p.unlock("a", "000000", T0), Unlocked::Wrong(4));
        assert_eq!(p.unlock("a", "000000", T0), Unlocked::Wrong(3));
        assert_eq!(kept.lock().unwrap()[0].pin_wrong, 2);
        // Restarted: two tries left, not five.
        let mut p = started(&kept);
        assert_eq!(p.unlock("a", "000000", T0), Unlocked::Wrong(2));
        assert!(matches!(p.unlock("a", "471100", T0), Unlocked::Open(_)));
        assert_eq!(kept.lock().unwrap()[0].pin_wrong, 0);
        // A new PIN: a new count.
        assert_eq!(p.unlock("a", "000000", T0), Unlocked::Wrong(4));
        let new = Pin::new("123456").unwrap();
        p.configure_sending(Some(new.clone()));
        assert_eq!(kept.lock().unwrap()[0].pin_wrong, 0);
        assert_eq!(p.unlock("a", "000000", T0), Unlocked::Wrong(4));
        // The same PIN given again (the settings saved, another network): the count goes on,
        // after a restart too.
        p.configure_sending(Some(new.clone()));
        assert_eq!(kept.lock().unwrap()[0].pin_wrong, 1);
        let mut p = Pairing::new(Box::new(Memory(std::sync::Arc::clone(&kept))));
        p.configure_sending(Some(new));
        assert_eq!(p.unlock("a", "000000", T0), Unlocked::Wrong(3));
    }

    /// Taking a device's right and giving it back starts its PIN anew, the kept count too; and
    /// every wrong PIN is told, whatever count was kept.
    #[test]
    fn every_wrong_pin_is_told_and_allowing_again_starts_anew() {
        use crate::web::send::{Pin, Unlocked};
        #[derive(Clone, Default)]
        struct Told(Arc<Mutex<Vec<Device>>>, Arc<Mutex<Vec<u32>>>);
        impl Devices for Told {
            fn load(&mut self) -> Vec<Device> {
                self.0.lock().unwrap().clone()
            }
            fn save(&mut self, devices: &[Device]) {
                *self.0.lock().unwrap() = devices.to_vec();
            }
            fn pin_wrong(&mut self, _: &Device, left: u32) {
                self.1.lock().unwrap().push(left);
            }
        }
        let told = Told::default();
        told.0.lock().unwrap().push(Device { id: "a".into(), may_send: true, ..Device::default() });
        let mut p = Pairing::new(Box::new(told.clone()));
        p.configure_sending(Some(Pin::new("471100").unwrap()));
        assert_eq!(p.unlock("a", "000000", T0), Unlocked::Wrong(4));
        assert!(p.allow_send("a", false) && p.allow_send("a", true));
        assert_eq!(told.0.lock().unwrap()[0].pin_wrong, 0, "kept anew");
        assert_eq!(p.unlock("a", "000000", T0), Unlocked::Wrong(4));
        assert_eq!(*told.1.lock().unwrap(), [4, 4], "both told");
    }
}
