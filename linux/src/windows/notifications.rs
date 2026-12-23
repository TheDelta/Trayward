//! The settings' Notifications page: notifications and sounds on or off, and what each kind of
//! sound is (`sounds.rs`): the desktop's, none, one of Trayward's own or a file, with a button to
//! hear it.

use super::settings::{self, Settings};
use crate::i18n::{t, tr};
use crate::notify;
use crate::prefs::{Popups, Prefs};
use crate::sounds::SoundChoice;
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use trayward_core::chimes::{self, VOLUMES, Volume};
use trayward_core::sounds::Kind;

/// The page.
pub fn page(s: &Settings) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::new();
    group.add(&settings::notifications(s));
    // Only GNOME has Trayward's own part of the top bar for them.
    if std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| d.eq_ignore_ascii_case("GNOME"))) {
        const PLACES: [Popups; 2] = [Popups::Desktop, Popups::Trayward];
        group.add(&s.choice(
            t("Where they show"),
            t("Next to Trayward needs its GNOME Shell extension"),
            &PLACES,
            |p| p.popups,
            |place| match place {
                Popups::Desktop => t("As GNOME's").to_string(),
                Popups::Trayward => t("Next to Trayward").to_string(),
            },
            |p, v| p.popups = v,
        ));
    }
    let sounds = settings::sounds(s);
    group.add(&sounds);
    page.add(&group);

    let each = adw::PreferencesGroup::builder()
        .title(t("Which sound"))
        .description(t("Your desktop plays them, and may be set to play none."))
        .build();
    each.add(&sound(s, Kind::NeedsYou, t("A session needs you"), |p, c| p.needs_sound = c));
    each.add(&sound(s, Kind::Done, t("A session is done"), |p, c| p.done_sound = c));
    each.add(&sound(s, Kind::Cache, t("A cache runs out"), |p, c| p.cache_sound = c));
    const LEVELS: [Volume; 3] = [VOLUMES[0].0, VOLUMES[1].0, VOLUMES[2].0];
    each.add(&s.choice(
        t("Volume"),
        t("For Trayward's own sounds"),
        &LEVELS,
        |p| p.volume,
        |v| VOLUMES.iter().find(|(one, _)| *one == v).map(|(_, name)| tr(name)).unwrap_or_default(),
        |p, v| p.volume = v,
    ));
    sounds.bind_property("active", &each, "sensitive").sync_create().build();
    page.add(&each);
    page
}

/// The choices of a kind's sound, in the list's order; the last picks a file.
const OWN_FILE: u32 = 5;

fn names(kind: Kind) -> Vec<String> {
    let mut names = vec![t("The desktop's").to_string(), t("Off").to_string()];
    names.extend(chimes::names(kind).iter().map(|name| tr(name)));
    names.push(t("Your own file…").to_string());
    names
}

/// Where `choice` is in the list.
fn place(choice: &SoundChoice) -> u32 {
    match choice {
        SoundChoice::Desktop => 0,
        SoundChoice::Off => 1,
        SoundChoice::Builtin(n) => 1 + u32::from(*n),
        SoundChoice::File(_) => OWN_FILE,
    }
}

/// What `place` in the list stands for; none for the file, which is picked first.
fn at(place: u32) -> Option<SoundChoice> {
    match place {
        0 => Some(SoundChoice::Desktop),
        1 => Some(SoundChoice::Off),
        n @ 2..=4 => u8::try_from(n - 1).ok().map(SoundChoice::Builtin),
        _ => None,
    }
}

/// What a choice is, under its row's title: what one of Trayward's sounds is like, the file.
fn about(kind: Kind, choice: &SoundChoice) -> String {
    match choice {
        SoundChoice::Builtin(n) => {
            chimes::descriptions(kind).get(usize::from(*n).saturating_sub(1)).map(|d| tr(d)).unwrap_or_default()
        }
        SoundChoice::File(path) => path.display().to_string(),
        SoundChoice::Desktop => t("From its sound theme").to_string(),
        SoundChoice::Off => String::new(),
    }
}

