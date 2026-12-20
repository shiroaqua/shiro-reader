//! Client WS framing, `/system/info` preflight, four-stage background catch-up,
//! and split non-cancellable WS reader/writer tasks (`§1.2.2`, `Rule G-4(1)`).

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use domain::{BookId, Timestamp};
use protocol::{CommandId, ServerId, UserId};
use protocol::{
    ChunkIndex, ClientPlatform, ClientWsFrame, LibraryCommand, OutboxStatus,
    ROUTE_SYNC_WS, ServerSeq, ServerWsFrame, SnapshotChunkPayload, TimelineCursor,
};
use sync_kernel::Footprint;
use tokio::{
    net::TcpStream,
    sync::{mpsc, watch},
    task::JoinHandle,
    time::Instant,
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

use crate::{
    ClientEngineError,
    cas::LocalCasStore,
    db::query_conflict_inbox,
    eviction::BookEvictionNotice,
    rebase::{
        InboundServerDelta, MonotonicServerClockAnchor, RebaseOutcome, StagedCheckpointBundle,
        clock_heal::apply_caught_up_fence,
        scoped_rebase::{execute_remote_delta_rebase, land_prefix_checkpoint_atomic},
    },
    scheduler::{ClientNotificationEvent, EngineEffectSink},
    sync::{
        ContentPlaneClient, LiveBookAssetRequirement, SyncConnectionSnapshot, SyncEngineBootstrap,
    },
    workspace::WorkspaceHandle,
};

pub(crate) type ClientWsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

const WS_OUTBOUND_CHANNEL_CAPACITY: usize = 64;

#[derive(Debug)]
pub(crate) enum WsOutboundMsg {
    Frame(ClientWsFrame),
    Pong(Bytes),
    Close,
}

pub(crate) type WsOutboundTx = mpsc::Sender<WsOutboundMsg>;

#[derive(Debug)]
pub(crate) enum WsIoInboundEvent {
    Frame { session_gen: u64, frame: ServerWsFrame },
    Closed { session_gen: u64, error: Option<ClientEngineError> },
}

pub(crate) struct ConnectNetworkParams {
    pub(crate) content_client: ContentPlaneClient,
    pub(crate) access_token: String,
    pub(crate) bootstrap: SyncEngineBootstrap,
    pub(crate) bound_server_id: ServerId,
    pub(crate) bound_user_id: UserId,
    pub(crate) after_cursor: TimelineCursor,
    pub(crate) ever_sent_cmd_ids: Vec<CommandId>,
    pub(crate) status_tx: watch::Sender<SyncConnectionSnapshot>,
}

pub(crate) struct PreparedCatchupSession {
    pub(crate) ws: ClientWsStream,
    pub(crate) bound_server_id: ServerId,
    pub(crate) bound_user_id: UserId,
    pub(crate) bundle: Option<StagedCheckpointBundle>,
    pub(crate) deltas: Vec<InboundServerDelta>,
    pub(crate) head_cursor: TimelineCursor,
    pub(crate) caught_up_now: Timestamp,
    pub(crate) latest_server_now_ms: Timestamp,
}

enum CatchupStaging {
    PathA { deltas: Vec<InboundServerDelta> },
    PathBReceiving { bundle: StagedCheckpointBundle, last_chunk_index: Option<ChunkIndex> },
    PathBTail { bundle: StagedCheckpointBundle, tail_deltas: Vec<InboundServerDelta> },
}

fn transport(detail: impl Into<String>) -> ClientEngineError {
    ClientEngineError::Transport { detail: detail.into() }
}

fn refresh_clock_anchor(anchor: &mut Option<MonotonicServerClockAnchor>, server_now_ms: Timestamp) {
    let now = Instant::now();
    match anchor {
        Some(a) => a.refresh(server_now_ms, now),
        None => *anchor = Some(MonotonicServerClockAnchor::new(server_now_ms, now)),
    }
}

fn derive_ws_url(base_url: &str) -> Result<String, ClientEngineError> {
    let trimmed = base_url.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("http://") && !rest.is_empty() {
        return Ok(format!("ws://{rest}{ROUTE_SYNC_WS}"));
    }
    if let Some(rest) = trimmed.strip_prefix("https://") && !rest.is_empty() {
        return Ok(format!("wss://{rest}{ROUTE_SYNC_WS}"));
    }
    Err(transport(format!("unsupported base_url scheme for ws: {base_url}")))
}

async fn send_ws_frame_direct(
    ws: &mut ClientWsStream,
    frame: &ClientWsFrame,
) -> Result<(), ClientEngineError> {
    let json = serde_json::to_string(frame)
        .map_err(|e| transport(format!("serialize_ws_frame: {e}")))?;
    ws.send(Message::Text(json.into()))
        .await
        .map_err(|e| transport(format!("send_ws_frame: {e}")))
}

async fn recv_ws_frame_direct(
    ws: &mut ClientWsStream,
) -> Result<Option<ServerWsFrame>, ClientEngineError> {
    loop {
        match ws.next().await {
            None | Some(Ok(Message::Close(_))) => return Ok(None),
            Some(Err(e)) => return Err(transport(format!("recv_ws_frame: {e}"))),
            Some(Ok(Message::Text(txt))) => {
                return serde_json::from_str(txt.as_str())
                    .map(Some)
                    .map_err(|e| transport(format!("deserialize_ws_frame: {e}")));
            }
            Some(Ok(Message::Ping(p))) => {
                ws.send(Message::Pong(p))
                    .await
                    .map_err(|e| transport(format!("send_ws_pong: {e}")))?;
            }
            Some(Ok(Message::Pong(_))) => {}
            Some(Ok(Message::Binary(_))) => return Err(transport("unexpected binary ws frame")),
            Some(Ok(Message::Frame(_))) => return Err(transport("unexpected raw ws frame")),
        }
    }
}

pub(crate) async fn send_ws_frame_queued(
    ws_tx: &WsOutboundTx,
    frame: ClientWsFrame,
) -> Result<(), ClientEngineError> {
    ws_tx
        .send(WsOutboundMsg::Frame(frame))
        .await
        .map_err(|_| transport("ws writer task closed"))
}

/// Splits an established `ClientWsStream` into dedicated non-cancellable writer and reader tasks
/// so `tokio::select!` in `SyncEngineActor` can never cancel `SinkExt::send(Pong | Text)` mid-flush.
pub(crate) fn spawn_ws_io_tasks(
    ws: ClientWsStream,
    session_gen: u64,
    inbound_tx: mpsc::Sender<WsIoInboundEvent>,
) -> (WsOutboundTx, JoinHandle<()>, JoinHandle<()>) {
    let (mut ws_sink, mut ws_stream) = ws.split();
    let (out_tx, mut out_rx) = mpsc::channel::<WsOutboundMsg>(WS_OUTBOUND_CHANNEL_CAPACITY);

    let inbound_tx_w = inbound_tx.clone();
    let writer_handle = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            let wire = match msg {
                WsOutboundMsg::Frame(frame) => match serde_json::to_string(&frame) {
                    Ok(json) => Message::Text(json.into()),
                    Err(err) => {
                        if inbound_tx_w
                            .send(WsIoInboundEvent::Closed {
                                session_gen,
                                error: Some(transport(format!("serialize_ws_frame: {err}"))),
                            })
                            .await
                            .is_err()
                        {
                            tracing::debug!("sync actor closed before ws serialize error delivery");
                        }
                        break;
                    }
                },
                WsOutboundMsg::Pong(payload) => Message::Pong(payload),
                WsOutboundMsg::Close => {
                    if let Err(err) = ws_sink.send(Message::Close(None)).await {
                        tracing::debug!(%err, "ws close frame send failed");
                    }
                    break;
                }
            };
            if let Err(err) = ws_sink.send(wire).await {
                if inbound_tx_w
                    .send(WsIoInboundEvent::Closed {
                        session_gen,
                        error: Some(transport(format!("send_ws_frame: {err}"))),
                    })
                    .await
                    .is_err()
                {
                    tracing::debug!("sync actor closed before ws send error delivery");
                }
                break;
            }
        }
    });

    let pong_tx = out_tx.clone();
    let reader_handle = tokio::spawn(async move {
        let close_error = loop {
            match ws_stream.next().await {
                None | Some(Ok(Message::Close(_))) => break None,
                Some(Err(err)) => break Some(transport(format!("recv_ws_frame: {err}"))),
                Some(Ok(Message::Text(txt))) => match serde_json::from_str::<ServerWsFrame>(txt.as_str()) {
                    Ok(frame) => {
                        if inbound_tx
                            .send(WsIoInboundEvent::Frame { session_gen, frame })
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(err) => break Some(transport(format!("deserialize_ws_frame: {err}"))),
                },
                Some(Ok(Message::Ping(payload))) => {
                    if pong_tx.send(WsOutboundMsg::Pong(payload)).await.is_err() {
                        break Some(transport("ws writer task closed while replying pong"));
                    }
                }
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Binary(_))) => break Some(transport("unexpected binary ws frame")),
                Some(Ok(Message::Frame(_))) => break Some(transport("unexpected raw ws frame")),
            }
        };
        if inbound_tx
            .send(WsIoInboundEvent::Closed {
                session_gen,
                error: close_error,
            })
            .await
            .is_err()
        {
            tracing::debug!("sync actor closed before ws close event delivery");
        }
    });

    (out_tx, reader_handle, writer_handle)
}

