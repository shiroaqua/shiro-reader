//! HTTP Content Plane client and dual-track CAS backfill skeleton (`§1.2.3`, `Rule G-4(1)-(2)`, `Rule D-8(4)`).
//!
//! All HTTP route templates and custom response header names are imported strictly from
//! `L2: shiro_protocol` (zero hardcoded route or header literals). Concurrent CAS uploads,
//! strong-gated live book downloads, and idle historical backfill transfers are bounded by
//! an explicit `Arc<tokio::sync::Semaphore>` derived from injected `ContentPlaneLimits` (`Tier P-1`).

use std::{collections::BTreeMap, fs::File, io::{ErrorKind, Read}, num::NonZeroUsize, sync::Arc};

use bytes::{Buf, Bytes, BytesMut};
use dashmap::DashMap;
use reqwest::{
    StatusCode,
    header::{CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, HeaderMap, RANGE},
};
use serde::de::DeserializeOwned;
use shiro_book_container::{BOOK_CONTAINER_HEADER_LEN, CommittedCasToken, ContainerIoError};
use shiro_domain::{BookType, ContentHash, FileSize};
use shiro_error_catalog::ErrorCode;
use shiro_protocol::{
    AuthTokenPairDto, CasHeadMetadata, CasUploadResponseDto, HEADER_SHIRO_BOOK_TYPE,
    HEADER_SHIRO_PAYLOAD_SIZE, HistoricalCasManifestEntry, HttpErrorResponseDto, LoginRequestDto,
    LogoutRequestDto, NonZeroDuration, ROUTE_AUTH_LOGIN, ROUTE_AUTH_LOGOUT, ROUTE_AUTH_REFRESH,
    ROUTE_CAS_BLOB, ROUTE_CAS_COVER, ROUTE_SYSTEM_INFO, RefreshTokenRequestDto, SystemInfoDto,
};
use shiro_sync_kernel::CasLookup;
use tokio::{sync::{Semaphore, mpsc}, task::{JoinHandle, JoinSet}};

use crate::{ClientEngineError, cas::LocalCasStore};

const CONTAINER_HEADER_LEN_BYTES: u64 = BOOK_CONTAINER_HEADER_LEN as u64;
const STREAM_CHANNEL_CAPACITY: usize = 8;
const MAX_RANGE_RESUME_ATTEMPTS: usize = 4;
const MAX_DERIVED_COVER_BYTES: usize = 8 * 1024 * 1024;

/// Bounded concurrency and HTTP timeout limits for Content Plane CAS transfers (`Tier P-1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentPlaneLimits {
    /// Maximum number of concurrent CAS transfer operations permitted by the semaphore.
    pub max_concurrent_transfers: NonZeroUsize,
    /// Per-request HTTP timeout enforced on the underlying `reqwest::Client`.
    pub request_timeout: NonZeroDuration,
}

/// Outcome of a `Rule D-8(4)` `HEAD` probe against `ROUTE_CAS_BLOB`.
///
/// Zero-byte instant deduplication unlocking `BlockedOnAsset` is only permitted on
/// `InstantHit`, where `(Content-Length, HEADER_SHIRO_BOOK_TYPE, HEADER_SHIRO_PAYLOAD_SIZE)`
/// passes `CasHeadMetadata::matches_expected`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CasHeadProbeOutcome {
    /// Server returned `200 OK` and all three headers matched expected container metadata.
    InstantHit(CasHeadMetadata),
    /// Server returned `404 Not Found`; caller must proceed to streaming `PUT` upload.
    NotFound,
    /// Server returned `200 OK`, but the parsed header triple disagreed with local metadata.
    MetadataMismatch(CasHeadMetadata),
}

/// Closed ADT classifying `PUT` outcomes against `ROUTE_CAS_BLOB` (`§1.2.3`).
///
/// Permanent rejections (`PolicyRejected403` and `CorruptBook422`) are handled by `SyncEngine`
/// via `HardPrecondition`-only Causal Subgraph Eviction into `conflict_inbox` and
/// `BookEvictionNotice` dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CasUploadOutcome {
    /// Server accepted or idempotently matched the container (`201 Created` / `200 OK`).
    Accepted(CasUploadResponseDto),
    /// Server permanently rejected the container on policy grounds (`403 Forbidden`, e.g., ZIP bomb).
    PolicyRejected403,
    /// Server permanently rejected the container as structurally corrupt (`422 Unprocessable Entity`).
    CorruptBook422,
}

