//! Argon2id password hashing and verification contracts.

use std::fmt;
use std::num::NonZeroU32;

use argon2::{
    Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version,
    password_hash::{Error as PasswordHashError, phc::PasswordHash as PhcPasswordHash},
};

use crate::CryptoError;

fn parse_argon2id_phc(phc: &str) -> Result<PhcPasswordHash, CryptoError> {
    let parsed = PhcPasswordHash::new(phc).map_err(|_| CryptoError::InvalidPasswordHashFormat)?;
    let algorithm = Algorithm::try_from(parsed.algorithm.as_str())
        .map_err(|_| CryptoError::InvalidPasswordHashFormat)?;
    if algorithm != Algorithm::Argon2id {
        return Err(CryptoError::InvalidPasswordHashFormat);
    }
    if let Some(version) = parsed.version {
        Version::try_from(version).map_err(|_| CryptoError::InvalidPasswordHashFormat)?;
    }
    Params::try_from(&parsed).map_err(|_| CryptoError::InvalidPasswordHashFormat)?;
    if parsed.salt.is_none() || parsed.hash.is_none() {
        return Err(CryptoError::InvalidPasswordHashFormat);
    }
    Ok(parsed)
}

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
        parse_argon2id_phc(&phc)?;
        Ok(Self(phc))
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
    let argon2_params = Params::new(
        params.memory_kib.get(),
        params.iterations.get(),
        params.parallelism.get(),
        None,
    )
    .map_err(|err| CryptoError::PasswordHashFailed {
        reason: err.to_string(),
    })?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, argon2_params);
    let phc = argon2
        .hash_password(plain.as_bytes())
        .map_err(|err| CryptoError::PasswordHashFailed {
            reason: err.to_string(),
        })?;
    Ok(PasswordHash(phc.to_string()))
}

/// Verifies a plaintext password against a stored Argon2id PHC password hash.
///
/// # Errors
///
/// Returns [`CryptoError::PasswordVerificationFailed`] when the password does not match,
/// or [`CryptoError::InvalidPasswordHashFormat`] if the stored PHC string is malformed.
pub fn verify_password(plain: &str, stored: &PasswordHash) -> Result<(), CryptoError> {
    let parsed = parse_argon2id_phc(stored.as_str())?;
    match Argon2::default().verify_password(plain.as_bytes(), &parsed) {
        Ok(()) => Ok(()),
        Err(PasswordHashError::PasswordInvalid) => Err(CryptoError::PasswordVerificationFailed),
        Err(_) => Err(CryptoError::InvalidPasswordHashFormat),
    }
}
