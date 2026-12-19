//! Internal authoritative write, device profile, and telemetry ingest helpers for `ServerLsmStore`.

use std::collections::BTreeMap;

use fjall::{Database, Keyspace, PersistMode, Readable, Snapshot};
use domain::{BookId, Timestamp};
use protocol::{CommandId, DeviceAlias, DeviceId, UserId};
use protocol::{
    AppliedCommandReceipt, BookLatestPosition, DeviceBookProgressDto, LocalSeq, TelemetryStreamKind,
};

use crate::{
    AuthoritativeEventBatch, DeviceProfileRecord, DeviceRegistration, ServerTelemetryIngestBatch,
    TelemetryIngestAck, TelemetryStoreError,
    keyspaces::{KEY_SERVER_CLOCK_FLOOR_MS, KS_BOOK_DEVICE_LATEST, KS_DEVICES, KS_EVENT_LOG},
    server_codec,
};

pub(crate) struct TelemetryKeyspaces<'a> {
    pub(crate) progress: &'a Keyspace,
    pub(crate) interaction: &'a Keyspace,
    pub(crate) sensor: &'a Keyspace,
    pub(crate) location: &'a Keyspace,
    pub(crate) book_device_latest: &'a Keyspace,
    pub(crate) devices: &'a Keyspace,
}

impl TelemetryKeyspaces<'_> {
    fn stream_keyspace(&self, kind: TelemetryStreamKind) -> &Keyspace {
        match kind {
            TelemetryStreamKind::Progress => self.progress,
            TelemetryStreamKind::Interaction => self.interaction,
            TelemetryStreamKind::Sensor => self.sensor,
            TelemetryStreamKind::Location => self.location,
        }
    }
}

fn corrupted(keyspace: &'static str, reason: String) -> TelemetryStoreError {
    TelemetryStoreError::CorruptedEntry { keyspace, reason }
}

fn receipt_command_id(receipt: &AppliedCommandReceipt) -> CommandId {
    match receipt {
        AppliedCommandReceipt::Accepted { command_id, .. }
        | AppliedCommandReceipt::Rejected { command_id, .. } => *command_id,
    }
}

fn persist_device_profile(
    ks_devices: &Keyspace,
    db: &Database,
    key: [u8; 16],
    record: &DeviceProfileRecord,
) -> Result<(), TelemetryStoreError> {
    let mut wb = db.batch().durability(Some(PersistMode::SyncAll));
    wb.insert(ks_devices, key, server_codec::encode_json(record)?);
    wb.commit()?;
    Ok(())
}

pub(crate) fn commit_authoritative_batch_impl(
    db: &Database,
    ks_event_log: &Keyspace,
    ks_applied_commands: &Keyspace,
    ks_book_catalog_snapshots: &Keyspace,
    ks_actor_meta: &Keyspace,
    batch: &AuthoritativeEventBatch,
) -> Result<(), TelemetryStoreError> {
    let mut last_seq = match ks_event_log.iter().next_back() {
        Some(guard) => server_codec::decode_event_seq_key(guard.key()?.as_ref())?.get(),
        None => 0,
    };
    for ev in &batch.appended_events {
        let expected = last_seq
            .checked_add(1)
            .ok_or_else(|| corrupted(KS_EVENT_LOG, "server_seq overflow".to_owned()))?;
        let actual = ev.server_seq.get();
        if actual != expected {
            return Err(corrupted(
                KS_EVENT_LOG,
                format!("non-contiguous server_seq: expected {expected}, got {actual}"),
            ));
        }
        last_seq = expected;
    }

    let old_floor = ks_actor_meta
        .get(KEY_SERVER_CLOCK_FLOOR_MS)?
        .map(|b| server_codec::decode_timestamp_be(b.as_ref()))
        .transpose()?;
    let new_floor = old_floor.map_or(batch.server_clock_floor_ms, |old| {
        old.max(batch.server_clock_floor_ms)
    });

    let mut wb = db.batch().durability(Some(PersistMode::SyncAll));
    for ev in &batch.appended_events {
        wb.insert(ks_event_log, server_codec::encode_event_seq_key(ev.server_seq.get()), server_codec::encode_json(ev)?);
    }
    for receipt in &batch.applied_receipts {
        wb.insert(ks_applied_commands, *receipt_command_id(receipt).into_inner().as_bytes(), server_codec::encode_json(receipt)?);
    }
    for snap in &batch.catalog_snapshot_upserts {
        wb.insert(ks_book_catalog_snapshots, *snap.book_id.into_inner().as_bytes(), server_codec::encode_json(snap)?);
    }
    wb.insert(ks_actor_meta, KEY_SERVER_CLOCK_FLOOR_MS, server_codec::encode_timestamp_be(new_floor));
    wb.commit()?;
    Ok(())
}

pub(crate) fn upsert_device_profile_impl(
    ks_devices: &Keyspace,
    db: &Database,
    reg: &DeviceRegistration,
) -> Result<DeviceProfileRecord, TelemetryStoreError> {
    let key = *reg.device_id.into_inner().as_bytes();
    let existing: Option<DeviceProfileRecord> = ks_devices
        .get(key)?
        .map(|b| server_codec::decode_json(KS_DEVICES, b.as_ref()))
        .transpose()?;
    let (device_alias, last_active_at) = match existing {
        Some(prev) => (prev.device_alias, prev.last_active_at.max(reg.active_at)),
        None => (None, reg.active_at),
    };
    let record = DeviceProfileRecord {
        device_id: reg.device_id,
        device_model: reg.device_model.clone(),
        platform: reg.platform,
        last_active_at,
        device_alias,
    };
    persist_device_profile(ks_devices, db, key, &record)?;
    Ok(record)
}

