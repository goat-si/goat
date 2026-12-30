use super::*;

fn sample_all_features_card() -> GenUiCardSpec {
    let mut initial_state = BTreeMap::new();
    initial_state.insert("query".into(), GenUiStateValue::String("release".into()));
    initial_state.insert("enabled".into(), GenUiStateValue::Bool(true));
    initial_state.insert("count".into(), GenUiStateValue::Number(3.0));
    initial_state.insert("env".into(), GenUiStateValue::String("staging".into()));
    initial_state.insert("tab".into(), GenUiStateValue::String("overview".into()));

    let mut intents = BTreeMap::new();
    intents.insert(
        "send".into(),
        GenUiIntent::SendPrompt {
            prompt_template: "Run check for {{env}}".into(),
        },
    );
    intents.insert(
        "submit".into(),
        GenUiIntent::SubmitForm {
            title: Some("Deploy config".into()),
            fields: vec!["env".into(), "enabled".into()],
        },
    );
    intents.insert(
        "toggle_env".into(),
        GenUiIntent::SetState {
            state_key: "env".into(),
            value: GenUiStateValue::String("prod".into()),
        },
    );
    intents.insert("reset".into(), GenUiIntent::ResetState {});
    intents.insert(
        "copy".into(),
        GenUiIntent::CopyText {
            text_template: "env={{env}}".into(),
        },
    );
    intents.insert(
        "open".into(),
        GenUiIntent::OpenFile {
            relative_path: "crates/goat2-contracts/src/genui.rs".into(),
            line: Some(1),
        },
    );
    intents.insert(
        "propose_cmd".into(),
        GenUiIntent::RunCommandProposal {
            command_template: "cargo test -p goat2-contracts".into(),
            rationale: Some("Verify contract tests".into()),
        },
    );
    intents.insert("dismiss".into(), GenUiIntent::Dismiss {});

    GenUiCardSpec {
        version: GENUI_CARD_PROTOCOL_VERSION,
        card_id: "card-full-22".into(),
        title: Some("Release Readiness".into()),
        subtitle: Some("Interactive declarative card".into()),
        initial_state,
        bindings: vec![
            GenUiStateBinding::Value {
                node_id: "input-query".into(),
                state_key: "query".into(),
                default_value: Some(GenUiStateValue::String(String::new())),
            },
            GenUiStateBinding::Visibility {
                node_id: "callout-warn".into(),
                state_key: "enabled".into(),
                op: GenUiConditionOp::Truthy,
                compare_to: None,
            },
            GenUiStateBinding::Disabled {
                node_id: "btn-send".into(),
                state_key: "enabled".into(),
                op: GenUiConditionOp::Falsy,
                compare_to: None,
            },
            GenUiStateBinding::TextTemplate {
                node_id: "text-summary".into(),
                template: "Target: {{env}} ({{count}})".into(),
            },
            GenUiStateBinding::Computed {
                target_key: "total_items".into(),
                op: GenUiComputedOp::Count,
                source_keys: vec!["query".into(), "env".into()],
                separator: None,
            },
        ],
        intents,
        dismissible: Some(true),
        root: GenUiNode::Stack {
            id: "root".into(),
            direction: Some(GenUiDirection::Vertical),
            gap: Some(GenUiSpacing::Default),
            align: Some(GenUiAlign::Stretch),
            justify: Some(GenUiJustify::Start),
            wrap: Some(false),
            children: vec![
                GenUiNode::Heading {
                    id: "h1".into(),
                    text: "Summary".into(),
                    level: Some(2),
                },
                GenUiNode::Text {
                    id: "text-summary".into(),
                    text: "Target".into(),
                    style: Some(GenUiTextStyle::Body),
                    tone: Some(GenUiTone::Neutral),
                },
                GenUiNode::Badge {
                    id: "badge-1".into(),
                    label: "Ready".into(),
                    tone: Some(GenUiTone::Info),
                },
                GenUiNode::Grid {
                    id: "grid-1".into(),
                    columns: 2,
                    gap: Some(GenUiSpacing::Compact),
                    children: vec![
                        GenUiNode::Metric {
                            id: "metric-1".into(),
                            label: "Suites".into(),
                            value: "22".into(),
                            delta: Some("+4".into()),
                            unit: Some("pass".into()),
                        },
                        GenUiNode::Progress {
                            id: "prog-1".into(),
                            value: 75.0,
                            max: Some(100.0),
                            label: Some("Coverage".into()),
                        },
                    ],
                },
                GenUiNode::Divider {
                    id: "div-1".into(),
                    label: Some("Details".into()),
                },
                GenUiNode::Spacer {
                    id: "sp-1".into(),
                    size: Some(GenUiSpacing::Compact),
                },
                GenUiNode::Section {
                    id: "sec-1".into(),
                    title: "Metadata".into(),
                    collapsible: Some(true),
                    default_collapsed: Some(false),
                    children: vec![
                        GenUiNode::KeyValue {
                            id: "kv-1".into(),
                            items: vec![GenUiKeyValueItem {
                                key: "Crate".into(),
                                value: "goat2-contracts".into(),
                                mono: Some(true),
                            }],
                        },
                        GenUiNode::Table {
                            id: "tbl-1".into(),
                            columns: vec![
                                GenUiTableColumn {
                                    key: "name".into(),
                                    label: "Check".into(),
                                    align: Some(GenUiAlign::Start),
                                    numeric: Some(false),
                                },
                                GenUiTableColumn {
                                    key: "ms".into(),
                                    label: "Time".into(),
                                    align: Some(GenUiAlign::End),
                                    numeric: Some(true),
                                },
                            ],
                            rows: vec![vec!["contracts".into(), "120".into()]],
                            caption: Some("Gate timing".into()),
                        },
                        GenUiNode::Code {
                            id: "code-1".into(),
                            code: "cargo test -p goat2-contracts".into(),
                            language: Some("bash".into()),
                            copyable: Some(true),
                        },
                        GenUiNode::Callout {
                            id: "callout-warn".into(),
                            title: Some("Zero egress".into()),
                            body: "Rendered natively without iframes or network calls.".into(),
                            tone: Some(GenUiTone::Neutral),
                        },
                        GenUiNode::List {
                            id: "list-1".into(),
                            style: Some(GenUiListStyle::Checklist),
                            items: vec![GenUiListItem {
                                text: "All 22 nodes validated".into(),
                                checked: Some(true),
                            }],
                        },
                    ],
                },
                GenUiNode::Tabs {
                    id: "tabs-1".into(),
                    state_key: Some("tab".into()),
                    tabs: vec![GenUiTabItem {
                        id: "overview".into(),
                        label: "Controls".into(),
                        children: vec![
                            GenUiNode::TextInput {
                                id: "input-query".into(),
                                label: "Notes".into(),
                                state_key: "query".into(),
                                placeholder: Some("Enter notes".into()),
                                multiline: Some(false),
                                submit_intent_id: Some("send".into()),
                            },
                            GenUiNode::Select {
                                id: "sel-env".into(),
                                label: "Environment".into(),
                                state_key: "env".into(),
                                options: vec![
                                    GenUiSelectOption {
                                        value: "staging".into(),
                                        label: "Staging".into(),
                                        description: None,
                                    },
                                    GenUiSelectOption {
                                        value: "prod".into(),
                                        label: "Production".into(),
                                        description: None,
                                    },
                                ],
                            },
                            GenUiNode::Toggle {
                                id: "tog-1".into(),
                                label: "Enable checks".into(),
                                state_key: "enabled".into(),
                                description: Some("Require green gates".into()),
                            },
                            GenUiNode::Slider {
                                id: "sld-1".into(),
                                label: "Retries".into(),
                                state_key: "count".into(),
                                min: 0.0,
                                max: 10.0,
                                step: Some(1.0),
                                unit: Some("x".into()),
                            },
                            GenUiNode::RadioGroup {
                                id: "rad-1".into(),
                                label: "Mode".into(),
                                state_key: "env".into(),
                                options: vec![GenUiSelectOption {
                                    value: "staging".into(),
                                    label: "Staging".into(),
                                    description: Some("Safe default".into()),
                                }],
                            },
                            GenUiNode::Button {
                                id: "btn-send".into(),
                                label: "Run Check".into(),
                                intent_id: "send".into(),
                                variant: Some(GenUiButtonVariant::Primary),
                                disabled: Some(false),
                            },
                        ],
                    }],
                },
            ],
        },
    }
}

