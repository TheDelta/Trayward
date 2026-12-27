//! The update check: once a day (Settings → About), the newest release of
//! Trayward on GitHub. It only reads; installing one is `self_update`'s.

use crate::i18n::{f, t};
use crate::status::{Status, Tone};
use crate::timefmt;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The project on GitHub. The same as `repository` in the app's `Cargo.toml` (a
/// test of the app checks it): this crate's own `Cargo.toml` has neither that nor
/// the app's version, so neither is read from it.
pub const REPO_URL: &str = "https://github.com/TheDelta/Trayward";

/// How often GitHub is asked.
const EVERY_SECS: i64 = 24 * 3600;

/// Whether GitHub is to be asked again at `now`: a day after it was `checked`.
pub fn due(checked: Option<i64>, now: i64) -> bool {
    timefmt::due(checked, EVERY_SECS, now)
}

/// The licenses of the crates a version is built from: a file of its release
/// (`scripts/licenses.py` makes it, the Release workflow attaches it).
pub fn licenses_url(version: &str) -> String {
    format!("{REPO_URL}/releases/download/v{version}/THIRD-PARTY-LICENSES.txt")
}

/// A release newer than this one. Kept in the state file, so it still shows after a
/// restart (until the next check, or until this version is that one).
/// A missing field reads as empty, which `still_newer` turns down.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Release {
    pub version: String,
    /// Its page on GitHub: what's new and the download.
    pub url: String,
}

impl Release {
    /// The notification's headline.
    pub fn headline(&self) -> String {
        f("Trayward {0} is out", &[&self.version])
    }

    /// The flyout's line, which opens its page.
    pub fn flyout_line(&self) -> String {
        f("Trayward {0} is out: what's new", &[&self.version])
    }

    /// The menu's line, which opens its page.
    pub fn menu_line(&self) -> String {
        f("Version {0} is out: download", &[&self.version])
    }

    /// The menu's line where Trayward can install it itself.
    pub fn update_line(&self) -> String {
        f("Update to version {0}", &[&self.version])
    }

    /// A short line under Trayward's name (the tooltip, the settings).
    pub fn line(&self) -> String {
        f("Version {0} is out", &[&self.version])
    }
}

/// The notification's second line: what a click on it does.
pub fn detail() -> &'static str {
    t("Click for what's new and the download")
}

/// The flyout's and the menu's word for [`Release`]s passed over: the version isn't pointed at
/// again, a newer one is.
pub fn skip() -> &'static str {
    t("Skip this version")
}

/// The release to point at: the one `shown`, unless the user `skipped` it.
pub fn to_tell<'a>(shown: Option<&'a Release>, skipped: Option<&str>) -> Option<&'a Release> {
    shown.filter(|u| skipped != Some(u.version.as_str()))
}

/// How the update check stands, for the settings: under way, the release `shown`, why the last
/// one failed (`error`), or when it was last `checked`.
pub fn status(checking: bool, shown: Option<&Release>, error: Option<&str>, checked: Option<i64>) -> Status {
    if checking {
        return Status::new(Tone::Busy, t("Checking…"));
    }
    // Worth knowing, nothing wrong: blue.
    if let Some(u) = shown {
        return Status::new(Tone::Info, u.line());
    }
    if crate::demo::active() {
        return Status::new(Tone::Plain, t("The demo doesn't check"));
    }
    if let Some(e) = error {
        return Status::new(Tone::Warn, f("Couldn't check: {0}", &[&e]));
    }
    match checked {
        Some(at) => Status::new(Tone::Good, f("Up to date · checked {0}", &[&timefmt::local_time(at, true)])),
        None => Status::new(Tone::Plain, t("Not checked yet")),
    }
}

/// `1.2.3` or `v1.2.3`; pre-releases (`1.2.3-rc.1`) don't count.
pub fn version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim();
    let s = s.strip_prefix('v').unwrap_or(s);
    let mut parts = s.split('.');
    let mut next = || parts.next()?.parse::<u64>().ok();
    let v = (next()?, next()?, next()?);
    parts.next().is_none().then_some(v)
}

