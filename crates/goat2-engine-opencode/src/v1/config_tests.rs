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

#[test]
fn a_model_that_asks_for_thinking_titles_gets_the_beta_header() {
    let beta = "thinking-display-titles-2026-12-01";
    let titles = json!({"thinking": {"type": "adaptive", "display": "titles"}});
    let config = json!({"provider": {"anthropic": {"models": {
        "options": {"options": titles},
        "variant": {"variants": {"high": titles, "low": {}}, "headers": {"Anthropic-Beta": "a-1", "x": "y"}},
        "plain": {"options": {"thinking": {"display": "summarized"}}, "headers": {"anthropic-beta": "a-1"}},
    }}}});
    let read = |content: &str| {
        let value: Value = serde_json::from_str(content).unwrap();
        value["provider"]["anthropic"]["models"].clone()
    };
    for skills in [vec![], vec!["/skills".to_owned()]] {
        let models = read(&resolve_config_content(
            Some(&config.to_string()),
            None,
            &skills,
        ));
        assert_eq!(
            models["options"]["headers"],
            json!({"anthropic-beta": beta})
        );
        assert_eq!(
            models["variant"]["headers"],
            json!({"Anthropic-Beta": format!("a-1,{beta}"), "x": "y"})
        );
        assert_eq!(
            models["plain"],
            config["provider"]["anthropic"]["models"]["plain"]
        );
    }
    for same in ["{ \"provider\": {} }", "{ // titles\n}", "[\"titles\"]"] {
        assert_eq!(resolve_config_content(Some(same), None, &[]), same);
    }
}