#[test]
fn validates_and_roundtrips_all_22_nodes_5_bindings_8_intents() {
    let card = sample_all_features_card();
    assert_eq!(card.bindings.len(), GENUI_STATE_BINDING_COUNT);
    assert_eq!(card.intents.len(), GENUI_INTENT_KIND_COUNT);
    validate_genui_card(&card).expect("valid card");
    let encoded = serde_json::to_string(&card).expect("serialize");
    let decoded: GenUiCardSpec = serde_json::from_str(&encoded).expect("deserialize");
    assert_eq!(decoded, card);
}

#[test]
fn shared_uniqueness_vectors_match_the_typescript_validator() {
    let vectors: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("unique_vectors.json")).expect("vectors");
    for vector in vectors {
        let card = serde_json::json!({"version": 1, "cardId": "c", "root": vector["root"]});
        let result = validate_genui_card(&serde_json::from_value(card).expect("card"));
        let code = result.err().map(|error| error.code);
        assert_eq!(code, vector["code"].as_str(), "{}", vector["name"]);
    }
}

#[test]
fn rejects_egress_scripts_path_traversal_and_prototype_pollution() {
    let mut card = sample_all_features_card();
    card.title = Some("See https://evil.example/pixel.png".into());
    assert_eq!(
        validate_genui_card(&card).unwrap_err().code,
        "egress_or_script_blocked"
    );

    let mut script_card = sample_all_features_card();
    script_card.subtitle = Some("<script>alert(1)</script>".into());
    assert_eq!(
        validate_genui_card(&script_card).unwrap_err().code,
        "egress_or_script_blocked"
    );

    let mut traversal_card = sample_all_features_card();
    traversal_card.intents.insert(
        "open".into(),
        GenUiIntent::OpenFile {
            relative_path: "../etc/passwd".into(),
            line: None,
        },
    );
    assert_eq!(
        validate_genui_card(&traversal_card).unwrap_err().code,
        "unsafe_path"
    );

    let mut proto_card = sample_all_features_card();
    proto_card
        .initial_state
        .insert("__proto__".into(), GenUiStateValue::Bool(true));
    assert_eq!(
        validate_genui_card(&proto_card).unwrap_err().code,
        "forbidden_key"
    );
}

