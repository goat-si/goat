//! Account status, entitlement and error response helpers.

use super::*;

pub(super) fn providers_payload(env: &AccountHttpEnv) -> AccountProvidersPayload {
    AccountProvidersPayload {
        google: "enabled",
        github: if env.is_github_enabled() {
            "enabled"
        } else {
            "disabled"
        },
    }
}

pub(super) fn validate_login_url(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_control) {
        return Err("loginUrl must be a valid https URL under 256 characters");
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| "loginUrl must be a valid URL")?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("loginUrl must not contain credentials, query, or fragment");
    }
    match parsed.scheme() {
        "https" => {}
        "http" => {
            let is_loopback = match parsed.host() {
                Some(url::Host::Ipv4(v4)) => v4.is_loopback(),
                Some(url::Host::Ipv6(v6)) => v6.is_loopback(),
                Some(url::Host::Domain(d)) => d == "localhost",
                None => false,
            };
            if !is_loopback {
                return Err("http loginUrl is only allowed for loopback hosts");
            }
        }
        _ => return Err("loginUrl must use https"),
    }
    Ok(trimmed.to_owned())
}

pub(super) fn normalize_early_access_code(raw: &str) -> Option<String> {
    let code = raw.trim().to_ascii_uppercase();
    let bytes = code.as_bytes();
    if bytes.len() != 14 || !code.starts_with("GOAT-") || bytes[9] != b'-' {
        return None;
    }
    let seg_ok = |seg: &[u8]| {
        seg.len() == 4
            && seg
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    };
    (seg_ok(&bytes[5..9]) && seg_ok(&bytes[10..14])).then_some(code)
}

pub(super) fn clean_str(val: Option<&Value>, max_len: usize) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= max_len && !s.chars().any(char::is_control))
        .map(str::to_owned)
}

pub(super) fn sanitize_pen_error(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Pen rejected the account request.".to_owned();
    }
    // Redact anything resembling a JWT (three dot-separated base64url segments).
    if trimmed.contains("eyJ") && trimmed.matches('.').count() >= 2 {
        return "Pen rejected the account request.".to_owned();
    }
    trimmed
        .chars()
        .filter(|c| !c.is_control())
        .take(240)
        .collect()
}

pub(super) fn authenticated_non_waitlist_early_access() -> EarlyAccessPayload {
    EarlyAccessPayload {
        status: "earlyAccess".to_owned(),
        relay_allowed: true,
        tier: "free".to_owned(),
        hosts_used: None,
        max_hosts: Some(3),
        phones_used: None,
        max_phones: Some(2),
        allow_proxy: false,
        monthly_cap_bytes: Some(214_748_364_800),
    }
}

/// Safely decode non-secret tier/quota claims from `<data_dir>/pen/entitlement.token`.
/// Never returns or logs raw JWT bytes. Verifies accountId (when both present) and exp.
pub(super) fn read_entitlement_early_access(
    data_dir: Option<&std::path::Path>,
    expected_account_id: &str,
) -> Option<EarlyAccessPayload> {
    let path = data_dir?.join("pen").join("entitlement.token");
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 16 * 1024 {
        return None;
    }
    let mut parts = trimmed.split('.');
    let _header = parts.next()?;
    let payload_b64 = parts.next()?;
    let _sig = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .ok()?;
    let claims: Value = serde_json::from_slice(&decoded).ok()?;
    if !expected_account_id.is_empty()
        && let Some(tok_acct) = clean_str(claims.get("accountId"), 128)
        && tok_acct != expected_account_id
    {
        return None;
    }
    if let Some(exp) = claims.get("exp").and_then(Value::as_i64) {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if exp > 0 && now_secs > exp {
            return None;
        }
    }
    extract_early_access(&claims)
}

