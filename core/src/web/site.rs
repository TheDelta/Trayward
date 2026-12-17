//! The web companion's page as both apps serve it: its files (`assets/web/`, built in) and
//! its texts in the app's language, by the keys the page uses. What it shows (the status) is
//! each app's, made with `data`'s builders.
//!
//! The page's rules (docs/how-it-works.md, "The page"): no third-party code and nothing
//! from elsewhere, no inline script or style (the CSP allows none), every node built with
//! `createElement` and `textContent`, never HTML from data.

use super::page::File;
use crate::i18n::t;
use serde_json::{Map, Value, json};

/// The page's files.
pub const FILES: &[File] = &[
    File {
        path: "/",
        content_type: "text/html; charset=utf-8",
        body: include_bytes!("../../../assets/web/index.html"),
    },
    File {
        path: "/app.js",
        content_type: "text/javascript; charset=utf-8",
        body: include_bytes!("../../../assets/web/app.js"),
    },
    File {
        path: "/page.js",
        content_type: "text/javascript; charset=utf-8",
        body: include_bytes!("../../../assets/web/page.js"),
    },
    File {
        path: "/app.css",
        content_type: "text/css; charset=utf-8",
        body: include_bytes!("../../../assets/web/app.css"),
    },
    File { path: "/icon.svg", content_type: "image/svg+xml", body: include_bytes!("../../../assets/web/icon.svg") },
    // Installable as an app: its manifest, service worker and icons.
    File {
        path: "/manifest.webmanifest",
        content_type: "application/manifest+json",
        body: include_bytes!("../../../assets/web/manifest.webmanifest"),
    },
    File {
        path: "/sw.js",
        content_type: "text/javascript; charset=utf-8",
        body: include_bytes!("../../../assets/web/sw.js"),
    },
    File { path: "/icon-192.png", content_type: "image/png", body: include_bytes!("../../../assets/web/icon-192.png") },
    File { path: "/icon-512.png", content_type: "image/png", body: include_bytes!("../../../assets/web/icon-512.png") },
    File {
        path: "/icon-maskable-512.png",
        content_type: "image/png",
        body: include_bytes!("../../../assets/web/icon-maskable-512.png"),
    },
    File {
        path: "/apple-touch-icon.png",
        content_type: "image/png",
        body: include_bytes!("../../../assets/web/apple-touch-icon.png"),
    },
];

/// The page's texts in the app's language, by the key the page uses:
/// `{"lang": "en", "text": {…}}`.
pub fn texts() -> Value {
    let lang = match crate::i18n::lang() {
        crate::i18n::Lang::De => "de",
        crate::i18n::Lang::En => "en",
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
