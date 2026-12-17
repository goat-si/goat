//! Driver readiness checks, batch scope identity and driver wedge classification.

use super::*;

pub(super) fn is_valid_driver_executable(path: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    true
}

/// Readiness for a typed platform preflight block ([crate::cua::permissions::linux_session_gate]
/// or [crate::cua::permissions::PlatformPreflightDiagnostics::blocking_code]): the code itself,
/// with its own next step.
pub(super) fn platform_preflight_not_ready(code: Option<&'static str>) -> Option<AppReadiness> {
    let code = code?;
    if let Some(next_step) = crate::cua::permissions::windows_preflight_next_step(code) {
        return Some(AppReadiness::NotReady {
            code: if code == "windows_uia_helper_missing" {
                crate::cua::driver_setup::DRIVER_MISSING_CODE
            } else {
                "computer_use_unavailable"
            },
            next_step,
        });
    }
    Some(AppReadiness::NotReady {
        code,
        next_step: crate::cua::permissions::linux_preflight_next_step(code),
    })
}

/// Evaluates cross-OS (non-macOS) readiness from the resolved executable path and live
/// `permissions::probe_platform_preflight` diagnostics, failing closed on missing/invalid
/// executables (answering with `missing`'s platform-specific next step) or any blocking
/// preflight condition.
pub(super) fn evaluate_non_macos_readiness(
    executable: Option<&std::path::Path>,
    preflight: &crate::cua::permissions::PlatformPreflightDiagnostics,
    missing: crate::cua::driver_setup::DriverMissingCause,
) -> AppReadiness {
    if !executable.is_some_and(is_valid_driver_executable) {
        return AppReadiness::NotReady {
            code: crate::cua::driver_setup::DRIVER_MISSING_CODE,
            next_step: missing.next_step(),
        };
    }
    if preflight.has_blocking() {
        if let Some(ready) = platform_preflight_not_ready(preflight.blocking_code) {
            return ready;
        }
        let missing_uia = preflight
            .blocking_issues
            .iter()
            .any(|issue| issue.contains("cua-driver-uia.exe"));
        return if missing_uia {
            AppReadiness::NotReady {
                code: "computer_use_driver_missing",
                next_step: "Reinstall a complete GOAT 2 build so the Windows UI Automation helper sits beside the driver, then make a new request.",
            }
        } else {
            AppReadiness::NotReady {
                code: "computer_use_unavailable",
                next_step: "Start GOAT 2 inside an interactive desktop session with display access configured, then make a new request.",
            }
        };
    }
    AppReadiness::Ready
}

/// Validates an app identity string for `goat-cu` `BatchScope::parse` (`app_scope.apps`):
/// either a canonical absolute POSIX/Windows executable path or a bundle/package ID without
/// path separators or whitespace.
pub(super) fn is_valid_batch_scope_identity(text: &str) -> bool {
    if text.is_empty() || text.trim() != text {
        return false;
    }
    if let Some(rest) = text.strip_prefix('/') {
        return !rest.is_empty()
            && !rest.ends_with('/')
            && rest
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..");
    }
    let bytes = text.as_bytes();
    let is_windows_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    let is_windows_unc = text.starts_with("\\\\") && text.len() > 2;
    if is_windows_drive || is_windows_unc {
        let rest = if is_windows_drive {
            &text[3..]
        } else {
            &text[2..]
        };
        return !rest.is_empty()
            && !rest.ends_with(['\\', '/'])
            && rest
                .split(['\\', '/'])
                .all(|part| !part.is_empty() && part != "." && part != "..");
    }
    !text.contains(['/', '\\']) && !text.chars().any(char::is_whitespace)
}

/// Classification of driver envelopes that indicate the driver process or its internal input lock
/// may be wedged (`BUG 1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DriverWedgeKind {
    /// Normal response (healthy or ordinary non-wedge refusal).
    None,
    /// Driver timed out or reported an unrecoverable internal stall/wedge — recycle immediately on
    /// the next call without replaying any possibly-committed mutation.
    Immediate,
    /// Cross-process `desktop-input.lock` contention (`desktop_busy`) — recycle once consecutive
    /// mutating calls keep hitting it (reads bypass the lock and never clear the counter).
    LockContended,
}

pub(super) fn is_immediate_wedge_code(code: &str) -> bool {
    matches!(
        code,
        "ax_perform_timeout"
            | "ax_timeout"
            | "step_timeout"
            | "time_budget"
            | "step_join_failed"
            | "tool_call_timeout"
            | "lock_timeout"
            | "capture_backend_stalled"
    )
}