pub(super) fn extract_early_access(val: &Value) -> Option<EarlyAccessPayload> {
    let src = val.get("earlyAccess").unwrap_or(val);
    let has_any = src.get("relayAllowed").is_some()
        || src.get("tier").is_some()
        || src.get("status").is_some()
        || src.get("maxHosts").is_some()
        || src.get("maxPhones").is_some()
        || src.get("monthlyCapBytes").is_some()
        || src.get("capBytes").is_some();
    if !has_any {
        return None;
    }
    let explicit_tier = clean_str(src.get("tier"), 32).map(|t| t.to_ascii_lowercase());
    let relay_allowed = src
        .get("relayAllowed")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| {
            explicit_tier
                .as_deref()
                .is_some_and(|t| !t.is_empty() && t != "waitlist")
        });
    let raw_tier = explicit_tier.unwrap_or_else(|| {
        if relay_allowed {
            "free".to_owned()
        } else {
            "waitlist".to_owned()
        }
    });
    let status = if !relay_allowed || raw_tier == "waitlist" {
        "waitlist".to_owned()
    } else {
        match src
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
        {
            "active" => "active".to_owned(),
            "early_access" | "earlyAccess" | "" => "earlyAccess".to_owned(),
            _ => "waitlist".to_owned(),
        }
    };
    let to_u32 = |v: Option<&Value>| {
        v.and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
    };
    let to_opt_u32 = |v: Option<&Value>| {
        v.and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n > 0)
    };
    let hosts_used = to_u32(src.get("hostsUsed").or_else(|| src.get("activeHosts")));
    let mut max_hosts = to_opt_u32(src.get("maxHosts"));
    let phones_used = to_u32(src.get("phonesUsed").or_else(|| src.get("activePhones")));
    let mut max_phones = to_opt_u32(src.get("maxPhones"));
    let mut monthly_cap_bytes = src
        .get("monthlyCapBytes")
        .or_else(|| src.get("capBytes"))
        .and_then(Value::as_u64)
        .filter(|&n| n > 0);
    if relay_allowed {
        match raw_tier.as_str() {
            "ultra" => {
                max_hosts.get_or_insert(100);
                // Ultra tier omits maxPhones and monthlyCapBytes (unlimited -> None / JSON null).
            }
            "pro" => {
                if max_hosts.is_none() {
                    max_hosts = Some(15);
                }
                if max_phones.is_none() {
                    max_phones = Some(5);
                }
                if monthly_cap_bytes.is_none() {
                    monthly_cap_bytes = Some(1_073_741_824_000);
                }
            }
            "free" => {
                if max_hosts.is_none() {
                    max_hosts = Some(3);
                }
                if max_phones.is_none() {
                    max_phones = Some(2);
                }
                if monthly_cap_bytes.is_none() {
                    monthly_cap_bytes = Some(214_748_364_800);
                }
            }
            _ => {}
        }
    } else {
        max_hosts = Some(max_hosts.unwrap_or(0));
        max_phones = Some(max_phones.unwrap_or(0));
        monthly_cap_bytes = Some(monthly_cap_bytes.unwrap_or(0));
    }

    Some(EarlyAccessPayload {
        status,
        relay_allowed,
        tier: raw_tier,
        hosts_used,
        max_hosts,
        phones_used,
        max_phones,
        // Managed relays NEVER allow proxy traffic.
        allow_proxy: false,
        monthly_cap_bytes,
    })
}

