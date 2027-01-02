//! MCP handlers for consent-gated, AEAD-sealed browser state handoff:
//! `browser.export_state` and `browser.import_state`.
//!
//! Security invariants:
//! - Consent registration is NEVER exposed as an agent MCP tool (human UI only via
//!   `goat2-host-ws`). Agents can only reference a host-registered `consentId`.
//! - Zero raw cookie or storage values ever appear in MCP outputs, errors, or logs.

use std::time::Duration;

use crate::screen::state_handoff::{BrowserStateHandoffError, BrowserStateImportSource};
use goat2_host_secrets::state_seal::SealedBrowserStateEnvelope;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{BrowserExportStateArgs, BrowserImportStateArgs};
use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;
use crate::mcp::refusal;

const DEFAULT_TIMEOUT_MS: u64 = 15_000;
const MAX_TIMEOUT_MS: u64 = 60_000;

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
        BrowserStateHandoffError::Unavailable(_) => ErrorCode::Unavailable,
    };
    SurfaceResult::err(code, err.wire_code(), err.to_string(), false)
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
    if host.is_computer_use_emergency_stopped() {
        return refusal::precondition(
            "computer_use_emergency_stopped",
            "Computer use is halted by an emergency stop; resume computer use explicitly before browser automation.",
        );
    }
    if decoded.tab_id.trim().is_empty() || decoded.consent_id.trim().is_empty() {
        return refusal::invalid(
            "params_not_allowed",
            "tabId and consentId must be non-empty strings.",
        );
    }
    let deadline = match parse_deadline(decoded.timeout_ms) {
        Ok(d) => d,
        Err(msg) => return refusal::invalid("params_not_allowed", msg),
    };
    match host
        .screen_state()
        .engine_router()
        .export_browser_state_handle(
            &caller.thread_id,
            decoded.tab_id.trim(),
            decoded.consent_id.trim(),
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
    if host.is_computer_use_emergency_stopped() {
        return refusal::precondition(
            "computer_use_emergency_stopped",
            "Computer use is halted by an emergency stop; resume computer use explicitly before browser automation.",
        );
    }
    if decoded.tab_id.trim().is_empty()
        || decoded.consent_id.trim().is_empty()
        || decoded.client_request_id.trim().is_empty()
    {
        return refusal::invalid(
            "params_not_allowed",
            "tabId, consentId, and clientRequestId must be non-empty strings.",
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
    match host
        .screen_state()
        .engine_router()
        .import_browser_state_handle(
            &caller.thread_id,
            decoded.tab_id.trim(),
            decoded.consent_id.trim(),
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
