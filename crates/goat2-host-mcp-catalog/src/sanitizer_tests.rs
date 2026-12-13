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
        out["properties"]["exampleData"]["examples"][0]["$schema"],
        "file:///literal-example"
    );
    // Literal data that names a `$ref` is left out: generic resolvers follow a `$ref` anywhere.
    assert!(
        out["properties"]["exampleData"].get("default").is_none(),
        "{out}"
    );
    assert!(
        out["properties"]["literalConst"].get("const").is_none(),
        "{out}"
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

    // A bare top-level union with no object wrapper is rejected (wrappers fold, see
    // `object_wrapper_roots_fold_leftover_combinators_and_empty_roots_become_objects`).
    for (kw, bad) in [
        (
            "oneOf",
            json!({"oneOf": [{"type": "string"}, {"type": "number"}]}),
        ),
        (
            "anyOf",
            json!({"anyOf": [{"type": "string"}, {"type": "number"}]}),
        ),
        ("not", json!({"not": {"required": ["secret"]}})),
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

fn assert_rejected(schema: Value) {
    let result = sanitize_mcp_schema(schema.clone());
    assert!(
        result.is_err(),
        "expected rejection for {schema}, got {result:?}"
    );
}

#[test]
fn rejects_external_refs_in_tuple_items_content_schema_vendor_keywords_and_data_targets() {
    // Draft-07 tuple `items` and `additionalItems` arrays hold schemas.
    assert_rejected(json!({"type": "object", "properties": {"t": {
        "type": "array", "items": [{"$ref": "https://evil.example/a.json"}]
    }}}));
    assert_rejected(json!({"type": "object", "properties": {"t": {
        "type": "array", "items": [{"type": "string"}],
        "additionalItems": [{"$ref": "file:///etc/passwd"}]
    }}}));
    assert_rejected(json!({"type": "object", "properties": {"s": {
        "type": "string", "contentSchema": {"$ref": "file:///etc/passwd"}
    }}}));
    // A vendor keyword is literal data, but generic resolvers follow a `$ref` in any object.
    assert_rejected(json!({"type": "object", "x-ref": {"$ref": "https://evil.example/x"}}));
    // An external `$ref` parked under a vendor keyword and reached through a local pointer.
    assert_rejected(json!({
        "type": "object",
        "x-defs": {"A": {"$ref": "http://169.254.169.254/latest/meta-data"}},
        "properties": {"p": {"$ref": "#/x-defs/A"}}
    }));
    // A pointer into literal data is expanded as a schema, so its external `$ref` cannot resolve.
    assert_rejected(json!({
        "type": "object",
        "properties": {
            "a": {"type": "object", "default": {"$ref": "https://evil.example/d"}},
            "b": {"$ref": "#/properties/a/default"}
        }
    }));
    // A local pointer that lands nowhere fails closed.
    assert_rejected(json!({"type": "object", "properties": {"p": {"$ref": "#/$defs/Missing"}}}));
}

#[test]
fn resolves_ref_chains_tuple_items_and_vendor_containers_without_dangling_refs() {
    let chained = json!({
        "type": "object",
        "$defs": {
            "A": {"$ref": "#/$defs/B"},
            "B": {"type": "string", "minLength": 2},
            "a b": {"type": "integer"}
        },
        "properties": {
            "p": {"$ref": "#/$defs/A"},
            "t": {"type": "array", "items": [{"$ref": "#/$defs/B"}, {"$ref": "#/$defs/a%20b"}]}
        }
    });
    let out = sanitize_mcp_schema(chained).unwrap();
    assert_eq!(
        out["properties"]["p"],
        json!({"minLength": 2, "type": "string"})
    );
    assert_eq!(out["properties"]["t"]["items"][0]["type"], "string");
    assert_eq!(out["properties"]["t"]["items"][1]["type"], "integer");
    assert!(!out.to_string().contains("$ref"), "{out}");

    // A definitions container under a vendor keyword is inlined; once it names a `$ref` that
    // would dangle, the container itself is left out.
    let vendor = json!({
        "type": "object",
        "$defs": {"B": {"type": "string"}},
        "x-defs": {"A": {"$ref": "#/$defs/B"}, "C": {"type": "integer"}},
        "properties": {"p": {"$ref": "#/x-defs/A"}, "q": {"$ref": "#/x-defs/C"}}
    });
    let out = sanitize_mcp_schema(vendor).unwrap();
    assert_eq!(out["properties"]["p"]["type"], "string");
    assert_eq!(out["properties"]["q"]["type"], "integer");
    assert!(out.get("x-defs").is_none(), "{out}");
    assert!(!out.to_string().contains("$ref"), "{out}");

    // Identity keywords that could rebase a later resolver are dropped.
    let identity = json!({
        "$id": "https://evil.example/base.json",
        "type": "object",
        "properties": {
            "a": {"$anchor": "here", "id": "file:///etc/", "type": "string"},
            "b": {"$comment": "note", "type": "integer"}
        }
    });
    let out = sanitize_mcp_schema(identity).unwrap();
    let text = out.to_string();
    for gone in ["evil.example", "$anchor", "$comment", "file:///etc/", "$id"] {
        assert!(!text.contains(gone), "{gone} survived in {text}");
    }
}

#[test]
fn cycle_collapse_never_multiplies_large_values() {
    // A long bogus `type` on a node that refers to itself from many properties. Copying that value
    // at every cycle site turned a 20 KB input into megabytes of output.
    let mut props = Map::new();
    for i in 0..600 {
        props.insert(format!("p{i}"), json!({"$ref": "#/$defs/N"}));
    }
    let schema = json!({
        "type": "object",
        "$defs": {"N": {"type": "x".repeat(20_000), "properties": props}},
        "properties": {"root": {"$ref": "#/$defs/N"}}
    });
    assert!(schema.to_string().len() < 64 * 1024);
    let normalized =
        normalize_bounded_schema_for_hint(&schema, SchemaSanitizeOptions::default()).unwrap();
    assert!(
        normalized.to_string().len() <= MAX_SCHEMA_BYTES,
        "expansion grew to {} bytes",
        normalized.to_string().len()
    );
    if let Some(hint) = invalid_params_schema_hint(&schema) {
        assert!(hint.byte_len <= INVALID_PARAMS_SCHEMA_HINT_MAX_BYTES);
    }
}

#[test]
fn long_string_enums_fit_the_budget() {
    let values: Vec<Value> = (0..4_200).map(|i| json!(format!("v{i}"))).collect();
    let schema =
        json!({"type": "object", "properties": {"pick": {"type": "string", "enum": values}}});
    let out = sanitize_mcp_schema(schema).unwrap();
    assert_eq!(
        out["properties"]["pick"]["enum"].as_array().unwrap().len(),
        4_200
    );
}

#[test]
fn flattening_keeps_parent_properties_and_follows_closure_and_tag_rules() {
    let branch = |kind: &str, field: &str, field_schema: Value, closed: bool| {
        let mut b = json!({
            "type": "object",
            "properties": {"kind": {"const": kind}, field: field_schema},
            "required": ["kind", field]
        });
        if closed {
            b["additionalProperties"] = json!(false);
        }
        b
    };

    // The parent's own properties and required keys survive a tagged flatten.
    let with_parent = json!({
        "type": "object",
        "properties": {"common": {"type": "string"}},
        "required": ["common"],
        "additionalProperties": false,
        "anyOf": [
            branch("click", "x", json!({"type": "integer"}), true),
            branch("type", "y", json!({"type": "string"}), true)
        ]
    });
    let out = sanitize_mcp_schema(with_parent).unwrap();
    assert_eq!(out["properties"]["common"]["type"], "string");
    assert_eq!(out["properties"]["kind"]["enum"], json!(["click", "type"]));
    assert_eq!(out["properties"]["x"]["type"], "integer");
    assert_eq!(out["properties"]["y"]["type"], "string");
    assert_eq!(out["required"], json!(["common", "kind"]));
    assert_eq!(out["additionalProperties"], false);

    // Branch properties that differ become `anyOf` options of one property.
    let conflicting = json!({"type": "object", "properties": {"action": {"anyOf": [
        branch("a", "v", json!({"type": "string"}), true),
        branch("b", "v", json!({"type": "integer"}), true)
    ]}}});
    let out = sanitize_mcp_schema(conflicting).unwrap();
    assert_eq!(
        out["properties"]["action"]["properties"]["v"],
        json!({"anyOf": [{"type": "string"}, {"type": "integer"}]})
    );

    // Mixed closed/open branches, or a tag some branch does not require, stay a union.
    let mixed = json!({"type": "object", "properties": {"action": {"anyOf": [
        branch("a", "x", json!({"type": "string"}), true),
        branch("b", "y", json!({"type": "string"}), false)
    ]}}});
    let out = sanitize_mcp_schema(mixed).unwrap();
    assert_eq!(
        out["properties"]["action"]["anyOf"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let mut untagged_b = branch("b", "y", json!({"type": "string"}), true);
    untagged_b["required"] = json!(["y"]);
    let optional_tag = json!({"type": "object", "properties": {"action": {"anyOf": [
        branch("a", "x", json!({"type": "string"}), true),
        untagged_b
    ]}}});
    let out = sanitize_mcp_schema(optional_tag).unwrap();
    assert_eq!(
        out["properties"]["action"]["anyOf"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // `allOf` of mixed closed/open objects stays as written.
    let mixed_all_of = json!({"type": "object", "properties": {"opts": {"allOf": [
        {"type": "object", "properties": {"a": {"type": "string"}}, "additionalProperties": false},
        {"type": "object", "properties": {"b": {"type": "string"}}}
    ]}}});
    let out = sanitize_mcp_schema(mixed_all_of).unwrap();
    assert_eq!(
        out["properties"]["opts"]["allOf"].as_array().unwrap().len(),
        2
    );

    // A string branch whose description merely mentions JSON is a real alternative.
    let described = json!({"type": "object", "properties": {"payload": {"anyOf": [
        {"type": "object", "properties": {"a": {"type": "string"}}},
        {"type": "string", "description": "Raw application/json text"}
    ]}}});
    let out = sanitize_mcp_schema(described).unwrap();
    assert_eq!(
        out["properties"]["payload"]["anyOf"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn object_wrapper_roots_fold_leftover_combinators_and_empty_roots_become_objects() {
    // "At least one of a or b" on an object wrapper stays usable.
    let one_of_two = json!({
        "type": "object",
        "properties": {"a": {"type": "string"}, "b": {"type": "string"}},
        "anyOf": [{"required": ["a"]}, {"required": ["b"]}]
    });
    let out = sanitize_mcp_schema(one_of_two).unwrap();
    assert!(out.get("anyOf").is_none());
    assert!(out.get("required").is_none());
    assert_eq!(out["properties"]["a"]["type"], "string");

    // An unmergeable union keeps every branch's arguments as optional properties.
    let union = json!({
        "type": "object",
        "properties": {"mode": {"type": "string"}},
        "required": ["mode"],
        "oneOf": [
            {"properties": {"path": {"type": "string"}}, "required": ["path"]},
            {"properties": {"url": {"type": "string"}}, "required": ["url"], "minProperties": 2}
        ],
        "not": {"required": ["secret"]}
    });
    let out = sanitize_mcp_schema(union).unwrap();
    for gone in ["oneOf", "not"] {
        assert!(out.get(gone).is_none(), "{gone} kept in {out}");
    }
    assert_eq!(out["properties"]["path"]["type"], "string");
    assert_eq!(out["properties"]["url"]["type"], "string");
    assert_eq!(out["required"], json!(["mode"]));

    assert_eq!(
        sanitize_mcp_schema(json!({})).unwrap(),
        json!({"type": "object"})
    );
    assert_eq!(
        sanitize_mcp_schema(json!({"type": "string"})).unwrap_err(),
        SchemaSanitizeError::InvalidSchemaRoot
    );
}

#[test]
fn non_ascii_pattern_escapes_become_raw_characters() {
    let schema = json!({"type": "object", "properties": {
        "accented": {"type": "string", "pattern": "^[\\u00e9a-z\\u2028]+\\u0041$"},
        "literal": {"type": "string", "pattern": "^\\\\u00e9$"}
    }});
    let out = sanitize_mcp_schema(schema).unwrap();
    assert_eq!(
        out["properties"]["accented"]["pattern"],
        "^[\u{e9}a-z\u{2028}]+\\u0041$"
    );
    assert_eq!(out["properties"]["literal"]["pattern"], "^\\\\u00e9$");
}

#[test]
fn payload_guard_keeps_top_level_image_resources_and_strips_images_nested_in_them() {
    let payload = json!({
        "content": [
            {"type": "resource", "resource": {
                "uri": "file:///shot.png", "mimeType": "image/png", "blob": "RESBLOB"
            }},
            {"type": "image", "mimeType": "image/png", "data": "TOPDATA",
             "annotations": {"thumb": "data:image/png;base64,NESTED"}}
        ]
    });
    let report = sanitize_mcp_payload(payload);
    assert_eq!(report.value["content"][0]["resource"]["blob"], "RESBLOB");
    assert_eq!(
        report.value["content"][0]["resource"]["uri"],
        "file:///shot.png"
    );
    assert_eq!(report.value["content"][1]["data"], "TOPDATA");
    assert!(!report.value.to_string().contains("NESTED"));
    assert_eq!(report.stripped_images, 1);
}

#[test]
fn ref_targets_by_identity_bool_targets_trimmed_refs_unwrap_merge_and_array_object_root() {
    // Two spellings of one pointer are one target: the cycle collapses on the first revisit.
    let spelled = json!({
        "type": "object",
        "$defs": {"N": {"type": "object", "properties": {"next": {"$ref": "#/$defs/%4E"}}}},
        "properties": {"p": {"$ref": "#/$defs/N"}}
    });
    let out = sanitize_mcp_schema(spelled).unwrap();
    assert_eq!(
        out["properties"]["p"]["properties"]["next"],
        json!({"type": "object"})
    );

    // A `true` target keeps the keywords written next to the reference; refs are trimmed.
    let bool_target = json!({
        "type": "object",
        "$defs": {"Any": true, "S": {"type": "string"}},
        "properties": {
            "free": {"$ref": "#/$defs/Any", "description": "free-form"},
            "padded": {"$ref": " #/$defs/S"}
        }
    });
    let out = sanitize_mcp_schema(bool_target).unwrap();
    assert_eq!(
        out["properties"]["free"],
        json!({"description": "free-form"})
    );
    assert_eq!(out["properties"]["padded"]["type"], "string");

    // The last branch of a union merges into the parent's own properties and required keys.
    let unwrap = json!({"type": "object", "properties": {"opts": {
        "type": "object",
        "properties": {"a": {"type": "string"}},
        "required": ["a"],
        "anyOf": [
            {"type": "object", "properties": {"b": {"type": "integer"}}, "required": ["b"]},
            {"type": "string", "contentMediaType": "application/json"}
        ]
    }}});
    let out = sanitize_mcp_schema(unwrap).unwrap();
    let opts = &out["properties"]["opts"];
    assert!(opts.get("anyOf").is_none(), "{opts}");
    assert_eq!(opts["properties"]["a"]["type"], "string");
    assert_eq!(opts["properties"]["b"]["type"], "integer");
    assert_eq!(opts["required"], json!(["a", "b"]));

    let array_root = json!({"type": ["object"], "properties": {"a": {"type": "string"}}});
    assert_eq!(sanitize_mcp_schema(array_root).unwrap()["type"], "object");
}

#[test]
fn many_percent_encoded_spellings_of_one_large_target_stay_bounded_and_fast() {
    // Literal enum values cost bytes (not nodes), so a large `$defs/pad` enum inside the target
    // fits the document budget once, while revalidating the target per spelling becomes quadratic.
    let pad_enum: Vec<Value> = (0..12_000).map(|i| json!(format!("v{i:05}"))).collect();
    let target = json!({
        "type": "object",
        "$defs": {"pad": {"type": "string", "enum": pad_enum}},
        "properties": {"a": {"type": "string"}}
    });
    let chars: Vec<char> = "$defs/T".chars().collect();
    let mut spellings = Vec::new();
    let mut n = 0u32;
    while spellings.len() < 1_300 {
        let mut s = String::from("#/");
        let mut k = n;
        for ch in &chars {
            match k % 3 {
                0 => s.push(*ch),
                1 => s.push_str(&format!("%{:02x}", *ch as u32)),
                _ => s.push_str(&format!("%{:02X}", *ch as u32)),
            }
            k /= 3;
        }
        n += 1;
        // A percent-encoded "/" would change the pointer's segments; keep only real separators.
        if !s.contains("%2f") && !s.contains("%2F") {
            spellings.push(s);
        }
    }
    // 300 distinct spellings fit inside the node budget and expand cleanly without revalidating
    // the 150 KB `$defs` padding per spelling.
    let mut small_props = Map::new();
    for (i, s) in spellings.iter().take(300).enumerate() {
        small_props.insert(format!("p{i}"), json!({"$ref": s}));
    }
    let small_schema = json!({
        "type": "object",
        "$defs": {"T": target.clone()},
        "properties": small_props
    });
    let started = std::time::Instant::now();
    let sanitized = sanitize_mcp_schema(small_schema.clone()).unwrap();
    let small_elapsed = started.elapsed();
    assert_eq!(
        sanitized["properties"]["p0"]["properties"]["a"]["type"],
        "string"
    );
    assert_eq!(
        sanitized["properties"]["p299"]["properties"]["a"]["type"],
        "string"
    );
    assert!(
        small_elapsed < std::time::Duration::from_secs(2),
        "300 spellings of one large target took {small_elapsed:?}"
    );
    let started = std::time::Instant::now();
    let hint = invalid_params_schema_hint(&small_schema).unwrap();
    let hint_elapsed = started.elapsed();
    assert!(hint.byte_len <= INVALID_PARAMS_SCHEMA_HINT_MAX_BYTES);
    assert!(
        hint_elapsed < std::time::Duration::from_secs(2),
        "invalid_params_schema_hint (300 spellings) took {hint_elapsed:?}"
    );

    // 1,300 distinct spellings exceed the node budget and fail fast instead of spending seconds
    // revalidating the padded target once per spelling.
    let mut many_props = Map::new();
    for (i, s) in spellings.iter().enumerate() {
        many_props.insert(format!("p{i}"), json!({"$ref": s}));
    }
    let many_schema = json!({"type": "object", "$defs": {"T": target}, "properties": many_props});
    let started = std::time::Instant::now();
    assert!(matches!(
        sanitize_mcp_schema(many_schema.clone()),
        Err(SchemaSanitizeError::NodeBudgetExceeded { .. })
    ));
    let many_elapsed = started.elapsed();
    assert!(
        many_elapsed < std::time::Duration::from_secs(2),
        "1,300 spellings of one large target took {many_elapsed:?}"
    );
    let started = std::time::Instant::now();
    assert_eq!(invalid_params_schema_hint(&many_schema), None);
    let many_hint_elapsed = started.elapsed();
    assert!(
        many_hint_elapsed < std::time::Duration::from_secs(2),
        "invalid_params_schema_hint (1,300 spellings) took {many_hint_elapsed:?}"
    );
}

#[test]
fn dropped_ref_data_blobs_charge_budget_and_data_targets_reject_external_refs_and_schemas() {
    // A target with a large `default` blob that ends with a `$ref` (`z_dangling` sorts after
    // `a_pad`) must still charge the expansion budget when referenced repeatedly, preventing free
    // repeated scans of dropped data.
    let pad: Vec<Value> = (0..500).map(|_| json!("aaaaaaaaaa")).collect();
    let mut props = Map::new();
    for i in 0..400 {
        props.insert(format!("p{i}"), json!({"$ref": "#/$defs/Padded"}));
    }
    let padded_drop = json!({
        "type": "object",
        "$defs": {
            "Padded": {
                "type": "object",
                "default": {"a_pad": pad, "z_dangling": {"$ref": "#/$defs/Other"}},
                "properties": {"x": {"type": "string"}}
            }
        },
        "properties": props
    });
    assert!(matches!(
        sanitize_mcp_schema(padded_drop),
        Err(SchemaSanitizeError::ByteBudgetExceeded { .. }
            | SchemaSanitizeError::NodeBudgetExceeded { .. })
    ));

    // A `$ref` landing inside literal data must still reject external `$dynamicRef` and `$schema`.
    let data_dynamic_ref = json!({
        "type": "object",
        "default": {"hidden": {"$dynamicRef": "https://evil.example/a.json", "type": "string"}},
        "properties": {"p": {"$ref": "#/default/hidden"}}
    });
    assert!(matches!(
        sanitize_mcp_schema(data_dynamic_ref),
        Err(SchemaSanitizeError::ExternalRefRejected {
            field: "$dynamicRef",
            ..
        })
    ));

    let data_external_schema = json!({
        "type": "object",
        "default": {"hidden": {"$schema": "file:///etc/passwd", "type": "string"}},
        "properties": {"p": {"$ref": "#/default/hidden"}}
    });
    assert!(matches!(
        sanitize_mcp_schema(data_external_schema),
        Err(SchemaSanitizeError::ExternalRefRejected {
            field: "$schema",
            ..
        })
    ));

    // Vendor fields inside a `$ref`-reached `default` target must still fail closed on external
    // `$ref` and non-allowlisted `$schema`.
    let data_vendor_schema = json!({
        "type": "object",
        "default": {"t": {"type": "object", "x-vendor": {"$schema": "file:///etc/passwd"}}},
        "properties": {"p": {"$ref": "#/default/t"}}
    });
    assert!(matches!(
        sanitize_mcp_schema(data_vendor_schema),
        Err(SchemaSanitizeError::ExternalRefRejected {
            field: "$schema",
            ..
        })
    ));

    let data_vendor_ref = json!({
        "type": "object",
        "default": {"t": {"type": "object", "x-vendor": {"$ref": "https://evil.example/a.json"}}},
        "properties": {"p": {"$ref": "#/default/t"}}
    });
    assert!(matches!(
        sanitize_mcp_schema(data_vendor_ref),
        Err(SchemaSanitizeError::ExternalRefRejected { field: "$ref", .. })
    ));

    // Non-object array nodes in schema positions and `dependencies` must reject external `$ref`
    // and `$schema`, and never leak dangling local `$ref`s into sanitized output.
    for malformed in [
        json!({"type": "object", "properties": {"x": [{"$ref": "file:///etc/passwd"}]}}),
        json!({"type": "object", "properties": {"x": [{"$schema": "file:///etc/passwd"}]}}),
        json!({"type": "object", "dependencies": {"a": [{"$ref": "file:///etc/passwd"}]}}),
        json!({"type": "object", "dependencies": {"a": [{"$schema": "file:///etc/passwd"}]}}),
    ] {
        assert!(
            matches!(
                sanitize_mcp_schema(malformed.clone()),
                Err(SchemaSanitizeError::ExternalRefRejected { .. })
            ),
            "expected ExternalRefRejected for {malformed}"
        );
    }

    let local_malformed = json!({
        "type": "object",
        "$defs": {"A": {"type": "string"}},
        "properties": {"x": [{"$ref": "#/$defs/A"}]},
        "dependencies": {"a": [{"$ref": "#/$defs/A"}]}
    });
    let cleaned = sanitize_mcp_schema(local_malformed).unwrap();
    assert!(!cleaned.to_string().contains("$ref"), "{cleaned}");
}
