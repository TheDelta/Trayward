//! How a system writes and compares paths: Windows ignores case and takes `\` (and `/`) as
//! its separator; Linux and the others don't ignore case, with `/` alone (a `\` is part of a
//! name there). One place for these
//! rules, so code that compares folders (VS Code's windows, `vscode.rs`) doesn't branch on
//! the system itself, and tests can check both rule sets anywhere.

/// A system's rules for paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathRules {
    windows: bool,
}

impl PathRules {
    /// Windows': `\`, case ignored.
    pub const WINDOWS: PathRules = PathRules { windows: true };
    /// Linux's and the other systems': `/`, case kept.
    pub const UNIX: PathRules = PathRules { windows: false };
    /// This system's.
    pub const HERE: PathRules = PathRules { windows: cfg!(windows) };

    pub fn separator(self) -> char {
        if self.windows { '\\' } else { '/' }
    }

    /// A path as it's compared: the system's separator, none at the end (but the root's), and
    /// in lower case where the system ignores case.
    pub fn normalize(self, path: &str) -> String {
        if self.windows {
            path.replace('/', "\\").trim_end_matches('\\').to_lowercase()
        } else {
            let trimmed = path.trim_end_matches('/');
            if trimmed.is_empty() && path.starts_with('/') { "/".to_string() } else { trimmed.to_string() }
        }
    }

    /// Whether `dir` is `folder` or inside it.
    pub fn contains(self, folder: &str, dir: &str) -> bool {
        let (f, d) = (self.normalize(folder), self.normalize(dir));
        // The root (`/`) ends in its separator already.
        let inside = |rest: &str| f.ends_with(self.separator()) || rest.starts_with(self.separator());
        !f.is_empty() && (d == f || d.strip_prefix(f.as_str()).is_some_and(inside))
    }

    /// Whether two paths are the same folder or file.
    pub fn same(self, a: &str, b: &str) -> bool {
        self.normalize(a) == self.normalize(b)
    }

    /// A local `file:///` URI's path, decoded, as the system writes it: `c:/dev/app` is
    /// `c:\dev\app` on Windows, `home/u/app` is `/home/u/app` elsewhere.
    pub fn from_file_uri(self, decoded: &str) -> String {
        if self.windows { decoded.replace('/', "\\") } else { format!("/{decoded}") }
    }

    /// The folder a pasted `file://` address names, by its host and its decoded path (with the `/`
    /// in front): this PC's (no host, or `localhost`), or another PC's share, which only Windows has
    /// a path for (none elsewhere).
    pub fn from_file_address(self, host: &str, path: &str) -> Option<String> {
        let here = host.is_empty() || host.eq_ignore_ascii_case("localhost");
        match (here, self.windows) {
            // `file:///C:/work/box`: the drive's path, without the slash in front of it.
            (true, true) => {
                let drive = path.strip_prefix('/').filter(|d| d.as_bytes().get(1) == Some(&b':'));
                Some(drive.unwrap_or(path).to_string())
            }
            (true, false) => Some(path.to_string()),
            // `file://nas/share/box`: the share, as Windows names it.
            (false, true) => Some(format!(r"\\{host}{}", path.replace('/', r"\"))),
            (false, false) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_ignores_case_and_takes_either_separator() {
        let w = PathRules::WINDOWS;
        assert!(w.contains("C:/Dev/App", "c:\\dev\\app\\src"));
        assert!(w.contains("c:\\dev\\app\\", "C:/DEV/APP"));
        assert!(!w.contains("c:\\dev\\app", "c:\\dev\\application"));
        assert!(w.same("C:\\Dev\\App\\", "c:/dev/app"));
        assert_eq!(w.from_file_uri("c:/dev/my app"), r"c:\dev\my app");
    }

    #[test]
    fn unix_keeps_case() {
        let u = PathRules::UNIX;
        assert!(!u.contains("/home/u/App", "/home/u/app"));
        assert!(u.contains("/home/u/app/", "/home/u/app/src"));
        assert!(!u.contains("/home/u/app", "/home/u/application"));
        assert!(!u.contains("", "/home"));
        assert!(!u.same("/home/u/App", "/home/u/app"));
        // A `\` is part of a name, not a separator; the root holds everything.
        assert!(!u.same(r"/a\b", "/a/b"));
        assert!(!u.contains("/a", r"/a\b"));
        assert!(u.contains("/", "/home/u/app") && u.contains("/", "/") && u.same("/", "//"));
        assert_eq!(u.from_file_uri("home/u/my app"), "/home/u/my app");
        assert_eq!(PathRules::HERE, if cfg!(windows) { PathRules::WINDOWS } else { PathRules::UNIX });
    }
}
