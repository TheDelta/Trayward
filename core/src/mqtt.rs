//! MQTT: Trayward's state and events on a broker, for Home Assistant and
//! the like (Settings → Extensions → MQTT, off by default).
//!
//! A small MQTT 3.1.1 client over TCP, or TLS with `mqtts://` (`tls`), on its own thread:
//! it connects, says it's online (retained, with a last will that says
//! offline), announces its entities to Home Assistant (MQTT discovery,
//! retained), and publishes the state (retained) whenever it changes and
//! events as they happen. It pings every 30 s and reconnects after a failure,
//! waiting longer each time. Only names and states go out: session names,
//! limits, counts; no prompts, replies or paths.
//!
//! Topics, with `<node>` this PC's name:
//! - `trayward/<node>/availability`: `online` / `offline`
//! - `trayward/<node>/state`: JSON (see [`state`])
//! - `trayward/<node>/event`: JSON `{"event_type": …, "session": …, "text": …}`
//! - `homeassistant/<component>/trayward_<node>/<key>/config`: discovery

use crate::i18n;
use crate::sessions::{Session, Status as State};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Seconds the broker waits without hearing from us before it says we're offline.
const KEEP_ALIVE: u16 = 60;
/// How often we ping when there's nothing else to send.
const PING_EVERY: Duration = Duration::from_secs(30);
/// Connecting, reading an answer, writing.
const TIMEOUT: Duration = Duration::from_secs(5);
/// Waits between attempts after a failure, longest last.
const BACKOFF: [u64; 5] = [5, 10, 30, 60, 300];

/// The event types the state machine knows (Home Assistant's `event_types`).
pub const EVENT_TYPES: [&str; 4] = ["needs_you", "done", "limit_warning", "free_again"];

/// A broker address: `mqtt[s]://[user[:password]@]host[:port]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Broker {
    /// `mqtts://`: over TLS.
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub password: Option<String>,
}

impl Broker {
    /// The address as shown and stored: without the password.
    pub fn shown(&self) -> String {
        // Escaped where the address would be read differently (see `decode`).
        let escape = |u: &str| u.replace('%', "%25").replace(':', "%3A").replace('@', "%40").replace('/', "%2F");
        let user = self.user.as_deref().map(|u| format!("{}@", escape(u))).unwrap_or_default();
        let scheme = if self.tls { "mqtts" } else { "mqtt" };
        format!("{scheme}://{user}{}:{}", self.host, self.port)
    }
}

/// Why an address isn't usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadAddress {
    NotMqtt,
    /// The host has characters a host name can't have, or is empty.
    Host,
    /// The port isn't a number from 1 to 65535.
    Port,
}

impl BadAddress {
    pub fn text(self) -> &'static str {
        match self {
            BadAddress::NotMqtt => i18n::t("No mqtt:// address on the clipboard"),
            BadAddress::Host => i18n::t("The address isn't a host name or IP address"),
            BadAddress::Port => i18n::t("The port is a number from 1 to 65535"),
        }
    }
}

impl Broker {
    /// A broker from its parts, as typed into the settings: the port empty for
    /// the default (1883, or 8883 over TLS), the user name empty for none.
    pub fn new(tls: bool, host: &str, port: &str, user: &str, password: Option<&str>) -> Result<Broker, BadAddress> {
        let host = host.trim();
        // "mqtt://host:1883" typed into the address: the parts of it, and from the
        // other fields what it doesn't say (the port, the user, the password).
        if let Some((_, rest)) = host.split_once("://") {
            let mut b = parse(host)?;
            let names_port = rest.rsplit('@').next().is_some_and(|h| h.contains(':'));
            if !names_port && !port.trim().is_empty() {
                b.port = port.trim().parse().ok().filter(|p| *p != 0).ok_or(BadAddress::Port)?;
            }
            if b.user.is_none() {
                b.user = Some(user.trim().to_string()).filter(|u| !u.is_empty());
            }
            if b.password.is_none() && b.user.is_some() {
                b.password = password.map(str::to_string);
            }
            return Ok(b);
        }
        let port = match port.trim() {
            "" => default_port(tls),
            p => p.parse().ok().filter(|p| *p != 0).ok_or(BadAddress::Port)?,
        };
        if !host_ok(host) {
            return Err(BadAddress::Host);
        }
        let user = Some(user.trim().to_string()).filter(|u| !u.is_empty());
        let password = password.filter(|_| user.is_some()).map(str::to_string);
        Ok(Broker { tls, host: host.to_ascii_lowercase(), port, user, password })
    }
}

fn default_port(tls: bool) -> u16 {
    if tls { 8883 } else { 1883 }
}

/// A host name or IPv4 address: letters, digits, `.`, `-` and `_`.
fn host_ok(host: &str) -> bool {
    !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))
}

/// Reads a broker address. `tcp://` and `ssl://` work too; the port
/// defaults to 1883, or 8883 over TLS.
/// Whether two brokers are the same one, a saved password's: the same host (in any
/// case) and port.
pub fn same_broker(a: &Broker, b: &Broker) -> bool {
    a.host.eq_ignore_ascii_case(&b.host) && a.port == b.port
}

pub fn parse(url: &str) -> Result<Broker, BadAddress> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    let (rest, tls) = [("mqtt://", false), ("tcp://", false), ("mqtts://", true), ("ssl://", true)]
        .iter()
        .find_map(|(p, tls)| url.get(p.len()..).filter(|_| lower.starts_with(p)).map(|rest| (rest, *tls)))
        .ok_or(BadAddress::NotMqtt)?;
    let rest = rest.trim_end_matches('/');
    let (userinfo, hostport) = match rest.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, rest),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().map_err(|_| BadAddress::Port)?),
        None => (hostport, default_port(tls)),
    };
    // An mqtt:// address with a wrong part says which part, not that it's no address.
    if !host_ok(host) {
        return Err(BadAddress::Host);
    }
    if port == 0 {
        return Err(BadAddress::Port);
    }
    let (user, password) = match userinfo {
        Some(u) => match u.split_once(':') {
            Some((name, pw)) => (Some(decode(name)), Some(decode(pw))),
            None => (Some(decode(u)), None),
        },
        None => (None, None),
    };
    Ok(Broker { tls, host: host.to_ascii_lowercase(), port, user: user.filter(|u| !u.is_empty()), password })
}

/// Undoes `%xx` escapes in a user name or password.
fn decode(s: &str) -> String {
    String::from_utf8_lossy(&crate::percent::decoded(s)).into_owned()
}

/// This PC's name as it appears in topics: letters, digits, `-` and `_`. Asked for once: Linux's can
/// change while Trayward runs (a network names the PC), and then the entities Home Assistant was told
/// about would be other ones than those the states go to.
pub fn node() -> String {
    static NODE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NODE.get_or_init(read_node).clone()
}

fn read_node() -> String {
    let name = crate::os::host_name().unwrap_or_else(|| "pc".into());
    let node: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    if node.is_empty() { "pc".into() } else { node }
}

fn base(node: &str) -> String {
    format!("trayward/{node}")
}

// ---------- packets ----------

