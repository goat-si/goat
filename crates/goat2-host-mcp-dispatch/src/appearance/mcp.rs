//! MCP handlers for `appearance.theme_read`, `appearance.theme_set`, and `machine.color_set`.

use goat2_contracts::{
    AppearanceRestylingGuide, AppearanceThemeReadResult, AppearanceThemeSetInput,
    AppearanceThemeSetResult, CssSanitizerErrorCode, CssSanitizerRejection, MachineColorRecord,
    MachineColorSetInput, MachineColorSetResult, ThemeCssPage,
};
use serde_json::json;

use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult};
use crate::appearance::{css_guard, sanitizer};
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
    // The tokenizer first: it sees the CSS as sent, before anything is taken out of it.
    .and_then(|()| {
        args.css
            .as_deref()
            .map_or(Ok(()), css_guard::refuse_remote_loads)
    })
    .and_then(|()| {
        goat2_host_kit::appearance_theme_set::plan_theme_set(args, &crate::util::now_rfc3339())
    })
    .and_then(|plan| {
        plan.sanitized_css
            .as_deref()
            .map_or(Ok(()), css_guard::refuse_remote_loads)?;
        Ok(plan)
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

/// Most JSON bytes of theme CSS in one answer: a page fits the smallest result cap
/// ([crate::mcp::outbound::ANTIGRAVITY_MCP_RESULT_MAX_BYTES]) with room for the rest.
const CSS_PAGE_BYTES: usize = 6_000;

/// The CSS from a byte on, as much as fits one answer. None when the offset is past the end or inside a character.
fn css_page(css: &str, offset: u32) -> Option<ThemeCssPage> {
    let start = offset as usize;
    let rest = css
        .get(start..)
        .filter(|_| start == 0 || start < css.len())?;
    let mut size = 0;
    let end = rest
        .char_indices()
        .find(|(_, c)| {
            size += match c {
                '"' | '\\' | '\n' | '\r' | '\t' => 2,
                c if c.is_control() => 6,
                c => c.len_utf8(),
            };
            size > CSS_PAGE_BYTES
        })
        .map_or(rest.len(), |(at, _)| at);
    let next = start + end;
    Some(ThemeCssPage {
        offset,
        total_bytes: css.len() as u32,
        text: rest[..end].to_owned(),
        next_offset: (next < css.len()).then_some(next as u32),
    })
}

/// Handles `appearance.theme_read`: the look and the restyling guide, or with `cssOffset` one page of CSS.
pub async fn theme_read(host: &Host, css_offset: Option<u32>) -> SurfaceResult {
    let enable_agent_theme_writes = host.settings_store().get().enable_agent_theme_writes;
    let client = host.appearance_store().read_client();
    let mut theme = client.environment_theme;
    let css = theme
        .as_ref()
        .and_then(|t| t.css.clone())
        .unwrap_or_default();
    if let Some(offset) = css_offset {
        let Some(page) = css_page(&css, offset) else {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                format!(
                    "cssOffset must come from cssPage.nextOffset; the CSS has {} bytes",
                    css.len()
                ),
                false,
            );
        };
        return serialize_result(&AppearanceThemeReadResult {
            enable_agent_theme_writes,
            active_theme_id: client.theme_id,
            theme_mode: client.theme_mode,
            environment_theme: None,
            machine_color: None,
            layout: None,
            theme_review: None,
            css_page: Some(page),
            guide: None,
        });
    }
    // Short CSS stays in the theme; longer CSS comes in pages.
    let css_page = css_page(&css, 0).filter(|page| page.next_offset.is_some());
    if css_page.is_some()
        && let Some(theme) = &mut theme
    {
        theme.css = None;
    }
    serialize_result(&AppearanceThemeReadResult {
        enable_agent_theme_writes,
        active_theme_id: client.theme_id,
        theme_mode: client.theme_mode,
        environment_theme: theme,
        machine_color: client.machine_color,
        layout: client.layout,
        theme_review: client.theme_review,
        css_page,
        guide: Some(AppearanceRestylingGuide::current()),
    })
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

    // Long CSS is not sent back, twice at that; theme_read pages it.
    let mut theme = saved.environment_theme;
    let mut sanitized_css = validated.sanitized_css;
    if sanitized_css
        .as_ref()
        .is_some_and(|css| css.len() > CSS_PAGE_BYTES)
    {
        sanitized_css = None;
        if let Some(theme) = &mut theme {
            theme.css = None;
        }
    }
    serialize_result(&AppearanceThemeSetResult {
        applied: true,
        theme,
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