/// Asset coordinates required to verify and durably persist a live book container before DB commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveBookAssetRequirement {
    pub file_hash: ContentHash,
    pub book_type: BookType,
    pub file_size: FileSize,
}

/// HTTP Identity Auth and Content Plane client with bounded CAS transfer concurrency.
#[derive(Debug, Clone)]
pub struct ContentPlaneClient {
    http: reqwest::Client,
    base_url: String,
    cas_store: Arc<LocalCasStore>,
    limits: ContentPlaneLimits,
    transfer_permits: Arc<Semaphore>,
    committed_tokens: Arc<DashMap<ContentHash, CommittedCasToken>>,
}

impl ContentPlaneClient {
    /// Constructs a Content Plane client with injected `Tier P-1` timeout and concurrency bounds.
    pub fn new(
        base_url: String,
        cas_store: Arc<LocalCasStore>,
        limits: ContentPlaneLimits,
    ) -> Result<Self, ClientEngineError> {
        let base_url = base_url.trim().trim_end_matches('/').to_owned();
        if base_url.is_empty() {
            return Err(ClientEngineError::Transport {
                detail: "content plane base_url must not be empty".to_owned(),
            });
        }
        let http = reqwest::Client::builder()
            .timeout(limits.request_timeout.get())
            .build()
            .map_err(|err| transport_err("build_http_client", err))?;
        let transfer_permits = Arc::new(Semaphore::new(limits.max_concurrent_transfers.get()));
        Ok(Self {
            http,
            base_url,
            cas_store,
            limits,
            transfer_permits,
            committed_tokens: Arc::new(DashMap::new()),
        })
    }

    /// Returns the configured remote server base URL.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Returns the configured Content Plane concurrency and timeout limits.
    pub const fn limits(&self) -> ContentPlaneLimits {
        self.limits
    }

    /// Queries unauthenticated server discovery metadata via `GET` `ROUTE_SYSTEM_INFO`.
    pub async fn fetch_system_info(&self) -> Result<SystemInfoDto, ClientEngineError> {
        let resp = self
            .http
            .get(self.route_url(ROUTE_SYSTEM_INFO))
            .send()
            .await
            .map_err(|err| transport_err("fetch_system_info", err))?;
        decode_json_success("fetch_system_info_response", resp).await
    }

    /// Authenticates user credentials via `POST` `ROUTE_AUTH_LOGIN` and returns the token pair.
    pub async fn login(
        &self,
        req: &LoginRequestDto,
    ) -> Result<AuthTokenPairDto, ClientEngineError> {
        let resp = self
            .http
            .post(self.route_url(ROUTE_AUTH_LOGIN))
            .json(req)
            .send()
            .await
            .map_err(|err| transport_err("login", err))?;
        decode_json_success("login_response", resp).await
    }

    /// Rotates an active auth session via `POST` `ROUTE_AUTH_REFRESH`.
    pub async fn refresh_token(
        &self,
        req: &RefreshTokenRequestDto,
    ) -> Result<AuthTokenPairDto, ClientEngineError> {
        let resp = self
            .http
            .post(self.route_url(ROUTE_AUTH_REFRESH))
            .json(req)
            .send()
            .await
            .map_err(|err| transport_err("refresh_token", err))?;
        decode_json_success("refresh_token_response", resp).await
    }

