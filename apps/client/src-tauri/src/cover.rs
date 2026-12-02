use futures_util::TryStreamExt;
use shiro_core::application::library::ports::CoverByteStream;
use shiro_error_catalog::ErrorCode;
use tauri::http::Response;
use tracing::warn;

use crate::runtime::ClientRuntime;

/// Maximum cover image payload returned via the `shiro-cover` URI scheme protocol.
const MAX_COVER_BYTES: usize = 32 * 1024 * 1024;

fn plain_text_response(status: u16, body: &'static [u8]) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("Cache-Control", "no-store")
        .body(body.to_vec())
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

pub async fn handle_cover_request(runtime: &ClientRuntime, path: &str) -> Response<Vec<u8>> {
    let Some(book_id) = path
        .strip_prefix("/book/")
        .map(|segment| segment.trim_matches('/'))
        .filter(|segment| !segment.is_empty() && !segment.contains('/'))
    else {
        return plain_text_response(404, b"book not found");
    };

    let (stream, mime) = match runtime.get_cover_stream(book_id.to_owned()).await {
        Ok(result) => result,
        Err(ErrorCode::RuntimeNotReady) => return plain_text_response(503, b"library unavailable"),
        Err(code) => {
            warn!(book_id, code = code.code(), "cover request failed");
            return plain_text_response(404, b"cover unavailable");
        }
    };

    collect_cover_stream(book_id, stream, mime).await
}

async fn collect_cover_stream(
    book_id: &str,
    mut stream: CoverByteStream,
    mime: String,
) -> Response<Vec<u8>> {
    let mut bytes = Vec::new();
    loop {
        match stream.try_next().await {
            Ok(Some(chunk)) => {
                if bytes.len().saturating_add(chunk.len()) > MAX_COVER_BYTES {
                    warn!(book_id, "cover payload exceeded maximum response limit");
                    return plain_text_response(413, b"cover too large");
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(err) => {
                warn!(book_id, error = %err, "cover stream read failed");
                return plain_text_response(500, b"cover read failed");
            }
        }
    }

    Response::builder()
        .status(200)
        .header("Content-Type", mime)
        .header("Cache-Control", "no-store")
        .body(bytes)
        .unwrap_or_else(|_| plain_text_response(500, b"failed to build cover response"))
}

#[cfg(test)]
mod tests {
    use std::io;

    use bytes::Bytes;
    use futures_util::stream;

    use super::*;

    #[tokio::test]
    async fn cover_stream_enforces_32_mib_limit_with_413_and_allows_exact_boundary() {
        let one_mib = Bytes::from(vec![0xAB; 1024 * 1024]);

        let one_mib_for_exact = one_mib.clone();
        let exact_stream: CoverByteStream =
            Box::pin(stream::iter((0..32).map(move |_| Ok(one_mib_for_exact.clone()))));
        let exact_resp =
            collect_cover_stream("book-exact", exact_stream, "image/png".to_owned()).await;
        assert_eq!(exact_resp.status(), 200);
        assert_eq!(exact_resp.body().len(), MAX_COVER_BYTES);

        let oversized_stream: CoverByteStream = Box::pin(stream::iter(
            (0..32)
                .map(move |_| Ok(one_mib.clone()))
                .chain(std::iter::once(Ok(Bytes::from_static(&[0xCD])))),
        ));
        let oversized_resp =
            collect_cover_stream("book-too-big", oversized_stream, "image/png".to_owned()).await;
        assert_eq!(oversized_resp.status(), 413);
        assert_eq!(oversized_resp.body(), b"cover too large");
        assert_eq!(
            oversized_resp.headers().get("cache-control").unwrap(),
            "no-store"
        );
    }

    #[tokio::test]
    async fn cover_stream_read_error_returns_500() {
        let failing_stream: CoverByteStream = Box::pin(stream::iter(vec![
            Ok(Bytes::from_static(b"\x89PNG")),
            Err(io::Error::other("simulated disk read failure")),
        ]));
        let resp =
            collect_cover_stream("book-err", failing_stream, "image/png".to_owned()).await;
        assert_eq!(resp.status(), 500);
        assert_eq!(resp.body(), b"cover read failed");
        assert_eq!(resp.headers().get("cache-control").unwrap(), "no-store");
    }
}
