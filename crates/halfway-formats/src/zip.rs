//! Read-only ZIP (stored + deflate) format reader for Halfway M1.

use crate::{ArchiveEntry, DecodeCheck, ExtractUnit, FormatError, FreeGranularity, ReadFormat};
use crc32fast::Hasher;
use flate2::read::DeflateDecoder;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const EOCD_SIG: u32 = 0x0605_4b50;
const CD_SIG: u32 = 0x0201_4b50;
const LFH_SIG: u32 = 0x0403_4b50;
const CHUNK_SIZE: usize = 1024 * 1024; // 1 MiB bounded streaming buffer

#[derive(Debug)]
pub struct ZipFormat {
    archive_size: u64,
    cd_offset: u64,
    units: Vec<ExtractUnit>,
}

impl ZipFormat {
    pub fn looks_like_zip(file: &mut File) -> Result<bool, FormatError> {
        let len = file.metadata()?.len();
        if len < 22 {
            return Ok(false);
        }
        Ok(find_eocd(file, len).is_ok())
    }

    pub fn open(path: &Path) -> Result<Self, FormatError> {
        let mut file = File::open(path)?;
        let archive_size = file.metadata()?.len();
        let eocd = find_eocd(&mut file, archive_size)?;

        if eocd.disk_number != 0 || eocd.cd_start_disk != 0 || eocd.entries_on_disk != eocd.total_entries {
            return Err(FormatError::Corruption(
                "Multi-disk split ZIP is not supported in M1".into(),
            ));
        }

        let cd_offset = u64::from(eocd.cd_offset);
        let cd_size = u64::from(eocd.cd_size);
        let cd_end = cd_offset
            .checked_add(cd_size)
            .ok_or_else(|| FormatError::Corruption("Central Directory offset overflow".into()))?;
        if cd_end > eocd.eocd_offset {
            return Err(FormatError::Corruption(
                "Central Directory extends past EOCD".into(),
            ));
        }

        file.seek(SeekFrom::Start(cd_offset))?;
        let cd_len_usize = usize::try_from(cd_size)
            .map_err(|_| FormatError::Corruption("Central Directory size overflow".into()))?;
        let mut cd_buf = vec![0u8; cd_len_usize];
        file.read_exact(&mut cd_buf)?;

        let mut units = Vec::with_capacity(usize::from(eocd.total_entries));
        let mut pos: usize = 0;

        for idx in 0..u64::from(eocd.total_entries) {
            if pos + 46 > cd_buf.len() {
                return Err(FormatError::Corruption(
                    "Truncated Central Directory entry".into(),
                ));
            }
            let sig = read_u32(&cd_buf[pos..pos + 4]);
            if sig != CD_SIG {
                return Err(FormatError::Corruption(format!(
                    "Bad Central Directory signature at byte {pos}: 0x{sig:08x}"
                )));
            }
            let flags = read_u16(&cd_buf[pos + 8..pos + 10]);
            if (flags & 0x0001) != 0 {
                return Err(FormatError::EncryptedUnsupported);
            }
            let method = read_u16(&cd_buf[pos + 10..pos + 12]);
            let crc32 = read_u32(&cd_buf[pos + 16..pos + 20]);
            let comp_size = u64::from(read_u32(&cd_buf[pos + 20..pos + 24]));
            let uncomp_size = u64::from(read_u32(&cd_buf[pos + 24..pos + 28]));
            let fname_len = usize::from(read_u16(&cd_buf[pos + 28..pos + 30]));
            let extra_len = usize::from(read_u16(&cd_buf[pos + 30..pos + 32]));
            let comment_len = usize::from(read_u16(&cd_buf[pos + 32..pos + 34]));
            let ext_attrs = read_u32(&cd_buf[pos + 38..pos + 42]);
            let lfh_offset = u64::from(read_u32(&cd_buf[pos + 42..pos + 46]));

            let rec_len = 46usize
                .checked_add(fname_len)
                .and_then(|v| v.checked_add(extra_len))
                .and_then(|v| v.checked_add(comment_len))
                .ok_or_else(|| FormatError::Corruption("CD record length overflow".into()))?;
            if pos + rec_len > cd_buf.len() {
                return Err(FormatError::Corruption(
                    "CD variable fields extend past Central Directory".into(),
                ));
            }

            let name_bytes = &cd_buf[pos + 46..pos + 46 + fname_len];
            let name = String::from_utf8(name_bytes.to_vec())
                .map_err(|_| FormatError::Corruption("Entry path is not valid UTF-8".into()))?;
            let raw_cd_record = cd_buf[pos..pos + rec_len].to_vec();
            pos += rec_len;

            if lfh_offset >= cd_offset {
                return Err(FormatError::Corruption(format!(
                    "Local file header offset {lfh_offset} >= CD offset {cd_offset}"
                )));
            }

            // Read Local File Header to determine exact data offset
            file.seek(SeekFrom::Start(lfh_offset))?;
            let mut lfh = [0u8; 30];
            file.read_exact(&mut lfh)?;
            if read_u32(&lfh[0..4]) != LFH_SIG {
                return Err(FormatError::Corruption(format!(
                    "Bad local file header signature at {lfh_offset}"
                )));
            }
            let lfh_fname_len = u64::from(read_u16(&lfh[26..28]));
            let lfh_extra_len = u64::from(read_u16(&lfh[28..30]));
            let data_offset = lfh_offset
                .checked_add(30)
                .and_then(|v| v.checked_add(lfh_fname_len))
                .and_then(|v| v.checked_add(lfh_extra_len))
                .ok_or_else(|| FormatError::Corruption("Local data offset overflow".into()))?;
            let data_end = data_offset
                .checked_add(comp_size)
                .ok_or_else(|| FormatError::Corruption("Data end offset overflow".into()))?;
            if data_end > cd_offset {
                return Err(FormatError::Corruption(format!(
                    "Entry '{name}' data end {data_end} extends past CD {cd_offset}"
                )));
            }

            let unix_mode = ext_attrs >> 16;
            let is_symlink = (unix_mode & 0o170_000) == 0o120_000;
            let is_dir = name.ends_with('/') && !is_symlink;
            let span_len = data_end - lfh_offset;

            let entry = ArchiveEntry {
                id: idx,
                path: name,
                compressed_size: comp_size,
                uncompressed_size: uncomp_size,
                crc32,
                method,
                is_dir,
                is_symlink,
                unix_mode,
                local_header_offset: lfh_offset,
                data_offset,
                span_len,
                raw_cd_record,
            };

            units.push(ExtractUnit {
                unit_id: idx,
                start_offset: lfh_offset,
                end_offset: data_end,
                entry,
            });
        }

        // Sort units ascending by start_offset so reverse iteration truncates strictly monotonically.
        units.sort_by_key(|u| u.start_offset);

        Ok(Self {
            archive_size,
            cd_offset,
            units,
        })
    }
}

