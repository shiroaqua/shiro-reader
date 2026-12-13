//! Value, binary, enum, and structured JSON `#[derive(toasty::Embed)]` scalars.

use shiro_domain::{
    BookAuthor, BookAuthorsView, BookType, BookmarkLocator, ChainHash, ContentHash, FileSize,
    HighlightAppearance, HighlightLocator, PageCount, TagValueRule, Timestamp,
};
use shiro_protocol::{CommandEnvelope, DepKind, Hlc, LocalSeq, OutboxStatus, ServerSeq};
use shiro_sync_kernel::Tombstone;

use crate::PersistedScalarError;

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
    fn from(value: Hlc) -> Self { let _ = value; todo!() }
}

impl TryFrom<DbHlc> for Hlc {
    type Error = PersistedScalarError;
    fn try_from(value: DbHlc) -> Result<Self, Self::Error> { let _ = value.0; todo!() }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbCanonicalEnvelope(Vec<u8>);

impl From<&CommandEnvelope> for DbCanonicalEnvelope {
    fn from(value: &CommandEnvelope) -> Self { let _ = value; todo!() }
}

impl TryFrom<DbCanonicalEnvelope> for CommandEnvelope {
    type Error = PersistedScalarError;
    fn try_from(value: DbCanonicalEnvelope) -> Result<Self, Self::Error> { let _ = value.0; todo!() }
}

// 3) 9 enum and structured JSON text scalars (String)

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbBookType(String);

impl From<BookType> for DbBookType {
    fn from(value: BookType) -> Self { let _ = value; todo!() }
}

impl TryFrom<DbBookType> for BookType {
    type Error = PersistedScalarError;
    fn try_from(value: DbBookType) -> Result<Self, Self::Error> { let _ = value.0; todo!() }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbBookAuthors(String);

impl DbBookAuthors {
    pub fn try_into_view(self) -> Result<BookAuthorsView, PersistedScalarError> {
        let _ = self.0;
        todo!()
    }
}

impl From<&[BookAuthor]> for DbBookAuthors {
    fn from(value: &[BookAuthor]) -> Self { let _ = value; todo!() }
}

impl TryFrom<DbBookAuthors> for Vec<BookAuthor> {
    type Error = PersistedScalarError;
    fn try_from(value: DbBookAuthors) -> Result<Self, Self::Error> { let _ = value.0; todo!() }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbTagValueRule(String);

impl From<&TagValueRule> for DbTagValueRule {
    fn from(value: &TagValueRule) -> Self { let _ = value; todo!() }
}

impl TryFrom<DbTagValueRule> for TagValueRule {
    type Error = PersistedScalarError;
    fn try_from(value: DbTagValueRule) -> Result<Self, Self::Error> { let _ = value.0; todo!() }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbBookmarkLocator(String);

impl From<&BookmarkLocator> for DbBookmarkLocator {
    fn from(value: &BookmarkLocator) -> Self { let _ = value; todo!() }
}

impl TryFrom<DbBookmarkLocator> for BookmarkLocator {
    type Error = PersistedScalarError;
    fn try_from(value: DbBookmarkLocator) -> Result<Self, Self::Error> { let _ = value.0; todo!() }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbHighlightLocator(String);

impl From<&HighlightLocator> for DbHighlightLocator {
    fn from(value: &HighlightLocator) -> Self { let _ = value; todo!() }
}

impl TryFrom<DbHighlightLocator> for HighlightLocator {
    type Error = PersistedScalarError;
    fn try_from(value: DbHighlightLocator) -> Result<Self, Self::Error> { let _ = value.0; todo!() }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbHighlightAppearance(String);

impl From<&HighlightAppearance> for DbHighlightAppearance {
    fn from(value: &HighlightAppearance) -> Self { let _ = value; todo!() }
}

impl TryFrom<DbHighlightAppearance> for HighlightAppearance {
    type Error = PersistedScalarError;
    fn try_from(value: DbHighlightAppearance) -> Result<Self, Self::Error> { let _ = value.0; todo!() }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbDepKind(String);

impl From<DepKind> for DbDepKind {
    fn from(value: DepKind) -> Self { let _ = value; todo!() }
}

impl TryFrom<DbDepKind> for DepKind {
    type Error = PersistedScalarError;
    fn try_from(value: DbDepKind) -> Result<Self, Self::Error> { let _ = value.0; todo!() }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbOutboxStatusTag(String);

impl DbOutboxStatusTag {
    pub fn as_str(&self) -> &str { &self.0 }
    pub fn parse_tag(&self) -> Result<&'static str, PersistedScalarError> { let _ = &self.0; todo!() }
}

impl From<&OutboxStatus> for DbOutboxStatusTag {
    fn from(value: &OutboxStatus) -> Self { let _ = value; todo!() }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
pub struct DbTombstoneKind(String);

impl DbTombstoneKind {
    pub fn as_str(&self) -> &str { &self.0 }
    pub fn parse_kind(&self) -> Result<&'static str, PersistedScalarError> { let _ = &self.0; todo!() }
}

impl From<&Tombstone> for DbTombstoneKind {
    fn from(value: &Tombstone) -> Self { let _ = value; todo!() }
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
}
