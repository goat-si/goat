//! The shared cases of inline marks, held by goat2-host-kit: what a phone draws is what the host says.

use goat2_client_core::inline_marks::{
    inline_mark_segments, parse_inline_marks, parse_inline_marks_streaming, resolve_mark_palette,
    strip_inline_marks,
};
use serde_json::{Value, json};

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../goat2-host-kit/tests/fixtures/inline_marks_vectors.json"
    ))
    .unwrap()
}

#[test]
fn segments_cover_the_message_and_carry_the_marks() {
    for case in vectors()["cases"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        let marked = if case["streaming"] == true {
            parse_inline_marks_streaming(input)
        } else {
            assert_eq!(case["text"], *strip_inline_marks(input), "{}", case["name"]);
            parse_inline_marks(input)
        };
        let segments = inline_mark_segments(&marked);
        let text: String = segments.iter().map(|s| s.text).collect();
        assert_eq!(case["text"], text, "{}", case["name"]);
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut at = 0;
        let mut marks = Vec::new();
        for s in &segments {
            assert_eq!(s.utf16_start, at, "{}", case["name"]);
            let slice = String::from_utf16(&units[s.utf16_start..s.utf16_end]).unwrap();
            assert_eq!(slice, s.text, "{}", case["name"]);
            at = s.utf16_end;
            if let Some(mark) = s.mark {
                marks.push(json!({
                    "start": s.utf16_start, "end": s.utf16_end, "rank": mark.rank, "tone": mark.tone
                }));
            }
        }
        assert_eq!(at, units.len(), "{}", case["name"]);
        assert_eq!(case["marks"], json!(marks), "{}", case["name"]);
    }
}

#[test]
fn a_theme_paints_every_rank_and_tone_as_the_vectors_say() {
    for case in vectors()["palette"].as_array().unwrap() {
        let config = |key: &str| serde_json::from_value(case[key].clone()).unwrap();
        let (theme, variant): (Option<_>, Option<_>) = (config("marks"), config("variantMarks"));
        let dark = case["dark"].as_bool().unwrap();
        let styles = resolve_mark_palette(theme.as_ref(), variant.as_ref(), dark);
        assert_eq!(case["styles"], json!(styles), "{}", case["name"]);
    }
}
