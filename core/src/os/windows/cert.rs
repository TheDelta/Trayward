//! A certificate Trayward makes itself, for a TLS server: an ECDSA P-256 key made by
//! Windows' own key storage provider (CNG, kept with the user's profile and protected
//! by their login) that can't be exported, and a certificate signed with it, kept in
//! a certificate store of the current user's own (not "Personal"). The store's name is
//! the caller's, so tests use one of their own and remove it afterwards.

// cspell:ignore pwsz

use crate::os::CertTemplate;
use schannel::RawPointer;
use schannel::cert_context::CertContext;
use schannel::cert_store::{CertAdd, CertStore};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, SYSTEMTIME};
use windows::Win32::Security::Cryptography::{
    BCRYPT_ECDSA_P256_ALGORITHM, CERT_CONTEXT, CERT_CREATE_SELFSIGN_FLAGS, CERT_EXTENSION, CERT_EXTENSIONS,
    CERT_KEY_PROV_INFO_PROP_ID, CERT_KEY_SPEC, CERT_OPEN_STORE_FLAGS, CERT_QUERY_ENCODING_TYPE, CERT_STORE_DELETE_FLAG,
    CERT_STORE_OPEN_EXISTING_FLAG, CERT_STORE_PROV_SYSTEM_W, CERT_SYSTEM_STORE_CURRENT_USER,
    CRYPT_ALGORITHM_IDENTIFIER, CRYPT_INTEGER_BLOB, CRYPT_KEY_FLAGS, CRYPT_KEY_PROV_INFO,
    CertCreateSelfSignCertificate, CertGetCertificateContextProperty, CertOpenStore, CertUnregisterSystemStore,
    MS_KEY_STORAGE_PROVIDER, NCRYPT_EXPORT_POLICY_PROPERTY, NCRYPT_FLAGS, NCRYPT_HANDLE, NCRYPT_KEY_HANDLE,
    NCRYPT_PROV_HANDLE, NCRYPT_SILENT_FLAG, NCryptCreatePersistedKey, NCryptDeleteKey, NCryptFinalizeKey,
    NCryptFreeObject, NCryptOpenKey, NCryptOpenStorageProvider, NCryptSetProperty, szOID_ECDSA_SHA256,
};
use windows::Win32::System::Time::FileTimeToSystemTime;
use windows::core::{HSTRING, PSTR, PWSTR};

/// A certificate in the store, with a key that can be used.
pub struct Stored {
    context: CertContext,
    not_after: i64,
}

impl Stored {
    /// The certificate as DER (what the TLS handshake sends).
    pub fn der(&self) -> &[u8] {
        self.context.to_der()
    }

    /// Until when it is valid (unix seconds).
    pub fn not_after(&self) -> i64 {
        self.not_after
    }

