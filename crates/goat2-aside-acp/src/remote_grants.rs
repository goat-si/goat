//! Remote Control folder/app grant models, strict validators, and active agent UUID resolution
//! (`agents.list`, `settings.listFolderGrants`, `settings.revokeFolderGrant`,
//! `settings.listAppGrants`, `settings.revokeAppGrant`).

use std::sync::PoisonError;

use goat2_secret_redaction::{redact_exact_needles, replacement};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::errors::AsideError;

use super::{RemoteControlClient, validate_path_segment};

const MAX_FOLDER_GRANT_PATH_BYTES: usize = 4096;
const MAX_GRANT_ID_LEN: usize = 256;
const MAX_AGENT_ID_LEN: usize = 128;
const MAX_FOLDER_GRANTS: usize = 256;
const MAX_APP_GRANTS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderGrant {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppGrant {
    pub grant_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted_at: Option<String>,
}

/// Strictly validate a folder grant path.
/// Preserves the exact path string (including a meaningful trailing space in a directory name).
pub fn validate_folder_grant_path(raw: &str) -> Result<String, AsideError> {
    if raw.is_empty() || raw.trim().is_empty() || raw.len() > MAX_FOLDER_GRANT_PATH_BYTES {
        return Err(AsideError::invalid_selection(
            "Invalid folder grant path: must be non-empty and within 4096 bytes.",
        ));
    }
    if raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err(AsideError::invalid_selection(
            "Invalid folder grant path: must not contain control characters.",
        ));
    }
    let is_windows_abs = raw.len() >= 3
        && raw.as_bytes()[0].is_ascii_alphabetic()
        && raw.as_bytes()[1] == b':'
        && matches!(raw.as_bytes()[2], b'\\' | b'/');
    let is_home_rel = raw == "~" || raw.starts_with("~/");
    let is_unix_abs = raw.starts_with('/');
    if !is_unix_abs && !is_home_rel && !is_windows_abs {
        return Err(AsideError::invalid_selection(
            "Invalid folder grant path: must be an absolute path or start with ~/.",
        ));
    }
    if raw.split(['/', '\\']).any(|segment| segment == "..") {
        return Err(AsideError::invalid_selection(
            "Invalid folder grant path: must not contain parent-directory traversal.",
        ));
    }
    Ok(raw.to_owned())
}

/// Strictly validate a folder or app grant identifier before forwarding to Remote Control.
pub fn validate_grant_id(raw: &str) -> Result<String, AsideError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_GRANT_ID_LEN
        || trimmed.contains("..")
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | '?' | '#'))
    {
        return Err(AsideError::invalid_selection("Invalid grant id."));
    }
    Ok(trimmed.to_owned())
}

/// Strictly validate an optional folder grant identifier before forwarding to Remote Control.
pub fn validate_folder_grant_id(raw: &str) -> Result<String, AsideError> {
    validate_grant_id(raw).map_err(|_| AsideError::invalid_selection("Invalid folder grant id."))
}

/// Strictly validate an active agent UUID / identifier before forwarding to Remote Control.
pub fn validate_agent_id(raw: &str) -> Result<String, AsideError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_AGENT_ID_LEN
        || trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(AsideError::invalid_selection("Invalid agent id."));
    }
    Ok(trimmed.to_owned())
}

impl RemoteControlClient {
    pub(super) fn record_host_agent_ids_from_value(&self, body: &Value) {
        let Some(hosts) = body.get("hosts").and_then(Value::as_array) else {
            return;
        };
        // Only apply a top-level activeAgentId/agentId when exactly one host is present.
        let top_agent = if hosts.len() == 1 {
            body.get("activeAgentId")
                .or_else(|| body.get("agentId"))
                .and_then(Value::as_str)
                .and_then(|raw| validate_agent_id(raw).ok())
        } else {
            None
        };
        let mut cache = self
            .host_agent_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for host in hosts {
            let Some(host_id) = host.get("id").and_then(Value::as_str) else {
                continue;
            };
            let host_agent = host
                .get("activeAgentId")
                .or_else(|| host.get("agentId"))
                .and_then(Value::as_str)
                .and_then(|raw| validate_agent_id(raw).ok())
                .or_else(|| top_agent.clone());
            if let Some(agent_id) = host_agent {
                cache.insert(host_id.to_owned(), agent_id);
            }
        }
    }

