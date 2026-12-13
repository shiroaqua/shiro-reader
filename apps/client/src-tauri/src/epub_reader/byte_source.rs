use std::sync::Arc;

use bytes::Bytes;
use shiro_client_engine::LocalCasStore;
use shiro_domain::{ContentHash, FileSize};
use shiro_error_catalog::{CatalogMappedError, ErrorCode};

/// Immutable random-access byte source backed by bounded `[42..42+size)` CAS container reads.
#[derive(Clone)]
pub(crate) enum BookByteSource {
    Cas {
        cas_store: Arc<LocalCasStore>,
        hash: ContentHash,
        payload_size: FileSize,
    },
    #[cfg(test)]
    Memory(Bytes),
}

impl BookByteSource {
    pub fn total_size(&self) -> u64 {
        match self {
            Self::Cas { payload_size, .. } => payload_size.as_u64(),
            #[cfg(test)]
            Self::Memory(bytes) => bytes.len() as u64,
        }
    }

    pub async fn read_exact_at(&self, offset: u64, len: usize) -> Result<Bytes, ErrorCode> {
        let total = self.total_size();
        if len == 0 {
            return if offset <= total {
                Ok(Bytes::new())
            } else {
                Err(ErrorCode::ReaderCorruptedEpub)
            };
        }
        let len_u64 = u64::try_from(len).map_err(|_| ErrorCode::ReaderCorruptedEpub)?;
        let end = offset
            .checked_add(len_u64)
            .ok_or(ErrorCode::ReaderCorruptedEpub)?;
        if end > total {
            return Err(ErrorCode::ReaderCorruptedEpub);
        }

        match self {
            Self::Cas {
                cas_store,
                hash,
                payload_size,
            } => {
                let cas_store = Arc::clone(cas_store);
                let hash = *hash;
                let expected_size = *payload_size;
                tokio::task::spawn_blocking(move || {
                    let (header, mut reader) = cas_store
                        .open_payload_reader_lazy(hash)
                        .map_err(|err| err.error_code())?;
                    if header.payload_size() != expected_size {
                        return Err(ErrorCode::ReaderCorruptedEpub);
                    }
                    let mut buf = vec![0u8; len];
                    reader
                        .read_exact_at(offset, &mut buf)
                        .map_err(|err| err.error_code())?;
                    Ok(Bytes::from(buf))
                })
                .await
                .map_err(|_| ErrorCode::RuntimeNotReady)?
            }
            #[cfg(test)]
            Self::Memory(bytes) => Ok(bytes.slice(offset as usize..end as usize)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn memory_byte_source_checks_bounds_and_slices_accurately() {
        let source = BookByteSource::Memory(Bytes::from_static(b"0123456789"));
        assert_eq!(source.total_size(), 10);
        assert_eq!(source.read_exact_at(2, 4).await.unwrap().as_ref(), b"2345");
        assert!(source.read_exact_at(10, 0).await.unwrap().is_empty());
        assert_eq!(
            source.read_exact_at(10, 1).await.unwrap_err(),
            ErrorCode::ReaderCorruptedEpub
        );
        assert_eq!(
            source.read_exact_at(u64::MAX - 2, 10).await.unwrap_err(),
            ErrorCode::ReaderCorruptedEpub
        );
    }
}
