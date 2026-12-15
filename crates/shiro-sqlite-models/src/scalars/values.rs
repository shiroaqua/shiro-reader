//! Value, binary, enum, and structured JSON `#[derive(toasty::Embed)]` scalars.

use shiro_domain::{
    BookAuthor, BookAuthorsView, BookType, BookmarkLocator, ChainHash, ContentHash, FileSize,
    HighlightAppearance, HighlightLocator, MAX_BOOK_AUTHORS, PageCount, TagValueRule, Timestamp,
};
use shiro_protocol::{CommandEnvelope, DepKind, Hlc, LocalSeq, OutboxStatus, ServerSeq};
use shiro_sync_kernel::Tombstone;

use crate::PersistedScalarError;

fn encode_json<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_string(value) {
        Ok(json) => json,
        Err(err) => format!("<invalid_json:{err}>"),
    }
}

fn decode_json<T: serde::de::DeserializeOwned>(
    raw: &str,
    column: &'static str,
) -> Result<T, PersistedScalarError> {
    serde_json::from_str(raw).map_err(|source| PersistedScalarError::InvalidJsonPayload {
        column,
        source,
    })
}

// 1) 5 native numeric scalars (infallible bidirectional From)

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbTimestamp(i64);

impl DbTimestamp {
    pub const fn from_millis(ms: i64) -> Self { Self(ms) }
    pub const fn as_millis(self) -> i64 { self.0 }
}

impl From<Timestamp> for DbTimestamp {
    fn from(value: Timestamp) -> Self { Self(value.as_millis()) }
}

