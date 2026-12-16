use std::sync::Arc;

use serde::{Deserialize, Serialize, Serializer};
use shiro_domain::BookId;
use shiro_error_catalog::ErrorCode;
use uuid::Uuid;

use crate::dto::{
    ArchivedItemDto, BookDetailDto, BookSpanItemDto, BookSummaryDto, BookTagIndexEntryDto,
    BookmarkItemDto, ConflictInboxItemDto, CrossDeviceProgressPromptDto, GroupTreeNodeDto,
    SyncStatusDto, TagTreeNodeDto,
};

/// Strongly-typed library subscription region.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LibraryRegion {
    Bookshelf,
    ArchivedItems,
    GroupTree,
    TagTree,
    BookshelfTagIndex,
    BookDetail { book_id: BookId },
    BookBookmarks { book_id: BookId },
    BookHighlights { book_id: BookId },
}

impl LibraryRegion {
    pub(crate) fn sort_key(&self) -> (u8, Uuid) {
        match self {
            Self::GroupTree => (0, Uuid::nil()),
            Self::TagTree => (1, Uuid::nil()),
            Self::Bookshelf => (2, Uuid::nil()),
            Self::ArchivedItems => (3, Uuid::nil()),
            Self::BookshelfTagIndex => (4, Uuid::nil()),
            Self::BookDetail { book_id } => (5, book_id.as_uuid()),
            Self::BookBookmarks { book_id } => (6, book_id.as_uuid()),
            Self::BookHighlights { book_id } => (7, book_id.as_uuid()),
        }
    }
}

/// Wire representation of [`LibraryRegion`] matching `@shiro/ui-shared/region/types.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WireLibraryRegion {
    Bookshelf,
    ArchivedItems,
    GroupTree,
    TagTree,
    BookshelfTagIndex,
    BookDetail {
        #[serde(rename = "bookId")]
        book_id: String,
    },
    BookBookmarks {
        #[serde(rename = "bookId")]
        book_id: String,
    },
    BookHighlights {
        #[serde(rename = "bookId")]
        book_id: String,
    },
}

impl TryFrom<WireLibraryRegion> for LibraryRegion {
    type Error = ErrorCode;

    fn try_from(value: WireLibraryRegion) -> Result<Self, Self::Error> {
        let parse_id = |raw: &str| {
            Uuid::parse_str(raw)
                .map(BookId::from_uuid)
                .map_err(|_| ErrorCode::BookInvalidId)
        };
        match value {
            WireLibraryRegion::Bookshelf => Ok(Self::Bookshelf),
            WireLibraryRegion::ArchivedItems => Ok(Self::ArchivedItems),
            WireLibraryRegion::GroupTree => Ok(Self::GroupTree),
            WireLibraryRegion::TagTree => Ok(Self::TagTree),
            WireLibraryRegion::BookshelfTagIndex => Ok(Self::BookshelfTagIndex),
            WireLibraryRegion::BookDetail { book_id } => Ok(Self::BookDetail {
                book_id: parse_id(&book_id)?,
            }),
            WireLibraryRegion::BookBookmarks { book_id } => Ok(Self::BookBookmarks {
                book_id: parse_id(&book_id)?,
            }),
            WireLibraryRegion::BookHighlights { book_id } => Ok(Self::BookHighlights {
                book_id: parse_id(&book_id)?,
            }),
        }
    }
}

impl From<&LibraryRegion> for WireLibraryRegion {
    fn from(region: &LibraryRegion) -> Self {
        match region {
            LibraryRegion::Bookshelf => Self::Bookshelf,
            LibraryRegion::ArchivedItems => Self::ArchivedItems,
            LibraryRegion::GroupTree => Self::GroupTree,
            LibraryRegion::TagTree => Self::TagTree,
            LibraryRegion::BookshelfTagIndex => Self::BookshelfTagIndex,
            LibraryRegion::BookDetail { book_id } => Self::BookDetail {
                book_id: book_id.as_uuid().to_string(),
            },
            LibraryRegion::BookBookmarks { book_id } => Self::BookBookmarks {
                book_id: book_id.as_uuid().to_string(),
            },
            LibraryRegion::BookHighlights { book_id } => Self::BookHighlights {
                book_id: book_id.as_uuid().to_string(),
            },
        }
    }
}