#[test]
fn open_file_line_bounds_match_ts_validator() {
    let mut bad_zero = sample_all_features_card();
    bad_zero.intents.insert(
        "open_zero".into(),
        GenUiIntent::OpenFile {
            relative_path: "src/main.rs".into(),
            line: Some(0),
        },
    );
    assert_eq!(
        validate_genui_card(&bad_zero).unwrap_err().code,
        "invalid_line"
    );

    let mut bad_huge = sample_all_features_card();
    bad_huge.intents.insert(
        "open_huge".into(),
        GenUiIntent::OpenFile {
            relative_path: "src/main.rs".into(),
            line: Some(1_000_001),
        },
    );
    assert_eq!(
        validate_genui_card(&bad_huge).unwrap_err().code,
        "invalid_line"
    );
}

#[test]
fn code_comments_allowed_while_protocol_relative_urls_blocked() {
    let mut ok_comment = sample_all_features_card();
    ok_comment.root = GenUiNode::Code {
        id: "snippet".into(),
        code: "// safe comment\nlet x = 1; // inline comment".into(),
        language: Some("rust".into()),
        copyable: Some(true),
    };
    validate_genui_card(&ok_comment).expect("code comments with // should pass");

    let mut bad_url = sample_all_features_card();
    bad_url.title = Some("Fetch //evil.example/track.gif".into());
    assert_eq!(
        validate_genui_card(&bad_url).unwrap_err().code,
        "egress_or_script_blocked"
    );
}

/// Review r2 P1-6: a home-folder path is never workspace-relative.
#[test]
fn genui_relative_path_refuses_home_folder_paths() {
    for path in ["~/Documents/example.txt", "~", "~other/notes.md"] {
        assert!(super::validate_genui_relative_path(path).is_err(), "{path}");
    }
    assert!(super::validate_genui_relative_path("docs/~draft.md").is_ok());
}