pub(super) fn classify_wedge_code(code: &str) -> DriverWedgeKind {
    if is_immediate_wedge_code(code) {
        DriverWedgeKind::Immediate
    } else if matches!(code, "desktop_busy" | "input_busy") {
        DriverWedgeKind::LockContended
    } else {
        DriverWedgeKind::None
    }
}

pub(super) fn merge_wedge_kind(a: DriverWedgeKind, b: DriverWedgeKind) -> DriverWedgeKind {
    match (a, b) {
        (DriverWedgeKind::Immediate, _) | (_, DriverWedgeKind::Immediate) => {
            DriverWedgeKind::Immediate
        }
        (DriverWedgeKind::LockContended, _) | (_, DriverWedgeKind::LockContended) => {
            DriverWedgeKind::LockContended
        }
        _ => DriverWedgeKind::None,
    }
}

pub(super) fn driver_envelope_wedge_kind(envelope: &Value) -> DriverWedgeKind {
    if is_driver_call_timed_out(envelope) {
        return DriverWedgeKind::Immediate;
    }
    let mut kind = DriverWedgeKind::None;
    let is_error = envelope.get("error").is_some()
        || envelope.pointer("/result/isError") == Some(&Value::Bool(true));
    if !is_error {
        return DriverWedgeKind::None;
    }
    for container in [
        envelope.pointer("/result/structuredContent"),
        envelope.pointer("/error/data"),
        envelope.get("error"),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(code) = container.get("code").and_then(Value::as_str) {
            kind = merge_wedge_kind(kind, classify_wedge_code(code));
        }
        if let Some(code) = container
            .get("refusal")
            .and_then(|r| r.get("code"))
            .and_then(Value::as_str)
        {
            kind = merge_wedge_kind(kind, classify_wedge_code(code));
        }
        if let Some(steps) = container.get("steps").and_then(Value::as_array) {
            for step in steps {
                if let Some(code) = step.get("code").and_then(Value::as_str) {
                    kind = merge_wedge_kind(kind, classify_wedge_code(code));
                }
            }
        }
    }
    if kind != DriverWedgeKind::Immediate
        && crate::cua::driver_outcome::capture_stalled(&envelope.to_string())
    {
        return DriverWedgeKind::Immediate;
    }
    kind
}

pub(super) fn obj_has_possible_commit_signal(obj: &Map<String, Value>) -> bool {
    obj.get("possible_commit") == Some(&Value::Bool(true))
        || obj.get("possibleCommit") == Some(&Value::Bool(true))
        || obj
            .get("safety")
            .and_then(|s| s.get("possibleCommit"))
            .and_then(Value::as_bool)
            == Some(true)
}

pub(super) fn is_pre_dispatch_step_refusal_code(code: &str) -> bool {
    matches!(
        code,
        "desktop_busy"
            | "desktop_lease_unavailable"
            | "window_geometry_changed"
            | "capture_frame_mismatch"
            | "capture_not_found"
            | "capture_expired"
            | "capture_generation_mismatch"
            | "capture_target_mismatch"
            | "capture_action_refused"
    ) || crate::cua::action_outcome::PRE_DISPATCH_CODES.contains(&code)
}

/// Keys that `cua-driver` `batch_tools::rewrite_step` (`0.73.1-goat.6`) silently rewrites from
/// `press_key` into `type_text`, which breaks `press_key` semantics on non-text targets (e.g.
/// Calculator buttons) and conflicts with `type_text`'s `additionalProperties: false` schema.
pub(super) fn is_run_steps_rewritten_press_key(key: &str) -> bool {
    const SHIFTED_SYMBOLS: &str = "*+@#$%^&!?_~:|<>(){}\"";
    const SYMBOL_KEY_NAMES: &[&str] = &[
        "asterisk",
        "star",
        "plus",
        "at",
        "hash",
        "numbersign",
        "pound",
        "dollar",
        "percent",
        "caret",
        "ampersand",
        "exclamation",
        "exclam",
        "question",
        "questionmark",
        "underscore",
        "tilde",
        "colon",
        "pipe",
        "bar",
        "less",
        "lessthan",
        "greater",
        "greaterthan",
        "parenleft",
        "leftparen",
        "parenright",
        "rightparen",
        "braceleft",
        "braceright",
        "quotedbl",
        "doublequote",
    ];
    let trimmed = key.trim();
    if trimmed.chars().count() == 1 && SHIFTED_SYMBOLS.contains(trimmed) {
        return true;
    }
    let lowered: String = trimmed
        .chars()
        .filter(|c| !matches!(c, '_' | '-' | ' '))
        .flat_map(char::to_lowercase)
        .collect();
    SYMBOL_KEY_NAMES.contains(&lowered.as_str())
}
