use std::num::NonZeroUsize;

use shiro_domain::{BookId, ChainHash, CommandId, ContentHash, NonEmptyVec, ServerId, Timestamp};
use shiro_protocol::{
    CommandEnvelope, DepKind, HistoricalCasManifestEntry, Hlc, LocalSeq, OutboxStatus, PauseEpoch,
    PushBatchId, ServerSeq, TimelineCursor, ValidatedRuntimeConfig,
};
use shiro_sqlite_models::client_meta_models::{
    BaseSyncMetaRecord, ConflictInboxRecord, OutboxDepRecord, PendingHistoricalCasRecord,
    PendingOutboxRecord, SyncStateRecord,
};
use shiro_sqlite_models::scalars::{
    DbBookId, DbBookType, DbCanonicalEnvelope, DbChainHash, DbCommandId, DbContentHash, DbDepKind,
    DbFileSize, DbHlc, DbLocalSeq, DbOutboxStatusTag, DbServerId, DbServerSeq, DbTimestamp,
};
use shiro_sqlite_models::{DbError, PersistedScalarError};
use toasty::Transaction;
use uuid::Uuid;

use crate::db::views::{
    BaseSyncMetaState, PersistedConflictInboxEntry, PersistedOutboxDep, PersistedOutboxRow,
    SyncRuntimeMetaState,
};

const SINGLETON_ID: u32 = 1;

type EncodedOutboxStatus = (DbOutboxStatusTag, bool, Option<Uuid>, Option<String>, Option<u64>);

fn invalid_domain(column: &'static str, reason: impl Into<String>) -> DbError {
    DbError::PersistedScalar(PersistedScalarError::InvalidDomainValue { column, reason: reason.into() })
}

fn encode_outbox_status(status: &OutboxStatus, row_ever_sent: bool) -> Result<EncodedOutboxStatus, DbError> {
    let tag = DbOutboxStatusTag::from(status);
    match status {
        OutboxStatus::BlockedOnAsset { pending_blobs } => {
            let json = serde_json::to_string(pending_blobs)
                .map_err(|err| invalid_domain("pending_blobs_json", format!("serialize failed: {err}")))?;
            Ok((tag, row_ever_sent, None, Some(json), None))
        }
        OutboxStatus::BlockedOnCausal { unmet_parent_count } => {
            let count = u64::try_from(unmet_parent_count.get())
                .map_err(|_| invalid_domain("unmet_parent_count", "usize overflows u64"))?;
            Ok((tag, row_ever_sent, None, None, Some(count)))
        }
        OutboxStatus::Queued { ever_sent } => Ok((tag, *ever_sent, None, None, None)),
        OutboxStatus::InFlight { push_batch_id } => Ok((tag, row_ever_sent, Some(push_batch_id.as_uuid()), None, None)),
    }
}

fn decode_outbox_status(rec: &PendingOutboxRecord) -> Result<OutboxStatus, DbError> {
    match rec.status_tag.parse_tag()? {
        "blocked_on_asset" => {
            let raw = rec.pending_blobs_json.as_deref()
                .ok_or_else(|| invalid_domain("pending_blobs_json", "missing for blocked_on_asset"))?;
            let pending_blobs: NonEmptyVec<ContentHash> = serde_json::from_str(raw).map_err(|source| {
                DbError::PersistedScalar(PersistedScalarError::InvalidJsonPayload { column: "pending_blobs_json", source })
            })?;
            Ok(OutboxStatus::BlockedOnAsset { pending_blobs })
        }
        "blocked_on_causal" => {
            let count = rec.unmet_parent_count
                .ok_or_else(|| invalid_domain("unmet_parent_count", "missing for blocked_on_causal"))?;
            let count_usize = usize::try_from(count)
                .map_err(|_| invalid_domain("unmet_parent_count", "u64 overflows usize"))?;
            let unmet_parent_count = NonZeroUsize::new(count_usize)
                .ok_or_else(|| invalid_domain("unmet_parent_count", "must be non-zero"))?;
            Ok(OutboxStatus::BlockedOnCausal { unmet_parent_count })
        }
        "queued" => Ok(OutboxStatus::Queued { ever_sent: rec.ever_sent }),
        "in_flight" => {
            let id = rec.push_batch_id
                .ok_or_else(|| invalid_domain("push_batch_id", "missing for in_flight"))?;
            Ok(OutboxStatus::InFlight { push_batch_id: PushBatchId::from_uuid(id) })
        }
        other => Err(invalid_domain("status_tag", format!("unexpected outbox status tag: {other}"))),
    }
}

