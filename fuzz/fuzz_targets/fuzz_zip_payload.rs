#![no_main]
use libfuzzer_sys::fuzz_target;
use engine::zip::{METHOD_DEFLATE, METHOD_STORED};
use engine::decode_entry_payload;

fuzz_target!(|data: &[u8]| {
    if data.len() < 4 {
        return;
    }
    let method = if (data[0] & 1) == 0 {
        METHOD_STORED
    } else {
        METHOD_DEFLATE
    };
    let declared_size = u16::from_le_bytes([data[1], data[2]]) as u64;
    let payload = &data[3..];
    // Cap at 1 MiB during fuzzing so OOM cannot occur
    let _ = decode_entry_payload(payload, method, declared_size, 1024 * 1024);
});
