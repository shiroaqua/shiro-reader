pub mod catalog;
#[cfg(feature = "application")]
pub mod mapping;

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use catalog::{CatalogEntry, ErrorCode};

/// Supported application UI & error-message locales.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppLocale {
    Zh,
    #[default]
    En,
}

impl AppLocale {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Zh => "zh",
            Self::En => "en",
        }
    }

    /// Detects the best supported locale from a system BCP-47/POSIX language tag (e.g. `zh-CN`, `en_US`).
    pub fn detect_from_tag(tag: &str) -> Self {
        let base = tag
            .trim()
            .split(['-', '_', '.'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match base.as_str() {
            "zh" => Self::Zh,
            _ => Self::En,
        }
    }
}

/// Machine-readable command failure returned by IPC commands.
///
/// Shares `operation_id`, `error_id`, and `code` with [`ErrorEventPayload`] so the UI
/// notification layer deduplicates by `error_id` and never shows duplicate alerts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandErrorPayload {
    pub operation_id: String,
    pub error_id: String,
    pub code: u32,
    pub key: String,
    pub item_id: Option<String>,
}

/// Localized error event pushed from Rust to the UI notification channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorEventPayload {
    pub operation_id: String,
    pub error_id: String,
    pub code: u32,
    pub key: String,
    pub locale: AppLocale,
    pub message: String,
    pub item_id: Option<String>,
}

/// Paired IPC failure (command payload + localized event payload) generated for one failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedClientError {
    pub command: CommandErrorPayload,
    pub event: ErrorEventPayload,
}

impl PairedClientError {
    pub fn new(
        code: ErrorCode,
        locale: AppLocale,
        operation_id: impl Into<String>,
        item_id: Option<String>,
    ) -> Self {
        let operation_id = operation_id.into();
        let error_id = Uuid::new_v4().to_string();
        let entry = code.entry();
        let command = CommandErrorPayload {
            operation_id: operation_id.clone(),
            error_id: error_id.clone(),
            code: entry.code,
            key: entry.key.to_owned(),
            item_id: item_id.clone(),
        };
        let event = ErrorEventPayload {
            operation_id,
            error_id,
            code: entry.code,
            key: entry.key.to_owned(),
            locale,
            message: entry.localize(locale).to_owned(),
            item_id,
        };
        Self { command, event }
    }
}

/// Bounded FIFO buffer storing early error events emitted before the frontend registers listeners.
#[derive(Debug, Clone)]
pub struct BoundedErrorBuffer {
    capacity: usize,
    entries: VecDeque<ErrorEventPayload>,
}

