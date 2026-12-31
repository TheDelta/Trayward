//! Updating itself: what a release has to show before it's installed, and which copies of
//! Trayward may do it at all. The files are swapped by the app (Windows' `updater.rs`).
//!
//! A release has `trayward-update.txt` (its version, the exe's SHA-256 sum and size) and that
//! text's signature. The exe is taken only when one of the keys built in here signed the text
//! and the text names this version and this exe (docs/maintenance.md, "Signed updates").

use crate::i18n::{f, t};
use crate::os;
use crate::update::{REPO_URL, version as numbers};
use crate::web::{cert, pairing};
use std::path::{Path, PathBuf};

/// The public keys whose signature counts (PEM): the ones in `assets/update-keys/`, the one in use
/// and the spare. While there's none, Trayward offers no updating.
pub static KEYS: &[&str] =
    &[include_str!("../../assets/update-keys/current.pem"), include_str!("../../assets/update-keys/spare.pem")];

/// The first line of a text this version understands. A release that needs another way of
/// updating changes it: older versions then leave it to the user.
const FORMAT: &str = "trayward-update 1";
/// The file it takes from a release.
pub const EXE: &str = "trayward.exe";
const MANIFEST: &str = "trayward-update.txt";
/// The most it reads of the text and the signature, and of the exe (about 4 MB today).
const MAX_TEXT: usize = 64 << 10;
const MAX_EXE: usize = 64 << 20;
/// How often a download may be sent on: GitHub does it once.
const MAX_HOPS: usize = 3;

/// Whether this build has keys, so whether it can update itself at all.
pub fn ready() -> bool {
    !KEYS.is_empty()
}

/// How this copy of Trayward gets its updates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The plain exe in a folder of the user's: it may replace itself.
    Own,
    /// A package manager put it there (its name) and would lose track of it.
    Manager(&'static str),
    /// Built here with cargo: an update would replace the build.
    Build,
    /// Its folder can't be written to.
    Locked,
}

impl Place {
    /// How the exe at `path` (with links followed) was installed, by its folders' names;
    /// `writable`: files can be made in its folder.
    pub fn of(path: &str, writable: bool) -> Place {
        let path = path.replace('\\', "/").to_lowercase();
        let folders: Vec<&str> = path.split('/').collect();
        let within = |names: &[&str]| folders.windows(names.len()).any(|w| w == names);
        if within(&["winget", "packages"]) || within(&["winget", "links"]) {
            Place::Manager("winget")
        } else if within(&["scoop", "apps"]) {
            Place::Manager("Scoop")
        } else if within(&["chocolatey"]) {
            Place::Manager("Chocolatey")
        } else if within(&["windowsapps"]) {
            Place::Manager("Microsoft Store")
        } else if within(&["target", "release"]) || within(&["target", "debug"]) {
            Place::Build
        } else if writable {
            Place::Own
        } else {
            Place::Locked
        }
    }
}

/// What the settings add about updating when it can't be done from here.
pub fn why_not(place: Place) -> Option<String> {
    match place {
        Place::Own => None,
        Place::Manager(name) => Some(f("{0} updates it", &[&name])),
        Place::Build => Some(t("Built on this PC: it isn't replaced").into()),
        Place::Locked => Some(t("Its folder can't be written to").into()),
    }
}

/// The exe a signed text names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    /// Its SHA-256 sum, as lowercase hex digits.
    pub sha256: String,
    pub size: usize,
}

impl Named {
    /// Whether `exe` is the file it names.
    pub fn is(&self, exe: &[u8]) -> bool {
        exe.len() == self.size && os::sha256(exe).is_ok_and(|sum| os::hex(&sum) == self.sha256)
    }
}

/// The P-256 public key (an uncompressed point) in a PEM text, as openssl writes it.
pub fn public_key(pem: &str) -> Option<[u8; 65]> {
    /// What comes before the point: an EC public key on the curve prime256v1.
    const HEAD: [u8; 26] = [
        0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48,
        0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
    ];
    let (_, rest) = pem.split_once("-----BEGIN PUBLIC KEY-----")?;
    let (body, _) = rest.split_once("-----END PUBLIC KEY-----")?;
    let body: String = body.split_whitespace().collect::<String>().replace('+', "-").replace('/', "_");
    let der = pairing::from_base64url(body.trim_end_matches('='))?;
    der.strip_prefix(HEAD.as_slice()).filter(|point| point.first() == Some(&4))?.try_into().ok()
}

