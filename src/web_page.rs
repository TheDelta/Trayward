//! The web companion's page on the app's side: its files (`assets/web/`, built into the
//! exe), its texts in the app's language, and what it shows, made from what the flyout
//! shows. The JSON and the page as the server serves it are the core's
//! (`trayward_core::web::data`, `web::page`); `app/web.rs` hands them over.
//!
//! The page's rules (docs/how-it-works.md, "The page"): no third-party code and nothing
//! from elsewhere, no inline script or style (the CSP allows none), every node built with
//! `createElement` and `textContent`, never HTML from data.

use crate::flyout;
use crate::i18n::{f, t};
use crate::sessions::Status as State;
use crate::usage::Usage;
use crate::web::data::{LimitRow, Limits, Provider, Session};
use crate::web::page::File;
use serde_json::{Map, Value, json};

/// The page's files.
pub const FILES: &[File] = &[
    File { path: "/", content_type: "text/html; charset=utf-8", body: include_bytes!("../assets/web/index.html") },
    File {
        path: "/app.js",
        content_type: "text/javascript; charset=utf-8",
        body: include_bytes!("../assets/web/app.js"),
    },
    File {
        path: "/page.js",
        content_type: "text/javascript; charset=utf-8",
        body: include_bytes!("../assets/web/page.js"),
    },
    File { path: "/app.css", content_type: "text/css; charset=utf-8", body: include_bytes!("../assets/web/app.css") },
    File { path: "/icon.svg", content_type: "image/svg+xml", body: include_bytes!("../assets/web/icon.svg") },
    // Installable as an app: its manifest, service worker and icons.
    File {
        path: "/manifest.webmanifest",
        content_type: "application/manifest+json",
        body: include_bytes!("../assets/web/manifest.webmanifest"),
    },
    File {
        path: "/sw.js",
        content_type: "text/javascript; charset=utf-8",
        body: include_bytes!("../assets/web/sw.js"),
    },
    File { path: "/icon-192.png", content_type: "image/png", body: include_bytes!("../assets/web/icon-192.png") },
    File { path: "/icon-512.png", content_type: "image/png", body: include_bytes!("../assets/web/icon-512.png") },
    File {
        path: "/icon-maskable-512.png",
        content_type: "image/png",
        body: include_bytes!("../assets/web/icon-maskable-512.png"),
    },
    File {
        path: "/apple-touch-icon.png",
        content_type: "image/png",
        body: include_bytes!("../assets/web/apple-touch-icon.png"),
    },
];

