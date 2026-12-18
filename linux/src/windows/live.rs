//! The live view: one session's prompts, replies and tool calls as they come, read from its
//! transcript on a thread only while the window is open (`trayward_core::live`), the replies
//! drawn from their Markdown (`trayward_core::rich`): styled text, headings, lists, code,
//! quotes and tables, a link's address shown after it and never opened. All of it goes into
//! the text view as text with tags, never as markup. While the session waits for you in tmux,
//! the dialog it shows comes under it, with the options that can be picked here (the tray reads
//! and answers it: `live.rs` in the tray).

use crate::i18n::t;
use adw::prelude::*;
use gtk::glib;
use std::cell::RefCell;
use std::sync::mpsc::channel;
use std::time::Duration;
use trayward_core::live::{self, Entry, Found, Snapshot, What};
use trayward_core::registry::Source;
use trayward_core::rich::{self, Kind, Marker, Span};
use trayward_core::{os, stats, usage};

/// How often what the reading thread sent is shown.
const SHOW_EVERY: Duration = Duration::from_millis(250);

/// The tags the view's text is drawn with, by name.
fn add_tags(buffer: &gtk::TextBuffer) {
    use gtk::pango::{Style, Underline};
    let dim = gtk::gdk::RGBA::new(0.47, 0.46, 0.48, 1.0);
    let red = gtk::gdk::RGBA::new(0.75, 0.11, 0.16, 1.0);
    let tag = |name: &str| gtk::TextTag::builder().name(name);
    let table = buffer.tag_table();
    for made in [
        tag("who").weight(700).build(),
        tag("time").scale(0.85).foreground_rgba(&dim).build(),
        tag("strong").weight(700).build(),
        tag("em").style(Style::Italic).build(),
        tag("strike").strikethrough(true).build(),
        tag("code").family("monospace").build(),
        tag("heading").weight(700).scale(1.15).build(),
        tag("pre").family("monospace").left_margin(40).build(),
        tag("quote").style(Style::Italic).left_margin(40).build(),
        tag("link").underline(Underline::Single).build(),
        tag("call").family("monospace").weight(700).build(),
        tag("result").family("monospace").scale(0.9).left_margin(40).build(),
        tag("error").foreground_rgba(&red).build(),
        tag("note").style(Style::Italic).foreground_rgba(&dim).build(),
    ] {
        table.add(&made);
    }
}

/// The live view of session `id` (its id checked: it names a file).
pub fn window(app: &adw::Application, id: &str) -> adw::ApplicationWindow {
    let title = adw::WindowTitle::new(t("Live view"), "");
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));
    let view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(16)
        .right_margin(16)
        .build();
    let buffer = view.buffer();
    add_tags(&buffer);
    let scroll =
        gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&view).build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&scroll);
    let (window, _toasts) = super::frame(app, t("Live view"), (760, 820), &header, &content);
    window.set_widget_name(&format!("live:{id}"));
    if !trayward_core::hook::valid_session_id(id) {
        buffer.set_text(t("That isn't a session's id."));
        return window;
    }

    // Read on a thread while the window is open; what it sends is shown a few times a second.
    let (sent, received) = channel();
    let roots = [Source { distro: None, config_dir: usage::config_dir() }];
    let session = id.to_string();
    let find = move || stats::locate(&roots, &session).map(|(_, path)| path);
    // The title's subtitle is found here too, off the window's thread: once it says something.
    let (named, name) = (id.to_string(), RefCell::new(String::new()));
    let watch = live::watch(id.to_string(), find, move |snapshot| {
        let mut name = name.borrow_mut();
        let found = name.is_empty().then(|| subtitle(&named)).filter(|n| !n.is_empty());
        if let Some(found) = &found {
            name.clone_from(found);
        }
        let _ = sent.send((snapshot, found));
    });
    let watch = RefCell::new(Some(watch));
    content.append(&dialog_bar(id, &scroll));
    let (view_alive, scroll_alive, title_alive) = (view.downgrade(), scroll.downgrade(), title.downgrade());
    glib::timeout_add_local(SHOW_EVERY, move || {
        let (Some(view), Some(scroll)) = (view_alive.upgrade(), scroll_alive.upgrade()) else {
            // The window closed: the reading ends with its watch.
            watch.borrow_mut().take();
            return glib::ControlFlow::Break;
        };
        let (mut latest, mut name) = (None, None);
        for (snapshot, named) in std::iter::from_fn(|| received.try_recv().ok()) {
            latest = Some(snapshot);
            name = named.or(name);
        }
        if let Some(snapshot) = latest {
            show(&view, &scroll, &snapshot);
        }
        if let (Some(name), Some(title)) = (name, title_alive.upgrade()) {
            title.set_subtitle(&name);
        }
        glib::ControlFlow::Continue
    });
    window
}

