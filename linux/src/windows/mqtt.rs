//! The settings window's MQTT group: on or off, the broker's address, and its password,
//! which is kept in the Secret Service (`os::secret`), never in the settings file. A pasted
//! address with a password in it (`mqtt://user:password@host`) keeps the password there too.

use super::settings::{changed, switch};
use super::tell_tray;
use crate::i18n::{f, t};
use crate::prefs::{MQTT_SECRET, Prefs};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::rc::Rc;
use trayward_core::{demo, mqtt, os};

/// Keeps the broker's password in the keyring (none: removes it), on a thread; a toast says
/// how it went.
fn keep_password(password: Option<String>, toasts: &adw::ToastOverlay) {
    let to = toasts.clone();
    let done = if password.is_some() { t("Saved in your keyring") } else { t("Removed from your keyring") };
    glib::spawn_future_local(async move {
        let kept = gio::spawn_blocking(move || match password {
            Some(p) => os::secret::write(MQTT_SECRET, "mqtt", &p),
            None => os::secret::delete(MQTT_SECRET),
        })
        .await;
        match kept {
            Ok(Ok(())) => {
                super::toast(&to, done);
                tell_tray();
            }
            Ok(Err(e)) => super::toast(&to, &f("The keyring didn't keep it: {0}", &[&e])),
            Err(_) => super::toast(&to, t("The keyring couldn't be reached")),
        }
    });
}

/// The MQTT group.
pub fn group(prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay) -> adw::PreferencesGroup {
    let p = prefs.borrow().clone();
    let group = adw::PreferencesGroup::builder()
        .title("MQTT")
        .description(t(
            "Limits and sessions to your broker, for Home Assistant: it finds the entities by itself. Only names and states go out, no prompts.",
        ))
        .build();
    let on = switch("MQTT", t("Publish to the broker below"), p.mqtt);
    let (pr, to) = (prefs.clone(), toasts.clone());
    on.connect_active_notify(move |row| changed(&pr, &to, |p| p.mqtt = row.is_active()));
    group.add(&on);

    let broker = adw::EntryRow::builder()
        .title(t("Broker: mqtt://user@host:1883, mqtts:// for TLS"))
        // (Not in the demo: it shows nothing of the user's.)
        .text(if demo::active() { "" } else { p.mqtt_broker.as_deref().unwrap_or_default() })
        .show_apply_button(true)
        .build();
    let (pr, to) = (prefs.clone(), toasts.clone());
    broker.connect_apply(move |row| {
        let text = row.text().to_string();
        if text.trim().is_empty() {
            changed(&pr, &to, |p| p.mqtt_broker = None);
            return;
        }
        match mqtt::parse(&text) {
            Err(e) => super::toast(&to, e.text()),
            Ok(b) => {
                // The password goes to the keyring, the rest to the settings.
                row.set_text(&b.shown());
                if let Some(password) = b.password.clone().filter(|_| !demo::active()) {
                    keep_password(Some(password), &to);
                }
                changed(&pr, &to, |p| p.mqtt_broker = Some(b.shown()));
            }
        }
    });
    group.add(&broker);

    let password = adw::PasswordEntryRow::builder()
        .title(t("Password (kept in your keyring; empty removes it)"))
        .show_apply_button(true)
        .build();
    let to = toasts.clone();
    password.connect_apply(move |row| {
        let text = row.text().to_string();
        row.set_text("");
        if !text.is_empty() {
            keep_password(Some(text), &to);
            return;
        }
        // Empty: the saved one goes, once that's what's meant.
        let to = to.clone();
        super::confirm(
            row,
            t("Remove the broker's password?"),
            t("It's forgotten from your keyring; to use it again, enter it again."),
            t("Remove"),
            move || keep_password(None, &to),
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
