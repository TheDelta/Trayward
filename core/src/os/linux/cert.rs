//! Certificates Trayward makes itself, for a TLS server (the web companion's): ECDSA P-256
//! keys made with the system's OpenSSL, signatures made with them, and certificates kept
//! with their keys in a folder of Trayward's own, `certs/<store>` in its data folder
//! (`~/.local/share/trayward`): the folder only the user can open (0700), each key a file
//! only the user can read (0600), as SSH keeps its keys. What goes into a certificate (its
//! DER) is the caller's (`web::cert`); so is the store's name, so tests use one of their own
//! and remove it afterwards.

use openssl::bn::BigNumContext;
use openssl::ec::{EcGroup, EcKey, PointConversionForm};
use openssl::ecdsa::EcdsaSig;
use openssl::nid::Nid;
use openssl::pkey::{PKey, Private};
use openssl::x509::X509;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// A certificate in the store, with its key.
pub struct Stored {
    der: Vec<u8>,
    cert: X509,
    key: PKey<Private>,
    not_after: i64,
}

impl Stored {
    /// The certificate as DER.
    pub fn der(&self) -> &[u8] {
        &self.der
    }

    /// Until when it is valid (unix seconds).
    pub fn not_after(&self) -> i64 {
        self.not_after
    }

    /// An ECDSA signature of `data` (its SHA-256 hash) with its key: `r` and `s`, 32 bytes
    /// each, as on Windows.
    pub fn sign(&self, data: &[u8]) -> Result<[u8; 64], String> {
        sign(&self.key, data)
    }

    /// For the TLS server (`tls.rs`).
    pub(super) fn cert(&self) -> &X509 {
        &self.cert
    }

    pub(super) fn key(&self) -> &PKey<Private> {
        &self.key
    }
}

/// A key made for a certificate that isn't kept yet: it's only in memory until [`keep`]
/// writes it next to its certificate.
pub struct NewKey {
    name: String,
    key: PKey<Private>,
}

impl NewKey {
    /// Its public key: the uncompressed point (`04`, x, y), as X.509 holds it.
    pub fn public_point(&self) -> Result<[u8; 65], String> {
        let ec = self.key.ec_key().map_err(|e| e.to_string())?;
        let mut ctx = BigNumContext::new().map_err(|e| e.to_string())?;
        let bytes = ec
            .public_key()
            .to_bytes(ec.group(), PointConversionForm::UNCOMPRESSED, &mut ctx)
            .map_err(|e| e.to_string())?;
        <[u8; 65]>::try_from(bytes.as_slice()).map_err(|_| "not a P-256 public key".to_string())
    }

    /// An ECDSA signature of `data` with it (a certificate that signs itself).
    pub fn sign(&self, data: &[u8]) -> Result<[u8; 64], String> {
        sign(&self.key, data)
    }
}

/// `data`'s SHA-256 hash signed with `key`: `r` and `s`, 32 bytes each.
fn sign(key: &PKey<Private>, data: &[u8]) -> Result<[u8; 64], String> {
    let ec = key.ec_key().map_err(|e| e.to_string())?;
    let hash = super::crypto::sha256(data)?;
    let sig = EcdsaSig::sign(&hash, &ec).map_err(|e| e.to_string())?;
    let (r, s) = (sig.r().to_vec_padded(32), sig.s().to_vec_padded(32));
    let (r, s) = (r.map_err(|e| e.to_string())?, s.map_err(|e| e.to_string())?);
    let mut out = [0u8; 64];
    for (to, from) in out.iter_mut().zip(r.iter().chain(s.iter())) {
        *to = *from;
    }
    Ok(out)
}

/// A new ECDSA P-256 key, named `prefix` and a random suffix.
pub fn new_key(prefix: &str) -> Result<NewKey, String> {
    let mut suffix = [0u8; 8];
    super::crypto::random(&mut suffix)?;
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).map_err(|e| e.to_string())?;
    let ec = EcKey::generate(&group).map_err(|e| e.to_string())?;
    let key = PKey::from_ec_key(ec).map_err(|e| e.to_string())?;
    Ok(NewKey { name: format!("{prefix} {}", crate::os::hex(&suffix)), key })
}

