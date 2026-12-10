//! Version-dependent OpenCode 2 capabilities.

use std::cmp::Ordering;

/// Port of `apps/engine-helper/src/engines/opencode2/capabilities.ts:102-107`.
pub(super) fn supports_native_goals(version: &str) -> bool {
    let value = version.trim().strip_prefix('v').unwrap_or(version.trim());
    if value.split_once('+').is_some_and(|(_, build)| {
        build
            .chars()
            .any(|ch| matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
    }) {
        return false;
    }
    let without_build = value.split_once('+').map_or(value, |(version, _)| version);
    let (numbers, prerelease) = match without_build.split_once('-') {
        Some((numbers, suffix)) if !suffix.is_empty() => (numbers, true),
        Some(_) => return false,
        None => (without_build, false),
    };
    let parts: Vec<&str> = numbers.split('.').collect();
    if parts.len() != 3
        || parts
            .iter()
            .any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return false;
    }
    let compare = |value: &str, baseline: &str| {
        let value = value.trim_start_matches('0');
        value
            .len()
            .cmp(&baseline.len())
            .then_with(|| value.cmp(baseline))
    };
    match compare(parts[0], "2") {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => match compare(parts[1], "2") {
            Ordering::Greater => true,
            Ordering::Less => false,
            Ordering::Equal => match compare(parts[2], "5") {
                Ordering::Greater => true,
                Ordering::Less => false,
                Ordering::Equal => !prerelease,
            },
        },
    }
}

#[cfg(test)]
#[path = "capabilities_tests.rs"]
mod tests;
