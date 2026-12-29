//! Pure, strictly non-secret projections for read-only Aside CLI discovery outputs
//! (`aside account list --json`, `aside host list --json`, `aside host profiles --json`).
//!
//! Never forwards `email`, `userId`, `analyticsId`, `profilePath`, tokens, or cookies.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::errors::AsideError;

const MAX_DISCOVERY_ITEMS: usize = 64;
const MAX_SELECTOR_LEN: usize = 128;

/// Strictly non-secret account metadata projected from `aside account list --json`.
/// Never carries email, userId, analyticsId, profilePath, tokens, or cookies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredAccount {
    pub selector: String,
    pub label: String,
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_plan: Option<String>,
    pub has_session: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profile_ids: Vec<String>,
}

/// Strictly non-secret host metadata projected from `aside host list --json` or Remote Control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredHost {
    pub id: String,
    pub label: String,
    pub online: bool,
    pub remote_control_enabled: bool,
    pub is_default: bool,
    pub is_local: bool,
}

/// Strictly non-secret browser profile metadata projected from `aside host profiles --json`.
/// Never carries raw filesystem profile paths or email addresses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredProfile {
    pub profile_id: String,
    pub label: String,
    pub connected: bool,
}

pub(crate) fn validate_cli_selector<'a>(label: &str, raw: &'a str) -> Result<&'a str, AsideError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_SELECTOR_LEN
        || trimmed.starts_with('-')
        || trimmed.chars().any(char::is_control)
    {
        return Err(AsideError::invalid_selection(format!(
            "Invalid Aside {label} selector."
        )));
    }
    Ok(trimmed)
}

fn contains_email(s: &str) -> bool {
    s.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '<' | '>' | '(' | ')' | '[' | ']' | ',' | ';' | '"' | '\''
            )
    })
    .any(|token| {
        let Some((local, domain)) = token.split_once('@') else {
            return false;
        };
        !local.is_empty()
            && domain.contains('.')
            && !domain.starts_with('.')
            && !domain.ends_with('.')
    })
}

fn looks_like_filesystem_path(s: &str) -> bool {
    s.starts_with('/')
        || s.starts_with("~/")
        || s.contains('\\')
        || (s.len() >= 3 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':')
}

pub(crate) fn sanitize_non_secret_label(raw: &str, max_len: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > max_len
        || trimmed.chars().any(char::is_control)
        || contains_email(trimmed)
        || looks_like_filesystem_path(trimmed)
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn clean_label(val: Option<&Value>, max_len: usize) -> Option<String> {
    val.and_then(Value::as_str)
        .and_then(|s| sanitize_non_secret_label(s, max_len))
}

fn clean_id(val: Option<&Value>, max_len: usize) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= max_len
                && !s.chars().any(char::is_control)
                && !contains_email(s)
        })
        .map(str::to_owned)
}

pub(crate) fn parse_accounts_json(raw: &Value) -> Vec<DiscoveredAccount> {
    let current_id = raw.get("currentAccountId").and_then(Value::as_i64);
    let current_str = clean_label(
        raw.get("currentAccount")
            .or_else(|| raw.get("activeAccount"))
            .or_else(|| raw.get("currentAccountId")),
        64,
    );
    let items = raw
        .get("accounts")
        .and_then(Value::as_array)
        .or_else(|| raw.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in items.iter().take(MAX_DISCOVERY_ITEMS) {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let (selector, id_matches) = if let Some(num) = obj.get("id").and_then(Value::as_i64) {
            (format!("u{num}"), current_id == Some(num))
        } else if let Some(sel) = clean_id(
            obj.get("selector").or_else(|| obj.get("id")),
            MAX_SELECTOR_LEN,
        ) {
            let matches = current_str.as_deref() == Some(sel.as_str());
            (sel, matches)
        } else {
            continue;
        };
        let label = clean_label(obj.get("name").or_else(|| obj.get("label")), 128)
            .unwrap_or_else(|| selector.clone());
        let active = obj
            .get("active")
            .and_then(Value::as_bool)
            .unwrap_or(id_matches);
        let subscription_plan =
            clean_label(obj.get("subscriptionPlan").or_else(|| obj.get("plan")), 64);
        let has_session = obj
            .get("hasSession")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let profile_ids = obj
            .get("profileBindings")
            .and_then(Value::as_array)
            .map(|bindings| {
                bindings
                    .iter()
                    .take(MAX_DISCOVERY_ITEMS)
                    .filter_map(|b| clean_label(b.get("profileId"), MAX_SELECTOR_LEN))
                    .collect()
            })
            .unwrap_or_default();
        out.push(DiscoveredAccount {
            selector,
            label,
            active,
            subscription_plan,
            has_session,
            profile_ids,
        });
    }
    out
}

pub(crate) fn parse_hosts_json(raw: &Value) -> Vec<DiscoveredHost> {
    let default_host = clean_label(
        raw.get("defaultHost")
            .or_else(|| raw.get("selectedHost"))
            .or_else(|| raw.get("currentHost")),
        MAX_SELECTOR_LEN,
    );
    let items = raw
        .get("hosts")
        .and_then(Value::as_array)
        .or_else(|| raw.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in items.iter().take(MAX_DISCOVERY_ITEMS) {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(id) = clean_label(
            obj.get("id").or_else(|| obj.get("hostId")),
            MAX_SELECTOR_LEN,
        ) else {
            continue;
        };
        let label = clean_label(
            obj.get("deviceName")
                .or_else(|| obj.get("label"))
                .or_else(|| obj.get("name")),
            128,
        )
        .unwrap_or_else(|| id.clone());
        let online = obj.get("online").and_then(Value::as_bool).unwrap_or(false);
        let remote_control_enabled = obj
            .get("remoteControlEnabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let is_local = obj
            .get("isLocal")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| id.eq_ignore_ascii_case("local"));
        let is_default = obj
            .get("isDefault")
            .or_else(|| obj.get("default"))
            .and_then(Value::as_bool)
            .unwrap_or_else(|| default_host.as_deref() == Some(id.as_str()));
        out.push(DiscoveredHost {
            id,
            label,
            online,
            remote_control_enabled,
            is_default,
            is_local,
        });
    }
    out
}

pub(crate) fn parse_profiles_json(raw: &Value) -> Vec<DiscoveredProfile> {
    let items = raw
        .get("profiles")
        .and_then(Value::as_array)
        .or_else(|| raw.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in items.iter().take(MAX_DISCOVERY_ITEMS) {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(profile_id) = clean_label(
            obj.get("profileId").or_else(|| obj.get("id")),
            MAX_SELECTOR_LEN,
        ) else {
            continue;
        };
        let label = clean_label(obj.get("label").or_else(|| obj.get("name")), 128)
            .unwrap_or_else(|| profile_id.clone());
        let connected = obj
            .get("connected")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        out.push(DiscoveredProfile {
            profile_id,
            label,
            connected,
        });
    }
    out
}
