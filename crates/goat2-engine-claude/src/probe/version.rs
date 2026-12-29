//! `claude --version` parsing and the bundled model manifest filtered by CLI version.

use super::*;

const MAX_VERSION_SCAN_BYTES: usize = 64 * 1024;
const MAX_VERSION_LEN: usize = 64;

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if ('\x40'..='\x7e').contains(&c) {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

/// Extract a bounded semver token (`2.1.332 (Claude Code)` -> `2.1.332`), ignoring leading
/// timestamps or diagnostics on stderr.
pub(crate) fn parse_version(text: &str) -> Option<String> {
    let bounded = match text
        .char_indices()
        .take_while(|(i, _)| *i < MAX_VERSION_SCAN_BYTES)
        .last()
    {
        Some((i, c)) => &text[..i + c.len_utf8()],
        None => return None,
    };
    let clean = strip_ansi(bounded);
    let bytes = clean.as_bytes();
    let is_before_edge =
        |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-');
    let is_after_edge = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-');
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'-';

    let mut i = 0;
    while i < bytes.len() {
        if i > 0 && is_before_edge(bytes[i - 1]) {
            i += 1;
            continue;
        }
        let mut cursor = i;
        if matches!(bytes.get(cursor), Some(b'v' | b'V')) {
            cursor += 1;
        }
        let ver_start = cursor;
        let mut ok = true;
        for part in 0..3 {
            let start = cursor;
            while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                cursor += 1;
            }
            if cursor == start {
                ok = false;
                break;
            }
            if part < 2 {
                if bytes.get(cursor) != Some(&b'.') {
                    ok = false;
                    break;
                }
                cursor += 1;
            }
        }
        if !ok {
            i += 1;
            continue;
        }
        if bytes.get(cursor) == Some(&b'-') {
            let mut sub = cursor + 1;
            let valid = loop {
                let seg_start = sub;
                while sub < bytes.len() && is_ident(bytes[sub]) {
                    sub += 1;
                }
                if sub == seg_start {
                    break false;
                }
                if bytes.get(sub) == Some(&b'.') && bytes.get(sub + 1).is_some_and(|&b| is_ident(b))
                {
                    sub += 1;
                } else {
                    break true;
                }
            };
            if valid {
                cursor = sub;
            }
        }
        if bytes.get(cursor) == Some(&b'+') {
            let mut sub = cursor + 1;
            let valid = loop {
                let seg_start = sub;
                while sub < bytes.len() && is_ident(bytes[sub]) {
                    sub += 1;
                }
                if sub == seg_start {
                    break false;
                }
                if bytes.get(sub) == Some(&b'.') && bytes.get(sub + 1).is_some_and(|&b| is_ident(b))
                {
                    sub += 1;
                } else {
                    break true;
                }
            };
            if valid {
                cursor = sub;
            }
        }
        let after_blocked = bytes.get(cursor).is_some_and(|&b| is_after_edge(b));
        let dotted_word = bytes.get(cursor) == Some(&b'.')
            && bytes
                .get(cursor + 1)
                .is_some_and(|&b| b.is_ascii_alphanumeric());
        if !after_blocked && !dotted_word {
            let candidate = &clean[ver_start..cursor];
            if !candidate.is_empty() && candidate.len() <= MAX_VERSION_LEN {
                return Some(candidate.to_owned());
            }
        }
        i += 1;
    }
    None
}

