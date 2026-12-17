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
    ("Quit", "Beenden"),
    ("Sessions that need you: {0}", "Sitzungen, die dich brauchen: {0}"),
    ("Sessions working: {0}", "Arbeitende Sitzungen: {0}"),
    ("{0}: {1} % · resets {2}", "{0}: {1} % · Reset {2}"),
    ("{0}: {1} %", "{0}: {1} %"),
    ("Working", "Arbeitet"),
    ("Needs you", "Braucht dich"),
    ("Done", "Fertig"),
    ("Idle", "Inaktiv"),
    // From app.rs:
    ("{0} needs you", "{0} braucht dich"),
    ("{0} is done", "{0} ist fertig"),
    ("Back to work, Claude is ready.", "Weiter geht's, Claude ist bereit."),
];
