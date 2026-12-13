use super::*;
use crate::{
    ALWAYS_LOAD_META_KEYS, always_load_meta_map, shapes::INVALID_PARAMS_SCHEMA_HINT_MAX_BYTES,
    shapes::invalid_params_schema_hint, shapes::invalid_params_schema_hint_with_budget,
    with_always_load_meta,
};
use serde_json::json;

#[test]
fn rejects_external_and_traversal_refs_and_unallowlisted_schemas() {
    let bad_refs = [
        json!({"type": "object", "properties": {"a": {"$ref": "file:///etc/passwd"}}}),
        json!({"type": "object", "properties": {"a": {"$ref": "../secret.json"}}}),
        json!({"type": "object", "properties": {"a": {"$ref": "..\\secret.json"}}}),
        json!({"type": "object", "properties": {"a": {"$ref": "%2e%2e/secret.json"}}}),
        json!({"type": "object", "properties": {"a": {"$ref": "http://169.254.169.254/latest"}}}),
        json!({"type": "object", "properties": {"a": {"$ref": "https://evil.example/s.json"}}}),
        json!({"type": "object", "properties": {"a": {"$dynamicRef": "https://evil.example/d.json"}}}),
        json!({"type": "object", "properties": {"a": {"$recursiveRef": "file:///tmp/x"}}}),
        json!({"type": "object", "properties": {"a": {"$ref": "#anchor_not_pointer"}}}),
        json!({"type": "object", "properties": {"a": {"$ref": 123}}}),
        json!({"type": "object", "dependencies": {"x": {"$ref": "file:///etc/shadow"}}}),
        json!({"$schema": "file:///etc/passwd", "type": "object", "properties": {}}),
        json!({"$schema": "../local.schema.json", "type": "object", "properties": {}}),
        json!({"$schema": "http://169.254.169.254/meta", "type": "object", "properties": {}}),
        json!({"$schema": "https://evil.example/draft.json", "type": "object", "properties": {}}),
        json!({"$schema": 42, "type": "object", "properties": {}}),
    ];

    for schema in bad_refs {
        let err = sanitize_mcp_schema(schema.clone()).unwrap_err();
        assert!(
            matches!(err, SchemaSanitizeError::ExternalRefRejected { .. }),
            "expected ExternalRefRejected for {schema}, got {err:?}"
        );
    }
}

#[test]
fn allows_standard_draft_schema_uris_and_strips_them() {
    for uri in [
        "https://json-schema.org/draft/2020-12/schema",
        "http://json-schema.org/draft-07/schema#",
        "https://json-schema.org/draft/2019-09/schema",
    ] {
        let out = sanitize_mcp_schema(json!({
            "$schema": uri,
            "type": "object",
            "properties": {"name": {"type": "string"}}
        }))
        .unwrap();
        assert!(out.get("$schema").is_none(), "{uri}: {out}");
        assert_eq!(out["properties"]["name"]["type"], "string");
    }
}

#[test]
fn keyword_aware_walk_preserves_properties_named_after_keywords_and_literal_data() {
    let schema = json!({
        "type": "object",
        "properties": {
            "$ref": {"type": "string", "description": "git ref"},
            "additionalProperties": true,
            "exampleData": {
                "type": "object",
                "default": {"$ref": "https://example.com/data-not-schema", "additionalProperties": true},
                "examples": [{"$schema": "file:///literal-example"}]
            },
            "literalConst": {
                "const": {"$ref": "http://example.com/literal"}
            }
        }
    });
    let out = sanitize_mcp_schema(schema).unwrap();
    assert_eq!(out["properties"]["$ref"]["type"], "string");
    assert_eq!(out["properties"]["additionalProperties"], json!(true));
    assert_eq!(
        out["properties"]["exampleData"]["default"]["$ref"],
        "https://example.com/data-not-schema"
    );
    assert_eq!(
        out["properties"]["literalConst"]["const"]["$ref"],
        "http://example.com/literal"
    );
}

