//! Contract tests for 32-byte `ChainHash` lowercase hex codec and strict Serde rejection
//! (`§1.3.2`, `§1.3.4`, `Rule G-5`).

use domain::DomainError;
use protocol::ChainHash;

#[test]
fn chain_hash_asymmetric_hex_and_serde_roundtrip() {
    let seq_bytes: [u8; 32] = std::array::from_fn(|i| i as u8);
    let expected_seq_hex = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    let mut mixed_bytes = seq_bytes;
    mixed_bytes[0] = 0xab;
    mixed_bytes[1] = 0xcd;
    mixed_bytes[2] = 0xef;
    let expected_mixed_hex = "abcdef030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    for (bytes, expected_hex) in [
        (seq_bytes, expected_seq_hex),
        (mixed_bytes, expected_mixed_hex),
    ] {
        let chain = ChainHash::from_bytes(bytes);
        let chain_hex = chain.to_hex();
        assert_eq!(chain_hex.len(), 64);
        assert_eq!(chain_hex, expected_hex);
        assert_eq!(ChainHash::parse_hex(&chain_hex), Ok(chain));

        let chain_json = serde_json::to_string(&chain).expect("serialize ChainHash");
        assert_eq!(chain_json, format!("\"{expected_hex}\""));
        assert_eq!(serde_json::from_str::<ChainHash>(&chain_json).expect("deserialize ChainHash"), chain);
    }

    let valid = expected_mixed_hex;
    let mut single_upper = valid.to_owned();
    single_upper.replace_range(0..1, "A");
    let mut non_hex = valid.to_owned();
    non_hex.replace_range(63..64, "g");

    let bad_hex_inputs = [
        String::new(),
        valid[..63].to_owned(),
        format!("{valid}0"),
        valid.to_ascii_uppercase(),
        single_upper,
        non_hex,
        format!(" {valid}"),
        format!("{valid} "),
        format!("\t{valid}\n"),
    ];

    for bad in bad_hex_inputs {
        assert_eq!(ChainHash::parse_hex(&bad), Err(DomainError::InvalidHashFormat), "bad={bad:?}");

        let bad_json = serde_json::to_string(&bad).expect("encode bad hex string");
        assert!(serde_json::from_str::<ChainHash>(&bad_json).is_err(), "bad={bad:?}");
    }

    for non_str_token in ["123", "null", "true", "[]", "{}"] {
        assert!(serde_json::from_str::<ChainHash>(non_str_token).is_err());
    }
}
