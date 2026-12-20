//! Conformance tests for built-in MCP catalog `outputSchema` strictness and image/binary
//! projection boundaries.
//!
//! Ensures every catalog tool declaring `outputSchema`:
//! - has a valid, closed root JSON Schema object (`type: "object"`, non-empty `properties`,
//!   `additionalProperties: false`) accepted by `sanitize_mcp_schema`,
//! - has zero broken or external `$ref` pointers and zero missing `required` keys,
//! - types every declared property explicitly (no bare untyped `{}`),
//! - closes every nested `properties`-bearing object with `additionalProperties: false` unless
//!   explicitly listed as an intentionally partial/compacted projection,
//! - never leaks unbounded raw base64 / data-URI image or binary blobs in declared output
//!   schemas, and preserves top-level MCP `content[]` images while stripping nested images via
//!   `sanitize_mcp_payload`.

use goat2_host_mcp_catalog::catalog::{SOURCES, load};
use goat2_host_mcp_catalog::{sanitize_mcp_payload, sanitize_mcp_schema};
use serde_json::{Value, json};

/// Intentionally partial or R1-L2-compacted nested object projections whose runtime DTOs emit
/// additional variant/detail fields beyond the subset documented in `outputSchema`.
/// Every other `properties`-bearing object in any catalog `outputSchema` MUST declare
/// `"additionalProperties": false`.
const INTENTIONALLY_PARTIAL_OUTPUT_PROJECTIONS: &[&str] = &[
    // Summarized host row; runtime emits telemetry/pressure/metrics fields.
    "host.status.hosts[]",
    // Tagged union (`lucide` | `emoji` | `monogram`) whose variant fields depend on `kind`.
    "project.read.$defs.ProjectIcon",
    // R1-L2 7,500 B Antigravity compaction subsets of the full `Project` schema.
    "project.create.scripts[]",
    "project.create.memberRoots[]",
    "project.create.projectIcon",
    "project.create.repositoryIdentity",
    "project.update.scripts[]",
    "project.update.memberRoots[]",
    "project.update.projectIcon",
    "project.update.repositoryIdentity",
];

/// Lowercased property-name substrings that indicate an inline base64 / raw binary blob field.
const FORBIDDEN_RAW_BINARY_FIELD_PATTERNS: &[&str] = &[
    "base64",
    "datauri",
    "data_uri",
    "imagedata",
    "image_data",
    "imagebytes",
    "image_bytes",
    "imageblob",
    "image_blob",
    "rawbytes",
    "raw_bytes",
    "pngdata",
    "jpegdata",
    "webpdata",
];

fn validate_output_schema(tool_path: &str, schema: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    let Some(root_obj) = schema.as_object() else {
        errors.push(format!("{tool_path}: outputSchema root must be an object"));
        return errors;
    };
    if root_obj.get("type").and_then(Value::as_str) != Some("object") {
        errors.push(format!(
            "{tool_path}: outputSchema root must declare type \"object\""
        ));
    }
    if root_obj
        .get("properties")
        .and_then(Value::as_object)
        .is_none_or(|props| props.is_empty())
    {
        errors.push(format!(
            "{tool_path}: outputSchema root must declare non-empty properties"
        ));
    }
    if let Err(err) = sanitize_mcp_schema(schema.clone()) {
        errors.push(format!(
            "{tool_path}: outputSchema failed sanitize_mcp_schema: {err}"
        ));
    }
    walk_schema_node(schema, schema, tool_path, &mut errors);
    errors
}

fn has_explicit_type(schema: &serde_json::Map<String, Value>) -> bool {
    const TYPE_KEYS: &[&str] = &["type", "$ref", "oneOf", "anyOf", "allOf", "enum", "const"];
    TYPE_KEYS.iter().any(|k| schema.contains_key(*k))
}

