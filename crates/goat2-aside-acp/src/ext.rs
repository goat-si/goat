//! Unified non-secret diagnostics, read-only CLI discovery, and Remote Control folder/app grant
//! management (`settings.listFolderGrants` / `settings.revokeFolderGrant` /
//! `settings.listAppGrants` / `settings.revokeAppGrant`) for Aside.
//!
//! Called directly by `goat2-host-ws::aside_http`.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::cli::{self, DiscoveredAccount, DiscoveredHost, DiscoveredProfile};
use crate::config::{AsideAcpConfig, DEFAULT_ASIDE_API_URL};
use crate::errors::{AsideError, sanitize_error_text};
use crate::remote::{
    AppGrant, FolderGrant, RemoteControlClient, validate_agent_id, validate_folder_grant_id,
    validate_folder_grant_path, validate_grant_id, validate_path_segment,
};

/// Single bounded deadline for the combined Remote Control host-list + grants probe,
/// strictly under the 20s Pen 2 peer proxy timeout so local/CLI results are never lost.
const REMOTE_DIAGNOSTICS_BUDGET: Duration = Duration::from_secs(15);
/// Per-procedure cap inside diagnostics so a slow/hanging app-grants call never discards
/// already-resolved host info or folder grants.
const REMOTE_GRANTS_CALL_TIMEOUT: Duration = Duration::from_secs(8);
const REMOTE_REVOKE_TIMEOUT: Duration = Duration::from_secs(12);

/// Non-secret effective Aside configuration diagnostics. Never includes `apiToken`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsideConfigDiagnostics {
    pub api_url: String,
    pub custom_api_url: bool,
    pub has_api_token: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub account_selector_active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub on_this_machine: bool,
    pub preferred_transport: String,
}

impl AsideConfigDiagnostics {
    pub fn from_config(cfg: &AsideAcpConfig) -> Self {
        let has_api_token = cfg.active_token().is_some();
        Self {
            api_url: cfg.api_url.clone(),
            custom_api_url: cfg.api_url != DEFAULT_ASIDE_API_URL,
            has_api_token,
            account: cfg.account.clone(),
            account_selector_active: cfg.account_selector().is_some(),
            profile: cfg.profile.clone(),
            host: cfg.host.clone(),
            on_this_machine: cfg.on_this_machine(),
            preferred_transport: if has_api_token {
                "remote_control".to_owned()
            } else {
                "cli_fallback".to_owned()
            },
        }
    }
}

/// Non-secret fixed-message error reported by one bounded discovery probe.
/// Never echoes raw CLI stderr (which could contain emails, paths, or opaque tokens).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsideDiscoveryError {
    pub scope: String,
    pub kind: String,
    pub message: String,
}

/// Combined read-only diagnostics, discovery, and folder/app grants snapshot for Aside Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsideDiagnosticsReport {
    pub config: AsideConfigDiagnostics,
    pub accounts: Vec<DiscoveredAccount>,
    pub hosts: Vec<DiscoveredHost>,
    pub profiles: Vec<DiscoveredProfile>,
    pub folder_grants: Vec<FolderGrant>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub folder_grants_omitted: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub app_grants: Vec<AppGrant>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub app_grants_omitted: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_grants_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_agent_id: Option<String>,
    pub grants_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grants_error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovery_errors: Vec<AsideDiscoveryError>,
}

fn is_zero(v: &usize) -> bool {
    *v == 0
}

/// Request payload for `settings.revokeFolderGrant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokeFolderGrantRequest {
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
}

/// Response payload for `settings.revokeFolderGrant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokeFolderGrantResponse {
    pub host_id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_id: Option<String>,
    pub removed: bool,
    pub revoked: bool,
}

/// Request payload for `settings.revokeAppGrant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokeAppGrantRequest {
    pub grant_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
}

/// Response payload for `settings.revokeAppGrant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokeAppGrantResponse {
    pub host_id: String,
    pub grant_id: String,
    pub removed: bool,
    pub revoked: bool,
}

fn sanitize_for_cfg(cfg: &AsideAcpConfig, raw: &str) -> String {
    sanitize_error_text(&cfg.without_token(raw))
}

fn fixed_discovery_message(kind: &str) -> &'static str {
    match kind {
        "browser_closed" => "Aside browser is not running.",
        "signed_out" => "Aside CLI is signed out.",
        "cli_outdated" => {
            "The Aside CLI is too old. Update it in Aside under Settings > Developers."
        }
        "auth_required" => "Aside authentication is required.",
        "invalid_selection" => "Aside account or host selector is invalid.",
        "aside_offline" => "Aside host is offline.",
        "rate_limited" => "Aside rate limit reached.",
        _ => "Aside CLI discovery is unavailable.",
    }
}

