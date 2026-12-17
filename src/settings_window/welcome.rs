//! The Welcome page: what the settings window shows on Trayward's first start
//! (and again from General → Welcome). No sidebar: a few words on what Trayward
//! does, which agents it found, and the settings worth a look on day one. They're
//! the same cards as on their own pages (`pages.rs` lays out both); nothing is
//! switched on here that the user didn't click.

use super::layout::{BUTTON_SPACE, Layout};
use super::pages::{hooks_card, language_card, volume_card};
use super::status::tone_color;
use super::{Action, HEIGHT, Model, PAD, Status, Tone, WIDTH};
use crate::gfx::{NORMAL, SEMIBOLD};
use crate::hits::{Desc, Kind};
use crate::i18n::{f, t};
use windows::core::Result;

/// The cards here: lower than elsewhere, so the intro fits above them.
const WELCOME_CARD_H: f32 = 50.0;

/// What the page says about the agents on this PC: being looked for (blue), found
/// (green), or none yet (blue: nothing wrong, it fills in once one is used).
fn agents_line(m: &Model) -> Status {
    match m.agents.map(super::Agents::names) {
        None => Status::new(Tone::Busy, t("Looking for your agents…")),
        Some(names) if names.is_empty() => Status::new(
            Tone::Info,
            t("No agent found yet: Trayward fills in once you use Claude Code, Codex or Copilot's agent."),
        ),
        Some(names) => Status::new(Tone::Good, f("Found on this PC: {0}", &[&names.join(", ")])),
    }
}

