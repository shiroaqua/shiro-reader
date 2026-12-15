//! Stateful `/sync/ws` session machine, exhaustive 8-variant frame handler, and disconnect cleanup.

use std::time::{SystemTime, UNIX_EPOCH};

use shiro_crypto::{CryptoError, verify_access_jwt};
use shiro_domain::{DeviceId, SessionId, Timestamp, UserId};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use shiro_protocol::{ClientWsFrame, ServerWsFrame};
use tokio::{sync::mpsc, time::Instant};
use uuid::Uuid;

use crate::{
    ServerAppState, ServerError,
    actor::{SubscribeSessionInput, UserLibraryHandle, types::PushBatchOutcome},
    ws::WsConnectionIdleTracker,
};

pub(crate) enum WsSessionState {
    Unauthenticated,
    Authenticated {
        user_id: UserId,
        device_id: DeviceId,
        session_id: SessionId,
        user_actor: UserLibraryHandle,
        outbound_rx: Option<mpsc::Receiver<ServerWsFrame>>,
    },
}

pub(crate) enum SessionStepOutput {
    Send(ServerWsFrame),
    SendAndClose(ServerWsFrame),
    None,
}

pub(crate) fn current_wall_timestamp() -> Result<Timestamp, ServerError> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|err| ServerError::Io {
        stage: "ws_clock", source: std::io::Error::other(err.to_string()),
    })?;
    let millis = i64::try_from(elapsed.as_millis()).map_err(|_| ServerError::Io {
        stage: "ws_clock", source: std::io::Error::other("system clock overflow"),
    })?;
    Ok(Timestamp::from_millis(millis))
}

fn unauth_err() -> SessionStepOutput {
    SessionStepOutput::SendAndClose(ServerWsFrame::ProtocolError {
        code: CryptoError::JwtInvalid.error_code(), fatal: true,
    })
}

