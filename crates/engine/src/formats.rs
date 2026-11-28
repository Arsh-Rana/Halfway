use crate::error::EngineError;
use serde::{Deserialize, Serialize};
use storage::Storage;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpaceFreeStrategy {
    ReverseTruncate,
    HolePunching,
    DeleteVolumes,
    SafeOnly,
    RepairOnly,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormatCapabilities {
    pub can_extract: bool,
    pub can_create: bool,
    pub space_free_strategy: SpaceFreeStrategy,
    pub requires_sandboxed_worker: bool,
    pub security_warning: Option<String>,
    pub notes: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArchiveFormat {
    Fold,
    Zip,
    Zipx,
    SevenZ,
    Rar,
    RarRecoveryVolume, // .rev
    TarGz,
    TarZst,
    Cab,
    Lzh,
    Arj,
    Arc,
    Zoo,
    GamePak,
    Sit,
    Sitx,
    Ace,
    Pea,
    Dar,
    Wim,
    Uha,
    Unknown,
}

impl ArchiveFormat {
    pub fn capabilities(&self) -> FormatCapabilities {
        match self {
            ArchiveFormat::Fold => FormatCapabilities {
                can_extract: true,
                can_create: true,
                space_free_strategy: SpaceFreeStrategy::ReverseTruncate,
                requires_sandboxed_worker: false,
                security_warning: None,
                notes: "Native Fold format: seekable Zstd frames, Reed-Solomon recovery, optional AES-256-GCM".into(),
            },
            ArchiveFormat::Zip => FormatCapabilities {
                can_extract: true,
                can_create: true,
                space_free_strategy: SpaceFreeStrategy::ReverseTruncate,
                requires_sandboxed_worker: false,
                security_warning: None,
                notes: "Native Rust core (Stored + Deflate + ZIP64 + UTF-8)".into(),
            },
            ArchiveFormat::Zipx => FormatCapabilities {
                can_extract: true,
                can_create: false,
                space_free_strategy: SpaceFreeStrategy::ReverseTruncate,
                requires_sandboxed_worker: true,
                security_warning: None,
                notes: "Partial: LZMA/BZip2/XZ/Zstd supported; JPEG/WavPack reported per-entry".into(),
            },
            ArchiveFormat::SevenZ => FormatCapabilities {
                can_extract: true,
                can_create: true,
                space_free_strategy: SpaceFreeStrategy::HolePunching,
                requires_sandboxed_worker: true,
                security_warning: None,
                notes: "Solid blocks freed via hole punching".into(),
            },
            ArchiveFormat::Rar => FormatCapabilities {
                can_extract: true,
                can_create: false,
                space_free_strategy: SpaceFreeStrategy::HolePunching,
                requires_sandboxed_worker: true,
                security_warning: None,
                notes: "RAR creation not possible (closed format). Volumes (.r00) delete consumed slices".into(),
            },
            ArchiveFormat::RarRecoveryVolume => FormatCapabilities {
                can_extract: false,
                can_create: false,
                space_free_strategy: SpaceFreeStrategy::RepairOnly,
                requires_sandboxed_worker: true,
                security_warning: None,
                notes: "Recovery volume (.rev), used to repair missing RAR volumes".into(),
            },
            ArchiveFormat::TarGz | ArchiveFormat::TarZst => FormatCapabilities {
                can_extract: true,
                can_create: true,
                space_free_strategy: SpaceFreeStrategy::HolePunching,
                requires_sandboxed_worker: false,
                security_warning: None,
                notes: "Sequential stream; space freed via hole punching".into(),
            },
            ArchiveFormat::Cab => FormatCapabilities {
                can_extract: true,
                can_create: false,
                space_free_strategy: SpaceFreeStrategy::ReverseTruncate,
                requires_sandboxed_worker: true,
                security_warning: None,
                notes: "Reverse truncate per folder".into(),
            },
            ArchiveFormat::Lzh => FormatCapabilities {
                can_extract: true,
                can_create: false,
                space_free_strategy: SpaceFreeStrategy::ReverseTruncate,
                requires_sandboxed_worker: true,
                security_warning: None,
                notes: "Reverse truncate after header scan".into(),
            },
            ArchiveFormat::Arj | ArchiveFormat::Arc | ArchiveFormat::Zoo | ArchiveFormat::GamePak => {
                FormatCapabilities {
                    can_extract: true,
                    can_create: false,
                    space_free_strategy: SpaceFreeStrategy::SafeOnly,
                    requires_sandboxed_worker: true,
                    security_warning: Some("Legacy parser: restricted to Safe mode inside sandboxed worker".into()),
                    notes: "Header-detected legacy format".into(),
                }
            }
            ArchiveFormat::Ace => FormatCapabilities {
                can_extract: true,
                can_create: false,
                space_free_strategy: SpaceFreeStrategy::SafeOnly,
                requires_sandboxed_worker: true,
                security_warning: Some("ACE has a history of path-traversal CVEs; Safe-only + sandboxed".into()),
                notes: "Best-effort sandboxed extraction".into(),
            },
            ArchiveFormat::Sit | ArchiveFormat::Sitx | ArchiveFormat::Pea => FormatCapabilities {
                can_extract: true,
                can_create: false,
                space_free_strategy: SpaceFreeStrategy::SafeOnly,
                requires_sandboxed_worker: true,
                security_warning: Some("Proprietary/legacy format: Safe-only + sandboxed".into()),
                notes: "Best-effort extraction".into(),
            },
            ArchiveFormat::Dar => FormatCapabilities {
                can_extract: true,
                can_create: false,
                space_free_strategy: SpaceFreeStrategy::DeleteVolumes,
                requires_sandboxed_worker: true,
                security_warning: Some("Requires libdar (GPL)".into()),
                notes: "Deletes each slice once consumed".into(),
            },
            ArchiveFormat::Wim => FormatCapabilities {
                can_extract: true,
                can_create: false,
                space_free_strategy: SpaceFreeStrategy::HolePunching,
                requires_sandboxed_worker: true,
                security_warning: Some("Requires wimlib (GPL/LGPL)".into()),
                notes: "Per-resource hole punching; .swm deletes each part".into(),
            },
            ArchiveFormat::Uha => FormatCapabilities {
                can_extract: false,
                can_create: false,
                space_free_strategy: SpaceFreeStrategy::Unsupported,
                requires_sandboxed_worker: false,
                security_warning: None,
                notes: "Unsupported: no maintained open decoder for .uha".into(),
            },
            ArchiveFormat::Unknown => FormatCapabilities {
                can_extract: false,
                can_create: false,
                space_free_strategy: SpaceFreeStrategy::Unsupported,
                requires_sandboxed_worker: false,
                security_warning: None,
                notes: "Unknown archive magic bytes".into(),
            },
        }
    }
}

/// Detects format strictly by magic bytes (never by file extension).
pub fn detect_format(storage: &dyn Storage) -> Result<ArchiveFormat, EngineError> {
    let mut header = [0u8; 32];
    let n = storage.read_at(&mut header, 0)?;
    let buf = &header[..n];

    if buf.len() >= 5 && buf.starts_with(b"FOLD\x01") {
        return Ok(ArchiveFormat::Fold);
    }
    if buf.len() >= 4 && (buf.starts_with(b"PK\x03\x04") || buf.starts_with(b"PK\x05\x06")) {
        return Ok(ArchiveFormat::Zip);
    }
    if buf.len() >= 6 && buf.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        return Ok(ArchiveFormat::SevenZ);
    }
    if buf.len() >= 7 && buf.starts_with(b"Rar!\x1A\x07\x00") {
        return Ok(ArchiveFormat::Rar);
    }
    if buf.len() >= 8 && buf.starts_with(b"Rar!\x1A\x07\x01\x00") {
        return Ok(ArchiveFormat::Rar);
    }
    if buf.len() >= 4 && buf.starts_with(b"REV\x00") {
        return Ok(ArchiveFormat::RarRecoveryVolume);
    }
    if buf.len() >= 2 && buf.starts_with(&[0x1F, 0x8B]) {
        return Ok(ArchiveFormat::TarGz);
    }
    if buf.len() >= 4 && buf.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
        return Ok(ArchiveFormat::TarZst);
    }
    if buf.len() >= 4 && buf.starts_with(b"MSCF") {
        return Ok(ArchiveFormat::Cab);
    }
    if buf.len() >= 8 && buf.starts_with(b"MSWIM\0\0\0") {
        return Ok(ArchiveFormat::Wim);
    }
    if buf.len() >= 2 && buf.starts_with(&[0x60, 0xEA]) {
        return Ok(ArchiveFormat::Arj);
    }
    if buf.len() >= 7 && (&buf[2..5] == b"-lh" || &buf[2..5] == b"-lz") {
        return Ok(ArchiveFormat::Lzh);
    }
    if buf.len() >= 4 && buf.starts_with(b"ZOO ") {
        return Ok(ArchiveFormat::Zoo);
    }
    if buf.len() >= 14 && &buf[7..14] == b"**ACE**" {
        return Ok(ArchiveFormat::Ace);
    }
    if buf.len() >= 4 && buf.starts_with(b"PACK") {
        return Ok(ArchiveFormat::GamePak);
    }
    if buf.len() >= 2 && buf[0] == 0x1A && buf[1] <= 0x1F {
        return Ok(ArchiveFormat::Arc);
    }
    if buf.len() >= 4 && buf.starts_with(b"SIT!") {
        return Ok(ArchiveFormat::Sit);
    }
    if buf.len() >= 8 && buf.starts_with(b"StuffIt!") {
        return Ok(ArchiveFormat::Sitx);
    }
    if buf.len() >= 3 && buf.starts_with(b"UHA") {
        return Ok(ArchiveFormat::Uha);
    }
    if buf.len() >= 4 && buf.starts_with(b"PEA\x00") {
        return Ok(ArchiveFormat::Pea);
    }

    Ok(ArchiveFormat::Unknown)
}

pub trait FormatHandler {
    fn format(&self) -> ArchiveFormat;
    fn capabilities(&self) -> FormatCapabilities {
        self.format().capabilities()
    }
}