impl From<LibraryRegion> for WireLibraryRegion {
    fn from(region: LibraryRegion) -> Self {
        Self::from(&region)
    }
}

/// Strongly-typed snapshot payload serialized directly without `serde_json::Value`.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(untagged)]
pub enum WireSnapshotData {
    Bookshelf(Vec<BookSummaryDto>),
    ArchivedItems(Vec<ArchivedItemDto>),
    GroupTree(Vec<GroupTreeNodeDto>),
    TagTree(Vec<TagTreeNodeDto>),
    BookshelfTagIndex(Vec<BookTagIndexEntryDto>),
    BookDetail(Option<Box<BookDetailDto>>),
    BookBookmarks(Vec<BookmarkItemDto>),
    BookHighlights(Vec<BookSpanItemDto>),
}

/// Strongly-typed keyed-diff upsert array serialized directly without `serde_json::Value`.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(untagged)]
pub enum WireDiffUpserts {
    Bookshelf(Vec<BookSummaryDto>),
    ArchivedItems(Vec<ArchivedItemDto>),
    BookshelfTagIndex(Vec<BookTagIndexEntryDto>),
    BookBookmarks(Vec<BookmarkItemDto>),
    BookHighlights(Vec<BookSpanItemDto>),
}

/// Outbound side-channel client notification events (sync status, conflict inbox, cross-device progress, CAS progress).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(tag = "event", content = "payload", rename_all = "snake_case")]
#[tauri_specta(event_name = "shiro://client-notification")]
pub enum WireClientNotificationEvent {
    SyncStatusUpdated(SyncStatusDto),
    ConflictInboxUpdated(Vec<ConflictInboxItemDto>),
    CrossDeviceProgress(CrossDeviceProgressPromptDto),
    CasTransferProgress {
        total_pending: usize,
        completed: usize,
    },
}

/// Outbound wire frame matching TypeScript `LibraryRegionFrame`.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(tag = "frame", rename_all = "snake_case")]
pub enum WireLibraryRegionFrame {
    Snapshot {
        region: WireLibraryRegion,
        rev: u64,
        data: WireSnapshotData,
    },
    KeyedDiff {
        region: WireLibraryRegion,
        #[serde(rename = "baseRev")]
        base_rev: u64,
        rev: u64,
        upserts: WireDiffUpserts,
        removed: Vec<String>,
    },
}

impl WireLibraryRegionFrame {
    pub fn region(&self) -> &WireLibraryRegion {
        match self {
            Self::Snapshot { region, .. } | Self::KeyedDiff { region, .. } => region,
        }
    }

    pub const fn rev(&self) -> u64 {
        match self {
            Self::Snapshot { rev, .. } | Self::KeyedDiff { rev, .. } => *rev,
        }
    }

    pub const fn base_rev(&self) -> Option<u64> {
        match self {
            Self::Snapshot { .. } => None,
            Self::KeyedDiff { base_rev, .. } => Some(*base_rev),
        }
    }

    pub const fn is_snapshot(&self) -> bool {
        matches!(self, Self::Snapshot { .. })
    }

    pub const fn is_keyed_diff(&self) -> bool {
        matches!(self, Self::KeyedDiff { .. })
    }
}

/// Zero-copy shared wrapper around [`WireLibraryRegionFrame`] for multi-window Tauri `Channel` fan-out.
#[derive(Debug, Clone)]
pub struct SharedWireFrame(pub Arc<WireLibraryRegionFrame>);

impl Serialize for SharedWireFrame {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        (*self.0).serialize(serializer)
    }
}

impl specta::Type for SharedWireFrame {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        <WireLibraryRegionFrame as specta::Type>::definition(types)
    }
}

/// Point-in-time scheduler state snapshot for observability and deterministic testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulerDiagnostics {
    pub active_sessions: usize,
    pub subscribed_regions: usize,
    pub cached_regions: usize,
    pub dirty_regions: usize,
    pub projection_queries: u64,
}

