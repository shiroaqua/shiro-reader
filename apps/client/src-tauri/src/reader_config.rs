use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::RwLock,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use error_catalog::ErrorCode;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use tempfile::NamedTempFile;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, TableLike};
use tracing::warn;

pub const READER_SETTINGS_SCHEMA_VERSION: u32 = 1;
pub const READER_CONFIG_DIR_NAME: &str = "reader";
pub const READER_COMMON_FILE_NAME: &str = "common.toml";
pub const READER_FONTS_DIR_NAME: &str = "reader_fonts";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReaderSurfacePreset {
    #[default]
    Default,
    PaperLight,
    SepiaWarm,
    EyeGreen,
    NightDark,
    AmoledBlack,
}

impl ReaderSurfacePreset {
    fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::PaperLight => "paper_light",
            Self::SepiaWarm => "sepia_warm",
            Self::EyeGreen => "eye_green",
            Self::NightDark => "night_dark",
            Self::AmoledBlack => "amoled_black",
        }
    }

    fn parse_str(raw: &str) -> Result<Self> {
        match raw {
            "default" => Ok(Self::Default),
            "paper_light" => Ok(Self::PaperLight),
            "sepia_warm" => Ok(Self::SepiaWarm),
            "eye_green" => Ok(Self::EyeGreen),
            "night_dark" => Ok(Self::NightDark),
            "amoled_black" => Ok(Self::AmoledBlack),
            _ => bail!("invalid reader surface preset '{raw}'"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReaderFontPreset {
    Sans,
    Serif,
    Mono,
}

impl ReaderFontPreset {
    fn as_str(self) -> &'static str {
        match self {
            Self::Sans => "sans",
            Self::Serif => "serif",
            Self::Mono => "mono",
        }
    }

    fn parse_str(raw: &str) -> Result<Self> {
        match raw {
            "sans" => Ok(Self::Sans),
            "serif" => Ok(Self::Serif),
            "mono" => Ok(Self::Mono),
            _ => bail!("invalid reader font preset '{raw}'"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum ReaderFontChoiceDto {
    #[default]
    Publisher,
    Preset {
        preset: ReaderFontPreset,
    },
    System {
        family: String,
    },
    Custom {
        font_id: String,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReaderTextAlign {
    #[default]
    Auto,
    Start,
    Justify,
}

impl ReaderTextAlign {
    fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Start => "start",
            Self::Justify => "justify",
        }
    }

    fn parse_str(raw: &str) -> Result<Self> {
        match raw {
            "auto" => Ok(Self::Auto),
            "start" => Ok(Self::Start),
            "justify" => Ok(Self::Justify),
            _ => bail!("invalid text_align '{raw}'"),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReaderHyphenation {
    #[default]
    Auto,
    None,
}

impl ReaderHyphenation {
    fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::None => "none",
        }
    }

    fn parse_str(raw: &str) -> Result<Self> {
        match raw {
            "auto" => Ok(Self::Auto),
            "none" => Ok(Self::None),
            _ => bail!("invalid hyphenation '{raw}'"),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReaderFlowMode {
    #[default]
    Paginated,
    Scrolled,
}

impl ReaderFlowMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Paginated => "paginated",
            Self::Scrolled => "scrolled",
        }
    }

    fn parse_str(raw: &str) -> Result<Self> {
        match raw {
            "paginated" => Ok(Self::Paginated),
            "scrolled" => Ok(Self::Scrolled),
            _ => bail!("invalid flow mode '{raw}'"),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReaderFontWeightDto {
    #[default]
    Auto,
    Weight(u16),
}

impl specta::Type for ReaderFontWeightDto {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Reference(specta_typescript::define("\"auto\" | number"))
    }
}

impl Serialize for ReaderFontWeightDto {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::Weight(w) => serializer.serialize_u16(*w),
        }
    }
}

impl<'de> Deserialize<'de> for ReaderFontWeightDto {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = ReaderFontWeightDto;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(r#""auto" or a numeric font weight"#)
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                if value == "auto" {
                    Ok(ReaderFontWeightDto::Auto)
                } else {
                    Err(E::custom(format!("unexpected fontWeight string: {value}")))
                }
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                let clamped = u16::try_from(value).unwrap_or(u16::MAX);
                Ok(ReaderFontWeightDto::Weight(clamped))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                if value <= 0 {
                    Ok(ReaderFontWeightDto::Weight(0))
                } else {
                    let clamped = u16::try_from(value).unwrap_or(u16::MAX);
                    Ok(ReaderFontWeightDto::Weight(clamped))
                }
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
                if !value.is_finite() {
                    Ok(ReaderFontWeightDto::Auto)
                } else if value <= 0.0 {
                    Ok(ReaderFontWeightDto::Weight(0))
                } else {
                    Ok(ReaderFontWeightDto::Weight(
                        value.round().clamp(0.0, f64::from(u16::MAX)) as u16,
                    ))
                }
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum ReaderParagraphIndentDto {
    #[default]
    Auto,
    Em(f64),
}

impl specta::Type for ReaderParagraphIndentDto {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Reference(specta_typescript::define("\"auto\" | number"))
    }
}

impl Serialize for ReaderParagraphIndentDto {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::Em(em) => serializer.serialize_f64(*em),
        }
    }
}

impl<'de> Deserialize<'de> for ReaderParagraphIndentDto {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = ReaderParagraphIndentDto;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(r#""auto" or a numeric paragraph indent in em"#)
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                if value == "auto" {
                    Ok(ReaderParagraphIndentDto::Auto)
                } else {
                    Err(E::custom(format!(
                        "unexpected paragraphIndentEm string: {value}"
                    )))
                }
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(ReaderParagraphIndentDto::Em(value as f64))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                Ok(ReaderParagraphIndentDto::Em(value as f64))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
                Ok(ReaderParagraphIndentDto::Em(value))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReaderColumnCountDto {
    #[default]
    Auto,
    One,
    Two,
}

impl specta::Type for ReaderColumnCountDto {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Reference(specta_typescript::define("\"auto\" | 1 | 2"))
    }
}

impl Serialize for ReaderColumnCountDto {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::One => serializer.serialize_u8(1),
            Self::Two => serializer.serialize_u8(2),
        }
    }
}

impl<'de> Deserialize<'de> for ReaderColumnCountDto {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = ReaderColumnCountDto;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(r#""auto", 1, or 2"#)
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                if value == "auto" {
                    Ok(ReaderColumnCountDto::Auto)
                } else {
                    Err(E::custom(format!("unexpected columnCount string: {value}")))
                }
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                match value {
                    1 => Ok(ReaderColumnCountDto::One),
                    2 => Ok(ReaderColumnCountDto::Two),
                    _ => Err(E::custom(format!("invalid columnCount number: {value}"))),
                }
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                match value {
                    1 => Ok(ReaderColumnCountDto::One),
                    2 => Ok(ReaderColumnCountDto::Two),
                    _ => Err(E::custom(format!("invalid columnCount number: {value}"))),
                }
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
                if value.is_finite() && value.fract() == 0.0 {
                    match value as i64 {
                        1 => Ok(ReaderColumnCountDto::One),
                        2 => Ok(ReaderColumnCountDto::Two),
                        _ => Err(E::custom(format!("invalid columnCount number: {value}"))),
                    }
                } else {
                    Err(E::custom(format!("invalid columnCount number: {value}")))
                }
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum CustomFontFormat {
    Ttf,
    Otf,
}

impl CustomFontFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Ttf => "ttf",
            Self::Otf => "otf",
        }
    }

    pub const fn mime_type(self) -> &'static str {
        match self {
            Self::Ttf => "font/ttf",
            Self::Otf => "font/otf",
        }
    }

    fn parse_str(raw: &str) -> Result<Self> {
        match raw {
            "ttf" => Ok(Self::Ttf),
            "otf" => Ok(Self::Otf),
            _ => bail!("invalid custom font format '{raw}'"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CustomFontMetaDto {
    pub font_id: String,
    pub family_name: String,
    pub file_name: String,
    pub format: CustomFontFormat,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct ReaderAppearanceSettingsDto {
    pub surface: ReaderSurfacePreset,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct ReaderTypographySettingsDto {
    pub font: ReaderFontChoiceDto,
    pub font_size_px: f64,
    pub font_weight: ReaderFontWeightDto,
    pub line_height: f64,
    pub letter_spacing_em: f64,
    pub word_spacing_em: f64,
    pub text_align: ReaderTextAlign,
    pub hyphenation: ReaderHyphenation,
    pub override_publisher_styles: bool,
}

impl Default for ReaderTypographySettingsDto {
    fn default() -> Self {
        Self {
            font: ReaderFontChoiceDto::Publisher,
            font_size_px: 18.0,
            font_weight: ReaderFontWeightDto::Auto,
            line_height: 1.75,
            letter_spacing_em: 0.0,
            word_spacing_em: 0.0,
            text_align: ReaderTextAlign::Auto,
            hyphenation: ReaderHyphenation::Auto,
            override_publisher_styles: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct ReaderLayoutSettingsDto {
    pub paragraph_spacing_em: f64,
    pub paragraph_indent_em: ReaderParagraphIndentDto,
    pub page_margin_inline_px: f64,
    pub page_margin_block_px: f64,
    pub max_inline_size_px: f64,
    pub column_count: ReaderColumnCountDto,
    pub column_gap_percent: f64,
}

impl Default for ReaderLayoutSettingsDto {
    fn default() -> Self {
        Self {
            paragraph_spacing_em: 0.75,
            paragraph_indent_em: ReaderParagraphIndentDto::Auto,
            page_margin_inline_px: 8.0,
            page_margin_block_px: 8.0,
            max_inline_size_px: 760.0,
            column_count: ReaderColumnCountDto::Auto,
            column_gap_percent: 6.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct ReaderBehaviorSettingsDto {
    pub flow: ReaderFlowMode,
    pub animated_page_turn: bool,
    pub tap_zones_enabled: bool,
    pub show_page_number: bool,
    pub seamless_scroll: bool,
}

impl Default for ReaderBehaviorSettingsDto {
    fn default() -> Self {
        Self {
            flow: ReaderFlowMode::Paginated,
            animated_page_turn: true,
            tap_zones_enabled: false,
            show_page_number: true,
            seamless_scroll: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct ReaderProfileDto {
    pub appearance: ReaderAppearanceSettingsDto,
    pub typography: ReaderTypographySettingsDto,
    pub layout: ReaderLayoutSettingsDto,
    pub behavior: ReaderBehaviorSettingsDto,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct ReaderAppearancePatchDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<ReaderSurfacePreset>,
}

impl ReaderAppearancePatchDto {
    pub fn is_empty(&self) -> bool {
        self.surface.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct ReaderTypographyPatchDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<ReaderFontChoiceDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_size_px: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_weight: Option<ReaderFontWeightDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_height: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub letter_spacing_em: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub word_spacing_em: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_align: Option<ReaderTextAlign>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hyphenation: Option<ReaderHyphenation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub override_publisher_styles: Option<bool>,
}

impl ReaderTypographyPatchDto {
    pub fn is_empty(&self) -> bool {
        self.font.is_none()
            && self.font_size_px.is_none()
            && self.font_weight.is_none()
            && self.line_height.is_none()
            && self.letter_spacing_em.is_none()
            && self.word_spacing_em.is_none()
            && self.text_align.is_none()
            && self.hyphenation.is_none()
            && self.override_publisher_styles.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct ReaderLayoutPatchDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paragraph_spacing_em: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paragraph_indent_em: Option<ReaderParagraphIndentDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_margin_inline_px: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_margin_block_px: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_inline_size_px: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column_count: Option<ReaderColumnCountDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column_gap_percent: Option<f64>,
}

impl ReaderLayoutPatchDto {
    pub fn is_empty(&self) -> bool {
        self.paragraph_spacing_em.is_none()
            && self.paragraph_indent_em.is_none()
            && self.page_margin_inline_px.is_none()
            && self.page_margin_block_px.is_none()
            && self.max_inline_size_px.is_none()
            && self.column_count.is_none()
            && self.column_gap_percent.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct ReaderBehaviorPatchDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow: Option<ReaderFlowMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animated_page_turn: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tap_zones_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_page_number: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seamless_scroll: Option<bool>,
}

impl ReaderBehaviorPatchDto {
    pub fn is_empty(&self) -> bool {
        self.flow.is_none()
            && self.animated_page_turn.is_none()
            && self.tap_zones_enabled.is_none()
            && self.show_page_number.is_none()
            && self.seamless_scroll.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct ReaderProfilePatchDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub appearance: Option<ReaderAppearancePatchDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub typography: Option<ReaderTypographyPatchDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<ReaderLayoutPatchDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behavior: Option<ReaderBehaviorPatchDto>,
}

impl ReaderProfilePatchDto {
    pub fn is_empty(&self) -> bool {
        self.appearance
            .as_ref()
            .is_none_or(ReaderAppearancePatchDto::is_empty)
            && self
                .typography
                .as_ref()
                .is_none_or(ReaderTypographyPatchDto::is_empty)
            && self
                .layout
                .as_ref()
                .is_none_or(ReaderLayoutPatchDto::is_empty)
            && self
                .behavior
                .as_ref()
                .is_none_or(ReaderBehaviorPatchDto::is_empty)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReaderSettingsConfig {
    pub schema_version: u32,
    pub global: ReaderProfileDto,
    pub book_overrides: BTreeMap<String, ReaderProfilePatchDto>,
    pub custom_fonts: Vec<CustomFontMetaDto>,
}

impl Default for ReaderSettingsConfig {
    fn default() -> Self {
        Self {
            schema_version: READER_SETTINGS_SCHEMA_VERSION,
            global: ReaderProfileDto::default(),
            book_overrides: BTreeMap::new(),
            custom_fonts: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "shiro://reader-settings")]
pub struct ReaderSettingsSnapshotDto {
    pub global: ReaderProfileDto,
    pub book_overrides: BTreeMap<String, ReaderProfilePatchDto>,
    pub custom_fonts: Vec<CustomFontMetaDto>,
    pub font_url_base: String,
    pub can_enumerate_system_fonts: bool,
}

/// Validates and normalizes a BLAKE3 hex hash string into lowercase 64-char hex.
pub fn normalize_book_hash(raw: &str) -> Result<String, ErrorCode> {
    let trimmed = raw.trim();
    let parsed = blake3::Hash::from_hex(trimmed.as_bytes())
        .map_err(|_| ErrorCode::BookFileInvalidHashFormat)?;
    Ok(parsed.to_hex().to_string())
}

fn clamp_finite_f64(value: f64, min: f64, max: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

fn clamp_optional_finite_f64(value: Option<f64>, min: f64, max: f64) -> Option<f64> {
    value.and_then(|v| v.is_finite().then(|| v.clamp(min, max)))
}

fn sanitize_font_weight(weight: ReaderFontWeightDto) -> ReaderFontWeightDto {
    match weight {
        ReaderFontWeightDto::Auto => ReaderFontWeightDto::Auto,
        ReaderFontWeightDto::Weight(raw) => {
            let clamped = raw.clamp(300, 700);
            let snapped = ((clamped + 50) / 100) * 100;
            ReaderFontWeightDto::Weight(snapped.clamp(300, 700))
        }
    }
}

fn sanitize_paragraph_indent(
    indent: ReaderParagraphIndentDto,
    fallback: ReaderParagraphIndentDto,
) -> ReaderParagraphIndentDto {
    match indent {
        ReaderParagraphIndentDto::Auto => ReaderParagraphIndentDto::Auto,
        ReaderParagraphIndentDto::Em(em) => {
            if em.is_finite() {
                ReaderParagraphIndentDto::Em(em.clamp(0.0, 4.0))
            } else {
                fallback
            }
        }
    }
}

fn sanitize_font_choice(
    choice: ReaderFontChoiceDto,
    valid_font_ids: Option<&HashSet<&str>>,
) -> ReaderFontChoiceDto {
    match choice {
        ReaderFontChoiceDto::Publisher => ReaderFontChoiceDto::Publisher,
        ReaderFontChoiceDto::Preset { preset } => ReaderFontChoiceDto::Preset { preset },
        ReaderFontChoiceDto::System { family } => {
            let trimmed = family.trim();
            if trimmed.is_empty() {
                ReaderFontChoiceDto::Publisher
            } else {
                ReaderFontChoiceDto::System {
                    family: trimmed.to_owned(),
                }
            }
        }
        ReaderFontChoiceDto::Custom { font_id } => {
            let Ok(normalized) = normalize_book_hash(&font_id) else {
                return ReaderFontChoiceDto::Publisher;
            };
            if let Some(valid) = valid_font_ids
                && !valid.contains(normalized.as_str())
            {
                return ReaderFontChoiceDto::Publisher;
            }
            ReaderFontChoiceDto::Custom {
                font_id: normalized,
            }
        }
    }
}

pub fn sanitize_profile(
    profile: ReaderProfileDto,
    valid_font_ids: Option<&HashSet<&str>>,
) -> ReaderProfileDto {
    let defaults = ReaderProfileDto::default();
    ReaderProfileDto {
        appearance: profile.appearance,
        typography: ReaderTypographySettingsDto {
            font: sanitize_font_choice(profile.typography.font, valid_font_ids),
            font_size_px: clamp_finite_f64(
                profile.typography.font_size_px,
                12.0,
                48.0,
                defaults.typography.font_size_px,
            ),
            font_weight: sanitize_font_weight(profile.typography.font_weight),
            line_height: clamp_finite_f64(
                profile.typography.line_height,
                1.2,
                2.4,
                defaults.typography.line_height,
            ),
            letter_spacing_em: clamp_finite_f64(
                profile.typography.letter_spacing_em,
                -0.05,
                0.3,
                defaults.typography.letter_spacing_em,
            ),
            word_spacing_em: clamp_finite_f64(
                profile.typography.word_spacing_em,
                0.0,
                0.5,
                defaults.typography.word_spacing_em,
            ),
            text_align: profile.typography.text_align,
            hyphenation: profile.typography.hyphenation,
            override_publisher_styles: profile.typography.override_publisher_styles,
        },
        layout: ReaderLayoutSettingsDto {
            paragraph_spacing_em: clamp_finite_f64(
                profile.layout.paragraph_spacing_em,
                0.0,
                2.5,
                defaults.layout.paragraph_spacing_em,
            ),
            paragraph_indent_em: sanitize_paragraph_indent(
                profile.layout.paragraph_indent_em,
                defaults.layout.paragraph_indent_em,
            ),
            page_margin_inline_px: clamp_finite_f64(
                profile.layout.page_margin_inline_px,
                8.0,
                120.0,
                defaults.layout.page_margin_inline_px,
            ),
            page_margin_block_px: clamp_finite_f64(
                profile.layout.page_margin_block_px,
                8.0,
                96.0,
                defaults.layout.page_margin_block_px,
            ),
            max_inline_size_px: clamp_finite_f64(
                profile.layout.max_inline_size_px,
                480.0,
                1400.0,
                defaults.layout.max_inline_size_px,
            ),
            column_count: profile.layout.column_count,
            column_gap_percent: clamp_finite_f64(
                profile.layout.column_gap_percent,
                3.0,
                12.0,
                defaults.layout.column_gap_percent,
            ),
        },
        behavior: profile.behavior,
    }
}

pub fn sanitize_patch(
    patch: ReaderProfilePatchDto,
    valid_font_ids: Option<&HashSet<&str>>,
) -> ReaderProfilePatchDto {
    let appearance = patch.appearance.filter(|a| !a.is_empty());

    let typography = patch
        .typography
        .map(|t| ReaderTypographyPatchDto {
            font: t.font.map(|choice| sanitize_font_choice(choice, valid_font_ids)),
            font_size_px: clamp_optional_finite_f64(t.font_size_px, 12.0, 48.0),
            font_weight: t.font_weight.map(sanitize_font_weight),
            line_height: clamp_optional_finite_f64(t.line_height, 1.2, 2.4),
            letter_spacing_em: clamp_optional_finite_f64(t.letter_spacing_em, -0.05, 0.3),
            word_spacing_em: clamp_optional_finite_f64(t.word_spacing_em, 0.0, 0.5),
            text_align: t.text_align,
            hyphenation: t.hyphenation,
            override_publisher_styles: t.override_publisher_styles,
        })
        .filter(|t| !t.is_empty());

    let layout = patch
        .layout
        .map(|l| ReaderLayoutPatchDto {
            paragraph_spacing_em: clamp_optional_finite_f64(l.paragraph_spacing_em, 0.0, 2.5),
            paragraph_indent_em: l.paragraph_indent_em.and_then(|indent| match indent {
                ReaderParagraphIndentDto::Auto => Some(ReaderParagraphIndentDto::Auto),
                ReaderParagraphIndentDto::Em(em) => {
                    em.is_finite().then(|| ReaderParagraphIndentDto::Em(em.clamp(0.0, 4.0)))
                }
            }),
            page_margin_inline_px: clamp_optional_finite_f64(l.page_margin_inline_px, 8.0, 120.0),
            page_margin_block_px: clamp_optional_finite_f64(l.page_margin_block_px, 8.0, 96.0),
            max_inline_size_px: clamp_optional_finite_f64(l.max_inline_size_px, 480.0, 1400.0),
            column_count: l.column_count,
            column_gap_percent: clamp_optional_finite_f64(l.column_gap_percent, 3.0, 12.0),
        })
        .filter(|l| !l.is_empty());

    let behavior = patch.behavior.filter(|b| !b.is_empty());

    ReaderProfilePatchDto {
        appearance,
        typography,
        layout,
        behavior,
    }
}

/// Pure-local client reader settings and custom font manifest store (`reader/common.toml` + `reader/<book_hash>.toml`).
///
/// Kept completely isolated from library SQLite databases so reader preferences survive library
/// root switches and repairs.
pub struct ReaderConfigStore {
    reader_dir: PathBuf,
    common_path: PathBuf,
    fonts_dir: PathBuf,
    state: RwLock<ReaderSettingsConfig>,
}

impl ReaderConfigStore {
    pub fn load_or_init(config_dir: impl Into<PathBuf>) -> Result<Self> {
        let config_dir = config_dir.into();
        let reader_dir = config_dir.join(READER_CONFIG_DIR_NAME);
        let common_path = reader_dir.join(READER_COMMON_FILE_NAME);
        let fonts_dir = config_dir.join(READER_FONTS_DIR_NAME);
        let initial = Self::read_and_validate(&reader_dir, &common_path)?;

        Ok(Self {
            reader_dir,
            common_path,
            fonts_dir,
            state: RwLock::new(initial),
        })
    }

    pub fn reader_dir(&self) -> &Path {
        &self.reader_dir
    }

    pub fn common_path(&self) -> &Path {
        &self.common_path
    }

    pub fn book_override_path(&self, book_hash: &str) -> Result<PathBuf, ErrorCode> {
        let normalized = normalize_book_hash(book_hash)?;
        Ok(self.book_override_path_normalized(&normalized))
    }

    fn book_override_path_normalized(&self, normalized_hash: &str) -> PathBuf {
        self.reader_dir.join(format!("{normalized_hash}.toml"))
    }

    pub fn fonts_dir(&self) -> &Path {
        &self.fonts_dir
    }

    pub fn snapshot(
        &self,
        font_url_base: String,
        can_enumerate_system_fonts: bool,
    ) -> ReaderSettingsSnapshotDto {
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        Self::snapshot_from_config(&guard, font_url_base, can_enumerate_system_fonts)
    }

    pub fn update_global(
        &self,
        profile: ReaderProfileDto,
        font_url_base: String,
        can_enumerate_system_fonts: bool,
    ) -> Result<ReaderSettingsSnapshotDto, ErrorCode> {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let mut next = guard.clone();
        let valid_font_ids: HashSet<&str> = next
            .custom_fonts
            .iter()
            .map(|font| font.font_id.as_str())
            .collect();
        next.global = sanitize_profile(profile, Some(&valid_font_ids));
        if let Err(err) = self.persist_common(&next) {
            warn!(error = %err, "failed to persist global reader settings in common.toml");
            return Err(ErrorCode::ConfigSaveFailed);
        }
        *guard = next;
        Ok(Self::snapshot_from_config(
            &guard,
            font_url_base,
            can_enumerate_system_fonts,
        ))
    }

    pub fn set_book_override(
        &self,
        book_hash: &str,
        patch: ReaderProfilePatchDto,
        font_url_base: String,
        can_enumerate_system_fonts: bool,
    ) -> Result<ReaderSettingsSnapshotDto, ErrorCode> {
        let normalized_hash = normalize_book_hash(book_hash)?;
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let mut next = guard.clone();
        let valid_font_ids: HashSet<&str> = next
            .custom_fonts
            .iter()
            .map(|font| font.font_id.as_str())
            .collect();
        let sanitized = sanitize_patch(patch, Some(&valid_font_ids));

        if sanitized.is_empty() {
            next.book_overrides.remove(&normalized_hash);
            if let Err(err) = self.remove_book_override_file(&normalized_hash) {
                warn!(error = %err, "failed to remove empty reader book override file");
                return Err(ErrorCode::ConfigSaveFailed);
            }
        } else {
            if let Err(err) = self.persist_book_override(&normalized_hash, &sanitized) {
                warn!(error = %err, "failed to persist reader book override");
                return Err(ErrorCode::ConfigSaveFailed);
            }
            next.book_overrides.insert(normalized_hash, sanitized);
        }

        *guard = next;
        Ok(Self::snapshot_from_config(
            &guard,
            font_url_base,
            can_enumerate_system_fonts,
        ))
    }

    pub fn reset_book_override(
        &self,
        book_hash: &str,
        font_url_base: String,
        can_enumerate_system_fonts: bool,
    ) -> Result<ReaderSettingsSnapshotDto, ErrorCode> {
        let normalized_hash = normalize_book_hash(book_hash)?;
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let mut next = guard.clone();
        let removed = next.book_overrides.remove(&normalized_hash).is_some();
        let file_exists = self.book_override_path_normalized(&normalized_hash).exists();
        if (removed || file_exists)
            && let Err(err) = self.remove_book_override_file(&normalized_hash)
        {
            warn!(error = %err, "failed to persist reader book override reset");
            return Err(ErrorCode::ConfigSaveFailed);
        }
        *guard = next;
        Ok(Self::snapshot_from_config(
            &guard,
            font_url_base,
            can_enumerate_system_fonts,
        ))
    }

    pub fn find_custom_font(&self, font_id: &str) -> Option<CustomFontMetaDto> {
        let normalized = normalize_book_hash(font_id).ok()?;
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        guard
            .custom_fonts
            .iter()
            .find(|font| font.font_id == normalized)
            .cloned()
    }

    pub fn upsert_custom_font(&self, meta: CustomFontMetaDto) -> Result<(), ErrorCode> {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let mut next = guard.clone();
        if let Some(existing) = next
            .custom_fonts
            .iter_mut()
            .find(|font| font.font_id == meta.font_id)
        {
            *existing = meta;
        } else {
            next.custom_fonts.push(meta);
        }
        if let Err(err) = self.persist_common(&next) {
            warn!(error = %err, "failed to persist custom font metadata in common.toml");
            return Err(ErrorCode::ConfigSaveFailed);
        }
        *guard = next;
        Ok(())
    }

    pub fn remove_custom_font_and_fallback_references(
        &self,
        font_id: &str,
    ) -> Result<CustomFontMetaDto, ErrorCode> {
        let normalized = normalize_book_hash(font_id)?;
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let mut next = guard.clone();
        let Some(pos) = next
            .custom_fonts
            .iter()
            .position(|font| font.font_id == normalized)
        else {
            return Err(ErrorCode::ReaderFontNotFound);
        };
        let removed = next.custom_fonts.remove(pos);

        if let ReaderFontChoiceDto::Custom { font_id } = &next.global.typography.font
            && font_id == &normalized
        {
            next.global.typography.font = ReaderFontChoiceDto::Publisher;
        }

        let mut updated_keys = Vec::new();
        let mut empty_keys = Vec::new();
        for (key, patch) in next.book_overrides.iter_mut() {
            let mut changed = false;
            if let Some(typography) = patch.typography.as_mut()
                && let Some(ReaderFontChoiceDto::Custom { font_id }) = &typography.font
                && font_id == &normalized
            {
                typography.font = Some(ReaderFontChoiceDto::Publisher);
                changed = true;
            }
            if patch.is_empty() {
                empty_keys.push(key.clone());
            } else if changed {
                updated_keys.push(key.clone());
            }
        }
        for key in &empty_keys {
            next.book_overrides.remove(key);
        }

        if let Err(err) = self.persist_common(&next) {
            warn!(error = %err, "failed to persist custom font deletion in common.toml");
            return Err(ErrorCode::ConfigSaveFailed);
        }
        for key in &updated_keys {
            if let Some(patch) = next.book_overrides.get(key)
                && let Err(err) = self.persist_book_override(key, patch)
            {
                warn!(book_hash = %key, error = %err, "failed to update book override after font deletion");
                return Err(ErrorCode::ConfigSaveFailed);
            }
        }
        for key in &empty_keys {
            if let Err(err) = self.remove_book_override_file(key) {
                warn!(book_hash = %key, error = %err, "failed to remove empty book override after font deletion");
                return Err(ErrorCode::ConfigSaveFailed);
            }
        }
        *guard = next;
        Ok(removed)
    }

    fn read_and_validate(
        reader_dir: &Path,
        common_path: &Path,
    ) -> Result<ReaderSettingsConfig> {
        let (global, custom_fonts) = Self::load_or_create_common(reader_dir, common_path)?;
        let valid_font_ids: HashSet<&str> = custom_fonts
            .iter()
            .map(|font| font.font_id.as_str())
            .collect();
        let book_overrides = Self::scan_book_overrides(reader_dir, &valid_font_ids)?;

        Ok(ReaderSettingsConfig {
            schema_version: READER_SETTINGS_SCHEMA_VERSION,
            global,
            book_overrides,
            custom_fonts,
        })
    }

    fn load_or_create_common(
        reader_dir: &Path,
        common_path: &Path,
    ) -> Result<(ReaderProfileDto, Vec<CustomFontMetaDto>)> {
        let raw = match fs::read_to_string(common_path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let initial = ReaderSettingsConfig::default();
                let formatted = common_to_toml_doc(&initial)?.to_string();
                if Self::write_text_atomic(reader_dir, common_path, &formatted, true)? {
                    return Ok((initial.global, initial.custom_fonts));
                }
                fs::read_to_string(common_path).with_context(|| {
                    format!(
                        "failed to read newly created reader common config at {}",
                        common_path.display()
                    )
                })?
            }
            Err(err) => {
                return Err(err).with_context(|| {
                    format!(
                        "failed to read reader common config at {}",
                        common_path.display()
                    )
                });
            }
        };

        let doc = raw.parse::<DocumentMut>().with_context(|| {
            format!(
                "invalid reader common TOML at {}",
                common_path.display()
            )
        })?;
        parse_common_table(doc.as_table()).with_context(|| {
            format!(
                "invalid reader common schema at {}",
                common_path.display()
            )
        })
    }

    fn scan_book_overrides(
        reader_dir: &Path,
        valid_font_ids: &HashSet<&str>,
    ) -> Result<BTreeMap<String, ReaderProfilePatchDto>> {
        let entries = match fs::read_dir(reader_dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(err) => {
                return Err(err).with_context(|| {
                    format!(
                        "failed to read reader config directory {}",
                        reader_dir.display()
                    )
                });
            }
        };

        let mut paths: Vec<PathBuf> = Vec::new();
        for entry in entries {
            let entry = entry.with_context(|| {
                format!(
                    "failed to inspect entry in reader config directory {}",
                    reader_dir.display()
                )
            })?;
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("toml")
                && path.file_name().and_then(|n| n.to_str()) != Some(READER_COMMON_FILE_NAME)
            {
                paths.push(path);
            }
        }
        paths.sort();

        let mut book_overrides = BTreeMap::new();
        for path in paths {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(normalized_hash) = normalize_book_hash(stem) else {
                continue;
            };
            let raw = fs::read_to_string(&path).with_context(|| {
                format!("failed to read reader book override at {}", path.display())
            })?;
            let doc = raw.parse::<DocumentMut>().with_context(|| {
                format!("invalid reader book override TOML at {}", path.display())
            })?;
            let parsed = parse_book_override_table(doc.as_table()).with_context(|| {
                format!(
                    "invalid reader book override schema at {}",
                    path.display()
                )
            })?;
            let sanitized = sanitize_patch(parsed, Some(valid_font_ids));
            if !sanitized.is_empty() {
                book_overrides.insert(normalized_hash, sanitized);
            }
        }
        Ok(book_overrides)
    }

    fn snapshot_from_config(
        config: &ReaderSettingsConfig,
        font_url_base: String,
        can_enumerate_system_fonts: bool,
    ) -> ReaderSettingsSnapshotDto {
        ReaderSettingsSnapshotDto {
            global: config.global.clone(),
            book_overrides: config.book_overrides.clone(),
            custom_fonts: config.custom_fonts.clone(),
            font_url_base,
            can_enumerate_system_fonts,
        }
    }

    fn persist_common(&self, config: &ReaderSettingsConfig) -> Result<()> {
        let formatted = common_to_toml_doc(config)?.to_string();
        let _ = Self::write_text_atomic(&self.reader_dir, &self.common_path, &formatted, false)?;
        Ok(())
    }

    fn persist_book_override(&self, normalized_hash: &str, patch: &ReaderProfilePatchDto) -> Result<()> {
        let path = self.book_override_path_normalized(normalized_hash);
        let formatted = book_override_to_toml_doc(patch).to_string();
        let _ = Self::write_text_atomic(&self.reader_dir, &path, &formatted, false)?;
        Ok(())
    }

    fn remove_book_override_file(&self, normalized_hash: &str) -> Result<()> {
        let path = self.book_override_path_normalized(normalized_hash);
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err).with_context(|| {
                format!("failed to remove reader book override at {}", path.display())
            }),
        }
    }

    fn write_text_atomic(
        dir: &Path,
        target_path: &Path,
        content: &str,
        noclobber: bool,
    ) -> Result<bool> {
        fs::create_dir_all(dir).with_context(|| {
            format!("failed to create reader config directory {}", dir.display())
        })?;
        let mut temp = NamedTempFile::new_in(dir)
            .with_context(|| format!("failed to create temp file in {}", dir.display()))?;
        temp.write_all(content.as_bytes())
            .with_context(|| format!("failed to write temp file {}", temp.path().display()))?;
        temp.as_file()
            .sync_all()
            .with_context(|| format!("failed to sync temp file {}", temp.path().display()))?;
        if noclobber {
            match temp.persist_noclobber(target_path) {
                Ok(_) => Ok(true),
                Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
                Err(err) => Err(err.error)
                    .with_context(|| format!("failed to persist {}", target_path.display())),
            }
        } else {
            temp.persist(target_path)
                .map_err(|err| err.error)
                .with_context(|| format!("failed to persist {}", target_path.display()))?;
            Ok(true)
        }
    }
}

fn check_schema_version(root: &dyn TableLike) -> Result<()> {
    let schema_version = root
        .get("schema_version")
        .filter(|item| !item.is_none())
        .and_then(Item::as_integer)
        .ok_or_else(|| anyhow!("missing or invalid integer schema_version"))?;
    ensure!(
        schema_version == i64::from(READER_SETTINGS_SCHEMA_VERSION),
        "unsupported reader config schema version {schema_version}"
    );
    Ok(())
}

fn parse_common_table(root: &dyn TableLike) -> Result<(ReaderProfileDto, Vec<CustomFontMetaDto>)> {
    check_schema_version(root)?;

    let mut custom_fonts = Vec::new();
    let mut seen_fonts = HashSet::new();
    for tbl in opt_table_array(root, "custom_fonts")? {
        let font_id_raw = req_str(tbl, "font_id", "custom_fonts.font_id")?;
        let normalized = normalize_book_hash(&font_id_raw)
            .map_err(|_| anyhow!("invalid custom_fonts.font_id '{font_id_raw}'"))?;
        let family_name = req_str(tbl, "family_name", "custom_fonts.family_name")?;
        let file_name = req_str(tbl, "file_name", "custom_fonts.file_name")?;
        let format = CustomFontFormat::parse_str(&req_str(
            tbl,
            "format",
            "custom_fonts.format",
        )?)?;
        let size_raw = tbl
            .get("size_bytes")
            .filter(|item| !item.is_none())
            .and_then(Item::as_integer)
            .ok_or_else(|| anyhow!("missing or invalid custom_fonts.size_bytes"))?;
        let size_bytes = u64::try_from(size_raw)
            .map_err(|_| anyhow!("custom_fonts.size_bytes must be >= 0"))?;
        if seen_fonts.insert(normalized.clone()) {
            custom_fonts.push(CustomFontMetaDto {
                font_id: normalized,
                family_name,
                file_name,
                format,
                size_bytes,
            });
        }
    }

    let valid_font_ids: HashSet<&str> =
        custom_fonts.iter().map(|f| f.font_id.as_str()).collect();
    let global = match opt_table(root, "global")? {
        Some(global_tbl) => parse_profile_table(global_tbl)?,
        None => ReaderProfileDto::default(),
    };
    let sanitized = sanitize_profile(global, Some(&valid_font_ids));

    Ok((sanitized, custom_fonts))
}

fn parse_profile_table(tbl: &dyn TableLike) -> Result<ReaderProfileDto> {
    let patch = parse_patch_sections(tbl)?;
    let mut out = ReaderProfileDto::default();
    if let Some(a) = patch.appearance
        && let Some(surface) = a.surface
    {
        out.appearance.surface = surface;
    }
    if let Some(t) = patch.typography {
        if let Some(font) = t.font {
            out.typography.font = font;
        }
        if let Some(v) = t.font_size_px {
            out.typography.font_size_px = v;
        }
        if let Some(v) = t.font_weight {
            out.typography.font_weight = v;
        }
        if let Some(v) = t.line_height {
            out.typography.line_height = v;
        }
        if let Some(v) = t.letter_spacing_em {
            out.typography.letter_spacing_em = v;
        }
        if let Some(v) = t.word_spacing_em {
            out.typography.word_spacing_em = v;
        }
        if let Some(v) = t.text_align {
            out.typography.text_align = v;
        }
        if let Some(v) = t.hyphenation {
            out.typography.hyphenation = v;
        }
        if let Some(v) = t.override_publisher_styles {
            out.typography.override_publisher_styles = v;
        }
    }
    if let Some(l) = patch.layout {
        if let Some(v) = l.paragraph_spacing_em {
            out.layout.paragraph_spacing_em = v;
        }
        if let Some(v) = l.paragraph_indent_em {
            out.layout.paragraph_indent_em = v;
        }
        if let Some(v) = l.page_margin_inline_px {
            out.layout.page_margin_inline_px = v;
        }
        if let Some(v) = l.page_margin_block_px {
            out.layout.page_margin_block_px = v;
        }
        if let Some(v) = l.max_inline_size_px {
            out.layout.max_inline_size_px = v;
        }
        if let Some(v) = l.column_count {
            out.layout.column_count = v;
        }
        if let Some(v) = l.column_gap_percent {
            out.layout.column_gap_percent = v;
        }
    }
    if let Some(b) = patch.behavior {
        if let Some(v) = b.flow {
            out.behavior.flow = v;
        }
        if let Some(v) = b.animated_page_turn {
            out.behavior.animated_page_turn = v;
        }
        if let Some(v) = b.tap_zones_enabled {
            out.behavior.tap_zones_enabled = v;
        }
        if let Some(v) = b.show_page_number {
            out.behavior.show_page_number = v;
        }
        if let Some(v) = b.seamless_scroll {
            out.behavior.seamless_scroll = v;
        }
    }
    Ok(out)
}

fn parse_book_override_table(root: &dyn TableLike) -> Result<ReaderProfilePatchDto> {
    check_schema_version(root)?;
    parse_patch_sections(root)
}

fn parse_patch_sections(tbl: &dyn TableLike) -> Result<ReaderProfilePatchDto> {
    let appearance = match opt_table(tbl, "appearance")? {
        Some(a) => Some(ReaderAppearancePatchDto {
            surface: opt_str(a, "surface")?
                .map(|s| ReaderSurfacePreset::parse_str(&s))
                .transpose()?,
        }),
        None => None,
    };

    let typography = match opt_table(tbl, "typography")? {
        Some(t) => Some(ReaderTypographyPatchDto {
            font: opt_table(t, "font")?
                .map(parse_font_choice)
                .transpose()?,
            font_size_px: opt_f64(t, "font_size_px")?,
            font_weight: opt_font_weight(t, "font_weight")?,
            line_height: opt_f64(t, "line_height")?,
            letter_spacing_em: opt_f64(t, "letter_spacing_em")?,
            word_spacing_em: opt_f64(t, "word_spacing_em")?,
            text_align: opt_str(t, "text_align")?
                .map(|s| ReaderTextAlign::parse_str(&s))
                .transpose()?,
            hyphenation: opt_str(t, "hyphenation")?
                .map(|s| ReaderHyphenation::parse_str(&s))
                .transpose()?,
            override_publisher_styles: opt_bool(t, "override_publisher_styles")?,
        }),
        None => None,
    };

    let layout = match opt_table(tbl, "layout")? {
        Some(l) => Some(ReaderLayoutPatchDto {
            paragraph_spacing_em: opt_f64(l, "paragraph_spacing_em")?,
            paragraph_indent_em: opt_paragraph_indent(l, "paragraph_indent_em")?,
            page_margin_inline_px: opt_f64(l, "page_margin_inline_px")?,
            page_margin_block_px: opt_f64(l, "page_margin_block_px")?,
            max_inline_size_px: opt_f64(l, "max_inline_size_px")?,
            column_count: opt_column_count(l, "column_count")?,
            column_gap_percent: opt_f64(l, "column_gap_percent")?,
        }),
        None => None,
    };

    let behavior = match opt_table(tbl, "behavior")? {
        Some(b) => Some(ReaderBehaviorPatchDto {
            flow: opt_str(b, "flow")?
                .map(|s| ReaderFlowMode::parse_str(&s))
                .transpose()?,
            animated_page_turn: opt_bool(b, "animated_page_turn")?,
            tap_zones_enabled: opt_bool(b, "tap_zones_enabled")?,
            show_page_number: opt_bool(b, "show_page_number")?,
            seamless_scroll: opt_bool(b, "seamless_scroll")?,
        }),
        None => None,
    };

    Ok(ReaderProfilePatchDto {
        appearance,
        typography,
        layout,
        behavior,
    })
}

fn parse_font_choice(tbl: &dyn TableLike) -> Result<ReaderFontChoiceDto> {
    let kind = req_str(tbl, "kind", "font.kind")?;
    match kind.as_str() {
        "publisher" => Ok(ReaderFontChoiceDto::Publisher),
        "preset" => {
            let preset = ReaderFontPreset::parse_str(&req_str(tbl, "preset", "font.preset")?)?;
            Ok(ReaderFontChoiceDto::Preset { preset })
        }
        "system" => {
            let family = req_str(tbl, "family", "font.family")?;
            Ok(ReaderFontChoiceDto::System { family })
        }
        "custom" => {
            let font_id = req_str(tbl, "font_id", "font.font_id")?;
            Ok(ReaderFontChoiceDto::Custom { font_id })
        }
        _ => bail!("invalid font.kind '{kind}'"),
    }
}

fn common_to_toml_doc(config: &ReaderSettingsConfig) -> Result<DocumentMut> {
    let mut doc = DocumentMut::new();
    doc.insert(
        "schema_version",
        toml_edit::value(i64::from(config.schema_version)),
    );

    let mut global = Table::new();
    global.set_implicit(true);
    let global_patch = profile_to_patch(&config.global);
    insert_patch_sections(&mut global, &global_patch);
    doc.insert("global", Item::Table(global));

    if !config.custom_fonts.is_empty() {
        let mut fonts = ArrayOfTables::new();
        for font in &config.custom_fonts {
            let mut tbl = Table::new();
            let size_bytes = i64::try_from(font.size_bytes)
                .context("custom_fonts.size_bytes overflows TOML integer")?;
            tbl.insert("font_id", toml_edit::value(font.font_id.as_str()));
            tbl.insert("family_name", toml_edit::value(font.family_name.as_str()));
            tbl.insert("file_name", toml_edit::value(font.file_name.as_str()));
            tbl.insert("format", toml_edit::value(font.format.extension()));
            tbl.insert("size_bytes", toml_edit::value(size_bytes));
            fonts.push(tbl);
        }
        doc.insert("custom_fonts", Item::ArrayOfTables(fonts));
    }

    Ok(doc)
}

fn book_override_to_toml_doc(patch: &ReaderProfilePatchDto) -> DocumentMut {
    let mut doc = DocumentMut::new();
    doc.insert(
        "schema_version",
        toml_edit::value(i64::from(READER_SETTINGS_SCHEMA_VERSION)),
    );
    insert_patch_sections(doc.as_table_mut(), patch);
    doc
}

fn profile_to_patch(profile: &ReaderProfileDto) -> ReaderProfilePatchDto {
    ReaderProfilePatchDto {
        appearance: Some(ReaderAppearancePatchDto {
            surface: Some(profile.appearance.surface),
        }),
        typography: Some(ReaderTypographyPatchDto {
            font: Some(profile.typography.font.clone()),
            font_size_px: Some(profile.typography.font_size_px),
            font_weight: Some(profile.typography.font_weight),
            line_height: Some(profile.typography.line_height),
            letter_spacing_em: Some(profile.typography.letter_spacing_em),
            word_spacing_em: Some(profile.typography.word_spacing_em),
            text_align: Some(profile.typography.text_align),
            hyphenation: Some(profile.typography.hyphenation),
            override_publisher_styles: Some(profile.typography.override_publisher_styles),
        }),
        layout: Some(ReaderLayoutPatchDto {
            paragraph_spacing_em: Some(profile.layout.paragraph_spacing_em),
            paragraph_indent_em: Some(profile.layout.paragraph_indent_em),
            page_margin_inline_px: Some(profile.layout.page_margin_inline_px),
            page_margin_block_px: Some(profile.layout.page_margin_block_px),
            max_inline_size_px: Some(profile.layout.max_inline_size_px),
            column_count: Some(profile.layout.column_count),
            column_gap_percent: Some(profile.layout.column_gap_percent),
        }),
        behavior: Some(ReaderBehaviorPatchDto {
            flow: Some(profile.behavior.flow),
            animated_page_turn: Some(profile.behavior.animated_page_turn),
            tap_zones_enabled: Some(profile.behavior.tap_zones_enabled),
            show_page_number: Some(profile.behavior.show_page_number),
            seamless_scroll: Some(profile.behavior.seamless_scroll),
        }),
    }
}

fn insert_patch_sections(target: &mut Table, patch: &ReaderProfilePatchDto) {
    if let Some(a) = patch.appearance.as_ref().filter(|p| !p.is_empty()) {
        let mut tbl = Table::new();
        if let Some(surface) = a.surface {
            tbl.insert("surface", toml_edit::value(surface.as_str()));
        }
        target.insert("appearance", Item::Table(tbl));
    }

    if let Some(t) = patch.typography.as_ref().filter(|p| !p.is_empty()) {
        let mut tbl = Table::new();
        let mut has_scalars = false;
        if let Some(v) = t.font_size_px {
            tbl.insert("font_size_px", toml_edit::value(clean_f64(v)));
            has_scalars = true;
        }
        if let Some(v) = t.font_weight {
            tbl.insert("font_weight", font_weight_item(v));
            has_scalars = true;
        }
        if let Some(v) = t.line_height {
            tbl.insert("line_height", toml_edit::value(clean_f64(v)));
            has_scalars = true;
        }
        if let Some(v) = t.letter_spacing_em {
            tbl.insert("letter_spacing_em", toml_edit::value(clean_f64(v)));
            has_scalars = true;
        }
        if let Some(v) = t.word_spacing_em {
            tbl.insert("word_spacing_em", toml_edit::value(clean_f64(v)));
            has_scalars = true;
        }
        if let Some(v) = t.text_align {
            tbl.insert("text_align", toml_edit::value(v.as_str()));
            has_scalars = true;
        }
        if let Some(v) = t.hyphenation {
            tbl.insert("hyphenation", toml_edit::value(v.as_str()));
            has_scalars = true;
        }
        if let Some(v) = t.override_publisher_styles {
            tbl.insert("override_publisher_styles", toml_edit::value(v));
            has_scalars = true;
        }
        if let Some(font) = &t.font {
            if !has_scalars {
                tbl.set_implicit(true);
            }
            tbl.insert("font", Item::Table(font_choice_to_table(font)));
        }
        target.insert("typography", Item::Table(tbl));
    }

    if let Some(l) = patch.layout.as_ref().filter(|p| !p.is_empty()) {
        let mut tbl = Table::new();
        if let Some(v) = l.paragraph_spacing_em {
            tbl.insert("paragraph_spacing_em", toml_edit::value(clean_f64(v)));
        }
        if let Some(v) = l.paragraph_indent_em {
            tbl.insert("paragraph_indent_em", paragraph_indent_item(v));
        }
        if let Some(v) = l.page_margin_inline_px {
            tbl.insert("page_margin_inline_px", toml_edit::value(clean_f64(v)));
        }
        if let Some(v) = l.page_margin_block_px {
            tbl.insert("page_margin_block_px", toml_edit::value(clean_f64(v)));
        }
        if let Some(v) = l.max_inline_size_px {
            tbl.insert("max_inline_size_px", toml_edit::value(clean_f64(v)));
        }
        if let Some(v) = l.column_count {
            tbl.insert("column_count", column_count_item(v));
        }
        if let Some(v) = l.column_gap_percent {
            tbl.insert("column_gap_percent", toml_edit::value(clean_f64(v)));
        }
        target.insert("layout", Item::Table(tbl));
    }

    if let Some(b) = patch.behavior.as_ref().filter(|p| !p.is_empty()) {
        let mut tbl = Table::new();
        if let Some(v) = b.flow {
            tbl.insert("flow", toml_edit::value(v.as_str()));
        }
        if let Some(v) = b.animated_page_turn {
            tbl.insert("animated_page_turn", toml_edit::value(v));
        }
        if let Some(v) = b.tap_zones_enabled {
            tbl.insert("tap_zones_enabled", toml_edit::value(v));
        }
        if let Some(v) = b.show_page_number {
            tbl.insert("show_page_number", toml_edit::value(v));
        }
        if let Some(v) = b.seamless_scroll {
            tbl.insert("seamless_scroll", toml_edit::value(v));
        }
        target.insert("behavior", Item::Table(tbl));
    }
}

fn font_choice_to_table(font: &ReaderFontChoiceDto) -> Table {
    let mut tbl = Table::new();
    match font {
        ReaderFontChoiceDto::Publisher => {
            tbl.insert("kind", toml_edit::value("publisher"));
        }
        ReaderFontChoiceDto::Preset { preset } => {
            tbl.insert("kind", toml_edit::value("preset"));
            tbl.insert("preset", toml_edit::value(preset.as_str()));
        }
        ReaderFontChoiceDto::System { family } => {
            tbl.insert("kind", toml_edit::value("system"));
            tbl.insert("family", toml_edit::value(family.as_str()));
        }
        ReaderFontChoiceDto::Custom { font_id } => {
            tbl.insert("kind", toml_edit::value("custom"));
            tbl.insert("font_id", toml_edit::value(font_id.as_str()));
        }
    }
    tbl
}

fn clean_f64(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

fn font_weight_item(w: ReaderFontWeightDto) -> Item {
    match w {
        ReaderFontWeightDto::Auto => toml_edit::value("auto"),
        ReaderFontWeightDto::Weight(n) => toml_edit::value(i64::from(n)),
    }
}

fn paragraph_indent_item(indent: ReaderParagraphIndentDto) -> Item {
    match indent {
        ReaderParagraphIndentDto::Auto => toml_edit::value("auto"),
        ReaderParagraphIndentDto::Em(em) => toml_edit::value(clean_f64(em)),
    }
}

fn column_count_item(cols: ReaderColumnCountDto) -> Item {
    match cols {
        ReaderColumnCountDto::Auto => toml_edit::value("auto"),
        ReaderColumnCountDto::One => toml_edit::value(1_i64),
        ReaderColumnCountDto::Two => toml_edit::value(2_i64),
    }
}

fn opt_table<'a>(table: &'a dyn TableLike, key: &str) -> Result<Option<&'a dyn TableLike>> {
    match table.get(key).filter(|item| !item.is_none()) {
        Some(item) => item
            .as_table_like()
            .ok_or_else(|| anyhow!("invalid [{key}]: expected TOML table"))
            .map(Some),
        None => Ok(None),
    }
}

fn opt_table_array<'a>(
    table: &'a dyn TableLike,
    key: &str,
) -> Result<Vec<&'a dyn TableLike>> {
    let Some(item) = table.get(key).filter(|item| !item.is_none()) else {
        return Ok(Vec::new());
    };
    if let Some(aot) = item.as_array_of_tables() {
        return Ok(aot.iter().map(|t| t as &dyn TableLike).collect());
    }
    if let Some(arr) = item.as_array() {
        return arr
            .iter()
            .enumerate()
            .map(|(idx, v)| {
                v.as_inline_table()
                    .map(|t| t as &dyn TableLike)
                    .ok_or_else(|| anyhow!("{key}[{idx}] must be a TOML table"))
            })
            .collect();
    }
    bail!("{key} must be a TOML array of tables")
}

fn req_str(table: &dyn TableLike, key: &str, path: &str) -> Result<String> {
    opt_str(table, key)?.ok_or_else(|| anyhow!("missing required field {path}"))
}

fn opt_str(table: &dyn TableLike, key: &str) -> Result<Option<String>> {
    match table.get(key).filter(|item| !item.is_none()) {
        Some(item) => item
            .as_str()
            .ok_or_else(|| anyhow!("invalid {key}: expected string"))
            .map(|s| Some(s.to_owned())),
        None => Ok(None),
    }
}

fn opt_bool(table: &dyn TableLike, key: &str) -> Result<Option<bool>> {
    match table.get(key).filter(|item| !item.is_none()) {
        Some(item) => item
            .as_bool()
            .ok_or_else(|| anyhow!("invalid {key}: expected boolean"))
            .map(Some),
        None => Ok(None),
    }
}

fn opt_f64(table: &dyn TableLike, key: &str) -> Result<Option<f64>> {
    let Some(item) = table.get(key).filter(|item| !item.is_none()) else {
        return Ok(None);
    };
    if let Some(f) = item.as_float() {
        return Ok(Some(f));
    }
    if let Some(i) = item.as_integer() {
        return Ok(Some(i as f64));
    }
    bail!("invalid {key}: expected number")
}

fn opt_font_weight(table: &dyn TableLike, key: &str) -> Result<Option<ReaderFontWeightDto>> {
    let Some(item) = table.get(key).filter(|item| !item.is_none()) else {
        return Ok(None);
    };
    if let Some("auto") = item.as_str() {
        return Ok(Some(ReaderFontWeightDto::Auto));
    }
    if let Some(i) = item.as_integer() {
        if i <= 0 {
            return Ok(Some(ReaderFontWeightDto::Weight(0)));
        }
        let clamped = u16::try_from(i).unwrap_or(u16::MAX);
        return Ok(Some(ReaderFontWeightDto::Weight(clamped)));
    }
    if let Some(f) = item.as_float() {
        if !f.is_finite() {
            return Ok(Some(ReaderFontWeightDto::Auto));
        }
        if f <= 0.0 {
            return Ok(Some(ReaderFontWeightDto::Weight(0)));
        }
        return Ok(Some(ReaderFontWeightDto::Weight(
            f.round().clamp(0.0, f64::from(u16::MAX)) as u16,
        )));
    }
    bail!("invalid {key}: expected \"auto\" or numeric font weight")
}

fn opt_paragraph_indent(
    table: &dyn TableLike,
    key: &str,
) -> Result<Option<ReaderParagraphIndentDto>> {
    let Some(item) = table.get(key).filter(|item| !item.is_none()) else {
        return Ok(None);
    };
    if let Some("auto") = item.as_str() {
        return Ok(Some(ReaderParagraphIndentDto::Auto));
    }
    if let Some(f) = item.as_float() {
        return Ok(Some(ReaderParagraphIndentDto::Em(f)));
    }
    if let Some(i) = item.as_integer() {
        return Ok(Some(ReaderParagraphIndentDto::Em(i as f64)));
    }
    bail!("invalid {key}: expected \"auto\" or numeric indent")
}

fn opt_column_count(table: &dyn TableLike, key: &str) -> Result<Option<ReaderColumnCountDto>> {
    let Some(item) = table.get(key).filter(|item| !item.is_none()) else {
        return Ok(None);
    };
    if let Some("auto") = item.as_str() {
        return Ok(Some(ReaderColumnCountDto::Auto));
    }
    if let Some(1) = item.as_integer() {
        return Ok(Some(ReaderColumnCountDto::One));
    }
    if let Some(2) = item.as_integer() {
        return Ok(Some(ReaderColumnCountDto::Two));
    }
    if let Some(f) = item.as_float() {
        if f.is_finite() && f.fract() == 0.0 && f as i64 == 1 {
            return Ok(Some(ReaderColumnCountDto::One));
        }
        if f.is_finite() && f.fract() == 0.0 && f as i64 == 2 {
            return Ok(Some(ReaderColumnCountDto::Two));
        }
    }
    bail!("invalid {key}: expected \"auto\", 1, or 2")
}