pub(crate) async fn load_base_sync_meta_impl(tx: &mut Transaction<'_>) -> Result<BaseSyncMetaState, DbError> {
    let Some(rec) = BaseSyncMetaRecord::filter_by_singleton_id(SINGLETON_ID).first().exec(tx).await? else {
        return Ok(BaseSyncMetaState { server_id: None, cursor: TimelineCursor::Genesis, base_max_hlc: Hlc::ZERO });
    };
    let cursor = TimelineCursor::try_from_wire(
        ServerSeq::from(rec.base_seq),
        rec.base_event_id.map(CommandId::from),
        rec.base_chain_hash.map(ChainHash::try_from).transpose()?,
    ).map_err(|err| invalid_domain("base_sync_meta", err.key()))?;
    Ok(BaseSyncMetaState {
        server_id: rec.server_id.map(ServerId::from),
        cursor,
        base_max_hlc: Hlc::try_from(rec.base_max_hlc)?,
    })
}

pub(crate) async fn update_base_sync_meta_impl(tx: &mut Transaction<'_>, meta: &BaseSyncMetaState) -> Result<(), DbError> {
    let (base_seq, base_event_id, base_chain_hash) = meta.cursor.to_subscribe_fields();
    let server_id = meta.server_id.map(DbServerId::from);
    let (base_seq, base_event_id) = (DbServerSeq::from(base_seq), base_event_id.map(DbCommandId::from));
    let (base_chain_hash, base_max_hlc) = (base_chain_hash.map(DbChainHash::from), DbHlc::from(meta.base_max_hlc));
    if let Some(mut existing) = BaseSyncMetaRecord::filter_by_singleton_id(SINGLETON_ID).first().exec(tx).await? {
        existing.update().server_id(server_id).base_seq(base_seq).base_event_id(base_event_id)
            .base_chain_hash(base_chain_hash).base_max_hlc(base_max_hlc).exec(tx).await?;
    } else {
        BaseSyncMetaRecord::create().singleton_id(SINGLETON_ID).server_id(server_id).base_seq(base_seq)
            .base_event_id(base_event_id).base_chain_hash(base_chain_hash).base_max_hlc(base_max_hlc).exec(tx).await?;
    }
    Ok(())
}

pub(crate) async fn load_sync_state_impl(tx: &mut Transaction<'_>) -> Result<SyncRuntimeMetaState, DbError> {
    let Some(rec) = SyncStateRecord::filter_by_singleton_id(SINGLETON_ID).first().exec(tx).await? else {
        return Ok(SyncRuntimeMetaState {
            hlc_watermark: Hlc::ZERO,
            clock_drift_paused: false,
            pending_server_pause_epoch: None,
            next_local_seq: LocalSeq::new(1),
        });
    };
    Ok(SyncRuntimeMetaState {
        hlc_watermark: Hlc::try_from(rec.hlc_watermark)?,
        clock_drift_paused: rec.clock_drift_paused,
        pending_server_pause_epoch: rec.pending_server_pause_epoch.map(PauseEpoch::new),
        next_local_seq: LocalSeq::from(rec.next_local_seq),
    })
}