#[cfg(test)]
mod tests {
    use shiro_client_engine::SyncConnectionSnapshot;
    use uuid::Uuid;

    use super::*;
    use crate::dto::{
        ArchivedBookDto, ArchivedGroupDto, BookMetadataOutput, BookTagOutput, BookmarkLocatorDto,
        DeviceProgressSummaryDto, EpubNavTargetDto, EpubPointTargetDto, EpubRangeTargetDto,
        GroupOutput, HighlightAppearanceDto, HighlightLocatorDto, HighlightStyleDto,
        NavigationLocatorDto, TagDefinitionDto, TagValueRuleDto,
    };

    #[test]
    fn wire_library_region_roundtrips_all_eight_variants_and_validates_book_id() {
        let bid = Uuid::now_v7();
        let bid_str = bid.to_string();

        let cases = vec![
            (
                WireLibraryRegion::Bookshelf,
                serde_json::json!({ "kind": "bookshelf" }),
                LibraryRegion::Bookshelf,
            ),
            (
                WireLibraryRegion::ArchivedItems,
                serde_json::json!({ "kind": "archived_items" }),
                LibraryRegion::ArchivedItems,
            ),
            (
                WireLibraryRegion::GroupTree,
                serde_json::json!({ "kind": "group_tree" }),
                LibraryRegion::GroupTree,
            ),
            (
                WireLibraryRegion::TagTree,
                serde_json::json!({ "kind": "tag_tree" }),
                LibraryRegion::TagTree,
            ),
            (
                WireLibraryRegion::BookshelfTagIndex,
                serde_json::json!({ "kind": "bookshelf_tag_index" }),
                LibraryRegion::BookshelfTagIndex,
            ),
            (
                WireLibraryRegion::BookDetail {
                    book_id: bid_str.clone(),
                },
                serde_json::json!({ "kind": "book_detail", "bookId": bid_str }),
                LibraryRegion::BookDetail {
                    book_id: BookId::from_uuid(bid),
                },
            ),
            (
                WireLibraryRegion::BookBookmarks {
                    book_id: bid_str.clone(),
                },
                serde_json::json!({ "kind": "book_bookmarks", "bookId": bid_str }),
                LibraryRegion::BookBookmarks {
                    book_id: BookId::from_uuid(bid),
                },
            ),
            (
                WireLibraryRegion::BookHighlights {
                    book_id: bid_str.clone(),
                },
                serde_json::json!({ "kind": "book_highlights", "bookId": bid_str }),
                LibraryRegion::BookHighlights {
                    book_id: BookId::from_uuid(bid),
                },
            ),
        ];

        for (wire, expected_json, expected_region) in cases {
            assert_eq!(serde_json::to_value(&wire).unwrap(), expected_json);
            let parsed_wire: WireLibraryRegion = serde_json::from_value(expected_json).unwrap();
            assert_eq!(parsed_wire, wire);
            let region = LibraryRegion::try_from(parsed_wire).unwrap();
            assert_eq!(region, expected_region);
            assert_eq!(WireLibraryRegion::from(&region), wire);
        }

        for bad in ["", "not-a-uuid", "../etc"] {
            let err = LibraryRegion::try_from(WireLibraryRegion::BookDetail {
                book_id: bad.to_owned(),
            })
            .unwrap_err();
            assert_eq!(err, ErrorCode::BookInvalidId);
        }
    }

