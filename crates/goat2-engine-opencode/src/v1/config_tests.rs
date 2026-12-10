use super::resolve_config_content;
use serde_json::{Value, json};

#[test]
fn launch_then_inherited_then_default_and_invalid_preserved() {
    assert_eq!(
        resolve_config_content(Some("launch"), Some("inherited"), &[]),
        "launch"
    );
    assert_eq!(
        resolve_config_content(None, Some("inherited"), &[]),
        "inherited"
    );
    assert_eq!(resolve_config_content(None, None, &[]), "{}");
    for invalid in ["not-json", "[]", "null", "true"] {
        assert_eq!(
            resolve_config_content(Some(invalid), None, &["/skills".into()]),
            invalid
        );
    }
}

#[test]
fn merges_unique_trimmed_extra_paths_and_preserves_other_config() {
    let base = r#"{"model":"a/b","skills":{"paths":["/existing",null," "],"urls":["https://example.invalid"]}}"#;
    let result = resolve_config_content(
        Some(base),
        None,
        &["/existing".into(), " /new ".into(), "/new".into()],
    );
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap(),
        json!({"model":"a/b","skills":{"paths":["/existing","/new"],"urls":["https://example.invalid"]}})
    );
}
