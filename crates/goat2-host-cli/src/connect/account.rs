//! Local owner account state on disk and its reconciliation with Pen's `ls` and `account.status` replies.

use std::path::{Path, PathBuf};

use goat2_contracts::{
    AccountAuthStatus, AccountIdentity, AccountProvider, AccountState, EntitlementSnapshot,
    MAX_ACCOUNT_IDENTITIES, OwnerProfile,
};
use serde_json::Value;

use super::validate::{
    non_empty_id, parse_rfc3339_or_millis, valid_opt_email, valid_opt_http_url, valid_trimmed_field,
};

pub(super) fn account_state_path(data_dir: &Path) -> PathBuf {
    data_dir.join("account").join("state.json")
}

/// Loads persisted non-secret local account state, falling back to anonymous mode.
pub fn load_local_account_state(data_dir: &Path) -> AccountState {
    let path = account_state_path(data_dir);
    let Ok(bytes) = std::fs::read(&path) else {
        return AccountState::anonymous();
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|_| AccountState::anonymous())
}

/// Persists non-secret local account state atomically with owner-only permissions on Unix.
pub fn save_local_account_state(data_dir: &Path, state: &AccountState) -> Result<(), String> {
    use std::io::Write as _;

    let path = account_state_path(data_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create account state dir: {e}"))?;
    }
    let bytes =
        serde_json::to_vec_pretty(state).map_err(|e| format!("serialize account state: {e}"))?;
    let tmp = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4().simple()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&tmp)
        .map_err(|e| format!("create account state temp file: {e}"))?;
    if let Err(err) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write account state: {err}"));
    }
    drop(file);
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("commit account state: {e}")
    })
}

/// Removes persisted local account state if present.
pub fn clear_local_account_state(data_dir: &Path) -> Result<(), String> {
    let path = account_state_path(data_dir);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("remove local account state: {err}")),
    }
}

/// Parses external identities from a Pen payload without fabricating a default provider
/// or inventing `verified: true`.
fn parse_identities(
    obj: &Value,
    fallback_sub: Option<&str>,
    fallback_email: Option<&str>,
    fallback_display_name: Option<&str>,
    fallback_linked_at: Option<&str>,
) -> Option<Vec<AccountIdentity>> {
    if let Some(arr) = obj
        .get("identities")
        .or_else(|| obj.get("account_identities"))
        .and_then(Value::as_array)
    {
        let mut out = Vec::with_capacity(arr.len().min(MAX_ACCOUNT_IDENTITIES));
        for entry in arr.iter().take(MAX_ACCOUNT_IDENTITIES) {
            let Some(provider) = entry
                .get("provider")
                .and_then(Value::as_str)
                .and_then(|p| p.parse::<AccountProvider>().ok())
            else {
                continue;
            };
            let Some(provider_sub) = entry
                .get("providerSub")
                .or_else(|| entry.get("provider_sub"))
                .or_else(|| entry.get("sub"))
                .and_then(Value::as_str)
                .and_then(|s| valid_trimmed_field(s, 256))
            else {
                continue;
            };
            let email = entry
                .get("email")
                .and_then(Value::as_str)
                .and_then(valid_opt_email);
            let display_name = entry
                .get("displayName")
                .or_else(|| entry.get("display_name"))
                .and_then(Value::as_str)
                .and_then(|s| valid_trimmed_field(s, 128));
            let verified = entry
                .get("verified")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let linked_at = entry
                .get("linkedAt")
                .or_else(|| entry.get("linked_at"))
                .and_then(parse_rfc3339_or_millis);
            out.push(AccountIdentity {
                provider,
                provider_sub,
                email,
                display_name,
                verified,
                linked_at,
            });
        }
        return Some(out);
    }

    if let Some(provider) = obj
        .get("provider")
        .and_then(Value::as_str)
        .and_then(|p| p.parse::<AccountProvider>().ok())
    {
        let provider_sub = obj
            .get("providerSub")
            .or_else(|| obj.get("provider_sub"))
            .or_else(|| obj.get("sub"))
            .and_then(Value::as_str)
            .or(fallback_sub)
            .and_then(|s| valid_trimmed_field(s, 256));
        let Some(provider_sub) = provider_sub else {
            return Some(Vec::new());
        };
        let verified = obj
            .get("verified")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        return Some(vec![AccountIdentity {
            provider,
            provider_sub,
            email: fallback_email.map(str::to_owned),
            display_name: fallback_display_name.map(str::to_owned),
            verified,
            linked_at: fallback_linked_at.map(str::to_owned),
        }]);
    }

    None
}

