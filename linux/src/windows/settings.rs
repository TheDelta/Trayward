//! The settings window: the Linux app's settings (`prefs.rs`), Claude Code hooks (Trayward's
//! hooks in Claude Code's settings), GitLab and GitHub (`forge.rs`), the system monitor
//! (`monitor.rs`), away mode (`away.rs`), MQTT
//! (`mqtt.rs`), the session mailbox and the user's own extensions (`extensions.rs`) and starting
//! at login, in GNOME's
//! preference rows. Each change is saved at once and the tray told; the demo changes nothing
//! of the user's.

use super::{follow_state, frame, tell_tray, toast};
use crate::i18n::{f, t};
use crate::prefs::{INTERVALS, Language, Prefs, WARN_FIVE_HOUR, WARN_WEEKLY};
use crate::{autostart, hooks};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use trayward_core::{demo, tracking, usage};

/// The settings' pages, by the name a window is opened on (`trayward-gtk web`).
pub const PAGES: [&str; 7] = ["general", "forge", "monitor", "away", "mqtt", "web", "extensions"];

/// The settings window's pages (its view stack), to show another.
pub fn pages_of(window: &impl IsA<gtk::Widget>) -> Option<adw::ViewStack> {
    let mut stack = vec![window.clone().upcast::<gtk::Widget>()];
    while let Some(w) = stack.pop() {
        if let Ok(pages) = w.clone().downcast::<adw::ViewStack>() {
            return Some(pages);
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            stack.push(c);
        }
    }
    None
}

/// The settings window, on the page `on` (one of [`PAGES`]).
pub fn window(app: &adw::Application, on: &str) -> adw::ApplicationWindow {
    let header = adw::HeaderBar::new();
    let stack = adw::ViewStack::new();
    let switcher = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Wide).build();
    header.set_title_widget(Some(&switcher));
    let (window, toasts) = frame(app, t("Trayward settings"), (760, 720), &header, &stack, true);
    let prefs = Rc::new(RefCell::new(Prefs::load()));
    let page = adw::PreferencesPage::new();
    fill(&page, &prefs, &toasts);
    stack.add_titled_with_icon(&page, Some("general"), t("General"), "preferences-system-symbolic");
    let one = |group: adw::PreferencesGroup| {
        let page = adw::PreferencesPage::new();
        page.add(&group);
        page
    };
    let forge = super::forge::page(&prefs, &toasts);
    stack.add_titled_with_icon(&forge, Some("forge"), t("GitLab and GitHub"), "network-server-symbolic");
    let monitor = one(super::monitor::group(&prefs, &toasts));
    stack.add_titled_with_icon(&monitor, Some("monitor"), t("System monitor"), "computer-symbolic");
    let away = one(super::away::group(&prefs, &toasts));
    stack.add_titled_with_icon(&away, Some("away"), t("Away mode"), "phone-symbolic");
    let mqtt = one(super::mqtt::group(&prefs, &toasts));
    stack.add_titled_with_icon(&mqtt, Some("mqtt"), "MQTT", "network-transmit-receive-symbolic");
    let web = one(super::web::group(&prefs, &toasts));
    stack.add_titled_with_icon(&web, Some("web"), t("Web companion"), "web-browser-symbolic");
    let extensions = super::extensions::page(&prefs, &toasts);
    stack.add_titled_with_icon(&extensions, Some("extensions"), t("Extensions"), "application-x-addon-symbolic");
    stack.set_visible_child_name(if PAGES.contains(&on) { on } else { "general" });
    window
}

/// A percentage as a choice: `80 %`, or Off for 0.
fn level(v: u8) -> String {
    if v == 0 { t("Off").to_string() } else { format!("{v} %") }
}

/// A refresh interval as a choice.
fn interval(secs: u32) -> String {
    match secs / 60 {
        1 => t("1 minute").to_string(),
        m => f("{0} minutes", &[&m]),
    }
}

/// The languages, as the choice offers them.
const LANGUAGES: [Language; 3] = [Language::System, Language::English, Language::German];

fn language(l: Language) -> &'static str {
    match l {
        Language::System => t("As the system"),
        Language::English => "English",
        Language::German => "Deutsch",
    }
}