/// The page's texts in the app's language, by the key the page uses:
/// `{"lang": "en", "text": {…}}`.
pub fn texts() -> Value {
    let lang = match trayward_core::i18n::lang() {
        trayward_core::i18n::Lang::De => "de",
        trayward_core::i18n::Lang::En => "en",
    };
    let pairs: [(&str, &str); 127] = [
        // The banner, the status.
        (
            "experimental",
            t(
                "Experimental: an early version that may have security flaws or other bugs. Use it only on a network you trust and that's secured. It shows what Trayward shows on your PC, and changes nothing there unless you let this phone send text or answer.",
            ),
        ),
        ("dismiss", t("Dismiss")),
        ("limits", t("Limits")),
        ("sessions", t("Sessions")),
        ("no_sessions", t("No sessions right now")),
        ("hidden", t("{0} hidden in the flyout")),
        ("updated", t("Updated {0}")),
        ("resets_in", t("Resets in {0} · {1}")),
        ("reset_nothing", t("Reset, nothing used since")),
        ("starts_next", t("Starts with your next use · a day's share of the week")),
        ("no_reset", t("No reset scheduled")),
        ("no_data", t("No data yet")),
        ("used", t("{0}% used")),
        ("working", t("Working · {0}")),
        ("needs_you", t("Needs you · {0}")),
        ("done", t("Done · {0}")),
        ("state_working", t("Working")),
        ("state_needs_you", t("Needs you")),
        ("state_done", t("Done")),
        ("state_idle", t("Idle")),
        ("now", t("now")),
        ("agents", t("{0} agents")),
        ("agent", t("1 agent")),
        ("waiting", t("Waiting for you")),
        ("live_of", t("Live view of {0}")),
        ("back", t("Back")),
        // The connection.
        ("connecting", t("Connecting…")),
        ("connected", t("Connected")),
        ("offline", t("Offline: trying again in {0}")),
        ("stuck", t("Stuck? Load it again")),
        ("retry", t("Try again")),
        ("not_paired", t("This phone isn't paired")),
        (
            "not_paired_text",
            t(
                "It was never paired, or it was removed. On your PC: Settings → Web companion → Pair a phone, then scan the QR code.",
            ),
        ),
        ("locked", t("Too many tries from this network. Try again in {0}.")),
        // Pairing.
        ("pair_title", t("Pair this phone")),
        (
            "pair_check",
            t(
                "Did the browser warn before this page? Then first install Trayward's certificate (below) and open this address again: without a warning.",
            ),
        ),
        ("pair_allow", t("Now allow this phone on your PC, if the pairing window there shows this number too:")),
        (
            "pair_denied",
            t(
                "Not paired: it wasn't allowed on your PC, or it took too long. On your PC, make a new code (New code) and scan it again.",
            ),
        ),
        ("pair_name", t("This phone's name")),
        ("pair", t("Pair")),
        ("pairing", t("Pairing…")),
        (
            "pair_wrong",
            t("The code is wrong, used or expired. On your PC, make a new one (New code) and scan it again."),
        ),
        ("pair_bad", t("That isn't a pairing code. Scan the QR code again.")),
        ("pair_failed", t("Trayward couldn't pair this phone. Try again.")),
        ("unreachable", t("Can't reach your PC. Is Trayward running, and this phone on the same network?")),
        ("cert_link", t("Install Trayward's certificate")),
        ("cert_why", t("Once per phone: then the browser trusts this page without a warning.")),
        (
            "cert_android",
            t(
                "Android: download it, then Settings → Security → Encryption & credentials → Install a certificate → CA certificate, and pick it.",
            ),
        ),
        (
            "cert_ios",
            t(
                "iPhone and iPad: download it and allow it, then Settings → Profile downloaded → Install, and Settings → General → About → Certificate Trust Settings → switch it on.",
            ),
        ),
        ("cert_compare", t("While installing, compare its SHA-256 fingerprint with the CA fingerprint on your PC.")),
        ("android_phone", t("Android phone")),
        ("android_tablet", t("Android tablet")),
        ("iphone", t("iPhone")),
        ("ipad", t("iPad")),
        ("phone", t("Phone")),
        // The live view.
        ("you", t("You")),
        ("claude", t("Claude")),
        ("tool_call", t("Tool call")),
        ("failed", t("Failed")),
        ("call_done", t("Done")),
        ("show_it_all", t("Show it all")),
        ("show_less", t("Show less")),
        ("running", t("Running…")),
        ("view_label", t("What the view shows")),
        ("view_chat", t("Chat")),
        ("view_all", t("Everything")),
        ("calls", t("{0} tool calls")),
        ("call_one", t("1 tool call")),
        ("calls_failed", t("{0} failed")),
        ("working_now", t("Working…")),
        ("earlier", t("Earlier entries are left out.")),
        ("looking", t("Reading the transcript…")),
        ("missing", t("No transcript yet: it starts with the session's first prompt.")),
        ("nothing", t("Nothing written yet.")),
        ("new_below", t("New below")),
        ("to_top", t("To the top")),
        ("fold", t("Collapse")),
        ("unfold", t("Expand")),
        ("to_end", t("To the end")),
        ("ended", t("This session isn't listed any more.")),
        ("code", t("Code")),
        ("link", t("Link: {0}")),
        // Sending text from the phone.
        ("send_label", t("Text for the session")),
        ("send", t("Send")),
        ("pin", t("PIN")),
        ("unlock", t("Unlock")),
        (
            "send_no",
            t("To send text from here, allow this phone on your PC: Settings → Web companion → Paired devices."),
        ),
        (
            "send_how",
            t(
                "Typed into the session on the PC, then Enter. Nothing is typed while someone is using the PC or the session's input line already holds text.",
            ),
        ),
        ("send_typing", t("Typing on the PC…")),
        ("send_sent", t("Sent: it shows here once the session takes it.")),
        ("send_in_use", t("Someone is using the PC: nothing was typed. Try again in a moment.")),
        ("send_draft", t("The session's input line on the PC holds text already: nothing was typed.")),
        (
            "send_unseen",
            t(
                "Claude Code's input line isn't showing in the session's terminal (a question or menu in its place?): nothing was typed. Windows in front of the terminal don't matter.",
            ),
        ),
        ("send_unsent", t("Typed, but not sent: it waits in the input line on the PC.")),
        ("send_pin_again", t("The PIN again, please: it's asked every 10 minutes.")),
        ("send_pin_how", t("The PIN you set on the PC (Settings → Web companion) lets this phone send and answer.")),
        ("send_pin_wrong", t("Wrong PIN: {0} tries left.")),
        ("send_pin_wrong_one", t("Wrong PIN: 1 try left.")),
        ("send_taken", t("Too many wrong PINs: allow this phone again on your PC.")),
        ("send_busy", t("It's working: send when it's done.")),
        ("send_waits", t("It waits for you on the PC.")),
        ("send_elsewhere", t("This session doesn't run in a terminal on the PC.")),
        (
            "send_not_here",
            t(
                "Sending and answering from here work only for Claude Code in a terminal: Windows Terminal, a console window or VS Code's, also for WSL; in VS Code's WSL window only inside tmux. Not for VS Code's Claude Code extension, Codex or Copilot.",
            ),
        ),
        ("send_gone", t("The session has ended.")),
        ("send_soon", t("Wait {0}, then send again.")),
        ("send_empty", t("Nothing to send.")),
        ("send_long", t("At most 1,000 characters.")),
        (
            "send_command",
            t("Start with a letter, a digit, a quote or a bracket: other signs are Claude Code's commands."),
        ),
        ("send_failed", t("Couldn't send: try again.")),
        ("stop_how", t("It works on a turn. Stop presses Esc in its terminal on the PC, as you would there.")),
        (
            "send_unreachable",
            t(
                "Its terminal can't be reached from here: it's in VS Code's WSL window, which Windows doesn't show as a terminal. Started in tmux there (see the help), or in Windows Terminal or a console window, it can.",
            ),
        ),
        ("notify_allow", t("Allow notifications")),
        ("notify_needs_you", t("{0} needs you")),
        ("alerts_on", t("🔔 Alerts on")),
        ("alerts_off", t("🔕 Alerts off")),
        ("stop", t("■ Stop the turn")),
        ("send_stopping", t("Stopping on the PC…")),
        ("send_stopped", t("Stopped: the session waits for you now.")),
        ("send_idle", t("It doesn't work on anything to stop.")),
        ("answer_looking", t("Reading the dialog on the PC…")),
        ("answer_none", t("Nothing to answer from here: answer it on the PC.")),
        ("answer_pressing", t("Answering on the PC…")),
        ("answer_given", t("Answered: {0}.")),
        ("answer_type", t("Answer")),
        ("answer_changed", t("The dialog on the PC changed: here's the one it shows now.")),
        ("answer_permission", t("Permission: the session wants to do this")),
        ("answer_question", t("The session asks you (a question, not a permission)")),
    ];
    let text: Map<String, Value> = pairs.iter().map(|(k, v)| ((*k).to_string(), Value::from(*v))).collect();
    json!({ "lang": lang, "text": text })
}

