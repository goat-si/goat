//! Static AppError mapping, refusal guidance, macOS secure-input probe and screenshot redaction.

use super::*;

/// Static host guidance keyed by a structured `ScreenRunError.detail` token so guard and
/// validation refusals preserve actionable next steps without ever exposing runtime text.
pub(super) fn static_detail_text(detail: &str) -> Option<(&'static str, &'static str)> {
    match detail {
        "background_tree_unavailable" => Some((
            "The accessibility tree could not be read in the background.",
            "Ask the person to bring the window to the front, then retry app.observe(). If capture is enabled, use app.screenshot() to inspect the window visually.",
        )),
        "accessibility_tree_unsupported" => Some((
            "This window does not support an accessibility tree.",
            "If capture is enabled, use app.screenshot() to inspect the window visually. Otherwise use screen.discover() to check window bounds.",
        )),
        "destructive_shortcut_requires_flag" => Some((
            "This shortcut can quit or switch apps, log out, lock, restart or shut down the machine, or open system controls; nothing was sent.",
            "Retry with { destructive: true } only if the person asked for that action.",
        )),
        "webapp_shim_unsupported" => Some((
            "Web app windows are not supported on the desktop app surface.",
            "Open the site with screen.openTab({ url }) or ask the person.",
        )),
        "type_replace_unsupported" => Some((
            "Use setValue(target, text) to replace a field's whole value; type() inserts at the cursor.",
            "Call setValue(target, text) instead of type(..., { replace: true }).",
        )),
        "clipboard_paste_blocked" => Some((
            "Paste would insert the person's clipboard; nothing was sent.",
            "Insert text with type(text, target) or setValue(target, text); never paste the person's clipboard.",
        )),
        "no_visible_click_bounds" => Some((
            "Target element has no visible click bounds; nothing was sent.",
            "Scroll the element into view with scroll(target, dir) or observe() again.",
        )),
        "table_cell_not_editing" => Some((
            "Target is a name cell in a list or table that is not being edited; nothing was sent.",
            "Press Enter on the cell to start editing, call observe() again, then type into the focused field.",
        )),
        "chat_point_refused" => Some((
            "Pointer coordinates and drag are refused in chat apps because they cannot be checked for a send button.",
            "Call observe() and target elements by number or id instead of coordinates.",
        )),
        "chat_unaddressed_refused" => Some((
            "In chat apps, keys without a target go to whatever has focus, often the message field.",
            if cfg!(target_os = "macos") {
                "Pass an observed target element (number, handle, or { id }) to type() or press(). Return in a macOS Go to Folder sheet needs neither a target nor { send: true }, but only right after observe()."
            } else {
                "Pass an observed target element (number, handle, or { id }) to type() or press()."
            },
        )),
        "chat_send_requires_flag" => Some((
            "This action can send a message in a chat app; nothing was sent.",
            if cfg!(target_os = "macos") {
                "If the person explicitly asked you to send it, call it again with { send: true }; otherwise leave the draft in place. In an Open panel this is the Open button, which attaches the chosen file; Cancel and Go to Folder need no flag."
            } else {
                "If the person explicitly asked you to send it, call it again with { send: true }; otherwise leave the draft in place."
            },
        )),
        "wait_unsupported_key" => Some((
            "waitFor received an unsupported condition key; nothing was sent.",
            "Use only {role?, name?, value?, enabled?, selected?, gone?} or {window} (plus optional timeoutMs).",
        )),
        "wait_expectation_invalid" => Some((
            "Wait for {role?, name?, value?, enabled?, selected?} or {window}.",
            "Pass at least one element selector/state field or window: 'exists' | 'gone' | 'hidden'.",
        )),
        "wait_gone_invalid" => Some((
            "Use gone: true with role or name (name also matches values).",
            "Pass { gone: true, role?, name? } without value, window, enabled, or selected.",
        )),
        "menu_path_invalid" => Some((
            "Name the menu path, such as ['File', 'Open…'].",
            "Pass a non-empty array of menu item strings (1..=16 items).",
        )),
        "window_gone" => Some((
            "That window is closed.",
            "Call screen.discover() and bind an open window.",
        )),
        "outside_manifest" => {
            crate::cua::refusal_routing::static_app_error_text("outside_manifest")
        }
        "automation_not_allowed" => {
            crate::cua::refusal_routing::static_app_error_text("automation_not_allowed")
        }
        "automation_pending" => {
            crate::cua::refusal_routing::static_app_error_text("automation_pending")
        }
        _ => None,
    }
}

