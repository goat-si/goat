//! The one `WaitFor` / `WaitGone` loop, shared by [`crate::Goat2PhoneAdapter`] (sidecar and in-process
//! devices) and the in-process [`crate::CommandEngine`].
//!
//! A wait only observes: it never sends input, so every outcome it reports is
//! [`ActionEffect::NotSent`] or a confirmed observation. Rules:
//! - Each poll is bounded by the wait's own deadline, so a hung observation cannot outlive it.
//! - The privacy curtain is read before and after every observation; the observation is used only
//!   when both snapshots are inactive with equal epochs ([`CurtainSnapshot`]). Otherwise the wait
//!   stops with `privacy_curtain_active` and the observation is discarded.
//! - `WaitFor` confirms on any observation that positively shows the text. `WaitGone` confirms only
//!   on a complete observation (an elements array that was not malformed and is not empty, and an
//!   explicit `false` for `locked`, `secureScreenDetected` and `privacyCurtainActive`) without it.
//! - Values of `isSecure` elements never match.

use std::future::Future;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;
use unicode_normalization::UnicodeNormalization;

use crate::guards::CurtainSnapshot;
use crate::protocol::{ActionEffect, CommandReceipt, CommandVerdict, SnapshotId};

/// Pauses between the observations of one wait: short at first, since most text shows up soon after
/// the action that brings it, then the last one for the rest of the wait.
pub(crate) const WAIT_POLL_RAMP: [Duration; 4] = [
    Duration::from_millis(50),
    Duration::from_millis(75),
    Duration::from_millis(125),
    Duration::from_millis(250),
];

/// The pause after the polls-th observation (counted from one).
fn wait_poll_pause(polls: u64) -> Duration {
    let step = usize::try_from(polls.saturating_sub(1)).unwrap_or(usize::MAX);
    WAIT_POLL_RAMP[step.min(WAIT_POLL_RAMP.len() - 1)]
}
/// Longest wait one command may ask for.
pub(crate) const MAX_WAIT_TIMEOUT_MS: u64 = 60_000;
/// Longest text a wait may look for, in characters.
pub(crate) const MAX_WAIT_TEXT_CHARS: usize = 256;

/// Whether the wait ends when the text shows up or when it is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitMode {
    Appear,
    Gone,
}