/// An ECDSA signature as openssl writes it (DER), as `r` and `s`, 32 bytes each.
pub fn raw_signature(der: &[u8]) -> Option<[u8; 64]> {
    let (inside, after) = cert::expect(der, 0x30)?;
    let (r, rest) = cert::expect(inside, 0x02)?;
    let (s, end) = cert::expect(rest, 0x02)?;
    if !after.is_empty() || !end.is_empty() {
        return None;
    }
    let mut out = [0u8; 64];
    for (half, number) in out.chunks_exact_mut(32).zip([r, s]) {
        // A leading zero only says that the number isn't negative.
        let digits = number.strip_prefix(&[0]).unwrap_or(number);
        let at = 32usize.checked_sub(digits.len())?;
        half.get_mut(at..)?.copy_from_slice(digits);
    }
    Some(out)
}

/// Whether one of `keys` (PEM) made `signature` (DER) of `text`.
fn signed(text: &[u8], signature: &[u8], keys: &[&str]) -> bool {
    let Some(raw) = raw_signature(signature) else { return false };
    keys.iter().filter_map(|pem| public_key(pem)).any(|key| os::verify(&key, text, &raw) == Ok(true))
}

/// The file `name` as `text` names it, if that's for `version`.
pub fn named(text: &str, version: &str, name: &str) -> Option<Named> {
    let mut lines = text.lines();
    if lines.next()? != FORMAT || lines.next()?.strip_prefix("version ")? != version {
        return None;
    }
    lines.find_map(|line| {
        let mut parts = line.strip_prefix("file ")?.split(' ');
        let (sha256, size, its) = (parts.next()?, parts.next()?, parts.next()?);
        let size = size.parse().ok().filter(|size| (1..=MAX_EXE).contains(size))?;
        (its == name && sha256.len() == 64 && parts.next().is_none())
            .then(|| Named { sha256: sha256.to_string(), size })
    })
}

/// What a download got back, before it's followed to where it's sent on.
pub struct Reply {
    pub status: u32,
    /// The address a redirect names.
    pub location: Option<String>,
    pub body: Vec<u8>,
}

/// The host and path of `url`, if a download may be sent on there: over HTTPS to GitHub or where
/// GitHub keeps its files, and nowhere else.
pub fn next_hop(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_at_checked(rest.find('/')?)?;
    let plain = host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-');
    let github = host == "github.com" || host.ends_with(".githubusercontent.com");
    let clean = path.bytes().all(|b| b.is_ascii_graphic());
    (plain && github && clean).then_some((host, path))
}

/// A file of the release `version`, at most `max` bytes: `get` asks a host for a path.
fn file(
    version: &str,
    name: &str,
    max: usize,
    get: &dyn Fn(&str, &str, usize) -> Result<Reply, String>,
) -> Result<Vec<u8>, String> {
    let mut url = format!("{REPO_URL}/releases/download/v{version}/{name}");
    for _ in 0..=MAX_HOPS {
        let Some((host, path)) = next_hop(&url) else {
            return Err(t("GitHub sent the download somewhere else").into());
        };
        let reply = get(host, path, max)?;
        match (reply.status, reply.location) {
            (200, _) => return Ok(reply.body),
            (301 | 302 | 303 | 307 | 308, Some(to)) => url = to,
            (404, _) => return Err(f("The release has no {0}", &[&name])),
            (status, _) => return Err(f("GitHub answered {0}", &[&status])),
        }
    }
    Err(t("GitHub sent the download somewhere else").into())
}

/// The text of the release `version` and its signature, made with one of `keys` (blocking).
fn signed_text(
    version: &str,
    keys: &[&str],
    get: &dyn Fn(&str, &str, usize) -> Result<Reply, String>,
) -> Result<(String, Vec<u8>), String> {
    // It's part of an address: only a plain version, nothing else that came from outside.
    if numbers(version).is_none() || version.starts_with('v') {
        return Err(t("Not a version Trayward knows").into());
    }
    let text = file(version, MANIFEST, MAX_TEXT, get)?;
    let signature = file(version, &format!("{MANIFEST}.sig"), MAX_TEXT, get)?;
    if !signed(&text, &signature, keys) {
        return Err(t("The release's signature isn't Trayward's: nothing was installed").into());
    }
    let text = String::from_utf8(text).map_err(|_| t("The release's signature isn't for this version").to_string())?;
    Ok((text, signature))
}