pub(super) fn build_status_payload(
    state: &AccountHttpState,
    raw: Option<&Value>,
    fallback_login_url: Option<&str>,
) -> AccountStatusPayload {
    let default_login = fallback_login_url
        .and_then(|u| validate_login_url(u).ok())
        .unwrap_or_else(|| state.env.resolved_default_login_url());
    let providers = providers_payload(&state.env);
    let deletion_hold = manage::read_deletion_hold(state.data_dir.as_deref());
    let active_runs_count = manage::host_active_runs_count(state.host.as_ref());

    let Some(v) = raw else {
        let authenticated = false;
        return AccountStatusPayload {
            authenticated,
            auth_gate_required: !state.env.is_auth_gate_disabled() && !authenticated,
            status: "anonymous".to_owned(),
            login_url: default_login,
            providers,
            account: None,
            early_access: None,
            mesh_join: None,
            mesh_bound: false,
            deletion_pending: false,
            pending_deletion_account_id: None,
            pending_deletion_email: None,
            deletion_hold,
            active_runs_count,
            push_devices_count: 0,
            fleet_reset_displaced: None,
        };
    };

    let mesh_join = pending_http::extract_mesh_join(v);
    let fleet_reset_displaced = recovery_http::extract_displaced(v);

    // Pen may return top-level AccountStatus or wrap it inside `{ "account": { ... } }`.
    let acct_src = v.get("account").filter(|a| a.is_object()).unwrap_or(v);
    let login_url = clean_str(acct_src.get("loginUrl").or_else(|| v.get("loginUrl")), 256)
        .and_then(|u| validate_login_url(&u).ok())
        .unwrap_or(default_login);

    let account_id = clean_str(
        acct_src.get("accountId").or_else(|| acct_src.get("sub")),
        128,
    );
    let bound = acct_src
        .get("bound")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let signed_in = acct_src.get("signedIn").and_then(Value::as_bool);
    let deleting = acct_src
        .get("deleting")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let push_devices_count = manage::raw_push_devices_count(v);
    let raw_email = manage::raw_extract_email(v);
    // Respect explicit signedIn=false (after local logout while mesh.json remains bound) and
    // never report a deleting account as authenticated.
    let authenticated = if deleting {
        false
    } else if let Some(explicit) = signed_in {
        explicit
    } else {
        account_id.is_some() || bound
    };

    if !authenticated {
        if let Ok(mut cache) = state.redeemed_cache.lock() {
            *cache = None;
        }
        return AccountStatusPayload {
            authenticated: false,
            auth_gate_required: !state.env.is_auth_gate_disabled(),
            status: if deleting {
                "deleting".to_owned()
            } else {
                "anonymous".to_owned()
            },
            login_url,
            providers,
            account: None,
            early_access: None,
            mesh_join,
            mesh_bound: bound,
            deletion_pending: deleting,
            pending_deletion_account_id: deleting.then_some(account_id).flatten(),
            pending_deletion_email: deleting.then_some(raw_email).flatten(),
            deletion_hold,
            active_runs_count,
            push_devices_count,
            fleet_reset_displaced,
        };
    }

    let identities = acct_src
        .get("account_identities")
        .or_else(|| acct_src.get("identities"))
        .and_then(Value::as_array);
    let first_identity = identities.and_then(|arr| arr.first());
    let provider = clean_str(
        acct_src
            .get("provider")
            .or_else(|| first_identity.and_then(|id| id.get("provider"))),
        32,
    )
    .map(|p| p.to_ascii_lowercase())
    .unwrap_or_else(|| "google".to_owned());
    let email = clean_str(
        acct_src
            .get("email")
            .or_else(|| first_identity.and_then(|id| id.get("email"))),
        254,
    );
    let display_name = clean_str(
        acct_src
            .get("displayName")
            .or_else(|| first_identity.and_then(|id| id.get("displayName"))),
        128,
    );
    let canonical_id = account_id.unwrap_or_default();

    let cached_redeem = if !canonical_id.is_empty() {
        state.redeemed_cache.lock().ok().and_then(|mut guard| {
            let valid = guard.as_ref().is_some_and(|(cached_id, _, saved_at)| {
                !cached_id.is_empty()
                    && *cached_id == canonical_id
                    && saved_at.elapsed() < Duration::from_secs(60)
            });
            if !valid {
                *guard = None;
                return None;
            }
            guard.as_ref().map(|(_, ea, _)| ea.clone())
        })
    } else {
        None
    };
    let live_ea = extract_early_access(v)
        .or_else(|| extract_early_access(acct_src))
        .or_else(|| read_entitlement_early_access(state.data_dir.as_deref(), &canonical_id));
    let early_access = match (live_ea, cached_redeem) {
        // Keep a freshly redeemed relayAllowed=true result while Pen's stale waitlist JWT refreshes.
        (Some(live), Some(cached)) if !live.relay_allowed && cached.relay_allowed => cached,
        (Some(live), _) => live,
        (None, Some(cached)) => cached,
        // Preserve older-Pen compatibility (no earlyAccess field -> free tier).
        (None, None) => authenticated_non_waitlist_early_access(),
    };
    let is_waitlist = !early_access.relay_allowed || early_access.tier == "waitlist";

    AccountStatusPayload {
        authenticated: true,
        auth_gate_required: !state.env.is_auth_gate_disabled() && is_waitlist,
        status: "signed_in".to_owned(),
        login_url,
        providers,
        account: Some(AccountIdentityPayload {
            account_id: canonical_id,
            email,
            display_name,
            provider,
        }),
        early_access: Some(early_access),
        mesh_join,
        mesh_bound: bound,
        deletion_pending: false,
        pending_deletion_account_id: None,
        pending_deletion_email: None,
        deletion_hold,
        active_runs_count,
        push_devices_count,
        fleet_reset_displaced,
    }
}