/// A name as a file name: letters, digits and `-`.
fn file_name(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// The folder of `store`; for tests (`testing`), a store named by a whole path is that folder (a
/// temporary one of theirs), never one in the user's data folder.
fn folder(store: &str) -> Result<PathBuf, String> {
    #[cfg(any(test, feature = "testing"))]
    if std::path::Path::new(store).is_absolute() {
        return Ok(PathBuf::from(store));
    }
    let data = crate::os::data_dir().ok_or("no folder for Trayward's files (HOME isn't set)")?;
    Ok(data.join("certs").join(file_name(store)))
}

/// Keeps the certificate `der` (for `key`'s public key) with `key` in `store` (made if it
/// isn't there), named `name` there.
pub fn keep(store: &str, der: &[u8], key: NewKey, name: &str) -> Result<Stored, String> {
    let dir = folder(store)?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(|e| e.to_string())?;
    let cert = X509::from_der(der).map_err(|e| e.to_string())?;
    // Read before anything is written: a certificate that can't be kept leaves no files.
    let not_after = not_after(&cert)?;
    // `<name>_<key>.key` and `.der`: neither part has a `_` or a `.` (see `file_name`).
    let base = format!("{}_{}", file_name(name), file_name(&key.name));
    let pem = key.key.private_key_to_pem_pkcs8().map_err(|e| e.to_string())?;
    // The key first, readable by the user alone from the start; the certificate says it's whole.
    write_new(&dir.join(format!("{base}.key")), &pem, 0o600)?;
    if let Err(e) = write_new(&dir.join(format!("{base}.der")), der, 0o644) {
        remove(&dir, &base);
        return Err(e);
    }
    Ok(Stored { der: der.to_vec(), cert, key: key.key, not_after })
}

/// Writes a new file with `mode` (never replacing one).
fn write_new(path: &Path, data: &[u8], mode: u32) -> Result<(), String> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(data).map_err(|e| format!("{}: {e}", path.display()))
}

/// The certificates named `name` in `store`, with their keys (those whose key is gone or
/// can't be read are left out): what's there, and the files' name without the extension.
fn kept(store: &str, name: &str) -> Result<Vec<(Stored, String)>, String> {
    let dir = folder(store)?;
    let Ok(entries) = std::fs::read_dir(&dir) else { return Ok(Vec::new()) };
    let prefix = format!("{}_", file_name(name));
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let Some(base) = file.strip_suffix(".der").filter(|b| b.starts_with(&prefix)) else { continue };
        let read = || -> Option<Stored> {
            let der = std::fs::read(entry.path()).ok()?;
            let cert = X509::from_der(&der).ok()?;
            let key = PKey::private_key_from_pem(&std::fs::read(dir.join(format!("{base}.key"))).ok()?).ok()?;
            let not_after = not_after(&cert).ok()?;
            Some(Stored { der, cert, key, not_after })
        };
        if let Some(stored) = read() {
            out.push((stored, base.to_string()));
        }
    }
    Ok(out)
}

/// The newest certificate named `name` in `store` that has a usable key; `None` if
/// there's none (or no such store).
pub fn load(store: &str, name: &str) -> Result<Option<Stored>, String> {
    Ok(kept(store, name)?.into_iter().map(|(s, _)| s).max_by_key(|s| s.not_after))
}

/// Removes every certificate named `name` in `store` but `keeping`, with its key.
pub fn prune(store: &str, name: &str, keeping: &Stored) -> Result<(), String> {
    let dir = folder(store)?;
    for (stored, base) in kept(store, name)? {
        if stored.der != keeping.der {
            remove(&dir, &base);
        }
    }
    Ok(())
}

/// Removes a certificate's files in `dir`: its key first.
fn remove(dir: &Path, base: &str) {
    let _ = std::fs::remove_file(dir.join(format!("{base}.key")));
    let _ = std::fs::remove_file(dir.join(format!("{base}.der")));
}

/// Removes every certificate in `store` with its key, then the store itself. Nothing there
/// is fine.
pub fn delete_store(store: &str) -> Result<(), String> {
    let dir = folder(store)?;
    match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", dir.display())),
        _ => Ok(()),
    }
}

/// Until when `cert` is valid (unix seconds).
fn not_after(cert: &X509) -> Result<i64, String> {
    let epoch = openssl::asn1::Asn1Time::from_unix(0).map_err(|e| e.to_string())?;
    let d = epoch.diff(cert.not_after()).map_err(|e| e.to_string())?;
    Ok(i64::from(d.days) * 86_400 + i64::from(d.secs))
}

/// For tests here and of the web companion's server.
#[cfg(test)]
pub(crate) mod testing {
    use openssl::stack::Stack;
    use openssl::x509::store::X509StoreBuilder;
    use openssl::x509::{X509, X509StoreContext};

