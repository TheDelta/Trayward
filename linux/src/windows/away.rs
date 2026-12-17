//! The settings window's away mode: its switches, and the push service it sends to, kept in
//! the Secret Service (`os::secret`), never in the settings file: an address or token is a
//! secret. The keyring is read and written on a thread (a locked one asks for its password
//! first); the demo doesn't touch it.

use super::settings::{changed, choice, switch};
use super::tell_tray;
use crate::i18n::{f, t};
use crate::prefs::{AWAY_MINUTES, PUSH_SECRET, Prefs};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::rc::Rc;
use trayward_core::{demo, os, push};

/// What the settings show for a push service: its service and host, never a secret, and
/// what to know about it.
fn describe(c: &push::Config) -> String {
    let d = push::describe(c);
    if c.insecure() {
        f("{0} · Potentially insecure (http://): use it only on a trusted local network", &[&d])
    } else if c.public() {
        format!("{d} · {}", t("Goes to ntfy.sh too: anyone who knows your topic can read it"))
    } else {
        d
    }
}

fn minutes(m: u32) -> String {
    f("{0} minutes", &[&m])
}

/// The away mode group.
pub fn group(prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay) -> adw::PreferencesGroup {
    let p = prefs.borrow().clone();
    let group = adw::PreferencesGroup::builder()
        .title(t("Away mode"))
        .description(t("While you're away, notifications go to your phone too"))
        .build();
    let on = switch(t("Away mode"), t("A session that needs you goes to your phone as a push"), p.away);
    let (pr, to) = (prefs.clone(), toasts.clone());
    on.connect_active_notify(move |row| changed(&pr, &to, |p| p.away = row.is_active()));
    group.add(&on);
    let (pr, to) = (prefs.clone(), toasts.clone());
    group.add(&choice(
        t("Away after"),
        t("Minutes without keyboard or mouse"),
        &AWAY_MINUTES,
        p.away_minutes,
        minutes,
        move |v| changed(&pr, &to, |p| p.away_minutes = v),
    ));
    let done = switch(t("Notify when done"), t("A session finished its turn"), p.away_done);
    let (pr, to) = (prefs.clone(), toasts.clone());
    done.connect_active_notify(move |row| changed(&pr, &to, |p| p.away_done = row.is_active()));
    group.add(&done);
    let reply = switch(
        t("Include the last reply"),
        t("Replies can hold code, paths and secrets: they go to your push service too"),
        p.away_reply,
    );
    let (pr, to) = (prefs.clone(), toasts.clone());
    reply.connect_active_notify(move |row| changed(&pr, &to, |p| p.away_reply = row.is_active()));
    group.add(&reply);
    let cache = switch(
        t("Notify when a cache runs out"),
        t("A session waiting for you, in its cache's last minutes"),
        p.away_cache,
    );
    let (pr, to) = (prefs.clone(), toasts.clone());
    cache.connect_active_notify(move |row| changed(&pr, &to, |p| p.away_cache = row.is_active()));
    group.add(&cache);
    let priorities = Priorities::new(&group, prefs, toasts);
    service(&group, prefs, toasts, priorities);
    group
}

/// A priority as the list shows it: ntfy's by name (its 3, "default" in ntfy, is Normal here:
/// Default is sending none), Gotify's as numbers.
fn priority_name(service: push::Service, n: u8) -> String {
    let name = match (service, n) {
        (push::Service::Ntfy, 1) => t("Min"),
        (push::Service::Ntfy, 2) => t("Low"),
        (push::Service::Ntfy, 3) => t("Normal"),
        (push::Service::Ntfy, 4) => t("High"),
        (push::Service::Ntfy, 5) => t("Urgent"),
        _ => return n.to_string(),
    };
    name.to_string()
}

/// The priority each kind of push goes with, for the saved service while it takes one.
struct Priorities {
    /// Each kind's row, and what's connected to it for the service shown.
    rows: Vec<(trayward_core::away::Kind, adw::ComboRow, RefCell<Option<glib::SignalHandlerId>>)>,
    prefs: Rc<RefCell<Prefs>>,
    toasts: adw::ToastOverlay,
}

impl Priorities {
    fn new(group: &adw::PreferencesGroup, prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay) -> Rc<Priorities> {
        use trayward_core::away::Kind;
        let titles = [(Kind::NeedsYou, t("Needs you")), (Kind::Done, t("Done")), (Kind::Cache, t("Cache runs out"))];
        let rows = titles
            .into_iter()
            .map(|(kind, title)| {
                let row = adw::ComboRow::builder().title(title).visible(false).build();
                group.add(&row);
                (kind, row, RefCell::new(None))
            })
            .collect();
        Rc::new(Priorities { rows, prefs: prefs.clone(), toasts: toasts.clone() })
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
            let now = self.prefs.borrow().priorities.get(service, *kind);
            let at = values.iter().position(|v| *v == now).and_then(|i| u32::try_from(i).ok()).unwrap_or(0);
            row.set_selected(at);
            row.set_subtitle(&match service {
                push::Service::Ntfy => t("ntfy priority").to_string(),
                _ => t("Gotify priority").to_string(),
            });
            row.set_visible(true);
            let (me, kind) = (Rc::downgrade(self), *kind);
            let id = row.connect_selected_notify(move |row| {
                let Some(me) = me.upgrade() else { return };
                let Some(&value) = usize::try_from(row.selected()).ok().and_then(|i| values.get(i)) else { return };
                changed(&me.prefs, &me.toasts, |p| p.priorities.set(service, kind, value));
            });
            *handler.borrow_mut() = Some(id);
        }
    }
}