#[test]
fn diet_strips_noise_and_sorts_keys_deterministically() {
    let schema = json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["reqNullable", "count"],
        "properties": {
            "zOpt": {
                "anyOf": [{"type": "string"}, {"type": "null"}],
                "description": "optional string"
            },
            "optTypeArray": {
                "type": ["integer", "null"],
                "minimum": -9007199254740991i64,
                "maximum": 9007199254740991i64
            },
            "reqNullable": {
                "anyOf": [{"type": "string"}, {"type": "null"}]
            },
            "count": {
                "type": "integer",
                "minimum": 1,
                "maximum": 65536
            },
            "jsonFallback": {
                "anyOf": [
                    {"type": "object", "additionalProperties": true, "properties": {"k": {"type": "string"}}},
                    {"type": "string", "contentMediaType": "application/json"}
                ]
            },
            "boolNoise": {
                "type": "boolean",
                "enum": [true, false]
            },
            "mixedEnum": {
                "type": "string",
                "enum": ["fast", 1, null, "slow"]
            },
            "intEnumNoise": {
                "enum": [1, 2, 3]
            },
            "impossibleStringEnum": {
                "type": "string",
                "enum": [1, 2]
            }
        }
    });

    let out = sanitize_mcp_schema(schema).unwrap();
    assert!(out.get("additionalProperties").is_none());
    assert_eq!(out["required"], json!(["count", "reqNullable"]));
    assert_eq!(out["properties"]["zOpt"]["type"], "string");
    assert_eq!(out["properties"]["zOpt"]["description"], "optional string");
    assert!(out["properties"]["zOpt"].get("anyOf").is_none());

    assert_eq!(out["properties"]["optTypeArray"]["type"], "integer");
    assert!(out["properties"]["optTypeArray"].get("minimum").is_none());
    assert!(out["properties"]["optTypeArray"].get("maximum").is_none());

    // Required nullable field MUST preserve null branch.
    assert_eq!(
        out["properties"]["reqNullable"]["anyOf"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // Real numeric bounds stay.
    assert_eq!(out["properties"]["count"]["minimum"], 1);
    assert_eq!(out["properties"]["count"]["maximum"], 65536);

    // application/json string fallback stripped and unwrapped to object.
    assert_eq!(out["properties"]["jsonFallback"]["type"], "object");
    assert!(out["properties"]["jsonFallback"].get("anyOf").is_none());
    assert!(
        out["properties"]["jsonFallback"]
            .get("additionalProperties")
            .is_none()
    );

    // Non-string enum noise stripped cleanly.
    assert!(out["properties"]["boolNoise"].get("enum").is_none());
    assert_eq!(
        out["properties"]["mixedEnum"]["enum"],
        json!(["fast", "slow"])
    );
    assert!(out["properties"]["intEnumNoise"].get("enum").is_none());
    assert_eq!(out["properties"]["intEnumNoise"]["type"], "integer");
    // Empty enum removed instead of emitting invalid `"enum": []`.
    assert!(
        out["properties"]["impossibleStringEnum"]
            .get("enum")
            .is_none()
    );

    // Deterministic key order check via serialized JSON string.
    let s1 = canonical_json_string(&out);
    let keys_reordered = sanitize_mcp_schema(json!({
        "properties": out["properties"],
        "required": ["reqNullable", "count"],
        "type": "object"
    }))
    .unwrap();
    let s2 = canonical_json_string(&keys_reordered);
    assert_eq!(s1, s2);
}

#[test]
fn non_string_enum_opt_out_preserves_numeric_and_null_enums() {
    let schema = json!({
        "type": "object",
        "properties": {
            "level": {"enum": [1, 2, 3]},
            "flag": {"enum": [null, 2.5]}
        }
    });
    let opts = SchemaSanitizeOptions {
        strip_non_string_enums: false,
        ..Default::default()
    };
    let out = sanitize_mcp_schema_with_options(schema, opts).unwrap();
    assert_eq!(out["properties"]["level"]["enum"], json!([1, 2, 3]));
    assert_eq!(out["properties"]["flag"]["enum"], json!([null, 2.5]));
}

#[test]
fn flattens_tagged_anyof_and_allof_and_rejects_unflattenable_top_level_combinators() {
    let tagged_root = json!({
        "anyOf": [
            {
                "type": "object",
                "properties": {
                    "kind": {"const": "click"},
                    "x": {"type": "integer"}
                },
                "required": ["kind", "x"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "kind": {"enum": ["type"]},
                    "text": {"type": "string"}
                },
                "required": ["kind", "text"],
                "additionalProperties": false
            }
        ]
    });
    let flattened = sanitize_mcp_schema(tagged_root).unwrap();
    assert_eq!(flattened["type"], "object");
    assert!(flattened.get("anyOf").is_none());
    assert_eq!(
        flattened["properties"]["kind"]["enum"],
        json!(["click", "type"])
    );
    assert_eq!(flattened["properties"]["x"]["type"], "integer");
    assert_eq!(flattened["properties"]["text"]["type"], "string");
    // anyOf required merges by intersection.
    assert_eq!(flattened["required"], json!(["kind"]));
    assert_eq!(flattened["additionalProperties"], false);

    // allOf object merge uses union of required keys.
    let allof_root = json!({
        "allOf": [
            {"type": "object", "properties": {"a": {"type": "string"}}, "required": ["a"]},
            {"type": "object", "properties": {"b": {"type": "integer"}}, "required": ["b"]}
        ]
    });
    let merged = sanitize_mcp_schema(allof_root).unwrap();
    assert_eq!(merged["type"], "object");
    assert!(merged.get("allOf").is_none());
    assert_eq!(merged["required"], json!(["a", "b"]));

    // Unflattenable top-level unions rejected EVEN when `type: "object"` is present.
    for (kw, bad) in [
        (
            "oneOf",
            json!({"oneOf": [{"type": "string"}, {"type": "number"}]}),
        ),
        (
            "anyOf",
            json!({"anyOf": [{"type": "string"}, {"type": "number"}]}),
        ),
        (
            "anyOf",
            json!({"type": "object", "anyOf": [{"required": ["a"]}, {"required": ["b"]}]}),
        ),
        (
            "not",
            json!({"type": "object", "not": {"required": ["secret"]}}),
        ),
    ] {
        let err = sanitize_mcp_schema(bad.clone()).unwrap_err();
        assert_eq!(
            err,
            SchemaSanitizeError::TopLevelCombinatorRejected { keyword: kw },
            "{bad}"
        );
    }
}

#[test]
fn normalizes_internal_refs_and_stops_dag_expansion_dos() {
    // Valid internal $ref + root self-ref cycle terminates cleanly.
    let cyclic = json!({
        "type": "object",
        "$defs": {
            "Item": {"type": "object", "properties": {"self": {"$ref": "#"}}}
        },
        "properties": {"item": {"$ref": "#/$defs/Item"}}
    });
    let out = sanitize_mcp_schema(cyclic).unwrap();
    assert!(out.get("$defs").is_none());
    assert!(!out.to_string().contains("$ref"), "{out}");
    assert_eq!(
        out["properties"]["item"]["properties"]["self"]["type"],
        "object"
    );

    // 30-level binary DAG bomb (2^30 nodes if expanded naively).
    let mut defs = Map::new();
    defs.insert("D0".into(), json!({"type": "string"}));
    for i in 1..=30 {
        let prev = format!("#/$defs/D{}", i - 1);
        defs.insert(
            format!("D{i}"),
            json!({"type": "object", "properties": {"a": {"$ref": prev}, "b": {"$ref": prev}}}),
        );
    }
    let bomb = json!({
        "type": "object",
        "$defs": defs,
        "properties": {"root": {"$ref": "#/$defs/D30"}}
    });
    let err = sanitize_mcp_schema(bomb).unwrap_err();
    assert!(
        matches!(
            err,
            SchemaSanitizeError::NodeBudgetExceeded { .. }
                | SchemaSanitizeError::DepthLimitExceeded { .. }
        ),
        "expected budget/depth rejection, got {err:?}"
    );
}

#[test]
fn invalid_params_hint_bounds_dag_dos_huge_objects_and_external_refs() {
    // 4-level 100-way DAG bomb (10^8 nodes if unguarded in compact_schema).
    let mut defs = Map::new();
    for level in 0..4 {
        let mut props = Map::new();
        for i in 0..100 {
            let child = if level == 0 {
                json!({"type": "string"})
            } else {
                json!({"$ref": format!("#/$defs/L{}", level - 1)})
            };
            props.insert(format!("p{i}"), child);
        }
        defs.insert(
            format!("L{level}"),
            json!({"type": "object", "properties": props}),
        );
    }
    let dag_bomb = json!({
        "type": "object",
        "$defs": defs,
        "properties": {"root": {"$ref": "#/$defs/L3"}}
    });
    assert_eq!(invalid_params_schema_hint(&dag_bomb), None);

    // External ref rejected.
    let ext = json!({"type": "object", "properties": {"x": {"$ref": "file:///etc/passwd"}}});
    assert_eq!(invalid_params_schema_hint(&ext), None);

    // Root $ref resolves cleanly.
    let root_ref = json!({
        "$defs": {"Root": {"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"]}},
        "$ref": "#/$defs/Root"
    });
    let hint = invalid_params_schema_hint(&root_ref).unwrap();
    assert!(hint.byte_len <= INVALID_PARAMS_SCHEMA_HINT_MAX_BYTES);
    assert_eq!(hint.schema["properties"]["id"]["type"], "string");

    // Huge 400-property object truncates cleanly within 8 KiB.
    let mut big_props = Map::new();
    for i in 0..400 {
        big_props.insert(
            format!("property_name_with_long_suffix_{i:04}"),
            json!({"type": "string", "description": "long prose description ".repeat(10)}),
        );
    }
    let huge = json!({"type": "object", "properties": big_props});
    let hint = invalid_params_schema_hint_with_budget(&huge, 512).unwrap();
    assert!(hint.truncated);
    assert!(hint.byte_len <= 512, "byte_len={}", hint.byte_len);
    assert_eq!(hint.schema.to_string().len(), hint.byte_len);
}

