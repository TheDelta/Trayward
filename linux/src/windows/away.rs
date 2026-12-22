//! The settings window's away mode (switched on and off on the Extensions page): its switches,
//! and the push service it sends to, kept in the Secret Service (`os::secret`), never in the
//! settings file: an address or token is a secret. The keyring is read and written on a thread (a
//! locked one asks for its password first); the demo doesn't touch it.

use super::settings::Settings;
use super::tell_tray;
use crate::i18n::{f, t, tr};
use crate::prefs::{AWAY_MINUTES, PUSH_SECRET};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use trayward_core::status::{Status, Tone};
use trayward_core::{demo, os, push};

/// What the settings show for a push service: its service and host, never a secret, and
/// what to know about it, which needs a look.
fn describe(c: &push::Config) -> Status {
    let d = push::describe(c);
    if c.insecure() {
        let text = f("{0} · Potentially insecure (http://): use it only on a trusted local network", &[&d]);
        Status::new(Tone::Warn, text)
    } else if c.public() {
        let known = t("Goes to ntfy.sh too: anyone who knows your topic can read it");
        Status::new(Tone::Warn, format!("{d} · {known}"))
    } else {
        Status::new(Tone::Plain, d)
    }
}

fn minutes(m: u32) -> String {
    f("{0} minutes", &[&m])
}

/// The away mode group (it shows while away mode is on: its switch is on the Extensions page).
pub fn group(s: &Settings) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(t("Away mode"))
        .description(t("While you're away, notifications go to your phone too"))
        .build();
    super::add_unknown_idle_row(
        &group,
        t("This desktop doesn't say how long the PC has been idle, so away mode can't tell when you're away"),
    );
    group.add(&s.choice(
        t("Away after"),
        t("Minutes without keyboard or mouse"),
        &AWAY_MINUTES,
        |p| p.away_minutes,
        minutes,
        |p, v| p.away_minutes = v,
    ));
    group.add(&s.switch(
        t("Notify when done"),
        t("A session finished its turn"),
        |p| p.away_done,
        |p, v| {
            p.away_done = v;
        },
    ));
    // Switching it on sends what the agent writes elsewhere: asked first, and marked while it's on.
    let reply = s.switch_asking(
        t("Include the last reply"),
        t("Replies can hold code, paths and secrets: they go to your push service too"),
        |p| p.away_reply,
        |p, v| p.away_reply = v,
        |row, on| {
            super::agree(
                row,
                t("Include the last reply?"),
                t(
                    "Pushes about agent sessions will carry what the agent wrote last. A reply can hold your code, file paths, project names and secrets the agent printed. Your push service gets it and keeps it, and your phone may show it on its lock screen.",
                ),
                on,
            );
        },
    );
    let warns = gtk::Image::from_icon_name("dialog-warning-symbolic");
    warns.add_css_class("warning");
    reply.bind_property("active", &warns, "visible").sync_create().build();
    reply.add_suffix(&warns);
    group.add(&reply);
    group.add(&s.switch(
        t("Notify when a cache runs out"),
        t("A session waiting for you, in its cache's last minutes"),
        |p| p.away_cache,
        |p, v| p.away_cache = v,
    ));
    let priorities = Priorities::new(&group, s);
    service(&group, s, priorities);
    group
}

/// A priority as the list shows it ([`push::Service::priority_name`]): Gotify's as numbers.
fn priority_name(service: push::Service, n: u8) -> String {
    service.priority_name(n).map_or_else(|| n.to_string(), tr)
}

/// The priority each kind of push goes with, for the saved service while it takes one.
struct Priorities {
    /// Each kind's row, and what's connected to it for the service shown.
    rows: Vec<(trayward_core::away::Kind, adw::ComboRow, RefCell<Option<glib::SignalHandlerId>>)>,
    settings: Settings,
}

impl Priorities {
    fn new(group: &adw::PreferencesGroup, s: &Settings) -> Rc<Priorities> {
        use trayward_core::away::Kind;
        let rows = Kind::ALL
            .into_iter()
            .map(|kind| {
                let row = adw::ComboRow::builder().title(tr(kind.label())).visible(false).build();
                group.add(&row);
                (kind, row, RefCell::new(None))
            })
            .collect();
        Rc::new(Priorities { rows, settings: s.clone() })
    }

