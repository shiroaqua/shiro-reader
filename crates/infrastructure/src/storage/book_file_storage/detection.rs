use std::io::{self, Read, Seek, SeekFrom};

use shiro_domain::library::book::value_objects::BookFileType;

// -----------------------------------------------------------------------------
// Format & ZIP Constants
// -----------------------------------------------------------------------------

const PDF_MAGIC_PREFIX: &[u8] = b"%PDF-";
const EPUB_MIMETYPE_ENTRY: &[u8] = b"mimetype";
const EPUB_MIMETYPE_VALUE: &[u8] = b"application/epub+zip";

const ZIP_LFH_SIG: [u8; 4] = [0x50, 0x4b, 0x03, 0x04];
const ZIP_CD_SIG: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
const ZIP_EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const ZIP64_EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
const ZIP64_LOCATOR_SIG: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];

const ZIP_FLAG_DATA_DESCRIPTOR: u16 = 0x0008;
const ZIP64_EXTRA_HEADER_ID: u16 = 0x0001;
const ZIP_U16_SENTINEL: u16 = 0xFFFF;
const ZIP_U32_SENTINEL: u32 = 0xFFFF_FFFF;

const ZIP_LFH_FIXED_LEN: usize = 30;
const ZIP_CD_FIXED_LEN: usize = 46;
const ZIP_EOCD_MIN_LEN: usize = 22;
const ZIP64_LOCATOR_LEN: usize = 20;
const ZIP64_EOCD_MIN_LEN: usize = 56;

const MAX_TAIL_WINDOW: u64 = 65_536 + ZIP_EOCD_MIN_LEN as u64;
const MAX_CD_BYTES: u64 = 16 * 1024 * 1024;
const MAX_CD_ENTRIES: u64 = 50_000;

// -----------------------------------------------------------------------------
// Public File Type Detection
// -----------------------------------------------------------------------------

