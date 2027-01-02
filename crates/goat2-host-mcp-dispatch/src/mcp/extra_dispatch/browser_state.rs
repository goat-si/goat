//! MCP handlers for consent-gated, AEAD-sealed browser state handoff:
//! `browser.export_state` and `browser.import_state`.
//!
//! Security invariants:
//! - Requires local-owner authority (`authorize_local_owner`) and explicit origin-scoped consent:
//!   either a host-registered `consentId`, or explicit `origins` routed through the GOAT approval
//!   card gate (`enforce_extra_write` with `ExtraWriteAsk::UnlessPersonFullAccess`), displaying
//!   normalized origins, direction, target tab/engine, and cookie/storage scope.
//! - Zero raw cookie or storage values ever appear in MCP outputs, errors, approval cards, or logs.

use std::collections::BTreeSet;
use std::time::Duration;

use crate::screen::state_handoff::{
    BrowserStateHandoffError, BrowserStateImportSource, STATE_HANDOFF_CONSENT_REQUIRED_CODE,
    StateHandoffOp,
};
use goat2_host_secrets::requests::normalize_secret_origin;
use goat2_host_secrets::state_seal::SealedBrowserStateEnvelope;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::ExtraWritePolicy;
use super::write_policy::{ExtraWriteAsk, enforce_extra_write};
use super::{BrowserExportStateArgs, BrowserImportStateArgs};
use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;
use crate::mcp::refusal;

const DEFAULT_TIMEOUT_MS: u64 = 15_000;
const MAX_TIMEOUT_MS: u64 = 60_000;
const APPROVAL_MINTED_CONSENT_TTL_MS: u64 = 60_000;

fn parse_deadline(timeout_ms: Option<u64>) -> Result<Instant, &'static str> {
    let ms = timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    if !(1_000..=MAX_TIMEOUT_MS).contains(&ms) {
        return Err("timeoutMs must be between 1000 and 60000.");
    }
    Ok(Instant::now() + Duration::from_millis(ms))
}

fn map_handoff_error(err: BrowserStateHandoffError) -> SurfaceResult {
    let code = match err {
        BrowserStateHandoffError::ConsentRequired(_)
        | BrowserStateHandoffError::BlockedHost(_)
        | BrowserStateHandoffError::BrowserDisabled(_)
        | BrowserStateHandoffError::OriginRevoked(_) => ErrorCode::PermissionDenied,
        BrowserStateHandoffError::InvalidParams(_) => ErrorCode::InvalidRequest,
        BrowserStateHandoffError::TabNotFound(_) => ErrorCode::NotFound,
        BrowserStateHandoffError::BotChallenge(_) => ErrorCode::FailedPrecondition,
        BrowserStateHandoffError::OutcomeUnknown(_) => ErrorCode::UnknownOutcome,
        BrowserStateHandoffError::Unavailable(_) => ErrorCode::Unavailable,
    };
    SurfaceResult::err(code, err.wire_code(), err.to_string(), false)
}

fn normalize_requested_origins(raw_origins: &[String]) -> Result<Vec<String>, &'static str> {
    if raw_origins.is_empty() || raw_origins.len() > 32 {
        return Err("origins must contain 1..=32 valid https:// or loopback http:// origins.");
    }
    let mut canonical = BTreeSet::new();
    for raw in raw_origins {
        let trimmed = raw.trim();
        let Ok(parsed) = url::Url::parse(trimmed) else {
            return Err("Every origin must be a valid https:// or loopback http:// origin.");
        };
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err("Origins must not contain embedded credentials.");
        }
        let Some(norm) = normalize_secret_origin(trimmed) else {
            return Err("Every origin must be a valid https:// or loopback http:// origin.");
        };
        canonical.insert(norm);
    }
    Ok(canonical.into_iter().collect())
}

