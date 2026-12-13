//! Argon2id password hashing and verification contracts.

use std::fmt;
use std::num::NonZeroU32;

use crate::CryptoError;

/// Validated Argon2id PHC password hash string with redacted debug formatting.
#[derive(Clone, PartialEq, Eq)]
pub struct PasswordHash(String);

impl PasswordHash {
    /// Parses and validates a stored Argon2id PHC string.
    ///
    /// # Errors
    ///
    /// Returns [`CryptoError::InvalidPasswordHashFormat`] when `phc` is not a valid
    /// Argon2id PHC string.
    pub fn parse(phc: String) -> Result<Self, CryptoError> {
        let _ = (phc, argon2::Argon2::default);
        todo!()
    }

    /// Borrows the underlying PHC string representation.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the wrapper and returns the underlying PHC string.
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Debug for PasswordHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PasswordHash(<redacted>)")
    }
}

/// Non-zero Argon2id cost parameters for password hashing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Argon2Params {
    /// Memory cost in kibibytes (KiB).
    pub memory_kib: NonZeroU32,
    /// Number of Argon2id iterations (time cost).
    pub iterations: NonZeroU32,
    /// Degree of parallelism (lanes).
    pub parallelism: NonZeroU32,
}

/// Hashes a plaintext password using Argon2id with the supplied cost parameters.
///
/// # Errors
///
/// Returns [`CryptoError::PasswordHashFailed`] if Argon2id hashing fails.
pub fn hash_password(plain: &str, params: &Argon2Params) -> Result<PasswordHash, CryptoError> {
    let _ = (plain, params);
    todo!()
}

/// Verifies a plaintext password against a stored Argon2id PHC password hash.
///
/// # Errors
///
/// Returns [`CryptoError::PasswordVerificationFailed`] when the password does not match,
/// or [`CryptoError::InvalidPasswordHashFormat`] if the stored PHC string is malformed.
pub fn verify_password(plain: &str, stored: &PasswordHash) -> Result<(), CryptoError> {
    let _ = (plain, stored);
    todo!()
}
