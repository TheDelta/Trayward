//! Entry points for the fuzzer (`fuzz/`, cargo-fuzz): each takes raw bytes, as a file or
//! the network would hand them over, and runs the parser that reads them. They return
//! nothing: what counts is that no input panics (AGENTS.md: parse defensively, never
//! fail or panic on what isn't understood). Behind the `fuzzing` feature, never in a
//! build of the app.

use serde_json::Value;

/// The bytes as text, the way the readers get it: invalid UTF-8 replaced.
fn text(data: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(data)
}

/// Claude Code's transcript lines: the session tracker's parser, the statistics (also
/// as Copilot's events), the live view's feed and what a session loads before its first reply; a subagent's
/// `meta.json` and gh's answer for Copilot's limit. Cut into lines as the reader cuts a
/// growing file (`jsonl`): in parts of a size the first byte says, so lines and
/// characters are cut where a read ends.
pub fn transcript(data: &[u8]) {
    let mut parser = crate::transcripts::Parser::default();
    let mut stats = crate::stats::Stats::default();
    let mut copilot = crate::stats::Stats::default();
    let mut setup = crate::setup::Setup::default();
    let mut feed = crate::live::Feed::default();
    let mut i = 0;
    let mut each = |line: &str| {
        parser.line(line);
        feed.line(line);
        stats.line(line);
        copilot.copilot_line(line);
        setup.line(line, i < 8);
        i += 1;
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            let _ = crate::transcripts::user_prompt(&v);
            let _ = crate::copilot::quota(&v, 0);
        }
        let _ = crate::stats::agent_meta(line);
    };
    let part = usize::from(data.first().copied().unwrap_or(0)).max(1);
    let mut carry = Vec::new();
    for chunk in data.chunks(part) {
        crate::jsonl::whole_lines(&mut carry, chunk, &mut each);
    }
    let _ = (parser.stats(), stats.turns(), copilot.turns());
    let _ = (stats.summary(i64::MIN, i64::MAX), copilot.summary(i64::MIN, i64::MAX));
    let entries = feed.snapshot(crate::live::Found::Read).entries;
    let _ = crate::live::waiting_call(&entries).map(crate::live::Entry::full_text);
    // The live view shows prompts and replies as Markdown.
    for e in &entries {
        if let crate::live::What::Prompt(text) | crate::live::What::Reply(text) = &e.what {
            let _ = crate::rich::parse(text).plain();
        }
    }
}

/// A session list file (`~/.claude/sessions/*.json`), and a hook's input; VS Code's files as
/// the core reads them: its settings (`window.title`), a window's folder as a `file://` URI,
/// the title it makes, the sessions archived in its database.
pub fn session(data: &[u8]) {
    let words = text(data);
    let _ = crate::vscode::setting_string(&words, "window.title");
    let _ = crate::vscode::file_uri_path(&words);
    let _ = crate::vscode::title_prefix(&words, "my-app");
    let _ = crate::vscode_state::archived_in(data);
    let Ok(v) = serde_json::from_slice::<Value>(data) else { return };
    let _ = crate::registry::parse(&v, None);
    let _ = crate::registry::parse(&v, Some("Ubuntu"));
    let _ = crate::hook::HookMessage::from_input(&v, crate::hook::Origin::default(), 0);
    let _ = crate::tracking::state(&v, "trayward.exe");
}

/// The usage endpoint's and the profile's answers, and Claude Code's saved login; on
/// Linux also a server's whole answer as it comes over the connection (`os::http`),
/// read as if more may come, the server closed, or the limit was reached.
pub fn usage(data: &[u8]) {
    let _ = crate::usage::parse_usage(data);
    let _ = crate::usage::parse_plan(data);
    let _ = crate::usage::access_token(&text(data), 0);
    #[cfg(target_os = "linux")]
    for end in [crate::os::http::End::Open, crate::os::http::End::Closed, crate::os::http::End::Full] {
        let _ = crate::os::http::parse(data, end);
    }
}

/// An extension's JSON file.
pub fn extension(data: &[u8]) {
    let _ = crate::extensions::parse(&text(data), 0);
}