// discipline-allow: suppression-reason SurfaceResult is the shared MCP refusal type across extra_dispatch
#[allow(clippy::too_many_arguments, clippy::result_large_err)]
async fn resolve_consent_id(
    host: &Host,
    caller: &Caller,
    path: &str,
    op: StateHandoffOp,
    tab_id: &str,
    consent_id: Option<&str>,
    origins: Option<&[String]>,
    include_cookies: Option<bool>,
    include_storage: Option<bool>,
    navigate_url: Option<&str>,
) -> Result<String, SurfaceResult> {
    let explicit_id = consent_id.map(str::trim).filter(|s| !s.is_empty());
    match (explicit_id, origins) {
        (Some(id), None) => Ok(id.to_owned()),
        (Some(_), Some(_)) => Err(refusal::invalid(
            "params_not_allowed",
            "Pass either consentId or origins, not both.",
        )),
        (None, None) => Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            STATE_HANDOFF_CONSENT_REQUIRED_CODE,
            "Provide a registered consentId or explicit origins for browser state handoff.",
            false,
        )),
        (None, Some(raw_origins)) => {
            let canonical = match normalize_requested_origins(raw_origins) {
                Ok(v) => v,
                Err(msg) => return Err(refusal::invalid("params_not_allowed", msg)),
            };
            let cookies = include_cookies.unwrap_or(true);
            let storage = include_storage.unwrap_or(false);
            if !cookies && !storage {
                return Err(refusal::invalid(
                    "params_not_allowed",
                    "At least one of includeCookies or includeStorage must be true.",
                ));
            }
            if let Some(nav) = navigate_url.map(str::trim).filter(|s| !s.is_empty()) {
                let Some(nav_origin) = normalize_secret_origin(nav) else {
                    return Err(refusal::invalid(
                        "params_not_allowed",
                        "navigateUrl must be a valid https:// or loopback http:// URL.",
                    ));
                };
                if !canonical.iter().any(|o| o == &nav_origin) {
                    return Err(SurfaceResult::err(
                        ErrorCode::PermissionDenied,
                        STATE_HANDOFF_CONSENT_REQUIRED_CODE,
                        "navigateUrl origin is outside the requested origins.",
                        false,
                    ));
                }
            }
            let target_desc = host
                .screen_state()
                .engine_router()
                .describe_tab_target(&caller.thread_id, tab_id);
            let direction = match op {
                StateHandoffOp::Export => "export",
                StateHandoffOp::Import => "import",
            };
            let scope_kinds = match (cookies, storage) {
                (true, true) => "cookies + storage",
                (true, false) => "cookies",
                (false, true) => "storage",
                (false, false) => "none",
            };
            let origin_list = canonical.join(", ");
            let nav_trimmed = navigate_url.map(str::trim).filter(|s| !s.is_empty());
            let nav_scope = nav_trimmed.map(|u| format!(":nav:{u}")).unwrap_or_default();
            let nav_detail = nav_trimmed
                .map(|u| format!("\nNavigate after import: {u}"))
                .unwrap_or_default();
            let policy = ExtraWritePolicy {
                scope: format!(
                    "browser.state_handoff:{direction}:{tab_id}:{scope_kinds}:{}{nav_scope}",
                    canonical.join(",")
                ),
                allow_session: false,
                summary: format!("Allow browser state {direction} for {origin_list}?"),
                detail: format!(
                    "Direction: {direction}\nTarget: {target_desc}\nNormalized origins: {origin_list}\nScope: {scope_kinds}{nav_detail}\n\nState stays AEAD-sealed in memory and raw cookies or storage tokens are never exposed to the model."
                ),
                handoff_title: format!(
                    "Browser state {direction} for {origin_list} on {target_desc} awaits approval on the needs-you card; call again with the same arguments once approved."
                ),
            };
            enforce_extra_write(
                host,
                caller,
                path,
                policy,
                ExtraWriteAsk::UnlessPersonFullAccess,
            )
            .await?;

            host.screen_state()
                .engine_router()
                .register_state_handoff_consent(
                    &caller.thread_id,
                    op,
                    &canonical,
                    cookies,
                    storage,
                    APPROVAL_MINTED_CONSENT_TTL_MS,
                    None,
                )
                .map(|consent| consent.consent_id)
                .map_err(map_handoff_error)
        }
    }
}