/// A file as a release signed it, with the signed text that says so.
pub struct Release {
    pub file: Named,
    text: String,
    signature: Vec<u8>,
}

/// Where the signed text and its signature are kept in the folder `kept`.
fn kept_paths(kept: &Path) -> (PathBuf, PathBuf) {
    (kept.join(MANIFEST), kept.join(format!("{MANIFEST}.sig")))
}

/// The signed text kept in the folder `kept`, if one of `keys` made its signature.
fn kept_text(keys: &[&str], kept: &Path) -> Option<(String, Vec<u8>)> {
    let (path, signature) = kept_paths(kept);
    let (text, signature) = (std::fs::read(path).ok()?, std::fs::read(signature).ok()?);
    let text = signed(&text, &signature, keys).then(|| String::from_utf8(text).ok())??;
    Some((text, signature))
}

/// The file `name` of the release whose signed text was kept last, whichever version that was.
pub fn kept_file(name: &str, keys: &[&str], kept: &Path) -> Option<Named> {
    let (text, _) = kept_text(keys, kept)?;
    let version = text.lines().nth(1)?.strip_prefix("version ")?;
    named(&text, version, name)
}

impl Release {
    /// The file `name` as the release `version` signed it (blocking). The signed text is read from the folder
    /// `kept`, where [`keep`](Self::keep) put it, or downloaded; its signature is checked every time.
    pub fn of(
        version: &str,
        name: &str,
        keys: &[&str],
        kept: &Path,
        get: &dyn Fn(&str, &str, usize) -> Result<Reply, String>,
    ) -> Result<Release, String> {
        if let Some((text, signature)) = kept_text(keys, kept) {
            if let Some(file) = named(&text, version, name) {
                return Ok(Release { file, text, signature });
            }
        }
        let (text, signature) = signed_text(version, keys, get)?;
        let file = named(&text, version, name).ok_or_else(|| f("The release has no {0}", &[&name]))?;
        Ok(Release { file, text, signature })
    }

    /// Keeps the signed text in the folder `kept`: not downloaded again for this version, and what
    /// the next version knows this one's file by.
    pub fn keep(&self, kept: &Path) -> std::io::Result<()> {
        let (path, signature) = kept_paths(kept);
        if std::fs::read(&path).is_ok_and(|text| text == self.text.as_bytes()) && signature.exists() {
            return Ok(());
        }
        os::create_private_dir(kept)?;
        os::replace_file(&path, &path.with_extension("part"), self.text.as_bytes())?;
        os::replace_file(&signature, &signature.with_extension("part"), &self.signature)
    }
}

/// Downloads the file `name` of the release `version` (blocking); it's the one that was signed.
pub fn download_file(
    version: &str,
    name: &str,
    named: &Named,
    get: &dyn Fn(&str, &str, usize) -> Result<Reply, String>,
) -> Result<Vec<u8>, String> {
    let bytes = file(version, name, named.size, get)?;
    if named.is(&bytes) {
        Ok(bytes)
    } else {
        Err(t("The download isn't the file that was signed: nothing was installed").into())
    }
}