    /// Revokes the active auth session via `POST` `ROUTE_AUTH_LOGOUT`.
    pub async fn logout(
        &self,
        bearer_token: &str,
        req: &LogoutRequestDto,
    ) -> Result<(), ClientEngineError> {
        let resp = self
            .http
            .post(self.route_url(ROUTE_AUTH_LOGOUT))
            .bearer_auth(bearer_token)
            .json(req)
            .send()
            .await
            .map_err(|err| transport_err("logout", err))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(parse_http_error(resp).await)
        }
    }

    /// `Rule D-8(4)`: Probes `HEAD` `ROUTE_CAS_BLOB` and enforces triple-header verification via
    /// `CasHeadMetadata::matches_expected(expected_type, expected_size)` before instant dedup.
    pub async fn probe_cas_head(
        &self,
        bearer_token: &str,
        hash: ContentHash,
        expected_type: BookType,
        expected_size: FileSize,
    ) -> Result<CasHeadProbeOutcome, ClientEngineError> {
        let resp = self
            .http
            .head(self.cas_blob_url(hash))
            .bearer_auth(bearer_token)
            .send()
            .await
            .map_err(|err| transport_err("probe_cas_head", err))?;

        match resp.status() {
            StatusCode::NOT_FOUND => Ok(CasHeadProbeOutcome::NotFound),
            StatusCode::OK => {
                let meta = parse_cas_head_metadata(resp.headers())?;
                let expected_total_len = expected_size
                    .as_u64()
                    .checked_add(CONTAINER_HEADER_LEN_BYTES);
                if meta.matches_expected(expected_type, expected_size)
                    && expected_total_len == Some(meta.content_length)
                {
                    Ok(CasHeadProbeOutcome::InstantHit(meta))
                } else {
                    Ok(CasHeadProbeOutcome::MetadataMismatch(meta))
                }
            }
            _ => Err(parse_http_error(resp).await),
        }
    }

    /// Streams a local `.book` container to `PUT` `ROUTE_CAS_BLOB` under a bounded transfer permit,
    /// classifying `200`/`201`, `403`, and `422` into `CasUploadOutcome`.
    pub async fn upload_cas_blob(
        &self,
        bearer_token: &str,
        hash: ContentHash,
    ) -> Result<CasUploadOutcome, ClientEngineError> {
        let _permit = self
            .transfer_permits
            .acquire()
            .await
            .map_err(|_| ClientEngineError::ActorChannelClosed {
                actor: "content_plane_semaphore",
            })?;

        let path = self.cas_store.container_path(hash);
        let file = tokio::fs::File::open(&path)
            .await
            .map_err(|source| ClientEngineError::Io {
                stage: "open_cas_blob_for_put",
                source,
            })?;
        let total_len = file
            .metadata()
            .await
            .map_err(|source| ClientEngineError::Io {
                stage: "stat_cas_blob_for_put",
                source,
            })?
            .len();

        let resp = self
            .http
            .put(self.cas_blob_url(hash))
            .bearer_auth(bearer_token)
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(CONTENT_LENGTH, total_len)
            .body(reqwest::Body::from(file))
            .send()
            .await
            .map_err(|err| transport_err("upload_cas_blob", err))?;

        match resp.status() {
            StatusCode::CREATED | StatusCode::OK => {
                let dto = resp
                    .json::<CasUploadResponseDto>()
                    .await
                    .map_err(|err| transport_err("upload_cas_blob_response", err))?;
                Ok(CasUploadOutcome::Accepted(dto))
            }
            StatusCode::FORBIDDEN => {
                parse_cas_rejection(
                    resp,
                    ErrorCode::CasPolicyRejected,
                    CasUploadOutcome::PolicyRejected403,
                )
                .await
            }
            StatusCode::UNPROCESSABLE_ENTITY => {
                parse_cas_rejection(
                    resp,
                    ErrorCode::CasCorruptBook,
                    CasUploadOutcome::CorruptBook422,
                )
                .await
            }
            _ => Err(parse_http_error(resp).await),
        }
    }

    fn route_url(&self, route: &str) -> String {
        format!("{}{route}", self.base_url)
    }

    fn cas_blob_url(&self, hash: ContentHash) -> String {
        let path = ROUTE_CAS_BLOB.replace("{hash}", &hash.to_hex());
        format!("{}{path}", self.base_url)
    }

    async fn try_local_committed_token(&self, req: LiveBookAssetRequirement) -> Result<Option<CommittedCasToken>, ClientEngineError> {
        let (cas_store, tokens) = (Arc::clone(&self.cas_store), Arc::clone(&self.committed_tokens));
        tokio::task::spawn_blocking(move || {
            if cas_store.registry().lookup(req.file_hash).is_some_and(|(bt, sz)| bt != req.book_type || sz != req.file_size) {
                return Err(transport_detail("local CAS registry metadata mismatch"));
            }
            if let Some(tok) = tokens
                .get(&req.file_hash)
                .map(|e| *e.value())
                .or_else(|| cas_store.cached_committed_token(req.file_hash))
                .filter(|t| t.book_type() == req.book_type && t.payload_size() == req.file_size)
            {
                let header = match cas_store.open_payload_reader_lazy(req.file_hash) {
                    Ok((header, _)) => header,
                    Err(ClientEngineError::Container(ContainerIoError::Io { source, .. }))
                        if source.kind() == ErrorKind::NotFound => return Ok(None),
                    Err(err) => return Err(err),
                };
                if header.book_type() != req.book_type || header.payload_size() != req.file_size {
                    return Err(transport_detail("local CAS header metadata mismatch"));
                }
                tokens.insert(req.file_hash, tok);
                return Ok(Some(tok));
            }
            if cas_store
                .verify_existing_container_in_place(req.file_hash, req.book_type, req.file_size)?
                .is_none()
            {
                return Ok(None);
            }
            let mut file = File::open(cas_store.container_path(req.file_hash))
                .map_err(|source| ClientEngineError::Io { stage: "open_existing_cas", source })?;
            let token = cas_store.ingest_container_stream_fsync(req.file_hash, &mut file)?;
            tokens.insert(req.file_hash, token);
            Ok(Some(token))
        })
        .await
        .map_err(|err| transport_detail(format!("local CAS check join failed: {err}")))?
    }

    async fn verify_local_in_place(&self, req: LiveBookAssetRequirement) -> Result<bool, ClientEngineError> {
        let cas_store = Arc::clone(&self.cas_store);
        tokio::task::spawn_blocking(move || {
            if cas_store.registry().lookup(req.file_hash).is_some_and(|(bt, sz)| bt != req.book_type || sz != req.file_size) {
                return Err(transport_detail("local CAS registry metadata mismatch"));
            }
            Ok(cas_store
                .verify_existing_container_in_place(req.file_hash, req.book_type, req.file_size)?
                .is_some())
        })
        .await
        .map_err(|err| transport_detail(format!("local CAS in-place verify join failed: {err}")))?
    }

    /// Zero-copy internal strong-gate check for `SyncEngineActor`: verifies already-present `.book`
    /// files in place (header + BLAKE3 + `fsync`, zero staging temp copy) and downloads only missing ones.
    pub(crate) async fn ensure_live_books_present_in_place(
        &self,
        bearer_token: &str,
        requirements: &[LiveBookAssetRequirement],
    ) -> Result<(), ClientEngineError> {
        let mut unique = BTreeMap::<ContentHash, LiveBookAssetRequirement>::new();
        for &req in requirements {
            if unique.insert(req.file_hash, req).is_some_and(|prev| prev != req) {
                return Err(transport_detail("conflicting live book requirements for same hash"));
            }
        }
        let mut missing = Vec::new();
        for req in unique.into_values() {
            if !self.verify_local_in_place(req).await? {
                missing.push(req);
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        let mut join_set = JoinSet::new();
        for req in missing {
            let (client, token) = (self.clone(), bearer_token.to_owned());
            join_set.spawn(async move { client.download_cas_blob_fsync(&token, req).await });
        }
        while let Some(joined) = join_set.join_next().await {
            let _token = joined
                .map_err(|err| transport_detail(format!("live CAS download join failed: {err}")))??;
        }
        Ok(())
    }

    /// Zero-copy internal historical CAS backfill check for `SyncEngineActor`.
    pub(crate) async fn backfill_historical_cas_entry_in_place(
        &self,
        bearer_token: &str,
        entry: &HistoricalCasManifestEntry,
    ) -> Result<(), ClientEngineError> {
        let req = LiveBookAssetRequirement {
            file_hash: entry.file_hash,
            book_type: entry.book_type,
            file_size: entry.file_size,
        };
        if self.verify_local_in_place(req).await? {
            return Ok(());
        }
        let _token = self.download_cas_blob_fsync(bearer_token, req).await?;
        Ok(())
    }

    async fn stream_cas_blob_attempts(
        &self, bearer_token: &str, req: LiveBookAssetRequirement, expected_total_len: u64, ingest: &mut Option<ActiveIngest>,
    ) -> Result<(), ClientEngineError> {
        let url = self.cas_blob_url(req.file_hash);
        let (mut received, mut resume_attempts) = (0u64, 0usize);
        while received < expected_total_len {
            let attempt_start = received;
            let req_b = self.http.get(&url).bearer_auth(bearer_token);
            let req_b = if received > 0 { req_b.header(RANGE, format!("bytes={received}-")) } else { req_b };
            let mut resp = req_b.send().await.map_err(|err| transport_err("download_cas_blob", err))?;
            let expected_status = if received == 0 { StatusCode::OK } else { StatusCode::PARTIAL_CONTENT };
            if resp.status() != expected_status {
                return Err(if resp.status().is_success() {
                    transport_detail(format!("unexpected HTTP {} at offset {received}", resp.status()))
                } else { parse_http_error(resp).await });
            }
            validate_download_headers(resp.headers(), req, expected_total_len, received)?;
            let active = ingest.get_or_insert_with(|| ActiveIngest::start(Arc::clone(&self.cas_store), req));
            let mut stream_err = None;
            loop {
                match resp.chunk().await {
                    Ok(Some(chunk)) if chunk.is_empty() => continue,
                    Ok(Some(chunk)) => {
                        let len = u64::try_from(chunk.len()).map_err(|_| transport_detail("chunk size overflow"))?;
                        let next = received.checked_add(len).ok_or_else(|| transport_detail("download size overflow"))?;
                        if next > expected_total_len { return Err(transport_detail("CAS download exceeded expected length")); }
                        received = next;
                        active.send(chunk).await?;
                    }
                    Ok(None) => break,
                    Err(err) => { stream_err = Some(err); break; }
                }
            }
            if received == expected_total_len {
                return stream_err.map_or(Ok(()), |err| Err(transport_err("download_cas_blob_stream", err)));
            }
            if received > attempt_start && resume_attempts < MAX_RANGE_RESUME_ATTEMPTS {
                resume_attempts = resume_attempts.saturating_add(1);
                continue;
            }
            return Err(stream_err.map_or_else(
                || transport_detail(format!("truncated CAS download: {received}/{expected_total_len}")),
                |err| transport_err("download_cas_blob_stream", err),
            ));
        }
        Ok(())
    }

    /// Downloads a `.book` container via `GET` `ROUTE_CAS_BLOB` (with HTTP `Range` support),
    /// completes the 4-step `fsync` promotion chain, registers in `LocalCasRegistry`, and
    /// returns the unforgeable `CommittedCasToken`.
    pub async fn download_cas_blob_fsync(
        &self,
        bearer_token: &str,
        req: LiveBookAssetRequirement,
    ) -> Result<CommittedCasToken, ClientEngineError> {
        if let Some(token) = self.try_local_committed_token(req).await? { return Ok(token); }
        let _permit = self.transfer_permits.acquire().await
            .map_err(|_| ClientEngineError::ActorChannelClosed { actor: "content_plane_semaphore" })?;
        if let Some(token) = self.try_local_committed_token(req).await? { return Ok(token); }
        let expected_total_len = req.file_size.as_u64().checked_add(CONTAINER_HEADER_LEN_BYTES)
            .ok_or_else(|| transport_detail("expected container total size overflow"))?;
        let mut ingest = None;
        if let Err(err) = self.stream_cas_blob_attempts(bearer_token, req, expected_total_len, &mut ingest).await {
            return Err(match ingest { Some(active) => active.abort_with(err).await, None => err });
        }
        let Some(active) = ingest else { return Err(transport_detail("CAS download missing ingest stream")); };
        let token = active.finish().await?;
        if token.content_hash() != req.file_hash || token.book_type() != req.book_type || token.payload_size() != req.file_size {
            return Err(transport_detail("committed CAS token metadata mismatch"));
        }
        self.committed_tokens.insert(req.file_hash, token);
        Ok(token)
    }

    /// Fetches a derived static cover image via `GET` `ROUTE_CAS_COVER`, returning `Ok(None)` on `404`.
    pub async fn fetch_derived_cover(
        &self,
        bearer_token: &str,
        hash: ContentHash,
    ) -> Result<Option<bytes::Bytes>, ClientEngineError> {
        let url = format!("{}{}", self.base_url, ROUTE_CAS_COVER.replace("{hash}", &hash.to_hex()));
        let mut resp = self.http.get(&url).bearer_auth(bearer_token)
            .send().await.map_err(|err| transport_err("fetch_derived_cover", err))?;
        match resp.status() {
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::OK => {
                if let Some(raw_len) = optional_header_str(resp.headers(), CONTENT_LENGTH.as_str())?
                    && !usize::try_from(parse_u64_header(CONTENT_LENGTH.as_str(), raw_len)?).is_ok_and(|n| n <= MAX_DERIVED_COVER_BYTES)
                {
                    return Err(transport_detail("derived cover Content-Length exceeds bound"));
                }
                let mut buf = BytesMut::new();
                while let Some(chunk) = resp.chunk().await.map_err(|err| transport_err("fetch_derived_cover_body", err))? {
                    if buf.len().checked_add(chunk.len()).is_none_or(|n| n > MAX_DERIVED_COVER_BYTES) {
                        return Err(transport_detail("derived cover body exceeds bound"));
                    }
                    buf.extend_from_slice(&chunk);
                }
                let bytes = buf.freeze();
                let (cas_store, for_disk) = (Arc::clone(&self.cas_store), bytes.clone());
                tokio::task::spawn_blocking(move || cas_store.write_cover_cache_atomic(hash, &for_disk))
                    .await.map_err(|err| transport_detail(format!("cover cache write join failed: {err}")))??;
                Ok(Some(bytes))
            }
            _ => Err(parse_http_error(resp).await),
        }
    }

    /// `Rule G-4(1)`: Strong-gate download of all missing live books BEFORE opening `ClientWriteDb` tx.
    ///
    /// Executes bounded concurrent downloads under `transfer_permits`, completing 4-step `fsync`
    /// and `LocalCasRegistry` registration for every missing container before returning their
    /// `CommittedCasToken` proofs.
    pub async fn ensure_live_books_present_before_tx(
        &self,
        bearer_token: &str,
        requirements: &[LiveBookAssetRequirement],
    ) -> Result<Vec<CommittedCasToken>, ClientEngineError> {
        let mut unique = BTreeMap::<ContentHash, LiveBookAssetRequirement>::new();
        for &req in requirements {
            if unique.insert(req.file_hash, req).is_some_and(|prev| prev != req) {
                return Err(transport_detail("conflicting live book requirements for same hash"));
            }
        }
        let (mut tokens, mut missing) = (Vec::with_capacity(unique.len()), Vec::new());
        for req in unique.into_values() {
            match self.try_local_committed_token(req).await? { Some(t) => tokens.push(t), None => missing.push(req) }
        }
        if missing.is_empty() { return Ok(tokens); }
        let bearer: Arc<str> = Arc::from(bearer_token);
        let mut join_set = JoinSet::new();
        for req in missing {
            let (client, token) = (self.clone(), Arc::clone(&bearer));
            join_set.spawn(async move { client.download_cas_blob_fsync(&token, req).await });
        }
        while let Some(joined) = join_set.join_next().await {
            let err = match joined {
                Ok(Ok(token)) => { tokens.push(token); continue; }
                Ok(Err(err)) => err,
                Err(err) => transport_detail(format!("live book download task failed: {err}")),
            };
            join_set.abort_all();
            while join_set.join_next().await.is_some() {}
            return Err(err);
        }
        Ok(tokens)
    }

    /// `Rule G-4(2)`: Low-priority idle background backfill for tombstoned historical books (`FullDuplexSync`).
    ///
    /// Never blocks `SnapshotEnd` first-screen landing; downloads and durably commits a single
    /// `pending_historical_cas` manifest entry under `transfer_permits`.
    pub async fn backfill_historical_cas_entry(
        &self,
        bearer_token: &str,
        entry: &HistoricalCasManifestEntry,
    ) -> Result<CommittedCasToken, ClientEngineError> {
        self.download_cas_blob_fsync(bearer_token, LiveBookAssetRequirement {
            file_hash: entry.file_hash, book_type: entry.book_type, file_size: entry.file_size,
        }).await
    }
}

struct ChannelChunkReader {
    rx: mpsc::Receiver<Result<Bytes, String>>,
    current: Bytes,
    req: LiveBookAssetRequirement,
    hdr: [u8; BOOK_CONTAINER_HEADER_LEN],
    hdr_len: usize,
}

impl Read for ChannelChunkReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() { return Ok(0); }
        while self.current.is_empty() {
            match self.rx.blocking_recv() {
                Some(Ok(chunk)) => self.current = chunk,
                Some(Err(msg)) => return Err(std::io::Error::other(msg)),
                None => return Ok(0),
            }
        }
        let n = buf.len().min(self.current.len());
        let (Some(dst), Some(src)) = (buf.get_mut(..n), self.current.get(..n)) else {
            return Err(std::io::Error::other("stream chunk buffer bounds error"));
        };
        if self.hdr_len < BOOK_CONTAINER_HEADER_LEN {
            let take = BOOK_CONTAINER_HEADER_LEN.saturating_sub(self.hdr_len).min(n);
            let end = self.hdr_len.saturating_add(take);
            if let (Some(h_dst), Some(h_src)) = (self.hdr.get_mut(self.hdr_len..end), src.get(..take)) { h_dst.copy_from_slice(h_src); }
            self.hdr_len = end;
            if self.hdr_len == BOOK_CONTAINER_HEADER_LEN
                && (self.hdr.get(1) != Some(&self.req.book_type.to_container_byte())
                    || self.hdr.get(34..42) != Some(self.req.file_size.as_u64().to_be_bytes().as_slice()))
            {
                return Err(std::io::Error::new(ErrorKind::InvalidData, "CAS container header metadata mismatch"));
            }
        }
        dst.copy_from_slice(src);
        self.current.advance(n);
        Ok(n)
    }
}