/// Claude Code's limits as the flyout shows them (`flyout::render`'s limits): the weekly
/// one, Fable's under it with its share, and the 5-hour one (simulated, or left out on
/// plans without one once the usage was read). `None` when Claude Code isn't used here.
pub fn claude_limits(
    u: &Usage,
    simulated: bool,
    read: bool,
    plan: Option<String>,
    claude: bool,
    now: i64,
) -> Option<Limits> {
    if !claude {
        return None;
    }
    let row = |label: &str, l: Option<crate::usage::Limit>, note: Option<String>, simulated: bool| LimitRow {
        label: label.to_string(),
        used: l.map(|l| l.used_at(now)),
        resets_at: l.and_then(|l| l.resets_at),
        note,
        simulated,
    };
    let mut rows = vec![row(t("Weekly"), u.weekly, None, false)];
    if let Some(fable) = u.fable {
        let share = fable.share.map(|s| f("Up to {0}% of your weekly limit", &[&crate::flyout::dec(s)]));
        rows.push(row(t("Fable"), Some(fable.limit), share, false));
    }
    if u.five_hour.is_some() || !read {
        let label = if simulated { t("5-hour (simulated)") } else { t("5-hour") };
        rows.push(row(label, u.five_hour, None, simulated));
    }
    Some(Limits { provider: Provider::Claude, plan, at: None, rows })
}

