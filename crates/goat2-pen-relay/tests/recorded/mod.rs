//! What the Go relay answered in the parity tests, recorded in `tests/go_recorded/` from Go built at goat2 2b747c0bf5.
//! Each answer is stored with what it was given (the relay's flags and a digest of the scenario, or of the input), so a changed scenario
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

/// The digest of one function's code in a test's source, from `start` to the end of the function, whitespace aside. A
/// scenario is code, so this is what ties Go's transcript to it: after any edit the transcript no longer applies.
pub fn code_of(source: &str, start: &str) -> String {
    let from = source
        .find(start)
        .unwrap_or_else(|| panic!("no {start} in the source"));
    let code = &source[from..];
    let code = &code[..code.find("\n}\n").expect("the end of the function")];
    let bare: String = code.split_whitespace().collect();
    sha256(bare.as_bytes())
}

/// A transcript's lines: what Go, started with `flags`, said to the scenario whose code has this digest.
pub fn go_lines(suite: &str, scenario: &str, flags: &[&str], code: &str) -> Vec<String> {
    let given = serde_json::json!({"flags": flags, "code": code});
    serde_json::from_value(go_answer(suite, scenario, &given)).unwrap()
}
