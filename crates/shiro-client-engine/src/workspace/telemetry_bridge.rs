//! Local-first telemetry bridge over `ClientLsmStore` (`§1.2.4`, `§1.4.5`, `Rule D-9(3)-(4)`).

use shiro_domain::BookId;
use shiro_protocol::{
    BookLatestPosition, LocalTelemetryHeader, LocalTelemetryRecord, TelemetryPayload,
};
use shiro_telemetry::ClientLsmStore;

use crate::{ClientEngineError, workspace::WorkspaceState};

/// §1.2.4: Non-blocking local book-open resume from `ks_local_book_latest` (no remote network wait).
pub fn open_book_instant_resume(
    lsm: &ClientLsmStore,
    book_id: BookId,
) -> Result<Option<BookLatestPosition>, ClientEngineError> {
    let _ = (lsm, book_id);
    todo!()
}

/// §1.4.5: Appends raw telemetry fact (uses `new_unbound` in Local Workspace; never fabricates a zero-sentinel user ID).
pub fn record_local_telemetry_event(
    lsm: &mut ClientLsmStore,
    workspace: &WorkspaceState,
    header: LocalTelemetryHeader,
    payload: TelemetryPayload,
) -> Result<LocalTelemetryRecord, ClientEngineError> {
    let _ = (lsm, workspace, header, payload);
    todo!()
}

/// Rule D-9(3) + §1.2.4: Closing/eviction tail flush with `sync_all = true`, bypassing `PROGRESS_SAMPLE_DEBOUNCE`.
pub fn flush_book_close_or_eviction_tail(
    lsm: &mut ClientLsmStore,
    workspace: &WorkspaceState,
    tail_progress_header: LocalTelemetryHeader,
    tail_progress_payload: TelemetryPayload,
    session_close_header: LocalTelemetryHeader,
) -> Result<Vec<LocalTelemetryRecord>, ClientEngineError> {
    let _ = (
        lsm,
        workspace,
        tail_progress_header,
        tail_progress_payload,
        session_close_header,
    );
    todo!()
}
