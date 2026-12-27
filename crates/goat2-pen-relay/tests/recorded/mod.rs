//! What the Go relay answered in the parity tests, recorded in `tests/go_recorded/` from Go built at goat2 2b747c0bf5.
//! Each answer is stored with what it was given (the relay's flags, or a digest of the input), so a changed scenario
//! cannot be compared with an answer to another one.
#![allow(dead_code)]

use std::path::PathBuf;

use serde_json::Value;
use sha2::{Digest as _, Sha256};

pub fn sha256(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Go's answer to `scenario`, which was given `given`.
pub fn go_answer(suite: &str, scenario: &str, given: &Value) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/go_recorded")
        .join(format!("{suite}.json"));
    let all: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let one = &all[scenario];
    assert_eq!(
        &one["given"], given,
        "{scenario}: Go was asked something else"
    );
    one["go"].clone()
}

/// A transcript's lines.
pub fn go_lines(suite: &str, scenario: &str, flags: &[&str]) -> Vec<String> {
    serde_json::from_value(go_answer(suite, scenario, &serde_json::json!(flags))).unwrap()
}
