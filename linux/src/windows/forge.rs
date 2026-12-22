//! The settings window's page of GitLab and GitHub: merge and pull requests on or off, their
//! notifications, how `glab` and `gh` stand, and each host's login, with Trayward's own token
//! pasted or removed there (kept in the keyring, `forge::save_token`). How the tools and hosts
//! stand is the tray's (it runs them): asked over `App1.State` once a second while it's shown.

use super::settings::{changed, switch};
use crate::i18n::{f, t};
use crate::prefs::Prefs;
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;
use trayward_core::{demo, forge};

/// The page's groups.
pub fn page(prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let p = prefs.borrow().clone();

    let main = adw::PreferencesGroup::builder()
        .title(t("Merge and pull requests"))
        .description(t(
            "Your open merge and pull requests in the sessions' projects, and how the sessions' branches' pipelines stand, through glab and gh with their logins",
        ))
        .build();
    let on = switch(t("Merge and pull requests"), "", p.forge);
    let icon = gtk::Image::new();
    on.add_suffix(&icon);
    let (pr, to) = (prefs.clone(), toasts.clone());
    on.connect_active_notify(move |row| changed(&pr, &to, |p| p.forge = row.is_active()));
    main.add(&on);
    let notify = switch(t("Notifications"), t("When a pipeline of yours ends or a request is merged"), p.forge_notify);
    let (pr, to) = (prefs.clone(), toasts.clone());
    notify.connect_active_notify(move |row| changed(&pr, &to, |p| p.forge_notify = row.is_active()));
    on.bind_property("active", &notify, "sensitive").sync_create().build();
    main.add(&notify);
    page.add(&main);

    let tools = adw::PreferencesGroup::builder().title(t("Tools")).build();
    let tool_rows: Vec<(adw::ActionRow, gtk::Image)> = ["glab", "gh"]
        .iter()
        .map(|name| {
            let row = adw::ActionRow::builder().title(*name).build();
            let icon = gtk::Image::new();
            row.add_suffix(&icon);
            tools.add(&row);
            (row, icon)
        })
        .collect();
    page.add(&tools);

    let hosts = adw::PreferencesGroup::builder()
        .title(t("Logins"))
        .description(t(
            "glab and gh use their own login, or a token you paste for Trayward alone. It's kept in your keyring and goes to the tool only while it runs.",
        ))
        .build();
    page.add(&hosts);
    let shown: Rc<RefCell<Vec<HostRow>>> = Rc::default();

    let toasts = toasts.clone();
    super::follow_state(&page, move |state| {
        let forge = &state["forge"];
        super::show_status(&on, &icon, &forge["line"]);
        for ((row, icon), tool) in tool_rows.iter().zip(forge["tools"].as_array().into_iter().flatten()) {
            super::show_status(row, icon, &tool["line"]);
        }
        let listed: Vec<&Value> = forge["hosts"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
        let keys: Vec<(String, String, bool)> = listed.iter().filter_map(|h| host_key(h)).collect();
        // The rows change only when the hosts or their tokens do: their lines every time.
        if shown.borrow().iter().map(|r| r.key.clone()).collect::<Vec<_>>() != keys {
            for old in shown.borrow_mut().drain(..) {
                hosts.remove(&old.row);
            }
            for (key, host) in keys.iter().zip(&listed) {
                let row = host_row(key, &toasts);
                hosts.add(&row.row);
                super::show_status(&row.row, &row.icon, &host["line"]);
                shown.borrow_mut().push(row);
            }
        } else {
            for (row, host) in shown.borrow().iter().zip(&listed) {
                super::show_status(&row.row, &row.icon, &host["line"]);
            }
        }
    });
    page
}

/// A host as the tray lists it: its forge, its name, whether Trayward keeps a token for it.
fn host_key(host: &Value) -> Option<(String, String, bool)> {
    let forge = host["forge"].as_str()?.to_string();
    Some((forge, host["name"].as_str()?.to_string(), host["token"].as_bool().unwrap_or(false)))
}

/// A host's row: its name, how its login stands, and its buttons.
struct HostRow {
    key: (String, String, bool),
    row: adw::ActionRow,
    icon: gtk::Image,
}

/// The row of a host (`key`): Paste token, and Remove while Trayward keeps one.
fn host_row(key: &(String, String, bool), toasts: &adw::ToastOverlay) -> HostRow {
    let (kind, name, token) = key;
    let forge = if kind == "gitlab" { forge::Forge::GitLab } else { forge::Forge::GitHub };
    // A host's name is the tool's word: never read as markup.
    let row = adw::ActionRow::builder().title(name.as_str()).use_markup(false).build();
    let icon = gtk::Image::new();
    row.add_suffix(&icon);
    let content = adw::ButtonContent::builder().label(t("Paste token")).icon_name("edit-paste-symbolic").build();
    let paste = gtk::Button::builder().child(&content).valign(gtk::Align::Center).build();
    let (host, to) = (name.clone(), toasts.clone());
    paste.connect_clicked(move |button| paste_token(button, forge, &host, &to));
    row.add_suffix(&paste);
    if *token {
        let remove = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(t("Remove"))
            .valign(gtk::Align::Center)
            .css_classes(["destructive-action"])
            .build();
        let (host, to) = (name.clone(), toasts.clone());
        remove.connect_clicked(move |button| remove_token(button, forge, &host, &to));
        row.add_suffix(&remove);
    }
    HostRow { key: key.clone(), row, icon }
}

/// Takes the token from the clipboard, keeps it in the keyring and empties the clipboard; the
/// tray asks GitLab or GitHub again.
fn paste_token(button: &gtk::Button, forge: forge::Forge, host: &str, toasts: &adw::ToastOverlay) {
    if demo::active() {
        toasts.add_toast(adw::Toast::new(t("The demo keeps no tokens")));
        return;
    }
    let clipboard = button.clipboard();
    let (host, to) = (host.to_string(), toasts.clone());
    let emptied = clipboard.clone();
    clipboard.read_text_async(gtk::gio::Cancellable::NONE, move |text| {
        let text = text.ok().flatten().map(|t| t.trim().to_string()).unwrap_or_default();
        if !forge::looks_like_token(&text) {
            to.add_toast(adw::Toast::new(t("No token on the clipboard")));
            return;
        }
        // The keyring may ask to be unlocked first: on a thread, the window goes on meanwhile.
        glib::spawn_future_local(async move {
            let saved = gio::spawn_blocking(move || forge::save_token(forge, &host, &text)).await;
            let say = |text: &str| to.add_toast(adw::Toast::new(text));
            match saved {
                Ok(Ok(())) => {
                    // Not left lying around for the next paste.
                    emptied.set_text("");
                    super::tray_call(super::TRAY_APP, "Recheck", None);
                    say(t("Token saved, checking…"));
                }
                Ok(Err(e)) => say(&f("Not saved: {0}", &[&e])),
                Err(_) => say(&f("Not saved: {0}", &[&t("Failed")])),
            }
        });
    });
}

/// Forgets Trayward's token for `host`, after asking: the tool's own login is used again.
fn remove_token(button: &gtk::Button, forge: forge::Forge, host: &str, toasts: &adw::ToastOverlay) {
    let ask = f(
        "Remove Trayward's token for {0}? {1} then uses its own login there again.",
        &[&host, &forge::program(forge)],
    );
    let (host, to) = (host.to_string(), toasts.clone());
    super::confirm(button, t("Remove"), &ask, t("Remove"), move || {
        if demo::active() {
            return;
        }
        let (host, to) = (host.clone(), to.clone());
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(move || forge::remove_token(forge, &host)).await {
                Ok(Ok(())) => {
                    super::tray_call(super::TRAY_APP, "Recheck", None);
                    to.add_toast(adw::Toast::new(t("Token removed, checking…")));
                }
                Ok(Err(e)) => to.add_toast(adw::Toast::new(&e)),
                Err(_) => to.add_toast(adw::Toast::new(t("Failed"))),
            }
        });
    });
}