pub(super) async fn handle_export_state(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let decoded: BrowserExportStateArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => {
            return refusal::invalid(
                "params_not_allowed",
                format!("Invalid browser.export_state arguments: {err}"),
            );
        }
    };
    if let Err(err) =
        crate::bot::capabilities::authorize_local_owner(host, caller, "Browser state handoff")
    {
        return (*err).into();
    }
    if host.is_computer_use_emergency_stopped() {
        return refusal::precondition(
            "computer_use_emergency_stopped",
            "Computer use is halted by an emergency stop; resume computer use explicitly before browser automation.",
        );
    }
    if decoded.tab_id.trim().is_empty() {
        return refusal::invalid("params_not_allowed", "tabId must be a non-empty string.");
    }
    let deadline = match parse_deadline(decoded.timeout_ms) {
        Ok(d) => d,
        Err(msg) => return refusal::invalid("params_not_allowed", msg),
    };
    let consent_id = match resolve_consent_id(
        host,
        caller,
        "browser.export_state",
        StateHandoffOp::Export,
        decoded.tab_id.trim(),
        decoded.consent_id.as_deref(),
        decoded.origins.as_deref(),
        decoded.include_cookies,
        decoded.include_storage,
        None,
    )
    .await
    {
        Ok(id) => id,
        Err(res) => return res,
    };
    match host
        .screen_state()
        .engine_router()
        .export_browser_state_handle(
            &caller.thread_id,
            decoded.tab_id.trim(),
            &consent_id,
            deadline,
        )
        .await
    {
        Ok(receipt) => SurfaceResult::ok(json!(receipt)),
        Err(err) => map_handoff_error(err),
    }
}

pub(super) async fn handle_import_state(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let decoded: BrowserImportStateArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => {
            return refusal::invalid(
                "params_not_allowed",
                format!("Invalid browser.import_state arguments: {err}"),
            );
        }
    };
    if let Err(err) =
        crate::bot::capabilities::authorize_local_owner(host, caller, "Browser state handoff")
    {
        return (*err).into();
    }
    if host.is_computer_use_emergency_stopped() {
        return refusal::precondition(
            "computer_use_emergency_stopped",
            "Computer use is halted by an emergency stop; resume computer use explicitly before browser automation.",
        );
    }
    if decoded.tab_id.trim().is_empty() || decoded.client_request_id.trim().is_empty() {
        return refusal::invalid(
            "params_not_allowed",
            "tabId and clientRequestId must be non-empty strings.",
        );
    }
    let source = match (decoded.state_handle, decoded.sealed_state) {
        (Some(handle), None) => BrowserStateImportSource::Handle(handle),
        (None, Some(env)) => BrowserStateImportSource::SealedEnvelope(SealedBrowserStateEnvelope {
            schema_version: env.schema_version,
            key_id: env.key_id,
            origins: env.origins,
            nonce_b64: env.nonce_b64,
            ciphertext_b64: env.ciphertext_b64,
        }),
        _ => {
            return refusal::invalid(
                "params_not_allowed",
                "Pass exactly one of stateHandle or sealedState.",
            );
        }
    };
    let deadline = match parse_deadline(decoded.timeout_ms) {
        Ok(d) => d,
        Err(msg) => return refusal::invalid("params_not_allowed", msg),
    };
    let consent_id = match resolve_consent_id(
        host,
        caller,
        "browser.import_state",
        StateHandoffOp::Import,
        decoded.tab_id.trim(),
        decoded.consent_id.as_deref(),
        decoded.origins.as_deref(),
        decoded.include_cookies,
        decoded.include_storage,
        decoded.navigate_url.as_deref(),
    )
    .await
    {
        Ok(id) => id,
        Err(res) => return res,
    };
    match host
        .screen_state()
        .engine_router()
        .import_browser_state_handle(
            &caller.thread_id,
            decoded.tab_id.trim(),
            &consent_id,
            source,
            decoded.navigate_url.as_deref(),
            deadline,
        )
        .await
    {
        Ok(receipt) => SurfaceResult::ok(json!(receipt)),
        Err(err) => map_handoff_error(err),
    }
}

#[cfg(test)]
#[path = "browser_state_tests.rs"]
mod tests;
