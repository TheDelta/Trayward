//! The settings window's pages: the sidebar, and each page's cards.

use super::forms::{away_minutes_form, broker_form, daily_budget_card, day_budgets_form, inbox_list, push_form};
use super::layout::{BUTTON_SPACE, DescStyle, Drawn, Layout};
use super::status::{
    forge_status, gpg_status, host_rows, host_status, monitor_fit, position_fit, tone_color, tool_status,
};
use super::{
    Action, CARD_H, Form, GAP, HEIGHT, Model, NAV_W, PAD, PAGES, Select, Status, Tone, WIDTH, page, page_shown,
};
use crate::gfx::{self, Canvas, NORMAL, SEMIBOLD};
use crate::i18n::{f, t, tr};
use crate::push::Service;
use crate::settings::{self, Bars, Taskbars};
use crate::sound::Kind;
use crate::theme;
use crate::tracking::{self, codex::Hooks};
use windows::core::Result;

/// How many hosts the page of GitLab and GitHub lists: as many as fit on its card.
const HOST_ROWS: usize = 3;

const DISPLAY_CARD_H: f32 = 52.0;
/// Cards on the page with the most of them (Limits): eight. 56 with seven (the
/// "Weekly bar" card is there to try its two styles).
const COMPACT_CARD_H: f32 = 49.0;
/// The Extensions page's cards: ten of them.
const EXTENSION_CARD_H: f32 = 37.0;
/// The Providers page's cards: up to seven.
const PROVIDERS_CARD_H: f32 = 56.0;
/// The About page's cards: six of them, and the note below.
const ABOUT_CARD_H: f32 = 52.0;
/// The Taskbar page's cards: six of them, and the displays below.
const TASKBAR_CARD_H: f32 = 48.0;

/// The Notifications page's snooze buttons: label and minutes (0: until 8:00).
const SNOOZE: [(&str, i64); 4] = [("30m", 30), ("1h", 60), ("2h", 120), ("Until 8:00", 0)];

/// The Notifications page's cards: up to seven.
const NOTIFY_CARD_H: f32 = 56.0;

/// The Away page's cards: two of them above the push service, three under it, and its note.
const AWAY_CARD_H: f32 = 56.0;
/// The same with the push service's priorities (ntfy's, Gotify's): a card more.
const PRIORITY_AWAY_CARD_H: f32 = 48.0;

/// Who made Trayward, and where.
const AUTHOR: &str = "Alex 'Delta' Diller";
const AUTHOR_URL: &str = "https://github.com/TheDelta";