/// A row that picks one of `choices`, shown by `name`, the current one `now`; `pick` takes
/// the new one.
pub(super) fn choice<T: Copy + PartialEq + 'static>(
    title: &str,
    subtitle: &str,
    choices: &'static [T],
    now: T,
    name: impl Fn(T) -> String,
    pick: impl Fn(T) + 'static,
) -> adw::ComboRow {
    let names: Vec<String> = choices.iter().map(|&c| name(c)).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let row = adw::ComboRow::builder()
        .title(title)
        .subtitle(subtitle)
        .model(&gtk::StringList::new(&refs))
        .selected(choices.iter().position(|&c| c == now).and_then(|i| u32::try_from(i).ok()).unwrap_or(0))
        .build();
    row.connect_selected_notify(move |row| {
        if let Some(&c) = usize::try_from(row.selected()).ok().and_then(|i| choices.get(i)) {
            pick(c);
        }
    });
    row
}

pub(super) fn switch(title: &str, subtitle: &str, on: bool) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).subtitle(subtitle).active(on).build()
}

/// Changes the settings with `change`, saves that change and tells the tray; a toast says when it
/// couldn't be saved. Saved on a thread into the file as it is then, so what the menu changed
/// meanwhile stays (`Prefs::save_change`).
pub(super) fn changed(prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay, change: impl FnOnce(&mut Prefs)) {
    let before = prefs.borrow().clone();
    change(&mut prefs.borrow_mut());
    let after = prefs.borrow().clone();
    // Nothing changed (a switch set to what the tray said): nothing to save.
    if demo::active() || after == before {
        return;
    }
    let (prefs, toasts) = (prefs.clone(), toasts.clone());
    glib::spawn_future_local(async move {
        match gio::spawn_blocking(move || Prefs::save_change(&before, &after)).await {
            Ok(Ok(saved)) => {
                *prefs.borrow_mut() = saved;
                tell_tray();
            }
            Ok(Err(e)) => toast(&toasts, &f("The settings couldn't be saved: {0}", &[&e])),
            Err(_) => toast(&toasts, &f("The settings couldn't be saved: {0}", &[&t("Failed")])),
        }
    });
}

