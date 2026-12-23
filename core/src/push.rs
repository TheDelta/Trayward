//! Away mode's pushes to the phone: a POST to the service the user set up in
//! the settings: an ntfy topic, a Gotify server, a Discord or Slack webhook, or
//! any address that takes JSON. Only a short text goes out: a session's name
//! and state, and (when the settings say so) the agent's last reply, its end
//! cut to what the service takes ([`text`]).
//!
//! The settings keep a [`Config`] (encrypted, as JSON). An address pasted, or
//! saved by an earlier version, becomes one through [`Config::from_address`].

use crate::{i18n, markdown};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// The services pushes can go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    /// ntfy.sh or the user's own ntfy server: a topic, maybe an access token.
    Ntfy,
    /// The user's own Gotify server, with an application's token.
    Gotify,
    Discord,
    Slack,
    /// Any address that takes `{"title", "message", "source"}`.
    Webhook,
}

impl Service {
    /// In the order the settings offer them.
    pub const ALL: [Service; 5] = [Service::Ntfy, Service::Gotify, Service::Discord, Service::Slack, Service::Webhook];

    /// Its name, the same in every language.
    pub fn name(self) -> &'static str {
        match self {
            Service::Ntfy => "ntfy",
            Service::Gotify => "Gotify",
            Service::Discord => "Discord",
            Service::Slack => "Slack",
            Service::Webhook => "Webhook",
        }
    }

    /// The priorities it takes, lowest to highest: ntfy 1 (min) to 5 (urgent),
    /// Gotify 0 to 10. Discord, Slack and the JSON address take none.
    pub fn priorities(self) -> Option<std::ops::RangeInclusive<u8>> {
        match self {
            Service::Ntfy => Some(1..=5),
            Service::Gotify => Some(0..=10),
            Service::Discord | Service::Slack | Service::Webhook => None,
        }
    }

    /// Priority `n` as the settings' list names it, in English (the app translates it): ntfy's 1
    /// to 5 by name (its 3, "default" in ntfy, is Normal here: Default is sending none); none for
    /// the rest, shown as numbers (Gotify's).
    pub fn priority_name(self, n: u8) -> Option<&'static str> {
        match (self, n) {
            (Service::Ntfy, 1) => Some("Min"),
            (Service::Ntfy, 2) => Some("Low"),
            (Service::Ntfy, 3) => Some("Normal"),
            (Service::Ntfy, 4) => Some("High"),
            (Service::Ntfy, 5) => Some("Urgent"),
            _ => None,
        }
    }

    /// The name of its priority's setting: `ntfy priority` (as ntfy writes its name), `Gotify
    /// priority`; none for one that takes none.
    pub fn priority_title(self) -> Option<&'static str> {
        match self {
            Service::Ntfy => Some("ntfy priority"),
            Service::Gotify => Some("Gotify priority"),
            Service::Discord | Service::Slack | Service::Webhook => None,
        }
    }
}

/// Where pushes go: the service and what it needs. Tokens, topics and webhook
/// addresses are secrets: the settings never show them (see [`describe`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "service", rename_all = "lowercase")]
pub enum Config {
    Ntfy {
        /// `https://ntfy.sh`, or the user's server (maybe under a path).
        server: String,
        topic: String,
        /// An access token (`tk_…`), for a protected topic.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
    Gotify {
        /// The server's address (maybe under a path).
        server: String,
        /// An application's token (Gotify → Apps).
        token: String,
    },
    Discord {
        address: String,
    },
    Slack {
        address: String,
    },
    Webhook {
        address: String,
    },
}

/// What the settings' form has typed in. Empty fields of a secret keep the
/// saved value (the form doesn't show secrets).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    pub server: String,
    pub topic: String,
    pub token: String,
    pub address: String,
}

/// ntfy's public server, when none is given.
pub const NTFY_SERVER: &str = "https://ntfy.sh";

/// An address taken apart: `https://`, or `http://` for a server on the user's
/// own network (not encrypted: the settings say so); no user name or password in it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Address {
    host: String,
    port: u16,
    secure: bool,
    /// Path and query, starting with `/`.
    path: String,
}

impl Address {
    /// `https://host[:port]`, the port only when it isn't the usual one.
    fn origin(&self) -> String {
        let (scheme, usual) = if self.secure { ("https", 443) } else { ("http", 80) };
        if self.port == usual {
            format!("{scheme}://{}", self.host)
        } else {
            format!("{scheme}://{}:{}", self.host, self.port)
        }
    }
}

fn parse(url: &str) -> Option<Address> {
    let url = url.trim();
    let scheme = |s: &str| url.get(..s.len()).is_some_and(|p| p.eq_ignore_ascii_case(s));
    let (rest, secure) = if scheme("https://") {
        (url.get(8..)?, true)
    } else if scheme("http://") {
        (url.get(7..)?, false)
    } else {
        return None;
    };
    let (authority, path) = match rest.find(['/', '?']).and_then(|i| rest.split_at_checked(i)) {
        Some((authority, query)) if query.starts_with('?') => (authority, format!("/{query}")),
        Some((authority, path)) => (authority, path.to_string()),
        None => (rest, "/".to_string()),
    };
    if authority.contains('@') || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (authority, if secure { 443 } else { 80 }),
    };
    let host = host.to_ascii_lowercase();
    if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return None;
    }
    Some(Address { host, port, secure, path })
}