/// Polls `observe` until `needle` appears (`WaitMode::Appear`) or is gone (`WaitMode::Gone`), or
/// `timeout_ms` passes. `curtain` reads the device's privacy curtain atomically with its epoch.
pub(crate) async fn wait_for_text<O, OF, C>(
    method: &'static str,
    needle: &str,
    mode: WaitMode,
    timeout_ms: u64,
    mut observe: O,
    curtain: C,
) -> CommandReceipt
where
    O: FnMut() -> OF,
    OF: Future<Output = CommandReceipt>,
    C: Fn() -> CurtainSnapshot,
{
    let needle = needle.trim();
    if needle.is_empty() || needle.chars().count() > MAX_WAIT_TEXT_CHARS {
        return refused(
            "invalid_argument",
            json!({ "method": method, "reason": "wait text must be 1..=256 characters" }),
        );
    }
    if timeout_ms == 0 || timeout_ms > MAX_WAIT_TIMEOUT_MS {
        return refused(
            "invalid_argument",
            json!({ "method": method, "reason": "timeoutMs must be 1..=60000" }),
        );
    }
    let wanted = fold(needle);
    let started = Instant::now();
    let deadline = started + Duration::from_millis(timeout_ms);
    let mut polls: u64 = 0;
    // Whether the last poll left the screen state unknown (no complete observation).
    let mut inconclusive: bool;
    // Whether the wait saw an unresolved retryable transient curtain that has not yet cleared
    // onto an explicitly security-clear observation.
    let mut saw_unresolved_transient_curtain = false;
    // Whether the wait saw an unresolved transient window-transition refusal (such as
    // `window_offscreen_transition`) that has not yet settled onto a clear frame.
    let mut saw_unresolved_transition_code: Option<&'static str> = None;
    loop {
        let before = curtain();
        if before.active {
            return curtain_refusal(method);
        }
        let Ok(mut receipt) = tokio::time::timeout_at(deadline, observe()).await else {
            // The observation did not finish before the deadline; nothing is known about it.
            inconclusive = true;
            break;
        };
        let after = curtain();
        if after.active || after != before {
            return curtain_refusal(method);
        }
        polls += 1;
        crate::refusal::normalize_policy_denied_receipt(&mut receipt);
        match receipt.verdict {
            CommandVerdict::Confirmed => {
                match classify_wait_security(&receipt.detail) {
                    WaitSecurityState::HardCurtain => {
                        return curtain_refusal(method);
                    }
                    WaitSecurityState::RetryableTransientCurtain => {
                        saw_unresolved_transient_curtain = true;
                        inconclusive = true;
                    }
                    WaitSecurityState::NotClear => {
                        // Missing/null flags or locked without curtain: never search or clear a
                        // prior unresolved transient curtain.
                        inconclusive = true;
                    }
                    WaitSecurityState::Clear => {
                        saw_unresolved_transient_curtain = false;
                        saw_unresolved_transition_code = None;
                        let complete = observation_complete(&receipt.detail);
                        let hit = find_text(&receipt.detail, &wanted);
                        let elapsed_ms =
                            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                        match (mode, hit) {
                            (WaitMode::Appear, Some(ref_id)) => {
                                let mut detail = json!({
                                    "method": method,
                                    "matched": true,
                                    "elapsedMs": elapsed_ms,
                                    "polls": polls,
                                });
                                if let Some(ref_id) = ref_id {
                                    detail["refId"] = json!(ref_id);
                                }
                                if let Some(snapshot) = &receipt.snapshot_id {
                                    detail["snapshotId"] = json!(snapshot.as_str());
                                }
                                return confirmed(receipt.snapshot_id, detail);
                            }
                            (WaitMode::Gone, None) if complete => {
                                let mut detail = json!({
                                    "method": method,
                                    "gone": true,
                                    "elapsedMs": elapsed_ms,
                                    "polls": polls,
                                });
                                if let Some(snapshot) = &receipt.snapshot_id {
                                    detail["snapshotId"] = json!(snapshot.as_str());
                                }
                                return confirmed(receipt.snapshot_id, detail);
                            }
                            _ => inconclusive = !complete,
                        }
                    }
                }
            }
            // Transient mid-animation window transitions (`window_offscreen_transition`,
            // `window_not_ready`) may resolve on a later poll; every other refusal stops at once.
            CommandVerdict::Refused => {
                if let Some(code) = receipt
                    .error_code
                    .as_deref()
                    .and_then(transient_transition_code_static)
                {
                    saw_unresolved_transition_code = Some(code);
                    inconclusive = true;
                } else {
                    let mut out = receipt;
                    out.effect = ActionEffect::NotSent;
                    out.nothing_sent = true;
                    out.detail = json!({
                        "method": method,
                        "observeCode": out.error_code.clone(),
                        "polls": polls,
                    });
                    return out;
                }
            }
            CommandVerdict::Unverifiable => inconclusive = true,
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        tokio::time::sleep_until((now + wait_poll_pause(polls)).min(deadline)).await;
        if Instant::now() >= deadline {
            break;
        }
    }
    if saw_unresolved_transient_curtain {
        return curtain_refusal(method);
    }
    if let Some(code) = saw_unresolved_transition_code {
        return refused(
            code,
            json!({ "method": method, "timeoutMs": timeout_ms, "polls": polls }),
        );
    }
    let code = if inconclusive && mode == WaitMode::Gone {
        "wait_inconclusive"
    } else {
        "wait_timeout"
    };
    refused(
        code,
        json!({ "method": method, "timeoutMs": timeout_ms, "polls": polls }),
    )
}

pub(crate) const HARD_SECURITY_BANNERS: &[&str] = &[
    "emergency_stopped",
    "device_locked",
    "lock_state_unknown",
    "wait_auth_pending",
    "secure_pin_keypad_detected",
    "security_verification_failed_closed",
    "media_capture_failed_closed",
    "flag_secure_window",
    "biometric_prompt_detected",
    "hard_denied_app",
];

pub(crate) const HARD_SECURITY_SIGNAL_KEYS: &[&str] = &[
    "flag_secure",
    "flagSecure",
    "window_flag_secure",
    "windowFlagSecure",
    "s1WindowManagerFlagSecure",
    "s1_window_manager_flag_secure",
    "s1DexWindowSecure",
    "s1_dex_window_secure",
    "s2KeyguardOrBiometric",
    "s2_keyguard_or_biometric",
    "s3OmittedPasswordNode",
    "s3_omitted_password_node",
    "s4BlackFrameWhileDisplayOn",
    "s4_black_frame_while_display_on",
    "customPinKeypad",
    "custom_pin_keypad",
    "tierBMaskUnresolvable",
    "tier_b_mask_unresolvable",
    "keyguard",
    "keyguard_active",
    "keyguardActive",
    "biometric",
    "biometric_window",
    "biometricWindow",
    "password",
    "has_password_field",
    "hasPasswordField",
    "blocked_bundle",
    "blockedBundle",
    "secure_pin_keypad",
    "securePinKeypad",
    "locked",
    "device_locked",
    "deviceLocked",
    "hard_security",
    "hardSecurity",
];

fn transient_transition_code_static(code: &str) -> Option<&'static str> {
    match code {
        "window_offscreen_transition" => Some("window_offscreen_transition"),
        "window_not_ready" => Some("window_not_ready"),
        _ => None,
    }
}

