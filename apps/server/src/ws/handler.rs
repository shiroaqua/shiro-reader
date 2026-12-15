//! WebSocket upgrade handler, inbound idle tracking, and exhaustive [`ClientWsFrame`] dispatch
//! for `GET /sync/ws` (`ROUTE_SYNC_WS`).

use axum::{
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, header::AUTHORIZATION},
    response::Response,
};
use shiro_crypto::{CryptoError, verify_access_jwt};
use shiro_error_catalog::CatalogMappedError;
use shiro_protocol::{ClientWsFrame, ServerWsFrame};
use tokio::time::Instant;

use crate::{
    ServerAppState, ServerError,
    http::auth_routes::extract_bearer_claims,
    ws::session::{
        self, SessionStepOutput, WsSessionState, current_wall_timestamp, handle_session_frame,
    },
};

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
    if headers.contains_key(AUTHORIZATION) {
        let claims = extract_bearer_claims(&headers, &state.config)?;
        if claims.server_id != state.server_id {
            return Err(ServerError::Unauthorized { detail: "server_id mismatch in token" });
        }
    }
    Ok(ws.on_upgrade(move |socket| run_ws_connection(socket, state)))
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
    match frame {
        ClientWsFrame::Authenticate {
            access_token, device_id, device_model: _, platform: _,
        } => {
            let wall_now = current_wall_timestamp()?;
            match verify_access_jwt(&access_token, &state.config.jwt_verifying_key, wall_now) {
                Ok(c) if c.server_id == state.server_id && c.device_id == device_id => {
                    idle.mark_inbound(now);
                    Ok(Some(ServerWsFrame::AuthOk {
                        server_id: state.server_id, user_id: c.user_id, server_now_ms: wall_now,
                    }))
                }
                Ok(_) => Ok(Some(ServerWsFrame::AuthError { code: CryptoError::JwtInvalid.error_code() })),
                Err(err) => Ok(Some(ServerWsFrame::AuthError { code: err.error_code() })),
            }
        }
        ClientWsFrame::Subscribe {
            server_id: _, after_seq: _, after_event_id: _, after_chain_hash: _, ever_sent_cmd_ids: _,
        }
        | ClientWsFrame::QueryBookProgressList { query_id: _, book_id: _ } => {
            Err(ServerError::Unauthorized { detail: "websocket session not authenticated" })
        }
        ClientWsFrame::Push { batch_id: _, envelopes: _ }
        | ClientWsFrame::ResumePush { pause_epoch: _ }
        | ClientWsFrame::ReadingPulse { client_wall_ms: _, latest_positions: _, telemetry_batch: _ }
        | ClientWsFrame::TelemetryBatch { client_wall_ms: _, records: _ } => {
            idle.mark_inbound(now);
            Err(ServerError::Unauthorized { detail: "websocket session not authenticated" })
        }
        ClientWsFrame::Ping { client_wall_ms: _ } => {
            idle.mark_inbound(now);
            Ok(Some(ServerWsFrame::Pong { server_now_ms: current_wall_timestamp()? }))
        }
    }
}

async fn recv_outbound(session: &mut WsSessionState) -> Option<ServerWsFrame> {
    match session {
        WsSessionState::Authenticated { outbound_rx: Some(rx), .. } => rx.recv().await,
        WsSessionState::Unauthenticated | WsSessionState::Authenticated { outbound_rx: None, .. } => {
            std::future::pending().await
        }
    }
}

async fn send_ws_frame(socket: &mut WebSocket, frame: &ServerWsFrame) -> bool {
    match serde_json::to_string(frame) {
        Ok(json) => socket.send(Message::text(json)).await.is_ok(),
        Err(err) => {
            tracing::warn!(%err, "failed to serialize outbound ws frame");
            false
        }
    }
}

async fn close_socket(socket: &mut WebSocket) {
    if let Err(err) = socket.send(Message::Close(None)).await {
        tracing::debug!(%err, "failed to send ws close frame");
    }
}

async fn send_and_close(socket: &mut WebSocket, frame: &ServerWsFrame) {
    let _sent = send_ws_frame(socket, frame).await;
    close_socket(socket).await;
}

async fn run_ws_connection(mut socket: WebSocket, state: ServerAppState) {
    let mut idle = WsConnectionIdleTracker::new(Instant::now());
    let timeout_dur = state.config.runtime.ws_inbound_idle_timeout().get();
    let mut session = WsSessionState::Unauthenticated;
    loop {
        let Some(deadline) = idle.last_inbound_at().checked_add(timeout_dur) else {
            close_socket(&mut socket).await;
            break;
        };
        tokio::select! {
            maybe_msg = socket.recv() => {
                let Some(Ok(msg)) = maybe_msg else { break };
                match msg {
                    Message::Text(txt) => match serde_json::from_str::<ClientWsFrame>(&txt) {
                        Ok(frame) => match handle_session_frame(&state, &mut session, &mut idle, frame, Instant::now()).await {
                            Ok(SessionStepOutput::None) => {}
                            Ok(SessionStepOutput::Send(out)) => if !send_ws_frame(&mut socket, &out).await { break; },
                            Ok(SessionStepOutput::SendAndClose(out)) => { send_and_close(&mut socket, &out).await; break; }
                            Err(err) => { send_and_close(&mut socket, &err.to_ws_protocol_error(true)).await; break; }
                        },
                        Err(err) => {
                            let f = ServerError::BadRequest { detail: format!("invalid websocket frame: {err}") }.to_ws_protocol_error(true);
                            send_and_close(&mut socket, &f).await; break;
                        }
                    },
                    Message::Binary(_) => {
                        let f = ServerError::BadRequest { detail: "binary websocket frames are unsupported".to_owned() }.to_ws_protocol_error(true);
                        send_and_close(&mut socket, &f).await; break;
                    }
                    Message::Ping(p) => { idle.mark_inbound(Instant::now()); if socket.send(Message::Pong(p)).await.is_err() { break; } }
                    Message::Pong(_) => idle.mark_inbound(Instant::now()),
                    Message::Close(_) => break,
                }
            }
            maybe_out = recv_outbound(&mut session) => {
                let Some(frame) = maybe_out else { close_socket(&mut socket).await; break; };
                let is_fatal = matches!(frame, ServerWsFrame::ProtocolError { fatal: true, .. });
                let sent = send_ws_frame(&mut socket, &frame).await;
                if !sent || is_fatal { if is_fatal { close_socket(&mut socket).await; } break; }
            }
            () = tokio::time::sleep_until(deadline) => { close_socket(&mut socket).await; break; }
        }
    }
    session::cleanup_session(&state, session).await;
}