/// Whether two server addresses (as [`server_address`] makes them) are the same server:
/// a saved token or topic is only kept for that one.
fn same_server(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// A server's address as kept: its origin and path, without a query or a slash at the end.
fn server_address(url: &str) -> Option<String> {
    let a = parse(url)?;
    if a.path.contains('?') {
        return None;
    }
    Some(format!("{}{}", a.origin(), a.path.trim_end_matches('/')))
}

/// ntfy: the topic is the path's last part; JSON is published to the part before it.
fn topic(path: &str) -> Option<(&str, &str)> {
    let path = path.split('?').next().unwrap_or(path).trim_end_matches('/');
    let (base, topic) = path.rsplit_once('/')?;
    (!topic.is_empty()).then_some((base, topic))
}

/// A topic: letters, digits, `-` and `_`, as ntfy allows.
fn topic_ok(topic: &str) -> bool {
    !topic.is_empty() && topic.len() <= 64 && topic.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A token: printable, no spaces (it goes into a header).
fn token_ok(token: &str) -> bool {
    !token.is_empty() && token.chars().all(|c| c.is_ascii_graphic())
}

impl Config {
    pub fn service(&self) -> Service {
        match self {
            Config::Ntfy { .. } => Service::Ntfy,
            Config::Gotify { .. } => Service::Gotify,
            Config::Discord { .. } => Service::Discord,
            Config::Slack { .. } => Service::Slack,
            Config::Webhook { .. } => Service::Webhook,
        }
    }

    /// What the settings keep (JSON); see [`Config::load`].
    pub fn stored(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// What the settings kept: JSON, or an address saved by an earlier version.
    pub fn load(stored: &str) -> Option<Config> {
        serde_json::from_str(stored).ok().or_else(|| Config::from_address(stored))
    }

    /// The service and what it needs, from one address: an ntfy topic's
    /// (`https://ntfy.sh/topic`), Gotify's message address with its token in the
    /// query (`…/message?token=…`), a Discord or Slack webhook, or any other.
    pub fn from_address(url: &str) -> Option<Config> {
        let a = parse(url)?;
        let (path, query) = a.path.split_once('?').unwrap_or((&a.path, ""));
        let discord =
            matches!(a.host.as_str(), "discord.com" | "discordapp.com" | "ptb.discord.com" | "canary.discord.com")
                && path.starts_with("/api/webhooks/");
        let gotify_token = query.split('&').find_map(|p| p.strip_prefix("token=")).filter(|t| token_ok(t));
        let gotify_base = path.trim_end_matches('/').strip_suffix("/message");
        Some(if discord {
            Config::Discord { address: url.trim().to_string() }
        } else if a.host == "hooks.slack.com" {
            Config::Slack { address: url.trim().to_string() }
        } else if let (Some(base), Some(token)) = (gotify_base, gotify_token) {
            Config::Gotify { server: format!("{}{base}", a.origin()), token: token.to_string() }
        } else if let Some((base, topic)) = topic(path).filter(|(_, t)| a.host.contains("ntfy") && topic_ok(t)) {
            Config::Ntfy { server: format!("{}{base}", a.origin()), topic: topic.to_string(), token: None }
        } else {
            Config::Webhook { address: url.trim().to_string() }
        })
    }

    /// The setup the form describes, or what's missing or wrong. A secret left
    /// empty keeps the one saved for the same service on the same server: it never
    /// goes to another.
    pub fn build(service: Service, f: &Fields, saved: Option<&Config>) -> Result<Config, String> {
        let typed = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        let address = |f: &Fields, saved: Option<&str>| {
            let address = typed(&f.address).or(saved.map(str::to_string)).ok_or(t("Enter the address"))?;
            parse(&address).map(|_| address).ok_or(t("That isn't an http:// or https:// address"))
        };
        let saved_address = match saved {
            Some(Config::Discord { address } | Config::Slack { address } | Config::Webhook { address })
                if saved.map(Config::service) == Some(service) =>
            {
                Some(address.as_str())
            }
            _ => None,
        };
        match service {
            Service::Ntfy => {
                let server = server_address(&typed(&f.server).unwrap_or_else(|| NTFY_SERVER.to_string()))
                    .ok_or(t("The server isn't an http:// or https:// address"))?;
                let (saved_topic, saved_token) = match saved {
                    Some(Config::Ntfy { server: was, topic, token }) if same_server(was, &server) => {
                        (Some(topic.clone()), token.clone())
                    }
                    _ => (None, None),
                };
                let topic = typed(&f.topic).or(saved_topic).ok_or(t("Enter the topic"))?;
                if !topic_ok(&topic) {
                    return Err(t("A topic has letters, digits, - and _ only"));
                }
                let token = typed(&f.token).or(saved_token);
                if token.as_deref().is_some_and(|t| !token_ok(t)) {
                    return Err(t("The token has a space or another character it can't have"));
                }
                Ok(Config::Ntfy { server, topic, token })
            }
            Service::Gotify => {
                let server = typed(&f.server).ok_or(t("Enter the server's address"))?;
                let server = server_address(&server).ok_or(t("The server isn't an http:// or https:// address"))?;
                let saved_token = match saved {
                    Some(Config::Gotify { server: was, token }) if same_server(was, &server) => Some(token.clone()),
                    _ => None,
                };
                let token = typed(&f.token).or(saved_token).ok_or(t("Enter the app's token (Gotify → Apps)"))?;
                if !token_ok(&token) {
                    return Err(t("The token has a space or another character it can't have"));
                }
                Ok(Config::Gotify { server, token })
            }
            Service::Discord => Ok(Config::Discord { address: address(f, saved_address)? }),
            Service::Slack => Ok(Config::Slack { address: address(f, saved_address)? }),
            Service::Webhook => Ok(Config::Webhook { address: address(f, saved_address)? }),
        }
    }

    /// Where it goes, taken apart (always valid for a config that was built or loaded).
    fn address(&self) -> Option<Address> {
        match self {
            Config::Ntfy { server, .. } | Config::Gotify { server, .. } => parse(server),
            Config::Discord { address } | Config::Slack { address } | Config::Webhook { address } => parse(address),
        }
    }

    /// The server or webhook isn't encrypted (`http://`): only for a trusted local network.
    pub fn insecure(&self) -> bool {
        self.address().is_some_and(|a| !a.secure)
    }

    /// ntfy.sh without an access token: an open topic, anyone who knows it can read what's sent.
    pub fn public(&self) -> bool {
        matches!(self, Config::Ntfy { token: None, .. }) && self.address().is_some_and(|a| a.host == "ntfy.sh")
    }

    /// The server's address, for the form (not a secret: it doesn't say where to send).
    pub fn server(&self) -> Option<&str> {
        match self {
            Config::Ntfy { server, .. } | Config::Gotify { server, .. } => Some(server),
            _ => None,
        }
    }
}

fn t(s: &'static str) -> String {
    i18n::t(s).to_string()
}

/// What the settings show for a setup: the service and host, never a secret.
pub fn describe(c: &Config) -> String {
    let host = c.address().map(|a| a.host).unwrap_or_default();
    match c.service() {
        Service::Ntfy | Service::Gotify | Service::Webhook => format!("{} · {host}", c.service().name()),
        s => s.name().to_string(),
    }
}

/// The most characters of a reply that are kept (its end, see [`markdown::cut`]), and the
/// most the JSON webhook's `reply` gets: agents' replies often run long, and what's
/// there is the user's own server's to cut further.
pub const REPLY_MAX: usize = 8000;

/// ntfy takes a message of up to 4,096 bytes (a longer one becomes an attachment).
const NTFY_BYTES: usize = 4096;
/// Discord takes `content` of up to 2,000 characters (counted here in UTF-16 units,
/// never fewer than Discord counts).
const DISCORD_UNITS: usize = 2000;
/// Slack cuts a long `text` and asks to keep it short: 3,000 characters, as Slack
/// shows them (`&`, `<`, `>` escaped).
const SLACK_CHARS: usize = 3000;
/// Gotify has no limit of its own that matters: its API takes a message of any length
/// and keeps it as text (MySQL's `TEXT`, the smallest of its databases' columns, holds
/// 65,535 bytes: four times this). The line and a whole kept reply, with room for the
/// Markdown's escapes.
const GOTIFY_CHARS: usize = 10_000;

/// How far a cut's start moves on to the next line's start: a fifth of what's kept,
/// at most this many characters.
const LINE_REACH: usize = 300;
/// How far it moves on past the rest of a word: half of what's kept, at most this
/// many characters. A longer run without a space (a link, a hash, text in a script
/// written without spaces) is cut between characters.
const WORD_REACH: usize = 50;

/// Where a cut that would start at `start` (a byte offset into `text`) starts instead,
/// so that it splits no word: there when it's the start of the text or of a line,
/// else at the next line's start if one comes soon (within a fifth of what's kept, at
/// most 300 characters), else after the next white space (within half of it, at most
/// 50; at the start of a line when the white space holds a line break), else there.
/// Shared by [`tail`] and [`markdown::cut`].
pub fn boundary(text: &str, start: usize) -> usize {
    let Some(rest) = text.get(start..) else { return start };
    let before = text.get(..start).and_then(|b| b.chars().next_back());
    if before.is_none_or(|c| c == '\n') {
        return start;
    }
    let kept = rest.chars().count();
    let next_line = rest.char_indices().take((kept / 5).min(LINE_REACH)).find(|(_, c)| *c == '\n');
    if let Some((i, _)) = next_line {
        return start + i + 1;
    }
    let space = if before.is_some_and(char::is_whitespace) {
        Some(0)
    } else {
        rest.char_indices().take((kept / 2).min(WORD_REACH)).find(|(_, c)| c.is_whitespace()).map(|(i, _)| i)
    };
    let Some(space) = space else { return start };
    let from = rest.get(space..).unwrap_or_default();
    let white = from.len() - from.trim_start().len();
    let white_text = from.get(..white).unwrap_or_default();
    start + space + white_text.rfind('\n').map_or(white, |i| i + 1)
}

/// The end of `text` that fits into `room`, each character counting `size`:
/// all of it when it fits, else `…` and as much of its end as fits with it,
/// starting between words ([`boundary`]; between characters, never inside one, where
/// no word ends soon). A whole line goes on a line of its own after the `…`, so it
/// stays a heading or a list's item. Empty when not even that fits. The end, not
/// the start: a reply ends with its question or its summary.
pub fn tail(text: &str, room: usize, size: impl Fn(char) -> usize) -> String {
    if text.chars().map(&size).sum::<usize>() <= room {
        return text.to_string();
    }
    let Some(mut left) = room.checked_sub(size('…')) else { return String::new() };
    let mut start = text.len();
    for (i, c) in text.char_indices().rev() {
        let Some(rest) = left.checked_sub(size(c)) else { break };
        left = rest;
        start = i;
    }
    // A whole line from `at`, from its indent after any empty lines, if it fits with "…\n".
    let whole_line = |at: usize| {
        let kept = text.get(at..)?;
        let body = kept.trim_start();
        let white = kept.get(..kept.len() - body.len())?;
        let line = kept.get(white.rfind('\n').map_or(0, |i| i + 1)..)?;
        let fits = line.chars().chain(['…', '\n']).map(&size).sum::<usize>() <= room;
        (text.get(..at)?.ends_with('\n') && fits).then_some(line)
    };
    let mut start = boundary(text, start);
    if text.get(..start).is_some_and(|b| b.ends_with('\n')) && whole_line(start).is_none() {
        // Right at a line's start, without room for the "…"'s line: from the next line or
        // word if one comes soon, else right after the "…".
        let next = boundary(text, start + text.get(start..).and_then(|k| k.chars().next()).map_or(0, char::len_utf8));
        if text.get(..next).and_then(|b| b.chars().next_back()).is_some_and(char::is_whitespace) {
            start = next;
        }
    }
    let body = text.get(start..).unwrap_or_default().trim_start();
    match whole_line(start) {
        _ if body.is_empty() => String::new(),
        Some(line) => format!("…\n{line}"),
        None => format!("…{body}"),
    }
}

/// How long a character is in Slack's text: `&`, `<` and `>` go escaped.
fn slack_size(c: char) -> usize {
    match c {
        '&' => 5,
        '<' | '>' => 4,
        _ => 1,
    }
}

/// Slack's escaping: without it `<!channel>` in a reply would notify a whole channel.
fn slack_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The line, and after an empty line as much of the reply's end as fits into `room`.
fn joined(line: &str, reply: Option<&str>, room: usize, size: impl Fn(char) -> usize) -> String {
    let used = line.chars().chain(['\n', '\n']).map(&size).sum::<usize>();
    let reply = reply.map(str::trim).filter(|r| !r.is_empty());
    match reply.map(|r| tail(r, room.saturating_sub(used), &size)).filter(|r| !r.is_empty()) {
        Some(reply) => format!("{line}\n\n{reply}"),
        None => line.to_string(),
    }
}

/// Gotify's message, rendered as Markdown: the line escaped, the reply made safe
/// and cut to what's left of [`GOTIFY_CHARS`] (see [`markdown`]).
fn gotify_text(line: &str, reply: Option<&str>) -> String {
    let line = markdown::escape_line(line);
    let room = GOTIFY_CHARS.saturating_sub(line.chars().count() + 2);
    let reply = reply.map(str::trim).filter(|r| !r.is_empty());
    match reply.map(|r| markdown::tail(r, room)).filter(|r| !r.is_empty()) {
        Some(reply) => format!("{line}\n\n{reply}"),
        None => line,
    }
}

/// The text a service gets for a push: the line ("shop needs you ✋") and, when
/// there's one, the agent's last reply after it, cut to the service's limit:
/// ntfy 4,096 bytes, Discord 2,000 characters, Slack 3,000 (escaped), Gotify
/// 10,000. Gotify's is Markdown, made safe ([`markdown`]); the others' is plain
/// text. The JSON webhook keeps the line alone in `message` (the reply has its own
/// field, see [`request`]).
pub fn text(service: Service, line: &str, reply: Option<&str>) -> String {
    match service {
        Service::Ntfy => joined(line, reply, NTFY_BYTES, char::len_utf8),
        Service::Gotify => gotify_text(line, reply),
        Service::Discord => joined(line, reply, DISCORD_UNITS, char::len_utf16),
        Service::Slack => slack_escape(&joined(line, reply, SLACK_CHARS, slack_size)),
        Service::Webhook => line.to_string(),
    }
}

/// The JSON webhook's `reply`: the reply's end, [`REPLY_MAX`] characters at most.
fn webhook_reply(reply: Option<&str>) -> Option<String> {
    reply.map(str::trim).filter(|r| !r.is_empty()).map(|r| tail(r, REPLY_MAX, |_| 1))
}

/// One push: where it goes, its headers and JSON body.
#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub host: String,
    pub port: u16,
    pub secure: bool,
    pub path: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
}

/// The request for a line and, if it goes along, the agent's last reply.
/// `priority`: the service's for this push, kept within its
/// [`Service::priorities`] (ntfy 1 to 5, Gotify 0 to 10); none leaves it out,
/// and the service uses its own default (ntfy 3, Gotify the one set for the app
/// there). The other services have none.
pub fn request(c: &Config, line: &str, reply: Option<&str>, priority: Option<u8>) -> Option<Request> {
    let a = c.address()?;
    let base = a.path.trim_end_matches('/');
    let mut headers = vec![("Content-Type", "application/json".to_string())];
    let text = text(c.service(), line, reply);
    let priority = priority.zip(c.service().priorities()).map(|(p, r)| p.clamp(*r.start(), *r.end()));
    let (path, body) = match c {
        Config::Ntfy { topic, token, .. } => {
            if let Some(token) = token {
                headers.push(("Authorization", format!("Bearer {token}")));
            }
            let mut body = json!({ "topic": topic, "title": "Trayward", "message": text });
            if let Some(priority) = priority {
                body["priority"] = json!(priority);
            }
            (format!("{base}/"), body)
        }
        Config::Gotify { token, .. } => {
            // In a header, not the address: addresses end up in servers' logs.
            headers.push(("X-Gotify-Key", token.clone()));
            // Markdown, so that a reply's formatting shows (`gotify_text` made it safe).
            let display = json!({ "client::display": { "contentType": "text/markdown" } });
            let mut body = json!({ "title": "Trayward", "message": text, "extras": display });
            if let Some(priority) = priority {
                body["priority"] = json!(priority);
            }
            (format!("{base}/message"), body)
        }
        // Neither fetches the addresses in a reply for a preview (Discord's flag 4: no embeds).
        // No pings: an "@everyone" in a session's name or reply stays text.
        Config::Discord { .. } => {
            let mentions = json!({ "parse": [] });
            let body = json!({ "username": "Trayward", "content": text, "allowed_mentions": mentions, "flags": 4 });
            (a.path.clone(), body)
        }
        Config::Slack { .. } => (a.path.clone(), json!({ "text": text, "unfurl_links": false, "unfurl_media": false })),
        Config::Webhook { .. } => {
            let mut body = json!({ "title": "Trayward", "message": text, "source": "trayward" });
            if let Some(reply) = webhook_reply(reply) {
                body["reply"] = json!(reply);
            }
            (a.path.clone(), body)
        }
    };
    Some(Request { host: a.host, port: a.port, secure: a.secure, path, headers, body: body.to_string() })
}

/// Sends a line and maybe a reply, with the service's `priority` (see [`request`];
/// blocking: call it on a background thread). Neither is logged anywhere: they
/// only go into the request.
pub fn send(c: &Config, line: &str, reply: Option<&str>, priority: Option<u8>) -> Result<(), String> {
    let r = request(c, line, reply, priority).ok_or_else(|| t("That isn't an http:// or https:// address"))?;
    if crate::demo::active() {
        return Err(t("The demo sends nothing"));
    }
    let headers: Vec<(&str, &str)> = r.headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let answer = crate::os::http::post((&r.host, r.port, r.secure), &r.path, &headers, r.body.as_bytes())?;
    match answer.status {
        200..300 => Ok(()),
        401 | 403 => Err(i18n::f("The server answered {0}: check the token", &[&answer.status])),
        status => Err(i18n::f("The server answered {0}", &[&status])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(server: &str, topic: &str, token: &str, address: &str) -> Fields {
        Fields { server: server.into(), topic: topic.into(), token: token.into(), address: address.into() }
    }

    #[test]
    fn takes_an_address_apart() {
        assert_eq!(
            Config::from_address(" https://ntfy.sh/my-phone-7f3a ").unwrap(),
            Config::Ntfy { server: "https://ntfy.sh".into(), topic: "my-phone-7f3a".into(), token: None }
        );
        assert_eq!(
            Config::from_address("https://ntfy.example.org:8443/sub/alerts").unwrap(),
            Config::Ntfy { server: "https://ntfy.example.org:8443/sub".into(), topic: "alerts".into(), token: None }
        );
        // Gotify, on any host: /message with an application token (as earlier versions kept it).
        assert_eq!(
            Config::from_address("https://push.example.org/message?token=AbC123").unwrap(),
            Config::Gotify { server: "https://push.example.org".into(), token: "AbC123".into() }
        );
        assert_eq!(
            Config::from_address("http://192.168.1.20:8080/gotify/message?token=x").unwrap(),
            Config::Gotify { server: "http://192.168.1.20:8080/gotify".into(), token: "x".into() }
        );
        let discord = "https://discord.com/api/webhooks/123/abc?wait=true";
        assert_eq!(Config::from_address(discord).unwrap(), Config::Discord { address: discord.into() });
        let slack = "https://hooks.slack.com/services/T0/B0/xyz";
        assert_eq!(Config::from_address(slack).unwrap().service(), Service::Slack);
        // Without a token, /message is any webhook; so is an ntfy server without a topic.
        assert_eq!(Config::from_address("https://example.org/message").unwrap().service(), Service::Webhook);
        assert_eq!(Config::from_address("https://ntfy.sh/").unwrap().service(), Service::Webhook);
        for bad in
            ["ntfy.sh/x", "http://", "https://user:pw@example.com/", "https://my host.com/", "https://", "https://a:b/"]
        {
            assert!(Config::from_address(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn keeps_a_setup_and_reads_an_old_address() {
        let c = Config::Gotify { server: "https://push.example.org".into(), token: "AbC".into() };
        assert_eq!(c.stored(), r#"{"service":"gotify","server":"https://push.example.org","token":"AbC"}"#);
        assert_eq!(Config::load(&c.stored()), Some(c.clone()));
        // What an earlier version saved: the address.
        assert_eq!(Config::load("https://push.example.org/message?token=AbC"), Some(c));
        assert_eq!(Config::load("not an address"), None);
    }

    #[test]
    fn builds_a_setup_from_the_form() {
        // ntfy: the public server when none is given; a topic is needed.
        let c = Config::build(Service::Ntfy, &fields("", "my-phone", "", ""), None).unwrap();
        assert_eq!(c, Config::Ntfy { server: NTFY_SERVER.into(), topic: "my-phone".into(), token: None });
        assert!(Config::build(Service::Ntfy, &fields("", "", "", ""), None).is_err());
        assert!(Config::build(Service::Ntfy, &fields("", "my phone", "", ""), None).is_err());
        let c = Config::build(Service::Ntfy, &fields("https://ntfy.home.lan/", "alerts", "tk_1", ""), None).unwrap();
        assert_eq!(
            c,
            Config::Ntfy { server: "https://ntfy.home.lan".into(), topic: "alerts".into(), token: Some("tk_1".into()) }
        );
        // Left empty, the saved topic and token stay, on the same server.
        let again = Config::build(Service::Ntfy, &fields("https://NTFY.home.lan", "", "", ""), Some(&c)).unwrap();
        assert_eq!(again, c);
        // On another server they don't: the topic is asked for again, the token is gone.
        assert!(Config::build(Service::Ntfy, &fields("https://ntfy.sh", "", "", ""), Some(&c)).is_err());
        let moved = Config::build(Service::Ntfy, &fields("https://ntfy.sh", "alerts", "", ""), Some(&c)).unwrap();
        assert_eq!(moved, Config::Ntfy { server: NTFY_SERVER.into(), topic: "alerts".into(), token: None });
        // Gotify: the server and the app's token.
        assert!(Config::build(Service::Gotify, &fields("https://push.example.org", "", "", ""), None).is_err());
        assert!(Config::build(Service::Gotify, &fields("push.example.org", "", "AbC", ""), None).is_err());
        let g = Config::build(Service::Gotify, &fields("https://push.example.org/", "", "AbC", ""), None).unwrap();
        assert_eq!(g, Config::Gotify { server: "https://push.example.org".into(), token: "AbC".into() });
        // The saved token stays on the same server, and isn't sent to another.
        assert_eq!(
            Config::build(Service::Gotify, &fields("https://push.example.org", "", "", ""), Some(&g)).unwrap(),
            g
        );
        assert!(Config::build(Service::Gotify, &fields("https://other.example.org", "", "", ""), Some(&g)).is_err());
        // Another service's secrets aren't taken over.
        assert!(Config::build(Service::Gotify, &fields("https://push.example.org", "", "", ""), Some(&c)).is_err());
        // Webhooks: the address, kept when left empty.
        let d =
            Config::build(Service::Discord, &fields("", "", "", "https://discord.com/api/webhooks/1/a"), None).unwrap();
        assert_eq!(Config::build(Service::Discord, &Fields::default(), Some(&d)).unwrap(), d);
        assert!(Config::build(Service::Slack, &Fields::default(), Some(&d)).is_err());
        assert!(Config::build(Service::Webhook, &fields("", "", "", "ftp://x"), None).is_err());
    }

    #[test]
    fn shapes_the_request_per_service() {
        let body = |c: &Config| {
            serde_json::from_str::<serde_json::Value>(&request(c, "shop needs you", None, None).unwrap().body).unwrap()
        };
        let ntfy =
            Config::Ntfy { server: "https://ntfy.sh".into(), topic: "my-phone".into(), token: Some("tk_x".into()) };
        let r = request(&ntfy, "x", None, Some(3)).unwrap();
        assert_eq!((r.host.as_str(), r.port, r.path.as_str()), ("ntfy.sh", 443, "/"));
        assert!(r.headers.contains(&("Authorization", "Bearer tk_x".into())));
        assert_eq!(
            (body(&ntfy)["topic"].as_str(), body(&ntfy)["message"].as_str()),
            (Some("my-phone"), Some("shop needs you"))
        );
        // Gotify: the token in a header, not the address.
        let gotify = Config::Gotify { server: "http://192.168.1.20:8080/gotify".into(), token: "AbC".into() };
        let r = request(&gotify, "x", None, None).unwrap();
        assert_eq!((r.secure, r.port, r.path.as_str()), (false, 8080, "/gotify/message"));
        assert!(r.headers.contains(&("X-Gotify-Key", "AbC".into())) && !r.path.contains("AbC"));
        // As Markdown; no priority unless one is chosen (Gotify then uses the app's own).
        assert_eq!(body(&gotify)["extras"]["client::display"]["contentType"], "text/markdown");
        assert!(body(&gotify).get("priority").is_none());
        let priority = |c: &Config, priority| {
            let r = request(c, "x", None, priority).unwrap();
            serde_json::from_str::<serde_json::Value>(&r.body).unwrap().get("priority").cloned()
        };
        let with = |p| priority(&gotify, p);
        assert_eq!(with(Some(0)), Some(serde_json::json!(0)));
        assert_eq!(with(Some(8)), Some(serde_json::json!(8)));
        assert_eq!(with(Some(200)), Some(serde_json::json!(10)));
        // ntfy: none unless one is chosen (ntfy's default, 3), else 1 (min) to 5 (urgent).
        assert!(body(&ntfy).get("priority").is_none());
        for p in 1..=5 {
            assert_eq!(priority(&ntfy, Some(p)), Some(serde_json::json!(p)));
        }
        assert_eq!(priority(&ntfy, Some(0)), Some(serde_json::json!(1)));
        assert_eq!(priority(&ntfy, Some(10)), Some(serde_json::json!(5)));
        assert_eq!(body(&ntfy)["topic"], "my-phone");
        assert_eq!(Service::Ntfy.priorities(), Some(1..=5));
        assert_eq!(Service::Gotify.priorities(), Some(0..=10));
        // The other services take none.
        for other in [
            Config::Discord { address: "https://discord.com/api/webhooks/1/a".into() },
            Config::Slack { address: "https://hooks.slack.com/services/a".into() },
            Config::Webhook { address: "https://example.com/hook".into() },
        ] {
            let r = request(&other, "x", None, Some(8)).unwrap();
            assert!(!r.body.contains("priority") && !r.body.contains("extras"), "{}", r.body);
        }
        assert_eq!(
            body(&Config::Discord { address: "https://discord.com/api/webhooks/1/a".into() })["content"],
            "shop needs you"
        );
        assert_eq!(
            body(&Config::Slack { address: "https://hooks.slack.com/services/a".into() })["text"],
            "shop needs you"
        );
        assert_eq!(body(&Config::Webhook { address: "https://example.com/hook".into() })["message"], "shop needs you");
        // Without a reply, no reply field; Discord never pings.
        assert!(body(&Config::Webhook { address: "https://example.com/hook".into() }).get("reply").is_none());
        let discord = body(&Config::Discord { address: "https://discord.com/api/webhooks/1/a".into() });
        assert_eq!(discord["allowed_mentions"]["parse"], serde_json::json!([]));
        // Neither fetches an address in the text.
        assert_eq!(discord["flags"], 4);
        let slack = body(&Config::Slack { address: "https://hooks.slack.com/services/a".into() });
        assert!(slack["unfurl_links"] == false && slack["unfurl_media"] == false);
    }

    #[test]
    fn the_reply_goes_after_the_line() {
        let reply = Some("Tests pass.\nShall I push the branch?");
        let body = |c: &Config, reply: Option<&str>| {
            serde_json::from_str::<serde_json::Value>(&request(c, "shop needs you ✋", reply, None).unwrap().body)
                .unwrap()
        };
        let both = "shop needs you ✋\n\nTests pass.\nShall I push the branch?";
        let ntfy = Config::Ntfy { server: NTFY_SERVER.into(), topic: "t".into(), token: None };
        assert_eq!(body(&ntfy, reply)["message"], both);
        let gotify = Config::Gotify { server: "https://push.example.org".into(), token: "AbC".into() };
        let g = body(&gotify, reply);
        assert_eq!((g["title"].as_str(), g["message"].as_str()), (Some("Trayward"), Some(both)));
        // Markdown: an image in the reply is a link, the name's markup is escaped.
        let g = body(&gotify, Some("Done: ![chart](https://x.example/c.png)"));
        assert_eq!(g["message"], "shop needs you ✋\n\nDone: [chart](https://x.example/c.png)");
        let r = request(&gotify, "*shop* needs you ✋", None, None).unwrap();
        let g = serde_json::from_str::<serde_json::Value>(&r.body).unwrap();
        assert_eq!(g["message"], "\\*shop\\* needs you ✋");
        assert_eq!(
            body(&Config::Discord { address: "https://discord.com/api/webhooks/1/a".into() }, reply)["content"],
            both
        );
        assert_eq!(body(&Config::Slack { address: "https://hooks.slack.com/services/a".into() }, reply)["text"], both);
        // The JSON webhook: `message` as before, the reply in its own field.
        let w = body(&Config::Webhook { address: "https://example.com/hook".into() }, reply);
        assert_eq!((w["message"].as_str(), w["reply"].as_str()), (Some("shop needs you ✋"), reply));
        // An empty reply is none.
        assert_eq!(body(&ntfy, Some("  \n "))["message"], "shop needs you ✋");
        assert!(
            body(&Config::Webhook { address: "https://example.com/hook".into() }, Some(" ")).get("reply").is_none()
        );
    }

    #[test]
    fn keeps_the_end_of_a_reply() {
        let one = |_: char| 1;
        assert_eq!(tail("planet", 6, one), "planet");
        assert_eq!(tail("planets", 5, one), "…nets");
        assert_eq!(tail("go planet", 8, one), "…planet", "no space after the ellipsis");
        assert_eq!(tail("planet", 1, one), "");
        assert_eq!(tail("planet", 0, one), "");
        // Bytes: "…" is 3 of them, "é" 2, "🙂" 4; never a cut inside a character.
        assert_eq!(tail("aé🙂", 7, char::len_utf8), "aé🙂");
        assert_eq!(tail("aé🙂", 6, char::len_utf8), "");
        assert_eq!(tail("ééé🙂", 9, char::len_utf8), "…é🙂");
        assert_eq!(tail("ééé🙂", 8, char::len_utf8), "…🙂");
        // UTF-16: "🙂" is two units.
        assert_eq!(tail("ab🙂", 3, char::len_utf16), "…🙂");
        assert_eq!(tail("ab🙂", 2, char::len_utf16), "");
    }

    #[test]
    fn cuts_between_words() {
        let one = |_: char| 1;
        // "eta gamma" fits: never "…eta", the next word instead.
        assert_eq!(tail("alpha beta gamma", 10, one), "…gamma");
        assert_eq!(tail("alpha beta gamma", 12, one), "…beta gamma");
        // Multi-byte words, counted in bytes or characters: whole words only.
        assert_eq!(tail("Größe über Straße", 12, char::len_utf8), "…Straße");
        assert_eq!(tail("Größe über Straße", 10, one), "…Straße");
        // A line's start soon after the cut: from there, the "…" on a line of its own.
        assert_eq!(tail("first line\nsecond line", 15, one), "…\nsecond line");
        // A whole line kept with its indent, after the empty lines before it.
        assert_eq!(tail("intro\n\n  - item one\n  - item two", 27, one), "…\n  - item one\n  - item two");
        // Without room for the "…"'s own line: right after it.
        assert_eq!(tail("ab\ncd", 3, one), "…cd");
        // No space within reach (a link, a hash, text without spaces): between characters.
        let hash = format!("see {}", "f".repeat(200));
        assert_eq!(tail(&hash, 101, one), format!("…{}", "f".repeat(100)));
        assert_eq!(tail(&"語".repeat(50), 11, one), format!("…{}", "語".repeat(10)));
        // A long reply: from a line's start within 300 characters, else between words.
        let lines = "This is one of many lines in a long reply.\n".repeat(400);
        let kept = tail(&lines, 4000, one);
        assert!(kept.starts_with("…\nThis is one") && kept.chars().count() <= 4000, "{kept}");
        let words = "Größe über Straße ".repeat(500);
        let kept = tail(&words, 4000, one);
        assert!(kept.starts_with("…Größe ") || kept.starts_with("…über ") || kept.starts_with("…Straße "), "{kept}");
        assert!(kept.chars().count() >= 4000 - 8, "at most the rest of a word is dropped");
        // A cut right at a line's start stays there.
        assert_eq!(boundary("ab\ncd", 3), 3);
        assert_eq!(boundary("ab cd", 0), 0);
    }

    #[test]
    fn each_service_gets_what_it_takes() {
        let line = "shop needs you ✋";
        let bytes = |s: &str| s.len();
        let units = |s: &str| s.encode_utf16().count();
        // ntfy: 4,096 bytes at most, with a reply of three-byte characters.
        let long = "語".repeat(3000);
        let n = text(Service::Ntfy, line, Some(&long));
        assert!(bytes(&n) <= NTFY_BYTES && bytes(&n) > NTFY_BYTES - 3, "{}", bytes(&n));
        assert!(n.starts_with("shop needs you ✋\n\n…語") && n.ends_with('語'));
        // Exactly at the limit: all of it; a byte more: cut.
        let room = NTFY_BYTES - line.len() - 2;
        let fits = "a".repeat(room);
        assert_eq!(text(Service::Ntfy, line, Some(&fits)), format!("{line}\n\n{fits}"));
        let over = text(Service::Ntfy, line, Some(&format!("b{fits}")));
        assert_eq!(bytes(&over), NTFY_BYTES);
        assert!(over.ends_with(&"a".repeat(room - 3)) && over.contains("\n\n…a"));
        // Discord: 2,000 UTF-16 units, emoji counting two.
        let emoji = "🙂".repeat(1500);
        let d = text(Service::Discord, line, Some(&emoji));
        assert!(units(&d) <= DISCORD_UNITS && units(&d) >= DISCORD_UNITS - 1, "{}", units(&d));
        let room = DISCORD_UNITS - units(line) - 2;
        let fits = "a".repeat(room);
        assert_eq!(text(Service::Discord, line, Some(&fits)), format!("{line}\n\n{fits}"));
        assert_eq!(units(&text(Service::Discord, line, Some(&format!("b{fits}")))), DISCORD_UNITS);
        // Slack: 3,000 characters as Slack shows them, escaped.
        let s = text(Service::Slack, "a<b", Some(&"<!channel> & ".repeat(400)));
        assert!(s.chars().count() <= SLACK_CHARS && s.chars().count() >= SLACK_CHARS - 5, "{}", s.chars().count());
        assert!(s.starts_with("a&lt;b\n\n…") && !s.contains("<!channel>") && s.contains("&lt;!channel&gt; &amp;"));
        // From a word's start: never "…channel&gt;" or "…amp;".
        assert!(s.starts_with("a&lt;b\n\n…&lt;!channel&gt;") || s.starts_with("a&lt;b\n\n…&amp;"), "{s}");
        // ntfy and Discord cut between words too.
        let words = "word ".repeat(2000);
        assert!(text(Service::Ntfy, line, Some(&words)).starts_with(&format!("{line}\n\n…word word")));
        assert!(text(Service::Discord, line, Some(&words)).starts_with(&format!("{line}\n\n…word word")));
        // Gotify: the line and a whole kept reply, a long one too.
        let kept = "x".repeat(REPLY_MAX);
        assert_eq!(text(Service::Gotify, line, Some(&kept)), format!("{line}\n\n{kept}"));
        let long = "A reply with many words. ".repeat(200);
        assert_eq!(long.chars().count(), 5000);
        assert_eq!(text(Service::Gotify, line, Some(&long)), format!("{line}\n\n{}", long.trim()));
        assert_eq!(text(Service::Gotify, line, Some(&"y".repeat(12_000))).chars().count(), GOTIFY_CHARS);
        // Counted after the escapes, and a code block cut open is opened again, from a whole line.
        let tags = text(Service::Gotify, line, Some(&"<b>".repeat(4000)));
        assert!(tags.chars().count() <= GOTIFY_CHARS && tags.chars().count() > GOTIFY_CHARS - 5);
        let code = text(Service::Gotify, line, Some(&format!("```rust\n{}```", "let x = 1;\n".repeat(1000))));
        assert!(code.starts_with(&format!("{line}\n\n…\n```rust\nlet x = 1;\n")) && code.ends_with("let x = 1;\n```"));
        assert!(code.chars().count() <= GOTIFY_CHARS);
        // The webhook: the line alone; its reply field, the whole kept reply, at most REPLY_MAX characters.
        assert_eq!(text(Service::Webhook, line, Some("hi")), line);
        assert_eq!(webhook_reply(Some(&"é".repeat(REPLY_MAX + 1))).unwrap().chars().count(), REPLY_MAX);
        // Without a reply, or one that doesn't fit at all: the line as before.
        for service in Service::ALL {
            assert_eq!(text(service, "shop is done ✅", None), "shop is done ✅");
        }
        let huge = "z".repeat(NTFY_BYTES);
        assert_eq!(text(Service::Ntfy, &huge, Some("reply")), huge);
    }

    #[test]
    fn hides_the_secrets() {
        let shown = |url: &str| describe(&Config::from_address(url).unwrap());
        assert_eq!(shown("https://discord.com/api/webhooks/1/secret"), "Discord");
        assert_eq!(shown("https://ntfy.sh/my-topic"), "ntfy · ntfy.sh");
        assert_eq!(shown("https://example.com/secret"), "Webhook · example.com");
        assert_eq!(shown("https://push.example.org/message?token=secret"), "Gotify · push.example.org");
        assert!(Config::from_address("http://192.168.1.20/message?token=x").unwrap().insecure());
    }

    /// A real POST, to the one host Trayward talks to anyway: without a key
    /// it must come back 401, which shows the request and its body went out.
    #[test]
    #[ignore = "needs the network"]
    fn posts_for_real() {
        let r = crate::os::http::post(
            ("api.anthropic.com", 443, true),
            "/v1/messages",
            &[("Content-Type", "application/json")],
            b"{}",
        )
        .unwrap();
        assert_eq!(r.status, 401, "{}", String::from_utf8_lossy(&r.body));
    }
}
