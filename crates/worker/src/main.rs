use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use worker::{validate_worker_request, WorkerRequest, WorkerResponse, WorkerSandboxPolicy};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("Usage: fold-worker <allowed-archive> <allowed-dest-dir>");
        std::process::exit(2);
    }

    let policy = WorkerSandboxPolicy {
        allowed_archive: PathBuf::from(&args[1]),
        allowed_dest_dir: PathBuf::from(&args[2]),
        allow_network: false,
    };

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }

        let resp = match serde_json::from_str::<WorkerRequest>(&line) {
            Ok(req) => match validate_worker_request(&req, &policy) {
                Ok(()) => WorkerResponse::Error {
                    message: "External C/C++ format driver (libarchive/unrar) not linked in sandboxed worker binary".into(),
                },
                Err(e) => WorkerResponse::Error {
                    message: e.to_string(),
                },
            },
            Err(e) => WorkerResponse::Error {
                message: format!("Invalid worker request: {}", e),
            },
        };

        let out_line = serde_json::to_string(&resp)
            .unwrap_or_else(|_| "{\"status\":\"Error\",\"message\":\"serialize failed\"}".into());
        let _ = writeln!(stdout, "{}", out_line);
        let _ = stdout.flush();
    }
}