pub fn detect_book_file_type(file: &mut (impl Read + Seek)) -> io::Result<BookFileType> {
    if compare_bytes_from_file(file, &ZIP_LFH_SIG, 0)? {
        // 1. 快速路径：偏移 0 为未压缩 `mimetype`（允许非零 extra_len 与 Data Descriptor）。
        let mut lfh = [0u8; ZIP_LFH_FIXED_LEN];
        file.seek(SeekFrom::Start(0))?;
        if file.read_exact(&mut lfh).is_ok() {
            let flags = read_le_u16(&lfh, 6);
            let method = read_le_u16(&lfh, 8);
            let uncompressed_size = read_le_u32(&lfh, 22);
            let name_len = read_le_u16(&lfh, 26);
            let extra_len = read_le_u16(&lfh, 28);

            if method == 0
                && usize::from(name_len) == EPUB_MIMETYPE_ENTRY.len()
                && compare_bytes_from_file(file, EPUB_MIMETYPE_ENTRY, ZIP_LFH_FIXED_LEN as u64)?
            {
                let payload_offset = ZIP_LFH_FIXED_LEN as u64
                    + EPUB_MIMETYPE_ENTRY.len() as u64
                    + u64::from(extra_len);
                if (flags & ZIP_FLAG_DATA_DESCRIPTOR) == 0 && (20..=32).contains(&uncompressed_size)
                {
                    let mut payload = vec![0u8; uncompressed_size as usize];
                    file.seek(SeekFrom::Start(payload_offset))?;
                    if file.read_exact(&mut payload).is_ok()
                        && payload.trim_ascii() == EPUB_MIMETYPE_VALUE
                    {
                        let _ = file.seek(SeekFrom::Start(0));
                        return Ok(BookFileType::EPUB);
                    }
                } else if (flags & ZIP_FLAG_DATA_DESCRIPTOR) != 0
                    && compare_bytes_from_file(file, EPUB_MIMETYPE_VALUE, payload_offset)?
                {
                    let _ = file.seek(SeekFrom::Start(0));
                    return Ok(BookFileType::EPUB);
                }
            }
        }

        // 2. 回退路径：扫描 ZIP / ZIP64 Central Directory，兼容重排条目顺序或流式打包的 EPUB。
        if has_epub_central_directory_markers(file)? {
            let _ = file.seek(SeekFrom::Start(0));
            return Ok(BookFileType::EPUB);
        }
    } else if compare_bytes_from_file(file, PDF_MAGIC_PREFIX, 0)? {
        let _ = file.seek(SeekFrom::Start(0));
        return Ok(BookFileType::PDF);
    }
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

// -----------------------------------------------------------------------------
// ZIP / ZIP64 Central Directory Inspection
// -----------------------------------------------------------------------------

fn has_epub_central_directory_markers(file: &mut (impl Read + Seek)) -> io::Result<bool> {
    let total_size = file.seek(SeekFrom::End(0))?;
    if total_size < ZIP_EOCD_MIN_LEN as u64 {
        return Ok(false);
    }

    let tail_len = total_size.min(MAX_TAIL_WINDOW) as usize;
    let tail_start = total_size - tail_len as u64;
    let mut tail = vec![0u8; tail_len];
    file.seek(SeekFrom::Start(tail_start))?;
    file.read_exact(&mut tail)?;

    let eocd_rel = find_eocd_offset(&tail, tail_start);
    let Some(eocd_rel) = eocd_rel else {
        return Ok(false);
    };
    let eocd = &tail[eocd_rel..];
    let eocd_offset = tail_start + eocd_rel as u64;

    let mut disk_number = u64::from(read_le_u16(eocd, 4));
    let mut cd_disk = u64::from(read_le_u16(eocd, 6));
    let mut disk_entries = u64::from(read_le_u16(eocd, 8));
    let mut total_entries = u64::from(read_le_u16(eocd, 10));
    let mut cd_size = u64::from(read_le_u32(eocd, 12));
    let mut cd_offset = u64::from(read_le_u32(eocd, 16));
    let mut cd_upper_bound = eocd_offset;

    let needs_zip64 = disk_number == u64::from(ZIP_U16_SENTINEL)
        || cd_disk == u64::from(ZIP_U16_SENTINEL)
        || disk_entries == u64::from(ZIP_U16_SENTINEL)
        || total_entries == u64::from(ZIP_U16_SENTINEL)
        || cd_size == u64::from(ZIP_U32_SENTINEL)
        || cd_offset == u64::from(ZIP_U32_SENTINEL);

    if needs_zip64 {
        if eocd_offset < ZIP64_LOCATOR_LEN as u64 {
            return Ok(false);
        }
        let locator_offset = eocd_offset - ZIP64_LOCATOR_LEN as u64;
        let mut locator = [0u8; ZIP64_LOCATOR_LEN];
        file.seek(SeekFrom::Start(locator_offset))?;
        if file.read_exact(&mut locator).is_err() || locator[0..4] != ZIP64_LOCATOR_SIG {
            return Ok(false);
        }
        let zip64_eocd_disk = read_le_u32(&locator, 4);
        let zip64_eocd_offset = read_le_u64(&locator, 8);
        let total_disks = read_le_u32(&locator, 16);
        if zip64_eocd_disk != 0
            || total_disks > 1
            || zip64_eocd_offset
                .checked_add(ZIP64_EOCD_MIN_LEN as u64)
                .is_none_or(|end| end > locator_offset)
        {
            return Ok(false);
        }

        let mut z64 = [0u8; ZIP64_EOCD_MIN_LEN];
        file.seek(SeekFrom::Start(zip64_eocd_offset))?;
        if file.read_exact(&mut z64).is_err() || z64[0..4] != ZIP64_EOCD_SIG {
            return Ok(false);
        }
        let record_size = read_le_u64(&z64, 4);
        if record_size < 44
            || zip64_eocd_offset
                .checked_add(12)
                .and_then(|o| o.checked_add(record_size))
                .is_none_or(|end| end > locator_offset)
        {
            return Ok(false);
        }

        disk_number = u64::from(read_le_u32(&z64, 16));
        cd_disk = u64::from(read_le_u32(&z64, 20));
        disk_entries = read_le_u64(&z64, 24);
        total_entries = read_le_u64(&z64, 32);
        cd_size = read_le_u64(&z64, 40);
        cd_offset = read_le_u64(&z64, 48);
        cd_upper_bound = zip64_eocd_offset;
    }

    if disk_number != 0
        || cd_disk != 0
        || disk_entries != total_entries
        || cd_size > MAX_CD_BYTES
        || total_entries > MAX_CD_ENTRIES
        || cd_offset
            .checked_add(cd_size)
            .is_none_or(|end| end > cd_upper_bound)
    {
        return Ok(false);
    }

    let mut cd = vec![0u8; cd_size as usize];
    file.seek(SeekFrom::Start(cd_offset))?;
    file.read_exact(&mut cd)?;

    let mut cursor = 0usize;
    for _ in 0..total_entries {
        let Some(header_end) = cursor
            .checked_add(ZIP_CD_FIXED_LEN)
            .filter(|&end| end <= cd.len())
        else {
            return Ok(false);
        };
        let header = &cd[cursor..header_end];
        if header[0..4] != ZIP_CD_SIG {
            return Ok(false);
        }

        let method = read_le_u16(header, 10);
        let raw_compressed_size = read_le_u32(header, 20);
        let raw_uncompressed_size = read_le_u32(header, 24);
        let name_len = usize::from(read_le_u16(header, 28));
        let extra_len = usize::from(read_le_u16(header, 30));
        let comment_len = usize::from(read_le_u16(header, 32));
        let raw_local_header_offset = read_le_u32(header, 42);

        let name_start = header_end;
        let Some(extra_start) = name_start.checked_add(name_len).filter(|&end| end <= cd.len())
        else {
            return Ok(false);
        };
        let Some(comment_start) = extra_start.checked_add(extra_len).filter(|&end| end <= cd.len())
        else {
            return Ok(false);
        };
        let Some(next_cursor) = comment_start
            .checked_add(comment_len)
            .filter(|&end| end <= cd.len())
        else {
            return Ok(false);
        };

        let name = String::from_utf8_lossy(&cd[name_start..extra_start]);
        let norm_cow = name.replace('\\', "/");
        let mut trimmed = norm_cow.as_str();
        while let Some(rest) = trimmed.strip_prefix('/').or_else(|| trimmed.strip_prefix("./")) {
            trimmed = rest;
        }

        if trimmed.eq_ignore_ascii_case("meta-inf/container.xml") {
            return Ok(true);
        }

        if trimmed == "mimetype" && method == 0 {
            let local_header_offset = if raw_local_header_offset == ZIP_U32_SENTINEL {
                resolve_zip64_local_header_offset(
                    &cd[extra_start..comment_start],
                    raw_uncompressed_size == ZIP_U32_SENTINEL,
                    raw_compressed_size == ZIP_U32_SENTINEL,
                )
            } else {
                Some(u64::from(raw_local_header_offset))
            };
            if let Some(lh_offset) = local_header_offset
                && lh_offset
                    .checked_add(ZIP_LFH_FIXED_LEN as u64)
                    .is_some_and(|end| end <= cd_offset)
            {
                let mut lfh = [0u8; ZIP_LFH_FIXED_LEN];
                file.seek(SeekFrom::Start(lh_offset))?;
                if file.read_exact(&mut lfh).is_ok() && lfh[0..4] == ZIP_LFH_SIG {
                    let lfh_name_len = u64::from(read_le_u16(&lfh, 26));
                    let lfh_extra_len = u64::from(read_le_u16(&lfh, 28));
                    if let Some(payload_offset) = lh_offset
                        .checked_add(ZIP_LFH_FIXED_LEN as u64)
                        .and_then(|o| o.checked_add(lfh_name_len))
                        .and_then(|o| o.checked_add(lfh_extra_len))
                        && compare_bytes_from_file(file, EPUB_MIMETYPE_VALUE, payload_offset)?
                    {
                        return Ok(true);
                    }
                }
            }
        }

        cursor = next_cursor;
    }

    Ok(false)
}

fn find_eocd_offset(tail: &[u8], tail_start: u64) -> Option<usize> {
    if tail.len() < ZIP_EOCD_MIN_LEN {
        return None;
    }
    for i in (0..=tail.len() - ZIP_EOCD_MIN_LEN).rev() {
        if tail[i..i + 4] == ZIP_EOCD_SIG {
            let comment_len = usize::from(read_le_u16(tail, i + 20));
            if i + ZIP_EOCD_MIN_LEN + comment_len == tail.len() {
                return Some(i);
            }
        }
    }
    // 容错匹配：允许 EOCD 之后附带少量尾随字节
    for i in (0..=tail.len() - ZIP_EOCD_MIN_LEN).rev() {
        if tail[i..i + 4] == ZIP_EOCD_SIG {
            let comment_len = usize::from(read_le_u16(tail, i + 20));
            if i + ZIP_EOCD_MIN_LEN + comment_len <= tail.len() {
                let disk_number = read_le_u16(tail, i + 4);
                let cd_disk = read_le_u16(tail, i + 6);
                let cd_size = read_le_u32(tail, i + 12);
                let cd_offset = read_le_u32(tail, i + 16);
                let is_z64_sentinel = disk_number == ZIP_U16_SENTINEL
                    || cd_disk == ZIP_U16_SENTINEL
                    || cd_size == ZIP_U32_SENTINEL
                    || cd_offset == ZIP_U32_SENTINEL;
                if is_z64_sentinel {
                    if i >= ZIP64_LOCATOR_LEN
                        && tail[i - ZIP64_LOCATOR_LEN..i - 16] == ZIP64_LOCATOR_SIG
                    {
                        return Some(i);
                    }
                } else if disk_number == 0
                    && cd_disk == 0
                    && u64::from(cd_offset)
                        .checked_add(u64::from(cd_size))
                        .is_some_and(|end| end <= tail_start + i as u64)
                {
                    return Some(i);
                }
            }
        }
    }
    None
}

fn resolve_zip64_local_header_offset(
    extra: &[u8],
    skip_uncompressed: bool,
    skip_compressed: bool,
) -> Option<u64> {
    let mut cursor = 0usize;
    while cursor + 4 <= extra.len() {
        let header_id = read_le_u16(extra, cursor);
        let field_len = usize::from(read_le_u16(extra, cursor + 2));
        let data_start = cursor + 4;
        let data_end = data_start.checked_add(field_len)?;
        if data_end > extra.len() {
            return None;
        }
        if header_id == ZIP64_EXTRA_HEADER_ID {
            let z64 = &extra[data_start..data_end];
            let offset_pos = (usize::from(skip_uncompressed) + usize::from(skip_compressed)) * 8;
            let end_pos = offset_pos.checked_add(8)?;
            if end_pos <= z64.len() {
                return Some(read_le_u64(z64, offset_pos));
            }
            return None;
        }
        cursor = data_end;
    }
    None
}

// -----------------------------------------------------------------------------
// Binary Read Helpers
// -----------------------------------------------------------------------------

fn compare_bytes_from_file(
    file: &mut (impl Read + Seek),
    expected: &[u8],
    offset: u64,
) -> io::Result<bool> {
    let mut buf = vec![0u8; expected.len()];
    file.seek(SeekFrom::Start(offset))?;
    match file.read_exact(&mut buf) {
        Ok(()) => Ok(buf == expected),
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(err) => Err(err),
    }
}

fn read_le_u16(buf: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([buf[offset], buf[offset + 1]])
}

fn read_le_u32(buf: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        buf[offset],
        buf[offset + 1],
        buf[offset + 2],
        buf[offset + 3],
    ])
}

fn read_le_u64(buf: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        buf[offset],
        buf[offset + 1],
        buf[offset + 2],
        buf[offset + 3],
        buf[offset + 4],
        buf[offset + 5],
        buf[offset + 6],
        buf[offset + 7],
    ])
}
