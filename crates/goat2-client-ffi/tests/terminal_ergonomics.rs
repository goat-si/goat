//! Replays the vectors that also hold the Swift and Kotlin stand-ins for this library to the same rules.

use goat2_client_ffi::domains_mvp_ffi::{terminal_key_bar, terminal_pinch_font_size};
use serde_json::{Value, json};

fn cases(name: &str) -> Vec<Value> {
    let all: Value =
        serde_json::from_str(include_str!("fixtures/terminal-ergonomics.json")).expect("fixture");
    all[name].as_array().expect("array").clone()
}

#[test]
fn key_bars() {
    for case in cases("keyBars") {
        let keys: Vec<Value> = terminal_key_bar(case["isMac"] == true)
            .into_iter()
            .map(|key| json!({ "id": key.id, "bytes": key.bytes }))
            .collect();
        assert_eq!(json!(keys), case["keys"]);
    }
}

#[test]
fn pinches() {
    for case in cases("pinches") {
        let number = |name: &str| case[name].as_f64().expect("number");
        let size = terminal_pinch_font_size(number("start"), number("scale"));
        assert_eq!(size, number("size"), "{case}");
    }
    // JSON has no such numbers.
    assert_eq!(terminal_pinch_font_size(12.0, f64::NAN), 12.0);
    assert_eq!(terminal_pinch_font_size(12.0, f64::INFINITY), 12.0);
    assert_eq!(terminal_pinch_font_size(f64::NAN, 1.0), 6.0);
}
