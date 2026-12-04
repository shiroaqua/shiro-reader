use jiff::Timestamp;
use toasty::{
    schema::{Field, Load},
    stmt::{self, Assign, Assignment, Expr, IntoExpr, List, Path, Value},
};

use crate::{
    application::library::book::dto::{BookmarkLocatorDto, HighlightLocatorDto},
    domain::library::book::value_objects::{BookSyncState, BookType},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbTagValueRule(pub bool, pub Option<String>);

impl From<(bool, Option<String>)> for DbTagValueRule {
    fn from((allows_value, value_regex): (bool, Option<String>)) -> Self {
        Self(allows_value, value_regex)
    }
}

impl From<DbTagValueRule> for (bool, Option<String>) {
    fn from(value: DbTagValueRule) -> Self {
        (value.0, value.1)
    }
}

impl Load for DbTagValueRule {
    type Output = Self;

    fn ty() -> stmt::Type {
        stmt::Type::String
    }

    fn load(value: Value) -> toasty::Result<Self> {
        let Value::String(encoded) = value else {
            return Err(toasty::Error::invalid_result("tag value rule is not text"));
        };
        let (allows_value, value_regex): (bool, Option<String>) = serde_json::from_str(&encoded)
            .map_err(|error| toasty::Error::invalid_result(error.to_string()))?;
        Ok(Self(allows_value, value_regex))
    }

    fn reload(target: &mut Self, value: Value) -> toasty::Result<()> {
        *target = Self::load(value)?;
        Ok(())
    }
}

impl IntoExpr<DbTagValueRule> for DbTagValueRule {
    fn into_expr(self) -> Expr<DbTagValueRule> {
        self.by_ref()
    }

    fn by_ref(&self) -> Expr<DbTagValueRule> {
        let encoded =
            serde_json::to_string(&(&self.0, &self.1)).expect("tag value rule is serializable");
        Expr::from_untyped(Value::String(encoded))
    }
}

impl Assign<DbTagValueRule> for DbTagValueRule {
    fn into_assignment(self) -> Assignment<DbTagValueRule> {
        stmt::set(self.into_expr())
    }
}

impl Field for DbTagValueRule {
    type ExprTarget = Self;
    type Path<Origin> = Path<Origin, Self>;
    type ListPath<Origin> = Path<Origin, List<Self>>;
    type Update<'a> = ();
    type Inner = Self;

    fn new_path<Origin>(path: Path<Origin, Self>) -> Self::Path<Origin> {
        path
    }

    fn new_list_path<Origin>(path: Path<Origin, List<Self>>) -> Self::ListPath<Origin> {
        path
    }

    fn new_update<'a>(
        _: &'a mut toasty_core::stmt::Assignments,
        _: stmt::Projection,
    ) -> Self::Update<'a> {
    }

    fn key_constraint<Origin>(&self, target: Path<Origin, Self::Inner>) -> Expr<bool> {
        target.eq(self.clone())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DbTimestamp(pub Timestamp);

impl From<Timestamp> for DbTimestamp {
    fn from(value: Timestamp) -> Self {
        Self(value)
    }
}

impl From<DbTimestamp> for Timestamp {
    fn from(value: DbTimestamp) -> Self {
        value.0
    }
}

impl Load for DbTimestamp {
    type Output = Self;

    fn ty() -> stmt::Type {
        stmt::Type::String
    }

    fn load(value: Value) -> toasty::Result<Self> {
        let Value::String(encoded) = value else {
            return Err(toasty::Error::invalid_result("timestamp is not text"));
        };
        encoded
            .parse::<Timestamp>()
            .map(Self)
            .map_err(|error| toasty::Error::invalid_result(error.to_string()))
    }

    fn reload(target: &mut Self, value: Value) -> toasty::Result<()> {
        *target = Self::load(value)?;
        Ok(())
    }
}

impl IntoExpr<DbTimestamp> for DbTimestamp {
    fn into_expr(self) -> Expr<DbTimestamp> {
        self.by_ref()
    }

    fn by_ref(&self) -> Expr<DbTimestamp> {
        Expr::from_untyped(Value::String(format!("{:.9}", self.0)))
    }
}

impl Assign<DbTimestamp> for DbTimestamp {
    fn into_assignment(self) -> Assignment<DbTimestamp> {
        stmt::set(self.into_expr())
    }
}

impl Field for DbTimestamp {
    type ExprTarget = Self;
    type Path<Origin> = Path<Origin, Self>;
    type ListPath<Origin> = Path<Origin, List<Self>>;
    type Update<'a> = ();
    type Inner = Self;

    fn new_path<Origin>(path: Path<Origin, Self>) -> Self::Path<Origin> {
        path
    }

    fn new_list_path<Origin>(path: Path<Origin, List<Self>>) -> Self::ListPath<Origin> {
        path
    }

    fn new_update<'a>(
        _: &'a mut toasty_core::stmt::Assignments,
        _: stmt::Projection,
    ) -> Self::Update<'a> {
    }

    fn key_constraint<Origin>(&self, target: Path<Origin, Self::Inner>) -> Expr<bool> {
        target.eq(*self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbBookAuthors(pub Vec<String>);

impl From<Vec<String>> for DbBookAuthors {
    fn from(value: Vec<String>) -> Self {
        Self(value)
    }
}

impl From<DbBookAuthors> for Vec<String> {
    fn from(value: DbBookAuthors) -> Self {
        value.0
    }
}

impl Load for DbBookAuthors {
    type Output = Self;

    fn ty() -> stmt::Type {
        stmt::Type::String
    }

    fn load(value: Value) -> toasty::Result<Self> {
        let Value::String(encoded) = value else {
            return Err(toasty::Error::invalid_result("book authors is not text"));
        };
        serde_json::from_str::<Vec<String>>(&encoded)
            .map(Self)
            .map_err(|error| toasty::Error::invalid_result(error.to_string()))
    }

    fn reload(target: &mut Self, value: Value) -> toasty::Result<()> {
        *target = Self::load(value)?;
        Ok(())
    }
}

impl IntoExpr<DbBookAuthors> for DbBookAuthors {
    fn into_expr(self) -> Expr<DbBookAuthors> {
        self.by_ref()
    }

    fn by_ref(&self) -> Expr<DbBookAuthors> {
        let encoded = serde_json::to_string(&self.0).expect("book authors are serializable");
        Expr::from_untyped(Value::String(encoded))
    }
}

impl Assign<DbBookAuthors> for DbBookAuthors {
    fn into_assignment(self) -> Assignment<DbBookAuthors> {
        stmt::set(self.into_expr())
    }
}

impl Field for DbBookAuthors {
    type ExprTarget = Self;
    type Path<Origin> = Path<Origin, Self>;
    type ListPath<Origin> = Path<Origin, List<Self>>;
    type Update<'a> = ();
    type Inner = Self;

    fn new_path<Origin>(path: Path<Origin, Self>) -> Self::Path<Origin> {
        path
    }

    fn new_list_path<Origin>(path: Path<Origin, List<Self>>) -> Self::ListPath<Origin> {
        path
    }

    fn new_update<'a>(
        _: &'a mut toasty_core::stmt::Assignments,
        _: stmt::Projection,
    ) -> Self::Update<'a> {
    }

    fn key_constraint<Origin>(&self, target: Path<Origin, Self::Inner>) -> Expr<bool> {
        target.eq(self.clone())
    }
}

