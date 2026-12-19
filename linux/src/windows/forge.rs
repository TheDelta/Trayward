//! The settings window's page of GitLab and GitHub (merge and pull requests, switched on and off
//! on the Extensions page): their notifications, how `glab` and `gh` stand, and each host's
//! login, with Trayward's own token pasted or removed there (kept in the keyring,
//! `forge::save_token`). How the tools and hosts stand is the tray's (it runs them): asked over
//! `App1.State` whenever the tray says it changed.

use super::settings::Settings;
use crate::i18n::{f, t};
use crate::state::Host;
use adw::prelude::*;
use trayward_core::{demo, forge};

/// The page's groups.
pub fn page(s: &Settings) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let main = adw::PreferencesGroup::builder()
        .title(t("Merge and pull requests"))
        .description(t(
            "Your open merge and pull requests in the sessions' projects, and how the sessions' branches' pipelines stand, through glab and gh with their logins",
        ))
        .build();
    main.add(&s.switch(
        t("Notifications"),
        t("When a pipeline of yours ends or a request is merged"),
        |p| p.forge_notify,
        |p, v| p.forge_notify = v,
    ));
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
    let shown = HostRows::default();

    let settings = s.clone();
    super::follow_state(&page, move |state| {
        let forge = &state.forge;
        for ((row, icon), tool) in tool_rows.iter().zip(&forge.tools) {
            super::show_status(row, icon, &tool.line);
        }
        // The rows change only when the hosts or their tokens do: their lines every time.
        let keys: Vec<_> = forge.hosts.iter().map(Host::key).collect();
        shown.renew(
            &keys,
            |old| hosts.remove(&old.row),
            || {
                let rows: Vec<HostRow> = forge.hosts.iter().map(|host| host_row(host, &settings)).collect();
                rows.iter().for_each(|row| hosts.add(&row.row));
                rows
            },
        );
        shown.each(|at, row| {
            if let Some(host) = forge.hosts.get(at) {
                super::show_status(&row.row, &row.icon, &host.line);
            }
        });
    });
    page
}

/// The hosts' rows, and what they're made of (each host's [`Host::key`]).
type HostRows = super::Rows<Vec<(forge::Forge, String, bool)>, HostRow>;

/// A host's row: how its login stands, and its buttons.
struct HostRow {
    row: adw::ActionRow,
    icon: gtk::Image,
}

/// The row of a host: Paste token, and Remove while Trayward keeps one.
fn host_row(host: &Host, s: &Settings) -> HostRow {
    let (forge, name) = (host.forge, &host.name);
    // A host's name is the tool's word: never read as markup.
    let row = adw::ActionRow::builder().title(name.as_str()).use_markup(false).build();
    let icon = gtk::Image::new();
    row.add_suffix(&icon);
    let content = adw::ButtonContent::builder().label(t("Paste token")).icon_name("edit-paste-symbolic").build();
    let paste = gtk::Button::builder().child(&content).valign(gtk::Align::Center).build();
    let (named, me) = (name.clone(), s.clone());
    paste.connect_clicked(move |button| paste_token(button, forge, &named, &me));
    row.add_suffix(&paste);
    if host.token {
        let ask = f(
            "Remove Trayward's token for {0}? {1} then uses its own login there again.",
            &[&name, &forge::program(forge)],
        );
        let (named, me) = (name.clone(), s.clone());
        let remove = super::remove_button(t("Remove the token?"), &ask, move || remove_token(forge, &named, &me));
        row.add_suffix(&remove);
    }
    HostRow { row, icon }
}

/// Takes the token from the clipboard, keeps it in the keyring and empties the clipboard; the
/// tray asks GitLab or GitHub again.
fn paste_token(button: &gtk::Button, forge: forge::Forge, host: &str, s: &Settings) {
    if demo::active() {
        s.toast(t("The demo keeps no tokens"));
        return;
    }
    let clipboard = button.clipboard();
    let (host, me) = (host.to_string(), s.clone());
    let emptied = clipboard.clone();
    clipboard.read_text_async(gtk::gio::Cancellable::NONE, move |text| {
        let text = text.ok().flatten().map(|t| t.trim().to_string()).unwrap_or_default();
        if !forge::looks_like_token(&text) {
            me.toast(t("No token on the clipboard"));
            return;
        }
        let said = me.clone();
        me.keyring(
            move || forge::save_token(forge, &host, &text),
            |e| f("Not saved: {0}", &[&e]),
            move || {
                // Not left lying around for the next paste.
                emptied.set_text("");
                super::tray_call(super::TRAY_APP, "Recheck", None);
                said.toast(t("Token saved, checking…"));
            },
        );
    });
}

/// Forgets Trayward's token for `host` (asked first): the tool's own login is used again.
fn remove_token(forge: forge::Forge, host: &str, s: &Settings) {
    if demo::active() {
        return;
    }
    let (host, said) = (host.to_string(), s.clone());
    s.keyring(
        move || forge::remove_token(forge, &host),
        |e| f("Not removed: {0}", &[&e]),
        move || {
            super::tray_call(super::TRAY_APP, "Recheck", None);
            said.toast(t("Token removed, checking…"));
        },
    );
}
