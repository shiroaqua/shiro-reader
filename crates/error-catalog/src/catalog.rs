use crate::AppLocale;

/// Static error catalog metadata for a single [`ErrorCode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogEntry {
    pub code: u32,
    pub key: &'static str,
    pub zh: &'static str,
    pub en: &'static str,
}

impl CatalogEntry {
    pub const fn localize(self, locale: AppLocale) -> &'static str {
        match locale {
            AppLocale::Zh => self.zh,
            AppLocale::En => self.en,
        }
    }
}

macro_rules! define_error_catalog {
    (
        $(
            $variant:ident => ($code:expr, $key:expr, $zh:expr, $en:expr)
        ),* $(,)?
    ) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum ErrorCode {
            $( $variant, )*
        }

        impl ErrorCode {
            pub const ALL: &'static [Self] = &[
                $( Self::$variant, )*
            ];

            pub const fn entry(self) -> CatalogEntry {
                match self {
                    $(
                        Self::$variant => CatalogEntry {
                            code: $code,
                            key: $key,
                            zh: $zh,
                            en: $en,
                        },
                    )*
                }
            }

            pub const fn code(self) -> u32 {
                self.entry().code
            }

            pub const fn key(self) -> &'static str {
                self.entry().key
            }

            pub const fn localize(self, locale: AppLocale) -> &'static str {
                self.entry().localize(locale)
            }

            pub fn from_code(code: u32) -> Option<Self> {
                match code {
                    $( $code => Some(Self::$variant), )*
                    _ => None,
                }
            }

            pub fn from_key(key: &str) -> Option<Self> {
                match key {
                    $( $key => Some(Self::$variant), )*
                    _ => None,
                }
            }
        }

        impl serde::Serialize for ErrorCode {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.key())
            }
        }

        impl<'de> serde::Deserialize<'de> for ErrorCode {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct ErrorCodeVisitor;

                impl serde::de::Visitor<'_> for ErrorCodeVisitor {
                    type Value = ErrorCode;

                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("a dotted shiro error catalog key string")
                    }

                    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                        ErrorCode::from_key(v).ok_or_else(|| E::unknown_variant(v, &[]))
                    }
                }

                deserializer.deserialize_str(ErrorCodeVisitor)
            }
        }
    };
}

