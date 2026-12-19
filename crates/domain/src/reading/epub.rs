//! EPUB locator primitives, resource paths, fragments, and CFI value objects.

use serde::{Deserialize, Serialize};

use super::progress::ReadingUnitOffset;
use crate::DomainError;
use crate::macros::impl_string_value_object;

/// Validated EPUB container-internal resource path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct EpubResourcePath(String);

impl EpubResourcePath {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        if raw.is_empty()
            || raw.trim() != raw
            || raw.chars().any(char::is_control)
            || raw.contains('\\')
            || raw.starts_with('/')
            || raw.split('/').any(|segment| segment.is_empty() || segment == "..")
        {
            return Err(DomainError::InvalidLocator { kind: "epub_resource_path" });
        }
        Ok(Self(raw))
    }
}
impl_string_value_object!(EpubResourcePath);

/// Validated EPUB XML fragment identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct EpubFragment(String);

impl EpubFragment {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        if raw.is_empty()
            || raw.trim() != raw
            || raw.chars().any(char::is_control)
            || raw.contains('#')
        {
            return Err(DomainError::InvalidLocator { kind: "epub_fragment" });
        }
        Ok(Self(raw))
    }
}
impl_string_value_object!(EpubFragment);

fn split_next_unescaped_comma(input: &str) -> Option<(&str, &str)> {
    let mut escaped = false;
    for (idx, ch) in input.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '^' {
            escaped = true;
        } else if ch == ',' {
            let (head, tail) = input.split_at_checked(idx)?;
            let rest = tail.strip_prefix(',')?;
            return Some((head, rest));
        }
    }
    None
}

fn split_range_cfi_parts(raw: &str) -> Result<(&str, &str, &str), DomainError> {
    let inner = if let Some(rest) = raw.strip_prefix("epubcfi(") {
        rest.strip_suffix(')')
            .ok_or(DomainError::InvalidLocator { kind: "epub_range_cfi" })?
    } else if raw.starts_with('/') {
        raw
    } else {
        return Err(DomainError::InvalidLocator { kind: "epub_range_cfi" });
    };
    let (parent, after_parent) = split_next_unescaped_comma(inner)
        .ok_or(DomainError::InvalidLocator { kind: "epub_range_cfi" })?;
    let (start, end) = split_next_unescaped_comma(after_parent)
        .ok_or(DomainError::InvalidLocator { kind: "epub_range_cfi" })?;
    if split_next_unescaped_comma(end).is_some()
        || !parent.starts_with('/')
        || parent.len() < 2
        || start.is_empty()
        || end.is_empty()
        || inner.trim() != inner
        || inner.chars().any(char::is_control)
    {
        return Err(DomainError::InvalidLocator { kind: "epub_range_cfi" });
    }
    Ok((parent, start, end))
}

/// Validated EPUB point CFI string.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct EpubPointCfi(String);

impl EpubPointCfi {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        let inner = if let Some(rest) = raw.strip_prefix("epubcfi(") {
            rest.strip_suffix(')')
                .ok_or(DomainError::InvalidLocator { kind: "epub_point_cfi" })?
        } else if raw.starts_with('/') {
            raw.as_str()
        } else {
            return Err(DomainError::InvalidLocator { kind: "epub_point_cfi" });
        };
        if !inner.starts_with('/')
            || inner.len() < 2
            || inner.trim() != inner
            || inner.chars().any(char::is_control)
            || split_next_unescaped_comma(inner).is_some()
        {
            return Err(DomainError::InvalidLocator { kind: "epub_point_cfi" });
        }
        Ok(Self(raw))
    }
}
impl_string_value_object!(EpubPointCfi);

/// Validated EPUB range CFI string with fallible point decomposition.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct EpubRangeCfi(String);

impl EpubRangeCfi {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        split_range_cfi_parts(&raw)?;
        Ok(Self(raw))
    }

    pub fn start_point(&self) -> Result<EpubPointCfi, DomainError> {
        let (parent, start, _) = split_range_cfi_parts(&self.0)?;
        EpubPointCfi::parse(format!("epubcfi({parent}{start})"))
    }

    pub fn end_point(&self) -> Result<EpubPointCfi, DomainError> {
        let (parent, _, end) = split_range_cfi_parts(&self.0)?;
        EpubPointCfi::parse(format!("epubcfi({parent}{end})"))
    }
}
impl_string_value_object!(EpubRangeCfi);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum EpubPointTarget {
    Cfi(EpubPointCfi),
    UnitOffset(ReadingUnitOffset),
}