/// Lays out the window (and draws it, with a canvas), with `form` open on its
/// page. Returns the clickable areas and the text fields.
pub(super) fn render<'a>(
    c: Option<&'a Canvas<'a>>,
    m: &Model,
    page: usize,
    hover: Option<usize>,
    form: Option<Form>,
    select: Option<Select>,
    mouse: Option<(f32, f32)>,
) -> Result<Drawn> {
    let pal = &theme::palette(m.dark);
    let mut l = Layout {
        c,
        g: gfx::get()?,
        pal: *pal,
        hits: Vec::new(),
        hover,
        column: None,
        desc_style: None,
        verbatim: false,
        help_topic: None,
        help_tip: None,
        fields: Vec::new(),
        field_at: Vec::new(),
        mouse,
        tips: Vec::new(),
        desc_tip: None,
        select,
        popup: None,
        budget_tip: None,
        card: None,
    };

    // The first start's welcome: a page of its own, without the sidebar.
    if page == page::WELCOME {
        super::welcome::render(&mut l, m)?;
        return l.finish();
    }

    // Navigation.
    let hush = m.hush(trayward_core::os::now_ms() / 1000);
    let mut y = PAD + 8.0;
    if let Some(c) = c {
        let t = l.g.text("Trayward", 14.0, SEMIBOLD, None)?;
        c.text(&t, PAD, PAD - 4.0, pal.text);
        let v = l.g.text(crate::app::VERSION, 12.0, NORMAL, None)?;
        c.text(&v, PAD + t.width + 8.0, PAD - 4.0 + (t.height - v.height) / 2.0 + 1.0, pal.text_dim);
    }
    y += 24.0;
    // A page whose extension was switched off: the Extensions page instead.
    let page = if page_shown(page, &m.prefs) { page } else { page::EXTENSIONS };
    // Rows 30 high, closer together when every extension is on and they wouldn't fit.
    let shown = (0..PAGES.len()).filter(|&i| page_shown(i, &m.prefs)).count().max(1) as f32;
    let pitch = ((HEIGHT - 8.0 - 7.0 - y) / shown).min(33.0);
    for (i, (name, glyph)) in PAGES.iter().enumerate().filter(|(i, _)| page_shown(*i, &m.prefs)) {
        // A newer release: a dot at About's end, in the accent colour, until it's installed
        // or skipped.
        let update_dot = i == page::ABOUT && m.update_new;
        // The extensions' pages under a line, apart from the others.
        let first_extension =
            i > page::EXTENSIONS && i < page::ABOUT && (page::EXTENSIONS + 1..i).all(|j| !page_shown(j, &m.prefs));
        if first_extension {
            if let Some(c) = c {
                c.fill_rect(PAD, y + 1.0, NAV_W - 2.0 * PAD, 1.0, pal.divider);
            }
            y += 7.0;
        }
        let hovered = l.next_hovered();
        let (x, w, h) = (PAD / 2.0, NAV_W - PAD, pitch - 3.0);
        if let Some(c) = c {
            if i == page {
                c.fill_round_rect(x, y, w, h, 5.0, pal.row_hover.with_alpha(1.6));
                c.fill_round_rect(x, y + h / 3.0, 3.0, h / 3.0, 1.5, pal.accent);
            } else if hovered {
                c.fill_round_rect(x, y, w, h, 5.0, pal.row_hover);
            }
            // Notifications muted or snoozed: their sign instead of the bell, in the accent colour.
            let hushed = if i == page::NOTIFICATIONS { hush.glyph() } else { None };
            let icon = l.g.glyph(hushed.unwrap_or(*glyph), 16.0)?;
            let color = if hushed.is_some() { pal.accent } else { pal.text };
            c.text(&icon, x + 14.0, y + (h - icon.height) / 2.0, color);
            let label = l.g.text(&tr(name), 13.0, NORMAL, None)?;
            c.text(&label, x + 42.0, y + (h - label.height) / 2.0, pal.text);
            if update_dot {
                c.fill_circle(x + w - 14.0, y + h / 2.0, 4.0, pal.accent);
            }
        }
        let mut desc = l.desc(&tr(name), crate::hits::Kind::Tab, Some(i == page));
        if update_dot {
            desc.help = m.update_status.text.clone();
        }
        l.push(x, y, w, h, Action::Page(i), desc);
        y += pitch;
    }

    // Page.
    let x = NAV_W + PAD;
    let title = l.g.text(&tr(PAGES[page].0), 22.0, SEMIBOLD, None)?;
    if let Some(c) = c {
        c.text(&title, x, PAD - 6.0, pal.text);
    }
    // The page's "?": what's on it, and its part of the help page.
    l.card = Some((tr(PAGES[page].0), String::new()));
    if let Some(tip) = crate::help::page_tip(PAGES[page].0) {
        let url = crate::help::page_url(PAGES[page].0);
        l.help_icon(url, tip, 14.0, x + title.width + 10.0, PAD - 6.0 + title.height / 2.0 + 1.0)?;
    }
    let mut y = PAD + title.height + 8.0;
    let p = &m.prefs;
    match page {
        page::GENERAL => {
            y += l.toggle_card(
                y,
                "Start with Windows",
                "Start the app when you sign in",
                m.autostart,
                Action::Autostart,
            )?;
            let options: Vec<_> = settings::INTERVALS
                .iter()
                .map(|(secs, _)| (format!("{}m", secs / 60), Action::Interval(*secs), *secs == m.interval))
                .collect();
            y += l.choice_card(y, "Refresh usage every", "The usage API is rate-limited", &options)?;
            y += l.toggle_card(
                y,
                "Animations",
                "Glow, shake and the refresh spinner",
                p.animations,
                Action::Animations,
            )?;
            y += l.toggle_card(
                y,
                "Simulate a 5-hour limit",
                "On plans without one: a day's share of the week",
                p.simulate_five_hour,
                Action::SimulateFiveHour,
            )?;
            y += language_card(&mut l, y, CARD_H, p)?;
            let options = [("Show".to_string(), Action::ShowWelcome, false)];
            l.buttons_card(y, "Welcome", "What Trayward does, and the settings to start with", &options)?;
        }
        page::TASKBAR => {
            // Lower cards than elsewhere: this page has the most of them, and
            // the displays below need the room.
            const H: f32 = TASKBAR_CARD_H;
            use settings::Place;
            let options = [
                ("Tray".to_string(), Action::Place(Place::Tray), m.place == Place::Tray),
                ("Widgets".to_string(), Action::Place(Place::Widgets), m.place == Place::Widgets),
            ];
            let desc = match (m.place, m.widgets_button, position_fit(m)) {
                // English: the card translates it (the status is translated already).
                (Place::Widgets, false, _) => "Switch on Widgets in Windows first".to_string(),
                (_, _, Some(status)) => {
                    l.desc_style = Some(DescStyle { color: tone_color(pal, status.tone), spin: None });
                    status.text
                }
                _ => "Widgets: on its button, apps keep away".to_string(),
            };
            y += l.choice_card_h(y, H, "Position", &desc, &options)?;
            let options = [
                ("Normal".to_string(), Action::Slim(false), !p.slim),
                ("Slim".to_string(), Action::Slim(true), p.slim),
            ];
            y += l.choice_card_h(y, H, "Display mode", "Slim: sessions on top, limits below in turn", &options)?;
            let turn_label = |s: u8| if s == 0 { "Off".to_string() } else { format!("{s} s") };
            let options: Vec<_> =
                settings::TURN_SECS.iter().map(|&s| (turn_label(s), Action::TurnSecs(s), s == p.turn_secs)).collect();
            y += l.choice_card_h(y, H, "Take turns", "Today's limit with the 5-hour one", &options)?;
            let options = [
                ("Automatic".to_string(), Action::Bars(Bars::Auto), m.bars == Bars::Auto),
                ("Always".to_string(), Action::Bars(Bars::Always), m.bars == Bars::Always),
                ("Never".to_string(), Action::Bars(Bars::Never), m.bars == Bars::Never),
            ];
            y += l.choice_card_h(y, H, "Usage bars", "Automatic: only when there's room", &options)?;
            y += l.toggle_card_h(
                y,
                H,
                "Solid background",
                "Cover taskbar buttons under the widget",
                m.solid,
                Action::Solid,
            )?;
            let options = [
                ("Main".to_string(), Action::Taskbars(Taskbars::Main), m.taskbars == Taskbars::Main),
                ("All".to_string(), Action::Taskbars(Taskbars::All), m.taskbars == Taskbars::All),
                ("Choose".to_string(), Action::Taskbars(Taskbars::Chosen), m.taskbars == Taskbars::Chosen),
            ];
            let desc = if m.more_monitors { "Windows must show taskbars there" } else { "With several displays" };
            y += l.choice_card_h(y, H, "Show on taskbars", desc, &options)?;
            if m.taskbars == Taskbars::Chosen {
                // With many displays the cards get lower (and lose their second
                // line), so all of them fit: the window doesn't scroll.
                // More than fit in one column: two or three side by side.
                let room = HEIGHT - 10.0 - y;
                let fits = |columns: usize| m.displays.len().div_ceil(columns) as f32 * (22.0 + 2.0) <= room;
                let columns = (1..=3).find(|c| fits(*c)).unwrap_or(3);
                let n = m.displays.len().div_ceil(columns) as f32;
                let (h, gap) = if n * (DISPLAY_CARD_H + GAP) > room {
                    ((room / n - 2.0).clamp(22.0, DISPLAY_CARD_H), 2.0)
                } else {
                    (DISPLAY_CARD_H, GAP)
                };
                let full = WIDTH - NAV_W - 2.0 * PAD;
                let col_w = (full - GAP * (columns as f32 - 1.0)) / columns as f32;
                let top = y;
                for (i, (id, name, detail)) in m.displays.iter().enumerate() {
                    let (col, row) = (i % columns, i / columns);
                    l.column = Some((NAV_W + PAD + col as f32 * (col_w + GAP), col_w));
                    let on = m.chosen.contains(id);
                    let detail = if h < 44.0 || columns > 1 { "" } else { detail.as_str() };
                    l.toggle_card_h(top + row as f32 * (h + gap), h, name, detail, on, Action::Display(id.clone()))?;
                }
                l.column = None;
                y = top + n * (h + gap);
            }
            let _ = y;
        }
        page::SYSTEM_MONITOR => {
            use crate::sysmon::{CPU, DISK, GPU, NET, RAM};
            let mon = p.monitor;
            // Off, or one of two ways to show the value.
            let ways = |bit: u8, on: bool, other: bool, a: &str, b: &str| {
                [
                    ("Off".to_string(), Action::MonitorShow(bit, None), !on),
                    (a.to_string(), Action::MonitorShow(bit, Some(false)), on && !other),
                    (b.to_string(), Action::MonitorShow(bit, Some(true)), on && other),
                ]
            };
            let h = DISPLAY_CARD_H;
            let desc = match monitor_fit(m) {
                Some(status) => {
                    l.desc_style = Some(DescStyle { color: tone_color(pal, status.tone), spin: None });
                    status.text
                }
                None => "Your PC's load in the taskbar".to_string(),
            };
            y += l.toggle_card_h(y, h, "System monitor", &desc, mon.on, Action::MonitorOn)?;
            if !mon.on {
                return l.finish();
            }
            y += l.toggle_card_h(y, h, "CPU", "Processor use", mon.cpu, Action::Monitor(CPU))?;
            let options = ways(RAM, mon.ram, mon.ram_gb, "%", "GB");
            y += l.choice_card_h(y, h, "Memory (RAM)", "In use, in percent or GB", &options)?;
            let options = ways(GPU, mon.gpu, mon.gpu_memory, "%", "GB");
            y += l.choice_card_h(y, h, "GPU", "Busiest engine (%) or video memory (GB)", &options)?;
            y += l.toggle_card_h(y, h, "Network", "Sent ↑ and received ↓ per second", mon.net, Action::Monitor(NET))?;
            let options = ways(DISK, mon.disk, mon.disk_rates, "%", "Read/write");
            y += l.choice_card_h(y, h, "Disk", "Busy time (%) or read and write rates", &options)?;
            l.toggle_card_h(
                y,
                DISPLAY_CARD_H,
                "Graphs",
                "The last 30 seconds behind each value",
                mon.graphs,
                Action::MonitorGraphs,
            )?;
        }
        page::SESSIONS => {
            y += hooks_card(&mut l, y, CARD_H, m)?;
            y += l.toggle_card(
                y,
                "Session details",
                "Titles, tokens and cache timers",
                p.transcripts,
                Action::Transcripts,
            )?;
            y += l.toggle_card(y, "Sessions in WSL", "Running WSL distributions only", p.wsl, Action::Wsl)?;
            y += l.toggle_card(
                y,
                "Keep statistics",
                "Even after Claude Code deletes old transcripts",
                p.keep_stats,
                Action::KeepStats,
            )?;
            y += l.toggle_card(
                y,
                "Hide archived sessions",
                "Archived in the extension; shown again when they need you",
                p.hide_archived,
                Action::HideArchived,
            )?;
            let options: Vec<_> = settings::SESSION_POLLS
                .iter()
                .map(|(secs, _)| (format!("{secs}s"), Action::Poll(*secs), *secs == p.session_poll_secs))
                .collect();
            l.choice_card(y, "Check sessions every", "Less often uses less power", &options)?;
        }
        page::NOTIFICATIONS => {
            // Up to seven cards: as high as they fit, at most the usual.
            let n = 6 + usize::from(p.forge);
            let h = ((HEIGHT - 10.0 - y) / n as f32 - GAP).clamp(NOTIFY_CARD_H, CARD_H);
            y +=
                l.toggle_card_h(y, h, "Bubble", "Says which session is done or needs you", p.bubbles, Action::Bubbles)?;
            // With the merge and pull requests extension on.
            if p.forge {
                y += l.toggle_card_h(
                    y,
                    h,
                    "Pipeline bubbles",
                    "When a pipeline ends or a request is merged",
                    p.forge_bubbles,
                    Action::ForgeBubbles,
                )?;
            }
            y += l.sound_card(y, h, "Sound when a session needs you", Kind::NeedsYou, p)?;
            y += l.sound_card(y, h, "Sound when a session is done", Kind::Done, p)?;
            y += l.sound_card(y, h, "Sound when a cache runs out", Kind::Cache, p)?;
            y += volume_card(&mut l, y, h, p)?;
            let now = trayward_core::os::now_ms() / 1000;
            match m.snoozed_until.filter(|u| *u > now) {
                Some(until) => {
                    let text = f(
                        "Snoozed until {0}: no bubbles, sounds or pushes",
                        &[&crate::timefmt::local_time(until, true)],
                    );
                    l.desc_style = Some(DescStyle { color: tone_color(pal, Tone::Info), spin: None });
                    l.buttons_card_h(y, h, "Snooze", &text, &[("Resume".to_string(), Action::Snooze(None), true)])?;
                }
                None => {
                    let buttons: Vec<_> = SNOOZE
                        .iter()
                        .map(|(label, minutes)| (label.to_string(), Action::Snooze(Some(*minutes)), false))
                        .collect();
                    l.buttons_card_h(y, h, "Snooze", "Pause bubbles, sounds and pushes", &buttons)?;
                }
            }
        }
        page::MQTT => {
            // The switch says how the connection is; the card below, where to.
            let status = m
                .mqtt_line
                .clone()
                .unwrap_or_else(|| Status::new(Tone::Plain, t("Limits, sessions and events to your broker")));
            l.desc_style = Some(DescStyle { color: tone_color(pal, status.tone), spin: None });
            let status = status.text;
            y += l.toggle_card(y, "MQTT", &status, p.mqtt, Action::Mqtt)?;
            let saved = p.mqtt_broker.as_deref().and_then(|b| crate::mqtt::parse(b).ok());
            if let Some(Form::Broker { tls }) = form {
                y += broker_form(&mut l, y, m, saved.as_ref(), tls)?;
            } else {
                let desc = p
                    .mqtt_broker
                    .clone()
                    .unwrap_or_else(|| t("None yet: Edit to enter it or paste an address").to_string());
                let tls = saved.as_ref().is_some_and(|b| b.tls);
                let mut options = vec![("Edit".to_string(), Action::Edit(Form::Broker { tls }), true)];
                if p.mqtt_broker.is_some() && p.mqtt {
                    options.push(("Test".to_string(), Action::TestMqtt, false));
                }
                if p.mqtt_broker.is_some() {
                    options.push(("Remove".to_string(), Action::RemoveBroker, false));
                }
                y += l.buttons_below_card(y, "Broker", &desc, &options)?;
            }
            let note = l.g.wrapped(
                t("Edit: the broker as Home Assistant's MQTT settings show it (host, port, user name, password). Or copy mqtt://user:password@host (mqtts:// for TLS) and Paste. The password is kept encrypted for your Windows account. Home Assistant finds the entities by itself (MQTT discovery). Only names and states go out, no prompts."),
                12.0,
                NORMAL,
                WIDTH - x - PAD - 8.0,
            )?;
            // Below the form only when there's room.
            if let (Some(c), true) = (c, y + 8.0 + note.height <= HEIGHT - 8.0) {
                c.text(&note, x + 4.0, y + 8.0, pal.text_dim);
            }
        }
        page::MAILBOX => {
            y += l.toggle_card(
                y,
                "Mailbox",
                "Mail between Claude sessions in a shared folder",
                p.mailbox,
                Action::Mailbox,
            )?;
            if p.mailbox {
                // How the folder stands: looked for (a turning arrow), in use (a
                // green tick), or missing (yellow, with how to set it).
                let (desc, style) = match (&m.mailbox_note, &m.mailbox_folder) {
                    (Some(note), _) => (note.clone(), DescStyle { color: pal.warn, spin: None }),
                    (None, folder) => {
                        let line = folder.status();
                        let spin =
                            matches!(folder, trayward_core::mailbox::Folder::Searching).then_some(m.mailbox_spin);
                        (line.text, DescStyle { color: tone_color(pal, line.tone), spin })
                    }
                };
                let mut options = vec![("Paste".to_string(), Action::PasteMailbox, false)];
                if p.mailbox_dir.is_some() {
                    options.push(("Find it".to_string(), Action::FindMailbox, false));
                }
                l.desc_style = Some(style);
                y += l.buttons_card(y, "Folder", &desc, &options)?;
                if !m.mailbox_inboxes.is_empty() {
                    y = inbox_list(&mut l, &m.mailbox_inboxes, x, y)?;
                }
            }
            let note = l.g.wrapped(
                t("For sessions that can't message each other, like one in Windows and one in WSL: they leave Markdown messages in each other's inbox folders. The flyout shows what's unread and what was handled; Trayward only reads the folder."),
                12.0,
                NORMAL,
                WIDTH - x - PAD - 8.0,
            )?;
            // Below the inboxes when there's room.
            if let (Some(c), true) = (c, y + 8.0 + note.height <= HEIGHT - 8.0) {
                c.text(&note, x + 4.0, y + 8.0, pal.text_dim);
            }
        }
        page::OWN_EXTENSIONS if shown_options(m, form).is_some() => {
            if let Some((e, file)) = shown_options(m, form) {
                extension_options(&mut l, e, file, y)?;
            }
        }
        page::OWN_EXTENSIONS => {
            // Switched on and off on the Extensions page only; here, what's found.
            const H: f32 = COMPACT_CARD_H;
            let snap = &m.extensions;
            let intro = l.g.wrapped(
                t("Programs of your own show what they do in the tooltip and the flyout: each writes a JSON file into this folder. Trayward only reads it; nothing in it is run, opened or sent anywhere."),
                12.0,
                NORMAL,
                WIDTH - x - PAD - 8.0,
            )?;
            if let Some(c) = c {
                c.text(&intro, x + 4.0, y, pal.text_dim);
            }
            y += intro.height + 12.0;
            let line = snap.folder_status();
            if line.tone != Tone::Plain {
                l.desc_style = Some(DescStyle { color: tone_color(pal, line.tone), spin: None });
            }
            let desc = line.text;
            let open = [("Open".to_string(), Action::ExtensionsFolder, false)];
            y += l.buttons_card(y, "Extensions folder", &desc, &open)?;
            // Each extension found: its switch by its id (a new one is off), or what's wrong with its file.
            for file in &snap.files {
                l.verbatim = true;
                y += match &file.read {
                    Ok(e) => {
                        let desc = file.detail();
                        let on = p.extensions_on.contains(&e.id);
                        // Its options, if it has any, open with a button beside its card.
                        let edit = Action::Edit(Form::ExtensionOptions(e.key()));
                        let button = if e.options.is_empty() { None } else { Some(l.button_w("Options", &edit)?) };
                        let (left, w) = (NAV_W + PAD, WIDTH - NAV_W - 2.0 * PAD);
                        l.column = button.map(|bw| (left, w - bw - BUTTON_SPACE));
                        let used = l.toggle_card_h(y, H, &e.label, &desc, on, Action::Extension(e.id.clone()))?;
                        l.column = None;
                        if button.is_some() {
                            l.button(left + w, true, y + H / 2.0, "Options", false, edit)?;
                        }
                        used
                    }
                    Err(why) => {
                        l.desc_style = Some(DescStyle { color: pal.crit, spin: None });
                        l.card(y, H, &file.name, why, false, 0.0)?;
                        H + GAP
                    }
                };
            }
            if snap.files.is_empty() {
                let note = l.g.wrapped(
                    t("No extension files found yet. The page's \"?\" has the format, and an example."),
                    12.0,
                    NORMAL,
                    WIDTH - x - PAD - 8.0,
                )?;
                if let (Some(c), true) = (c, y + 8.0 + note.height <= HEIGHT - 8.0) {
                    c.text(&note, x + 4.0, y + 8.0, pal.text_dim);
                }
            }
        }
        page::ABOUT => {
            // One card more while another copy starts with Windows: lower, so the note still fits.
            let h = if m.installed_dir.is_some() { ABOUT_CARD_H - 8.0 } else { ABOUT_CARD_H };
            let version = crate::app::VERSION;
            // "Version … is out" (blue), or how the check went.
            l.desc_style = Some(DescStyle { color: tone_color(pal, m.update_status.tone), spin: None });
            let desc = m.update_status.text.clone();
            let mut options = Vec::new();
            if let Some(u) = &m.update {
                let page = Action::Open(u.url.clone());
                if m.update_offered {
                    options.push(("Update".to_string(), Action::UpdateNow, true));
                    options.push(("What's new".to_string(), page, false));
                } else {
                    options.push(("Download".to_string(), page, true));
                }
            }
            options.push(("Check now".to_string(), Action::CheckNow, false));
            y += l.buttons_card_h(y, h, &format!("Trayward {version}"), &desc, &options)?;
            let title = "Check for updates";
            y += if m.update_offered {
                let choice = |label: &str, check: bool, install: bool| {
                    let chosen = p.update_check == check && (p.update_install == install || !check);
                    (label.to_string(), Action::Updates { check, install }, chosen)
                };
                let options =
                    [choice("Off", false, false), choice("Tell me", true, false), choice("Install", true, true)];
                l.choice_card_h(y, h, title, "Once a day, on GitHub", &options)?
            } else {
                // Installed by something else, say: why it only tells.
                let desc = "Once a day, asks GitHub for the newest release";
                let desc = m.update_why_not.as_ref().map_or(t(desc).to_string(), |why| format!("{} · {why}", t(desc)));
                l.toggle_card_h(y, h, title, &desc, p.update_check, Action::UpdateCheck)?
            };
            // The exe's folder (a long one shows in full on hover); Open selects the exe in it.
            let options = [("Open".to_string(), Action::ShowExe, false)];
            y += l.buttons_card_h(y, h, "Location", &m.exe_dir, &options)?;
            // Another copy starts with Windows: this one is a build or a download that's tried out.
            if let Some(dir) = &m.installed_dir {
                let options = [
                    ("Switch".to_string(), Action::SwitchCopy, true),
                    ("Open".to_string(), Action::ShowInstalled, false),
                ];
                y += l.buttons_card_h(y, h, "Starts with Windows", dir, &options)?;
            }
            y += log_card(&mut l, y, h, m)?;
            let repo = crate::update::REPO_URL;
            let options = [("Open".to_string(), Action::Open(AUTHOR_URL.into()), false)];
            y += l.buttons_card_h(y, h, &crate::i18n::f("Made by {0}", &[&AUTHOR]), "github.com/TheDelta", &options)?;
            let options = [
                ("Open".to_string(), Action::Open(repo.into()), false),
                ("Report a problem".to_string(), Action::Open(format!("{repo}/issues/new/choose")), false),
                // The licenses of the crates this version is built from, with its release.
                ("Licenses".to_string(), Action::Open(crate::update::licenses_url(crate::app::VERSION)), false),
            ];
            y += l.buttons_card_h(y, h, "Source code", "On GitHub · MIT license", &options)?;
            let note = l.g.wrapped(
                t("Trayward is an independent project: not made by, affiliated with or endorsed by Anthropic, OpenAI, GitHub, Microsoft, GitLab or anyone else whose products it works with. Claude, Codex, Copilot and all other names and logos are trademarks of their owners."),
                12.0,
                NORMAL,
                WIDTH - x - PAD - 8.0,
            )?;
            debug_assert!(y + 8.0 + note.height <= HEIGHT, "the note is cut off");
            if let Some(c) = c {
                c.text(&note, x + 4.0, y + 8.0, pal.text_dim);
            }
        }
        page::FORGE => {
            const H: f32 = COMPACT_CARD_H;
            let tools = &m.forge_tools;
            let line = forge_status(p.forge, tools);
            l.desc_style = Some(DescStyle { color: tone_color(pal, line.tone), spin: None });
            y += l.toggle_card_h(y, H, "Merge and pull requests", &line.text, p.forge, Action::Forge)?;
            // In the flyout, as bubbles, or both.
            let shows = |label: &str, flyout: bool, bubbles: bool| {
                let chosen = p.forge_flyout == flyout && p.forge_bubbles == bubbles;
                (label.to_string(), Action::ForgeShows { flyout, bubbles }, chosen)
            };
            let options = [shows("Both", true, true), shows("Flyout", true, false), shows("Bubbles", false, true)];
            y += l.choice_card_h(y, H, "Where it shows", "Merge requests and pipelines", &options)?;
            // The two tools: there or not.
            for (forge, tool) in [(crate::forge::Forge::GitLab, &tools.glab), (crate::forge::Forge::GitHub, &tools.gh)]
            {
                let status = tool_status(forge, tool);
                l.desc_style = Some(DescStyle { color: tone_color(pal, status.tone), spin: None });
                l.card(y, H, crate::forge::program(forge), &status.text, false, 0.0)?;
                y += H + GAP;
            }
            // Each host: which login is used there, and Trayward's own token for it.
            let now = crate::win::now_ms() / 1000;
            for (forge, host) in host_rows(tools, HOST_ROWS) {
                let status = match &m.forge_note {
                    Some((name, note)) if *name == host.name => note.clone(),
                    _ => host_status(forge, &host, tools, now),
                };
                let mut buttons =
                    vec![("Paste token".to_string(), Action::PasteToken(forge, host.name.clone()), false)];
                if host.token {
                    buttons.push(("Remove".to_string(), Action::RemoveToken(forge, host.name.clone()), false));
                }
                l.desc_style = Some(DescStyle { color: tone_color(pal, status.tone), spin: None });
                // The host's name as it is, not translated; its "?" says which token it needs.
                l.verbatim = true;
                l.help_topic = Some(match forge {
                    crate::forge::Forge::GitLab => "GitLab token",
                    crate::forge::Forge::GitHub => "GitHub token",
                });
                y += l.buttons_card_h(y, H, &host.name, &status.text, &buttons)?;
            }
        }
        page::AWAY => {
            // The service's priorities (ntfy's, Gotify's): a card of their own while it's the saved one.
            let priorities = p.push.as_ref().map(crate::push::Config::service).filter(|s| s.priorities().is_some());
            // Lower cards than elsewhere: six of them (seven with the priorities), and the note under them.
            let h = if priorities.is_some() { PRIORITY_AWAY_CARD_H } else { AWAY_CARD_H };
            y += l.toggle_card_h(
                y,
                h,
                "Away mode",
                "While you're away, notifications go to your phone too",
                p.away,
                Action::Away,
            )?;
            if form == Some(Form::AwayMinutes) {
                y += away_minutes_form(&mut l, y, p.away_minutes)?;
            } else {
                let mut options: Vec<_> = settings::AWAY_MINUTES
                    .iter()
                    .map(|&m| (format!("{m}m"), Action::AwayAfter(m), m == p.away_minutes))
                    .collect();
                // Any other time: Custom shows it ("45m…"), and a click edits it again.
                let custom = !settings::AWAY_MINUTES.contains(&p.away_minutes);
                let label = if custom { format!("{}m…", p.away_minutes) } else { "Custom".to_string() };
                options.push((label, Action::Edit(Form::AwayMinutes), custom));
                let desc = if p.away_minutes == 0 {
                    l.desc_style = Some(DescStyle { color: tone_color(pal, Tone::Info), spin: None });
                    "0: always, even at the PC"
                } else {
                    "Without mouse or keyboard"
                };
                y += l.choice_card_h(y, h, "Away after", desc, &options)?;
            }
            let target = p.push.as_ref();
            let (desc, tone) = match (&m.push_status, target) {
                (Some(s), _) => (s.text.clone(), s.tone),
                // Plain http://: allowed, with a warning.
                (None, Some(c)) if c.insecure() => (
                    f(
                        "{0} · Potentially insecure (http://): use it only on a trusted local network",
                        &[&crate::push::describe(c)],
                    ),
                    Tone::Warn,
                ),
                (None, Some(c)) => (crate::push::describe(c), Tone::Plain),
                (None, None) => (t("None yet: Edit to pick a service or paste an address").to_string(), Tone::Plain),
            };
            l.desc_style = Some(DescStyle { color: tone_color(pal, tone), spin: None });
            if let Some(Form::Push { service }) = form {
                y += push_form(&mut l, y, &desc, service, target)?;
            } else {
                let service = target.map_or(crate::push::Service::Ntfy, crate::push::Config::service);
                let mut options = vec![("Edit".to_string(), Action::Edit(Form::Push { service }), true)];
                if target.is_some() {
                    options.push(("Test".to_string(), Action::TestPush, false));
                    options.push(("Remove".to_string(), Action::RemovePush, false));
                }
                y += l.buttons_below_card(y, "Push service", &desc, &options)?;
            }
            // While the service's form is open, the switches that no longer fit under it wait.
            let room = |y: f32| form.is_none() || y + h <= HEIGHT - 8.0;
            if let Some(service) = priorities.filter(|_| room(y)) {
                y += priority_card(&mut l, y, h, service, p)?;
            }
            if room(y) {
                y += l.toggle_card_h(
                    y,
                    h,
                    "Notify when done",
                    "A session finished its turn",
                    p.away_done,
                    Action::AwayDone,
                )?;
            }
            if room(y) {
                y += l.toggle_card_h(
                    y,
                    h,
                    "Notify when a cache runs out",
                    "A session waiting for you, in its cache's last minutes",
                    p.away_cache,
                    Action::AwayCache,
                )?;
            }
            if room(y) {
                // Off: what it does. On: a warning, in yellow: what a reply can hold, and where it
                // goes (on ntfy.sh's open topics, anyone who knows the topic reads along).
                let desc = if !p.away_reply {
                    "Adds what the agent wrote last to its pushes"
                } else {
                    l.desc_style = Some(DescStyle { color: tone_color(pal, Tone::Warn), spin: None });
                    if target.is_some_and(crate::push::Config::public) {
                        "Goes to ntfy.sh too: anyone who knows your topic can read it"
                    } else {
                        "Replies can hold code, paths and secrets: they go to your push service too"
                    }
                };
                y += l.toggle_card_h(y, h, "Include the last reply", desc, p.away_reply, Action::AwayReply)?;
            }
            let note = if p.away_reply {
                t(
                    "ntfy, Gotify, a Discord or Slack webhook, or any https:// address that takes JSON (http:// only on a trusted local network). The session's name, its state and its last reply go out.",
                )
            } else {
                t(
                    "ntfy, Gotify, a Discord or Slack webhook, or any https:// address that takes JSON (http:// only on a trusted local network). Only the session's name and state go out.",
                )
            };
            let note = l.g.wrapped(note, 12.0, NORMAL, WIDTH - x - PAD - 8.0)?;
            if let (Some(c), true) = (c, y + 8.0 + note.height <= HEIGHT - 8.0) {
                c.text(&note, x + 4.0, y + 8.0, pal.text_dim);
            }
        }
        page::PROVIDERS => {
            // Always on: a card without a switch.
            // Lower cards than elsewhere: up to seven of them.
            const H: f32 = PROVIDERS_CARD_H;
            let desc = if m.claude_found {
                "Always on: limits, sessions and statistics"
            } else {
                "Not used on this PC yet (no ~/.claude)"
            };
            l.card(y, H, "Claude Code", desc, false, 0.0)?;
            y += H + GAP;
            let desc = if m.fable_found {
                "Its own share of the weekly limit, under Weekly"
            } else {
                "Shown when your plan has one"
            };
            y += l.toggle_card_h(y, H, "Fable limit", desc, p.fable, Action::Fable)?;
            let desc = if m.codex_found {
                "OpenAI's Codex CLI: its limits and sessions"
            } else {
                "OpenAI's Codex CLI: not used on this PC yet (no ~/.codex)"
            };
            y += l.toggle_card_h(y, H, "Codex", desc, p.codex, Action::Codex)?;
            if p.codex {
                let desc = match &m.codex_error {
                    Some(why) if p.codex_ask => {
                        l.desc_style = Some(DescStyle { color: pal.crit, spin: None });
                        why.as_str()
                    }
                    _ => "Asks OpenAI through Codex, with its login",
                };
                y += l.toggle_card_h(y, H, "Current Codex limits", desc, p.codex_ask, Action::CodexAsk)?;
                y += codex_hooks_card(&mut l, y, H, m)?;
                use settings::Shown;
                let options = [
                    ("All".to_string(), Action::Shows(Shown::Both), p.taskbar_shows == Shown::Both),
                    ("Claude".to_string(), Action::Shows(Shown::Claude), p.taskbar_shows == Shown::Claude),
                    ("Codex".to_string(), Action::Shows(Shown::Codex), p.taskbar_shows == Shown::Codex),
                ];
                y += l.choice_card_h(y, H, "In the taskbar", "Whose limits the widget shows", &options)?;
            }
            let (sessions, limit) = (p.copilot, p.copilot && p.copilot_limit);
            let options = [
                ("Off".to_string(), Action::Copilot(false, false), !sessions),
                ("Sessions".to_string(), Action::Copilot(true, false), sessions && !limit),
                ("With limit".to_string(), Action::Copilot(true, true), limit),
            ];
            let desc = match &m.copilot_error {
                Some(why) if limit => {
                    l.desc_style = Some(DescStyle { color: pal.crit, spin: None });
                    why.as_str()
                }
                _ if m.copilot_found => "Its agent's sessions; the limit through gh",
                _ => "Not used on this PC yet (no ~/.copilot)",
            };
            y += l.choice_card_h(y, H, "Copilot", desc, &options)?;
            let note = l.g.wrapped(
                t("Codex and Copilot are read from their own files, without signing in. Copilot's limit and merge requests are asked through gh and glab."),
                12.0,
                NORMAL,
                WIDTH - x - PAD - 8.0,
            )?;
            // With every card shown there's no room for it: the cards say enough.
            if y + 8.0 + note.height <= HEIGHT - 8.0 {
                if let Some(c) = c {
                    c.text(&note, x + 4.0, y + 8.0, pal.text_dim);
                }
            }
        }
        page::EXTENSIONS => {
            // Each optional feature: its switch; while on, its page or its part of the settings.
            const H: f32 = EXTENSION_CARD_H;
            let mon = p.monitor.on;
            y += l.toggle_card_h(y, H, "System monitor", "Your PC's load in the taskbar", mon, Action::MonitorOn)?;
            // How its two tools stand: there or not, and (switched on) logged in or not.
            let tools = forge_status(p.forge, &m.forge_tools);
            l.desc_style = Some(DescStyle { color: tone_color(pal, tools.tone), spin: None });
            y += l.toggle_card_h(y, H, "Merge and pull requests", &tools.text, p.forge, Action::Forge)?;
            // How git and GnuPG stand: there or not, and (switched on) whether there's a key to watch.
            let gpg = gpg_status(p.gpg_timer, m.gpg_check);
            l.desc_style = Some(DescStyle { color: tone_color(pal, gpg.tone), spin: None });
            y += l.toggle_card_h(y, H, "GPG key timer", &gpg.text, p.gpg_timer, Action::GpgTimer)?;
            // It reads the transcripts: without Session details it has nothing to show.
            let desc = if p.transcripts {
                "What a session's agent writes, as it writes it"
            } else {
                l.desc_style = Some(DescStyle { color: tone_color(pal, Tone::Warn), spin: None });
                "Needs Session details on (Sessions page)"
            };
            y += l.toggle_card_h(y, H, "Live view", desc, p.live_view, Action::LiveView)?;
            y += l.toggle_card_h(
                y,
                H,
                "Away mode",
                "While you're away, notifications go to your phone too",
                p.away,
                Action::Away,
            )?;
            y += l.toggle_card_h(y, H, "MQTT", "Limits, sessions and events to your broker", p.mqtt, Action::Mqtt)?;
            y += l.toggle_card_h(
                y,
                H,
                "Mailbox",
                "Mail between Claude sessions in a shared folder",
                p.mailbox,
                Action::Mailbox,
            )?;
            // Off: what it is. On: a warning, in yellow: what the phones see.
            let desc = if p.web_companion {
                l.desc_style = Some(DescStyle { color: tone_color(pal, Tone::Warn), spin: None });
                "On: your paired phones see your sessions and what agents write"
            } else {
                "Limits, sessions and live views on your phone; early, for a secured network only"
            };
            y += l.toggle_card_h(y, H, "Web companion (experimental)", desc, p.web_companion, Action::WebCompanion)?;
            y += l.toggle_card_h(
                y,
                H,
                "Your custom extensions",
                "What your own programs report, through JSON files",
                p.own_extensions,
                Action::OwnExtensions,
            )?;
            let on = p.ci_addon && p.own_extensions;
            let ci = m.ci_addon.status(on);
            l.desc_style = Some(DescStyle { color: tone_color(pal, ci.tone), spin: None });
            l.toggle_card_h(y, H, "CI runners and pipelines", &ci.text, on, Action::CiAddon)?;
        }
        page::WEB => super::web::page(&mut l, m, y, form)?,
        page::LIMITS => {
            let label = |v: u8| if v == 0 { "Off".to_string() } else { format!("{v} %") };
            let options: Vec<_> =
                settings::WARN_WEEKLY.iter().map(|&v| (label(v), Action::WarnWeekly(v), v == p.warn_weekly)).collect();
            // Lower cards than elsewhere: this page has the most of them.
            const H: f32 = COMPACT_CARD_H;
            y += l.choice_card_h(y, H, "Weekly limit", "A bubble at this level, and again at 95 %", &options)?;
            let options: Vec<_> = settings::WARN_FIVE_HOUR
                .iter()
                .map(|&v| (label(v), Action::WarnFiveHour(v), v == p.warn_five_hour))
                .collect();
            y += l.choice_card_h(y, H, "5-hour limit", "A bubble at this level", &options)?;
            let editing = form == Some(Form::DayBudgets);
            if editing {
                y += day_budgets_form(&mut l, y, p.day_budgets, m.week_plan.as_ref())?;
            } else {
                y += daily_budget_card(&mut l, y, H, p, m.week_plan)?;
            }
            // While the sizes are edited, the cards that no longer fit under them wait.
            let room = |y: f32| !editing || y + H <= HEIGHT - 8.0;
            use crate::flyout::WeekBar;
            let options = [
                ("Days".to_string(), Action::WeekBar(WeekBar::Days), p.week_bar == WeekBar::Days),
                ("Budgets".to_string(), Action::WeekBar(WeekBar::Budgets), p.week_bar == WeekBar::Budgets),
            ];
            if room(y) {
                y += l.choice_card_h(
                    y,
                    H,
                    "Weekly bar",
                    "Each day's use of its budget, or the budgets' sizes",
                    &options,
                )?;
            }
            if room(y) {
                y += l.toggle_card_h(
                    y,
                    H,
                    "Pace",
                    "A bubble when your pace would use up the week before it resets",
                    p.warn_pace,
                    Action::WarnPace,
                )?;
            }
            let options: Vec<_> = settings::COUNTDOWN_AT
                .iter()
                .map(|&v| {
                    (if v == 100 { "Full".to_string() } else { label(v) }, Action::CountdownAt(v), v == p.countdown_at)
                })
                .collect();
            if room(y) {
                y += l.choice_card_h(y, H, "Countdown", "Time until the reset instead of %, from", &options)?;
            }
            if room(y) {
                y += l.toggle_card_h(
                    y,
                    H,
                    "Free again",
                    "A bubble when a limit that was at 80 % or more resets",
                    p.notify_free,
                    Action::NotifyFree,
                )?;
            }
            if room(y) {
                l.toggle_card_h(
                    y,
                    H,
                    "Weekly summary",
                    "A bubble on Monday morning about last week",
                    p.week_summary,
                    Action::WeekSummary,
                )?;
            }
        }
        _ => {}
    }
    l.finish()
}