fn collect_live_book_requirements(
    bundle: Option<&StagedCheckpointBundle>,
    deltas: &[InboundServerDelta],
) -> Vec<LiveBookAssetRequirement> {
    let mut reqs = Vec::new();
    if let Some(ckpt) = bundle {
        for chunk in &ckpt.chunks {
            if let SnapshotChunkPayload::Books(books) = chunk {
                reqs.extend(books.iter().map(|b| LiveBookAssetRequirement {
                    file_hash: b.file_hash,
                    book_type: b.book_type,
                    file_size: b.file_size,
                }));
            }
        }
    }
    for delta in deltas {
        if let LibraryCommand::AddBook { file_hash, book_type, file_size, .. } = &delta.envelope.command {
            reqs.push(LiveBookAssetRequirement {
                file_hash: *file_hash,
                book_type: *book_type,
                file_size: *file_size,
            });
        }
    }
    reqs
}

fn merge_rebase_outcome(
    out: RebaseOutcome,
    fp: &mut Footprint,
    ev: &mut Vec<BookEvictionNotice>,
    inbox: &mut Vec<CommandId>,
) {
    fp.slices.extend(out.affected_footprint.slices);
    if let Some(notice) = out.eviction_notice {
        ev.push(notice);
    }
    inbox.extend(out.evicted_to_inbox);
}

