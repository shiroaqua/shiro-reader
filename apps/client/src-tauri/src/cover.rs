use std::path::Path;

use bytes::Bytes;
use shiro_domain::BookId;
use shiro_error_catalog::ErrorCode;
use tauri::http::Response;
use tokio::io::AsyncReadExt;
use tracing::warn;

use crate::runtime::ClientRuntime;

/// Maximum cover image payload returned via the `shiro-cover` URI scheme protocol.
pub const MAX_COVER_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverAssetPayload {
    pub bytes: Bytes,
    pub mime: String,
}

fn plain_text_response(status: u16, body: &'static [u8]) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("Cache-Control", "no-store")
        .body(body.to_vec())
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

pub(crate) fn detect_cover_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.starts_with(b"RIFF") && matches!(bytes.get(8..12), Some(b"WEBP")) {
        "image/webp"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if matches!(bytes.get(4..8), Some(b"ftyp"))
        && matches!(bytes.get(8..12), Some(b"avif" | b"avis"))
    {
        "image/avif"
    } else {
        "application/octet-stream"
    }
}

pub(crate) async fn read_cover_file_bounded(path: &Path) -> Result<Bytes, std::io::Error> {
    let file = tokio::fs::File::open(path).await?;
    let mut reader = file.take((MAX_COVER_BYTES as u64).saturating_add(1));
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).await?;
    Ok(Bytes::from(bytes))
}

pub async fn handle_cover_request(runtime: &ClientRuntime, path: &str) -> Response<Vec<u8>> {
    let Some(raw_book_id) = path
        .strip_prefix("/book/")
        .map(|segment| segment.trim_matches('/'))
        .filter(|segment| !segment.is_empty() && !segment.contains('/'))
    else {
        return plain_text_response(404, b"book not found");
    };

    if let Err(code) = runtime.ensure_ready() {
        warn!(
            book_id = raw_book_id,
            code = code.code(),
            "cover request rejected because runtime is not ready"
        );
        return plain_text_response(503, b"library unavailable");
    }

    let Ok(book_id) = uuid::Uuid::parse_str(raw_book_id).map(BookId::from_uuid) else {
        warn!(
            book_id = raw_book_id,
            code = ErrorCode::BookInvalidId.code(),
            "cover request had invalid book id"
        );
        return plain_text_response(404, b"cover unavailable");
    };

    let payload = match runtime.load_cover_bytes(book_id).await {
        Ok(payload) => payload,
        Err(ErrorCode::RuntimeNotReady) => return plain_text_response(503, b"library unavailable"),
        Err(code) => {
            warn!(
                book_id = raw_book_id,
                code = code.code(),
                "cover request failed"
            );
            return plain_text_response(404, b"cover unavailable");
        }
    };

    build_cover_response(raw_book_id, payload)
}

pub(crate) fn build_cover_response(book_id: &str, payload: CoverAssetPayload) -> Response<Vec<u8>> {
    if payload.bytes.len() > MAX_COVER_BYTES {
        warn!(book_id, "cover payload exceeded maximum response limit");
        return plain_text_response(413, b"cover too large");
    }

    Response::builder()
        .status(200)
        .header("Content-Type", payload.mime)
        .header("Cache-Control", "no-store")
        .body(Vec::from(payload.bytes))
        .unwrap_or_else(|_| plain_text_response(500, b"failed to build cover response"))
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;

    use super::*;

    #[test]
    fn cover_response_enforces_32_mib_limit_with_413_and_allows_exact_boundary() {
        let exact_payload = CoverAssetPayload {
            bytes: Bytes::from(vec![0xAB; MAX_COVER_BYTES]),
            mime: "image/png".to_owned(),
        };
        let exact_resp = build_cover_response("book-exact", exact_payload);
        assert_eq!(exact_resp.status(), 200);
        assert_eq!(exact_resp.body().len(), MAX_COVER_BYTES);
        assert_eq!(
            exact_resp.headers().get("content-type").unwrap(),
            "image/png"
        );
        assert_eq!(
            exact_resp.headers().get("cache-control").unwrap(),
            "no-store"
        );

        let oversized_payload = CoverAssetPayload {
            bytes: Bytes::from(vec![0xCD; MAX_COVER_BYTES + 1]),
            mime: "image/png".to_owned(),
        };
        let oversized_resp = build_cover_response("book-too-big", oversized_payload);
        assert_eq!(oversized_resp.status(), 413);
        assert_eq!(oversized_resp.body(), b"cover too large");
        assert_eq!(
            oversized_resp.headers().get("cache-control").unwrap(),
            "no-store"
        );
    }

    #[test]
    fn cover_response_invalid_mime_returns_500() {
        let bad_payload = CoverAssetPayload {
            bytes: Bytes::from_static(b"\x89PNG\r\n\x1a\n"),
            mime: "image/png\r\n".to_owned(),
        };
        let resp = build_cover_response("book-err", bad_payload);
        assert_eq!(resp.status(), 500);
        assert_eq!(resp.body(), b"failed to build cover response");
        assert_eq!(resp.headers().get("cache-control").unwrap(), "no-store");
    }

    #[tokio::test]
    async fn read_cover_file_bounded_reads_cover_and_detects_mime() {
        let tmp = tempfile::tempdir().unwrap();
        let cover_path = tmp.path().join("cover.bin");
        let png_bytes = b"\x89PNG\r\n\x1a\ncover-data";
        tokio::fs::write(&cover_path, png_bytes).await.unwrap();

        let bytes = read_cover_file_bounded(&cover_path).await.unwrap();
        assert_eq!(bytes.as_ref(), png_bytes);
        assert_eq!(detect_cover_mime(&bytes), "image/png");

        let missing_err = read_cover_file_bounded(&tmp.path().join("missing.bin"))
            .await
            .unwrap_err();
        assert_eq!(missing_err.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn detect_cover_mime_handles_webp_avif_and_short_buffers() {
        assert_eq!(detect_cover_mime(b"RIFF\x00\x00\x00\x00WEBP"), "image/webp");
        assert_eq!(
            detect_cover_mime(b"RIFF\x00\x00\x00\x00WEB"),
            "application/octet-stream"
        );
        assert_eq!(detect_cover_mime(b"\x00\x00\x00\x18ftypavif"), "image/avif");
        assert_eq!(detect_cover_mime(b"\x00\x00\x00\x18ftypavis"), "image/avif");
        assert_eq!(
            detect_cover_mime(b"\x00\x00\x00\x18ftyp"),
            "application/octet-stream"
        );
        assert_eq!(detect_cover_mime(b""), "application/octet-stream");
    }
}