/// The page's groups and rows, from the settings as they are.
fn fill(page: &adw::PreferencesPage, prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay) {
    let p = prefs.borrow().clone();

    let alerts = adw::PreferencesGroup::builder().title(t("Notifications")).build();
    let on =
        switch(t("Notifications"), t("When a session needs you or is done, and the limit warnings"), p.notifications);
    let (pr, to) = (prefs.clone(), toasts.clone());
    on.connect_active_notify(move |row| changed(&pr, &to, |p| p.notifications = row.is_active()));
    // The menu switches it too: shown as the tray has it (and then nothing to save).
    let (shown, pr) = (on.downgrade(), prefs.clone());
    follow_state(&on, move |state| {
        let (Some(now), Some(row)) = (state.menu.notifications, shown.upgrade()) else { return };
        if row.is_active() != now {
            pr.borrow_mut().notifications = now;
            row.set_active(now);
        }
    });
    alerts.add(&on);
    let sounds =
        switch(t("Sounds"), t("When a session needs you or is done, from the desktop's sound theme"), p.sounds);
    let (pr, to) = (prefs.clone(), toasts.clone());
    sounds.connect_active_notify(move |row| changed(&pr, &to, |p| p.sounds = row.is_active()));
    alerts.add(&sounds);
    let (pr, to) = (prefs.clone(), toasts.clone());
    alerts.add(&choice(
        t("Weekly limit"),
        t("A notification at this level, and again at 95 %"),
        &WARN_WEEKLY,
        p.warn_weekly,
        level,
        move |v| changed(&pr, &to, |p| p.warn_weekly = v),
    ));
    let (pr, to) = (prefs.clone(), toasts.clone());
    alerts.add(&choice(
        t("5-hour limit"),
        t("A notification at this level"),
        &WARN_FIVE_HOUR,
        p.warn_five_hour,
        level,
        move |v| changed(&pr, &to, |p| p.warn_five_hour = v),
    ));
    let pace =
        switch(t("Pace"), t("A notification when your pace would use up the week before it resets"), p.warn_pace);
    let (pr, to) = (prefs.clone(), toasts.clone());
    pace.connect_active_notify(move |row| changed(&pr, &to, |p| p.warn_pace = row.is_active()));
    alerts.add(&pace);
    let week = switch(t("Weekly summary"), t("A notification on Monday morning about last week"), p.week_summary);
    let (pr, to) = (prefs.clone(), toasts.clone());
    week.connect_active_notify(move |row| changed(&pr, &to, |p| p.week_summary = row.is_active()));
    alerts.add(&week);
    page.add(&alerts);

    let sessions = adw::PreferencesGroup::builder().title(t("Sessions")).build();
    // Only where the tray can listen for them (the login's runtime folder).
    if hooks::socket().is_some() {
        sessions.add(&hooks(toasts));
    }
    let hide = switch(
        t("Hide archived sessions"),
        t("Sessions you archived in VS Code stay out of the menu"),
        p.hide_archived,
    );
    let (pr, to) = (prefs.clone(), toasts.clone());
    hide.connect_active_notify(move |row| changed(&pr, &to, |p| p.hide_archived = row.is_active()));
    sessions.add(&hide);
    page.add(&sessions);

    let git = adw::PreferencesGroup::builder().title("Git").build();
    git.add(&gpg_timer(prefs, toasts, &p));
    page.add(&git);

    let agents = adw::PreferencesGroup::builder()
        .title(t("Other agents"))
        .description(t("Read from their own files, without signing in. Codex's limits are as of its last use."))
        .build();
    let codex = switch("Codex", t("OpenAI's Codex CLI: its limits and sessions"), p.codex);
    let (pr, to) = (prefs.clone(), toasts.clone());
    codex.connect_active_notify(move |row| changed(&pr, &to, |p| p.codex = row.is_active()));
    agents.add(&codex);
    let copilot = switch("Copilot", t("GitHub Copilot's agent: its sessions"), p.copilot);
    let (pr, to) = (prefs.clone(), toasts.clone());
    copilot.connect_active_notify(move |row| changed(&pr, &to, |p| p.copilot = row.is_active()));
    agents.add(&copilot);
    let limit = switch(t("Copilot's monthly limit"), t("Asked through gh, with its own login"), p.copilot_limit);
    let (pr, to) = (prefs.clone(), toasts.clone());
    limit.connect_active_notify(move |row| changed(&pr, &to, |p| p.copilot_limit = row.is_active()));
    copilot.bind_property("active", &limit, "sensitive").sync_create().build();
    agents.add(&limit);
    page.add(&agents);

    let general = adw::PreferencesGroup::builder().title(t("General")).build();
    let (pr, to) = (prefs.clone(), toasts.clone());
    general.add(&choice(
        t("Refresh usage every"),
        t("The usage API is rate-limited"),
        &INTERVALS,
        p.interval_secs,
        interval,
        move |v| changed(&pr, &to, |p| p.interval_secs = v),
    ));
    general.add(&start_at_login(toasts));
    let (pr, to) = (prefs.clone(), toasts.clone());
    general.add(&choice(
        t("Language"),
        t("Takes effect in a window opened after the change"),
        &LANGUAGES,
        p.language,
        |l| language(l).to_string(),
        move |v| {
            changed(&pr, &to, |p| p.language = v);
            trayward_core::i18n::set(v.choice());
        },
    ));
    page.add(&general);
}

/// The GPG key timer: in the menu, how long the key that signs commits stays unlocked; how its
/// setup stands as the tray last looked.
fn gpg_timer(prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay, p: &Prefs) -> adw::SwitchRow {
    let row = switch(t("GPG key timer"), t("How long your key stays unlocked"), p.gpg_timer);
    let icon = gtk::Image::new();
    row.add_suffix(&icon);
    let (pr, to) = (prefs.clone(), toasts.clone());
    row.connect_active_notify(move |row| changed(&pr, &to, |p| p.gpg_timer = row.is_active()));
    let shown = row.clone();
    super::follow_state(&row, move |state| super::show_status(&shown, &icon, &state.gpg));
    row
}

