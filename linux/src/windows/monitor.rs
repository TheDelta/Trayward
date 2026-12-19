//! The settings window's system monitor (switched on and off on the Extensions page): each
//! value: off, or one of its two ways to show next to the limits (memory in percent or GB, the GPU
//! busy or its video memory, the disks busy or their rates), as on Windows.

use super::settings::Settings;
use crate::i18n::t;
use crate::prefs::{Monitor, Prefs};
use adw::prelude::*;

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

/// The page's group (it shows while the monitor is on: its switch is on the Extensions page).
pub fn group(s: &Settings) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(t("System monitor"))
        .description(t("Your PC's load next to the limits (where the top bar or tray shows text) and in the tooltip"))
        .build();
    let toggle = |title: &str, subtitle: &str, get: fn(&Prefs) -> bool, set: fn(&mut Monitor, bool)| {
        group.add(&s.switch(title, subtitle, get, move |p, v| set(&mut p.monitor, v)));
    };
    toggle("CPU", t("Processor use"), |p| p.monitor.cpu, |m, v| m.cpu = v);

    let ways =
        |title: &str, subtitle: &str, names: [&'static str; 2], get: fn(&Prefs) -> Way, set: fn(&mut Monitor, Way)| {
            let name = move |w: Way| match w {
                Way::Off => t("Off").to_string(),
                Way::First => t(names[0]).to_string(),
                Way::Second => t(names[1]).to_string(),
            };
            group.add(&s.choice(title, subtitle, &WAYS, get, name, move |p, w| set(&mut p.monitor, w)));
        };
    ways(
        t("Memory (RAM)"),
        t("In use, in percent or GB"),
        ["%", "GB"],
        |p| way(p.monitor.ram, p.monitor.ram_gb),
        |m, w| (m.ram, m.ram_gb) = (w != Way::Off, w == Way::Second),
    );
    ways(
        "GPU",
        t("Busiest engine (%) or video memory (GB)"),
        ["%", "GB"],
        |p| way(p.monitor.gpu, p.monitor.gpu_memory),
        |m, w| (m.gpu, m.gpu_memory) = (w != Way::Off, w == Way::Second),
    );
    toggle(t("Network"), t("Sent ↑ and received ↓ per second"), |p| p.monitor.net, |m, v| m.net = v);
    ways(
        t("Disk"),
        t("Busy time (%) or read and write rates"),
        ["%", "Read/write"],
        |p| way(p.monitor.disk, p.monitor.disk_rates),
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
