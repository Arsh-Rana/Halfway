//! M1 Crash-injection, restore, keep-archive, and hostile-archive tests.

use crc32fast::Hasher;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use halfway_core::{
    CancelToken, CollisionPolicy, Engine, ExtractMode, NoopSink, PlanRequest, RunRequest,
};
use halfway_platform::LocalFs;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use tempfile::tempdir;

struct ZipInput<'a> {
    name: &'a str,
    data: &'a [u8],
    deflate: bool,
    override_crc: Option<u32>,
    override_lfh_offset: Option<u32>,
}

fn build_test_zip(entries: &[ZipInput<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    let mut offsets = Vec::new();

    for e in entries {
        let lfh_offset = e.override_lfh_offset.unwrap_or(out.len() as u32);
        offsets.push(lfh_offset);

        let mut h = Hasher::new();
        h.update(e.data);
        let crc = e.override_crc.unwrap_or_else(|| h.finalize());

        let (method, payload): (u16, Vec<u8>) = if e.deflate {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(e.data).unwrap();
            (8, enc.finish().unwrap())
        } else {
            (0, e.data.to_vec())
        };

        let name_bytes = e.name.as_bytes();
        // Local File Header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(e.data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&payload);

        // Central Directory Header
        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&method.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(e.data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&lfh_offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend_from_slice(&cd);

    let count = entries.len() as u16;
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());

    out
}

#[test]
fn crash_injection_all_points_resume_byte_identical() {
    let bin = env!("CARGO_BIN_EXE_halfway");
    let crash_points = [
        "before_write",
        "after_write",
        "after_fsync",
        "after_rename",
        "before_truncate",
        "after_truncate",
        "mid_journal",
    ];

    let f1 = b"Hello stored world! ".repeat(200);
    let f2 = b"Deflated second payload with repeating text! ".repeat(300);
    let f3 = b"Third file at the end of the archive.".repeat(150);

    let zip_bytes = build_test_zip(&[
        ZipInput { name: "a/first.txt", data: &f1, deflate: false, override_crc: None, override_lfh_offset: None },
        ZipInput { name: "b/second.txt", data: &f2, deflate: true, override_crc: None, override_lfh_offset: None },
        ZipInput { name: "c/third.txt", data: &f3, deflate: true, override_crc: None, override_lfh_offset: None },
    ]);

    for cp in crash_points {
        let dir = tempdir().unwrap();
        let archive = dir.path().join("sample.zip");
        let out_dir = dir.path().join("out");
        fs::write(&archive, &zip_bytes).unwrap();

        let status = Command::new(bin)
            .arg("extract")
            .arg(&archive)
            .arg("-o")
            .arg(&out_dir)
            .env("HALFWAY_CRASH_AT", cp)
            .status()
            .unwrap();
        assert!(!status.success(), "expected crash at {cp}");

        let resume_out = Command::new(bin)
            .arg("resume")
            .arg(&archive)
            .output()
            .unwrap();
        assert!(
            resume_out.status.success(),
            "resume failed after crash at {cp}: {}",
            String::from_utf8_lossy(&resume_out.stderr)
        );

        assert!(!archive.exists(), "archive should be removed after full in-place resume ({cp})");
        assert_eq!(fs::read(out_dir.join("a/first.txt")).unwrap(), f1);
        assert_eq!(fs::read(out_dir.join("b/second.txt")).unwrap(), f2);
        assert_eq!(fs::read(out_dir.join("c/third.txt")).unwrap(), f3);
    }
}

#[test]
fn crash_then_restore_produces_valid_zip_for_remaining_files() {
    let bin = env!("CARGO_BIN_EXE_halfway");
    let f1 = b"First file stays inside restored zip!".repeat(100);
    let f2 = b"Second file extracted before crash!".repeat(100);

    let zip_bytes = build_test_zip(&[
        ZipInput { name: "keep_in_zip.txt", data: &f1, deflate: true, override_crc: None, override_lfh_offset: None },
        ZipInput { name: "extracted_first.txt", data: &f2, deflate: false, override_crc: None, override_lfh_offset: None },
    ]);

    let dir = tempdir().unwrap();
    let archive = dir.path().join("restore_me.zip");
    let out_dir = dir.path().join("out");
    fs::write(&archive, &zip_bytes).unwrap();

    // Crash right after first unit (extracted_first.txt) is truncated
    let status = Command::new(bin)
        .arg("extract")
        .arg(&archive)
        .arg("-o")
        .arg(&out_dir)
        .env("HALFWAY_CRASH_AT", "after_truncate")
        .status()
        .unwrap();
    assert!(!status.success());
    assert_eq!(fs::read(out_dir.join("extracted_first.txt")).unwrap(), f2);

    // Restore the archive so keep_in_zip.txt is readable as a normal .zip
    let restore = Command::new(bin)
        .arg("restore")
        .arg(&archive)
        .output()
        .unwrap();
    assert!(
        restore.status.success(),
        "restore failed: {}",
        String::from_utf8_lossy(&restore.stderr)
    );
    assert!(archive.exists());

    // Extract the restored archive into a fresh folder
    let out2 = dir.path().join("out2");
    let extract2 = Command::new(bin)
        .arg("extract")
        .arg(&archive)
        .arg("-o")
        .arg(&out2)
        .output()
        .unwrap();
    assert!(extract2.status.success());
    assert_eq!(fs::read(out2.join("keep_in_zip.txt")).unwrap(), f1);
}

#[test]
fn keep_archive_mode_leaves_archive_untouched() {
    let f1 = b"Keep archive payload 1".repeat(50);
    let zip_bytes = build_test_zip(&[ZipInput {
        name: "doc.txt",
        data: &f1,
        deflate: true,
        override_crc: None,
        override_lfh_offset: None,
    }]);

    let dir = tempdir().unwrap();
    let archive = dir.path().join("keep.zip");
    let out_dir = dir.path().join("out");
    fs::write(&archive, &zip_bytes).unwrap();

    let engine = Engine::new(Arc::new(LocalFs::new()));
    let summary = engine
        .run(
            &RunRequest {
                archive_path: archive.clone(),
                output_dir: out_dir.clone(),
                mode: ExtractMode::KeepArchive,
                collision: CollisionPolicy::Refuse,
                verify_first: true,
                keep_free_margin_bytes: Some(0),
                password: None,
            },
            &NoopSink,
            &CancelToken::new(),
        )
        .unwrap();
    assert!(summary.completed);
    assert_eq!(summary.bytes_freed, 0);
    assert_eq!(fs::read(&archive).unwrap(), zip_bytes);
    assert_eq!(fs::read(out_dir.join("doc.txt")).unwrap(), f1);
}

#[test]
fn hostile_archives_are_refused_before_any_deletion() {
    let dir = tempdir().unwrap();
    let engine = Engine::new(Arc::new(LocalFs::new()));
    let out_dir = dir.path().join("out");

    // 1. Path traversal
    let trav_bytes = build_test_zip(&[ZipInput {
        name: "../escape.txt",
        data: b"bad",
        deflate: false,
        override_crc: None,
        override_lfh_offset: None,
    }]);
    let trav_zip = dir.path().join("trav.zip");
    fs::write(&trav_zip, &trav_bytes).unwrap();
    let err = engine
        .plan(&PlanRequest {
            archive_path: trav_zip.clone(),
            output_dir: out_dir.clone(),
            mode: ExtractMode::InPlace,
            keep_free_margin_bytes: Some(0),
        })
        .unwrap_err();
    assert!(err.to_string().contains("Unsafe path"), "unexpected err: {err}");
    assert_eq!(fs::read(&trav_zip).unwrap(), trav_bytes);

    // 2. Windows reserved name
    let res_bytes = build_test_zip(&[ZipInput {
        name: "sub/CON.txt",
        data: b"bad",
        deflate: false,
        override_crc: None,
        override_lfh_offset: None,
    }]);
    let res_zip = dir.path().join("reserved.zip");
    fs::write(&res_zip, &res_bytes).unwrap();
    let err = engine
        .plan(&PlanRequest {
            archive_path: res_zip.clone(),
            output_dir: out_dir.clone(),
            mode: ExtractMode::InPlace,
            keep_free_margin_bytes: Some(0),
        })
        .unwrap_err();
    assert!(err.to_string().contains("reserved Windows name"), "unexpected err: {err}");

    // 3. Bad CRC32
    let crc_bytes = build_test_zip(&[ZipInput {
        name: "corrupt.txt",
        data: b"hello",
        deflate: false,
        override_crc: Some(0xdead_beef),
        override_lfh_offset: None,
    }]);
    let crc_zip = dir.path().join("badcrc.zip");
    fs::write(&crc_zip, &crc_bytes).unwrap();
    let err = engine
        .run(
            &RunRequest {
                archive_path: crc_zip.clone(),
                output_dir: out_dir,
                mode: ExtractMode::InPlace,
                collision: CollisionPolicy::Refuse,
                verify_first: false,
                keep_free_margin_bytes: Some(0),
                password: None,
            },
            &NoopSink,
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(err.to_string().contains("CRC32 mismatch"), "unexpected err: {err}");
    // Archive must remain untouched!
    assert_eq!(fs::read(&crc_zip).unwrap(), crc_bytes);
}

#[allow(dead_code)]
fn _unused(_: &Path) {}