impl BoundedErrorBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: VecDeque::new(),
        }
    }

    pub fn push(&mut self, event: ErrorEventPayload) {
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back(event);
    }

    pub fn snapshot(&self) -> Vec<ErrorEventPayload> {
        self.entries.iter().cloned().collect()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn catalog_codes_and_keys_are_unique_and_non_empty() {
        let mut codes = HashSet::new();
        let mut keys = HashSet::new();

        for error_code in ErrorCode::ALL {
            let entry = error_code.entry();
            assert!(
                codes.insert(entry.code),
                "duplicate error numeric code: {}",
                entry.code
            );
            assert!(keys.insert(entry.key), "duplicate error key: {}", entry.key);
            assert!(!entry.zh.trim().is_empty(), "empty zh for {}", entry.key);
            assert!(!entry.en.trim().is_empty(), "empty en for {}", entry.key);
            assert_eq!(ErrorCode::from_code(entry.code), Some(*error_code));
            assert_eq!(ErrorCode::from_key(entry.key), Some(*error_code));
        }
        assert_eq!(ErrorCode::ALL.len(), 98);
        assert_eq!(
            ErrorCode::from_code(2409),
            Some(ErrorCode::HighlightAlreadyExists)
        );
        assert_eq!(
            ErrorCode::from_code(2023),
            Some(ErrorCode::BookArchivedWithGroup)
        );
        assert_eq!(ErrorCode::from_code(2251), Some(ErrorCode::GroupInvalidId));
        assert_eq!(
            ErrorCode::from_code(2261),
            Some(ErrorCode::GroupArchivedWithParent)
        );
        assert_eq!(ErrorCode::from_code(0), None);
        assert_eq!(ErrorCode::from_code(2309), None);
        assert_eq!(
            ErrorCode::from_key("library.book.conflicting_section_filter"),
            None
        );
        assert_eq!(
            ErrorCode::from_code(2109),
            Some(ErrorCode::BookFileNotDownloaded)
        );
        assert_eq!(
            ErrorCode::BookFileNotDownloaded.key(),
            "library.book.file.not_downloaded"
        );
        assert_eq!(
            ErrorCode::BookFileNotDownloaded.localize(AppLocale::Zh),
            "书籍文件尚未下载到本地。"
        );
        assert_eq!(
            ErrorCode::BookFileNotDownloaded.localize(AppLocale::En),
            "The book file has not been downloaded to this device."
        );
        assert_eq!(ErrorCode::from_key("nonexistent.key"), None);
    }

    #[test]
    fn locale_detection_and_paired_error_share_ids() {
        assert_eq!(AppLocale::default(), AppLocale::En);
        assert_eq!(AppLocale::Zh.as_str(), "zh");
        assert_eq!(AppLocale::En.as_str(), "en");
        assert_eq!(AppLocale::detect_from_tag("zh-CN"), AppLocale::Zh);
        assert_eq!(AppLocale::detect_from_tag("zh_Hans_CN"), AppLocale::Zh);
        assert_eq!(AppLocale::detect_from_tag("en-US"), AppLocale::En);
        assert_eq!(AppLocale::detect_from_tag("ja-JP"), AppLocale::En);

        let paired = PairedClientError::new(
            ErrorCode::BookTitleConflict,
            AppLocale::Zh,
            "op-123",
            Some("item-1".to_owned()),
        );
        assert_eq!(paired.command.operation_id, "op-123");
        assert_eq!(paired.event.operation_id, "op-123");
        assert_eq!(paired.command.error_id, paired.event.error_id);
        assert_eq!(paired.command.code, 2007);
        assert_eq!(paired.event.code, 2007);
        assert_eq!(paired.command.item_id.as_deref(), Some("item-1"));
        assert_eq!(paired.event.message, "已存在同名书籍。");

        let en = PairedClientError::new(ErrorCode::BookNotFound, AppLocale::En, "op-456", None);
        assert_eq!(en.command.code, 2006);
        assert_eq!(en.event.message, "Book not found.");
    }

    #[test]
    fn bounded_error_buffer_clamps_zero_capacity_evicts_oldest_and_clears() {
        let mut zero_buf = BoundedErrorBuffer::new(0);
        let first =
            PairedClientError::new(ErrorCode::BookNotFound, AppLocale::En, "op-0", None).event;
        let second =
            PairedClientError::new(ErrorCode::TagNotFound, AppLocale::En, "op-1", None).event;
        zero_buf.push(first);
        zero_buf.push(second.clone());
        assert_eq!(zero_buf.snapshot(), vec![second]);
        zero_buf.clear();
        assert!(zero_buf.snapshot().is_empty());

        let mut buf = BoundedErrorBuffer::new(2);
        let e1 = PairedClientError::new(ErrorCode::BookNotFound, AppLocale::En, "op-1", None).event;
        let e2 = PairedClientError::new(ErrorCode::TagNotFound, AppLocale::En, "op-2", None).event;
        let e3 = PairedClientError::new(ErrorCode::LocalStartupFailed, AppLocale::En, "op-3", None)
            .event;

        buf.push(e1);
        buf.push(e2.clone());
        buf.push(e3.clone());

        let snap = buf.snapshot();
        assert_eq!(snap.len(), 2);
        assert_eq!(snap[0].error_id, e2.error_id);
        assert_eq!(snap[1].error_id, e3.error_id);

        buf.clear();
        assert!(buf.snapshot().is_empty());
    }

    #[test]
    fn command_and_event_payloads_use_camel_case_serde_wire_format() {
        use serde::de::value::{BorrowedStrDeserializer, Error as DeError, MapDeserializer};

        #[derive(Debug, PartialEq, Eq)]
        enum WireScalar {
            Str(String),
            U32(u32),
            Null,
        }

        struct ScalarSerializer;

        impl serde::Serializer for ScalarSerializer {
            type Ok = WireScalar;
            type Error = DeError;
            type SerializeSeq = serde::ser::Impossible<Self::Ok, Self::Error>;
            type SerializeTuple = serde::ser::Impossible<Self::Ok, Self::Error>;
            type SerializeTupleStruct = serde::ser::Impossible<Self::Ok, Self::Error>;
            type SerializeTupleVariant = serde::ser::Impossible<Self::Ok, Self::Error>;
            type SerializeMap = serde::ser::Impossible<Self::Ok, Self::Error>;
            type SerializeStruct = serde::ser::Impossible<Self::Ok, Self::Error>;
            type SerializeStructVariant = serde::ser::Impossible<Self::Ok, Self::Error>;

            fn serialize_str(self, v: &str) -> Result<Self::Ok, Self::Error> {
                Ok(WireScalar::Str(v.to_owned()))
            }
            fn serialize_u32(self, v: u32) -> Result<Self::Ok, Self::Error> {
                Ok(WireScalar::U32(v))
            }
            fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
                Ok(WireScalar::Null)
            }
            fn serialize_some<T: ?Sized + Serialize>(
                self,
                value: &T,
            ) -> Result<Self::Ok, Self::Error> {
                value.serialize(self)
            }
            fn serialize_unit_variant(
                self,
                _name: &'static str,
                _variant_index: u32,
                variant: &'static str,
            ) -> Result<Self::Ok, Self::Error> {
                Ok(WireScalar::Str(variant.to_owned()))
            }
            fn serialize_bool(self, _: bool) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_i8(self, _: i8) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_i16(self, _: i16) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_i32(self, _: i32) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_i64(self, _: i64) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_u8(self, _: u8) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_u16(self, _: u16) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_u64(self, _: u64) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_f32(self, _: f32) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_f64(self, _: f64) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_char(self, _: char) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_bytes(self, _: &[u8]) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_unit_struct(self, _: &'static str) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_newtype_struct<T: ?Sized + Serialize>(
                self,
                _: &'static str,
                _: &T,
            ) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_newtype_variant<T: ?Sized + Serialize>(
                self,
                _: &'static str,
                _: u32,
                _: &'static str,
                _: &T,
            ) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
                unreachable!()
            }
            fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Self::Error> {
                unreachable!()
            }
            fn serialize_tuple_struct(
                self,
                _: &'static str,
                _: usize,
            ) -> Result<Self::SerializeTupleStruct, Self::Error> {
                unreachable!()
            }
            fn serialize_tuple_variant(
                self,
                _: &'static str,
                _: u32,
                _: &'static str,
                _: usize,
            ) -> Result<Self::SerializeTupleVariant, Self::Error> {
                unreachable!()
            }
            fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
                unreachable!()
            }
            fn serialize_struct(
                self,
                _: &'static str,
                _: usize,
            ) -> Result<Self::SerializeStruct, Self::Error> {
                unreachable!()
            }
            fn serialize_struct_variant(
                self,
                _: &'static str,
                _: u32,
                _: &'static str,
                _: usize,
            ) -> Result<Self::SerializeStructVariant, Self::Error> {
                unreachable!()
            }
        }

        struct StructFieldRecorder(Vec<(&'static str, WireScalar)>);

        impl serde::ser::SerializeStruct for StructFieldRecorder {
            type Ok = Vec<(&'static str, WireScalar)>;
            type Error = DeError;

            fn serialize_field<T: ?Sized + Serialize>(
                &mut self,
                key: &'static str,
                value: &T,
            ) -> Result<(), Self::Error> {
                self.0.push((key, value.serialize(ScalarSerializer)?));
                Ok(())
            }

            fn end(self) -> Result<Self::Ok, Self::Error> {
                Ok(self.0)
            }
        }

        struct StructSerializer;

        impl serde::Serializer for StructSerializer {
            type Ok = Vec<(&'static str, WireScalar)>;
            type Error = DeError;
            type SerializeSeq = serde::ser::Impossible<Self::Ok, Self::Error>;
            type SerializeTuple = serde::ser::Impossible<Self::Ok, Self::Error>;
            type SerializeTupleStruct = serde::ser::Impossible<Self::Ok, Self::Error>;
            type SerializeTupleVariant = serde::ser::Impossible<Self::Ok, Self::Error>;
            type SerializeMap = serde::ser::Impossible<Self::Ok, Self::Error>;
            type SerializeStruct = StructFieldRecorder;
            type SerializeStructVariant = serde::ser::Impossible<Self::Ok, Self::Error>;

            fn serialize_struct(
                self,
                _name: &'static str,
                len: usize,
            ) -> Result<Self::SerializeStruct, Self::Error> {
                Ok(StructFieldRecorder(Vec::with_capacity(len)))
            }
            fn serialize_bool(self, _: bool) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_i8(self, _: i8) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_i16(self, _: i16) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_i32(self, _: i32) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_i64(self, _: i64) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_u8(self, _: u8) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_u16(self, _: u16) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_u32(self, _: u32) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_u64(self, _: u64) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_f32(self, _: f32) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_f64(self, _: f64) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_char(self, _: char) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_str(self, _: &str) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_bytes(self, _: &[u8]) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_unit_struct(self, _: &'static str) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_unit_variant(
                self,
                _: &'static str,
                _: u32,
                _: &'static str,
            ) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_newtype_struct<T: ?Sized + Serialize>(
                self,
                _: &'static str,
                _: &T,
            ) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_newtype_variant<T: ?Sized + Serialize>(
                self,
                _: &'static str,
                _: u32,
                _: &'static str,
                _: &T,
            ) -> Result<Self::Ok, Self::Error> {
                unreachable!()
            }
            fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
                unreachable!()
            }
            fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Self::Error> {
                unreachable!()
            }
            fn serialize_tuple_struct(
                self,
                _: &'static str,
                _: usize,
            ) -> Result<Self::SerializeTupleStruct, Self::Error> {
                unreachable!()
            }
            fn serialize_tuple_variant(
                self,
                _: &'static str,
                _: u32,
                _: &'static str,
                _: usize,
            ) -> Result<Self::SerializeTupleVariant, Self::Error> {
                unreachable!()
            }
            fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
                unreachable!()
            }
            fn serialize_struct_variant(
                self,
                _: &'static str,
                _: u32,
                _: &'static str,
                _: usize,
            ) -> Result<Self::SerializeStructVariant, Self::Error> {
                unreachable!()
            }
        }

        impl<'de> serde::de::IntoDeserializer<'de, DeError> for &'de WireScalar {
            type Deserializer = Self;
            fn into_deserializer(self) -> Self {
                self
            }
        }

        impl<'de> serde::Deserializer<'de> for &'de WireScalar {
            type Error = DeError;

            fn deserialize_any<V: serde::de::Visitor<'de>>(
                self,
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                match self {
                    WireScalar::Str(s) => visitor.visit_borrowed_str(s),
                    WireScalar::U32(n) => visitor.visit_u32(*n),
                    WireScalar::Null => visitor.visit_none(),
                }
            }

            fn deserialize_option<V: serde::de::Visitor<'de>>(
                self,
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                match self {
                    WireScalar::Null => visitor.visit_none(),
                    other => visitor.visit_some(other),
                }
            }

            fn deserialize_enum<V: serde::de::Visitor<'de>>(
                self,
                name: &'static str,
                variants: &'static [&'static str],
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                match self {
                    WireScalar::Str(s) => {
                        BorrowedStrDeserializer::new(s).deserialize_enum(name, variants, visitor)
                    }
                    _ => Err(serde::de::Error::custom("expected string enum variant")),
                }
            }

            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
                bytes byte_buf unit unit_struct newtype_struct seq tuple
                tuple_struct map struct identifier ignored_any
            }
        }

        let paired = PairedClientError::new(
            ErrorCode::BookTitleConflict,
            AppLocale::Zh,
            "op-wire",
            Some("book-42".to_owned()),
        );

        let cmd_fields = paired.command.serialize(StructSerializer).unwrap();
        assert_eq!(
            cmd_fields,
            vec![
                ("operationId", WireScalar::Str("op-wire".to_owned())),
                ("errorId", WireScalar::Str(paired.command.error_id.clone())),
                ("code", WireScalar::U32(2007)),
                (
                    "key",
                    WireScalar::Str("library.book.title_conflict".to_owned())
                ),
                ("itemId", WireScalar::Str("book-42".to_owned())),
            ]
        );
        let decoded_cmd = CommandErrorPayload::deserialize(MapDeserializer::new(
            cmd_fields.iter().map(|(k, v)| (*k, v)),
        ))
        .unwrap();
        assert_eq!(decoded_cmd, paired.command);

        let event_none =
            PairedClientError::new(ErrorCode::TagNotFound, AppLocale::En, "op-ev", None).event;
        let ev_fields = event_none.serialize(StructSerializer).unwrap();
        assert_eq!(
            ev_fields,
            vec![
                ("operationId", WireScalar::Str("op-ev".to_owned())),
                ("errorId", WireScalar::Str(event_none.error_id.clone())),
                ("code", WireScalar::U32(2214)),
                ("key", WireScalar::Str("library.tag.not_found".to_owned())),
                ("locale", WireScalar::Str("en".to_owned())),
                ("message", WireScalar::Str("Tag not found.".to_owned())),
                ("itemId", WireScalar::Null),
            ]
        );
        let decoded_ev = ErrorEventPayload::deserialize(MapDeserializer::new(
            ev_fields.iter().map(|(k, v)| (*k, v)),
        ))
        .unwrap();
        assert_eq!(decoded_ev, event_none);
    }
}