/// Claude Code hooks: Trayward's hooks in Claude Code's settings, added or removed.
fn hooks(toasts: &adw::ToastOverlay) -> adw::SwitchRow {
    let dir = usage::config_dir();
    // The demo reads nothing of the user's: it starts off.
    let on = !demo::active() && crate::hooks::state(&dir) == tracking::State::On;
    let row = switch(
        t("Claude Code hooks"),
        t("Sessions show as working, needing you or done the moment they are, through hooks in Claude Code's settings"),
        on,
    );
    let to = toasts.clone();
    let back = Rc::new(Cell::new(false));
    let quiet = back.clone();
    row.connect_active_notify(move |row| {
        if demo::active() || back.get() {
            return;
        }
        // Claude Code's settings are read and written on a thread: the window goes on meanwhile.
        let (dir, on, row, to, back) = (dir.clone(), row.is_active(), row.clone(), to.clone(), back.clone());
        glib::spawn_future_local(async move {
            let set =
                gio::spawn_blocking(move || crate::program::tray().and_then(|tray| tracking::set_for(&dir, on, &tray)))
                    .await
                    .unwrap_or_else(|_| Err(t("Failed").to_string()));
            if let Err(e) = set {
                toast(&to, &f("Couldn't change the Claude Code hooks: {0}", &[&e]));
                flip_back(&row, &back);
            }
            tell_tray();
        });
    });
    follow_menu(&row, &quiet, |menu| menu.hooks);
    row
}

/// Shows `row` as the tray has its switch in the menu (`of`), without acting on that (`quiet`):
/// switched in the menu, it doesn't stay as it was here.
fn follow_menu(row: &adw::SwitchRow, quiet: &Rc<Cell<bool>>, of: fn(&crate::state::Menu) -> Option<bool>) {
    let (shown, quiet) = (row.downgrade(), quiet.clone());
    follow_state(row, move |state| {
        let (Some(now), Some(row)) = (of(&state.menu), shown.upgrade()) else { return };
        if row.is_active() != now && !quiet.get() {
            quiet.set(true);
            row.set_active(now);
            quiet.set(false);
        }
    });
}

/// Puts a switch whose change failed back as it was, without acting on that (`back`).
fn flip_back(row: &adw::SwitchRow, back: &Rc<Cell<bool>>) {
    back.set(true);
    row.set_active(!row.is_active());
    back.set(false);
}

/// Start at login: the XDG autostart entry.
fn start_at_login(toasts: &adw::ToastOverlay) -> adw::SwitchRow {
    let on = !demo::active() && autostart::enabled();
    let row = switch(t("Start at login"), t("Starts Trayward when you log in"), on);
    let to = toasts.clone();
    let back = Rc::new(Cell::new(false));
    let quiet = back.clone();
    row.connect_active_notify(move |row| {
        if demo::active() || back.get() {
            return;
        }
        let (on, row, to, back) = (row.is_active(), row.clone(), to.clone(), back.clone());
        glib::spawn_future_local(async move {
            let set =
                gio::spawn_blocking(move || autostart::set(on)).await.unwrap_or_else(|_| Err(t("Failed").to_string()));
            if let Err(e) = set {
                toast(&to, &f("Start at login couldn't be changed: {0}", &[&e]));
                flip_back(&row, &back);
            }
            tell_tray();
        });
    });
    follow_menu(&row, &quiet, |menu| menu.autostart);
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::i18n::{self, Choice};

    #[test]
    fn names_the_choices() {
        i18n::set(Choice::English);
        assert_eq!(level(0), "Off");
        assert_eq!(level(80), "80 %");
        assert_eq!(interval(60), "1 minute");
        assert_eq!(interval(900), "15 minutes");
        assert_eq!(language(Language::System), "As the system");
        // A language's own name, in any language.
        i18n::set(Choice::German);
        assert_eq!(language(Language::English), "English");
        assert_eq!(interval(120), "2 Minuten");
        assert_eq!(level(0), "Aus");
        i18n::set(Choice::English);
    }
}
