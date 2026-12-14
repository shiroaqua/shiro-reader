#![cfg(test)]
#![allow(dead_code)]

use std::{num::NonZeroUsize, time::Duration};
use shiro_book_container::{
    BOOK_CONTAINER_HEADER_LEN, BOOK_CONTAINER_VERSION_V1, parse_container_header,
};
use shiro_client_engine::{
    LocalCasRegistry, OutboxEntryMeta, SqliteDriverConfig,
    dag::LocalWriteClockInput,
    default_client_runtime_config, validate_client_runtime_config,
};
use shiro_domain::{
    BookAuthor, BookId, BookSubtitle, BookTitle, BookType, BookmarkId, BookmarkLabel,
    BookmarkLocator, ChainHash, CommandId, ContentHash, DeviceId, DeviceModel, EpubPointCfi,
    EpubPointTarget, EpubRangeCfi, EpubResourcePath, FileSize, GroupId, GroupName,
    HighlightAppearance, HighlightColor, HighlightLocator, PageCount, PdfDestination, RecordId,
    ServerId, SessionId, SpanId, SpanQuote, TagColor, TagId, TagName, TagValue, Timestamp, UserId,
};
use shiro_protocol::{
    CommandEnvelope, Hlc, LibraryCommand, LocalSeq, LocalTelemetryHeader, MonotonicMillis,
    NonZeroDuration, OutboxStatus, PushBatchId, RawRuntimeConfig, TzOffsetMinutes,
    ValidatedRuntimeConfig,
};
use uuid::Uuid;

pub fn uuid_n(n: u128) -> Uuid { Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | n) }
pub fn book_id(n: u128) -> BookId { BookId::from_uuid(uuid_n(0x0100 + n)) }
pub fn group_id(n: u128) -> GroupId { GroupId::from_uuid(uuid_n(0x0200 + n)) }
pub fn tag_id(n: u128) -> TagId { TagId::from_uuid(uuid_n(0x0300 + n)) }
pub fn bookmark_id(n: u128) -> BookmarkId { BookmarkId::from_uuid(uuid_n(0x0400 + n)) }
pub fn span_id(n: u128) -> SpanId { SpanId::from_uuid(uuid_n(0x0500 + n)) }
pub fn cmd_id(n: u128) -> CommandId { CommandId::from_uuid(uuid_n(0x0600 + n)) }
pub fn server_id(n: u128) -> ServerId { ServerId::from_uuid(uuid_n(0x0700 + n)) }
pub fn user_id(n: u128) -> UserId { UserId::from_uuid(uuid_n(0x0800 + n)) }
pub fn device_id(n: u128) -> DeviceId { DeviceId::from_uuid(uuid_n(0x0900 + n)) }
pub fn session_id(n: u128) -> SessionId { SessionId::from_uuid(uuid_n(0x0A00 + n)) }
pub fn record_id(n: u128) -> RecordId { RecordId::from_uuid(uuid_n(0x0B00 + n)) }
pub fn batch_id(n: u128) -> PushBatchId { PushBatchId::from_uuid(uuid_n(0x0C00 + n)) }

pub fn hash_b(b: u8) -> ContentHash { ContentHash::from_bytes([b; 32]) }
pub fn chain_b(b: u8) -> ChainHash { ChainHash::from_bytes([b; 32]) }
pub fn hlc(wall_ms: u64, logical: u16, node: u128) -> Hlc { Hlc::new(wall_ms, logical, device_id(node)) }
pub fn ts(ms: i64) -> Timestamp { Timestamp::from_millis(ms) }
pub fn fsize(n: u64) -> FileSize { FileSize::try_new(n).unwrap() }
pub fn title(s: &str) -> BookTitle { BookTitle::parse(s.to_owned()).unwrap() }
pub fn gname(s: &str) -> GroupName { GroupName::parse(s.to_owned()).unwrap() }
pub fn tname(s: &str) -> TagName { TagName::parse(s.to_owned()).unwrap() }
pub fn tcolor(s: &str) -> TagColor { TagColor::parse(s.to_owned()).unwrap() }
pub fn tval(s: &str) -> TagValue { TagValue::parse(s.to_owned()).unwrap() }
pub fn subtitle(s: &str) -> BookSubtitle { BookSubtitle::parse(s.to_owned()).unwrap() }
pub fn author(s: &str) -> BookAuthor { BookAuthor::parse(s.to_owned()).unwrap() }
pub fn bm_label(s: &str) -> BookmarkLabel { BookmarkLabel::parse(s.to_owned()).unwrap() }
pub fn quote(s: &str) -> SpanQuote { SpanQuote::parse(s.to_owned()).unwrap() }
pub fn dev_model(s: &str) -> DeviceModel { DeviceModel::parse(s.to_owned()).unwrap() }

pub fn driver_cfg() -> SqliteDriverConfig {
    SqliteDriverConfig {
        busy_timeout: NonZeroDuration::try_new(Duration::from_millis(2_000)).unwrap(),
        read_pool_max_connections: NonZeroUsize::new(4).unwrap(),
    }
}

