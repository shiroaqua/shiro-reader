//! Content Plane CAS streaming HTTP handlers for `.book` blobs (`HEAD`/`PUT`/`GET`) and covers.

use std::{io::{self, ErrorKind, Read, SeekFrom}, path::Path as FsPath, sync::Arc};

use axum::{
    Json, body::Body, extract::{Path, State},
    http::{
        HeaderMap, HeaderValue, StatusCode, response::Builder as ResponseBuilder,
        header::{ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, RANGE},
    },
    response::Response,
};
use bytes::Bytes;
use futures_util::{StreamExt, stream};
use shiro_book_container::{BOOK_CONTAINER_HEADER_LEN, StagedCasFile};
use shiro_domain::{BookType, ContentHash};
use shiro_protocol::{CasUploadResponseDto, HEADER_SHIRO_BOOK_TYPE, HEADER_SHIRO_PAYLOAD_SIZE};
use tokio::{io::{AsyncReadExt, AsyncSeekExt}, sync::mpsc};

use crate::{ServerAppState, ServerError, cas::CasIngestionOutcome, http::auth_routes::extract_bearer_claims};

const CAS_UPLOAD_CHANNEL_CAPACITY: usize = 8;
const CAS_STREAM_CHUNK_LEN: usize = 64 * 1024;
const CACHE_CONTROL_IMMUTABLE: &str = "public, max-age=31536000, immutable";
const ACCEPT_RANGES_BYTES: &str = "bytes";
const OCTET_STREAM_MIME: &str = "application/octet-stream";

/// Handles `HEAD` asset existence checks against the in-memory `CasRegistry`, returning RFC 9110
/// `Content-Length` together with `HEADER_SHIRO_BOOK_TYPE` and `HEADER_SHIRO_PAYLOAD_SIZE`
/// (`Rule D-8(4)`).
///
/// # Errors
///
/// Returns [`ServerError::Unauthorized`], [`ServerError::BadRequest`], or [`ServerError::NotFound`].
pub async fn handle_cas_head(
    State(state): State<ServerAppState>,
    headers: HeaderMap,
    Path(hash_hex): Path<String>,
) -> Result<Response, ServerError> {
    let hash = authorize_and_parse_hash(&headers, &state, &hash_hex)?;
    let meta = state.cas_store.head_metadata(hash).ok_or(ServerError::NotFound { resource: "cas_blob" })?;
    let book_type = match meta.book_type { BookType::Epub => "EPUB", BookType::Pdf => "PDF" };
    let builder = immutable_response(StatusCode::OK, hash, meta.content_length)?
        .header(HEADER_SHIRO_BOOK_TYPE, HeaderValue::from_static(book_type))
        .header(HEADER_SHIRO_PAYLOAD_SIZE, header_value(&meta.payload_size.as_u64().to_string(), "cas_head_payload")?)
        .header(ACCEPT_RANGES, HeaderValue::from_static(ACCEPT_RANGES_BYTES));
    build_response(builder, Body::empty())
}

/// Streams a `.book` upload into the isolated CAS staging directory, validates it through
/// `CasIngestionGate`, and commits it into the CAS pool.
///
/// # Errors
///
/// Returns [`ServerError::Unauthorized`], [`ServerError::BadRequest`],
/// [`ServerError::CasPolicyRejected`] (`403`), or [`ServerError::CasCorruptBook`] (`422`).
pub async fn handle_cas_put(
    State(state): State<ServerAppState>,
    headers: HeaderMap,
    Path(hash_hex): Path<String>,
    body: Body,
) -> Result<(StatusCode, Json<CasUploadResponseDto>), ServerError> {
    let expected_hash = authorize_and_parse_hash(&headers, &state, &hash_hex)?;
    let staging_dir = state.cas_store.staging_dir().to_path_buf();
    let (tx, rx) = mpsc::channel::<Result<Bytes, String>>(CAS_UPLOAD_CHANNEL_CAPACITY);
    let stage_task = tokio::task::spawn_blocking(move || {
        let mut reader = ChannelChunkReader { rx, current: None };
        StagedCasFile::stage_from_container_stream(&staging_dir, expected_hash, &mut reader)
    });

    let mut data_stream = body.into_data_stream();
    let mut stream_err: Option<String> = None;
    while let Some(next) = data_stream.next().await {
        match next {
            Ok(chunk) if chunk.is_empty() => continue,
            Ok(chunk) => if tx.send(Ok(chunk)).await.is_err() { break; },
            Err(err) => {
                let msg = err.to_string();
                stream_err = Some(msg.clone());
                if tx.send(Err(msg)).await.is_err() { break; }
                break;
            }
        }
    }
    drop(tx);

    let staged = stage_task.await.map_err(join_err("cas_put_stage_join"))??;
    let staged_path = staged.temp_path().to_path_buf();
    if let Some(detail) = stream_err {
        cleanup_staged_file(&staged_path).await;
        return Err(ServerError::BadRequest { detail: format!("CAS upload stream error: {detail}") });
    }
    let (outcome, _report) = match state.ingestion_gate.validate_and_admit_staged(expected_hash, staged).await {
        Ok(admitted) => admitted,
        Err(err) => {
            cleanup_staged_file(&staged_path).await;
            return Err(err);
        }
    };
    match outcome {
        CasIngestionOutcome::NewlyCommitted(dto) => Ok((StatusCode::CREATED, Json(dto))),
        CasIngestionOutcome::AlreadyExisted(dto) => Ok((StatusCode::OK, Json(dto))),
    }
}

