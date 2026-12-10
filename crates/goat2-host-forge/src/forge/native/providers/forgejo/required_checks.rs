//! Forgejo branch protection context matching.

use std::collections::HashSet;

use serde_json::{Value, json};

const MAX_MATCH_WORK: usize = 1_000_000;

/// `matchesContext`, `forgejoRequiredChecks.ts:12-37`.
fn matches_context(glob: &str, name: &str) -> bool {
    let pattern: Vec<char> = glob.chars().collect();
    let text: Vec<char> = name.chars().collect();
    let (mut p, mut t, mut star, mut resume) = (0, 0, None, 0);
    while t < text.len() {
        if pattern.get(p) == Some(&'*') {
            star = Some(p);
            p += 1;
            resume = t;
        } else if pattern.get(p).is_some_and(|c| *c == '?' || *c == text[t]) {
            p += 1;
            t += 1;
        } else if let Some(index) = star {
            p = index + 1;
            resume += 1;
            t = resume;
        } else {
            return false;
        }
    }
    while pattern.get(p) == Some(&'*') {
        p += 1;
    }
    p == pattern.len()
}

/// `exceedsMatchBudget`, `forgejoRequiredChecks.ts:41-57`; JS counts UTF-16 code units.
fn exceeds_match_budget(contexts: &[String], checks: &[Value]) -> bool {
    if contexts.len() > MAX_MATCH_WORK || checks.len() > MAX_MATCH_WORK {
        return true;
    }
    let patterns = contexts.iter().fold(0usize, |n, c| {
        n.saturating_add(c.encode_utf16().count() + 1)
    });
    let names = checks.iter().fold(0usize, |n, c| {
        n.saturating_add(
            c["name"]
                .as_str()
                .unwrap_or_default()
                .encode_utf16()
                .count()
                + 1,
        )
    });
    patterns > MAX_MATCH_WORK
        || names > MAX_MATCH_WORK
        || patterns.saturating_mul(names.max(1)) > MAX_MATCH_WORK
}

/// `markRequiredForgejoChecks`, `forgejoRequiredChecks.ts:59-104`.
pub(super) fn mark_required_checks(
    checks: &[Value],
    enabled: bool,
    contexts: &[String],
) -> Vec<Value> {
    if !enabled || contexts.is_empty() {
        return checks.to_vec();
    }
    if exceeds_match_budget(contexts, checks) {
        let mut result = checks.to_vec();
        result.push(json!({"name": contexts[0], "status": "pending", "description": "Required check pattern cannot be evaluated.", "url": null}));
        return result;
    }
    let mut seen = HashSet::new();
    let unsupported: Vec<_> = contexts
        .iter()
        .filter(|c| c.contains(['[', ']', '{', '}', '\\']) && seen.insert(*c))
        .collect();
    if !unsupported.is_empty() {
        let mut result = checks.to_vec();
        result.extend(unsupported.into_iter().map(|name| json!({"name": name, "status": "pending", "description": "Required check pattern cannot be evaluated.", "url": null})));
        return result;
    }
    seen.clear();
    let patterns: Vec<_> = contexts.iter().filter(|c| seen.insert(*c)).collect();
    let mut result: Vec<_> = checks
        .iter()
        .cloned()
        .map(|mut check| {
            let name = check["name"].as_str().unwrap_or_default();
            if patterns
                .iter()
                .any(|pattern| matches_context(pattern, name))
                && let Some(object) = check.as_object_mut()
            {
                object.insert("required".into(), Value::Bool(true));
            }
            check
        })
        .collect();
    for pattern in patterns {
        if !pattern.trim().is_empty()
            && !checks
                .iter()
                .any(|check| matches_context(pattern, check["name"].as_str().unwrap_or_default()))
        {
            result.push(json!({"name": pattern, "status": "pending", "description": null, "url": null, "required": true}));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_checks_mark_matches_and_missing_patterns() {
        let checks =
            vec![json!({"name":"ci/linux", "status":"success", "description":null, "url":null})];
        let result = mark_required_checks(&checks, true, &["ci/*".into(), "lint".into()]);
        assert_eq!(result[0]["required"], true);
        assert_eq!(result[1]["name"], "lint");
        assert_eq!(result[1]["status"], "pending");
    }

    #[test]
    fn unsupported_patterns_fail_closed_without_marking_checks() {
        let checks = vec![json!({"name":"ci/linux", "status":"success"})];
        let result = mark_required_checks(
            &checks,
            true,
            &["ci/*".into(), "[abc]".into(), "[abc]".into()],
        );
        assert_eq!(result.len(), 2);
        assert!(result[0].get("required").is_none());
        assert_eq!(result[1]["status"], "pending");
    }
}
