//! Thin CLI over `halfway-core` (`halfway` / `hw`).

use halfway_core::{
    CancelToken, CollisionPolicy, Engine, ErrorEvent, ExtractMode, PlanRequest, ProgressEvent,
    ProgressSink, RunRequest, StateEvent, WarningEvent,
};
use halfway_platform::LocalFs;
use std::env;
use std::path::PathBuf;
use std::process;
use std::sync::Arc;

struct CliSink;

impl ProgressSink for CliSink {
    fn on_progress(&self, ev: ProgressEvent) {
        let marker = if ev.crossed_halfway { " [halfway]" } else { "" };
        eprintln!(
            "[{}/{}] {} (archive: {} B, out: {} B){}",
            ev.units_done,
            ev.units_total,
            ev.current_path,
            ev.archive_remaining_bytes,
            ev.extracted_bytes,
            marker
        );
    }

    fn on_state(&self, ev: StateEvent) {
        eprintln!("[{:?}] {}", ev.state, ev.message);
    }

    fn on_warning(&self, ev: WarningEvent) {
        eprintln!("WARNING [{}]: {}", ev.code, ev.message);
    }

    fn on_error(&self, ev: ErrorEvent) {
        eprintln!("ERROR: {}", ev.message);
    }
}

pub fn run_cli() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        print_usage();
        return;
    }

    let cmd = args[0].as_str();
    let rest = &args[1..];
    let engine = Engine::new(Arc::new(LocalFs::new()));
    let sink = CliSink;
    let cancel = CancelToken::new();

    match cmd {
        "plan" => {
            let (archive, out_dir, keep_archive, _, _) = parse_common_flags(rest);
            let req = PlanRequest {
                archive_path: archive,
                output_dir: out_dir,
                mode: if keep_archive {
                    ExtractMode::KeepArchive
                } else {
                    ExtractMode::InPlace
                },
                keep_free_margin_bytes: None,
            };
            match engine.plan(&req) {
                Ok(p) => {
                    println!("{}", serde_json::to_string_pretty(&p).unwrap_or_default());
                    if !p.fits {
                        process::exit(2);
                    }
                }
                Err(e) => {
                    eprintln!("plan failed: {e}");
                    process::exit(1);
                }
            }
        }
        "extract" => {
            let (archive, out_dir, keep_archive, collision, verify_first) =
                parse_common_flags(rest);
            let req = RunRequest {
                archive_path: archive,
                output_dir: out_dir,
                mode: if keep_archive {
                    ExtractMode::KeepArchive
                } else {
                    ExtractMode::InPlace
                },
                collision,
                verify_first,
                keep_free_margin_bytes: None,
                password: None,
            };
            match engine.run(&req, &sink, &cancel) {
                Ok(s) => println!("{}", serde_json::to_string_pretty(&s).unwrap_or_default()),
                Err(e) => {
                    eprintln!("extract failed: {e}");
                    process::exit(1);
                }
            }
        }
        "resume" => {
            let archive = rest.first().map(PathBuf::from).unwrap_or_else(|| {
                eprintln!("missing <archive>");
                process::exit(1);
            });
            match engine.resume(&archive, None, &sink, &cancel) {
                Ok(s) => println!("{}", serde_json::to_string_pretty(&s).unwrap_or_default()),
                Err(e) => {
                    eprintln!("resume failed: {e}");
                    process::exit(1);
                }
            }
        }
        "restore" => {
            let archive = rest.first().map(PathBuf::from).unwrap_or_else(|| {
                eprintln!("missing <archive>");
                process::exit(1);
            });
            match engine.restore(&archive, &sink) {
                Ok(s) => println!("{}", serde_json::to_string_pretty(&s).unwrap_or_default()),
                Err(e) => {
                    eprintln!("restore failed: {e}");
                    process::exit(1);
                }
            }
        }
        other => {
            eprintln!("Unknown command: {other}");
            print_usage();
            process::exit(1);
        }
    }
}

fn parse_common_flags(args: &[String]) -> (PathBuf, PathBuf, bool, CollisionPolicy, bool) {
    let mut archive: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut keep_archive = false;
    let mut collision = CollisionPolicy::Refuse;
    let mut verify_first = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => {
                i += 1;
                if i < args.len() {
                    out_dir = Some(PathBuf::from(&args[i]));
                }
            }
            "--keep-archive" => keep_archive = true,
            "--verify-first" => verify_first = true,
            "--collisions" => {
                i += 1;
                if i < args.len() {
                    collision = match args[i].as_str() {
                        "replace" => CollisionPolicy::Replace,
                        "skip" => CollisionPolicy::Skip,
                        "keep-both" => CollisionPolicy::KeepBoth,
                        _ => CollisionPolicy::Refuse,
                    };
                }
            }
            val if !val.starts_with('-') && archive.is_none() => {
                archive = Some(PathBuf::from(val));
            }
            other => {
                eprintln!("Unknown argument: {other}");
                process::exit(1);
            }
        }
        i += 1;
    }

    let arch = archive.unwrap_or_else(|| {
        eprintln!("missing <archive>");
        process::exit(1);
    });
    let out = out_dir.unwrap_or_else(|| {
        arch.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."))
            .to_path_buf()
    });
    (arch, out, keep_archive, collision, verify_first)
}

fn print_usage() {
    eprintln!(
        "Halfway — Extract in place. Meet your archive halfway.\n\
         Usage:\n\
         \thalfway plan <archive> [-o <dir>] [--keep-archive]\n\
         \thalfway extract <archive> [-o <dir>] [--keep-archive] [--collisions refuse|replace|skip|keep-both] [--verify-first]\n\
         \thalfway resume <archive>\n\
         \thalfway restore <archive>"
    );
}