/// Codex's and Copilot's session files, line by line (Codex's from the bytes, as a read
/// of its head or tail cuts them); Copilot's `workspace.yaml`; and what `wsl --list` and
/// a Linux process's `stat` say; and an agent's reply made Markdown for Gotify, and read
/// as Markdown for the live view.
pub fn agent_lines(data: &[u8]) {
    let text = text(data);
    let mut codex = crate::codex::Parsed::default();
    let mut copilot = crate::copilot::Parsed::default();
    for skip_first in [false, true] {
        for (i, line) in crate::codex::complete_lines(data, skip_first).enumerate() {
            crate::codex::parse_line(&mut codex, line, i == 0);
        }
    }
    for line in text.lines() {
        crate::copilot::parse_line(&mut copilot, line);
    }
    let _ = crate::copilot::yaml_value(&text, "summary");
    let _ = crate::registry::parse_wsl_list(data);
    let _ = crate::os::proc_stat::parse(&text);
    // What an agent wrote, as a reply that goes to Gotify as Markdown (cut to a room the first byte says).
    let room = usize::from(data.first().copied().unwrap_or(0)) * 4;
    // Whatever the reply, what goes out loads nothing: no image, no HTML.
    let safe = crate::markdown::tail(&text, room);
    assert!(!crate::markdown::loads(&safe), "{safe:?} loads something");
    let _ = crate::markdown::cut(&text, room);
    let _ = crate::push::tail(&text, room, char::len_utf8);
    let _ = crate::markdown::escape_line(&text);
    let _ = crate::push::text(crate::push::Service::Gotify, &text, Some(&text));
    let doc = crate::rich::parse(&text);
    let _ = (doc.plain(), doc.links());
}

/// The state file (`state.json`), damaged or not.
pub fn state(data: &[u8]) {
    let _ = crate::store::parse(data);
}

/// What the user types or pastes: broker and push addresses, the mailbox's folder (a path or a
/// file manager's `file://` address); versions and times read from GitHub and the agents'
/// files; and on Linux the kernel's list of IPv6 addresses with their flags.
pub fn addresses(data: &[u8]) {
    let text = text(data);
    #[cfg(target_os = "linux")]
    {
        let _ = crate::os::net::parse_if_inet6(&text);
        let _ = crate::os::proxy::parse(&text);
        let _ = crate::os::proxy::status_of(&text);
        let (host, list) = text.split_once('\n').unwrap_or((&text, &text));
        let _ = crate::os::proxy::bypassed(host, list);
    }
    let _ = crate::mailbox::pasted(&text);
    let _ = crate::mqtt::parse(&text);
    let _ = crate::push::Config::from_address(&text);
    let _ = crate::push::Config::load(&text);
    let _ = crate::update::version(&text);
    let _ = crate::timefmt::parse_rfc3339(&text);
    let _ = crate::sessions::ListedState::parse(&text);
}

/// A site with nothing on it, for [`web`].
struct NoSite;

impl crate::web::router::Site for NoSite {
    fn asset(&self, _path: &str) -> Option<crate::web::router::Asset> {
        None
    }

    fn status(&self) -> Vec<u8> {
        Vec::new()
    }

    fn live(&self, _id: &str) -> Option<Vec<u8>> {
        None
    }
}

