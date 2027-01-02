//! Agent Vault hardening operations:
//! - `secret.update`: enforces bound-site immutability, zero-knowledge password generation,
//!   `previous-password` rollback, and custom labeled secondary secret fields.
//! - `secret.restore_previous_password`: atomic rollback over `LoginPayload.previous_passwords`.
//! - `secret.prepare_fill`: mints a one-use, thread+origin-bound `secretRef` for `password`,
//!   `previous-password`, or custom labeled secondary secret fields (e.g. PINs).
//! - `secret.enroll_totp`: captures the live browser viewport host-side, decodes `otpauth://totp`
//!   QR codes without exposing image or seed, and enrolls TOTP into a new or existing login.

use std::time::Duration;

use base64::Engine as _;
use goat2_contracts::ThreadId;
use goat2_contracts::screen_relay::{
    ScreenRelayTabId, ScreenTabImageFormat, ScreenTabOutcome, ScreenTabRef, ScreenTabRequest,
};
use goat2_host_secrets::requests::HoldError;
use zeroize::Zeroizing;

use super::skills_secrets::{check_vault_use, may_ask_for_vault_use};
use super::vault_secrets::{
    hide_until_run_ends, in_vault_fenced, still_allowed, to_surface_result,
};
use super::*;
use crate::control::gate::check_live_write;
use crate::screen::relay::{TabPort, TabSend};
use crate::secrets::{
    AgentCustomFieldInput, AgentLoginField, AgentSaveOutcome, AgentUpdateInput,
    AgentVaultMutationSummary, ManagedSecretsVault, TotpEnrollError, TotpEnrollTarget, VaultError,
    normalize_secret_origin, system_clock,
};