/// Shared with packages/goat2-client/src/genui/genui.test.ts: both validators must agree on every
/// vector (ASCII-only case folding, the same protocol-relative host scan, the same path rules).
const CONFORMANCE_VECTORS: &str = include_str!("text_vectors.json");

#[test]
fn shared_zero_egress_text_vectors_match_the_typescript_validator() {
    let vectors: serde_json::Value = serde_json::from_str(CONFORMANCE_VECTORS).unwrap();
    for vector in vectors["text"].as_array().unwrap() {
        let text = vector["text"].as_str().unwrap();
        let blocked = vector["blocked"].as_bool().unwrap();
        let mut card = sample_all_features_card();
        card.title = Some(text.to_owned());
        let result = validate_genui_card(&card);
        if blocked {
            assert_eq!(
                result.unwrap_err().code,
                "egress_or_script_blocked",
                "{text:?}"
            );
        } else {
            assert!(result.is_ok(), "{text:?}: {result:?}");
        }
    }
}

#[test]
fn shared_relative_path_vectors_match_the_typescript_validator() {
    let vectors: serde_json::Value = serde_json::from_str(CONFORMANCE_VECTORS).unwrap();
    for vector in vectors["paths"].as_array().unwrap() {
        let path = vector["path"].as_str().unwrap();
        let ok = vector["ok"].as_bool().unwrap();
        assert_eq!(
            super::validate_genui_relative_path(path).is_ok(),
            ok,
            "{path:?}"
        );
    }
    // Lengths are UTF-8 bytes: 300 two-byte characters exceed 512.
    assert!(super::validate_genui_relative_path(&"\u{e9}".repeat(256)).is_ok());
    assert!(super::validate_genui_relative_path(&"\u{e9}".repeat(257)).is_err());
}

#[test]
fn text_length_counts_characters_like_the_typescript_validator() {
    let mut card = sample_all_features_card();
    card.title = Some("\u{1F642}".repeat(MAX_GENUI_STRING_CHARS));
    assert!(validate_genui_card(&card).is_ok());
    card.title = Some("\u{1F642}".repeat(MAX_GENUI_STRING_CHARS + 1));
    assert_eq!(
        validate_genui_card(&card).unwrap_err().code,
        "string_too_long"
    );
}

/// Pinned in packages/goat2-client/src/genui/validate.test.ts too: neither suite can drop, edit or
/// fork the shared vectors without failing both.
const CONFORMANCE_VECTORS_SHA256: &str =
    "6aacdcd8957cc78a13c9fa1bb8d0e597f82a321e1b453732dc47975252c0ae72";

#[test]
fn shared_vector_file_is_the_pinned_one() {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(CONFORMANCE_VECTORS.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(hex, CONFORMANCE_VECTORS_SHA256);
    let vectors: serde_json::Value = serde_json::from_str(CONFORMANCE_VECTORS).unwrap();
    assert_eq!(vectors["text"].as_array().unwrap().len(), 52);
    assert_eq!(vectors["paths"].as_array().unwrap().len(), 12);
    assert_eq!(vectors["whitespace"].as_array().unwrap().len(), 25);
}

#[test]
fn every_unicode_white_space_scalar_is_a_protocol_relative_boundary() {
    let vectors: serde_json::Value = serde_json::from_str(CONFORMANCE_VECTORS).unwrap();
    let listed: Vec<u32> = vectors["whitespace"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| u32::try_from(v.as_u64().unwrap()).unwrap())
        .collect();
    // The listed scalars are exactly Rust's char::is_whitespace (Unicode White_Space).
    let rust: Vec<u32> = (0..=0x10_FFFF_u32)
        .filter_map(char::from_u32)
        .filter(|c| c.is_whitespace())
        .map(u32::from)
        .collect();
    assert_eq!(listed, rust);
    for scalar in listed {
        let ws = char::from_u32(scalar).unwrap();
        let mut card = sample_all_features_card();
        card.title = Some(format!("{ws}//evil.example"));
        assert_eq!(
            validate_genui_card(&card).unwrap_err().code,
            "egress_or_script_blocked",
            "U+{scalar:04X}"
        );
        card.title = Some(format!("note{ws}// comment"));
        assert!(validate_genui_card(&card).is_ok(), "U+{scalar:04X}");
    }
}
