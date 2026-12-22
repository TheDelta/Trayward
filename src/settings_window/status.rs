//! The status lines in the settings' cards: how something stands, in its tone's colour.

use super::Model;
use crate::i18n::{f, t};
use crate::settings;
use crate::theme::{Color, Palette};
pub use trayward_core::status::{Status, Tone, forge_status, gpg_status, host_rows, host_status, tool_status};

/// What didn't fit onto the Widgets button, in blue (nothing's wrong): its width, what all
/// of it would need, what's left out (or that the widget went slim), and where all of it shows.
fn fit_status(fit: &crate::widget::Fit) -> Status {
    if fit.slim {
        let text = f(
            "Room for {0} of {1} px on the Widgets button: slim instead · Tray shows all of it",
            &[&fit.room, &fit.full],
        );
        return Status::new(Tone::Info, text);
    }
    let mut out: Vec<&str> = Vec::new();
    if fit.bars {
        out.push(t("usage bars"));
    }
    for label in &fit.values {
        let name = match *label {
            "↑" | "↓" => t("network"),
            "Disk" | "R" | "W" => t("disk"),
            other => other,
        };
        if !out.contains(&name) {
            out.push(name);
        }
    }
    let text = f(
        "Room for {0} of {1} px on the Widgets button: without {2} · Tray shows all of it",
        &[&fit.room, &fit.full, &out.join(", ")],
    );
    Status::new(Tone::Info, text)
}

/// What the Position card says about the Widgets button's room, when something didn't fit.
pub(super) fn position_fit(m: &Model) -> Option<Status> {
    m.fit.as_ref().filter(|_| m.place == settings::Place::Widgets).map(fit_status)
}

/// The same on the system monitor's card, where its values are switched: when some of
/// them were left out, or all of it for the slim widget.
pub(super) fn monitor_fit(m: &Model) -> Option<Status> {
    let on_button = m.prefs.monitor.on && m.place == settings::Place::Widgets;
    m.fit.as_ref().filter(|fit| on_button && (fit.slim || !fit.values.is_empty())).map(fit_status)
}

pub(super) fn tone_color(pal: &Palette, tone: Tone) -> Color {
    match tone {
        Tone::Plain => pal.text_dim,
        Tone::Busy | Tone::Info => pal.accent,
        Tone::Good => pal.done,
        Tone::Warn => pal.warn,
        Tone::Bad => pal.crit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Choice};
    use crate::settings_window::tests::{model, short};

    #[test]
    fn says_what_the_widgets_button_has_no_room_for() {
        i18n::set(Choice::English);
        let fit = short().unwrap();
        let s = fit_status(&fit);
        assert_eq!(s.tone, Tone::Info);
        let text =
            "Room for 180 of 262 px on the Widgets button: without usage bars, network, disk · Tray shows all of it";
        assert_eq!(s.text, text);
        let slim = fit_status(&crate::widget::Fit { slim: true, ..fit });
        assert_eq!(slim.text, "Room for 180 of 262 px on the Widgets button: slim instead · Tray shows all of it");
        // On the Widgets button, both cards say it...
        let button = Model { place: settings::Place::Widgets, widgets_button: true, fit: short(), ..model() };
        assert!(position_fit(&button).is_some() && monitor_fit(&button).is_some());
        // ...not in the tray, and the monitor's card not about the bars alone, or while it's off.
        let tray = Model { place: settings::Place::Tray, ..button.clone() };
        assert!(position_fit(&tray).is_none() && monitor_fit(&tray).is_none());
        let bars = Model { fit: short().map(|f| crate::widget::Fit { values: Vec::new(), ..f }), ..button.clone() };
        assert!(position_fit(&bars).is_some() && monitor_fit(&bars).is_none());
        let mut off = button.clone();
        off.prefs.monitor.on = false;
        assert!(monitor_fit(&off).is_none());
    }
}
