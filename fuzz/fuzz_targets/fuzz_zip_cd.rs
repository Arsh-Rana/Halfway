#![no_main]
use libfuzzer_sys::fuzz_target;
use storage::FakeWorld;
use engine::{detect_format, dry_run_extract, parse_central_directory, SafetyPolicy};

fuzz_target!(|data: &[u8]| {
    let world = FakeWorld::new(data.to_vec(), None);
    let _ = detect_format(&world.storage);
    if let Ok(entries) = parse_central_directory(&world.storage) {
        for e in &entries {
            let _ = engine::validate_entry_path_or_dir(&e.name);
        }
    }
    let _ = dry_run_extract(&world.storage, &SafetyPolicy::default());
});