    /// A store of a test's own, removed with its certificates and keys when the test ends,
    /// also when it fails.
    pub struct TestStore(pub String);

    impl TestStore {
        pub fn new(what: &str) -> Self {
            let mut id = [0u8; 4];
            super::super::crypto::random(&mut id).unwrap();
            let hex = crate::os::hex(&id);
            Self(format!("Trayward test {what} {}-{hex}", std::process::id()))
        }
    }

    impl Drop for TestStore {
        fn drop(&mut self) {
            let _ = super::delete_store(&self.0);
        }
    }

    /// Whether a key named `name` is kept in any test's store.
    pub fn key_exists(name: &str) -> bool {
        let Some(certs) = crate::os::data_dir().map(|d| d.join("certs")) else { return false };
        let file = format!("_{}.key", super::file_name(name));
        std::fs::read_dir(certs).into_iter().flatten().flatten().any(|store| {
            std::fs::read_dir(store.path())
                .into_iter()
                .flatten()
                .flatten()
                .any(|f| f.file_name().to_string_lossy().ends_with(&file))
        })
    }

    /// The name of the key the certificate `der` in `store` is kept with.
    pub fn key_of(store: &str, der: &[u8]) -> Option<String> {
        let dir = super::folder(store).ok()?;
        std::fs::read_dir(dir).ok()?.flatten().find_map(|f| {
            let file = f.file_name().to_string_lossy().into_owned();
            let base = file.strip_suffix(".der")?;
            let same = std::fs::read(f.path()).ok()? == der;
            same.then(|| base.split_once('_').map(|(_, key)| key.to_string()))?
        })
    }

    /// Checks `leaf` (DER) as OpenSSL checks a TLS server's certificate for `host` (an
    /// address or a name), trusting only `root` (DER), with `others` as the certificates the
    /// server sent along: the root's SHA-256 if it's trusted, else why not.
    pub fn verify(leaf: &[u8], others: &[Vec<u8>], root: &[u8], host: &str) -> Result<[u8; 32], String> {
        let leaf = X509::from_der(leaf).map_err(|e| e.to_string())?;
        let mut roots = X509StoreBuilder::new().map_err(|e| e.to_string())?;
        roots.add_cert(X509::from_der(root).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let mut param = openssl::x509::verify::X509VerifyParam::new().map_err(|e| e.to_string())?;
        match host.parse::<std::net::IpAddr>() {
            Ok(ip) => param.set_ip(ip).map_err(|e| e.to_string())?,
            Err(_) => param.set_host(host).map_err(|e| e.to_string())?,
        }
        roots.set_param(&param).map_err(|e| e.to_string())?;
        let roots = roots.build();
        let mut chain = Stack::new().map_err(|e| e.to_string())?;
        for other in others {
            chain.push(X509::from_der(other).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        }
        let mut ctx = X509StoreContext::new().map_err(|e| e.to_string())?;
        // Worded as on Windows: a chain that isn't trusted says "chain status".
        let ok = ctx
            .init(&roots, &leaf, &chain, |c| {
                let ok = c.verify_cert()?;
                Ok(if ok { Ok(()) } else { Err(format!("chain status: {}", c.error())) })
            })
            .map_err(|e| e.to_string())?;
        ok?;
        crate::os::sha256(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_key_signs_what_its_point_checks() {
        let key = new_key("test").unwrap();
        let point = key.public_point().unwrap();
        assert_eq!(point[0], 4);
        let signature = key.sign(b"hello").unwrap();
        // Checked with OpenSSL from the public point alone, as a phone would.
        let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
        let mut ctx = BigNumContext::new().unwrap();
        let public = openssl::ec::EcPoint::from_bytes(&group, &point, &mut ctx).unwrap();
        let ec = EcKey::from_public_key(&group, &public).unwrap();
        let (r, s) = signature.split_at(32);
        let (r, s) = (openssl::bn::BigNum::from_slice(r).unwrap(), openssl::bn::BigNum::from_slice(s).unwrap());
        let sig = EcdsaSig::from_private_components(r, s).unwrap();
        let hash = super::super::crypto::sha256(b"hello").unwrap();
        assert!(sig.verify(&hash, &ec).unwrap());
        assert!(!sig.verify(&super::super::crypto::sha256(b"other").unwrap(), &ec).unwrap());
    }

    #[test]
    fn names_become_file_names() {
        assert_eq!(file_name("Trayward web CA 0a1b"), "Trayward-web-CA-0a1b");
        assert_eq!(file_name("../x"), "---x");
    }
}