/// The push service: what's saved, a test, removing it, and an address to save; `priorities`
/// follow the service saved.
fn service(
    group: &adw::PreferencesGroup,
    prefs: &Rc<RefCell<Prefs>>,
    toasts: &adw::ToastOverlay,
    priorities: Rc<Priorities>,
) {
    let saved: Rc<RefCell<Option<push::Config>>> = Rc::new(RefCell::new(None));
    let row = adw::ActionRow::builder().title(t("Push service")).use_markup(false).build();
    let test = gtk::Button::builder().label(t("Test")).valign(gtk::Align::Center).sensitive(false).build();
    let remove = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text(t("Remove"))
        .valign(gtk::Align::Center)
        .sensitive(false)
        .build();
    remove.add_css_class("destructive-action");
    row.add_suffix(&test);
    row.add_suffix(&remove);
    group.add(&row);
    let entry = adw::PasswordEntryRow::builder().title(t("Paste its address")).show_apply_button(true).build();
    group.add(&entry);

    // What's saved, shown once read.
    let show = {
        let (row, test, remove, saved) = (row.clone(), test.clone(), remove.clone(), saved.clone());
        move |config: Option<push::Config>| {
            priorities.show(config.as_ref().map(push::Config::service));
            row.set_subtitle(&config.as_ref().map_or_else(|| t("None yet: paste its address below").into(), describe));
            test.set_sensitive(config.is_some());
            remove.set_sensitive(config.is_some());
            *saved.borrow_mut() = config;
        }
    };
    if demo::active() {
        // Nothing of the user's: no keyring.
        entry.set_sensitive(false);
        show(None);
    } else {
        row.set_subtitle(t("Reading the keyring…"));
        let show = show.clone();
        let to = toasts.clone();
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(|| os::secret::read(PUSH_SECRET)).await {
                Ok(text) => show(text.and_then(|s| push::Config::load(&s))),
                Err(_) => to.add_toast(adw::Toast::new(t("The keyring couldn't be reached"))),
            }
        });
    }

    let to = toasts.clone();
    let show_saved = show.clone();
    entry.connect_apply(move |entry| {
        let Some(config) = push::Config::from_address(&entry.text()) else {
            to.add_toast(adw::Toast::new(t("That isn't an address a push can go to")));
            return;
        };
        entry.set_text("");
        let (to, show) = (to.clone(), show_saved.clone());
        glib::spawn_future_local(async move {
            let stored = config.stored();
            let written = gio::spawn_blocking(move || os::secret::write(PUSH_SECRET, "", &stored)).await;
            match written {
                Ok(Ok(())) => {
                    show(Some(config));
                    tell_tray();
                }
                Ok(Err(e)) => to.add_toast(adw::Toast::new(&f("The keyring didn't keep it: {0}", &[&e]))),
                Err(_) => to.add_toast(adw::Toast::new(t("The keyring couldn't be reached"))),
            }
        });
    });

    let (to, pr, from) = (toasts.clone(), prefs.clone(), saved.clone());
    test.connect_clicked(move |button| {
        let Some(config) = from.borrow().clone() else { return };
        // With the reply switched on, a sample of one, to see how the service shows it.
        let reply = pr.borrow().away_reply.then(|| t("The agent's last reply comes here.").to_string());
        let text = t("Trayward can reach your phone.").to_string();
        button.set_sensitive(false);
        let (to, button) = (to.clone(), button.clone());
        glib::spawn_future_local(async move {
            let sent = gio::spawn_blocking(move || push::send(&config, &text, reply.as_deref(), None)).await;
            button.set_sensitive(true);
            let message = match sent {
                Ok(Ok(())) => t("Sent: have a look at your phone").to_string(),
                Ok(Err(e)) => f("Not sent: {0}", &[&e]),
                Err(_) => t("Not sent: the test didn't finish").to_string(),
            };
            to.add_toast(adw::Toast::new(&message));
        });
    });

    let to = toasts.clone();
    remove.connect_clicked(move |button| {
        let (to, show) = (to.clone(), show.clone());
        let forget = move || {
            let (to, show) = (to.clone(), show.clone());
            glib::spawn_future_local(async move {
                match gio::spawn_blocking(|| os::secret::delete(PUSH_SECRET)).await {
                    Ok(Ok(())) => {
                        show(None);
                        tell_tray();
                    }
                    Ok(Err(e)) => to.add_toast(adw::Toast::new(&f("The keyring didn't let it go: {0}", &[&e]))),
                    Err(_) => to.add_toast(adw::Toast::new(t("The keyring couldn't be reached"))),
                }
            });
        };
        super::confirm(
            button,
            t("Remove the push service?"),
            t("Its address is forgotten; to use it again, paste it again."),
            t("Remove"),
            forget,
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_push_service_is_shown_without_its_secret() {
        let ntfy = push::Config::from_address("https://ntfy.sh/my-secret-topic").unwrap();
        let shown = describe(&ntfy);
        assert!(!shown.contains("my-secret-topic"), "{shown}");
        assert!(shown.contains("anyone who knows your topic"), "{shown}");
        let local = push::Config::from_address("http://192.168.1.10:8080/hook").unwrap();
        assert!(describe(&local).contains("Potentially insecure"));
    }
}