fn discovery_error(scope: &str, err: &AsideError) -> AsideDiscoveryError {
    let kind = err.diagnostic().kind;
    AsideDiscoveryError {
        scope: scope.to_owned(),
        kind: kind.to_owned(),
        message: if err.to_string().contains("requires the Pro plan") {
            "Aside Remote Control requires the Pro plan."
        } else {
            fixed_discovery_message(kind)
        }
        .to_owned(),
    }
}

/// Explicitly revoke a folder grant via allowlisted `settings.revokeFolderGrant` with strict
/// path, grant ID, agent ID, and host ID validation before any network call is sent.
pub async fn revoke_folder_grant(
    cfg: &AsideAcpConfig,
    req: &RevokeFolderGrantRequest,
) -> Result<RevokeFolderGrantResponse, AsideError> {
    let checked_path = if req.path.is_empty() {
        None
    } else {
        Some(validate_folder_grant_path(&req.path)?)
    };
    let checked_grant_id = match req
        .grant_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(id) => Some(validate_folder_grant_id(id)?),
        None => None,
    };
    if checked_path.is_none() && checked_grant_id.is_none() {
        return Err(AsideError::invalid_selection(
            "Folder grant id or path is required.",
        ));
    }
    let checked_agent_override = match req
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(id) => Some(validate_agent_id(id)?),
        None => None,
    };
    let checked_host_override = match req
        .host_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(id) => Some(validate_path_segment("host_id", id)?.to_owned()),
        None => None,
    };
    let Some(remote) = RemoteControlClient::from_config(cfg) else {
        return Err(AsideError::remote_unavailable(
            "NO_API_TOKEN",
            "Remote Control API token is required to revoke Aside folder grants.",
        ));
    };
    tokio::time::timeout(REMOTE_REVOKE_TIMEOUT, async {
        let host_id = match checked_host_override {
            Some(explicit) => {
                if checked_agent_override.is_none() {
                    let _ = remote.list_hosts().await;
                }
                explicit
            }
            None => remote.discover_host_id().await?,
        };
        let agent_id = match checked_agent_override {
            Some(explicit) => explicit,
            None => remote.resolve_active_agent_id(&host_id).await?,
        };
        let resolved_grant_id = match checked_grant_id {
            Some(id) => id,
            None => {
                let target_path = checked_path.as_deref().unwrap_or_default();
                let (grants, _) = remote
                    .list_folder_grants_for_agent(&host_id, &agent_id)
                    .await?;
                let mut matching_ids: Vec<String> = grants
                    .into_iter()
                    .filter(|g| g.path == target_path)
                    .filter_map(|g| g.grant_id)
                    .collect();
                matching_ids.sort();
                matching_ids.dedup();
                match matching_ids.len() {
                    1 => matching_ids.remove(0),
                    0 => {
                        return Err(AsideError::invalid_selection(
                            "Folder grant id is required to revoke this folder grant.",
                        ));
                    }
                    _ => {
                        return Err(AsideError::invalid_selection(
                            "Multiple folder grants match this path; specify grantId.",
                        ));
                    }
                }
            }
        };
        remote
            .revoke_folder_grant_for_agent(&host_id, &agent_id, &resolved_grant_id)
            .await?;
        Ok(RevokeFolderGrantResponse {
            host_id,
            path: checked_path.unwrap_or_default(),
            grant_id: Some(resolved_grant_id),
            removed: true,
            revoked: true,
        })
    })
    .await
    .unwrap_or_else(|_| {
        Err(AsideError::remote_unavailable(
            "NETWORK",
            "Aside Remote Control did not answer in time.",
        ))
    })
}

/// Explicitly revoke an app grant via allowlisted `settings.revokeAppGrant` with strict
/// grant ID, agent ID, and host ID validation before any network call is sent.
pub async fn revoke_app_grant(
    cfg: &AsideAcpConfig,
    req: &RevokeAppGrantRequest,
) -> Result<RevokeAppGrantResponse, AsideError> {
    let checked_grant_id = validate_grant_id(&req.grant_id)?;
    let checked_agent_override = match req
        .agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(id) => Some(validate_agent_id(id)?),
        None => None,
    };
    let checked_host_override = match req
        .host_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(id) => Some(validate_path_segment("host_id", id)?.to_owned()),
        None => None,
    };
    let Some(remote) = RemoteControlClient::from_config(cfg) else {
        return Err(AsideError::remote_unavailable(
            "NO_API_TOKEN",
            "Remote Control API token is required to revoke Aside app grants.",
        ));
    };
    tokio::time::timeout(REMOTE_REVOKE_TIMEOUT, async {
        let host_id = match checked_host_override {
            Some(explicit) => {
                if checked_agent_override.is_none() {
                    let _ = remote.list_hosts().await;
                }
                explicit
            }
            None => remote.discover_host_id().await?,
        };
        let agent_id = match checked_agent_override {
            Some(explicit) => explicit,
            None => remote.resolve_active_agent_id(&host_id).await?,
        };
        remote
            .revoke_app_grant_for_agent(&host_id, &agent_id, &checked_grant_id)
            .await?;
        Ok(RevokeAppGrantResponse {
            host_id,
            grant_id: checked_grant_id,
            removed: true,
            revoked: true,
        })
    })
    .await
    .unwrap_or_else(|_| {
        Err(AsideError::remote_unavailable(
            "NETWORK",
            "Aside Remote Control did not answer in time.",
        ))
    })
}

