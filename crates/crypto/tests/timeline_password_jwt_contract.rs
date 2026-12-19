//! Contract tests for `crypto` timeline domain separation, Argon2id password hashing,
//! stateless Bearer JWT bounds, and `CatalogMappedError` coverage.

use std::num::NonZeroU32;

use crypto::{
    AccessTokenClaims, Argon2Params, CryptoError, JwtSigningKey, JwtVerifyingKey, PasswordHash,
    TIMELINE_CHAIN_DOMAIN_TAG, compute_chain_step_bytes, compute_genesis_chain_hash,
    compute_next_chain_hash, hash_password, sign_access_jwt, verify_access_jwt, verify_password,
};
use domain::Timestamp;
use error_catalog::{CatalogMappedError, ErrorCode};
use protocol::{CommandId, DeviceId, NonZeroServerSeq, ServerId, SessionId, UserId};
use uuid::Uuid;

fn sample_claims() -> AccessTokenClaims {
    AccessTokenClaims {
        server_id: ServerId::from(Uuid::from_u128(0x0001)),
        user_id: UserId::from(Uuid::from_u128(0x0002)),
        device_id: DeviceId::from(Uuid::from_u128(0x0003)),
        session_id: SessionId::from(Uuid::from_u128(0x0004)),
        issued_at: Timestamp::from_millis(1_700_000_000_000),
        expires_at: Timestamp::from_millis(1_700_000_900_000),
    }
}

#[test]
fn timeline_domain_tag_and_genesis_chain_hash_domain_separation() {
    assert!(!TIMELINE_CHAIN_DOMAIN_TAG.is_empty());
    assert_eq!(crypto::timeline::TIMELINE_CHAIN_DOMAIN_TAG, b"shiro-timeline-chain");
    assert_eq!(TIMELINE_CHAIN_DOMAIN_TAG, b"shiro-timeline-chain");
    assert_ne!(TIMELINE_CHAIN_DOMAIN_TAG, b"shiro-book-v1");

    let s1 = ServerId::from(Uuid::from_u128(0x1001));
    let s2 = ServerId::from(Uuid::from_u128(0x1002));
    let u1 = UserId::from(Uuid::from_u128(0x2001));
    let u2 = UserId::from(Uuid::from_u128(0x2002));

    let g_s1_u1 = compute_genesis_chain_hash(s1, u1);
    assert_eq!(g_s1_u1, compute_genesis_chain_hash(s1, u1));
    assert_ne!(g_s1_u1, compute_genesis_chain_hash(s2, u1));
    assert_ne!(g_s1_u1, compute_genesis_chain_hash(s1, u2));

    // Swapping UUID values between server_id and user_id MUST NOT collide.
    let swapped_s = ServerId::from(u1.into_inner());
    let swapped_u = UserId::from(s1.into_inner());
    assert_ne!(g_s1_u1, compute_genesis_chain_hash(swapped_s, swapped_u));

    // Exact Rule G-5(1): BLAKE3(TIMELINE_CHAIN_DOMAIN_TAG || server_id || user_id).
    let mut expected = blake3::Hasher::new();
    expected.update(TIMELINE_CHAIN_DOMAIN_TAG);
    expected.update(s1.into_inner().as_bytes());
    expected.update(u1.into_inner().as_bytes());
    assert_eq!(g_s1_u1.as_bytes(), expected.finalize().as_bytes());

    // Strict domain separation vs untagged BLAKE3 and `.book` container domain tag.
    let mut untagged = blake3::Hasher::new();
    untagged.update(s1.into_inner().as_bytes());
    untagged.update(u1.into_inner().as_bytes());
    assert_ne!(g_s1_u1.as_bytes(), untagged.finalize().as_bytes());

    let mut book_domain = blake3::Hasher::new();
    book_domain.update(b"shiro-book-v1");
    book_domain.update(s1.into_inner().as_bytes());
    book_domain.update(u1.into_inner().as_bytes());
    assert_ne!(g_s1_u1.as_bytes(), book_domain.finalize().as_bytes());
}

