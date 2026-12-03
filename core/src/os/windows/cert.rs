//! Certificates Trayward makes itself, for a TLS server: ECDSA P-256 keys made by
//! Windows' own key storage provider (CNG, kept with the user's profile and protected
//! by their login) that can't be exported, signatures made with them, and certificates
//! kept with their keys in a certificate store of the current user's own (not
//! "Personal"). What goes into a certificate (its DER) is the caller's (`web::cert`);
//! the store's name is the caller's too, so tests use one of their own and remove it
//! afterwards.

// cspell:ignore pwsz

use schannel::RawPointer;
use schannel::cert_context::CertContext;
use schannel::cert_store::{CertAdd, CertStore};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::Security::Cryptography::{
    BCRYPT_ECCKEY_BLOB, BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALGORITHM, BCRYPT_ECDSA_PUBLIC_P256_MAGIC,
    CERT_CONTEXT, CERT_FRIENDLY_NAME_PROP_ID, CERT_KEY_PROV_INFO_PROP_ID, CERT_KEY_SPEC, CERT_OPEN_STORE_FLAGS,
    CERT_QUERY_ENCODING_TYPE, CERT_STORE_DELETE_FLAG, CERT_STORE_OPEN_EXISTING_FLAG, CERT_STORE_PROV_SYSTEM_W,
    CERT_SYSTEM_STORE_CURRENT_USER, CRYPT_KEY_PROV_INFO, CertGetCertificateContextProperty, CertOpenStore,
    CertUnregisterSystemStore, MS_KEY_STORAGE_PROVIDER, NCRYPT_EXPORT_POLICY_PROPERTY, NCRYPT_FLAGS, NCRYPT_HANDLE,
    NCRYPT_KEY_HANDLE, NCRYPT_PROV_HANDLE, NCRYPT_SILENT_FLAG, NCryptCreatePersistedKey, NCryptDeleteKey,
    NCryptExportKey, NCryptFinalizeKey, NCryptFreeObject, NCryptOpenKey, NCryptOpenStorageProvider, NCryptSetProperty,
    NCryptSignHash,
};
use windows::core::HSTRING;

/// A certificate in the store, with a key that can be used.
pub struct Stored {
    context: CertContext,
    not_after: i64,
}

impl Stored {
    fn new(context: CertContext) -> Stored {
        let not_after = not_after(&context);
        Stored { context, not_after }
    }

    /// The certificate as DER.
    pub fn der(&self) -> &[u8] {
        self.context.to_der()
    }

    /// Until when it is valid (unix seconds).
    pub fn not_after(&self) -> i64 {
        self.not_after
    }

    /// An ECDSA signature of `data` (its SHA-256 hash) with its key: `r` and `s`, 32
    /// bytes each, as CNG gives them.
    pub fn sign(&self, data: &[u8]) -> Result<[u8; 64], String> {
        let key = key_name(&self.context).and_then(|name| open_key(&name)).ok_or("the certificate's key is gone")?;
        key.sign(data)
    }

    /// For the TLS server (`tls.rs`).
    pub(super) fn context(&self) -> &CertContext {
        &self.context
    }
}

fn raw(context: &CertContext) -> *const CERT_CONTEXT {
    // SAFETY: only the pointer is taken; it stays valid while `context` lives.
    unsafe { context.as_ptr() }.cast_const().cast()
}

/// A key made for a certificate that isn't kept yet: removed when dropped, unless
/// [`keep`] kept it with its certificate.
pub struct NewKey {
    name: String,
    key: Option<Key>,
}

