//! Aside's skills: the ones the signed-in account wrote. From Aside's folder only accounts.json is
//! opened besides them, never its credentials, its database or the skills it ships.

use std::fs;
use std::path::{Path, PathBuf};

use goat2_contracts::{GOAT_SKILL_SCOPE, SkillSource};
use serde_json::Value;

use super::frontmatter::extract_frontmatter;
use super::plugins::is_valid_plugin_component;
use super::read_entries_lenient;
use super::roots::DiscoveredSkillRoot;
use super::safe_fs::{is_plain_component, read_user_config, real_within};

pub(super) fn roots(
    aside_home: &Path,
    configured_account: Option<&str>,
) -> Vec<DiscoveredSkillRoot> {
    let Some(id) = resolve_account(aside_home, configured_account) else {
        return Vec::new();
    };
    let account = aside_home.join("u").join(id.to_string());
    let Some(real_account) = real_within(&account, aside_home) else {
        return Vec::new();
    };
    let mut folders: Vec<(PathBuf, Option<String>)> =
        vec![(account.join("skills").join("user"), None)];
    let mut agents = read_entries_lenient(&account.join("agents"));
    agents.sort();
    let agents = agents.into_iter().filter(|slug| is_plain_component(slug));
    folders.extend(agents.map(|slug| {
        let path = account.join("agents").join(&slug).join("skills");
        let plugin = (is_valid_plugin_component(&slug)
            && !slug.eq_ignore_ascii_case(GOAT_SKILL_SCOPE))
        .then_some(slug);
        (path, plugin)
    }));
    folders
        .into_iter()
        .filter_map(|(path, plugin_name)| {
            let real = fs::canonicalize(&path).ok()?;
            // Exactly the folder it is named as: a link could lead to the shipped skills beside it.
            if real != real_account.join(path.strip_prefix(&account).ok()?) {
                return None;
            }
            let mut root = DiscoveredSkillRoot::new(path, SkillSource::Agents);
            root.harness_id = Some("aside");
            root.plugin_name = plugin_name;
            root.confinement_root = Some(real);
            root.rules.aside = true;
            Some(root)
        })
        .collect()
}

/// Reads the configured `asideAccount` from GOAT's `<dataDir>/provider-instances.json` if an
/// enabled Aside provider instance specifies one.
pub(super) fn configured_account(data_dir: Option<&Path>) -> Option<String> {
    let file = data_dir?.join("provider-instances.json");
    let instances = read_user_config(&file, |text| serde_json::from_str::<Value>(text).ok())
        .ok()??
        .as_array()?
        .clone();
    let mut fallback = None;
    for inst in instances {
        if inst.get("driver").and_then(Value::as_str) != Some("aside") {
            continue;
        }
        if inst.get("enabled").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let account = inst
            .get("config")
            .and_then(|cfg| cfg.get("asideAccount"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        if let Some(account) = account {
            if inst.get("instanceId").and_then(Value::as_str) == Some("aside") {
                return Some(account);
            }
            if fallback.is_none() {
                fallback = Some(account);
            }
        }
    }
    fallback
}

fn resolve_account(aside_home: &Path, configured_account: Option<&str>) -> Option<u64> {
    if let Some(selector) = configured_account
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("default"))
    {
        return selected_account_id(selector);
    }
    current_account(aside_home)
}

/// Parses an Aside account selector such as `"u2"`, `"u2:profile"`, or `"2"`.
fn selected_account_id(selector: &str) -> Option<u64> {
    let account = selector.split_once(':').map_or(selector, |(id, _)| id);
    let digits = account.strip_prefix('u').unwrap_or(account);
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| digits.parse().ok())
        .flatten()
}

fn current_account(aside_home: &Path) -> Option<u64> {
    let file = aside_home.join("accounts.json");
    let parsed = read_user_config(&file, |text| serde_json::from_str::<Value>(text).ok()).ok()?;
    let Some(accounts) = parsed else {
        return Some(0);
    };
    let obj = accounts.as_object()?;
    match obj.get("currentAccountId") {
        None => Some(0),
        Some(value) => value.as_u64(),
    }
}

/// Whether Aside itself keeps this skill off its list: switched off, for one site, hidden, or
/// internal. Unfinished frontmatter counts as hidden, since the reason may be in the missing part.
pub(super) fn is_hidden(contents: &str) -> bool {
    let contents = contents.strip_prefix('\u{feff}').unwrap_or(contents);
    let Some(block) = extract_frontmatter(contents) else {
        return contents.starts_with("---");
    };
    let mut in_metadata = false;
    block.lines().any(|line| {
        if line.trim_start().starts_with('#') {
            return false;
        }
        let nested = line.starts_with([' ', '\t']);
        let Some((key, value)) = line.split_once(':') else {
            return false;
        };
        let (key, value) = (unquoted(key), value.trim());
        if !nested {
            in_metadata = key == "metadata";
        }
        match key {
            "disabled" | "siteSpecific" | "hidden" => is_true(value),
            "internal" => (!nested || in_metadata) && is_true(value),
            "metadata" if !nested => value
                .trim_matches(['{', '}'])
                .split(',')
                .filter_map(|pair| pair.split_once(':'))
                .any(|(key, value)| {
                    matches!(
                        unquoted(key),
                        "internal" | "disabled" | "siteSpecific" | "hidden"
                    ) && is_true(value)
                }),
            _ => false,
        }
    })
}

fn unquoted(text: &str) -> &str {
    text.trim().trim_matches(['"', '\''])
}

fn is_true(value: &str) -> bool {
    let value = value.split(" #").next().unwrap_or(value);
    let value = value.trim().trim_end_matches('}');
    matches!(
        unquoted(value).to_ascii_lowercase().as_str(),
        "true" | "yes" | "on"
    )
}
