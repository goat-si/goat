//! What GOAT adds to the configuration of its own OpenCode 2 server: skill paths, and no background compaction.

use std::collections::HashSet;

use serde_json::Value;

/// Port of `apps/engine-helper/src/engines/opencode2/configContent.ts:3-38`.
/// A configuration that is no JSON object is preserved verbatim, and so is a field GOAT cannot add to.
pub(super) fn resolve(base: &str, skill_dirs: &[String]) -> String {
    crate::common::thinking_titles::with_beta(without_background_compaction(with_skills(
        base, skill_dirs,
    )))
}

/// Background compaction runs outside any turn GOAT started, so GOAT turns it off. The other compaction
/// settings stay, and a configuration OpenCode would refuse anyway stays as it is.
fn without_background_compaction(content: String) -> String {
    let Ok(Value::Object(mut config)) = serde_json::from_str::<Value>(&content) else {
        return content;
    };
    let compaction = config
        .entry("compaction")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    let Some(compaction) = compaction.as_object_mut() else {
        return content;
    };
    let before = compaction.insert("background".into(), Value::Bool(false));
    if before == Some(Value::Bool(false)) {
        return content;
    }
    Value::Object(config).to_string()
}

fn with_skills(base: &str, skill_dirs: &[String]) -> String {
    let extra: Vec<&str> = skill_dirs
        .iter()
        .map(|dir| dir.trim())
        .filter(|dir| !dir.is_empty())
        .collect();
    if extra.is_empty() {
        return base.to_owned();
    }
    let Ok(Value::Object(mut config)) = serde_json::from_str::<Value>(base) else {
        return base.to_owned();
    };
    let mut skills = match config.remove("skills") {
        None => Vec::new(),
        Some(Value::Array(entries)) => entries
            .into_iter()
            .filter_map(|entry| match entry {
                Value::String(path) if !path.trim().is_empty() => Some(path),
                _ => None,
            })
            .collect::<Vec<_>>(),
        Some(_) => return base.to_owned(),
    };
    let mut seen: HashSet<String> = skills.iter().cloned().collect();
    for path in extra {
        if seen.insert(path.to_owned()) {
            skills.push(path.to_owned());
        }
    }
    config.insert("skills".into(), serde_json::json!(skills));
    Value::Object(config).to_string()
}

#[cfg(test)]
#[path = "config_content_tests.rs"]
mod tests;