fn is_string_typed(schema: &serde_json::Map<String, Value>) -> bool {
    match schema.get("type") {
        Some(Value::String(t)) => t == "string",
        Some(Value::Array(types)) => types.iter().any(|t| t.as_str() == Some("string")),
        _ => false,
    }
}

fn includes_object_type(schema: &serde_json::Map<String, Value>) -> bool {
    match schema.get("type") {
        Some(Value::String(t)) => t == "object",
        Some(Value::Array(types)) => types.iter().any(|t| t.as_str() == Some("object")),
        _ => false,
    }
}

fn walk_schema_node(node: &Value, root: &Value, loc: &str, errors: &mut Vec<String>) {
    let Some(obj) = node.as_object() else {
        return;
    };

    if let Some(ref_val) = obj.get("$ref") {
        match ref_val.as_str() {
            Some(pointer) if pointer.starts_with("#/$defs/") => {
                let def_name = &pointer["#/$defs/".len()..];
                let exists = root
                    .get("$defs")
                    .and_then(Value::as_object)
                    .is_some_and(|defs| defs.contains_key(def_name));
                if !exists {
                    errors.push(format!("{loc}: broken $ref `{pointer}`"));
                }
            }
            Some(other) => {
                errors.push(format!("{loc}: unsupported non-#/$defs $ref `{other}`"));
            }
            None => {
                errors.push(format!("{loc}: $ref must be a string"));
            }
        }
    }

    if let Some(props) = obj.get("properties").and_then(Value::as_object) {
        let is_partial = INTENTIONALLY_PARTIAL_OUTPUT_PROJECTIONS.contains(&loc);
        match obj.get("additionalProperties") {
            Some(Value::Bool(false)) => {
                if is_partial {
                    errors.push(format!(
                        "{loc}: listed in INTENTIONALLY_PARTIAL_OUTPUT_PROJECTIONS but closed with additionalProperties: false"
                    ));
                }
            }
            Some(Value::Bool(true)) => {
                if !is_partial {
                    errors.push(format!(
                        "{loc}: unexpected additionalProperties: true on closed outputSchema object"
                    ));
                }
            }
            Some(Value::Object(ap_schema)) => {
                walk_schema_node(
                    &Value::Object(ap_schema.clone()),
                    root,
                    &format!("{loc}.additionalProperties"),
                    errors,
                );
            }
            None => {
                if !is_partial {
                    errors.push(format!(
                        "{loc}: object with properties must declare additionalProperties: false"
                    ));
                }
            }
            Some(other) => {
                errors.push(format!(
                    "{loc}: invalid additionalProperties value `{other}`"
                ));
            }
        }

        if let Some(required) = obj.get("required").and_then(Value::as_array) {
            for req in required {
                match req.as_str() {
                    Some(key) if props.contains_key(key) => {}
                    Some(key) => {
                        errors.push(format!(
                            "{loc}: required key `{key}` is missing from properties"
                        ));
                    }
                    None => {
                        errors.push(format!("{loc}: required entry must be a string"));
                    }
                }
            }
        }

        for (prop_name, prop_schema) in props {
            let prop_loc = format!("{loc}.{prop_name}");
            let Some(prop_obj) = prop_schema.as_object() else {
                errors.push(format!("{prop_loc}: property schema must be an object"));
                continue;
            };
            if !has_explicit_type(prop_obj) {
                errors.push(format!(
                    "{prop_loc}: property schema must declare an explicit type or combinator"
                ));
            }
            let lower = prop_name.to_ascii_lowercase();
            let is_raw_binary_name = FORBIDDEN_RAW_BINARY_FIELD_PATTERNS
                .iter()
                .any(|pat| lower.contains(pat));
            if is_raw_binary_name && is_string_typed(prop_obj) {
                let bounded = prop_obj
                    .get("maxLength")
                    .and_then(Value::as_u64)
                    .is_some_and(|max| max <= 4_096);
                if !bounded {
                    errors.push(format!(
                        "{prop_loc}: raw base64/binary string field is unbounded in outputSchema"
                    ));
                }
            }
            if (lower == "bytes" || lower.ends_with("bytes")) && is_string_typed(prop_obj) {
                errors.push(format!(
                    "{prop_loc}: `*bytes` field must be an integer count, never a raw string"
                ));
            }
            walk_schema_node(prop_schema, root, &prop_loc, errors);
        }
    } else if includes_object_type(obj)
        && obj.get("additionalProperties") == Some(&Value::Bool(false))
    {
        errors.push(format!(
            "{loc}: property-less object must not set additionalProperties: false (rejects all non-empty objects)"
        ));
    }

    if let Some(items) = obj.get("items") {
        walk_schema_node(items, root, &format!("{loc}[]"), errors);
    }
    for combinator in ["oneOf", "anyOf", "allOf"] {
        if let Some(branches) = obj.get(combinator).and_then(Value::as_array) {
            for (idx, branch) in branches.iter().enumerate() {
                walk_schema_node(branch, root, &format!("{loc}.{combinator}[{idx}]"), errors);
            }
        }
    }
    if let Some(defs) = obj.get("$defs").and_then(Value::as_object) {
        for (def_name, def_schema) in defs {
            walk_schema_node(def_schema, root, &format!("{loc}.$defs.{def_name}"), errors);
        }
    }
}