/// The static text the port allows for each ScreenRunError code (dynamic detail stays in the
/// host's own log).
pub(super) fn static_text(code: &str) -> (&'static str, &'static str) {
    if let Some(pair) = crate::cua::refusal_routing::static_app_error_text(code) {
        return pair;
    }
    match code {
        "invalid_argument" => (
            "The call's arguments are not valid.",
            "Check the arguments against the screen API and call again.",
        ),
        "stale_reference" => (
            "The target or element is from an older read.",
            "Observe the window again and use the new references.",
        ),
        "target_missing" => (
            "The window or element is gone.",
            "Call screen.discover() and bind a window that exists.",
        ),
        "target_ambiguous" => (
            "More than one window or element matches.",
            "Call screen.discover() and bind by windowId.",
        ),
        "unsupported" => (
            "This is not supported here.",
            "Use another screen method for this step.",
        ),
        "permission_denied" => (
            "OS permission or security policy refused the call.",
            "Check whether an OS TCC permission or explicit user confirmation is required before continuing.",
        ),
        "unknown_outcome" => (
            "The input may have reached the app; its outcome is unknown.",
            "Observe the window before doing anything else; do not resend it unchanged.",
        ),
        "user_interacting" => (
            "A person is using the screen.",
            "Wait until the person is done, then observe and call again.",
        ),
        "user_in_control" => (
            "The person is currently controlling this app from live view.",
            "Wait until the person gives back control, then observe and continue.",
        ),
        "screen_locked" => (
            "The screen is locked.",
            "Ask the person to unlock the screen, then observe and call again.",
        ),
        "stopped_by_person" => (
            "A person stopped computer use.",
            "Wait for the person, then make a new request.",
        ),
        "timeout" | "deadline" => (
            "The call ran out of time.",
            "Observe the window, then call again with fewer steps or a shorter wait.",
        ),
        "unavailable" => (
            "Computer use is temporarily unavailable.",
            "Wait briefly, observe the desktop, and try again.",
        ),
        "not_run" => (
            "An earlier call in this cell failed, so this call did not run.",
            "Observe in a new cell before acting again.",
        ),
        "downstream_failure" => (
            "The desktop driver reported a failure.",
            "Check effectStarted, observe the window, and retry or switch approach.",
        ),
        _ => (
            "The app call did not complete.",
            "Observe the desktop and try again.",
        ),
    }
}

/// Maps a ScreenRunError to the port's static AppError; an effect that may have started stays
/// possibly started (Unknown), never nothing sent.
pub fn app_error(error: &ScreenRunError) -> AppError {
    let effect = if error.effect_started || error.safety.as_ref().is_some_and(|s| s.possible_commit)
    {
        Effect::Unknown
    } else {
        Effect::NotSent
    };
    tracing::debug!(target: "goat2_host::cua::engine", code = error.code, detail = %error.next_step, "app call refused or failed");
    #[cfg(test)]
    eprintln!(
        "app_error: {} | {} | {:?}",
        error.code, error.next_step, error.evidence
    );
    let effective_detail = error.detail.as_deref().or_else(|| {
        (error.code == "unsupported"
            && error
                .evidence
                .iter()
                .any(|ev| ev == "driver:code=bounded_resource_outside_manifest"))
        .then_some("outside_manifest")
    });
    let detail_pair = effective_detail.and_then(|detail| {
        (error.code == crate::cua::save_panel_refusal::SAVE_PANEL_RESTRICTED)
            .then(|| crate::cua::save_panel_refusal::save_panel_sub_reason_text(detail))
            .flatten()
            .or_else(|| static_detail_text(detail))
    });
    let (default_msg, default_next) = static_text(error.code);
    let (message, next_step) = match (error.public_message, detail_pair) {
        (Some(msg), Some((_, detail_next))) => (msg, detail_next),
        (Some(msg), None) => {
            let next = if error.code == "unsupported" && effective_detail.is_none() {
                "Use observe(), observe({after}) or observe({query}) instead."
            } else {
                default_next
            };
            (msg, next)
        }
        (None, Some((detail_msg, detail_next))) => (detail_msg, detail_next),
        (None, None) => (default_msg, default_next),
    };
    let mut out = AppError::new(error.code, message, effect)
        .with_next_step(next_step)
        .with_recovery_action(error.effective_recovery_action().as_str());
    if let Some(refused) = error.refused {
        out = out.with_refused(refused);
    }
    if let Some(detail) = effective_detail.and_then(SafeRefusalCode::parse) {
        out = out.with_detail(detail);
    }
    if !error.candidate_windows.is_empty() {
        out = out.with_candidate_windows(error.candidate_windows.clone());
    }
    out
}

