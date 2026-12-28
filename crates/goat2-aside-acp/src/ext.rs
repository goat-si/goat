//! Unified non-secret diagnostics, read-only CLI discovery, and Remote Control folder grant
//! management (`settings.listFolderGrants` / `settings.revokeFolderGrant`) for Aside.
//!
//! Shared directly by `goat2-host-ws` HTTP routes and ready for ACP JSON-RPC extension dispatch.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cli::{self, DiscoveredAccount, DiscoveredHost, DiscoveredProfile};
use crate::config::{AsideAcpConfig, DEFAULT_ASIDE_API_URL};
use crate::errors::{AsideError, sanitize_error_text};
use crate::remote::{
    FolderGrant, RemoteControlClient, validate_folder_grant_id, validate_folder_grant_path,
    validate_path_segment,
};

/// JSON-RPC extension method constants for Aside diagnostics and folder grants.
pub const METHOD_DIAGNOSTICS_GET: &str = "aside/diagnostics/get";
pub const METHOD_FOLDER_GRANTS_LIST: &str = "aside/folderGrants/list";
pub const METHOD_FOLDER_GRANTS_REVOKE: &str = "aside/folderGrants/revoke";

const REMOTE_OP_TIMEOUT: Duration = Duration::from_secs(12);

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

/// Non-secret redacted error reported by one bounded discovery probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsideDiscoveryError {
    pub scope: String,
    pub kind: String,
    pub message: String,
}

/// Combined read-only diagnostics, discovery, and folder grants snapshot for Aside Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsideDiagnosticsReport {
    pub config: AsideConfigDiagnostics,
    pub accounts: Vec<DiscoveredAccount>,
    pub hosts: Vec<DiscoveredHost>,
    pub profiles: Vec<DiscoveredProfile>,
    pub folder_grants: Vec<FolderGrant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_host_id: Option<String>,
    pub grants_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grants_error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovery_errors: Vec<AsideDiscoveryError>,
}

/// Response payload for `settings.listFolderGrants`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderGrantsResponse {
    pub host_id: String,
    pub grants: Vec<FolderGrant>,
}

/// Request payload for `settings.revokeFolderGrant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokeFolderGrantRequest {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
}

/// Response payload for `settings.revokeFolderGrant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokeFolderGrantResponse {
    pub host_id: String,
    pub path: String,
    pub revoked: bool,
}

fn sanitize_for_cfg(cfg: &AsideAcpConfig, raw: &str) -> String {
    sanitize_error_text(&cfg.without_token(raw))
}

fn discovery_error(cfg: &AsideAcpConfig, scope: &str, err: &AsideError) -> AsideDiscoveryError {
    let diag = err.diagnostic();
    AsideDiscoveryError {
        scope: scope.to_owned(),
        kind: diag.kind.to_owned(),
        message: sanitize_for_cfg(cfg, &diag.message),
    }
}

async fn resolve_remote_host(
    remote: &RemoteControlClient,
    host_id_override: Option<&str>,
) -> Result<String, AsideError> {
    if let Some(explicit) = host_id_override.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(validate_path_segment("host_id", explicit)?.to_owned());
    }
    tokio::time::timeout(REMOTE_OP_TIMEOUT, remote.discover_host_id())
        .await
        .unwrap_or_else(|_| {
            Err(AsideError::remote_unavailable(
                "NETWORK",
                "Aside Remote Control did not answer in time.",
            ))
        })
}

/// List folder grants via allowlisted `settings.listFolderGrants` over Remote Control.
pub async fn list_folder_grants(
    cfg: &AsideAcpConfig,
    host_id_override: Option<&str>,
) -> Result<FolderGrantsResponse, AsideError> {
    let Some(remote) = RemoteControlClient::from_config(cfg) else {
        return Err(AsideError::remote_unavailable(
            "NO_API_TOKEN",
            "Remote Control API token is required to list Aside folder grants.",
        ));
    };
    let host_id = resolve_remote_host(&remote, host_id_override).await?;
    let grants = tokio::time::timeout(REMOTE_OP_TIMEOUT, remote.list_folder_grants(&host_id))
        .await
        .unwrap_or_else(|_| {
            Err(AsideError::remote_unavailable(
                "NETWORK",
                "Aside Remote Control did not answer in time.",
            ))
        })?;
    Ok(FolderGrantsResponse { host_id, grants })
}

