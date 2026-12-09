use engine::{
    advise_operation_mode, build_central_directory_and_eocd, build_local_header_and_payload,
    check_zip_bomb, compress_tar_gz, compress_zip, compute_crc32, compute_sha256, detect_format,
    dry_run_extract, encode_deflate, extract_tar_gz, extract_zip, inspect_recovery_state,
    parse_central_directory, resume_compress_zip, resume_extract_zip, run_batch_queue,
    salvage_local_headers, validate_entry_path, verify_only_extract, ArchiveFormat, BatchJob,
    DeletePolicy, EngineError, JobKind, OperationMode, RecoveryState, SafetyPolicy,
};
use proptest::prelude::*;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use storage::{
    DirOutput, FakeWorld, FileJournal, FileSourceManager, FileStorage, Journal, Output,
    SourceManager, Storage, StorageError,
};

fn make_test_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let mut archive = Vec::new();
    let mut build_infos = Vec::new();

    for &(name, data, deflate) in entries {
        let crc = compute_crc32(data);
        let (method, payload) = if deflate {
            (8u16, encode_deflate(data, 6).unwrap())
        } else {
            (0u16, data.to_vec())
        };
        let off = archive.len() as u64;
        let blob = build_local_header_and_payload(name, method, crc, &payload, data.len() as u64);
        archive.extend_from_slice(&blob);

        build_infos.push(engine::zip::ZipEntryBuildInfo {
            name: name.to_string(),
            compression_method: method,
            crc32: crc,
            compressed_size: payload.len() as u64,
            uncompressed_size: data.len() as u64,
            local_header_offset: off,
        });
    }

    let cd_offset = archive.len() as u64;
    let cd = build_central_directory_and_eocd(&build_infos, cd_offset);
    archive.extend_from_slice(&cd);
    archive
}

