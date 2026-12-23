//! The settings' pages and which window a start asks for: each page's name (as `trayward-gtk
//! web` opens it), title, icon and help, and whether it shows (an optional feature's page only
//! while it's on, as on Windows: its switch is on the Extensions page). Kept apart from the
//! window's widgets so it's tested.

use crate::prefs::Prefs;

/// Which page: the window builds each by it, so a new one can't be forgotten there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    General,
    Notifications,
    Limits,
    Extensions,
    Monitor,
    Forge,
    Away,
    Mqtt,
    Mailbox,
    Web,
    Custom,
}

/// A page of the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    pub which: Which,
    /// Its name, as a start asks for it (`trayward-gtk forge`).
    pub name: &'static str,
    /// Its title (English; the window shows it translated).
    pub title: &'static str,
    pub icon: &'static str,
    /// Its help: a file of the docs, and the heading there.
    pub help: (&'static str, &'static str),
}

/// The help page of the settings, as on Windows.
const SETTINGS_DOC: &str = "docs/settings.md";

/// The pages, in the order the sidebar lists them (Windows' order).
pub const PAGES: [Page; 11] = [
    Page {
        which: Which::General,
        name: "general",
        title: "General",
        icon: "emblem-system-symbolic",
        help: ("docs/linux.md", "Settings and statistics"),
    },
    Page {
        which: Which::Notifications,
        name: "notifications",
        title: "Notifications",
        icon: "preferences-system-notifications-symbolic",
        help: ("docs/linux.md", "Notifications and sounds"),
    },
    Page {
        which: Which::Limits,
        name: "limits",
        title: "Limits",
        icon: "dialog-warning-symbolic",
        help: (SETTINGS_DOC, "Limits page"),
    },
    Page {
        which: Which::Extensions,
        name: "extensions",
        title: "Extensions",
        icon: "application-x-addon-symbolic",
        help: (SETTINGS_DOC, "Extensions page"),
    },
    Page {
        which: Which::Monitor,
        name: "monitor",
        title: "System monitor",
        icon: "power-profile-performance-symbolic",
        help: (SETTINGS_DOC, "System monitor page"),
    },
    Page {
        which: Which::Forge,
        name: "forge",
        title: "GitLab and GitHub",
        icon: "insert-link-symbolic",
        help: (SETTINGS_DOC, "GitLab and GitHub page"),
    },
    Page {
        which: Which::Away,
        name: "away",
        title: "Away mode",
        icon: "phone-symbolic",
        help: (SETTINGS_DOC, "Away page"),
    },
    Page {
        which: Which::Mqtt,
        name: "mqtt",
        title: "MQTT",
        icon: "go-home-symbolic",
        help: (SETTINGS_DOC, "MQTT page"),
    },
    Page {
        which: Which::Mailbox,
        name: "mailbox",
        title: "Mailbox",
        icon: "mail-unread-symbolic",
        help: (SETTINGS_DOC, "Mailbox page"),
    },
    Page {
        which: Which::Web,
        name: "web",
        title: "Web companion",
        icon: "network-wireless-symbolic",
        help: (SETTINGS_DOC, "Web companion page"),
    },
    Page {
        which: Which::Custom,
        name: "custom",
        title: "Custom extensions",
        icon: "text-x-generic-symbolic",
        help: (SETTINGS_DOC, "Custom extensions page"),
    },
];

/// The page named `name`.
pub fn page(name: &str) -> Option<&'static Page> {
    PAGES.iter().find(|p| p.name == name)
}

/// Whether `name` is an optional feature's page, there only while that's on.
pub fn of_extension(name: &str) -> bool {
    let at = |name: &str| PAGES.iter().position(|p| p.name == name);
    at(name) > at("extensions")
}

/// Whether page `name` shows with the settings `p`: an optional feature's only while it's on.
pub fn shown(name: &str, p: &Prefs) -> bool {
    page(name).is_some_and(|page| match page.which {
        Which::General | Which::Notifications | Which::Limits | Which::Extensions => true,
        Which::Monitor => p.monitor.on,
        Which::Forge => p.forge,
        Which::Away => p.away,
        Which::Mqtt => p.mqtt,
        Which::Mailbox => p.mailbox,
        Which::Web => p.web,
        Which::Custom => p.own_extensions,
    })
}

/// The page the settings open on when page `asked` is asked for: it, while it shows; an optional
/// feature's that's off opens the Extensions page, where it's switched on; another name, General.
pub fn opens_on(asked: &str, p: &Prefs) -> &'static str {
    match page(asked) {
        Some(page) if shown(page.name, p) => page.name,
        Some(_) => "extensions",
        None => "general",
    }
}

/// The Welcome window's help.
const WELCOME_HELP: (&str, &str) = ("docs/linux.md", "The Welcome window");

/// Where page `name`'s help is (or the Welcome window's).
pub fn help_url(name: &str) -> Option<String> {
    let (file, heading) = if name == WELCOME { WELCOME_HELP } else { page(name)?.help };
    Some(trayward_core::docs::url(file, heading))
}