/// Streams a committed `.book` container blob with HTTP `Range` (`200` / `206` / `416`),
/// `Accept-Ranges: bytes`, `ETag`, and `Cache-Control: immutable` support.
///
/// # Errors
///
/// Returns [`ServerError::Unauthorized`], [`ServerError::BadRequest`], [`ServerError::NotFound`],
/// or [`ServerError::RangeNotSatisfiable`] (`416`).
pub async fn handle_cas_get(
    State(state): State<ServerAppState>,
    headers: HeaderMap,
    Path(hash_hex): Path<String>,
) -> Result<Response, ServerError> {
    let hash = authorize_and_parse_hash(&headers, &state, &hash_hex)?;
    let cas_store = Arc::clone(&state.cas_store);
    let (header, std_file) = tokio::task::spawn_blocking(move || cas_store.open_container_readonly(hash))
        .await.map_err(join_err("cas_get_open_join"))??;
    let total_len = header.payload_size().as_u64()
        .checked_add(BOOK_CONTAINER_HEADER_LEN as u64)
        .ok_or(ServerError::RangeNotSatisfiable)?;

    let mut range_headers = headers.get_all(RANGE).iter();
    let byte_range = match (range_headers.next(), range_headers.next()) {
        (None, _) => None,
        (Some(_), Some(_)) => return Err(ServerError::RangeNotSatisfiable),
        (Some(val), None) => Some(parse_single_byte_range(
            val.to_str().map_err(|_| ServerError::RangeNotSatisfiable)?,
            total_len,
        )?),
    };

    let mut file = tokio::fs::File::from_std(std_file);
    let (status, body_len, content_range) = if let Some((start, end, len)) = byte_range {
        file.seek(SeekFrom::Start(start)).await.map_err(|source| ServerError::Io { stage: "cas_get_seek", source })?;
        (StatusCode::PARTIAL_CONTENT, len, Some(format!("bytes {start}-{end}/{total_len}")))
    } else {
        (StatusCode::OK, total_len, None)
    };

    let mut builder = immutable_response(status, hash, body_len)?
        .header(CONTENT_TYPE, HeaderValue::from_static(OCTET_STREAM_MIME))
        .header(ACCEPT_RANGES, HeaderValue::from_static(ACCEPT_RANGES_BYTES));
    if let Some(range_hdr) = content_range {
        builder = builder.header(CONTENT_RANGE, header_value(&range_hdr, "cas_get_content_range")?);
    }
    build_response(builder, stream_file_range(file, body_len))
}

/// Serves a derived immutable static book cover image for the given CAS content hash.
///
/// # Errors
///
/// Returns [`ServerError::Unauthorized`], [`ServerError::BadRequest`], or [`ServerError::NotFound`].
pub async fn handle_cas_cover_get(
    State(state): State<ServerAppState>,
    headers: HeaderMap,
    Path(hash_hex): Path<String>,
) -> Result<Response, ServerError> {
    let hash = authorize_and_parse_hash(&headers, &state, &hash_hex)?;
    let cas_store = Arc::clone(&state.cas_store);
    let cover = tokio::task::spawn_blocking(move || cas_store.read_derived_cover(hash))
        .await.map_err(join_err("cas_cover_read_join"))??;
    let Some((bytes, mime)) = cover else {
        return Err(ServerError::NotFound { resource: "cas_cover" });
    };
    let builder = immutable_response(StatusCode::OK, hash, bytes.len())?
        .header(CONTENT_TYPE, header_value(mime, "cas_cover_content_type")?);
    build_response(builder, Body::from(bytes))
}

struct ChannelChunkReader {
    rx: mpsc::Receiver<Result<Bytes, String>>,
    current: Option<(Bytes, usize)>,
}

impl Read for ChannelChunkReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() { return Ok(0); }
        loop {
            if let Some((chunk, offset)) = self.current.take() {
                let remaining = chunk.len().saturating_sub(offset);
                if remaining == 0 { continue; }
                let to_copy = remaining.min(buf.len());
                let end = offset.checked_add(to_copy).ok_or_else(|| invalid_data("CAS chunk offset overflow"))?;
                let (Some(src), Some(dst)) = (chunk.get(offset..end), buf.get_mut(..to_copy)) else {
                    return Err(invalid_data("CAS chunk slice bounds invalid"));
                };
                dst.copy_from_slice(src);
                if end < chunk.len() { self.current = Some((chunk, end)); }
                return Ok(to_copy);
            }
            match self.rx.blocking_recv() {
                Some(Ok(chunk)) if chunk.is_empty() => continue,
                Some(Ok(chunk)) => self.current = Some((chunk, 0)),
                Some(Err(msg)) => return Err(invalid_data(msg)),
                None => return Ok(0),
            }
        }
    }
}