    /// Shows the rows for `service`, with its priorities and the ones chosen; none for a
    /// service that takes none (or none saved).
    fn show(self: &Rc<Self>, service: Option<push::Service>) {
        let range = service.and_then(push::Service::priorities);
        for (kind, row, handler) in &self.rows {
            // What was connected for the service shown before goes first.
            if let Some(old) = handler.borrow_mut().take() {
                row.disconnect(old);
            }
            let (Some(service), Some(range)) = (service, range.clone()) else {
                row.set_visible(false);
                continue;
            };
            let values: Vec<Option<u8>> = std::iter::once(None).chain(range.map(Some)).collect();
            let names: Vec<String> = values
                .iter()
                .map(|v| v.map_or_else(|| t("Default").to_string(), |n| priority_name(service, n)))
                .collect();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            row.set_model(Some(&gtk::StringList::new(&refs)));
            let now = self.settings.get().priorities.get(service, *kind);
            let at = values.iter().position(|v| *v == now).and_then(|i| u32::try_from(i).ok()).unwrap_or(0);
            row.set_selected(at);
            row.set_subtitle(&tr(service.priority_title().unwrap_or_default()));
            row.set_visible(true);
            let (me, kind) = (Rc::downgrade(self), *kind);
            let id = row.connect_selected_notify(move |row| {
                let Some(me) = me.upgrade() else { return };
                let Some(&value) = usize::try_from(row.selected()).ok().and_then(|i| values.get(i)) else { return };
                // Put back when it couldn't be saved.
                let now = me.settings.get().priorities.get(service, kind);
                let was = values.iter().position(|v| *v == now).and_then(|i| u32::try_from(i).ok()).unwrap_or(0);
                let back = row.downgrade();
                me.settings.change(
                    |p| p.priorities.set(service, kind, value),
                    move || {
                        if let Some(row) = back.upgrade() {
                            row.set_selected(was);
                        }
                    },
                );
            });
            *handler.borrow_mut() = Some(id);
        }
    }
}

/// Shows a push service in the window (none: none saved).
type Show = Rc<dyn Fn(Option<push::Config>)>;

/// Reads the push service saved from the keyring, on a thread, and hands it to `show`; a locked
/// keyring isn't unlocked for it: `row` says so instead.
fn read_service(row: &adw::ActionRow, icon: &gtk::Image, show: &Show, s: &Settings) {
    let (show, row, icon, me) = (show.clone(), row.downgrade(), icon.clone(), s.clone());
    glib::spawn_future_local(async move {
        match gio::spawn_blocking(|| (os::secret::read(PUSH_SECRET), os::secret::locked())).await {
            Ok((None, true)) => {
                show(None);
                if let Some(row) = row.upgrade() {
                    let locked = Status::new(Tone::Warn, trayward_core::status::keyring_locked());
                    super::show_status(&row, &icon, &locked);
                }
            }
            Ok((text, _)) => show(text.and_then(|s| push::Config::load(&s))),
            Err(_) => me.toast(t("The keyring couldn't be reached")),
        }
    });
}