/// Downloads the exe of the release `version` and checks it with `keys` (blocking: on a background
/// thread). What comes back is signed, for this version, and whole.
pub fn download(
    version: &str,
    keys: &[&str],
    get: &dyn Fn(&str, &str, usize) -> Result<Reply, String>,
) -> Result<(Named, Vec<u8>), String> {
    let (text, _) = signed_text(version, keys, get)?;
    let named = named(&text, version, EXE);
    let named = named.ok_or_else(|| t("The release's signature isn't for this version").to_string())?;
    let exe = download_file(version, EXE, &named, get)?;
    Ok((named, exe))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made with openssl, as scripts/update_signature.py does; the private keys are thrown away.
    const KEY: &str = include_str!("testdata/update/key.pem");
    const OTHER: &str = include_str!("testdata/update/other.pem");
    const TEXT: &[u8] = include_bytes!("testdata/update/trayward-update.txt");
    const SIGNATURE: &[u8] = include_bytes!("testdata/update/trayward-update.txt.sig");
    const NEW_EXE: &[u8] = b"MZ the new exe";

    fn reply(body: &[u8]) -> Result<Reply, String> {
        Ok(Reply { status: 200, location: None, body: body.to_vec() })
    }

    /// GitHub, as it answers: each file's address sends on to where it's kept.
    fn github(text: &'static [u8], exe: &'static [u8]) -> impl Fn(&str, &str, usize) -> Result<Reply, String> {
        move |host, path, max| {
            if host == "github.com" {
                let name = path.strip_prefix("/TheDelta/Trayward/releases/download/v9.1.0/").unwrap();
                let to = format!("https://release-assets.githubusercontent.com/{name}?sp=r&sig=a%2Bb");
                return Ok(Reply { status: 302, location: Some(to), body: Vec::new() });
            }
            assert_eq!(host, "release-assets.githubusercontent.com");
            match path {
                "/trayward-update.txt?sp=r&sig=a%2Bb" => reply(text),
                "/trayward-update.txt.sig?sp=r&sig=a%2Bb" => reply(SIGNATURE),
                "/trayward.exe?sp=r&sig=a%2Bb" => {
                    assert_eq!(max, NEW_EXE.len());
                    reply(exe)
                }
                other => panic!("{other}"),
            }
        }
    }

    #[test]
    fn takes_the_signed_exe_with_either_key() {
        for keys in [&[KEY][..], &[OTHER, KEY]] {
            let (named, exe) = download("9.1.0", keys, &github(TEXT, NEW_EXE)).unwrap();
            assert_eq!(exe, NEW_EXE);
            assert!(named.is(&exe) && !named.is(b"MZ the old exe"));
        }
    }

    #[test]
    fn takes_nothing_else() {
        crate::i18n::set(crate::i18n::Choice::English);
        let error = |version: &str, keys: &[&str], text, exe| download(version, keys, &github(text, exe)).unwrap_err();
        // Not our key, or none.
        assert!(error("9.1.0", &[OTHER], TEXT, NEW_EXE).contains("isn't Trayward's"));
        assert!(error("9.1.0", &[], TEXT, NEW_EXE).contains("isn't Trayward's"));
        // Another text under the same signature.
        let changed: &[u8] = b"trayward-update 1\nversion 9.1.0\n";
        assert!(error("9.1.0", &[KEY], changed, NEW_EXE).contains("isn't Trayward's"));
        // Another exe, of the same length and not.
        for exe in [&b"MZ the bad exe"[..], b"MZ"] {
            assert!(error("9.1.0", &[KEY], TEXT, exe).contains("isn't the file that was signed"));
        }
        // Not a version to put in an address.
        for version in ["9.1", "../9.1.0", "v9.1.0", "9.1.0/x"] {
            assert!(error(version, &[KEY], TEXT, NEW_EXE).contains("Not a version"), "{version}");
        }
    }

    /// An old release, correctly signed, offered as a newer one.
    #[test]
    fn an_older_release_does_not_pass_for_a_new_one() {
        crate::i18n::set(crate::i18n::Choice::English);
        let old = |_: &str, path: &str, _: usize| match path.rsplit('/').next() {
            Some("trayward-update.txt") => reply(TEXT),
            Some("trayward-update.txt.sig") => reply(SIGNATURE),
            _ => reply(NEW_EXE),
        };
        assert!(download("9.1.0", &[KEY], &old).is_ok());
        assert!(download("9.2.0", &[KEY], &old).unwrap_err().contains("isn't for this version"));
    }

    /// The add-on's file, as the same text names it: downloaded once, then read from the disk and
    /// checked again.
    #[test]
    fn knows_another_file_of_the_release() {
        const BOTH: &str = include_str!("testdata/update/addon/key.pem");
        const NAMES: &[u8] = include_bytes!("testdata/update/addon/trayward-update.txt");
        const SIGNED: &[u8] = include_bytes!("testdata/update/addon/trayward-update.txt.sig");
        crate::i18n::set(crate::i18n::Choice::English);
        let kept = std::env::temp_dir().join(format!("trayward-release-file-{}", std::process::id()));
        let asked = std::cell::Cell::new(0);
        let get = |_: &str, path: &str, _: usize| {
            asked.set(asked.get() + 1);
            reply(if path.ends_with(".sig") { SIGNED } else { NAMES })
        };
        let release = |version: &str, name: &str, keys: &[&str]| Release::of(version, name, keys, &kept, &get);
        let file = |version: &str, name: &str, keys: &[&str]| release(version, name, keys).map(|r| r.file);
        assert_eq!(kept_file("trayward-ci.exe", &[BOTH], &kept), None);
        let addon = release("9.1.0", "trayward-ci.exe", &[BOTH]).unwrap();
        assert!(addon.file.is(b"MZ the add-on") && !addon.file.is(NEW_EXE));
        assert!(!kept.exists(), "kept only when asked to");
        addon.keep(&kept).unwrap();
        addon.keep(&kept).unwrap();
        assert_eq!(file("9.1.0", "trayward-ci.exe", &[BOTH]), Ok(addon.file.clone()));
        assert_eq!(asked.get(), 2, "the text and its signature, once");
        // What the version after it knows this one's file by.
        assert_eq!(kept_file("trayward-ci.exe", &[BOTH], &kept), Some(addon.file.clone()));
        assert_eq!(kept_file("trayward-ci.exe", &[KEY], &kept), None);
        // Changed on the disk: not believed, downloaded again.
        std::fs::write(kept.join(MANIFEST), "trayward-update 1\nversion 9.1.0\n").unwrap();
        assert_eq!(kept_file("trayward-ci.exe", &[BOTH], &kept), None);
        assert_eq!(file("9.1.0", "trayward-ci.exe", &[BOTH]), Ok(addon.file.clone()));
        assert_eq!(asked.get(), 4);
        // Another version's, another key's, a file it doesn't name.
        assert_eq!(file("9.2.0", "trayward-ci.exe", &[BOTH]).unwrap_err(), "The release has no trayward-ci.exe");
        assert!(file("9.1.0", "trayward-ci.exe", &[KEY]).unwrap_err().contains("isn't Trayward's"));
        assert!(file("9.1.0", "other.exe", &[BOTH]).unwrap_err().contains("has no other.exe"));
        // The file itself: only as it was signed.
        let gets = |body: &'static [u8]| move |_: &str, _: &str, _: usize| reply(body);
        let load = |body| download_file("9.1.0", "trayward-ci.exe", &addon.file, &gets(body));
        assert_eq!(load(b"MZ the add-on").unwrap(), b"MZ the add-on");
        assert!(load(b"MZ the bad-on").unwrap_err().contains("isn't the file that was signed"));
        std::fs::remove_dir_all(&kept).unwrap();
    }

    #[test]
    fn says_what_github_answered() {
        crate::i18n::set(crate::i18n::Choice::English);
        let status = |status| move |_: &str, _: &str, _: usize| Ok(Reply { status, location: None, body: Vec::new() });
        assert_eq!(download("9.1.0", &[KEY], &status(404)).unwrap_err(), "The release has no trayward-update.txt");
        assert_eq!(download("9.1.0", &[KEY], &status(500)).unwrap_err(), "GitHub answered 500");
        assert_eq!(download("9.1.0", &[KEY], &|_, _, _| Err("no network".into())).unwrap_err(), "no network");
        // Sent elsewhere, or in circles.
        for to in ["https://example.com/x", "https://github.com/x"] {
            let get =
                |_: &str, _: &str, _: usize| Ok(Reply { status: 302, location: Some(to.into()), body: Vec::new() });
            assert!(download("9.1.0", &[KEY], &get).unwrap_err().contains("somewhere else"), "{to}");
        }
    }

    #[test]
    fn follows_only_to_github() {
        assert_eq!(next_hop("https://github.com/a?b=c%2F"), Some(("github.com", "/a?b=c%2F")));
        assert_eq!(next_hop("https://objects.githubusercontent.com/a"), Some(("objects.githubusercontent.com", "/a")));
        for bad in [
            "http://github.com/a",
            "https://github.com",
            "https://github.com.example.com/a",
            "https://github.com@example.com/a",
            "https://github.com:444/a",
            "https://evilgithubusercontent.com/a",
            "https://github.com/a b",
            "https://github.com/a\r\nHost: x",
            "",
        ] {
            assert_eq!(next_hop(bad), None, "{bad}");
        }
    }

    #[test]
    fn reads_what_a_text_names() {
        let sum = "ab".repeat(32);
        let text = |rest: &str| format!("trayward-update 1\nversion 1.2.0\n{rest}");
        // Lines it doesn't know are left alone, other files too.
        let whole = text(&format!("note x\nfile {sum} 5 trayward-ci.exe\nfile {sum} 7 trayward.exe\n"));
        assert_eq!(named(&whole, "1.2.0", EXE), Some(Named { sha256: sum.clone(), size: 7 }));
        assert_eq!(named(&whole, "1.2.1", EXE), None);
        assert_eq!(named(&whole.replace("update 1", "update 2"), "1.2.0", EXE), None);
        for bad in ["0", "99999999999", "x", "-1"] {
            assert_eq!(named(&text(&format!("file {sum} {bad} trayward.exe")), "1.2.0", EXE), None, "{bad}");
        }
        assert_eq!(named(&text("file abc 7 trayward.exe"), "1.2.0", EXE), None);
        assert_eq!(named(&text(&format!("file {sum} 7 trayward.exe more")), "1.2.0", EXE), None);
        assert_eq!(named("", "1.2.0", EXE), None);
    }

    #[test]
    fn reads_keys_and_signatures() {
        assert!(public_key(KEY).is_some_and(|k| k[0] == 4));
        for bad in ["", "-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----", "-----BEGIN PUBLIC KEY-----"] {
            assert_eq!(public_key(bad), None);
        }
        assert!(raw_signature(SIGNATURE).is_some());
        // Short numbers are filled up; what's too long or goes on isn't a signature.
        let short = raw_signature(&[0x30, 6, 2, 1, 5, 2, 1, 7]).unwrap();
        assert_eq!((short[31], short[63], short.iter().filter(|b| **b == 0).count()), (5, 7, 62));
        assert_eq!(raw_signature(&[0x30, 6, 2, 1, 5, 2, 1, 7, 0]), None);
        assert_eq!(raw_signature(&[0x30, 3, 2, 1, 5]), None);
        let mut long = vec![0x30, 38, 2, 33];
        long.extend([1; 33]);
        long.extend([2, 1, 7]);
        assert_eq!(raw_signature(&long), None);
    }

    #[test]
    fn knows_who_installed_it() {
        for (path, writable, place) in [
            (r"C:\Users\a\AppData\Local\Programs\Trayward\trayward.exe", true, Place::Own),
            (r"C:\Program Files\Trayward\trayward.exe", false, Place::Locked),
            (r"C:\Users\a\AppData\Local\Microsoft\WinGet\Packages\X_1\trayward.exe", true, Place::Manager("winget")),
            (r"\\?\C:\Users\a\scoop\apps\trayward\current\trayward.exe", true, Place::Manager("Scoop")),
            (r"C:\ProgramData\chocolatey\lib\trayward\trayward.exe", true, Place::Manager("Chocolatey")),
            (r"C:\Program Files\WindowsApps\x\trayward.exe", false, Place::Manager("Microsoft Store")),
            (r"W:\trayward\target\release\trayward.exe", true, Place::Build),
            // Only as folders of their own.
            (r"C:\tools\my scoop\apps\trayward.exe", true, Place::Own),
        ] {
            assert_eq!(Place::of(path, writable), place, "{path}");
        }
        assert_eq!(why_not(Place::Own), None);
        for place in [Place::Manager("winget"), Place::Build, Place::Locked] {
            assert!(why_not(place).is_some_and(|why| !why.is_empty()));
        }
    }

    /// The keys built in are the ones in the repository, all of them.
    #[test]
    fn has_the_keys_of_the_repository() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/update-keys");
        let files = std::fs::read_dir(folder).unwrap().flatten().map(|f| f.path());
        let found: Vec<_> = files.filter(|p| p.extension().is_some_and(|e| e == "pem")).collect();
        assert_eq!(found.len(), KEYS.len(), "add the keys in assets/update-keys to KEYS (include_str!)");
        for path in found {
            assert!(KEYS.contains(&std::fs::read_to_string(&path).unwrap().as_str()), "{}", path.display());
        }
        assert!(KEYS.iter().all(|pem| public_key(pem).is_some()));
        assert_eq!(ready(), !KEYS.is_empty());
    }
}