impl NewKey {
    /// Its public key: the uncompressed point (`04`, x, y), as X.509 holds it.
    pub fn public_point(&self) -> Result<[u8; 65], String> {
        let key = self.key.as_ref().ok_or("no key")?;
        let mut blob = [0u8; 8 + 64];
        let mut len = 0u32;
        // SAFETY: an open key; the buffer is passed with its length, the length written back.
        unsafe {
            NCryptExportKey(key.0, None, BCRYPT_ECCPUBLIC_BLOB, None, Some(&mut blob), &mut len, NCRYPT_FLAGS(0))
        }
        .map_err(|e| e.message())?;
        let header = std::mem::size_of::<BCRYPT_ECCKEY_BLOB>();
        let (magic, size) = (blob.get(..4), blob.get(4..header));
        let word = |b: Option<&[u8]>| b.and_then(|b| <[u8; 4]>::try_from(b).ok()).map(u32::from_le_bytes);
        if len as usize != blob.len() || word(magic) != Some(BCRYPT_ECDSA_PUBLIC_P256_MAGIC) || word(size) != Some(32) {
            return Err("not a P-256 public key".into());
        }
        let mut point = [4u8; 65];
        for (to, from) in point.iter_mut().skip(1).zip(blob.iter().skip(header)) {
            *to = *from;
        }
        Ok(point)
    }

    /// An ECDSA signature of `data` with it (a certificate that signs itself).
    pub fn sign(&self, data: &[u8]) -> Result<[u8; 64], String> {
        self.key.as_ref().ok_or("no key")?.sign(data)
    }
}

impl Drop for NewKey {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            delete(key);
        }
    }
}