/// A call whose bound target is missing when it is used (the binding went away between the
/// lookup that admitted the call and its use) is refused as not bound instead of panicking.
pub(super) fn not_bound() -> AppError {
    not_sent(
        "stale_reference",
        "The target is not bound on this host.",
        "Bind the window again with screen.app(...).",
    )
}

pub(super) fn not_sent(
    code: &'static str,
    message: &'static str,
    next_step: &'static str,
) -> AppError {
    AppError::new(code, message, Effect::NotSent).with_next_step(next_step)
}

/// G36: the person declined computer use for this run.
pub(super) fn permission_declined() -> AppError {
    not_sent(
        "computer_use_permission_declined",
        "The person declined computer use for this run.",
        "Do not use apps in this run; tell the person what you needed them for.",
    )
}

#[cfg(target_os = "macos")]
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    /// HIToolbox: true while any process has secure event input on (a focused password or other
    /// secure field, or an app's own secure mode).
    fn IsSecureEventInputEnabled() -> u8;
}

/// Whether secure input is on anywhere on this Mac: no picture is taken then (in addition to
/// the driver's own secure_input_active / secure_field refusals), unless D054 partial masking
/// proves the secure input belongs to the non-excluded bound app with valid `redact_rects`.
pub fn secure_input_active() -> bool {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: a read-only query of the window server's state, no arguments.
        unsafe { IsSecureEventInputEnabled() != 0 }
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Returns the PID owning macOS secure event input (`kCGSSessionSecureInputPID`) when reported
/// by `CGSessionCopyCurrentDictionary()`, or `None` when absent/unknown or on non-macOS hosts.
pub fn secure_input_owner_pid() -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::c_void;

        const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
        const K_CF_NUMBER_SINT64_TYPE: isize = 4;

        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGSessionCopyCurrentDictionary() -> *const c_void;
        }
        #[link(name = "CoreFoundation", kind = "framework")]
        unsafe extern "C" {
            fn CFStringCreateWithBytes(
                alloc: *const c_void,
                bytes: *const u8,
                num_bytes: isize,
                encoding: u32,
                is_external_representation: u8,
            ) -> *const c_void;
            fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
            fn CFGetTypeID(cf: *const c_void) -> usize;
            fn CFNumberGetTypeID() -> usize;
            fn CFNumberGetValue(
                number: *const c_void,
                the_type: isize,
                value_ptr: *mut c_void,
            ) -> bool;
            fn CFRelease(cf: *const c_void);
        }

        struct CfGuard(*const c_void);
        impl Drop for CfGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    // SAFETY: `self.0` is an owned non-null CFTypeRef returned by Copy/Create.
                    unsafe { CFRelease(self.0) };
                }
            }
        }

        // SAFETY: read-only WindowServer session query; returned dictionary is released via CfGuard.
        let dict = unsafe { CGSessionCopyCurrentDictionary() };
        if dict.is_null() {
            return None;
        }
        let _dict_guard = CfGuard(dict);
        let key_bytes = b"kCGSSessionSecureInputPID";
        // SAFETY: creating a UTF-8 CFString from a static byte slice; released via CfGuard.
        let key = unsafe {
            CFStringCreateWithBytes(
                std::ptr::null(),
                key_bytes.as_ptr(),
                key_bytes.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
                0,
            )
        };
        if key.is_null() {
            return None;
        }
        let _key_guard = CfGuard(key);
        // SAFETY: both `dict` and `key` are valid non-null CF references.
        let val = unsafe { CFDictionaryGetValue(dict, key) };
        if val.is_null() {
            return None;
        }
        // SAFETY: type-checking `val` before reading it as a CFNumber.
        if unsafe { CFGetTypeID(val) != CFNumberGetTypeID() } {
            return None;
        }
        let mut raw_pid: i64 = 0;
        // SAFETY: `val` is verified as a CFNumber and `raw_pid` matches `K_CF_NUMBER_SINT64_TYPE`.
        let ok = unsafe {
            CFNumberGetValue(
                val,
                K_CF_NUMBER_SINT64_TYPE,
                (&mut raw_pid as *mut i64).cast::<c_void>(),
            )
        };
        if !ok || raw_pid <= 0 {
            return None;
        }
        u32::try_from(raw_pid).ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

