//! MCP handlers for `appearance.theme_read`, `appearance.theme_set`, and `machine.color_set`.

use goat2_contracts::{
    AppearanceThemeReadResult, AppearanceThemeSetInput, AppearanceThemeSetResult,
    CssSanitizerErrorCode, CssSanitizerRejection, MachineColorRecord, MachineColorSetInput,
    MachineColorSetResult,
};
use serde_json::json;

use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult};
use crate::appearance::sanitizer;
use crate::core::Host;

fn rejection_to_surface(rejection: CssSanitizerRejection) -> SurfaceResult {
    let code = match rejection.code {
        CssSanitizerErrorCode::AgentThemeDisabled => ErrorCode::FailedPrecondition,
        _ => ErrorCode::InvalidRequest,
    };
    let mut err = SurfaceError::new(code, rejection.code.as_str(), rejection.to_string(), false);
    err.details = Some(json!({
        "code": rejection.code.as_str(),
        "message": rejection.message,
        "detail": rejection.detail,
    }));
    err.into()
}

struct ValidatedMachineColorSet {
    color: String,
    label: Option<String>,
}

#[allow(clippy::result_large_err)]
fn validate_theme_set_args(
    host: &Host,
    args: &AppearanceThemeSetInput,
) -> Result<goat2_host_kit::appearance_theme_set::ThemeSetPlan, SurfaceResult> {
    // Policy gate always runs first.
    sanitizer::ensure_agent_theme_writes_enabled(
        host.settings_store().get().enable_agent_theme_writes,
    )
    .and_then(|()| {
        goat2_host_kit::appearance_theme_set::plan_theme_set(args, &crate::util::now_rfc3339())
    })
    .map_err(rejection_to_surface)
}

#[allow(clippy::result_large_err)]
fn validate_machine_color_set_args(
    host: &Host,
    args: &MachineColorSetInput,
) -> Result<Option<ValidatedMachineColorSet>, SurfaceResult> {
    if let Err(rej) = sanitizer::ensure_agent_theme_writes_enabled(
        host.settings_store().get().enable_agent_theme_writes,
    ) {
        return Err(rejection_to_surface(rej));
    }

    if args.clear == Some(true) {
        return Ok(None);
    }

    let Some(raw_color) = args.color.as_deref() else {
        return Err(rejection_to_surface(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Machine accent color is required unless clear is true.",
            None,
        )));
    };

    let valid_color = match sanitizer::validate_machine_color(raw_color) {
        Ok(c) => c,
        Err(rej) => return Err(rejection_to_surface(rej)),
    };

    let label = match args.label.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.chars().count() > 64
                || trimmed.chars().any(char::is_control)
            {
                return Err(rejection_to_surface(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::CssParseError,
                    "Invalid machine color label.",
                    Some("Label must be 1..=64 printable characters.".to_owned()),
                )));
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };

    Ok(Some(ValidatedMachineColorSet {
        color: valid_color,
        label,
    }))
}

/// Pre-authorization policy and sanitizer validation for appearance writes.
/// Runs BEFORE asking a person for `settings.write` approval or reserving `clientRequestId`.
#[allow(clippy::result_large_err)]
pub fn precheck(host: &Host, path: &str, args: &serde_json::Value) -> Result<(), SurfaceResult> {
    match path {
        "appearance.theme_set" | "theme.set" => {
            let decoded: AppearanceThemeSetInput =
                serde_json::from_value(args.clone()).map_err(|err| {
                    SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!("invalid appearance.theme_set arguments: {err}"),
                        false,
                    )
                })?;
            validate_theme_set_args(host, &decoded).map(|_| ())
        }
        "machine.color_set" => {
            let decoded: MachineColorSetInput =
                serde_json::from_value(args.clone()).map_err(|err| {
                    SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        format!("invalid machine.color_set arguments: {err}"),
                        false,
                    )
                })?;
            validate_machine_color_set_args(host, &decoded).map(|_| ())
        }
        _ => Ok(()),
    }
}

