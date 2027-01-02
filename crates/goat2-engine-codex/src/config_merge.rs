//! Deep-merge dotted `CODEX_CONFIG` keys (e.g. `features.unified_exec`) into session config
//! tables without clobbering sibling keys.

use std::ffi::OsString;

use goat2_engine_api::process::{env_name_matches, env_prefix_matches};
use serde_json::{Map, Value};

/// Environment variable supplying extra session config entries (JSON object or TOML table).
pub const ENV_CODEX_CONFIG: &str = "CODEX_CONFIG";

/// Parse a `CODEX_CONFIG` value as either a JSON object or a TOML table.
pub fn parse_codex_config(raw: &str) -> Option<Map<String, Value>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
        return (!map.is_empty()).then_some(map);
    }
    let toml_val: toml::Value = toml::from_str(trimmed).ok()?;
    match toml_to_json(toml_val) {
        Value::Object(map) if !map.is_empty() => Some(map),
        _ => None,
    }
}

/// Read and parse `CODEX_CONFIG` from the effective child environment (`env_set` wins over
/// inherited environment unless removed by `env_remove` or `env_remove_prefixes`).
pub fn read_codex_config_env(
    env_set: &[(OsString, OsString)],
    env_remove: &[OsString],
    env_remove_prefixes: &[String],
) -> Option<Map<String, Value>> {
    let raw = if let Some((_, value)) = env_set.iter().rev().find(|(k, _)| {
        k.to_str()
            .is_some_and(|n| env_name_matches(n, ENV_CODEX_CONFIG))
    }) {
        Some(value.to_string_lossy().into_owned())
    } else {
        let removed = env_remove.iter().any(|k| {
            k.to_str()
                .is_some_and(|n| env_name_matches(n, ENV_CODEX_CONFIG))
        }) || env_remove_prefixes
            .iter()
            .any(|p| env_prefix_matches(ENV_CODEX_CONFIG, p));
        if removed {
            None
        } else {
            std::env::var(ENV_CODEX_CONFIG).ok()
        }
    }?;
    parse_codex_config(&raw)
}

/// Deep-merge `source` (which may contain dotted keys such as `"features.unified_exec"` and/or
/// nested tables) into `target` without clobbering sibling keys.
///
/// Any existing dotted keys in `target` sharing a root segment with an incoming nested/dotted key
/// (e.g. existing `"features.async_compaction": true` when merging `"features.unified_exec": true`)
/// are lifted into the nested table so siblings coexist cleanly.
pub fn deep_merge_dotted_config(target: &mut Map<String, Value>, source: &Map<String, Value>) {
    let mut expanded_source = Map::new();
    for (key, value) in source {
        insert_dotted_path(&mut expanded_source, key, expand_value(value));
    }
    for (root_key, incoming_val) in expanded_source {
        if incoming_val.is_object() {
            lift_dotted_siblings(target, &root_key);
        }
        merge_entry(target, root_key, incoming_val);
    }
}

/// Merge `overrides` on top of `base` using dotted-key deep merge without clobbering siblings.
pub fn merge_session_config(
    mut base: Map<String, Value>,
    overrides: &Map<String, Value>,
) -> Map<String, Value> {
    deep_merge_dotted_config(&mut base, overrides);
    base
}

/// Deep-merge `codex_config` (from `CODEX_CONFIG`) beneath GOAT's authoritative session config
/// so sibling keys (e.g. `features.unified_exec` alongside `features.async_compaction`) coexist
/// without clobbering while GOAT's overrides always win.
pub fn apply_codex_config_to_session(
    session_config: &mut Option<Map<String, Value>>,
    codex_config: &Map<String, Value>,
) {
    if codex_config.is_empty() {
        return;
    }
    let mut merged = Map::new();
    deep_merge_dotted_config(&mut merged, codex_config);
    if let Some(authoritative) = session_config.take() {
        for (key, value) in authoritative {
            if let Some((root, _)) = key.split_once('.')
                && merged.get(root).is_some_and(Value::is_object)
            {
                insert_dotted_path(&mut merged, &key, expand_value(&value));
            } else if merged.contains_key(&key) {
                let mut single = Map::new();
                single.insert(key, value);
                deep_merge_dotted_config(&mut merged, &single);
            } else {
                merged.insert(key, value);
            }
        }
    }
    *session_config = (!merged.is_empty()).then_some(merged);
}