/// Codex's limits, as the flyout shows them.
pub fn codex_limits(c: &flyout::Codex, now: i64) -> Limits {
    let row = |label: &str, l: Option<crate::usage::Limit>| LimitRow {
        label: label.to_string(),
        used: l.map(|l| l.used_at(now)),
        resets_at: l.and_then(|l| l.resets_at),
        ..LimitRow::default()
    };
    Limits {
        provider: Provider::Codex,
        plan: c.plan.as_deref().map(|p| format!("ChatGPT {p}")),
        at: Some(c.at),
        rows: vec![row(t("Weekly"), c.weekly), row(t("5-hour"), c.five_hour)],
    }
}

/// Copilot's monthly limit, as the flyout shows it.
pub fn copilot_limits(c: &flyout::Copilot, now: i64) -> Limits {
    Limits {
        provider: Provider::Copilot,
        plan: c.plan.clone(),
        at: Some(c.at),
        rows: vec![LimitRow {
            label: c.label.clone(),
            used: Some(c.limit.used_at(now)),
            resets_at: c.limit.resets_at,
            ..LimitRow::default()
        }],
    }
}

/// A session's row in the flyout, for the page: what it waits for (while it needs you),
/// whether it has a live view there, and whether a phone may send it text (`terminal`).
pub fn session(row: &flyout::SessionRow, waiting: Option<String>, live: bool, terminal: bool) -> Session {
    let provider = match row.other {
        Some("Codex") => Provider::Codex,
        Some(_) => Provider::Copilot,
        None => Provider::Claude,
    };
    Session {
        id: row.id.clone(),
        provider,
        title: row.title.clone(),
        project: row.workspace.clone(),
        state: row.status,
        since: row.since / 1000,
        waiting: waiting.filter(|_| row.status == State::NeedsInput),
        details: row.details.clone(),
        urgent: row.urgent,
        agents: row.agents,
        watching: row.watching.clone(),
        live: live && provider == Provider::Claude,
        terminal: terminal && live && provider == Provider::Claude,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};
    use crate::usage::{Limit, ModelLimit};
    use crate::web::data;
    use crate::web::page::Page;
    use crate::web::router::Site;

    const NOW: i64 = 1_800_000_000;

    fn root() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
    }

    #[test]
    fn serves_every_file_of_the_page_with_its_type() {
        let page = Page::new(FILES);
        let mut on_disk: Vec<String> = std::fs::read_dir(root().join("assets/web"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        on_disk.sort();
        let mut served: Vec<&str> =
            FILES.iter().map(|f| if f.path == "/" { "index.html" } else { f.path.trim_start_matches('/') }).collect();
        served.sort();
        assert_eq!(on_disk, served, "every file in assets/web is served, and nothing else");
        for (path, kind) in [
            ("/", "text/html; charset=utf-8"),
            ("/app.js", "text/javascript; charset=utf-8"),
            ("/page.js", "text/javascript; charset=utf-8"),
            ("/app.css", "text/css; charset=utf-8"),
            ("/icon.svg", "image/svg+xml"),
            ("/text.json", "application/json"),
        ] {
            let asset = page.asset(path).unwrap_or_else(|| panic!("{path}"));
            assert_eq!(asset.content_type, kind, "{path}");
            assert!(!asset.body.is_empty());
        }
        assert!(page.asset("/index.html").is_none() && page.asset("/page").is_none());
    }

    /// The CSP allows no inline script or style, and the page loads nothing from elsewhere.
    #[test]
    fn the_page_has_nothing_inline_and_nothing_from_elsewhere() {
        let html = std::str::from_utf8(FILES[0].body).unwrap();
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains(r#"<script type="module" src="/app.js"></script>"#));
        assert_eq!(html.matches("<script").count(), 1, "one script, by its address");
        for inline in ["<style", " style=", "javascript:", "http:", "https:", "//"] {
            assert!(!html.contains(inline), "{inline} in index.html");
        }
        // No event handler attributes (` onclick=`).
        let handler = html.split(" on").skip(1).find(|rest| {
            let name: String = rest.chars().take_while(char::is_ascii_alphabetic).collect();
            !name.is_empty() && rest.get(name.len()..).is_some_and(|r| r.starts_with('='))
        });
        assert!(handler.is_none(), "an event handler in index.html: on{handler:?}");
        // The text files (the icons are pictures, drawn from icon.svg).
        for file in FILES.iter().filter(|f| f.path != "/" && f.content_type != "image/png") {
            let text = std::str::from_utf8(file.body).unwrap();
            for remote in ["http:", "https:", "@import", "url("] {
                let found = text.lines().find(|l| l.contains(remote) && !l.trim_start().starts_with("//"));
                assert!(found.is_none() || file.path == "/icon.svg", "{remote} in {}: {found:?}", file.path);
            }
        }
    }

    #[test]
    fn texts_are_in_the_apps_language() {
        i18n::set(Choice::English);
        let en = texts();
        assert_eq!((en["lang"].clone(), en["text"]["limits"].clone()), (json!("en"), json!("Limits")));
        i18n::set(Choice::German);
        let de = texts();
        assert_eq!((de["lang"].clone(), de["text"]["back"].clone()), (json!("de"), json!("Zurück")));
        // Every text has its German (names stay as they are).
        let same: Vec<&String> = en["text"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(k, v)| de["text"][k.as_str()] == **v)
            .map(|(k, _)| k)
            .collect();
        assert_eq!(same, ["limits", "iphone", "ipad", "claude", "view_chat", "code", "link", "pin"]);
        assert!(i18n::take_untranslated().is_empty());
        i18n::set(Choice::English);
    }

    #[test]
    fn limits_as_the_flyout_shows_them() {
        i18n::set(Choice::English);
        let week = Limit { used: 42.0, resets_at: Some(NOW + 3600) };
        let u = Usage {
            weekly: Some(week),
            five_hour: None,
            fable: Some(ModelLimit { limit: Limit { used: 10.0, resets_at: None }, share: Some(50.0) }),
        };
        let l = claude_limits(&u, false, true, Some("Max".into()), true, NOW).unwrap();
        let labels: Vec<&str> = l.rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["Weekly", "Fable"], "no 5-hour limit on this plan");
        assert_eq!(l.rows[1].note.as_deref(), Some("Up to 50% of your weekly limit"));
        assert_eq!(
            (l.rows[0].used, l.rows[0].resets_at, l.plan.as_deref()),
            (Some(42.0), Some(NOW + 3600), Some("Max"))
        );
        // Before the first reading: the 5-hour limit is there, without numbers.
        let none = claude_limits(&Usage::default(), false, false, None, true, NOW).unwrap();
        assert_eq!(none.rows.iter().map(|r| r.used).collect::<Vec<_>>(), [None, None]);
        // Simulated; a reset that passed: nothing used.
        let five = Usage { five_hour: Some(Limit { used: 30.0, resets_at: Some(NOW - 1) }), ..Usage::default() };
        let sim = claude_limits(&five, true, true, None, true, NOW).unwrap();
        assert_eq!(
            (sim.rows[1].label.as_str(), sim.rows[1].simulated, sim.rows[1].used),
            ("5-hour (simulated)", true, Some(0.0))
        );
        assert!(claude_limits(&u, false, true, None, false, NOW).is_none(), "Claude Code isn't used here");
        let codex = codex_limits(
            &flyout::Codex { plan: Some("Plus".into()), weekly: Some(week), five_hour: None, at: NOW - 60 },
            NOW,
        );
        assert_eq!((codex.plan.as_deref(), codex.at, codex.rows.len()), (Some("ChatGPT Plus"), Some(NOW - 60), 2));
        let copilot = copilot_limits(
            &flyout::Copilot { plan: None, label: "Premium requests · 225 of 300 left".into(), limit: week, at: NOW },
            NOW,
        );
        assert_eq!(
            (copilot.provider, copilot.rows[0].label.as_str()),
            (Provider::Copilot, "Premium requests · 225 of 300 left")
        );
    }

    fn row(id: &str, status: State, other: Option<&'static str>) -> flyout::SessionRow {
        flyout::SessionRow {
            id: id.into(),
            workspace: "shop".into(),
            title: "Fix the login".into(),
            status,
            seen: false,
            status_text: String::new(),
            details: "Opus 5.5".into(),
            vscode: false,
            archived: false,
            other,
            change: None,
            pinned: false,
            cache_left: None,
            urgent: true,
            watching: Some("Wait for the pipeline".into()),
            agents: 2,
            context: None,
            live: false,
            since: NOW * 1000 - 90_000,
        }
    }

    #[test]
    fn sessions_as_the_flyout_lists_them() {
        let waits = session(&row("a", State::NeedsInput, None), Some("Claude needs you".into()), true, false);
        assert_eq!(
            (waits.provider, waits.since, waits.waiting.as_deref(), waits.live, waits.agents),
            (Provider::Claude, NOW - 90, Some("Claude needs you"), true, 2)
        );
        let works = session(&row("b", State::Working, None), Some("old".into()), false, false);
        assert_eq!((works.waiting, works.live), (None, false));
        let codex = session(&row("c", State::Idle, Some("Codex")), None, true, false);
        assert_eq!((codex.provider, codex.live), (Provider::Codex, false), "no live view of Codex");
        assert_eq!(session(&row("d", State::Done, Some("Copilot")), None, true, false).provider, Provider::Copilot);
    }

    /// What the preview (`npm run web-preview`) serves has the shape the app sends:
    /// `scripts/web-preview/fixture.json` is made by the same builders. After changing
    /// them: `TRAYWARD_WRITE_FIXTURE=1 cargo test preview_fixture`, then `npm run format`.
    #[test]
    fn the_preview_fixture_is_what_the_app_sends() {
        i18n::set(Choice::English);
        let fixture = preview_fixture();
        let path = root().join("scripts/web-preview/fixture.json");
        if std::env::var_os("TRAYWARD_WRITE_FIXTURE").is_some() {
            std::fs::write(&path, serde_json::to_string_pretty(&fixture).unwrap() + "\n").unwrap();
        }
        let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(on_disk == fixture, "the preview's fixture is out of date: see this test's comment");
    }

    /// The preview's data: a status with every kind of limit and session, and the live
    /// view of the session that needs you, with every kind of entry and Markdown.
    fn preview_fixture() -> Value {
        use crate::live::{Done, Entry, Found, Snapshot, What};
        let at = |minutes: i64| NOW - minutes * 60;
        let limit = |used: f64, hours: i64| Some(Limit { used, resets_at: Some(NOW + hours * 3600) });
        let u = Usage {
            weekly: limit(83.4, 50),
            five_hour: limit(37.0, 3),
            fable: Some(ModelLimit {
                limit: Limit { used: 96.0, resets_at: Some(NOW + 50 * 3600) },
                share: Some(50.0),
            }),
        };
        let codex = flyout::Codex { plan: Some("Plus".into()), weekly: limit(12.0, 100), five_hour: None, at: at(20) };
        let copilot = flyout::Copilot {
            plan: Some("Pro".into()),
            label: "Premium requests · 225 of 300 left".into(),
            limit: Limit { used: 25.0, resets_at: Some(NOW + 9 * 86_400) },
            at: at(5),
        };
        let mut rows = vec![
            flyout::SessionRow {
                title: "Checkout flow redesign".into(),
                since: at(2) * 1000,
                ..row("demo-1", State::NeedsInput, None)
            },
            flyout::SessionRow {
                title: "Fix the flaky login test".into(),
                workspace: "api".into(),
                urgent: false,
                watching: None,
                since: at(1) * 1000,
                ..row("demo-2", State::Working, None)
            },
            flyout::SessionRow {
                title: "Release notes".into(),
                workspace: "docs".into(),
                urgent: false,
                agents: 0,
                since: at(12) * 1000,
                ..row("demo-3", State::Done, None)
            },
            flyout::SessionRow {
                title: "Port the parser".into(),
                workspace: "tools".into(),
                urgent: false,
                agents: 0,
                watching: None,
                since: at(40) * 1000,
                ..row("demo-4", State::Working, Some("Codex"))
            },
        ];
        rows.push(flyout::SessionRow {
            title: "Answer the issue".into(),
            workspace: "site".into(),
            urgent: false,
            agents: 0,
            watching: None,
            since: at(300) * 1000,
            ..row("demo-5", State::Idle, Some("Copilot"))
        });
        let waiting =
            |r: &flyout::SessionRow| (r.id == "demo-1").then(|| "Claude needs your permission to use Bash".to_string());
        let status = data::Status {
            updated_at: Some(at(1)),
            error: None,
            limits: vec![
                claude_limits(&u, false, true, Some("Max".into()), true, NOW).unwrap(),
                codex_limits(&codex, NOW),
                copilot_limits(&copilot, NOW),
            ],
            sessions: rows.iter().map(|r| session(r, waiting(r), true, true)).collect(),
            hidden: 1,
        };
        let reply = "## What I changed\n\nThe **checkout** button stays put on *mobile* now; ~~sticky~~ is gone. See [the issue](https://example.com/issues/42) and `Checkout.tsx`.\n\n1. Moved the button\n2. Added a test\n- [x] lint\n- [ ] docs\n\n> Careful: the old layout <b>breaks</b> on iOS.\n\n```tsx\nexport function Checkout() {\n  return <Button sticky={false}>Pay now and a long line that has to scroll sideways on a phone</Button>;\n}\n```\n\n| Screen | Before | After |\n|---|---|---|\n| Phone | jumps | stays |\n\n---\n\n![the new layout](https://example.com/shot.png)";
        let entry = |seq: u64, minutes: i64, what: What| Entry { seq, at: Some(at(minutes)), what };
        let call = |tool: &str, summary: &str, result: Option<(bool, &str)>| What::Call {
            tool: tool.into(),
            summary: summary.into(),
            result: result.map(|(error, text)| Done { error, text: text.into() }),
        };
        let feed = Snapshot {
            entries: vec![
                entry(1, 9, What::Prompt("Make the **checkout** button stay put on mobile.".into())),
                entry(2, 8, call("Read", "src/Checkout.tsx", Some((false, "1\timport { Button } from './Button';")))),
                entry(
                    3,
                    7,
                    call(
                        "Bash",
                        "npm test -- --runInBand \\\n  --testPathPattern checkout",
                        Some((
                            true,
                            "1 failing\n  checkout › keeps the button\n    expected: stays\n    received: jumps\n  at Checkout.test.tsx:14",
                        )),
                    ),
                ),
                entry(4, 5, What::Reply(reply.into())),
                entry(5, 3, What::Prompt("<img src=x onerror=alert(1)> and [click](javascript:alert(1))".into())),
                entry(6, 2, call("Bash", "git push", None)),
            ],
            earlier: true,
            found: Found::Read,
        };
        let page = Page::with_clock(&[], || NOW);
        page.set_status(data::status_json(&status), texts());
        page.set_feed("demo-1", Some(data::FeedJson::default().json(&feed)));
        let status: Value = serde_json::from_slice(&page.status()).unwrap();
        let live: Value = serde_json::from_slice(&page.live("demo-1").unwrap()).unwrap();
        let other: Value = serde_json::from_slice(&page.live("demo-2").unwrap()).unwrap();
        json!({ "status": status, "live": { "demo-1": live, "demo-2": other } })
    }
}
