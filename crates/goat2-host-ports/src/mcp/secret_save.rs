//! Arguments and host-free validators for agent Vault mutation paths (`secret.set`,
//! `secret.create`, `secret.rotate`, `secret.update`, `secret.restore_previous_password`,
//! `secret.prepare_fill`, `secret.enroll_totp`, `secret.delete`).
//!
//! Every error message is fixed text so a decoder failure can never quote secret plaintext.

use goat2_contracts::{
    MAX_MANAGED_SECRET_NAME_UTF16, MAX_MANAGED_SECRET_VALUE_BYTES, SecretPlaintext,
};
use goat2_host_secrets::{
    AgentLoginField, AgentSiteBindingAttempt, PasswordGenerationSpec, normalize_secret_origin,
    validate_generation_spec,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::control_extended::valid_client_request_id;

/// Custom labeled secondary secret field entry on agent vault create/update calls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretCustomFieldArgs {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<SecretPlaintext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generate: Option<PasswordGenerationSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretSaveArgs {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<SecretPlaintext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generate: Option<PasswordGenerationSpec>,
    /// Optional item kind on `secret.create` (`"secret"` or `"login"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Username when creating a `"login"` item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<SecretPlaintext>,
    /// Custom labeled secondary secret fields (for example PINs) when creating a `"login"` item.
    #[serde(
        default,
        alias = "custom_fields",
        skip_serializing_if = "Option::is_none"
    )]
    pub custom_fields: Option<Vec<SecretCustomFieldArgs>>,
    /// Only for a new secret or login: where a saved value may go never changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    pub client_request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretUpdateArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<SecretPlaintext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generate: Option<PasswordGenerationSpec>,
    #[serde(
        default,
        alias = "restore_previous_password",
        skip_serializing_if = "Option::is_none"
    )]
    pub restore_previous_password: Option<bool>,
    #[serde(
        default,
        alias = "custom_fields",
        skip_serializing_if = "Option::is_none"
    )]
    pub custom_fields: Option<Vec<SecretCustomFieldArgs>>,
    #[serde(
        default,
        alias = "remove_custom_fields",
        skip_serializing_if = "Option::is_none"
    )]
    pub remove_custom_fields: Option<Vec<String>>,
    pub client_request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretRestorePreviousPasswordArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub client_request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretPrepareFillArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub origin: String,
    /// Target field: `"password"`, `"previous-password"`, or `"custom:<label>"` (or a custom field label).
    pub field: String,
    pub client_request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretEnrollTotpArgs {
    pub tab_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generate: Option<PasswordGenerationSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace: Option<bool>,
    pub client_request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretDeleteArgs {
    pub name: String,
    pub client_request_id: String,
}

/// Whether the arguments of this path may carry plaintext secret material.
pub fn takes_secret_value(path: &str) -> bool {
    matches!(
        path,
        "secret.set" | "secret.create" | "secret.rotate" | "secret.update"
    )
}

/// Extracts any forbidden site-binding mutation keys present on an agent `secret.update` payload
/// (including camelCase, snake_case, and nested object variants).
pub fn detect_site_binding_attempt(args: &Value) -> AgentSiteBindingAttempt {
    fn walk(value: &Value, depth: usize, out: &mut AgentSiteBindingAttempt) {
        if depth > 8 {
            return;
        }
        match value {
            Value::Object(map) => {
                for (k, v) in map {
                    let norm: String = k
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric())
                        .map(|c| c.to_ascii_lowercase())
                        .collect();
                    match norm.as_str() {
                        "site" | "sites" | "siteurl" | "siteurls" | "website" | "websites" => {
                            out.site_present = true;
                        }
                        "origin" | "boundorigin" | "allowedorigin" => out.origin_present = true,
                        "origins" | "boundorigins" | "allowedorigins" => out.origins_present = true,
                        "url" | "boundurl" | "loginurl" => out.url_present = true,
                        "urls" | "boundurls" | "loginurls" => out.urls_present = true,
                        "domain" | "domains" | "host" | "hosts" => out.domain_present = true,
                        _ => {}
                    }
                    walk(v, depth + 1, out);
                }
            }
            Value::Array(list) => {
                for item in list {
                    walk(item, depth + 1, out);
                }
            }
            _ => {}
        }
    }
    let mut out = AgentSiteBindingAttempt::default();
    walk(args, 0, &mut out);
    out
}

