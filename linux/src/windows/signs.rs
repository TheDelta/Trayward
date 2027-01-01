//! The agents' signs in the statistics, each in its colour, as on Windows and in the GNOME
//! extension: whose a session, a limit or a number is.

use adw::prelude::*;
use std::cell::Cell;
use trayward_core::provider::Provider;

const AGENTS: [Provider; 3] = [Provider::Claude, Provider::Codex, Provider::Copilot];

fn of(who: Provider) -> &'static str {
    match who {
        Provider::Claude => "✻", // ✳ would be an emoji
        Provider::Codex => "⬡",
        Provider::Copilot => "◈",
    }
}

/// `who`'s colour on a dark or a light background, as Windows has them.
fn rgb(who: Provider, dark: bool) -> [u8; 3] {
    match (who, dark) {
        (Provider::Claude, true) => [0xF0, 0xA0, 0x7E],
        (Provider::Claude, false) => [0xC1, 0x5F, 0x3C],
        (Provider::Codex, true) => [0x7F, 0xD1, 0xC1],
        (Provider::Codex, false) => [0x0E, 0x7C, 0x6B],
        (Provider::Copilot, true) => [0xB8, 0xA1, 0xF5],
        (Provider::Copilot, false) => [0x6F, 0x42, 0xC1],
    }
}

/// `who`'s colour as a chart draws with it now.
pub fn color(who: Provider) -> (f64, f64, f64) {
    let [r, g, b] = rgb(who, adw::StyleManager::default().is_dark()).map(|c| f64::from(c) / 255.0);
    (r, g, b)
}

fn class(who: Provider) -> String {
    format!("trayward-{}", who.key())
}

/// The signs' size (the fonts draw them small) and colours as CSS; no colours with high contrast
/// on, which leaves them the text's.
fn css(dark: bool, high_contrast: bool) -> String {
    let size = ".trayward-sign { font-size: 1.5em; }\n";
    if high_contrast {
        return size.to_string();
    }
    let rule = |who: Provider| {
        let [r, g, b] = rgb(who, dark);
        format!(".{} {{ color: rgb({r}, {g}, {b}); }}\n", class(who))
    };
    format!("{size}{}", AGENTS.map(rule).concat())
}

/// Gives the signs their colours, once, and again whenever the desktop's style changes.
fn colored() {
    thread_local!(static DONE: Cell<bool> = const { Cell::new(false) });
    let Some(display) = gtk::gdk::Display::default() else { return };
    if DONE.replace(true) {
        return;
    }
    let provider = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let style = adw::StyleManager::default();
    let load = move |s: &adw::StyleManager| provider.load_from_data(&css(s.is_dark(), s.is_high_contrast()));
    load(&style);
    style.connect_dark_notify(load.clone());
    style.connect_high_contrast_notify(load);
}

/// `who`'s sign; its name for a screen reader, and when pointed at.
pub fn sign(who: Provider) -> gtk::Label {
    colored();
    // As wide for each, so what follows lines up.
    let sign = gtk::Label::builder().label(of(who)).width_request(18).tooltip_text(who.name()).build();
    sign.add_css_class("trayward-sign");
    sign.add_css_class(&class(who));
    sign.update_property(&[gtk::accessible::Property::Label(who.name())]);
    sign
}

/// Several agents' signs next to each other.
pub fn signs(agents: impl IntoIterator<Item = Provider>) -> gtk::Box {
    let all = gtk::Box::builder().spacing(2).valign(gtk::Align::Center).build();
    for who in agents {
        all.append(&sign(who));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_agent_has_a_sign_and_colours_of_its_own() {
        let signs = AGENTS.map(of);
        assert!(signs[0] != signs[1] && signs[1] != signs[2] && signs[0] != signs[2]);
        let (dark, light) = (css(true, false), css(false, false));
        for who in AGENTS {
            assert!(dark.contains(&class(who)) && light.contains(&class(who)));
            assert_ne!(rgb(who, true), rgb(who, false));
        }
        assert!(dark.contains(".trayward-codex { color: rgb(127, 209, 193); }"), "{dark}");
        assert!(!css(true, true).contains("color"), "high contrast: the text's own colour");
    }
}
