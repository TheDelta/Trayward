//! The Linux app's German: every text it shows, by its English (the code holds the
//! English). Grouped by the file the texts are from; the core's are in the core.

use trayward_core::i18n::Table;

/// German, by the English the code holds.
#[rustfmt::skip]
pub const DE: Table = &[
    // From view.rs:
    ("No data yet", "Noch keine Daten"),
    ("No sessions right now", "Gerade keine Sitzungen"),
    ("Refresh now", "Jetzt aktualisieren"),
    ("Notifications", "Benachrichtigungen"),
    ("Start at login", "Beim Anmelden starten"),
    ("Claude Code hooks", "Claude-Code-Hooks"),
    ("Quit", "Beenden"),
    ("Sessions that need you: {0}", "Sitzungen, die dich brauchen: {0}"),
    ("Sessions working: {0}", "Arbeitende Sitzungen: {0}"),
    ("{0}: {1} % · resets {2}", "{0}: {1} % · Reset {2}"),
    ("{0}: {1} %", "{0}: {1} %"),
    // From app.rs:
    ("Back to work, Claude is ready.", "Weiter geht's, Claude ist bereit."),
    ("No D-Bus session: {0}", "Keine D-Bus-Sitzung: {0}"),
    ("Trayward is running already.", "Trayward läuft schon."),
    ("No tray found yet. The icon shows once there is one; on GNOME, turn on the AppIndicator extension.",
     "Noch kein Tray gefunden. Das Symbol erscheint, sobald es eins gibt; unter GNOME die AppIndicator-Erweiterung einschalten."),
    ("Start at login couldn't be changed", "„Beim Anmelden starten“ ließ sich nicht ändern"),
    ("Couldn't change the Claude Code hooks", "Die Claude-Code-Hooks ließen sich nicht ändern"),
    ("Claude Code hooks aren't available: {0}", "Claude-Code-Hooks gehen hier nicht: {0}"),
];