pub fn decode_secret_save(path: &str, args: &Value) -> Result<SecretSaveArgs, &'static str> {
    let args = SecretSaveArgs::deserialize(args).map_err(|_| {
        "Pass name, clientRequestId, and either value or generate. secret.set and secret.create also take site (and secret.create supports kind, username, and customFields). Nothing else is accepted."
    })?;
    check_name(&args.name, &args.client_request_id)?;
    match (&args.value, &args.generate) {
        (Some(val), None) => {
            if val.as_str().trim().is_empty() {
                return Err("value must not be empty");
            }
            if val.as_str().len() > MAX_MANAGED_SECRET_VALUE_BYTES {
                return Err("value must be at most 65536 bytes");
            }
        }
        (None, Some(spec)) => {
            validate_generation_spec(spec)
                .map_err(|_| "generate rules are invalid or unsatisfiable")?;
        }
        _ => return Err("pass exactly one of value or generate"),
    }
    if let Some(kind) = args.kind.as_deref() {
        if path != "secret.create" {
            return Err("kind is only supported on secret.create");
        }
        if !matches!(kind, "secret" | "login") {
            return Err("kind must be 'secret' or 'login'");
        }
    }
    let is_login = args.kind.as_deref() == Some("login");
    if !is_login && (args.username.is_some() || args.custom_fields.is_some()) {
        return Err("username and customFields require kind 'login' on secret.create");
    }
    if let Some(username) = &args.username
        && username.as_str().len() > MAX_MANAGED_SECRET_VALUE_BYTES
    {
        return Err("username must be at most 65536 bytes");
    }
    if let Some(fields) = &args.custom_fields {
        check_custom_fields(fields)?;
    }
    if is_login && args.site.as_deref().and_then(canonical_site).is_none() {
        return Err("login creation requires a valid https or localhost site");
    }
    match args.site.as_deref() {
        Some(_) if path == "secret.rotate" => Err("secret.rotate keeps the saved site"),
        Some(site) if canonical_site(site).is_none() => {
            Err("site must be a host name or an https address")
        }
        _ => Ok(args),
    }
}

pub fn decode_secret_update(args: &Value) -> Result<SecretUpdateArgs, &'static str> {
    if detect_site_binding_attempt(args).any_present() {
        return Err(
            "Bound origins and URLs on saved vault items cannot be added, removed, or modified by agents; update site bindings in the owner Vault UI.",
        );
    }
    let args = SecretUpdateArgs::deserialize(args).map_err(|_| {
        "Pass id or name, clientRequestId, and at least one update field (value, generate, restorePreviousPassword, customFields, or removeCustomFields). Bound site fields cannot be changed by agents."
    })?;
    check_selector(
        args.id.as_deref(),
        args.name.as_deref(),
        &args.client_request_id,
    )?;
    if args.value.is_some() && args.generate.is_some() {
        return Err("pass at most one of value or generate");
    }
    if args.restore_previous_password == Some(true)
        && (args.value.is_some() || args.generate.is_some())
    {
        return Err("restorePreviousPassword cannot be combined with value or generate");
    }
    if let Some(val) = &args.value {
        if val.as_str().trim().is_empty() {
            return Err("value must not be empty");
        }
        if val.as_str().len() > MAX_MANAGED_SECRET_VALUE_BYTES {
            return Err("value must be at most 65536 bytes");
        }
    }
    if let Some(spec) = &args.generate {
        validate_generation_spec(spec)
            .map_err(|_| "generate rules are invalid or unsatisfiable")?;
    }
    if let Some(fields) = &args.custom_fields {
        check_custom_fields(fields)?;
    }
    if let Some(remove) = &args.remove_custom_fields
        && remove.iter().any(|l| l.trim().is_empty() || l.len() > 128)
    {
        return Err("removeCustomFields entries must be non-empty labels");
    }
    let has_change = args.value.is_some()
        || args.generate.is_some()
        || args.restore_previous_password == Some(true)
        || args.custom_fields.as_ref().is_some_and(|f| !f.is_empty())
        || args
            .remove_custom_fields
            .as_ref()
            .is_some_and(|f| !f.is_empty());
    if !has_change {
        return Err("secret.update requires at least one mutation");
    }
    Ok(args)
}

pub fn decode_secret_restore_previous_password(
    args: &Value,
) -> Result<SecretRestorePreviousPasswordArgs, &'static str> {
    let args = SecretRestorePreviousPasswordArgs::deserialize(args)
        .map_err(|_| "Pass id or name and clientRequestId as strings. Nothing else is accepted.")?;
    check_selector(
        args.id.as_deref(),
        args.name.as_deref(),
        &args.client_request_id,
    )?;
    Ok(args)
}