#[test]
fn dual_emits_always_load_meta_keys_at_zero_prompt_budget_impact() {
    assert_eq!(
        ALWAYS_LOAD_META_KEYS,
        ["anthropic/alwaysLoad", "antigravity/alwaysLoad"]
    );
    let meta = always_load_meta_map();
    assert_eq!(meta.get("anthropic/alwaysLoad"), Some(&json!(true)));
    assert_eq!(meta.get("antigravity/alwaysLoad"), Some(&json!(true)));

    let base_tool = json!({
        "name": "goat_call",
        "description": "Call tool",
        "inputSchema": {"type": "object", "properties": {}}
    });
    let decorated = with_always_load_meta(base_tool.clone());
    assert_eq!(decorated["name"], base_tool["name"]);
    assert_eq!(decorated["description"], base_tool["description"]);
    assert_eq!(decorated["inputSchema"], base_tool["inputSchema"]);
    assert_eq!(decorated["_meta"]["anthropic/alwaysLoad"], json!(true));
    assert_eq!(decorated["_meta"]["antigravity/alwaysLoad"], json!(true));
    // Registry entries themselves stay clean (no _meta leakage into goat_describe detail:"full").
    for e in crate::registry() {
        assert!(
            e.get("_meta").is_none(),
            "registry entry leaked _meta: {}",
            e["path"]
        );
    }
}