fn lift_dotted_siblings(target: &mut Map<String, Value>, root_key: &str) {
    let prefix = format!("{root_key}.");
    let matching_keys: Vec<String> = target
        .keys()
        .filter(|k| k.starts_with(&prefix))
        .cloned()
        .collect();
    if matching_keys.is_empty() {
        return;
    }
    let mut nested = match target.remove(root_key) {
        Some(Value::Object(obj)) => obj,
        _ => Map::new(),
    };
    for full_key in matching_keys {
        if let Some(val) = target.remove(&full_key)
            && let Some(rest) = full_key.strip_prefix(&prefix)
        {
            insert_dotted_path(&mut nested, rest, expand_value(&val));
        }
    }
    target.insert(root_key.to_owned(), Value::Object(nested));
}

fn expand_value(value: &Value) -> Value {
    // Only top-level dotted keys (e.g. JSON `"features.unified_exec"`) are expanded by
    // `deep_merge_dotted_config`; nested table keys (such as `[projects."/home/u/my.app"]`)
    // stay literal so dots inside paths or identifiers are never corrupted.
    value.clone()
}

fn insert_dotted_path(target: &mut Map<String, Value>, key: &str, value: Value) {
    let segments: Vec<&str> = key.split('.').collect();
    if segments.len() <= 1 || segments.iter().any(|s| s.trim().is_empty()) {
        merge_entry(target, key.to_owned(), value);
        return;
    }
    insert_dotted_segments(target, &segments, value);
}

fn insert_dotted_segments(target: &mut Map<String, Value>, segments: &[&str], value: Value) {
    let Some((&head, tail)) = segments.split_first() else {
        return;
    };
    if tail.is_empty() {
        merge_entry(target, head.to_owned(), value);
        return;
    }
    let entry = target
        .entry(head.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Value::Object(next) = entry {
        insert_dotted_segments(next, tail, value);
    }
}

fn merge_entry(target: &mut Map<String, Value>, key: String, value: Value) {
    match (target.get_mut(&key), value) {
        (Some(Value::Object(existing)), Value::Object(incoming)) => {
            for (k, v) in incoming {
                merge_entry(existing, k, v);
            }
        }
        (_, value) => {
            target.insert(key, value);
        }
    }
}

fn toml_to_json(value: toml::Value) -> Value {
    match value {
        toml::Value::String(s) => Value::String(s),
        toml::Value::Integer(i) => Value::Number(i.into()),
        toml::Value::Float(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        toml::Value::Boolean(b) => Value::Bool(b),
        toml::Value::Datetime(dt) => Value::String(dt.to_string()),
        toml::Value::Array(arr) => Value::Array(arr.into_iter().map(toml_to_json).collect()),
        toml::Value::Table(table) => {
            let mut map = Map::new();
            for (k, v) in table {
                map.insert(k, toml_to_json(v));
            }
            Value::Object(map)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dotted_codex_config_deep_merges_without_clobbering_sibling_keys() {
        let parsed = parse_codex_config(
            r#"{"features.unified_exec": true, "features.custom_flag": "on", "sandbox": {"network": false}}"#,
        )
        .expect("parsed json CODEX_CONFIG");
        let mut base = Map::new();
        base.insert("features.async_compaction".into(), json!(true));
        base.insert("sandbox".into(), json!({"disk": "ro"}));
        deep_merge_dotted_config(&mut base, &parsed);

        assert_eq!(base["features"]["async_compaction"], json!(true));
        assert_eq!(base["features"]["unified_exec"], json!(true));
        assert_eq!(base["features"]["custom_flag"], json!("on"));
        assert_eq!(base["sandbox"]["disk"], json!("ro"));
        assert_eq!(base["sandbox"]["network"], json!(false));

        let toml_cfg = parse_codex_config(
            "features.unified_exec = true\nfeatures.async_compaction = false\n[projects.\"/home/u/my.app\"]\ntrust_level = \"trusted\"\n",
        )
        .expect("parsed toml CODEX_CONFIG");
        let mut session_cfg = Some(
            serde_json::from_value::<Map<String, Value>>(json!({
                "features.async_compaction": true,
                "mcp_servers.goat": {"url": "http://127.0.0.1:4242/mcp"}
            }))
            .unwrap(),
        );
        apply_codex_config_to_session(&mut session_cfg, &toml_cfg);
        let session_cfg = session_cfg.unwrap();
        assert_eq!(session_cfg["features"]["unified_exec"], json!(true));
        assert_eq!(session_cfg["features"]["async_compaction"], json!(true));
        assert_eq!(
            session_cfg["projects"]["/home/u/my.app"]["trust_level"],
            json!("trusted")
        );
        assert!(session_cfg.contains_key("mcp_servers.goat"));
    }
}
