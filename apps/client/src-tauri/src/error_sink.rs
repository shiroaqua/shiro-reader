use std::sync::{Arc, Mutex, RwLock};

use shiro_error_catalog::{
    AppLocale, BoundedErrorBuffer, CommandErrorPayload, ErrorCode, ErrorEventPayload,
    PairedClientError,
};
use uuid::Uuid;

use crate::dto::{BootstrapStateDto, ImportPanelSnapshotDto};

const DEFAULT_ERROR_BUFFER_CAPACITY: usize = 64;

/// Client event hook receiving localized error events and runtime state updates
/// (e.g. Tauri `app.emit`).
pub trait ErrorSink: Send + Sync {
    fn emit_error(&self, event: &ErrorEventPayload);

    /// Called when the local host runtime state, locale, or theme updates so open windows stay
    /// synchronized.
    fn emit_runtime_state(&self, _state: &BootstrapStateDto) {}

    /// Called whenever the concurrent import queue snapshot updates.
    fn emit_import_state(&self, _snapshot: &ImportPanelSnapshotDto) {}
}

/// No-op sink useful in tests and headless callers.
#[derive(Debug, Default)]
pub struct NoopErrorSink;

impl ErrorSink for NoopErrorSink {
    fn emit_error(&self, _event: &ErrorEventPayload) {}
}

/// Single localization, buffering, and event dispatch gateway for all Rust client errors.
pub struct ErrorDispatcher {
    locale: RwLock<AppLocale>,
    buffer: Mutex<BoundedErrorBuffer>,
    sink: Arc<dyn ErrorSink>,
}

impl ErrorDispatcher {
    pub fn new(initial_locale: AppLocale, sink: Arc<dyn ErrorSink>) -> Self {
        Self {
            locale: RwLock::new(initial_locale),
            buffer: Mutex::new(BoundedErrorBuffer::new(DEFAULT_ERROR_BUFFER_CAPACITY)),
            sink,
        }
    }

    pub fn locale(&self) -> AppLocale {
        *self.locale.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_locale(&self, locale: AppLocale) {
        *self.locale.write().unwrap_or_else(|e| e.into_inner()) = locale;
    }

    /// Generates a paired command/event error in the current locale, buffers it, and emits it.
    pub fn dispatch(
        &self,
        code: ErrorCode,
        operation_id: impl Into<String>,
        item_id: Option<String>,
    ) -> PairedClientError {
        let paired = PairedClientError::new(code, self.locale(), operation_id, item_id);
        self.record_and_emit(&paired.event);
        paired
    }

    /// Convenience helper creating a fresh `operation_id` and emitting the localized error event.
    pub fn dispatch_operation(&self, code: ErrorCode) -> CommandErrorPayload {
        self.dispatch(code, Uuid::new_v4().to_string(), None)
            .command
    }

    /// Generates a localized command error payload without buffering or emitting a global error event.
    pub fn command_only(&self, code: ErrorCode) -> CommandErrorPayload {
        PairedClientError::new(code, self.locale(), Uuid::new_v4().to_string(), None).command
    }

    /// Dispatches an error event for a startup/lifecycle diagnostic while preserving the paired ID.
    pub fn dispatch_startup(&self, code: ErrorCode) -> PairedClientError {
        self.dispatch(code, Uuid::new_v4().to_string(), None)
    }

    pub fn buffered_snapshot(&self) -> Vec<ErrorEventPayload> {
        self.buffer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot()
    }

    pub fn clear_buffer(&self) {
        self.buffer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub fn emit_runtime_state(&self, state: &BootstrapStateDto) {
        self.sink.emit_runtime_state(state);
    }

    pub fn emit_import_state(&self, snapshot: &ImportPanelSnapshotDto) {
        self.sink.emit_import_state(snapshot);
    }

    fn record_and_emit(&self, event: &ErrorEventPayload) {
        self.buffer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(event.clone());
        self.sink.emit_error(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::RecordingSink;

    #[test]
    fn error_dispatcher_enforces_capacity_64_ring_eviction_and_clears_buffer() {
        let sink = Arc::new(RecordingSink::default());
        let dispatcher = ErrorDispatcher::new(AppLocale::En, sink.clone());

        for idx in 0..70 {
            dispatcher.dispatch(
                ErrorCode::BookNotFound,
                format!("op-{idx}"),
                Some(format!("item-{idx}")),
            );
        }

        // command_only must neither push into the ring buffer nor emit to ErrorSink.
        let cmd_only = dispatcher.command_only(ErrorCode::ReaderSessionNotFound);
        assert_eq!(cmd_only.code, ErrorCode::ReaderSessionNotFound.code());
        assert_eq!(sink.error_count(), 70);

        let buffered = dispatcher.buffered_snapshot();
        assert_eq!(buffered.len(), DEFAULT_ERROR_BUFFER_CAPACITY);
        assert_eq!(buffered.first().unwrap().operation_id, "op-6");
        assert_eq!(buffered.last().unwrap().operation_id, "op-69");

        dispatcher.clear_buffer();
        assert!(dispatcher.buffered_snapshot().is_empty());
    }
}
