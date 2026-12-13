//! WebSocket upgrade handler, inbound idle tracking, and exhaustive [`ClientWsFrame`] dispatch
//! skeleton for `GET /sync/ws` (`ROUTE_SYNC_WS`).

use std::marker::PhantomData;

use axum::{
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::HeaderMap,
    response::Response,
};
use shiro_protocol::{ClientWsFrame, ServerWsFrame};
use tokio::time::Instant;

use crate::{ServerAppState, ServerError};

/// Tracks the last valid inbound WebSocket frame timestamp for enforcing
/// `WS_INBOUND_IDLE_TIMEOUT` (`§1.5.1`, `Rule D-9(3)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WsConnectionIdleTracker {
    last_inbound_at: Instant,
}

impl WsConnectionIdleTracker {
    /// Creates a new idle tracker anchored at connection establishment time `now`.
    pub fn new(now: Instant) -> Self {
        Self {
            last_inbound_at: now,
        }
    }

    /// Refreshes the last valid inbound frame timestamp upon receiving an activity frame.
    pub fn mark_inbound(&mut self, now: Instant) {
        self.last_inbound_at = now;
    }

    /// Returns the timestamp of the most recent inbound activity frame.
    pub const fn last_inbound_at(&self) -> Instant {
        self.last_inbound_at
    }
}

/// `GET /sync/ws` (`ROUTE_SYNC_WS`) WebSocket upgrade entrypoint.
pub async fn handle_sync_ws_upgrade(
    State(state): State<ServerAppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, ServerError> {
    let _ = (state, headers, ws, run_ws_connection);
    todo!()
}

/// Exhaustive match over all 8 [`ClientWsFrame`] variants (`VETO-1.4`: strictly no wildcard arm).
///
/// Receiving any of `Push`, `ResumePush`, `Ping`, `ReadingPulse`, or `TelemetryBatch` immediately
/// refreshes `idle.last_inbound_at`.
pub async fn dispatch_client_ws_frame(
    state: &ServerAppState,
    idle: &mut WsConnectionIdleTracker,
    frame: ClientWsFrame,
    now: Instant,
) -> Result<Option<ServerWsFrame>, ServerError> {
    let _ = state;
    match frame {
        ClientWsFrame::Authenticate {
            access_token,
            device_id,
            device_model,
            platform,
        } => {
            let _ = (access_token, device_id, device_model, platform);
            todo!()
        }
        ClientWsFrame::Subscribe {
            server_id,
            after_seq,
            after_event_id,
            after_chain_hash,
            ever_sent_cmd_ids,
        } => {
            let _ = (
                server_id,
                after_seq,
                after_event_id,
                after_chain_hash,
                ever_sent_cmd_ids,
            );
            todo!()
        }
        ClientWsFrame::Push {
            batch_id,
            envelopes,
        } => {
            idle.mark_inbound(now);
            let _ = (batch_id, envelopes);
            todo!()
        }
        ClientWsFrame::ResumePush { pause_epoch } => {
            idle.mark_inbound(now);
            let _ = pause_epoch;
            todo!()
        }
        ClientWsFrame::Ping { client_wall_ms } => {
            idle.mark_inbound(now);
            let _ = client_wall_ms;
            todo!()
        }
        ClientWsFrame::ReadingPulse {
            client_wall_ms,
            latest_positions,
            telemetry_batch,
        } => {
            idle.mark_inbound(now);
            let _ = (client_wall_ms, latest_positions, telemetry_batch);
            todo!()
        }
        ClientWsFrame::TelemetryBatch {
            client_wall_ms,
            records,
        } => {
            idle.mark_inbound(now);
            let _ = (client_wall_ms, records);
            todo!()
        }
        ClientWsFrame::QueryBookProgressList { query_id, book_id } => {
            let _ = (query_id, book_id);
            todo!()
        }
    }
}

async fn run_ws_connection(socket: WebSocket, state: ServerAppState) {
    let _ = (
        socket,
        state.config.runtime.ws_inbound_idle_timeout(),
        dispatch_client_ws_frame,
        PhantomData::<Message>,
    );
    todo!()
}