/// The Claude Code hooks card (Sessions, Welcome), `h` high: the hooks, and why they
/// wouldn't work.
pub(super) fn hooks_card(l: &mut Layout, y: f32, h: f32, m: &Model) -> Result<f32> {
    let warn = l.pal.warn;
    let desc = match m.tracking {
        tracking::State::Outdated => {
            l.desc_style = Some(DescStyle { color: warn, spin: None });
            "Needs repair: switch on to fix"
        }
        // Windows keeps other programs' messages away from one run as administrator.
        tracking::State::On if m.elevated => {
            l.desc_style = Some(DescStyle { color: warn, spin: None });
            "Can't arrive: Trayward runs as administrator"
        }
        _ => "Instant feedback: session changes, agent counts",
    };
    l.toggle_card_h(y, h, "Claude Code hooks", desc, m.tracking == tracking::State::On, Action::Hooks)
}

/// The Codex hooks card (Providers), `h` high: the hooks, and what they still need.
fn codex_hooks_card(l: &mut Layout, y: f32, h: f32, m: &Model) -> Result<f32> {
    let desc = match m.codex_hooks {
        Hooks { state: tracking::State::Outdated, .. } => Err("Needs repair: switch on to fix"),
        Hooks { state: tracking::State::On, .. } if m.elevated => Err("Can't arrive: Trayward runs as administrator"),
        Hooks { state: tracking::State::On, trusted: false } => Err("Enter /hooks in Codex and trust them"),
        _ => Ok("Instant feedback, and when it needs your approval"),
    };
    if desc.is_err() {
        l.desc_style = Some(DescStyle { color: l.pal.warn, spin: None });
    }
    let (Ok(desc) | Err(desc)) = desc;
    l.toggle_card_h(y, h, "Codex hooks", desc, m.codex_hooks.state == tracking::State::On, Action::CodexHooks)
}