#[test]
fn timeline_chain_step_bytes_sensitivity_and_single_bit_flips() {
    let s1 = ServerId::from(Uuid::from_u128(0x1001));
    let s2 = ServerId::from(Uuid::from_u128(0x1002));
    let u1 = UserId::from(Uuid::from_u128(0x2001));
    let g0 = compute_genesis_chain_hash(s1, u1);
    let g_alt = compute_genesis_chain_hash(s2, u1);

    let seq1 = 1u64.to_be_bytes();
    let ev1 = CommandId::from(Uuid::from_u128(0x3001));
    let ev2 = CommandId::from(Uuid::from_u128(0x3002));
    let ev1_bit_flip = CommandId::from(Uuid::from_u128(0x3001 ^ 1));
    let payload = b"{\"cmd\":1}";

    let h1 = compute_chain_step_bytes(g0, seq1, ev1, payload);
    assert_eq!(h1, compute_chain_step_bytes(g0, seq1, ev1, payload));

    // Exact Rule G-5(1) step: BLAKE3(prev || server_seq_be || event_id || canonical_envelope_bytes).
    let mut expected_step = blake3::Hasher::new();
    expected_step.update(g0.as_bytes());
    expected_step.update(&seq1);
    expected_step.update(ev1.into_inner().as_bytes());
    expected_step.update(payload);
    assert_eq!(h1.as_bytes(), expected_step.finalize().as_bytes());

    // Sensitivity to `prev`, `server_seq_be`, `event_id`, and `canonical_envelope_bytes`.
    assert_ne!(h1, compute_chain_step_bytes(h1, seq1, ev1, payload));
    assert_ne!(h1, compute_chain_step_bytes(g_alt, seq1, ev1, payload));
    assert_ne!(h1, compute_chain_step_bytes(g0, 2u64.to_be_bytes(), ev1, payload));
    assert_ne!(h1, compute_chain_step_bytes(g0, (1u64 ^ 1u64).to_be_bytes(), ev1, payload));
    assert_ne!(h1, compute_chain_step_bytes(g0, (1u64 ^ (1u64 << 63)).to_be_bytes(), ev1, payload));
    assert_ne!(h1, compute_chain_step_bytes(g0, seq1, ev2, payload));
    assert_ne!(h1, compute_chain_step_bytes(g0, seq1, ev1_bit_flip, payload));
    assert_ne!(h1, compute_chain_step_bytes(g0, seq1, ev1, b"{\"cmd\":2}"));
    assert_ne!(h1, compute_chain_step_bytes(g0, seq1, ev1, b""));

    let mut first_bit_flip = *payload;
    first_bit_flip[0] ^= 0x01;
    assert_ne!(h1, compute_chain_step_bytes(g0, seq1, ev1, &first_bit_flip));

    let mut last_bit_flip = *payload;
    let last_idx = last_bit_flip.len() - 1;
    last_bit_flip[last_idx] ^= 0x80;
    assert_ne!(h1, compute_chain_step_bytes(g0, seq1, ev1, &last_bit_flip));

    let h2 = compute_chain_step_bytes(h1, 2u64.to_be_bytes(), ev2, payload);
    assert_ne!(h2, h1);
    assert_ne!(h2, compute_chain_step_bytes(g0, 2u64.to_be_bytes(), ev2, payload));
}

#[test]
fn compute_next_chain_hash_matches_step_bytes_across_seq_boundaries() {
    let sid = ServerId::from(Uuid::from_u128(10));
    let uid = UserId::from(Uuid::from_u128(20));
    let ev1 = CommandId::from(Uuid::from_u128(30));
    let ev2 = CommandId::from(Uuid::from_u128(31));
    let g0 = compute_genesis_chain_hash(sid, uid);
    let s1 = NonZeroServerSeq::try_new(1).unwrap();
    let s2 = NonZeroServerSeq::try_new(2).unwrap();
    let h1 = compute_next_chain_hash(g0, s1, ev1, b"canonical-bytes");
    let h2 = compute_next_chain_hash(h1, s2, ev2, b"canonical-bytes-2");

    assert_eq!(
        h1,
        crypto::timeline::compute_chain_step_bytes(g0, 1u64.to_be_bytes(), ev1, b"canonical-bytes")
    );
    assert_eq!(
        h2,
        crypto::timeline::compute_chain_step_bytes(h1, 2u64.to_be_bytes(), ev2, b"canonical-bytes-2")
    );
    assert_ne!(h1, g0);
    assert_ne!(h2, h1);

    let s_max = NonZeroServerSeq::try_new(u64::MAX).unwrap();
    let h_max = compute_next_chain_hash(h2, s_max, ev2, b"canonical-max");
    assert_eq!(
        h_max,
        crypto::timeline::compute_chain_step_bytes(h2, u64::MAX.to_be_bytes(), ev2, b"canonical-max")
    );
    assert_ne!(h_max, h2);
}