pub(super) fn secure_refusal() -> AppError {
    not_sent(
        "secure_input_active",
        "A secure field or secure input mode is active; no picture was taken.",
        "Wait until secure input ends, then call again.",
    )
}

pub(super) fn redaction_failed_refusal(reason: &str) -> AppError {
    tracing::warn!(
        target: "goat2_host::cua::engine",
        reason,
        "refusing screenshot: pixel redaction failed closed"
    );
    let mut err = AppError::new(
        "secure_input_active",
        "redaction_failed: sensitive fields could not be redacted from the screenshot; image dropped.",
        Effect::NotSent,
    )
    .with_next_step(
        "Re-observe the window or wait until sensitive fields are hidden, then try again.",
    );
    if let Some(detail) = SafeRefusalCode::parse("redaction_failed") {
        err = err.with_detail(detail);
    }
    err
}

pub(super) fn screenshot_redact_coord_space(
    metadata: &Value,
    shot_basis: Option<crate::cua::desktop::frames::Rect>,
) -> Option<RedactCoordSpace> {
    let region = metadata.get("region").and_then(Value::as_object);
    let width = region
        .and_then(|r| r.get("width"))
        .and_then(Value::as_f64)
        .or_else(|| shot_basis.map(|b| b.w))?;
    let height = region
        .and_then(|r| r.get("height"))
        .and_then(Value::as_f64)
        .or_else(|| shot_basis.map(|b| b.h))?;
    (width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0).then_some(
        RedactCoordSpace::WindowPoints {
            window_width: width,
            window_height: height,
        },
    )
}

pub(super) fn push_unique_redact_rect(out: &mut Vec<RedactRect>, rect: RedactRect) {
    if rect.is_empty() {
        return;
    }
    let already_present = out.iter().any(|existing| {
        (existing.x - rect.x).abs() < 0.5
            && (existing.y - rect.y).abs() < 0.5
            && (existing.width - rect.width).abs() < 0.5
            && (existing.height - rect.height).abs() < 0.5
    });
    if !already_present {
        out.push(rect);
    }
}

/// Extracts secure-element redaction rects from a screenshot capture reply (`capture == true`),
/// converting screen-absolute `elements[].frame` coordinates into window-local logical points
/// relative to `map["window_bounds"]` / `map["region"]` / `shot_basis`, failing closed via
/// `basis_unknown_with_secure` when the window origin is missing, invalid, or resized.
pub(super) fn extract_capture_reply_secure_state(
    map: &mut Map<String, Value>,
    shot_basis: Option<crate::cua::desktop::frames::Rect>,
) -> (Vec<RedactRect>, bool, bool) {
    let _ = scrub_secure_elements_in_tree(map);
    let focused_secure = has_focused_secure_element(map);
    let mut rects = Vec::new();
    let mut basis_unknown_with_secure = crate::cua::private_mode::has_unbounded_secure_element(map);
    let raw_element_rects = extract_secure_redact_rects(map);
    if !raw_element_rects.is_empty() {
        let origin = map
            .get("window_bounds")
            .and_then(crate::cua::desktop::frames::bounds_of)
            .or_else(|| {
                map.get("region")
                    .and_then(crate::cua::desktop::frames::bounds_of)
            })
            .or(shot_basis);
        let valid_origin = origin.filter(|o| {
            o.x.is_finite()
                && o.y.is_finite()
                && o.w.is_finite()
                && o.h.is_finite()
                && o.w > 0.0
                && o.h > 0.0
        });
        if let Some(orig) = valid_origin {
            if shot_basis
                .is_some_and(|sb| (orig.w - sb.w).abs() > 1.0 || (orig.h - sb.h).abs() > 1.0)
            {
                basis_unknown_with_secure = true;
            } else {
                for r in raw_element_rects {
                    push_unique_redact_rect(
                        &mut rects,
                        RedactRect {
                            x: r.x - orig.x,
                            y: r.y - orig.y,
                            width: r.width,
                            height: r.height,
                        },
                    );
                }
            }
        } else {
            basis_unknown_with_secure = true;
        }
    }
    for existing in extract_existing_redact_rects(map) {
        push_unique_redact_rect(&mut rects, existing);
    }
    (rects, focused_secure, basis_unknown_with_secure)
}