impl ReadFormat for ZipFormat {
    fn format_name(&self) -> &'static str {
        "zip"
    }

    fn archive_size(&self) -> u64 {
        self.archive_size
    }

    fn free_granularity(&self) -> FreeGranularity {
        FreeGranularity::ReverseTruncate
    }

    fn entry_count(&self) -> u64 {
        self.units.len() as u64
    }

    fn index_offset(&self) -> u64 {
        self.cd_offset
    }

    fn units(&self) -> &[ExtractUnit] {
        &self.units
    }

    fn decode_unit(
        &self,
        file: &mut File,
        unit: &ExtractUnit,
        password: Option<&[u8]>,
        sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<DecodeCheck, FormatError> {
        decode_zip_unit(file, unit, password, sink)
    }
}

pub fn decode_zip_unit(
    file: &mut File,
    unit: &ExtractUnit,
    _password: Option<&[u8]>,
    sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> Result<DecodeCheck, FormatError> {
        let entry = &unit.entry;
        file.seek(SeekFrom::Start(entry.data_offset))?;
        let limited = file.take(entry.compressed_size);

        let mut hasher = Hasher::new();
        let mut bytes_written: u64 = 0;
        let mut buf = vec![0u8; CHUNK_SIZE];

        match entry.method {
            0 => {
                // Stored
                let mut reader = limited;
                loop {
                    let n = reader.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    hasher.update(&buf[..n]);
                    sink(&buf[..n])?;
                    bytes_written = bytes_written
                        .checked_add(n as u64)
                        .ok_or_else(|| FormatError::Corruption("Written byte count overflow".into()))?;
                }
            }
            8 => {
                // Deflate
                let mut decoder = DeflateDecoder::new(limited);
                loop {
                    let n = decoder.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    hasher.update(&buf[..n]);
                    sink(&buf[..n])?;
                    bytes_written = bytes_written
                        .checked_add(n as u64)
                        .ok_or_else(|| FormatError::Corruption("Written byte count overflow".into()))?;
                }
            }
            other => return Err(FormatError::UnsupportedMethod(other)),
        }

        let crc32_computed = hasher.finalize();
        if bytes_written != entry.uncompressed_size {
            return Err(FormatError::Corruption(format!(
                "Size mismatch for '{}': expected {}, decoded {}",
                entry.path, entry.uncompressed_size, bytes_written
            )));
        }
        if crc32_computed != entry.crc32 {
            return Err(FormatError::Corruption(format!(
                "CRC32 mismatch for '{}': expected 0x{:08x}, got 0x{:08x}",
                entry.path, entry.crc32, crc32_computed
            )));
        }

        Ok(DecodeCheck {
            bytes_written,
            crc32_computed,
            crc32_expected: entry.crc32,
        })
}

struct Eocd {
    eocd_offset: u64,
    disk_number: u16,
    cd_start_disk: u16,
    entries_on_disk: u16,
    total_entries: u16,
    cd_size: u32,
    cd_offset: u32,
}

fn find_eocd(file: &mut File, len: u64) -> Result<Eocd, FormatError> {
    if len < 22 {
        return Err(FormatError::Corruption("File too small for ZIP EOCD".into()));
    }
    let search_len = len.min(65_535 + 22) as usize;
    let start = len - search_len as u64;
    file.seek(SeekFrom::Start(start))?;
    let mut tail = vec![0u8; search_len];
    file.read_exact(&mut tail)?;

    let mut i = tail.len() - 22;
    loop {
        if read_u32(&tail[i..i + 4]) == EOCD_SIG {
            let comment_len = usize::from(read_u16(&tail[i + 20..i + 22]));
            if i + 22 + comment_len == tail.len() {
                return Ok(Eocd {
                    eocd_offset: start + i as u64,
                    disk_number: read_u16(&tail[i + 4..i + 6]),
                    cd_start_disk: read_u16(&tail[i + 6..i + 8]),
                    entries_on_disk: read_u16(&tail[i + 8..i + 10]),
                    total_entries: read_u16(&tail[i + 10..i + 12]),
                    cd_size: read_u32(&tail[i + 12..i + 16]),
                    cd_offset: read_u32(&tail[i + 16..i + 20]),
                });
            }
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }

    Err(FormatError::Corruption("ZIP EOCD signature not found".into()))
}

fn read_u16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn read_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