#[test]
fn every_catalog_output_schema_is_valid_strict_and_free_of_raw_binary_leaks() {
    let entries = load(SOURCES).expect("embedded catalog loads");
    let mut checked = 0usize;
    let mut all_errors = Vec::new();
    for entry in &entries {
        let Some(output_schema) = entry.get("outputSchema") else {
            continue;
        };
        let path = entry
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("<unknown>");
        checked += 1;
        all_errors.extend(validate_output_schema(path, output_schema));
    }
    assert!(
        checked >= 43,
        "expected at least 43 catalog tools with outputSchema, found {checked}"
    );
    assert!(
        all_errors.is_empty(),
        "catalog outputSchema conformance failures ({}):\n{}",
        all_errors.len(),
        all_errors.join("\n")
    );
}

#[test]
fn output_schema_validator_catches_drift_broken_refs_untyped_fields_and_base64_leaks() {
    // 1. Missing additionalProperties: false on properties-bearing object.
    let unclosed = json!({
        "type": "object",
        "properties": { "ok": { "type": "boolean" } },
        "required": ["ok"]
    });
    let errs = validate_output_schema("probe.unclosed", &unclosed);
    assert!(
        errs.iter()
            .any(|e| e.contains("must declare additionalProperties: false")),
        "expected unclosed object error, got: {errs:?}"
    );

    // 2. Broken $ref pointer.
    let broken_ref = json!({
        "type": "object",
        "properties": { "item": { "$ref": "#/$defs/Missing" } },
        "required": ["item"],
        "additionalProperties": false
    });
    let errs = validate_output_schema("probe.broken_ref", &broken_ref);
    assert!(
        errs.iter().any(|e| e.contains("broken $ref")),
        "expected broken $ref error, got: {errs:?}"
    );

    // 3. Untyped property `{}`.
    let untyped = json!({
        "type": "object",
        "properties": { "value": {} },
        "required": ["value"],
        "additionalProperties": false
    });
    let errs = validate_output_schema("probe.untyped", &untyped);
    assert!(
        errs.iter().any(|e| e.contains("explicit type")),
        "expected untyped field error, got: {errs:?}"
    );

    // 4. Unbounded raw base64 / data-URI leakage field.
    let base64_leak = json!({
        "type": "object",
        "properties": {
            "imageBase64": { "type": "string" },
            "payloadBytes": { "type": "string" }
        },
        "required": ["imageBase64"],
        "additionalProperties": false
    });
    let errs = validate_output_schema("probe.base64_leak", &base64_leak);
    assert!(
        errs.iter()
            .any(|e| e.contains("raw base64/binary string field is unbounded")),
        "expected unbounded base64 leak error, got: {errs:?}"
    );
    assert!(
        errs.iter()
            .any(|e| e.contains("`*bytes` field must be an integer")),
        "expected string bytes field error, got: {errs:?}"
    );

    // 5. Property-less nullable object must not set additionalProperties: false.
    let closed_nullable_empty = json!({
        "type": "object",
        "properties": {
            "details": { "type": ["object", "null"], "additionalProperties": false }
        },
        "required": ["details"],
        "additionalProperties": false
    });
    let errs = validate_output_schema("probe.closed_nullable_empty", &closed_nullable_empty);
    assert!(
        errs.iter().any(|e| e.contains("property-less object")),
        "expected property-less nullable object error, got: {errs:?}"
    );
}

