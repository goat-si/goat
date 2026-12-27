//! What the Go relay answered in the parity tests, recorded in `tests/go_recorded/` from Go built at goat2 2b747c0bf5.
//! Each answer is stored with what it was given (the relay's flags, or a digest of the input), so a changed scenario
//! cannot be compared with an answer to another one.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};

pub fn sha256(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Keeps Go's answer when the test records (`PEN_RECORD_GO=1`).
pub fn record(suite: &str, scenario: &str, given: Value, go: Value) {
    static FILE: Mutex<()> = Mutex::new(());
    if std::env::var_os("PEN_RECORD_GO").is_none() {
        return;
    }
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/go_recorded")
        .join(format!("{suite}.json"));
    let mut all: Map<String, Value> = std::fs::read(&path)
        .map(|b| serde_json::from_slice(&b).unwrap())
        .unwrap_or_default();
    all.insert(
        scenario.to_owned(),
        serde_json::json!({"given": given, "go": go}),
    );
    let mut text = serde_json::to_string_pretty(&all).unwrap();
    text.push('\n');
    std::fs::write(path, text).unwrap();
}