pub(crate) fn set_device_alias_impl(
    ks_devices: &Keyspace,
    db: &Database,
    device_id: DeviceId,
    alias: Option<DeviceAlias>,
) -> Result<Option<DeviceProfileRecord>, TelemetryStoreError> {
    let key = *device_id.into_inner().as_bytes();
    let Some(bytes) = ks_devices.get(key)? else {
        return Ok(None);
    };
    let mut profile: DeviceProfileRecord = server_codec::decode_json(KS_DEVICES, bytes.as_ref())?;
    profile.device_alias = alias;
    persist_device_profile(ks_devices, db, key, &profile)?;
    Ok(Some(profile))
}

pub(crate) fn ingest_telemetry_batch_impl(
    db: &Database,
    owner_user_id: UserId,
    ks: &TelemetryKeyspaces<'_>,
    batch: &ServerTelemetryIngestBatch,
) -> Result<TelemetryIngestAck, TelemetryStoreError> {
    for rec in &batch.records {
        if rec.header.user_id != owner_user_id {
            return Err(TelemetryStoreError::UserOwnershipMismatch { expected: owner_user_id, actual: rec.header.user_id });
        }
        if rec.header.device_id != batch.device_id {
            return Err(TelemetryStoreError::DeviceOwnershipMismatch { expected: batch.device_id, actual: rec.header.device_id });
        }
    }

    let mut wb = db.batch().durability(Some(PersistMode::Buffer));
    let mut max_seqs: BTreeMap<TelemetryStreamKind, LocalSeq> = BTreeMap::new();
    for rec in &batch.records {
        let kind = rec.stream_kind();
        let key = server_codec::encode_telemetry_stream_key(rec.header.wall_time_ms, rec.header.device_id, rec.header.record_id);
        wb.insert(ks.stream_keyspace(kind), key, server_codec::encode_json(rec)?);
        max_seqs.entry(kind).and_modify(|cur| *cur = (*cur).max(rec.local_seq)).or_insert(rec.local_seq);
    }

    let mut staged: BTreeMap<BookId, (Timestamp, Option<&BookLatestPosition>)> = BTreeMap::new();
    for pos in &batch.latest_positions {
        let current_ts = match staged.get(&pos.book_id) {
            Some((ts, _)) => Some(*ts),
            None => ks
                .book_device_latest
                .get(server_codec::encode_book_device_key(pos.book_id, batch.device_id))?
                .map(|b| server_codec::decode_json::<BookLatestPosition>(KS_BOOK_DEVICE_LATEST, b.as_ref()))
                .transpose()?
                .map(|existing| existing.updated_at),
        };
        if current_ts.is_none_or(|existing_ts| pos.updated_at >= existing_ts) {
            staged.insert(pos.book_id, (pos.updated_at, Some(pos)));
        } else if let Some(existing_ts) = current_ts {
            staged.entry(pos.book_id).or_insert((existing_ts, None));
        }
    }
    for (book_id, (_, maybe_pos)) in staged {
        if let Some(pos) = maybe_pos {
            wb.insert(ks.book_device_latest, server_codec::encode_book_device_key(book_id, batch.device_id), server_codec::encode_json(pos)?);
        }
    }

    let dev_key = *batch.device_id.into_inner().as_bytes();
    if let Some(bytes) = ks.devices.get(dev_key)? {
        let mut profile: DeviceProfileRecord = server_codec::decode_json(KS_DEVICES, bytes.as_ref())?;
        let new_active = profile.last_active_at.max(batch.received_at);
        if new_active != profile.last_active_at {
            profile.last_active_at = new_active;
            wb.insert(ks.devices, dev_key, server_codec::encode_json(&profile)?);
        }
    }

    wb.commit()?;
    let acked_cursors = TelemetryStreamKind::ALL
        .into_iter()
        .filter_map(|kind| max_seqs.get(&kind).map(|seq| (kind, *seq)))
        .collect();
    Ok(TelemetryIngestAck { acked_cursors })
}

pub(crate) fn query_book_device_progress_impl(
    snapshot: &Snapshot,
    ks_book_device_latest: &Keyspace,
    ks_devices: &Keyspace,
    book_id: BookId,
) -> Result<Vec<DeviceBookProgressDto>, TelemetryStoreError> {
    let mut results = Vec::new();
    for guard in snapshot.prefix(ks_book_device_latest, *book_id.into_inner().as_bytes()) {
        let (raw_key, raw_val) = guard.into_inner()?;
        let (key_book_id, device_id) = server_codec::decode_book_device_key(raw_key.as_ref())?;
        if key_book_id != book_id {
            return Err(corrupted(KS_BOOK_DEVICE_LATEST, format!("prefix scan yielded mismatched book_id {key_book_id:?}")));
        }
        let pos: BookLatestPosition = server_codec::decode_json(KS_BOOK_DEVICE_LATEST, raw_val.as_ref())?;
        let Some(dev_bytes) = snapshot.get(ks_devices, *device_id.into_inner().as_bytes())? else {
            continue;
        };
        let profile: DeviceProfileRecord = server_codec::decode_json(KS_DEVICES, dev_bytes.as_ref())?;
        results.push(DeviceBookProgressDto {
            device_id,
            device_model: profile.device_model,
            device_alias: profile.device_alias,
            platform: profile.platform,
            updated_at: pos.updated_at,
            locator: pos.locator,
            progression: pos.progression,
        });
    }
    results.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.device_id.into_inner().cmp(&b.device_id.into_inner())));
    Ok(results)
}