pub(super) fn parse_account_from_pen(
    pen_val: &Value,
    mesh_id: Option<&str>,
    fallback: &AccountState,
) -> AccountState {
    if let Some(acct_val) = pen_val.get("accountState")
        && let Ok(parsed) = serde_json::from_value::<AccountState>(acct_val.clone())
    {
        return parsed;
    }

    if let Some(acct) = pen_val.get("account")
        && !acct.is_null()
    {
        // Either already an AccountState or Pen's mesh.Account (`sub`, `email`, `loginUrl`, `provider`, `accountId`).
        if let Ok(parsed) = serde_json::from_value::<AccountState>(acct.clone()) {
            return parsed;
        }
        let sub = acct
            .get("sub")
            .and_then(Value::as_str)
            .and_then(|s| valid_trimmed_field(s, 256));
        let email = acct
            .get("email")
            .and_then(Value::as_str)
            .and_then(valid_opt_email);
        let login_url = acct
            .get("loginUrl")
            .and_then(Value::as_str)
            .and_then(valid_opt_http_url);
        let account_id = non_empty_id(acct.get("accountId").and_then(Value::as_str))
            .or_else(|| non_empty_id(sub.as_deref()));
        let explicit_display_name = acct
            .get("displayName")
            .and_then(Value::as_str)
            .and_then(|s| valid_trimmed_field(s, 128));
        let display_name = explicit_display_name
            .clone()
            .or_else(|| email.clone())
            .or_else(|| account_id.clone())
            .unwrap_or_else(|| "Account Owner".to_owned());
        let bound_at = acct
            .get("boundAt")
            .and_then(parse_rfc3339_or_millis)
            .or_else(|| fallback.bound_at.clone());
        let entitlement = pen_val
            .get("entitlement")
            .and_then(|v| serde_json::from_value::<EntitlementSnapshot>(v.clone()).ok())
            .or_else(|| fallback.entitlement.clone());
        let identities = parse_identities(
            acct,
            sub.as_deref(),
            email.as_deref(),
            explicit_display_name.as_deref(),
            bound_at.as_deref(),
        )
        .unwrap_or_default();
        let deleting = acct.get("deleting").and_then(Value::as_bool) == Some(true);
        let explicitly_unbound = acct.get("bound").and_then(Value::as_bool) == Some(false);
        if !deleting && explicitly_unbound && account_id.is_none() && identities.is_empty() {
            return AccountState {
                mesh_id: mesh_id
                    .and_then(|m| non_empty_id(Some(m)))
                    .or_else(|| fallback.mesh_id.clone()),
                login_url: login_url.or_else(|| fallback.login_url.clone()),
                entitlement,
                ..AccountState::anonymous()
            };
        }
        let status = if deleting {
            AccountAuthStatus::Deleting
        } else if account_id.is_some() || !identities.is_empty() {
            AccountAuthStatus::SignedIn
        } else {
            AccountAuthStatus::Anonymous
        };
        let profile = account_id.as_ref().map(|aid| OwnerProfile {
            account_id: aid.clone(),
            display_name,
            email: email.clone(),
            avatar_url: None,
            identities,
            created_at: None,
            updated_at: None,
        });
        return AccountState {
            status,
            account_id,
            profile,
            mesh_id: mesh_id
                .and_then(|m| non_empty_id(Some(m)))
                .or_else(|| fallback.mesh_id.clone()),
            login_url: login_url.or_else(|| fallback.login_url.clone()),
            bound_at,
            entitlement,
            anonymous_mode: status == AccountAuthStatus::Anonymous,
        };
    }

    let mut state = fallback.clone();
    if state.mesh_id.is_none()
        && let Some(mid) = mesh_id.and_then(|m| non_empty_id(Some(m)))
    {
        state.mesh_id = Some(mid);
    }
    if let Some(ent) = pen_val
        .get("entitlement")
        .and_then(|v| serde_json::from_value::<EntitlementSnapshot>(v.clone()).ok())
    {
        state.entitlement = Some(ent);
    }
    state
}