    #[test]
    fn shared_wire_frame_serializes_all_snapshots_and_keyed_diffs_matching_ts_contract() {
        let book_uuid = Uuid::now_v7();
        let book_id_str = book_uuid.to_string();

        let group_id_str = Uuid::now_v7().to_string();

        let summary = BookSummaryDto {
            id: book_id_str.clone(),
            title: "Sample Book".to_owned(),
            file_hash: "a".repeat(64),
            book_type: "EPUB".to_owned(),
            file_size: 4096,
            page_count: 128,
            group_id: Some(group_id_str.clone()),
            created_at: "2026-01-01T00:00:00Z".to_owned(),
            updated_at: "2026-01-02T00:00:00Z".to_owned(),
        };

        // 1. Bookshelf Snapshot + KeyedDiff (baseRev camelCase)
        let shelf_snap = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
            region: WireLibraryRegion::Bookshelf,
            rev: 1,
            data: WireSnapshotData::Bookshelf(vec![summary.clone()]),
        }));
        let v = serde_json::to_value(&shelf_snap).unwrap();
        assert_eq!(v["frame"], "snapshot");
        assert_eq!(v["region"], serde_json::json!({ "kind": "bookshelf" }));
        assert_eq!(v["rev"], 1);
        assert_eq!(v["data"][0]["file_size"], 4096);
        assert_eq!(v["data"][0]["page_count"], 128);

        let shelf_diff = SharedWireFrame(Arc::new(WireLibraryRegionFrame::KeyedDiff {
            region: WireLibraryRegion::Bookshelf,
            base_rev: 1,
            rev: 2,
            upserts: WireDiffUpserts::Bookshelf(vec![summary.clone()]),
            removed: vec!["old-id".to_owned()],
        }));
        let vd = serde_json::to_value(&shelf_diff).unwrap();
        assert_eq!(vd["frame"], "keyed_diff");
        assert_eq!(vd["baseRev"], 1);
        assert!(vd.get("base_rev").is_none());
        assert_eq!(vd["rev"], 2);
        assert_eq!(vd["upserts"][0]["id"], book_id_str);
        assert_eq!(vd["removed"], serde_json::json!(["old-id"]));

        // 2. ArchivedItems Snapshot (tagged Book & Group payloads)
        let archived_snap = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
            region: WireLibraryRegion::ArchivedItems,
            rev: 3,
            data: WireSnapshotData::ArchivedItems(vec![
                ArchivedItemDto::Group(ArchivedGroupDto {
                    id: group_id_str.clone(),
                    name: "Fiction".to_owned(),
                    parent_id: None,
                    created_at: "2026-01-01T00:00:00Z".to_owned(),
                    updated_at: "2026-01-02T00:00:00Z".to_owned(),
                    archived_at: "2026-01-03T00:00:00Z".to_owned(),
                    child_group_count: 1,
                    book_count: 2,
                    preview_book_ids: vec![book_id_str.clone()],
                }),
                ArchivedItemDto::Book(ArchivedBookDto {
                    book: summary,
                    archived_at: "2026-01-03T00:00:00Z".to_owned(),
                }),
            ]),
        }));
        let va = serde_json::to_value(&archived_snap).unwrap();
        assert_eq!(va["region"], serde_json::json!({ "kind": "archived_items" }));
        assert_eq!(va["data"][0]["kind"], "group");
        assert_eq!(va["data"][0]["id"], group_id_str);
        assert_eq!(va["data"][0]["child_group_count"], 1);
        assert_eq!(va["data"][0]["book_count"], 2);
        assert_eq!(
            va["data"][0]["preview_book_ids"],
            serde_json::json!([book_id_str])
        );
        assert_eq!(va["data"][1]["kind"], "book");
        assert_eq!(va["data"][1]["id"], book_id_str);
        assert_eq!(va["data"][1]["archived_at"], "2026-01-03T00:00:00Z");

        // 2b. GroupTree Snapshot
        let group_snap = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
            region: WireLibraryRegion::GroupTree,
            rev: 3,
            data: WireSnapshotData::GroupTree(vec![GroupTreeNodeDto {
                group: GroupOutput {
                    id: group_id_str.clone(),
                    name: "Fiction".to_owned(),
                    parent_id: None,
                    created_at: "2026-01-01T00:00:00Z".to_owned(),
                    updated_at: "2026-01-01T00:00:00Z".to_owned(),
                },
                children: vec![],
            }]),
        }));
        let vg = serde_json::to_value(&group_snap).unwrap();
        assert_eq!(vg["region"], serde_json::json!({ "kind": "group_tree" }));
        assert_eq!(vg["data"][0]["id"], group_id_str);
        assert_eq!(vg["data"][0]["name"], "Fiction");
        assert_eq!(vg["data"][0]["children"], serde_json::json!([]));

        // 3. TagTree Snapshot serializes TagTreeNodeDto with closed TagValueRuleDto ADT
        let tag_node = TagTreeNodeDto {
            tag: TagDefinitionDto {
                id: "t-root".to_owned(),
                name: "Volume".to_owned(),
                parent_id: None,
                color: "#112233".to_owned(),
                value_rule: TagValueRuleDto::RegexConstrained {
                    pattern: "^[0-9]+$".to_owned(),
                },
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                updated_at: "2026-01-01T00:00:00Z".to_owned(),
            },
            children: vec![],
        };
        let tag_snap = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
            region: WireLibraryRegion::TagTree,
            rev: 4,
            data: WireSnapshotData::TagTree(vec![tag_node]),
        }));
        let vt = serde_json::to_value(&tag_snap).unwrap();
        assert_eq!(vt["data"][0]["id"], "t-root");
        assert_eq!(vt["data"][0]["value_rule"]["kind"], "regex_constrained");
        assert_eq!(vt["data"][0]["value_rule"]["pattern"], "^[0-9]+$");
        assert_eq!(vt["data"][0]["children"], serde_json::json!([]));

        // 4. BookshelfTagIndex KeyedDiff
        let idx_diff = SharedWireFrame(Arc::new(WireLibraryRegionFrame::KeyedDiff {
            region: WireLibraryRegion::BookshelfTagIndex,
            base_rev: 1,
            rev: 2,
            upserts: WireDiffUpserts::BookshelfTagIndex(vec![BookTagIndexEntryDto {
                book_id: book_id_str.clone(),
                tags: vec![BookTagOutput {
                    tag_id: "t-root".to_owned(),
                    value: Some("42".to_owned()),
                }],
            }]),
            removed: vec![],
        }));
        let vi = serde_json::to_value(&idx_diff).unwrap();
        assert_eq!(vi["upserts"][0]["book_id"], book_id_str);
        assert_eq!(vi["upserts"][0]["tags"][0]["value"], "42");

        // 5. BookDetail Snapshot (None -> null, Some -> flattened detail)
        let detail_none = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
            region: WireLibraryRegion::BookDetail {
                book_id: book_id_str.clone(),
            },
            rev: 6,
            data: WireSnapshotData::BookDetail(None),
        }));
        let vdn = serde_json::to_value(&detail_none).unwrap();
        assert_eq!(
            vdn["region"],
            serde_json::json!({ "kind": "book_detail", "bookId": book_id_str })
        );
        assert!(vdn["data"].is_null());

        let detail_some = SharedWireFrame(Arc::new(WireLibraryRegionFrame::Snapshot {
            region: WireLibraryRegion::BookDetail {
                book_id: book_id_str.clone(),
            },
            rev: 7,
            data: WireSnapshotData::BookDetail(Some(Box::new(BookDetailDto {
                title: "Sample Book".to_owned(),
                file_hash: "a".repeat(64),
                group_id: Some(group_id_str),
                metadata: BookMetadataOutput {
                    book_id: book_id_str.clone(),
                    subtitle: None,
                    authors: vec!["Author".to_owned()],
                    publisher: None,
                    published_date: None,
                    language: None,
                    description: None,
                    identifier: None,
                    book_type: "EPUB".to_owned(),
                    file_size: 4096,
                    created_at: "2026-01-01T00:00:00Z".to_owned(),
                    updated_at: "2026-01-01T00:00:00Z".to_owned(),
                },
                tags: vec![],
            }))),
        }));
        let vds = serde_json::to_value(&detail_some).unwrap();
        assert_eq!(vds["data"]["title"], "Sample Book");
        assert_eq!(vds["data"]["metadata"]["book_id"], book_id_str);

        // 6. BookBookmarks & BookHighlights KeyedDiff
        let bm_diff = SharedWireFrame(Arc::new(WireLibraryRegionFrame::KeyedDiff {
            region: WireLibraryRegion::BookBookmarks {
                book_id: book_id_str.clone(),
            },
            base_rev: 2,
            rev: 3,
            upserts: WireDiffUpserts::BookBookmarks(vec![BookmarkItemDto {
                id: "bm-1".to_owned(),
                book_id: book_id_str.clone(),
                locator: BookmarkLocatorDto::Epub {
                    spine_index: Some(0),
                    href: "EPUB/ch1.xhtml".to_owned(),
                    target: EpubPointTargetDto::UnitOffset { offset: 0.5 },
                },
                progression: Some(0.5),
                label: Some("Halfway".to_owned()),
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                updated_at: "2026-01-01T00:00:00Z".to_owned(),
            }]),
            removed: vec![],
        }));
        let vbm = serde_json::to_value(&bm_diff).unwrap();
        assert_eq!(
            vbm["region"],
            serde_json::json!({ "kind": "book_bookmarks", "bookId": book_id_str })
        );
        assert_eq!(vbm["upserts"][0]["id"], "bm-1");

        let hl_diff = SharedWireFrame(Arc::new(WireLibraryRegionFrame::KeyedDiff {
            region: WireLibraryRegion::BookHighlights {
                book_id: book_id_str.clone(),
            },
            base_rev: 4,
            rev: 5,
            upserts: WireDiffUpserts::BookHighlights(vec![BookSpanItemDto {
                id: "hl-1".to_owned(),
                book_id: book_id_str.clone(),
                locator: HighlightLocatorDto::Epub {
                    spine_index: Some(0),
                    href: "EPUB/ch1.xhtml".to_owned(),
                    target: EpubRangeTargetDto {
                        cfi: "epubcfi(/6/2!/4/2,/1:0,/1:5)".to_owned(),
                    },
                },
                progression: Some(0.2),
                quote: "Hello".to_owned(),
                appearance: HighlightAppearanceDto {
                    style: HighlightStyleDto::Highlight,
                    color: Some("#ffeb3b".to_owned()),
                },
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                updated_at: "2026-01-01T00:00:00Z".to_owned(),
            }]),
            removed: vec!["hl-old".to_owned()],
        }));
        let vhl = serde_json::to_value(&hl_diff).unwrap();
        assert_eq!(
            vhl["region"],
            serde_json::json!({ "kind": "book_highlights", "bookId": book_id_str })
        );
        assert_eq!(vhl["upserts"][0]["quote"], "Hello");
        assert_eq!(vhl["removed"], serde_json::json!(["hl-old"]));

        // 7. Cloning SharedWireFrame preserves pointer identity.
        let cloned = hl_diff.clone();
        assert!(Arc::ptr_eq(&hl_diff.0, &cloned.0));
    }

    #[test]
    fn wire_client_notification_event_roundtrips_all_variants() {
        let events = vec![
            WireClientNotificationEvent::SyncStatusUpdated(SyncStatusDto {
                connection: SyncConnectionSnapshot::OfflineLocalOnly,
            }),
            WireClientNotificationEvent::ConflictInboxUpdated(vec![ConflictInboxItemDto {
                command_id: Uuid::now_v7().to_string(),
                error_code: ErrorCode::BookInvalidId.code(),
                error_key: ErrorCode::BookInvalidId.key().to_owned(),
                detected_at: "1700000000000".to_owned(),
            }]),
            WireClientNotificationEvent::CrossDeviceProgress(CrossDeviceProgressPromptDto {
                book_id: Uuid::now_v7().to_string(),
                newer_remote_devices: vec![DeviceProgressSummaryDto {
                    device_id: Uuid::now_v7().to_string(),
                    device_model: "Pixel 9".to_owned(),
                    device_alias: Some("Phone".to_owned()),
                    platform: shiro_protocol::ClientPlatform::Android,
                    updated_at: "1700000000000".to_owned(),
                    locator: NavigationLocatorDto::Epub {
                        spine_index: Some(0),
                        href: "EPUB/ch1.xhtml".to_owned(),
                        target: EpubNavTargetDto::Start,
                    },
                    progression: 0.42,
                }],
            }),
            WireClientNotificationEvent::CasTransferProgress {
                total_pending: 5,
                completed: 2,
            },
        ];

        for event in events {
            let json = serde_json::to_value(&event).unwrap();
            assert!(json.get("event").is_some());
            assert!(json.get("payload").is_some());
            let decoded: WireClientNotificationEvent = serde_json::from_value(json).unwrap();
            assert_eq!(decoded, event);
        }
    }
}