/// Whether `url` is a page of this project on GitHub. GitHub's names don't care about
/// case, and GitHub writes the repository's the way it's named at the time (a rename
/// can change only the case): a page counts by its address whatever the case.
fn project_page(url: &str) -> bool {
    let project = format!("{REPO_URL}/").to_ascii_lowercase();
    url.get(..project.len()).is_some_and(|start| start.eq_ignore_ascii_case(&project))
}

/// Whether a release found earlier (and kept in the state file) is still worth telling
/// about: newer than `current`, the app's version, and still a page of this project.
pub fn still_newer(r: &Release, current: &str) -> bool {
    // A pre-release (`0.5.0-rc.1`) is older than the version it's for.
    let (now, before) = current.split_once('-').map_or((current, false), |(now, _)| (now, true));
    project_page(&r.url)
        && matches!((version(&r.version), version(now)), (Some(new), Some(now)) if new > now || (before && new == now))
}

/// The release in GitHub's answer for the latest release, if it's newer than
/// `current`. Drafts, pre-releases and links elsewhere are ignored.
pub fn newer(body: &str, current: &str) -> Option<Release> {
    let v: Value = serde_json::from_str(body).ok()?;
    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
        return None;
    }
    let tag = v["tag_name"].as_str()?;
    let url = v["html_url"].as_str()?;
    Some(Release { version: tag.trim_start_matches('v').to_string(), url: url.to_string() })
        .filter(|r| still_newer(r, current))
}