struct ActiveIngest {
    tx: mpsc::Sender<Result<Bytes, String>>,
    handle: JoinHandle<Result<CommittedCasToken, ClientEngineError>>,
}

impl ActiveIngest {
    fn start(cas_store: Arc<LocalCasStore>, req: LiveBookAssetRequirement) -> Self {
        let (tx, rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
        let handle = tokio::task::spawn_blocking(move || {
            let mut reader = ChannelChunkReader { rx, current: Bytes::new(), req, hdr: [0u8; BOOK_CONTAINER_HEADER_LEN], hdr_len: 0 };
            cas_store.ingest_container_stream_fsync(req.file_hash, &mut reader)
        });
        Self { tx, handle }
    }
    async fn send(&self, chunk: Bytes) -> Result<(), ClientEngineError> {
        self.tx.send(Ok(chunk)).await.map_err(|_| transport_detail("CAS ingest channel closed"))
    }
    async fn abort_with(self, err: ClientEngineError) -> ClientEngineError {
        let send_failed = self.tx.send(Err(err.to_string())).await.is_err();
        drop(self.tx);
        match self.handle.await { Ok(Err(ingest_err)) if send_failed => ingest_err, _ => err }
    }
    async fn finish(self) -> Result<CommittedCasToken, ClientEngineError> {
        drop(self.tx);
        self.handle.await.map_err(|err| transport_detail(format!("CAS ingest join failed: {err}")))?
    }
}

fn transport_detail(detail: impl Into<String>) -> ClientEngineError { ClientEngineError::Transport { detail: detail.into() } }
fn transport_err(stage: &'static str, err: reqwest::Error) -> ClientEngineError { transport_detail(format!("{stage}: {err}")) }

async fn decode_json_success<T: DeserializeOwned>(
    stage: &'static str,
    resp: reqwest::Response,
) -> Result<T, ClientEngineError> {
    if !resp.status().is_success() {
        return Err(parse_http_error(resp).await);
    }
    resp.json::<T>()
        .await
        .map_err(|err| transport_err(stage, err))
}

async fn parse_http_error(resp: reqwest::Response) -> ClientEngineError {
    let status = resp.status();
    match resp.json::<HttpErrorResponseDto>().await {
        Ok(dto) => ClientEngineError::RemoteProtocol { code: dto.code },
        Err(err) => ClientEngineError::Transport {
            detail: format!("HTTP {status} (unparseable error body: {err})"),
        },
    }
}

async fn parse_cas_rejection(
    resp: reqwest::Response,
    expected_code: ErrorCode,
    outcome: CasUploadOutcome,
) -> Result<CasUploadOutcome, ClientEngineError> {
    let status = resp.status();
    match resp.json::<HttpErrorResponseDto>().await {
        Ok(dto) if dto.code == expected_code => Ok(outcome),
        Ok(dto) => Err(ClientEngineError::RemoteProtocol { code: dto.code }),
        Err(err) => Err(ClientEngineError::Transport {
            detail: format!("HTTP {status} (expected {expected_code:?} error payload: {err})"),
        }),
    }
}

fn require_header_str<'a>(
    headers: &'a HeaderMap,
    name: &str,
) -> Result<&'a str, ClientEngineError> {
    let mut values = headers.get_all(name).iter();
    let value = values.next().ok_or_else(|| ClientEngineError::Transport {
        detail: format!("missing required response header `{name}`"),
    })?;
    if values.next().is_some() {
        return Err(ClientEngineError::Transport {
            detail: format!("duplicate response header `{name}`"),
        });
    }
    let text = value.to_str().map_err(|err| ClientEngineError::Transport {
        detail: format!("invalid UTF-8 in response header `{name}`: {err}"),
    })?;
    Ok(text.trim())
}

