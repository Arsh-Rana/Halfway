use engine::{
    compress_zip, detect_format, dry_run_extract, enforce_probe_for_mode, extract_zip_with_options,
    resume_compress_zip, resume_extract_zip, salvage_local_headers, verify_only_extract,
    DeletePolicy, ExtractOptions, OperationMode, SafetyPolicy,
};
use std::path::PathBuf;
use storage::{probe_space_saver_support, DirOutput, FileJournal, FileSourceManager, FileStorage};

fn print_usage() {
    eprintln!(
        "Fold CLI - Pack and unpack archives without doubling disk usage\n\n\
         Usage:\n  \
           fold extract <archive.zip> <dest-dir> [--space-saver | --move-on-finish | --safe]\n  \
           fold compress <source-dir> <archive.zip> [--space-saver | --move-on-finish | --safe] [--recycle]\n  \
           fold dry-run <archive.zip>\n  \
           fold verify <archive.zip>\n  \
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

            let mut storage = FileStorage::open(&archive_path).expect("Open archive");
            let mut output = DirOutput::new(dest_dir);
            let mut journal = FileJournal::open_or_create(&journal_path).expect("Open journal");

            let mut on_progress = |ev: engine::ProgressEvent| {
                println!(
                    "[{}/{}] {} (freed {} bytes)",
                    ev.done, ev.total, ev.current_file, ev.bytes_freed
                );
            };
            let opts = if args.iter().any(|a| a == "--fast") {
                ExtractOptions::fast(mode)
            } else {
                ExtractOptions {
                    mode,
                    ..ExtractOptions::default()
                }
            };
            let summary = extract_zip_with_options(
                &mut storage,
                &mut output,
                &mut journal,
                &opts,
                None,
                None,
                Some(&mut on_progress),
            )
            .expect("Extraction failed");
            println!("Done: {:?}", summary);
        }
        "resume-extract" if args.len() >= 4 => {
            let archive_path = PathBuf::from(&args[2]);
            let dest_dir = PathBuf::from(&args[3]);
            let journal_path = archive_path.with_extension("fold-journal");

            let mut storage = FileStorage::open(&archive_path).expect("Open archive");
            let mut output = DirOutput::new(dest_dir);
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
            let summary = compress_zip(
                &mut storage,
                &mut sources,
                &mut journal,
                mode,
                del,
                6,
                None,
                Some(&mut on_progress),
            )
            .expect("Compression failed");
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