#[test]
fn known_answer_tests_crc32_and_sha256() {
    // Requirement 6: Known-answer tests for CRC32 (123456789 -> CBF43926) and SHA-256 (abc)
    assert_eq!(compute_crc32(b"123456789"), 0xCBF4_3926);

    let sha_abc = compute_sha256(b"abc");
    let hex: String = sha_abc.iter().map(|b| format!("{:02x}", b)).collect();
    assert_eq!(
        hex,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn test_hostile_paths_zip_slip_and_windows_reserved() {
    assert!(validate_entry_path("../secret.txt").is_err());
    assert!(validate_entry_path("a/../../etc/passwd").is_err());
    assert!(validate_entry_path("/etc/passwd").is_err());
    assert!(validate_entry_path("\\Windows\\System32\\cmd.exe").is_err());
    assert!(validate_entry_path("C:\\evil.exe").is_err());
    assert!(validate_entry_path("CON").is_err());
    assert!(validate_entry_path("dir/nul.txt").is_err());
    assert!(validate_entry_path("com1.log").is_err());
    assert!(validate_entry_path("file?.txt").is_err());
    assert!(validate_entry_path("trailing.").is_err());
    assert!(validate_entry_path("trailing ").is_err());
    assert!(validate_entry_path("safe/nested/hello-world.txt").is_ok());
    assert!(validate_entry_path("utf8_日本語.txt").is_ok());
}

#[test]
fn test_zip_bomb_limits() {
    let policy = SafetyPolicy {
        max_file_count: 5,
        max_total_size: 10 * 1024 * 1024,
        max_compression_ratio: 50.0,
        allow_symlinks_outside: false,
    };
    assert!(check_zip_bomb(&policy, 6, 100, 10, 100).is_err());
    assert!(check_zip_bomb(&policy, 1, 20 * 1024 * 1024, 1000, 1000).is_err());
    assert!(check_zip_bomb(&policy, 1, 2 * 1024 * 1024, 1024, 2 * 1024 * 1024).is_err());
    assert!(check_zip_bomb(&policy, 2, 1024, 512, 1024).is_ok());
}

#[test]
fn test_magic_bytes_format_detection() {
    let w_zip = FakeWorld::new(b"PK\x03\x04rest".to_vec(), None);
    assert_eq!(detect_format(&w_zip.storage).unwrap(), ArchiveFormat::Zip);

    let w_7z = FakeWorld::new(vec![0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C, 0x00], None);
    assert_eq!(detect_format(&w_7z.storage).unwrap(), ArchiveFormat::SevenZ);

    let w_rar = FakeWorld::new(b"Rar!\x1A\x07\x01\x00".to_vec(), None);
    assert_eq!(detect_format(&w_rar.storage).unwrap(), ArchiveFormat::Rar);

    let w_pak = FakeWorld::new(b"PACK\x00\x00\x00\x00".to_vec(), None);
    assert_eq!(
        detect_format(&w_pak.storage).unwrap(),
        ArchiveFormat::GamePak
    );

    let w_arc = FakeWorld::new(vec![0x1A, 0x08, 0x00, 0x00], None);
    assert_eq!(detect_format(&w_arc.storage).unwrap(), ArchiveFormat::Arc);

    let w_unknown = FakeWorld::new(b"RANDOM_GARBAGE".to_vec(), None);
    assert_eq!(
        detect_format(&w_unknown.storage).unwrap(),
        ArchiveFormat::Unknown
    );
}

#[test]
fn test_reverse_extract_stored_and_deflate_space_saver() {
    let f1 = b"First file content repeated repeated repeated!".to_vec();
    let f2 = b"Second file content with some binary bytes \x00\x01\x02\xff".to_vec();
    let f3 = b"Third file UTF-8 content: \xF0\x9F\xA6\x80".to_vec();

    let zip_bytes = make_test_zip(&[
        ("dir/first.txt", &f1, true),
        ("second.bin", &f2, false),
        ("日本語.txt", &f3, true),
    ]);

    let mut world = FakeWorld::new(zip_bytes.clone(), None);
    let summary = extract_zip(
        &mut world.storage,
        &mut world.output,
        &mut world.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    )
    .unwrap();

    assert_eq!(summary.extracted_count, 3);
    assert!(!summary.cancelled);
    assert_eq!(world.storage.len().unwrap(), 0);
    assert_eq!(
        world.output.read_file(Path::new("dir/first.txt")).unwrap(),
        f1
    );
    assert_eq!(world.output.read_file(Path::new("second.bin")).unwrap(), f2);
    assert_eq!(world.output.read_file(Path::new("日本語.txt")).unwrap(), f3);
    assert_eq!(
        inspect_recovery_state(&world.journal).unwrap(),
        RecoveryState::Finished
    );
}

#[test]
fn test_bad_crc_never_truncates_archive() {
    let mut zip_bytes = make_test_zip(&[("file.txt", b"hello world", false)]);
    let pos = zip_bytes
        .windows(11)
        .position(|w| w == b"hello world")
        .unwrap();
    zip_bytes[pos] = b'X';
    let original_len = zip_bytes.len() as u64;

    let mut world = FakeWorld::new(zip_bytes, None);
    let res = extract_zip(
        &mut world.storage,
        &mut world.output,
        &mut world.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    );

    assert!(matches!(
        res,
        Err(EngineError::Storage(StorageError::CrcMismatch { .. }))
    ));
    assert_eq!(world.storage.len().unwrap(), original_len);
    assert!(!world.output.file_exists(Path::new("file.txt")));
}

#[test]
fn test_crash_injection_at_every_operation_extract() {
    let f1 = b"Alpha data 11111111111111111111111".to_vec();
    let f2 = b"Beta data 222222222222222222222222".to_vec();
    let f3 = b"Gamma data 33333333333333333333333".to_vec();

    let zip_bytes = make_test_zip(&[
        ("a.txt", &f1, true),
        ("b.txt", &f2, false),
        ("c.txt", &f3, true),
    ]);

    let mut baseline = FakeWorld::new(zip_bytes.clone(), None);
    extract_zip(
        &mut baseline.storage,
        &mut baseline.output,
        &mut baseline.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    )
    .unwrap();
    let total_ops = baseline.controller.total_ops();
    assert!(total_ops > 10);

    for crash_at in 0..total_ops {
        let mut world = FakeWorld::new(zip_bytes.clone(), Some(crash_at));
        let res = extract_zip(
            &mut world.storage,
            &mut world.output,
            &mut world.journal,
            OperationMode::SpaceSaver,
            &SafetyPolicy::default(),
            None,
            false,
            None,
            None,
        );
        assert!(res.is_err(), "Expected crash at op {}", crash_at);

        let mut recovered = world.resume_after_crash(None);
        match inspect_recovery_state(&recovered.journal).unwrap() {
            RecoveryState::Fresh => {
                assert_eq!(recovered.storage.len().unwrap(), zip_bytes.len() as u64);
                extract_zip(
                    &mut recovered.storage,
                    &mut recovered.output,
                    &mut recovered.journal,
                    OperationMode::SpaceSaver,
                    &SafetyPolicy::default(),
                    None,
                    false,
                    None,
                    None,
                )
                .unwrap();
            }
            RecoveryState::InProgress { .. } | RecoveryState::Finished => {
                resume_extract_zip(
                    &mut recovered.storage,
                    &mut recovered.output,
                    &mut recovered.journal,
                    OperationMode::SpaceSaver,
                    &SafetyPolicy::default(),
                    false,
                    None,
                    None,
                )
                .unwrap();
            }
        }

        assert_eq!(recovered.output.read_file(Path::new("a.txt")).unwrap(), f1);
        assert_eq!(recovered.output.read_file(Path::new("b.txt")).unwrap(), f2);
        assert_eq!(recovered.output.read_file(Path::new("c.txt")).unwrap(), f3);
        assert_eq!(recovered.storage.len().unwrap(), 0);
    }
}

#[test]
fn test_crash_injection_at_every_operation_compress_and_roundtrip() {
    let f1 = b"Source file one contents for compression testing!".to_vec();
    let f2 = b"Source file two with randomish data 9876543210!".to_vec();
    let f3 = b"Source file three: final file!".to_vec();

    let mut baseline = FakeWorld::new(Vec::new(), None);
    baseline.source_manager.add_source("one.txt", f1.clone());
    baseline
        .source_manager
        .add_source("sub/two.txt", f2.clone());
    baseline.source_manager.add_source("three.txt", f3.clone());

    let summary = compress_zip(
        &mut baseline.storage,
        &mut baseline.source_manager,
        &mut baseline.journal,
        OperationMode::SpaceSaver,
        DeletePolicy::PermanentDelete,
        6,
        None,
        None,
    )
    .unwrap();
    assert_eq!(summary.packed_count, 3);
    let total_ops = baseline.controller.total_ops();

    for crash_at in 0..total_ops {
        let mut world = FakeWorld::new(Vec::new(), Some(crash_at));
        world.source_manager.add_source("one.txt", f1.clone());
        world.source_manager.add_source("sub/two.txt", f2.clone());
        world.source_manager.add_source("three.txt", f3.clone());

        let res = compress_zip(
            &mut world.storage,
            &mut world.source_manager,
            &mut world.journal,
            OperationMode::SpaceSaver,
            DeletePolicy::PermanentDelete,
            6,
            None,
            None,
        );
        assert!(res.is_err(), "Expected crash at compress op {}", crash_at);

        let mut recovered = world.resume_after_crash(None);
        match inspect_recovery_state(&recovered.journal).unwrap() {
            RecoveryState::Fresh => {
                assert!(recovered.source_manager.source_exists(Path::new("one.txt")));
                compress_zip(
                    &mut recovered.storage,
                    &mut recovered.source_manager,
                    &mut recovered.journal,
                    OperationMode::SpaceSaver,
                    DeletePolicy::PermanentDelete,
                    6,
                    None,
                    None,
                )
                .unwrap();
            }
            RecoveryState::InProgress { .. } | RecoveryState::Finished => {
                resume_compress_zip(
                    &mut recovered.storage,
                    &mut recovered.source_manager,
                    &mut recovered.journal,
                    OperationMode::SpaceSaver,
                    DeletePolicy::PermanentDelete,
                    6,
                    None,
                    None,
                )
                .unwrap();
            }
        }

        assert!(!recovered.source_manager.source_exists(Path::new("one.txt")));
        assert!(!recovered
            .source_manager
            .source_exists(Path::new("sub/two.txt")));
        assert!(!recovered
            .source_manager
            .source_exists(Path::new("three.txt")));

        let final_zip = recovered.storage.get_data();
        let mut verify_world = FakeWorld::new(final_zip, None);
        extract_zip(
            &mut verify_world.storage,
            &mut verify_world.output,
            &mut verify_world.journal,
            OperationMode::Safe,
            &SafetyPolicy::default(),
            None,
            false,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            verify_world.output.read_file(Path::new("one.txt")).unwrap(),
            f1
        );
        assert_eq!(
            verify_world
                .output
                .read_file(Path::new("sub/two.txt"))
                .unwrap(),
            f2
        );
        assert_eq!(
            verify_world
                .output
                .read_file(Path::new("three.txt"))
                .unwrap(),
            f3
        );
    }
}

#[test]
fn test_cancel_space_saver_rewrites_valid_archive() {
    let f1 = b"First entry stays in archive".to_vec();
    let f2 = b"Second entry gets extracted before cancel".to_vec();
    let zip_bytes = make_test_zip(&[("first.txt", &f1, false), ("second.txt", &f2, false)]);

    let mut world = FakeWorld::new(zip_bytes, None);
    let cancel = AtomicBool::new(false);
    let mut progress_calls = 0;

    let mut on_progress = |_ev: engine::ProgressEvent| {
        progress_calls += 1;
        cancel.store(true, Ordering::Relaxed);
    };

    let summary = extract_zip(
        &mut world.storage,
        &mut world.output,
        &mut world.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        None,
        false,
        Some(&cancel),
        Some(&mut on_progress),
    )
    .unwrap();

    assert!(summary.cancelled);
    assert_eq!(progress_calls, 1);
    assert!(world.output.file_exists(Path::new("second.txt")));
    assert!(!world.output.file_exists(Path::new("first.txt")));

    let remaining_entries = parse_central_directory(&world.storage).unwrap();
    assert_eq!(remaining_entries.len(), 1);
    assert_eq!(remaining_entries[0].name, "first.txt");
}

#[test]
fn test_selective_extraction_dedup_dry_run_verify_and_salvage() {
    let dup_data = b"Duplicate payload shared across two entries!".to_vec();
    let other_data = b"Unique entry".to_vec();
    let mut zip_bytes = make_test_zip(&[
        ("keep_in_zip.txt", &other_data, false),
        ("dup1.txt", &dup_data, false),
        ("dup2.txt", &dup_data, false),
    ]);

    let world_check = FakeWorld::new(zip_bytes.clone(), None);
    assert_eq!(
        detect_format(&world_check.storage).unwrap(),
        ArchiveFormat::Zip
    );
    let report = dry_run_extract(&world_check.storage, &SafetyPolicy::default()).unwrap();
    assert_eq!(report.file_count, 3);
    assert_eq!(
        verify_only_extract(&world_check.storage, &SafetyPolicy::default()).unwrap(),
        3
    );

    let mut world = FakeWorld::new(zip_bytes.clone(), None);
    let mut sel = HashSet::new();
    sel.insert(1);
    sel.insert(2);

    let summary = extract_zip(
        &mut world.storage,
        &mut world.output,
        &mut world.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        Some(&sel),
        true,
        None,
        None,
    )
    .unwrap();
    assert_eq!(summary.extracted_count, 2);
    assert_eq!(summary.duplicates_linked, 1);
    assert_eq!(
        world.output.read_file(Path::new("dup1.txt")).unwrap(),
        dup_data
    );
    assert_eq!(
        world.output.read_file(Path::new("dup2.txt")).unwrap(),
        dup_data
    );
    assert!(!world.output.file_exists(Path::new("keep_in_zip.txt")));

    let rem = parse_central_directory(&world.storage).unwrap();
    assert_eq!(rem.len(), 1);
    assert_eq!(rem[0].name, "keep_in_zip.txt");

    zip_bytes.truncate(zip_bytes.len() - 30);
    let damaged = FakeWorld::new(zip_bytes, None);
    assert!(parse_central_directory(&damaged.storage).is_err());
    let salvaged = salvage_local_headers(&damaged.storage).unwrap();
    assert_eq!(salvaged.len(), 3);
}

#[test]
fn test_tar_gz_roundtrip_and_space_saver_hole_punch() {
    let mut world = FakeWorld::new(Vec::new(), None);
    let payload_a = b"Hello tar.gz world!".to_vec();
    let payload_b = b"Second tar entry content".to_vec();
    world.source_manager.add_source("a.txt", payload_a.clone());
    world
        .source_manager
        .add_source("sub/b.txt", payload_b.clone());

    let comp = compress_tar_gz(
        &mut world.storage,
        &mut world.source_manager,
        &mut world.journal,
        OperationMode::SpaceSaver,
        DeletePolicy::PermanentDelete,
        6,
    )
    .unwrap();
    assert_eq!(comp.packed_count, 2);
    assert!(!world.source_manager.source_exists(Path::new("a.txt")));
    assert!(!world.source_manager.source_exists(Path::new("sub/b.txt")));

    let tgz_bytes = world.storage.get_data();
    let mut ext_world = FakeWorld::new(tgz_bytes, None);
    assert_eq!(
        detect_format(&ext_world.storage).unwrap(),
        ArchiveFormat::TarGz
    );
    let (ext_sum, fallback) = extract_tar_gz(
        &mut ext_world.storage,
        &mut ext_world.output,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
    )
    .unwrap();
    assert!(!fallback);
    assert_eq!(ext_sum.extracted_count, 2);
    assert_eq!(
        ext_world.output.read_file(Path::new("a.txt")).unwrap(),
        payload_a
    );
    assert_eq!(
        ext_world.output.read_file(Path::new("sub/b.txt")).unwrap(),
        payload_b
    );
}

#[test]
fn test_batch_queue_and_low_storage_advisor() {
    let jobs = vec![
        BatchJob {
            id: "job1".into(),
            kind: JobKind::Extract {
                archive_path: "a.zip".into(),
                dest_dir: "out1".into(),
            },
            mode: OperationMode::Safe,
        },
        BatchJob {
            id: "job2_fail".into(),
            kind: JobKind::Extract {
                archive_path: "bad.zip".into(),
                dest_dir: "out2".into(),
            },
            mode: OperationMode::SpaceSaver,
        },
        BatchJob {
            id: "job3".into(),
            kind: JobKind::Compress {
                source_dir: "src".into(),
                archive_path: "c.zip".into(),
            },
            mode: OperationMode::SpaceSaver,
        },
    ];

    let outcomes = run_batch_queue(&jobs, |j| {
        if j.id == "job2_fail" {
            Err(EngineError::InvalidArchive("corrupt".into()))
        } else {
            Ok(1024)
        }
    });

    assert_eq!(outcomes.len(), 3);
    assert!(outcomes[0].success);
    assert!(!outcomes[1].success);
    assert!(outcomes[2].success);

    let advice_low = advise_operation_mode(12_000_000_000, 10_000_000_000, 10_000_000_000);
    assert_eq!(advice_low.recommended_mode, OperationMode::SpaceSaver);

    let advice_ok = advise_operation_mode(25_000_000_000, 10_000_000_000, 10_000_000_000);
    assert_eq!(advice_ok.recommended_mode, OperationMode::Safe);
}

proptest! {
    #[test]
    fn proptest_zip_roundtrip_arbitrary_files(
        files in prop::collection::vec(
            ("[a-z0-9]{1,8}\\.txt", prop::collection::vec(any::<u8>(), 0..1024)),
            1..8
        )
    ) {
        // Deduplicate generated filenames
        let mut unique = std::collections::BTreeMap::new();
        for (name, data) in files {
            unique.insert(name, data);
        }

        let mut comp_world = FakeWorld::new(Vec::new(), None);
        for (name, data) in &unique {
            comp_world.source_manager.add_source(name, data.clone());
        }

        compress_zip(
            &mut comp_world.storage,
            &mut comp_world.source_manager,
            &mut comp_world.journal,
            OperationMode::SpaceSaver,
            DeletePolicy::PermanentDelete,
            6,
            None,
            None,
        ).unwrap();

        let archive = comp_world.storage.get_data();
        let mut ext_world = FakeWorld::new(archive, None);
        extract_zip(
            &mut ext_world.storage,
            &mut ext_world.output,
            &mut ext_world.journal,
            OperationMode::SpaceSaver,
            &SafetyPolicy::default(),
            None,
            false,
            None,
            None,
        ).unwrap();

        for (name, data) in &unique {
            prop_assert_eq!(ext_world.output.read_file(Path::new(name)).unwrap(), data.clone());
        }
        prop_assert_eq!(ext_world.storage.len().unwrap(), 0);
    }
}

#[test]
fn test_real_filesystem_compress_and_reverse_extract() {
    let dir = tempfile::tempdir().unwrap();
    let src_dir = dir.path().join("src");
    let out_dir = dir.path().join("out");
    std::fs::create_dir_all(src_dir.join("nested")).unwrap();

    let d1 = b"Real disk file 1 content".to_vec();
    let d2 = b"Real disk file 2 content repeated repeated repeated!".to_vec();
    std::fs::write(src_dir.join("a.txt"), &d1).unwrap();
    std::fs::write(src_dir.join("nested").join("b.txt"), &d2).unwrap();

    let zip_path = dir.path().join("real.zip");
    let comp_journal_path = dir.path().join("real.comp.fold-journal");

    {
        let mut storage = FileStorage::create(&zip_path).unwrap();
        let mut sources = FileSourceManager::new(src_dir.clone());
        let mut journal = FileJournal::open_or_create(&comp_journal_path).unwrap();

        let sum = compress_zip(
            &mut storage,
            &mut sources,
            &mut journal,
            OperationMode::SpaceSaver,
            DeletePolicy::PermanentDelete,
            6,
            None,
            None,
        )
        .unwrap();
        assert_eq!(sum.packed_count, 2);
        assert!(!src_dir.join("a.txt").exists());
        assert!(!src_dir.join("nested").join("b.txt").exists());
    }

    let ext_journal_path = dir.path().join("real.ext.fold-journal");
    {
        let mut storage = FileStorage::open(&zip_path).unwrap();
        let mut output = DirOutput::new(out_dir.clone());
        let mut journal = FileJournal::open_or_create(&ext_journal_path).unwrap();

        let sum = extract_zip(
            &mut storage,
            &mut output,
            &mut journal,
            OperationMode::SpaceSaver,
            &SafetyPolicy::default(),
            None,
            false,
            None,
            None,
        )
        .unwrap();
        assert_eq!(sum.extracted_count, 2);
        assert_eq!(std::fs::metadata(&zip_path).unwrap().len(), 0);
    }

    assert_eq!(std::fs::read(out_dir.join("a.txt")).unwrap(), d1);
    assert_eq!(
        std::fs::read(out_dir.join("nested").join("b.txt")).unwrap(),
        d2
    );
}

#[test]
fn test_move_on_finish_mode_extract_and_compress() {
    let f1 = b"Move on finish payload".to_vec();
    let mut comp_world = FakeWorld::new(Vec::new(), None);
    comp_world.source_manager.add_source("doc.txt", f1.clone());

    let comp_sum = compress_zip(
        &mut comp_world.storage,
        &mut comp_world.source_manager,
        &mut comp_world.journal,
        OperationMode::MoveOnFinish,
        DeletePolicy::PermanentDelete,
        6,
        None,
        None,
    )
    .unwrap();
    assert_eq!(comp_sum.packed_count, 1);
    assert!(!comp_world
        .source_manager
        .source_exists(Path::new("doc.txt")));

    let zip_bytes = comp_world.storage.get_data();
    let mut ext_world = FakeWorld::new(zip_bytes, None);
    let ext_sum = extract_zip(
        &mut ext_world.storage,
        &mut ext_world.output,
        &mut ext_world.journal,
        OperationMode::MoveOnFinish,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(ext_sum.extracted_count, 1);
    assert_eq!(ext_world.storage.len().unwrap(), 0);
    assert_eq!(
        ext_world.output.read_file(Path::new("doc.txt")).unwrap(),
        f1
    );
}

#[test]
fn test_journal_corrupted_crash_recovery_and_abort() {
    let f1 = b"First entry content".to_vec();
    let f2 = b"Second entry content".to_vec();
    let zip_bytes = make_test_zip(&[("a.txt", &f1, false), ("b.txt", &f2, false)]);

    let mut world = FakeWorld::new(zip_bytes, None);
    world.controller.set_budget(Some(10));
    let _ = extract_zip(
        &mut world.storage,
        &mut world.output,
        &mut world.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    );

    let mut recovered = world.resume_after_crash(None);
    // Corrupt primary journal copy; backup copy must still let resume succeed!
    recovered.journal.corrupt_primary_last_line();
    let res = resume_extract_zip(
        &mut recovered.storage,
        &mut recovered.output,
        &mut recovered.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        false,
        None,
        None,
    );
    assert!(
        res.is_ok(),
        "Backup journal should recover cleanly: {:?}",
        res
    );
    assert_eq!(recovered.output.read_file(Path::new("a.txt")).unwrap(), f1);
    assert_eq!(recovered.output.read_file(Path::new("b.txt")).unwrap(), f2);

    // Both journal copies corrupted: resume MUST fail safely without truncating!
    let mut broken = FakeWorld::new(
        make_test_zip(&[("x.txt", b"safe", false), ("y.txt", b"also safe", false)]),
        Some(12),
    );
    let _ = extract_zip(
        &mut broken.storage,
        &mut broken.output,
        &mut broken.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    );
    let mut broken_rec = broken.resume_after_crash(None);
    assert!(
        !broken_rec.journal.read_records().unwrap().is_empty(),
        "Journal must have entries before corruption"
    );
    let len_before = broken_rec.storage.len().unwrap();
    broken_rec.journal.corrupt_primary_last_line();
    broken_rec.journal.corrupt_backup_last_line();
    let err = resume_extract_zip(
        &mut broken_rec.storage,
        &mut broken_rec.output,
        &mut broken_rec.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        false,
        None,
        None,
    );
    assert!(
        matches!(
            err,
            Err(EngineError::Storage(StorageError::CorruptJournal(_)))
        ),
        "Expected CorruptJournal, got {:?}",
        err
    );
    assert_eq!(broken_rec.storage.len().unwrap(), len_before);
}

#[test]
fn test_enforce_probe_disables_space_saver_on_cow_failure() {
    let bad_probe =
        storage::evaluate_probe_measurements(100_000_000, 96_000_000, 96_000_000, 4 * 1024 * 1024);
    let (mode, warning) = engine::enforce_probe_for_mode(OperationMode::SpaceSaver, &bad_probe);
    assert_eq!(mode, OperationMode::Safe);
    assert!(warning.is_some());

    let good_probe =
        storage::evaluate_probe_measurements(100_000_000, 96_000_000, 100_000_000, 4 * 1024 * 1024);
    let (mode_ok, warn_ok) = engine::enforce_probe_for_mode(OperationMode::SpaceSaver, &good_probe);
    assert_eq!(mode_ok, OperationMode::SpaceSaver);
    assert!(warn_ok.is_none());
}

#[test]
fn test_exact_space_preflight_summary() {
    let f1 = vec![b'A'; 4096];
    let f2 = vec![b'B'; 8192];
    let f3 = vec![b'C'; 2048];
    let zip_bytes = make_test_zip(&[
        ("f1.bin", &f1, false),
        ("f2.bin", &f2, false),
        ("f3.bin", &f3, false),
    ]);
    let world = FakeWorld::new(zip_bytes.clone(), None);
    let report = dry_run_extract(&world.storage, &SafetyPolicy::default()).unwrap();

    assert_eq!(report.archive_bytes, zip_bytes.len() as u64);
    assert_eq!(report.total_uncompressed, 4096 + 8192 + 2048);
    assert_eq!(
        report.peak_bytes_normal,
        report.archive_bytes + report.total_uncompressed
    );
    assert!(report.peak_bytes_space_saver < report.peak_bytes_normal);
    assert!(report.saves_bytes_vs_normal > 0);
    assert!(report.preflight_summary.contains("Needs "));
    assert!(report.preflight_summary.contains("peak "));
    assert!(report
        .preflight_summary
        .contains("versus normal extraction."));
}

#[test]
fn test_zip64_extraction_above_4gib_offset() {
    // Sparse virtual Storage placing a real Deflate entry at offset > 4 GiB (0x1_0000_0100)
    // to exercise ZIP64 EOCD, ZIP64 Locator, and 0x0001 extra field end-to-end without 4 GiB RAM.
    struct SparseZip64Storage {
        base_offset: u64,
        tail_bytes: Vec<u8>,
        virtual_len: u64,
    }
    impl Storage for SparseZip64Storage {
        fn len(&self) -> Result<u64, StorageError> {
            Ok(self.virtual_len)
        }
        fn read_at(&self, buf: &mut [u8], offset: u64) -> Result<usize, StorageError> {
            let mut written = 0usize;
            if offset < self.base_offset {
                let zeros = (buf.len()).min((self.base_offset - offset) as usize);
                buf[..zeros].fill(0);
                written += zeros;
            }
            let cur_off = offset + written as u64;
            if written < buf.len() && cur_off >= self.base_offset {
                let rel = (cur_off - self.base_offset) as usize;
                if rel < self.tail_bytes.len() {
                    let n = (buf.len() - written).min(self.tail_bytes.len() - rel);
                    buf[written..written + n].copy_from_slice(&self.tail_bytes[rel..rel + n]);
                    written += n;
                }
            }
            Ok(written)
        }
        fn write_at(&mut self, _buf: &[u8], _offset: u64) -> Result<usize, StorageError> {
            Ok(0)
        }
        fn truncate(&mut self, len: u64) -> Result<(), StorageError> {
            self.virtual_len = len;
            Ok(())
        }
        fn sync(&mut self) -> Result<(), StorageError> {
            Ok(())
        }
    }

    let base_offset: u64 = 0x1_0000_0100; // > 4 GiB!
    let data = b"Real ZIP64 deflated payload beyond 4 GiB boundary!".repeat(5);
    let crc = compute_crc32(&data);
    let compressed = encode_deflate(&data, 6).unwrap();
    let local =
        build_local_header_and_payload("big64/file.txt", 8, crc, &compressed, data.len() as u64);

    let cd_offset = base_offset + local.len() as u64;
    let cd = build_central_directory_and_eocd(
        &[engine::zip::ZipEntryBuildInfo {
            name: "big64/file.txt".into(),
            compression_method: 8,
            crc32: crc,
            compressed_size: compressed.len() as u64,
            uncompressed_size: data.len() as u64,
            local_header_offset: base_offset,
        }],
        cd_offset,
    );

    let mut tail_bytes = Vec::new();
    tail_bytes.extend_from_slice(&local);
    tail_bytes.extend_from_slice(&cd);
    let total_virtual = base_offset + tail_bytes.len() as u64;

    let mut storage = SparseZip64Storage {
        base_offset,
        tail_bytes,
        virtual_len: total_virtual,
    };

    let entries = parse_central_directory(&storage).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].header_offset, base_offset);

    let mut world = FakeWorld::new(Vec::new(), None);
    let sum = extract_zip(
        &mut storage,
        &mut world.output,
        &mut world.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(sum.extracted_count, 1);
    assert_eq!(storage.len().unwrap(), 0);
    assert_eq!(
        world.output.read_file(Path::new("big64/file.txt")).unwrap(),
        data
    );
}

#[test]
fn test_zip_bit3_data_descriptor_entries() {
    // Build a ZIP where the Local File Header has bit 3 set and zeroed CRC/sizes (streaming zip)
    let payload_data = b"Streamed entry with bit 3 data descriptor!".to_vec();
    let crc = compute_crc32(&payload_data);
    let deflated = encode_deflate(&payload_data, 6).unwrap();

    let mut archive = Vec::new();
    let lfh_offset = 0u64;
    let name = b"streamed.txt";
    archive.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    archive.extend_from_slice(&20u16.to_le_bytes());
    archive.extend_from_slice(&(1u16 << 3).to_le_bytes()); // Bit 3 Data Descriptor flag!
    archive.extend_from_slice(&8u16.to_le_bytes()); // Deflate
    archive.extend_from_slice(&0u16.to_le_bytes());
    archive.extend_from_slice(&0x5421u16.to_le_bytes());
    archive.extend_from_slice(&0u32.to_le_bytes()); // CRC zeroed in LFH
    archive.extend_from_slice(&0u32.to_le_bytes()); // comp zeroed in LFH
    archive.extend_from_slice(&0u32.to_le_bytes()); // uncomp zeroed in LFH
    archive.extend_from_slice(&(name.len() as u16).to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes());
    archive.extend_from_slice(name);
    archive.extend_from_slice(&deflated);
    // Append Data Descriptor (PK\x07\x08 + crc + comp + uncomp)
    archive.extend_from_slice(&0x0807_4b50u32.to_le_bytes());
    archive.extend_from_slice(&crc.to_le_bytes());
    archive.extend_from_slice(&(deflated.len() as u32).to_le_bytes());
    archive.extend_from_slice(&(payload_data.len() as u32).to_le_bytes());

    let cd_offset = archive.len() as u64;
    let cd = build_central_directory_and_eocd(
        &[engine::zip::ZipEntryBuildInfo {
            name: "streamed.txt".into(),
            compression_method: 8,
            crc32: crc,
            compressed_size: deflated.len() as u64,
            uncompressed_size: payload_data.len() as u64,
            local_header_offset: lfh_offset,
        }],
        cd_offset,
    );
    archive.extend_from_slice(&cd);

    let mut world = FakeWorld::new(archive, None);
    let sum = extract_zip(
        &mut world.storage,
        &mut world.output,
        &mut world.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(sum.extracted_count, 1);
    assert_eq!(world.storage.len().unwrap(), 0);
    assert_eq!(
        world.output.read_file(Path::new("streamed.txt")).unwrap(),
        payload_data
    );
}

#[test]
fn test_parallel_decode_group_commit_and_crash_recovery() {
    let entries_data: Vec<(String, Vec<u8>)> = (0..10)
        .map(|i| {
            (
                format!("file_{}.txt", i),
                format!("Repeated compressible content for entry {}!", i)
                    .repeat(20)
                    .into_bytes(),
            )
        })
        .collect();
    let refs: Vec<(&str, &[u8], bool)> = entries_data
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice(), true))
        .collect();
    let zip_bytes = make_test_zip(&refs);

    let opts = engine::ExtractOptions {
        mode: OperationMode::SpaceSaver,
        policy: SafetyPolicy::default(),
        enable_dedup: false,
        group_commit_bytes: 4096, // Group commit every 4 KB
        lag_window_entries: 0,
        parallel_decode_batch: 4, // 4-way parallel decode, ordered commit
        emit_stage_events: false,
    };

    let mut baseline = FakeWorld::new(zip_bytes.clone(), None);
    let sum = engine::extract_zip_with_options(
        &mut baseline.storage,
        &mut baseline.output,
        &mut baseline.journal,
        &opts,
        None,
        None,
        None,
    )
    .unwrap();
    let total_ops = baseline.controller.total_ops();
    assert_eq!(sum.extracted_count, 10);
    assert_eq!(baseline.storage.len().unwrap(), 0);
    for (name, data) in &entries_data {
        assert_eq!(&baseline.output.read_file(Path::new(name)).unwrap(), data);
    }

    // Crash at every op with parallel decode + group commit enabled
    for crash_at in 0..total_ops {
        let mut w = FakeWorld::new(zip_bytes.clone(), Some(crash_at));
        let res = engine::extract_zip_with_options(
            &mut w.storage,
            &mut w.output,
            &mut w.journal,
            &opts,
            None,
            None,
            None,
        );
        assert!(res.is_err());

        let mut rec = w.resume_after_crash(None);
        match inspect_recovery_state(&rec.journal).unwrap() {
            RecoveryState::Fresh => {
                engine::extract_zip_with_options(
                    &mut rec.storage,
                    &mut rec.output,
                    &mut rec.journal,
                    &opts,
                    None,
                    None,
                    None,
                )
                .unwrap();
            }
            RecoveryState::InProgress { .. } | RecoveryState::Finished => {
                resume_extract_zip(
                    &mut rec.storage,
                    &mut rec.output,
                    &mut rec.journal,
                    OperationMode::SpaceSaver,
                    &SafetyPolicy::default(),
                    false,
                    None,
                    None,
                )
                .unwrap();
            }
        }
        assert_eq!(rec.storage.len().unwrap(), 0);
        for (name, data) in &entries_data {
            assert_eq!(&rec.output.read_file(Path::new(name)).unwrap(), data);
        }
    }
}

#[test]
fn test_lag_window_rolls_back_bad_entry_without_truncating() {
    let mut zip_bytes = make_test_zip(&[
        ("e0.txt", b"Entry zero stays intact", false),
        ("e1_corrupt.txt", b"Entry one will be corrupted", false),
        ("e2.txt", b"Entry two in lag window", false),
        ("e3.txt", b"Entry three in lag window", false),
    ]);
    // Corrupt e1_corrupt.txt payload so decoding fails on the 3rd entry in descending order!
    let pos = zip_bytes
        .windows(27)
        .position(|w| w == b"Entry one will be corrupted")
        .unwrap();
    zip_bytes[pos] = b'X';
    let original_len = zip_bytes.len() as u64;

    let opts = engine::ExtractOptions {
        mode: OperationMode::SpaceSaver,
        policy: SafetyPolicy::default(),
        enable_dedup: false,
        group_commit_bytes: 0,
        lag_window_entries: 2, // Keep e3 & e2 un-truncated until e1 verifies!
        parallel_decode_batch: 1,
        emit_stage_events: false,
    };

    let mut world = FakeWorld::new(zip_bytes, None);
    let err = engine::extract_zip_with_options(
        &mut world.storage,
        &mut world.output,
        &mut world.journal,
        &opts,
        None,
        None,
        None,
    );
    assert!(matches!(
        err,
        Err(EngineError::Storage(StorageError::CrcMismatch { .. }))
    ));
    // Because e3 and e2 were inside the 2-entry lag window, archive was NEVER truncated!
    assert_eq!(world.storage.len().unwrap(), original_len);
    // And lag-window files were rolled back cleanly!
    assert!(!world.output.file_exists(Path::new("e3.txt")));
    assert!(!world.output.file_exists(Path::new("e2.txt")));
}

#[test]
fn test_reed_solomon_recovers_two_lost_shards() {
    let payload = b"Reed-Solomon GF(2^8) parity test payload covering multiple blocks!".repeat(10);
    let (shards, orig_len) = engine::split_into_shards(&payload, 4);
    let rs = engine::ReedSolomon::new(4, 2).unwrap();
    let parity = rs.encode_parity(&shards).unwrap();

    // Lose data shard 1 and data shard 3, recover using data 0,2 + parity 0,1!
    let mut damaged: Vec<Option<Vec<u8>>> = shards.into_iter().map(Some).collect();
    damaged[1] = None;
    damaged[3] = None;
    for p in parity {
        damaged.push(Some(p));
    }

    let recovered = rs.reconstruct_data(&damaged).unwrap();
    let restored = engine::join_shards(&recovered, orig_len);
    assert_eq!(restored, payload);
}

#[test]
fn test_native_fold_format_zstd_seekable_encryption_and_rs_repair() {
    // 300 KiB payload (> 256 KiB SEEKABLE_FRAME_CHUNK) -> produces 2 seekable zstd frames!
    let big_data: Vec<u8> = (0..300_000).map(|i| ((i * 31) % 251) as u8).collect();
    let small_data = b"Encrypted Fold entry #2!".to_vec();

    let mut comp_world = FakeWorld::new(Vec::new(), None);
    comp_world
        .source_manager
        .add_source("big.bin", big_data.clone());
    comp_world
        .source_manager
        .add_source("note.txt", small_data.clone());

    let comp_sum = engine::compress_fold(
        &mut comp_world.storage,
        &mut comp_world.source_manager,
        &mut comp_world.journal,
        OperationMode::SpaceSaver,
        DeletePolicy::PermanentDelete,
        3,
        Some("hunter2-fold-secret"),
        true,
        None,
        None,
    )
    .unwrap();
    assert_eq!(comp_sum.packed_count, 2);
    assert!(!comp_world
        .source_manager
        .source_exists(Path::new("big.bin")));
    assert!(!comp_world
        .source_manager
        .source_exists(Path::new("note.txt")));

    let fold_bytes = comp_world.storage.get_data();
    let probe_world = FakeWorld::new(fold_bytes.clone(), None);
    assert_eq!(
        detect_format(&probe_world.storage).unwrap(),
        ArchiveFormat::Fold
    );
    let footer = engine::parse_fold_footer(&probe_world.storage).unwrap();
    assert!(footer.encrypted);
    assert!(footer.recovery.is_some());
    assert_eq!(footer.entries[0].frames.len(), 2);

    // Wrong password MUST be rejected before any destructive truncation!
    let mut wrong_world = FakeWorld::new(fold_bytes.clone(), None);
    let orig_len = wrong_world.storage.len().unwrap();
    let err = engine::extract_fold(
        &mut wrong_world.storage,
        &mut wrong_world.output,
        &mut wrong_world.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        Some("wrong-pass"),
        None,
        None,
    );
    assert!(matches!(err, Err(EngineError::WrongPassword)));
    assert_eq!(wrong_world.storage.len().unwrap(), orig_len);

    // Simulate sector corruption inside the protected block region (flip bytes at offset 40..44)!
    let mut corrupted_bytes = fold_bytes;
    corrupted_bytes[40] ^= 0xFF;
    corrupted_bytes[41] ^= 0x5A;

    // Extract with SpaceSaver mode: Reed-Solomon auto-repairs the damaged shard and extracts intact!
    let mut ext_world = FakeWorld::new(corrupted_bytes, None);
    let ext_sum = engine::extract_fold(
        &mut ext_world.storage,
        &mut ext_world.output,
        &mut ext_world.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        Some("hunter2-fold-secret"),
        None,
        None,
    )
    .unwrap();
    assert_eq!(ext_sum.extracted_count, 2);
    assert_eq!(ext_world.storage.len().unwrap(), 0);
    assert_eq!(
        ext_world.output.read_file(Path::new("big.bin")).unwrap(),
        big_data
    );
    assert_eq!(
        ext_world.output.read_file(Path::new("note.txt")).unwrap(),
        small_data
    );
}

#[test]
fn test_nested_archive_preview_without_extracting() {
    let inner_zip = make_test_zip(&[("inner/secret.txt", b"Deep nested text", true)]);
    let outer_zip = make_test_zip(&[
        ("top.txt", b"Top level", false),
        ("nested.zip", &inner_zip, false),
    ]);

    let world = FakeWorld::new(outer_zip, None);
    let nodes = engine::preview_archive_nested(&world.storage, 4).unwrap();
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[0].name, "top.txt");
    assert!(nodes[0].children.is_empty());

    assert_eq!(nodes[1].name, "nested.zip");
    assert_eq!(nodes[1].format, Some(ArchiveFormat::Zip));
    assert_eq!(nodes[1].children.len(), 1);
    assert_eq!(nodes[1].children[0].name, "inner/secret.txt");
    // Ensure nothing was extracted onto FakeOutput
    assert!(world.output.list_files().is_empty());
}