fn remaining_length(mut n: usize, out: &mut Vec<u8>) {
    loop {
        let mut byte = (n % 128) as u8;
        n /= 128;
        if n > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if n == 0 {
            break;
        }
    }
}

fn string(s: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&(s.len().min(u16::MAX as usize) as u16).to_be_bytes());
    out.extend_from_slice(s.get(..usize::from(u16::MAX)).unwrap_or(s));
}

fn packet(header: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![header];
    remaining_length(body.len(), &mut out);
    out.extend_from_slice(body);
    out
}

/// CONNECT with a clean session and a retained last will saying `offline`.
fn connect_packet(client_id: &str, will_topic: &str, user: Option<&str>, password: Option<&str>) -> Vec<u8> {
    let mut flags = 0x02 | 0x04 | 0x08 | 0x20; // clean session, will, will QoS 1, will retain
    if user.is_some() {
        flags |= 0x80;
        if password.is_some() {
            flags |= 0x40;
        }
    }
    let mut body = Vec::new();
    string(b"MQTT", &mut body);
    body.push(4); // protocol level 3.1.1
    body.push(flags);
    body.extend_from_slice(&KEEP_ALIVE.to_be_bytes());
    string(client_id.as_bytes(), &mut body);
    string(will_topic.as_bytes(), &mut body);
    string(b"offline", &mut body);
    if let Some(u) = user {
        string(u.as_bytes(), &mut body);
        if let Some(p) = password {
            string(p.as_bytes(), &mut body);
        }
    }
    packet(0x10, &body)
}

/// PUBLISH at QoS 0.
fn publish_packet(topic: &str, payload: &[u8], retain: bool) -> Vec<u8> {
    let mut body = Vec::new();
    string(topic.as_bytes(), &mut body);
    body.extend_from_slice(payload);
    packet(0x30 | u8::from(retain), &body)
}

/// What a CONNACK's return code means.
fn connack_error(code: u8) -> Option<String> {
    match code {
        0 => None,
        1 => Some(i18n::t("the broker doesn't speak MQTT 3.1.1").into()),
        2 => Some(i18n::t("the broker refused the client id").into()),
        3 => Some(i18n::t("the broker is unavailable").into()),
        4 => Some(i18n::t("wrong user name or password").into()),
        // Mosquitto answers 5 for a wrong user name or password, not only for missing rights.
        5 => Some(i18n::t("not authorised: the broker refused this user name and password").into()),
        c => Some(i18n::f("the broker answered {0}", &[&c])),
    }
}

// ---------- Home Assistant discovery ----------

/// Whose limits Home Assistant gets entities for: Claude's while Claude Code is
/// used on the PC, Codex's and Copilot's while Trayward shows them. Of those,
/// only the limits the plan has: a limit it doesn't have (Claude's 5-hour limit
/// on Ultra, unless it's simulated) gets no entity rather than one that's
/// always unknown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Providers {
    pub claude: bool,
    pub codex: bool,
    pub copilot: bool,
    /// Claude has a 5-hour limit (or a simulated one).
    pub claude_five_hour: bool,
    /// Claude's Fable limit is there and shown.
    pub claude_fable: bool,
    /// Codex has a 5-hour limit.
    pub codex_five_hour: bool,
}

/// Entities of earlier versions, before the keys named their provider: an empty
/// config removes them from Home Assistant.
const RETIRED: [&str; 6] = ["weekly", "five_hour", "fable", "weekly_resets", "five_hour_resets", "plan"];

/// The discovery messages: topic and retained config, one per entity. Entities
/// of a provider that isn't shown (and of earlier versions) get an empty
/// config, which removes them. `version` is the app's.
pub fn discovery(node: &str, providers: Providers, version: &str) -> Vec<(String, String)> {
    let base = base(node);
    let device = json!({
        "identifiers": [format!("trayward_{node}")],
        "name": format!("Trayward {}", node.to_uppercase()),
        "manufacturer": "Trayward",
        "model": "AI coding agents' limits and sessions",
        "sw_version": version,
        "configuration_url": crate::update::REPO_URL,
    });
    // Who sends the discovery messages (Home Assistant shows it in the MQTT info).
    let origin = json!({
        "name": "Trayward",
        "sw_version": version,
        "support_url": crate::update::REPO_URL,
    });
    let topic = |component: &str, key: &str| format!("homeassistant/{component}/trayward_{node}/{key}/config");
    let entity = |component: &str, key: &str, name: &str, extra: Value| {
        // Entity ids come from the device and entity names (e.g. sensor.trayward_my_pc_claude_weekly_limit).
        let mut config = json!({
            "name": name,
            "unique_id": format!("trayward_{node}_{key}"),
            "availability_topic": format!("{base}/availability"),
            "device": device,
            "origin": origin,
        });
        if let (Some(c), Some(e)) = (config.as_object_mut(), extra.as_object()) {
            c.extend(e.clone());
        }
        (topic(component, key), config.to_string())
    };
    let state = format!("{base}/state");
    let value = |key: &str| format!("{{{{ value_json.{key} }}}}");
    let percent = |key: &str, name: &str| {
        let extra = json!({
            "state_topic": state,
            "value_template": value(key),
            "unit_of_measurement": "%",
            "state_class": "measurement",
            "icon": "mdi:gauge",
        });
        entity("sensor", key, name, extra)
    };
    let resets = |key: &str, name: &str| {
        let extra = json!({ "state_topic": state, "value_template": value(key), "device_class": "timestamp" });
        entity("sensor", key, name, extra)
    };
    let plan = |key: &str, name: &str| {
        entity("sensor", key, name, json!({ "state_topic": state, "value_template": value(key), "icon": "mdi:star" }))
    };
    let count = |key: &str, name: &str, icon: &str| {
        let extra = json!({
            "state_topic": state,
            "value_template": value(key),
            "state_class": "measurement",
            "icon": icon,
            "json_attributes_topic": state,
            "json_attributes_template": "{{ {'sessions': value_json.sessions} | tojson }}",
        });
        entity("sensor", key, name, extra)
    };
    let mut out = Vec::new();
    let (p, claude, codex) = (providers, providers.claude, providers.codex);
    // Each entity, and whether it's there: a provider that isn't shown, or a
    // limit its plan doesn't have, gets an empty config, which removes it.
    let entities = [
        (claude, percent("claude_weekly", "Claude weekly limit")),
        (claude && p.claude_five_hour, percent("claude_five_hour", "Claude 5-hour limit")),
        (claude && p.claude_fable, percent("claude_fable", "Claude Fable limit")),
        (claude, resets("claude_weekly_resets", "Claude weekly limit resets")),
        (claude && p.claude_five_hour, resets("claude_five_hour_resets", "Claude 5-hour limit resets")),
        (claude && p.claude_fable, resets("claude_fable_resets", "Claude Fable limit resets")),
        (claude, plan("claude_plan", "Claude plan")),
        (codex, percent("codex_weekly", "Codex weekly limit")),
        (codex && p.codex_five_hour, percent("codex_five_hour", "Codex 5-hour limit")),
        (codex, resets("codex_weekly_resets", "Codex weekly limit resets")),
        (codex && p.codex_five_hour, resets("codex_five_hour_resets", "Codex 5-hour limit resets")),
        (codex, plan("codex_plan", "Codex plan")),
        (p.copilot, percent("copilot_monthly", "Copilot monthly limit")),
        (p.copilot, resets("copilot_monthly_resets", "Copilot monthly limit resets")),
        (p.copilot, plan("copilot_plan", "Copilot plan")),
    ];
    out.extend(entities.into_iter().map(|(there, (t, config))| (t, if there { config } else { String::new() })));
    out.extend([
        count("needs_you", "Sessions needing you", "mdi:account-alert"),
        count("working", "Sessions working", "mdi:cog"),
        count("done", "Sessions done", "mdi:check-circle"),
        // Sessions waiting for the user whose prompt cache runs out soon; which, and when, as attributes.
        entity(
            "sensor",
            "caches_expiring",
            "Caches expiring soon",
            json!({
                "state_topic": state,
                "value_template": value("caches_expiring"),
                "state_class": "measurement",
                "icon": "mdi:timer-alert",
                "json_attributes_topic": state,
                "json_attributes_template": "{{ {'sessions': value_json.caches_expiring_sessions} | tojson }}",
            }),
        ),
        entity(
            "binary_sensor",
            "attention",
            "Needs you",
            json!({
                "state_topic": state,
                "value_template": "{{ 'ON' if value_json.needs_you > 0 else 'OFF' }}",
                "icon": "mdi:bell-ring",
            }),
        ),
        entity(
            "event",
            "session",
            "Session",
            json!({ "state_topic": format!("{base}/event"), "event_types": EVENT_TYPES, "icon": "mdi:robot" }),
        ),
    ]);
    out.extend(RETIRED.iter().map(|key| (topic("sensor", key), String::new())));
    out
}