define_error_catalog! {
    // Library book (2001..2022)
    BookInvalidId => (2001, "library.book.invalid_id", "书籍 ID 无效。", "Invalid book ID."),
    BookMissingTitle => (2002, "library.book.missing_title", "请输入书籍标题。", "Please enter a book title."),
    BookInvalidTitleFormat => (2003, "library.book.invalid_title_format", "书籍标题格式无效。", "Invalid book title format."),
    BookNotFound => (2006, "library.book.not_found", "书籍不存在。", "Book not found."),
    BookTitleConflict => (2007, "library.book.title_conflict", "已存在同名书籍。", "A book with this title already exists."),
    BookTitleUnchanged => (2008, "library.book.title_unchanged", "书籍标题未发生变化。", "The book title has not changed."),
    BookAlreadyArchived => (2009, "library.book.already_archived", "书籍已在回收站中。", "The book is already in the recycle bin."),
    BookNotArchived => (2010, "library.book.not_archived", "书籍不在回收站中，无法恢复。", "The book is not in the recycle bin and cannot be restored."),
    BookInvalidPublisher => (2011, "library.book.invalid_publisher", "出版商格式无效。", "Invalid book publisher format."),
    BookInvalidPublishedDate => (2012, "library.book.invalid_published_date", "出版日期格式无效。", "Invalid book published date format."),
    BookInvalidLanguage => (2013, "library.book.invalid_language", "语言标签格式无效。", "Invalid book language tag format."),
    BookInvalidDescription => (2014, "library.book.invalid_description", "书籍简介格式无效。", "Invalid book description format."),
    BookInvalidIdentifier => (2015, "library.book.invalid_identifier", "图书编号格式无效或校验失败。", "Invalid book identifier."),
    BookInvalidSubtitle => (2021, "library.book.invalid_subtitle", "副标题格式无效。", "Invalid book subtitle format."),
    BookInvalidAuthor => (2022, "library.book.invalid_author", "作者格式无效。", "Invalid book author format."),
    BookArchivedWithGroup => (2023, "library.book.archived_with_group", "该书籍随所属分组一同在回收站中，请直接恢复或清理该分组。", "This book was moved to the recycle bin as part of a group. Restore or delete the group instead."),

    // Library book file (2101..2108, 2116)
    BookFileImportConflict => (2101, "library.book.file.import.conflict", "文件导入冲突，请重试。", "File import conflict. Please try again."),
    BookFileAlreadyExists => (2102, "library.book.file.already_exists", "书籍文件已存在。", "The book file already exists."),
    BookFileInvalidHashFormat => (2103, "library.book.file.invalid_hash_format", "文件哈希格式无效。", "Invalid file hash format."),
    BookFileHashMismatch => (2104, "library.book.file.hash_mismatch", "文件哈希与提供的哈希不一致。", "The file hash does not match the supplied hash."),
    BookFileNotFound => (2105, "library.book.file.not_found", "书籍文件不存在。", "Book file not found."),
    BookFileUnsupported => (2106, "library.book.file.unsupported", "不支持此书籍文件格式。", "This book file format is not supported."),
    BookFileImportTimeout => (2107, "library.book.file.import.timeout", "文件导入超时，请重试。", "File import timed out. Please try again."),
    BookFileSizeMismatch => (2108, "library.book.file.size_mismatch", "导入文件实际大小与声明大小不一致。", "The imported file size does not match the declared size."),
    BookFileRangeNotSatisfiable => (2116, "library.book.file.range_not_satisfiable", "请求的文件字节范围超出有效长度。", "The requested file byte range is not satisfiable."),

    // Library tag (2201..2216, 2218)
    TagInvalidId => (2201, "library.tag.invalid_id", "标签 ID 无效。", "Invalid tag ID."),
    TagMissingName => (2202, "library.tag.missing_name", "请输入标签名称。", "Please enter a tag name."),
    TagInvalidNameFormat => (2203, "library.tag.invalid_name_format", "标签名称只能包含文字、数字和点号。", "Tag names can only contain letters, numbers, and periods."),
    TagNameUnchanged => (2204, "library.tag.name_unchanged", "标签名称未发生变化。", "The tag name has not changed."),
    TagInvalidColor => (2205, "library.tag.invalid_color", "标签颜色格式无效，请使用 #RRGGBB。", "Invalid tag color. Use the #RRGGBB format."),
    TagColorUnchanged => (2206, "library.tag.color_unchanged", "标签颜色未发生变化。", "The tag color has not changed."),
    TagInvalidValueRegex => (2207, "library.tag.invalid_value_regex", "标签值的正则表达式无效。", "Invalid tag value pattern."),
    TagValueRegexNotAllowed => (2208, "library.tag.value_regex_not_allowed", "不允许填写值的标签不能设置正则表达式。", "Tags without values cannot have a value pattern."),
    TagValueRequired => (2209, "library.tag.value_required", "请填写标签值。", "Please enter a tag value."),
    TagValueNotAllowed => (2210, "library.tag.value_not_allowed", "此标签不允许填写值。", "This tag does not allow a value."),
    TagValueRegexMismatch => (2211, "library.tag.value_regex_mismatch", "标签值不符合指定格式。", "The tag value does not match the required pattern."),
    TagAlreadyArchived => (2212, "library.tag.already_archived", "标签绑定已删除。", "The tag binding is already deleted."),
    TagNotArchived => (2213, "library.tag.not_archived", "标签绑定尚未删除。", "The tag binding is not deleted."),
    TagNotFound => (2214, "library.tag.not_found", "标签不存在。", "Tag not found."),
    TagParentNotFound => (2215, "library.tag.parent_not_found", "父标签不存在，请刷新后重试。", "Parent tag not found. Please refresh and try again."),
    TagInvalidMove => (2216, "library.tag.invalid_move", "不能将标签移动到自身或其子标签下。", "A tag cannot be moved under itself or one of its descendants."),
    TagSiblingNameConflict => (2218, "library.tag.sibling_name_conflict", "同级标签不能使用相同名称。", "Tags at the same level must have different names."),

    // Library group (2251..2261)
    GroupInvalidId => (2251, "library.group.invalid_id", "分组 ID 无效。", "Invalid group ID."),
    GroupMissingName => (2252, "library.group.missing_name", "请输入分组名称。", "Please enter a group name."),
    GroupInvalidNameFormat => (2253, "library.group.invalid_name_format", "分组名称格式无效，不能包含斜杠、反斜杠、控制字符或首尾空白。", "Invalid group name. Names cannot contain slashes, backslashes, control characters, or leading/trailing whitespace."),
    GroupNameUnchanged => (2254, "library.group.name_unchanged", "分组名称未发生变化。", "The group name has not changed."),
    GroupNotFound => (2255, "library.group.not_found", "分组不存在。", "Group not found."),
    GroupParentNotFound => (2256, "library.group.parent_not_found", "父分组不存在，请刷新后重试。", "Parent group not found. Please refresh and try again."),
    GroupInvalidMove => (2257, "library.group.invalid_move", "不能将分组移动到自身或其子分组下。", "A group cannot be moved under itself or one of its descendants."),
    GroupSiblingNameConflict => (2258, "library.group.sibling_name_conflict", "同级分组不能使用相同名称。", "Groups at the same level must have different names."),
    GroupAlreadyArchived => (2259, "library.group.already_archived", "分组已在回收站中。", "The group is already in the recycle bin."),
    GroupNotArchived => (2260, "library.group.not_archived", "分组不在回收站中。", "The group is not in the recycle bin."),
    GroupArchivedWithParent => (2261, "library.group.archived_with_parent", "该子分组随父分组一同在回收站中，请直接恢复或清理顶层归档分组。", "This subgroup was moved to the recycle bin with a parent group. Restore or delete the top-level archived group instead."),

    // Library book locator (2301..2308, 2310)
    BookInvalidReadingUnitOffset => (2301, "library.book.invalid_reading_unit_offset", "阅读单元偏移无效，必须在 [0.0, 1.0] 范围内。", "Invalid reading unit offset. Must be within [0.0, 1.0]."),
    BookInvalidProgression => (2302, "library.book.invalid_progression", "书籍阅读进度无效，必须在 [0.0, 1.0] 范围内。", "Invalid book progression. Must be within [0.0, 1.0]."),
    BookInvalidEpubResourcePath => (2303, "library.book.invalid_epub_resource_path", "EPUB 资源路径格式无效。", "Invalid EPUB resource path."),
    BookInvalidEpubFragment => (2304, "library.book.invalid_epub_fragment", "EPUB 锚点片段格式无效。", "Invalid EPUB fragment."),
    BookInvalidEpubCfi => (2305, "library.book.invalid_epub_cfi", "EPUB CFI 定位格式无效。", "Invalid EPUB CFI locator."),
    BookInvalidPdfDestination => (2306, "library.book.invalid_pdf_destination", "PDF 目标位置或页码无效。", "Invalid PDF destination or page index."),
    BookInvalidNormalizedRect => (2307, "library.book.invalid_normalized_rect", "PDF 归一化矩形坐标无效。", "Invalid PDF normalized rectangle coordinates."),
    BookInvalidPdfSelection => (2308, "library.book.invalid_pdf_selection", "PDF 选区目标无效。", "Invalid PDF selection target."),
    BookLocatorFormatMismatch => (2310, "library.book.locator_format_mismatch", "定位器格式与书籍类型不匹配。", "Locator format does not match the book type."),

    // Library bookmark (2351..2355)
    BookmarkInvalidId => (2351, "library.bookmark.invalid_id", "书签 ID 无效。", "Invalid bookmark ID."),
    BookmarkInvalidLabel => (2352, "library.bookmark.invalid_label", "书签标签格式无效。", "Invalid bookmark label."),
    BookmarkLabelUnchanged => (2353, "library.bookmark.label_unchanged", "书签标签未发生变化。", "The bookmark label has not changed."),
    BookmarkNotFound => (2354, "library.bookmark.not_found", "书签不存在。", "Bookmark not found."),
    BookmarkAlreadyExists => (2355, "library.bookmark.already_exists", "该位置已存在书签。", "A bookmark already exists at this location."),

    // Library highlight (2401..2409)
    HighlightInvalidId => (2401, "library.highlight.invalid_id", "划线 ID 无效。", "Invalid highlight ID."),
    HighlightInvalidQuote => (2402, "library.highlight.invalid_quote", "划线引用原文无效或超出长度限制。", "Invalid highlight quote text."),
    HighlightInvalidColorFormat => (2403, "library.highlight.invalid_color_format", "划线颜色格式无效，请使用 #RRGGBB 或 #RRGGBBAA。", "Invalid highlight color format. Use #RRGGBB or #RRGGBBAA."),
    HighlightColorTooTransparent => (2404, "library.highlight.color_too_transparent", "划线颜色透明度过高，不透明度不能低于 10%。", "Highlight color opacity must be at least 10%."),
    HighlightInvalidStyle => (2405, "library.highlight.invalid_style", "划线样式无效。", "Invalid highlight style."),
    HighlightMissingColor => (2406, "library.highlight.missing_color", "当前划线样式必须指定颜色。", "The selected highlight style requires a color."),
    HighlightAppearanceUnchanged => (2407, "library.highlight.appearance_unchanged", "划线外观未发生变化。", "The highlight appearance has not changed."),
    HighlightNotFound => (2408, "library.highlight.not_found", "划线不存在。", "Highlight not found."),
    HighlightAlreadyExists => (2409, "library.highlight.already_exists", "该位置已存在相同外观的划线。", "A highlight with the same appearance already exists at this location."),

    // Client lifecycle, settings, local runtime, file import & platform (3002..3003, 3005..3009, 3011..3012, 3030..3031)
    ConfigInvalid => (3002, "client.config.invalid", "客户端配置文件损坏或格式无效，请检查或重新完成设置。", "The client configuration file is corrupted or invalid."),
    ConfigSaveFailed => (3003, "client.config.save_failed", "保存客户端设置失败，请检查配置目录写入权限。", "Failed to save client settings. Check directory write permissions."),
    RuntimeNotReady => (3005, "client.runtime.not_ready", "书库尚未就绪，请先处理启动错误。", "The library runtime is not ready. Resolve the startup error first."),
    LocalRootInvalid => (3006, "client.local.root_invalid", "本地书库目录无效、无法访问或缺少写入权限。", "The local library directory is invalid, inaccessible, or not writable."),
    LocalDatabaseCorrupted => (3007, "client.local.database_corrupted", "本地书库数据库损坏或格式无效，已阻止静默新建空书库，请修复或更换目录。", "The local library database is corrupted or invalid. No empty library was created; repair or select another directory."),
    LocalStartupFailed => (3008, "client.local.startup_failed", "本地书库初始化失败，请查看详情后重试或更换书库目录。", "Failed to initialize the local library. Review the details, retry, or choose another directory."),
    FolderPickerNotImplemented => (3009, "client.platform.folder_picker_not_implemented", "当前平台固定使用应用私有目录，不支持选择自定义书库目录。", "This platform uses the fixed private app directory and does not support selecting a custom library folder."),
    ImportReadFailed => (3011, "client.import.read_failed", "读取所选书籍文件失败，请检查文件权限后重试。", "Failed to read the selected book file. Check file permissions and try again."),
    ImportCancelled => (3012, "client.import.cancelled", "文件导入已取消。", "File import was cancelled."),
    ImportNotSupportedOnPlatform => (3030, "client.platform.import_not_supported", "当前平台暂不支持导入书籍。", "Book import is not currently supported on this platform."),
    ImportNoSupportedBooksFound => (3031, "client.import.no_supported_books_found", "所选文件夹中未找到受支持的电子书文件（PDF / EPUB）。", "No supported e-book files (PDF / EPUB) were found in the selected folder."),

    // Client EPUB reader (3101..3108)
    ReaderSessionNotFound => (3101, "client.reader.session_not_found", "阅读会话不存在或已关闭。", "The reader session was not found or has been closed."),
    ReaderEntryNotFound => (3102, "client.reader.entry_not_found", "书籍内部找不到指定资源路径。", "The requested entry was not found in the book archive."),
    ReaderUnsupportedFormat => (3103, "client.reader.unsupported_format", "当前阅读器仅支持打开 EPUB 格式书籍。", "The reader currently only supports EPUB books."),
    ReaderCorruptedEpub => (3104, "client.reader.corrupted_epub", "EPUB 文件结构损坏或包含不支持的压缩格式。", "The EPUB archive is corrupted or uses an unsupported compression method."),
    ReaderEntryTooLarge => (3105, "client.reader.entry_too_large", "书籍内部条目或目录体积超过安全限制。", "An archive entry or directory exceeds the safety size limit."),
    ReaderInvalidFontFile => (3106, "client.reader.invalid_font_file", "字体文件格式无效或已损坏。", "The font file format is invalid or corrupted."),
    ReaderFontTooLarge => (3107, "client.reader.font_too_large", "字体文件体积超过大小限制（最大 64 MiB）。", "The font file exceeds the maximum size limit (64 MiB)."),
    ReaderFontNotFound => (3108, "client.reader.font_not_found", "找不到指定的自定义字体。", "The specified custom font was not found."),

    // Sync adjudication & namespace reservation (4001..4008)
    ReservedNamePrefix => (4001, "sync.adjudication.reserved_name_prefix", "名称不能以系统保留前缀开头。", "Name cannot start with the reserved system prefix."),
    AssetNotInCas => (4002, "sync.adjudication.asset_not_in_cas", "书籍容器资源尚未入池或与声明元数据不匹配。", "The book container asset is not present in CAS or does not match declared metadata."),
    EntityAlreadyExists => (4003, "sync.adjudication.entity_already_exists", "目标实体已存在或曾被永久删除。", "The target entity already exists or was permanently deleted."),
    EntityNotFound => (4004, "sync.adjudication.entity_not_found", "目标实体不存在。", "The target entity does not exist."),
    CycleDetected => (4005, "sync.adjudication.cycle_detected", "非法自指或层级环路操作。", "Invalid self-reference or hierarchy cycle detected."),
    BookPurged => (4006, "sync.adjudication.book_purged", "所属书籍已被永久删除。", "The target book has been permanently purged."),
    TagDeleted => (4007, "sync.adjudication.tag_deleted", "目标标签已被删除。", "The target tag has been deleted."),
    TagRuleViolation => (4008, "sync.adjudication.tag_rule_violation", "标签值不符合该标签的值规则。", "The tag value violates the tag's immutable value rule."),

    // Sync protocol, CAS ingestion & storage lifecycle (4101..4109)
    ClockDriftPaused => (4101, "sync.protocol.clock_drift_paused", "设备时钟偏移超出允许范围，同步上行已暂停。", "Sync push is paused because the device clock drift exceeds the allowed threshold."),
    TimelineDiverged => (4102, "sync.protocol.timeline_diverged", "同步时间线锚点校验失败，请重新核对书库。", "Sync timeline prefix-chain verification failed."),
    SubscribeBudgetExceeded => (4103, "sync.protocol.subscribe_budget_exceeded", "未确认在途指令数量超过服务端预算上限。", "Unacknowledged in-flight command count exceeds server subscribe budget."),
    DeviceFenced => (4104, "sync.protocol.device_fenced", "该设备连接已被更新会话接管。", "This device connection was fenced by a newer session."),
    CasCorruptBook => (4105, "cas.corrupt_book", "书籍文件结构损坏，未能通过校验。", "The book file structure is corrupted and failed validation."),
    CasPolicyRejected => (4106, "cas.policy_rejected", "书籍文件触发安全准入限制而被拒收。", "The book file was rejected by CAS ingestion safety policy."),
    SandboxTimeout => (4107, "cas.sandbox_timeout", "PDF 沙箱解析超时。", "PDF sandbox parsing timed out."),
    WalCheckpointBusy => (4108, "storage.wal_checkpoint_busy", "数据库仍有活跃连接占用，无法截断 WAL 日志。", "Database WAL checkpoint could not complete because connections are still busy."),
    PersistedDataCorrupted => (4109, "storage.persisted_data_corrupted", "持久化数据格式损坏或跨户归属异常。", "Persisted data is corrupted or failed ownership integrity checks."),

    // Common (9002, 9999)
    CommonInternalServerError => (9002, "common.internal_server_error", "内部处理失败，请稍后重试。", "Internal error. Please try again later."),
    Unknown => (9999, "common.unknown_error", "发生未知错误，请重试。", "An unknown error occurred. Please try again."),
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::ErrorCode;

    #[test]
    fn all_variants_have_unique_codes_keys_and_json_roundtrip() -> Result<(), serde_json::Error> {
        assert_eq!(ErrorCode::ALL.len(), 114);

        let mut codes = HashSet::with_capacity(ErrorCode::ALL.len());
        let mut keys = HashSet::with_capacity(ErrorCode::ALL.len());

        for &code in ErrorCode::ALL {
            let entry = code.entry();
            assert!(
                codes.insert(entry.code),
                "duplicate numeric error code: {}",
                entry.code
            );
            assert!(keys.insert(entry.key), "duplicate error key: {}", entry.key);
            assert!(!entry.zh.trim().is_empty(), "empty zh for {}", entry.key);
            assert!(!entry.en.trim().is_empty(), "empty en for {}", entry.key);
            assert_eq!(ErrorCode::from_code(entry.code), Some(code));
            assert_eq!(ErrorCode::from_key(entry.key), Some(code));

            let serialized = serde_json::to_string(&code)?;
            assert_eq!(serialized, serde_json::to_string(code.key())?);

            let decoded: ErrorCode = serde_json::from_str(&serialized)?;
            assert_eq!(decoded, code);
        }

        Ok(())
    }

    #[test]
    fn v21_error_codes_and_keys_are_registered() {
        let expected_v21 = [
            (4001, ErrorCode::ReservedNamePrefix, "sync.adjudication.reserved_name_prefix"),
            (4002, ErrorCode::AssetNotInCas, "sync.adjudication.asset_not_in_cas"),
            (4003, ErrorCode::EntityAlreadyExists, "sync.adjudication.entity_already_exists"),
            (4004, ErrorCode::EntityNotFound, "sync.adjudication.entity_not_found"),
            (4005, ErrorCode::CycleDetected, "sync.adjudication.cycle_detected"),
            (4006, ErrorCode::BookPurged, "sync.adjudication.book_purged"),
            (4007, ErrorCode::TagDeleted, "sync.adjudication.tag_deleted"),
            (4008, ErrorCode::TagRuleViolation, "sync.adjudication.tag_rule_violation"),
            (4101, ErrorCode::ClockDriftPaused, "sync.protocol.clock_drift_paused"),
            (4102, ErrorCode::TimelineDiverged, "sync.protocol.timeline_diverged"),
            (4103, ErrorCode::SubscribeBudgetExceeded, "sync.protocol.subscribe_budget_exceeded"),
            (4104, ErrorCode::DeviceFenced, "sync.protocol.device_fenced"),
            (4105, ErrorCode::CasCorruptBook, "cas.corrupt_book"),
            (4106, ErrorCode::CasPolicyRejected, "cas.policy_rejected"),
            (4107, ErrorCode::SandboxTimeout, "cas.sandbox_timeout"),
            (4108, ErrorCode::WalCheckpointBusy, "storage.wal_checkpoint_busy"),
            (4109, ErrorCode::PersistedDataCorrupted, "storage.persisted_data_corrupted"),
        ];

        assert_eq!(expected_v21.len(), 17);
        for (numeric, variant, key) in expected_v21 {
            assert_eq!(variant.code(), numeric);
            assert_eq!(variant.key(), key);
            assert_eq!(ErrorCode::from_code(numeric), Some(variant));
            assert_eq!(ErrorCode::from_key(key), Some(variant));
        }
    }

    #[test]
    fn deserialize_rejects_unknown_and_disallowed_keys() -> Result<(), serde_json::Error> {
        for invalid_key in [
            "unknown.nonexistent.key",
            "sync.adjudication.asset_header_mismatch",
            "",
            "ReservedNamePrefix",
            "4001",
        ] {
            let json = serde_json::to_string(invalid_key)?;
            let result = serde_json::from_str::<ErrorCode>(&json);
            assert!(
                result.is_err(),
                "expected deserialization error for {invalid_key:?}, got {result:?}"
            );
        }

        assert!(serde_json::from_str::<ErrorCode>("4001").is_err());
        Ok(())
    }
}