#[cfg(test)]
mod tests {
    use crate::DomainError;

    use super::{EpubFragment, EpubPointCfi, EpubRangeCfi, EpubResourcePath};

    #[test]
    fn epub_resource_path_fragment_and_cfi_boundaries() {
        for ok_path in ["ch1.xhtml", "OEBPS/text/c1.xhtml", "OEBPS/ch..1.xhtml"] {
            assert_eq!(EpubResourcePath::parse(ok_path.to_owned()).as_ref().map(EpubResourcePath::as_str), Ok(ok_path));
        }
        for bad_path in ["", "   ", " ch1.xhtml", "ch1.xhtml ", "a\0b", "a\\b", "/ch1.xhtml", "a/", "a//b", "../a.xhtml", "OEBPS/../a.xhtml", "a/.."] {
            assert_eq!(EpubResourcePath::parse(bad_path.to_owned()), Err(DomainError::InvalidLocator { kind: "epub_resource_path" }));
        }
        for ok_frag in ["sec-1", "fn_2"] {
            assert!(EpubFragment::parse(ok_frag.to_owned()).is_ok());
        }
        for bad_frag in ["", "   ", " sec", "sec ", "#sec", "a#b", "a\nb", "a\0b"] {
            assert_eq!(EpubFragment::parse(bad_frag.to_owned()), Err(DomainError::InvalidLocator { kind: "epub_fragment" }));
        }
        assert!(EpubPointCfi::parse("epubcfi(/6/2!/4/2:0)".to_owned()).is_ok());
        assert!(EpubPointCfi::parse("epubcfi(/6/2!/4/2[a^,b]:0)".to_owned()).is_ok());
        assert!(EpubPointCfi::parse("/6/2!/4/2:0".to_owned()).is_ok());
        assert!(EpubPointCfi::parse("/6/2".to_owned()).is_ok());
        for bad_point in ["", "/", "6/2", "/6/2 ", "epubcfi(/6/2", "epubcfi()", "epubcfi(/)", "epubcfi(6/2)", "epubcfi(/6/2,/1:0,/1:5)", "/6/2,/1:0,/1:5", "epubcfi(/6/2[a^^],/1:0,/1:5)", "epubcfi(/6/2\n)"] {
            assert_eq!(EpubPointCfi::parse(bad_point.to_owned()), Err(DomainError::InvalidLocator { kind: "epub_point_cfi" }));
        }
        let range = EpubRangeCfi::parse("epubcfi(/6/2,/1:0,/1:5)".to_owned());
        assert_eq!(range.as_ref().ok().and_then(|r| r.start_point().ok()).as_ref().map(EpubPointCfi::as_str), Some("epubcfi(/6/2/1:0)"));
        assert_eq!(range.as_ref().ok().and_then(|r| r.end_point().ok()).as_ref().map(EpubPointCfi::as_str), Some("epubcfi(/6/2/1:5)"));
        let escaped = EpubRangeCfi::parse("epubcfi(/6/2,/1:0[a^,b],/1:5[c^,d])".to_owned());
        assert_eq!(escaped.as_ref().ok().and_then(|r| r.start_point().ok()).as_ref().map(EpubPointCfi::as_str), Some("epubcfi(/6/2/1:0[a^,b])"));
        assert_eq!(escaped.as_ref().ok().and_then(|r| r.end_point().ok()).as_ref().map(EpubPointCfi::as_str), Some("epubcfi(/6/2/1:5[c^,d])"));
        for bad_range in ["", "epubcfi(/6/2!/4/2:0)", "epubcfi(/6/2,/1:0)", "epubcfi(/6/2,/1:0,/1:5,/1:9)", "epubcfi(/6/2,,/1:5)", "epubcfi(/6/2,/1:0,)", "epubcfi(6/2,/1:0,/1:5)", "epubcfi(/6/2,/1:0,/1:5\n)"] {
            assert_eq!(EpubRangeCfi::parse(bad_range.to_owned()), Err(DomainError::InvalidLocator { kind: "epub_range_cfi" }));
        }
    }
}
