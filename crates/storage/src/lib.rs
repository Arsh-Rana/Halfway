pub mod error;
pub mod fake;
pub mod journal;
pub mod probe;
pub mod real;
pub mod saf;
pub mod traits;

pub use error::StorageError;
pub use fake::{
    CrashController, FakeJournal, FakeOutput, FakeSourceManager, FakeStorage, FakeWorld,
};
pub use journal::{
    parse_and_verify_lines, JournalEntryMeta, JournalEnvelope, JournalRecord, SourceFileInfo,
};
pub use probe::{
    check_fat32_4gb_limit, evaluate_probe_measurements, free_bytes_at, probe_space_saver_support,
    probe_storage_provider, probe_storage_provider_with_size, SpaceSaverProbeResult,
};
pub use real::{
    read_motw_stream, write_motw_stream, DirOutput, FileJournal, FileSourceManager, FileStorage,
};
#[cfg(unix)]
pub use saf::{available_bytes_for_fd, SafFdStorage};
pub use saf::{is_permission_or_media_lost, SafOutput, SafSourceManager, SafTreeBridge};
pub use traits::{Journal, Output, SourceManager, Storage};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn test_fake_world_basic_io() {
        let mut world = FakeWorld::new(vec![1, 2, 3, 4, 5], None);
        assert_eq!(world.storage.len().unwrap(), 5);

        let mut buf = [0u8; 3];
        assert_eq!(world.storage.read_at(&mut buf, 1).unwrap(), 3);
        assert_eq!(buf, [2, 3, 4]);

        world.storage.truncate(2).unwrap();
        assert_eq!(world.storage.len().unwrap(), 2);
    }

    #[test]
    fn test_fake_world_crash_injection() {
        // Crash after 2 operations
        let mut world = FakeWorld::new(vec![1, 2, 3, 4, 5], Some(2));
        assert!(world.storage.len().is_ok()); // Op 1
        let mut buf = [0u8; 2];
        assert!(world.storage.read_at(&mut buf, 0).is_ok()); // Op 2
                                                             // Op 3 should crash
        let err = world.storage.truncate(2);
        assert!(matches!(err, Err(StorageError::SimulatedCrash)));

        // Resume after crash
        let mut recovered = world.resume_after_crash(None);
        assert!(recovered.storage.truncate(2).is_ok());
        assert_eq!(recovered.storage.len().unwrap(), 2);
    }

    #[test]
    fn test_atomic_write_and_checksum_verification() {
        let mut world = FakeWorld::new(Vec::new(), None);
        let data = b"Hello, Fold!";

        let mut hasher = crc32fast::Hasher::new();
        hasher.update(data);
        let crc = hasher.finalize();

        // Write with correct CRC
        let res = world
            .output
            .write_file_atomic(Path::new("test.txt"), data, crc, None);
        assert!(res.is_ok());
        assert!(world.output.file_exists(Path::new("test.txt")));
        assert_eq!(world.output.read_file(Path::new("test.txt")).unwrap(), data);

        // Bad CRC must be rejected
        let bad_res = world
            .output
            .write_file_atomic(Path::new("bad.txt"), data, crc + 1, None);
        assert!(matches!(bad_res, Err(StorageError::CrcMismatch { .. })));
        assert!(!world.output.file_exists(Path::new("bad.txt")));
    }

    #[test]
    fn test_journal_checksum_and_redundant_backup_recovery() {
        let mut world = FakeWorld::new(Vec::new(), None);
        world.journal.append(&JournalRecord::BeginExtract).unwrap();
        world
            .journal
            .append(&JournalRecord::ExtractDone {
                entry_index: 0,
                name: "a.txt".into(),
                offset: 0,
                truncated_to: 0,
            })
            .unwrap();

        // Corrupt primary (torn line) -> backup copy cleanly recovers!
        world.journal.truncate_primary_last_line();
        let recs = world.journal.read_records().unwrap();
        assert_eq!(recs.len(), 2);

        // Now corrupt backup too -> both corrupted MUST return CorruptJournal error!
        world.journal.corrupt_backup_last_line();
        let err = world.journal.read_records();
        assert!(matches!(err, Err(StorageError::CorruptJournal(_))));
    }

    #[test]
    fn test_real_file_journal_self_healing_from_backup() {
        let dir = tempfile::tempdir().unwrap();
        let j_path = dir.path().join("archive.fold-journal");
        let bak_path = FileJournal::backup_path_for(&j_path);

        {
            let mut j = FileJournal::open_or_create(&j_path).unwrap();
            j.append(&JournalRecord::BeginExtract).unwrap();
            j.append(&JournalRecord::Finished).unwrap();
        }

        // Corrupt primary on disk
        std::fs::write(&j_path, "{corrupted_json\n").unwrap();

        let j2 = FileJournal::open_or_create(&j_path).unwrap();
        let recs = j2.read_records().unwrap();
        assert_eq!(recs.len(), 2);
        // Primary should also have self-healed from backup!
        let primary_content = std::fs::read_to_string(&j_path).unwrap();
        let backup_content = std::fs::read_to_string(&bak_path).unwrap();
        assert_eq!(primary_content, backup_content);
    }

    #[test]
    fn test_filesystem_space_saver_probe_and_cow_detection() {
        // Real temp dir probe (normal NTFS / ext4 reclaims space on truncate)
        let dir = tempfile::tempdir().unwrap();
        let real_probe = probe_space_saver_support(dir.path()).unwrap();
        assert!(
            real_probe.supported,
            "Expected probe to pass on local FS: {:?}",
            real_probe
        );

        // Simulated CoW snapshot / non-reclaiming volume -> disabled!
        let cow_probe =
            evaluate_probe_measurements(100_000_000, 96_000_000, 96_000_000, 4 * 1024 * 1024);
        assert!(!cow_probe.supported);
        assert_eq!(cow_probe.bytes_reclaimed, 0);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn test_windows_motw_zone_identifier_propagation() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("downloaded.zip");
        std::fs::write(&archive_path, b"dummy").unwrap();
        let zone = b"[ZoneTransfer]\r\nZoneId=3\r\n";
        write_motw_stream(&archive_path, zone).unwrap();

        let out_dir = dir.path().join("extracted");
        let mut output = DirOutput::with_motw_source(out_dir.clone(), &archive_path);
        let data = b"extracted executable or doc";
        let mut h = crc32fast::Hasher::new();
        h.update(data);
        output
            .write_file_atomic(Path::new("payload.txt"), data, h.finalize(), None)
            .unwrap();

        let propagated = read_motw_stream(&out_dir.join("payload.txt")).unwrap();
        assert_eq!(propagated, zone);
    }

    #[test]
    fn test_probe_storage_provider_falls_back_when_truncate_fails() {
        struct NoTruncateStorage(Vec<u8>);
        impl Storage for NoTruncateStorage {
            fn len(&self) -> Result<u64, StorageError> {
                Ok(self.0.len() as u64)
            }
            fn read_at(&self, buf: &mut [u8], offset: u64) -> Result<usize, StorageError> {
                let start = (offset as usize).min(self.0.len());
                let n = (self.0.len() - start).min(buf.len());
                buf[..n].copy_from_slice(&self.0[start..start + n]);
                Ok(n)
            }
            fn write_at(&mut self, buf: &[u8], offset: u64) -> Result<usize, StorageError> {
                let end = offset as usize + buf.len();
                if self.0.len() < end {
                    self.0.resize(end, 0);
                }
                self.0[offset as usize..end].copy_from_slice(buf);
                Ok(buf.len())
            }
            fn truncate(&mut self, _len: u64) -> Result<(), StorageError> {
                Err(StorageError::Unsupported(
                    "Cloud provider does not support ftruncate".into(),
                ))
            }
            fn sync(&mut self) -> Result<(), StorageError> {
                Ok(())
            }
        }

        let mut st = NoTruncateStorage(Vec::new());
        let res = probe_storage_provider_with_size(&mut st, 64 * 1024, &|| Ok(100_000_000));
        assert!(!res.supported);
        assert!(res.reason.contains("cannot truncate"));
    }
}