macro_rules! impl_json_anchor_scalar {
    ($wrapper:ident, $dto:ty, $not_text_msg:literal, $ser_msg:literal) => {
        #[derive(Debug, Clone, PartialEq)]
        pub struct $wrapper(pub $dto);

        impl From<$dto> for $wrapper {
            fn from(value: $dto) -> Self {
                Self(value)
            }
        }

        impl From<$wrapper> for $dto {
            fn from(value: $wrapper) -> Self {
                value.0
            }
        }

        impl Load for $wrapper {
            type Output = Self;

            fn ty() -> stmt::Type {
                stmt::Type::String
            }

            fn load(value: Value) -> toasty::Result<Self> {
                let Value::String(encoded) = value else {
                    return Err(toasty::Error::invalid_result($not_text_msg));
                };
                serde_json::from_str::<$dto>(&encoded)
                    .map(Self)
                    .map_err(|error| toasty::Error::invalid_result(error.to_string()))
            }

            fn reload(target: &mut Self, value: Value) -> toasty::Result<()> {
                *target = Self::load(value)?;
                Ok(())
            }
        }

        impl IntoExpr<$wrapper> for $wrapper {
            fn into_expr(self) -> Expr<$wrapper> {
                self.by_ref()
            }

            fn by_ref(&self) -> Expr<$wrapper> {
                let encoded = serde_json::to_string(&self.0).expect($ser_msg);
                Expr::from_untyped(Value::String(encoded))
            }
        }

        impl Assign<$wrapper> for $wrapper {
            fn into_assignment(self) -> Assignment<$wrapper> {
                stmt::set(self.into_expr())
            }
        }

        impl Field for $wrapper {
            type ExprTarget = Self;
            type Path<Origin> = Path<Origin, Self>;
            type ListPath<Origin> = Path<Origin, List<Self>>;
            type Update<'a> = ();
            type Inner = Self;

            fn new_path<Origin>(path: Path<Origin, Self>) -> Self::Path<Origin> {
                path
            }

            fn new_list_path<Origin>(path: Path<Origin, List<Self>>) -> Self::ListPath<Origin> {
                path
            }

            fn new_update<'a>(
                _: &'a mut toasty_core::stmt::Assignments,
                _: stmt::Projection,
            ) -> Self::Update<'a> {
            }

            fn key_constraint<Origin>(&self, target: Path<Origin, Self::Inner>) -> Expr<bool> {
                target.eq(self.clone())
            }
        }

        impl toasty::codegen_support::index::IndexableField for $wrapper {}
    };
}