/// Lays the page out (and draws it, with a canvas) into `l`.
pub(super) fn render(l: &mut Layout, m: &Model) -> Result<()> {
    const H: f32 = WELCOME_CARD_H;
    let pal = l.pal;
    let (x, w) = (PAD, WIDTH - 2.0 * PAD);
    let title_text = t("Welcome to Trayward");
    let title = l.g.text(title_text, 22.0, SEMIBOLD, None)?;
    let top = PAD - 6.0;
    if let Some(c) = l.c {
        c.text(&title, x, top, pal.text);
    }
    // Its "?": the card on the General page that brings it back, and what it says.
    if let Some(tip) = crate::help::tip("Welcome") {
        let url = crate::help::url("Welcome");
        l.help_icon(url, tip, 14.0, x + title.width + 10.0, top + title.height / 2.0 + 1.0)?;
    }
    let mut y = top + title.height + 8.0;
    let intro_text = t(
        "Trayward keeps watch over your AI coding agents from the taskbar: your usage limits next to the clock, your sessions one click away, and a bubble or a sound when a session needs you or is done. Click the widget for the details, right-click it for the menu.",
    );
    let intro = l.g.wrapped(intro_text, 13.0, NORMAL, w)?;
    if let Some(c) = l.c {
        c.text(&intro, x, y, pal.text);
    }
    y += intro.height + 8.0;
    let found = agents_line(m);
    let line = l.g.wrapped(&found.text, 12.0, NORMAL, w)?;
    let later_text = t("All of this can be changed later in the settings.");
    let later = l.g.wrapped(later_text, 12.0, NORMAL, w)?;
    if let Some(c) = l.c {
        c.text(&line, x, y, tone_color(&pal, found.tone));
        c.text(&later, x, y + line.height + 2.0, pal.text_dim);
    }
    y += line.height + 2.0 + later.height;
    // For screen readers: the page's title, then what it says; nothing to click.
    let desc = Desc {
        name: title_text.to_string(),
        help: [intro_text, &found.text, later_text].join(" "),
        kind: Kind::Info,
        ..Default::default()
    };
    l.push(x, top, w, y - top, Action::Entry, desc);
    y += 12.0;

    // The cards take the whole width: there's no sidebar.
    l.column = Some((x, w));
    let p = &m.prefs;
    y +=
        l.toggle_card_h(y, H, "Start with Windows", "Start the app when you sign in", m.autostart, Action::Autostart)?;
    // Hooks only mean something where Claude Code is used.
    if m.agents.is_some_and(|a| a.claude) {
        y += hooks_card(l, y, H, m)?;
    }
    y += l.toggle_card_h(y, H, "Bubble", "Says which session is done or needs you", p.bubbles, Action::Bubbles)?;
    y += volume_card(l, y, H, p)?;
    language_card(l, y, H, p)?;
    l.column = None;

    // Done: on to the rest of the settings, or straight to work. Right-aligned, laid
    // out left to right: Tab reaches Get started last.
    let cy = HEIGHT - PAD - 15.0;
    let start_w = l.button_w("Get started", &Action::WelcomeDone)?;
    l.button(x + w - start_w - BUTTON_SPACE, true, cy, "All settings", false, Action::AllSettings)?;
    l.button(x + w, true, cy, "Get started", true, Action::WelcomeDone)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};
    use crate::settings_window::layout::Drawn;
    use crate::settings_window::pages::render as page;
    use crate::settings_window::tests::model;
    use crate::settings_window::{Agents, Select, page};

    fn laid_out(m: &Model) -> Drawn {
        page(None, m, page::WELCOME, None, None, None, None).unwrap()
    }

    fn actions(d: &Drawn) -> Vec<Action> {
        d.hits.iter().map(|h| h.action.clone()).collect()
    }

    /// No sidebar; what it says for screen readers, the first settings, and the two ways on.
    #[test]
    fn greets_with_the_first_settings() {
        i18n::set(Choice::English);
        let m = model();
        let d = laid_out(&m);
        let all = actions(&d);
        assert!(!all.iter().any(|a| matches!(a, Action::Page(_))), "no sidebar: {all:?}");
        for wanted in [
            Action::Entry,
            Action::Autostart,
            Action::Hooks,
            Action::Bubbles,
            Action::Mute,
            Action::Select(Select::Language),
            Action::AllSettings,
            Action::WelcomeDone,
        ] {
            assert!(all.contains(&wanted), "{wanted:?} missing: {all:?}");
        }
        // Get started last, the main button: Tab reaches it after the settings.
        assert_eq!(all.last(), Some(&Action::WelcomeDone));
        // The words, for screen readers: the title, then what the page says.
        let words = d.hits.iter().find(|h| h.action == Action::Entry).unwrap();
        assert_eq!(words.desc.name, "Welcome to Trayward");
        assert!(words.desc.help.contains("Found on this PC: Claude Code"), "{}", words.desc.help);
        // The buttons under the cards, all of it inside the window.
        let buttons = d.hits.iter().filter(|h| matches!(h.action, Action::WelcomeDone | Action::AllSettings));
        let top = buttons.map(|h| h.y).fold(f32::MAX, f32::min);
        let cards = d.hits.iter().filter(|h| !matches!(h.action, Action::WelcomeDone | Action::AllSettings));
        let cards_end = cards.map(|h| h.y + h.h).fold(0.0, f32::max);
        assert!(cards_end < top, "the cards run into the buttons: {cards_end} > {top}");
        assert!(d.hits.iter().all(|h| h.y + h.h <= HEIGHT && h.x + h.w <= WIDTH));
        assert!(d.hits.iter().all(|h| !h.desc.name.is_empty()));
    }

    /// While the agents are looked for, and without Claude Code: no hooks to switch on.
    #[test]
    fn hooks_only_where_claude_code_is_used() {
        i18n::set(Choice::English);
        let none = Agents::default();
        for (agents, hooks, tone) in [
            (None, false, Tone::Busy),
            (Some(none), false, Tone::Info),
            (Some(Agents { codex: true, ..none }), false, Tone::Good),
            (Some(Agents { claude: true, ..none }), true, Tone::Good),
        ] {
            let m = Model { agents, ..model() };
            assert_eq!(actions(&laid_out(&m)).contains(&Action::Hooks), hooks, "{agents:?}");
            assert_eq!(agents_line(&m).tone, tone, "{agents:?}");
        }
        let all = Agents { claude: true, codex: true, copilot: true };
        assert_eq!(all.names(), ["Claude Code", "Codex", "Copilot"]);
    }

    /// Drawn, in both languages and both themes: the same areas as laid out, nothing cut off.
    #[test]
    fn draws_in_both_languages() {
        for (lang, dark) in [(Choice::English, true), (Choice::German, false)] {
            i18n::set(lang);
            let m = Model { dark, ..model() };
            let expected = actions(&laid_out(&m));
            let mut drawn = None;
            let pixels = crate::gfx::testing::offscreen(WIDTH as i32, HEIGHT as i32, 96.0, |c| {
                drawn = Some(page(Some(c), &m, page::WELCOME, Some(0), None, None, None).unwrap());
            })
            .unwrap();
            assert!(crate::gfx::testing::drew(&pixels));
            assert_eq!(actions(&drawn.unwrap()), expected, "{lang:?}");
            let cut = crate::gfx::take_cut();
            assert!(cut.is_empty(), "{lang:?}: cut off: {cut:?}");
        }
        i18n::set(Choice::English);
    }
}