    /// Resolve the active agent UUID for `host_id`, using any cached host advertisement first
    /// and falling back to allowlisted `agents.list`.
    pub async fn resolve_active_agent_id(&self, host_id: &str) -> Result<String, AsideError> {
        let host_id = validate_path_segment("host_id", host_id)?;
        if let Some(cached) = self
            .host_agent_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(host_id)
            .cloned()
        {
            return Ok(cached);
        }
        let raw = self.trpc_call(host_id, "agents.list", json!({})).await?;
        let agent_id = parse_active_agent_id(&raw)?;
        self.host_agent_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(host_id.to_owned(), agent_id.clone());
        Ok(agent_id)
    }

    /// Read-only list of Aside folder grants via allowlisted `settings.listFolderGrants`,
    /// passing `{ agentId }` resolved from the active agent UUID.
    pub async fn list_folder_grants(
        &self,
        host_id: &str,
    ) -> Result<(Vec<FolderGrant>, usize), AsideError> {
        let agent_id = self.resolve_active_agent_id(host_id).await?;
        self.list_folder_grants_for_agent(host_id, &agent_id).await
    }

    /// Read-only list of Aside folder grants for an explicit `agent_id`.
    pub async fn list_folder_grants_for_agent(
        &self,
        host_id: &str,
        agent_id: &str,
    ) -> Result<(Vec<FolderGrant>, usize), AsideError> {
        let checked_agent = validate_agent_id(agent_id)?;
        let raw = self
            .trpc_call(
                host_id,
                "settings.listFolderGrants",
                json!({ "agentId": checked_agent }),
            )
            .await?;
        parse_folder_grants(&raw)
    }

    /// Explicitly revoke one Aside folder grant via allowlisted `settings.revokeFolderGrant`,
    /// passing `{ agentId, grantId }` and accepting `{ removed: true }` or legacy `{ revoked: true }`.
    pub async fn revoke_folder_grant(
        &self,
        host_id: &str,
        grant_id: &str,
    ) -> Result<(), AsideError> {
        let checked_id = validate_folder_grant_id(grant_id)?;
        let agent_id = self.resolve_active_agent_id(host_id).await?;
        self.revoke_folder_grant_for_agent(host_id, &agent_id, &checked_id)
            .await
    }

    /// Explicitly revoke one Aside folder grant for an explicit `agent_id`.
    pub async fn revoke_folder_grant_for_agent(
        &self,
        host_id: &str,
        agent_id: &str,
        grant_id: &str,
    ) -> Result<(), AsideError> {
        let checked_agent = validate_agent_id(agent_id)?;
        let checked_id = validate_folder_grant_id(grant_id)?;
        let reply = self
            .trpc_call(
                host_id,
                "settings.revokeFolderGrant",
                json!({ "agentId": checked_agent, "grantId": checked_id }),
            )
            .await?;
        check_revoke_reply(&reply, self.token.as_str(), "folder grant")
    }

    /// Read-only list of Aside app grants via allowlisted `settings.listAppGrants`,
    /// passing `{ agentId }` resolved from the active agent UUID.
    pub async fn list_app_grants(
        &self,
        host_id: &str,
    ) -> Result<(Vec<AppGrant>, usize), AsideError> {
        let agent_id = self.resolve_active_agent_id(host_id).await?;
        self.list_app_grants_for_agent(host_id, &agent_id).await
    }

    /// Read-only list of Aside app grants for an explicit `agent_id`.
    pub async fn list_app_grants_for_agent(
        &self,
        host_id: &str,
        agent_id: &str,
    ) -> Result<(Vec<AppGrant>, usize), AsideError> {
        let checked_agent = validate_agent_id(agent_id)?;
        let raw = self
            .trpc_call(
                host_id,
                "settings.listAppGrants",
                json!({ "agentId": checked_agent }),
            )
            .await?;
        parse_app_grants(&raw)
    }

    /// Explicitly revoke one Aside app grant via allowlisted `settings.revokeAppGrant`,
    /// passing `{ agentId, grantId }` and accepting `{ removed: true }` or legacy `{ revoked: true }`.
    pub async fn revoke_app_grant(&self, host_id: &str, grant_id: &str) -> Result<(), AsideError> {
        let checked_id = validate_grant_id(grant_id)?;
        let agent_id = self.resolve_active_agent_id(host_id).await?;
        self.revoke_app_grant_for_agent(host_id, &agent_id, &checked_id)
            .await
    }

