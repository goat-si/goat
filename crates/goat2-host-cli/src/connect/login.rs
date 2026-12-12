//! Owner account sign-in (`login`, including the device-code wait) and early-access `redeem`.

use std::path::Path;

use goat2_contracts::{
    AccountAuthStatus, AccountProvider, AccountState, ConnectLoginStart, EarlyAccessRedeemResult,
    EarlyAccessState, EntitlementTier, normalize_early_access_code,
};
use serde_json::{Value, json};

use super::account::{load_local_account_state, parse_account_from_pen, save_local_account_state};
use super::pen_control::{PenControlError, PenControlTransport, map_pen_error};
use super::validate::{
    non_empty_id, parse_rfc3339_or_millis, valid_trimmed_field, validate_login_url,
};
use crate::cli::CliOutcome;
use crate::cli::client::scrub_text;

pub(super) fn resolve_login_url(
    override_url: Option<&str>,
    env_url: Option<&str>,
) -> Result<String, CliOutcome> {
    let raw = override_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| env_url.map(str::trim).filter(|s| !s.is_empty()));
    let Some(raw) = raw else {
        // A missing setting of this command, not a missing service (#5537): the GOAT login service answers.
        return Err(CliOutcome::error(
            "login_service_unavailable",
            "No sign-in URL is configured for this command. Pass --login-url https://auth.trygoat.ai (the GOAT sign-in service), or set GOAT2_PEN_LOGIN or GOAT2_LOGIN_URL.",
        ));
    };
    validate_login_url(raw).map_err(|msg| CliOutcome::error("invalid_login_url", msg))
}

fn emit_login_prompt_stderr(verification_uri: Option<&str>, user_code: Option<&str>) {
    match (verification_uri, user_code) {
        (Some(uri), Some(code)) => {
            eprintln!("Open: {uri}\nEnter code: {code}\nWaiting for sign-in approval...");
        }
        (Some(uri), None) => {
            eprintln!("Open: {uri}\nWaiting for sign-in approval...");
        }
        (None, Some(code)) => {
            eprintln!("Enter code: {code}\nWaiting for sign-in approval...");
        }
        (None, None) => {
            eprintln!("Waiting for sign-in approval...");
        }
    }
}

fn serialize_login_start(start: &ConnectLoginStart, secrets: &[String]) -> CliOutcome {
    match serde_json::to_value(start) {
        Ok(mut val) => {
            crate::control::redact_value(&mut val, secrets);
            CliOutcome::Applied(val)
        }
        Err(err) => CliOutcome::error(
            "serialization_error",
            scrub_text(&format!("failed to encode login response: {err}"), secrets),
        ),
    }
}

