//! Aside's skills: the ones the signed-in account wrote. From Aside's folder only accounts.json is
//! opened besides them, never its credentials, its database or the skills it ships.

use std::fs;
use std::path::Path;

use goat2_contracts::SkillSource;

use super::frontmatter::extract_frontmatter;
use super::read_entries_lenient;
use super::roots::DiscoveredSkillRoot;
use super::safe_fs::{is_plain_component, read_user_config, real_within};

pub(super) fn roots(aside_home: &Path) -> Vec<DiscoveredSkillRoot> {
    let Some(id) = current_account(aside_home) else {
        return Vec::new();
    };
    let account = aside_home.join("u").join(id.to_string());
    let Some(real_account) = real_within(&account, aside_home) else {
        return Vec::new();
    };
    let mut folders = vec![account.join("skills").join("user")];
    let mut agents = read_entries_lenient(&account.join("agents"));
    agents.sort();
    let agents = agents.into_iter().filter(|slug| is_plain_component(slug));
    folders.extend(agents.map(|slug| account.join("agents").join(slug).join("skills")));
    folders
        .into_iter()
        .filter_map(|path| {
            let real = fs::canonicalize(&path).ok()?;
            // Exactly the folder it is named as: a link could lead to the shipped skills beside it.
            if real != real_account.join(path.strip_prefix(&account).ok()?) {
                return None;
            }
            let mut root = DiscoveredSkillRoot::new(path, SkillSource::Agents);
            root.harness_id = Some("aside");
            root.confinement_root = Some(real);
            root.rules.aside = true;
            Some(root)
        })
        .collect()
}

fn current_account(aside_home: &Path) -> Option<u64> {
    let file = aside_home.join("accounts.json");
    let accounts = read_user_config(&file, |text| {
        serde_json::from_str::<serde_json::Value>(text).ok()
    });
    accounts.ok()??.get("currentAccountId")?.as_u64()
}

/// Whether Aside itself keeps this skill off its list: switched off, for one site, or internal.
/// Unfinished frontmatter counts as hidden, since the reason may be in the missing part.
pub(super) fn is_hidden(contents: &str) -> bool {
    let Some(block) = extract_frontmatter(contents) else {
        return contents.starts_with("---");
    };
    let mut in_metadata = false;
    block.lines().any(|line| {
        let nested = line.starts_with([' ', '\t']);
        let Some((key, value)) = line.split_once(':') else {
            return false;
        };
        let (key, value) = (unquoted(key), value.trim());
        if !nested {
            in_metadata = key == "metadata";
        }
        match key {
            "disabled" | "siteSpecific" => is_true(value),
            "internal" => nested && in_metadata && is_true(value),
            "metadata" if !nested => value
                .trim_matches(['{', '}'])
                .split(',')
                .filter_map(|pair| pair.split_once(':'))
                .any(|(key, value)| {
                    matches!(unquoted(key), "internal" | "disabled" | "siteSpecific")
                        && is_true(value)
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