    /// Explicitly revoke one Aside app grant for an explicit `agent_id`.
    pub async fn revoke_app_grant_for_agent(
        &self,
        host_id: &str,
        agent_id: &str,
        grant_id: &str,
    ) -> Result<(), AsideError> {
        let checked_agent = validate_agent_id(agent_id)?;
        let checked_id = validate_grant_id(grant_id)?;
        let reply = self
            .trpc_call(
                host_id,
                "settings.revokeAppGrant",
                json!({ "agentId": checked_agent, "grantId": checked_id }),
            )
            .await?;
        check_revoke_reply(&reply, self.token.as_str(), "app grant")
    }
}

fn clean_opt_str(val: Option<&Value>, max_len: usize) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= max_len && !s.chars().any(char::is_control))
        .map(str::to_owned)
}

fn no_active_agent_error() -> AsideError {
    AsideError::remote_unavailable(
        "NO_ACTIVE_AGENT",
        "Aside Remote Control did not report an active agent id.",
    )
}

fn extract_entry_agent_id(entry: &Value) -> Result<String, AsideError> {
    entry
        .as_object()
        .and_then(|obj| {
            obj.get("id")
                .or_else(|| obj.get("agentId"))
                .and_then(Value::as_str)
        })
        .ok_or_else(no_active_agent_error)
        .and_then(|raw| validate_agent_id(raw).map_err(|_| no_active_agent_error()))
}

fn parse_active_agent_id(raw: &Value) -> Result<String, AsideError> {
    if let Some(s) = raw.as_str() {
        return validate_agent_id(s).map_err(|_| no_active_agent_error());
    }
    let items = raw
        .as_array()
        .or_else(|| raw.get("agents").and_then(Value::as_array))
        .or_else(|| raw.get("items").and_then(Value::as_array));
    let flag_matches = |entry: &Value, keys: &[&str], expected: bool| {
        entry.as_object().is_some_and(|obj| {
            keys.iter()
                .any(|key| obj.get(*key).and_then(Value::as_bool) == Some(expected))
        })
    };
    let is_inactive =
        |entry: &Value| flag_matches(entry, &["active", "isActive", "selected"], false);

    // 1. Explicit active top-level keys take highest precedence.
    if let Some(obj) = raw.as_object() {
        for key in ["activeAgentId", "currentAgentId"] {
            if let Some(val) = obj.get(key).filter(|v| !v.is_null()) {
                return val
                    .as_str()
                    .ok_or_else(no_active_agent_error)
                    .and_then(|s| validate_agent_id(s).map_err(|_| no_active_agent_error()));
            }
        }
    }

    // 2. Entry explicitly flagged active overrides any default marker.
    if let Some(items) = items {
        let active_entries: Vec<&Value> = items
            .iter()
            .filter(|e| flag_matches(e, &["active", "isActive", "selected"], true))
            .collect();
        if !active_entries.is_empty() {
            if active_entries.len() > 1 {
                return Err(no_active_agent_error());
            }
            return extract_entry_agent_id(active_entries[0]);
        }
    }

    // 3. Top-level default/generic agent id (rejected if the listed entry is explicitly inactive).
    if let Some(obj) = raw.as_object() {
        for key in ["defaultAgentId", "agentId"] {
            if let Some(val) = obj.get(key).filter(|v| !v.is_null()) {
                let id = val
                    .as_str()
                    .ok_or_else(no_active_agent_error)
                    .and_then(|s| validate_agent_id(s).map_err(|_| no_active_agent_error()))?;
                let marked_inactive = items.is_some_and(|list| {
                    list.iter().any(|entry| {
                        extract_entry_agent_id(entry).ok().as_deref() == Some(id.as_str())
                            && is_inactive(entry)
                    })
                });
                if marked_inactive {
                    return Err(no_active_agent_error());
                }
                return Ok(id);
            }
        }
    }

    let Some(items) = items else {
        return Err(no_active_agent_error());
    };

    // 4. Entry flagged default, rejected if ambiguous or explicitly marked inactive.
    let default_entries: Vec<&Value> = items
        .iter()
        .filter(|e| flag_matches(e, &["isDefault", "default"], true))
        .collect();
    if !default_entries.is_empty() {
        if default_entries.len() > 1 || is_inactive(default_entries[0]) {
            return Err(no_active_agent_error());
        }
        return extract_entry_agent_id(default_entries[0]);
    }

    // 5. Sole unflagged entry, rejected if multiple agents exist or it is marked inactive.
    if items.len() == 1 && !is_inactive(&items[0]) {
        return extract_entry_agent_id(&items[0]);
    }
    Err(no_active_agent_error())
}