/// A new ECDSA P-256 key, never exportable, named `prefix` and a random suffix.
pub fn new_key(prefix: &str) -> Result<NewKey, String> {
    let mut suffix = [0u8; 8];
    super::crypto::random(&mut suffix)?;
    let name = format!("{prefix} {}", suffix.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let provider = Provider::open()?;
    let mut handle = NCRYPT_KEY_HANDLE::default();
    // SAFETY: a provider handle that is open, an out-pointer to a live handle; the key
    // made is closed by `Key`.
    unsafe {
        NCryptCreatePersistedKey(
            provider.0,
            &mut handle,
            BCRYPT_ECDSA_P256_ALGORITHM,
            &HSTRING::from(&name),
            CERT_KEY_SPEC(0),
            NCRYPT_FLAGS(0),
        )
    }
    .map_err(|e| e.message())?;
    let key = Key(handle);
    // Never exportable (the default, said outright): the key doesn't leave this PC.
    // SAFETY: the key is open and not finalized yet; the value is a live u32.
    unsafe { NCryptSetProperty(key.handle(), NCRYPT_EXPORT_POLICY_PROPERTY, &0u32.to_le_bytes(), NCRYPT_FLAGS(0)) }
        .map_err(|e| e.message())?;
    // SAFETY: the key is open; finalizing makes and keeps it (until `NewKey` removes it).
    unsafe { NCryptFinalizeKey(key.0, NCRYPT_SILENT_FLAG) }.map_err(|e| e.message())?;
    Ok(NewKey { name, key: Some(key) })
}

/// Keeps the certificate `der` (for `key`'s public key) with `key` in `store` (made
/// if it isn't there), named `name` there.
pub fn keep(store: &str, der: &[u8], mut key: NewKey, name: &str) -> Result<Stored, String> {
    let mut opened = open(store, true)?.ok_or("no certificate store")?;
    let cert = CertContext::new(der).map_err(|e| e.to_string())?;
    let kept = opened.add_cert(&cert, CertAdd::ReplaceExisting).map_err(|e| e.to_string())?;
    // Where the key is (no provider type: a CNG key storage provider), kept with the
    // certificate: how SChannel finds the key.
    let linked = kept
        .set_key_prov_info()
        .container(&key.name)
        .provider(&String::from_utf16_lossy(
            // SAFETY: a constant, NUL-terminated wide string.
            unsafe { MS_KEY_STORAGE_PROVIDER.as_wide() },
        ))
        .set()
        .and_then(|()| kept.set_friendly_name(name));
    if let Err(e) = linked {
        let _ = kept.delete();
        return Err(e.to_string());
    }
    // Kept with its certificate from here on.
    key.key = None;
    Ok(Stored::new(kept))
}

/// The newest certificate named `name` in `store` that has a usable key; `None` if
/// there's none (or no such store).
pub fn load(store: &str, name: &str) -> Result<Option<Stored>, String> {
    let Some(opened) = open(store, false)? else { return Ok(None) };
    let mut best: Option<Stored> = None;
    for cert in opened.certs() {
        if friendly_name(&cert).as_deref() != Some(name) || key_name(&cert).and_then(|k| open_key(&k)).is_none() {
            continue;
        }
        let found = Stored::new(cert);
        if best.as_ref().is_none_or(|b| found.not_after > b.not_after) {
            best = Some(found);
        }
    }
    Ok(best)
}

/// Removes every certificate named `name` in `store` but `keeping`, with its key.
pub fn prune(store: &str, name: &str, keeping: &Stored) -> Result<(), String> {
    let Some(opened) = open(store, false)? else { return Ok(()) };
    for cert in opened.certs() {
        if friendly_name(&cert).as_deref() == Some(name) && cert.to_der() != keeping.der() {
            remove(cert)?;
        }
    }
    Ok(())
}

/// Removes every certificate in `store` with its key, then the store itself. Nothing
/// there is fine.
pub fn delete_store(store: &str) -> Result<(), String> {
    if let Some(opened) = open(store, false)? {
        for cert in opened.certs() {
            remove(cert)?;
        }
    }
    let name: Vec<u16> = store.encode_utf16().chain([0]).collect();
    // SAFETY: a NUL-terminated name that lives until the call returns.
    let _ = unsafe {
        CertUnregisterSystemStore(name.as_ptr().cast(), CERT_SYSTEM_STORE_CURRENT_USER | CERT_STORE_DELETE_FLAG.0)
    };
    Ok(())
}

/// Removes `cert` from its store, and its key.
fn remove(cert: CertContext) -> Result<(), String> {
    if let Some(key) = key_name(&cert).and_then(|name| open_key(&name)) {
        delete(key);
    }
    cert.delete().map_err(|e| e.to_string())
}

/// The current user's store `name`; made if `create`, else `None` if it isn't there.
fn open(name: &str, create: bool) -> Result<Option<CertStore>, String> {
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut flags = CERT_OPEN_STORE_FLAGS(CERT_SYSTEM_STORE_CURRENT_USER);
    if !create {
        flags |= CERT_STORE_OPEN_EXISTING_FLAG;
    }
    // SAFETY: a NUL-terminated name that lives until the call returns; the store
    // handle is owned by `CertStore` (closed on drop).
    let opened = unsafe {
        CertOpenStore(CERT_STORE_PROV_SYSTEM_W, CERT_QUERY_ENCODING_TYPE(0), None, flags, Some(wide.as_ptr().cast()))
    };
    match opened {
        // SAFETY: a store handle just opened, owned from here on.
        Ok(handle) => Ok(Some(unsafe { CertStore::from_ptr(handle.0) })),
        Err(e) if !create && e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Ok(None),
        Err(e) => Err(e.message()),
    }
}

/// Until when `cert` is valid (unix seconds).
fn not_after(cert: &CertContext) -> i64 {
    // SAFETY: the context and its info are valid while `cert` holds them.
    let Some(info) = (unsafe { (*raw(cert)).pCertInfo.as_ref() }) else { return 0 };
    let ticks = (u64::from(info.NotAfter.dwHighDateTime) << 32) | u64::from(info.NotAfter.dwLowDateTime);
    (ticks / 10_000_000) as i64 - 11_644_473_600
}

/// A property of `cert` (`None` if it has none), into a buffer aligned for any struct.
fn property(cert: &CertContext, id: u32) -> Option<(Vec<u64>, usize)> {
    let context = raw(cert);
    let mut size = 0u32;
    // SAFETY: first the size, then the property into an aligned buffer of that size.
    unsafe {
        CertGetCertificateContextProperty(context, id, None, &mut size).ok()?;
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        CertGetCertificateContextProperty(context, id, Some(buf.as_mut_ptr().cast()), &mut size).ok()?;
        Some((buf, size as usize))
    }
}

/// The name the store shows for `cert` (its own schannel reader panics on a bad one).
fn friendly_name(cert: &CertContext) -> Option<String> {
    let (buf, size) = property(cert, CERT_FRIENDLY_NAME_PROP_ID)?;
    let bytes: Vec<u8> = buf.iter().flat_map(|w| w.to_ne_bytes()).take(size).collect();
    let wide: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| c.iter().rev().fold(0u16, |n, &b| (n << 8) | u16::from(b)))
        .take_while(|&c| c != 0)
        .collect();
    Some(String::from_utf16_lossy(&wide))
}

