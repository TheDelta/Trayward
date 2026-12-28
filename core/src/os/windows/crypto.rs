//! Randomness and hashing from Windows' own CNG (BCrypt): random bytes from the
//! system's generator, SHA-256, and whether an ECDSA signature is right.

use windows::Win32::Security::Cryptography::{
    BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALG_HANDLE, BCRYPT_ECDSA_PUBLIC_P256_MAGIC, BCRYPT_FLAGS,
    BCRYPT_KEY_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptDestroyKey, BCryptGenRandom,
    BCryptHash, BCryptImportKeyPair, BCryptVerifySignature,
};

/// Fills `out` with random bytes from the system's generator (fit for keys).
pub fn random(out: &mut [u8]) -> Result<(), String> {
    // SAFETY: the buffer is ours and passed with its length; the system's generator needs no handle.
    let status = unsafe { BCryptGenRandom(None, out, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_ok() { Ok(()) } else { Err(format!("no random bytes ({:#x})", status.0)) }
}

/// The SHA-256 hash of `data`.
pub fn sha256(data: &[u8]) -> Result<[u8; 32], String> {
    let mut out = [0u8; 32];
    // SAFETY: input and output are live slices passed with their lengths; the pseudo
    // handle of SHA-256 needs no opening or closing.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    if status.is_ok() { Ok(out) } else { Err(format!("no hash ({:#x})", status.0)) }
}

/// Whether `signature` (ECDSA P-256, `r` and `s`) of `data`'s SHA-256 hash was made with the
/// private half of `key` (an uncompressed point).
pub fn verify(key: &[u8; 65], data: &[u8], signature: &[u8; 64]) -> Result<bool, String> {
    let hash = sha256(data)?;
    // A BCRYPT_ECCKEY_BLOB (what it is, the size of a coordinate), then x and y.
    let mut blob = BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes().to_vec();
    blob.extend(32u32.to_le_bytes());
    blob.extend(key.iter().skip(1));
    let mut handle = BCRYPT_KEY_HANDLE::default();
    // SAFETY: the blob is laid out as its type says and passed with its length; the pseudo handle
    // of ECDSA P-256 needs no opening or closing.
    let status = unsafe {
        BCryptImportKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, None, BCRYPT_ECCPUBLIC_BLOB, &mut handle, &blob, 0)
    };
    if status.is_err() {
        return Err(format!("not a public key ({:#x})", status.0));
    }
    // SAFETY: the key just imported, live slices with their lengths; destroyed once, right after.
    let status = unsafe {
        let status = BCryptVerifySignature(handle, None, &hash, signature, BCRYPT_FLAGS(0));
        let _ = BCryptDestroyKey(handle);
        status
    };
    Ok(status.is_ok())
}

#[cfg(test)]
mod tests {
    #[test]
    fn hashes_and_draws_random_bytes() {
        let hex = crate::os::hex;
        assert_eq!(
            hex(&super::sha256(b"abc").unwrap()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
        super::random(&mut a).unwrap();
        super::random(&mut b).unwrap();
        assert_ne!(a, b);
        super::random(&mut []).unwrap();
    }
}
