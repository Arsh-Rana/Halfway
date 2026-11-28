pub mod batch;
pub mod compress;
pub mod error;
pub mod extract;
pub mod fold_format;
pub mod formats;
pub mod modes;
pub mod preview;
pub mod reed_solomon;
pub mod safety;
pub mod tar_stream;
pub mod zip;

pub use batch::{
    advise_operation_mode, run_batch_queue, BatchJob, BatchJobOutcome, InMemoryPasswordStore,
    JobKind, PasswordStore, StorageAdvice,
};
pub use compress::{compress_zip, finalize_partial_compress, resume_compress_zip};
pub use error::EngineError;
pub use extract::{
    describe_recovery_state, dry_run_extract, extract_zip, extract_zip_with_options,
    finalize_partial_extract, inspect_recovery_state, resume_extract_zip,
    rewrite_remaining_central_directory, verify_only_extract,
};
pub use fold_format::{
    compress_fold, extract_fold, parse_fold_footer, repair_fold_archive, FoldEntryMeta, FoldFooter,
};
pub use formats::{
    detect_format, ArchiveFormat, FormatCapabilities, FormatHandler, SpaceFreeStrategy,
};
pub use modes::{
    enforce_probe_for_mode, format_human_bytes, CompressSummary, DeletePolicy, DryRunReport,
    ExtractOptions, ExtractSummary, FileStatus, OperationMode, ProgressEvent, RecoveryReport,
    RecoveryState,
};
pub use preview::{preview_archive_nested, PreviewNode};
pub use reed_solomon::{join_shards, split_into_shards, ReedSolomon};
pub use safety::{
    check_zip_bomb, compute_crc32, compute_sha256, validate_entry_path, validate_entry_path_or_dir,
    SafetyPolicy,
};
pub use tar_stream::{compress_tar_gz, extract_tar_gz};
pub use zip::{
    build_central_directory_and_eocd, build_local_header_and_payload, decode_entry_payload,
    encode_deflate, parse_central_directory, salvage_local_headers,
};
