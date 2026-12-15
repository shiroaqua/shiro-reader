//! Internal `fjall` keyspace opening and big-endian/JSON codecs for `ServerLsmStore`.

use fjall::{Database, Keyspace, KeyspaceCreateOptions};
use serde::{Serialize, de::DeserializeOwned};
use shiro_domain::{BookId, DeviceId, RecordId, Timestamp};
use shiro_protocol::NonZeroServerSeq;
use uuid::Uuid;

use crate::{
    TelemetryStoreError,
    keyspaces::{KS_ACTOR_META, KS_BOOK_DEVICE_LATEST, KS_EVENT_LOG},
};

pub(crate) fn open_lz4_keyspace(
    db: &Database,
    name: &str,
) -> Result<Keyspace, TelemetryStoreError> {
    db.keyspace(name, || {
        KeyspaceCreateOptions::default().data_block_compression_policy(
            fjall::config::CompressionPolicy::all(fjall::CompressionType::Lz4),
        )
    })
    .map_err(TelemetryStoreError::from)
}

pub(crate) fn encode_event_seq_key(seq: u64) -> [u8; 8] {
    seq.to_be_bytes()
}

pub(crate) fn decode_event_seq_key(bytes: &[u8]) -> Result<NonZeroServerSeq, TelemetryStoreError> {
    let raw_bytes: [u8; 8] = bytes.try_into().map_err(|_| {
        corrupted(KS_EVENT_LOG, format!("expected 8-byte event seq key, got {}", bytes.len()))
    })?;
    NonZeroServerSeq::try_new(u64::from_be_bytes(raw_bytes))
        .ok_or_else(|| corrupted(KS_EVENT_LOG, "event seq key must be non-zero".to_owned()))
}

pub(crate) fn encode_timestamp_be(ts: Timestamp) -> [u8; 8] {
    ts.as_millis().to_be_bytes()
}

pub(crate) fn decode_timestamp_be(bytes: &[u8]) -> Result<Timestamp, TelemetryStoreError> {
    let raw_bytes: [u8; 8] = bytes.try_into().map_err(|_| {
        corrupted(KS_ACTOR_META, format!("expected 8-byte timestamp, got {}", bytes.len()))
    })?;
    Ok(Timestamp::from_millis(i64::from_be_bytes(raw_bytes)))
}

pub(crate) fn encode_book_device_key(book_id: BookId, device_id: DeviceId) -> [u8; 32] {
    let mut key = [0u8; 32];
    let (book_slot, device_slot) = key.split_at_mut(16);
    book_slot.copy_from_slice(book_id.as_uuid().as_bytes());
    device_slot.copy_from_slice(device_id.as_uuid().as_bytes());
    key
}

pub(crate) fn decode_book_device_key(
    bytes: &[u8],
) -> Result<(BookId, DeviceId), TelemetryStoreError> {
    let err = || {
        corrupted(KS_BOOK_DEVICE_LATEST, format!("expected 32-byte key, got {}", bytes.len()))
    };
    let (book_bytes, rest) = bytes.split_first_chunk::<16>().ok_or_else(err)?;
    let device_bytes: [u8; 16] = rest.try_into().map_err(|_| err())?;
    Ok((BookId::from_uuid(Uuid::from_bytes(*book_bytes)), DeviceId::from_uuid(Uuid::from_bytes(device_bytes))))
}

fn encode_order_preserving_i64_be(value: i64) -> [u8; 8] {
    (value ^ i64::MIN).to_be_bytes()
}

pub(crate) fn encode_telemetry_stream_key(
    wall_time_ms: Timestamp,
    device_id: DeviceId,
    record_id: RecordId,
) -> [u8; 40] {
    let mut key = [0u8; 40];
    let (ts_slot, rest) = key.split_at_mut(8);
    let (device_slot, record_slot) = rest.split_at_mut(16);
    ts_slot.copy_from_slice(&encode_order_preserving_i64_be(wall_time_ms.as_millis()));
    device_slot.copy_from_slice(device_id.as_uuid().as_bytes());
    record_slot.copy_from_slice(record_id.as_uuid().as_bytes());
    key
}

pub(crate) fn encode_json<T: Serialize>(val: &T) -> Result<Vec<u8>, TelemetryStoreError> {
    serde_json::to_vec(val).map_err(TelemetryStoreError::from)
}

pub(crate) fn decode_json<T: DeserializeOwned>(
    keyspace: &'static str,
    bytes: &[u8],
) -> Result<T, TelemetryStoreError> {
    serde_json::from_slice(bytes).map_err(|err| corrupted(keyspace, err.to_string()))
}

fn corrupted(keyspace: &'static str, reason: String) -> TelemetryStoreError {
    TelemetryStoreError::CorruptedEntry { keyspace, reason }
}

