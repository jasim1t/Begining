#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        hello_rust::db::migrate(&mut connection).unwrap();
        let transaction = connection.transaction().unwrap();
        let _ =
            hello_rust::db::import_lines(&transaction, std::path::Path::new("fuzz.jsonl"), text);
    }
});