pub(super) async fn execute_login(
    data_dir: &Path,
    provider: AccountProvider,
    login_url_override: Option<&str>,
    wait: bool,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let env_url = std::env::var("GOAT2_PEN_LOGIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("GOAT2_LOGIN_URL").ok());
    let login_url = match resolve_login_url(login_url_override, env_url.as_deref()) {
        Ok(url) => url,
        Err(outcome) => return outcome,
    };

    let local_account = load_local_account_state(data_dir);
    let step1_val = match transport
        .call(json!({
            "op": "account.login",
            "provider": provider.as_str(),
            "loginUrl": login_url,
            "wait": false,
        }))
        .await
    {
        Ok(val) => val,
        Err(PenControlError::UnsupportedOp(_)) => {
            return CliOutcome::error(
                "unsupported_daemon_op",
                "running Pen daemon does not support account.login yet",
            );
        }
        Err(err) => return map_pen_error(err, &[]),
    };

    let device_code = step1_val
        .get("deviceCode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let login_secrets: Vec<String> = device_code.iter().cloned().collect();
    let native_required = step1_val
        .get("nativeRequired")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let interval = step1_val
        .get("interval")
        .and_then(Value::as_u64)
        .filter(|&n| n > 0);
    let expires_in = step1_val
        .get("expiresIn")
        .and_then(Value::as_u64)
        .filter(|&n| n > 0);

    let step1_mesh_id = non_empty_id(step1_val.get("meshId").and_then(Value::as_str));
    let step1_fallback = if device_code.is_some() {
        AccountState {
            mesh_id: local_account.mesh_id.clone(),
            ..AccountState::anonymous()
        }
    } else {
        local_account
    };
    let mut step1_account =
        parse_account_from_pen(&step1_val, step1_mesh_id.as_deref(), &step1_fallback);
    if step1_account.login_url.is_none() {
        step1_account.login_url = Some(login_url.clone());
    }
    let step1_verification_uri = step1_val
        .get("verificationUri")
        .and_then(Value::as_str)
        .and_then(|u| validate_login_url(u).ok());
    let step1_user_code = step1_val
        .get("userCode")
        .and_then(Value::as_str)
        .and_then(|s| valid_trimmed_field(s, 64));
    let step1_expires_at = step1_val.get("expiresAt").and_then(parse_rfc3339_or_millis);

    // Only a waiting, non-native login with a device code goes on to step 2; everything else
    // (including a signed-in account without a device code) returns the step-1 start.
    let device_code = match device_code {
        Some(device_code) if wait && !native_required => device_code,
        _ => {
            if step1_account.status == AccountAuthStatus::SignedIn
                && step1_account.account_id.is_some()
            {
                let _ = save_local_account_state(data_dir, &step1_account);
            }
            let start = ConnectLoginStart {
                provider,
                login_url,
                verification_uri: step1_verification_uri,
                user_code: step1_user_code,
                expires_at: step1_expires_at,
                account: step1_account,
            };
            return serialize_login_start(&start, &login_secrets);
        }
    };
    emit_login_prompt_stderr(
        step1_verification_uri.as_deref(),
        step1_user_code.as_deref(),
    );

    let mut complete_req = json!({
        "op": "account.login.complete",
        "provider": provider.as_str(),
        "loginUrl": login_url,
        "deviceCode": device_code,
    });
    if let Some(ref code) = step1_user_code {
        complete_req["userCode"] = Value::String(code.clone());
    }
    if let Some(ref uri) = step1_verification_uri {
        complete_req["verificationUri"] = Value::String(uri.clone());
    }
    if let Some(secs) = interval {
        complete_req["interval"] = Value::from(secs);
    }
    if let Some(secs) = expires_in {
        complete_req["expiresIn"] = Value::from(secs);
    }

    let step2_val = match transport.call(complete_req).await {
        Ok(val) => val,
        Err(PenControlError::UnsupportedOp(_)) => {
            return CliOutcome::error(
                "unsupported_daemon_op",
                "running Pen daemon does not support account.login.complete; upgrade Pen or pass --no-wait",
            );
        }
        Err(err) => return map_pen_error(err, &login_secrets),
    };

    let step2_mesh_id =
        non_empty_id(step2_val.get("meshId").and_then(Value::as_str)).or(step1_mesh_id);
    let mut account = parse_account_from_pen(&step2_val, step2_mesh_id.as_deref(), &step1_account);
    if account.login_url.is_none() {
        account.login_url = Some(login_url.clone());
    }
    if account.status == AccountAuthStatus::SignedIn && account.account_id.is_some() {
        let _ = save_local_account_state(data_dir, &account);
    }
    let verification_uri = step2_val
        .get("verificationUri")
        .and_then(Value::as_str)
        .and_then(|u| validate_login_url(u).ok())
        .or(step1_verification_uri);
    let user_code = step2_val
        .get("userCode")
        .and_then(Value::as_str)
        .and_then(|s| valid_trimmed_field(s, 64))
        .or(step1_user_code);
    let expires_at = step2_val
        .get("expiresAt")
        .and_then(parse_rfc3339_or_millis)
        .or(step1_expires_at);

    let start = ConnectLoginStart {
        provider,
        login_url,
        verification_uri,
        user_code,
        expires_at,
        account,
    };
    serialize_login_start(&start, &login_secrets)
}

fn parse_early_access_state(
    val: Option<&Value>,
    relay_allowed: bool,
    redeemed: bool,
) -> EarlyAccessState {
    if !relay_allowed {
        return EarlyAccessState::Waitlist;
    }
    match val.and_then(Value::as_str).unwrap_or("") {
        "early_access" | "earlyAccess" => EarlyAccessState::EarlyAccess,
        "active" => EarlyAccessState::Active,
        "" if redeemed => EarlyAccessState::EarlyAccess,
        "" => EarlyAccessState::EarlyAccess,
        _ => EarlyAccessState::Waitlist,
    }
}

fn parse_entitlement_tier(val: Option<&Value>) -> EntitlementTier {
    match val
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "free" => EntitlementTier::Free,
        "pro" => EntitlementTier::Pro,
        "ultra" => EntitlementTier::Ultra,
        "team" => EntitlementTier::Team,
        "enterprise" => EntitlementTier::Enterprise,
        _ => EntitlementTier::Anonymous,
    }
}

pub(super) async fn execute_redeem(
    data_dir: &Path,
    raw_code: &str,
    login_url_arg: Option<&str>,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    let Some(code) = normalize_early_access_code(raw_code) else {
        return CliOutcome::error(
            "invalid_early_access_code",
            "invalid early-access invite code; expected GOAT-XXXX-XXXX",
        );
    };
    let mut secrets: Vec<String> = vec![raw_code.to_owned(), code.clone()];
    let local = load_local_account_state(data_dir);
    let login_url = match login_url_arg {
        Some(raw) => match validate_login_url(raw) {
            Ok(u) => Some(u),
            Err(msg) => return CliOutcome::error("invalid_login_url", msg),
        },
        None => local.login_url.clone(),
    };
    let mut req = json!({
        "op": "account.early_access.redeem",
        "code": code,
    });
    if let Some(ref url) = login_url {
        req["loginUrl"] = Value::String(url.clone());
    }
    let val = match transport.call(req).await {
        Ok(val) => val,
        Err(PenControlError::UnsupportedOp(_)) => {
            return CliOutcome::error(
                "unsupported_daemon_op",
                "running Pen daemon does not support account.early_access.redeem; upgrade Pen",
            );
        }
        Err(err) => return map_pen_error(err, &secrets),
    };
    if let Some(raw_ent) = val.get("entitlement").and_then(Value::as_str) {
        secrets.push(raw_ent.to_owned());
    }
    let relay_allowed = val
        .get("relayAllowed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let redeemed = val
        .get("redeemed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let status = parse_early_access_state(val.get("status"), relay_allowed, redeemed);
    let tier = parse_entitlement_tier(val.get("tier"));
    let max_hosts = val
        .get("maxHosts")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0);
    let max_phones = val
        .get("maxPhones")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0);
    let allow_proxy = val
        .get("allowProxy")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let monthly_cap_bytes = val
        .get("capBytes")
        .or_else(|| val.get("monthlyCapBytes"))
        .and_then(Value::as_u64)
        .filter(|&n| n > 0);
    let redeemed_at = val.get("redeemedAt").and_then(parse_rfc3339_or_millis);
    let message = if relay_allowed {
        let mut details = vec![format!("status: {status}"), format!("tier: {tier}")];
        match (max_hosts, max_phones) {
            (Some(h), Some(p)) => details.push(format!("up to {h} hosts, {p} phones")),
            (Some(h), None) => details.push(format!("up to {h} hosts, unlimited phones")),
            (None, Some(p)) => details.push(format!("unlimited hosts, up to {p} phones")),
            (None, None) => details.push("unlimited hosts & phones".to_owned()),
        }
        if let Some(bytes) = monthly_cap_bytes {
            let gib = (bytes / (1024 * 1024 * 1024)).max(1);
            details.push(format!("{gib} GiB/mo"));
        } else {
            details.push("unlimited relay".to_owned());
        }
        format!("Early access unlocked ({}).", details.join(", "))
    } else {
        format!("Early access status updated ({status}).")
    };
    let result = EarlyAccessRedeemResult {
        status,
        relay_allowed,
        tier,
        max_hosts,
        max_phones,
        allow_proxy,
        monthly_cap_bytes,
        redeemed_at,
        message,
    };
    match serde_json::to_value(&result) {
        Ok(json_val) => CliOutcome::Applied(json_val),
        Err(err) => CliOutcome::error(
            "internal_error",
            scrub_text(
                &format!("serialize early-access redeem result: {err}"),
                &secrets,
            ),
        ),
    }
}
