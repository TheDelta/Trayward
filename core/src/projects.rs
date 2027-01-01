//! Which sessions the statistics count as one project: those of the same folder, and of the folders
//! the user combined with it (a project that was renamed or moved, or one that lives in parts of
//! another). Kept in a file of its own in Trayward's data folder, which both apps' statistics
//! windows read and write; nothing of the agents' is changed.

use crate::os::PathRules;
use crate::stats::ProjectInfo;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

/// The project of sessions whose folder isn't known.
pub const UNKNOWN: &str = "?";

/// Folders counted as one project.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Group {
    /// The folder the project is named after.
    main: String,
    others: Vec<String>,
}

/// The projects the user combined.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Groups {
    groups: Vec<Group>,
}

/// What the user changes.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// Counts `others` (and what was combined with them) as part of `main`.
    Combine { main: String, others: Vec<String> },
    /// Makes a folder a project of its own again.
    Unlink(String),
}

/// A folder as it's compared. They come from this PC and from WSL, so the path itself says by
/// whose rules; WSL's `/mnt/c/dev` is `C:\dev`, and its own files go by their distribution
/// (`\\wsl$\Ubuntu\home`), as another may have the same path.
pub fn key(path: &str) -> String {
    if let Some((distro, inside)) = in_wsl(path) {
        return drive(&inside)
            .unwrap_or_else(|| format!("//wsl/{}{}", distro.to_lowercase(), PathRules::UNIX.normalize(&inside)));
    }
    if !path.starts_with('/') {
        return PathRules::WINDOWS.normalize(path);
    }
    drive(path).unwrap_or_else(|| PathRules::UNIX.normalize(path))
}

/// The folder of Windows that WSL's `path` names (`/mnt/c/dev`), as it's compared.
fn drive(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/mnt/").filter(|_| cfg!(windows))?;
    let (letter, rest) = rest.split_once('/').unwrap_or((rest, ""));
    let one = letter.len() == 1 && letter.chars().all(|c| c.is_ascii_alphabetic());
    one.then(|| PathRules::WINDOWS.normalize(&format!("{letter}:/{rest}")))
}

/// Whether the Linux path `path` is in a distribution's own files, not on a drive of Windows.
pub fn only_in_wsl(path: &str) -> bool {
    path.starts_with('/') && drive(path).is_none()
}

/// The distribution and the Linux path a share of WSL's files names (`\\wsl$\Ubuntu\home\me`,
/// `\\wsl.localhost\…`).
fn in_wsl(path: &str) -> Option<(String, String)> {
    let path = path.replace('\\', "/");
    let (host, rest) = path.strip_prefix("//")?.split_once('/')?;
    if !["wsl$", "wsl.localhost"].iter().any(|share| host.eq_ignore_ascii_case(share)) {
        return None;
    }
    let (distro, inside) = rest.split_once('/').unwrap_or((rest, ""));
    Some((distro.to_string(), format!("/{inside}")))
}

/// Whether two paths are the same project's folder.
pub fn same(a: &str, b: &str) -> bool {
    key(a) == key(b)
}

impl Groups {
    fn group(&self, path: &str) -> Option<&Group> {
        let path = key(path);
        self.groups.iter().find(|g| key(&g.main) == path || g.others.iter().any(|o| key(o) == path))
    }

    /// The folder whose project `path` belongs to: itself, unless it was combined with another.
    pub fn main_of<'a>(&'a self, path: &'a str) -> &'a str {
        self.group(path).map_or(path, |g| g.main.as_str())
    }

    /// The folders combined with the project `path` belongs to, without the one it's named after.
    pub fn others(&self, path: &str) -> &[String] {
        self.group(path).map_or(&[], |g| g.others.as_slice())
    }