fn serialize_result<T: serde::Serialize>(value: &T) -> SurfaceResult {
    match serde_json::to_value(value) {
        Ok(v) => SurfaceResult::ok(v),
        Err(err) => SurfaceResult::err(
            ErrorCode::Internal,
            "serialization_failed",
            format!("failed to serialize appearance payload: {err}"),
            false,
        ),
    }
}

/// Handles `appearance.theme_read`.
pub async fn theme_read(host: &Host) -> SurfaceResult {
    let enable_agent_theme_writes = host.settings_store().get().enable_agent_theme_writes;
    let client = host.appearance_store().read_client();
    let result = AppearanceThemeReadResult {
        enable_agent_theme_writes,
        active_theme_id: client.theme_id,
        theme_mode: client.theme_mode,
        environment_theme: client.environment_theme,
        machine_color: client.machine_color,
        layout: client.layout,
        theme_review: client.theme_review,
    };
    serialize_result(&result)
}

/// Handles `appearance.theme_set` (and alias `theme.set`), holding the thread's run fence across
/// authorization and the `AppearanceStore` disk write.
pub async fn theme_set(
    host: &Host,
    caller: &Caller,
    args: AppearanceThemeSetInput,
) -> SurfaceResult {
    const PATH: &str = "appearance.theme_set";

    let validated = match validate_theme_set_args(host, &args) {
        Ok(v) => v,
        Err(res) => return res,
    };

    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    // Re-check policy toggle under the held run fence before committing to disk.
    if let Err(rej) = sanitizer::ensure_agent_theme_writes_enabled(
        host.settings_store().get().enable_agent_theme_writes,
    ) {
        return rejection_to_surface(rej);
    }

    let (saved, review) = match host.appearance_store().apply_agent_write(validated.write) {
        Ok(done) => done,
        Err(err) => {
            return SurfaceResult::err(ErrorCode::Internal, "appearance_write_failed", err, false);
        }
    };
    // The host reverts at the deadline unless the person keeps it, with or without open windows.
    host.appearance_store().arm_review_timer();

    serialize_result(&AppearanceThemeSetResult {
        applied: true,
        theme: saved.environment_theme,
        sanitized_css: validated.sanitized_css,
        layout: saved.layout,
        review: Some(review),
    })
}

/// Handles `machine.color_set`, holding the thread's run fence across authorization and the
/// `AppearanceStore` disk write.
pub async fn machine_color_set(
    host: &Host,
    caller: &Caller,
    args: MachineColorSetInput,
) -> SurfaceResult {
    const PATH: &str = "machine.color_set";

    let validated = match validate_machine_color_set_args(host, &args) {
        Ok(v) => v,
        Err(res) => return res,
    };

    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    // Re-check policy toggle under the held run fence before committing to disk.
    if let Err(rej) = sanitizer::ensure_agent_theme_writes_enabled(
        host.settings_store().get().enable_agent_theme_writes,
    ) {
        return rejection_to_surface(rej);
    }

    let Some(valid) = validated else {
        if let Err(err) = host.appearance_store().clear_machine_color() {
            return SurfaceResult::err(ErrorCode::Internal, "appearance_write_failed", err, false);
        }
        return serialize_result(&MachineColorSetResult {
            machine_color: None,
        });
    };

    let record = MachineColorRecord {
        color: Some(valid.color),
        label: valid.label,
        updated_at: Some(crate::util::now_rfc3339()),
    };

    let saved = match host.appearance_store().set_machine_color(record) {
        Ok(saved) => saved,
        Err(err) => {
            return SurfaceResult::err(ErrorCode::Internal, "appearance_write_failed", err, false);
        }
    };

    serialize_result(&MachineColorSetResult {
        machine_color: Some(saved),
    })
}

#[cfg(test)]
mod tests;
