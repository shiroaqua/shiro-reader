//! L2 cryptographic infrastructure crate for ShiroReader.
//!
//! Provides domain-separated BLAKE3 timeline chain hashing, Argon2id password hashing,
//! and stateless short-lived Bearer JWT signing and verification utilities.

pub mod error;
pub mod jwt;
pub mod password;
pub mod timeline;

pub use error::CryptoError;
pub use jwt::{
    AccessTokenClaims, JwtSigningKey, JwtVerifyingKey, sign_access_jwt, verify_access_jwt,
};
pub use password::{Argon2Params, PasswordHash, hash_password, verify_password};
pub use timeline::{
    TIMELINE_CHAIN_DOMAIN_TAG, compute_chain_step_bytes, compute_genesis_chain_hash,
    compute_next_chain_hash,
};
