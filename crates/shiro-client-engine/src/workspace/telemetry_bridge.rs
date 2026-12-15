//! Local-first telemetry bridge over `ClientLsmStore` (`§1.2.4`, `§1.4.5`, `Rule D-9(3)-(4)`).

use shiro_domain::BookId;
use shiro_protocol::{
    BookLatestPosition, InteractionEventKind, LocalTelemetryEvent, LocalTelemetryHeader,
    LocalTelemetryRecord, TelemetryPayload,
};
use shiro_telemetry::ClientLsmStore;

use crate::{ClientEngineError, workspace::WorkspaceState};

fn build_local_event(
    workspace: &WorkspaceState,
    header: LocalTelemetryHeader,
    payload: TelemetryPayload,
) -> LocalTelemetryEvent {
    match workspace.bound_identity() {
        None => LocalTelemetryEvent::new_unbound(header, payload),
        Some((_, user_id)) => LocalTelemetryEvent::new_bound(user_id, header, payload),
    }
}

/// §1.2.4: Non-blocking local book-open resume from `ks_local_book_latest` (no remote network wait).
pub fn open_book_instant_resume(
    lsm: &ClientLsmStore,
    book_id: BookId,
) -> Result<Option<BookLatestPosition>, ClientEngineError> {
    lsm.get_local_book_latest(book_id)
        .map_err(ClientEngineError::from)
}

/// §1.4.5: Appends raw telemetry fact (uses `new_unbound` in Local Workspace; never fabricates a zero-sentinel user ID).
pub fn record_local_telemetry_event(
    lsm: &mut ClientLsmStore,
    workspace: &WorkspaceState,
    header: LocalTelemetryHeader,
    payload: TelemetryPayload,
) -> Result<LocalTelemetryRecord, ClientEngineError> {
    let event = build_local_event(workspace, header, payload);
    lsm.append_raw_event(event).map_err(ClientEngineError::from)
}

/// Rule D-9(3) + §1.2.4: Closing/eviction tail flush with `sync_all = true`, bypassing `PROGRESS_SAMPLE_DEBOUNCE`.
pub fn flush_book_close_or_eviction_tail(
    lsm: &mut ClientLsmStore,
    workspace: &WorkspaceState,
    tail_progress_header: LocalTelemetryHeader,
    tail_progress_payload: TelemetryPayload,
    session_close_header: LocalTelemetryHeader,
) -> Result<Vec<LocalTelemetryRecord>, ClientEngineError> {
    let tail_event = build_local_event(workspace, tail_progress_header, tail_progress_payload);
    let close_event = build_local_event(
        workspace,
        session_close_header,
        TelemetryPayload::InteractionEvent {
            kind: InteractionEventKind::SessionClose,
        },
    );
    lsm.append_raw_batch(vec![tail_event, close_event], true)
        .map_err(ClientEngineError::from)
}

#[cfg(test)]
mod tests {
    use shiro_domain::{BookProgression, DeviceId, NavigationLocator, PdfDestination, RecordId, ServerId, SessionId, Timestamp, UserId};
    use shiro_protocol::{MonotonicMillis, ReaderRenderMode, TzOffsetMinutes};
    use super::*;

    #[test]
    fn telemetry_bridge_unbound_bound_resume_and_closing_flush() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let (bid, uid) = (BookId::from_uuid(uuid::Uuid::from_u128(7)), UserId::from_uuid(uuid::Uuid::from_u128(9)));
        let unbound = WorkspaceState::UnboundLocal { root_dir: dir.path().join("local") };
        let bound = WorkspaceState::BoundRemote { server_id: ServerId::from_uuid(uuid::Uuid::from_u128(8)), user_id: uid, root_dir: dir.path().join("bound") };
        let hdr = |id, ms| -> Result<LocalTelemetryHeader, Box<dyn std::error::Error>> {
            Ok(LocalTelemetryHeader {
                record_id: RecordId::from_uuid(uuid::Uuid::from_u128(id)), device_id: DeviceId::from_uuid(uuid::Uuid::from_u128(1)),
                book_id: bid, session_id: SessionId::from_uuid(uuid::Uuid::from_u128(1)),
                wall_time_ms: Timestamp::from_millis(ms), monotonic_ms: MonotonicMillis::new(ms as u64), tz_offset_min: TzOffsetMinutes::try_new(0)?,
            })
        };
        let sample = |page, prog, is_closing_flush| -> Result<TelemetryPayload, Box<dyn std::error::Error>> {
            Ok(TelemetryPayload::ProgressSample {
                locator: NavigationLocator::Pdf { destination: PdfDestination::PageOnly { page_index: page } }, chapter_index: Some(page),
                progression: BookProgression::try_new(prog)?, visible_start_offset: None, visible_end_offset: None, render_mode: ReaderRenderMode::FixedPage, is_closing_flush,
            })
        };
        let mut lsm = ClientLsmStore::open(&dir.path().join("telemetry"))?;
        assert!(open_book_instant_resume(&lsm, bid)?.is_none());
        assert_eq!(record_local_telemetry_event(&mut lsm, &unbound, hdr(1, 1_000)?, sample(2, 0.2, false)?)?.recorded_user_id, None);
        assert_eq!(open_book_instant_resume(&lsm, bid)?.map(|p| p.updated_at), Some(Timestamp::from_millis(1_000)));
        let tail = flush_book_close_or_eviction_tail(&mut lsm, &bound, hdr(2, 2_000)?, sample(5, 0.5, true)?, hdr(3, 2_001)?)?;
        assert_eq!(tail.len(), 2);
        assert!(tail.iter().all(|rec| rec.recorded_user_id == Some(uid)));
        assert!(matches!(tail.last().map(|r| &r.payload), Some(TelemetryPayload::InteractionEvent { kind: InteractionEventKind::SessionClose })));
        lsm.close_and_drain()?;
        let reopened = ClientLsmStore::open(&dir.path().join("telemetry"))?;
        assert_eq!(open_book_instant_resume(&reopened, bid)?.map(|p| p.updated_at), Some(Timestamp::from_millis(2_000)));
        Ok(())
    }
}