fn authorize_and_parse_hash(headers: &HeaderMap, state: &ServerAppState, hash_hex: &str) -> Result<ContentHash, ServerError> {
    let claims = extract_bearer_claims(headers, &state.config)?;
    if claims.server_id != state.server_id {
        return Err(ServerError::Unauthorized { detail: "server_id mismatch in token" });
    }
    ContentHash::parse_hex(hash_hex).map_err(|err| ServerError::BadRequest { detail: format!("invalid CAS content hash: {err}") })
}

fn parse_ascii_u64(raw: &str) -> Result<u64, ServerError> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ServerError::RangeNotSatisfiable);
    }
    raw.parse::<u64>().map_err(|_| ServerError::RangeNotSatisfiable)
}

fn parse_single_byte_range(raw: &str, total_len: u64) -> Result<(u64, u64, u64), ServerError> {
    let last_byte = total_len.checked_sub(1).ok_or(ServerError::RangeNotSatisfiable)?;
    let spec = raw.trim().strip_prefix("bytes=").ok_or(ServerError::RangeNotSatisfiable)?.trim();
    if spec.contains(',') { return Err(ServerError::RangeNotSatisfiable); }
    let (start_str, end_str) = spec.split_once('-').ok_or(ServerError::RangeNotSatisfiable)?;
    let (start, end) = match (start_str, end_str) {
        ("", "") => return Err(ServerError::RangeNotSatisfiable),
        ("", suffix_str) => match parse_ascii_u64(suffix_str)? {
            0 => return Err(ServerError::RangeNotSatisfiable),
            suffix => (total_len.saturating_sub(suffix), last_byte),
        },
        (start_part, "") => match parse_ascii_u64(start_part)? {
            start if start >= total_len => return Err(ServerError::RangeNotSatisfiable),
            start => (start, last_byte),
        },
        (start_part, end_part) => {
            let (start, raw_end) = (parse_ascii_u64(start_part)?, parse_ascii_u64(end_part)?);
            if start >= total_len || start > raw_end { return Err(ServerError::RangeNotSatisfiable); }
            (start, raw_end.min(last_byte))
        }
    };
    let len = end.checked_sub(start).and_then(|d| d.checked_add(1)).ok_or(ServerError::RangeNotSatisfiable)?;
    Ok((start, end, len))
}

fn stream_file_range(file: tokio::fs::File, length: u64) -> Body {
    let chunk_stream = stream::unfold((file, length), |(mut file, remaining)| async move {
        if remaining == 0 { return None; }
        let chunk_cap = usize::try_from(remaining).map_or(CAS_STREAM_CHUNK_LEN, |r| r.min(CAS_STREAM_CHUNK_LEN));
        let mut buf = vec![0u8; chunk_cap];
        match file.read(&mut buf).await {
            Ok(0) => Some((Err(io::Error::new(ErrorKind::UnexpectedEof, "CAS container truncated")), (file, 0))),
            Ok(n) => match u64::try_from(n) {
                Ok(n_u64) => match remaining.checked_sub(n_u64) {
                    Some(next_rem) => { buf.truncate(n); Some((Ok(Bytes::from(buf)), (file, next_rem))) }
                    None => Some((Err(invalid_data("CAS stream budget overflow")), (file, 0))),
                },
                Err(_) => Some((Err(invalid_data("CAS stream chunk size overflow")), (file, 0))),
            },
            Err(err) => Some((Err(err), (file, 0))),
        }
    });
    Body::from_stream(chunk_stream)
}

async fn cleanup_staged_file(path: &FsPath) {
    match tokio::fs::remove_file(path).await {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => tracing::warn!(path = %path.display(), error = %err, "failed to remove rejected CAS staging file"),
    }
}

fn immutable_response(status: StatusCode, hash: ContentHash, len: impl ToString) -> Result<ResponseBuilder, ServerError> {
    Ok(Response::builder()
        .status(status)
        .header(CONTENT_LENGTH, header_value(&len.to_string(), "cas_content_length")?)
        .header(ETAG, header_value(&format!("\"{}\"", hash.to_hex()), "cas_etag")?)
        .header(CACHE_CONTROL, HeaderValue::from_static(CACHE_CONTROL_IMMUTABLE)))
}

fn header_value(raw: &str, stage: &'static str) -> Result<HeaderValue, ServerError> {
    HeaderValue::from_str(raw).map_err(|err| ServerError::Io { stage, source: io::Error::other(err.to_string()) })
}

fn build_response(builder: ResponseBuilder, body: Body) -> Result<Response, ServerError> {
    builder.body(body).map_err(|err| ServerError::Io { stage: "build_cas_response", source: io::Error::other(err.to_string()) })
}

fn join_err(stage: &'static str) -> impl FnOnce(tokio::task::JoinError) -> ServerError {
    move |err| ServerError::Io { stage, source: io::Error::other(format!("blocking task failed: {err}")) }
}

fn invalid_data(msg: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, msg.into())
}
