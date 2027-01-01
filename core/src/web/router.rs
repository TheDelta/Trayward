//! Where a request goes. The core holds no page of its own: the app supplies the page's
//! files and the JSON answers ([`Site`]).
//!
//! Without a paired device's key, only the page's files, `POST /pair` and the CA's
//! certificate (`/certificate.crt`: it's public, like the one the handshake sends) are
//! served; everything under `/api/` answers 401. Nothing changes anything on the PC but
//! sending text to a session, when the user switched it on ([`super::send`]): `POST
//! /api/unlock` (the PIN) and `POST /api/live/<id>/send`.

use super::checks::{self, Kind, Origins};
use super::events::{Hub, Topic};
use super::http::{Method, Request, Response, Status};
use super::pairing::{self, Auth, Pairing, Refused};
use super::screen::{Choice, Dialog, SUBMIT};
use super::send::{self, Access, BadText, Closed, Unlocked};
use serde::Deserialize;
use std::borrow::Cow;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};

/// Where the CA's certificate can be downloaded, to install it on the phone.
pub const CERTIFICATE_PATH: &str = "/certificate.crt";

/// A file of the page.
pub struct Asset {
    pub content_type: &'static str,
    pub body: Cow<'static, [u8]>,
}

/// The paired device a job is from: its id (the app's log tells phones of the same name
/// apart by it; never shown) and its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Phone {
    pub id: String,
    pub name: String,
}

/// What the app serves: the page and the answers of the API (JSON). Called on the
/// server's threads, never the UI thread: answer from what's at hand, quickly.
pub trait Site: Send + Sync + 'static {
    /// The page's file at `path` (`/` is the page itself); `None`: 404.
    fn asset(&self, path: &str) -> Option<Asset>;
    /// Limits and sessions, as the flyout shows them.
    fn status(&self) -> Vec<u8>;
    /// The live view of the session `id` (its shape checked already); `None` if there's
    /// no such session.
    fn live(&self, id: &str) -> Option<Vec<u8>>;
    /// The server's event hub, when it starts: the app publishes to it (rather than
    /// through the server's owner), and asks it who follows what.
    fn attach(&self, _hub: &Arc<Hub>) {}
    /// The server with `hub` stopped: its hub is closed (another server's may be attached
    /// since, and stays).
    fn detach(&self, _hub: &Arc<Hub>) {}
    /// The paired device `device` sends `text` to session `id` (its shape checked,
    /// the device allowed, the text [`send::clean`]): the app types it, if the session can
    /// take it now, and says how it went (this waits for the typing, on the request's own
    /// thread, a second or so).
    fn send(&self, _id: &str, _text: &str, _device: &Phone) -> Result<(), NotNow> {
        Err(NotNow::Elsewhere)
    }
    /// Whether phones may answer dialogs (the user switched it on, with sending).
    fn answering(&self) -> bool {
        false
    }
    /// The dialog session `id` shows while it waits for the user, read from its terminal
    /// (waits for the reading, on the request's own thread).
    fn choices(&self, _id: &str) -> Result<Dialog, NotNow> {
        Err(NotNow::Elsewhere)
    }
    /// The paired device `device` answers the dialog session `id` shows: the app
    /// presses the option's number key, if the dialog is still the one with `answer.key`
    /// and the option one a phone may pick, and says how it went.
    fn answer(&self, _id: &str, _answer: &Answer, _device: &Phone) -> Result<(), NotNow> {
        Err(NotNow::Elsewhere)
    }
    /// The paired device `device` stops the turn session `id` works on: the app presses
    /// Esc in its terminal, if it shows a turn running, and says how it went.
    fn stop(&self, _id: &str, _device: &Phone) -> Result<(), NotNow> {
        Err(NotNow::Elsewhere)
    }
}

/// Why a session can't take a text now, or why it wasn't sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotNow {
    /// There's no such session (any more).
    Gone,
    /// It doesn't run in a terminal on this PC (VS Code's extension, WSL, another agent).
    Elsewhere,
    /// It's working, or waits for something else than a prompt (a permission, a question).
    Busy,
    /// Someone used the PC's keyboard or mouse a moment ago: they may be typing there.
    InUse,
    /// Its input line at the PC holds a text already (a draft).
    Draft,
    /// Its input line wasn't seen in the terminal (a menu or dialog in its place).
    Unseen,
    /// Typed, but the input line didn't show it whole (or the PC was used meanwhile):
    /// not sent, it waits in the input line.
    Unsent,
    /// It doesn't work on a turn (any more): nothing to stop.
    Idle,
    /// Its terminal can't be reached from here (one of VS Code's WSL window).
    Unreachable,
    /// It shows no dialog a phone can answer (none, or one with several questions or
    /// options to tick, which need the PC).
    NoDialog,
    /// The dialog on the screen isn't the one the phone answered any more.
    Changed,
    /// It couldn't be typed.
    Failed,
}

/// What to do with a request.
pub enum Route {
    Respond(Response),
    /// An event stream of the topic, for the device (by its id).
    Stream(Topic, String),
}

/// What routing needs to know.
pub struct Context<'a> {
    pub origins: &'a Origins,
    pub pairing: &'a Mutex<Pairing>,
    pub site: &'a dyn Site,
    /// The CA's certificate (DER).
    pub certificate: &'a [u8],
    /// Where the request came from.
    pub from: IpAddr,
    /// Now (unix milliseconds).
    pub now: i64,
}

/// Where `request` goes.
pub fn route(request: &Request, cx: &Context<'_>) -> Route {
    let api = request.method == Method::Post || request.path == "/api" || request.path.starts_with("/api/");
    if let Err(status) = checks::check(request, cx.origins, if api { Kind::Api } else { Kind::Page }) {
        return Route::Respond(Response::error(status));
    }
    if request.method == Method::Post && request.path == "/pair" {
        return Route::Respond(pair(request, cx));
    }
    if request.method == Method::Post && !request.path.starts_with("/api/") {
        return Route::Respond(Response::error(Status::MethodNotAllowed));
    }
    if !api {
        return Route::Respond(file(request, cx));
    }
    let auth = lock(cx.pairing).authenticate(cx.from, request.header("cookie"), cx.now);
    let device = match auth {
        Auth::Device(id) => id,
        Auth::None => return Route::Respond(Response::error(Status::Unauthorized)),
        // A key no device has (any more): the browser forgets it, so it stops coming back with
        // it (and counting against its address). Not on a failure of the system: it may be right.
        Auth::Refused(refused @ (Refused::Wrong | Refused::Locked(_))) => {
            let mut response = refusal(refused);
            response.headers.push(("Set-Cookie", pairing::CLEAR_COOKIE.into()));
            return Route::Respond(response);
        }
        Auth::Refused(refused) => return Route::Respond(refusal(refused)),
    };
    let path = request.path.as_str();
    if request.method == Method::Post {
        return Route::Respond(posted(request, cx, &device));
    }
    if path == "/api/me" {
        let me = access_json(lock(cx.pairing).access(&device, cx.now), cx);
        return Route::Respond(Response::json(me.to_string().into_bytes()));
    }
    if path == "/api/status" {
        return Route::Respond(Response::json(cx.site.status()));
    }
    if path == "/api/events" {
        return Route::Stream(Topic::Status, device);
    }
    let Some(rest) = path.strip_prefix("/api/live/") else { return Route::Respond(Response::error(Status::NotFound)) };
    if let Some(id) = rest.strip_suffix("/choices") {
        return Route::Respond(if session_id_ok(id) {
            choices(cx, &device, id)
        } else {
            Response::error(Status::NotFound)
        });
    }
    let (id, events) = match rest.strip_suffix("/events") {
        Some(id) => (id, true),
        None => (rest, false),
    };
    let found = session_id_ok(id).then(|| cx.site.live(id)).flatten();
    match (found, events) {
        (None, _) => Route::Respond(Response::error(Status::NotFound)),
        (Some(_), true) => Route::Stream(Topic::Live(id.to_string()), device),
        (Some(json), false) => Route::Respond(Response::json(json)),
    }
}

