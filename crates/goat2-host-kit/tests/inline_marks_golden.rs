//! The shared cases of inline marks (`fixtures/inline_marks_vectors.json`).

use goat2_contracts::inline_marks::{
    parse_inline_marks, parse_inline_marks_streaming, strip_inline_marks,
    strip_inline_marks_streaming,
};
use serde_json::{Value, json};

#[test]
fn every_case_reads_as_the_shared_vectors_say() {
    let vectors: Value =
        serde_json::from_str(include_str!("fixtures/inline_marks_vectors.json")).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    assert!(cases.len() >= 60);
    for case in cases {
        let input = case["input"].as_str().unwrap();
        let streaming = case["streaming"] == true;
        let (marked, stripped) = if streaming {
            (
                parse_inline_marks_streaming(input),
                strip_inline_marks_streaming(input),
            )
        } else {
            (parse_inline_marks(input), strip_inline_marks(input))
        };
        let marks: Vec<Value> = marked
            .marks
            .iter()
            .map(|m| json!({"start": m.utf16_start, "end": m.utf16_end, "rank": m.rank, "tone": m.tone}))
            .collect();
        assert_eq!(
            json!({"text": marked.text, "marks": marks}),
            json!({"text": case["text"], "marks": case["marks"]}),
            "{}",
            case["name"]
        );
        assert_eq!(stripped, marked.text, "{}", case["name"]);
    }
}