impl From<DbTimestamp> for Timestamp {
    fn from(value: DbTimestamp) -> Self { Self::from_millis(value.0) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbServerSeq(u64);

impl From<ServerSeq> for DbServerSeq {
    fn from(value: ServerSeq) -> Self { Self(value.as_u64()) }
}

impl From<DbServerSeq> for ServerSeq {
    fn from(value: DbServerSeq) -> Self { Self::new(value.0) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbLocalSeq(u64);

impl From<LocalSeq> for DbLocalSeq {
    fn from(value: LocalSeq) -> Self { Self(value.as_u64()) }
}

impl From<DbLocalSeq> for LocalSeq {
    fn from(value: DbLocalSeq) -> Self { Self::new(value.0) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbFileSize(u64);

impl DbFileSize {
    pub const fn as_u64(self) -> u64 { self.0 }
}

impl From<FileSize> for DbFileSize {
    fn from(value: FileSize) -> Self { Self(value.as_u64()) }
}

impl From<DbFileSize> for FileSize {
    fn from(value: DbFileSize) -> Self { Self::from_clamped_persisted(value.0) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbPageCount(u32);

impl From<PageCount> for DbPageCount {
    fn from(value: PageCount) -> Self { Self(value.as_u32()) }
}

impl From<DbPageCount> for PageCount {
    fn from(value: DbPageCount) -> Self { Self::new(value.0) }
}

// 2) 4 fixed-length binary / canonical envelope scalars (Vec<u8>)

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbContentHash(Vec<u8>);

impl From<ContentHash> for DbContentHash {
    fn from(value: ContentHash) -> Self { Self(value.as_bytes().to_vec()) }
}

impl TryFrom<DbContentHash> for ContentHash {
    type Error = PersistedScalarError;

    fn try_from(value: DbContentHash) -> Result<Self, Self::Error> {
        let bytes: [u8; 32] = value.0.try_into().map_err(|vec: Vec<u8>| {
            PersistedScalarError::InvalidContentHashLen { expected: 32, actual: vec.len() }
        })?;
        Ok(Self::from_bytes(bytes))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbChainHash(Vec<u8>);

impl From<ChainHash> for DbChainHash {
    fn from(value: ChainHash) -> Self { Self(value.as_bytes().to_vec()) }
}

impl TryFrom<DbChainHash> for ChainHash {
    type Error = PersistedScalarError;

    fn try_from(value: DbChainHash) -> Result<Self, Self::Error> {
        let bytes: [u8; 32] = value.0.try_into().map_err(|vec: Vec<u8>| {
            PersistedScalarError::InvalidChainHashLen { expected: 32, actual: vec.len() }
        })?;
        Ok(Self::from_bytes(bytes))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbHlc(Vec<u8>);

impl From<Hlc> for DbHlc {
    fn from(value: Hlc) -> Self {
        Self(value.to_be_bytes().to_vec())
    }
}

impl TryFrom<DbHlc> for Hlc {
    type Error = PersistedScalarError;

    fn try_from(value: DbHlc) -> Result<Self, Self::Error> {
        if value.0.len() != 26 {
            return Err(PersistedScalarError::InvalidHlcLen {
                expected: 26,
                actual: value.0.len(),
            });
        }
        Self::try_from_be_bytes(&value.0).map_err(|err| PersistedScalarError::InvalidDomainValue {
            column: "hlc",
            reason: err.to_string(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbCanonicalEnvelope(Vec<u8>);

impl From<&CommandEnvelope> for DbCanonicalEnvelope {
    fn from(value: &CommandEnvelope) -> Self {
        match value.canonical_bytes() {
            Ok(bytes) => Self(bytes),
            Err(err) => Self(format!("<invalid_canonical_envelope:{err}>").into_bytes()),
        }
    }
}

impl TryFrom<DbCanonicalEnvelope> for CommandEnvelope {
    type Error = PersistedScalarError;

    fn try_from(value: DbCanonicalEnvelope) -> Result<Self, Self::Error> {
        serde_json::from_slice(&value.0).map_err(|err| {
            PersistedScalarError::InvalidCanonicalEnvelope {
                reason: err.to_string(),
            }
        })
    }
}

// 3) 9 enum and structured JSON text scalars (String)

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbBookType(String);

impl From<BookType> for DbBookType {
    fn from(value: BookType) -> Self {
        Self(value.as_str().to_owned())
    }
}

impl TryFrom<DbBookType> for BookType {
    type Error = PersistedScalarError;

    fn try_from(value: DbBookType) -> Result<Self, Self::Error> {
        match value.0.as_str() {
            "PDF" => Ok(Self::Pdf),
            "EPUB" => Ok(Self::Epub),
            _ => Err(PersistedScalarError::InvalidBookType { found: value.0 }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbBookAuthors(String);

impl DbBookAuthors {
    pub fn try_into_view(self) -> Result<BookAuthorsView, PersistedScalarError> {
        let raw: Vec<String> = decode_json(&self.0, "authors")?;
        Ok(BookAuthorsView::from_persisted_strings(raw))
    }
}

impl From<&[BookAuthor]> for DbBookAuthors {
    fn from(value: &[BookAuthor]) -> Self {
        let items = value
            .iter()
            .map(|author| serde_json::Value::String(author.as_str().to_owned()))
            .collect();
        Self(serde_json::Value::Array(items).to_string())
    }
}

impl TryFrom<DbBookAuthors> for Vec<BookAuthor> {
    type Error = PersistedScalarError;

    fn try_from(value: DbBookAuthors) -> Result<Self, Self::Error> {
        let raw: Vec<String> = decode_json(&value.0, "authors")?;
        if raw.len() > MAX_BOOK_AUTHORS {
            return Err(PersistedScalarError::InvalidDomainValue {
                column: "authors",
                reason: format!("author count {} exceeds max {MAX_BOOK_AUTHORS}", raw.len()),
            });
        }
        raw.into_iter()
            .map(|item| {
                BookAuthor::parse(item).map_err(|err| PersistedScalarError::InvalidDomainValue {
                    column: "authors",
                    reason: err.to_string(),
                })
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbTagValueRule(String);

impl From<&TagValueRule> for DbTagValueRule {
    fn from(value: &TagValueRule) -> Self {
        Self(encode_json(value))
    }
}

impl TryFrom<DbTagValueRule> for TagValueRule {
    type Error = PersistedScalarError;

    fn try_from(value: DbTagValueRule) -> Result<Self, Self::Error> {
        decode_json(&value.0, "value_rule")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbBookmarkLocator(String);

impl From<&BookmarkLocator> for DbBookmarkLocator {
    fn from(value: &BookmarkLocator) -> Self {
        Self(encode_json(value))
    }
}

impl TryFrom<DbBookmarkLocator> for BookmarkLocator {
    type Error = PersistedScalarError;

    fn try_from(value: DbBookmarkLocator) -> Result<Self, Self::Error> {
        decode_json(&value.0, "locator")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbHighlightLocator(String);

impl From<&HighlightLocator> for DbHighlightLocator {
    fn from(value: &HighlightLocator) -> Self {
        Self(encode_json(value))
    }
}

impl TryFrom<DbHighlightLocator> for HighlightLocator {
    type Error = PersistedScalarError;

    fn try_from(value: DbHighlightLocator) -> Result<Self, Self::Error> {
        decode_json(&value.0, "locator")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbHighlightAppearance(String);

impl From<&HighlightAppearance> for DbHighlightAppearance {
    fn from(value: &HighlightAppearance) -> Self {
        Self(encode_json(value))
    }
}

impl TryFrom<DbHighlightAppearance> for HighlightAppearance {
    type Error = PersistedScalarError;

    fn try_from(value: DbHighlightAppearance) -> Result<Self, Self::Error> {
        decode_json(&value.0, "appearance")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbDepKind(String);

impl From<DepKind> for DbDepKind {
    fn from(value: DepKind) -> Self {
        let label = match value {
            DepKind::HardPrecondition => "hard_precondition",
            DepKind::OrderingBarrier => "ordering_barrier",
        };
        Self(label.to_owned())
    }
}

impl TryFrom<DbDepKind> for DepKind {
    type Error = PersistedScalarError;

    fn try_from(value: DbDepKind) -> Result<Self, Self::Error> {
        match value.0.as_str() {
            "hard_precondition" => Ok(Self::HardPrecondition),
            "ordering_barrier" => Ok(Self::OrderingBarrier),
            _ => Err(PersistedScalarError::InvalidDepKind { found: value.0 }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbOutboxStatusTag(String);

impl DbOutboxStatusTag {
    pub fn as_str(&self) -> &str { &self.0 }

    pub fn parse_tag(&self) -> Result<&'static str, PersistedScalarError> {
        match self.0.as_str() {
            "blocked_on_asset" => Ok("blocked_on_asset"),
            "blocked_on_causal" => Ok("blocked_on_causal"),
            "queued" => Ok("queued"),
            "in_flight" => Ok("in_flight"),
            _ => Err(PersistedScalarError::InvalidOutboxStatusTag {
                found: self.0.clone(),
            }),
        }
    }
}

impl From<&OutboxStatus> for DbOutboxStatusTag {
    fn from(value: &OutboxStatus) -> Self {
        let tag = match value {
            OutboxStatus::BlockedOnAsset { .. } => "blocked_on_asset",
            OutboxStatus::BlockedOnCausal { .. } => "blocked_on_causal",
            OutboxStatus::Queued { .. } => "queued",
            OutboxStatus::InFlight { .. } => "in_flight",
        };
        Self(tag.to_owned())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbTombstoneKind(String);

impl DbTombstoneKind {
    pub fn as_str(&self) -> &str { &self.0 }

    pub fn parse_kind(&self) -> Result<&'static str, PersistedScalarError> {
        match self.0.as_str() {
            "book" => Ok("book"),
            "rich_group" => Ok("rich_group"),
            "tag" => Ok("tag"),
            "annotation" => Ok("annotation"),
            _ => Err(PersistedScalarError::InvalidTombstoneKind {
                found: self.0.clone(),
            }),
        }
    }
}

impl From<&Tombstone> for DbTombstoneKind {
    fn from(value: &Tombstone) -> Self {
        let kind = match value {
            Tombstone::Book { .. } => "book",
            Tombstone::RichGroup(_) => "rich_group",
            Tombstone::Tag(_) => "tag",
            Tombstone::Annotation { .. } => "annotation",
        };
        Self(kind.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_numeric_scalars_round_trip() {
        let ts = DbTimestamp::from_millis(1_700_000_000_000);
        assert_eq!(DbTimestamp::from(Timestamp::from(ts)).as_millis(), 1_700_000_000_000);

        let server_seq = ServerSeq::new(42);
        assert_eq!(ServerSeq::from(DbServerSeq::from(server_seq)), server_seq);

        let local_seq = LocalSeq::new(99);
        assert_eq!(LocalSeq::from(DbLocalSeq::from(local_seq)), local_seq);

        let file_size = FileSize::from_clamped_persisted(4096);
        let db_size = DbFileSize::from(file_size);
        assert_eq!(db_size.as_u64(), 4096);
        assert_eq!(FileSize::from(db_size), file_size);

        let pages = PageCount::new(321);
        assert_eq!(PageCount::from(DbPageCount::from(pages)), pages);
    }

    #[test]
    fn hash_scalars_round_trip_and_reject_invalid_len() -> Result<(), PersistedScalarError> {
        let content = ContentHash::from_bytes([0xAB; 32]);
        assert_eq!(ContentHash::try_from(DbContentHash::from(content))?, content);
        assert!(matches!(
            ContentHash::try_from(DbContentHash(vec![0u8; 16])),
            Err(PersistedScalarError::InvalidContentHashLen { expected: 32, actual: 16 })
        ));

        let chain = ChainHash::from_bytes([0xCD; 32]);
        assert_eq!(ChainHash::try_from(DbChainHash::from(chain))?, chain);
        assert!(matches!(
            ChainHash::try_from(DbChainHash(vec![0u8; 31])),
            Err(PersistedScalarError::InvalidChainHashLen { expected: 32, actual: 31 })
        ));
        Ok(())
    }

    #[test]
    fn regex_tag_rule_authors_view_and_edge_cases_enforce_contracts() -> Result<(), PersistedScalarError> {
        let regex = shiro_domain::CompiledTagRegex::compile("^[0-9]{4}$".to_owned())
            .map_err(|err| PersistedScalarError::InvalidDomainValue {
                column: "value_rule",
                reason: err.to_string(),
            })?;
        let rule = TagValueRule::RegexConstrained(regex);
        let db_rule = DbTagValueRule::from(&rule);
        assert_eq!(TagValueRule::try_from(db_rule.clone())?, rule);

        let corrupted_regex = DbTagValueRule(db_rule.0.replace("^[0-9]{4}$", "[unclosed"));
        assert!(matches!(
            TagValueRule::try_from(corrupted_regex),
            Err(PersistedScalarError::InvalidJsonPayload { column: "value_rule", .. })
        ));

        assert!(matches!(
            BookType::try_from(DbBookType("pdf".to_owned())),
            Err(PersistedScalarError::InvalidBookType { found }) if found == "pdf"
        ));
        assert!(matches!(
            Hlc::try_from(DbHlc(vec![0u8; 27])),
            Err(PersistedScalarError::InvalidHlcLen { expected: 26, actual: 27 })
        ));

        // CQRS read path decodes JSON without re-running write-path BookAuthor validation
        let view = DbBookAuthors(r#"["   "]"#.to_owned()).try_into_view()?;
        assert_eq!(view.as_slice(), &["   ".to_owned()]);

        // Write/sync-kernel path enforces MAX_BOOK_AUTHORS upper bound
        let too_many = DbBookAuthors(
            serde_json::Value::Array(vec![
                serde_json::Value::String("Author".to_owned());
                MAX_BOOK_AUTHORS + 1
            ])
            .to_string(),
        );
        assert!(matches!(
            Vec::<BookAuthor>::try_from(too_many),
            Err(PersistedScalarError::InvalidDomainValue { column: "authors", .. })
        ));
        Ok(())
    }
}