#[cfg(test)]
mod tests {
    use fjall::Readable;
    use shiro_domain::{CommandId, UserId};
    use tempfile::TempDir;

    use super::*;
    use crate::{ServerLsmStore, keyspaces::*};

    fn uid(n: u128) -> Uuid {
        Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0000u128 | n)
    }

    #[test]
    fn big_endian_key_and_json_codecs_roundtrip_and_reject_corruption()
    -> Result<(), TelemetryStoreError> {
        assert!(encode_event_seq_key(9) < encode_event_seq_key(10));
        assert!(encode_event_seq_key(255) < encode_event_seq_key(256));
        assert_eq!(decode_event_seq_key(&encode_event_seq_key(260))?.get(), 260);
        assert!(decode_event_seq_key(&encode_event_seq_key(0)).is_err());
        assert!(decode_event_seq_key(&[1, 2, 3]).is_err());

        for ms in [i64::MIN, -1, 0, 500_000, i64::MAX] {
            let ts = Timestamp::from_millis(ms);
            assert_eq!(decode_timestamp_be(&encode_timestamp_be(ts))?, ts);
        }
        assert!(decode_timestamp_be(&[0u8; 7]).is_err());

        let (book, dev, rec) =
            (BookId::from_uuid(uid(1)), DeviceId::from_uuid(uid(2)), RecordId::from_uuid(uid(3)));
        let bd_key = encode_book_device_key(book, dev);
        assert!(bd_key.starts_with(book.as_uuid().as_bytes()));
        assert_eq!(decode_book_device_key(&bd_key)?, (book, dev));
        assert!(decode_book_device_key(&[0u8; 31]).is_err());

        for pair in [i64::MIN, -1, 0, 1, 255, 256, i64::MAX].windows(2) {
            if let [a, b] = *pair {
                assert!(
                    encode_telemetry_stream_key(Timestamp::from_millis(a), dev, rec)
                        < encode_telemetry_stream_key(Timestamp::from_millis(b), dev, rec)
                );
            }
        }
        assert_eq!(decode_json::<u64>(KS_EVENT_LOG, &encode_json(&42u64)?)?, 42u64);
        assert!(decode_json::<u64>(KS_EVENT_LOG, b"not-json").is_err());
        Ok(())
    }

    #[test]
    fn server_store_opens_ten_lz4_keyspaces_and_isolates_snapshots()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let store = ServerLsmStore::open(tmp.path(), UserId::from_uuid(uid(10)))?;
        let snap = store.snapshot();
        assert_eq!(snap.server_clock_floor()?, None);
        if let Some(seq1) = NonZeroServerSeq::try_new(1) {
            assert_eq!(snap.get_event(seq1)?, None);
        }
        assert_eq!(snap.get_applied_command(CommandId::from_uuid(uid(11)))?, None);
        assert_eq!(snap.get_book_catalog_snapshot(BookId::from_uuid(uid(12)))?, None);
        assert_eq!(snap.get_device_profile(DeviceId::from_uuid(uid(13)))?, None);
        drop(snap);
        store.flush_sync()?;
        store.close_and_drain()?;

        let raw_db = Database::builder(tmp.path()).open()?;
        assert_eq!(raw_db.keyspace_count(), 10);
        for name in [
            KS_EVENT_LOG, KS_APPLIED_COMMANDS, KS_BOOK_CATALOG_SNAPSHOTS, KS_ACTOR_META,
            KS_DEVICES, KS_BOOK_DEVICE_LATEST, KS_STREAM_PROGRESS, KS_STREAM_INTERACTION,
            KS_STREAM_SENSOR, KS_STREAM_LOCATION,
        ] {
            assert!(raw_db.keyspace_exists(name));
        }
        let ks_meta = open_lz4_keyspace(&raw_db, KS_ACTOR_META)?;
        let before = raw_db.snapshot();
        let ts = Timestamp::from_millis(50_000);
        ks_meta.insert(KEY_SERVER_CLOCK_FLOOR_MS, encode_timestamp_be(ts))?;
        let after = raw_db.snapshot();
        assert!(before.get(&ks_meta, KEY_SERVER_CLOCK_FLOOR_MS)?.is_none());
        let val = after.get(&ks_meta, KEY_SERVER_CLOCK_FLOOR_MS)?;
        assert_eq!(val.as_deref().map(decode_timestamp_be).transpose()?, Some(ts));
        drop((before, after, ks_meta, raw_db));
        let reopened = ServerLsmStore::open(tmp.path(), UserId::from_uuid(uid(10)))?;
        assert_eq!(reopened.snapshot().server_clock_floor()?, Some(ts));
        reopened.close_and_drain()?;
        Ok(())
    }
}
