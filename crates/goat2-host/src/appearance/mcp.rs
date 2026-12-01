//! MCP handlers for `appearance.theme_read`, `appearance.theme_set`, and `machine.color_set`.

use goat2_contracts::{
    AppearanceThemeReadResult, AppearanceThemeSetInput, AppearanceThemeSetResult,
    CssSanitizerErrorCode, CssSanitizerRejection, EnvironmentThemeRecord, MachineColorRecord,
    MachineColorSetInput, MachineColorSetResult,
};
use serde_json::json;

use crate::api::{ErrorCode, SurfaceError, SurfaceResult};
use crate::appearance::sanitizer;
use crate::core::Host;

fn rejection_to_surface(rejection: CssSanitizerRejection) -> SurfaceResult {
    let code = match rejection.code {
        CssSanitizerErrorCode::AgentThemeDisabled => ErrorCode::PermissionDenied,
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
    };
    serialize_result(&result)
}

/// Handles `appearance.theme_set`.
pub async fn theme_set(host: &Host, args: AppearanceThemeSetInput) -> SurfaceResult {
    // Policy gate always runs first.
    if let Err(rej) = sanitizer::ensure_agent_theme_writes_enabled(
        host.inner.settings.get().enable_agent_theme_writes,
    ) {
        return rejection_to_surface(rej);
    }

    if args.clear == Some(true) {
        if let Err(err) = host.inner.appearance.clear_environment_theme() {
            return SurfaceResult::err(ErrorCode::Internal, "storage_failed", err, false);
        }
        return serialize_result(&AppearanceThemeSetResult {
            applied: true,
            theme: None,
            sanitized_css: None,
        });
    }

    let raw_id = args.theme_id.as_deref().unwrap_or("environment").trim();
    if raw_id.is_empty()
        || raw_id.len() > 128
        || !raw_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return rejection_to_surface(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Invalid themeId.",
            Some("Use 1..=128 ASCII letters, digits, hyphens, or underscores.".to_owned()),
        ));
    }

    let raw_label = args.label.as_deref().unwrap_or(raw_id).trim();
    if raw_label.is_empty()
        || raw_label.chars().count() > 128
        || raw_label.chars().any(char::is_control)
    {
        return rejection_to_surface(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Invalid theme label.",
            Some("Provide a non-empty label up to 128 characters.".to_owned()),
        ));
    }

    let appearance = args.appearance.as_deref().unwrap_or("dark").trim();
    if appearance != "light" && appearance != "dark" {
        return rejection_to_surface(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Invalid theme appearance.",
            Some("appearance must be \"light\" or \"dark\".".to_owned()),
        ));
    }

    let colors = args.colors.unwrap_or_default();
    if !colors.is_empty()
        && let Err(rej) = sanitizer::validate_theme_colors(&colors)
    {
        return rejection_to_surface(rej);
    }

    if let Some(variants) = &args.variants {
        if let Some(light) = &variants.light
            && let Err(rej) = sanitizer::validate_theme_colors(light)
        {
            return rejection_to_surface(rej);
        }
        if let Some(dark) = &variants.dark
            && let Err(rej) = sanitizer::validate_theme_colors(dark)
        {
            return rejection_to_surface(rej);
        }
    }

    let sanitized_css = match args.css.as_deref() {
        Some(raw_css) if !raw_css.trim().is_empty() => match sanitizer::sanitize_css(raw_css) {
            Ok(clean) => Some(clean),
            Err(rej) => return rejection_to_surface(rej),
        },
        _ => None,
    };

    let record = EnvironmentThemeRecord {
        id: raw_id.to_owned(),
        label: raw_label.to_owned(),
        appearance: appearance.to_owned(),
        colors,
        variants: args.variants,
        css: sanitized_css.clone(),
        updated_at: crate::util::now_rfc3339(),
    };

    let saved = match host.inner.appearance.set_environment_theme(record) {
        Ok(saved) => saved,
        Err(err) => {
            return SurfaceResult::err(ErrorCode::Internal, "storage_failed", err, false);
        }
    };

    serialize_result(&AppearanceThemeSetResult {
        applied: true,
        theme: Some(saved),
        sanitized_css,
    })
}

