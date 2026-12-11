//! MCP handlers for `appearance.theme_read`, `appearance.theme_set`, and `machine.color_set`.

use goat2_contracts::{
    AppearanceThemeReadResult, AppearanceThemeSetInput, AppearanceThemeSetResult,
    CssSanitizerErrorCode, CssSanitizerRejection, EnvironmentThemeRecord, MachineColorRecord,
    MachineColorSetInput, MachineColorSetResult,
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

/// What a validated `appearance.theme_set` call changes.
struct ValidatedAppearanceWrite {
    /// `Some(Some)` publish, `Some(None)` clear, `None` leave the environment theme.
    theme: Option<Option<ValidatedThemeSet>>,
    /// `Some` replaces the layout (empty = defaults).
    layout: Option<goat2_contracts::AppearanceLayoutSlots>,
}

struct ValidatedThemeSet {
    id: String,
    label: String,
    appearance: String,
    colors: goat2_contracts::AppearanceThemeColors,
    variants: Option<goat2_contracts::EnvironmentThemeVariants>,
    sanitized_css: Option<String>,
}

struct ValidatedMachineColorSet {
    color: String,
    label: Option<String>,
}

#[allow(clippy::result_large_err)]
fn validate_theme_set_args(
    host: &Host,
    args: &AppearanceThemeSetInput,
) -> Result<ValidatedAppearanceWrite, SurfaceResult> {
    // Policy gate always runs first.
    if let Err(rej) = sanitizer::ensure_agent_theme_writes_enabled(
        host.inner.settings.get().enable_agent_theme_writes,
    ) {
        return Err(rejection_to_surface(rej));
    }

    if args.clear == Some(true) {
        // Clear is the default look: no environment theme and no layout.
        return Ok(ValidatedAppearanceWrite {
            theme: Some(None),
            layout: Some(goat2_contracts::AppearanceLayoutSlots::default()),
        });
    }

    if let Some(layout) = &args.layout
        && let Err(rej) = goat2_host_kit::appearance_layout::validate_layout(layout)
    {
        return Err(rejection_to_surface(rej));
    }
    let touches_theme = args.theme_id.is_some()
        || args.label.is_some()
        || args.appearance.is_some()
        || args.colors.is_some()
        || args.variants.is_some()
        || args.css.is_some();
    if !touches_theme && args.layout.is_some() {
        // Layout only: the colors on screen (whatever palette is active) stay as they are.
        return Ok(ValidatedAppearanceWrite {
            theme: None,
            layout: args.layout.clone(),
        });
    }
    let theme = validate_theme_fields(args)?;
    Ok(ValidatedAppearanceWrite {
        theme: Some(Some(theme)),
        layout: args.layout.clone(),
    })
}

// discipline-allow: suppression-reason SurfaceResult is the handler error shape, as for the validators above
#[allow(clippy::result_large_err)]
fn validate_theme_fields(
    args: &AppearanceThemeSetInput,
) -> Result<ValidatedThemeSet, SurfaceResult> {
    let raw_id = args.theme_id.as_deref().unwrap_or("environment").trim();
    if raw_id.is_empty()
        || raw_id.len() > 128
        || !raw_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(rejection_to_surface(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Invalid themeId.",
            Some("Use 1..=128 ASCII letters, digits, hyphens, or underscores.".to_owned()),
        )));
    }

    let raw_label = args.label.as_deref().unwrap_or(raw_id).trim();
    if raw_label.is_empty()
        || raw_label.chars().count() > 128
        || raw_label.chars().any(char::is_control)
    {
        return Err(rejection_to_surface(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Invalid theme label.",
            Some("Provide a non-empty label up to 128 characters.".to_owned()),
        )));
    }

    let appearance = args.appearance.as_deref().unwrap_or("dark").trim();
    if appearance != "light" && appearance != "dark" {
        return Err(rejection_to_surface(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Invalid theme appearance.",
            Some("appearance must be \"light\" or \"dark\".".to_owned()),
        )));
    }

    let colors = args.colors.clone().unwrap_or_default();
    if !colors.is_empty()
        && let Err(rej) = sanitizer::validate_theme_colors(&colors)
    {
        return Err(rejection_to_surface(rej));
    }

    if let Some(variants) = &args.variants {
        if let Some(light) = &variants.light
            && let Err(rej) = sanitizer::validate_theme_colors(light)
        {
            return Err(rejection_to_surface(rej));
        }
        if let Some(dark) = &variants.dark
            && let Err(rej) = sanitizer::validate_theme_colors(dark)
        {
            return Err(rejection_to_surface(rej));
        }
    }

    let sanitized_css = match args.css.as_deref() {
        Some(raw_css) if !raw_css.trim().is_empty() => match sanitizer::sanitize_css(raw_css) {
            Ok(clean) => Some(clean),
            Err(rej) => return Err(rejection_to_surface(rej)),
        },
        _ => None,
    };

    Ok(ValidatedThemeSet {
        id: raw_id.to_owned(),
        label: raw_label.to_owned(),
        appearance: appearance.to_owned(),
        colors,
        variants: args.variants.clone(),
        sanitized_css,
    })
}

#[allow(clippy::result_large_err)]
fn validate_machine_color_set_args(
    host: &Host,
    args: &MachineColorSetInput,
) -> Result<Option<ValidatedMachineColorSet>, SurfaceResult> {
    if let Err(rej) = sanitizer::ensure_agent_theme_writes_enabled(
        host.inner.settings.get().enable_agent_theme_writes,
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
    let enable_agent_theme_writes = host.inner.settings.get().enable_agent_theme_writes;
    let client = host.inner.appearance.read_client();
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
        host.inner.settings.get().enable_agent_theme_writes,
    ) {
        return rejection_to_surface(rej);
    }

    let now = crate::util::now_rfc3339();
    let mut sanitized_css = None;
    let theme = validated.theme.map(|theme| {
        theme.map(|valid| {
            sanitized_css = valid.sanitized_css.clone();
            EnvironmentThemeRecord {
                id: valid.id,
                label: valid.label,
                appearance: valid.appearance,
                colors: valid.colors,
                variants: valid.variants,
                css: valid.sanitized_css,
                updated_at: now.clone(),
            }
        })
    });
    let write = goat2_host_kit::appearance_review::AgentAppearanceWrite {
        theme,
        layout: validated.layout,
    };
    let (saved, review) = match host.inner.appearance.apply_agent_write(write) {
        Ok(done) => done,
        Err(err) => {
            return SurfaceResult::err(ErrorCode::Internal, "appearance_write_failed", err, false);
        }
    };
    // The host reverts at the deadline unless the person keeps it, with or without open windows.
    host.inner.appearance.arm_review_timer();

    serialize_result(&AppearanceThemeSetResult {
        applied: true,
        theme: saved.environment_theme,
        sanitized_css,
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
        host.inner.settings.get().enable_agent_theme_writes,
    ) {
        return rejection_to_surface(rej);
    }

    let Some(valid) = validated else {
        if let Err(err) = host.inner.appearance.clear_machine_color() {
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

    let saved = match host.inner.appearance.set_machine_color(record) {
        Ok(saved) => saved,
        Err(err) => {
            return SurfaceResult::err(ErrorCode::Internal, "appearance_write_failed", err, false);
        }
    };

    serialize_result(&MachineColorSetResult {
        machine_color: Some(saved),
    })
}
