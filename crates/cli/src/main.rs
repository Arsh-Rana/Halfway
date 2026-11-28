use engine::{
    compress_fold, compress_zip, describe_recovery_state, detect_format, dry_run_extract,
    enforce_probe_for_mode, extract_fold, extract_zip_with_options, preview_archive_nested,
    repair_fold_archive, resume_compress_zip, resume_extract_zip, salvage_local_headers,
    verify_only_extract, ArchiveFormat, DeletePolicy, ExtractOptions, OperationMode, SafetyPolicy,
};
use std::path::PathBuf;
use storage::{probe_space_saver_support, DirOutput, FileJournal, FileSourceManager, FileStorage};

fn print_usage() {
    eprintln!(
        "Fold CLI - Pack and unpack archives without doubling disk usage\n\n\
         Usage:\n  \
           fold extract <archive> <dest-dir> [--space-saver | --move-on-finish | --safe] [--fast] [--password <pw>]\n  \
           fold compress <source-dir> <archive.zip|archive.fold> [--space-saver | --move-on-finish | --safe] [--recycle] [--recovery] [--password <pw>]\n  \
           fold dry-run <archive.zip>\n  \
           fold verify <archive.zip>\n  \
           fold preview <archive> [--depth <n>]\n  \
           fold status <archive>\n  \
           fold repair <archive.fold>\n  \
           fold resume-extract <archive.zip> <dest-dir>\n  \
           fold resume-compress <source-dir> <archive.zip>\n  \
           fold salvage <damaged.zip>\n  \
           fold detect <file>"
    );
}

fn parse_mode(args: &[String]) -> OperationMode {
    if args.iter().any(|a| a == "--space-saver") {
        OperationMode::SpaceSaver
    } else if args.iter().any(|a| a == "--move-on-finish") {
        OperationMode::MoveOnFinish
    } else {
        OperationMode::Safe
    }
}

