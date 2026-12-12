//! Extraction planner: simulates free space over time to find PEAK need.

use crate::safety::check_units_safe;
use halfway_formats::{FreeGranularity, ReadFormat};
use halfway_platform::Fs;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

const DEFAULT_MAX_MARGIN: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB

#[derive(Debug, Error)]
pub enum PlannerError {
    #[error("Format error: {0}")]
    Format(#[from] halfway_formats::FormatError),
    #[error("Safety check failed: {0}")]
    Safety(#[from] crate::safety::SafetyError),
    #[error("Platform I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExtractMode {
    InPlace,
    KeepArchive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CollisionPolicy {
    Refuse,
    Replace,
    Skip,
    KeepBoth,
}

#[derive(Debug, Clone)]
pub struct PlanRequest {
    pub archive_path: PathBuf,
    pub output_dir: PathBuf,
    pub mode: ExtractMode,
    pub keep_free_margin_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanStep {
    pub unit_id: u64,
    pub path: String,
    pub temp_write_bytes: u64,
    pub freed_archive_bytes: u64,
    pub running_extra_bytes: i128,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub format: String,
    pub fits: bool,
    pub in_place_supported: bool,
    pub mode: ExtractMode,
    pub entry_count: u64,
    pub archive_bytes: u64,
    pub total_uncompressed_bytes: u64,
    pub peak_needed: u64,
    pub available: u64,
    pub keep_free_margin: u64,
    pub largest_unit: u64,
    pub steps_count: u64,
    pub warnings: Vec<String>,
    pub reason: Option<String>,
}

pub fn build_plan(
    fmt: &dyn ReadFormat,
    fs: &dyn Fs,
    req: &PlanRequest,
) -> Result<Plan, PlannerError> {
    let units = fmt.units();
    check_units_safe(units)?;

    let available = fs.free_space(&req.output_dir)?;
    let default_margin = (available / 20).min(DEFAULT_MAX_MARGIN); // min(2 GiB, 5% of free)
    let keep_free_margin = req.keep_free_margin_bytes.unwrap_or(default_margin);

    let self_test = fs.self_test(&req.output_dir);
    let in_place_supported = match fmt.free_granularity() {
        FreeGranularity::ReverseTruncate => self_test.truncate_ok,
        FreeGranularity::ForwardHolePunch => self_test.punch_hole_supported,
        FreeGranularity::WholeFileOnly => false,
    };

    let archive_bytes = fmt.archive_size();
    let mut total_uncompressed: u64 = 0;
    let mut largest_unit: u64 = 0;
    let mut warnings = Vec::new();

    for u in units {
        total_uncompressed = total_uncompressed.saturating_add(u.entry.uncompressed_size);
        largest_unit = largest_unit.max(u.entry.uncompressed_size);
    }

    // Extreme compression ratio warning (> 1000:1), never refused
    if archive_bytes > 0 && total_uncompressed / archive_bytes > 1000 {
        warnings.push(format!(
            "High compression ratio ({}:1): {} archive expands to {} bytes.",
            total_uncompressed / archive_bytes,
            archive_bytes,
            total_uncompressed
        ));
    }

    let effective_in_place = req.mode == ExtractMode::InPlace && in_place_supported;
    let mut reason = None;
    if req.mode == ExtractMode::InPlace && !in_place_supported {
        reason = Some("In-place truncation is not supported on this storage location.".into());
    }

    // Simulate free space over time (last unit to first)
    let peak_needed: u64 = if !effective_in_place {
        total_uncompressed
    } else {
        let mut current_delta: i128 = 0;
        let mut peak: i128 = 0;
        let mut current_archive_end = fmt.archive_size();

        for u in units.iter().rev() {
            let need = u.entry.uncompressed_size as i128;
            current_delta += need;
            if current_delta > peak {
                peak = current_delta;
            }
            let freed = current_archive_end.saturating_sub(u.start_offset) as i128;
            current_delta -= freed;
            current_archive_end = u.start_offset;
        }
        u64::try_from(peak.max(0)).unwrap_or(u64::MAX)
    };

    let usable_available = available.saturating_sub(keep_free_margin);
    let fits = if req.mode == ExtractMode::InPlace && !in_place_supported {
        false
    } else {
        peak_needed <= usable_available
    };
    if !fits && reason.is_none() {
        let deficit = peak_needed.saturating_sub(usable_available);
        reason = Some(format!("Does not fit: need {deficit} more bytes."));
    }

    Ok(Plan {
        format: fmt.format_name().to_string(),
        fits,
        in_place_supported,
        mode: req.mode,
        entry_count: fmt.entry_count(),
        archive_bytes,
        total_uncompressed_bytes: total_uncompressed,
        peak_needed,
        available,
        keep_free_margin,
        largest_unit,
        steps_count: units.len() as u64,
        warnings,
        reason,
    })
}
