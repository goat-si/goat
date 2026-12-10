use super::resolve;
use serde_json::json;

#[test]
fn merges_v2_skill_paths_and_preserves_existing_fields() {
    let result = resolve(
        r#"{"skills":["/existing","",7],"other":true}"#,
        &[
            " /new ".into(),
            "/new".into(),
            "/existing".into(),
            " ".into(),
        ],
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&result).unwrap(),
        json!({"skills":["/existing","/new"],"other":true})
    );
}

#[test]
fn leaves_invalid_or_incompatible_config_and_empty_additions_untouched() {
    for base in ["not-json", "[]", r#"{"skills":{"paths":["/old"]}}"#] {
        assert_eq!(resolve(base, &["/new".into()]), base);
    }
    let base = " { \"skills\": [] } ";
    assert_eq!(resolve(base, &[" ".into()]), base);
}