    pub fn apply(&mut self, change: &Change) {
        match change {
            Change::Combine { main, others } => {
                let main = self.main_of(main).to_string();
                let mut all = self.others(&main).to_vec();
                for path in others {
                    let (from, with) = (self.main_of(path).to_string(), self.others(path).to_vec());
                    for path in std::iter::once(from).chain(with) {
                        if path != UNKNOWN && !same(&path, &main) && !all.iter().any(|a| same(a, &path)) {
                            all.push(path);
                        }
                    }
                }
                let taken = |path: &str| same(path, &main) || all.iter().any(|a| same(a, path));
                self.groups.retain(|g| !taken(&g.main));
                if main != UNKNOWN && !all.is_empty() {
                    self.groups.push(Group { main, others: all });
                }
            }
            Change::Unlink(path) => {
                for g in &mut self.groups {
                    g.others.retain(|o| !same(o, path));
                }
                self.groups.retain(|g| !g.others.is_empty());
            }
        }
    }
}

/// The projects that can be combined with `main`: every other one, those in its folder first (they
/// are its parts, most likely), each kind in the order of `list`.
pub fn candidates<'a>(list: &'a [ProjectInfo], main: &str) -> Vec<&'a ProjectInfo> {
    let mut rows: Vec<&ProjectInfo> =
        list.iter().filter(|p| p.path != UNKNOWN && !p.parts.iter().any(|part| same(&part.path, main))).collect();
    rows.sort_by_key(|p| !inside(main, &p.path));
    rows
}

/// Whether `dir` is in the folder `main`.
pub fn inside(main: &str, dir: &str) -> bool {
    let (main, dir) = (key(main), key(dir));
    let rules = if main.starts_with('/') { PathRules::UNIX } else { PathRules::WINDOWS };
    main != dir && rules.contains(&main, &dir)
}

/// The demo's, which it forgets when it ends.
static DEMO: Mutex<Option<Groups>> = Mutex::new(None);

/// How often they changed.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// Another number whenever this program changed them: what was counted before is out of date.
pub fn changes() -> u64 {
    CHANGES.load(Ordering::Relaxed)
}

fn path() -> Option<PathBuf> {
    Some(crate::store::dir()?.join("projects.json"))
}

/// The projects the user combined; none when the file can't be read.
pub fn load() -> Groups {
    if crate::demo::active() {
        return DEMO.lock().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or_default();
    }
    let Some(bytes) = path().and_then(|p| std::fs::read(p).ok()) else { return Groups::default() };
    serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        crate::log::error("projects", "projects.json couldn't be read: no projects are combined");
        Groups::default()
    })
}