// ---------- what's published ----------

/// A session as the state lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub name: String,
    pub status: State,
    /// Whose it is, as the state names it: `claude`, `codex`, `copilot`.
    pub provider: &'static str,
    /// When its prompt cache runs out, while it waits for the user (unix seconds).
    pub cache_until: Option<i64>,
}

/// What the state tells: the limits shown, the sessions, how many are in each state. Only
/// names and states: no prompts, replies or paths.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub claude_plan: Option<String>,
    /// Claude's limits as shown.
    pub claude: crate::usage::Usage,
    /// Codex's plan and limits, while they're shown.
    pub codex: Option<(Option<String>, crate::codex::Limits)>,
    /// Copilot's plan and monthly limit, while it's shown.
    pub copilot: Option<(Option<String>, crate::usage::Limit)>,
    /// How many sessions need the user, are done, are working (as the taskbar counts them).
    pub counts: [usize; 3],
    /// Sessions waiting for the user whose prompt cache runs out soon: name, when (unix s).
    pub caches: Vec<(String, i64)>,
    pub sessions: Vec<Listed>,
}

/// The states [`Report::counts`] counts, in its order: need the user, done, working (as the
/// taskbar's dots on Windows).
pub const COUNTED: [State; 3] = [State::NeedsInput, State::Done, State::Working];

/// How many sessions are in each of [`COUNTED`] at `at_ms`: `claude`, the Claude Code sessions
/// listed, and `others`, the other agents' states. A Claude Code session done and seen still counts
/// as done while its cache runs out (`expiring`); the other agents' done ones don't count, as
/// nothing says when one was seen.
pub fn counts(claude: &[&Session], others: &[State], expiring: impl Fn(&Session) -> bool, at_ms: i64) -> [usize; 3] {
    COUNTED.map(|state| {
        let finished = |s: &Session| state == State::Done && s.finished(at_ms) && expiring(s);
        let mine = claude.iter().filter(|s| s.status == state || finished(s)).count();
        mine + others.iter().filter(|o| **o == state && state != State::Done).count()
    })
}

impl Report {
    /// This report with its sessions, as both apps tell them: `claude`, the Claude Code sessions
    /// listed, then `others`, the other agents'; how many are in each state ([`counts`]); the
    /// caches of those waiting for the user (needing them, or done) that run out soon (`expiring`).
    pub fn with_sessions(
        mut self,
        claude: &[&Session],
        others: Vec<Listed>,
        expiring: impl Fn(&Session) -> bool,
        at_ms: i64,
    ) -> Report {
        let states: Vec<State> = others.iter().map(|o| o.status).collect();
        self.counts = counts(claude, &states, &expiring, at_ms);
        self.caches = claude
            .iter()
            .filter(|s| (s.status == State::NeedsInput || s.finished(at_ms)) && expiring(s))
            .filter_map(|s| s.stats.cache_expires_at.map(|e| (s.display_name(), e)))
            .collect();
        let now = at_ms / 1000;
        let soon = |e: &i64| *e > now && e - now <= crate::sessions::CACHE_WARN_SECS;
        self.caches.extend(others.iter().filter_map(|o| Some((o.name.clone(), o.cache_until.filter(soon)?))));
        let claude = claude.iter().map(|s| Listed {
            name: s.display_name(),
            status: s.status,
            provider: "claude",
            cache_until: None,
        });
        self.sessions = claude.chain(others).collect();
        self
    }
}

/// The state's JSON at `t` (unix seconds): the keys Home Assistant's entities read
/// (`discovery`), each provider's starting with its name.
pub fn state(r: &Report, t: i64) -> Value {
    use crate::timefmt::rfc3339;
    use crate::usage::Limit;
    let used = |l: Option<Limit>| l.map(|l| l.used_at(t).round());
    let resets = |l: Option<Limit>| l.and_then(|l| l.resets_at).map(rfc3339);
    let state = |s: State| match s {
        State::NeedsInput => "needs_you",
        State::Working => "working",
        State::Done => "done",
        State::Idle => "idle",
    };
    let caches: Vec<Value> =
        r.caches.iter().map(|(name, expires)| json!({ "name": name, "expires": rfc3339(*expires) })).collect();
    let sessions: Vec<Value> = r
        .sessions
        .iter()
        .map(|s| json!({ "name": s.name, "state": state(s.status), "provider": s.provider }))
        .collect();
    let u = &r.claude;
    let fable = u.fable.map(|f| f.limit);
    let codex = r.codex.as_ref().map(|(_, l)| l);
    let copilot = r.copilot.as_ref().map(|(_, l)| *l);
    let [needs_you, done, working] = r.counts;
    json!({
        "claude_plan": r.claude_plan,
        "claude_weekly": used(u.weekly),
        "claude_weekly_resets": resets(u.weekly),
        "claude_five_hour": used(u.five_hour),
        "claude_five_hour_resets": resets(u.five_hour),
        "claude_fable": used(fable),
        "claude_fable_resets": resets(fable),
        "codex_plan": r.codex.as_ref().and_then(|(plan, _)| plan.clone()),
        "codex_weekly": codex.and_then(|c| used(c.weekly)),
        "codex_weekly_resets": codex.and_then(|c| resets(c.weekly)),
        "codex_five_hour": codex.and_then(|c| used(c.five_hour)),
        "codex_five_hour_resets": codex.and_then(|c| resets(c.five_hour)),
        "copilot_plan": r.copilot.as_ref().and_then(|(plan, _)| plan.clone()),
        "copilot_monthly": used(copilot),
        "copilot_monthly_resets": resets(copilot),
        "needs_you": needs_you,
        "working": working,
        "done": done,
        "caches_expiring": caches.len(),
        "caches_expiring_sessions": caches,
        "sessions": sessions,
    })
}

