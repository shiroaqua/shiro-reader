use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    io::Read as _,
};

use bytes::Bytes;
use flate2::{Crc, CrcReader, read::DeflateDecoder};
use shiro_error_catalog::ErrorCode;

use super::{
    MAX_CENTRAL_DIR_BYTES, MAX_DEFLATE_PREALLOC_BYTES, MAX_ENTRY_COMPRESSED_BYTES,
    MAX_ENTRY_UNCOMPRESSED_BYTES, MAX_ZIP_ENTRIES, OFFLOAD_COMPRESSED_THRESHOLD,
    OFFLOAD_UNCOMPRESSED_THRESHOLD, byte_source::BookByteSource,
};

const EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const ZIP64_LOCATOR_SIG: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];
const ZIP64_EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
const CD_SIG: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
const LFH_SIG: [u8; 4] = [0x50, 0x4b, 0x03, 0x04];

const MAX_TAIL_WINDOW: u64 = 65_536 + 22;

fn checked_slice(buf: &[u8], start: usize, len: usize) -> Result<&[u8], ErrorCode> {
    let end = start
        .checked_add(len)
        .ok_or(ErrorCode::ReaderCorruptedEpub)?;
    buf.get(start..end).ok_or(ErrorCode::ReaderCorruptedEpub)
}