#[test]
fn argon2_password_hash_verify_parse_and_debug_redaction() {
    let params = Argon2Params {
        memory_kib: NonZeroU32::new(8 * 1024).expect("non-zero memory_kib"),
        iterations: NonZeroU32::new(1).expect("non-zero iterations"),
        parallelism: NonZeroU32::new(1).expect("non-zero parallelism"),
    };
    let phc = hash_password("correct-horse-battery-staple", &params)
        .expect("Argon2id hashing should succeed");
    assert!(phc.as_str().starts_with("$argon2id$"));

    let phc_second = hash_password("correct-horse-battery-staple", &params)
        .expect("second Argon2id hash should succeed");
    assert_ne!(phc, phc_second);
    assert_eq!(verify_password("correct-horse-battery-staple", &phc), Ok(()));
    assert_eq!(verify_password("correct-horse-battery-staple", &phc_second), Ok(()));
    assert_eq!(verify_password("wrong-password", &phc), Err(CryptoError::PasswordVerificationFailed));
    assert_eq!(verify_password("", &phc), Err(CryptoError::PasswordVerificationFailed));

    let reparsed = PasswordHash::parse(phc.clone().into_inner()).expect("valid PHC should parse");
    assert_eq!(reparsed, phc);
    assert_eq!(verify_password("correct-horse-battery-staple", &reparsed), Ok(()));

    let non_argon2id = phc.as_str().replacen("$argon2id$", "$argon2i$", 1);
    for invalid in [
        String::new(),
        "not-a-valid-phc".to_owned(),
        "$argon2id$v=19$m=8192,t=1,p=1$corrupted".to_owned(),
        non_argon2id,
    ] {
        assert_eq!(PasswordHash::parse(invalid), Err(CryptoError::InvalidPasswordHashFormat));
    }

    let dbg = format!("{phc:?}");
    assert_eq!(dbg, "PasswordHash(<redacted>)");
    assert!(dbg.contains("<redacted>"));
    assert!(!dbg.contains(phc.as_str()));
    assert!(!dbg.contains("$argon2id$"));
}

#[test]
fn jwt_key_length_bounds_and_debug_redaction() {
    assert_eq!(JwtSigningKey::MIN_KEY_LEN, 32);

    for short_len in [0usize, 1, 31] {
        let short_bytes = vec![0xABu8; short_len];
        let expected_err = CryptoError::InvalidKeyLength { min: 32, actual: short_len };
        assert_eq!(JwtSigningKey::try_from_bytes(&short_bytes).unwrap_err(), expected_err);
        assert_eq!(JwtVerifyingKey::try_from_bytes(&short_bytes).unwrap_err(), expected_err);
    }

    let key32 = [0x42u8; 32];
    let sign_key = JwtSigningKey::try_from_bytes(&key32).expect("32-byte signing key is valid");
    let verify_key = JwtVerifyingKey::try_from_bytes(&key32).expect("32-byte verifying key is valid");
    assert_eq!(sign_key.as_bytes(), &key32);
    assert_eq!(verify_key.as_bytes(), &key32);

    let key64 = [0x5Au8; 64];
    assert!(JwtSigningKey::try_from_bytes(&key64).is_ok());
    assert!(JwtVerifyingKey::try_from_bytes(&key64).is_ok());

    let sign_dbg = format!("{sign_key:?}");
    let verify_dbg = format!("{verify_key:?}");
    assert_eq!(sign_dbg, "JwtSigningKey(<redacted>)");
    assert_eq!(verify_dbg, "JwtVerifyingKey(<redacted>)");
    assert!(sign_dbg.contains("<redacted>"));
    assert!(verify_dbg.contains("<redacted>"));
    assert!(!sign_dbg.contains("66"));
    assert!(!verify_dbg.contains("66"));
}