/// What the app keeps of MQTT: the thread it talks to, the broker it uses, and what it sent
/// last, so that only changes go out.
pub struct Publisher {
    tx: Sender<Command>,
    broker: Option<Broker>,
    providers: Option<Providers>,
    sent: String,
}

impl Publisher {
    /// Talks to the MQTT thread `tx` (see [`spawn`]).
    pub fn new(tx: Sender<Command>) -> Publisher {
        Publisher { tx, broker: None, providers: None, sent: String::new() }
    }

    /// The broker in use, if any.
    pub fn broker(&self) -> Option<&Broker> {
        self.broker.as_ref()
    }

    /// Hands the thread the broker to use (None: none); whether it's another than before.
    /// The state goes out again to a new one.
    pub fn configure(&mut self, broker: Option<Broker>) -> bool {
        if broker == self.broker {
            return false;
        }
        self.sent.clear();
        self.broker.clone_from(&broker);
        self.send(Command::Config(broker));
        true
    }

    /// Publishes the state when it changed, and Home Assistant's entities when whose
    /// limits are shown changed (`version`: the app's). Nothing without a broker: then the
    /// app needn't make the state ([`Publisher::broker`]).
    pub fn publish(&mut self, providers: Providers, state: &Value, version: &str) {
        if self.broker.is_none() {
            self.providers = None;
            return;
        }
        if self.providers != Some(providers) {
            self.send(Command::Discovery(discovery(&node(), providers, version)));
            self.providers = Some(providers);
        }
        let state = state.to_string();
        if state != self.sent {
            self.send(Command::State(state.clone()));
            self.sent = state;
        }
    }

    /// Sends an event (for automations): `kind` one of [`EVENT_TYPES`].
    pub fn event(&self, kind: &str, session: Option<&str>, text: &str) {
        if self.broker.is_some() {
            let e = json!({ "event_type": kind, "session": session, "text": text });
            self.send(Command::Event(e.to_string()));
        }
    }

    /// Any other command (Test, Stop).
    pub fn send(&self, command: Command) {
        let _ = self.tx.send(command);
    }
}

// ---------- the connection ----------

/// What the app tells the MQTT thread.
pub enum Command {
    /// Connect to this broker (None: disconnect).
    Config(Option<Broker>),
    /// The state changed (JSON).
    State(String),
    /// The Home Assistant discovery messages changed (see [`discovery`]).
    Discovery(Vec<(String, String)>),
    /// Something happened (JSON with `event_type`).
    Event(String),
    /// Try to connect now (the settings' Test).
    Test,
    /// Trayward exits: say offline and disconnect.
    Stop,
}

/// What the MQTT thread tells the app: connected, or why not.
pub type Status = Result<(), String>;

/// The connection to the broker: TCP, or TLS over it.
trait Wire: Read + Write {}
impl<T: Read + Write> Wire for T {}

struct Conn {
    stream: Box<dyn Wire>,
    last_sent: Instant,
}

impl Conn {
    fn open(b: &Broker, node: &str) -> Result<Conn, String> {
        // Every address the name has, in order: `localhost` is often ::1
        // first while the broker listens on IPv4 only.
        let addrs =
            (b.host.as_str(), b.port).to_socket_addrs().map_err(|e| i18n::f("{0} not found ({1})", &[&b.host, &e]))?;
        let mut tcp = Err(i18n::f("{0} not found", &[&b.host]));
        for addr in addrs {
            tcp = TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|e| e.to_string());
            if tcp.is_ok() {
                break;
            }
        }
        let tcp = tcp?;
        let _ = tcp.set_read_timeout(Some(TIMEOUT));
        let _ = tcp.set_write_timeout(Some(TIMEOUT));
        let _ = tcp.set_nodelay(true);
        let mut stream: Box<dyn Wire> = if b.tls {
            let tls = crate::os::tls::TlsStream::connect(tcp, &b.host).map_err(|e| i18n::f("TLS: {0}", &[&e]))?;
            Box::new(tls)
        } else {
            Box::new(tcp)
        };
        let will = format!("{}/availability", base(node));
        let client_id = format!("trayward-{node}");
        stream
            .write_all(&connect_packet(&client_id, &will, b.user.as_deref(), b.password.as_deref()))
            .map_err(|e| e.to_string())?;
        let mut ack = [0u8; 4];
        stream.read_exact(&mut ack).map_err(|_| i18n::t("no answer from the broker").to_string())?;
        if ack[0] != 0x20 {
            return Err(i18n::t("no answer from the broker").into());
        }
        if let Some(e) = connack_error(ack[3]) {
            return Err(e);
        }
        Ok(Conn { stream, last_sent: Instant::now() })
    }

    fn publish(&mut self, topic: &str, payload: &str, retain: bool) -> std::io::Result<()> {
        self.stream.write_all(&publish_packet(topic, payload.as_bytes(), retain))?;
        self.last_sent = Instant::now();
        Ok(())
    }

    /// PINGREQ, and the PINGRESP that must come back.
    fn ping(&mut self) -> std::io::Result<()> {
        self.stream.write_all(&[0xC0, 0x00])?;
        self.last_sent = Instant::now();
        let mut resp = [0u8; 2];
        self.stream.read_exact(&mut resp)?;
        if resp == [0xD0, 0x00] { Ok(()) } else { Err(std::io::ErrorKind::InvalidData.into()) }
    }

    fn close(mut self, node: &str) {
        let _ = self.publish(&format!("{}/availability", base(node)), "offline", true);
        let _ = self.stream.write_all(&[0xE0, 0x00]);
    }
}

/// The connection between commands: what to connect to, what was last sent,
/// and when to try again.
struct Link<R: Fn(Status)> {
    node: String,
    base: String,
    broker: Option<Broker>,
    conn: Option<Conn>,
    /// The state and the discovery messages last given, sent again after a reconnect.
    state: Option<String>,
    configs: Vec<(String, String)>,
    next_try: Instant,
    failures: usize,
    last_status: Option<Status>,
    report: R,
}

impl<R: Fn(Status)> Link<R> {
    fn new(report: R) -> Self {
        let node = node();
        Link {
            base: base(&node),
            node,
            broker: None,
            conn: None,
            state: None,
            configs: Vec::new(),
            next_try: Instant::now(),
            failures: 0,
            last_status: None,
            report,
        }
    }

    /// Reports a status when it differs from the last one reported.
    fn status(&mut self, s: Status) {
        if self.last_status.as_ref() != Some(&s) {
            (self.report)(s.clone());
            self.last_status = Some(s);
        }
    }

    /// How long to wait for a command: until the next ping, or the next try to connect.
    fn wait(&self) -> Duration {
        match (&self.conn, &self.broker) {
            (Some(c), _) => PING_EVERY.saturating_sub(c.last_sent.elapsed()),
            (None, Some(_)) => self.next_try.saturating_duration_since(Instant::now()),
            (None, None) => Duration::from_secs(3600),
        }
    }

