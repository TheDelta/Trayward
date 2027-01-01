//! The Welcome page: what the settings window shows on Trayward's first start
//! (and again from General → Welcome). No sidebar: a few words on what Trayward
//! does, which agents it found, each agent's switch with its hooks beside it, and the
//! settings worth a look on day one. They're
//! the same cards as on their own pages (`pages.rs` lays out both); nothing is
//! switched on here that the user didn't click.

use super::layout::{BUTTON_SPACE, Layout};
use super::pages::{claude_card, codex_card, codex_hooks_card, copilot_card, hooks_card, language_card, volume_card};
use super::status::tone_color;
use super::{Action, CARD_H, GAP, Model, PAD, WIDTH, view_h};
use crate::gfx::{NORMAL, SEMIBOLD};
use crate::hits::{Desc, Kind};
use crate::i18n::t;
use crate::welcome::agents_line;
use windows::core::Result;

/// The cards here on a low display: lower than elsewhere, so the intro fits above them.
const WELCOME_CARD_H: f32 = 50.0;
/// How many cards are above each other.
const CARDS: f32 = 7.0;

/// Lays the page out (and draws it, with a canvas) into `l`.
pub(super) fn render(l: &mut Layout, m: &Model) -> Result<()> {
    let pal = l.pal;
    let (x, w) = (PAD, WIDTH - 2.0 * PAD);
    let title_text = t("Welcome to Trayward");
    let title = l.g.text(title_text, 22.0, SEMIBOLD, None)?;
    let top = PAD - 6.0 - l.scroll;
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
    let found = agents_line(m.agents);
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

    let p = &m.prefs;
    // The buttons at the window's end; where the display is too low for all, after the cards, and
    // the page scrolls.
    let end = view_h() - PAD - 15.0 - l.scroll;
    // As high as they fit over the buttons, at most the usual.
    let card_h = ((end - 15.0 - GAP - y) / CARDS - GAP).clamp(WELCOME_CARD_H, CARD_H);
    // The agents, each with its hooks beside it: they only mean something where it's used.
    let used = m.agents.unwrap_or_default();
    let half = (w - GAP) / 2.0;
    type Card = fn(&mut Layout, f32, f32, &Model) -> Result<f32>;
    let agents: [(Card, Card, bool); 2] =
        [(claude_card, hooks_card, p.claude && used.claude), (codex_card, codex_hooks_card, p.codex && used.codex)];
    for (agent, its_hooks, hooks) in agents {
        // The cards take the whole width: there's no sidebar.
        l.column = Some((x, if hooks { half } else { w }));
        let h = agent(l, y, card_h, m)?;
        if hooks {
            l.column = Some((x + half + GAP, half));
            its_hooks(l, y, card_h, m)?;
        }
        y += h;
    }
    l.column = Some((x, w));
    y += copilot_card(l, y, card_h, m)?;
    y += l.toggle_card_h(
        y,
        card_h,
        "Start with Windows",
        "Start the app when you sign in",
        m.autostart,
        Action::Autostart,
    )?;
    y += l.toggle_card_h(y, card_h, "Bubble", "Says which session is done or needs you", p.bubbles, Action::Bubbles)?;
    y += volume_card(l, y, card_h, p)?;
    y += language_card(l, y, card_h, p)?;
    l.column = None;
    let cy = end.max(y + GAP + 15.0);
    l.reach(cy + 15.0);

    // Done: on to the rest of the settings, or straight to work. Right-aligned, laid
    // out left to right: Tab reaches Get started last.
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
    use crate::settings_window::{Agents, Select, Tone, page};

    fn laid_out(m: &Model) -> Drawn {
        page(None, m, page::WELCOME, None, None, None, None).unwrap()
    }

    /// Claude Code and Codex are used here: the page at its fullest.
    fn both() -> Model {
        let mut m = Model { agents: Some(Agents { claude: true, codex: true, copilot: false }), ..model() };
        (m.prefs.claude, m.prefs.codex) = (true, true);
        m
    }

    fn actions(d: &Drawn) -> Vec<Action> {
        d.hits.iter().map(|h| h.action.clone()).collect()
    }

    /// No sidebar; what it says for screen readers, the first settings, and the two ways on.
    #[test]
    fn greets_with_the_first_settings() {
        i18n::set(Choice::English);
        let m = both();
        let d = laid_out(&m);
        let all = actions(&d);
        assert!(!all.iter().any(|a| matches!(a, Action::Page(_))), "no sidebar: {all:?}");
        for wanted in [
            Action::Entry,
            Action::Claude,
            Action::Hooks,
            Action::Codex,
            Action::CodexHooks,
            Action::Copilot(false, false),
            Action::Autostart,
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
        assert!(d.hits.iter().all(|h| h.y + h.h <= view_h() && h.x + h.w <= WIDTH));
        assert!(d.hits.iter().all(|h| !h.desc.name.is_empty()));
    }

    /// Every agent has its switch; hooks only those that are used here and switched on.
    #[test]
    fn hooks_only_where_their_agent_is_used() {
        i18n::set(Choice::English);
        let none = Agents::default();
        for (agents, hooks, tone) in [
            (None, (false, false), Tone::Busy),
            (Some(none), (false, false), Tone::Info),
            (Some(Agents { codex: true, ..none }), (false, true), Tone::Good),
            (Some(Agents { claude: true, ..none }), (true, false), Tone::Good),
        ] {
            let mut m = Model { agents, ..model() };
            let all = actions(&laid_out(&m));
            assert_eq!((all.contains(&Action::Hooks), all.contains(&Action::CodexHooks)), hooks, "{agents:?}");
            assert!(all.contains(&Action::Claude) && all.contains(&Action::Codex), "{agents:?}");
            assert_eq!(agents_line(m.agents).tone, tone, "{agents:?}");
            (m.prefs.claude, m.prefs.codex) = (false, false);
            let all = actions(&laid_out(&m));
            assert!(!all.contains(&Action::Hooks) && !all.contains(&Action::CodexHooks), "switched off: {agents:?}");
        }
    }

    /// Drawn, in both languages and both themes: the same areas as laid out, nothing cut off.
    #[test]
    fn draws_in_both_languages() {
        use crate::tracking::{State, codex::Hooks};
        let states = [State::Off, State::On, State::Outdated];
        let each = [(Choice::English, true), (Choice::German, false)];
        for ((lang, dark), state) in each.into_iter().flat_map(|l| states.map(|s| (l, s))) {
            i18n::set(lang);
            let m = Model { dark, tracking: state, codex_hooks: Hooks { state, trusted: false }, ..both() };
            let expected = actions(&laid_out(&m));
            let mut drawn = None;
            let pixels = crate::gfx::testing::offscreen(WIDTH as i32, view_h() as i32, 96.0, |c| {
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
