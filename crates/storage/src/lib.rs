pub mod error;
pub mod fake;
pub mod journal;
pub mod real;
pub mod traits;

pub use error::StorageError;
pub use fake::{
    CrashController, FakeJournal, FakeOutput, FakeSourceManager, FakeStorage, FakeWorld,
};
pub use journal::{JournalEntryMeta, JournalRecord, SourceFileInfo};
pub use real::{DirOutput, FileJournal, FileSourceManager, FileStorage};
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
}