    /// Publishes, if connected. Returns whether the connection was lost over it.
    fn publish(&mut self, topic: &str, payload: &str, retain: bool) -> bool {
        self.conn.as_mut().is_some_and(|c| c.publish(topic, payload, retain).is_err())
    }

    fn close(&mut self) {
        if let Some(c) = self.conn.take() {
            c.close(&self.node);
        }
    }

    /// Takes a command in. Returns whether the connection was lost over it.
    fn command(&mut self, command: Command) -> bool {
        match command {
            Command::Config(b) => {
                if b != self.broker {
                    self.close();
                    self.broker = b;
                    self.failures = 0;
                    self.next_try = Instant::now();
                    self.last_status = None;
                }
                false
            }
            Command::State(s) => {
                let lost = self.publish(&format!("{}/state", self.base), &s, true);
                self.state = Some(s);
                lost
            }
            Command::Discovery(d) => {
                // Only what changed: an entity added, changed or removed.
                let lost = match &mut self.conn {
                    Some(c) => d
                        .iter()
                        .filter(|x| !self.configs.contains(x))
                        .any(|(topic, config)| c.publish(topic, config, true).is_err()),
                    None => false,
                };
                self.configs = d;
                lost
            }
            Command::Event(e) => self.publish(&format!("{}/event", self.base), &e, false),
            Command::Test => self.test(),
            Command::Stop => false,
        }
    }

    /// The settings' "Test": the answer is reported in any case, they wait for it.
    fn test(&mut self) -> bool {
        self.last_status = None;
        if self.conn.is_none() {
            self.next_try = Instant::now();
            return false;
        }
        let lost = self.ping();
        if !lost {
            self.status(Ok(()));
        }
        lost
    }

    /// Nothing to send for a while: a ping keeps the connection, and tells whether it's still there.
    fn keep_alive(&mut self) -> bool {
        self.conn.as_ref().is_some_and(|c| c.last_sent.elapsed() >= PING_EVERY) && self.ping()
    }

    fn lost(&mut self) {
        self.conn = None;
        self.status(Err(i18n::t("connection lost").into()));
        self.wait_longer();
    }

    /// The next try comes after a wait, longer each time until a connection has held.
    fn wait_longer(&mut self) {
        let wait = BACKOFF.get(self.failures).or(BACKOFF.last()).copied().unwrap_or(1);
        self.next_try = Instant::now() + Duration::from_secs(wait);
        self.failures += 1;
    }

    /// Pings the broker, if connected. Returns whether the connection was lost over it. One
    /// that answers has held: a broker that takes a connection only to drop it doesn't.
    fn ping(&mut self) -> bool {
        let Some(c) = &mut self.conn else { return false };
        let lost = c.ping().is_err();
        if !lost {
            self.failures = 0;
        }
        lost
    }

    /// Connects, when there's a broker, no connection and it's time to try.
    fn connect(&mut self) {
        let (None, Some(broker)) = (&self.conn, &self.broker) else { return };
        if Instant::now() < self.next_try {
            return;
        }
        match Conn::open(broker, &self.node).and_then(|c| self.greet(c)) {
            Ok(c) => {
                self.conn = Some(c);
                self.status(Ok(()));
            }
            Err(e) => {
                self.wait_longer();
                self.status(Err(e));
            }
        }
    }

    /// What a new connection is told first: that Trayward is there, every
    /// entity, and the state.
    fn greet(&self, mut c: Conn) -> Result<Conn, String> {
        let mut send = |topic: &str, payload: &str| c.publish(topic, payload, true).map_err(|e| e.to_string());
        send(&format!("{}/availability", self.base), "online")?;
        for (topic, config) in &self.configs {
            send(topic, config)?;
        }
        if let Some(s) = &self.state {
            send(&format!("{}/state", self.base), s)?;
        }
        Ok(c)
    }
}

/// Runs the connection until `Stop` or the app goes away. `report` gets the
/// status whenever it changes.
pub fn run(rx: Receiver<Command>, report: impl Fn(Status)) {
    let mut link = Link::new(report);
    loop {
        let lost = match rx.recv_timeout(link.wait().max(Duration::from_millis(10))) {
            Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => {
                link.close();
                return;
            }
            Ok(command) => link.command(command),
            Err(RecvTimeoutError::Timeout) => link.keep_alive(),
        };
        if lost {
            link.lost();
        }
        link.connect();
    }
}