#[test]
fn test_plain_language_recovery_summary() {
    let f1 = b"File one".to_vec();
    let f2 = b"File two".to_vec();
    let zip_bytes = make_test_zip(&[("keep_a.txt", &f1, false), ("keep_b.txt", &f2, false)]);

    // Crash midway through extract after first entry finishes
    let mut baseline = FakeWorld::new(zip_bytes.clone(), None);
    extract_zip(
        &mut baseline.storage,
        &mut baseline.output,
        &mut baseline.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    )
    .unwrap();
    let mid = (baseline.controller.total_ops() * 2) / 3;

    let mut world = FakeWorld::new(zip_bytes, Some(mid));
    let _ = extract_zip(
        &mut world.storage,
        &mut world.output,
        &mut world.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    );
    let recovered = world.resume_after_crash(None);
    let report = engine::describe_recovery_state(&recovered.journal).unwrap();
    assert_eq!(report.direction, "extract");
    assert_eq!(report.completed_items, vec!["keep_b.txt".to_string()]);
    assert_eq!(report.remaining_items, vec!["keep_a.txt".to_string()]);
    assert!(report.plain_language_summary.contains("keep_b.txt"));
    assert!(report.plain_language_summary.contains("keep_a.txt"));
    assert!(report
        .plain_language_summary
        .contains("safely extracted on disk"));
}