const VIEWPORT_CAPTURE_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) fn mutation_reply(host: &Host, summary: &AgentVaultMutationSummary) -> SurfaceResult {
    let status = match summary.outcome {
        AgentSaveOutcome::Created => "created",
        AgentSaveOutcome::Rotated => "rotated",
        AgentSaveOutcome::Updated => "updated",
        AgentSaveOutcome::Restored => "restored",
    };
    let mut out = json!({
        "id": summary.entry.id,
        "name": summary.entry.name,
        "status": status,
        "site": summary.entry.domain,
        "generated": summary.generated,
        "hasPreviousPassword": summary.entry.vault.as_ref().is_some_and(|v| v.has_previous_password),
        "hasTotp": summary.entry.vault.as_ref().is_some_and(|v| v.has_totp),
        "updatedAt": summary.entry.rotated_at.as_ref().unwrap_or(&summary.entry.created_at),
    });
    if let Some(len) = summary.generated_length {
        out["generatedLength"] = json!(len);
    }
    if !summary.custom_field_labels.is_empty() {
        out["customFieldLabels"] = json!(summary.custom_field_labels);
    }
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

pub(super) async fn handle_update(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    if let Err(refused) = check_vault_use(host, caller, may_ask_for_vault_use) {
        return refused;
    }
    if let Some(val) = args.get("value").and_then(Value::as_str) {
        hide_until_run_ends(host, caller, val.trim());
    }
    for key in ["customFields", "custom_fields"] {
        if let Some(list) = args.get(key).and_then(Value::as_array) {
            for field in list
                .iter()
                .take(crate::secrets::vault::items::MAX_LOGIN_CUSTOM_FIELDS)
            {
                if let Some(val) = field.get("value").and_then(Value::as_str) {
                    hide_until_run_ends(host, caller, val.trim());
                }
            }
        }
    }
    let site_attempt = detect_site_binding_attempt(&args);
    if site_attempt.any_present() {
        return refusal::denied(
            "site_binding_immutable",
            "Bound origins and URLs on saved vault logins cannot be added, removed, or modified by agents; update site bindings in the owner Vault UI.",
        );
    }
    let decoded = match decode_secret_update(&args) {
        Ok(args) => args,
        Err(message) => return invalid_params(message),
    };
    let fenced = match check_live_write(host, caller, "secret.update").await {
        Ok(guard) => guard,
        Err(refused) => return refused,
    };
    let policy_fence = host.secrets_state().memory().send_fence_read().await;
    if let Err(refused) = check_vault_use(host, caller, may_ask_for_vault_use) {
        return refused;
    }
    let update_input = AgentUpdateInput {
        id: decoded.id,
        name: decoded.name,
        value: decoded.value,
        generate: decoded.generate,
        restore_previous_password: decoded.restore_previous_password.unwrap_or(false),
        custom_fields: decoded
            .custom_fields
            .unwrap_or_default()
            .into_iter()
            .map(|f| AgentCustomFieldInput {
                label: f.label,
                value: f.value,
                generate: f.generate,
            })
            .collect(),
        remove_custom_fields: decoded.remove_custom_fields.unwrap_or_default(),
        site_binding_attempt: site_attempt,
    };
    let (host_bg, caller_bg) = (host.clone(), caller.clone());
    let updated = in_vault_fenced(
        host,
        fenced,
        policy_fence,
        move |vault, fenced, policy_fence| {
            vault.update_for_agent(update_input, || {
                still_allowed(&host_bg, &caller_bg, "secret.update", fenced, policy_fence)
            })
        },
    );
    match updated.await {
        Ok(summary) => mutation_reply(host, &summary),
        Err(err) => to_surface_result(err),
    }
}

pub(super) async fn handle_restore_previous_password(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    if let Err(refused) = check_vault_use(host, caller, may_ask_for_vault_use) {
        return refused;
    }
    let decoded = match decode_secret_restore_previous_password(&args) {
        Ok(args) => args,
        Err(message) => return invalid_params(message),
    };
    let fenced = match check_live_write(host, caller, "secret.restore_previous_password").await {
        Ok(guard) => guard,
        Err(refused) => return refused,
    };
    let policy_fence = host.secrets_state().memory().send_fence_read().await;
    if let Err(refused) = check_vault_use(host, caller, may_ask_for_vault_use) {
        return refused;
    }
    let (host_bg, caller_bg) = (host.clone(), caller.clone());
    let restored = in_vault_fenced(
        host,
        fenced,
        policy_fence,
        move |vault, fenced, policy_fence| {
            vault.restore_previous_password_for_agent(
                decoded.id.as_deref(),
                decoded.name.as_deref(),
                || {
                    still_allowed(
                        &host_bg,
                        &caller_bg,
                        "secret.restore_previous_password",
                        fenced,
                        policy_fence,
                    )
                },
            )
        },
    );
    match restored.await {
        Ok(summary) => mutation_reply(host, &summary),
        Err(err) => to_surface_result(err),
    }
}

pub(super) async fn handle_prepare_fill(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    if let Err(refused) = check_vault_use(host, caller, may_ask_for_vault_use) {
        return refused;
    }
    let decoded = match decode_secret_prepare_fill(&args) {
        Ok(args) => args,
        Err(message) => return invalid_params(message),
    };
    let Some(field) = AgentLoginField::parse(&decoded.field) else {
        return invalid_params("field must be 'password', 'previous-password', or a custom label");
    };
    let Some(origin) = canonical_site(&decoded.origin) else {
        return invalid_params("origin must be a valid https or localhost address");
    };
    let fenced = match check_live_write(host, caller, "secret.prepare_fill").await {
        Ok(guard) => guard,
        Err(refused) => return refused,
    };
    let policy_fence = host.secrets_state().memory().send_fence_read().await;
    if let Err(refused) = check_vault_use(host, caller, may_ask_for_vault_use) {
        return refused;
    }
    let (host_bg, caller_bg) = (host.clone(), caller.clone());
    let thread_bg = caller.thread_id.clone();
    let origin_bg = origin.clone();
    let field_bg = field.clone();
    let resolved = in_vault_fenced(
        host,
        fenced,
        policy_fence,
        move |vault, fenced, policy_fence| {
            vault.resolve_login_field_for_agent(
                decoded.id.as_deref(),
                decoded.name.as_deref(),
                &origin_bg,
                &field_bg,
                &thread_bg,
                || {
                    still_allowed(
                        &host_bg,
                        &caller_bg,
                        "secret.prepare_fill",
                        fenced,
                        policy_fence,
                    )
                },
            )
        },
    )
    .await;
    let resolved = match resolved {
        Ok(r) => r,
        Err(err) => return to_surface_result(err),
    };

    let Some(secret_requests) = host.secret_requests() else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "vault_unavailable",
            "Secret request store is not available on this host.",
            true,
        );
    };
    let held = secret_requests
        .hold_for_vault_fill(
            &caller.thread_id,
            &decoded.client_request_id,
            resolved.value.as_str(),
            &resolved.canonical_origin,
        )
        .await;
    let held = match held {
        Ok(h) => h,
        Err(err) => {
            let (code, reason) = match err {
                HoldError::Conflict => (ErrorCode::Conflict, "client_request_id_conflict"),
                HoldError::TooMany => (ErrorCode::ResourceExhausted, "too_many_pending_fills"),
                HoldError::Site | HoldError::Value | HoldError::TooShort => {
                    (ErrorCode::InvalidRequest, "invalid_vault_fill")
                }
                HoldError::Thread => (ErrorCode::NotFound, "thread_not_found"),
                HoldError::Store => (ErrorCode::Internal, "vault_fill_store_failed"),
            };
            return SurfaceResult::err(code, reason, err.to_string(), false);
        }
    };

    let mut out = json!({
        "id": resolved.entry_id,
        "name": resolved.entry_name,
        "field": resolved.field.canonical_label(),
        "origin": resolved.canonical_origin,
        "secretRef": held.secret_ref.as_str(),
        "expiresAt": goat2_engine_api::rfc3339_ms(held.expires_at),
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

fn totp_enroll_error_to_surface(err: TotpEnrollError<Box<SurfaceResult>>) -> SurfaceResult {
    use TotpEnrollError as E;
    match err {
        E::Aborted(refused) => *refused,
        E::NeverShared => refusal::denied("secret_never_shared", err.to_string()),
        E::AlreadyConfigured => SurfaceResult::err(
            ErrorCode::Conflict,
            "totp_already_configured",
            err.to_string(),
            false,
        ),
        E::AmbiguousLogin => SurfaceResult::err(
            ErrorCode::Conflict,
            "ambiguous_login",
            err.to_string(),
            false,
        ),
        E::OriginMismatch => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "site_mismatch",
            err.to_string(),
            false,
        ),
        E::NoTotpQrFound | E::MultipleTotpQrFound => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            err.code(),
            err.to_string(),
            false,
        ),
        E::ImageTooLarge | E::InvalidImage | E::InvalidOrigin | E::InvalidRequest(_) => {
            SurfaceResult::err(
                ErrorCode::InvalidRequest,
                err.code(),
                err.to_string(),
                false,
            )
        }
        E::UnsupportedKind => refusal::denied("vault_item_refused", err.to_string()),
        E::Vault(v) => to_surface_result(crate::secrets::AgentVaultError::Vault(v)),
    }
}