/// Asks GitHub for a release newer than `current`, the app's version (blocking:
/// call it on a background thread). `Ok(None)`: this is the newest, or nothing
/// has been released yet.
pub fn check(current: &str) -> Result<Option<Release>, String> {
    let repo = REPO_URL.strip_prefix("https://github.com/").ok_or("not a GitHub project")?;
    let r = crate::os::http::get(
        "api.github.com",
        &format!("/repos/{repo}/releases/latest"),
        &[("Accept", "application/vnd.github+json"), ("X-GitHub-Api-Version", "2022-11-28")],
    )?;
    match r.status {
        200 => Ok(newer(&String::from_utf8_lossy(&r.body), current)),
        // Nothing released yet; or the project moved (a redirect, which isn't
        // followed): nothing to tell rather than an error every day.
        404 | 301 | 302 | 307 | 308 => Ok(None),
        s => Err(f("GitHub answered {0}", &[&s])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_versions() {
        assert_eq!(version("v0.1.0"), Some((0, 1, 0)));
        assert_eq!(version("12.3.45"), Some((12, 3, 45)));
        for bad in ["0.1", "1.2.3-rc.1", "v1.2.3.4", "latest", ""] {
            assert_eq!(version(bad), None, "{bad}");
        }
        assert!(version("0.10.0") > version("0.9.9"));
    }

    #[test]
    fn says_how_it_stands_and_leaves_a_skipped_one_out() {
        crate::i18n::set(crate::i18n::Choice::English);
        let r = Release { version: "0.5.0".into(), url: format!("{REPO_URL}/releases/tag/v0.5.0") };
        assert_eq!(to_tell(Some(&r), None), Some(&r));
        assert_eq!(to_tell(Some(&r), Some("0.4.9")), Some(&r));
        assert_eq!(to_tell(Some(&r), Some("0.5.0")), None);
        let tone = |s: Status| s.tone;
        assert_eq!(tone(status(true, Some(&r), None, None)), Tone::Busy);
        assert_eq!(status(false, Some(&r), Some("no network"), None), Status::new(Tone::Info, "Version 0.5.0 is out"));
        assert_eq!(status(false, None, Some("no network"), Some(1)).text, "Couldn't check: no network");
        assert_eq!(tone(status(false, None, None, Some(1_794_490_000))), Tone::Good);
        assert_eq!(tone(status(false, None, None, None)), Tone::Plain);
        assert!(due(None, 1_794_490_000) && !due(Some(1_794_490_000), 1_794_490_000 + 3600));
        assert!(due(Some(1_794_490_000), 1_794_490_000 + EVERY_SECS));
        assert_eq!(r.headline(), "Trayward 0.5.0 is out");
        assert_eq!(r.update_line(), "Update to version 0.5.0");
        assert!(r.flyout_line().starts_with(&r.headline()) && r.menu_line().starts_with(&r.line()));
        assert!(!detail().is_empty() && !skip().is_empty());
    }

    #[test]
    fn links_a_versions_licenses() {
        assert_eq!(
            licenses_url("1.2.3"),
            "https://github.com/TheDelta/Trayward/releases/download/v1.2.3/THIRD-PARTY-LICENSES.txt"
        );
    }

    #[test]
    fn finds_a_newer_release() {
        let body = |tag: &str, extra: &str| {
            format!(r#"{{"tag_name":"{tag}","html_url":"{REPO_URL}/releases/tag/{tag}","draft":false{extra}}}"#)
        };
        let r = newer(&body("v0.2.0", ""), "0.1.0").unwrap();
        assert_eq!(r, Release { version: "0.2.0".into(), url: format!("{REPO_URL}/releases/tag/v0.2.0") });
        assert!(newer(&body("v0.1.0", ""), "0.1.0").is_none());
        assert!(newer(&body("v0.0.9", ""), "0.1.0").is_none());
        assert!(newer(&body("v0.2.0", r#","prerelease":true"#), "0.1.0").is_none());
        assert!(newer("not json", "0.1.0").is_none());
        // A link to somewhere else isn't opened.
        let elsewhere = r#"{"tag_name":"v9.0.0","html_url":"https://example.com/x"}"#;
        assert!(newer(elsewhere, "0.1.0").is_none());
        // Nor one to another repository whose name only starts the same.
        let other =
            r#"{"tag_name":"v9.0.0","html_url":"https://github.com/TheDelta/Trayward-fork/releases/tag/v9.0.0"}"#;
        assert!(newer(other, "0.1.0").is_none());
    }

    /// A release kept from an earlier check: told about only while it's newer than the
    /// running version and still this project's page.
    #[test]
    fn keeps_a_found_release_only_while_newer() {
        let r = |v: &str, url: &str| Release { version: v.into(), url: url.into() };
        let page = format!("{REPO_URL}/releases/tag/v0.3.0");
        assert!(still_newer(&r("0.3.0", &page), "0.2.0"));
        // A release candidate hears of its release and later ones, not of the one before.
        assert!(still_newer(&r("0.3.0", &page), "0.3.0-rc.1") && still_newer(&r("0.3.1", &page), "0.3.0-rc.1"));
        assert!(!still_newer(&r("0.2.9", &page), "0.3.0-rc.1") && !still_newer(&r("0.3.0", &page), "0.3.0"));
        assert!(still_newer(&r("0.3.0", &page.to_ascii_lowercase()), "0.2.0"));
        // Updated meanwhile: this version is that one, or newer.
        assert!(!still_newer(&r("0.3.0", &page), "0.3.0"));
        assert!(!still_newer(&r("0.3.0", &page), "0.4.1"));
        // A damaged or edited state file: nothing to tell, no link elsewhere opened.
        assert!(!still_newer(&r("latest", &page), "0.2.0"));
        assert!(!still_newer(&r("0.3.0", "https://example.com/x"), "0.2.0"));
        assert!(!still_newer(&r("0.3.0", "https://github.com/TheDelta/Trayward-fork/releases"), "0.2.0"));
    }

    /// GitHub writes the address in the case the repository is named in at the time, and
    /// the comparison once cared about case: 0.1.0 and 0.2.0 (`TheDelta/trayward`) took
    /// 0.2.0's `TheDelta/Trayward` for a link elsewhere and said "up to date".
    #[test]
    fn finds_a_release_whatever_the_case_of_the_address() {
        for repo in ["TheDelta/Trayward", "TheDelta/trayward", "TheDelta/TRAYWARD"] {
            let url = format!("https://github.com/{repo}/releases/tag/v0.3.0");
            let body = format!(r#"{{"tag_name":"v0.3.0","html_url":"{url}","draft":false,"prerelease":false}}"#);
            let r = newer(&body, "0.2.0").unwrap_or_else(|| panic!("{repo}: not found"));
            assert_eq!((r.version.as_str(), r.url.as_str()), ("0.3.0", url.as_str()));
        }
    }
}