pub(crate) async fn load_subscribe_cursor_and_ever_sent(
    workspace: &mut WorkspaceHandle,
    bound_server_id: ServerId,
    max_unacked_ever_sent: usize,
) -> Result<(TimelineCursor, Vec<CommandId>), ClientEngineError> {
    let mut tx = workspace.write_db_mut().begin_local_write_tx().await?;
    let (meta, mut rows) = (
        tx.base_read().load_sync_meta().await?,
        tx.work_write().load_all_outbox_rows().await?,
    );
    tx.commit().await?;
    if let Some(meta_sid) = meta.server_id && meta_sid != bound_server_id {
        return Err(ClientEngineError::ServerIdMismatch {
            expected: bound_server_id,
            actual: meta_sid,
        });
    }
    rows.sort_by_key(|r| r.local_seq);
    let ids = rows
        .into_iter()
        .filter(|r| {
            r.ever_sent
                || matches!(
                    r.status,
                    OutboxStatus::InFlight { .. } | OutboxStatus::Queued { ever_sent: true }
                )
        })
        .take(max_unacked_ever_sent)
        .map(|r| r.command_id)
        .collect();
    Ok((meta.cursor, ids))
}

/// Runs all slow network and CAS strong-gate I/O (`/system/info`, WS connect, auth, catch-up stream,
/// and live book downloads) inside a detached background task so `SyncEngineActor` stays responsive.
pub(crate) async fn run_connect_and_catchup_network(
    params: ConnectNetworkParams,
) -> Result<PreparedCatchupSession, ClientEngineError> {
    params.status_tx.send_replace(SyncConnectionSnapshot::Connecting);
    let info = params.content_client.fetch_system_info().await?;
    if info.server_id != params.bound_server_id {
        return Err(ClientEngineError::ServerIdMismatch {
            expected: params.bound_server_id,
            actual: info.server_id,
        });
    }

    let ws_url = derive_ws_url(params.content_client.base_url())?;
    let (mut ws, _resp) = tokio_tungstenite::connect_async(&ws_url)
        .await
        .map_err(|e| transport(format!("ws_connect: {e}")))?;
    params.status_tx.send_replace(SyncConnectionSnapshot::Authenticating);
    send_ws_frame_direct(
        &mut ws,
        &ClientWsFrame::Authenticate {
            access_token: params.access_token.clone(),
            device_id: params.bootstrap.device_id,
            device_model: params.bootstrap.device_model.clone(),
            platform: ClientPlatform::CURRENT,
        },
    )
    .await?;
    let mut latest_server_now_ms = match recv_ws_frame_direct(&mut ws)
        .await?
        .ok_or_else(|| transport("ws closed during auth"))?
    {
        ServerWsFrame::AuthOk { server_id, user_id, server_now_ms } => {
            if server_id != params.bound_server_id {
                return Err(ClientEngineError::ServerIdMismatch {
                    expected: params.bound_server_id,
                    actual: server_id,
                });
            }
            if user_id != params.bound_user_id {
                return Err(transport("auth user_id mismatch"));
            }
            server_now_ms
        }
        ServerWsFrame::AuthError { code } | ServerWsFrame::ProtocolError { code, .. } => {
            return Err(ClientEngineError::RemoteProtocol { code });
        }
        ServerWsFrame::ServerDelta { .. }
        | ServerWsFrame::SnapshotBegin { .. }
        | ServerWsFrame::SnapshotChunk { .. }
        | ServerWsFrame::SnapshotEnd { .. }
        | ServerWsFrame::CaughtUp { .. }
        | ServerWsFrame::PushAck { .. }
        | ServerWsFrame::ClockDriftPaused { .. }
        | ServerWsFrame::Pong { .. }
        | ServerWsFrame::ReadingPulseAck { .. }
        | ServerWsFrame::BookProgressListReply { .. } => {
            return Err(transport("unexpected ws frame during auth"));
        }
    };

    let (after_event_id, after_chain_hash) = match params.after_cursor {
        TimelineCursor::Genesis => (None, None),
        TimelineCursor::At { event_id, chain_hash, .. } => (Some(event_id), Some(chain_hash)),
    };
    send_ws_frame_direct(
        &mut ws,
        &ClientWsFrame::Subscribe {
            server_id: params.bound_server_id,
            after_seq: params.after_cursor.server_seq(),
            after_event_id,
            after_chain_hash,
            ever_sent_cmd_ids: params.ever_sent_cmd_ids,
        },
    )
    .await?;
    params
        .status_tx
        .send_replace(SyncConnectionSnapshot::CatchingUp { target_seq: None });

    let mut staging = CatchupStaging::PathA { deltas: Vec::new() };
    let (bundle, deltas, head_cursor, caught_up_now) = loop {
        match recv_ws_frame_direct(&mut ws)
            .await?
            .ok_or_else(|| transport("ws closed during catchup"))?
        {
            ServerWsFrame::ServerDelta {
                server_seq,
                event_id,
                chain_hash,
                envelope,
                server_now_ms,
            } => {
                latest_server_now_ms = latest_server_now_ms.max(server_now_ms);
                let delta = InboundServerDelta { server_seq, event_id, chain_hash, envelope };
                match &mut staging {
                    CatchupStaging::PathA { deltas } => deltas.push(delta),
                    CatchupStaging::PathBTail { tail_deltas, .. } => tail_deltas.push(delta),
                    CatchupStaging::PathBReceiving { .. } => {
                        return Err(transport("ServerDelta before SnapshotEnd"));
                    }
                }
            }
            ServerWsFrame::SnapshotBegin {
                checkpoint_seq,
                event_id_k,
                chain_hash_k,
                max_hlc_k,
                reconciled_commands,
                historical_cas_manifests,
                server_now_ms,
            } => {
                latest_server_now_ms = latest_server_now_ms.max(server_now_ms);
                match staging {
                    CatchupStaging::PathA { deltas } if deltas.is_empty() => {
                        ServerSeq::from(checkpoint_seq)
                            .as_u64()
                            .checked_add(1)
                            .ok_or_else(|| transport("checkpoint_seq overflow"))?;
                        params.status_tx.send_replace(SyncConnectionSnapshot::CatchingUp {
                            target_seq: Some(ServerSeq::from(checkpoint_seq)),
                        });
                        let bundle = StagedCheckpointBundle {
                            checkpoint_seq,
                            event_id_k,
                            chain_hash_k,
                            max_hlc_k,
                            reconciled_commands,
                            historical_cas_manifests,
                            chunks: Vec::new(),
                        };
                        staging = CatchupStaging::PathBReceiving { bundle, last_chunk_index: None };
                    }
                    CatchupStaging::PathA { .. }
                    | CatchupStaging::PathBReceiving { .. }
                    | CatchupStaging::PathBTail { .. } => {
                        return Err(transport("unexpected SnapshotBegin during catchup"));
                    }
                }
            }
            ServerWsFrame::SnapshotChunk { chunk_index, payload } => match &mut staging {
                CatchupStaging::PathBReceiving { bundle, last_chunk_index } => {
                    if last_chunk_index.is_some_and(|prev| chunk_index <= prev) {
                        return Err(transport("non-monotonic SnapshotChunk index"));
                    }
                    *last_chunk_index = Some(chunk_index);
                    bundle.chunks.push(payload);
                }
                CatchupStaging::PathA { .. } | CatchupStaging::PathBTail { .. } => {
                    return Err(transport("SnapshotChunk outside snapshot stream"));
                }
            },
            ServerWsFrame::SnapshotEnd { checkpoint_seq, event_id_k, chain_hash_k } => {
                match staging {
                    CatchupStaging::PathBReceiving { bundle, .. }
                        if (checkpoint_seq, event_id_k, chain_hash_k)
                            == (bundle.checkpoint_seq, bundle.event_id_k, bundle.chain_hash_k) =>
                    {
                        staging = CatchupStaging::PathBTail { bundle, tail_deltas: Vec::new() };
                    }
                    CatchupStaging::PathBReceiving { .. } => {
                        return Err(transport("SnapshotEnd cursor mismatch with SnapshotBegin"));
                    }
                    CatchupStaging::PathA { .. } | CatchupStaging::PathBTail { .. } => {
                        return Err(transport("SnapshotEnd without SnapshotBegin"));
                    }
                }
            }
            ServerWsFrame::CaughtUp { head_cursor, server_now_ms } => {
                latest_server_now_ms = latest_server_now_ms.max(server_now_ms);
                match staging {
                    CatchupStaging::PathA { deltas } => {
                        break (None, deltas, head_cursor, server_now_ms);
                    }
                    CatchupStaging::PathBTail { bundle, tail_deltas } => {
                        break (Some(bundle), tail_deltas, head_cursor, server_now_ms);
                    }
                    CatchupStaging::PathBReceiving { .. } => {
                        return Err(transport("CaughtUp before SnapshotEnd"));
                    }
                }
            }
            ServerWsFrame::ProtocolError { code, .. } | ServerWsFrame::AuthError { code } => {
                return Err(ClientEngineError::RemoteProtocol { code });
            }
            ServerWsFrame::AuthOk { .. }
            | ServerWsFrame::PushAck { .. }
            | ServerWsFrame::ClockDriftPaused { .. }
            | ServerWsFrame::Pong { .. }
            | ServerWsFrame::ReadingPulseAck { .. }
            | ServerWsFrame::BookProgressListReply { .. } => {
                return Err(transport("unexpected ws frame during catchup"));
            }
        }
    };

    // Rule G-4(1): Strong CAS gate strictly BEFORE opening SyncWriteTx (in-place zero-copy verify).
    params.status_tx.send_replace(SyncConnectionSnapshot::LocalRebasing {
        target_seq: head_cursor.server_seq(),
    });
    let live_reqs = collect_live_book_requirements(bundle.as_ref(), &deltas);
    params
        .content_client
        .ensure_live_books_present_in_place(&params.access_token, &live_reqs)
        .await?;

    Ok(PreparedCatchupSession {
        ws,
        bound_server_id: params.bound_server_id,
        bound_user_id: params.bound_user_id,
        bundle,
        deltas,
        head_cursor,
        caught_up_now,
        latest_server_now_ms,
    })
}