/// Starts the MQTT thread; it waits for a `Config`.
pub fn spawn(report: impl Fn(Status) + Send + 'static) -> Sender<Command> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || run(rx, report));
    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Limit;

    #[test]
    fn the_state_has_each_providers_limits_and_the_sessions() {
        let t = 1_800_000_000;
        let weekly = Limit { used: 41.6, resets_at: Some(t + 3600) };
        let report = Report {
            claude_plan: Some("Max".into()),
            claude: crate::usage::Usage { weekly: Some(weekly), ..Default::default() },
            copilot: Some((Some("Pro".into()), Limit { used: 12.0, resets_at: None })),
            counts: [1, 2, 0],
            caches: vec![("shop".into(), t + 240)],
            sessions: vec![Listed {
                name: "shop".into(),
                status: State::NeedsInput,
                provider: "claude",
                cache_until: None,
            }],
            ..Report::default()
        };
        let s = state(&report, t);
        assert_eq!(s["claude_plan"], "Max");
        assert_eq!(s["claude_weekly"], 42.0);
        assert_eq!(s["claude_weekly_resets"], crate::timefmt::rfc3339(t + 3600));
        // A limit the plan doesn't have, a provider that isn't shown: null.
        assert!(s["claude_five_hour"].is_null() && s["codex_weekly"].is_null() && s["codex_plan"].is_null());
        assert_eq!((s["copilot_plan"].as_str(), s["copilot_monthly"].as_f64()), (Some("Pro"), Some(12.0)));
        assert_eq!((s["needs_you"].as_u64(), s["done"].as_u64(), s["working"].as_u64()), (Some(1), Some(2), Some(0)));
        assert_eq!(s["caches_expiring"], 1);
        assert_eq!(s["sessions"], json!([{ "name": "shop", "state": "needs_you", "provider": "claude" }]));
    }

    #[test]
    fn the_publisher_sends_only_changes() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut p = Publisher::new(tx);
        let sent = || rx.try_iter().collect::<Vec<Command>>();
        let providers = Providers { claude: true, ..Providers::default() };
        // No broker: nothing goes out.
        p.publish(providers, &json!({"a": 1}), "1.0.0");
        p.event("done", None, "shop is done");
        assert!(sent().is_empty());
        let broker = parse("mqtt://ha.local").unwrap();
        assert!(p.configure(Some(broker.clone())));
        assert!(!p.configure(Some(broker)));
        assert!(matches!(sent().as_slice(), [Command::Config(Some(_))]));
        // The entities and the state, then only what changed.
        p.publish(providers, &json!({"a": 1}), "1.0.0");
        assert!(matches!(sent().as_slice(), [Command::Discovery(_), Command::State(s)] if s == r#"{"a":1}"#));
        p.publish(providers, &json!({"a": 1}), "1.0.0");
        assert!(sent().is_empty());
        p.publish(providers, &json!({"a": 2}), "1.0.0");
        assert!(matches!(sent().as_slice(), [Command::State(_)]));
        p.event("done", Some("shop"), "shop is done");
        assert!(matches!(sent().as_slice(), [Command::Event(e)] if e.contains(r#""session":"shop""#)));
        // Another broker gets the state again.
        assert!(p.configure(Some(parse("mqtt://other.local").unwrap())));
        p.publish(providers, &json!({"a": 2}), "1.0.0");
        assert!(matches!(sent().as_slice(), [Command::Config(_), Command::State(_)]));
    }

    #[test]
    fn a_broker_from_its_parts() {
        let b = Broker::new(false, " Core-Mosquitto ", "", "homeassistant", Some("p@ss:word")).unwrap();
        assert_eq!((b.host.as_str(), b.port, b.tls), ("core-mosquitto", 1883, false));
        assert_eq!((b.user.as_deref(), b.password.as_deref()), (Some("homeassistant"), Some("p@ss:word")));
        // Stored without the password, and read back the same.
        assert_eq!(b.shown(), "mqtt://homeassistant@core-mosquitto:1883");
        assert_eq!(parse(&b.shown()).unwrap().user.as_deref(), Some("homeassistant"));
        assert_eq!(Broker::new(true, "192.168.1.5", "", "", None).unwrap().port, 8883);
        // No user: no password either.
        assert_eq!(Broker::new(false, "ha", "1884", "", Some("x")).unwrap().password, None);
        assert_eq!(Broker::new(false, "ha", "0", "", None), Err(BadAddress::Port));
        assert_eq!(Broker::new(false, "ha", "70000", "", None), Err(BadAddress::Port));
        assert_eq!(Broker::new(false, "home assistant", "", "", None), Err(BadAddress::Host));
        assert_eq!(Broker::new(false, "", "", "", None), Err(BadAddress::Host));
        // A whole address typed into the host field.
        assert_eq!(Broker::new(false, "mqtts://ha:8884", "", "", None).unwrap().port, 8884);
        // What the address doesn't say comes from the other fields: the password isn't lost.
        let b = Broker::new(false, "mqtt://homeassistant.local", "1884", "ha", Some("pw")).unwrap();
        assert_eq!((b.port, b.user.as_deref(), b.password.as_deref()), (1884, Some("ha"), Some("pw")));
        let b = Broker::new(false, "mqtt://me@ha:1885", "1884", "other", Some("pw")).unwrap();
        assert_eq!((b.port, b.user.as_deref(), b.password.as_deref()), (1885, Some("me"), Some("pw")));
        let b = Broker::new(false, "mqtt://me:mine@ha", "", "", Some("pw")).unwrap();
        assert_eq!(b.password.as_deref(), Some("mine"));
        assert_eq!(Broker::new(false, "mqtt://ha", "", "", Some("pw")).unwrap().password, None);
    }

    /// A saved password is kept only for the same broker: host (in any case) and port.
    #[test]
    fn the_same_broker_is_its_host_and_port() {
        let b = |s: &str| parse(s).unwrap();
        assert!(same_broker(&b("mqtt://ha@Core-Mosquitto:1883"), &b("mqtts://other@core-mosquitto:1883")));
        assert!(!same_broker(&b("mqtt://ha@core-mosquitto"), &b("mqtt://ha@test-broker")));
        assert!(!same_broker(&b("mqtt://ha@core-mosquitto"), &b("mqtt://ha@core-mosquitto:1884")));
    }

    #[test]
    fn reads_broker_addresses() {
        let b = parse(" mqtt://ha:s3cr%40t@homeassistant.local:1884 ").unwrap();
        assert_eq!(b.host, "homeassistant.local");
        assert_eq!((b.port, b.user.as_deref(), b.password.as_deref()), (1884, Some("ha"), Some("s3cr@t")));
        assert_eq!(b.shown(), "mqtt://ha@homeassistant.local:1884");
        assert!(!b.tls);
        let b = parse("tcp://192.168.1.10").unwrap();
        assert_eq!((b.port, b.user, b.password), (1883, None, None));
        assert_eq!(parse("mqtt://user@broker/").unwrap().shown(), "mqtt://user@broker:1883");
        // A user name with characters of the address reads back the same from what's stored.
        let odd = parse("mqtt://a%3Ab%40c%25:pw@broker").unwrap();
        assert_eq!(odd.user.as_deref(), Some("a:b@c%"));
        assert_eq!(parse(&odd.shown()).unwrap().user, odd.user);
        let b = parse("mqtts://ha:pw@broker.example.org").unwrap();
        assert_eq!((b.tls, b.port), (true, 8883));
        assert_eq!(b.shown(), "mqtts://ha@broker.example.org:8883");
        assert!(parse("ssl://broker:9883").unwrap().tls);
        for bad in ["https://broker", "broker:1883"] {
            assert_eq!(parse(bad), Err(BadAddress::NotMqtt), "{bad}");
        }
        // An mqtt:// address names the part that's wrong.
        for bad in ["mqtt://", "mqtt://bro ker", "mqtt://:1883"] {
            assert_eq!(parse(bad), Err(BadAddress::Host), "{bad}");
        }
        for bad in ["mqtt://broker:x", "mqtt://broker:0", "mqtt://broker:70000"] {
            assert_eq!(parse(bad), Err(BadAddress::Port), "{bad}");
        }
    }

    #[test]
    fn encodes_packets() {
        let mut out = Vec::new();
        remaining_length(321, &mut out);
        assert_eq!(out, [0xC1, 0x02]);
        let p = publish_packet("a/b", b"on", true);
        assert_eq!(p, [0x31, 7, 0, 3, b'a', b'/', b'b', b'o', b'n']);
        let c = connect_packet("trayward-pc", "trayward/pc/availability", Some("ha"), Some("pw"));
        assert_eq!(c[0], 0x10);
        // Protocol "MQTT", level 4, flags: user, password, will retain, will QoS 1, will, clean session.
        assert_eq!(&c[2..10], &[0, 4, b'M', b'Q', b'T', b'T', 4, 0xEE]);
        assert_eq!(&c[10..12], &60u16.to_be_bytes());
        assert!(c.ends_with(b"\x00\x02ha\x00\x02pw"));
        let anonymous = connect_packet("x", "w", None, None);
        assert_eq!(anonymous[9], 0x2E);
        assert_eq!(connack_error(0), None);
        assert!(connack_error(4).is_some());
    }

    #[test]
    fn announces_entities_to_home_assistant() {
        let d = discovery(
            "dev-pc",
            Providers {
                claude: true,
                codex: true,
                copilot: false,
                claude_five_hour: false,
                claude_fable: true,
                codex_five_hour: true,
            },
            "1.2.3",
        );
        assert!(d.iter().all(|(t, _)| t.starts_with("homeassistant/") && t.contains("/trayward_dev-pc/")));
        let config = |key: &str| {
            let (_, c) = d.iter().find(|(t, _)| t.ends_with(&format!("/{key}/config"))).unwrap();
            c.clone()
        };
        let v: Value = serde_json::from_str(&config("claude_weekly")).unwrap();
        assert_eq!(v["name"], "Claude weekly limit");
        assert_eq!(v["state_topic"], "trayward/dev-pc/state");
        assert_eq!(v["value_template"], "{{ value_json.claude_weekly }}");
        assert_eq!(v["availability_topic"], "trayward/dev-pc/availability");
        assert_eq!(v["device"]["identifiers"][0], "trayward_dev-pc");
        assert_eq!(v["device"]["configuration_url"], "https://github.com/TheDelta/Trayward");
        assert_eq!(v["device"]["sw_version"], "1.2.3");
        assert_eq!(v["origin"]["name"], "Trayward");
        // Codex is shown, Copilot isn't: its entities are removed, like those of earlier versions.
        assert!(!config("codex_plan").is_empty());
        assert!(config("copilot_monthly").is_empty() && config("copilot_plan").is_empty());
        assert!(config("weekly").is_empty() && config("plan").is_empty());
        // A limit the plan doesn't have (Claude's 5-hour limit on Ultra): no entity, rather than "unknown".
        assert!(config("claude_five_hour").is_empty() && config("claude_five_hour_resets").is_empty());
        assert!(!config("claude_fable_resets").is_empty() && !config("codex_five_hour").is_empty());
        // Done sessions and expiring caches, with the sessions as attributes.
        assert_eq!(serde_json::from_str::<Value>(&config("done")).unwrap()["value_template"], "{{ value_json.done }}");
        let caches: Value = serde_json::from_str(&config("caches_expiring")).unwrap();
        assert_eq!(caches["name"], "Caches expiring soon");
        assert!(caches["json_attributes_template"].as_str().unwrap().contains("caches_expiring_sessions"));
        let (topic, event) = d.iter().find(|(t, _)| t.starts_with("homeassistant/event/")).unwrap();
        assert!(topic.ends_with("/session/config"));
        assert_eq!(serde_json::from_str::<Value>(event).unwrap()["event_types"][0], "needs_you");
    }

    /// Talks to a stand-in broker on this PC: connect, online, discovery, state, event, offline.
    #[test]
    fn talks_to_a_broker() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let broker = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut header = [0u8; 2];
            s.read_exact(&mut header).unwrap();
            let mut connect = vec![0u8; header[1] as usize];
            s.read_exact(&mut connect).unwrap();
            s.write_all(&[0x20, 0x02, 0x00, 0x00]).unwrap();
            let mut rest = Vec::new();
            let _ = s.read_to_end(&mut rest);
            (header[0], rest)
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let (status_tx, status_rx) = std::sync::mpsc::channel();
        let client = std::thread::spawn(move || run(rx, move |s| status_tx.send(s).unwrap()));
        tx.send(Command::State(r#"{"weekly":46}"#.into())).unwrap();
        tx.send(Command::Discovery(discovery("dev-pc", Providers::default(), "1.2.3"))).unwrap();
        tx.send(Command::Config(Some(parse(&format!("mqtt://127.0.0.1:{port}")).unwrap()))).unwrap();
        assert_eq!(status_rx.recv_timeout(Duration::from_secs(5)).unwrap(), Ok(()));
        tx.send(Command::Event(r#"{"event_type":"done"}"#.into())).unwrap();
        tx.send(Command::Stop).unwrap();
        client.join().unwrap();
        let (connect, rest) = broker.join().unwrap();
        assert_eq!(connect, 0x10);
        let text = String::from_utf8_lossy(&rest);
        let online = text.find("availabilityonline").unwrap();
        let discovery = text.find("homeassistant/sensor/").unwrap();
        let state = text.find(r#"{"weekly":46}"#).unwrap();
        let event = text.find(r#"{"event_type":"done"}"#).unwrap();
        let offline = text.rfind("availabilityoffline").unwrap();
        assert!(online < discovery && discovery < state && state < event && event < offline);
        assert_eq!(rest.last(), Some(&0x00), "ends with DISCONNECT");
    }

    #[test]
    fn says_what_is_wrong() {
        i18n::set(i18n::Choice::English);
        assert!(BadAddress::NotMqtt.text().contains("mqtt://"));
        assert!(BadAddress::Host.text().contains("host name"));
        assert!(BadAddress::Port.text().contains("65535"));
        for (code, says) in
            [(1, "3.1.1"), (2, "client id"), (3, "unavailable"), (5, "not authorised"), (9, "answered 9")]
        {
            assert!(connack_error(code).unwrap().contains(says), "{code}");
        }
        // A whole address, with a port in the port field that isn't one.
        assert_eq!(Broker::new(false, "mqtt://ha", "x", "", None), Err(BadAddress::Port));
        assert_eq!(Broker::new(false, "mqtt://bro ker", "", "", None), Err(BadAddress::Host));
        let n = node();
        assert!(!n.is_empty() && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_".contains(c)));
    }

    /// One MQTT packet: its header byte and its body.
    fn read_packet(s: &mut impl Read) -> Option<(u8, Vec<u8>)> {
        let mut b = [0u8; 1];
        s.read_exact(&mut b).ok()?;
        let header = b[0];
        let (mut len, mut shift) = (0usize, 0);
        loop {
            s.read_exact(&mut b).ok()?;
            len |= usize::from(b[0] & 0x7F) << shift;
            shift += 7;
            if b[0] & 0x80 == 0 {
                break;
            }
        }
        let mut body = vec![0; len];
        s.read_exact(&mut body).ok()?;
        Some((header, body))
    }

    /// A stand-in broker on this PC for one connection: answers CONNECT with `ack`
    /// (none: hangs up), each PINGREQ with the next of `pongs` (none left: hangs
    /// up), and returns the headers of the packets it got.
    fn stand_in(ack: Option<[u8; 4]>, pongs: Vec<[u8; 2]>) -> (Broker, std::thread::JoinHandle<Vec<u8>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let broker = parse(&format!("mqtt://127.0.0.1:{}", listener.local_addr().unwrap().port())).unwrap();
        let handle = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut got = Vec::new();
            let mut pongs = pongs.into_iter();
            while let Some((header, _)) = read_packet(&mut s) {
                got.push(header);
                let answer = match header {
                    0x10 => ack.map(Vec::from),
                    0xC0 => pongs.next().map(Vec::from),
                    _ => continue,
                };
                let Some(answer) = answer else { break };
                if s.write_all(&answer).is_err() {
                    break;
                }
            }
            got
        });
        (broker, handle)
    }

    fn new_link() -> (Link<impl Fn(Status)>, std::sync::mpsc::Receiver<Status>) {
        i18n::set(i18n::Choice::English);
        let (tx, rx) = std::sync::mpsc::channel();
        (Link::new(move |s| drop(tx.send(s))), rx)
    }

    #[test]
    fn tells_why_a_broker_turned_it_away() {
        for (ack, says) in
            [(Some([0x20, 2, 0, 5]), "not authorised"), (Some([0x30, 2, 0, 0]), "no answer"), (None, "no answer")]
        {
            let (broker, handle) = stand_in(ack, Vec::new());
            let (mut link, status) = new_link();
            assert_eq!(link.wait(), Duration::from_secs(3600));
            link.command(Command::Config(Some(broker.clone())));
            link.connect();
            let err = status.try_recv().unwrap().unwrap_err();
            assert!(err.contains(says), "{err}");
            assert_eq!(link.failures, 1);
            // Not again before its time, and the same broker once more changes nothing.
            assert!(link.wait() > Duration::from_secs(1));
            link.connect();
            link.command(Command::Config(Some(broker)));
            assert_eq!(link.failures, 1);
            assert!(status.try_recv().is_err());
            // Test: try now.
            assert!(!link.command(Command::Test));
            assert!(link.wait() <= Duration::from_millis(10));
            drop(link);
            let _ = handle.join();
        }
    }

    #[test]
    fn a_broker_that_is_not_there() {
        // A port nobody listens on any more.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let broker = parse(&format!("mqtt://127.0.0.1:{}", listener.local_addr().unwrap().port())).unwrap();
        drop(listener);
        let (mut link, status) = new_link();
        link.command(Command::Config(Some(broker)));
        link.connect();
        assert!(status.try_recv().unwrap().is_err());
        // Over TLS, to something that hangs up.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut tls = parse(&format!("mqtts://127.0.0.1:{}", listener.local_addr().unwrap().port())).unwrap();
        tls.tls = true;
        let handle = std::thread::spawn(move || drop(listener.accept()));
        let (mut link, status) = new_link();
        link.command(Command::Config(Some(tls)));
        link.connect();
        assert!(status.try_recv().unwrap().unwrap_err().starts_with("TLS: "));
        drop(link);
        let _ = handle.join();
    }

    #[test]
    fn keeps_the_connection_and_notices_it_lost() {
        let (broker, handle) = stand_in(Some([0x20, 2, 0, 0]), vec![[0xD0, 0x00], [0x00, 0x00]]);
        let (mut link, status) = new_link();
        link.command(Command::Discovery(vec![("t/a".into(), "1".into())]));
        link.command(Command::Config(Some(broker)));
        link.connect();
        assert_eq!(status.try_recv().unwrap(), Ok(()));
        assert!(link.wait() <= PING_EVERY);
        // The same discovery again sends nothing; a changed one only what changed.
        assert!(!link.command(Command::Discovery(vec![("t/a".into(), "1".into())])));
        assert!(!link.command(Command::Discovery(vec![("t/a".into(), "1".into()), ("t/b".into(), "2".into())])));
        // Test: a ping, and its answer reported though nothing changed.
        assert!(!link.command(Command::Test));
        assert_eq!(status.try_recv().unwrap(), Ok(()));
        // Nothing sent for a while: a ping, and a wrong answer means the connection is gone.
        assert!(!link.keep_alive());
        if let Some(c) = link.conn.as_mut() {
            c.last_sent = Instant::now().checked_sub(PING_EVERY).unwrap_or(c.last_sent);
        }
        assert!(link.keep_alive());
        link.lost();
        assert_eq!(status.try_recv().unwrap(), Err("connection lost".into()));
        assert!(link.conn.is_none() && link.wait() > Duration::from_secs(1));
        // Publishing while not connected loses nothing.
        assert!(!link.command(Command::State("{}".into())) && !link.command(Command::Event("{}".into())));
        assert!(!link.command(Command::Stop));
        drop(link);
        let got = handle.join().unwrap();
        // CONNECT, online, the two configs, two pings.
        assert_eq!(got, [0x10, 0x31, 0x31, 0x31, 0xC0, 0xC0]);
    }

    #[test]
    fn waits_longer_for_a_broker_that_takes_a_connection_and_drops_it() {
        let (mut link, _status) = new_link();
        for wait in [5, 10, 30] {
            let (broker, handle) = stand_in(Some([0x20, 2, 0, 0]), Vec::new());
            link.broker = Some(broker);
            link.next_try = Instant::now();
            link.connect();
            assert!(link.conn.is_some());
            link.lost();
            let left = link.wait();
            assert!(left <= Duration::from_secs(wait) && left > Duration::from_secs(wait - 2), "{left:?} of {wait}");
            let _ = handle.join();
        }
        // One that answers a ping has held: the next wait is short again.
        let (broker, handle) = stand_in(Some([0x20, 2, 0, 0]), vec![[0xD0, 0x00]]);
        link.broker = Some(broker);
        link.next_try = Instant::now();
        link.connect();
        assert!(!link.command(Command::Test));
        link.lost();
        assert!(link.wait() <= Duration::from_secs(5));
        let _ = handle.join();
    }

    #[test]
    fn stops_when_the_app_goes_away() {
        let (status, _rx) = std::sync::mpsc::channel::<Status>();
        let tx = spawn(move |s| drop(status.send(s)));
        tx.send(Command::Test).unwrap();
        // The app gone: the thread ends.
        drop(tx);
        let (tx, rx) = std::sync::mpsc::channel::<Command>();
        drop(tx);
        run(rx, |_| {});
    }

    /// Both apps tell the same: the sessions listed, how many are in each state, and the caches of
    /// those waiting for the user that run out soon (a done one that was seen too).
    #[test]
    fn the_sessions_are_told_as_both_apps_list_them() {
        let at = 10_000_000;
        let session = |id: &str, status: State, expires: Option<i64>| {
            let mut s = Session::new(id, status, at);
            s.cwd = format!("/home/me/{id}");
            s.stats.cache_expires_at = expires;
            s
        };
        let needs = session("needs", State::NeedsInput, Some(at / 1000 + 60));
        // Done, then seen: idle, but still listed as done, and its cache counts.
        let mut seen = session("seen", State::Idle, Some(at / 1000 + 120));
        (seen.done_at, seen.seen_at) = (Some(at - 1_000), Some(at - 500));
        let working = session("working", State::Working, None);
        let claude = [&needs, &seen, &working];
        let others = vec![
            Listed { name: "api".into(), status: State::Done, provider: "codex", cache_until: Some(at / 1000 + 90) },
            Listed { name: "web".into(), status: State::NeedsInput, provider: "copilot", cache_until: None },
        ];
        let expiring = |s: &Session| s.cache_expiring(at / 1000);
        let r = Report::default().with_sessions(&claude, others, expiring, at);
        // Needs you: one of Claude Code's and Copilot's; done: the seen one, while its cache runs
        // out (Codex's done one isn't counted); working: one.
        assert_eq!(r.counts, [2, 1, 1]);
        assert_eq!(
            r.caches,
            [
                ("needs".to_string(), at / 1000 + 60),
                ("seen".to_string(), at / 1000 + 120),
                ("api".to_string(), at / 1000 + 90)
            ]
        );
        let names: Vec<(&str, &str)> = r.sessions.iter().map(|l| (l.name.as_str(), l.provider)).collect();
        assert_eq!(
            names,
            [("needs", "claude"), ("seen", "claude"), ("working", "claude"), ("api", "codex"), ("web", "copilot")]
        );
        // Without the cache running out, the seen one isn't counted as done.
        assert_eq!(counts(&claude, &[], |_| false, at), [1, 0, 1]);
    }
}
