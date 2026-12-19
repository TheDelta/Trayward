//! Where the repository's docs are on GitHub: a file's heading as a link, its anchor as GitHub
//! makes it. Both apps' "?" lead there (the settings' help on Windows, the GTK settings' pages
//! on Linux).

use crate::update::REPO_URL;

/// Where heading `heading` of the repository's file `file` (`docs/settings.md`) is.
pub fn url(file: &str, heading: &str) -> String {
    format!("{REPO_URL}/blob/main/{file}#{}", anchor(heading))
}

/// A heading's anchor as GitHub makes it: lower case, spaces as hyphens,
/// letters, digits, hyphens and underscores kept, everything else dropped.
pub fn anchor(heading: &str) -> String {
    heading
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_a_heading_as_github_anchors_it() {
        assert_eq!(anchor("Memory (RAM)"), "memory-ram");
        assert_eq!(anchor("GitLab and GitHub page"), "gitlab-and-github-page");
        assert_eq!(
            url("docs/linux.md", "Settings and statistics"),
            "https://github.com/TheDelta/Trayward/blob/main/docs/linux.md#settings-and-statistics"
        );
    }
}