fn read_u16_le(buf: &[u8], offset: usize) -> Result<u16, ErrorCode> {
    let bytes: [u8; 2] = checked_slice(buf, offset, 2)?
        .try_into()
        .map_err(|_| ErrorCode::ReaderCorruptedEpub)?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32_le(buf: &[u8], offset: usize) -> Result<u32, ErrorCode> {
    let bytes: [u8; 4] = checked_slice(buf, offset, 4)?
        .try_into()
        .map_err(|_| ErrorCode::ReaderCorruptedEpub)?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64_le(buf: &[u8], offset: usize) -> Result<u64, ErrorCode> {
    let bytes: [u8; 8] = checked_slice(buf, offset, 8)?
        .try_into()
        .map_err(|_| ErrorCode::ReaderCorruptedEpub)?;
    Ok(u64::from_le_bytes(bytes))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZipCompression {
    Stored,
    Deflate,
    Unsupported(u16),
}

impl From<u16> for ZipCompression {
    fn from(raw: u16) -> Self {
        match raw {
            0 => Self::Stored,
            8 => Self::Deflate,
            other => Self::Unsupported(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZipEntryMeta {
    pub compression: ZipCompression,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub crc32: u32,
    pub local_header_offset: u64,
}

/// Read-only, lock-free concurrent ZIP/ZIP64 central directory index.
#[derive(Debug)]
pub struct ZipIndex {
    entries: HashMap<Box<str>, ZipEntryMeta>,
    lowercase_paths: HashMap<Box<str>, Box<str>>,
}

impl ZipIndex {
    /// Exports a sorted `path -> uncompressed_size` table once for `open_epub` responses.
    pub fn export_entry_sizes(&self) -> BTreeMap<String, u64> {
        self.entries
            .iter()
            .map(|(path, meta)| (path.as_ref().to_owned(), meta.uncompressed_size))
            .collect()
    }

    pub(crate) async fn parse(source: &BookByteSource) -> Result<Self, ErrorCode> {
        let total_size = source.total_size();
        if total_size < 22 {
            return Err(ErrorCode::ReaderCorruptedEpub);
        }

        let tail_len = total_size.min(MAX_TAIL_WINDOW) as usize;
        let tail_start = total_size - tail_len as u64;
        let tail = source.read_exact_at(tail_start, tail_len).await?;

        let (eocd_rel, eocd) = find_eocd(&tail, tail_start).ok_or(ErrorCode::ReaderCorruptedEpub)?;
        let eocd_offset = tail_start + eocd_rel as u64;

        let mut disk_number = u64::from(read_u16_le(eocd, 4)?);
        let mut cd_disk = u64::from(read_u16_le(eocd, 6)?);
        let mut disk_entries = u64::from(read_u16_le(eocd, 8)?);
        let mut total_entries = u64::from(read_u16_le(eocd, 10)?);
        let mut cd_size = u64::from(read_u32_le(eocd, 12)?);
        let mut cd_offset = u64::from(read_u32_le(eocd, 16)?);
        let mut cd_upper_bound = eocd_offset;

        let needs_zip64 = disk_number == 0xFFFF
            || cd_disk == 0xFFFF
            || disk_entries == 0xFFFF
            || total_entries == 0xFFFF
            || cd_size == 0xFFFF_FFFF
            || cd_offset == 0xFFFF_FFFF;

        if needs_zip64 {
            if eocd_offset < 20 {
                return Err(ErrorCode::ReaderCorruptedEpub);
            }
            let locator_offset = eocd_offset - 20;
            let locator = source.read_exact_at(locator_offset, 20).await?;
            if checked_slice(&locator, 0, 4)? != ZIP64_LOCATOR_SIG.as_slice() {
                return Err(ErrorCode::ReaderCorruptedEpub);
            }
            let zip64_eocd_disk = read_u32_le(&locator, 4)?;
            let zip64_eocd_offset = read_u64_le(&locator, 8)?;
            let total_disks = read_u32_le(&locator, 16)?;
            if zip64_eocd_disk != 0 || total_disks > 1 {
                return Err(ErrorCode::ReaderCorruptedEpub);
            }
            if zip64_eocd_offset
                .checked_add(56)
                .is_none_or(|end| end > locator_offset)
            {
                return Err(ErrorCode::ReaderCorruptedEpub);
            }

            let z64 = source.read_exact_at(zip64_eocd_offset, 56).await?;
            if checked_slice(&z64, 0, 4)? != ZIP64_EOCD_SIG.as_slice() {
                return Err(ErrorCode::ReaderCorruptedEpub);
            }
            let record_size = read_u64_le(&z64, 4)?;
            if record_size < 44
                || zip64_eocd_offset
                    .checked_add(12)
                    .and_then(|o| o.checked_add(record_size))
                    .is_none_or(|end| end > locator_offset)
            {
                return Err(ErrorCode::ReaderCorruptedEpub);
            }

            disk_number = u64::from(read_u32_le(&z64, 16)?);
            cd_disk = u64::from(read_u32_le(&z64, 20)?);
            disk_entries = read_u64_le(&z64, 24)?;
            total_entries = read_u64_le(&z64, 32)?;
            cd_size = read_u64_le(&z64, 40)?;
            cd_offset = read_u64_le(&z64, 48)?;
            cd_upper_bound = zip64_eocd_offset;
        }

        // Reject multi-volume archives strictly AFTER ZIP64 overrides.
        if disk_number != 0 || cd_disk != 0 || disk_entries != total_entries {
            return Err(ErrorCode::ReaderCorruptedEpub);
        }

        if cd_size > MAX_CENTRAL_DIR_BYTES as u64 || total_entries > MAX_ZIP_ENTRIES as u64 {
            return Err(ErrorCode::ReaderEntryTooLarge);
        }
        if cd_offset
            .checked_add(cd_size)
            .is_none_or(|end| end > cd_upper_bound)
        {
            return Err(ErrorCode::ReaderCorruptedEpub);
        }

        let cd_bytes = source.read_exact_at(cd_offset, cd_size as usize).await?;
        if total_entries > 0 && checked_slice(&cd_bytes, 0, 4)? != CD_SIG.as_slice() {
            return Err(ErrorCode::ReaderCorruptedEpub);
        }
        let (entries, lowercase_paths) =
            parse_central_directory(&cd_bytes, total_entries as usize)?;
        Ok(Self {
            entries,
            lowercase_paths,
        })
    }

    pub(crate) async fn read_entry(
        &self,
        source: &BookByteSource,
        raw_path: &str,
    ) -> Result<Bytes, ErrorCode> {
        let meta = self
            .lookup_entry(raw_path)
            .ok_or(ErrorCode::ReaderEntryNotFound)?;

        if meta.compressed_size > MAX_ENTRY_COMPRESSED_BYTES as u64
            || meta.uncompressed_size > MAX_ENTRY_UNCOMPRESSED_BYTES as u64
        {
            return Err(ErrorCode::ReaderEntryTooLarge);
        }
        if matches!(meta.compression, ZipCompression::Unsupported(_)) {
            return Err(ErrorCode::ReaderCorruptedEpub);
        }

        let lfh = source.read_exact_at(meta.local_header_offset, 30).await?;
        if checked_slice(&lfh, 0, 4)? != LFH_SIG.as_slice() {
            return Err(ErrorCode::ReaderCorruptedEpub);
        }
        let lfh_flags = read_u16_le(&lfh, 6)?;
        if lfh_flags & 0x0001 != 0 {
            return Err(ErrorCode::ReaderCorruptedEpub);
        }
        let lfh_name_len = u64::from(read_u16_le(&lfh, 26)?);
        let lfh_extra_len = u64::from(read_u16_le(&lfh, 28)?);
        let data_offset = meta
            .local_header_offset
            .checked_add(30)
            .and_then(|o| o.checked_add(lfh_name_len))
            .and_then(|o| o.checked_add(lfh_extra_len))
            .ok_or(ErrorCode::ReaderCorruptedEpub)?;

        let compressed_len = usize::try_from(meta.compressed_size)
            .map_err(|_| ErrorCode::ReaderEntryTooLarge)?;
        let compressed = source.read_exact_at(data_offset, compressed_len).await?;

        match meta.compression {
            ZipCompression::Stored => {
                if meta.compressed_size != meta.uncompressed_size {
                    return Err(ErrorCode::ReaderCorruptedEpub);
                }
                let mut crc = Crc::new();
                crc.update(&compressed);
                if crc.sum() != meta.crc32 {
                    return Err(ErrorCode::ReaderCorruptedEpub);
                }
                Ok(compressed)
            }
            ZipCompression::Deflate => {
                if meta.compressed_size > OFFLOAD_COMPRESSED_THRESHOLD
                    || meta.uncompressed_size > OFFLOAD_UNCOMPRESSED_THRESHOLD
                {
                    let uncompressed_size = meta.uncompressed_size;
                    let crc32 = meta.crc32;
                    tokio::task::spawn_blocking(move || {
                        inflate_and_verify(compressed, uncompressed_size, crc32)
                    })
                    .await
                    .map_err(|_| ErrorCode::ReaderCorruptedEpub)?
                } else {
                    inflate_and_verify(compressed, meta.uncompressed_size, meta.crc32)
                }
            }
            ZipCompression::Unsupported(_) => Err(ErrorCode::ReaderCorruptedEpub),
        }
    }

    fn lookup_entry(&self, raw_path: &str) -> Option<ZipEntryMeta> {
        let norm_direct = normalize_archive_path(raw_path, false);
        if let Some(norm) = norm_direct.as_deref()
            && let Some(meta) = self.entries.get(norm)
        {
            return Some(*meta);
        }

        let stripped = raw_path.split(['?', '#']).next().unwrap_or(raw_path);
        let norm_stripped = if stripped != raw_path {
            normalize_archive_path(stripped, false)
        } else {
            None
        };
        if let Some(norm) = norm_stripped.as_deref()
            && let Some(meta) = self.entries.get(norm)
        {
            return Some(*meta);
        }

        let norm_decoded = percent_decode_utf8_strict(stripped)
            .and_then(|decoded| normalize_archive_path(&decoded, false));
        if let Some(norm) = norm_decoded.as_deref()
            && let Some(meta) = self.entries.get(norm)
        {
            return Some(*meta);
        }

        for candidate in [norm_direct, norm_stripped, norm_decoded]
            .into_iter()
            .flatten()
        {
            let lower = candidate.to_lowercase();
            if let Some(canonical) = self.lowercase_paths.get(lower.as_str())
                && let Some(meta) = self.entries.get(canonical.as_ref())
            {
                return Some(*meta);
            }
        }

        None
    }
}

fn find_eocd(tail: &[u8], tail_start: u64) -> Option<(usize, &[u8])> {
    if tail.len() < 22 {
        return None;
    }
    for i in (0..=tail.len() - 22).rev() {
        let Some(candidate) = tail.get(i..) else {
            continue;
        };
        if candidate.get(..4) == Some(EOCD_SIG.as_slice()) {
            let Ok(comment_len) = read_u16_le(candidate, 20).map(usize::from) else {
                continue;
            };
            if i.checked_add(22)
                .and_then(|n| n.checked_add(comment_len))
                == Some(tail.len())
            {
                return Some((i, candidate));
            }
        }
    }
    // Second pass: tolerate trailing padding/garbage bytes after EOCD when sanity checks pass.
    for i in (0..=tail.len() - 22).rev() {
        let Some(candidate) = tail.get(i..) else {
            continue;
        };
        if candidate.get(..4) == Some(EOCD_SIG.as_slice()) {
            let Ok(comment_len) = read_u16_le(candidate, 20).map(usize::from) else {
                continue;
            };
            if i.checked_add(22)
                .and_then(|n| n.checked_add(comment_len))
                .is_some_and(|end| end <= tail.len())
            {
                let (Ok(disk_number), Ok(cd_disk), Ok(cd_size), Ok(cd_offset)) = (
                    read_u16_le(candidate, 4),
                    read_u16_le(candidate, 6),
                    read_u32_le(candidate, 12),
                    read_u32_le(candidate, 16),
                ) else {
                    continue;
                };
                let is_z64_sentinel = disk_number == 0xFFFF
                    || cd_disk == 0xFFFF
                    || cd_size == 0xFFFF_FFFF
                    || cd_offset == 0xFFFF_FFFF;
                if is_z64_sentinel {
                    if let Some(locator_start) = i.checked_sub(20)
                        && checked_slice(tail, locator_start, 4).ok()
                            == Some(ZIP64_LOCATOR_SIG.as_slice())
                    {
                        return Some((i, candidate));
                    }
                } else if disk_number == 0
                    && cd_disk == 0
                    && u64::from(cd_offset)
                        .checked_add(u64::from(cd_size))
                        .is_some_and(|end| end <= tail_start + i as u64)
                {
                    return Some((i, candidate));
                }
            }
        }
    }
    None
}

type ParsedCentralDirectory = (HashMap<Box<str>, ZipEntryMeta>, HashMap<Box<str>, Box<str>>);

fn parse_central_directory(
    cd: &[u8],
    total_entries: usize,
) -> Result<ParsedCentralDirectory, ErrorCode> {
    let mut entries = HashMap::with_capacity(total_entries.min(1024));
    let mut lowercase_paths = HashMap::with_capacity(total_entries.min(1024));
    let mut cursor = 0usize;

    for _ in 0..total_entries {
        let hdr = checked_slice(cd, cursor, 46)?;
        if checked_slice(hdr, 0, 4)? != CD_SIG.as_slice() {
            return Err(ErrorCode::ReaderCorruptedEpub);
        }

        let flags = read_u16_le(hdr, 8)?;
        if flags & 0x0001 != 0 {
            return Err(ErrorCode::ReaderCorruptedEpub);
        }
        let method = read_u16_le(hdr, 10)?;
        let crc32 = read_u32_le(hdr, 16)?;
        let raw_comp_size = read_u32_le(hdr, 20)?;
        let raw_uncomp_size = read_u32_le(hdr, 24)?;
        let name_len = usize::from(read_u16_le(hdr, 28)?);
        let extra_len = usize::from(read_u16_le(hdr, 30)?);
        let comment_len = usize::from(read_u16_le(hdr, 32)?);
        let raw_disk_start = read_u16_le(hdr, 34)?;
        let raw_lh_offset = read_u32_le(hdr, 42)?;

        let name_start = cursor
            .checked_add(46)
            .ok_or(ErrorCode::ReaderCorruptedEpub)?;
        let name_bytes = checked_slice(cd, name_start, name_len)?;
        let extra_start = name_start
            .checked_add(name_len)
            .ok_or(ErrorCode::ReaderCorruptedEpub)?;
        let extra_bytes = checked_slice(cd, extra_start, extra_len)?;
        let comment_start = extra_start
            .checked_add(extra_len)
            .ok_or(ErrorCode::ReaderCorruptedEpub)?;
        let next_cursor = comment_start
            .checked_add(comment_len)
            .filter(|&end| end <= cd.len())
            .ok_or(ErrorCode::ReaderCorruptedEpub)?;

        let mut uncompressed_size = u64::from(raw_uncomp_size);
        let mut compressed_size = u64::from(raw_comp_size);
        let mut local_header_offset = u64::from(raw_lh_offset);

        let need_uncomp = raw_uncomp_size == 0xFFFF_FFFF;
        let need_comp = raw_comp_size == 0xFFFF_FFFF;
        let need_lh = raw_lh_offset == 0xFFFF_FFFF;
        let need_disk = raw_disk_start == 0xFFFF;

        let mut disk_start = u32::from(raw_disk_start);
        if need_uncomp || need_comp || need_lh || need_disk {
            let z64_extra = find_zip64_extra_field(extra_bytes)
                .ok_or(ErrorCode::ReaderCorruptedEpub)?;
            let mut pos = 0usize;
            if need_uncomp {
                uncompressed_size = take_u64_le(z64_extra, &mut pos)?;
            }
            if need_comp {
                compressed_size = take_u64_le(z64_extra, &mut pos)?;
            }
            if need_lh {
                local_header_offset = take_u64_le(z64_extra, &mut pos)?;
            }
            if need_disk {
                disk_start = take_u32_le(z64_extra, &mut pos)?;
            }
        }
        if disk_start != 0 {
            return Err(ErrorCode::ReaderCorruptedEpub);
        }

        let decoded = decode_zip_filename(name_bytes, flags & 0x0800 != 0)?;
        if !decoded.ends_with('/')
            && !decoded.ends_with('\\')
            && let Some(norm) = normalize_archive_path(&decoded, true)
        {
            let lower = norm.to_lowercase().into_boxed_str();
            let norm_box = norm.into_boxed_str();
            entries.insert(
                norm_box.clone(),
                ZipEntryMeta {
                    compression: ZipCompression::from(method),
                    compressed_size,
                    uncompressed_size,
                    crc32,
                    local_header_offset,
                },
            );
            lowercase_paths.insert(lower, norm_box);
        }

        cursor = next_cursor;
    }

    Ok((entries, lowercase_paths))
}

fn find_zip64_extra_field(extra: &[u8]) -> Option<&[u8]> {
    let mut cursor = 0usize;
    while let Ok(header) = checked_slice(extra, cursor, 4) {
        let header_id = read_u16_le(header, 0).ok()?;
        let field_len = usize::from(read_u16_le(header, 2).ok()?);
        let data_start = cursor.checked_add(4)?;
        let data = checked_slice(extra, data_start, field_len).ok()?;
        if header_id == 0x0001 {
            return Some(data);
        }
        cursor = data_start.checked_add(field_len)?;
    }
    None
}

fn decode_zip_filename(bytes: &[u8], utf8_flag: bool) -> Result<String, ErrorCode> {
    if utf8_flag {
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| ErrorCode::ReaderCorruptedEpub)
    } else if let Ok(s) = std::str::from_utf8(bytes) {
        Ok(s.to_owned())
    } else {
        Ok(bytes.iter().map(|&b| char::from(b)).collect())
    }
}

fn normalize_archive_path(raw: &str, allow_backslash_sep: bool) -> Option<String> {
    if raw.contains('\0') {
        return None;
    }
    if !allow_backslash_sep && raw.contains('\\') {
        return None;
    }
    let normalized_seps: Cow<'_, str> = if allow_backslash_sep && raw.contains('\\') {
        Cow::Owned(raw.replace('\\', "/"))
    } else {
        Cow::Borrowed(raw)
    };

    let mut trimmed = normalized_seps.as_ref();
    loop {
        if let Some(rest) = trimmed.strip_prefix('/') {
            trimmed = rest;
        } else if let Some(rest) = trimmed.strip_prefix("./") {
            trimmed = rest;
        } else {
            break;
        }
    }
    if trimmed.is_empty() || trimmed.ends_with('/') {
        return None;
    }

    let mut out = String::with_capacity(trimmed.len());
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            continue;
        }
        if seg == "." || seg == ".." {
            return None;
        }
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(seg);
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn percent_decode_utf8_strict(input: &str) -> Option<String> {
    let mut bytes = input.as_bytes().iter().copied();
    let mut out = Vec::with_capacity(input.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let hi = hex_nibble(bytes.next()?)?;
            let lo = hex_nibble(bytes.next()?)?;
            out.push((hi << 4) | lo);
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn inflate_and_verify(
    compressed: Bytes,
    uncompressed_size: u64,
    expected_crc: u32,
) -> Result<Bytes, ErrorCode> {
    let expected_usize =
        usize::try_from(uncompressed_size).map_err(|_| ErrorCode::ReaderEntryTooLarge)?;
    if expected_usize > MAX_ENTRY_UNCOMPRESSED_BYTES {
        return Err(ErrorCode::ReaderEntryTooLarge);
    }

    let mut out = Vec::with_capacity(expected_usize.min(MAX_DEFLATE_PREALLOC_BYTES));
    let mut crc_reader = CrcReader::new(DeflateDecoder::new(compressed.as_ref()));
    let limit = uncompressed_size
        .checked_add(1)
        .ok_or(ErrorCode::ReaderEntryTooLarge)?;

    if crc_reader.by_ref().take(limit).read_to_end(&mut out).is_err() {
        return Err(ErrorCode::ReaderCorruptedEpub);
    }
    if (out.len() as u64) > uncompressed_size {
        return Err(ErrorCode::ReaderEntryTooLarge);
    }
    if (out.len() as u64) != uncompressed_size {
        return Err(ErrorCode::ReaderCorruptedEpub);
    }
    if crc_reader.crc().sum() != expected_crc {
        return Err(ErrorCode::ReaderCorruptedEpub);
    }
    Ok(Bytes::from(out))
}

fn take_u32_le(buf: &[u8], pos: &mut usize) -> Result<u32, ErrorCode> {
    let val = read_u32_le(buf, *pos)?;
    *pos = pos.checked_add(4).ok_or(ErrorCode::ReaderCorruptedEpub)?;
    Ok(val)
}

fn take_u64_le(buf: &[u8], pos: &mut usize) -> Result<u64, ErrorCode> {
    let val = read_u64_le(buf, *pos)?;
    *pos = pos.checked_add(8).ok_or(ErrorCode::ReaderCorruptedEpub)?;
    Ok(val)
}

#[cfg(test)]
mod tests {
    use std::{fs, io::Write as _, path::Path};

    use flate2::{Compression, write::DeflateEncoder};

    use super::*;

    struct RawZipEntrySpec<'a> {
        name: &'a [u8],
        flags: u16,
        method: u16,
        payload: Vec<u8>,
        crc32: u32,
        declared_comp_size: u64,
        declared_uncomp_size: u64,
        lfh_zero_sizes: bool,
        lfh_extra: &'a [u8],
        cd_extra: &'a [u8],
        cd_disk_number_start: u16,
        force_zip64_lh_offset: bool,
    }

    impl<'a> RawZipEntrySpec<'a> {
        fn stored(name: &'a [u8], data: &[u8]) -> Self {
            let mut crc = Crc::new();
            crc.update(data);
            let len = data.len() as u64;
            Self {
                name,
                flags: 0x0800,
                method: 0,
                payload: data.to_vec(),
                crc32: crc.sum(),
                declared_comp_size: len,
                declared_uncomp_size: len,
                lfh_zero_sizes: false,
                lfh_extra: b"",
                cd_extra: b"",
                cd_disk_number_start: 0,
                force_zip64_lh_offset: false,
            }
        }

        fn deflate(name: &'a [u8], raw: &[u8]) -> Self {
            let mut crc = Crc::new();
            crc.update(raw);
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(raw).unwrap();
            let compressed = encoder.finish().unwrap();
            Self {
                name,
                flags: 0x0800,
                method: 8,
                declared_comp_size: compressed.len() as u64,
                declared_uncomp_size: raw.len() as u64,
                payload: compressed,
                crc32: crc.sum(),
                lfh_zero_sizes: false,
                lfh_extra: b"",
                cd_extra: b"",
                cd_disk_number_start: 0,
                force_zip64_lh_offset: false,
            }
        }
    }

    fn build_raw_zip(entries: &[RawZipEntrySpec<'_>], use_zip64_eocd_sentinel: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();

        for spec in entries {
            let lh_offset = out.len() as u64;
            let (lfh_comp, lfh_uncomp, lfh_crc) = if spec.lfh_zero_sizes {
                (0u32, 0u32, 0u32)
            } else {
                (
                    u32::try_from(spec.declared_comp_size).unwrap_or(0xFFFF_FFFF),
                    u32::try_from(spec.declared_uncomp_size).unwrap_or(0xFFFF_FFFF),
                    spec.crc32,
                )
            };

            out.extend_from_slice(&LFH_SIG);
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&spec.flags.to_le_bytes());
            out.extend_from_slice(&spec.method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&lfh_crc.to_le_bytes());
            out.extend_from_slice(&lfh_comp.to_le_bytes());
            out.extend_from_slice(&lfh_uncomp.to_le_bytes());
            out.extend_from_slice(&(spec.name.len() as u16).to_le_bytes());
            out.extend_from_slice(&(spec.lfh_extra.len() as u16).to_le_bytes());
            out.extend_from_slice(spec.name);
            out.extend_from_slice(spec.lfh_extra);
            out.extend_from_slice(&spec.payload);

            if spec.lfh_zero_sizes {
                out.extend_from_slice(&[0x50, 0x4b, 0x07, 0x08]);
                out.extend_from_slice(&spec.crc32.to_le_bytes());
                out.extend_from_slice(&(spec.declared_comp_size as u32).to_le_bytes());
                out.extend_from_slice(&(spec.declared_uncomp_size as u32).to_le_bytes());
            }

            let mut cd_extra = spec.cd_extra.to_vec();
            let raw_lh_offset = if spec.force_zip64_lh_offset {
                let mut z64_field = Vec::new();
                z64_field.extend_from_slice(&0x0001u16.to_le_bytes());
                z64_field.extend_from_slice(&8u16.to_le_bytes());
                z64_field.extend_from_slice(&lh_offset.to_le_bytes());
                cd_extra.extend_from_slice(&z64_field);
                0xFFFF_FFFFu32
            } else {
                lh_offset as u32
            };

            cd.extend_from_slice(&CD_SIG);
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&spec.flags.to_le_bytes());
            cd.extend_from_slice(&spec.method.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&spec.crc32.to_le_bytes());
            cd.extend_from_slice(&(spec.declared_comp_size as u32).to_le_bytes());
            cd.extend_from_slice(&(spec.declared_uncomp_size as u32).to_le_bytes());
            cd.extend_from_slice(&(spec.name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&(cd_extra.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&spec.cd_disk_number_start.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&raw_lh_offset.to_le_bytes());
            cd.extend_from_slice(spec.name);
            cd.extend_from_slice(&cd_extra);
        }

        let cd_offset = out.len() as u64;
        let cd_size = cd.len() as u64;
        let entry_count = entries.len() as u64;
        out.extend_from_slice(&cd);

        if use_zip64_eocd_sentinel {
            let z64_eocd_offset = out.len() as u64;
            out.extend_from_slice(&ZIP64_EOCD_SIG);
            out.extend_from_slice(&44u64.to_le_bytes());
            out.extend_from_slice(&45u16.to_le_bytes());
            out.extend_from_slice(&45u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&entry_count.to_le_bytes());
            out.extend_from_slice(&entry_count.to_le_bytes());
            out.extend_from_slice(&cd_size.to_le_bytes());
            out.extend_from_slice(&cd_offset.to_le_bytes());

            out.extend_from_slice(&ZIP64_LOCATOR_SIG);
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&z64_eocd_offset.to_le_bytes());
            out.extend_from_slice(&1u32.to_le_bytes());

            out.extend_from_slice(&EOCD_SIG);
            out.extend_from_slice(&0xFFFFu16.to_le_bytes());
            out.extend_from_slice(&0xFFFFu16.to_le_bytes());
            out.extend_from_slice(&0xFFFFu16.to_le_bytes());
            out.extend_from_slice(&0xFFFFu16.to_le_bytes());
            out.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
            out.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
        } else {
            out.extend_from_slice(&EOCD_SIG);
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(entry_count as u16).to_le_bytes());
            out.extend_from_slice(&(entry_count as u16).to_le_bytes());
            out.extend_from_slice(&(cd_size as u32).to_le_bytes());
            out.extend_from_slice(&(cd_offset as u32).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
        }

        out
    }

    #[tokio::test]
    async fn parses_real_smoke_cover_epub_and_reads_every_entry() {
        let epub_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../scripts/packaging/fixtures/smoke_cover.epub");
        let epub_bytes = Bytes::from(fs::read(epub_path).expect("read smoke_cover.epub"));
        let source = BookByteSource::Memory(epub_bytes);

        let index = ZipIndex::parse(&source).await.expect("parse smoke_cover.epub");
        let sizes = index.export_entry_sizes();
        assert!(!sizes.is_empty());
        assert_eq!(sizes.get("mimetype").copied(), Some(20));

        let mimetype = index.read_entry(&source, "mimetype").await.unwrap();
        assert_eq!(mimetype.as_ref(), b"application/epub+zip");

        let container = index
            .read_entry(&source, "./META-INF/container.xml")
            .await
            .unwrap();
        assert!(std::str::from_utf8(&container).unwrap().contains("rootfile"));

        for (path, expected_len) in sizes {
            let entry_bytes = index.read_entry(&source, &path).await.unwrap();
            assert_eq!(
                entry_bytes.len() as u64,
                expected_len,
                "size mismatch for {path}"
            );
        }
    }

    #[tokio::test]
    async fn supports_stored_deflate_data_descriptor_lfh_extra_and_zip64_variants() {
        let mut dd = RawZipEntrySpec::deflate(b"OEBPS/ch1.xhtml", b"<html>hello world!</html>");
        dd.flags |= 0x0008;
        dd.lfh_zero_sizes = true;
        dd.lfh_extra = b"\xaa\xbb\xcc\xdd\xee\xff";
        dd.cd_extra = b"\x11\x22";

        let mut z64_lh = RawZipEntrySpec::stored(b"OEBPS/hello world.txt", b"stored-zip64-entry");
        z64_lh.force_zip64_lh_offset = true;
        z64_lh.cd_extra = b"\x99\x99\x02\x00\xab\xcd";

        let zip_bytes = build_raw_zip(&[dd, z64_lh], true);
        let source = BookByteSource::Memory(Bytes::from(zip_bytes));
        let index = ZipIndex::parse(&source).await.expect("parse ZIP64 archive");

        assert_eq!(
            index
                .read_entry(&source, "OEBPS/ch1.xhtml#sec-2")
                .await
                .unwrap()
                .as_ref(),
            b"<html>hello world!</html>"
        );
        assert_eq!(
            index
                .read_entry(&source, "OEBPS/hello%20world.txt?v=1#top")
                .await
                .unwrap()
                .as_ref(),
            b"stored-zip64-entry"
        );
    }

    #[tokio::test]
    async fn normalizes_backslashes_applies_last_entry_wins_and_blocks_traversal() {
        let dir_entry = RawZipEntrySpec::stored(b"OEBPS\\", b"");
        let first = RawZipEntrySpec::stored(b"OEBPS\\Text\\page.xhtml", b"old-content");
        let second = RawZipEntrySpec::stored(b"OEBPS/Text/page.xhtml", b"new-content");
        let malformed = RawZipEntrySpec::stored(b"../escape.txt", b"bad");

        let zip_bytes = build_raw_zip(&[dir_entry, first, second, malformed], false);
        let source = BookByteSource::Memory(Bytes::from(zip_bytes));
        let index = ZipIndex::parse(&source).await.unwrap();

        let sizes = index.export_entry_sizes();
        assert_eq!(sizes.len(), 1);
        assert_eq!(sizes.get("OEBPS/Text/page.xhtml").copied(), Some(11));
        assert_eq!(
            index
                .read_entry(&source, "OEBPS/Text/page.xhtml")
                .await
                .unwrap()
                .as_ref(),
            b"new-content"
        );

        for bad in [
            "",
            "/",
            ".",
            "..",
            "OEBPS/../OEBPS/Text/page.xhtml",
            "OEBPS\\Text\\page.xhtml",
            "OEBPS/%2e%2e/OEBPS/Text/page.xhtml",
            "OEBPS%5cText%5cpage.xhtml",
            "OEBPS/Text/page.xhtml\0",
            "OEBPS/Text/page%00.xhtml",
            "escape.txt",
        ] {
            assert_eq!(
                index.read_entry(&source, bad).await.unwrap_err(),
                ErrorCode::ReaderEntryNotFound,
                "expected ReaderEntryNotFound for {bad:?}"
            );
        }
    }

    #[tokio::test]
    async fn rejects_encrypted_unsupported_corrupt_crc_forged_size_and_deflate_bombs() {
        // 1. Encrypted entry bit 0
        let mut enc = RawZipEntrySpec::stored(b"secret.txt", b"abc");
        enc.flags |= 0x0001;
        let enc_src = BookByteSource::Memory(Bytes::from(build_raw_zip(&[enc], false)));
        assert_eq!(
            ZipIndex::parse(&enc_src).await.unwrap_err(),
            ErrorCode::ReaderCorruptedEpub
        );

        // 2. Unsupported compression method (e.g. 99)
        let mut unsup = RawZipEntrySpec::stored(b"unsup.bin", b"abc");
        unsup.method = 99;
        let unsup_src = BookByteSource::Memory(Bytes::from(build_raw_zip(&[unsup], false)));
        let unsup_idx = ZipIndex::parse(&unsup_src).await.unwrap();
        assert_eq!(
            unsup_idx.read_entry(&unsup_src, "unsup.bin").await.unwrap_err(),
            ErrorCode::ReaderCorruptedEpub
        );

        // 3. Corrupted CRC32
        let mut bad_crc = RawZipEntrySpec::deflate(b"badcrc.txt", b"hello crc");
        bad_crc.crc32 ^= 0xDEAD_BEEF;
        let bad_crc_src = BookByteSource::Memory(Bytes::from(build_raw_zip(&[bad_crc], false)));
        let bad_crc_idx = ZipIndex::parse(&bad_crc_src).await.unwrap();
        assert_eq!(
            bad_crc_idx.read_entry(&bad_crc_src, "badcrc.txt").await.unwrap_err(),
            ErrorCode::ReaderCorruptedEpub
        );

        // 4. Forged 64 MiB uncompressed_size header on a tiny deflate payload (must NOT OOM or allocate 64 MiB)
        let mut forged = RawZipEntrySpec::deflate(b"forged.txt", b"tiny");
        forged.declared_uncomp_size = MAX_ENTRY_UNCOMPRESSED_BYTES as u64;
        let forged_src = BookByteSource::Memory(Bytes::from(build_raw_zip(&[forged], false)));
        let forged_idx = ZipIndex::parse(&forged_src).await.unwrap();
        assert_eq!(
            forged_idx.read_entry(&forged_src, "forged.txt").await.unwrap_err(),
            ErrorCode::ReaderCorruptedEpub
        );

        // 5. Deflate bomb outputting more bytes than declared uncompressed_size -> ReaderEntryTooLarge
        let mut bomb = RawZipEntrySpec::deflate(b"bomb.txt", &[b'A'; 4096]);
        bomb.declared_uncomp_size = 100;
        let bomb_src = BookByteSource::Memory(Bytes::from(build_raw_zip(&[bomb], false)));
        let bomb_idx = ZipIndex::parse(&bomb_src).await.unwrap();
        assert_eq!(
            bomb_idx.read_entry(&bomb_src, "bomb.txt").await.unwrap_err(),
            ErrorCode::ReaderEntryTooLarge
        );

        // 6. Entry declaring > 64 MiB -> ReaderEntryTooLarge immediately
        let mut huge = RawZipEntrySpec::stored(b"huge.bin", b"x");
        huge.declared_uncomp_size = (MAX_ENTRY_UNCOMPRESSED_BYTES as u64) + 1;
        let huge_src = BookByteSource::Memory(Bytes::from(build_raw_zip(&[huge], false)));
        let huge_idx = ZipIndex::parse(&huge_src).await.unwrap();
        assert_eq!(
            huge_idx.read_entry(&huge_src, "huge.bin").await.unwrap_err(),
            ErrorCode::ReaderEntryTooLarge
        );

        // 7. EOCD declaring > 50_000 entries or > 16 MiB CD rejects before reading CD
        let mut fake_many_eocd = vec![0u8; 22];
        fake_many_eocd[0..4].copy_from_slice(&EOCD_SIG);
        fake_many_eocd[8..10].copy_from_slice(&50_001u16.to_le_bytes());
        fake_many_eocd[10..12].copy_from_slice(&50_001u16.to_le_bytes());
        let many_src = BookByteSource::Memory(Bytes::from(fake_many_eocd));
        assert_eq!(
            ZipIndex::parse(&many_src).await.unwrap_err(),
            ErrorCode::ReaderEntryTooLarge
        );

        let mut fake_big_cd_eocd = vec![0u8; 22];
        fake_big_cd_eocd[0..4].copy_from_slice(&EOCD_SIG);
        fake_big_cd_eocd[12..16].copy_from_slice(&((MAX_CENTRAL_DIR_BYTES as u32) + 1).to_le_bytes());
        let big_cd_src = BookByteSource::Memory(Bytes::from(fake_big_cd_eocd));
        assert_eq!(
            ZipIndex::parse(&big_cd_src).await.unwrap_err(),
            ErrorCode::ReaderEntryTooLarge
        );
    }

    #[tokio::test]
    async fn rejects_non_zero_disk_number_start_even_with_other_zip64_sentinels() {
        let mut multi_disk_z64 = RawZipEntrySpec::stored(b"chapter.xhtml", b"data");
        multi_disk_z64.force_zip64_lh_offset = true;
        multi_disk_z64.cd_disk_number_start = 1;
        let src = BookByteSource::Memory(Bytes::from(build_raw_zip(&[multi_disk_z64], true)));
        assert_eq!(
            ZipIndex::parse(&src).await.unwrap_err(),
            ErrorCode::ReaderCorruptedEpub
        );
    }

    #[tokio::test]
    async fn tolerates_trailing_bytes_after_eocd_and_supports_case_insensitive_fallback() {
        let entry = RawZipEntrySpec::stored(b"OEBPS/Images/Cover.jpg", b"jpeg-payload");
        let mut zip_bytes = build_raw_zip(&[entry], false);
        zip_bytes.extend_from_slice(&[0u8; 16]);

        let source = BookByteSource::Memory(Bytes::from(zip_bytes));
        let index = ZipIndex::parse(&source)
            .await
            .expect("EOCD with trailing padding should still parse");

        assert_eq!(
            index
                .read_entry(&source, "oebps/images/cover.jpg")
                .await
                .unwrap()
                .as_ref(),
            b"jpeg-payload"
        );
        assert_eq!(
            index
                .read_entry(&source, "OEBPS/../OEBPS/Images/Cover.jpg")
                .await
                .unwrap_err(),
            ErrorCode::ReaderEntryNotFound
        );
    }
}