/// Explicitly revoke a folder grant via allowlisted `settings.revokeFolderGrant` with strict
/// path, grant ID, and host ID validation before any network call is sent.
pub async fn revoke_folder_grant(
    cfg: &AsideAcpConfig,
    req: &RevokeFolderGrantRequest,
) -> Result<RevokeFolderGrantResponse, AsideError> {
    let checked_path = validate_folder_grant_path(&req.path)?;
    let checked_grant_id = match req
        .grant_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(id) => Some(validate_folder_grant_id(id)?),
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
    let host_id = resolve_remote_host(&remote, checked_host_override.as_deref()).await?;
    tokio::time::timeout(
        REMOTE_OP_TIMEOUT,
        remote.revoke_folder_grant(&host_id, &checked_path, checked_grant_id.as_deref()),
    )
    .await
    .unwrap_or_else(|_| {
        Err(AsideError::remote_unavailable(
            "NETWORK",
            "Aside Remote Control did not answer in time.",
        ))
    })?;
    Ok(RevokeFolderGrantResponse {
        host_id,
        path: checked_path,
        revoked: true,
    })
}

/// Collect non-secret config diagnostics, read-only CLI discovery (accounts, hosts, profiles),
/// and Remote Control folder grants concurrently with bounded timeouts and graceful degradation.
pub async fn collect_diagnostics(cfg: &AsideAcpConfig) -> AsideDiagnosticsReport {
    let config = AsideConfigDiagnostics::from_config(cfg);
    let remote = RemoteControlClient::from_config(cfg);

    let remote_future = async {
        let Some(ref client) = remote else {
            return (None, Vec::new(), None, Vec::new());
        };
        let remote_hosts = tokio::time::timeout(REMOTE_OP_TIMEOUT, client.list_hosts())
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        match resolve_remote_host(client, None).await {
            Ok(host_id) => match tokio::time::timeout(
                REMOTE_OP_TIMEOUT,
                client.list_folder_grants(&host_id),
            )
            .await
            {
                Ok(Ok(grants)) => (Some(host_id), grants, None, remote_hosts),
                Ok(Err(err)) => (
                    Some(host_id),
                    Vec::new(),
                    Some(sanitize_for_cfg(cfg, &err.to_string())),
                    remote_hosts,
                ),
                Err(_) => (
                    Some(host_id),
                    Vec::new(),
                    Some("Aside Remote Control did not answer in time.".to_owned()),
                    remote_hosts,
                ),
            },
            Err(err) => (
                None,
                Vec::new(),
                Some(sanitize_for_cfg(cfg, &err.to_string())),
                remote_hosts,
            ),
        }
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
            discovery_errors.push(discovery_error(cfg, "accounts", &err));
            Vec::new()
        }
    };
    let mut hosts = match hosts_res {
        Ok(list) => list,
        Err(err) => {
            discovery_errors.push(discovery_error(cfg, "hosts", &err));
            Vec::new()
        }
    };
    let profiles = match profiles_res {
        Ok(list) => list,
        Err(err) => {
            discovery_errors.push(discovery_error(cfg, "profiles", &err));
            Vec::new()
        }
    };

    let (remote_host_id, folder_grants, grants_error, remote_hosts) = remote_res;
    for rh in remote_hosts {
        if !hosts.iter().any(|existing| existing.id == rh.id) {
            hosts.push(DiscoveredHost {
                label: rh.device_name.unwrap_or_else(|| rh.id.clone()),
                id: rh.id,
                online: rh.online,
                remote_control_enabled: rh.remote_control_enabled,
                is_default: false,
                is_local: false,
            });
        }
    }

    let grants_available = remote.is_some() && remote_host_id.is_some() && grants_error.is_none();

    AsideDiagnosticsReport {
        config,
        accounts,
        hosts,
        profiles,
        folder_grants,
        remote_host_id,
        grants_available,
        grants_error,
        discovery_errors,
    }
}

/// Pure JSON-RPC/ACP extension method dispatcher (`aside/diagnostics/get`,
/// `aside/folderGrants/list`, `aside/folderGrants/revoke`).
pub async fn dispatch_ext_method(
    cfg: &AsideAcpConfig,
    method: &str,
    params: Value,
) -> Result<Value, AsideError> {
    match method {
        METHOD_DIAGNOSTICS_GET => {
            let report = collect_diagnostics(cfg).await;
            serde_json::to_value(report)
                .map_err(|e| AsideError::internal(format!("failed serializing diagnostics: {e}")))
        }
        METHOD_FOLDER_GRANTS_LIST => {
            let host_id = params.get("hostId").and_then(Value::as_str);
            let res = list_folder_grants(cfg, host_id).await?;
            serde_json::to_value(res).map_err(|e| {
                AsideError::internal(format!("failed serializing folder grants: {e}"))
            })
        }
        METHOD_FOLDER_GRANTS_REVOKE => {
            let req: RevokeFolderGrantRequest = serde_json::from_value(params)
                .map_err(|_| AsideError::invalid_selection("Invalid revokeFolderGrant params."))?;
            let res = revoke_folder_grant(cfg, &req).await?;
            serde_json::to_value(res).map_err(|e| {
                AsideError::internal(format!("failed serializing revoke response: {e}"))
            })
        }
        _ => Err(AsideError::invalid_selection(format!(
            "Unknown Aside extension method: {}",
            json!(method)
        ))),
    }
}
