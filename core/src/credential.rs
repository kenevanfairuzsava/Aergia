//! Windows DPAPI credential wrapper.
//!
//! Wraps `CryptProtectData`/`CryptUnprotectData` so the rest of the app only
//! ever sees plaintext in and opaque bytes out (or back). DPAPI ties the
//! ciphertext to the current Windows user account and machine: it cannot be
//! decrypted by a different user or on a different machine. The signature
//! here is the contract documented at `contracts/credential-vault/v1.md`;
//! it carries no UI or SQLite concerns, so callers just store/load the
//! returned bytes (e.g. in `accounts.encrypted_secret`, see `contracts/db-schema`).

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};
use windows::core::PWSTR;

#[derive(Debug)]
pub enum CredentialError {
    /// The underlying DPAPI call failed.
    Dpapi(windows::core::Error),
    /// Decryption succeeded but the plaintext bytes were not valid UTF-8.
    InvalidUtf8,
}

impl std::fmt::Display for CredentialError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CredentialError::Dpapi(e) => write!(f, "DPAPI error: {e}"),
            CredentialError::InvalidUtf8 => write!(f, "decrypted bytes were not valid UTF-8"),
        }
    }
}

impl std::error::Error for CredentialError {}

impl From<windows::core::Error> for CredentialError {
    fn from(e: windows::core::Error) -> Self {
        CredentialError::Dpapi(e)
    }
}

/// Encrypts `plaintext` for the current Windows user/machine using DPAPI.
/// The returned bytes are opaque and safe to store at rest (e.g. in
/// `accounts.encrypted_secret`).
pub fn encrypt_credential(plaintext: &str) -> Result<Vec<u8>, CredentialError> {
    unsafe {
        let data_in = CRYPT_INTEGER_BLOB {
            cbData: plaintext.len() as u32,
            pbData: plaintext.as_ptr() as *mut u8,
        };
        let mut data_out = CRYPT_INTEGER_BLOB::default();

        CryptProtectData(
            &data_in,
            PWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut data_out,
        )?;

        let bytes = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(data_out.pbData as *mut core::ffi::c_void)));
        Ok(bytes)
    }
}

/// Decrypts bytes previously produced by [`encrypt_credential`]. Fails if the
/// blob was not produced by DPAPI for this user/machine, or was tampered
/// with, or does not decode as UTF-8.
pub fn decrypt_credential(ciphertext: &[u8]) -> Result<String, CredentialError> {
    unsafe {
        let data_in = CRYPT_INTEGER_BLOB {
            cbData: ciphertext.len() as u32,
            pbData: ciphertext.as_ptr() as *mut u8,
        };
        let mut data_out = CRYPT_INTEGER_BLOB::default();

        CryptUnprotectData(
            &data_in,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut data_out,
        )?;

        let bytes = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(data_out.pbData as *mut core::ffi::c_void)));
        String::from_utf8(bytes).map_err(|_| CredentialError::InvalidUtf8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_a_realistic_password() {
        let secret = "Tr0ub4dor&3-correct-horse-battery-staple!";
        let encrypted = encrypt_credential(secret).expect("encrypt should succeed");
        assert!(
            !encrypted
                .windows(secret.len())
                .any(|w| w == secret.as_bytes()),
            "ciphertext must not contain the plaintext"
        );
        let decrypted = decrypt_credential(&encrypted).expect("decrypt should succeed");
        assert_eq!(decrypted, secret);
    }

    #[test]
    fn round_trips_empty_input() {
        let encrypted = encrypt_credential("").expect("encrypt of empty input should succeed");
        let decrypted = decrypt_credential(&encrypted).expect("decrypt should succeed");
        assert_eq!(decrypted, "");
    }

    #[test]
    fn rejects_a_tampered_blob() {
        let secret = "a-perfectly-normal-password";
        let mut encrypted = encrypt_credential(secret).expect("encrypt should succeed");
        let last = encrypted.len() - 1;
        encrypted[last] ^= 0xFF;
        assert!(decrypt_credential(&encrypted).is_err());
    }
}
