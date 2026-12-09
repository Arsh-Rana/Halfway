use crate::error::EngineError;
use crate::safety::compute_crc32;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use std::io::{Read, Write};
use storage::{JournalEntryMeta, Storage};

const LOCAL_FILE_HEADER_SIG: u32 = 0x0403_4b50;
const CENTRAL_DIR_HEADER_SIG: u32 = 0x0201_4b50;
const EOCD_SIG: u32 = 0x0605_4b50;
const ZIP64_EOCD_SIG: u32 = 0x0606_4b50;
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;

pub const METHOD_STORED: u16 = 0;
pub const METHOD_DEFLATE: u16 = 8;
pub const STREAM_THRESHOLD_BYTES: u64 = 16 * 1024 * 1024;
pub const STREAM_CHUNK_SIZE: usize = 1024 * 1024;

/// Streaming `std::io::Read` adapter over a bounded byte range in `Storage`,
/// reading in up to 1 MiB chunks.
pub struct StorageReader<'a> {
    storage: &'a dyn Storage,
    offset: u64,
    remaining: u64,
}

impl<'a> StorageReader<'a> {
    pub fn new(storage: &'a dyn Storage, offset: u64, len: u64) -> Self {
        Self {
            storage,
            offset,
            remaining: len,
        }
    }

    pub fn remaining(&self) -> u64 {
        self.remaining
    }
}

impl Read for StorageReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.remaining == 0 || buf.is_empty() {
            return Ok(0);
        }
        let to_read = buf
            .len()
            .min(STREAM_CHUNK_SIZE)
            .min(self.remaining as usize);
        let n = self
            .storage
            .read_at(&mut buf[..to_read], self.offset)
            .map_err(std::io::Error::other)?;
        self.offset += n as u64;
        self.remaining -= n as u64;
        Ok(n)
    }
}

/// Streaming `std::io::Write` adapter over `Storage` starting at `offset`,
/// tracking total `bytes_written`.
pub struct StorageWriter<'a> {
    storage: &'a mut dyn Storage,
    offset: u64,
    bytes_written: u64,
}

impl<'a> StorageWriter<'a> {
    pub fn new(storage: &'a mut dyn Storage, offset: u64) -> Self {
        Self {
            storage,
            offset,
            bytes_written: 0,
        }
    }

    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    pub fn current_offset(&self) -> u64 {
        self.offset
    }
}

impl Write for StorageWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = self
            .storage
            .write_at(buf, self.offset)
            .map_err(std::io::Error::other)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "Storage::write_at wrote 0 bytes",
            ));
        }
        self.offset += n as u64;
        self.bytes_written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct ZipEntryBuildInfo {
    pub name: String,
    pub compression_method: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
}