fn optional_header_str<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, ClientEngineError> {
    if headers.contains_key(name) { require_header_str(headers, name).map(Some) } else { Ok(None) }
}
fn parse_u64_header(name: &str, raw: &str) -> Result<u64, ClientEngineError> {
    raw.parse::<u64>().map_err(|err| transport_detail(format!("invalid `{name}` header `{raw}`: {err}")))
}
fn parse_book_type_header(raw: &str) -> Result<BookType, ClientEngineError> {
    match raw { "EPUB" => Ok(BookType::Epub), "PDF" => Ok(BookType::Pdf), other => Err(transport_detail(format!("invalid `{HEADER_SHIRO_BOOK_TYPE}` `{other}`"))) }
}
fn parse_payload_size_header(raw: &str) -> Result<FileSize, ClientEngineError> {
    FileSize::try_new(parse_u64_header(HEADER_SHIRO_PAYLOAD_SIZE, raw)?).map_err(|err| transport_detail(format!("out-of-range `{HEADER_SHIRO_PAYLOAD_SIZE}` `{raw}`: {err}")))
}
fn parse_cas_head_metadata(headers: &HeaderMap) -> Result<CasHeadMetadata, ClientEngineError> {
    Ok(CasHeadMetadata {
        content_length: parse_u64_header(CONTENT_LENGTH.as_str(), require_header_str(headers, CONTENT_LENGTH.as_str())?)?,
        book_type: parse_book_type_header(require_header_str(headers, HEADER_SHIRO_BOOK_TYPE)?)?,
        payload_size: parse_payload_size_header(require_header_str(headers, HEADER_SHIRO_PAYLOAD_SIZE)?)?,
    })
}
fn validate_download_headers(headers: &HeaderMap, req: LiveBookAssetRequirement, expected_total: u64, offset: u64) -> Result<(), ClientEngineError> {
    if optional_header_str(headers, HEADER_SHIRO_BOOK_TYPE)?.map(parse_book_type_header).transpose()?.is_some_and(|bt| bt != req.book_type) {
        return Err(transport_detail("CAS response book_type header mismatch"));
    }
    if optional_header_str(headers, HEADER_SHIRO_PAYLOAD_SIZE)?.map(parse_payload_size_header).transpose()?.is_some_and(|sz| sz != req.file_size) {
        return Err(transport_detail("CAS response payload_size header mismatch"));
    }
    let expected_body = if offset == 0 { expected_total } else {
        parse_content_range(require_header_str(headers, CONTENT_RANGE.as_str())?, offset, expected_total)?
    };
    if optional_header_str(headers, CONTENT_LENGTH.as_str())?.map(|v| parse_u64_header(CONTENT_LENGTH.as_str(), v)).transpose()?.is_some_and(|n| n != expected_body) {
        return Err(transport_detail("CAS response Content-Length mismatch"));
    }
    Ok(())
}
fn parse_content_range(raw: &str, expected_start: u64, expected_total: u64) -> Result<u64, ClientEngineError> {
    let invalid = || transport_detail(format!("invalid `content-range` `{raw}`"));
    let (unit, rest) = raw.split_once(' ').ok_or_else(invalid)?;
    let (span, total_raw) = rest.trim().split_once('/').ok_or_else(invalid)?;
    let (start_raw, end_raw) = span.split_once('-').ok_or_else(invalid)?;
    let (start, end, total) = (parse_u64_header("range start", start_raw)?, parse_u64_header("range end", end_raw)?, parse_u64_header("range total", total_raw)?);
    if !unit.eq_ignore_ascii_case("bytes") || start != expected_start || total != expected_total || end < start || end >= total {
        return Err(transport_detail(format!("mismatched `content-range` `{raw}`")));
    }
    end.checked_sub(start).and_then(|d| d.checked_add(1)).ok_or_else(invalid)
}