/// What anyone on the network can send the web companion: requests, read in parts of a
/// size the first byte says (0: all at once; the requests are what follows it), as a
/// connection reads them, and routed (the checks, the cookie, a pairing request's JSON);
/// a certificate and its names as read back; and a terminal's screen, read for its input line and its dialog.
pub fn web(data: &[u8]) {
    use crate::web::{checks::Origins, http, pairing, router};
    let _ = pairing::from_base64url(&text(data));
    let _ = crate::web::send::clean(&text(data));
    let _ = crate::web::send::Pin::from_text(&text(data));
    // What a terminal shows (an agent's output, so anything), as the screen's rows.
    let rows: Vec<String> = text(data).lines().map(String::from).collect();
    let _ = crate::web::screen::input_line(&rows);
    let _ = crate::web::screen::shows(&rows, &text(data));
    if let Some(dialog) = crate::web::screen::dialog(&rows) {
        let _ = (dialog.answers(), dialog.key());
    }
    let _ = crate::web::cert::read_alt_names(data);
    let _ = crate::web::cert::parse(data);
    let Some((&size, requests)) = data.split_first() else { return };
    let origins = Origins::new(&["pc".into()], &[std::net::IpAddr::from([192, 168, 1, 2])], 47832);
    let pairing = std::sync::Mutex::new(pairing::Pairing::new(Box::new(pairing::Memory::default())));
    if let Ok(mut p) = pairing.lock() {
        let _ = p.start(0);
    }
    let cx = router::Context {
        origins: &origins,
        pairing: &pairing,
        site: &NoSite,
        certificate: &[],
        from: std::net::IpAddr::from([192, 168, 1, 3]),
        now: 0,
    };
    let part = if size == 0 { requests.len().max(1) } else { usize::from(size) };
    let mut buf = Vec::new();
    for chunk in requests.chunks(part) {
        buf.extend_from_slice(chunk);
        loop {
            match http::parse(&buf) {
                http::Parsed::Done(request, used) => {
                    let _ = router::route(&request, &cx);
                    buf.drain(..used.min(buf.len()));
                }
                http::Parsed::Bad(_) => return,
                http::Parsed::Incomplete => break,
            }
        }
    }
}

/// What a session's terminal and its program say on Linux, before any key goes: a process's
/// environment (any program writes its own), kitty's and WezTerm's lists of their windows and
/// panes (JSON), which screen it is and which window, what a read of a pane wrote, and a
/// process's `stat` with its terminal.
pub fn terminal(data: &[u8]) {
    use crate::terminal::reach::{Env, Process, named};
    use crate::terminal::{gnu_screen, kitty, pane, wezterm};
    let _ = named(&Env::parse(data));
    let said = text(data);
    let up = [crate::os::Ancestor { pid: 9, name: "bash".into(), tty: Some("/dev/pts/3".into()) }];
    let on = Process { pid: 250, tty: "/dev/pts/3", up: &up };
    let _ = kitty::holds(&said, "2", &on);
    let _ = wezterm::holds(&said, "4", on.tty);
    let _ = gnu_screen::holds(&said, on.tty, &up);
    let _ = (gnu_screen::major(&said), gnu_screen::window(&said));
    let _ = pane::read_of(&said).map(|(_, rows)| pane::pane_rows(rows));
    let _ = crate::os::proc_stat::parse(&said).map(|stat| stat.pty());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every entry point takes a few odd inputs, the way the fuzzer starts.
    #[test]
    fn takes_anything() {
        let inputs: [&[u8]; 12] = [
            b"",
            b"\xff\xfe not text",
            b"{\"type\":\"assistant\",\"timestamp\":\"2026-11-22T10:00:00Z\",\"message\":{\"id\":\"m\",\"usage\":{}}}",
            b"{\"sessionId\":\"0b5c\",\"pid\":-1,\"cwd\":7}\n{\"hook_event_name\":\"Stop\"}",
            b"mqtts://user:pa%ss@[::1]:99999999",
            b"{\"version\":1,\"rows\":[{\"type\":\"progress\",\"value\":-1e999}]}",
            b"\x10GET /api/status HTTP/1.1\r\nHost: pc:47832\r\nCookie: __Host-trayward=AAAA\r\n\r\nGET / HTTP/1.1\r\n\r\n",
            b"\x00POST /pair HTTP/1.1\r\nHost: pc:47832\r\nOrigin: https://pc:47832\r\nContent-Type: application/json\r\nContent-Length: 12\r\n\r\n{\"code\":\"x\"}",
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{}",
            b"STY=12.a/b\0WINDOW=\xff\0KITTY_WINDOW_ID=2\0KITTY_LISTEN_ON=unix:@\0WEZTERM_PANE=-1\0=\0",
            b"[{\"tabs\":[{\"windows\":[{\"id\":2,\"pid\":9,\"foreground_processes\":[{\"pid\":-250},7]}]},3],\"pane_id\":4,\"tty_name\":9}]",
            b"4242 (a) b) S 1 2 3 -34819 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22",
        ];
        for data in inputs {
            transcript(data);
            session(data);
            usage(data);
            extension(data);
            agent_lines(data);
            state(data);
            addresses(data);
            web(data);
            terminal(data);
        }
    }
}