/// The windows, by the name the tray starts the program with.
pub const SETTINGS: &str = "settings";
pub const STATISTICS: &str = "statistics";
/// The Welcome window.
pub const WELCOME: &str = "welcome";
/// Pairing a phone with the web companion.
pub const PAIR: &str = "pair";
/// A session's live view: `live <session id>`.
pub const LIVE: &str = "live";

/// Which window the arguments ask for: the settings unless it's the statistics, a live view, pairing
/// or Welcome; a page of the settings by its name (`web`) opens them on it. The first argument is
/// the program's own name.
pub fn which(args: &[String]) -> &'static str {
    let asks = |name: &str| args.iter().skip(1).any(|a| a == name);
    if asks(STATISTICS) {
        STATISTICS
    } else if asks(LIVE) {
        LIVE
    } else if asks(PAIR) {
        PAIR
    } else if asks(WELCOME) {
        WELCOME
    } else {
        PAGES.iter().map(|p| p.name).find(|p| asks(p)).unwrap_or(SETTINGS)
    }
}

/// The session whose live view the arguments ask for: the word after `live`.
pub fn live_id(args: &[String]) -> Option<String> {
    args.iter().skip(1).skip_while(|a| *a != LIVE).nth(1).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GNOME's icons change their names now and then; a page without one has a "missing" sign.
    /// (Checked where GNOME's icons are installed.)
    #[test]
    fn every_page_has_an_icon_gnome_has() {
        let Ok(kinds) = std::fs::read_dir("/usr/share/icons/Adwaita/symbolic") else { return };
        let kinds: Vec<_> = kinds.flatten().map(|k| k.path()).collect();
        for page in &PAGES {
            let file = format!("{}.svg", page.icon);
            assert!(kinds.iter().any(|k| k.join(&file).is_file()), "{file}");
        }
    }

    #[test]
    fn an_optional_features_page_shows_while_its_on() {
        let mut p = Prefs::default();
        assert!(shown("general", &p) && shown("extensions", &p));
        assert!(!shown("forge", &p) && !shown("nonsense", &p));
        assert_eq!(opens_on("forge", &p), "extensions", "off: where it's switched on");
        assert_eq!(opens_on("nonsense", &p), "general");
        p.forge = true;
        p.monitor.on = true;
        p.away = true;
        p.mqtt = true;
        p.mailbox = true;
        p.web = true;
        p.own_extensions = true;
        assert!(PAGES.iter().all(|page| shown(page.name, &p)));
        let under: Vec<_> = PAGES.iter().filter(|page| of_extension(page.name)).map(|page| page.name).collect();
        assert_eq!(under, ["monitor", "forge", "away", "mqtt", "mailbox", "web", "custom"]);
        assert_eq!(opens_on("forge", &p), "forge");
        assert_eq!(opens_on("web", &p), "web");
    }

    #[test]
    fn each_pages_title_has_its_german() {
        use trayward_core::i18n::{self, Choice};
        i18n::set(Choice::German);
        // Two are the same word in German.
        for page in PAGES.iter().filter(|p| !["MQTT", "Limits"].contains(&p.title)) {
            assert_ne!(crate::i18n::tr(page.title), page.title, "{}", page.title);
        }
        i18n::set(Choice::English);
    }

    #[test]
    fn each_page_has_its_help() {
        assert_eq!(
            help_url("forge").as_deref(),
            Some("https://github.com/TheDelta/Trayward/blob/main/docs/settings.md#gitlab-and-github-page")
        );
        assert_eq!(help_url("nonsense"), None);
        // Each heading is there, in the file it names.
        for (file, heading) in PAGES.iter().map(|p| p.help).chain([WELCOME_HELP]) {
            let doc = match file {
                "docs/linux.md" => include_str!("../../../docs/linux.md"),
                _ => include_str!("../../../docs/settings.md"),
            };
            assert!(doc.lines().any(|l| l.trim_start_matches('#').trim() == heading), "{heading}");
        }
    }

    #[test]
    fn opens_the_window_asked_for() {
        let args = |list: &[&str]| list.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(which(&args(&["trayward-gtk", "statistics"])), STATISTICS);
        assert_eq!(which(&args(&["trayward-gtk", "--demo", "statistics"])), STATISTICS);
        assert_eq!(which(&args(&["trayward-gtk", "settings"])), SETTINGS);
        assert_eq!(which(&args(&["trayward-gtk", "pair"])), PAIR);
        assert_eq!(which(&args(&["trayward-gtk", "welcome", "--demo"])), WELCOME);
        assert_eq!(which(&args(&["trayward-gtk", "web"])), "web");
        assert_eq!(which(&args(&["trayward-gtk", "extensions"])), "extensions");
        assert_eq!(which(&args(&["trayward-gtk", "custom"])), "custom");
        assert_eq!(which(&args(&["trayward-gtk"])), SETTINGS);
        let live = args(&["trayward-gtk", "live", "0b8f-11"]);
        assert_eq!((which(&live), live_id(&live).as_deref()), (LIVE, Some("0b8f-11")));
        assert_eq!(live_id(&args(&["trayward-gtk", "live"])), None);
        // The program's own name is no request.
        assert_eq!(which(&args(&["statistics"])), SETTINGS);
    }
}