impl_json_anchor_scalar!(
    DbBookmarkLocator,
    BookmarkLocatorDto,
    "bookmark locator is not text",
    "bookmark locator is serializable"
);

impl_json_anchor_scalar!(
    DbHighlightLocator,
    HighlightLocatorDto,
    "highlight locator is not text",
    "highlight locator is serializable"
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DbFileSize(pub u64);

impl DbFileSize {
    pub fn try_new(value: u64) -> anyhow::Result<Self> {
        let _ = i64::try_from(value).map_err(|_| {
            anyhow::anyhow!("book file_size {value} exceeds SQLite signed INTEGER max")
        })?;
        Ok(Self(value))
    }
}

impl TryFrom<u64> for DbFileSize {
    type Error = anyhow::Error;

    fn try_from(value: u64) -> Result<Self, Self::Error> {
        Self::try_new(value)
    }
}

impl From<DbFileSize> for u64 {
    fn from(value: DbFileSize) -> Self {
        value.0
    }
}

impl Load for DbFileSize {
    type Output = Self;

    fn ty() -> stmt::Type {
        stmt::Type::I64
    }

    fn load(value: Value) -> toasty::Result<Self> {
        let Value::I64(raw) = value else {
            return Err(toasty::Error::invalid_result("book file_size is not integer"));
        };
        let size = u64::try_from(raw)
            .map_err(|_| toasty::Error::invalid_result("book file_size cannot be negative"))?;
        Ok(Self(size))
    }

    fn reload(target: &mut Self, value: Value) -> toasty::Result<()> {
        *target = Self::load(value)?;
        Ok(())
    }
}

impl IntoExpr<DbFileSize> for DbFileSize {
    fn into_expr(self) -> Expr<DbFileSize> {
        self.by_ref()
    }

    fn by_ref(&self) -> Expr<DbFileSize> {
        let encoded =
            i64::try_from(self.0).expect("book file_size fits in SQLite signed 64-bit integer");
        Expr::from_untyped(Value::I64(encoded))
    }
}

impl Assign<DbFileSize> for DbFileSize {
    fn into_assignment(self) -> Assignment<DbFileSize> {
        stmt::set(self.into_expr())
    }
}

impl Field for DbFileSize {
    type ExprTarget = Self;
    type Path<Origin> = Path<Origin, Self>;
    type ListPath<Origin> = Path<Origin, List<Self>>;
    type Update<'a> = ();
    type Inner = Self;

    fn new_path<Origin>(path: Path<Origin, Self>) -> Self::Path<Origin> {
        path
    }

    fn new_list_path<Origin>(path: Path<Origin, List<Self>>) -> Self::ListPath<Origin> {
        path
    }

    fn new_update<'a>(
        _: &'a mut toasty_core::stmt::Assignments,
        _: stmt::Projection,
    ) -> Self::Update<'a> {
    }

    fn key_constraint<Origin>(&self, target: Path<Origin, Self::Inner>) -> Expr<bool> {
        target.eq(*self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DbPageCount(pub u32);

impl From<u32> for DbPageCount {
    fn from(value: u32) -> Self {
        Self(value)
    }
}

impl From<DbPageCount> for u32 {
    fn from(value: DbPageCount) -> Self {
        value.0
    }
}

impl Load for DbPageCount {
    type Output = Self;

    fn ty() -> stmt::Type {
        stmt::Type::I64
    }

    fn load(value: Value) -> toasty::Result<Self> {
        let Value::I64(raw) = value else {
            return Err(toasty::Error::invalid_result("book page_count is not integer"));
        };
        let count = u32::try_from(raw)
            .map_err(|_| toasty::Error::invalid_result("book page_count out of u32 range"))?;
        Ok(Self(count))
    }

    fn reload(target: &mut Self, value: Value) -> toasty::Result<()> {
        *target = Self::load(value)?;
        Ok(())
    }
}

impl IntoExpr<DbPageCount> for DbPageCount {
    fn into_expr(self) -> Expr<DbPageCount> {
        self.by_ref()
    }

    fn by_ref(&self) -> Expr<DbPageCount> {
        Expr::from_untyped(Value::I64(i64::from(self.0)))
    }
}

impl Assign<DbPageCount> for DbPageCount {
    fn into_assignment(self) -> Assignment<DbPageCount> {
        stmt::set(self.into_expr())
    }
}

impl Field for DbPageCount {
    type ExprTarget = Self;
    type Path<Origin> = Path<Origin, Self>;
    type ListPath<Origin> = Path<Origin, List<Self>>;
    type Update<'a> = ();
    type Inner = Self;

    fn new_path<Origin>(path: Path<Origin, Self>) -> Self::Path<Origin> {
        path
    }

    fn new_list_path<Origin>(path: Path<Origin, List<Self>>) -> Self::ListPath<Origin> {
        path
    }

    fn new_update<'a>(
        _: &'a mut toasty_core::stmt::Assignments,
        _: stmt::Projection,
    ) -> Self::Update<'a> {
    }

    fn key_constraint<Origin>(&self, target: Path<Origin, Self::Inner>) -> Expr<bool> {
        target.eq(*self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DbBookType(pub BookType);

impl From<BookType> for DbBookType {
    fn from(value: BookType) -> Self {
        Self(value)
    }
}

impl From<DbBookType> for BookType {
    fn from(value: DbBookType) -> Self {
        value.0
    }
}

impl Load for DbBookType {
    type Output = Self;

    fn ty() -> stmt::Type {
        stmt::Type::String
    }

    fn load(value: Value) -> toasty::Result<Self> {
        let Value::String(encoded) = value else {
            return Err(toasty::Error::invalid_result("book_type is not text"));
        };
        BookType::parse(&encoded)
            .map(Self)
            .ok_or_else(|| toasty::Error::invalid_result("invalid book_type"))
    }

    fn reload(target: &mut Self, value: Value) -> toasty::Result<()> {
        *target = Self::load(value)?;
        Ok(())
    }
}

impl IntoExpr<DbBookType> for DbBookType {
    fn into_expr(self) -> Expr<DbBookType> {
        self.by_ref()
    }

    fn by_ref(&self) -> Expr<DbBookType> {
        Expr::from_untyped(Value::String(self.0.as_str().to_owned()))
    }
}

impl Assign<DbBookType> for DbBookType {
    fn into_assignment(self) -> Assignment<DbBookType> {
        stmt::set(self.into_expr())
    }
}

impl Field for DbBookType {
    type ExprTarget = Self;
    type Path<Origin> = Path<Origin, Self>;
    type ListPath<Origin> = Path<Origin, List<Self>>;
    type Update<'a> = ();
    type Inner = Self;

    fn new_path<Origin>(path: Path<Origin, Self>) -> Self::Path<Origin> {
        path
    }

    fn new_list_path<Origin>(path: Path<Origin, List<Self>>) -> Self::ListPath<Origin> {
        path
    }

    fn new_update<'a>(
        _: &'a mut toasty_core::stmt::Assignments,
        _: stmt::Projection,
    ) -> Self::Update<'a> {
    }

    fn key_constraint<Origin>(&self, target: Path<Origin, Self::Inner>) -> Expr<bool> {
        target.eq(*self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DbBookSyncState(pub BookSyncState);

impl From<BookSyncState> for DbBookSyncState {
    fn from(value: BookSyncState) -> Self {
        Self(value)
    }
}

impl From<DbBookSyncState> for BookSyncState {
    fn from(value: DbBookSyncState) -> Self {
        value.0
    }
}

impl Load for DbBookSyncState {
    type Output = Self;

    fn ty() -> stmt::Type {
        stmt::Type::String
    }

    fn load(value: Value) -> toasty::Result<Self> {
        let Value::String(encoded) = value else {
            return Err(toasty::Error::invalid_result("book sync_state is not text"));
        };
        BookSyncState::parse(&encoded)
            .map(Self)
            .ok_or_else(|| toasty::Error::invalid_result("invalid book sync_state"))
    }

    fn reload(target: &mut Self, value: Value) -> toasty::Result<()> {
        *target = Self::load(value)?;
        Ok(())
    }
}

impl IntoExpr<DbBookSyncState> for DbBookSyncState {
    fn into_expr(self) -> Expr<DbBookSyncState> {
        self.by_ref()
    }

    fn by_ref(&self) -> Expr<DbBookSyncState> {
        Expr::from_untyped(Value::String(self.0.as_str().to_owned()))
    }
}

impl Assign<DbBookSyncState> for DbBookSyncState {
    fn into_assignment(self) -> Assignment<DbBookSyncState> {
        stmt::set(self.into_expr())
    }
}

impl Field for DbBookSyncState {
    type ExprTarget = Self;
    type Path<Origin> = Path<Origin, Self>;
    type ListPath<Origin> = Path<Origin, List<Self>>;
    type Update<'a> = ();
    type Inner = Self;

    fn new_path<Origin>(path: Path<Origin, Self>) -> Self::Path<Origin> {
        path
    }

    fn new_list_path<Origin>(path: Path<Origin, List<Self>>) -> Self::ListPath<Origin> {
        path
    }

    fn new_update<'a>(
        _: &'a mut toasty_core::stmt::Assignments,
        _: stmt::Projection,
    ) -> Self::Update<'a> {
    }

    fn key_constraint<Origin>(&self, target: Path<Origin, Self::Inner>) -> Expr<bool> {
        target.eq(*self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_file_size_validates_signed_sqlite_bounds() {
        assert_eq!(DbFileSize::try_new(0).unwrap(), DbFileSize(0));
        assert_eq!(
            DbFileSize::try_new(i64::MAX as u64).unwrap(),
            DbFileSize(i64::MAX as u64)
        );
        assert!(DbFileSize::try_new(i64::MAX as u64 + 1).is_err());
        assert!(DbFileSize::try_new(u64::MAX).is_err());

        assert_eq!(DbFileSize::load(Value::I64(0)).unwrap(), DbFileSize(0));
        assert_eq!(
            DbFileSize::load(Value::I64(i64::MAX)).unwrap(),
            DbFileSize(i64::MAX as u64)
        );
        assert!(DbFileSize::load(Value::I64(-1)).is_err());
        assert!(DbFileSize::load(Value::String("10".into())).is_err());
    }

    #[test]
    fn db_book_scalars_roundtrip_and_reject_invalid_values() {
        assert_eq!(
            DbBookType::load(Value::String("EPUB".into())).unwrap(),
            DbBookType(BookType::EPUB)
        );
        assert_eq!(
            DbBookType::load(Value::String("PDF".into())).unwrap(),
            DbBookType(BookType::PDF)
        );
        assert!(DbBookType::load(Value::String("MOBI".into())).is_err());

        assert_eq!(
            DbBookSyncState::load(Value::String("local_only".into())).unwrap(),
            DbBookSyncState(BookSyncState::LocalOnly)
        );
        assert_eq!(
            DbBookSyncState::load(Value::String("cloud_synced".into())).unwrap(),
            DbBookSyncState(BookSyncState::CloudSynced)
        );
        assert!(DbBookSyncState::load(Value::String("unknown".into())).is_err());

        assert_eq!(DbPageCount::load(Value::I64(42)).unwrap(), DbPageCount(42));
        assert!(DbPageCount::load(Value::I64(-1)).is_err());
        assert!(DbPageCount::load(Value::I64(i64::from(u32::MAX) + 1)).is_err());
    }
}