/// Fast local-DB atomic landing of a `PreparedCatchupSession` inside `SyncEngineActor` (zero network I/O).
pub(crate) async fn commit_prepared_catchup(
    workspace: &mut WorkspaceHandle,
    cas_store: &LocalCasStore,
    effects: &EngineEffectSink,
    bootstrap: &SyncEngineBootstrap,
    clock_anchor: &mut Option<MonotonicServerClockAnchor>,
    prepared: &PreparedCatchupSession,
) -> Result<Vec<BookId>, ClientEngineError> {
    refresh_clock_anchor(clock_anchor, prepared.latest_server_now_ms);
    refresh_clock_anchor(clock_anchor, prepared.caught_up_now);
    let (cfg, cas) = (&bootstrap.runtime_cfg, cas_store.registry());
    let (mut merged_fp, mut evictions, mut evicted_inbox) =
        (Footprint::default(), Vec::new(), Vec::new());
    {
        let mut tx = workspace.write_db_mut().begin_sync_write_tx().await?;
        if let Some(ckpt) = prepared.bundle.as_ref() {
            merge_rebase_outcome(
                land_prefix_checkpoint_atomic(&mut tx, cas, ckpt).await?,
                &mut merged_fp,
                &mut evictions,
                &mut evicted_inbox,
            );
        }
        for delta in &prepared.deltas {
            merge_rebase_outcome(
                execute_remote_delta_rebase(&mut tx, cas, delta).await?,
                &mut merged_fp,
                &mut evictions,
                &mut evicted_inbox,
            );
        }
        let _reset_rows =
            apply_caught_up_fence(&mut tx, cfg, prepared.caught_up_now)
                .await?;
        tx.commit().await?;
    }
    if !merged_fp.slices.is_empty()
        && let Err(err) = effects.invalidate_footprint(&merged_fp).await
    {
        tracing::debug!(%err, "dirty regions sink closed after committed catchup");
    }
    let mut evicted_book_ids = Vec::new();
    for notice in evictions {
        evicted_book_ids.extend(notice.book_ids.iter().copied());
        if let Err(err) = effects.trigger_eviction(notice).await {
            tracing::debug!(%err, "book eviction sink closed after committed catchup");
        }
    }
    if !evicted_inbox.is_empty() {
        match query_conflict_inbox(workspace.read_pool()).await {
            Ok(items) => {
                if let Err(err) = effects
                    .publish_notification(ClientNotificationEvent::ConflictInboxUpdated(items))
                    .await
                {
                    tracing::debug!(%err, "notification sink closed after committed catchup");
                }
            }
            Err(err) => {
                tracing::warn!(%err, "conflict inbox query failed after committed catchup");
            }
        }
    }
    Ok(evicted_book_ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_ws_url_maps_http_and_https_strictly() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(derive_ws_url("http://127.0.0.1:8080")?, "ws://127.0.0.1:8080/sync/ws");
        assert_eq!(derive_ws_url("https://sync.example.com/")?, "wss://sync.example.com/sync/ws");
        assert!(derive_ws_url("ftp://example.com").is_err() && derive_ws_url("http://").is_err());
        Ok(())
    }
}
