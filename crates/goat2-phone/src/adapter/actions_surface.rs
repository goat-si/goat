//! Fail-closed sidecar execution for `phone.openUrl` and `phone.clipboard` on
//! [`Goat2PhoneAdapter`].
//!
//! Enforces strict parity with the local command engine:
//! - Live unlocked (`locked == Some(false)`), uncurtained, non-secure foreground observation.
//! - URL scheme validation + fail-closed handler app resolution against protected-app & policy
//!   guards (including `PolicyDecision::RequireHuman`).
//! - Clipboard capability scope intersection, password-field/`is_secure` refusal, taint fence on
//!   both reads and writes, foreground-bound dispatch, post-read TOCTOU curtain/lock/surface
//!   re-verification, and zero plaintext echoing in write receipts or errors.

use super::*;
use crate::guards::{
    ValidatedOpenUrl, goat_link_apps, goat_link_receipt, takes_goat_link, validate_open_url,
};
use crate::protocol::{ClipboardAction, ClipboardCapabilityScope, MAX_CLIPBOARD_BYTES};

pub(super) fn sidecar_refused(method: &'static str, code: &str) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some(code.to_owned()),
        nothing_sent: true,
        detail: json!({ "method": method, "code": code }),
    }
}

/// The app a `resolve_url_handler` answer names.
fn handler_of(answer: Option<&Value>) -> Option<String> {
    let answer = answer?;
    answer
        .get("handlerBundleId")
        .or_else(|| answer.get("bundleId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl Goat2PhoneAdapter {
    /// Captures a lightweight live pre-capture screen context payload (`foregroundBundle`,
    /// `orientation`, `activeWindow`, pixel dimensions) right before a screenshot capture when
    /// backed by a local driver. Sidecar devices skip the extra pre-observe `probe_foreground`
    /// UDS round-trip because the sidecar already returns authoritative pre/post capture
    /// `ScreenContext` inside `observe` (while host fail-closed lock/curtain/mismatch withholding
    /// remains enforced).
    pub async fn probe_pre_capture_context(&self, device_id: &str) -> Option<Value> {
        if self.use_sidecar_for(device_id).await {
            return None;
        }
        self.engine.probe_screen_context(device_id).await
    }

    async fn check_sidecar_bundle_allowed(
        &self,
        device_id: &str,
        bundle: &str,
        method: &'static str,
        is_mutating: bool,
    ) -> Result<(), CommandReceipt> {
        if self.is_protected_app(bundle) {
            return Err(sidecar_refused(method, "hard_denied_app"));
        }
        let platform = self.resolve_device_platform(device_id).await;
        match self.policy_guard.evaluate(&PolicyContext {
            device_id: device_id.to_owned(),
            platform,
            foreground_bundle: Some(bundle.to_owned()),
            allow_control: true,
            method: method.to_owned(),
            is_mutating,
            secret_handle: None,
        }) {
            PolicyDecision::Allow | PolicyDecision::RequireSecret { .. } => Ok(()),
            PolicyDecision::Deny { code, .. } => {
                let err_code = if code == "hard_denied_app" || code == "blocked_bundle" {
                    "hard_denied_app"
                } else {
                    code.as_str()
                };
                Err(sidecar_refused(method, err_code))
            }
            PolicyDecision::RequireHuman { .. } => {
                Err(sidecar_refused(method, "wait_auth_required"))
            }
        }
    }

    /// Runs a LIVE background observation on the sidecar (never reading cached `last_observed`)
    /// and verifies fail-closed that:
    /// - `locked` is explicitly `false` (`None` or `true` fails closed with `device_locked`)
    /// - `secureScreenDetected` is explicitly `false`
    /// - `privacyCurtainActive` is explicitly `false`
    /// - No sensitive surface leak is present
    /// - When `forbid_password_fields` is true: `hasPasswordField` is not `true`/malformed,
    ///   `maskedRegions` is empty, and `elements` is a valid array with zero `isSecure: true` items
    /// - `foregroundBundle` is non-empty and allowed by protected-apps & policy guards.
    ///
    /// With `may_reread` a frame that was only not attested is read once more. The check after a
    /// clipboard read must judge the first frame: whatever covered the app then counts.
    ///
    /// A lock remembered from an earlier read also has to be over (see [super::lock_gate]).
    async fn verify_sidecar_live_surface_clear(
        &self,
        target: &CommandTarget,
        method: &'static str,
        is_mutating: bool,
        forbid_password_fields: bool,
        may_reread: bool,
    ) -> Result<(String, UdsPeerIdentity), CommandReceipt> {
        let look = self.look_for_clear_surface(
            target,
            method,
            is_mutating,
            forbid_password_fields,
            may_reread,
        );
        self.behind_lock_gate(&target.device_id, method, look, |(_, peer)| Some(*peer))
            .await
    }

    async fn look_for_clear_surface(
        &self,
        target: &CommandTarget,
        method: &'static str,
        is_mutating: bool,
        forbid_password_fields: bool,
        may_reread: bool,
    ) -> Result<(String, UdsPeerIdentity), CommandReceipt> {
        let device_id = &target.device_id;
        let look = if may_reread {
            self.background_look(target).await
        } else {
            self.sidecar.observe_background_with_identity(target).await
        };
        if let Err(err) = &look
            && super::lock_gate::error_names_lock(err)
        {
            self.note_error_lock(device_id, err);
            return Err(sidecar_refused(method, "device_locked"));
        }
        let (obs, peer_id) = look.map_err(|err| match err {
            PhoneError::PolicyDenied { code, .. }
                if crate::ios_diagnostics::is_ddi_not_mounted_code(&code) =>
            {
                sidecar_refused(method, &code)
            }
            _ => sidecar_refused(method, "foreground_app_unknown"),
        })?;
        self.note_receipt_lock(device_id, &obs);
        if obs.verdict != CommandVerdict::Confirmed {
            let code = obs
                .error_code
                .as_deref()
                .unwrap_or("foreground_app_unknown");
            return Err(sidecar_refused(method, code));
        }
        if let Some(leak) =
            crate::guards::detect_sensitive_surface_leak(&self.sensitive_denylist, &obs.detail)
        {
            let mut refusal = sidecar_refused(method, leak.code);
            refusal.detail = surface_reread::leak_detail(method, &leak, &obs.detail);
            return Err(refusal);
        }
        if obs.detail.get("locked").and_then(Value::as_bool) != Some(false) {
            return Err(sidecar_refused(method, "device_locked"));
        }
        if obs
            .detail
            .get("secureScreenDetected")
            .and_then(Value::as_bool)
            != Some(false)
        {
            return Err(sidecar_refused(method, "secure_screen_detected"));
        }
        if obs
            .detail
            .get("privacyCurtainActive")
            .and_then(Value::as_bool)
            != Some(false)
        {
            return Err(sidecar_refused(method, "privacy_curtain_active"));
        }
        if forbid_password_fields {
            let pw_val = obs.detail.get("hasPasswordField");
            if pw_val.is_some_and(|v| !v.is_null() && v.as_bool() != Some(false)) {
                return Err(sidecar_refused(method, "secure_screen_detected"));
            }
            if obs
                .detail
                .get("maskedRegions")
                .is_some_and(|v| !v.is_null() && v.as_array().is_none_or(|arr| !arr.is_empty()))
            {
                return Err(sidecar_refused(method, "secure_screen_detected"));
            }
            let Some(elements) = obs.detail.get("elements").and_then(Value::as_array) else {
                return Err(sidecar_refused(method, "secure_screen_detected"));
            };
            let has_secure_el = elements.iter().any(|el| {
                el.get("isSecure").and_then(Value::as_bool) == Some(true)
                    || el.get("is_secure").and_then(Value::as_bool) == Some(true)
            });
            if has_secure_el {
                return Err(sidecar_refused(method, "secure_screen_detected"));
            }
        }
        let Some(fg) = obs
            .detail
            .get("foregroundBundle")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
        else {
            return Err(sidecar_refused(method, "foreground_app_unknown"));
        };
        self.check_sidecar_bundle_allowed(device_id, &fg, method, is_mutating)
            .await?;
        Ok((fg, peer_id))
    }

    /// The apps that may take one of GOAT's own links. The driver's word counts when it can name the
    /// handler. The pinned sidecar has no such call: then the host lists every app that could
    /// get this link. Empty when nobody can tell, or when an app that is not in `apps` could get the link.
    async fn goat_link_handlers(
        &self,
        device_id: &str,
        link: &ValidatedOpenUrl,
        apps: &[&str],
    ) -> Vec<String> {
        let params = json!({ "deviceId": device_id, "url": link.normalized });
        let Ok(answer) = self.sidecar.call_raw("resolve_url_handler", params).await else {
            return Vec::new();
        };
        let found = if answer.ok {
            handler_of(answer.result.as_ref()).into_iter().collect()
        } else if answer
            .error
            .is_some_and(|err| err.code == "method_not_found")
        {
            let tools = self
                .device_tools
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            match tools {
                Some(tools) => tools
                    .link_apps(device_id, &link.normalized)
                    .await
                    .unwrap_or_default(),
                None => Vec::new(),
            }
        } else {
            Vec::new()
        };
        if found.iter().all(|app| takes_goat_link(apps, app)) {
            found
        } else {
            Vec::new()
        }
    }

    /// Executes sidecar `phone.openUrl` fail-closed with URL validation, live surface & lock
    /// check, handler resolution against protected/policy apps, and pre-dispatch curtain check.
    pub(super) async fn execute_sidecar_open_url(
        &self,
        target: &CommandTarget,
        url: String,
        target_bundle_id: Option<String>,
    ) -> CommandReceipt {
        let method = "phone.openUrl";
        let device_id = &target.device_id;
        let policy = self.url_policy();
        let validated = match validate_open_url(&url, &policy) {
            Ok(v) => v,
            Err(err) => return sidecar_refused(method, err.code()),
        };
        if self.is_device_stopped(device_id) {
            return sidecar_refused(method, "emergency_stopped");
        }
        if let Some(refusal) = self.sidecar_wait_auth_refusal(device_id, method) {
            return refusal;
        }
        if self.is_adapter_tainted(device_id) {
            return sidecar_refused(method, "tainted_session");
        }
        if target.control_epoch.is_none() {
            return sidecar_refused(method, "control_locked");
        }
        let curtain_before = self.privacy_curtain.snapshot(device_id);
        if curtain_before.active {
            return sidecar_refused(method, "privacy_curtain_active");
        }
        if target_bundle_id
            .as_deref()
            .is_some_and(|b| !b.trim().is_empty() && !crate::guards::is_exact_bundle_id(b))
        {
            return sidecar_refused(method, "invalid_argument");
        }
        if let Some(bundle) = target_bundle_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Err(refusal) = self
                .check_sidecar_bundle_allowed(device_id, bundle, method, true)
                .await
        {
            return refusal;
        }
        // Resolve the URL handler and fail closed if resolution is unsupported, fails, or resolves to
        // a protected / policy-denied / human-gated app (blocks Universal Link and Android App Link
        // escapes). A GOAT link goes to a GOAT app or nowhere.
        let goat_apps = goat_link_apps(&validated.scheme);
        let handlers = match goat_apps {
            Some(apps) => {
                let steered = target_bundle_id.as_deref().map(str::trim);
                if steered.is_some_and(|app| !app.is_empty() && !takes_goat_link(apps, app)) {
                    return sidecar_refused(method, "url_handler_blocked");
                }
                self.goat_link_handlers(device_id, &validated, apps).await
            }
            None => match self
                .sidecar
                .call_raw(
                    "resolve_url_handler",
                    json!({ "deviceId": device_id, "url": validated.normalized }),
                )
                .await
            {
                Ok(resp) if resp.ok => handler_of(resp.result.as_ref()).into_iter().collect(),
                _ => Vec::new(),
            },
        };
        if handlers.is_empty() {
            return sidecar_refused(method, "url_handler_blocked");
        }
        // With several GOAT builds the phone picks one, so each of them has to be allowed.
        for handler in &handlers {
            if let Err(refusal) = self
                .check_sidecar_bundle_allowed(device_id, handler, method, true)
                .await
            {
                return refusal;
            }
        }

        let (fg_bundle, peer_id) = match self
            .verify_sidecar_live_surface_clear(target, method, true, false, true)
            .await
        {
            Ok(v) => v,
            Err(refusal) => return refusal,
        };
        let curtain_pre_dispatch = self.privacy_curtain.snapshot(device_id);
        if curtain_pre_dispatch.active || curtain_pre_dispatch != curtain_before {
            return sidecar_refused(method, "privacy_curtain_active");
        }

        if !crate::input_budget::has_input_budget() {
            return crate::input_budget::deadline_exceeded_receipt(method);
        }
        let app_link = goat_apps.map(|_| validated.clone());
        let cmd = PhoneCommand::OpenUrl {
            url: validated.normalized,
            target_bundle_id,
        };
        let receipt = match self
            .sidecar
            .act_with_foreground_bound(target, &cmd, Some(&fg_bundle), Some(peer_id))
            .await
        {
            Ok(r) => {
                if r.effect != ActionEffect::NotSent {
                    self.mark_mutated_since_observe(device_id);
                }
                if r.effect.is_tainting() {
                    self.mark_adapter_tainted(device_id);
                }
                r
            }
            Err(err) => {
                self.mark_mutated_since_observe(device_id);
                if matches!(err, PhoneError::Transport(_)) {
                    self.mark_adapter_tainted(device_id);
                }
                sidecar_error_receipt(method, &err, true)
            }
        };
        self.note_sidecar_pause_refusal(device_id, &receipt).await;
        match app_link {
            Some(link) => goat_link_receipt(method, &link, receipt),
            None => receipt,
        }
    }

    /// Executes sidecar `phone.clipboard` fail-closed with capability scoping, live unlocked /
    /// non-secure / non-password-field / non-protected surface verification, taint fence on both
    /// reads and writes, foreground-bound dispatch, post-read TOCTOU verification, and write
    /// plaintext scrubbing.
    pub(super) async fn execute_sidecar_clipboard(
        &self,
        target: &CommandTarget,
        action: ClipboardAction,
        text: Option<String>,
        requested_scope: Option<ClipboardCapabilityScope>,
    ) -> CommandReceipt {
        let method = "phone.clipboard";
        let device_id = &target.device_id;
        let is_write = matches!(action, ClipboardAction::Write);
        let text_len = match action {
            ClipboardAction::Read => {
                if text.is_some() {
                    return sidecar_refused(method, "invalid_argument");
                }
                0
            }
            ClipboardAction::Write => {
                let Some(payload) = text.as_deref() else {
                    return sidecar_refused(method, "invalid_argument");
                };
                if payload.len() > MAX_CLIPBOARD_BYTES || payload.contains('\0') {
                    return sidecar_refused(method, "invalid_argument");
                }
                payload.chars().count()
            }
        };

        let host_scope = self.clipboard_scope();
        let effective = match requested_scope {
            Some(req) => host_scope.intersect(req),
            None => host_scope,
        };
        if !effective.allows(action) {
            return sidecar_refused(method, "clipboard_scope_denied");
        }
        if self.is_device_stopped(device_id) {
            return sidecar_refused(method, "emergency_stopped");
        }
        if let Some(refusal) = self.sidecar_wait_auth_refusal(device_id, method) {
            return refusal;
        }
        if self.is_adapter_tainted(device_id) {
            return sidecar_refused(method, "tainted_session");
        }
        if is_write && target.control_epoch.is_none() {
            return sidecar_refused(method, "control_locked");
        }
        let curtain_before = self.privacy_curtain.snapshot(device_id);
        if curtain_before.active {
            return sidecar_refused(method, "privacy_curtain_active");
        }

        let (fg_bundle, peer_id) = match self
            .verify_sidecar_live_surface_clear(target, method, is_write, true, true)
            .await
        {
            Ok(v) => v,
            Err(refusal) => return refusal,
        };
        let curtain_pre_dispatch = self.privacy_curtain.snapshot(device_id);
        if curtain_pre_dispatch.active || curtain_pre_dispatch != curtain_before {
            return sidecar_refused(method, "privacy_curtain_active");
        }

        if is_write && !crate::input_budget::has_input_budget() {
            return crate::input_budget::deadline_exceeded_receipt(method);
        }
        let cmd = PhoneCommand::Clipboard {
            action,
            text,
            scope: Some(effective),
        };
        let receipt = match self
            .sidecar
            .act_with_foreground_bound(target, &cmd, Some(&fg_bundle), Some(peer_id))
            .await
        {
            Ok(mut r) => {
                if is_write {
                    if r.effect != ActionEffect::NotSent {
                        self.mark_mutated_since_observe(device_id);
                    }
                    if r.effect.is_tainting() {
                        self.mark_adapter_tainted(device_id);
                    }
                    self.note_receipt_lock(device_id, &r);
                    // Scrub any plaintext a sidecar might echo on write.
                    r.detail = if r.verdict == CommandVerdict::Confirmed {
                        json!({
                            "method": method,
                            "action": "write",
                            "textLength": text_len,
                        })
                    } else {
                        json!({
                            "method": method,
                            "action": "write",
                        })
                    };
                    self.note_sidecar_pause_refusal(device_id, &r).await;
                    return r;
                }
                // Post-read TOCTOU fence: re-verify curtain epoch and live unlocked/non-sensitive
                // surface before releasing any clipboard plaintext.
                if r.verdict == CommandVerdict::Confirmed {
                    let curtain_after = self.privacy_curtain.snapshot(device_id);
                    if curtain_after.active || curtain_after != curtain_before {
                        return sidecar_refused(method, "privacy_curtain_active");
                    }
                    if let Err(refusal) = self
                        .verify_sidecar_live_surface_clear(target, method, false, true, false)
                        .await
                    {
                        return refusal;
                    }
                    let curtain_released = self.privacy_curtain.snapshot(device_id);
                    if curtain_released.active || curtain_released != curtain_before {
                        return sidecar_refused(method, "privacy_curtain_active");
                    }
                }
                r
            }
            Err(PhoneError::Unimplemented(_)) => sidecar_refused(method, "clipboard_unsupported"),
            Err(err) => {
                if is_write {
                    let uncertain = matches!(err, PhoneError::Transport(_));
                    if uncertain {
                        self.mark_adapter_tainted(device_id);
                    }
                    // Never forward raw sidecar error text on clipboard write (could echo payload).
                    let r = CommandReceipt {
                        verdict: if uncertain {
                            CommandVerdict::Unverifiable
                        } else {
                            CommandVerdict::Refused
                        },
                        effect: if uncertain {
                            ActionEffect::Unknown
                        } else {
                            ActionEffect::NotSent
                        },
                        snapshot_id: None,
                        error_code: Some(swipe_error_code(&err).to_owned()),
                        nothing_sent: !uncertain,
                        detail: json!({
                            "method": method,
                            "action": "write",
                        }),
                    };
                    self.note_sidecar_pause_refusal(device_id, &r).await;
                    return r;
                }
                sidecar_error_receipt(method, &err, false)
            }
        };
        self.note_sidecar_pause_refusal(device_id, &receipt).await;
        receipt
    }
}

#[cfg(all(test, unix))]
#[path = "actions_surface_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "goat_links_tests.rs"]
mod goat_links_tests;
