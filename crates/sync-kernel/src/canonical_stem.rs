//! Canonical stem representation for deterministic name splitting (`Rule G-7(2)`).

use std::num::NonZeroU64;

/// Canonical stem parsed per `Rule G-7(2)`: strips a rightmost `" (<m>)"` suffix only when
/// `<m>` is a canonical decimal integer without leading zeros in `1..=u64::MAX`.
/// Zero, leading zeros, or overflow are treated as literal `(s, None)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CanonicalStem {
    base: String,
    suffix: Option<NonZeroU64>,
}

impl CanonicalStem {
    pub fn parse_from_name(name: &str) -> Self {
        let literal = || Self {
            base: name.to_owned(),
            suffix: None,
        };
        let Some((prefix, digits)) = name
            .strip_suffix(')')
            .and_then(|without_rparen| without_rparen.rsplit_once(" ("))
        else {
            return literal();
        };

        let valid_canonical_decimal = !prefix.is_empty()
            && !digits.is_empty()
            && !digits.starts_with('0')
            && digits.bytes().all(|b| b.is_ascii_digit());
        if !valid_canonical_decimal {
            return literal();
        }

        match digits.parse::<NonZeroU64>() {
            Ok(nz) => Self {
                base: prefix.to_owned(),
                suffix: Some(nz),
            },
            Err(_overflow) => literal(),
        }
    }
    pub fn base(&self) -> &str { &self.base }
    pub const fn suffix(&self) -> Option<NonZeroU64> { self.suffix }
    pub fn format_with_suffix(&self, k: Option<NonZeroU64>) -> String {
        match k {
            None => self.base.clone(),
            Some(nz) => format!("{} ({})", self.base, nz.get()),
        }
    }
}
