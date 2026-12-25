//! OpenCode 2 skill path configuration.

use std::collections::HashSet;

use serde_json::Value;

/// Port of `apps/engine-helper/src/engines/opencode2/configContent.ts:3-38`.
/// Invalid or incompatible user configuration is preserved verbatim.
pub(super) fn resolve(base: &str, skill_dirs: &[String]) -> String {
    crate::common::thinking_titles::with_beta(with_skills(base, skill_dirs))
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