/// Checks whether `curtainSignals.platform` provides explicit, complete proof that an Android
/// mid-transition curtain fired ONLY because of a transient accessibility scan / foreground
/// bracket transition (`s3SecurityScanIncomplete` or `s1ForegroundBracketMismatch`), with every
/// Android S1/S2/S3/S4 hard security signal explicitly `false` and `s1DexSecureWindowPackages`
/// explicitly empty. Any missing, null, non-bool, or `true` hard signal fails closed (`false`).
fn is_android_scan_transition_signal_strict(detail: &Value) -> bool {
    let Some(platform) = detail
        .get("curtainSignals")
        .and_then(|s| s.get("platform"))
        .and_then(Value::as_object)
    else {
        return false;
    };
    for key in [
        "s1WindowManagerFlagSecure",
        "s1DexWindowSecure",
        "s2KeyguardOrBiometric",
        "s3OmittedPasswordNode",
        "s4BlackFrameWhileDisplayOn",
    ] {
        if platform.get(key) != Some(&Value::Bool(false)) {
            return false;
        }
    }
    let Some(secure_pkgs) = platform
        .get("s1DexSecureWindowPackages")
        .and_then(Value::as_array)
    else {
        return false;
    };
    if !secure_pkgs.is_empty() {
        return false;
    }
    if platform.get("locked") != Some(&Value::Bool(false)) {
        return false;
    }
    let scan_incomplete = platform.get("s3SecurityScanIncomplete") == Some(&Value::Bool(true))
        || platform
            .get("reason")
            .and_then(Value::as_str)
            .is_some_and(|r| r.eq_ignore_ascii_case("security_scan_incomplete"));
    let bracket_mismatch = platform.get("s1ForegroundBracketMismatch") == Some(&Value::Bool(true));
    scan_incomplete || bracket_mismatch
}

/// Returns `true` ONLY when `detail` represents a retryable transient mid-transition curtain
/// (never a hard security curtain, lock screen, FLAG_SECURE, biometric, password field, or
/// malformed metadata). A frame returning `true` here must NEVER be accepted as clear or settled;
/// it only permits bounded retries / wait polling until an explicitly clear, attested frame lands.
pub(crate) fn is_retryable_transition_curtain(detail: &Value) -> bool {
    classify_wait_security(detail) == WaitSecurityState::RetryableTransientCurtain
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitSecurityState {
    Clear,
    NotClear,
    RetryableTransientCurtain,
    HardCurtain,
}

fn optional_bool_strict(detail: &Value, key: &str) -> Result<Option<bool>, ()> {
    match detail.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(()),
    }
}