/// Makes `change` and saves it. Reads and writes a file: not on the UI thread.
pub fn change(change: &Change) -> std::io::Result<()> {
    // One at a time: each starts from what the one before it saved.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    if crate::demo::active() {
        DEMO.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_default().apply(change);
        CHANGES.fetch_add(1, Ordering::Relaxed);
        return Ok(());
    }
    let path = path().ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    let mut groups = match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(groups) => groups,
            // Damaged: kept aside, not overwritten.
            Err(_) => {
                std::fs::rename(&path, path.with_extension("bad.json"))?;
                Groups::default()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Groups::default(),
        // There, but not to be read now: writing would lose what's in it.
        Err(e) => return Err(e),
    };
    groups.apply(change);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_vec_pretty(&groups)?;
    crate::os::replace_file(&path, &path.with_extension("tmp"), &text)?;
    CHANGES.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combine(main: &str, others: &[&str]) -> Change {
        Change::Combine { main: main.into(), others: others.iter().map(ToString::to_string).collect() }
    }

    #[test]
    fn compares_folders_by_their_own_systems_rules() {
        assert!(same(r"C:\dev\Shop", "c:/dev/shop/"));
        assert!(!same("/home/me/Shop", "/home/me/shop"));
        assert!(!same(r"C:\dev\shop", r"D:\dev\shop"));
        // The same folder from WSL.
        assert_eq!(same("/mnt/c/dev/shop", r"C:\dev\shop"), cfg!(windows));
        assert!(same("/mnt/data/shop", "/mnt/data/shop/"));
        // WSL's files through its share.
        let shop = r"\\wsl$\Ubuntu\home\me\shop";
        assert!(same(shop, r"\\wsl.localhost\ubuntu\home\me\shop\"));
        assert!(!same(shop, r"\\wsl$\Debian\home\me\shop") && !same(shop, r"\\wsl$\Ubuntu\home\me\Shop"));
        assert!(!same(shop, r"\\nas\Ubuntu\home\me\shop"));
        assert_eq!(same(r"\\wsl$\Ubuntu\mnt\c\dev", r"C:\dev"), cfg!(windows));
        assert!(inside(r"\\wsl$\Ubuntu", shop) && inside(r"\\wsl$\Ubuntu\home\me", shop));
        assert!(!inside(r"\\wsl$\Debian", shop));
        assert!(inside(r"C:\dev\shop", r"c:\dev\shop\api") && !inside(r"C:\dev\shop", r"C:\dev\shop2"));
        assert!(!inside("/home/me/shop", "/home/me/shop"));
    }

    #[test]
    fn combines_and_unlinks() {
        let mut g = Groups::default();
        g.apply(&combine("/shop", &["/shop/api", "/old-shop", "/shop", "/shop/api/", UNKNOWN]));
        assert_eq!(g.others("/shop"), ["/shop/api", "/old-shop"]);
        assert_eq!((g.main_of("/old-shop"), g.main_of("/shop"), g.main_of("/docs")), ("/shop", "/shop", "/docs"));
        // A project that has others brings them along, also named by one of its parts.
        g.apply(&combine("/all", &["/docs"]));
        g.apply(&combine("/all", &["/shop/api"]));
        assert_eq!(g.others("/all"), ["/docs", "/shop", "/shop/api", "/old-shop"]);
        assert_eq!(g.groups.len(), 1);
        // To one that's part of another: to that one.
        g.apply(&combine("/docs", &["/new"]));
        assert_eq!(g.main_of("/new"), "/all");
        g.apply(&Change::Unlink("/shop".into()));
        assert_eq!((g.main_of("/shop"), g.main_of("/shop/api")), ("/shop", "/all"));
        for path in ["/docs", "/shop/api", "/old-shop", "/new"] {
            g.apply(&Change::Unlink(path.into()));
        }
        assert_eq!(g, Groups::default());
        g.apply(&combine("/shop", &[]));
        assert_eq!(g, Groups::default());
    }

    #[test]
    fn offers_the_projects_inside_first() {
        let p = |path: &str| ProjectInfo {
            path: path.into(),
            parts: vec![crate::stats::ProjectPart { path: path.into(), ..Default::default() }],
            ..ProjectInfo::default()
        };
        let list = [p("/docs"), p("/shop"), p(UNKNOWN), p("/shop/api"), p("/web")];
        let found: Vec<&str> = candidates(&list, "/shop").iter().map(|p| p.path.as_str()).collect();
        assert_eq!(found, ["/shop/api", "/docs", "/web"]);
    }

    /// Changes made at the same time are all kept.
    #[test]
    fn changes_at_once_are_all_saved() {
        let dir = std::env::temp_dir().join(format!("trayward-projects-at-once-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::thread::scope(|s| {
            for i in 0..8 {
                let dir = &dir;
                s.spawn(move || {
                    crate::store::use_dir(dir);
                    change(&combine("/shop", &[&format!("/part{i}")])).unwrap();
                });
            }
        });
        crate::store::use_dir(&dir);
        assert_eq!(load().others("/shop").len(), 8);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keeps_them_in_a_file() {
        let dir = std::env::temp_dir().join(format!("trayward-projects-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::store::use_dir(&dir);
        assert_eq!(load(), Groups::default());
        let before = changes();
        change(&combine("/shop", &["/old"])).unwrap();
        assert!(changes() > before);
        assert_eq!(load().main_of("/old"), "/shop");
        // A damaged file is kept aside.
        std::fs::write(dir.join("projects.json"), "{").unwrap();
        assert_eq!(load(), Groups::default());
        change(&combine("/docs", &["/old-docs"])).unwrap();
        assert_eq!(load().main_of("/old-docs"), "/docs");
        assert_eq!(std::fs::read(dir.join("projects.bad.json")).unwrap(), b"{");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
