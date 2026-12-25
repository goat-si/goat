//! OpenCode 1.x configuration content preparation.

use serde_json::{Value, json};
use std::collections::HashSet;

/// Port of `apps/engine-helper/src/engines/opencode/openCodeConfigContent.ts:3-41`.
/// Invalid or non-object content is passed through unchanged, as in the helper.
pub(super) fn resolve_config_content(
    launch: Option<&str>,
    inherited: Option<&str>,
    skill_dirs: &[String],
) -> String {
    let base = launch.or(inherited).unwrap_or("{}");
    crate::common::thinking_titles::with_beta(with_skills(base, skill_dirs))
}

fn with_skills(base: &str, skill_dirs: &[String]) -> String {
    let extra: Vec<&str> = skill_dirs
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if extra.is_empty() {
        return base.to_owned();
    }
    let Ok(Value::Object(mut config)) = serde_json::from_str::<Value>(base) else {
        return base.to_owned();
    };
    let mut skills = config
        .remove("skills")
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let mut paths: Vec<String> = skills
        .remove("paths")
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| {
            v.as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        })
        .collect();
    let mut seen: HashSet<String> = paths.iter().cloned().collect();
    for path in extra {
        if seen.insert(path.to_owned()) {
            paths.push(path.to_owned());
        }
    }
    skills.insert("paths".into(), json!(paths));
    config.insert("skills".into(), Value::Object(skills));
    Value::Object(config).to_string()
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
