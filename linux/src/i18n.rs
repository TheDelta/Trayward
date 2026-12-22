//! Translations of the Linux app's text: its German, all in `i18n/de.rs`, on top of the
//! core's (`trayward_core::i18n`, which also holds the language).
//!
//! - [`t`] for fixed text: `t("Refresh now")`.
//! - [`f`] for text with values: `f("{0} needs you", &[&name])`.

mod de;

use trayward_core::i18n::{self as core, German, Table};

/// The app's German.
const TABLES: &[Table] = &[de::DE];

static GERMAN: German = German::new(TABLES);

/// `s` in the current language.
pub fn t(s: &'static str) -> &'static str {
    core::t_in(&GERMAN, s)
}

/// `s` in the current language, for text that isn't a literal here (a name the core gives in
/// English: a kind of push, a priority).
pub fn tr(s: &str) -> String {
    core::tr_in(&GERMAN, s)
}

/// `template` in the current language, with `{0}`, `{1}`, … replaced by `args`.
pub fn f(template: &'static str, args: &[&dyn std::fmt::Display]) -> String {
    core::fill(t(template), args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trayward_core::i18n::testing::*;

    #[test]
    fn translations_keep_their_placeholders() {
        check_placeholders(TABLES);
    }

    #[test]
    fn each_text_is_translated_once() {
        check_translated_once(&[TABLES, core::TABLES].concat());
    }

    #[test]
    fn every_text_in_the_code_has_a_translation() {
        check_code_translated(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &GERMAN);
    }

    #[test]
    fn no_translation_is_left_over() {
        check_no_unused_texts(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), de::DE);
    }
}