/// Captures the live tab origin and viewport PNG directly through the host's `TabPort` without
/// ever exposing pixels to the agent transcript.
async fn capture_viewport_for_totp(
    host: &Host,
    caller: &Caller,
    tab_id: &str,
) -> Result<(String, Zeroizing<Vec<u8>>), SurfaceResult> {
    let tab_port = host.screen_state().tab_port();
    let Some(thread_key) = tab_port.thread_key(&caller.thread_id) else {
        return Err(SurfaceResult::err(
            ErrorCode::Unavailable,
            "browser_unavailable",
            "Browser tab relay is not available for this thread.",
            true,
        ));
    };
    let Some(tab_id) = ScreenRelayTabId::new(tab_id.trim()) else {
        return Err(invalid_params("tabId must be a valid tab identifier"));
    };
    let deadline = tokio::time::Instant::now() + VIEWPORT_CAPTURE_TIMEOUT;
    let thread_ref = ThreadId::new(thread_key.as_str());
    let generation = match tab_port
        .send(&caller.thread_id, ScreenTabRequest::ListTabs {}, deadline)
        .await
    {
        TabSend::Answered(ScreenTabOutcome::Ok { value: Some(v), .. }) => v
            .as_value()
            .get("tabs")
            .and_then(Value::as_array)
            .and_then(|tabs| {
                tabs.iter().find(|t| {
                    t.get("tabId")
                        .and_then(Value::as_str)
                        .is_some_and(|id| id == tab_id.as_str())
                })
            })
            .and_then(|t| t.get("generation").and_then(Value::as_u64))
            .unwrap_or(1),
        _ => 1,
    };
    let tab_ref = ScreenTabRef {
        thread_id: thread_ref,
        tab_id,
        generation,
    };

    let status_reply = tab_port
        .send(
            &caller.thread_id,
            ScreenTabRequest::Status {
                tab_ref: tab_ref.clone(),
            },
            deadline,
        )
        .await;
    let live_url = match status_reply {
        TabSend::Answered(ScreenTabOutcome::Ok { value: Some(v), .. }) => v
            .as_value()
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        TabSend::Unavailable => {
            return Err(SurfaceResult::err(
                ErrorCode::Unavailable,
                "browser_unavailable",
                "No browser tab backend is available to inspect the viewport.",
                true,
            ));
        }
        _ => {
            return Err(SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "tab_status_unavailable",
                "Could not read the target browser tab's live URL.",
                false,
            ));
        }
    };
    let Some(origin) = normalize_secret_origin(&live_url) else {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "invalid_origin",
            "The target browser tab is not on an https or localhost origin.",
            false,
        ));
    };

    let shot_reply = tab_port
        .send(
            &caller.thread_id,
            ScreenTabRequest::Screenshot {
                tab_ref: tab_ref.clone(),
                region: None,
                full_page: Some(false),
                native_pixels: Some(true),
                format: Some(ScreenTabImageFormat::Png),
                quality: None,
                target: None,
                restore: None,
            },
            deadline,
        )
        .await;
    let b64 = match shot_reply {
        TabSend::Answered(ScreenTabOutcome::Ok { value: Some(v), .. }) => v
            .as_value()
            .get("base64")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| {
                SurfaceResult::err(
                    ErrorCode::Internal,
                    "viewport_capture_empty",
                    "Browser viewport capture did not contain image data.",
                    false,
                )
            })?,
        TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
            return Err(SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "viewport_capture_refused",
                format!("Viewport capture refused ({reason:?})."),
                false,
            ));
        }
        _ => {
            return Err(SurfaceResult::err(
                ErrorCode::Unavailable,
                "viewport_capture_failed",
                "Could not capture the browser viewport for QR TOTP enrollment.",
                true,
            ));
        }
    };
    let b64 = Zeroizing::new(b64);
    // Re-verify the live tab origin after capture so a concurrent navigation cannot bind a seed to the wrong site.
    let post_status = tab_port
        .send(
            &caller.thread_id,
            ScreenTabRequest::Status { tab_ref },
            deadline,
        )
        .await;
    let post_origin = match post_status {
        TabSend::Answered(ScreenTabOutcome::Ok { value: Some(v), .. }) => v
            .as_value()
            .get("url")
            .and_then(Value::as_str)
            .and_then(normalize_secret_origin),
        _ => None,
    };
    if post_origin.as_deref() != Some(origin.as_str()) {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "origin_changed",
            "The target browser tab navigated during viewport capture; retry on a settled page.",
            true,
        ));
    }
    let png = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|_| {
            SurfaceResult::err(
                ErrorCode::Internal,
                "invalid_image",
                "Captured viewport image could not be decoded.",
                false,
            )
        })?;
    Ok((origin, Zeroizing::new(png)))
}