/// The Volume card (Notifications, Welcome), `h` high. Mute is one of the choices: a
/// volume picked turns sounds on again.
pub(super) fn volume_card(l: &mut Layout, y: f32, h: f32, p: &settings::Prefs) -> Result<f32> {
    let mut options = vec![("Mute".to_string(), Action::Mute, p.muted)];
    options.extend(
        settings::VOLUMES.iter().map(|(v, label)| (label.to_string(), Action::Volume(*v), !p.muted && *v == p.volume)),
    );
    let desc = if p.muted {
        l.desc_style = Some(DescStyle { color: tone_color(&l.pal, Tone::Info), spin: None });
        "Muted: no sounds until you pick a volume"
    } else {
        "For the built-in sounds"
    };
    l.choice_card_h(y, h, "Volume", desc, &options)
}

/// The extension whose options `form` shows, and its file's name; none when it's gone or offers
/// none any more.
fn shown_options(m: &Model, form: Option<Form>) -> Option<(&crate::extensions::Extension, &str)> {
    let Some(Form::ExtensionOptions(key)) = form else { return None };
    let files = m.extensions.files.iter();
    files
        .filter_map(|f| Some((f.read.as_ref().ok()?, f.name.as_str())))
        .find(|(e, _)| e.key() == key && !e.options.is_empty())
}