/// Collects window-local secure-element redaction rects (and focused-secure / unknown-basis flags)
/// from the bound window's active observation tree and cached element frames.
pub(super) fn collect_bound_window_secure_state(
    bound: Option<&BoundWindow>,
    shot_basis: Option<crate::cua::desktop::frames::Rect>,
) -> (Vec<RedactRect>, bool, bool) {
    let Some(bound) = bound else {
        return (Vec::new(), false, false);
    };
    let mut rects = Vec::new();
    let mut focused_secure = false;
    let mut basis_unknown_with_secure = false;
    let same_size = |orig: crate::cua::desktop::frames::Rect,
                     shot: crate::cua::desktop::frames::Rect| {
        (orig.w - shot.w).abs() <= 1.0 && (orig.h - shot.h).abs() <= 1.0
    };

    if let Some(kept) = bound.last_tree.as_ref()
        && Some(kept.base.as_str()) == bound.observation_id.as_deref()
    {
        if has_focused_secure_element(&kept.state) {
            focused_secure = true;
        }
        if crate::cua::private_mode::has_unbounded_secure_element(&kept.state) {
            basis_unknown_with_secure = true;
        }
        let raw_rects = extract_secure_redact_rects(&kept.state);
        if !raw_rects.is_empty() {
            let tree_origin = kept
                .state
                .get("window_bounds")
                .and_then(crate::cua::desktop::frames::bounds_of)
                .or(bound.frames_basis)
                .or(shot_basis);
            if let Some(origin) = tree_origin {
                if shot_basis.is_some_and(|sb| !same_size(origin, sb)) {
                    basis_unknown_with_secure = true;
                } else {
                    for r in raw_rects {
                        push_unique_redact_rect(
                            &mut rects,
                            RedactRect {
                                x: r.x - origin.x,
                                y: r.y - origin.y,
                                width: r.width,
                                height: r.height,
                            },
                        );
                    }
                }
            } else {
                basis_unknown_with_secure = true;
            }
        }
    }

    if let (Some(frames), Some(elements)) =
        (bound.frames.as_ref(), bound.elements_by_token.as_ref())
    {
        for (token, placed) in frames.iter() {
            let Some(elem) = elements.get(token) else {
                continue;
            };
            if !is_secure_role_or_subrole(&elem.role, &elem.subrole) {
                continue;
            }
            let origin = placed.window.or(bound.frames_basis).or(shot_basis);
            if let Some(origin) = origin {
                if shot_basis.is_some_and(|sb| !same_size(origin, sb)) {
                    basis_unknown_with_secure = true;
                } else {
                    push_unique_redact_rect(
                        &mut rects,
                        RedactRect {
                            x: placed.frame.x - origin.x,
                            y: placed.frame.y - origin.y,
                            width: placed.frame.w,
                            height: placed.frame.h,
                        },
                    );
                }
            } else {
                basis_unknown_with_secure = true;
            }
        }
    }

    (rects, focused_secure, basis_unknown_with_secure)
}

#[cfg(test)]
mod outside_manifest_tests {
    use super::app_error;
    use crate::cua::desktop::driver_replies::driver_error;
    use crate::cua::refusal_routing::SafeRefusalCode;
    use serde_json::json;

    #[test]
    fn bounded_resource_outside_manifest_surfaces_outside_manifest_guidance() {
        let reply = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "content": [{
                    "type": "text",
                    "text": "protected resource is outside the capability manifest: desktop pid 18752 window 4852380 is outside the capability manifest"
                }],
                "structuredContent": {
                    "disposition": {"delivery": "not_delivered", "retry": "safe"},
                    "refusal": {
                        "code": "bounded_resource_outside_manifest",
                        "message": "protected resource is outside the capability manifest: desktop pid 18752 window 4852380 is outside the capability manifest"
                    },
                    "status": "refused"
                }
            }
        });
        let classified =
            driver_error(&reply, Some("get_window_state"), None).expect("classified refusal");
        assert_eq!(classified.code, "unsupported");
        let surfaced = app_error(&classified);
        assert_eq!(surfaced.code(), "unsupported");
        assert_eq!(
            surfaced.detail().map(SafeRefusalCode::as_str),
            Some("outside_manifest")
        );
        assert_eq!(surfaced.message(), "Outside computer use manifest");
        assert!(
            surfaced
                .next_step()
                .is_some_and(|step| step.contains("manifest")),
            "expected actionable manifest guidance, got {:?}",
            surfaced.next_step()
        );
        assert!(surfaced.nothing_sent());
    }
}