fn check_revoke_reply(reply: &Value, token: &str, kind: &str) -> Result<(), AsideError> {
    let Some(obj) = reply.as_object() else {
        return Err(AsideError::remote_unavailable(
            "INVALID_REVOKE_RESPONSE",
            format!("Aside Remote Control returned an unreadable {kind} revocation response."),
        ));
    };
    if let Some(err_val) = obj.get("error").filter(|v| !v.is_null()) {
        let fallback = format!("Aside Remote Control refused {kind} revocation.");
        let msg = err_val
            .as_str()
            .or_else(|| err_val.get("message").and_then(Value::as_str))
            .unwrap_or(&fallback);
        return Err(AsideError::classify(&redact_exact_needles(
            msg,
            &[token],
            replacement(),
        )));
    }
    let mut saw_true = false;
    for flag in ["removed", "revoked"] {
        match obj.get(flag).and_then(Value::as_bool) {
            Some(false) => {
                return Err(AsideError::remote_unavailable(
                    "REVOKE_REFUSED",
                    format!("Aside Remote Control did not revoke the {kind}."),
                ));
            }
            Some(true) => saw_true = true,
            None => {}
        }
    }
    if saw_true {
        return Ok(());
    }
    Err(AsideError::remote_unavailable(
        "INVALID_REVOKE_RESPONSE",
        format!("Aside Remote Control returned an unreadable {kind} revocation response."),
    ))
}

fn parse_folder_grants(raw: &Value) -> Result<(Vec<FolderGrant>, usize), AsideError> {
    let items = raw
        .as_array()
        .or_else(|| raw.get("grants").and_then(Value::as_array))
        .or_else(|| raw.get("folders").and_then(Value::as_array))
        .or_else(|| raw.get("items").and_then(Value::as_array));
    let Some(items) = items else {
        return Err(AsideError::remote_unavailable(
            "INVALID_FOLDER_GRANTS",
            "Aside Remote Control returned an unexpected folder grants payload.",
        ));
    };
    let mut out = Vec::new();
    let mut omitted = items.len().saturating_sub(MAX_FOLDER_GRANTS);
    for entry in items.iter().take(MAX_FOLDER_GRANTS) {
        if let Some(path_str) = entry.as_str() {
            if let Ok(path) = validate_folder_grant_path(path_str) {
                out.push(FolderGrant {
                    path,
                    grant_id: None,
                    label: None,
                    scope: None,
                    granted_at: None,
                });
            } else {
                omitted += 1;
            }
            continue;
        }
        let Some(obj) = entry.as_object() else {
            omitted += 1;
            continue;
        };
        let raw_path = obj
            .get("path")
            .or_else(|| obj.get("folderPath"))
            .or_else(|| obj.get("directory"))
            .and_then(Value::as_str);
        let Some(Ok(path)) = raw_path.map(validate_folder_grant_path) else {
            omitted += 1;
            continue;
        };
        let grant_id = obj
            .get("id")
            .or_else(|| obj.get("grantId"))
            .and_then(Value::as_str)
            .and_then(|s| validate_folder_grant_id(s).ok());
        let label = clean_opt_str(obj.get("label").or_else(|| obj.get("name")), 128);
        let scope = clean_opt_str(
            obj.get("scope")
                .or_else(|| obj.get("access"))
                .or_else(|| obj.get("mode")),
            64,
        );
        let granted_at = clean_opt_str(obj.get("grantedAt").or_else(|| obj.get("createdAt")), 64);
        out.push(FolderGrant {
            path,
            grant_id,
            label,
            scope,
            granted_at,
        });
    }
    Ok((out, omitted))
}