pub(super) async fn handle_enroll_totp(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    if let Err(refused) = check_vault_use(host, caller, may_ask_for_vault_use) {
        return refused;
    }
    let decoded = match decode_secret_enroll_totp(&args) {
        Ok(args) => args,
        Err(message) => return invalid_params(message),
    };
    let (origin, png_bytes) = match capture_viewport_for_totp(host, caller, &decoded.tab_id).await {
        Ok(captured) => captured,
        Err(err) => return err,
    };

    let fenced = match check_live_write(host, caller, "secret.enroll_totp").await {
        Ok(guard) => guard,
        Err(refused) => return refused,
    };
    let policy_fence = host.secrets_state().memory().send_fence_read().await;
    if let Err(refused) = check_vault_use(host, caller, may_ask_for_vault_use) {
        return refused;
    }
    let dir = host.options().data_dir.join("secrets");
    let (host_bg, caller_bg) = (host.clone(), caller.clone());
    let target = TotpEnrollTarget {
        id: decoded.id,
        name: decoded.name,
        site_origin: origin,
        username: decoded.username,
        generate_password: decoded.generate,
        replace: decoded.replace.unwrap_or(false),
    };
    let enrolled = tokio::task::spawn_blocking(move || {
        let (fenced, policy_fence, png_bytes) = (fenced, policy_fence, png_bytes);
        let vault = ManagedSecretsVault::open(dir, system_clock())?;
        vault.enroll_totp_from_viewport_for_agent(&png_bytes, target, || {
            still_allowed(
                &host_bg,
                &caller_bg,
                "secret.enroll_totp",
                &fenced,
                &policy_fence,
            )
        })
    })
    .await
    .unwrap_or(Err(TotpEnrollError::Vault(VaultError::Storage)));

    let summary = match enrolled {
        Ok(s) => s,
        Err(err) => return totp_enroll_error_to_surface(err),
    };
    let mut out = json!({
        "id": summary.entry.id,
        "name": summary.entry.name,
        "site": summary.entry.domain,
        "status": if summary.created { "created" } else if summary.replaced { "replaced" } else { "enrolled" },
        "hasTotp": true,
        "replaced": summary.replaced,
        "algorithm": summary.algorithm,
        "digits": u8::from(summary.digits),
        "period": summary.period,
        "generatedPassword": summary.generated_password,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

#[cfg(test)]
#[path = "vault_agent_ops_tests.rs"]
mod tests;