/// The name of `cert`'s key, if it's a key of the provider Trayward makes them with.
fn key_name(cert: &CertContext) -> Option<String> {
    let (buf, size) = property(cert, CERT_KEY_PROV_INFO_PROP_ID)?;
    if size < std::mem::size_of::<CRYPT_KEY_PROV_INFO>() {
        return None;
    }
    // SAFETY: the buffer holds a CRYPT_KEY_PROV_INFO (its size checked), aligned, and the
    // strings it points to (inside the same buffer), which live while `buf` does.
    unsafe {
        let info = &*buf.as_ptr().cast::<CRYPT_KEY_PROV_INFO>();
        if info.dwProvType != 0 || info.pwszContainerName.is_null() || info.pwszProvName.is_null() {
            return None;
        }
        if info.pwszProvName.as_wide() != MS_KEY_STORAGE_PROVIDER.as_wide() {
            return None;
        }
        info.pwszContainerName.to_string().ok()
    }
}

/// An open key storage provider, closed on drop.
struct Provider(NCRYPT_PROV_HANDLE);

impl Provider {
    fn open() -> Result<Self, String> {
        let mut handle = NCRYPT_PROV_HANDLE::default();
        // SAFETY: an out-pointer to a live handle; closed by `Provider`.
        unsafe { NCryptOpenStorageProvider(&mut handle, MS_KEY_STORAGE_PROVIDER, 0) }.map_err(|e| e.message())?;
        Ok(Self(handle))
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        // SAFETY: our own handle, freed exactly once.
        let _ = unsafe { NCryptFreeObject(NCRYPT_HANDLE(self.0.0)) };
    }
}

/// An open key, closed on drop.
struct Key(NCRYPT_KEY_HANDLE);

impl Key {
    fn handle(&self) -> NCRYPT_HANDLE {
        NCRYPT_HANDLE(self.0.0)
    }

    /// An ECDSA signature of `data`'s SHA-256 hash: `r` and `s`, 32 bytes each, as CNG
    /// gives them (X.509 wants them as DER, `web::cert` makes that).
    fn sign(&self, data: &[u8]) -> Result<[u8; 64], String> {
        let hash = super::crypto::sha256(data)?;
        let mut signature = [0u8; 64];
        let mut len = 0u32;
        // SAFETY: an open key; hash and signature are live buffers passed with their
        // lengths (no padding info: ECDSA takes none).
        unsafe { NCryptSignHash(self.0, None, &hash, Some(&mut signature), &mut len, NCRYPT_SILENT_FLAG) }
            .map_err(|e| e.message())?;
        if len as usize != signature.len() {
            return Err("not a P-256 signature".into());
        }
        Ok(signature)
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: our own handle, freed exactly once.
        let _ = unsafe { NCryptFreeObject(self.handle()) };
    }
}

/// The key `name`, if it's there and can be used without asking the user.
fn open_key(name: &str) -> Option<Key> {
    let provider = Provider::open().ok()?;
    let mut handle = NCRYPT_KEY_HANDLE::default();
    // SAFETY: an open provider, a live name and out-pointer; the key is closed by `Key`.
    unsafe { NCryptOpenKey(provider.0, &mut handle, &HSTRING::from(name), CERT_KEY_SPEC(0), NCRYPT_SILENT_FLAG) }
        .ok()?;
    Some(Key(handle))
}

/// Removes `key` from the provider (and closes it).
fn delete(key: Key) {
    // SAFETY: an open key; when deleted, its handle is freed too, so it isn't freed again.
    if unsafe { NCryptDeleteKey(key.0, NCRYPT_SILENT_FLAG.0) }.is_ok() {
        std::mem::forget(key);
    }
}