struct RemoteGrantsSnapshot {
    host_id: Option<String>,
    agent_id: Option<String>,
    folder_grants: Vec<FolderGrant>,
    folder_grants_omitted: usize,
    grants_error: Option<String>,
    app_grants: Vec<AppGrant>,
    app_grants_omitted: usize,
    app_grants_error: Option<String>,
    remote_hosts: Vec<crate::remote::RemoteHostInfo>,
}

impl RemoteGrantsSnapshot {
    fn empty() -> Self {
        Self {
            host_id: None,
            agent_id: None,
            folder_grants: Vec::new(),
            folder_grants_omitted: 0,
            grants_error: None,
            app_grants: Vec::new(),
            app_grants_omitted: 0,
            app_grants_error: None,
            remote_hosts: Vec::new(),
        }
    }

    fn failed(
        host_id: Option<String>,
        err: String,
        remote_hosts: Vec<crate::remote::RemoteHostInfo>,
    ) -> Self {
        Self {
            host_id,
            agent_id: None,
            folder_grants: Vec::new(),
            folder_grants_omitted: 0,
            grants_error: Some(err.clone()),
            app_grants: Vec::new(),
            app_grants_omitted: 0,
            app_grants_error: Some(err),
            remote_hosts,
        }
    }
}

async fn collect_remote_grants(
    cfg: &AsideAcpConfig,
    client: &RemoteControlClient,
    total_budget: Duration,
    per_call_cap: Duration,
) -> RemoteGrantsSnapshot {
    let deadline = tokio::time::Instant::now() + total_budget;
    let work = async {
        let remote_hosts = match client.list_hosts().await {
            Ok(hosts) => hosts,
            Err(err) => {
                return RemoteGrantsSnapshot::failed(
                    None,
                    sanitize_for_cfg(cfg, &err.to_string()),
                    Vec::new(),
                );
            }
        };
        let host_id = match client.resolve_host_id_from(&remote_hosts) {
            Ok(host_id) => host_id,
            Err(err) => {
                return RemoteGrantsSnapshot::failed(
                    None,
                    sanitize_for_cfg(cfg, &err.to_string()),
                    remote_hosts,
                );
            }
        };
        let agent_id = match client.resolve_active_agent_id(&host_id).await {
            Ok(agent_id) => agent_id,
            Err(err) => {
                return RemoteGrantsSnapshot::failed(
                    Some(host_id),
                    sanitize_for_cfg(cfg, &err.to_string()),
                    remote_hosts,
                );
            }
        };
        // Bound each grants call below the remaining outer budget so one hanging RPC
        // never triggers the outer timeout and discards already-resolved host or sibling grants.
        let remaining = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .saturating_sub(Duration::from_millis(250));
        let call_timeout = per_call_cap.min(remaining);
        let (folder_res, app_res) = tokio::join!(
            tokio::time::timeout(
                call_timeout,
                client.list_folder_grants_for_agent(&host_id, &agent_id),
            ),
            tokio::time::timeout(
                call_timeout,
                client.list_app_grants_for_agent(&host_id, &agent_id),
            ),
        );
        let (folder_grants, folder_grants_omitted, grants_error) = match folder_res {
            Ok(Ok((grants, omitted))) => (grants, omitted, None),
            Ok(Err(err)) => (Vec::new(), 0, Some(sanitize_for_cfg(cfg, &err.to_string()))),
            Err(_) => (
                Vec::new(),
                0,
                Some("Aside Remote Control did not answer in time.".to_owned()),
            ),
        };
        let (app_grants, app_grants_omitted, app_grants_error) = match app_res {
            Ok(Ok((grants, omitted))) => (grants, omitted, None),
            Ok(Err(err)) => (Vec::new(), 0, Some(sanitize_for_cfg(cfg, &err.to_string()))),
            Err(_) => (
                Vec::new(),
                0,
                Some("Aside Remote Control did not answer in time.".to_owned()),
            ),
        };
        RemoteGrantsSnapshot {
            host_id: Some(host_id),
            agent_id: Some(agent_id),
            folder_grants,
            folder_grants_omitted,
            grants_error,
            app_grants,
            app_grants_omitted,
            app_grants_error,
            remote_hosts,
        }
    };
    tokio::time::timeout_at(deadline, work)
        .await
        .unwrap_or_else(|_| {
            RemoteGrantsSnapshot::failed(
                None,
                "Aside Remote Control did not answer in time.".to_owned(),
                Vec::new(),
            )
        })
}

