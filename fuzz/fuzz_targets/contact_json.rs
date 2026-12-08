#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() <= 16 * 1024 {
        let _ = hello_rust::models::parse_contact_json(data);
    }
});