    /// The value (DER) of its extension `oid` (dotted), if it has one.
    pub fn extension(&self, oid: &str) -> Option<Vec<u8>> {
        // SAFETY: the context is valid while `self` holds it; its info and extensions
        // are read within their counts.
        unsafe {
            let info = (*raw(&self.context)).pCertInfo.as_ref()?;
            if info.rgExtension.is_null() {
                return None;
            }
            let all = std::slice::from_raw_parts(info.rgExtension, info.cExtension as usize);
            let found = all.iter().find(|e| !e.pszObjId.is_null() && e.pszObjId.to_string().is_ok_and(|o| o == oid))?;
            let value = found.Value;
            if value.pbData.is_null() {
                return Some(Vec::new());
            }
            Some(std::slice::from_raw_parts(value.pbData, value.cbData as usize).to_vec())
        }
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

/// The newest certificate in `store` that has a usable key; `None` if there's none
/// (or no such store).
pub fn load(store: &str) -> Result<Option<Stored>, String> {
    let Some(opened) = open(store, false)? else { return Ok(None) };
    let mut best: Option<Stored> = None;
    for cert in opened.certs() {
        if key_name(&cert).and_then(|name| open_key(&name)).is_none() {
            continue;
        }
        let not_after = not_after(&cert);
        if best.as_ref().is_none_or(|b| not_after > b.not_after) {
            best = Some(Stored { context: cert, not_after });
        }
    }
    Ok(best)
}

/// Makes a key and a certificate from `template` and keeps them in `store` (made if
/// it isn't there).
pub fn create(store: &str, template: &CertTemplate) -> Result<Stored, String> {
    let opened = open(store, true)?.ok_or("no certificate store")?;
    let mut suffix = [0u8; 8];
    super::crypto::random(&mut suffix)?;
    let key_name = format!("{} {}", template.name, suffix.iter().map(|b| format!("{b:02x}")).collect::<String>());
    if let Err(e) = make(&opened, &key_name, template) {
        delete_key(&key_name);
        return Err(e);
    }
    drop(opened);
    // Read back from the store: what it keeps (the key's name), nothing held only in memory.
    load(store)?.ok_or_else(|| "the certificate wasn't kept".into())
}

/// The key, the certificate, and the certificate kept in `store`.
fn make(store: &CertStore, key_name: &str, template: &CertTemplate) -> Result<(), String> {
    let provider = Provider::open()?;
    let mut handle = NCRYPT_KEY_HANDLE::default();
    let name = HSTRING::from(key_name);
    // SAFETY: a provider handle that is open, an out-pointer to a live handle; the key
    // made is closed by `Key`.
    unsafe {
        NCryptCreatePersistedKey(
            provider.0,
            &mut handle,
            BCRYPT_ECDSA_P256_ALGORITHM,
            &name,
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
    // SAFETY: the key is open; finalizing makes and keeps it.
    unsafe { NCryptFinalizeKey(key.0, NCRYPT_SILENT_FLAG) }.map_err(|e| e.message())?;

    let mut subject = template.subject.clone();
    let subject_blob = blob(&mut subject);
    let mut container: Vec<u16> = key_name.encode_utf16().chain([0]).collect();
    // SAFETY: a constant, NUL-terminated wide string.
    let mut provider_name: Vec<u16> = unsafe { MS_KEY_STORAGE_PROVIDER.as_wide() }.iter().copied().chain([0]).collect();
    // Where the key is (provider type 0: a CNG key storage provider), kept with the
    // certificate: how SChannel finds the key.
    let prov_info = CRYPT_KEY_PROV_INFO {
        pwszContainerName: PWSTR(container.as_mut_ptr()),
        pwszProvName: PWSTR(provider_name.as_mut_ptr()),
        dwProvType: 0,
        dwFlags: CRYPT_KEY_FLAGS(0),
        cProvParam: 0,
        rgProvParam: std::ptr::null_mut(),
        dwKeySpec: 0,
    };
    let algorithm =
        CRYPT_ALGORITHM_IDENTIFIER { pszObjId: PSTR(szOID_ECDSA_SHA256.0.cast_mut()), ..Default::default() };
    let mut object_ids: Vec<Vec<u8>> =
        template.extensions.iter().map(|(oid, ..)| oid.bytes().chain([0]).collect()).collect();
    let mut values: Vec<Vec<u8>> = template.extensions.iter().map(|(_, _, value)| value.clone()).collect();
    let mut extensions: Vec<CERT_EXTENSION> = object_ids
        .iter_mut()
        .zip(values.iter_mut())
        .zip(&template.extensions)
        .map(|((oid, value), (_, critical, _))| CERT_EXTENSION {
            pszObjId: PSTR(oid.as_mut_ptr()),
            fCritical: (*critical).into(),
            Value: blob(value),
        })
        .collect();
    let all = CERT_EXTENSIONS { cExtension: extensions.len() as u32, rgExtension: extensions.as_mut_ptr() };
    let (start, end) = (system_time(template.not_before)?, system_time(template.not_after)?);
    // SAFETY: every pointer points into a buffer above that lives until the call
    // returns; the certificate made is owned by `CertContext` (freed on drop).
    let made = unsafe {
        CertCreateSelfSignCertificate(
            Some(windows::Win32::Security::Cryptography::HCRYPTPROV_OR_NCRYPT_KEY_HANDLE(key.0.0)),
            &subject_blob,
            CERT_CREATE_SELFSIGN_FLAGS(0),
            Some(&prov_info),
            Some(&algorithm),
            Some(&start),
            Some(&end),
            Some(&all),
        )
    };
    if made.is_null() {
        return Err(windows::core::Error::from_thread().message());
    }
    // SAFETY: a certificate context Windows just made, owned from here on.
    let cert = unsafe { CertContext::from_ptr(made.cast()) };
    let mut store = store.clone();
    let kept = store.add_cert(&cert, CertAdd::ReplaceExisting).map_err(|e| e.to_string())?;
    kept.set_friendly_name(&template.name).map_err(|e| e.to_string())?;
    Ok(())
}

/// Removes every certificate in `store` with its key, then the store itself. Nothing
/// there is fine.
pub fn delete(store: &str) -> Result<(), String> {
    if let Some(opened) = open(store, false)? {
        for cert in opened.certs() {
            if let Some(name) = key_name(&cert) {
                delete_key(&name);
            }
            cert.delete().map_err(|e| e.to_string())?;
        }
    }
    let name: Vec<u16> = store.encode_utf16().chain([0]).collect();
    // SAFETY: a NUL-terminated name that lives until the call returns.
    let _ = unsafe {
        CertUnregisterSystemStore(name.as_ptr().cast(), CERT_SYSTEM_STORE_CURRENT_USER | CERT_STORE_DELETE_FLAG.0)
    };
    Ok(())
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

/// The name of `cert`'s key, if it's a key of the provider Trayward makes them with.
fn key_name(cert: &CertContext) -> Option<String> {
    let context = raw(cert);
    let mut size = 0u32;
    // SAFETY: first the size, then the property into an aligned buffer of that size.
    unsafe {
        CertGetCertificateContextProperty(context, CERT_KEY_PROV_INFO_PROP_ID, None, &mut size).ok()?;
        if (size as usize) < std::mem::size_of::<CRYPT_KEY_PROV_INFO>() {
            return None;
        }
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        CertGetCertificateContextProperty(
            context,
            CERT_KEY_PROV_INFO_PROP_ID,
            Some(buf.as_mut_ptr().cast()),
            &mut size,
        )
        .ok()?;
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

/// Removes the key `name`, if it's there.
fn delete_key(name: &str) {
    if let Some(key) = open_key(name) {
        // SAFETY: an open key; when deleted, its handle is freed too, so it isn't freed again.
        if unsafe { NCryptDeleteKey(key.0, NCRYPT_SILENT_FLAG.0) }.is_ok() {
            std::mem::forget(key);
        }
    }
}

/// A blob pointing into `data` (which must outlive it).
fn blob(data: &mut [u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_mut_ptr() }
}

/// `unix` (seconds) as a SYSTEMTIME in UTC.
fn system_time(unix: i64) -> Result<SYSTEMTIME, String> {
    let ft = super::filetime(unix);
    let mut out = SYSTEMTIME::default();
    // SAFETY: pointers to live values.
    unsafe { FileTimeToSystemTime(&ft, &mut out) }.map_err(|e| e.message())?;
    Ok(out)
}

/// For tests here and of the web companion's server.
#[cfg(test)]
pub(crate) mod testing {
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
            let _ = super::delete(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::TestStore;
    use super::*;

    fn template(name: &str) -> CertTemplate {
        // CN=Trayward test, and a subject alternative name: DNS localhost.
        let subject = b"\x30\x18\x31\x16\x30\x14\x06\x03\x55\x04\x03\x0c\x0dTrayward test".to_vec();
        let san = b"\x30\x0b\x82\x09localhost".to_vec();
        let now = crate::os::now_ms() / 1000;
        CertTemplate {
            subject,
            extensions: vec![("2.5.29.17", false, san)],
            not_before: now - 3600,
            not_after: now + 86_400,
            name: name.into(),
        }
    }

    #[test]
    fn makes_finds_and_removes_a_certificate() {
        let store = TestStore::new("cert");
        assert!(load(&store.0).unwrap().is_none(), "no store yet");
        let made = create(&store.0, &template("Trayward test certificate")).unwrap();
        assert!(made.der().starts_with(&[0x30]));
        let now = crate::os::now_ms() / 1000;
        assert!((made.not_after() - (now + 86_400)).abs() < 5, "{}", made.not_after());
        assert_eq!(made.extension("2.5.29.17").unwrap(), b"\x30\x0b\x82\x09localhost");
        assert!(made.extension("2.5.29.19").is_none());
        let key = key_name(made.context()).unwrap();
        assert!(key.starts_with("Trayward test certificate "), "{key}");
        assert!(open_key(&key).is_some());
        // Found again, the same one.
        let found = load(&store.0).unwrap().unwrap();
        assert_eq!(found.der(), made.der());
        // A second one: the newer wins.
        let mut later = template("Trayward test certificate");
        later.not_after += 86_400;
        let newer = create(&store.0, &later).unwrap();
        assert_eq!(load(&store.0).unwrap().unwrap().der(), newer.der());
        let second = key_name(newer.context()).unwrap();
        // Removed with its keys, and the store with them.
        delete(&store.0).unwrap();
        assert!(open_key(&key).is_none() && open_key(&second).is_none());
        assert!(load(&store.0).unwrap().is_none());
        delete(&store.0).unwrap();
    }

    #[test]
    fn a_certificate_whose_key_is_gone_is_not_used() {
        let store = TestStore::new("lost key");
        let made = create(&store.0, &template("Trayward test lost key")).unwrap();
        delete_key(&key_name(made.context()).unwrap());
        assert!(load(&store.0).unwrap().is_none());
    }

    #[test]
    fn a_bad_template_leaves_no_key_behind() {
        let store = TestStore::new("bad");
        let mut bad = template("Trayward test bad");
        bad.subject = vec![0xff];
        assert!(create(&store.0, &bad).is_err());
        assert!(load(&store.0).unwrap().is_none());
        assert_eq!(system_time(0).unwrap().wYear, 1970);
    }
}
