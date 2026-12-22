//! The settings window's MQTT group (switched on and off on the Extensions page): the broker's
//! address, and its password, which is kept in the Secret Service (`os::secret`), never in the
//! settings file. A pasted address with a password in it (`mqtt://user:password@host`) keeps the
//! password there too.

use super::settings::Settings;
use super::tell_tray;
use crate::i18n::{f, t};
use crate::prefs::MQTT_SECRET;
use adw::prelude::*;
use trayward_core::{demo, mqtt, os};

/// Keeps the broker's password in the keyring (none: removes it), on a thread; a toast says
/// how it went.
fn keep_password(password: Option<String>, s: &Settings) {
    let done = if password.is_some() { t("Saved in your keyring") } else { t("Removed from your keyring") };
    let said = s.clone();
    let op = move || match password {
        Some(p) => os::secret::write(MQTT_SECRET, "mqtt", &p),
        None => os::secret::delete(MQTT_SECRET),
    };
    s.keyring(
        op,
        |e| f("The keyring didn't keep it: {0}", &[&e]),
        move || {
            said.toast(done);
            tell_tray();
        },
    );
}

/// The MQTT group (it shows while MQTT is on: its switch is on the Extensions page).
pub fn group(s: &Settings) -> adw::PreferencesGroup {
    let p = s.get();
    let group = adw::PreferencesGroup::builder()
        .title("MQTT")
        .description(t(
            "Limits and sessions to your broker, for Home Assistant: it finds the entities by itself. Only names and states go out, no prompts.",
        ))
        .build();

    let broker = adw::EntryRow::builder()
        .title(t("Broker: mqtt://user@host:1883, mqtts:// for TLS"))
        // (Not in the demo: it shows nothing of the user's.)
        .text(if demo::active() { "" } else { p.mqtt_broker.as_deref().unwrap_or_default() })
        .show_apply_button(true)
        .build();
    let me = s.clone();
    broker.connect_apply(move |row| {
        let text = row.text().to_string();
        let was = me.get().mqtt_broker.unwrap_or_default();
        // What's saved shows again when the change couldn't be.
        let (back, before) = (row.downgrade(), was.clone());
        let undo = move || {
            if let Some(row) = back.upgrade() {
                row.set_text(&before);
            }
        };
        if text.trim().is_empty() {
            if was.is_empty() {
                return;
            }
            // Empty: the saved one goes with its password, once that's what's meant.
            row.set_text(&was);
            let (me, shown) = (me.clone(), row.downgrade());
            super::confirm(
                row,
                t("Remove the MQTT broker?"),
                t("Its address and password are forgotten; Trayward disconnects."),
                t("Remove"),
                move || {
                    if let Some(row) = shown.upgrade() {
                        row.set_text("");
                    }
                    me.change(|p| p.mqtt_broker = None, undo.clone());
                    keep_password(None, &me);
                },
            );
            return;
        }
        match mqtt::parse(&text) {
            Err(e) => me.toast(e.text()),
            Ok(b) => {
                // The password goes to the keyring, the rest to the settings.
                row.set_text(&b.shown());
                if let Some(password) = b.password.clone().filter(|_| !demo::active()) {
                    keep_password(Some(password), &me);
                }
                me.change(|p| p.mqtt_broker = Some(b.shown()), undo);
            }
        }
    });
    group.add(&broker);

    let password = adw::PasswordEntryRow::builder()
        .title(t("Password (kept in your keyring; empty removes it)"))
        .show_apply_button(true)
        .build();
    let me = s.clone();
    password.connect_apply(move |row| {
        let text = row.text().to_string();
        row.set_text("");
        if !text.is_empty() {
            keep_password(Some(text), &me);
            return;
        }
        // Empty: the saved one goes, once that's what's meant.
        let me = me.clone();
        super::confirm(
            row,
            t("Remove the broker's password?"),
            t("It's forgotten from your keyring; to use it again, enter it again."),
            t("Remove"),
            move || keep_password(None, &me),
        );
    });
    group.add(&password);
    if demo::active() {
        // Nothing of the user's: no keyring, no broker.
        broker.set_sensitive(false);
        password.set_sensitive(false);
    }
    // Its password is kept in the keyring: said when that's locked.
    super::say_if_keyring_locked(&group);
    group
}