fn version_parts(version: &str) -> Vec<u64> {
    version
        .split(['.', '-'])
        .take(3)
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

/// Models for this CLI version from the bundled manifest.
pub fn manifest_models(version: Option<&str>) -> Vec<ServerProviderModel> {
    let manifest: Value = serde_json::from_str(MANIFEST).unwrap_or(Value::Null);
    let default = manifest
        .pointer("/defaults/chat")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let installed = version.map(version_parts);
    let Some(models) = manifest.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    models
        .iter()
        .filter(|model| {
            let min = model
                .pointer("/adapter/claudeCode/minVersion")
                .and_then(Value::as_str);
            match (min, &installed) {
                (Some(min), Some(installed)) => version_parts(min) <= *installed,
                _ => true,
            }
        })
        .filter_map(|model| {
            let slug = model.get("slug")?.as_str()?.to_string();
            let profile_name = model.get("profile").and_then(Value::as_str);
            let mut capabilities = profile_name
                .and_then(|profile| manifest.pointer(&format!("/profiles/{profile}/capabilities")))
                .and_then(|value| serde_json::from_value::<ModelCapabilities>(value.clone()).ok())
                .unwrap_or_default();
            let fixed_window = profile_name
                .and_then(|profile| {
                    manifest.pointer(&format!(
                        "/profiles/{profile}/adapter/claudeCode/fixedContextWindowTokens"
                    ))
                })
                .or_else(|| model.pointer("/adapter/claudeCode/fixedContextWindowTokens"))
                .and_then(Value::as_u64);
            let descriptors = capabilities
                .option_descriptors
                .as_deref()
                .unwrap_or_default();
            let max_option_window = descriptors.iter().find_map(|d| match d {
                goat2_contracts::ProviderOptionDescriptor::Select { id, options, .. }
                    if id == "contextWindow" =>
                {
                    options
                        .iter()
                        .filter_map(|o| match o.id.as_str() {
                            "1m" | "1000000" => Some(1_000_000_u64),
                            "200k" | "200000" => Some(200_000_u64),
                            _ => None,
                        })
                        .max()
                }
                _ => None,
            });
            capabilities.context_window_tokens = capabilities
                .context_window_tokens
                .or(fixed_window)
                .or(max_option_window)
                .or(Some(200_000));
            if capabilities.input_modalities.is_none() {
                capabilities.input_modalities = Some(goat2_contracts::ModelInputModalities {
                    image: Some(true),
                    audio: None,
                    video: None,
                    pdf: Some(true),
                });
            }
            if descriptors.iter().any(|d| match d {
                goat2_contracts::ProviderOptionDescriptor::Select { id, .. }
                | goat2_contracts::ProviderOptionDescriptor::Boolean { id, .. } => {
                    id == "effort" || id == "thinking"
                }
            }) {
                capabilities.supports_reasoning = Some(true);
            }
            if descriptors.iter().any(|d| match d {
                goat2_contracts::ProviderOptionDescriptor::Select { id, .. }
                | goat2_contracts::ProviderOptionDescriptor::Boolean { id, .. } => id == "fastMode",
            }) {
                capabilities.supports_fast_mode = Some(true);
            }
            if capabilities.supports_adaptive_thinking.is_none()
                && descriptors.iter().any(|d| match d {
                    goat2_contracts::ProviderOptionDescriptor::Select {
                        id,
                        prompt_injected_values,
                        ..
                    } if id == "effort" => prompt_injected_values
                        .as_deref()
                        .is_some_and(|vals| vals.iter().any(|v| v == "ultrathink")),
                    _ => false,
                })
            {
                capabilities.supports_adaptive_thinking = Some(true);
            }
            Some(ServerProviderModel {
                name: model
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(&slug)
                    .to_string(),
                short_name: None,
                sub_provider: None,
                aliases: model
                    .get("aliases")
                    .and_then(|a| serde_json::from_value::<Vec<String>>(a.clone()).ok()),
                badge: None,
                is_custom: false,
                is_default: (slug == default).then_some(true),
                is_legacy: (model.get("status").and_then(Value::as_str) == Some("legacy"))
                    .then_some(true),
                supports_text_generation: None,
                capabilities: Some(capabilities),
                slug,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_models_set_adaptive_thinking_and_5_5_legacy_status_offline() {
        let models = manifest_models(Some("2.1.358"));
        let by_slug = |slug: &str| {
            models
                .iter()
                .find(|m| m.slug == slug)
                .unwrap_or_else(|| panic!("{slug} missing from manifest"))
        };

        // Adaptive-thinking models expose supports_adaptive_thinking offline.
        for slug in [
            "claude-opus-5-6",
            "claude-sonnet-5-6",
            "claude-haiku-5-5",
            "claude-opus-4-7",
        ] {
            assert_eq!(
                by_slug(slug)
                    .capabilities
                    .as_ref()
                    .and_then(|c| c.supports_adaptive_thinking),
                Some(true),
                "{slug} should expose supports_adaptive_thinking offline"
            );
        }
        // Non-adaptive legacy models leave supports_adaptive_thinking unset offline.
        for slug in ["claude-opus-4-5", "claude-haiku-4-5"] {
            assert_eq!(
                by_slug(slug)
                    .capabilities
                    .as_ref()
                    .and_then(|c| c.supports_adaptive_thinking),
                None,
                "{slug} does not have adaptive thinking in manifest"
            );
        }
        // Opus 5.5 and Sonnet 5.5 are superseded by 5.6 (live overflow: true -> legacy).
        assert_eq!(by_slug("claude-opus-5-5").is_legacy, Some(true));
        assert_eq!(by_slug("claude-sonnet-5-5").is_legacy, Some(true));
        assert_eq!(by_slug("claude-opus-5-6").is_legacy, None);
        assert_eq!(by_slug("claude-sonnet-5-6").is_legacy, None);
        assert_eq!(by_slug("claude-haiku-5-5").is_legacy, None);
    }
}