/// Collect non-secret config diagnostics, read-only CLI discovery (accounts, hosts, profiles),
/// and Remote Control folder/app grants concurrently with bounded timeouts and graceful degradation.
pub async fn collect_diagnostics(cfg: &AsideAcpConfig) -> AsideDiagnosticsReport {
    let config = AsideConfigDiagnostics::from_config(cfg);
    let remote = RemoteControlClient::from_config(cfg);

    let remote_future = async {
        let Some(ref client) = remote else {
            return RemoteGrantsSnapshot::empty();
        };
        collect_remote_grants(
            cfg,
            client,
            REMOTE_DIAGNOSTICS_BUDGET,
            REMOTE_GRANTS_CALL_TIMEOUT,
        )
        .await
    };

    let (accounts_res, hosts_res, profiles_res, remote_res) = tokio::join!(
        cli::list_accounts(cfg),
        cli::list_hosts(cfg),
        cli::list_profiles(cfg),
        remote_future,
    );

    let mut discovery_errors = Vec::new();
    let accounts = match accounts_res {
        Ok(list) => list,
        Err(err) => {
            discovery_errors.push(discovery_error("accounts", &err));
            Vec::new()
        }
    };
    let mut hosts = match hosts_res {
        Ok(list) => list,
        Err(err) => {
            discovery_errors.push(discovery_error("hosts", &err));
            Vec::new()
        }
    };
    let profiles = match profiles_res {
        Ok(list) => list,
        Err(err) => {
            discovery_errors.push(discovery_error("profiles", &err));
            Vec::new()
        }
    };

    for rh in remote_res.remote_hosts {
        if !hosts.iter().any(|existing| existing.id == rh.id) {
            let label = rh
                .device_name
                .as_deref()
                .and_then(|name| crate::cli_discovery::sanitize_non_secret_label(name, 128))
                .unwrap_or_else(|| rh.id.clone());
            hosts.push(DiscoveredHost {
                label,
                id: rh.id,
                online: rh.online,
                remote_control_enabled: rh.remote_control_enabled,
                is_default: false,
                is_local: false,
            });
        }
    }

    let grants_available =
        remote.is_some() && remote_res.host_id.is_some() && remote_res.grants_error.is_none();

    AsideDiagnosticsReport {
        config,
        accounts,
        hosts,
        profiles,
        folder_grants: remote_res.folder_grants,
        folder_grants_omitted: remote_res.folder_grants_omitted,
        app_grants: remote_res.app_grants,
        app_grants_omitted: remote_res.app_grants_omitted,
        app_grants_error: remote_res.app_grants_error,
        remote_host_id: remote_res.host_id,
        remote_agent_id: remote_res.agent_id,
        grants_available,
        grants_error: remote_res.grants_error,
        discovery_errors,
    }
}

#[cfg(test)]
mod tests {
    use axum::extract::Path as AxumPath;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::json;
    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn hanging_app_grants_call_does_not_discard_working_folder_grants() {
        const AGENT_UUID: &str = "550e8400-e29b-41d4-a716-446655440000";
        let app = Router::new()
            .route(
                "/remote/hosts",
                get(|| async {
                    Json(json!({
                        "hosts": [{
                            "id": "host-1",
                            "deviceName": "Studio",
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
                    |AxumPath((_host, proc_name)): AxumPath<(String, String)>| async move {
                        match proc_name.as_str() {
                            "settings.listFolderGrants" => Json(json!({
                                "result": [{ "id": "g1", "path": "/Users/dev/work" }]
                            })),
                            "settings.listAppGrants" => std::future::pending().await,
                            _ => Json(json!({})),
                        }
                    },
                ),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let cfg = AsideAcpConfig {
            aside_bin: "nonexistent-aside".into(),
            api_token: Some("test-tok".to_owned()),
            api_url: format!("http://{addr}"),
            ..AsideAcpConfig::for_test()
        };
        let client = RemoteControlClient::from_config(&cfg).expect("client");

        let snap = collect_remote_grants(
            &cfg,
            &client,
            Duration::from_secs(5),
            Duration::from_millis(150),
        )
        .await;
        assert_eq!(snap.host_id.as_deref(), Some("host-1"));
        assert_eq!(snap.agent_id.as_deref(), Some(AGENT_UUID));
        assert!(snap.grants_error.is_none());
        assert_eq!(snap.folder_grants.len(), 1);
        assert_eq!(snap.folder_grants[0].path, "/Users/dev/work");
        assert!(snap.app_grants.is_empty());
        assert!(snap.app_grants_error.is_some());
        server.abort();
    }
}