/// For tests here and of the web companion's server.
#[cfg(test)]
pub(crate) mod testing {
    use schannel::RawPointer;
    use schannel::cert_context::CertContext;
    use schannel::cert_store::Memory;
    use windows::Win32::Security::Cryptography::{
        AUTHTYPE_SERVER, CERT_CHAIN_CONTEXT, CERT_CHAIN_ENGINE_CONFIG, CERT_CHAIN_PARA, CERT_CHAIN_POLICY_PARA,
        CERT_CHAIN_POLICY_SSL, CERT_CHAIN_POLICY_STATUS, CertCreateCertificateChainEngine, CertFreeCertificateChain,
        CertFreeCertificateChainEngine, CertGetCertificateChain, CertVerifyCertificateChainPolicy, HCERTCHAINENGINE,
        HCERTSTORE, HTTPSPolicyCallbackData,
    };
    use windows::core::PWSTR;

    /// A store of a test's own, removed with its certificates and keys when the test
    /// ends, also when it fails.
    pub struct TestStore(pub String);

    impl TestStore {
        pub fn new(what: &str) -> Self {
            let mut id = [0u8; 4];
            super::super::crypto::random(&mut id).unwrap();
            let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
            Self(format!("Trayward test {what} {}-{hex}", std::process::id()))
        }
    }

    impl Drop for TestStore {
        fn drop(&mut self) {
            let _ = super::delete_store(&self.0);
        }
    }

    /// Whether the key `name` is there.
    pub fn key_exists(name: &str) -> bool {
        super::open_key(name).is_some()
    }

    /// The name of the key the certificate `der` in `store` is kept with.
    pub fn key_of(store: &str, der: &[u8]) -> Option<String> {
        let opened = super::open(store, false).ok()??;
        opened.certs().find(|c| c.to_der() == der).and_then(|c| super::key_name(&c))
    }

