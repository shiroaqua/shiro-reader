//! Stateless short-lived Bearer JWT key wrappers, claims, and signing/verification contracts.

use std::fmt;

use domain::Timestamp;
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, decode_header, encode};
use protocol::{DeviceId, ServerId, SessionId, UserId};
use serde::{Deserialize, Serialize};

use crate::CryptoError;

/// Private JWT signing key material with length validation and redacted debug formatting.
#[derive(Clone)]
pub struct JwtSigningKey {
    bytes: Vec<u8>,
}

impl JwtSigningKey {
    /// Minimum accepted byte length for JWT signing key material.
    pub const MIN_KEY_LEN: usize = 32;

    /// Constructs a signing key from raw bytes after enforcing [`Self::MIN_KEY_LEN`].
    ///
    /// # Errors
    ///
    /// Returns [`CryptoError::InvalidKeyLength`] when `bytes.len() < Self::MIN_KEY_LEN`.
    pub fn try_from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
        if bytes.len() < Self::MIN_KEY_LEN {
            return Err(CryptoError::InvalidKeyLength {
                min: Self::MIN_KEY_LEN,
                actual: bytes.len(),
            });
        }
        Ok(Self {
            bytes: bytes.to_vec(),
        })
    }

    /// Constructs a signing key from a fixed 32-byte array.
    #[must_use]
    pub fn from_bytes_32(bytes: [u8; 32]) -> Self {
        Self {
            bytes: bytes.to_vec(),
        }
    }

    /// Borrows the raw signing key bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl fmt::Debug for JwtSigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JwtSigningKey(<redacted>)")
    }
}

/// Private JWT verification key material with redacted debug formatting.
#[derive(Clone)]
pub struct JwtVerifyingKey {
    bytes: Vec<u8>,
}

impl JwtVerifyingKey {
    /// Constructs a verifying key from raw bytes.
    ///
    /// # Errors
    ///
    /// Returns [`CryptoError::InvalidKeyLength`] when the key material is invalid.
    pub fn try_from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
        if bytes.len() < JwtSigningKey::MIN_KEY_LEN {
            return Err(CryptoError::InvalidKeyLength {
                min: JwtSigningKey::MIN_KEY_LEN,
                actual: bytes.len(),
            });
        }
        Ok(Self {
            bytes: bytes.to_vec(),
        })
    }

    /// Constructs a verifying key from a fixed 32-byte array.
    #[must_use]
    pub fn from_bytes_32(bytes: [u8; 32]) -> Self {
        Self {
            bytes: bytes.to_vec(),
        }
    }

    /// Borrows the raw verifying key bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl fmt::Debug for JwtVerifyingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JwtVerifyingKey(<redacted>)")
    }
}

/// Strongly typed claims carried by a stateless short-lived Bearer access JWT.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessTokenClaims {
    /// Issuing server identity.
    pub server_id: ServerId,
    /// Authenticated user identity.
    pub user_id: UserId,
    /// Bound client device identity.
    pub device_id: DeviceId,
    /// Session identity associated with the access token.
    pub session_id: SessionId,
    /// Token issuance timestamp.
    pub issued_at: Timestamp,
    /// Token expiration timestamp.
    pub expires_at: Timestamp,
}

/// Signs [`AccessTokenClaims`] into a compact Bearer JWT string.
///
/// # Errors
///
/// Returns [`CryptoError::JwtSignFailed`] when signing fails.
pub fn sign_access_jwt(
    claims: &AccessTokenClaims,
    key: &JwtSigningKey,
) -> Result<String, CryptoError> {
    let encoding_key =
        EncodingKey::from_secret(key.as_bytes()).map_err(|err| CryptoError::JwtSignFailed {
            reason: err.to_string(),
        })?;
    let header = Header::new(Algorithm::HS256);
    encode(&header, claims, &encoding_key).map_err(|err| CryptoError::JwtSignFailed {
        reason: err.to_string(),
    })
}

/// Verifies a compact Bearer JWT string against `key` and checks expiration at `now`.
///
/// # Errors
///
/// Returns [`CryptoError::JwtExpired`] if the token has expired at `now`, or
/// [`CryptoError::JwtInvalid`] if the token is malformed or signature verification fails.
pub fn verify_access_jwt(
    token: &str,
    key: &JwtVerifyingKey,
    now: Timestamp,
) -> Result<AccessTokenClaims, CryptoError> {
    let header = decode_header(token).map_err(|_| CryptoError::JwtInvalid)?;
    if header.alg != Algorithm::HS256 {
        return Err(CryptoError::JwtInvalid);
    }

    let decoding_key =
        DecodingKey::from_secret(key.as_bytes()).map_err(|_| CryptoError::JwtInvalid)?;
    let mut validation = Validation::new(Algorithm::HS256);
    validation.validate_exp = false;
    validation.validate_nbf = false;
    validation.validate_aud = false;
    validation.required_spec_claims.clear();

    let token_data = decode::<AccessTokenClaims>(token, &decoding_key, &validation)
        .map_err(|_| CryptoError::JwtInvalid)?;
    if token_data.header.alg != Algorithm::HS256 {
        return Err(CryptoError::JwtInvalid);
    }
    if now >= token_data.claims.expires_at {
        return Err(CryptoError::JwtExpired);
    }

    Ok(token_data.claims)
}