/// One of the page's files, or the CA's certificate: for everyone, paired or not.
fn file(request: &Request, cx: &Context<'_>) -> Response {
    if request.path == CERTIFICATE_PATH {
        let mut response = Response::file("application/x-x509-ca-cert", cx.certificate.to_vec());
        response.headers.push(("Content-Disposition", "attachment; filename=\"trayward.crt\"".into()));
        return response;
    }
    match cx.site.asset(&request.path) {
        Some(asset) => Response::file(asset.content_type, asset.body.into_owned()),
        None => Response::error(Status::NotFound),
    }
}

/// What a paired `device` asks to be done: the PIN, a text, an answer, a stop.
fn posted(request: &Request, cx: &Context<'_>, device: &str) -> Response {
    if request.path == "/api/unlock" {
        return unlock(request, cx, device);
    }
    match request.path.strip_prefix("/api/live/").and_then(|r| r.rsplit_once('/')) {
        Some((id, _)) if !session_id_ok(id) => Response::error(Status::NotFound),
        Some((id, "send")) => send_text(request, cx, device, id),
        Some((id, "answer")) => answer(request, cx, device, id),
        Some((id, "stop")) => stop(request, cx, device, id),
        _ => Response::error(Status::MethodNotAllowed),
    }
}

/// A session's id as the agents make them: letters, digits, `-` and `_`, at most 64.
pub fn session_id_ok(id: &str) -> bool {
    let id = id.strip_prefix(crate::codex_stats::ID_PREFIX).unwrap_or(id);
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// What device may do with sending (`GET /api/me`): `{"send": "off" | "no" | "pin" | "open"}`,
/// and while open, until when (`"until"`, unix ms); `"answer": true` is added while phones
/// may answer dialogs too.
fn access_json(access: Access, cx: &Context<'_>) -> serde_json::Value {
    let mut me = match access {
        Access::Open(until) => serde_json::json!({ "send": access.key(), "until": until }),
        _ => serde_json::json!({ "send": access.key() }),
    };
    if cx.site.answering() {
        me["answer"] = true.into();
    }
    me
}

/// A refusal the page tells apart: `{"error": why}` with its status.
fn refused(status: Status, why: &str) -> Response {
    let mut response = Response::json(serde_json::json!({ "error": why }).to_string().into_bytes());
    response.status = status;
    response
}

/// A JSON body of `request`, if it is one (by its content type) and reads as `T`.
fn json_body<T: serde::de::DeserializeOwned>(request: &Request) -> Option<T> {
    let json = request
        .header("content-type")
        .and_then(|t| t.split(';').next())
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"));
    json.then(|| serde_json::from_slice::<T>(&request.body).ok()).flatten()
}

#[derive(Deserialize)]
struct UnlockRequest {
    pin: String,
}

/// `POST /api/unlock` (`{"pin": …}`): right, the device may send for a while (as `GET
/// /api/me` says it); wrong, 403 with the tries left (`{"error": "pin", "left": 4}`), and
/// after the last one its right is gone (`{"error": "taken"}`).
fn unlock(request: &Request, cx: &Context<'_>, device: &str) -> Response {
    let Some(body) = json_body::<UnlockRequest>(request) else { return Response::error(Status::BadRequest) };
    // Compared outside the pairing's lock: the PIN's hash takes a while on purpose, and every
    // request needs that lock.
    let begun = lock(cx.pairing).begin_unlock(device, cx.now);
    let unlocked = match begun {
        Ok(kept) => {
            let right = kept.matches(&body.pin);
            lock(cx.pairing).finish_unlock(device, &kept, right, cx.now)
        }
        Err(unlocked) => unlocked,
    };
    pairing::wipe(body.pin.into_bytes());
    match unlocked {
        Unlocked::Open(until) => Response::json(access_json(Access::Open(until), cx).to_string().into_bytes()),
        Unlocked::Wrong(left) => {
            let mut response =
                Response::json(serde_json::json!({ "error": "pin", "left": left }).to_string().into_bytes());
            response.status = Status::Forbidden;
            response
        }
        // Its right just went: not the same as never having had it, for the page to say.
        Unlocked::Taken => refused(Status::Forbidden, "taken"),
        Unlocked::Closed(access) => refused(Status::Forbidden, access.key()),
        // Another PIN of this device is being checked: in a moment.
        Unlocked::Checking => {
            let mut response = refused(Status::TooManyRequests, "soon");
            response.headers.push(("Retry-After", "1".into()));
            response
        }
    }
}

#[derive(Deserialize)]
struct SendRequest {
    text: String,
}

/// `POST /api/live/<id>/send` (`{"text": …}`): `{"sent": true}` once the app typed it and
/// pressed Enter; else why not, as `{"error": …}`: `off`, `no`, `pin` (403), `soon` (429,
/// with `Retry-After`; the gap counts from every text that got as far as the terminal, sent
/// or not),
/// `empty`, `long`, `command` (400), `busy`, `elsewhere`, `unreachable`, `in_use`, `draft`, `unseen`,
/// `unsent` (409), `gone` (404), `failed` (503).
fn send_text(request: &Request, cx: &Context<'_>, device: &str, id: &str) -> Response {
    let Some(body) = json_body::<SendRequest>(request) else { return Response::error(Status::BadRequest) };
    let closed = |closed: Closed| match closed {
        Closed::Access(access) => refused(Status::Forbidden, access.key()),
        Closed::Soon(secs) => {
            let mut response = refused(Status::TooManyRequests, "soon");
            response.headers.push(("Retry-After", secs.to_string()));
            response
        }
    };
    if let Err(no) = lock(cx.pairing).may_send(device, cx.now) {
        return closed(no);
    }
    let text = match send::clean(&body.text) {
        Ok(text) => text,
        Err(bad) => return bad_text(bad),
    };
    let (name, before) = {
        let mut pairing = lock(cx.pairing);
        match pairing.start_send(device, cx.now) {
            Ok(before) => (phone(&pairing, device), before),
            Err(no) => return closed(no),
        }
    };
    let sent = cx.site.send(id, &text, &name);
    match sent {
        Ok(()) => lock(cx.pairing).sent(device, cx.now),
        // Nothing typed: the session couldn't take it (or its terminal can't be reached), so
        // the gap doesn't count.
        Err(NotNow::Gone | NotNow::Elsewhere | NotNow::Busy | NotNow::Unreachable) => {
            lock(cx.pairing).not_sent(device, before);
        }
        Err(_) => {}
    }
    match sent {
        Ok(()) => Response::json(serde_json::json!({ "sent": true }).to_string().into_bytes()),
        Err(why) => not_now(why),
    }
}

/// What a phone answers a dialog with (`POST /api/live/<id>/answer`): the option's number and
/// label, and the dialog's key, all as `GET …/choices` gave them; for a question's field
/// (`typed`), the text typed into it (one line, as a text sent is: [`send::clean`]); or a tab
/// to go to, of several questions at once.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct Answer {
    pub number: u32,
    pub label: String,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Not an option: to tab `tab` of several questions at once (counted from 0, as
    /// `GET …/choices` gave them; `label` its label), as ← and → go there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<u32>,
}

/// The longest option label a phone is offered and may answer with, in characters (a row of a
/// wide terminal can be longer, and an invisible character is shown as 8: `⟨U+202E⟩`).
pub const LABEL_MAX: usize = 300;

impl Answer {
    /// Its shape: a number key (1 to 9, or [`SUBMIT`]), a label of [`LABEL_MAX`] characters at
    /// most, a key of 64 hex digits.
    fn ok(&self) -> bool {
        (SUBMIT..=9).contains(&self.number)
            && (1..=LABEL_MAX).contains(&self.label.chars().count())
            && self.key.len() == 64
            && self.key.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

/// The refusal of a text that can't be sent (or typed into a field): `empty`, `long`,
/// `command` (400).
fn bad_text(bad: BadText) -> Response {
    let why = match bad {
        BadText::Empty => "empty",
        BadText::Long => "long",
        BadText::Command => "command",
    };
    refused(Status::BadRequest, why)
}

/// Whether device `device` may answer dialogs now: its right to send and the PIN (the gap
/// between texts doesn't count: dialogs come one after another), and answering switched on.
fn may_answer(cx: &Context<'_>, device: &str) -> Result<(), Response> {
    match lock(cx.pairing).may_send(device, cx.now) {
        Ok(()) | Err(Closed::Soon(_)) => {}
        Err(Closed::Access(access)) => return Err(refused(Status::Forbidden, access.key())),
    }
    if cx.site.answering() { Ok(()) } else { Err(refused(Status::Forbidden, "answer_off")) }
}

/// The answer to a dialog's refusal, by why: as `send_text`'s.
fn not_now(why: NotNow) -> Response {
    match why {
        NotNow::Gone => refused(Status::NotFound, "gone"),
        NotNow::Elsewhere => refused(Status::Conflict, "elsewhere"),
        NotNow::Busy => refused(Status::Conflict, "busy"),
        NotNow::InUse => refused(Status::Conflict, "in_use"),
        NotNow::Draft => refused(Status::Conflict, "draft"),
        NotNow::Unseen => refused(Status::Conflict, "unseen"),
        NotNow::Unsent => refused(Status::Conflict, "unsent"),
        NotNow::NoDialog => refused(Status::Conflict, "none"),
        NotNow::Idle => refused(Status::Conflict, "idle"),
        NotNow::Unreachable => refused(Status::Conflict, "unreachable"),
        NotNow::Changed => refused(Status::Conflict, "changed"),
        NotNow::Failed => refused(Status::Unavailable, "failed"),
    }
}

/// `POST /api/live/<id>/stop` (`{}`): `{"stopped": true}` once Esc stopped the turn session
/// `id` worked on; else why not, as `send_text`'s, and `idle` (409) when it works on none.
/// Like reading a dialog, once a second at most per device (`soon`, 429); stopping needs the
/// right to send and the PIN, not answering.
fn stop(request: &Request, cx: &Context<'_>, device: &str, id: &str) -> Response {
    if json_body::<serde_json::Map<String, serde_json::Value>>(request).is_none() {
        return Response::error(Status::BadRequest);
    }
    let name = {
        let mut pairing = lock(cx.pairing);
        match pairing.may_send(device, cx.now) {
            Ok(()) | Err(Closed::Soon(_)) => {}
            Err(Closed::Access(access)) => return refused(Status::Forbidden, access.key()),
        }
        if let Err(secs) = pairing.look(device, cx.now) {
            let mut response = refused(Status::TooManyRequests, "soon");
            response.headers.push(("Retry-After", secs.to_string()));
            return response;
        }
        phone(&pairing, device)
    };
    match cx.site.stop(id, &name) {
        Ok(()) => Response::json(serde_json::json!({ "stopped": true }).to_string().into_bytes()),
        Err(why) => not_now(why),
    }
}

/// `GET /api/live/<id>/choices`: the dialog session `id` shows, as `{"kind": "permission" |
/// "question", "text": [rows], "options": [{"number", "label"}], "key"}`, with only the
/// options a phone may pick ([`Dialog::answers`]: a question's field with `"typed": true`,
/// `Submit` with the number 0); else why not, as `send_text`'s, and
/// `none` (409) when it shows none a phone can answer, `answer_off` (403) while answering
/// is off.
fn choices(cx: &Context<'_>, device: &str, id: &str) -> Response {
    if let Err(refusal) = may_answer(cx, device) {
        return refusal;
    }
    if let Err(secs) = lock(cx.pairing).look(device, cx.now) {
        let mut response = refused(Status::TooManyRequests, "soon");
        response.headers.push(("Retry-After", secs.to_string()));
        return response;
    }
    match cx.site.choices(id) {
        Ok(dialog) => {
            let Some(key) = dialog.key() else { return not_now(NotNow::Failed) };
            let options = offered(&dialog);
            let json = serde_json::json!({
                "kind": dialog.kind,
                "text": dialog.text,
                "options": options,
                "tabs": dialog.tabs,
                "key": key,
            });
            Response::json(json.to_string().into_bytes())
        }
        Err(why) => not_now(why),
    }
}

/// The options of `dialog` a phone is offered: those it may pick ([`Dialog::answers`]) whose
/// label it can send back ([`LABEL_MAX`]); a longer one needs the PC.
fn offered(dialog: &Dialog) -> Vec<&Choice> {
    dialog.answers().into_iter().filter(|c| c.label.chars().count() <= LABEL_MAX).collect()
}

/// `POST /api/live/<id>/answer` (an [`Answer`]): `{"answered": true}` once its number key
/// was pressed in the dialog it was meant for; else why not: as `choices`, and `changed`
/// (409) when the dialog on the screen isn't that one any more (or that option isn't one a
/// phone may pick).
fn answer(request: &Request, cx: &Context<'_>, device: &str, id: &str) -> Response {
    let Some(mut answer) = json_body::<Answer>(request).filter(Answer::ok) else {
        return Response::error(Status::BadRequest);
    };
    // A field's text: one line (Enter sends it), as a text sent is.
    if let Some(text) = answer.text.take() {
        match send::clean(&text) {
            Ok(text) if !text.contains('\n') => answer.text = Some(text),
            Ok(_) => return bad_text(BadText::Long),
            Err(bad) => return bad_text(bad),
        }
    }
    if let Err(refusal) = may_answer(cx, device) {
        return refusal;
    }
    let name = {
        let mut pairing = lock(cx.pairing);
        if let Err(secs) = pairing.answering(device, cx.now) {
            let mut response = refused(Status::TooManyRequests, "soon");
            response.headers.push(("Retry-After", secs.to_string()));
            return response;
        }
        phone(&pairing, device)
    };
    match cx.site.answer(id, &answer, &name) {
        Ok(()) => Response::json(serde_json::json!({ "answered": true }).to_string().into_bytes()),
        Err(why) => not_now(why),
    }
}

/// What `POST /pair` sends: the one-time code and a name, or the ticket it got for them.
#[derive(Deserialize)]
struct PairRequest {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    ticket: Option<String>,
    #[serde(default)]
    name: String,
}

/// `POST /pair` (JSON): the one-time code (`{"code": …, "name": …}`) asks to pair, and the
/// answer holds a ticket and the number the PC shows too (`{"waiting": true, "ticket": …,
/// "check": "482 913"}`); the ticket (`{"ticket": …}`)
/// asks again until the PC's user answered: still waiting, a key of the device's own (in
/// a cookie, `{"device": …, "name": …}`), or 403 (denied or run out).
fn pair(request: &Request, cx: &Context<'_>) -> Response {
    let Some(body) = json_body::<PairRequest>(request) else {
        return Response::error(Status::BadRequest);
    };
    let PairRequest { code, ticket, name } = body;
    let answer = match (code, ticket) {
        (Some(code), None) => {
            let asked = lock(cx.pairing).ask(cx.from, &code, &name, cx.now);
            pairing::wipe(code.into_bytes());
            asked.map(|(ticket, check)| ticket_json(&ticket, &check))
        }
        (None, Some(ticket)) => {
            let claimed = lock(cx.pairing).claim(cx.from, &ticket, cx.now);
            pairing::wipe(ticket.into_bytes());
            match claimed {
                Ok(Some((device, key))) => {
                    let answer = serde_json::json!({ "device": device.id, "name": device.name });
                    let mut response = Response::json(answer.to_string().into_bytes());
                    // Moved, not copied: the server wipes the headers of a secret response.
                    response.headers.push(("Set-Cookie", pairing::set_cookie(&key).into_inner()));
                    response.secret = true;
                    return response;
                }
                Ok(None) => Ok(serde_json::json!({ "waiting": true }).to_string()),
                Err(refused) => Err(refused),
            }
        }
        (code, ticket) => {
            code.into_iter().chain(ticket).for_each(|s| pairing::wipe(s.into_bytes()));
            return Response::error(Status::BadRequest);
        }
    };
    match answer {
        Ok(text) => {
            let mut response = Response::json(text.into_bytes());
            response.secret = true;
            response
        }
        Err(Refused::Wrong) => Response::error(Status::Forbidden),
        Err(refused) => refusal(refused),
    }
}

/// `{"waiting": true, "ticket": …, "check": …}`, made in a buffer of its size: no copy of the
/// ticket is left behind (a JSON value, a buffer grown on the way); the answer is wiped once
/// sent. The ticket is base64url and the check digits and a space: nothing to escape.
fn ticket_json(ticket: &pairing::Secret, check: &str) -> String {
    let check = serde_json::Value::from(check).to_string();
    let parts = [r#"{"waiting":true,"ticket":""#, ticket.expose(), r#"","check":"#, &check, "}"];
    let mut out = String::with_capacity(parts.iter().map(|p| p.len()).sum());
    parts.iter().for_each(|p| out.push_str(p));
    out
}

/// A lockout (429, with when to come back) or a failure of the system (503).
fn refusal(refused: Refused) -> Response {
    match refused {
        Refused::Locked(secs) => {
            let mut response = Response::error(Status::TooManyRequests);
            response.headers.push(("Retry-After", secs.to_string()));
            response
        }
        Refused::Wrong => Response::error(Status::Unauthorized),
        Refused::Failed => Response::error(Status::Unavailable),
    }
}

/// The paired device `id`, as a job names it.
fn phone(pairing: &Pairing, id: &str) -> Phone {
    Phone { id: id.to_string(), name: pairing.device(id).map(|d| d.name.clone()).unwrap_or_default() }
}

fn lock(pairing: &Mutex<Pairing>) -> std::sync::MutexGuard<'_, Pairing> {
    pairing.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A site with a page, a style sheet, a status and one session, `s-1`.
    pub struct TestSite;

    impl Site for TestSite {
        fn asset(&self, path: &str) -> Option<Asset> {
            match path {
                "/" => Some(Asset {
                    content_type: "text/html; charset=utf-8",
                    body: Cow::Borrowed(b"<!doctype html>page"),
                }),
                "/app.css" => Some(Asset { content_type: "text/css", body: Cow::Owned(b"body{}".to_vec()) }),
                _ => None,
            }
        }

        fn status(&self) -> Vec<u8> {
            br#"{"limits":[]}"#.to_vec()
        }

        fn live(&self, id: &str) -> Option<Vec<u8>> {
            (id == "s-1").then(|| br#"{"entries":[]}"#.to_vec())
        }

        /// `s-1` takes text (kept in [`SENT`]), `s-busy` is busy, `s-code` runs in VS Code (and
        /// `s-wsl-code` in its WSL window, out of reach),
        /// `s-in-use`, `s-draft`, `s-unseen`, `s-unsent` and `s-failed` say so.
        fn send(&self, id: &str, text: &str, device: &Phone) -> Result<(), NotNow> {
            match id {
                "s-1" => {
                    SENT.with(|s| s.borrow_mut().push(format!("{}: {text}", device.name)));
                    Ok(())
                }
                "s-busy" => Err(NotNow::Busy),
                "s-code" => Err(NotNow::Elsewhere),
                "s-wsl-code" => Err(NotNow::Unreachable),
                "s-in-use" => Err(NotNow::InUse),
                "s-draft" => Err(NotNow::Draft),
                "s-unseen" => Err(NotNow::Unseen),
                "s-unsent" => Err(NotNow::Unsent),
                "s-failed" => Err(NotNow::Failed),
                _ => Err(NotNow::Gone),
            }
        }

        /// `s-1` stops (kept in [`SENT`]), `s-idle` works on nothing.
        fn stop(&self, id: &str, device: &Phone) -> Result<(), NotNow> {
            match id {
                "s-1" => {
                    SENT.with(|s| s.borrow_mut().push(format!("{}: stop", device.name)));
                    Ok(())
                }
                "s-idle" => Err(NotNow::Idle),
                _ => Err(NotNow::Gone),
            }
        }

        fn answering(&self) -> bool {
            ANSWERING.with(std::cell::Cell::get)
        }

        /// `s-ask` shows [`dialog`], `s-1` none.
        fn choices(&self, id: &str) -> Result<Dialog, NotNow> {
            match id {
                "s-ask" => Ok(dialog()),
                "s-1" => Err(NotNow::NoDialog),
                _ => Err(NotNow::Gone),
            }
        }

        /// `s-ask` takes an answer to [`dialog`] with one of the options a phone may pick.
        fn answer(&self, id: &str, answer: &Answer, _device: &Phone) -> Result<(), NotNow> {
            let shown = dialog();
            let picks = shown.answers().iter().any(|c| c.number == answer.number && c.label == answer.label);
            match id {
                "s-ask" if picks && shown.key().as_deref() == Some(answer.key.as_str()) => Ok(()),
                "s-ask" => Err(NotNow::Changed),
                "s-1" => Err(NotNow::NoDialog),
                _ => Err(NotNow::Gone),
            }
        }
    }

    /// A permission dialog: Yes, a lasting Yes, No.
    pub fn dialog() -> Dialog {
        let option = |number: u32, label: &str| super::Choice::new(number, label);
        Dialog {
            kind: crate::web::screen::DialogKind::Permission,
            tabs: Vec::new(),
            text: vec!["Bash command".into(), "rm -f probe.txt".into()],
            options: vec![option(1, "Yes"), option(2, "Yes, and don't ask again"), option(3, "No")],
        }
    }

    thread_local! {
        /// What [`TestSite`] was sent on this thread, as `device: text`.
        pub static SENT: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
        /// Whether [`TestSite`] lets phones answer dialogs, on this thread.
        pub static ANSWERING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
}

#[cfg(test)]
mod tests {
    use super::testing::TestSite;
    use super::*;
    use crate::web::pairing::{COOKIE, Memory, Secret};

    const NOW: i64 = 1_800_000_000_000;
    const HOST: &str = "desk-pc:47832";

    struct Fixture {
        origins: Origins,
        pairing: Mutex<Pairing>,
        /// Now, in unix ms ([`NOW`] unless a test moves it on).
        now: std::cell::Cell<i64>,
    }

    impl Fixture {
        fn new() -> Fixture {
            Fixture {
                origins: Origins::new(&["desk-pc".into()], &[], 47832),
                pairing: Mutex::new(Pairing::new(Box::new(Memory::default()))),
                now: std::cell::Cell::new(NOW),
            }
        }

        fn route(&self, method: Method, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Route {
            let mut all: Vec<(String, String)> = vec![("host".into(), HOST.into())];
            all.extend(headers.iter().map(|(n, v)| ((*n).into(), (*v).into())));
            let request =
                Request { method, path: path.into(), query: String::new(), headers: all, body: body.to_vec() };
            let cx = Context {
                origins: &self.origins,
                pairing: &self.pairing,
                site: &TestSite,
                certificate: b"\x30\x00",
                from: "192.168.1.30".parse().unwrap(),
                now: self.now.get(),
            };
            route(&request, &cx)
        }

        fn get(&self, path: &str, headers: &[(&str, &str)]) -> Response {
            match self.route(Method::Get, path, headers, b"") {
                Route::Respond(r) => r,
                Route::Stream(..) => panic!("a stream for {path}"),
            }
        }

        fn pair(&self, body: &str) -> Response {
            let headers = [("origin", "https://desk-pc:47832"), ("content-type", "application/json; charset=utf-8")];
            match self.route(Method::Post, "/pair", &headers, body.as_bytes()) {
                Route::Respond(r) => r,
                Route::Stream(..) => panic!(),
            }
        }

        /// Sends `code`, the PC allows, and the ticket gets the key: the answer.
        fn allowed(&self, code: &str) -> Response {
            let asked = self.pair(&format!(r#"{{"code":"{code}","name":"Pixel"}}"#));
            assert_eq!(asked.status, Status::Ok);
            assert!(asked.secret && !asked.headers.iter().any(|(n, _)| *n == "Set-Cookie"));
            let answer: serde_json::Value = serde_json::from_slice(&asked.body).unwrap();
            assert_eq!(answer["waiting"], true);
            assert_eq!(answer["check"].as_str().map(str::len), Some(7));
            assert_eq!(asked.body.capacity(), asked.body.len(), "made in a buffer of its size");
            let ticket = format!(r#"{{"ticket":"{}"}}"#, answer["ticket"].as_str().unwrap());
            // Waiting for the PC.
            let waiting = self.pair(&ticket);
            assert_eq!((waiting.status, waiting.body.as_slice()), (Status::Ok, &br#"{"waiting":true}"#[..]));
            assert!(self.pairing.lock().unwrap().answer(true, NOW));
            self.pair(&ticket)
        }

        fn paired(&self) -> String {
            let code: Secret = self.pairing.lock().unwrap().start(NOW).unwrap();
            let response = self.allowed(code.expose());
            assert_eq!(response.status, Status::Ok);
            assert!(response.secret);
            let set = &response.headers.iter().find(|(n, _)| *n == "Set-Cookie").unwrap().1;
            set.split(';').next().unwrap().to_string()
        }
    }

    fn post(f: &Fixture, path: &str, cookie: &str, body: &str) -> Response {
        let headers = [
            ("cookie", cookie),
            ("origin", "https://desk-pc:47832"),
            ("sec-fetch-site", "same-origin"),
            ("content-type", "application/json"),
        ];
        match f.route(Method::Post, path, &headers, body.as_bytes()) {
            Route::Respond(r) => r,
            Route::Stream(..) => panic!("a stream for {path}"),
        }
    }

    fn said(r: &Response) -> (Status, serde_json::Value) {
        (r.status, serde_json::from_slice(&r.body).unwrap_or_default())
    }

    /// Sending text: off by default; on, a device needs its right and the PIN; wrong PINs
    /// take the right; the text is checked, and the site says whether the session takes it.
    #[test]
    fn sends_text_only_as_allowed() {
        use crate::web::send::Pin;
        use serde_json::json;
        super::testing::SENT.with(|s| s.borrow_mut().clear());
        let f = Fixture::new();
        let cookie = f.paired();
        let id = f.pairing.lock().unwrap().devices()[0].id.clone();
        let me = |f: &Fixture| {
            let r = f.get("/api/me", &[("cookie", cookie.as_str()), ("sec-fetch-site", "same-origin")]);
            said(&r).1
        };
        let send = |text: &str| post(&f, "/api/live/s-1/send", &cookie, &json!({ "text": text }).to_string());
        // Without a key: nothing.
        assert_eq!(post(&f, "/api/unlock", "", r#"{"pin":"471100"}"#).status, Status::Unauthorized);
        assert_eq!(f.get("/api/me", &[]).status, Status::Unauthorized);
        // Off.
        assert_eq!(me(&f), json!({ "send": "off" }));
        assert_eq!(said(&send("hi")), (Status::Forbidden, json!({ "error": "off" })));
        assert_eq!(
            said(&post(&f, "/api/unlock", &cookie, r#"{"pin":"471100"}"#)),
            (Status::Forbidden, json!({ "error": "off" }))
        );
        // On, but this phone has no right.
        f.pairing.lock().unwrap().configure_sending(Some(Pin::new("471100").unwrap()));
        assert_eq!(me(&f), json!({ "send": "no" }));
        assert_eq!(said(&send("hi")), (Status::Forbidden, json!({ "error": "no" })));
        // With it: the PIN first.
        assert!(f.pairing.lock().unwrap().allow_send(&id, true));
        assert_eq!(me(&f), json!({ "send": "pin" }));
        assert_eq!(said(&send("hi")), (Status::Forbidden, json!({ "error": "pin" })));
        let wrong = post(&f, "/api/unlock", &cookie, r#"{"pin":"0000"}"#);
        assert_eq!(said(&wrong), (Status::Forbidden, json!({ "error": "pin", "left": 4 })));
        // One of its PINs checked meanwhile (outside the lock): this one waits for it.
        let kept = f.pairing.lock().unwrap().begin_unlock(&id, NOW).unwrap();
        let meanwhile = post(&f, "/api/unlock", &cookie, r#"{"pin":"471100"}"#);
        assert_eq!(said(&meanwhile), (Status::TooManyRequests, json!({ "error": "soon" })));
        assert!(meanwhile.headers.iter().any(|(n, v)| *n == "Retry-After" && v == "1"));
        assert_eq!(f.pairing.lock().unwrap().finish_unlock(&id, &kept, false, NOW), Unlocked::Wrong(3));
        let until = NOW + 10 * 60_000;
        let right = post(&f, "/api/unlock", &cookie, r#"{"pin":"471100"}"#);
        assert_eq!(said(&right), (Status::Ok, json!({ "send": "open", "until": until })));
        assert_eq!(me(&f), json!({ "send": "open", "until": until }));
        // Text that isn't one plain line of a prompt.
        for (text, why) in [(" \n ", "empty"), ("!dir", "command"), ("/clear", "command")] {
            assert_eq!(said(&send(text)), (Status::BadRequest, json!({ "error": why })), "{text}");
        }
        assert_eq!(said(&send(&"a".repeat(1001))), (Status::BadRequest, json!({ "error": "long" })));
        for bad in ["", "{}", r#"{"text":5}"#, "text"] {
            assert_eq!(post(&f, "/api/live/s-1/send", &cookie, bad).status, Status::BadRequest, "{bad}");
        }
        // Sessions that can't take it: the next text may go at once.
        for (session, status, why) in [
            ("s-busy", Status::Conflict, "busy"),
            ("s-code", Status::Conflict, "elsewhere"),
            ("s-wsl-code", Status::Conflict, "unreachable"),
            ("s-9", Status::NotFound, "gone"),
        ] {
            let r = post(&f, &format!("/api/live/{session}/send"), &cookie, r#"{"text":"hi"}"#);
            assert_eq!(said(&r), (status, json!({ "error": why })), "{session}");
        }
        // Got as far as the terminal, not sent: the gap to the next counts from each.
        for (session, status, why) in [
            ("s-in-use", Status::Conflict, "in_use"),
            ("s-draft", Status::Conflict, "draft"),
            ("s-unseen", Status::Conflict, "unseen"),
            ("s-unsent", Status::Conflict, "unsent"),
            ("s-failed", Status::Unavailable, "failed"),
        ] {
            let r = post(&f, &format!("/api/live/{session}/send"), &cookie, r#"{"text":"hi"}"#);
            assert_eq!(said(&r), (status, json!({ "error": why })), "{session}");
            let again = post(&f, &format!("/api/live/{session}/send"), &cookie, r#"{"text":"hi"}"#);
            assert_eq!(said(&again), (Status::TooManyRequests, json!({ "error": "soon" })), "{session}");
            f.now.set(f.now.get() + 5_000);
        }
        assert_eq!(f.pairing.lock().unwrap().devices()[0].last_sent, 0, "none sent yet");
        assert_eq!(post(&f, "/api/live/a b/send", &cookie, r#"{"text":"hi"}"#).status, Status::NotFound);
        assert_eq!(post(&f, "/api/live/s-1", &cookie, r#"{"text":"hi"}"#).status, Status::MethodNotAllowed);
        assert_eq!(post(&f, "/somewhere", &cookie, "{}").status, Status::MethodNotAllowed);
        // Sent: its lines, with the device's name; then not again for a moment.
        assert_eq!(said(&send("Run the\ntests ")), (Status::Ok, json!({ "sent": true })));
        assert_eq!(super::testing::SENT.with(|s| s.borrow().clone()), ["Pixel: Run the\ntests"]);
        // Stopping a turn: no gap after a text (a turn may need stopping at once), only between stops.
        let stop = |session: &str| post(&f, &format!("/api/live/{session}/stop"), &cookie, "{}");
        assert_eq!(said(&stop("s-1")), (Status::Ok, json!({ "stopped": true })));
        assert_eq!(said(&stop("s-1")).0, Status::TooManyRequests);
        f.now.set(f.now.get() + 1_000);
        assert_eq!(said(&stop("s-idle")), (Status::Conflict, json!({ "error": "idle" })));
        assert_eq!(post(&f, "/api/live/s-1/stop", &cookie, "").status, Status::BadRequest);
        assert_eq!(post(&f, "/api/live/a b/stop", &cookie, "{}").status, Status::NotFound);
        f.now.set(f.now.get() - 1_000);
        assert_eq!(f.pairing.lock().unwrap().devices()[0].last_sent, f.now.get());
        let soon = send("again");
        assert_eq!(said(&soon), (Status::TooManyRequests, json!({ "error": "soon" })));
        assert!(soon.headers.iter().any(|(n, v)| *n == "Retry-After" && v == "5"));
        // Wrong PINs in a row: the right is gone.
        for left in (1..5).rev() {
            let r = post(&f, "/api/unlock", &cookie, r#"{"pin":"9999"}"#);
            assert_eq!(said(&r), (Status::Forbidden, json!({ "error": "pin", "left": left })));
        }
        let last = post(&f, "/api/unlock", &cookie, r#"{"pin":"9999"}"#);
        assert_eq!(said(&last), (Status::Forbidden, json!({ "error": "taken" })));
        assert_eq!(me(&f), json!({ "send": "no" }));
        assert!(!f.pairing.lock().unwrap().devices()[0].may_send);
        // Switched off: every right goes.
        assert!(f.pairing.lock().unwrap().allow_send(&id, true));
        f.pairing.lock().unwrap().configure_sending(None);
        assert!(!f.pairing.lock().unwrap().devices()[0].may_send);
        assert!(!f.pairing.lock().unwrap().allow_send(&id, true), "not while off");
        assert_eq!(me(&f), json!({ "send": "off" }));
    }

    #[test]
    fn serves_the_page_to_anyone() {
        let f = Fixture::new();
        let page = f.get("/", &[("sec-fetch-site", "none")]);
        assert_eq!(
            (page.status, page.content_type, page.body.as_slice()),
            (Status::Ok, "text/html; charset=utf-8", &b"<!doctype html>page"[..])
        );
        assert!(!page.no_store);
        assert_eq!(f.get("/app.css", &[("sec-fetch-site", "same-origin")]).body, b"body{}");
        assert_eq!(f.get("/missing.js", &[]).status, Status::NotFound);
        assert_eq!(f.get("/", &[("sec-fetch-site", "cross-site")]).status, Status::Forbidden);
        let cert = f.get(CERTIFICATE_PATH, &[]);
        assert_eq!(
            (cert.status, cert.content_type, cert.body.as_slice()),
            (Status::Ok, "application/x-x509-ca-cert", &b"\x30\x00"[..])
        );
        assert!(cert.headers.iter().any(|(n, v)| *n == "Content-Disposition" && v.contains("trayward.crt")));
    }

    #[test]
    fn the_api_needs_a_paired_device() {
        let f = Fixture::new();
        for path in ["/api/status", "/api/events", "/api/live/s-1", "/api/live/s-1/events", "/api", "/api/nothing"] {
            assert_eq!(f.get(path, &[]).status, Status::Unauthorized, "{path}");
        }
        // A key no device has: refused, and the browser told to forget it; none sent: nothing to forget.
        let bad = f.get("/api/status", &[("cookie", &format!("{COOKIE}=bad"))]);
        let forget = ("Set-Cookie", pairing::CLEAR_COOKIE.to_string());
        assert_eq!((bad.status, bad.headers.contains(&forget)), (Status::Unauthorized, true));
        assert!(
            pairing::CLEAR_COOKIE.starts_with(&format!("{COOKIE}=;")) && pairing::CLEAR_COOKIE.contains("Max-Age=0")
        );
        assert!(f.get("/api/status", &[]).headers.is_empty());
        let cookie = f.paired();
        let with = [("cookie", cookie.as_str()), ("sec-fetch-site", "same-origin")];
        let status = f.get("/api/status", &with);
        assert_eq!(
            (status.status, status.body.as_slice(), status.no_store),
            (Status::Ok, &br#"{"limits":[]}"#[..], true)
        );
        assert_eq!(f.get("/api/live/s-1", &with).body, br#"{"entries":[]}"#);
        for missing in [
            "/api/live/s-2",
            "/api/live/s-2/events",
            "/api/live/",
            "/api/live/a b",
            "/api/live/s-1/x",
            "/api/nothing",
            "/api",
        ] {
            assert_eq!(f.get(missing, &with).status, Status::NotFound, "{missing}");
        }
        let long = format!("/api/live/{}", "a".repeat(65));
        assert_eq!(f.get(&long, &with).status, Status::NotFound);
        assert!(matches!(f.route(Method::Get, "/api/events", &with, b""), Route::Stream(Topic::Status, _)));
        assert!(
            matches!(f.route(Method::Get, "/api/live/s-1/events", &with, b""), Route::Stream(Topic::Live(id), _) if id == "s-1")
        );
        // Opened directly (not by the page): refused even with the key.
        assert_eq!(
            f.get("/api/status", &[("cookie", cookie.as_str()), ("sec-fetch-site", "none")]).status,
            Status::Forbidden
        );
        // Another host name: refused before anything else.
        let wrong_host = Request {
            method: Method::Get,
            path: "/api/status".into(),
            query: String::new(),
            headers: vec![("host".into(), "evil:47832".into()), ("cookie".into(), cookie.clone())],
            body: vec![],
        };
        let cx = Context {
            origins: &f.origins,
            pairing: &f.pairing,
            site: &TestSite,
            certificate: &[],
            from: "192.168.1.30".parse().unwrap(),
            now: NOW,
        };
        assert!(matches!(route(&wrong_host, &cx), Route::Respond(r) if r.status == Status::Misdirected));
    }

    #[test]
    fn pairing_takes_the_code_once() {
        let f = Fixture::new();
        let code = f.pairing.lock().unwrap().start(NOW).unwrap();
        let body = format!(r#"{{"code":"{}","name":"Pixel"}}"#, code.expose());
        // Not JSON, or not said to be: refused, the code stays.
        let plain = [("origin", "https://desk-pc:47832"), ("content-type", "text/plain")];
        assert!(
            matches!(f.route(Method::Post, "/pair", &plain, body.as_bytes()), Route::Respond(r) if r.status == Status::BadRequest)
        );
        let no_type = [("origin", "https://desk-pc:47832")];
        assert!(
            matches!(f.route(Method::Post, "/pair", &no_type, body.as_bytes()), Route::Respond(r) if r.status == Status::BadRequest)
        );
        assert_eq!(f.pair("{").status, Status::BadRequest);
        assert_eq!(f.pair(r#"{"name":"x"}"#).status, Status::BadRequest);
        assert_eq!(f.pair(r#"{"code":"x","ticket":"y"}"#).status, Status::BadRequest);
        // From another site: refused.
        let elsewhere = [("origin", "https://evil.example"), ("content-type", "application/json")];
        assert!(
            matches!(f.route(Method::Post, "/pair", &elsewhere, body.as_bytes()), Route::Respond(r) if r.status == Status::Forbidden)
        );
        let ok = f.allowed(code.expose());
        assert_eq!(ok.status, Status::Ok);
        let answer: serde_json::Value = serde_json::from_slice(&ok.body).unwrap();
        assert_eq!(answer["name"], "Pixel");
        let cookie = &ok.headers.iter().find(|(n, _)| *n == "Set-Cookie").unwrap().1;
        assert!(
            cookie.starts_with("__Host-trayward=") && cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict")
        );
        // Used up.
        assert_eq!(f.pair(&body).status, Status::Forbidden);
        // Denied on the PC: the ticket gets nothing.
        let code = f.pairing.lock().unwrap().start(NOW).unwrap();
        let asked = f.pair(&format!(r#"{{"code":"{}","name":"Other"}}"#, code.expose()));
        let answer: serde_json::Value = serde_json::from_slice(&asked.body).unwrap();
        assert!(f.pairing.lock().unwrap().answer(false, NOW));
        let ticket = format!(r#"{{"ticket":"{}"}}"#, answer["ticket"].as_str().unwrap());
        assert_eq!(f.pair(&ticket).status, Status::Forbidden);
        // Only /pair takes a POST without a key.
        let headers = [("origin", "https://desk-pc:47832"), ("content-type", "application/json")];
        assert!(
            matches!(f.route(Method::Post, "/api/status", &headers, b"{}"), Route::Respond(r) if r.status == Status::Unauthorized)
        );
        assert!(
            matches!(f.route(Method::Post, "/", &headers, b"{}"), Route::Respond(r) if r.status == Status::MethodNotAllowed)
        );
        // Too many wrong codes: locked out, with when to come back.
        for _ in 0..5 {
            f.pair(r#"{"code":"wrong"}"#);
        }
        let locked = f.pair(&body);
        assert_eq!(locked.status, Status::TooManyRequests);
        assert!(locked.headers.iter().any(|(n, v)| *n == "Retry-After" && v == "600"));
        let locked = f.get("/api/status", &[("cookie", &format!("{COOKIE}=x"))]);
        assert_eq!(locked.status, Status::TooManyRequests);
        assert!(locked.headers.iter().any(|(n, v)| *n == "Set-Cookie" && v == pairing::CLEAR_COOKIE));
        assert_eq!(refusal(Refused::Failed).status, Status::Unavailable);
        assert_eq!(refusal(Refused::Wrong).status, Status::Unauthorized);
    }

    #[test]
    fn session_ids_have_one_shape() {
        assert!(
            session_id_ok("0b5c3f6e-1234-4abc-9def-0123456789ab")
                && session_id_ok("a_b")
                && session_id_ok("codex:0199a1b2-c3d4")
                && session_id_ok(&"a".repeat(64))
        );
        for bad in
            ["", "a/b", "a.b", "..", "a%2e", "ä", &"a".repeat(65), "codex:", "codex:codex:a", "copilot:a", "codex:../a"]
        {
            assert!(!session_id_ok(bad), "{bad}");
        }
    }

    /// Answering dialogs: on only with its own switch, for a device with the right to send and
    /// the PIN; the phone gets the options it may pick, and its answer goes only to that dialog.
    #[test]
    fn answers_dialogs_only_as_allowed() {
        use crate::web::send::Pin;
        use serde_json::json;
        let f = Fixture::new();
        let cookie = f.paired();
        let id = f.pairing.lock().unwrap().devices()[0].id.clone();
        let get = |path: &str| f.get(path, &[("cookie", cookie.as_str()), ("sec-fetch-site", "same-origin")]);
        let key = super::testing::dialog().key().unwrap();
        let answer = |session: &str, number: u32, label: &str, key: &str| {
            let body = json!({ "number": number, "label": label, "key": key }).to_string();
            post(&f, &format!("/api/live/{session}/answer"), &cookie, &body)
        };
        // Sending off: no right, whatever the switch says.
        super::testing::ANSWERING.with(|a| a.set(true));
        assert_eq!(said(&get("/api/live/s-ask/choices")), (Status::Forbidden, json!({ "error": "off" })));
        f.pairing.lock().unwrap().configure_sending(Some(Pin::new("471100").unwrap()));
        assert!(f.pairing.lock().unwrap().allow_send(&id, true));
        assert_eq!(said(&get("/api/me")), (Status::Ok, json!({ "send": "pin", "answer": true })));
        assert_eq!(said(&answer("s-ask", 1, "Yes", &key)), (Status::Forbidden, json!({ "error": "pin" })));
        let right = post(&f, "/api/unlock", &cookie, r#"{"pin":"471100"}"#);
        assert_eq!(right.status, Status::Ok);
        // The dialog, with only the options a phone may pick.
        let (status, shown) = said(&get("/api/live/s-ask/choices"));
        assert_eq!(status, Status::Ok);
        assert_eq!(shown["kind"], "permission");
        assert_eq!(shown["text"], json!(["Bash command", "rm -f probe.txt"]));
        assert_eq!(shown["options"], json!([{ "number": 1, "label": "Yes" }, { "number": 3, "label": "No" }]));
        assert_eq!(shown["key"], key.as_str());
        // Not again at once: each read starts a process on the PC.
        let soon = get("/api/live/s-1/choices");
        assert_eq!(said(&soon), (Status::TooManyRequests, json!({ "error": "soon" })));
        assert!(soon.headers.iter().any(|(n, v)| *n == "Retry-After" && v == "1"));
        f.now.set(f.now.get() + 1_000);
        assert_eq!(said(&get("/api/live/s-1/choices")), (Status::Conflict, json!({ "error": "none" })));
        f.now.set(f.now.get() + 1_000);
        assert_eq!(get("/api/live/a b/choices").status, Status::NotFound);
        // Answers: in shape, to that dialog.
        assert_eq!(said(&answer("s-ask", 1, "Yes", &key)), (Status::Ok, json!({ "answered": true })));
        // Not again at once: each answer starts a process and shows a notification on the PC.
        let soon = answer("s-ask", 1, "Yes", &key);
        assert_eq!(said(&soon), (Status::TooManyRequests, json!({ "error": "soon" })));
        f.now.set(f.now.get() + 1_000);
        assert_eq!(
            said(&answer("s-ask", 1, "Yes", &"0".repeat(64))),
            (Status::Conflict, json!({ "error": "changed" }))
        );
        f.now.set(f.now.get() + 1_000);
        assert_eq!(said(&answer("s-1", 1, "Yes", &key)), (Status::Conflict, json!({ "error": "none" })));
        for (number, label, k) in
            [(11, "Yes", key.as_str()), (10, "Yes", key.as_str()), (1, "", key.as_str()), (1, "Yes", "abc")]
        {
            assert_eq!(answer("s-ask", number, label, k).status, Status::BadRequest, "{number} {label} {k}");
        }
        assert_eq!(post(&f, "/api/live/s-ask/answer", &cookie, "{}").status, Status::BadRequest);
        assert_eq!(post(&f, "/api/live/a b/answer", &cookie, "{}").status, Status::NotFound);
        // A field's text: one line, as a text sent is.
        let typed = |text: &str| {
            let body = json!({ "number": 1, "label": "Yes", "key": key, "text": text }).to_string();
            post(&f, "/api/live/s-ask/answer", &cookie, &body)
        };
        for (text, why) in [("one\ntwo", "long"), ("/clear", "command"), ("  ", "empty")] {
            assert_eq!(said(&typed(text)), (Status::BadRequest, json!({ "error": why })), "{text}");
        }
        f.now.set(f.now.get() + 1_000);
        assert_eq!(said(&typed("my own")), (Status::Ok, json!({ "answered": true })));
        f.now.set(f.now.get() + 1_000);
        // Answering off: the right to send stays, answers don't go.
        super::testing::ANSWERING.with(|a| a.set(false));
        assert_eq!(said(&get("/api/me")).1["answer"], json!(null));
        assert_eq!(said(&get("/api/live/s-ask/choices")), (Status::Forbidden, json!({ "error": "answer_off" })));
        assert_eq!(said(&answer("s-ask", 1, "Yes", &key)), (Status::Forbidden, json!({ "error": "answer_off" })));
    }

    /// An option is offered only with a label the phone can send back: what it's offered, it
    /// can answer.
    #[test]
    fn offers_only_options_it_takes_back() {
        use crate::web::screen::DialogKind;
        let choice = |number: u32, label: String| Choice::new(number, &label);
        // Each invisible character as 8: `⟨U+202E⟩`.
        let marks = |n: usize| crate::web::screen::marked(&"\u{202E}".repeat(n));
        let dialog = Dialog {
            kind: DialogKind::Question,
            tabs: Vec::new(),
            text: vec!["Which?".into()],
            options: vec![
                choice(1, "a".repeat(LABEL_MAX)),
                choice(2, "b".repeat(LABEL_MAX + 1)),
                choice(3, marks(LABEL_MAX / 8)),
                choice(4, marks(LABEL_MAX / 8 + 1)),
            ],
        };
        let numbers: Vec<u32> = offered(&dialog).iter().map(|c| c.number).collect();
        assert_eq!(numbers, [1, 3]);
        let key = "0".repeat(64);
        for c in offered(&dialog) {
            assert!(
                Answer { number: c.number, label: c.label.clone(), key: key.clone(), text: None, tab: None }.ok(),
                "{}",
                c.number
            );
        }
        assert!(!Answer { number: 2, label: "b".repeat(LABEL_MAX + 1), key, text: None, tab: None }.ok());
    }
}