fn parse_flag_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        print_usage();
        std::process::exit(1);
    }

    let cmd = args[1].as_str();
    match cmd {
        "detect" if args.len() >= 3 => {
            let p = PathBuf::from(&args[2]);
            let storage = FileStorage::open(&p).expect("Failed to open file");
            let fmt = detect_format(&storage).expect("Failed to detect format");
            println!("Format: {:?} | Capabilities: {:?}", fmt, fmt.capabilities());
        }
        "preview" if args.len() >= 3 => {
            let p = PathBuf::from(&args[2]);
            let depth = parse_flag_value(&args, "--depth")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(4);
            let storage = FileStorage::open(&p).expect("Failed to open archive");
            let nodes = preview_archive_nested(&storage, depth).expect("Preview failed");
            println!("{}", serde_json::to_string_pretty(&nodes).unwrap());
        }
        "status" if args.len() >= 3 => {
            let journal_path = PathBuf::from(&args[2]).with_extension("fold-journal");
            let journal = FileJournal::open_or_create(&journal_path).expect("Open journal");
            let report = describe_recovery_state(&journal).expect("Describe recovery failed");
            println!("{}", report.plain_language_summary);
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
        }
        "repair" if args.len() >= 3 => {
            let p = PathBuf::from(&args[2]);
            let mut storage = FileStorage::open(&p).expect("Failed to open .fold archive");
            let repaired = repair_fold_archive(&mut storage).expect("Repair failed");
            println!(
                "Repaired {} damaged shard(s) via Reed-Solomon recovery.",
                repaired
            );
        }
        "dry-run" if args.len() >= 3 => {
            let p = PathBuf::from(&args[2]);
            let storage = FileStorage::open(&p).expect("Failed to open archive");
            let report =
                dry_run_extract(&storage, &SafetyPolicy::default()).expect("Dry run failed");
            println!("{}", report.preflight_summary);
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
        }
        "verify" if args.len() >= 3 => {
            let p = PathBuf::from(&args[2]);
            let storage = FileStorage::open(&p).expect("Failed to open archive");
            let count =
                verify_only_extract(&storage, &SafetyPolicy::default()).expect("Verify failed");
            println!("Verified {} entries OK", count);
        }
        "salvage" if args.len() >= 3 => {
            let p = PathBuf::from(&args[2]);
            let storage = FileStorage::open(&p).expect("Failed to open archive");
            let entries = salvage_local_headers(&storage).expect("Salvage failed");
            println!("Salvaged {} intact entries:", entries.len());
            for e in entries {
                println!("  - {} ({} bytes)", e.name, e.uncompressed_size);
            }
        }
        "extract" if args.len() >= 4 => {
            let archive_path = PathBuf::from(&args[2]);
            let dest_dir = PathBuf::from(&args[3]);
            let requested_mode = parse_mode(&args);
            let mode = if requested_mode == OperationMode::SpaceSaver {
                let probe_dir = archive_path.parent().unwrap_or(&dest_dir);
                let probe = probe_space_saver_support(probe_dir).expect("Volume probe failed");
                let (eff, warn) = enforce_probe_for_mode(requested_mode, &probe);
                if let Some(msg) = warn {
                    eprintln!("WARNING: {}", msg);
                }
                eff
            } else {
                requested_mode
            };
            let journal_path = archive_path.with_extension("fold-journal");
            let password = parse_flag_value(&args, "--password");

            let mut storage = FileStorage::open(&archive_path).expect("Open archive");
            let fmt = detect_format(&storage).expect("Detect format");
            let mut output = DirOutput::with_motw_source(dest_dir, &archive_path);
            let mut journal = FileJournal::open_or_create(&journal_path).expect("Open journal");

            let mut on_progress = |ev: engine::ProgressEvent| {
                println!(
                    "[{}/{}] {} (freed {} bytes)",
                    ev.done, ev.total, ev.current_file, ev.bytes_freed
                );
            };

            let summary = match fmt {
                ArchiveFormat::Fold => extract_fold(
                    &mut storage,
                    &mut output,
                    &mut journal,
                    mode,
                    &SafetyPolicy::default(),
                    password.as_deref(),
                    None,
                    Some(&mut on_progress),
                )
                .expect("Fold extraction failed"),
                _ => {
                    let opts = if args.iter().any(|a| a == "--fast") {
                        ExtractOptions::fast(mode)
                    } else {
                        ExtractOptions {
                            mode,
                            ..ExtractOptions::default()
                        }
                    };
                    extract_zip_with_options(
                        &mut storage,
                        &mut output,
                        &mut journal,
                        &opts,
                        None,
                        None,
                        Some(&mut on_progress),
                    )
                    .expect("Extraction failed")
                }
            };
            println!("Done: {:?}", summary);
        }
        "resume-extract" if args.len() >= 4 => {
            let archive_path = PathBuf::from(&args[2]);
            let dest_dir = PathBuf::from(&args[3]);
            let journal_path = archive_path.with_extension("fold-journal");

            let mut storage = FileStorage::open(&archive_path).expect("Open archive");
            let mut output = DirOutput::with_motw_source(dest_dir, &archive_path);
            let mut journal = FileJournal::open_or_create(&journal_path).expect("Open journal");
            let summary = resume_extract_zip(
                &mut storage,
                &mut output,
                &mut journal,
                OperationMode::SpaceSaver,
                &SafetyPolicy::default(),
                false,
                None,
                None,
            )
            .expect("Resume extract failed");
            println!("Resumed extract done: {:?}", summary);
        }
        "compress" if args.len() >= 4 => {
            let src_dir = PathBuf::from(&args[2]);
            let archive_path = PathBuf::from(&args[3]);
            let requested_mode = parse_mode(&args);
            let mode = if requested_mode == OperationMode::SpaceSaver {
                let probe = probe_space_saver_support(&src_dir).expect("Volume probe failed");
                let (eff, warn) = enforce_probe_for_mode(requested_mode, &probe);
                if let Some(msg) = warn {
                    eprintln!("WARNING: {}", msg);
                }
                eff
            } else {
                requested_mode
            };
            let del = if args.iter().any(|a| a == "--recycle") {
                DeletePolicy::RecycleBin
            } else {
                DeletePolicy::PermanentDelete
            };
            let password = parse_flag_value(&args, "--password");
            let add_recovery = args.iter().any(|a| a == "--recovery");
            let journal_path = archive_path.with_extension("fold-journal");

            let mut storage = FileStorage::create(&archive_path).expect("Create archive");
            let mut sources = FileSourceManager::new(src_dir);
            let mut journal = FileJournal::open_or_create(&journal_path).expect("Open journal");
            let mut on_progress = |ev: engine::ProgressEvent| {
                println!(
                    "[{}/{}] {} (freed {} bytes)",
                    ev.done, ev.total, ev.current_file, ev.bytes_freed
                );
            };
            let is_fold = archive_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("fold"))
                .unwrap_or(false);
            let summary = if is_fold {
                compress_fold(
                    &mut storage,
                    &mut sources,
                    &mut journal,
                    mode,
                    del,
                    3,
                    password.as_deref(),
                    add_recovery,
                    None,
                    Some(&mut on_progress),
                )
                .expect("Fold compression failed")
            } else {
                compress_zip(
                    &mut storage,
                    &mut sources,
                    &mut journal,
                    mode,
                    del,
                    6,
                    None,
                    Some(&mut on_progress),
                )
                .expect("Compression failed")
            };
            println!("Done: {:?}", summary);
        }
        "resume-compress" if args.len() >= 4 => {
            let src_dir = PathBuf::from(&args[2]);
            let archive_path = PathBuf::from(&args[3]);
            let journal_path = archive_path.with_extension("fold-journal");

            let mut storage = FileStorage::open(&archive_path).expect("Open archive");
            let mut sources = FileSourceManager::new(src_dir);
            let mut journal = FileJournal::open_or_create(&journal_path).expect("Open journal");
            let summary = resume_compress_zip(
                &mut storage,
                &mut sources,
                &mut journal,
                OperationMode::SpaceSaver,
                DeletePolicy::PermanentDelete,
                6,
                None,
                None,
            )
            .expect("Resume compress failed");
            println!("Resumed compress done: {:?}", summary);
        }
        _ => {
            print_usage();
            std::process::exit(1);
        }
    }
}