#[test]
fn closed_output_schemas_cover_serialized_contract_dto_keys() {
    let entries = load(SOURCES).expect("embedded catalog loads");
    let find_output_props = |tool_path: &str| -> serde_json::Map<String, Value> {
        entries
            .iter()
            .find(|e| e.get("path").and_then(Value::as_str) == Some(tool_path))
            .and_then(|e| e.get("outputSchema"))
            .and_then(|s| s.get("properties"))
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_else(|| panic!("missing outputSchema.properties for {tool_path}"))
    };

    let forget_dto = goat2_contracts::MemoryForgetResult {
        tombstone_id: "tomb-1".into(),
        removed_files: vec!["notes.md".into()],
        updated_files: vec![],
        scrubbed_history_entries: 1,
        purged_ops: 2,
        removed_conflicts: 0,
        noop: false,
        external_untouched: vec!["external/src/readme.md".into()],
    };
    let forget_val = serde_json::to_value(&forget_dto).expect("serialize MemoryForgetResult");
    let forget_props = find_output_props("memory.forget");
    for key in forget_val.as_object().expect("object").keys() {
        assert!(
            forget_props.contains_key(key),
            "memory.forget outputSchema missing MemoryForgetResult key `{key}`"
        );
    }

    let refs_dto = goat2_contracts::VcsListRefsResult {
        is_at_repository_root: Some(true),
        refs: vec![],
        is_repo: true,
        has_primary_remote: true,
        primary_remote: Some(goat2_contracts::GitRefName::parse("origin").expect("valid ref name")),
        next_cursor: None,
        total_count: 0,
    };
    let refs_val = serde_json::to_value(&refs_dto).expect("serialize VcsListRefsResult");
    let refs_props = find_output_props("worktree.list");
    for key in refs_val.as_object().expect("object").keys() {
        assert!(
            refs_props.contains_key(key),
            "worktree.list outputSchema missing VcsListRefsResult key `{key}`"
        );
    }
}

#[test]
fn image_projection_guard_preserves_top_level_content_and_strips_nested_base64() {
    let payload = json!({
        "content": [
            {
                "type": "image",
                "mimeType": "image/png",
                "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB"
            },
            {
                "type": "text",
                "text": "summary"
            }
        ],
        "structuredContent": {
            "previewDataUri": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB",
            "nested": {
                "thumbnail": {
                    "type": "image",
                    "mimeType": "image/jpeg",
                    "data": "/9j/4AAQSkZJRgABAQAAAQABAAD"
                }
            }
        }
    });
    let report = sanitize_mcp_payload(payload);
    assert_eq!(report.stripped_images, 2);
    assert_eq!(
        report.value["content"][0]["data"],
        json!("iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB")
    );
    assert_eq!(
        report.value["structuredContent"]["previewDataUri"],
        json!("[nested image stripped]")
    );
    assert_eq!(
        report.value["structuredContent"]["nested"]["thumbnail"]["text"],
        json!("[nested image stripped]")
    );
}
