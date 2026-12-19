//! The live view: one session's prompts, replies and tool calls as they come, read from its
//! transcript on a thread only while the window is open (`trayward_core::live`), the replies
//! drawn from their Markdown (`trayward_core::rich`): styled text, headings, lists, code,
//! quotes and tables, a link's address shown after it and never opened. All of it goes into
//! the text view as text with tags, never as markup. While the session waits for you in a
//! terminal keys reach (tmux, GNU screen, kitty, WezTerm), the dialog it shows comes under it,
//! with the options that can be picked here (the tray reads and answers it: `live.rs` in the
//! tray).

use super::feed;
use crate::i18n::t;
use crate::state::Dialog;
use adw::prelude::*;
use gtk::glib;
use std::cell::RefCell;
use std::sync::mpsc::channel;
use std::time::Duration;
use trayward_core::live::{self, Entry, Snapshot, What};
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
    let (window, _toasts) = super::frame(app, t("Live view"), (760, 820), &header, &content, true);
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
    let shown = RefCell::new(Shown::default());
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
            show(&view, &scroll, &snapshot, &mut shown.borrow_mut());
        }
        if let (Some(name), Some(title)) = (name, title_alive.upgrade()) {
            title.set_subtitle(&name);
        }
        glib::ControlFlow::Continue
    });
    window
}

/// How long a dialog's buttons stay greyed after a click: back then if the dialog still shows
/// (its answer didn't go, and the tray said so in a notification).
const ANSWER_WAIT: Duration = Duration::from_secs(4);

/// The bar under the feed with the dialog session `id` shows while it waits for you, and the
/// options that can be picked here; hidden while there's none. It tells the tray once a second,
/// while `alive` is shown, that the live view is open (`App1.Look`), and follows what the tray
/// read.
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
    let session = id.to_string();
    let look = move || super::tray_call(super::TRAY_APP, "Look", Some(&(session.as_str(),).to_variant()));
    look();
    let watched = alive.upcast_ref::<gtk::Widget>().downgrade();
    glib::timeout_add_seconds_local(1, move || {
        let Some(widget) = watched.upgrade() else { return glib::ControlFlow::Break };
        if widget.is_mapped() {
            look();
        }
        glib::ControlFlow::Continue
    });
    let shown: RefCell<Option<Dialog>> = RefCell::new(None);
    let (session, shown_bar) = (id.to_string(), bar.downgrade());
    let buttons_alive = buttons.downgrade();
    super::follow_state(alive, move |state| {
        let (Some(bar), Some(buttons)) = (shown_bar.upgrade(), buttons_alive.upgrade()) else { return };
        let dialog = state.dialog_of(&session).cloned();
        if *shown.borrow() == dialog {
            return;
        }
        shown.replace(dialog.clone());
        while let Some(child) = buttons.first_child() {
            buttons.remove(&child);
        }
        let Some(dialog) = dialog.filter(|d| !d.options.is_empty()) else {
            bar.set_visible(false);
            return;
        };
        bar.set_visible(true);
        asks.set_text(&dialog.text.join("\n"));
        for (number, label) in dialog.options {
            let button = gtk::Button::with_label(&label);
            let (session, key, all) = (session.clone(), dialog.key.clone(), buttons.downgrade());
            button.connect_clicked(move |_| {
                let Some(all) = all.upgrade() else { return };
                // Once: the tray reads the dialog again after its key went. Back after a while if
                // the dialog still shows (the key didn't go).
                all.set_sensitive(false);
                let again = all.downgrade();
                glib::timeout_add_local_once(ANSWER_WAIT, move || {
                    if let Some(all) = again.upgrade() {
                        all.set_sensitive(true);
                    }
                });
                let answer = (session.as_str(), number, key.as_str());
                super::tray_call(super::TRAY_APP, "Answer", Some(&answer.to_variant()));
            });
            buttons.append(&button);
        }
        buttons.set_sensitive(true);
    });
    bar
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

/// What the view shows: what's above the entries, the entries, and where each starts (a mark
/// that moves with the text).
#[derive(Default)]
struct Shown {
    header: Option<String>,
    entries: Vec<Entry>,
    starts: Vec<gtk::TextMark>,
}

/// Shows `snapshot` in `view`, changing only what changed since what's `shown` (so what's
/// selected and where it's scrolled to stay), following its end if it was at the end.
fn show(view: &gtk::TextView, scroll: &gtk::ScrolledWindow, snapshot: &Snapshot, shown: &mut Shown) {
    let adj = scroll.vadjustment();
    let at_end = adj.value() + adj.page_size() >= adj.upper() - 4.0;
    let buffer = view.buffer();
    let header = feed::header(snapshot);
    if shown.header.as_deref() != Some(header.as_str()) {
        buffer.set_text("");
        for mark in shown.starts.drain(..) {
            buffer.delete_mark(&mark);
        }
        shown.entries.clear();
        let mut end = buffer.end_iter();
        buffer.insert_with_tags_by_name(&mut end, &header, &["note"]);
        shown.header = Some(header);
    }
    let feed::Update { dropped, kept } = feed::update(&shown.entries, &snapshot.entries);
    // What follows the entries that stay goes, then the ones before them.
    if let Some(mark) = shown.starts.get(dropped + kept) {
        let (mut from, mut to) = (buffer.iter_at_mark(mark), buffer.end_iter());
        buffer.delete(&mut from, &mut to);
    }
    for mark in shown.starts.drain((dropped + kept).min(shown.starts.len())..) {
        buffer.delete_mark(&mark);
    }
    if dropped > 0 {
        if let Some(first) = shown.starts.first() {
            let mut from = buffer.iter_at_mark(first);
            let mut to = shown.starts.get(dropped).map_or_else(|| buffer.end_iter(), |m| buffer.iter_at_mark(m));
            buffer.delete(&mut from, &mut to);
        }
        for mark in shown.starts.drain(..dropped.min(shown.starts.len())) {
            buffer.delete_mark(&mark);
        }
    }
    for entry in snapshot.entries.iter().skip(kept) {
        shown.starts.push(buffer.create_mark(None, &buffer.end_iter(), true));
        entry_text(&buffer, entry);
    }
    shown.entries.clone_from(&snapshot.entries);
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