pub(crate) async fn handle_session_frame(
    state: &ServerAppState,
    session: &mut WsSessionState,
    idle: &mut WsConnectionIdleTracker,
    frame: ClientWsFrame,
    now: Instant,
) -> Result<SessionStepOutput, ServerError> {
    match frame {
        ClientWsFrame::Authenticate { access_token, device_id, device_model, platform } => {
            if matches!(session, WsSessionState::Authenticated { .. }) {
                let err = ServerError::BadRequest { detail: "session already authenticated".to_owned() };
                return Ok(SessionStepOutput::SendAndClose(err.to_ws_protocol_error(true)));
            }
            let wall_now = current_wall_timestamp()?;
            let claims = match verify_access_jwt(&access_token, &state.config.jwt_verifying_key, wall_now) {
                Ok(c) if c.server_id == state.server_id && c.device_id == device_id => c,
                Ok(_) => return Ok(SessionStepOutput::SendAndClose(ServerWsFrame::AuthError { code: CryptoError::JwtInvalid.error_code() })),
                Err(err) => return Ok(SessionStepOutput::SendAndClose(ServerWsFrame::AuthError { code: err.error_code() })),
            };
            let user_actor = state.actor_manager.acquire_user_actor(claims.user_id).await?;
            if let Err(err) = user_actor.register_device(device_id, device_model, platform, wall_now).await {
                if let Err(close_err) = state.actor_manager.notify_connection_closed(claims.user_id).await {
                    tracing::warn!(user_id = %claims.user_id.as_uuid(), %close_err, "failed to release ws connection count");
                }
                return Err(err);
            }
            let ws_session_id = SessionId::from_uuid(Uuid::now_v7());
            *session = WsSessionState::Authenticated {
                user_id: claims.user_id, device_id, session_id: ws_session_id, user_actor, outbound_rx: None,
            };
            idle.mark_inbound(now);
            Ok(SessionStepOutput::Send(ServerWsFrame::AuthOk {
                server_id: state.server_id, user_id: claims.user_id, server_now_ms: wall_now,
            }))
        }
        ClientWsFrame::Subscribe {
            server_id, after_seq, after_event_id, after_chain_hash, ever_sent_cmd_ids,
        } => {
            let WsSessionState::Authenticated { device_id, session_id, user_actor, outbound_rx, .. } = session else {
                return Ok(unauth_err());
            };
            if server_id != state.server_id {
                return Ok(SessionStepOutput::SendAndClose(ServerWsFrame::ProtocolError {
                    code: ErrorCode::TimelineDiverged, fatal: true,
                }));
            }
            let (outbound_tx, rx) = mpsc::channel(state.config.actor_mailbox_capacity.get());
            let input = SubscribeSessionInput {
                session_id: *session_id, device_id: *device_id, after_seq, after_event_id,
                after_chain_hash, ever_sent_cmd_ids, outbound_tx,
            };
            match user_actor.subscribe_catch_up(input).await {
                Ok(()) => { *outbound_rx = Some(rx); idle.mark_inbound(now); Ok(SessionStepOutput::None) }
                Err(err) => Ok(SessionStepOutput::SendAndClose(err.to_ws_protocol_error(true))),
            }
        }
        ClientWsFrame::Push { batch_id, envelopes } => {
            let WsSessionState::Authenticated { device_id, session_id, user_actor, .. } = session else {
                return Ok(unauth_err());
            };
            idle.mark_inbound(now);
            let was_non_empty = !envelopes.is_empty();
            match user_actor.push_batch_ws(*session_id, *device_id, batch_id, envelopes).await? {
                PushBatchOutcome::DriftPaused { pause_epoch, server_now_ms } => {
                    Ok(SessionStepOutput::Send(ServerWsFrame::ClockDriftPaused {
                        pause_epoch,
                        server_now_ms,
                    }))
                }
                PushBatchOutcome::Acks(results) => {
                    if was_non_empty && results.is_empty() {
                        return Ok(SessionStepOutput::None);
                    }
                    Ok(SessionStepOutput::Send(ServerWsFrame::PushAck {
                        batch_id,
                        results,
                        server_now_ms: current_wall_timestamp()?,
                    }))
                }
            }
        }
        ClientWsFrame::ResumePush { pause_epoch } => {
            let WsSessionState::Authenticated { device_id, session_id, user_actor, .. } = session else {
                return Ok(unauth_err());
            };
            idle.mark_inbound(now);
            let _lifted = user_actor.resume_push(*session_id, *device_id, pause_epoch).await?;
            Ok(SessionStepOutput::None)
        }
        ClientWsFrame::Ping { client_wall_ms: _ } => {
            idle.mark_inbound(now);
            Ok(SessionStepOutput::Send(ServerWsFrame::Pong { server_now_ms: current_wall_timestamp()? }))
        }
        ClientWsFrame::ReadingPulse { client_wall_ms: _, latest_positions, telemetry_batch } => {
            let WsSessionState::Authenticated { device_id, session_id, user_actor, .. } = session else {
                return Ok(unauth_err());
            };
            idle.mark_inbound(now);
            let ack = user_actor
                .ingest_telemetry_for_session(
                    *session_id,
                    *device_id,
                    current_wall_timestamp()?,
                    latest_positions,
                    telemetry_batch,
                )
                .await?;
            Ok(SessionStepOutput::Send(ack))
        }
        ClientWsFrame::TelemetryBatch { client_wall_ms: _, records } => {
            let WsSessionState::Authenticated { device_id, session_id, user_actor, .. } = session else {
                return Ok(unauth_err());
            };
            idle.mark_inbound(now);
            let ack = user_actor
                .ingest_telemetry_for_session(
                    *session_id,
                    *device_id,
                    current_wall_timestamp()?,
                    Vec::new(),
                    records,
                )
                .await?;
            Ok(SessionStepOutput::Send(ack))
        }
        ClientWsFrame::QueryBookProgressList { query_id, book_id } => {
            let WsSessionState::Authenticated { device_id, session_id, user_actor, .. } = session else {
                return Ok(unauth_err());
            };
            idle.mark_inbound(now);
            let device_positions = user_actor
                .query_book_progress_for_session(*session_id, *device_id, query_id, book_id)
                .await?;
            Ok(SessionStepOutput::Send(ServerWsFrame::BookProgressListReply {
                query_id,
                book_id,
                device_positions,
            }))
        }
    }
}

pub(crate) async fn cleanup_session(state: &ServerAppState, session: WsSessionState) {
    if let WsSessionState::Authenticated { user_id, device_id, session_id, user_actor, outbound_rx } = session {
        drop(outbound_rx);
        if let Err(err) = user_actor.disconnect_session(device_id, session_id).await {
            tracing::warn!(user_id = %user_id.as_uuid(), %err, "failed to disconnect ws session");
        }
        if let Err(err) = state.actor_manager.notify_connection_closed(user_id).await {
            tracing::warn!(user_id = %user_id.as_uuid(), %err, "failed to notify actor manager of ws close");
        }
    }
}
