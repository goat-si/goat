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
        json!({"skills":["/existing","/new"],"other":true,"compaction":{"background":false}})
    );
}

#[test]
fn background_compaction_is_off_and_the_other_compaction_fields_stay() {
    let parsed =
        |base: &str| -> serde_json::Value { serde_json::from_str(&resolve(base, &[])).unwrap() };
    assert_eq!(parsed("{}"), json!({"compaction":{"background":false}}));
    assert_eq!(
        parsed(r#"{"compaction":{"background":true,"auto":false,"reserved":9},"model":"a/b"}"#),
        json!({"compaction":{"background":false,"auto":false,"reserved":9},"model":"a/b"})
    );
    let off = " { \"compaction\": { \"background\": false } } ";
    assert_eq!(resolve(off, &[]), off, "already off stays byte for byte");
}

#[test]
fn leaves_invalid_or_incompatible_config_and_empty_additions_untouched() {
    for base in ["not-json", "[]", "7", r#"{"compaction":true}"#] {
        assert_eq!(resolve(base, &[]), base);
    }
    let skills = |base: &str, add: &str| -> serde_json::Value {
        let config: serde_json::Value =
            serde_json::from_str(&resolve(base, &[add.to_owned()])).unwrap();
        config["skills"].clone()
    };
    assert_eq!(
        skills(r#"{"skills":{"paths":["/old"]}}"#, "/new"),
        json!({"paths":["/old"]})
    );
    assert_eq!(skills(r#"{"skills":[]}"#, " "), json!([]));
}

#[test]
fn whatever_asks_for_thinking_titles_gets_the_beta_header() {
    let beta = "thinking-display-titles-2026-12-01";
    let titles = serde_json::json!({"thinking": {"display": "titles"}});
    let config = serde_json::json!({
        "providers": {
            "all": {"settings": titles, "models": {"own": {"headers": {"anthropic-beta": "a-1"}}, "none": {}}},
            "some": {"headers": {"anthropic-beta": "p-1"}, "models": {
                "model": {"body": titles},
                "variants": {"variants": [{"id": "high", "settings": titles}, {"id": "low"}]},
            }},
        },
        "agents": {"plan": {"request": {"body": titles}}, "build": {"request": {"body": {}}}},
    });
    let out: serde_json::Value = serde_json::from_str(&resolve(&config.to_string(), &[])).unwrap();
    let header = |path: &str| {
        out.pointer(path)
            .and_then(|v| v["headers"]["anthropic-beta"].as_str().map(str::to_owned))
    };
    assert_eq!(header("/providers/all").as_deref(), Some(beta));
    assert_eq!(
        header("/providers/all/models/own"),
        Some(format!("a-1,{beta}"))
    );
    assert_eq!(
        header("/providers/all/models/none"),
        None,
        "the provider's header applies"
    );
    assert_eq!(
        header("/providers/some/models/model"),
        Some(format!("p-1,{beta}"))
    );
    assert_eq!(header("/providers/some/models/variants"), None);
    assert_eq!(
        header("/providers/some/models/variants/variants/0"),
        Some(format!("p-1,{beta}"))
    );
    assert_eq!(header("/providers/some/models/variants/variants/1"), None);
    assert_eq!(header("/agents/plan/request").as_deref(), Some(beta));
    assert_eq!(header("/agents/build/request"), None);
}