#[test]
fn payload_sanitizer_strips_nested_images_preserves_top_level_and_caps_depth_and_keys() {
    // 1. Preserves top-level MCP content image blocks, dataless descriptors, and generic API `data`.
    let legit = json!({
        "content": [
            {"type": "text", "text": "ok"},
            {"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="}
        ],
        "attachment": {"type": "image", "name": "shot.png"},
        "apiResponse": {"status": "ok", "data": {"items": [1, 2, 3]}}
    });
    let report = sanitize_mcp_payload(legit.clone());
    assert_eq!(report.stripped_images, 0);
    assert_eq!(report.value["content"][1]["data"], "iVBORw0KGgo=");
    assert_eq!(report.value["attachment"]["name"], "shot.png");
    assert_eq!(
        report.value["apiResponse"]["data"]["items"],
        json!([1, 2, 3])
    );

    // 2. Strips nested image payloads up to depth 32 (including data:image/ URIs and image blobs).
    let mut nested = json!({
        "imgObj": {"type": "image", "mimeType": "image/png", "data": "AAAA"},
        "imgBlob": {"type": "resource", "mimeType": "image/jpeg", "blob": "BBBB"},
        "imgUri": "data:image/png;base64,CCCC"
    });
    for _ in 0..20 {
        nested = json!({"wrap": nested});
    }
    let report = sanitize_mcp_payload(nested);
    assert_eq!(report.stripped_images, 3);
    assert!(!report.value.to_string().contains("AAAA"));
    assert!(!report.value.to_string().contains("BBBB"));
    assert!(!report.value.to_string().contains("CCCC"));

    // 3. Exact depth 31 strips nested image; depth >= 32 truncates without stack overflow.
    let mut depth31 = json!({"type": "image", "mimeType": "image/png", "data": "EDGE31"});
    for _ in 0..31 {
        depth31 = json!({"w": depth31});
    }
    let report31 = sanitize_mcp_payload(depth31);
    assert_eq!(report31.stripped_images, 1);
    assert!(!report31.value.to_string().contains("EDGE31"));

    let mut deep = json!({"leaf": "value"});
    for _ in 0..80 {
        deep = json!({"n": deep});
    }
    let report = sanitize_mcp_payload(deep);
    assert!(report.truncated_depth > 0);
    assert!(!report.value.to_string().contains("leaf"));

    // 4. 200-key cap per object, deterministic sorted order.
    let mut wide = Map::new();
    for i in (0..250).rev() {
        wide.insert(format!("k{i:03}"), json!(i));
    }
    let report = sanitize_mcp_payload(Value::Object(wide));
    assert_eq!(report.truncated_keys, 50);
    let obj = report.value.as_object().unwrap();
    assert_eq!(obj.len(), 200);
    assert!(obj.contains_key("k000"));
    assert!(obj.contains_key("k199"));
    assert!(!obj.contains_key("k200"));
}