    /// Checks `leaf` (DER) as Windows checks a TLS server's certificate for `host`,
    /// trusting only `root` (DER), with `others` as the certificates the server sent
    /// along: the chain's root's SHA-256 if it's trusted, else why not.
    pub fn verify(leaf: &[u8], others: &[Vec<u8>], root: &[u8], host: &str) -> Result<[u8; 32], String> {
        let leaf = CertContext::new(leaf).map_err(|e| e.to_string())?;
        let mut roots = Memory::new().map_err(|e| e.to_string())?;
        roots.add_encoded_certificate(root).map_err(|e| e.to_string())?;
        let roots = roots.into_store();
        let mut sent = Memory::new().map_err(|e| e.to_string())?;
        for other in others {
            sent.add_encoded_certificate(other).map_err(|e| e.to_string())?;
        }
        let sent = sent.into_store();
        let config = CERT_CHAIN_ENGINE_CONFIG {
            cbSize: std::mem::size_of::<CERT_CHAIN_ENGINE_CONFIG>() as u32,
            // SAFETY: the store lives until the engine is freed below.
            hExclusiveRoot: HCERTSTORE(unsafe { roots.as_ptr() }),
            ..Default::default()
        };
        let para = CERT_CHAIN_PARA { cbSize: std::mem::size_of::<CERT_CHAIN_PARA>() as u32, ..Default::default() };
        let mut engine = HCERTCHAINENGINE::default();
        let mut chain: *mut CERT_CHAIN_CONTEXT = std::ptr::null_mut();
        let mut host: Vec<u16> = host.encode_utf16().chain([0]).collect();
        // SAFETY: every pointer is to a live value; the engine and chain are freed before
        // returning; the chain's elements are read within their counts.
        unsafe {
            CertCreateCertificateChainEngine(&config, &mut engine).map_err(|e| e.message())?;
            let built = CertGetCertificateChain(
                Some(engine),
                leaf.as_ptr().cast(),
                None,
                Some(HCERTSTORE(sent.as_ptr())),
                &para,
                0,
                None,
                &mut chain,
            );
            let result = built.map_err(|e| e.message()).and_then(|()| {
                let made = chain.as_ref().ok_or("no chain")?;
                if made.TrustStatus.dwErrorStatus != 0 {
                    return Err(format!("chain status {:#x}", made.TrustStatus.dwErrorStatus));
                }
                let mut ssl = HTTPSPolicyCallbackData {
                    dwAuthType: AUTHTYPE_SERVER,
                    pwszServerName: PWSTR(host.as_mut_ptr()),
                    ..Default::default()
                };
                ssl.Anonymous.cbStruct = std::mem::size_of::<HTTPSPolicyCallbackData>() as u32;
                let policy = CERT_CHAIN_POLICY_PARA {
                    cbSize: std::mem::size_of::<CERT_CHAIN_POLICY_PARA>() as u32,
                    pvExtraPolicyPara: (&raw mut ssl).cast(),
                    ..Default::default()
                };
                let mut status = CERT_CHAIN_POLICY_STATUS {
                    cbSize: std::mem::size_of::<CERT_CHAIN_POLICY_STATUS>() as u32,
                    ..Default::default()
                };
                if !CertVerifyCertificateChainPolicy(CERT_CHAIN_POLICY_SSL, chain, &policy, &mut status).as_bool()
                    || status.dwError != 0
                {
                    return Err(format!("policy status {:#x}", status.dwError));
                }
                let simple = &**made.rgpChain;
                let top = &*(**simple.rgpElement.add(simple.cElement as usize - 1)).pCertContext;
                crate::os::sha256(std::slice::from_raw_parts(top.pbCertEncoded, top.cbCertEncoded as usize))
            });
            if !chain.is_null() {
                CertFreeCertificateChain(chain);
            }
            CertFreeCertificateChainEngine(Some(engine));
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::TestStore;
    use super::*;

    #[test]
    fn makes_keeps_finds_and_removes_certificates() {
        let store = TestStore::new("cert");
        assert!(load(&store.0, "a").unwrap().is_none(), "no store yet");
        let key = new_key("Trayward test key").unwrap();
        assert!(key.name.starts_with("Trayward test key "), "{}", key.name);
        let point = key.public_point().unwrap();
        assert_eq!(point[0], 4);
        assert_eq!(key.sign(b"data").unwrap().len(), 64);
        let name = key.name.clone();
        // Not a certificate: nothing kept, the key removed.
        assert!(keep(&store.0, b"\x30\x00", key, "a").is_err());
        assert!(!testing::key_exists(&name));
        assert!(load(&store.0, "a").unwrap().is_none());
        // A key dropped without its certificate is removed too.
        let dropped = new_key("Trayward test key").unwrap();
        let dropped_name = dropped.name.clone();
        assert!(testing::key_exists(&dropped_name));
        drop(dropped);
        assert!(!testing::key_exists(&dropped_name));
        assert!(NewKey { name: "x".into(), key: None }.sign(b"").is_err());
        assert!(NewKey { name: "x".into(), key: None }.public_point().is_err());
        // Two named alike (the newer wins), one named otherwise.
        let made = |label: &str, not_after: i64| {
            let key = new_key("Trayward test key").unwrap();
            let der = crate::web::cert::testing::self_signed(&key, not_after);
            let name = key.name.clone();
            (keep(&store.0, &der, key, label).unwrap(), name)
        };
        // 2100-01-01 and 2101-01-01.
        let (old, old_key) = made("a", 4_102_444_800);
        let (new, new_key_name) = made("a", 4_133_980_800);
        let (other, other_key) = made("b", 4_102_444_800);
        assert_eq!(new.not_after(), 4_133_980_800);
        assert_eq!(load(&store.0, "a").unwrap().unwrap().der(), new.der());
        assert_eq!(load(&store.0, "b").unwrap().unwrap().der(), other.der());
        assert!(new.sign(b"x").is_ok());
        assert_eq!(testing::key_of(&store.0, old.der()).as_deref(), Some(old_key.as_str()));
        // Pruned: the old one and its key, nothing else.
        prune(&store.0, "a", &new).unwrap();
        assert!(!testing::key_exists(&old_key) && testing::key_exists(&new_key_name));
        assert!(testing::key_of(&store.0, old.der()).is_none());
        assert_eq!(load(&store.0, "b").unwrap().unwrap().der(), other.der());
        // A certificate whose key is gone is not used, and can't sign.
        delete(open_key(&other_key).unwrap());
        assert!(load(&store.0, "b").unwrap().is_none());
        assert!(other.sign(b"x").is_err());
        // Removed with its keys, and the store with them.
        delete_store(&store.0).unwrap();
        assert!(!testing::key_exists(&new_key_name));
        assert!(load(&store.0, "a").unwrap().is_none());
        prune(&store.0, "a", &new).unwrap();
        delete_store(&store.0).unwrap();
    }
}