/// The bar under the feed with the dialog session `id` shows while it waits for you, and the
/// options that can be picked here; hidden while there's none. It asks the tray once a second
/// while `alive` is shown.
fn dialog_bar(id: &str, alive: &impl IsA<gtk::Widget>) -> gtk::Box {
    let bar = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(10)
        .margin_bottom(12)
        .margin_start(16)
        .margin_end(16)
        .visible(false)
        .build();
    let asks = gtk::Label::builder().wrap(true).xalign(0.0).build();
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bar.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    bar.append(&asks);
    bar.append(&buttons);
    let shown = RefCell::new(serde_json::Value::Null);
    let (session, shown_bar) = (id.to_string(), bar.clone());
    super::follow_state(alive, move |state| {
        super::tray_call(super::TRAY_APP, "Look", Some(&(session.as_str(),).to_variant()));
        let dialog = of_session(&state["live"], &session);
        if *shown.borrow() == dialog {
            return;
        }
        shown.replace(dialog.clone());
        while let Some(child) = buttons.first_child() {
            buttons.remove(&child);
        }
        let options = dialog["options"].as_array().cloned().unwrap_or_default();
        shown_bar.set_visible(!options.is_empty());
        let text: Vec<&str> = dialog["text"].as_array().into_iter().flatten().filter_map(|l| l.as_str()).collect();
        asks.set_text(&text.join("\n"));
        for option in options {
            let (Some(number), Some(label)) =
                (option[0].as_u64().and_then(|n| u32::try_from(n).ok()), option[1].as_str())
            else {
                continue;
            };
            let button = gtk::Button::with_label(label);
            let session = session.clone();
            let all = buttons.clone();
            button.connect_clicked(move |_| {
                // Once: the tray reads the dialog again after its key went.
                all.set_sensitive(false);
                super::tray_call(super::TRAY_APP, "Answer", Some(&(session.as_str(), number).to_variant()));
            });
            buttons.append(&button);
        }
        buttons.set_sensitive(true);
    });
    bar
}

/// The live view's dialog the tray sent, if it's session `id`'s.
fn of_session(dialog: &serde_json::Value, id: &str) -> serde_json::Value {
    if dialog["id"].as_str() == Some(id) { dialog.clone() } else { serde_json::Value::Null }
}

/// What the window's title says under "Live view": the session's project and title.
fn subtitle(id: &str) -> String {
    let roots = [Source { distro: None, config_dir: usage::config_dir() }];
    let Some(s) = stats::locate(&roots, id).and_then(|(_, path)| stats::of_file(&path)) else { return String::new() };
    let project = s.cwd.as_deref().map(stats::project_name).unwrap_or_default();
    match s.title.as_deref().or(s.first_prompt.as_deref()) {
        Some(title) => format!("{project} · {}", live::clip(title, 80)),
        None => project,
    }
}

/// Shows `snapshot` in `view`, following its end if it was at the end.
fn show(view: &gtk::TextView, scroll: &gtk::ScrolledWindow, snapshot: &Snapshot) {
    let adj = scroll.vadjustment();
    let at_end = adj.value() + adj.page_size() >= adj.upper() - 4.0;
    let buffer = view.buffer();
    buffer.set_text("");
    let mut end = buffer.end_iter();
    match snapshot.found {
        Found::Looking => buffer.insert_with_tags_by_name(&mut end, t("Reading…"), &["note"]),
        Found::Missing => buffer.insert_with_tags_by_name(
            &mut end,
            t("No transcript yet: it comes with the session's first prompt."),
            &["note"],
        ),
        Found::Read if snapshot.entries.is_empty() => {
            buffer.insert_with_tags_by_name(&mut end, t("Nothing written yet."), &["note"]);
        }
        Found::Read => {}
    }
    if snapshot.earlier {
        buffer.insert_with_tags_by_name(&mut end, t("Earlier entries aren't shown here."), &["note"]);
        buffer.insert(&mut end, "\n\n");
    }
    for entry in &snapshot.entries {
        entry_text(&buffer, entry);
    }
    if at_end {
        glib::idle_add_local_once(move || adj.set_value(adj.upper() - adj.page_size()));
    }
}

