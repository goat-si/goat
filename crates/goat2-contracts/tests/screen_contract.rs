use goat2_contracts::{ScreenRunLimitsInput, ScreenRunRequest, codegen};
use serde_json::{Value, json};

fn parity(value: Value, expected: bool) {
    let schema = codegen::schema_value::<ScreenRunRequest>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let decoded = serde_json::from_value::<ScreenRunRequest>(value.clone()).is_ok();
    assert_eq!(decoded, expected, "serde: {value}");
    let source = value.get("code").and_then(Value::as_str).unwrap_or("");
    assert_eq!(
        validator.is_valid(&value),
        expected,
        "schema disagrees with serde for source of {} bytes and {} Unicode characters",
        source.len(),
        source.chars().count(),
    );
}

#[test]
fn fixtures_and_closed_fields() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/screen_run_request/example.json")).unwrap();
    parity(fixture, true);
    parity(json!({"code":"return 1"}), true);
    for value in [
        json!({}),
        json!({"code":""}),
        json!({"code":"x","clientRequestId":"id"}),
        json!({"code":"x","source":"x"}),
        json!({"code":"x","limits":{"extra":1}}),
        json!({"code":"x","reset":null}),
        json!({"code":"x","title":null}),
        json!({"code":"x","limits":null}),
        json!({"code":"x","invocationToken":null}),
    ] {
        parity(value, false);
    }
}

#[test]
fn source_boundaries_agree_where_schema_can_express_them() {
    for (source, ok) in [
        ("a".repeat(65536), true),
        ("a".repeat(65537), false),
        ("é".repeat(32768), true),
        ("😀".repeat(16384), true),
        ("a".repeat(65532) + "😀", true),
    ] {
        parity(json!({"code":source}), ok);
    }
    let source = "\u{0000}".repeat(65536);
    assert!(serde_json::to_vec(&json!({"code":source})).unwrap().len() > 393_000);
}

#[test]
fn source_schema_counts_characters_but_serde_enforces_utf8_bytes() {
    let schema = codegen::schema_value::<ScreenRunRequest>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for source in [
        "é".repeat(32768) + "a",
        "😀".repeat(16384) + "a",
        "a".repeat(65533) + "😀",
    ] {
        assert_eq!(source.len(), 65537);
        let value = json!({"code":source});
        assert!(
            validator.is_valid(&value),
            "schema counts Unicode characters"
        );
        assert!(
            serde_json::from_value::<ScreenRunRequest>(value).is_err(),
            "serde enforces UTF-8 bytes"
        );
    }
}

#[test]
fn title_and_token_boundaries_match_schema_and_debug_redacts() {
    let schema = codegen::schema_value::<ScreenRunRequest>();
    assert!(
        !schema["properties"]["title"]["pattern"]
            .as_str()
            .unwrap()
            .contains("\\u"),
        "the advertised title pattern must also work with Go RE2"
    );
    for (title, ok) in [
        ("a".repeat(80), true),
        ("a".repeat(81), false),
        ("😀".repeat(80), true),
        ("line\nline".into(), false),
        ("line\n".into(), false),
        ("line\rline".into(), false),
        ("line\u{b}line".into(), false),
        ("line\u{c}line".into(), false),
        ("line\u{85}line".into(), false),
        ("line\u{2028}line".into(), false),
        ("line\u{2029}line".into(), false),
    ] {
        parity(json!({"code":"x", "title":title}), ok);
    }
    let token = format!("scrnv1_{}", "A".repeat(43));
    for (candidate, ok) in [
        (token.clone(), true),
        (format!("scrnv1_{}", "A".repeat(42)), false),
        (format!("scrnv1_{}B", "A".repeat(42)), false),
        (format!("scrnv2_{}", "A".repeat(43)), false),
        (format!("scrnv1_{}!", "A".repeat(42)), false),
    ] {
        parity(json!({"code":"x", "invocationToken":candidate}), ok);
    }
    let request: ScreenRunRequest =
        serde_json::from_value(json!({"code":"x", "invocationToken":token})).unwrap();
    assert!(!format!("{request:?}").contains(&token));
}

#[test]
fn every_limit_has_matching_positive_lowering_only_bounds() {
    let fields = [
        ("sourceBytes", 65536),
        ("argBytes", 65536),
        ("returnBytes", 65536),
        ("consoleBytes", 16384),
        ("heapBytes", 16777216),
        ("stackBytes", 1048576),
        ("cellWallMs", 30000),
        ("callsPerCell", 16),
        ("pendingCalls", 4),
        ("treeBytes", 131072),
        ("imageBytes", 2097152),
        ("journalEntries", 64),
        ("activeChildren", 4),
    ];
    for (field, max) in fields {
        for (value, ok) in [
            (json!(1), true),
            (json!(1.0), true),
            (json!(max), true),
            (json!(0), false),
            (json!(-1), false),
            (json!(max + 1), false),
            (json!(1.5), false),
            (Value::Null, false),
        ] {
            let request = json!({"code":"x", "limits":{field:value}});
            parity(request, ok);
        }
    }
    let limits = ScreenRunLimitsInput {
        calls_per_cell: Some(17),
        ..ScreenRunLimitsInput::default()
    };
    assert!(serde_json::to_value(limits).is_err());
}