pub(crate) async fn save_sync_state_impl(tx: &mut Transaction<'_>, state: &SyncRuntimeMetaState) -> Result<(), DbError> {
    let hlc_watermark = DbHlc::from(state.hlc_watermark);
    let pending_epoch = state.pending_server_pause_epoch.map(PauseEpoch::as_u64);
    let next_local_seq = DbLocalSeq::from(state.next_local_seq);
    if let Some(mut existing) = SyncStateRecord::filter_by_singleton_id(SINGLETON_ID).first().exec(tx).await? {
        existing.update().hlc_watermark(hlc_watermark).clock_drift_paused(state.clock_drift_paused)
            .pending_server_pause_epoch(pending_epoch).next_local_seq(next_local_seq).exec(tx).await?;
    } else {
        SyncStateRecord::create().singleton_id(SINGLETON_ID).hlc_watermark(hlc_watermark)
            .clock_drift_paused(state.clock_drift_paused).pending_server_pause_epoch(pending_epoch)
            .next_local_seq(next_local_seq).exec(tx).await?;
    }
    Ok(())
}

pub(crate) async fn load_all_outbox_rows_impl(tx: &mut Transaction<'_>) -> Result<Vec<PersistedOutboxRow>, DbError> {
    let records = PendingOutboxRecord::all().exec(tx).await?;
    let mut rows = Vec::with_capacity(records.len());
    for rec in records {
        let status = decode_outbox_status(&rec)?;
        rows.push(PersistedOutboxRow {
            command_id: CommandId::from(rec.command_id),
            local_seq: LocalSeq::from(rec.local_seq),
            status,
            ever_sent: rec.ever_sent,
            hlc: Hlc::try_from(rec.hlc)?,
            created_at: Timestamp::from(rec.created_at),
            envelope: CommandEnvelope::try_from(rec.envelope)?,
        });
    }
    rows.sort_by_key(|row| row.local_seq);
    Ok(rows)
}

pub(crate) async fn load_all_outbox_deps_impl(tx: &mut Transaction<'_>) -> Result<Vec<PersistedOutboxDep>, DbError> {
    let records = OutboxDepRecord::all().exec(tx).await?;
    let mut deps = Vec::with_capacity(records.len());
    for rec in records {
        deps.push(PersistedOutboxDep {
            parent_cmd_id: CommandId::from(rec.parent_cmd_id),
            child_cmd_id: CommandId::from(rec.child_cmd_id),
            dep_kind: DepKind::try_from(rec.dep_kind)?,
        });
    }
    deps.sort_by_key(|dep| (dep.parent_cmd_id, dep.child_cmd_id));
    Ok(deps)
}

pub(crate) async fn upsert_outbox_row_impl(tx: &mut Transaction<'_>, row: &PersistedOutboxRow) -> Result<(), DbError> {
    let (command_id, local_seq) = (DbCommandId::from(row.command_id), DbLocalSeq::from(row.local_seq));
    let (status_tag, ever_sent, push_batch_id, pending_blobs_json, unmet_parent_count) =
        encode_outbox_status(&row.status, row.ever_sent)?;
    let (envelope, hlc, created_at) =
        (DbCanonicalEnvelope::from(&row.envelope), DbHlc::from(row.hlc), DbTimestamp::from(row.created_at));
    if let Some(mut existing) = PendingOutboxRecord::filter_by_command_id(command_id).first().exec(tx).await? {
        existing.update().local_seq(local_seq).status_tag(status_tag).ever_sent(ever_sent)
            .push_batch_id(push_batch_id).pending_blobs_json(pending_blobs_json)
            .unmet_parent_count(unmet_parent_count).envelope(envelope).hlc(hlc).created_at(created_at).exec(tx).await?;
    } else {
        PendingOutboxRecord::create().command_id(command_id).local_seq(local_seq).status_tag(status_tag)
            .ever_sent(ever_sent).push_batch_id(push_batch_id).pending_blobs_json(pending_blobs_json)
            .unmet_parent_count(unmet_parent_count).envelope(envelope).hlc(hlc).created_at(created_at).exec(tx).await?;
    }
    Ok(())
}