#[test]
fn jwt_sign_verify_expiry_bounds_wrong_key_and_tamper() {
    let key_bytes = [0x42u8; 32];
    let sign_key = JwtSigningKey::try_from_bytes(&key_bytes).expect("valid signing key");
    let verify_key = JwtVerifyingKey::try_from_bytes(&key_bytes).expect("valid verifying key");
    let wrong_key = JwtVerifyingKey::try_from_bytes(&[0x99u8; 32]).expect("valid wrong key");

    let claims = sample_claims();
    let token = sign_access_jwt(&claims, &sign_key).expect("JWT signing should succeed");
    assert_eq!(token.split('.').count(), 3);

    // Valid window: `now < expires_at` returns exact AccessTokenClaims.
    for valid_now in [
        claims.issued_at,
        Timestamp::from_millis(1_700_000_100_000),
        Timestamp::from_millis(1_700_000_899_999),
    ] {
        assert_eq!(verify_access_jwt(&token, &verify_key, valid_now), Ok(claims.clone()));
    }

    // Expired boundary: `now >= expires_at` MUST return JwtExpired.
    assert_eq!(verify_access_jwt(&token, &verify_key, claims.expires_at), Err(CryptoError::JwtExpired));
    assert_eq!(
        verify_access_jwt(&token, &verify_key, Timestamp::from_millis(1_700_000_900_001)),
        Err(CryptoError::JwtExpired)
    );

    let mid_now = Timestamp::from_millis(1_700_000_100_000);
    assert_eq!(verify_access_jwt(&token, &wrong_key, mid_now), Err(CryptoError::JwtInvalid));
    assert_eq!(verify_access_jwt(&format!("{token}x"), &verify_key, mid_now), Err(CryptoError::JwtInvalid));

    let mut parts: Vec<&str> = token.split('.').collect();
    let replacement_prefix = if parts[1].starts_with('A') { "B" } else { "A" };
    let tampered_payload = format!("{replacement_prefix}{}", &parts[1][1..]);
    parts[1] = &tampered_payload;
    assert_eq!(verify_access_jwt(&parts.join("."), &verify_key, mid_now), Err(CryptoError::JwtInvalid));

    for malformed in ["", "not-a-jwt", "header.payload.signature"] {
        assert_eq!(verify_access_jwt(malformed, &verify_key, mid_now), Err(CryptoError::JwtInvalid));
    }
}

#[test]
fn crypto_error_catalog_mapping_covers_all_seven_variants() {
    let all_variants = [
        CryptoError::InvalidKeyLength { min: 32, actual: 1 },
        CryptoError::InvalidPasswordHashFormat,
        CryptoError::PasswordHashFailed { reason: "argon2 backend failure".to_owned() },
        CryptoError::PasswordVerificationFailed,
        CryptoError::JwtSignFailed { reason: "jwt signing failure".to_owned() },
        CryptoError::JwtInvalid,
        CryptoError::JwtExpired,
    ];
    assert_eq!(all_variants.len(), 7);

    for err in &all_variants {
        let code = err.error_code();
        assert!(ErrorCode::ALL.contains(&code), "unregistered code {code:?} for {err:?}");
        assert_ne!(
            code,
            ErrorCode::Unknown,
            "CryptoError::{err:?} must not fall back to ErrorCode::Unknown"
        );
        match err {
            CryptoError::InvalidKeyLength { .. } => {
                assert!(
                    matches!(
                        code,
                        ErrorCode::ConfigInvalid | ErrorCode::CommonInternalServerError
                    ),
                    "unexpected code {code:?} for {err:?}"
                );
            }
            CryptoError::InvalidPasswordHashFormat => {
                assert!(
                    matches!(
                        code,
                        ErrorCode::PersistedDataCorrupted | ErrorCode::CommonInternalServerError
                    ),
                    "unexpected code {code:?} for {err:?}"
                );
            }
            CryptoError::PasswordHashFailed { .. } | CryptoError::JwtSignFailed { .. } => {
                assert_eq!(code, ErrorCode::CommonInternalServerError);
            }
            CryptoError::PasswordVerificationFailed
            | CryptoError::JwtInvalid
            | CryptoError::JwtExpired => {
                assert!(
                    !(2001..=2409).contains(&code.code()) && !(3101..=3108).contains(&code.code()),
                    "auth/crypto error {err:?} mapped into unrelated domain/reader range: {code:?}"
                );
            }
        }
        assert!(!code.key().is_empty());
        assert_eq!(ErrorCode::from_key(code.key()), Some(code));
        assert!(!err.to_string().is_empty());
    }
}