fn parse_app_grants(raw: &Value) -> Result<(Vec<AppGrant>, usize), AsideError> {
    let items = raw
        .as_array()
        .or_else(|| raw.get("grants").and_then(Value::as_array))
        .or_else(|| raw.get("appGrants").and_then(Value::as_array))
        .or_else(|| raw.get("apps").and_then(Value::as_array))
        .or_else(|| raw.get("items").and_then(Value::as_array));
    let Some(items) = items else {
        return Err(AsideError::remote_unavailable(
            "INVALID_APP_GRANTS",
            "Aside Remote Control returned an unexpected app grants payload.",
        ));
    };
    let mut out = Vec::new();
    let mut omitted = items.len().saturating_sub(MAX_APP_GRANTS);
    for entry in items.iter().take(MAX_APP_GRANTS) {
        let Some(obj) = entry.as_object() else {
            omitted += 1;
            continue;
        };
        let raw_id = obj
            .get("id")
            .or_else(|| obj.get("grantId"))
            .and_then(Value::as_str);
        let Some(Ok(grant_id)) = raw_id.map(validate_grant_id) else {
            omitted += 1;
            continue;
        };
        let app_id = clean_opt_str(obj.get("appId").or_else(|| obj.get("applicationId")), 128);
        let app_name = clean_opt_str(
            obj.get("appName")
                .or_else(|| obj.get("name"))
                .or_else(|| obj.get("label")),
            128,
        );
        let bundle_id = clean_opt_str(obj.get("bundleId").or_else(|| obj.get("packageName")), 128);
        let scope = clean_opt_str(
            obj.get("scope")
                .or_else(|| obj.get("access"))
                .or_else(|| obj.get("permission"))
                .or_else(|| obj.get("mode")),
            64,
        );
        let granted_at = clean_opt_str(obj.get("grantedAt").or_else(|| obj.get("createdAt")), 64);
        out.push(AppGrant {
            grant_id,
            app_id,
            app_name,
            bundle_id,
            scope,
            granted_at,
        });
    }
    Ok((out, omitted))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::extract::{Path as AxumPath, State};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;

    use super::*;
    use crate::config::AsideAcpConfig;
    use crate::ext::{
        RevokeAppGrantRequest, RevokeFolderGrantRequest, revoke_app_grant, revoke_folder_grant,
    };

    async fn serve_mock(app: Router) -> (AsideAcpConfig, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let cfg = AsideAcpConfig {
            api_token: Some("test-rc-token".to_owned()),
            api_url: format!("http://{addr}"),
            ..AsideAcpConfig::for_test()
        };
        (cfg, server)
    }

    #[test]
    fn check_revoke_reply_accepts_removed_and_legacy_revoked_and_rejects_false_or_unknown() {
        assert!(check_revoke_reply(&json!({"removed": true}), "tok", "folder grant").is_ok());
        assert!(check_revoke_reply(&json!({"revoked": true}), "tok", "folder grant").is_ok());
        assert!(check_revoke_reply(&json!({"removed": false}), "tok", "folder grant").is_err());
        assert!(check_revoke_reply(&json!({"revoked": false}), "tok", "folder grant").is_err());
        assert!(
            check_revoke_reply(
                &json!({"removed": true, "revoked": false}),
                "tok",
                "folder grant"
            )
            .is_err()
        );
        assert!(check_revoke_reply(&json!({"ok": true}), "tok", "folder grant").is_err());
        assert!(check_revoke_reply(&json!({"success": true}), "tok", "folder grant").is_err());
        assert!(check_revoke_reply(&json!(true), "tok", "folder grant").is_err());
        assert!(check_revoke_reply(&json!({}), "tok", "folder grant").is_err());
        assert!(check_revoke_reply(&json!(null), "tok", "app grant").is_err());
    }

    #[test]
    fn check_revoke_reply_scrubs_opaque_token_and_diagnostic_secrets() {
        let tok = "opaque_revoke_tok_4455";
        let err = format!("401 Unauthorized for {tok} with Bearer abcdefgh12345678");
        let msg = check_revoke_reply(&json!({"error": err}), tok, "folder grant")
            .unwrap_err()
            .to_string();
        assert!(!msg.contains(tok) && !msg.contains("abcdefgh12345678"));
        assert_eq!(
            msg,
            "401 Unauthorized for [REDACTED] with Bearer [REDACTED]"
        );
    }

    #[test]
    fn validates_agent_and_grant_ids_and_parses_active_agent_shapes() {
        let uuid_a = "550e8400-e29b-41d4-a716-446655440000";
        let uuid_b = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";
        assert_eq!(validate_agent_id(uuid_a).expect("uuid"), uuid_a);
        for bad in ["", "   ", "../evil", "agent/x", "agent with space", "a?b"] {
            assert!(validate_agent_id(bad).is_err(), "{bad:?}");
        }
        assert_eq!(validate_grant_id("grant-1").expect("grant"), "grant-1");
        for bad in ["", "   ", "../evil", "g/1", "g?x=1", "g#frag", "g\n1"] {
            assert!(validate_grant_id(bad).is_err(), "{bad:?}");
        }
        assert_eq!(parse_active_agent_id(&json!(uuid_a)).expect("str"), uuid_a);
        assert_eq!(
            parse_active_agent_id(&json!({ "activeAgentId": uuid_a })).expect("explicit"),
            uuid_a
        );
        assert_eq!(
            parse_active_agent_id(&json!([
                { "id": uuid_a, "isActive": false },
                { "id": uuid_b, "isActive": true }
            ]))
            .expect("active flag"),
            uuid_b
        );
        assert_eq!(
            parse_active_agent_id(&json!({
                "agents": [{ "id": uuid_a }, { "id": uuid_b, "isDefault": true }]
            }))
            .expect("default flag"),
            uuid_b
        );
        assert_eq!(
            parse_active_agent_id(&json!({
                "defaultAgentId": uuid_a,
                "agents": [{ "id": uuid_a }, { "id": uuid_b, "isActive": true }]
            }))
            .expect("active entry beats top-level defaultAgentId"),
            uuid_b
        );
        assert_eq!(
            parse_active_agent_id(&json!([{ "id": uuid_a }])).expect("sole unflagged"),
            uuid_a
        );
        assert!(parse_active_agent_id(&json!([])).is_err());
        assert!(parse_active_agent_id(&json!([{ "id": uuid_a, "isActive": false }])).is_err());
        assert!(
            parse_active_agent_id(&json!([{ "id": uuid_a, "isActive": false, "isDefault": true }]))
                .is_err()
        );
        assert!(
            parse_active_agent_id(&json!({
                "defaultAgentId": uuid_a,
                "agents": [{ "id": uuid_a, "isActive": false }]
            }))
            .is_err()
        );
        assert!(parse_active_agent_id(&json!([{ "id": uuid_a }, { "id": uuid_b }])).is_err());
        assert!(
            parse_active_agent_id(&json!([
                { "id": uuid_a, "isActive": false },
                { "id": uuid_b, "isActive": false }
            ]))
            .is_err()
        );
        assert!(
            parse_active_agent_id(&json!({
                "activeAgentId": "../bad",
                "agents": [{ "id": uuid_a, "isActive": true }]
            }))
            .is_err()
        );
        assert!(
            parse_active_agent_id(&json!([
                { "id": "../bad", "isActive": true },
                { "id": uuid_b }
            ]))
            .is_err()
        );
        assert!(
            parse_active_agent_id(&json!([
                { "id": uuid_a, "isActive": true },
                { "id": uuid_b, "isActive": true }
            ]))
            .is_err()
        );
        assert!(parse_active_agent_id(&json!({ "activeAgentId": "../bad" })).is_err());
    }

    #[tokio::test]
    async fn app_and_folder_grants_use_cached_agent_id_accept_removed_and_revoked_and_fail_closed()
    {
        const AGENT_UUID: &str = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";
        type Calls = Arc<Mutex<Vec<(String, Value)>>>;
        let calls = Calls::default();
        let app = Router::new()
            .route(
                "/remote/hosts",
                get(|| async {
                    Json(json!({
                        "hosts": [{
                            "id": "host-1",
                            "deviceName": "Mini",
                            "online": true,
                            "remoteControlEnabled": true,
                            "activeAgentId": AGENT_UUID
                        }]
                    }))
                }),
            )
            .route(
                "/remote/hosts/{host_id}/trpc/{procedure}",
                post(
                    |State(calls): State<Calls>,
                     AxumPath((_host, proc_name)): AxumPath<(String, String)>,
                     Json(payload): Json<Value>| async move {
                        calls
                            .lock()
                            .await
                            .push((proc_name.clone(), payload.clone()));
                        let id = payload.get("grantId").and_then(Value::as_str);
                        match proc_name.as_str() {
                            "settings.listAppGrants" => Json(json!({
                                "result": {
                                    "grants": [
                                        {
                                            "id": "app-grant-1",
                                            "appId": "com.apple.Terminal",
                                            "appName": "Terminal",
                                            "bundleId": "com.apple.Terminal",
                                            "scope": "control",
                                            "grantedAt": "2027-01-01T00:00:00Z"
                                        },
                                        { "appName": "MissingId" }
                                    ]
                                }
                            })),
                            "settings.listFolderGrants" => Json(json!({
                                "result": {
                                    "grants": [{ "id": "fg-by-path", "path": "/Users/dev/docs" }]
                                }
                            })),
                            "settings.revokeFolderGrant" => match id {
                                Some("fg-by-path") => {
                                    Json(json!({ "result": { "removed": true } }))
                                }
                                Some("legacy-ok") => Json(json!({ "result": { "revoked": true } })),
                                Some("removed-false") => {
                                    Json(json!({ "result": { "removed": false } }))
                                }
                                Some("empty-reply") => Json(json!({ "result": {} })),
                                _ => Json(json!({ "result": { "revoked": false } })),
                            },
                            "settings.revokeAppGrant" => match id {
                                Some("app-grant-1") => {
                                    Json(json!({ "result": { "removed": true } }))
                                }
                                Some("app-legacy-ok") => {
                                    Json(json!({ "result": { "revoked": true } }))
                                }
                                _ => Json(json!({ "result": { "removed": false } })),
                            },
                            _ => Json(json!({})),
                        }
                    },
                ),
            )
            .with_state(Arc::clone(&calls));

        let (cfg, server) = serve_mock(app).await;
        let client = RemoteControlClient::from_config(&cfg).expect("client");
        assert_eq!(client.list_hosts().await.expect("hosts").len(), 1);

        let (app_grants, omitted) = client.list_app_grants("host-1").await.expect("app grants");
        assert_eq!((app_grants.len(), omitted), (1, 1));
        assert_eq!(app_grants[0].grant_id, "app-grant-1");
        assert_eq!(app_grants[0].app_name.as_deref(), Some("Terminal"));
        assert_eq!(
            app_grants[0].bundle_id.as_deref(),
            Some("com.apple.Terminal")
        );

        client
            .revoke_folder_grant("host-1", "legacy-ok")
            .await
            .expect("legacy folder revoke");
        client
            .revoke_app_grant("host-1", "app-legacy-ok")
            .await
            .expect("legacy app revoke");

        let by_path = revoke_folder_grant(
            &cfg,
            &RevokeFolderGrantRequest {
                path: "/Users/dev/docs".to_owned(),
                grant_id: None,
                agent_id: None,
                host_id: None,
            },
        )
        .await
        .expect("revoke by path");
        assert!(by_path.removed && by_path.grant_id.as_deref() == Some("fg-by-path"));

        let app_revoked = revoke_app_grant(
            &cfg,
            &RevokeAppGrantRequest {
                grant_id: "app-grant-1".to_owned(),
                agent_id: None,
                host_id: None,
            },
        )
        .await
        .expect("ext app revoke");
        assert!(app_revoked.removed && app_revoked.revoked);

        for bad in ["removed-false", "revoked-false", "empty-reply"] {
            assert!(client.revoke_folder_grant("host-1", bad).await.is_err());
        }
        assert!(client.revoke_app_grant("host-1", "bad-id").await.is_err());
        assert!(
            revoke_app_grant(
                &cfg,
                &RevokeAppGrantRequest {
                    grant_id: "../escape".to_owned(),
                    agent_id: None,
                    host_id: None,
                },
            )
            .await
            .is_err()
        );

        let recorded = calls.lock().await;
        assert!(recorded.iter().all(|(p, _)| p != "agents.list"));
        assert!(recorded.contains(&(
            "settings.listAppGrants".to_owned(),
            json!({ "agentId": AGENT_UUID })
        )));
        assert!(recorded.contains(&(
            "settings.revokeAppGrant".to_owned(),
            json!({ "agentId": AGENT_UUID, "grantId": "app-grant-1" })
        )));
        assert!(recorded.contains(&(
            "settings.revokeFolderGrant".to_owned(),
            json!({ "agentId": AGENT_UUID, "grantId": "fg-by-path" })
        )));
        server.abort();
    }
}