pub fn default_cfg() -> ValidatedRuntimeConfig { default_client_runtime_config().unwrap() }

pub fn custom_cfg(chunk_size: usize, coalesce_ms: u64, max_clock_drift_ms: u64, max_unacked_ever_sent: usize) -> ValidatedRuntimeConfig {
    validate_client_runtime_config(RawRuntimeConfig {
        ui_diff_coalesce_window_ms: coalesce_ms,
        idle_keepalive_min_ms: 25_000, idle_keepalive_max_ms: 30_000,
        active_reading_pulse_min_ms: 10_000, active_reading_pulse_max_ms: 15_000,
        ws_inbound_idle_timeout_ms: 60_000, cross_device_progress_query_timeout_ms: 1_500,
        progress_sample_debounce_min_ms: 1_500, progress_sample_debounce_max_ms: 2_000,
        sensor_aggregation_window_min_ms: 3_000, sensor_aggregation_window_max_ms: 5_000,
        relational_batch_chunk_size: chunk_size, db_max_bind_params: 32_766,
        max_unacked_ever_sent, checkpoint_lag_threshold: 1_000, max_clock_drift_ms,
        actor_idle_hibernation_timeout_ms: 60_000, sandbox_task_timeout_ms: 10_000, sandbox_rotation_quota: 50,
    }).unwrap()
}

pub fn clock_in(dev: u128, now_ms: i64) -> LocalWriteClockInput {
    LocalWriteClockInput { local_device_id: device_id(dev), local_now_ms: ts(now_ms) }
}

/// Registers an in-memory CAS entry via 42B header bytes with ZERO filesystem I/O.
pub fn register_in_memory_cas(registry: &LocalCasRegistry, bt: BookType, hash: ContentHash, size: u64) {
    let mut hdr = [0u8; BOOK_CONTAINER_HEADER_LEN];
    hdr[0] = BOOK_CONTAINER_VERSION_V1;
    hdr[1] = bt.to_container_byte();
    hdr[2..34].copy_from_slice(hash.as_bytes());
    hdr[34..42].copy_from_slice(&size.to_be_bytes());
    let verified = parse_container_header(&hdr, size + BOOK_CONTAINER_HEADER_LEN as u64).unwrap();
    registry.register_verified_on_disk(&verified);
}

pub fn make_env(id: u128, preconds: Vec<CommandId>, occ_ms: i64, h: Hlc, command: LibraryCommand) -> CommandEnvelope {
    CommandEnvelope { command_id: cmd_id(id), precondition_cmd_ids: preconds, occurred_at: ts(occ_ms), hlc: h, command }
}

pub fn make_outbox_meta(
    id: u128, seq: u64, status: OutboxStatus, h: Hlc, occ_ms: i64, preconds: Vec<CommandId>, command: LibraryCommand,
) -> OutboxEntryMeta {
    let ever_sent = matches!(status, OutboxStatus::InFlight { .. } | OutboxStatus::Queued { ever_sent: true });
    OutboxEntryMeta {
        command_id: cmd_id(id), local_seq: LocalSeq::new(seq), status, ever_sent, hlc: h,
        occurred_at: ts(occ_ms), envelope: make_env(id, preconds, occ_ms, h, command),
    }
}

pub fn add_book_cmd(id: u128, hash_seed: u8, name: &str, group: Option<GroupId>) -> LibraryCommand {
    LibraryCommand::AddBook {
        book_id: book_id(id), file_hash: hash_b(hash_seed), book_type: BookType::Epub,
        file_size: fsize(1024), page_count: PageCount::new(50), title: title(name), group_id: group,
    }
}

pub fn pdf_bm_loc(page: u32) -> BookmarkLocator {
    BookmarkLocator::Pdf { destination: PdfDestination::PageOnly { page_index: page } }
}

pub fn epub_hl_loc(path: &str, range: &str) -> HighlightLocator {
    HighlightLocator::Epub {
        resource_path: EpubResourcePath::parse(path.into()).unwrap(),
        range_cfi: EpubRangeCfi::parse(range.into()).unwrap(),
    }
}

pub fn epub_bm_loc(path: &str, cfi: &str) -> BookmarkLocator {
    BookmarkLocator::Epub {
        resource_path: EpubResourcePath::parse(path.into()).unwrap(),
        fragment: None, target: EpubPointTarget::Cfi(EpubPointCfi::parse(cfi.into()).unwrap()),
    }
}

pub fn yellow_appearance() -> HighlightAppearance {
    HighlightAppearance::Highlight { color: HighlightColor::parse("#FFEE0080".into()).unwrap() }
}

pub fn tel_header(rec: u128, book: BookId, wall_ms: i64, mono_ms: u64) -> LocalTelemetryHeader {
    LocalTelemetryHeader {
        record_id: record_id(rec), device_id: device_id(1), session_id: session_id(1), book_id: book,
        wall_time_ms: ts(wall_ms), tz_offset_min: TzOffsetMinutes::try_new(0).unwrap(),
        monotonic_ms: MonotonicMillis::new(mono_ms),
    }
}