#[test]
fn test_per_file_status_transitions_and_crc_failure_reason() {
    use engine::{extract_zip_with_options, ExtractOptions, FileStatus};

    let f1 = b"Alpha payload".to_vec();
    let f2 = b"Beta payload".to_vec();
    let zip_bytes = make_test_zip(&[("a.txt", &f1, false), ("b.txt", &f2, false)]);

    let mut world = FakeWorld::new(zip_bytes.clone(), None);
    let mut events = Vec::new();
    let mut on_progress = |ev: engine::ProgressEvent| {
        events.push(ev);
    };

    let opts = ExtractOptions {
        mode: OperationMode::SpaceSaver,
        emit_stage_events: true,
        ..Default::default()
    };

    extract_zip_with_options(
        &mut world.storage,
        &mut world.output,
        &mut world.journal,
        &opts,
        None,
        None,
        Some(&mut on_progress),
    )
    .unwrap();

    let b_statuses: Vec<FileStatus> = events
        .iter()
        .filter(|e| e.current_file == "b.txt")
        .filter_map(|e| e.file_status)
        .collect();
    assert_eq!(
        b_statuses,
        vec![
            FileStatus::Decoding,
            FileStatus::Verifying,
            FileStatus::Done
        ]
    );
    assert!(
        events
            .iter()
            .filter_map(|e| e.journal_seq)
            .max()
            .unwrap_or(0)
            >= 2
    );

    // Corrupt a payload byte so CRC32 fails on the first decoded entry
    let mut bad_zip = zip_bytes;
    let payload_pos = bad_zip
        .windows(f2.len())
        .position(|w| w == f2.as_slice())
        .unwrap();
    bad_zip[payload_pos] ^= 0xFF;

    let mut bad_world = FakeWorld::new(bad_zip, None);
    let mut fail_events = Vec::new();
    let mut on_fail = |ev: engine::ProgressEvent| {
        fail_events.push(ev);
    };
    let res = extract_zip_with_options(
        &mut bad_world.storage,
        &mut bad_world.output,
        &mut bad_world.journal,
        &opts,
        None,
        None,
        Some(&mut on_fail),
    );
    assert!(res.is_err());
    let failed = fail_events
        .iter()
        .find(|e| e.file_status == Some(FileStatus::Failed))
        .expect("Expected Failed ProgressEvent");
    let reason = failed.failure_reason.as_deref().unwrap_or("");
    assert!(
        reason.starts_with("CRC32 mismatch, expected "),
        "Unexpected failure reason: {}",
        reason
    );
}