/// The push service: what's saved, a test, removing it, and an address to save; `priorities`
/// follow the service saved.
fn service(group: &adw::PreferencesGroup, s: &Settings, priorities: Rc<Priorities>) {
    let saved: Rc<RefCell<Option<push::Config>>> = Rc::new(RefCell::new(None));
    let row = adw::ActionRow::builder().title(t("Push service")).use_markup(false).build();
    let test = gtk::Button::builder().label(t("Test")).valign(gtk::Align::Center).sensitive(false).build();
    let icon = gtk::Image::new();
    icon.set_visible(false);
    row.add_suffix(&icon);
    row.add_suffix(&test);
    group.add(&row);
    super::add_keyring_row(group);
    let entry = adw::PasswordEntryRow::builder().title(t("Paste its address")).show_apply_button(true).build();
    group.add(&entry);

    // What's saved, shown once read; Remove while there's one.
    let remove_slot: Rc<RefCell<Option<gtk::Button>>> = Rc::default();
    let show: Show = {
        let (row, test, saved, slot) = (row.downgrade(), test.downgrade(), saved.clone(), remove_slot.clone());
        let icon = icon.clone();
        Rc::new(move |config: Option<push::Config>| {
            priorities.show(config.as_ref().map(push::Config::service));
            if let (Some(row), Some(test)) = (row.upgrade(), test.upgrade()) {
                let none = || Status::new(Tone::Plain, t("None yet: paste its address below"));
                super::show_status(&row, &icon, &config.as_ref().map_or_else(none, describe));
                test.set_sensitive(config.is_some());
                if let Some(remove) = slot.borrow().as_ref() {
                    remove.set_sensitive(config.is_some());
                }
            }
            *saved.borrow_mut() = config;
        })
    };
    let remove = {
        let (me, show) = (s.clone(), Rc::downgrade(&show));
        super::remove_button(
            t("Remove the push service?"),
            t("Its address is forgotten; to use it again, paste it again."),
            move || {
                let show = show.clone();
                let failed = |e: &str| f("The keyring didn't let it go: {0}", &[&e]);
                me.keyring(
                    || os::secret::delete(PUSH_SECRET),
                    failed,
                    move || {
                        if let Some(show) = show.upgrade() {
                            show(None);
                        }
                        tell_tray();
                    },
                );
            },
        )
    };
    remove.set_sensitive(false);
    row.add_suffix(&remove);
    remove_slot.replace(Some(remove));

    if demo::active() {
        // Nothing of the user's: no keyring.
        entry.set_sensitive(false);
        show(None);
    } else {
        row.set_subtitle(t("Reading the keyring…"));
        read_service(&row, &icon, &show, s);
        // Unlocked while the window shows: what's saved can be read now.
        let was = Cell::new(false);
        let (again, shown, icon, me) = (Rc::downgrade(&show), row.downgrade(), icon.clone(), s.clone());
        super::follow_state(&row, move |state| {
            if was.replace(state.keyring_locked) && !state.keyring_locked {
                if let (Some(show), Some(row)) = (again.upgrade(), shown.upgrade()) {
                    read_service(&row, &icon, &show, &me);
                }
            }
        });
    }

    // The entry holds `show` (the reading and the buttons hold it weakly).
    let (me, show_saved) = (s.clone(), show.clone());
    entry.connect_apply(move |entry| {
        let Some(config) = push::Config::from_address(&entry.text()) else {
            me.toast(t("That isn't an address a push can go to"));
            return;
        };
        entry.set_text("");
        let (stored, show) = (config.stored(), Rc::downgrade(&show_saved));
        let failed = |e: &str| f("The keyring didn't keep it: {0}", &[&e]);
        me.keyring(
            move || os::secret::write(PUSH_SECRET, "", &stored),
            failed,
            move || {
                if let Some(show) = show.upgrade() {
                    show(Some(config));
                }
                tell_tray();
            },
        );
    });

    let (me, from) = (s.clone(), saved.clone());
    test.connect_clicked(move |button| {
        let Some(config) = from.borrow().clone() else { return };
        // With the reply switched on, a sample of one, to see how the service shows it.
        let reply = me.get().away_reply.then(|| t("The agent's last reply comes here.").to_string());
        let text = t("Trayward can reach your phone.").to_string();
        button.set_sensitive(false);
        let (me, button) = (me.clone(), button.downgrade());
        glib::spawn_future_local(async move {
            let sent = gio::spawn_blocking(move || push::send(&config, &text, reply.as_deref(), None)).await;
            if let Some(button) = button.upgrade() {
                button.set_sensitive(true);
            }
            let message = match sent {
                Ok(Ok(())) => t("Sent: have a look at your phone").to_string(),
                Ok(Err(e)) => f("Not sent: {0}", &[&e]),
                Err(_) => t("Not sent: the test didn't finish").to_string(),
            };
            me.toast(&message);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_push_service_is_shown_without_its_secret() {
        let ntfy = push::Config::from_address("https://ntfy.sh/my-secret-topic").unwrap();
        let shown = describe(&ntfy).text;
        assert!(!shown.contains("my-secret-topic"), "{shown}");
        assert!(shown.contains("anyone who knows your topic"), "{shown}");
        let local = push::Config::from_address("http://192.168.1.10:8080/hook").unwrap();
        let shown = describe(&local);
        assert!(shown.text.contains("Potentially insecure") && shown.tone == Tone::Warn);
    }
}
