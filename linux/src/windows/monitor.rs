//! The settings window's system monitor: on or off, and each value: off, or one of its two ways
//! to show next to the limits (memory in percent or GB, the GPU busy or its video memory, the
//! disks busy or their rates), as on Windows.

use super::settings::{changed, switch};
use crate::i18n::t;
use crate::prefs::{Monitor, Prefs};
use adw::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

/// How a value shows: off, its first way, its second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Off,
    First,
    Second,
}

const WAYS: [Way; 3] = [Way::Off, Way::First, Way::Second];

/// The way a value shows, from whether it's on and whether its second way is chosen.
fn way(on: bool, second: bool) -> Way {
    match (on, second) {
        (false, _) => Way::Off,
        (true, false) => Way::First,
        (true, true) => Way::Second,
    }
}

/// The page's group.
pub fn group(prefs: &Rc<RefCell<Prefs>>, toasts: &adw::ToastOverlay) -> adw::PreferencesGroup {
    let m = prefs.borrow().monitor;
    let group = adw::PreferencesGroup::builder()
        .title(t("System monitor"))
        .description(t("Your PC's load next to the limits (where the top bar or tray shows text) and in the tooltip"))
        .build();
    let on = switch(t("System monitor"), "", m.on);
    let (pr, to) = (prefs.clone(), toasts.clone());
    on.connect_active_notify(move |row| changed(&pr, &to, |p| p.monitor.on = row.is_active()));
    group.add(&on);

    let toggle = |title: &str, subtitle: &str, now: bool, set: fn(&mut Monitor, bool)| {
        let row = switch(title, subtitle, now);
        let (pr, to) = (prefs.clone(), toasts.clone());
        row.connect_active_notify(move |row| changed(&pr, &to, |p| set(&mut p.monitor, row.is_active())));
        on.bind_property("active", &row, "sensitive").sync_create().build();
        group.add(&row);
    };
    toggle("CPU", t("Processor use"), m.cpu, |m, v| m.cpu = v);

    let ways = |title: &str, subtitle: &str, names: [&'static str; 2], now: Way, set: fn(&mut Monitor, Way)| {
        let (pr, to) = (prefs.clone(), toasts.clone());
        let name = move |w: Way| match w {
            Way::Off => t("Off").to_string(),
            Way::First => t(names[0]).to_string(),
            Way::Second => t(names[1]).to_string(),
        };
        let row = super::settings::choice(title, subtitle, &WAYS, now, name, move |w| {
            changed(&pr, &to, |p| set(&mut p.monitor, w));
        });
        on.bind_property("active", &row, "sensitive").sync_create().build();
        group.add(&row);
    };
    ways(t("Memory (RAM)"), t("In use, in percent or GB"), ["%", "GB"], way(m.ram, m.ram_gb), |m, w| {
        (m.ram, m.ram_gb) = (w != Way::Off, w == Way::Second);
    });
    ways("GPU", t("Busiest engine (%) or video memory (GB)"), ["%", "GB"], way(m.gpu, m.gpu_memory), |m, w| {
        (m.gpu, m.gpu_memory) = (w != Way::Off, w == Way::Second);
    });
    toggle(t("Network"), t("Sent ↑ and received ↓ per second"), m.net, |m, v| m.net = v);
    ways(
        t("Disk"),
        t("Busy time (%) or read and write rates"),
        ["%", "Read/write"],
        way(m.disk, m.disk_rates),
        |m, w| (m.disk, m.disk_rates) = (w != Way::Off, w == Way::Second),
    );
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_shows_one_way_or_not_at_all() {
        assert_eq!(way(false, true), Way::Off);
        assert_eq!(way(true, false), Way::First);
        assert_eq!(way(true, true), Way::Second);
    }
}
