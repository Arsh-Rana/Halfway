pub mod batch;
pub mod compress;
pub mod error;
pub mod extract;
pub mod formats;
pub mod modes;
pub mod safety;
pub mod tar_stream;
pub mod zip;

pub use batch::{
    advise_operation_mode, run_batch_queue, BatchJob, BatchJobOutcome, InMemoryPasswordStore,
    JobKind, PasswordStore, StorageAdvice,
};
pub use compress::{compress_zip, resume_compress_zip};
pub use error::EngineError;
pub use extract::{
    dry_run_extract, extract_zip, extract_zip_with_options, inspect_recovery_state,
    resume_extract_zip, rewrite_remaining_central_directory, verify_only_extract,
};
pub use formats::{
    detect_format, ArchiveFormat, FormatCapabilities, FormatHandler, SpaceFreeStrategy,
};
pub use modes::{
    enforce_probe_for_mode, format_human_bytes, CompressSummary, DeletePolicy, DryRunReport,
    ExtractOptions, ExtractSummary, OperationMode, ProgressEvent, RecoveryState,
};
pub use safety::{
    check_zip_bomb, compute_crc32, compute_sha256, validate_entry_path, validate_entry_path_or_dir,
    SafetyPolicy,
};
pub use tar_stream::{compress_tar_gz, extract_tar_gz};
pub use zip::{
    build_central_directory_and_eocd, build_local_header_and_payload, decode_entry_payload,
    encode_deflate, parse_central_directory, salvage_local_headers,
};