pub(crate) async fn delete_outbox_rows_chunked_impl(tx: &mut Transaction<'_>, command_ids: &[CommandId], cfg: &ValidatedRuntimeConfig) -> Result<(), DbError> {
    for chunk in command_ids.chunks(cfg.relational_batch_chunk_size().get()) {
        let db_ids: Vec<DbCommandId> = chunk.iter().copied().map(DbCommandId::from).collect();
        OutboxDepRecord::filter(toasty::stmt::in_list(OutboxDepRecord::fields().parent_cmd_id(), db_ids.clone())).delete().exec(tx).await?;
        OutboxDepRecord::filter(toasty::stmt::in_list(OutboxDepRecord::fields().child_cmd_id(), db_ids.clone())).delete().exec(tx).await?;
        PendingOutboxRecord::filter(toasty::stmt::in_list(PendingOutboxRecord::fields().command_id(), db_ids)).delete().exec(tx).await?;
    }
    Ok(())
}

pub(crate) async fn replace_outbox_deps_impl(tx: &mut Transaction<'_>, child_cmd_id: CommandId, deps: &[PersistedOutboxDep]) -> Result<(), DbError> {
    for dep in deps {
        if dep.child_cmd_id != child_cmd_id {
            return Err(invalid_domain("child_cmd_id", "outbox dep child_cmd_id mismatch"));
        }
    }
    let db_child_id = DbCommandId::from(child_cmd_id);
    OutboxDepRecord::filter_by_child_cmd_id(db_child_id).delete().exec(tx).await?;
    for dep in deps {
        OutboxDepRecord::create().parent_cmd_id(DbCommandId::from(dep.parent_cmd_id))
            .child_cmd_id(db_child_id).dep_kind(DbDepKind::from(dep.dep_kind)).exec(tx).await?;
    }
    Ok(())
}

pub(crate) async fn upsert_conflict_inbox_entries_impl(tx: &mut Transaction<'_>, entries: &[PersistedConflictInboxEntry]) -> Result<(), DbError> {
    for entry in entries {
        let (command_id, error_code) = (DbCommandId::from(entry.command_id), entry.error_code.key().to_owned());
        let (envelope, detected_at) = (DbCanonicalEnvelope::from(&entry.envelope), DbTimestamp::from(entry.detected_at));
        if let Some(mut existing) = ConflictInboxRecord::filter_by_command_id(command_id).first().exec(tx).await? {
            existing.update().error_code(error_code).envelope(envelope).detected_at(detected_at).exec(tx).await?;
        } else {
            ConflictInboxRecord::create().command_id(command_id).error_code(error_code)
                .envelope(envelope).detected_at(detected_at).exec(tx).await?;
        }
    }
    Ok(())
}

pub(crate) async fn upsert_pending_historical_cas_impl(tx: &mut Transaction<'_>, entries: &[HistoricalCasManifestEntry], cfg: &ValidatedRuntimeConfig) -> Result<(), DbError> {
    for chunk in entries.chunks(cfg.relational_batch_chunk_size().get()) {
        for entry in chunk {
            let (book_id, file_hash) = (DbBookId::from(entry.book_id), DbContentHash::from(entry.file_hash));
            let (book_type, file_size) = (DbBookType::from(entry.book_type), DbFileSize::from(entry.file_size));
            if let Some(mut existing) = PendingHistoricalCasRecord::filter_by_book_id(book_id).first().exec(tx).await? {
                existing.update().file_hash(file_hash).book_type(book_type).file_size(file_size).exec(tx).await?;
            } else {
                PendingHistoricalCasRecord::create().book_id(book_id).file_hash(file_hash)
                    .book_type(book_type).file_size(file_size).exec(tx).await?;
            }
        }
    }
    Ok(())
}

pub(crate) async fn remove_pending_historical_cas_impl(tx: &mut Transaction<'_>, book_id: BookId) -> Result<(), DbError> {
    PendingHistoricalCasRecord::filter_by_book_id(DbBookId::from(book_id)).delete().exec(tx).await?;
    Ok(())
}