/// Handles `machine.color_set`.
pub async fn machine_color_set(host: &Host, args: MachineColorSetInput) -> SurfaceResult {
    if let Err(rej) = sanitizer::ensure_agent_theme_writes_enabled(
        host.inner.settings.get().enable_agent_theme_writes,
    ) {
        return rejection_to_surface(rej);
    }

    if args.clear == Some(true) {
        if let Err(err) = host.inner.appearance.clear_machine_color() {
            return SurfaceResult::err(ErrorCode::Internal, "storage_failed", err, false);
        }
        return serialize_result(&MachineColorSetResult {
            machine_color: None,
        });
    }

    let Some(raw_color) = args.color.as_deref() else {
        return rejection_to_surface(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Machine accent color is required unless clear is true.",
            None,
        ));
    };

    let valid_color = match sanitizer::validate_machine_color(raw_color) {
        Ok(c) => c,
        Err(rej) => return rejection_to_surface(rej),
    };

    let label = match args.label.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.chars().count() > 64
                || trimmed.chars().any(char::is_control)
            {
                return rejection_to_surface(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::CssParseError,
                    "Invalid machine color label.",
                    Some("Label must be 1..=64 printable characters.".to_owned()),
                ));
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };

    let record = MachineColorRecord {
        color: Some(valid_color),
        label,
        updated_at: Some(crate::util::now_rfc3339()),
    };

    let saved = match host.inner.appearance.set_machine_color(record) {
        Ok(saved) => saved,
        Err(err) => {
            return SurfaceResult::err(ErrorCode::Internal, "storage_failed", err, false);
        }
    };

    serialize_result(&MachineColorSetResult {
        machine_color: Some(saved),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use goat2_contracts::{AppearanceThemeSetInput, CssSanitizerErrorCode, MachineColorSetInput};

    use crate::api::SurfaceResult;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};

    fn open_test_host() -> (tempfile::TempDir, Host) {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        let host = Host::open(
            opts,
            store,
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        (dir, host)
    }

    #[tokio::test]
    async fn theme_and_machine_color_handlers_enforce_toggle_and_sanitizer() {
        let (_dir, host) = open_test_host();

        // Initially disabled.
        let SurfaceResult::Ok { value: initial, .. } = super::theme_read(&host).await else {
            panic!("expected ok theme_read");
        };
        assert_eq!(initial["enableAgentThemeWrites"], false);

        // theme_set refused with AGENT_THEME_DISABLED when toggle is off.
        let disabled_res = super::theme_set(
            &host,
            AppearanceThemeSetInput {
                theme_id: Some("forest".into()),
                label: Some("Forest".into()),
                appearance: Some("dark".into()),
                colors: None,
                variants: None,
                css: Some(".note { color: #ececec; }".into()),
                clear: None,
                client_request_id: "k-disabled".into(),
            },
        )
        .await;
        let SurfaceResult::Error { error } = disabled_res else {
            panic!("expected disabled error");
        };
        assert_eq!(
            error.reason,
            CssSanitizerErrorCode::AgentThemeDisabled.as_str()
        );

        // machine.color_set also refused with AGENT_THEME_DISABLED when toggle is off.
        let color_disabled = super::machine_color_set(
            &host,
            MachineColorSetInput {
                color: Some("#0169cc".into()),
                label: Some("Blue".into()),
                clear: None,
                client_request_id: "mc-disabled".into(),
            },
        )
        .await;
        let SurfaceResult::Error { error } = color_disabled else {
            panic!("expected disabled error");
        };
        assert_eq!(
            error.reason,
            CssSanitizerErrorCode::AgentThemeDisabled.as_str()
        );

        // Enable agent theme writes.
        host.inner
            .settings
            .update(|s| s.enable_agent_theme_writes = true)
            .unwrap();

        // Low-contrast CSS is rejected with NEEDS_CONTRAST_LOW.
        let low_contrast = super::theme_set(
            &host,
            AppearanceThemeSetInput {
                theme_id: Some("dim".into()),
                label: Some("Dim".into()),
                appearance: Some("light".into()),
                colors: None,
                variants: None,
                css: Some(".card { background: #ffffff; color: #dddddd; }".into()),
                clear: None,
                client_request_id: "k-low".into(),
            },
        )
        .await;
        let SurfaceResult::Error { error } = low_contrast else {
            panic!("expected contrast error");
        };
        assert_eq!(
            error.reason,
            CssSanitizerErrorCode::NeedsContrastLow.as_str()
        );

        // Valid theme persists and is returned by theme_read.
        let applied = super::theme_set(
            &host,
            AppearanceThemeSetInput {
                theme_id: Some("midnight".into()),
                label: Some("Midnight".into()),
                appearance: Some("dark".into()),
                colors: Some(std::collections::BTreeMap::from([
                    ("canvas".into(), "#141414".into()),
                    ("text".into(), "#ececec".into()),
                ])),
                variants: None,
                css: Some(".badge { color: #ececec; background-color: #141414; }".into()),
                clear: None,
                client_request_id: "k-ok".into(),
            },
        )
        .await;
        let SurfaceResult::Ok {
            value: applied_v, ..
        } = applied
        else {
            panic!("expected ok theme_set");
        };
        assert_eq!(applied_v["applied"], true);
        assert_eq!(applied_v["theme"]["id"], "midnight");

        // Machine color persists and is returned by theme_read.
        let mc_ok = super::machine_color_set(
            &host,
            MachineColorSetInput {
                color: Some("#0169cc".into()),
                label: Some("Cobalt".into()),
                clear: None,
                client_request_id: "mc-ok".into(),
            },
        )
        .await;
        let SurfaceResult::Ok { value: mc_v, .. } = mc_ok else {
            panic!("expected ok machine_color_set");
        };
        assert_eq!(mc_v["machineColor"]["color"], "#0169cc");

        let SurfaceResult::Ok { value: after, .. } = super::theme_read(&host).await else {
            panic!("expected ok theme_read");
        };
        assert_eq!(after["enableAgentThemeWrites"], true);
        assert_eq!(after["activeThemeId"], "midnight");
        assert_eq!(after["machineColor"]["color"], "#0169cc");

        // Clear works cleanly.
        let cleared = super::theme_set(
            &host,
            AppearanceThemeSetInput {
                theme_id: None,
                label: None,
                appearance: None,
                colors: None,
                variants: None,
                css: None,
                clear: Some(true),
                client_request_id: "k-clear".into(),
            },
        )
        .await;
        assert!(matches!(cleared, SurfaceResult::Ok { .. }));
        let SurfaceResult::Ok {
            value: final_read, ..
        } = super::theme_read(&host).await
        else {
            panic!("expected ok theme_read");
        };
        assert!(final_read.get("environmentTheme").is_none());
    }
}