#[test]
fn test_finalize_partial_extract_keeps_done_and_rewrites_valid_zip() {
    let f1 = b"First entry remains in zip".to_vec();
    let f2 = b"Second entry stays extracted on disk".to_vec();
    let zip_bytes = make_test_zip(&[("first.txt", &f1, false), ("second.txt", &f2, false)]);

    let mut baseline = FakeWorld::new(zip_bytes.clone(), None);
    extract_zip(
        &mut baseline.storage,
        &mut baseline.output,
        &mut baseline.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    )
    .unwrap();
    let mid = (baseline.controller.total_ops() * 2) / 3;

    let mut crashed = FakeWorld::new(zip_bytes, Some(mid));
    let _ = extract_zip(
        &mut crashed.storage,
        &mut crashed.output,
        &mut crashed.journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    );
    let mut recovered = crashed.resume_after_crash(None);
    let kept =
        engine::finalize_partial_extract(&mut recovered.storage, &mut recovered.journal).unwrap();
    assert_eq!(kept, 1);
    assert!(recovered.output.file_exists(Path::new("second.txt")));

    let remaining = parse_central_directory(&recovered.storage).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].name, "first.txt");
    assert_eq!(
        engine::inspect_recovery_state(&recovered.journal).unwrap(),
        engine::RecoveryState::Finished
    );
}

