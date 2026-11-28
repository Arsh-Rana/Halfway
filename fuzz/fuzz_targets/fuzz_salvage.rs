#![no_main]
use libfuzzer_sys::fuzz_target;
use storage::FakeWorld;
use engine::salvage_local_headers;

fuzz_target!(|data: &[u8]| {
    let world = FakeWorld::new(data.to_vec(), None);
    let _ = salvage_local_headers(&world.storage);
});