/// Merges Pen's live `account.status` response onto the base account state from `ls`/local storage.
pub(super) fn merge_account_status(
    acct_status: &Value,
    base: &AccountState,
    mesh_id: Option<&str>,
) -> AccountState {
    if let Some(acct_val) = acct_status.get("accountState")
        && let Ok(parsed) = serde_json::from_value::<AccountState>(acct_val.clone())
    {
        return parsed;
    }
    if let Ok(parsed) = serde_json::from_value::<AccountState>(acct_status.clone()) {
        return parsed;
    }

    let deleting = acct_status
        .get("deleting")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let bound = acct_status.get("bound").and_then(Value::as_bool);
    let live_mesh_id = non_empty_id(acct_status.get("meshId").and_then(Value::as_str))
        .or_else(|| mesh_id.and_then(|m| non_empty_id(Some(m))))
        .or_else(|| base.mesh_id.clone());
    let sub = acct_status
        .get("sub")
        .and_then(Value::as_str)
        .and_then(|s| valid_trimmed_field(s, 256));
    let live_account_id = non_empty_id(acct_status.get("accountId").and_then(Value::as_str))
        .or_else(|| non_empty_id(sub.as_deref()));
    let email = acct_status
        .get("email")
        .and_then(Value::as_str)
        .and_then(valid_opt_email);
    let login_url = acct_status
        .get("loginUrl")
        .and_then(Value::as_str)
        .and_then(valid_opt_http_url);
    let explicit_display_name = acct_status
        .get("displayName")
        .and_then(Value::as_str)
        .and_then(|s| valid_trimmed_field(s, 128));
    let bound_at = if bound == Some(false) {
        None
    } else {
        acct_status
            .get("boundAt")
            .and_then(parse_rfc3339_or_millis)
            .or_else(|| base.bound_at.clone())
    };
    let explicit_identities = parse_identities(
        acct_status,
        sub.as_deref(),
        email.as_deref(),
        explicit_display_name.as_deref(),
        bound_at.as_deref(),
    );
    let entitlement = acct_status
        .get("entitlement")
        .and_then(|v| serde_json::from_value::<EntitlementSnapshot>(v.clone()).ok())
        .or_else(|| base.entitlement.clone());

    let signed_in = acct_status.get("signedIn").and_then(Value::as_bool);
    let has_live_identities = explicit_identities
        .as_ref()
        .is_some_and(|list| !list.is_empty());

    let explicitly_signed_out = signed_in == Some(false) && !deleting;
    if !explicitly_signed_out
        && (deleting || bound == Some(true) || live_account_id.is_some() || has_live_identities)
    {
        let account_id = live_account_id.or_else(|| base.account_id.clone());
        let same_account = account_id.is_some() && account_id == base.account_id;
        let first_ident = explicit_identities.as_ref().and_then(|list| list.first());
        let merged_email = email
            .or_else(|| first_ident.and_then(|id| id.email.clone()))
            .or_else(|| {
                same_account
                    .then(|| base.profile.as_ref().and_then(|p| p.email.clone()))
                    .flatten()
            });
        let merged_display_name = explicit_display_name
            .or_else(|| first_ident.and_then(|id| id.display_name.clone()))
            .or_else(|| {
                same_account
                    .then(|| base.profile.as_ref().map(|p| p.display_name.clone()))
                    .flatten()
            })
            .or_else(|| merged_email.clone())
            .or_else(|| account_id.clone())
            .unwrap_or_else(|| "Account Owner".to_owned());
        let merged_identities = explicit_identities
            .or_else(|| {
                same_account
                    .then(|| base.profile.as_ref().map(|p| p.identities.clone()))
                    .flatten()
            })
            .unwrap_or_default();
        let profile = account_id.as_ref().map(|aid| OwnerProfile {
            account_id: aid.clone(),
            display_name: merged_display_name,
            email: merged_email,
            avatar_url: same_account
                .then(|| base.profile.as_ref().and_then(|p| p.avatar_url.clone()))
                .flatten(),
            identities: merged_identities,
            created_at: same_account
                .then(|| base.profile.as_ref().and_then(|p| p.created_at.clone()))
                .flatten(),
            updated_at: same_account
                .then(|| base.profile.as_ref().and_then(|p| p.updated_at.clone()))
                .flatten(),
        });
        let merged_entitlement = if same_account {
            entitlement
        } else {
            acct_status
                .get("entitlement")
                .and_then(|v| serde_json::from_value::<EntitlementSnapshot>(v.clone()).ok())
        };
        return AccountState {
            status: if deleting {
                AccountAuthStatus::Deleting
            } else {
                AccountAuthStatus::SignedIn
            },
            account_id,
            profile,
            mesh_id: live_mesh_id,
            login_url: login_url.or_else(|| same_account.then(|| base.login_url.clone()).flatten()),
            bound_at: if same_account { bound_at } else { None },
            entitlement: merged_entitlement,
            anonymous_mode: false,
        };
    }

    if explicitly_signed_out
        || acct_status.get("anonymousMode").and_then(Value::as_bool) == Some(true)
        || acct_status.get("status").and_then(Value::as_str) == Some("anonymous")
        || (bound == Some(false) && live_account_id.is_none() && !deleting && !has_live_identities)
    {
        return AccountState {
            mesh_id: live_mesh_id,
            entitlement: None,
            ..AccountState::anonymous()
        };
    }

    let mut state = base.clone();
    if state.mesh_id.is_none() {
        state.mesh_id = live_mesh_id;
    }
    if bound == Some(false) {
        state.bound_at = None;
    }
    state.entitlement = entitlement;
    state
}
