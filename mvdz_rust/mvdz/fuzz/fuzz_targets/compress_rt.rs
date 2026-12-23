#![no_main]
//! Any bytes must round-trip and produce the same file at any thread count.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    let file = mvdz::fuzz::encode(bytes, 1).expect("compress");
    assert!(mvdz::fuzz::decode(&file, 1).expect("decode") == bytes);
    assert!(mvdz::fuzz::decode(&file, 2).expect("decode") == bytes);
    assert!(mvdz::fuzz::encode(bytes, 2).expect("compress") == file);
});