#[test]
fn test_finalize_partial_compress_keeps_packed_and_validates_zip() {
    let f1 = b"Tiny".to_vec(); // stored (< compressed)
    let f2 = vec![b'Z'; 4096]; // deflate
    let mut baseline = FakeWorld::new(Vec::new(), None);
    baseline.source_manager.add_source("a_tiny.txt", f1.clone());
    baseline.source_manager.add_source("b_big.bin", f2.clone());
    baseline.source_manager.add_source("c_tail.bin", f2.clone());
    compress_zip(
        &mut baseline.storage,
        &mut baseline.source_manager,
        &mut baseline.journal,
        OperationMode::SpaceSaver,
        DeletePolicy::PermanentDelete,
        6,
        None,
        None,
    )
    .unwrap();
    let mid = (baseline.controller.total_ops() * 3) / 4;

    let mut crashed = FakeWorld::new(Vec::new(), Some(mid));
    crashed.source_manager.add_source("a_tiny.txt", f1.clone());
    crashed.source_manager.add_source("b_big.bin", f2.clone());
    crashed.source_manager.add_source("c_tail.bin", f2.clone());
    let _ = compress_zip(
        &mut crashed.storage,
        &mut crashed.source_manager,
        &mut crashed.journal,
        OperationMode::SpaceSaver,
        DeletePolicy::PermanentDelete,
        6,
        None,
        None,
    );

    let mut recovered = crashed.resume_after_crash(None);
    let kept =
        engine::finalize_partial_compress(&mut recovered.storage, &mut recovered.journal).unwrap();
    assert!(kept >= 2);
    assert_eq!(
        engine::inspect_recovery_state(&recovered.journal).unwrap(),
        engine::RecoveryState::Finished
    );

    // Verify the finalized partial ZIP parses and extracts both Stored & Deflate entries cleanly
    let ents = parse_central_directory(&recovered.storage).unwrap();
    assert_eq!(ents.len(), kept);
    let mut check_out = storage::FakeOutput::new(storage::CrashController::new(None));
    let mut check_journal = storage::FakeJournal::new(storage::CrashController::new(None));
    let sum = extract_zip(
        &mut recovered.storage,
        &mut check_out,
        &mut check_journal,
        OperationMode::Safe,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(sum.extracted_count, kept);
    assert_eq!(check_out.read_file(Path::new("a_tiny.txt")).unwrap(), f1);
    assert_eq!(check_out.read_file(Path::new("b_big.bin")).unwrap(), f2);
}

#[test]
fn test_safety_policy_default_unlimited_size() {
    let policy = SafetyPolicy::default();
    assert_eq!(policy.max_total_size, u64::MAX);
    assert_eq!(policy.max_file_count, usize::MAX);
}

#[test]
fn test_zip64_near_u64_limit_fields() {
    use engine::zip::{build_central_directory_and_eocd, ZipEntryBuildInfo, METHOD_DEFLATE};

    let huge_offset = u64::MAX - 8192;
    let huge_size = 500_u64 * 1024 * 1024 * 1024; // 500 GiB
    let entries = vec![ZipEntryBuildInfo {
        name: "huge_500gb.iso".into(),
        compression_method: METHOD_DEFLATE,
        crc32: 0x1234_5678,
        compressed_size: huge_size / 2,
        uncompressed_size: huge_size,
        local_header_offset: 0,
    }];
    let cd = build_central_directory_and_eocd(&entries, huge_offset);
    assert!(cd.len() > 76);
    // Verify ZIP64 EOCD signature (0x06064b50) is emitted for 500 GiB / near-u64 offset
    assert!(cd.windows(4).any(|w| w == [0x50, 0x4b, 0x06, 0x06]));
}

#[test]
fn test_many_tiny_files_streaming_flat_memory() {
    let src_dir = tempfile::tempdir().unwrap();
    let out_dir = tempfile::tempdir().unwrap();
    let arc_dir = tempfile::tempdir().unwrap();
    let arc_path = arc_dir.path().join("many_tiny.zip");

    let count = 1_000usize;
    for i in 0..count {
        let sub = src_dir.path().join(format!("d{}", i % 20));
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join(format!("f_{}.txt", i)), format!("item-{}", i)).unwrap();
    }

    let mut storage = storage::FileStorage::create(&arc_path).unwrap();
    let mut sources = storage::FileSourceManager::new(src_dir.path().to_path_buf());
    let mut journal =
        storage::FileJournal::open_or_create(&arc_dir.path().join("many.fold-journal")).unwrap();
    let comp = compress_zip(
        &mut storage,
        &mut sources,
        &mut journal,
        OperationMode::Safe,
        DeletePolicy::PermanentDelete,
        1,
        None,
        None,
    )
    .unwrap();
    assert_eq!(comp.packed_count, count);

    let mut out = storage::DirOutput::new(out_dir.path().to_path_buf());
    let mut journal2 =
        storage::FileJournal::open_or_create(&arc_dir.path().join("many2.fold-journal")).unwrap();
    let ext = extract_zip(
        &mut storage,
        &mut out,
        &mut journal2,
        OperationMode::Safe,
        &SafetyPolicy::default(),
        None,
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(ext.extracted_count, count);
    assert_eq!(
        std::fs::read_to_string(out_dir.path().join("d0/f_0.txt")).unwrap(),
        "item-0"
    );
}

#[test]
fn test_storage_reader_writer_and_zip64_header_patching() {
    use engine::zip::{
        patch_local_header_sizes, resolve_local_data_offset, write_local_header_placeholder,
        StorageReader, StorageWriter, METHOD_DEFLATE, STREAM_CHUNK_SIZE,
    };
    use std::io::{Read, Write};

    let mut world = FakeWorld::new(Vec::new(), None);

    // 1. Standard (< 4 GiB) placeholder + patch
    let hdr_off = 0u64;
    let data_off = write_local_header_placeholder(
        &mut world.storage,
        hdr_off,
        "regular.bin",
        METHOD_DEFLATE,
        0x1234_5678,
        4096,
    )
    .unwrap();
    assert_eq!(
        resolve_local_data_offset(&world.storage, hdr_off).unwrap(),
        data_off
    );

    let payload = vec![0xABu8; STREAM_CHUNK_SIZE + 123];
    let written = {
        let mut writer = StorageWriter::new(&mut world.storage, data_off);
        writer.write_all(&payload).unwrap();
        writer.flush().unwrap();
        assert_eq!(writer.current_offset(), data_off + payload.len() as u64);
        writer.bytes_written()
    };
    assert_eq!(written, payload.len() as u64);

    patch_local_header_sizes(
        &mut world.storage,
        hdr_off,
        "regular.bin".len(),
        written,
        4096,
    )
    .unwrap();
    // Offset must not shift after patching
    assert_eq!(
        resolve_local_data_offset(&world.storage, hdr_off).unwrap(),
        data_off
    );

    // Read back via StorageReader (verify 1 MiB chunking)
    {
        let mut reader = StorageReader::new(&world.storage, data_off, written);
        let mut first_buf = vec![0u8; STREAM_CHUNK_SIZE + 512];
        let n1 = reader.read(&mut first_buf).unwrap();
        assert_eq!(n1, STREAM_CHUNK_SIZE);
        assert_eq!(reader.remaining(), 123);
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).unwrap();
        assert_eq!(rest.len(), 123);
        let mut combined = first_buf[..n1].to_vec();
        combined.extend_from_slice(&rest);
        assert_eq!(combined, payload);
    }

    // 2. ZIP64 (>= 0xFFFF_FFFF) placeholder + patch reserves 20-byte extra field
    let z64_off = data_off + written;
    let z64_uncomp = 50u64 * 1024 * 1024 * 1024; // 50 GiB
    let z64_comp = 5u64 * 1024 * 1024 * 1024; // 5 GiB
    let z64_data_off = write_local_header_placeholder(
        &mut world.storage,
        z64_off,
        "huge_50gb.bin",
        METHOD_DEFLATE,
        0xDEAD_BEEF,
        z64_uncomp,
    )
    .unwrap();
    assert_eq!(
        z64_data_off,
        z64_off + 30 + "huge_50gb.bin".len() as u64 + 20
    );
    patch_local_header_sizes(
        &mut world.storage,
        z64_off,
        "huge_50gb.bin".len(),
        z64_comp,
        z64_uncomp,
    )
    .unwrap();
    assert_eq!(
        resolve_local_data_offset(&world.storage, z64_off).unwrap(),
        z64_data_off
    );

    // Verify 64-bit compressed_size in ZIP64 extra field
    let mut comp_bytes = [0u8; 8];
    world
        .storage
        .read_at(
            &mut comp_bytes,
            z64_off + 30 + "huge_50gb.bin".len() as u64 + 12,
        )
        .unwrap();
    assert_eq!(u64::from_le_bytes(comp_bytes), z64_comp);
}