fn read_u16_le(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn read_u32_le(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn read_u64_le(b: &[u8]) -> u64 {
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// Parses ZIP Central Directory (supporting ZIP64 and UTF-8 names) from a `Storage`.
pub fn parse_central_directory(
    storage: &dyn Storage,
) -> Result<Vec<JournalEntryMeta>, EngineError> {
    let file_len = storage.len()?;
    if file_len < 22 {
        return Err(EngineError::InvalidArchive(
            "File too small to be a ZIP archive".into(),
        ));
    }

    // Search backwards for EOCD signature in up to last 65557 bytes (22 + max 65535 comment)
    let search_len = file_len.min(65557) as usize;
    let search_start = file_len - search_len as u64;
    let mut tail = vec![0u8; search_len];
    let read_bytes = storage.read_at(&mut tail, search_start)?;
    tail.truncate(read_bytes);

    let mut eocd_pos_in_tail = None;
    if tail.len() >= 22 {
        for i in (0..=tail.len() - 22).rev() {
            if read_u32_le(&tail[i..i + 4]) == EOCD_SIG {
                let comment_len = read_u16_le(&tail[i + 20..i + 22]) as usize;
                if i + 22 + comment_len == tail.len() {
                    eocd_pos_in_tail = Some(i);
                    break;
                }
            }
        }
    }

    let eocd_tail_idx = eocd_pos_in_tail.ok_or_else(|| {
        EngineError::InvalidArchive("ZIP End of Central Directory not found".into())
    })?;
    let eocd_offset = search_start + eocd_tail_idx as u64;
    let eocd = &tail[eocd_tail_idx..];

    let mut total_entries = read_u16_le(&eocd[10..12]) as u64;
    let mut cd_size = read_u32_le(&eocd[12..16]) as u64;
    let mut cd_offset = read_u32_le(&eocd[16..20]) as u64;

    // Check for ZIP64 EOCD Locator right before EOCD (20 bytes)
    if eocd_offset >= 20
        && (total_entries == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF)
    {
        let mut loc_buf = [0u8; 20];
        if storage.read_at(&mut loc_buf, eocd_offset - 20)? == 20
            && read_u32_le(&loc_buf[0..4]) == ZIP64_LOCATOR_SIG
        {
            let zip64_eocd_offset = read_u64_le(&loc_buf[8..16]);
            let mut z64 = [0u8; 56];
            if storage.read_at(&mut z64, zip64_eocd_offset)? == 56
                && read_u32_le(&z64[0..4]) == ZIP64_EOCD_SIG
            {
                total_entries = read_u64_le(&z64[32..40]);
                cd_size = read_u64_le(&z64[40..48]);
                cd_offset = read_u64_le(&z64[48..56]);
            }
        }
    }

    if cd_offset + cd_size > eocd_offset {
        return Err(EngineError::InvalidArchive(
            "Central directory extends past EOCD".into(),
        ));
    }

    let mut cd_buf = vec![0u8; cd_size as usize];
    let n = storage.read_at(&mut cd_buf, cd_offset)?;
    if n < cd_buf.len() {
        return Err(EngineError::InvalidArchive(
            "Truncated central directory".into(),
        ));
    }

    let mut entries = Vec::with_capacity(total_entries as usize);
    let mut cursor = 0usize;
    let mut idx = 0usize;

    while cursor + 46 <= cd_buf.len() {
        let sig = read_u32_le(&cd_buf[cursor..cursor + 4]);
        if sig != CENTRAL_DIR_HEADER_SIG {
            return Err(EngineError::InvalidArchive(format!(
                "Invalid CD header signature at cursor {}: 0x{:08X}",
                cursor, sig
            )));
        }

        let flags = read_u16_le(&cd_buf[cursor + 8..cursor + 10]);
        if (flags & 0x0001) != 0 {
            return Err(EngineError::PasswordRequired);
        }

        let compression_method = read_u16_le(&cd_buf[cursor + 10..cursor + 12]);
        let crc32 = read_u32_le(&cd_buf[cursor + 16..cursor + 20]);
        let mut compressed_size = read_u32_le(&cd_buf[cursor + 20..cursor + 24]) as u64;
        let mut uncompressed_size = read_u32_le(&cd_buf[cursor + 24..cursor + 28]) as u64;
        let name_len = read_u16_le(&cd_buf[cursor + 28..cursor + 30]) as usize;
        let extra_len = read_u16_le(&cd_buf[cursor + 30..cursor + 32]) as usize;
        let comment_len = read_u16_le(&cd_buf[cursor + 32..cursor + 34]) as usize;
        let mut header_offset = read_u32_le(&cd_buf[cursor + 42..cursor + 46]) as u64;

        let name_start = cursor + 46;
        let extra_start = name_start + name_len;
        let next_cursor = extra_start + extra_len + comment_len;
        if next_cursor > cd_buf.len() {
            return Err(EngineError::InvalidArchive(
                "CD entry exceeds central directory bounds".into(),
            ));
        }

        let name_bytes = &cd_buf[name_start..extra_start];
        let name = if (flags & (1 << 11)) != 0 {
            String::from_utf8(name_bytes.to_vec())
                .map_err(|_| EngineError::InvalidArchive("Invalid UTF-8 entry name".into()))?
        } else {
            String::from_utf8_lossy(name_bytes).into_owned()
        };

        // Parse ZIP64 extra field (tag 0x0001) if needed
        let extra_slice = &cd_buf[extra_start..extra_start + extra_len];
        let mut ex_pos = 0;
        while ex_pos + 4 <= extra_slice.len() {
            let tag = read_u16_le(&extra_slice[ex_pos..ex_pos + 2]);
            let sz = read_u16_le(&extra_slice[ex_pos + 2..ex_pos + 4]) as usize;
            if ex_pos + 4 + sz > extra_slice.len() {
                break;
            }
            if tag == 0x0001 {
                let mut field_off = ex_pos + 4;
                if uncompressed_size == 0xFFFF_FFFF && field_off + 8 <= ex_pos + 4 + sz {
                    uncompressed_size = read_u64_le(&extra_slice[field_off..field_off + 8]);
                    field_off += 8;
                }
                if compressed_size == 0xFFFF_FFFF && field_off + 8 <= ex_pos + 4 + sz {
                    compressed_size = read_u64_le(&extra_slice[field_off..field_off + 8]);
                    field_off += 8;
                }
                if header_offset == 0xFFFF_FFFF && field_off + 8 <= ex_pos + 4 + sz {
                    header_offset = read_u64_le(&extra_slice[field_off..field_off + 8]);
                }
            }
            ex_pos += 4 + sz;
        }

        entries.push(JournalEntryMeta {
            index: idx,
            name,
            header_offset,
            data_offset: 0, // Resolved when reading local file header
            compressed_size,
            uncompressed_size,
            crc32,
            sha256: None,
            compression_method,
        });

        idx += 1;
        cursor = next_cursor;
    }

    Ok(entries)
}

/// Reads the Local File Header at `header_offset` to find the exact payload offset.
pub fn resolve_local_data_offset(
    storage: &dyn Storage,
    header_offset: u64,
) -> Result<u64, EngineError> {
    let mut lfh = [0u8; 30];
    let n = storage.read_at(&mut lfh, header_offset)?;
    if n < 30 {
        return Err(EngineError::InvalidArchive(
            "Truncated local file header".into(),
        ));
    }
    if read_u32_le(&lfh[0..4]) != LOCAL_FILE_HEADER_SIG {
        return Err(EngineError::InvalidArchive(format!(
            "Invalid local file header signature at offset {}",
            header_offset
        )));
    }
    let name_len = read_u16_le(&lfh[26..28]) as u64;
    let extra_len = read_u16_le(&lfh[28..30]) as u64;
    Ok(header_offset + 30 + name_len + extra_len)
}

/// Decodes raw payload bytes according to compression method (0 = Stored, 8 = Deflate)
/// enforcing a maximum uncompressed size cap to protect against zip bombs.
pub fn decode_entry_payload(
    raw: &[u8],
    method: u16,
    expected_uncompressed_size: u64,
    max_allowed_bytes: u64,
) -> Result<Vec<u8>, EngineError> {
    if expected_uncompressed_size > max_allowed_bytes {
        return Err(EngineError::ZipBomb(format!(
            "Entry uncompressed size {} exceeds allowed max {}",
            expected_uncompressed_size, max_allowed_bytes
        )));
    }

    match method {
        METHOD_STORED => {
            if raw.len() as u64 != expected_uncompressed_size {
                return Err(EngineError::InvalidArchive(format!(
                    "Stored entry size mismatch: expected {}, got {}",
                    expected_uncompressed_size,
                    raw.len()
                )));
            }
            Ok(raw.to_vec())
        }
        METHOD_DEFLATE => {
            let mut decoder = DeflateDecoder::new(raw);
            let mut out =
                Vec::with_capacity(expected_uncompressed_size.min(16 * 1024 * 1024) as usize);
            let mut chunk = [0u8; 8192];
            loop {
                let n = decoder.read(&mut chunk).map_err(|e| {
                    EngineError::InvalidArchive(format!("Deflate decompression failed: {}", e))
                })?;
                if n == 0 {
                    break;
                }
                if out.len() as u64 + n as u64 > max_allowed_bytes {
                    return Err(EngineError::ZipBomb(
                        "Decompressed stream exceeded limit".into(),
                    ));
                }
                out.extend_from_slice(&chunk[..n]);
            }
            if out.len() as u64 != expected_uncompressed_size {
                return Err(EngineError::InvalidArchive(format!(
                    "Deflate output size mismatch: expected {}, got {}",
                    expected_uncompressed_size,
                    out.len()
                )));
            }
            Ok(out)
        }
        other => Err(EngineError::UnsupportedMethod(other)),
    }
}

pub fn encode_deflate(data: &[u8], level: u32) -> Result<Vec<u8>, EngineError> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(level));
    encoder.write_all(data)?;
    Ok(encoder.finish()?)
}

/// Serializes a Local File Header + payload bytes for an entry.
pub fn build_local_header_and_payload(
    name: &str,
    method: u16,
    crc32: u32,
    compressed_data: &[u8],
    uncompressed_size: u64,
) -> Vec<u8> {
    let name_bytes = name.as_bytes();
    let mut use_zip64 = false;
    let comp32 = if compressed_data.len() as u64 >= 0xFFFF_FFFF {
        use_zip64 = true;
        0xFFFF_FFFFu32
    } else {
        compressed_data.len() as u32
    };
    let uncomp32 = if uncompressed_size >= 0xFFFF_FFFF {
        use_zip64 = true;
        0xFFFF_FFFFu32
    } else {
        uncompressed_size as u32
    };

    let extra_len: u16 = if use_zip64 { 20 } else { 0 };
    let mut buf =
        Vec::with_capacity(30 + name_bytes.len() + extra_len as usize + compressed_data.len());

    buf.extend_from_slice(&LOCAL_FILE_HEADER_SIG.to_le_bytes());
    buf.extend_from_slice(&(if use_zip64 { 45u16 } else { 20u16 }).to_le_bytes()); // version needed
    buf.extend_from_slice(&(1u16 << 11).to_le_bytes()); // UTF-8 flag
    buf.extend_from_slice(&method.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes()); // mod time
    buf.extend_from_slice(&0x5421u16.to_le_bytes()); // mod date
    buf.extend_from_slice(&crc32.to_le_bytes());
    buf.extend_from_slice(&comp32.to_le_bytes());
    buf.extend_from_slice(&uncomp32.to_le_bytes());
    buf.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    buf.extend_from_slice(&extra_len.to_le_bytes());
    buf.extend_from_slice(name_bytes);

    if use_zip64 {
        buf.extend_from_slice(&0x0001u16.to_le_bytes());
        buf.extend_from_slice(&16u16.to_le_bytes());
        buf.extend_from_slice(&uncompressed_size.to_le_bytes());
        buf.extend_from_slice(&(compressed_data.len() as u64).to_le_bytes());
    }

    buf.extend_from_slice(compressed_data);
    buf
}

/// Writes a Local File Header placeholder at `header_offset` and returns the
/// payload data offset immediately following the header.
/// Always reserves a 20-byte ZIP64 extra field when `uncompressed_size >= 0xFFFF_FFFF`
/// so patching `compressed_size` later never shifts offsets.
pub fn write_local_header_placeholder(
    storage: &mut dyn Storage,
    header_offset: u64,
    name: &str,
    method: u16,
    crc32: u32,
    uncompressed_size: u64,
) -> Result<u64, EngineError> {
    let name_bytes = name.as_bytes();
    let use_zip64 = uncompressed_size >= 0xFFFF_FFFF;
    let comp32 = if use_zip64 { 0xFFFF_FFFFu32 } else { 0u32 };
    let uncomp32 = if use_zip64 {
        0xFFFF_FFFFu32
    } else {
        uncompressed_size as u32
    };

    let extra_len: u16 = if use_zip64 { 20 } else { 0 };
    let mut buf = Vec::with_capacity(30 + name_bytes.len() + extra_len as usize);

    buf.extend_from_slice(&LOCAL_FILE_HEADER_SIG.to_le_bytes());
    buf.extend_from_slice(&(if use_zip64 { 45u16 } else { 20u16 }).to_le_bytes());
    buf.extend_from_slice(&(1u16 << 11).to_le_bytes()); // UTF-8 flag
    buf.extend_from_slice(&method.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes()); // mod time
    buf.extend_from_slice(&0x5421u16.to_le_bytes()); // mod date
    buf.extend_from_slice(&crc32.to_le_bytes());
    buf.extend_from_slice(&comp32.to_le_bytes());
    buf.extend_from_slice(&uncomp32.to_le_bytes());
    buf.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    buf.extend_from_slice(&extra_len.to_le_bytes());
    buf.extend_from_slice(name_bytes);

    if use_zip64 {
        buf.extend_from_slice(&0x0001u16.to_le_bytes());
        buf.extend_from_slice(&16u16.to_le_bytes());
        buf.extend_from_slice(&uncompressed_size.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes()); // placeholder compressed_size
    }

    let n = storage.write_at(&buf, header_offset)?;
    if n < buf.len() {
        return Err(EngineError::InvalidArchive(
            "Short write while writing local file header placeholder".into(),
        ));
    }
    Ok(header_offset + buf.len() as u64)
}

/// Patches `compressed_size` in a Local File Header previously written by
/// `write_local_header_placeholder`.
pub fn patch_local_header_sizes(
    storage: &mut dyn Storage,
    header_offset: u64,
    name_len: usize,
    compressed_size: u64,
    uncompressed_size: u64,
) -> Result<(), EngineError> {
    if uncompressed_size >= 0xFFFF_FFFF {
        let z64_comp_offset = header_offset + 30 + name_len as u64 + 12;
        let bytes = compressed_size.to_le_bytes();
        let n = storage.write_at(&bytes, z64_comp_offset)?;
        if n < bytes.len() {
            return Err(EngineError::InvalidArchive(
                "Short write while patching ZIP64 compressed size".into(),
            ));
        }
    } else {
        if compressed_size >= 0xFFFF_FFFF {
            return Err(EngineError::InvalidArchive(
                "Compressed size exceeds 4 GiB without ZIP64 extra field".into(),
            ));
        }
        let bytes = (compressed_size as u32).to_le_bytes();
        let n = storage.write_at(&bytes, header_offset + 18)?;
        if n < bytes.len() {
            return Err(EngineError::InvalidArchive(
                "Short write while patching compressed size".into(),
            ));
        }
    }
    Ok(())
}

/// Builds the Central Directory + EOCD (and ZIP64 EOCD if needed) for a list of entries.
pub fn build_central_directory_and_eocd(entries: &[ZipEntryBuildInfo], cd_offset: u64) -> Vec<u8> {
    let mut cd = Vec::new();

    for e in entries {
        let name_bytes = e.name.as_bytes();
        let mut z64_fields = Vec::new();
        let uncomp32 = if e.uncompressed_size >= 0xFFFF_FFFF {
            z64_fields.extend_from_slice(&e.uncompressed_size.to_le_bytes());
            0xFFFF_FFFFu32
        } else {
            e.uncompressed_size as u32
        };
        let comp32 = if e.compressed_size >= 0xFFFF_FFFF {
            z64_fields.extend_from_slice(&e.compressed_size.to_le_bytes());
            0xFFFF_FFFFu32
        } else {
            e.compressed_size as u32
        };
        let off32 = if e.local_header_offset >= 0xFFFF_FFFF {
            z64_fields.extend_from_slice(&e.local_header_offset.to_le_bytes());
            0xFFFF_FFFFu32
        } else {
            e.local_header_offset as u32
        };

        let mut extra = Vec::new();
        if !z64_fields.is_empty() {
            extra.extend_from_slice(&0x0001u16.to_le_bytes());
            extra.extend_from_slice(&(z64_fields.len() as u16).to_le_bytes());
            extra.extend_from_slice(&z64_fields);
        }

        cd.extend_from_slice(&CENTRAL_DIR_HEADER_SIG.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes()); // version made by
        cd.extend_from_slice(&(if extra.is_empty() { 20u16 } else { 45u16 }).to_le_bytes());
        cd.extend_from_slice(&(1u16 << 11).to_le_bytes()); // UTF-8
        cd.extend_from_slice(&e.compression_method.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // mod time
        cd.extend_from_slice(&0x5421u16.to_le_bytes()); // mod date
        cd.extend_from_slice(&e.crc32.to_le_bytes());
        cd.extend_from_slice(&comp32.to_le_bytes());
        cd.extend_from_slice(&uncomp32.to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0u16.to_le_bytes()); // disk number start
        cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        cd.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        cd.extend_from_slice(&off32.to_le_bytes());
        cd.extend_from_slice(name_bytes);
        cd.extend_from_slice(&extra);
    }

    let cd_size = cd.len() as u64;
    let total_entries = entries.len() as u64;
    let needs_zip64 = total_entries >= 0xFFFF || cd_size >= 0xFFFF_FFFF || cd_offset >= 0xFFFF_FFFF;

    if needs_zip64 {
        let zip64_eocd_offset = cd_offset + cd_size;
        cd.extend_from_slice(&ZIP64_EOCD_SIG.to_le_bytes());
        cd.extend_from_slice(&44u64.to_le_bytes());
        cd.extend_from_slice(&45u16.to_le_bytes());
        cd.extend_from_slice(&45u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&total_entries.to_le_bytes());
        cd.extend_from_slice(&total_entries.to_le_bytes());
        cd.extend_from_slice(&cd_size.to_le_bytes());
        cd.extend_from_slice(&cd_offset.to_le_bytes());

        // ZIP64 Locator
        cd.extend_from_slice(&ZIP64_LOCATOR_SIG.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&zip64_eocd_offset.to_le_bytes());
        cd.extend_from_slice(&1u32.to_le_bytes());
    }

    let count16 = if total_entries >= 0xFFFF {
        0xFFFFu16
    } else {
        total_entries as u16
    };
    let size32 = if cd_size >= 0xFFFF_FFFF {
        0xFFFF_FFFFu32
    } else {
        cd_size as u32
    };
    let off32 = if cd_offset >= 0xFFFF_FFFF {
        0xFFFF_FFFFu32
    } else {
        cd_offset as u32
    };

    cd.extend_from_slice(&EOCD_SIG.to_le_bytes());
    cd.extend_from_slice(&0u16.to_le_bytes()); // disk
    cd.extend_from_slice(&0u16.to_le_bytes()); // cd disk
    cd.extend_from_slice(&count16.to_le_bytes());
    cd.extend_from_slice(&count16.to_le_bytes());
    cd.extend_from_slice(&size32.to_le_bytes());
    cd.extend_from_slice(&off32.to_le_bytes());
    cd.extend_from_slice(&0u16.to_le_bytes()); // comment len

    cd
}

/// Salvages valid entries from a damaged ZIP archive by scanning for Local File Headers.
pub fn salvage_local_headers(storage: &dyn Storage) -> Result<Vec<JournalEntryMeta>, EngineError> {
    let file_len = storage.len()?;
    let mut data = vec![0u8; file_len as usize];
    let n = storage.read_at(&mut data, 0)?;
    data.truncate(n);

    let mut salvaged = Vec::new();
    let mut pos = 0usize;
    let mut idx = 0usize;

    while pos + 30 <= data.len() {
        if read_u32_le(&data[pos..pos + 4]) == LOCAL_FILE_HEADER_SIG {
            let flags = read_u16_le(&data[pos + 6..pos + 8]);
            let method = read_u16_le(&data[pos + 8..pos + 10]);
            let crc32 = read_u32_le(&data[pos + 14..pos + 18]);
            let comp_size = read_u32_le(&data[pos + 18..pos + 22]) as u64;
            let uncomp_size = read_u32_le(&data[pos + 22..pos + 26]) as u64;
            let name_len = read_u16_le(&data[pos + 26..pos + 28]) as usize;
            let extra_len = read_u16_le(&data[pos + 28..pos + 30]) as usize;

            let data_off = pos + 30 + name_len + extra_len;
            if (flags & 0x0001) == 0
                && (method == METHOD_STORED || method == METHOD_DEFLATE)
                && data_off + (comp_size as usize) <= data.len()
            {
                let name =
                    String::from_utf8_lossy(&data[pos + 30..pos + 30 + name_len]).into_owned();
                let raw = &data[data_off..data_off + (comp_size as usize)];
                if let Ok(decoded) =
                    decode_entry_payload(raw, method, uncomp_size, 512 * 1024 * 1024)
                {
                    if compute_crc32(&decoded) == crc32 {
                        salvaged.push(JournalEntryMeta {
                            index: idx,
                            name,
                            header_offset: pos as u64,
                            data_offset: data_off as u64,
                            compressed_size: comp_size,
                            uncompressed_size: uncomp_size,
                            crc32,
                            sha256: None,
                            compression_method: method,
                        });
                        idx += 1;
                        pos = data_off + (comp_size as usize);
                        continue;
                    }
                }
            }
        }
        pos += 1;
    }

    Ok(salvaged)
}