/// One entry: who wrote it and when, then what.
fn entry_text(buffer: &gtk::TextBuffer, entry: &Entry) {
    let mut end = buffer.end_iter();
    let who = match &entry.what {
        What::Prompt(_) => t("You").to_string(),
        What::Reply(_) => t("Claude").to_string(),
        What::Call { tool, .. } => tool.clone(),
    };
    buffer.insert_with_tags_by_name(&mut end, &who, &["who"]);
    if let Some(at) = entry.at {
        buffer.insert_with_tags_by_name(&mut end, &format!("  {}", os::local_time(at, false)), &["time"]);
    }
    buffer.insert(&mut end, "\n");
    match &entry.what {
        What::Prompt(text) => buffer.insert(&mut end, text),
        What::Reply(text) => markdown(buffer, text),
        What::Call { summary, result, .. } => {
            if !summary.is_empty() {
                buffer.insert_with_tags_by_name(&mut end, summary, &["call"]);
            }
            match result {
                Some(done) if !done.text.is_empty() => {
                    let mut end = buffer.end_iter();
                    let tags: &[&str] = if done.error { &["result", "error"] } else { &["result"] };
                    buffer.insert(&mut end, "\n");
                    buffer.insert_with_tags_by_name(&mut end, &done.text, tags);
                }
                Some(_) => {}
                None => {
                    let mut end = buffer.end_iter();
                    buffer.insert_with_tags_by_name(&mut end, &format!("\n{}", t("Running…")), &["note"]);
                }
            }
        }
    }
    let mut end = buffer.end_iter();
    buffer.insert(&mut end, "\n\n");
}

/// A reply's Markdown, block by block.
fn markdown(buffer: &gtk::TextBuffer, text: &str) {
    for (n, block) in rich::parse(text).blocks.iter().enumerate() {
        let mut end = buffer.end_iter();
        if n > 0 {
            buffer.insert(&mut end, "\n");
        }
        let quote: &[&str] = if block.quote > 0 { &["quote"] } else { &[] };
        let pad = "    ".repeat(usize::from(block.indent.saturating_sub(1)));
        match &block.kind {
            Kind::Text(spans) => {
                buffer.insert(&mut end, &pad);
                spans_text(buffer, spans, quote);
            }
            Kind::Heading(_, spans) => spans_text(buffer, spans, &[quote, &["heading"]].concat()),
            Kind::Item(marker, spans) => {
                let mark = match marker {
                    Marker::Bullet => "• ".to_string(),
                    Marker::Number(n) => format!("{n}. "),
                    Marker::Task(true) => "☑ ".to_string(),
                    Marker::Task(false) => "☐ ".to_string(),
                };
                buffer.insert(&mut end, &format!("{pad}{mark}"));
                spans_text(buffer, spans, quote);
            }
            Kind::Code { text, .. } => {
                buffer.insert_with_tags_by_name(&mut end, text.trim_end(), &[quote, &["pre"]].concat());
            }
            Kind::Table(rows) => {
                let lines: Vec<String> = rows.iter().map(|cells| cells.join("  │  ")).collect();
                buffer.insert_with_tags_by_name(&mut end, &lines.join("\n"), &[quote, &["pre"]].concat());
            }
            Kind::Rule => buffer.insert_with_tags_by_name(&mut end, &"─".repeat(24), &["note"]),
        }
    }
}

/// Spans in their styles, with `extra` tags; a link's address in brackets after its text.
fn spans_text(buffer: &gtk::TextBuffer, spans: &[Span], extra: &[&str]) {
    for span in spans {
        let mut tags: Vec<&str> = extra.to_vec();
        let s = span.style;
        for (on, tag) in [(s.strong, "strong"), (s.emphasis, "em"), (s.strike, "strike"), (s.code, "code")] {
            if on {
                tags.push(tag);
            }
        }
        if s.image {
            tags.push("note");
        }
        let mut end = buffer.end_iter();
        buffer.insert_with_tags_by_name(&mut end, &span.text, &tags);
        if let Some(link) = span.link.as_deref().filter(|l| *l != span.text) {
            let mut end = buffer.end_iter();
            buffer.insert_with_tags_by_name(&mut end, &format!(" ({link})"), &["link"]);
        }
    }
}