#[test]
fn test_streaming_compress_and_extract_over_16mib() {
    let tmp = tempfile::tempdir().unwrap();
    let src_dir = tmp.path().join("src");
    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&src_dir).unwrap();
    std::fs::create_dir_all(&out_dir).unwrap();

    // Create a 17 MiB file (> 16 MiB streaming threshold) and a small file
    let large_len = 17 * 1024 * 1024 + 321;
    let mut large_data = vec![0u8; large_len];
    for (i, b) in large_data.iter_mut().enumerate() {
        *b = ((i * 31 + (i >> 8)) & 0xFF) as u8;
    }
    let small_data = b"small companion file".to_vec();

    std::fs::write(src_dir.join("large_stream.bin"), &large_data).unwrap();
    std::fs::write(src_dir.join("small.txt"), &small_data).unwrap();

    let expected_large_crc = compute_crc32(&large_data);
    let expected_large_sha = compute_sha256(&large_data);

    // 1. Deflate compress in SpaceSaver mode
    let archive_path = tmp.path().join("stream_deflate.zip");
    let journal_path = tmp.path().join("stream_deflate.journal");
    {
        let mut storage = FileStorage::create(&archive_path).unwrap();
        let mut sources = FileSourceManager::new(src_dir.clone());
        let mut journal = FileJournal::open_or_create(&journal_path).unwrap();
        let sum = compress_zip(
            &mut storage,
            &mut sources,
            &mut journal,
            OperationMode::SpaceSaver,
            DeletePolicy::PermanentDelete,
            1,
            None,
            None,
        )
        .unwrap();
        assert_eq!(sum.packed_count, 2);
        assert!(!src_dir.join("large_stream.bin").exists());
        assert!(!src_dir.join("small.txt").exists());
    }

    // 2. Verify-only extract exercises streaming verification
    {
        let storage = FileStorage::open_read_only(&archive_path).unwrap();
        let count = verify_only_extract(&storage, &SafetyPolicy::default()).unwrap();
        assert_eq!(count, 2);
    }

    // 3. Streaming extract in SpaceSaver mode with parallel_decode_batch > 1
    {
        let mut storage = FileStorage::open(&archive_path).unwrap();
        let mut output = DirOutput::new(out_dir.clone());
        let mut journal = FileJournal::open_or_create(&journal_path).unwrap();
        let opts = engine::ExtractOptions {
            mode: OperationMode::SpaceSaver,
            policy: SafetyPolicy::default(),
            enable_dedup: false,
            group_commit_bytes: 1024 * 1024,
            lag_window_entries: 1,
            parallel_decode_batch: 4,
            emit_stage_events: true,
        };
        let sum = engine::extract_zip_with_options(
            &mut storage,
            &mut output,
            &mut journal,
            &opts,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(sum.extracted_count, 2);
        assert_eq!(sum.bytes_extracted, (large_len + small_data.len()) as u64);
        assert_eq!(storage.len().unwrap(), 0);
    }

    let extracted_large = std::fs::read(out_dir.join("large_stream.bin")).unwrap();
    assert_eq!(extracted_large.len(), large_len);
    assert_eq!(compute_crc32(&extracted_large), expected_large_crc);
    assert_eq!(compute_sha256(&extracted_large), expected_large_sha);
    assert_eq!(
        std::fs::read(out_dir.join("small.txt")).unwrap(),
        small_data
    );

    // 4. Stored (level 0) streaming compress + Safe streaming extract
    let stored_archive = tmp.path().join("stream_stored.zip");
    let stored_journal = tmp.path().join("stream_stored.journal");
    let out_stored = tmp.path().join("out_stored");
    std::fs::create_dir_all(&out_stored).unwrap();
    {
        let mut storage = FileStorage::create(&stored_archive).unwrap();
        let mut sources = FileSourceManager::new(out_dir.clone());
        let mut journal = FileJournal::open_or_create(&stored_journal).unwrap();
        let sum = compress_zip(
            &mut storage,
            &mut sources,
            &mut journal,
            OperationMode::Safe,
            DeletePolicy::PermanentDelete,
            0,
            None,
            None,
        )
        .unwrap();
        assert_eq!(sum.packed_count, 2);
    }
    {
        let mut storage = FileStorage::open(&stored_archive).unwrap();
        let mut output = DirOutput::new(out_stored.clone());
        let mut journal = FileJournal::open_or_create(&stored_journal).unwrap();
        let sum = extract_zip(
            &mut storage,
            &mut output,
            &mut journal,
            OperationMode::Safe,
            &SafetyPolicy::default(),
            None,
            false,
            None,
            None,
        )
        .unwrap();
        assert_eq!(sum.extracted_count, 2);
    }
    let extracted_stored = std::fs::read(out_stored.join("large_stream.bin")).unwrap();
    assert_eq!(compute_crc32(&extracted_stored), expected_large_crc);
    assert_eq!(compute_sha256(&extracted_stored), expected_large_sha);
}
