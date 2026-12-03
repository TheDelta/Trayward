//! Randomness and hashing from Windows' own CNG (BCrypt): random bytes from the
//! system's generator, SHA-256.

use windows::Win32::Security::Cryptography::{
    BCRYPT_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, BCryptHash,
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

#[cfg(test)]
mod tests {
    #[test]
    fn hashes_and_draws_random_bytes() {
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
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