fn has_hard_security_banner_strict(detail: &Value) -> Result<bool, ()> {
    match detail.get("banners") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Array(items)) => {
            for item in items {
                let Some(banner) = item.as_str() else {
                    return Err(());
                };
                if HARD_SECURITY_BANNERS
                    .iter()
                    .any(|hard| banner.eq_ignore_ascii_case(hard))
                {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Some(_) => Err(()),
    }
}

fn inspect_curtain_signals_strict(detail: &Value) -> Result<(bool, Option<bool>), ()> {
    let Some(signals_val) = detail.get("curtainSignals") else {
        return Ok((false, None));
    };
    if signals_val.is_null() {
        return Ok((false, None));
    }
    let Some(signals) = signals_val.as_object() else {
        return Err(());
    };
    let mut hard_signal = false;
    let check_map = |map: &serde_json::Map<String, Value>| -> Result<bool, ()> {
        for &key in HARD_SECURITY_SIGNAL_KEYS {
            if let Some(val) = map.get(key) {
                match val {
                    Value::Null => {}
                    Value::Bool(false) => {}
                    Value::Bool(true) => return Ok(true),
                    _ => return Err(()),
                }
            }
        }
        Ok(false)
    };
    if check_map(signals)? {
        hard_signal = true;
    }
    let mut platform_transient = None;
    if let Some(platform_val) = signals.get("platform")
        && !platform_val.is_null()
    {
        let Some(platform_map) = platform_val.as_object() else {
            return Err(());
        };
        if check_map(platform_map)? {
            hard_signal = true;
        }
        for key in ["s1DexSecureWindowPackages", "s1_dex_secure_window_packages"] {
            if let Some(val) = platform_map.get(key) {
                match val {
                    Value::Null => {}
                    Value::Array(items) if items.is_empty() => {}
                    Value::Array(_) => hard_signal = true,
                    _ => return Err(()),
                }
            }
        }
        for key in ["transient_transition", "transientTransition"] {
            if let Some(val) = platform_map.get(key)
                && !val.is_null()
            {
                let Some(b) = val.as_bool() else {
                    return Err(());
                };
                platform_transient = Some(b);
            }
        }
    }
    Ok((hard_signal, platform_transient))
}

fn classify_wait_security(detail: &Value) -> WaitSecurityState {
    let Ok(curtain_flag) = optional_bool_strict(detail, "privacyCurtainActive") else {
        return WaitSecurityState::HardCurtain;
    };
    let Ok(secure_flag) = optional_bool_strict(detail, "secureScreenDetected") else {
        return WaitSecurityState::HardCurtain;
    };
    let Ok(locked_flag) = optional_bool_strict(detail, "locked") else {
        return WaitSecurityState::HardCurtain;
    };
    let Ok(transient_flag) = optional_bool_strict(detail, "transientTransition") else {
        return WaitSecurityState::HardCurtain;
    };
    let Ok(has_password_flag) = optional_bool_strict(detail, "hasPasswordField") else {
        return WaitSecurityState::HardCurtain;
    };
    let Ok(surface_attested_flag) = optional_bool_strict(detail, "surfaceAttested") else {
        return WaitSecurityState::HardCurtain;
    };
    let Ok(surface_attested_snake) = optional_bool_strict(detail, "surface_attested") else {
        return WaitSecurityState::HardCurtain;
    };
    if surface_attested_flag.is_some()
        && surface_attested_snake.is_some()
        && surface_attested_flag != surface_attested_snake
    {
        return WaitSecurityState::HardCurtain;
    }
    let Ok(hard_banner) = has_hard_security_banner_strict(detail) else {
        return WaitSecurityState::HardCurtain;
    };
    let Ok((hard_signal, platform_transient)) = inspect_curtain_signals_strict(detail) else {
        return WaitSecurityState::HardCurtain;
    };

    if hard_banner || hard_signal {
        return WaitSecurityState::HardCurtain;
    }
    let explicit_transient = transient_flag == Some(true) && platform_transient != Some(false);
    let android_scan_transition = is_android_scan_transition_signal_strict(detail);
    let retryable_transition = (explicit_transient || android_scan_transition)
        && locked_flag == Some(false)
        && has_password_flag != Some(true);

    if curtain_flag == Some(true) || secure_flag == Some(true) {
        return if retryable_transition {
            WaitSecurityState::RetryableTransientCurtain
        } else {
            WaitSecurityState::HardCurtain
        };
    }

    let surface_unattested =
        surface_attested_flag == Some(false) || surface_attested_snake == Some(false);
    if surface_unattested {
        return if retryable_transition {
            WaitSecurityState::RetryableTransientCurtain
        } else {
            WaitSecurityState::NotClear
        };
    }

    if locked_flag == Some(false) && secure_flag == Some(false) && curtain_flag == Some(false) {
        WaitSecurityState::Clear
    } else {
        WaitSecurityState::NotClear
    }
}

/// Returns `true` ONLY when a `phone.waitStable` receipt or observation frame provides explicit,
/// well-formed evidence that the device is unlocked and free of any privacy curtain, secure
/// screen, hard security banner, or hard security signal. Missing, `null`, or malformed security
/// flags fail closed (`false`).
pub fn wait_stable_receipt_is_clear(detail: &Value) -> bool {
    let Ok(curtain_flag) = optional_bool_strict(detail, "privacyCurtainActive") else {
        return false;
    };
    let Ok(secure_flag) = optional_bool_strict(detail, "secureScreenDetected") else {
        return false;
    };
    let Ok(locked_flag) = optional_bool_strict(detail, "locked") else {
        return false;
    };
    let Ok(hard_banner) = has_hard_security_banner_strict(detail) else {
        return false;
    };
    let Ok((hard_signal, _)) = inspect_curtain_signals_strict(detail) else {
        return false;
    };
    locked_flag == Some(false)
        && secure_flag == Some(false)
        && curtain_flag == Some(false)
        && !hard_banner
        && !hard_signal
}

/// Fail-closed predicate for `phone.waitStable` receipts and observation frames: returns `true`
/// unless the detail carries explicit clear security evidence (`!wait_stable_receipt_is_clear`).
pub fn wait_stable_receipt_is_curtained(detail: &Value) -> bool {
    !wait_stable_receipt_is_clear(detail)
}

/// Polls `observe` until explicitly clear observations show one unchanged layout for at least
/// `stable_ms`, or `timeout_ms` passes. Rules:
/// - Every frame must pass the host-curtain epoch check and [`wait_stable_receipt_is_clear`]. A
///   locked, secure, curtained or otherwise unclear frame restarts the window; a hard curtain or an
///   explicit lock ends the wait at once.
/// - A layout's window starts when the observation that first returned it began, so that
///   observation's latency counts toward `stable_ms` and a window as long as the whole wait
///   (`stable_ms == timeout_ms`) can be met.
/// - A frame without comparable elements ([`wait_stable_fingerprint`] returns `None`: blank,
///   loading, video-only or malformed) shows nothing that could change, so it restarts the window.
/// - At the deadline the wait settles when the layout's window reaches `stable_ms` by then, it was
///   seen on at least two frames, its last frame is fresh (no older than one poll interval plus that
///   frame's own observation time, so an observation hung for longer than the last one took cannot
///   stand in for the end of the window) and the host curtain did not change after that frame.
///   The window counts from the start of the first observation, so it can overstate the layout's
///   age by at most that observation's latency: the same sampling tolerance as between two frames.
pub(crate) async fn wait_until_stable<O, OF, C>(
    method: &'static str,
    stable_ms: u64,
    timeout_ms: u64,
    mut observe: O,
    curtain: C,
) -> CommandReceipt
where
    O: FnMut() -> OF,
    OF: Future<Output = CommandReceipt>,
    C: Fn() -> CurtainSnapshot,
{
    if stable_ms == 0
        || timeout_ms == 0
        || stable_ms > timeout_ms
        || timeout_ms > MAX_WAIT_TIMEOUT_MS
    {
        return refused(
            "invalid_argument",
            json!({ "method": method, "reason": "stableMs must be 1..=timeoutMs and timeoutMs must be 1..=60000" }),
        );
    }
    let mut poll_started = Instant::now();
    let started = poll_started;
    let deadline = started + Duration::from_millis(timeout_ms);
    let stable = Duration::from_millis(stable_ms);
    let poll_interval = Duration::from_millis(stable_ms.clamp(25, 100));
    let mut polls: u64 = 0;
    let mut run: Option<StableRun> = None;
    let mut elementless_polls: u64 = 0;
    let mut saw_unresolved_transient_curtain = false;
    // Frames without explicit clear security flags since the last clear one: a wait that ends on
    // them never had evidence the screen was readable, so it reports the curtain, not a timeout.
    let mut saw_unresolved_not_clear = false;
    let mut saw_unresolved_transition_code: Option<&'static str> = None;
    // Why the frames since the last clear one were not attested.
    let mut unattested: Option<Value> = None;
    loop {
        let before = curtain();
        if before.active {
            return curtain_refusal(method);
        }
        let Ok(mut receipt) = tokio::time::timeout_at(deadline, observe()).await else {
            break;
        };
        let after = curtain();
        if after.active || after != before {
            return curtain_refusal(method);
        }
        polls += 1;
        crate::refusal::normalize_policy_denied_receipt(&mut receipt);
        let now = Instant::now();
        let latency = now.saturating_duration_since(poll_started);
        match receipt.verdict {
            CommandVerdict::Confirmed => match classify_wait_security(&receipt.detail) {
                WaitSecurityState::HardCurtain => return curtain_refusal(method),
                WaitSecurityState::RetryableTransientCurtain => {
                    run = None;
                    saw_unresolved_transient_curtain = true;
                }
                WaitSecurityState::NotClear => {
                    if receipt.detail.get("locked").and_then(Value::as_bool) == Some(true) {
                        return curtain_refusal(method);
                    }
                    run = None;
                    saw_unresolved_not_clear = true;
                }
                WaitSecurityState::Clear => {
                    saw_unresolved_transient_curtain = false;
                    saw_unresolved_not_clear = false;
                    saw_unresolved_transition_code = None;
                    unattested = None;
                    match wait_stable_fingerprint(&receipt.detail) {
                        None => {
                            run = None;
                            elementless_polls += 1;
                        }
                        Some(fingerprint) => {
                            let current = match run.take() {
                                Some(prev) if prev.fingerprint == fingerprint => StableRun {
                                    frames: prev.frames + 1,
                                    last_seen: now,
                                    last_latency: latency,
                                    snapshot_id: receipt.snapshot_id.clone(),
                                    curtain: after,
                                    ..prev
                                },
                                _ => StableRun {
                                    fingerprint,
                                    since: poll_started,
                                    frames: 1,
                                    last_seen: now,
                                    last_latency: latency,
                                    snapshot_id: receipt.snapshot_id.clone(),
                                    curtain: after,
                                },
                            };
                            if current.frames >= 2
                                && now.saturating_duration_since(current.since) >= stable
                            {
                                return stable_settled(method, stable_ms, started, polls, current);
                            }
                            run = Some(current);
                        }
                    }
                }
            },
            CommandVerdict::Refused => {
                if let Some(code) = receipt
                    .error_code
                    .as_deref()
                    .and_then(transient_transition_code_static)
                {
                    run = None;
                    saw_unresolved_transition_code = Some(code);
                } else if is_rereadable_refusal(&receipt) {
                    run = None;
                    unattested = Some(receipt.detail);
                } else {
                    let mut out = receipt;
                    out.effect = ActionEffect::NotSent;
                    out.nothing_sent = true;
                    let mut detail = json!({
                        "method": method,
                        "observeCode": out.error_code.clone(),
                        "polls": polls,
                    });
                    copy_surface_cause(&out.detail, &mut detail);
                    out.detail = detail;
                    return out;
                }
            }
            CommandVerdict::Unverifiable => run = None,
        }
        if now >= deadline {
            break;
        }
        tokio::time::sleep_until((now + poll_interval).min(deadline)).await;
        poll_started = Instant::now();
        if poll_started >= deadline {
            break;
        }
    }
    if saw_unresolved_transient_curtain || saw_unresolved_not_clear {
        return curtain_refusal(method);
    }
    if let Some(frame) = unattested {
        let mut detail = json!({ "method": method, "stableMs": stable_ms, "timeoutMs": timeout_ms, "polls": polls });
        copy_surface_cause(&frame, &mut detail);
        return refused("surface_metadata_invalid", detail);
    }
    if let Some(code) = saw_unresolved_transition_code {
        return refused(
            code,
            json!({ "method": method, "stableMs": stable_ms, "timeoutMs": timeout_ms, "polls": polls }),
        );
    }
    if let Some(run) = run
        && run.frames >= 2
        && deadline.saturating_duration_since(run.since) >= stable
        && deadline.saturating_duration_since(run.last_seen) <= poll_interval + run.last_latency
    {
        let now_curtain = curtain();
        if now_curtain.active || now_curtain != run.curtain {
            return curtain_refusal(method);
        }
        return stable_settled(method, stable_ms, started, polls, run);
    }
    let mut detail =
        json!({ "method": method, "stableMs": stable_ms, "timeoutMs": timeout_ms, "polls": polls });
    if elementless_polls > 0 {
        detail["elementlessPolls"] = json!(elementless_polls);
    }
    refused("wait_timeout", detail)
}

/// Set on a refused frame of a wait when only its attestation was missing.
pub(crate) const REREADABLE_KEY: &str = "surfaceRereadable";

fn copy_surface_cause(frame: &Value, detail: &mut Value) {
    if frame.get("surfaceCause").is_none() {
        return;
    }
    for key in ["reason", "surfaceCause", "surfaceField"] {
        if let Some(value) = frame.get(key) {
            detail[key] = value.clone();
        }
    }
}

/// The refusal of a frame that the next read may correct.
fn is_rereadable_refusal(receipt: &CommandReceipt) -> bool {
    receipt.error_code.as_deref() == Some("surface_metadata_invalid")
        && receipt.detail.get(REREADABLE_KEY) == Some(&Value::Bool(true))
}

/// One layout seen on consecutive clear frames of a [`wait_until_stable`] wait.
struct StableRun {
    fingerprint: Vec<String>,
    /// When the observation that first returned this layout began.
    since: Instant,
    frames: u64,
    /// When the latest frame with this layout came back.
    last_seen: Instant,
    /// How long the observation of the latest frame took.
    last_latency: Duration,
    snapshot_id: Option<SnapshotId>,
    /// The host curtain read right after the latest frame.
    curtain: CurtainSnapshot,
}

fn stable_settled(
    method: &'static str,
    stable_ms: u64,
    started: Instant,
    polls: u64,
    run: StableRun,
) -> CommandReceipt {
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let mut detail = json!({
        "method": method,
        "settled": true,
        "stableMs": stable_ms,
        "elapsedMs": elapsed_ms,
        "polls": polls,
        "clearFrames": run.frames,
        "locked": false,
        "secureScreenDetected": false,
        "privacyCurtainActive": false,
    });
    if let Some(snapshot) = &run.snapshot_id {
        detail["snapshotId"] = json!(snapshot.as_str());
    }
    confirmed(run.snapshot_id, detail)
}

/// Roles that move or tick on their own while the screen's content stays put.
const WAIT_STABLE_CHROME_ROLES: &[&str] = &[
    "status_bar",
    "scroll_bar",
    "scroll_indicator",
    "activity_indicator",
    "progress_indicator",
];

/// The layout of one frame: foreground app, orientation, and each content element's role, label,
/// text, value (never a secure element's) and rounded bounds. `None` when the frame has nothing to
/// compare: no `elements` array,
/// an `elementsMalformed` tree, or no element beyond chrome (a blank, loading or video-only
/// screen). Two such frames can show different screens, so they never count as the same layout.
fn wait_stable_fingerprint(detail: &Value) -> Option<Vec<String>> {
    if detail.get("elementsMalformed").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let items = detail.get("elements")?.as_array()?;
    let fg = detail
        .get("foregroundBundle")
        .and_then(Value::as_str)
        .unwrap_or("");
    let orient = detail
        .get("orientation")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut parts = vec![format!("meta|{fg}|{orient}")];
    for item in items.iter().filter(|item| item.is_object()) {
        let role = item.get("role").and_then(Value::as_str).unwrap_or("");
        if WAIT_STABLE_CHROME_ROLES.contains(&role) {
            continue;
        }
        let label = item.get("label").and_then(Value::as_str).unwrap_or("");
        let text = item.get("text").and_then(Value::as_str).unwrap_or("");
        let secure = item
            .get("isSecure")
            .or_else(|| item.get("is_secure"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let value = if secure {
            String::new()
        } else {
            item.get("value")
                .filter(|v| !v.is_null())
                .map(Value::to_string)
                .unwrap_or_default()
        };
        let bounds = item.get("bounds");
        let q = |key: &str| {
            bounds
                .and_then(|b| b.get(key))
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .map(|v| v.round() as i64)
                .unwrap_or(0)
        };
        parts.push(format!(
            "el|{role}|{label}|{text}|{value}|{}|{}|{}|{}",
            q("x"),
            q("y"),
            q("width"),
            q("height")
        ));
    }
    (parts.len() > 1).then_some(parts)
}

/// True when the observation can prove absence: a real, non-empty elements array and an explicit
/// `false` for every flag that hides part of the screen. Every element must be an object with a
/// string `label` or `text`, and each searched field it carries (`label`, `text`, `value`) must be a
/// string or null; anything else (a null element, a bare value, no text field, a number where text
/// belongs) leaves part of the screen unread, so the observation cannot prove anything is gone.
pub(crate) fn observation_complete(detail: &Value) -> bool {
    let flag_false = |key: &str| detail.get(key).and_then(Value::as_bool) == Some(false);
    detail.get("elementsMalformed").and_then(Value::as_bool) != Some(true)
        && detail
            .get("elements")
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty() && items.iter().all(element_readable))
        && flag_false("locked")
        && flag_false("secureScreenDetected")
        && flag_false("privacyCurtainActive")
}

fn element_readable(item: &Value) -> bool {
    item.as_object().is_some_and(|fields| {
        let field_ok = |key: &str| fields.get(key).is_none_or(|v| v.is_string() || v.is_null());
        field_ok("label")
            && field_ok("text")
            && field_ok("value")
            && ["label", "text"]
                .iter()
                .any(|key| fields.get(*key).is_some_and(Value::is_string))
    })
}

/// Canonical (NFC) and lowercased, so composed and decomposed spellings of the same text (Korean
/// Hangul syllables and jamo, accented Latin) compare equal.
fn fold(text: &str) -> String {
    text.nfc().collect::<String>().to_lowercase()
}

/// Finds the first element whose label or (non-secure) value contains `wanted` (already
/// folded). Returns its `@eN` ref when the element carries one.
fn find_text(detail: &Value, wanted: &str) -> Option<Option<String>> {
    let items = detail.get("elements")?.as_array()?;
    for item in items {
        let secure = item
            .get("isSecure")
            .or_else(|| item.get("is_secure"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut texts = vec![item.get("label"), item.get("text")];
        if !secure {
            texts.push(item.get("value"));
        }
        let hit = texts
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|text| fold(text).contains(wanted));
        if hit {
            let ref_id = item
                .get("elementRef")
                .and_then(|r| r.get("refId"))
                .or_else(|| item.get("refId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            return Some(ref_id);
        }
    }
    None
}

fn confirmed(snapshot_id: Option<SnapshotId>, detail: Value) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Confirmed,
        effect: ActionEffect::Done,
        snapshot_id,
        error_code: None,
        nothing_sent: false,
        detail,
    }
}

fn refused(code: &str, detail: Value) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some(code.to_owned()),
        nothing_sent: true,
        detail,
    }
}

fn curtain_refusal(method: &'static str) -> CommandReceipt {
    refused(
        "privacy_curtain_active",
        json!({ "method": method, "reason": "privacy curtain active or changed during the wait" }),
    )
}