/// An extension's options, in place of its page's cards: whose they are with Back, then a card
/// each, a switch or a drop-down list. All their texts are the file's: as written.
fn extension_options(l: &mut Layout, e: &crate::extensions::Extension, file: &str, mut y: f32) -> Result<()> {
    use crate::extensions::options::{Kind, Pick};
    const H: f32 = COMPACT_CARD_H;
    l.verbatim = true;
    y += l.buttons_card_h(
        y,
        H,
        &e.label,
        &format!("{} · {file}", e.id),
        &[("Back".to_string(), Action::CancelForm, false)],
    )?;
    for (i, o) in e.options.iter().enumerate() {
        let action = |pick| Action::PickOption(e.id.clone(), o.id.clone(), pick);
        l.verbatim = true;
        y += match &o.kind {
            Kind::Switch(on) => l.toggle_card_h(y, H, &o.label, &o.description, *on, action(Pick::On(!on)))?,
            Kind::Choice { choices, value } => {
                let list: Vec<_> = choices
                    .iter()
                    .map(|c| (c.label.clone(), action(Pick::Value(c.value.clone())), c.value == *value))
                    .collect();
                l.select_card_h(y, H, &o.label, &o.description, Select::ExtensionOption(i), &list)?
            }
        };
    }
    let note = l.g.wrapped(
        t("Your program follows what you pick here at its next update."),
        12.0,
        NORMAL,
        WIDTH - NAV_W - 2.0 * PAD - 8.0,
    )?;
    if let (Some(c), true) = (l.c, y + 8.0 + note.height <= HEIGHT - 8.0) {
        c.text(&note, NAV_W + PAD + 4.0, y + 8.0, l.pal.text_dim);
    }
    Ok(())
}

/// The Language card (General, Welcome), `h` high: the languages in their own names.
pub(super) fn language_card(l: &mut Layout, y: f32, h: f32, p: &settings::Prefs) -> Result<f32> {
    use crate::i18n::Choice;
    let options = [
        ("System".to_string(), Action::Language(Choice::System), p.language == Choice::System),
        ("English".to_string(), Action::Language(Choice::English), p.language == Choice::English),
        ("Deutsch".to_string(), Action::Language(Choice::German), p.language == Choice::German),
    ];
    l.select_card_h(y, h, "Language", "System: Windows' display language", Select::Language, &options)
}

/// The Log card (About): how much is logged, and Open, which shows the file. A list instead of joined
/// segments: next to Open they'd leave the file's path no room.
fn log_card(l: &mut Layout, y: f32, h: f32, m: &Model) -> Result<f32> {
    use crate::log::Level;
    let options = Level::ALL.map(|level| {
        let name = match level {
            Level::Off => "Off",
            Level::Errors => "Errors",
            Level::Info => "Info",
            Level::Debug => "Debug",
        };
        (name.to_string(), Action::LogLevel(level), m.prefs.log == level)
    });
    // The path only when it isn't the folder the Location card shows.
    let desc = match m.log_file.as_deref() {
        Some(file) if std::path::Path::new(file).parent() == Some(std::path::Path::new(&m.exe_dir)) => {
            "In trayward.log, next to trayward.exe"
        }
        Some(file) => file,
        None => {
            l.desc_style = Some(DescStyle { color: tone_color(&l.pal, Tone::Warn), spin: None });
            "No folder it can be written to"
        }
    };
    let open = m.log_file.as_ref().map(|_| ("Open".to_string(), Action::OpenLog, false));
    l.select_and_button_card(y, h, "Log", desc, Select::Log, &options, open)
}

/// The Away page's card with a push service's priority for each kind of push: a
/// drop-down list each for "needs you", "done" and "cache runs out", Default (none
/// sent) and then the priorities the service takes.
fn priority_card(l: &mut Layout, y: f32, h: f32, service: Service, p: &settings::Prefs) -> Result<f32> {
    let lists = settings::Away::ALL.map(|kind| {
        let chosen = p.priorities.get(service, kind);
        let mut options = vec![("Default".to_string(), Action::Priority(service, kind, None), chosen.is_none())];
        options.extend(
            service
                .priorities()
                .into_iter()
                .flatten()
                .map(|n| (priority_label(service, n), Action::Priority(service, kind, Some(n)), chosen == Some(n))),
        );
        (kind.label(), Select::Priority(service, kind), options)
    });
    l.selects_card(y, h, service.priority_title().unwrap_or_default(), "", &lists)
}