pub fn decode_secret_prepare_fill(args: &Value) -> Result<SecretPrepareFillArgs, &'static str> {
    let args = SecretPrepareFillArgs::deserialize(args).map_err(|_| {
        "Pass origin, field, clientRequestId, and id or name as strings. Nothing else is accepted."
    })?;
    if !valid_client_request_id(&args.client_request_id) {
        return Err("clientRequestId is required");
    }
    if let Some(id) = args.id.as_deref()
        && (id.trim().is_empty() || id.len() > 128)
    {
        return Err("id must be a non-empty string");
    }
    if let Some(name) = args.name.as_deref() {
        check_name_only(name)?;
    }
    if canonical_site(&args.origin).is_none() {
        return Err("origin must be a valid https or localhost address");
    }
    if AgentLoginField::parse(&args.field).is_none() {
        return Err("field must be 'password', 'previous-password', or a custom field label");
    }
    Ok(args)
}

pub fn decode_secret_enroll_totp(args: &Value) -> Result<SecretEnrollTotpArgs, &'static str> {
    let args = SecretEnrollTotpArgs::deserialize(args).map_err(|_| {
        "Pass tabId, clientRequestId, and optional id, name, username, generate, or replace. Nothing else is accepted."
    })?;
    if !valid_client_request_id(&args.client_request_id) {
        return Err("clientRequestId is required");
    }
    if args.tab_id.trim().is_empty() || args.tab_id.len() > 256 {
        return Err("tabId must be a non-empty string");
    }
    if let Some(id) = args.id.as_deref()
        && (id.trim().is_empty() || id.len() > 128)
    {
        return Err("id must be a non-empty string");
    }
    if let Some(name) = args.name.as_deref() {
        check_name_only(name)?;
    }
    if let Some(spec) = &args.generate {
        validate_generation_spec(spec)
            .map_err(|_| "generate rules are invalid or unsatisfiable")?;
    }
    Ok(args)
}

pub fn decode_secret_delete(args: &Value) -> Result<SecretDeleteArgs, &'static str> {
    let args = SecretDeleteArgs::deserialize(args)
        .map_err(|_| "Pass name and clientRequestId as strings. Nothing else is accepted.")?;
    check_name(&args.name, &args.client_request_id)?;
    Ok(args)
}

fn check_custom_fields(fields: &[SecretCustomFieldArgs]) -> Result<(), &'static str> {
    if fields.len() > goat2_host_secrets::vault::items::MAX_LOGIN_CUSTOM_FIELDS {
        return Err("too many customFields");
    }
    for field in fields {
        if field.label.trim().is_empty()
            || field.label.encode_utf16().count()
                > goat2_host_secrets::vault::items::MAX_CUSTOM_FIELD_LABEL_UTF16
        {
            return Err("customFields label must be 1 to 64 characters");
        }
        match (&field.value, &field.generate) {
            (Some(val), None) => {
                if val.as_str().trim().is_empty() {
                    return Err("customFields value must not be empty");
                }
                if val.as_str().len() > MAX_MANAGED_SECRET_VALUE_BYTES {
                    return Err("customFields value must be at most 65536 bytes");
                }
            }
            (None, Some(spec)) => {
                validate_generation_spec(spec)
                    .map_err(|_| "customFields generate rules are invalid or unsatisfiable")?;
            }
            _ => return Err("each customFields entry must pass exactly one of value or generate"),
        }
    }
    Ok(())
}

fn check_selector(
    id: Option<&str>,
    name: Option<&str>,
    client_request_id: &str,
) -> Result<(), &'static str> {
    if !valid_client_request_id(client_request_id) {
        return Err("clientRequestId is required");
    }
    match (id, name) {
        (Some(id), _) => {
            if id.trim().is_empty() || id.len() > 128 {
                return Err("id must be a non-empty string");
            }
            if let Some(name) = name {
                check_name_only(name)?;
            }
            Ok(())
        }
        (None, Some(name)) => check_name_only(name),
        (None, None) => Err("pass id or name"),
    }
}

fn check_name_only(name: &str) -> Result<(), &'static str> {
    if name.trim().is_empty()
        || name.encode_utf16().count() > MAX_MANAGED_SECRET_NAME_UTF16
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
    {
        return Err("name must be 1 to 128 characters without slashes");
    }
    Ok(())
}

fn check_name(name: &str, client_request_id: &str) -> Result<(), &'static str> {
    check_name_only(name)?;
    if !valid_client_request_id(client_request_id) {
        return Err("clientRequestId is required");
    }
    Ok(())
}

/// The origin a site stands for. A host name alone means https on its default port, as in the Vault.
pub fn canonical_site(site: &str) -> Option<String> {
    let site = site.trim();
    if site.contains("://") {
        return normalize_secret_origin(site);
    }
    normalize_secret_origin(&format!("https://{site}"))
}