pub(super) fn pen_error_response(err: PenAccountError) -> Response {
    match err {
        PenAccountError::Unavailable(msg) => json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": "pen_unavailable", "message": msg }),
        ),
        PenAccountError::Protocol(msg) => json_response(
            StatusCode::BAD_GATEWAY,
            json!({ "error": "pen_protocol_error", "message": msg }),
        ),
        PenAccountError::Coded { code, message } => {
            match recovery_http::fleet_reset_status(&code) {
                Some(status) => json_response(status, json!({ "error": code, "message": message })),
                None => pen_error_response(PenAccountError::Refused(message)),
            }
        }
        PenAccountError::Refused(msg) => {
            let lower = msg.to_ascii_lowercase();
            let (status, code) = if lower.contains("not configured") || lower.contains("disabled") {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "oauth_provider_not_configured",
                )
            } else if lower.contains("deleting") {
                (StatusCode::CONFLICT, "account_deleting")
            } else if lower.contains("too many requests") || lower.contains("rate limit") {
                (StatusCode::TOO_MANY_REQUESTS, "rate_limited")
            } else if lower.contains("sign in to redeem") || lower.contains("unauthorized") {
                (StatusCode::UNAUTHORIZED, "sign_in_required")
            } else if lower.contains("revoked") {
                (StatusCode::GONE, "code_revoked")
            } else if lower.contains("expired") {
                (StatusCode::GONE, "code_expired")
            } else if lower.contains("usage limit") || lower.contains("exhausted") {
                (StatusCode::CONFLICT, "code_exhausted")
            } else if lower.contains("already redeemed") || lower.contains("already") {
                (StatusCode::CONFLICT, "already_redeemed")
            } else if lower.contains("invalid") {
                (StatusCode::BAD_REQUEST, "account_request_rejected")
            } else {
                (StatusCode::BAD_GATEWAY, "pen_request_refused")
            };
            json_response(status, json!({ "error": code, "message": msg }))
        }
    }
}

#[cfg(test)]
mod usage_tests {
    use super::*;

    #[test]
    fn missing_usage_remains_unknown() {
        let payload = extract_early_access(&json!({"tier": "ultra"})).unwrap();
        let encoded = serde_json::to_value(payload).unwrap();
        assert!(encoded["hostsUsed"].is_null(), "{encoded}");
        assert!(encoded["phonesUsed"].is_null(), "{encoded}");
        let fallback = serde_json::to_value(authenticated_non_waitlist_early_access()).unwrap();
        assert!(fallback["hostsUsed"].is_null(), "{fallback}");
        let default = serde_json::to_value(EarlyAccessPayload::default()).unwrap();
        assert!(default["hostsUsed"].is_null(), "{default}");
    }

    #[test]
    fn reported_usage_preserves_aliases_and_zero() {
        for (input, hosts, phones) in [
            (
                json!({"tier":"ultra", "activeHosts":2, "activePhones":3}),
                2,
                3,
            ),
            (json!({"tier":"ultra", "hostsUsed":0, "phonesUsed":0}), 0, 0),
        ] {
            let encoded = serde_json::to_value(extract_early_access(&input).unwrap()).unwrap();
            assert_eq!(encoded["hostsUsed"], hosts);
            assert_eq!(encoded["phonesUsed"], phones);
        }
    }
}
