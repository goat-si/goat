//! Aside's skills: the ones the signed-in account wrote. From Aside's folder only accounts.json is
//! opened besides them, never its credentials, its database or the skills it ships.

use std::fs;
use std::path::{Path, PathBuf};

use goat2_contracts::{GOAT_SKILL_SCOPE, SkillSource};
use goat2_engine_api::aside_skills::{is_aside_hidden_frontmatter, selected_account_id};
use goat2_engine_api::private_fs::is_real_dir_no_follow;
use serde_json::Value;

use super::plugins::is_valid_plugin_component;
use super::read_entries_lenient;
use super::roots::DiscoveredSkillRoot;
use super::safe_fs::{is_plain_component, read_user_config};

/// Configured Aside account selection from provider settings or environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum ConfiguredAccount {
    /// No explicit override configured; fall back to `accounts.json` (default `0`).
    #[default]
    Unset,
    /// Explicit account selector configured (e.g. `"u2"`, `"u2:profile"`, `"2"`).
    Selected(String),
    /// Provider configuration was unreadable, malformed, or contained an invalid type; fail closed.
    Invalid,
}

pub(super) fn roots(aside_home: &Path, configured: &ConfiguredAccount) -> Vec<DiscoveredSkillRoot> {
    let Some(id) = resolve_account(aside_home, configured) else {
        return Vec::new();
    };
    let id_str = id.to_string();
    let Some((account, real_account)) = confined_account_dir(aside_home, &id_str) else {
        return Vec::new();
    };
    let mut folders: Vec<(PathBuf, Option<String>)> =
        vec![(account.join("skills").join("user"), None)];
    let agents_dir = account.join("agents");
    if is_real_dir_no_follow(&agents_dir) {
        let mut agents = read_entries_lenient(&agents_dir);
        agents.sort();
        let agents = agents.into_iter().filter(|slug| is_plain_component(slug));
        folders.extend(agents.map(|slug| {
            let path = agents_dir.join(&slug).join("skills");
            let plugin = (is_valid_plugin_component(&slug)
                && !slug.eq_ignore_ascii_case(GOAT_SKILL_SCOPE))
            .then_some(slug);
            (path, plugin)
        }));
    }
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

/// Ensures `aside_home/u/<id>` has no symlink components along `u` or `<id>` and resolves to
/// exactly `canonicalize(aside_home)/u/<id>` so intra-home symlinks cannot cross account folders.
fn confined_account_dir(aside_home: &Path, id: &str) -> Option<(PathBuf, PathBuf)> {
    let real_home = fs::canonicalize(aside_home).ok()?;
    let u_dir = aside_home.join("u");
    if !is_real_dir_no_follow(&u_dir) {
        return None;
    }
    let account = u_dir.join(id);
    if !is_real_dir_no_follow(&account) {
        return None;
    }
    let real_account = fs::canonicalize(&account).ok()?;
    let expected = real_home.join("u").join(id);
    (real_account == expected).then_some((account, real_account))
}

/// Reads the configured `asideAccount` from GOAT's `<dataDir>/provider-instances.json` if an
/// enabled Aside provider instance specifies one. Fails closed on unreadable/malformed config or
/// non-string values.
pub(super) fn configured_account(data_dir: Option<&Path>) -> ConfiguredAccount {
    let Some(data_dir) = data_dir else {
        return ConfiguredAccount::Unset;
    };
    let file = data_dir.join("provider-instances.json");
    let parsed = match read_user_config(&file, |text| serde_json::from_str::<Value>(text).ok()) {
        Ok(Some(value)) => value,
        Ok(None) => return ConfiguredAccount::Unset,
        Err(_) => return ConfiguredAccount::Invalid,
    };
    let Some(instances) = parsed.as_array() else {
        return ConfiguredAccount::Invalid;
    };
    // Select the canonical enabled Aside instance first ("aside"), else the first enabled Aside
    // instance, so a secondary instance never hijacks the default slot.
    let enabled_aside = |inst: &&Value| {
        inst.get("driver").and_then(Value::as_str) == Some("aside")
            && inst.get("enabled").and_then(Value::as_bool) != Some(false)
    };
    let selected = instances
        .iter()
        .find(|inst| {
            enabled_aside(inst) && inst.get("instanceId").and_then(Value::as_str) == Some("aside")
        })
        .or_else(|| instances.iter().find(enabled_aside));
    let Some(inst) = selected else {
        return ConfiguredAccount::Unset;
    };
    // Mirrors aside-acp's account_selector(): an API token binds its own account and ignores
    // asideAccount.
    if inst
        .get("secretConfig")
        .and_then(Value::as_array)
        .is_some_and(|keys| keys.iter().any(|k| k.as_str() == Some("apiToken")))
    {
        return ConfiguredAccount::Unset;
    }
    let Some(raw) = inst.get("config").and_then(|cfg| cfg.get("asideAccount")) else {
        return ConfiguredAccount::Unset;
    };
    match raw {
        Value::Null => ConfiguredAccount::Unset,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                ConfiguredAccount::Unset
            } else {
                ConfiguredAccount::Selected(trimmed.to_owned())
            }
        }
        _ => ConfiguredAccount::Invalid,
    }
}

fn resolve_account(aside_home: &Path, configured: &ConfiguredAccount) -> Option<u64> {
    match configured {
        ConfiguredAccount::Invalid => None,
        ConfiguredAccount::Selected(selector) => {
            let selector = selector.trim();
            if selector.is_empty() || selector.eq_ignore_ascii_case("default") {
                current_account(aside_home)
            } else {
                selected_account_id(selector)
            }
        }
        ConfiguredAccount::Unset => current_account(aside_home),
    }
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
    is_aside_hidden_frontmatter(contents)
}