/// The row of `kind`'s sound, which `set` changes, with a button that plays it.
fn sound(s: &Settings, kind: Kind, title: &str, set: fn(&mut Prefs, SoundChoice)) -> adw::ComboRow {
    let names = names(kind);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let row = adw::ComboRow::builder().title(title).model(&gtk::StringList::new(&names)).build();
    let play = gtk::Button::builder()
        .icon_name("media-playback-start-symbolic")
        .tooltip_text(t("Shows a notification with this sound"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    row.add_suffix(&play);
    // Shown as the settings have it, without acting on that.
    let quiet = Rc::new(Cell::new(false));
    let show = {
        let (row, quiet, play, me) = (row.downgrade(), quiet.clone(), play.downgrade(), s.clone());
        Rc::new(move || {
            let choice = me.get().sound(kind).clone();
            if let (Some(row), Some(play)) = (row.upgrade(), play.upgrade()) {
                quiet.set(true);
                row.set_selected(place(&choice));
                row.set_subtitle(&glib::markup_escape_text(&about(kind, &choice)));
                play.set_sensitive(choice != SoundChoice::Off);
                quiet.set(false);
            }
        })
    };
    show();
    let choose = {
        let (me, show) = (s.clone(), show.clone());
        Rc::new(move |choice: SoundChoice| {
            let back = show.clone();
            me.change(|p| set(p, choice), move || back());
            show();
        })
    };
    row.connect_selected_notify(move |row| {
        if quiet.get() {
            return;
        }
        match at(row.selected()) {
            Some(choice) => choose(choice),
            // Until a file is picked it stays as it was.
            None => {
                show();
                let choose = choose.clone();
                pick_file(row, move |path| choose(SoundChoice::File(path)));
            }
        }
    });
    let (me, title) = (s.clone(), title.to_string());
    play.connect_clicked(move |_| {
        let (p, title) = (me.get(), title.clone());
        // The file may have to be made first: on a thread.
        std::thread::spawn(move || {
            // As a bubble, only the running Trayward can show it.
            if p.popups == Popups::Trayward && notify::try_out(super::tray(), kind, &title) {
                return;
            }
            p.sound(kind).prepare(kind, p.volume);
            let body = t("This is how it sounds.").to_string();
            notify::show_once(title, body, p.sound(kind).sound(kind, p.volume));
        });
    });
    row
}

/// Asks for a sound file over `row`'s window; `then` runs with the one picked.
fn pick_file(row: &adw::ComboRow, then: impl Fn(PathBuf) + 'static) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(t("Sounds")));
    filter.add_mime_type("audio/*");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder().title(t("Pick a sound file")).filters(&filters).build();
    let window = row.root().and_downcast::<gtk::Window>();
    dialog.open(window.as_ref(), gio::Cancellable::NONE, move |picked| {
        // Closed without one, or one that isn't a file on this PC: nothing changes.
        if let Some(path) = picked.ok().and_then(|file| file.path()) {
            then(path);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::i18n::{self as lang, Choice};

    #[test]
    fn each_place_in_the_list_is_its_choice() {
        lang::set(Choice::English);
        for kind in [Kind::NeedsYou, Kind::Done, Kind::Cache] {
            let names = names(kind);
            assert_eq!(names.len(), OWN_FILE as usize + 1);
            for n in 0..OWN_FILE {
                assert_eq!(place(&at(n).unwrap()), n, "{}", names[n as usize]);
            }
        }
        assert_eq!(at(OWN_FILE), None);
        let own = SoundChoice::File("/home/me/ding.ogg".into());
        assert_eq!((place(&own), about(Kind::Done, &own).as_str()), (OWN_FILE, "/home/me/ding.ogg"));
        assert_eq!(about(Kind::NeedsYou, &SoundChoice::Builtin(2)), "A single gentle bell");
        assert_eq!(about(Kind::Done, &SoundChoice::Off), "");
    }
}