/// A priority as its drop-down list shows it ([`Service::priority_name`]): Gotify's as numbers.
fn priority_label(service: Service, n: u8) -> String {
    service.priority_name(n).map_or_else(|| n.to_string(), str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};
    use crate::settings::{Prefs, SoundChoice};
    use crate::settings_window::layout::inside;
    use crate::settings_window::tests::{model, short};
    use crate::settings_window::{Field, InboxRow, SAME_SOUND};

    /// Texts of the settings that read the same in German.
    const SAME_IN_GERMAN: &[&str] = &[
        "System",
        "English",
        "Deutsch",
        "MQTT",
        "glab",
        "gh",
        "Flyout",
        "Claude",
        "Claude Code",
        "Codex",
        "Copilot",
        "GB",
        "%",
        "github.com/TheDelta",
    ];

    /// A newer release: the sidebar's About says so to screen readers (its dot says it on
    /// screen), whichever page shows; nothing without one, or with it skipped.
    #[test]
    fn about_says_a_newer_release_is_out() {
        i18n::set(Choice::English);
        let about = |m: &Model, page: usize| {
            let hits = render(None, m, page, None, None, None, None).unwrap().hits;
            hits.into_iter().find(|h| h.action == Action::Page(page::ABOUT)).unwrap().desc.help
        };
        for page in [page::GENERAL, page::ABOUT] {
            assert_eq!(about(&model(), page), "Version 0.12.0 is out");
            assert_eq!(about(&Model { update: None, update_new: false, ..model() }, page), "");
            assert_eq!(about(&Model { update_new: false, ..model() }, page), "");
        }
    }

    /// Extensions: the live view's switch, off by default, says it needs Session details while
    /// those are off; it fits with every other switch on the page.
    #[test]
    fn the_live_view_switch_says_what_it_needs() {
        i18n::set(Choice::English);
        let switch = |transcripts: bool| {
            let m = Model { prefs: Prefs { transcripts, ..model().prefs }, ..model() };
            let drawn = render(None, &m, page::EXTENSIONS, None, None, None, None).unwrap();
            let hit = drawn.hits.iter().find(|h| h.action == Action::LiveView).expect("the switch is shown").clone();
            assert!(hit.y + hit.h <= HEIGHT);
            (hit.desc.help, hit.desc.state)
        };
        assert_eq!(switch(true), ("What a session's agent writes, as it writes it".into(), Some(false)));
        assert_eq!(switch(false).0, "Needs Session details on (Sessions page)");
        assert!(!Prefs::defaults().live_view);
    }

    /// Away: the reply's switch says what it does while it's off, and warns in yellow while it's
    /// on: what a reply can hold, or that an open ntfy.sh topic can be read by anyone who knows it.
    #[test]
    fn the_reply_switch_says_where_it_goes() {
        let help = |push: &str| {
            let prefs = Prefs { push: crate::push::Config::from_address(push), away_reply: true, ..model().prefs };
            let m = Model { prefs, ..model() };
            let drawn = render(None, &m, page::AWAY, None, None, None, None).unwrap();
            let hit = drawn.hits.iter().find(|h| h.action == Action::AwayReply).expect("the switch is shown");
            assert!(hit.y + hit.h <= HEIGHT);
            hit.desc.help.clone()
        };
        assert_eq!(help("https://ntfy.sh/my-phone"), "Goes to ntfy.sh too: anyone who knows your topic can read it");
        let off = Model { prefs: Prefs { away_reply: false, ..model().prefs }, ..model() };
        let drawn = render(None, &off, page::AWAY, None, None, None, None).unwrap();
        let hit = drawn.hits.iter().find(|h| h.action == Action::AwayReply).expect("the switch is shown");
        assert_eq!(hit.desc.help, "Adds what the agent wrote last to its pushes");
        assert_eq!(
            help("https://ntfy.example.org/alerts"),
            "Replies can hold code, paths and secrets: they go to your push service too"
        );
        assert_eq!(
            help("https://hooks.slack.com/services/a"),
            "Replies can hold code, paths and secrets: they go to your push service too"
        );
        let protected = crate::push::Config::Ntfy {
            server: crate::push::NTFY_SERVER.into(),
            topic: "t".into(),
            token: Some("tk_1".into()),
        };
        assert!(!protected.public() && crate::push::Config::from_address("https://ntfy.sh/t").unwrap().public());
    }

    /// Away: a service's priorities show only while it's the push service (ntfy's for ntfy,
    /// Gotify's for Gotify), three drop-down lists named for their kind, and the page still
    /// fits, with each list open too. `chosen`: the kinds' priorities set; `named`: the
    /// lists' names and values in English; `options`: how many each list has.
    fn check_priorities(
        config: crate::push::Config,
        chosen: [Option<u8>; 3],
        named: [(&str, &str); 3],
        options: usize,
    ) {
        use crate::settings::Away;
        use crate::settings_window::layout::Hit;
        let service = config.service();
        let range = service.priorities().unwrap();
        // The lists of this service, and of no other.
        let lists = |hits: &[Hit]| -> Vec<Hit> {
            let lists: Vec<Hit> =
                hits.iter().filter(|h| matches!(h.action, Action::Select(Select::Priority(..)))).cloned().collect();
            assert!(lists.iter().all(|h| matches!(h.action, Action::Select(Select::Priority(s, _)) if s == service)));
            lists
        };
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            let mut prefs = Prefs { push: Some(config.clone()), away_reply: true, ..model().prefs };
            for (kind, p) in Away::ALL.into_iter().zip(chosen) {
                prefs.priorities.set(service, kind, p);
            }
            let m = Model { prefs, ..model() };
            for select in
                [None, Some(Select::Priority(service, Away::NeedsYou)), Some(Select::Priority(service, Away::Cache))]
            {
                i18n::take_untranslated();
                let drawn = draw(&m, page::AWAY, None, None, select, None);
                assert!(gfx::take_cut().is_empty(), "{lang:?}: cut off");
                let bottom = drawn.hits.iter().map(|h| h.y + h.h).fold(0.0, f32::max);
                assert!(bottom <= HEIGHT, "{lang:?}: ends at {bottom}");
                // Every card is there, the priorities' card among them.
                for a in [Action::Away, Action::AwayDone, Action::AwayCache, Action::AwayReply, Action::TestPush] {
                    assert!(drawn.hits.iter().any(|h| h.action == a), "{lang:?}: no {a:?}");
                }
                let boxes = lists(&drawn.hits);
                assert_eq!(boxes.len(), 3);
                if lang == Choice::English {
                    let shown: Vec<(&str, &str)> =
                        boxes.iter().map(|h| (h.desc.name.as_str(), h.desc.value.as_str())).collect();
                    assert_eq!(shown, named);
                } else {
                    // The card's title, the lists' names and ntfy's priorities are German.
                    let ours = ["ntfy priority", "Gotify priority", "Needs you", "Done", "Cache runs out", "Default"];
                    let english = i18n::take_untranslated();
                    let left: Vec<&String> = english
                        .iter()
                        .filter(|s| ours.contains(&s.as_str()) || (1..=5).any(|n| priority_label(service, n) == **s))
                        .filter(|s| s.parse::<u8>().is_err())
                        .collect();
                    assert!(left.is_empty(), "{left:?}");
                }
                // An open list: Default and the service's priorities, inside the window, the chosen one marked.
                if let Some(Select::Priority(_, kind)) = select {
                    let items: Vec<&Hit> = drawn.hits.get(drawn.top.unwrap()..).unwrap().iter().collect();
                    assert_eq!(items.len(), options);
                    assert!(items.iter().all(|h| h.y >= 0.0 && h.y + h.h <= HEIGHT));
                    assert_eq!(items[0].action, Action::Priority(service, kind, None));
                    assert_eq!(items[1].action, Action::Priority(service, kind, Some(*range.start())));
                    assert_eq!(items[options - 1].action, Action::Priority(service, kind, Some(*range.end())));
                    let chosen = drawn.chosen.and_then(|i| drawn.hits.get(i)).map(|h| h.action.clone());
                    assert_eq!(chosen, Some(Action::Priority(service, kind, m.prefs.priorities.get(service, kind))));
                }
            }
        }
        i18n::set(Choice::English);
        let m = Model { prefs: Prefs { push: Some(config), ..model().prefs }, ..model() };
        assert_eq!(lists(&render(None, &m, page::AWAY, None, None, None, None).unwrap().hits).len(), 3);
    }

    #[test]
    fn gotify_priorities_show_for_gotify_only() {
        let gotify = crate::push::Config::Gotify { server: "https://gotify.example.org".into(), token: "A1".into() };
        let named = [
            ("Needs you (Gotify priority)", "Default"),
            ("Done (Gotify priority)", "8"),
            ("Cache runs out (Gotify priority)", "Default"),
        ];
        // Default and 0 to 10.
        check_priorities(gotify, [None, Some(8), None], named, 12);
    }

    #[test]
    fn ntfy_priorities_show_for_ntfy_only() {
        let ntfy = crate::push::Config::Ntfy {
            server: crate::push::NTFY_SERVER.into(),
            topic: "my-phone".into(),
            token: Some("tk_1".into()),
        };
        let named = [
            ("Needs you (ntfy priority)", "Urgent"),
            ("Done (ntfy priority)", "Low"),
            ("Cache runs out (ntfy priority)", "Default"),
        ];
        // Default, then Min, Low, Normal, High and Urgent: ntfy's 1 to 5.
        check_priorities(ntfy, [Some(5), Some(2), None], named, 6);
        assert_eq!(
            [1, 2, 3, 4, 5].map(|n| priority_label(Service::Ntfy, n)),
            ["Min", "Low", "Normal", "High", "Urgent"]
        );
        assert_eq!(priority_label(Service::Gotify, 3), "3");
    }

    /// Discord, Slack, the JSON address or no service: no priorities.
    #[test]
    fn no_priorities_for_other_services() {
        let has_priorities = |hits: &[crate::settings_window::layout::Hit]| {
            hits.iter().any(|h| matches!(h.action, Action::Select(Select::Priority(..))))
        };
        i18n::set(Choice::English);
        for push in [
            crate::push::Config::from_address("https://discord.com/api/webhooks/1/a"),
            crate::push::Config::from_address("https://hooks.slack.com/services/a"),
            crate::push::Config::from_address("https://example.com/hook"),
            None,
        ] {
            let m = Model { prefs: Prefs { push, ..model().prefs }, ..model() };
            assert!(!has_priorities(&render(None, &m, page::AWAY, None, None, None, None).unwrap().hits));
        }
    }

    #[test]
    fn many_displays_fit() {
        i18n::set(Choice::English);
        let page = PAGES.iter().position(|(name, _)| *name == "Taskbar").unwrap();
        for n in [3, 4, 6, 8, 12] {
            let displays = (0..n).map(|i| (format!("d{i}"), format!("Display {i}"), "Somewhere · 2560 × 1440".into()));
            let m = Model { displays: displays.collect(), ..model() };
            let hits = render(None, &m, page, None, None, None, None).unwrap().hits;
            let bottom = hits.iter().map(|h| h.y + h.h).fold(0.0, f32::max);
            assert!(bottom <= HEIGHT, "{n} displays end at {bottom}, the window at {HEIGHT}");
            // Each display can still be switched.
            let switches = hits.iter().filter(|h| matches!(h.action, Action::Display(_))).count();
            assert_eq!(switches, n);
            gfx::take_cut();
        }
    }

    /// Notifications: the sounds' lists, Mute among the volumes, Snooze; muted or
    /// snoozed, the page's sign in the sidebar and Resume.
    #[test]
    fn notifications_show_mute_and_snooze() {
        let now = trayward_core::os::now_ms() / 1000;
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            let base = model();
            let snoozed = Model {
                prefs: Prefs {
                    muted: true,
                    forge: true,
                    cache_sound: Some(SoundChoice::Builtin(2)),
                    ..base.prefs.clone()
                },
                snoozed_until: Some(now + 3600),
                ..base.clone()
            };
            let muted = Model { prefs: Prefs { muted: true, ..base.prefs.clone() }, ..base.clone() };
            assert_eq!(base.hush(now), settings::Hush::None);
            assert_eq!(muted.hush(now), settings::Hush::Muted);
            assert_eq!(snoozed.hush(now), settings::Hush::Snoozed);
            assert_eq!(Model { snoozed_until: Some(now - 1), ..muted.clone() }.hush(now), settings::Hush::Muted);
            for m in [&base, &muted, &snoozed] {
                for select in [None, Some(Select::Sound(Kind::NeedsYou)), Some(Select::Sound(Kind::Cache))] {
                    let drawn = draw(m, page::NOTIFICATIONS, None, None, select, None);
                    assert!(gfx::take_cut().is_empty(), "{lang:?}: cut off");
                    let bottom = drawn.hits.iter().map(|h| h.y + h.h).fold(0.0, f32::max);
                    assert!(bottom <= HEIGHT, "{lang:?}: ends at {bottom}");
                    let has = |a: &Action| drawn.hits.iter().any(|h| &h.action == a);
                    assert!(has(&Action::Mute) && has(&Action::Select(Select::Sound(Kind::Cache))));
                    let snoozing = m.snoozed_until.is_some();
                    assert_eq!(has(&Action::Snooze(None)), snoozing);
                    assert_eq!(has(&Action::Snooze(Some(30))), !snoozing);
                    if select == Some(Select::Sound(Kind::Cache)) {
                        assert!(has(&Action::Sound(Kind::Cache, SAME_SOUND)));
                    }
                }
            }
        }
    }

    #[test]
    fn a_hosts_help_says_which_token_it_needs() {
        i18n::set(Choice::English);
        let drawn = render(None, &model(), page::FORGE, None, None, None, None).unwrap();
        let links: Vec<String> = drawn
            .hits
            .iter()
            .filter_map(|h| match &h.action {
                Action::Open(url) => url.split_once('#').map(|(_, anchor)| anchor.to_string()),
                _ => None,
            })
            .collect();
        // The page, the switch, where it shows, the two tools, and github.com's card: its token.
        assert_eq!(
            links,
            ["gitlab-and-github-page", "merge-and-pull-requests", "where-it-shows", "glab", "gh", "github-token"]
        );
    }

    #[test]
    fn a_description_cut_short_shows_in_full_on_hover() {
        i18n::set(Choice::English);
        let page = PAGES.iter().position(|(n, _)| *n == "MQTT").unwrap();
        let long = "Not connected: No connection could be made because the target machine actively refused it.";
        let m = Model { mqtt_line: Some(Status::bad(long)), ..model() };
        let drawn = render(None, &m, page, None, None, None, None).unwrap();
        gfx::take_cut();
        // The MQTT card's status is cut short: hovering it shows all of it.
        assert!(!drawn.tips.is_empty());
        let (x, y, w, h) = drawn.tips[0];
        assert!(drawn.hits.iter().any(|hit| inside((hit.x, hit.y, hit.w, hit.h), (x + w / 2.0, y + h / 2.0))));
        // A short one isn't.
        let m = Model { mqtt_line: Some(Status::new(Tone::Good, "Connected")), ..model() };
        assert!(render(None, &m, page, None, None, None, None).unwrap().tips.is_empty());
    }

    #[test]
    fn updates_are_installed_only_where_that_works() {
        i18n::set(Choice::English);
        let actions = |m: &Model| -> Vec<Action> {
            let hits = render(None, m, page::ABOUT, None, None, None, None).unwrap().hits;
            hits.into_iter().map(|h| h.action).collect()
        };
        let install = Action::Updates { check: true, install: true };
        let offered = actions(&model());
        assert!(offered.contains(&Action::UpdateNow) && offered.contains(&install));
        assert!(!offered.contains(&Action::UpdateCheck));
        // Nothing newer: nothing to install now.
        assert!(!actions(&Model { update: None, ..model() }).contains(&Action::UpdateNow));
        // Installed by a package manager: only a switch, and the release's page.
        let why = Some("winget updates it".to_string());
        let managed = actions(&Model { update_offered: false, update_why_not: why, ..model() });
        assert!(
            managed.contains(&Action::UpdateCheck) && managed.contains(&Action::Open("https://example.com".into()))
        );
        assert!(!managed.contains(&Action::UpdateNow) && !managed.contains(&install));
    }

    #[test]
    fn every_page_fits_in_both_languages() {
        // The code of the settings window's files, without their tests.
        let code = [
            include_str!("mod.rs"),
            include_str!("layout.rs"),
            include_str!("pages.rs"),
            include_str!("forms.rs"),
            include_str!("status.rs"),
            include_str!("welcome.rs"),
        ]
        .map(|src| src.split("#[cfg(test)]\nmod tests").next().unwrap_or_default())
        .concat();
        let mut untranslated = Vec::new();
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            // Every page, and the Welcome page the sidebar doesn't list.
            let all = PAGES.iter().map(|(name, _)| *name).enumerate().chain([(page::WELCOME, "Welcome")]);
            for (page, name) in all {
                i18n::take_untranslated();
                let hits = render(None, &model(), page, None, None, None, None).unwrap().hits;
                let cut = gfx::take_cut();
                assert!(cut.is_empty(), "{lang:?}, {name}: cut off: {cut:?}");
                // Card titles, descriptions and choices aren't literals for the
                // scan of the code: what's shown in German must be German, but
                // for what is the same in both (names, numbers, units).
                // Only texts written in these files: values (names, versions, messages) come from elsewhere.
                let mut english: Vec<String> = i18n::take_untranslated();
                english.retain(|s| !SAME_IN_GERMAN.contains(&s.as_str()) && code.contains(&format!("{s:?}")));
                if lang == Choice::German {
                    untranslated.extend(english.into_iter().map(|s| format!("{name}: {s}")));
                }
                // Every control is inside the window.
                let bottom = hits.iter().map(|h| h.y + h.h).fold(0.0, f32::max);
                assert!(bottom <= HEIGHT, "{lang:?}, {name}: ends at {bottom}, the window at {HEIGHT}");
            }
        }
        untranslated.sort();
        untranslated.dedup();
        assert!(
            untranslated.is_empty(),
            "no German translation for:
{}",
            untranslated.join(
                "
"
            )
        );
    }

    /// The Log card says where the file is, and has no Open when there's no place for one.
    #[test]
    fn the_log_card_says_where_the_file_is() {
        i18n::set(Choice::English);
        let shown = |file: Option<&str>| {
            let m = Model { log_file: file.map(Into::into), ..model() };
            let hits = render(None, &m, page::ABOUT, None, None, None, None).unwrap().hits;
            gfx::take_cut();
            let list = hits.iter().find(|h| h.action == Action::Select(Select::Log)).unwrap().desc.clone();
            (list.help, list.value, hits.iter().any(|h| h.action == Action::OpenLog))
        };
        let by_exe = shown(Some(r"C:\Users\you\AppData\Local\Programs\Trayward\trayward.log"));
        assert_eq!(by_exe, ("In trayward.log, next to trayward.exe".into(), "Errors".into(), true));
        let elsewhere = r"C:\Users\you\AppData\Local\Trayward\trayward.log";
        assert_eq!(shown(Some(elsewhere)).0, elsewhere);
        assert_eq!(shown(None), ("No folder it can be written to".into(), "Errors".into(), false));
    }

    /// Lays out and draws a page into memory, as the window paints it. What's drawn
    /// has the same clickable areas and text fields as the layout without drawing.
    fn draw(
        m: &Model,
        page: usize,
        hover: Option<usize>,
        form: Option<Form>,
        select: Option<Select>,
        mouse: Option<(f32, f32)>,
    ) -> Drawn {
        let laid_out = render(None, m, page, hover, form, select, mouse).unwrap();
        let mut drawn = None;
        let pixels = gfx::testing::offscreen(WIDTH as i32, HEIGHT as i32, 96.0, |c| {
            drawn = Some(render(Some(c), m, page, hover, form, select, mouse).unwrap());
        })
        .unwrap();
        assert!(gfx::testing::drew(&pixels), "page {page}: nothing drawn");
        gfx::take_cut();
        let drawn = drawn.unwrap();
        let actions = |d: &Drawn| d.hits.iter().map(|h| h.action.clone()).collect::<Vec<_>>();
        assert_eq!(actions(&drawn), actions(&laid_out), "page {page}");
        assert_eq!(drawn.fields.len(), laid_out.fields.len(), "page {page}");
        assert_eq!(drawn.top, laid_out.top, "page {page}");
        drawn
    }

    /// Every page shown, by its index.
    fn pages(m: &Model) -> Vec<usize> {
        (0..PAGES.len()).filter(|&p| page_shown(p, &m.prefs)).collect()
    }

    /// Hosts of both tools: with Trayward's token (one running out soon), with
    /// the tool's own login, without any.
    fn tools() -> crate::forge::Tools {
        use crate::forge::{Host, Tool, Tools};
        let now = crate::win::now_ms() / 1000;
        let host = |name: &str, ok, token, expires| Host { name: name.into(), ok, token, expires };
        Tools {
            glab: Tool {
                found: true,
                path: Some(r"C:\Tools\glab.exe".into()),
                version: Some("glab 1.52.0".into()),
                hosts: vec![
                    host("gitlab.example.com", true, true, Some(now + 200 * 86_400)),
                    host("git.example.org", true, true, Some(now + 3 * 86_400)),
                ],
            },
            gh: Tool { found: true, path: None, version: None, hosts: vec![host("github.com", false, false, None)] },
            asked: true,
            locked: false,
        }
    }

    #[test]
    fn every_page_is_drawn_in_both_themes_and_languages() {
        for lang in [Choice::English, Choice::German] {
            i18n::set(lang);
            for dark in [true, false] {
                let m = Model { dark, ..model() };
                for page in pages(&m) {
                    draw(&m, page, None, None, None, None);
                }
            }
        }
        i18n::set(Choice::English);
    }

    #[test]
    fn every_control_is_drawn_hovered() {
        i18n::set(Choice::English);
        let m = model();
        for page in pages(&m) {
            let hits = render(None, &m, page, None, None, None, None).unwrap().hits.len();
            for hover in 0..hits {
                draw(&m, page, Some(hover), None, None, None);
            }
        }
        // The forms' controls too.
        for (page, form) in [
            (page::MQTT, Form::Broker { tls: false }),
            (page::AWAY, Form::Push { service: crate::push::Service::Ntfy }),
        ] {
            let hits = render(None, &m, page, None, Some(form), None, None).unwrap().hits.len();
            for hover in 0..hits {
                draw(&m, page, Some(hover), Some(form), None, None);
            }
        }
    }

    /// A card renamed without its help would lose its "?". About's say who made Trayward and
    /// where: nothing to explain.
    #[test]
    fn every_card_has_help() {
        use super::super::layout::NO_HELP;
        i18n::set(Choice::English);
        let m = model();
        NO_HELP.with(|n| n.borrow_mut().clear());
        for page in pages(&m).into_iter().filter(|p| *p != page::ABOUT) {
            render(None, &m, page, None, None, None, None).unwrap();
            // (A display's card is called what the display is.)
            let without: Vec<String> = NO_HELP
                .with(std::cell::RefCell::take)
                .into_iter()
                .filter(|t| m.displays.iter().all(|(_, name, _)| name != t))
                .collect();
            assert_eq!(without, Vec::<String>::new(), "{}", PAGES[page].0);
        }
    }

    #[test]
    fn a_hovered_help_shows_its_short_text() {
        i18n::set(Choice::English);
        let m = model();
        for page in pages(&m) {
            let drawn = render(None, &m, page, None, None, None, None).unwrap();
            // Each "?": a link to its part of the help page, its short text on hover.
            for (i, hit) in drawn.hits.iter().enumerate() {
                if matches!(&hit.action, Action::Open(url) if url.contains('#')) {
                    let pixels = gfx::testing::offscreen(WIDTH as i32, HEIGHT as i32, 96.0, |c| {
                        render(Some(c), &m, page, Some(i), None, None, None).unwrap();
                    })
                    .unwrap();
                    let plain = gfx::testing::offscreen(WIDTH as i32, HEIGHT as i32, 96.0, |c| {
                        render(Some(c), &m, page, None, None, None, None).unwrap();
                    })
                    .unwrap();
                    assert_ne!(pixels, plain, "page {page}, hit {i}: no help shown");
                    gfx::take_cut();
                }
            }
        }
    }

    #[test]
    fn the_language_list_opens_over_everything() {
        i18n::set(Choice::English);
        let m = model();
        let drawn = draw(&m, page::GENERAL, None, None, Some(Select::Language), None);
        // Its options come last, the only ones a click reaches.
        let top = drawn.top.unwrap();
        let options: Vec<_> = drawn.hits.get(top..).unwrap().iter().map(|h| h.action.clone()).collect();
        use crate::i18n::Choice as Language;
        assert_eq!(options, [Language::System, Language::English, Language::German].map(Action::Language).to_vec());
        // Each option hovered, and the chosen one.
        for hover in top..drawn.hits.len() {
            draw(&m, page::GENERAL, Some(hover), None, Some(Select::Language), None);
        }
        let german = Model { prefs: Prefs { language: Language::German, ..model().prefs }, ..model() };
        draw(&german, page::GENERAL, None, None, Some(Select::Language), None);
        // Closed: no options on top.
        assert!(draw(&m, page::GENERAL, None, None, None, None).top.is_none());
    }

    #[test]
    fn a_description_cut_short_is_drawn_in_full_on_hover() {
        i18n::set(Choice::English);
        let long = "Not connected: No connection could be made because the target machine actively refused it, \
                    again and again, for as long as anyone cared to try.";
        let m = Model { mqtt_line: Some(Status::bad(long)), ..model() };
        for form in [None, Some(Form::Broker { tls: true })] {
            let drawn = render(None, &m, page::MQTT, None, form, None, None).unwrap();
            gfx::take_cut();
            let &(x, y, w, h) = drawn.tips.first().unwrap();
            draw(&m, page::MQTT, None, form, None, Some((x + w / 2.0, y + h / 2.0)));
        }
        // On a card low on the page: above it.
        let ext = Model {
            forge_tools: crate::forge::Tools {
                asked: true,
                locked: false,
                glab: crate::forge::Tool { found: true, ..Default::default() },
                gh: crate::forge::Tool {
                    found: true,
                    hosts: (0..12)
                        .map(|i| crate::forge::Host { name: format!("host-{i}.example.com"), ..Default::default() })
                        .collect(),
                    ..Default::default()
                },
            },
            gpg_check: Some(crate::gpg::Check::Missing(crate::gpg::Missing::OtherFormat)),
            prefs: Prefs { gpg_timer: true, ..model().prefs },
            ..model()
        };
        let drawn = render(None, &ext, page::EXTENSIONS, None, None, None, None).unwrap();
        gfx::take_cut();
        for &(x, y, w, h) in &drawn.tips {
            draw(&ext, page::EXTENSIONS, None, None, None, Some((x + w / 2.0, y + h / 2.0)));
        }
        assert!(!drawn.tips.is_empty());
    }

    /// An extension that offers options has a button for them; they take the page's place, each
    /// with what's picked, until Back. Gone meanwhile, the page's cards are back.
    #[test]
    fn an_extensions_options_open_in_its_pages_place() {
        use crate::extensions::options::Pick;
        i18n::set(Choice::English);
        let file = r#"{"version":1,"id":"ci","label":"CI","options":[
            {"id":"runners","label":"Runners","type":"choice","default":"mine",
             "choices":[{"value":"all","label":"All"},{"value":"mine","label":"Yours"}]},
            {"id":"quiet","label":"Quiet","description":"Failures only","type":"switch","default":false}]}"#;
        let ci = crate::extensions::File { name: "ci.json".into(), read: crate::extensions::parse(file, 0) };
        let form = Form::ExtensionOptions(ci.read.as_ref().unwrap().key());
        let mut m = model();
        m.extensions.files.truncate(2);
        m.extensions.files.push(ci);
        let has = |hits: &[crate::settings_window::Hit], a: &Action| hits.iter().filter(|h| h.action == *a).count();
        let edit = Action::Edit(form);
        let drawn = draw(&m, page::OWN_EXTENSIONS, None, None, None, None);
        assert_eq!((has(&drawn.hits, &edit), has(&drawn.hits, &Action::Extension("ci".into()))), (1, 1));
        let button = drawn.hits.iter().find(|h| h.action == edit).unwrap();
        assert_eq!(button.desc.name, "Options (CI)");
        // Its options instead of the cards; the list open: its values, the one that holds marked.
        let pick = |option: &str, pick| Action::PickOption("ci".into(), option.into(), pick);
        let select = Select::ExtensionOption(0);
        let drawn = draw(&m, page::OWN_EXTENSIONS, None, Some(form), None, None);
        for action in [Action::CancelForm, Action::Select(select), pick("quiet", Pick::On(true))] {
            assert_eq!(has(&drawn.hits, &action), 1, "{action:?}");
        }
        assert_eq!(has(&drawn.hits, &Action::ExtensionsFolder), 0);
        let open = draw(&m, page::OWN_EXTENSIONS, None, Some(form), Some(select), None);
        let list: Vec<Action> = open.hits[open.top.unwrap()..].iter().map(|h| h.action.clone()).collect();
        assert_eq!(list, ["all", "mine"].map(|v| pick("runners", Pick::Value(v.into()))));
        assert_eq!(open.chosen, open.top.map(|t| t + 1));
        m.extensions.files.pop();
        let drawn = draw(&m, page::OWN_EXTENSIONS, None, Some(form), None, None);
        assert_eq!(has(&drawn.hits, &Action::ExtensionsFolder), 1);
    }

    /// As many options as there can be: all inside the window, also the last one's list.
    #[test]
    fn the_most_options_fit_the_page() {
        use crate::extensions::options::{MAX_CHOICES, MAX_OPTIONS};
        let values: Vec<String> = (0..MAX_CHOICES).map(|i| format!(r#"{{"value":"v{i}"}}"#)).collect();
        let options: Vec<String> = (0..MAX_OPTIONS)
            .map(|i| {
                format!(
                    r#"{{"id":"o{i}","label":"Option {i}","type":"choice","default":"v0","choices":[{}]}}"#,
                    values.join(",")
                )
            })
            .collect();
        let file = format!(r#"{{"version":1,"id":"many","label":"Many","options":[{}]}}"#, options.join(","));
        let e = crate::extensions::parse(&file, 0).unwrap();
        let form = Some(Form::ExtensionOptions(e.key()));
        let mut m = model();
        m.extensions.files = vec![crate::extensions::File { name: "many.json".into(), read: Ok(e) }];
        for select in [None, Some(Select::ExtensionOption(0)), Some(Select::ExtensionOption(MAX_OPTIONS - 1))] {
            let drawn = draw(&m, page::OWN_EXTENSIONS, None, form, select, None);
            assert!(drawn.hits.iter().all(|h| h.y >= 0.0 && h.y + h.h <= HEIGHT), "{select:?}");
        }
    }

    #[test]
    fn each_state_of_the_cards_is_drawn() {
        use crate::gpg::{Check, Missing};
        use crate::push::{Config, Service};
        i18n::set(Choice::English);
        let base = model();
        let prefs = |p: Prefs| Model { prefs: p, ..model() };
        let variants: Vec<(usize, Model)> = vec![
            // General and Taskbar.
            (page::GENERAL, Model { autostart: false, interval: 600, ..model() }),
            (page::ABOUT, Model { installed_dir: Some(r"C:\Tools\Trayward".into()), ..model() }),
            (page::TASKBAR, Model { place: settings::Place::Widgets, widgets_button: false, ..model() }),
            (page::TASKBAR, Model { place: settings::Place::Widgets, widgets_button: true, ..model() }),
            // Not all of it fits onto the Widgets button: said on both pages.
            (page::TASKBAR, Model { place: settings::Place::Widgets, widgets_button: true, fit: short(), ..model() }),
            (page::SYSTEM_MONITOR, Model { place: settings::Place::Widgets, fit: short(), ..model() }),
            (
                page::SYSTEM_MONITOR,
                Model {
                    place: settings::Place::Widgets,
                    fit: short().map(|f| crate::widget::Fit { slim: true, ..f }),
                    ..model()
                },
            ),
            (
                page::TASKBAR,
                Model { taskbars: Taskbars::All, more_monitors: false, bars: Bars::Never, solid: true, ..model() },
            ),
            (page::TASKBAR, Model { taskbars: Taskbars::Main, bars: Bars::Always, ..model() }),
            (page::TASKBAR, prefs(Prefs { slim: true, turn_secs: 0, ..base.prefs.clone() })),
            // The system monitor: off, and every value in its other way.
            (
                page::SYSTEM_MONITOR,
                prefs(Prefs {
                    monitor: settings::Monitor {
                        on: true,
                        cpu: true,
                        ram: true,
                        gpu: true,
                        net: true,
                        disk: true,
                        graphs: false,
                        ram_gb: true,
                        gpu_memory: true,
                        disk_rates: true,
                    },
                    ..base.prefs.clone()
                }),
            ),
            (
                page::EXTENSIONS,
                prefs(Prefs {
                    monitor: settings::Monitor { on: false, ..base.prefs.monitor },
                    forge: false,
                    gpg_timer: true,
                    ..base.prefs.clone()
                }),
            ),
            // Sessions: the hooks on, on while Trayward runs as administrator, and off.
            (page::SESSIONS, Model { tracking: tracking::State::On, ..model() }),
            (page::SESSIONS, Model { tracking: tracking::State::On, elevated: true, ..model() }),
            (
                page::SESSIONS,
                Model {
                    tracking: tracking::State::Off,
                    prefs: Prefs { transcripts: false, wsl: false, session_poll_secs: 10, ..base.prefs.clone() },
                    ..model()
                },
            ),
            // Notifications: no sound, a file of one's own, muted, without merge requests.
            (
                page::NOTIFICATIONS,
                prefs(Prefs {
                    needs_sound: SoundChoice::Off,
                    done_sound: SoundChoice::File(r"C:\Sounds\done.wav".into()),
                    muted: true,
                    forge: false,
                    volume: settings::Volume::Loud,
                    ..base.prefs.clone()
                }),
            ),
            (
                page::NOTIFICATIONS,
                prefs(Prefs {
                    needs_sound: SoundChoice::Builtin(3),
                    done_sound: SoundChoice::File("done.wav".into()),
                    ..base.prefs.clone()
                }),
            ),
            // Limits, other choices.
            (
                page::LIMITS,
                prefs(Prefs {
                    warn_weekly: 0,
                    countdown_at: 100,
                    daily_budget: crate::forecast::Budget::Even,
                    week_bar: crate::flyout::WeekBar::Budgets,
                    ..base.prefs.clone()
                }),
            ),
            // Providers: nothing found, Codex on with its choice, its limits and Copilot's failing.
            (
                page::PROVIDERS,
                Model {
                    claude_found: false,
                    fable_found: false,
                    codex_found: true,
                    copilot_found: true,
                    copilot_error: None,
                    prefs: Prefs { codex: false, copilot: false, ..base.prefs.clone() },
                    ..model()
                },
            ),
            (
                page::PROVIDERS,
                Model {
                    codex_error: Some("codex: login required".into()),
                    codex_hooks: Hooks { state: tracking::State::On, trusted: false },
                    prefs: Prefs {
                        codex: true,
                        codex_ask: true,
                        copilot: true,
                        copilot_limit: true,
                        taskbar_shows: settings::Shown::Codex,
                        ..base.prefs.clone()
                    },
                    ..model()
                },
            ),
            (
                page::PROVIDERS,
                Model {
                    copilot_found: true,
                    codex_hooks: Hooks { state: tracking::State::Outdated, trusted: false },
                    prefs: Prefs { codex: true, copilot: true, copilot_limit: false, ..base.prefs.clone() },
                    ..model()
                },
            ),
            // MQTT: nothing set yet, switched off, connected.
            (
                page::MQTT,
                Model {
                    mqtt_line: None,
                    mqtt_password_set: false,
                    prefs: Prefs { mqtt_broker: None, ..base.prefs.clone() },
                    ..model()
                },
            ),
            (
                page::MQTT,
                Model {
                    mqtt_line: Some(Status::new(Tone::Good, "✓ Connected to homeassistant.local")),
                    prefs: Prefs { mqtt_broker: Some("mqtts://homeassistant.local:8884".into()), ..base.prefs.clone() },
                    ..model()
                },
            ),
            // Away: an http:// address, an https:// one, none, a test under way.
            (
                page::AWAY,
                Model {
                    push_status: None,
                    prefs: Prefs { push: Config::from_address("http://192.168.1.10/hook"), ..base.prefs.clone() },
                    ..model()
                },
            ),
            (page::AWAY, Model { push_status: None, ..model() }),
            (page::AWAY, Model { push_status: None, prefs: Prefs { push: None, ..base.prefs.clone() }, ..model() }),
            (
                page::AWAY,
                Model {
                    push_status: Some(Status::new(Tone::Busy, "Sending…")),
                    prefs: Prefs { push: None, away_done: false, away_minutes: 30, ..base.prefs.clone() },
                    ..model()
                },
            ),
            // Mailbox: each state of its folder, few inboxes, none, switched off.
            (page::MAILBOX, Model { mailbox_note: Some("Not a folder: x".into()), ..model() }),
            (
                page::MAILBOX,
                Model {
                    mailbox_folder: trayward_core::mailbox::Folder::Searching,
                    mailbox_spin: 90,
                    mailbox_inboxes: vec![],
                    ..model()
                },
            ),
            (
                page::MAILBOX,
                Model {
                    mailbox_folder: trayward_core::mailbox::Folder::Found {
                        path: r"C:\work\.mailbox".into(),
                        set: true,
                    },
                    prefs: Prefs { mailbox_dir: Some(r"C:\work\.mailbox".into()), ..base.prefs.clone() },
                    // Unread, without knowing for how long.
                    mailbox_inboxes: vec![InboxRow { waiting: None, unread: 3, ..base.mailbox_inboxes[1].clone() }],
                    ..model()
                },
            ),
            (
                page::MAILBOX,
                Model { mailbox_folder: trayward_core::mailbox::Folder::Missing(Some(r"X:\gone".into())), ..model() },
            ),
            (page::MAILBOX, Model { mailbox_folder: trayward_core::mailbox::Folder::Missing(None), ..model() }),
            (page::EXTENSIONS, prefs(Prefs { mailbox: false, ..base.prefs.clone() })),
            // The user's own extensions: none yet, and a few.
            (page::OWN_EXTENSIONS, Model { extensions: crate::extensions::Snapshot::default(), ..model() }),
            (
                page::OWN_EXTENSIONS,
                Model {
                    // One without a description.
                    extensions: crate::extensions::Snapshot {
                        more: 0,
                        files: vec![crate::extensions::File {
                            name: "plain.json".into(),
                            read: crate::extensions::parse(r#"{"version":1,"id":"plain","label":"Plain"}"#, 0),
                        }],
                        ..base.extensions.clone()
                    },
                    ..model()
                },
            ),
            // About: no newer release, in each tone of the check.
            (page::ABOUT, Model { update: None, ..model() }),
            (page::ABOUT, Model { update: None, update_status: Status::new(Tone::Busy, "Checking…"), ..model() }),
            (page::ABOUT, Model { update: None, update_status: Status::bad("Couldn't ask GitHub"), ..model() }),
            (page::ABOUT, Model { update: None, update_status: Status::new(Tone::Plain, ""), ..model() }),
            // GitLab and GitHub: hosts with and without tokens, a note on one, the tools missing.
            (page::FORGE, Model { forge_tools: tools(), ..model() }),
            (
                page::FORGE,
                Model {
                    forge_tools: tools(),
                    forge_note: Some(("gitlab.example.com".into(), Status::new(Tone::Busy, "Token saved, checking…"))),
                    ..model()
                },
            ),
            (
                page::FORGE,
                Model {
                    forge_tools: crate::forge::Tools {
                        asked: false,
                        glab: crate::forge::Tool { hosts: tools().glab.hosts, ..Default::default() },
                        ..Default::default()
                    },
                    ..model()
                },
            ),
            (page::FORGE, prefs(Prefs { forge_flyout: false, forge_bubbles: true, ..base.prefs.clone() })),
            (page::EXTENSIONS, Model { gpg_check: Some(Check::Ready { running: true, cached: true }), ..model() }),
            (page::EXTENSIONS, Model { gpg_check: Some(Check::Missing(Missing::Key)), ..model() }),
        ];
        for (page, m) in &variants {
            for dark in [true, false] {
                draw(&Model { dark, ..m.clone() }, *page, None, None, None, None);
            }
        }
        // The forms: each service, with and without what's saved for it.
        let ntfy_token =
            Config::Ntfy { server: "https://ntfy.example.org".into(), topic: "t".into(), token: Some("tk_x".into()) };
        let gotify = Config::Gotify { server: "https://gotify.example.org".into(), token: "A1".into() };
        let slack = Config::Slack { address: "https://hooks.slack.com/services/x".into() };
        for saved in [Some(ntfy_token), Some(gotify), Some(slack), None] {
            let m = prefs(Prefs { push: saved, ..base.prefs.clone() });
            for service in Service::ALL {
                let drawn = draw(&m, page::AWAY, None, Some(Form::Push { service }), None, None);
                assert!(!drawn.fields.is_empty(), "{service:?}");
            }
        }
        // The broker's form: nothing saved, a saved broker on another port.
        for broker in [None, Some("mqtt://user@broker.local:1999".to_string())] {
            let m = Model {
                mqtt_password_set: false,
                mqtt_line: None,
                prefs: Prefs { mqtt_broker: broker.clone(), ..base.prefs.clone() },
                ..model()
            };
            let drawn = draw(&m, page::MQTT, None, Some(Form::Broker { tls: false }), None, None);
            let port = drawn.fields.iter().find(|f| f.id == Field::MqttPort).map(|f| f.text.clone());
            assert_eq!(port.as_deref(), Some(if broker.is_some() { "1999" } else { "" }));
        }
        i18n::set(Choice::German);
        for (page, m) in &variants {
            draw(m, *page, None, None, None, None);
        }
        i18n::set(Choice::English);
    }

    #[test]
    fn a_page_whose_extension_is_off_shows_the_extensions() {
        i18n::set(Choice::English);
        let off = Model { prefs: Prefs::defaults(), ..model() };
        for page in [page::SYSTEM_MONITOR, page::FORGE, page::AWAY, page::MQTT, page::MAILBOX, page::OWN_EXTENSIONS] {
            assert!(!page_shown(page, &off.prefs));
            let drawn = draw(&off, page, None, None, None, None);
            // The Extensions page's switches.
            assert!(drawn.hits.iter().any(|h| h.action == Action::OwnExtensions), "{page}");
        }
        assert!(!page_shown(PAGES.len(), &off.prefs));
        // Every extension on, with Taskbar's displays: the sidebar's rows closer together.
        let m = model();
        assert_eq!(pages(&m).len(), PAGES.len());
        let rows = draw(&m, page::GENERAL, None, None, None, None)
            .hits
            .iter()
            .filter(|h| matches!(h.action, Action::Page(_)))
            .count();
        assert_eq!(rows, PAGES.len());
    }

    #[test]
    fn many_displays_are_drawn_in_columns() {
        i18n::set(Choice::English);
        for n in [1, 5, 9, 14, 30] {
            let displays = (0..n).map(|i| (format!("d{i}"), format!("Display {i}"), "Somewhere · 2560 × 1440".into()));
            let m = Model { displays: displays.collect(), chosen: vec!["d1".into(), "d3".into()], ..model() };
            let drawn = draw(&m, page::TASKBAR, None, None, None, None);
            assert_eq!(drawn.hits.iter().filter(|h| matches!(h.action, Action::Display(_))).count(), n);
        }
    }
}
