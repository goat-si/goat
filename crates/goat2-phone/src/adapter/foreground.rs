//! Live foreground verification and capability negotiation on [`Goat2PhoneAdapter`],
//! including the fast `probe_foreground` path and graceful `observe_background` fallback.

use super::home_escape::{
    FailedRead, ForegroundUnread, escape_eligible_error, foreground_unread_refusal,
    is_accessibility_busy, is_unreadable_foreground_code,
};
use super::live_evidence::{LiveEvidence, curtain_is_unreadable_tree, reports_curtain};
use super::*;
use crate::guards::{
    detail_has_attested_surface_metadata, detect_sensitive_surface_leak,
    detect_sensitive_surface_leak_excluding_unattested,
};
use std::time::{Duration, Instant};

/// Maximum age of an unmutated, attested cached observation that may satisfy host pre-dispatch
/// screening when the sidecar advertises atomic `foregroundBinding` and enforces
/// `expectedForegroundBundle` on dispatch.
pub(super) const FRESH_OBSERVATION_FAST_PATH_TTL: Duration = Duration::from_millis(1500);

/// What the check of the live foreground app before an input has to cover.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ForegroundCheck {
    pub(super) require_fresh_secure_boxes: bool,
    /// A single Home press may leave an app that cannot be read (see [super::home_escape]).
    pub(super) allow_unlocked_home_escape: bool,
    /// A Home press leaves whatever app is in front, so it may be another one than the caller last
    /// saw. That app is screened like any other.
    pub(super) leaves_app: bool,
    /// Look at the phone even when a fresh observation would do.
    pub(super) live_only: bool,
}

impl Goat2PhoneAdapter {
    pub(crate) async fn sidecar_capabilities_with_peer(
        &self,
    ) -> (SidecarCapabilities, Option<UdsPeerIdentity>) {
        let Ok(pre_key) = self.sidecar.instance_key().await else {
            *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return (SidecarCapabilities::default(), None);
        };
        if let Some((cached_key, cached_caps)) = self
            .sidecar_caps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            && *cached_key == pre_key
        {
            return (*cached_caps, Some(cached_key.peer_identity()));
        }
        match self.sidecar.probe_capabilities_with_identity().await {
            Ok((probed, probe_peer)) => match self.sidecar.instance_key().await {
                Ok(post_key) if pre_key.matches_probe_and_post(probe_peer, &post_key) => {
                    let peer = post_key.peer_identity();
                    *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some((post_key, probed));
                    (probed, Some(peer))
                }
                _ => {
                    *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    (SidecarCapabilities::default(), None)
                }
            },
            Err(PhoneError::Unimplemented(_)) => {
                let caps = SidecarCapabilities::default();
                if let Ok(post_key) = self.sidecar.instance_key().await {
                    #[cfg(unix)]
                    let stable = pre_key.socket_path == post_key.socket_path
                        && pre_key.socket_dev == post_key.socket_dev
                        && pre_key.socket_ino == post_key.socket_ino;
                    #[cfg(not(unix))]
                    let stable = pre_key.socket_path == post_key.socket_path;
                    if stable {
                        let peer = post_key.peer_identity();
                        *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some((post_key, caps));
                        return (caps, Some(peer));
                    }
                    *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
                } else {
                    *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
                }
                (caps, None)
            }
            Err(_) => {
                *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
                (SidecarCapabilities::default(), None)
            }
        }
    }

    pub(super) async fn sidecar_capabilities(&self) -> SidecarCapabilities {
        self.sidecar_capabilities_with_peer().await.0
    }

    /// Merges live security fields from an internal `background: true` foreground probe into
    /// `last_observed`. The caller's active `snapshot_id` and `cover_elements` stay intact.
    fn merge_background_probe_into_cache(
        &self,
        device_id: &str,
        mut probe: CachedObservationGuard,
        allow_fg_update: bool,
    ) {
        let mut cache = self.last_observed.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = cache.get_mut(device_id) {
            // A read that names no app is not evidence the app changed: keep the one we know, so a
            // denied app seen earlier still guards a later Home escape (#6367).
            if allow_fg_update && probe.foreground_bundle.is_some() {
                existing.foreground_bundle = probe.foreground_bundle;
            }
            if probe.locked.is_some() {
                existing.locked = probe.locked;
            }
            existing.secure_screen_detected = probe.secure_screen_detected;
            if probe.secure_boxes_complete {
                existing.secure_boxes = probe.secure_boxes;
                existing.secure_boxes_complete = true;
            } else {
                for b in probe.secure_boxes {
                    if !existing.secure_boxes.contains(&b) {
                        existing.secure_boxes.push(b);
                    }
                }
                existing.secure_boxes_complete = false;
            }
            if probe.platform.is_some() {
                existing.platform = probe.platform;
            }
            if probe.orientation.is_some() {
                existing.orientation = probe.orientation;
            }
            if probe.os_version.is_some() {
                existing.os_version = probe.os_version;
            }
            existing.surface_screened = probe.surface_screened;
            existing.foreground_verified_at = Some(Instant::now());
        } else {
            probe.snapshot_id = None;
            probe.cover_elements = None;
            probe.foreground_verified_at = Some(Instant::now());
            cache.insert(device_id.to_owned(), probe);
        }
    }

    /// Refreshes live foreground bundle state from the sidecar and evaluates `policy_guard`
    /// fail-closed before dispatching any mutating sidecar command.
    pub(super) async fn verify_sidecar_mutation_foreground(
        &self,
        target: &CommandTarget,
        method: &str,
        open_app_bundle: Option<&str>,
        require_fresh_secure_boxes: bool,
    ) -> Result<VerifiedSidecarForeground, CommandReceipt> {
        self.verify_sidecar_mutation_foreground_inner(
            target,
            method,
            open_app_bundle,
            ForegroundCheck {
                require_fresh_secure_boxes,
                ..ForegroundCheck::default()
            },
        )
        .await
    }

    /// [Self::verify_sidecar_mutation_foreground] with every option of the check. A lock remembered
    /// from an earlier read also has to be over (see [super::lock_gate]).
    pub(super) async fn verify_sidecar_mutation_foreground_inner(
        &self,
        target: &CommandTarget,
        method: &str,
        open_app_bundle: Option<&str>,
        check: ForegroundCheck,
    ) -> Result<VerifiedSidecarForeground, CommandReceipt> {
        let screened = self.screen_mutation_foreground(target, method, open_app_bundle, check);
        self.behind_lock_gate(&target.device_id, method, screened, |fg| fg.expected_peer)
            .await
    }

    async fn screen_mutation_foreground(
        &self,
        target: &CommandTarget,
        method: &str,
        open_app_bundle: Option<&str>,
        check: ForegroundCheck,
    ) -> Result<VerifiedSidecarForeground, CommandReceipt> {
        let ForegroundCheck {
            require_fresh_secure_boxes,
            allow_unlocked_home_escape,
            leaves_app,
            live_only,
        } = check;
        let device_id = &target.device_id;
        let refused = |code: &str, reason: &str| CommandReceipt {
            verdict: CommandVerdict::Refused,
            effect: ActionEffect::NotSent,
            snapshot_id: None,
            error_code: Some(code.to_owned()),
            nothing_sent: true,
            detail: json!({ "method": method, "reason": reason }),
        };
        let leaked = |leak: &crate::guards::SensitiveSurfaceLeak, detail: &Value| CommandReceipt {
            detail: surface_reread::leak_detail(method, leak, detail),
            ..refused(leak.code, leak.reason)
        };
        if let Some(bundle) = open_app_bundle {
            // The denylist matches bundle IDs, so a display name would pass it unseen.
            if !crate::guards::is_exact_bundle_id(bundle) {
                return Err(refused(
                    "invalid_argument",
                    crate::guards::BUNDLE_ID_REQUIRED,
                ));
            }
            let platform = self.resolve_device_platform(device_id).await;
            if let PolicyDecision::Deny { code, reason } =
                self.policy_guard.evaluate(&PolicyContext {
                    device_id: device_id.clone(),
                    platform,
                    foreground_bundle: Some(bundle.to_owned()),
                    allow_control: true,
                    method: method.to_owned(),
                    is_mutating: true,
                    secret_handle: None,
                })
            {
                return Err(refused(&code, &reason));
            }
            if self.probe_shows_lock(device_id).await {
                return Err(super::lock_gate::locked_refusal(method));
            }
            return Ok(VerifiedSidecarForeground {
                bundle: Some(bundle.to_owned()),
                expected_peer: None,
            });
        }

        let (caps, expected_peer) = self.sidecar_capabilities_with_peer().await;
        if self.require_device_foreground_binding && !caps.foreground_binding {
            return Err(refused(
                "foreground_binding_unsupported",
                "sidecar does not advertise atomic on-device foregroundBinding capability",
            ));
        }

        // Fast path when the sidecar advertises atomic `foregroundBinding` + verified peer:
        // 1. Full on-device atomic guards (`dispatchSecurityGuard` + `atomicSurfaceLeakGuard`,
        //    plus `atomicSwipeSecureScreening` when trajectory screening is required): any
        //    unlocked, non-secure, surface-screened cached observation satisfies pre-dispatch.
        // 2. Foreground-bound sidecar (`foregroundBinding` + `expectedForegroundBundle` enforced
        //    atomically on dispatch): a fresh (`<= 1.5s`), unmutated, unlocked, non-secure,
        //    `surface_screened == true` cached observation satisfies host pre-dispatch screening
        //    without repeating `probe_foreground` + `observe_background` before `act(...)`.
        let has_full_atomic_guards = caps.foreground_binding
            && caps.dispatch_security_guard
            && caps.atomic_surface_leak_guard
            && (!require_fresh_secure_boxes || caps.atomic_swipe_secure_screening)
            && expected_peer.is_some();
        let can_use_fresh_bound_cache = caps.foreground_binding
            && (!require_fresh_secure_boxes || caps.atomic_swipe_secure_screening)
            && expected_peer.is_some();
        if !live_only && (has_full_atomic_guards || can_use_fresh_bound_cache) {
            let cached = self
                .last_observed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(device_id)
                .cloned();
            // Only a live read may say more about a phone remembered as locked.
            if let Some(obs) = cached
                && obs.locked != Some(true)
            {
                if has_full_atomic_guards {
                    if obs.secure_screen_detected {
                        if !allow_unlocked_home_escape {
                            return Err(refused(
                                "secure_screen_detected",
                                "secure screen detected before mutating action",
                            ));
                        }
                    } else if obs.locked == Some(false)
                        && obs.surface_screened
                        && let Some(fg) = obs.foreground_bundle
                    {
                        let platform = self.resolve_device_platform(device_id).await;
                        if let PolicyDecision::Deny { code, reason } =
                            self.policy_guard.evaluate(&PolicyContext {
                                device_id: device_id.clone(),
                                platform,
                                foreground_bundle: Some(fg.clone()),
                                allow_control: true,
                                method: method.to_owned(),
                                is_mutating: true,
                                secret_handle: None,
                            })
                        {
                            return Err(refused(&code, &reason));
                        }
                        return Ok(VerifiedSidecarForeground {
                            bundle: Some(fg),
                            expected_peer,
                        });
                    }
                } else {
                    let fresh_unmutated = !obs.mutated_since_observe
                        && obs
                            .observed_at
                            .is_some_and(|at| at.elapsed() <= FRESH_OBSERVATION_FAST_PATH_TTL);
                    if fresh_unmutated
                        && obs.locked == Some(false)
                        && !obs.secure_screen_detected
                        && obs.surface_screened
                        && let Some(fg) = obs.foreground_bundle
                    {
                        let platform = self.resolve_device_platform(device_id).await;
                        if let PolicyDecision::Deny { code, reason } =
                            self.policy_guard.evaluate(&PolicyContext {
                                device_id: device_id.clone(),
                                platform,
                                foreground_bundle: Some(fg.clone()),
                                allow_control: true,
                                method: method.to_owned(),
                                is_mutating: true,
                                secret_handle: None,
                            })
                        {
                            return Err(refused(&code, &reason));
                        }
                        return Ok(VerifiedSidecarForeground {
                            bundle: Some(fg),
                            expected_peer,
                        });
                    }
                }
            }
        }

        let prev_fg = self.last_foreground_bundle(device_id);

        // Fast lightweight foreground probe (`probe_foreground`) when advertised, full AX
        // secure-box screening is not required, AND the probe carries attested multi-surface /
        // Recents / SystemUI / overlay metadata for `detect_sensitive_surface_leak`. Otherwise
        // falls back cleanly to `observe_background` so secondary sensitive surfaces cannot slip
        // past host leak guards.
        if !require_fresh_secure_boxes && caps.probe_foreground {
            let probe_started = Instant::now();
            match self.sidecar.probe_foreground_with_identity(device_id).await {
                Ok((probe, probe_raw, probe_peer)) => {
                    if let Some(cap_peer) = expected_peer
                        && cap_peer != probe_peer
                    {
                        *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        return Err(refused(
                            "control_locked",
                            "sidecar daemon identity changed during foreground probe; retry",
                        ));
                    }
                    self.remember_denied_foreground(device_id, method, &probe_raw)
                        .await;
                    self.note_lock_evidence(device_id, &probe_raw);
                    // Fail closed immediately on malformed surface metadata (including conflicting
                    // `surfaceAttested` aliases) and explicit leaks (overlays, Recents, split
                    // screen, notification shade), while allowing plain `surfaceAttested: false`
                    // (e.g. physical iOS `FrontMostApp` probes) to fall through to full
                    // `observe_background` attestation below.
                    if let Some(leak) = detect_sensitive_surface_leak_excluding_unattested(
                        &self.sensitive_denylist,
                        &probe_raw,
                    ) {
                        // The sheet or app may be named only among all apps on screen.
                        let named = LiveEvidence::from_payload(&probe_raw).bundles;
                        self.remember_denied_bundle(device_id, method, &named).await;
                        return Err(leaked(&leak, &probe_raw));
                    }
                    if crate::ios_diagnostics::reports_ddi_not_mounted(&probe_raw) {
                        // A denied app may be named only among all apps: remember it for a later
                        // read that hangs.
                        let named = LiveEvidence::from_payload(&probe_raw).bundles;
                        self.remember_denied_bundle(device_id, method, &named).await;
                        return Err(refused(
                            crate::ios_diagnostics::DDI_NOT_MOUNTED_CODE,
                            crate::ios_diagnostics::DDI_NOT_MOUNTED_REASON,
                        ));
                    }
                    if probe.privacy_curtain_active {
                        if allow_unlocked_home_escape
                            && curtain_is_unreadable_tree(&probe_raw)
                            && probe.locked != Some(true)
                            && !self.privacy_curtain.is_active(device_id)
                        {
                            let unread = ForegroundUnread::classify(
                                Some("ax_tree_timeout"),
                                None,
                                probe_started.elapsed(),
                            );
                            return self
                                .home_escape_without_foreground(
                                    device_id,
                                    method,
                                    prev_fg.as_deref(),
                                    Some(probe_peer),
                                    FailedRead::answered(&probe_raw, unread, probe_started),
                                )
                                .await;
                        }
                        return Err(refused(
                            "privacy_curtain_active",
                            "privacy curtain active before mutating action",
                        ));
                    }
                    if probe.locked == Some(true) {
                        return Err(refused(
                            "device_locked",
                            "device locked before mutating action",
                        ));
                    }
                    let fresh_fg = probe
                        .foreground_bundle
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let fg_changed = matches!(
                        (prev_fg.as_deref(), fresh_fg.as_deref()),
                        (Some(prev), Some(curr)) if !prev.eq_ignore_ascii_case(curr)
                    );
                    let has_nonempty_fg = fresh_fg.is_some();
                    let mut unlocked_home_escape = false;
                    if probe.secure_screen_detected {
                        let can_escape = allow_unlocked_home_escape
                            && probe.locked == Some(false)
                            && has_nonempty_fg
                            && caps.foreground_binding
                            && expected_peer == Some(probe_peer);
                        if !can_escape {
                            return Err(refused(
                                "secure_screen_detected",
                                "secure screen detected before mutating action",
                            ));
                        }
                        unlocked_home_escape = true;
                    }
                    let platform = self.resolve_device_platform(device_id).await;
                    let mut probe_fg_unknown_fallback = false;
                    if let PolicyDecision::Deny { code, reason } =
                        self.policy_guard.evaluate(&PolicyContext {
                            device_id: device_id.clone(),
                            platform,
                            foreground_bundle: fresh_fg.clone(),
                            allow_control: true,
                            method: method.to_owned(),
                            is_mutating: true,
                            secret_handle: None,
                        })
                    {
                        if code == "foreground_app_unknown" && fresh_fg.is_none() {
                            let unread =
                                ForegroundUnread::classify(None, None, probe_started.elapsed());
                            // The escape needs the probe to clear the device curtain explicitly.
                            let curtain_clear = probe_raw
                                .get("privacyCurtainActive")
                                .and_then(Value::as_bool)
                                == Some(false);
                            if allow_unlocked_home_escape && curtain_clear {
                                return self
                                    .home_escape_without_foreground(
                                        device_id,
                                        method,
                                        prev_fg.as_deref(),
                                        Some(probe_peer),
                                        FailedRead::answered(&probe_raw, unread, probe_started),
                                    )
                                    .await;
                            }
                            let transient_ax_unknown = probe.locked.is_none()
                                && probe_raw
                                    .get("curtainTrigger")
                                    .or_else(|| probe_raw.get("curtain_trigger"))
                                    .and_then(Value::as_str)
                                    .is_some_and(|s| {
                                        s.trim().eq_ignore_ascii_case("transient_ax_unknown")
                                    });
                            if !detail_has_attested_surface_metadata(&probe_raw)
                                && !probe.secure_screen_detected
                                && !probe.privacy_curtain_active
                                && curtain_clear
                                && (probe.locked == Some(false) || transient_ax_unknown)
                            {
                                // Lightweight unattested `probe_foreground` could not identify the
                                // foreground app (e.g. physical iOS `FrontMostApp(4)` 2s timeout
                                // or `transient_ax_unknown`), while privacy curtain is explicitly
                                // clear and neither locked nor secure screen is true; fall through
                                // to full attested `observe_background` below.
                                probe_fg_unknown_fallback = true;
                            } else {
                                return Err(foreground_unread_refusal(
                                    method,
                                    unread,
                                    probe_started.elapsed(),
                                ));
                            }
                        } else {
                            return Err(refused(&code, &reason));
                        }
                    }
                    if !unlocked_home_escape && !leaves_app && fg_changed {
                        return Err(refused(
                            "foreground_changed",
                            "foreground app changed since last observation; re-observe before acting",
                        ));
                    }
                    // Only short-circuit past full background observe when the probe explicitly
                    // carried typed multi-surface / Recents / notification-shade / overlay state.
                    if !probe_fg_unknown_fallback
                        && detail_has_attested_surface_metadata(&probe_raw)
                    {
                        self.note_foreground_verified(device_id);
                        return Ok(VerifiedSidecarForeground {
                            bundle: fresh_fg,
                            expected_peer: Some(probe_peer),
                        });
                    }
                }
                Err(PhoneError::Unimplemented(_)) => {
                    // Graceful fallback to background observe below.
                }
                Err(PhoneError::Busy { code, reason }) => {
                    if allow_unlocked_home_escape && is_accessibility_busy(&code) {
                        return self
                            .home_escape_without_foreground(
                                device_id,
                                method,
                                prev_fg.as_deref(),
                                expected_peer,
                                FailedRead::unanswered(ForegroundUnread::Slow, probe_started),
                            )
                            .await;
                    }
                    if !is_accessibility_busy(&code) {
                        return Err(refused(&code, &reason));
                    }
                    // Transient accessibility busy on lightweight probe: fall through to one
                    // bounded `observe_background` verification below.
                }
                Err(PhoneError::PolicyDenied { code, reason })
                    if crate::ios_diagnostics::is_ddi_not_mounted_code(&code) =>
                {
                    return Err(refused(&code, &reason));
                }
                Err(err) if super::lock_gate::error_names_lock(&err) => {
                    self.note_error_lock(device_id, &err);
                    return Err(super::lock_gate::locked_refusal(method));
                }
                Err(err) => {
                    let unread =
                        ForegroundUnread::classify(None, Some(&err), probe_started.elapsed());
                    if allow_unlocked_home_escape && escape_eligible_error(&err) {
                        return self
                            .home_escape_without_foreground(
                                device_id,
                                method,
                                prev_fg.as_deref(),
                                expected_peer,
                                FailedRead::unanswered(unread, probe_started),
                            )
                            .await;
                    }
                    if !escape_eligible_error(&err) {
                        return Err(foreground_unread_refusal(
                            method,
                            unread,
                            probe_started.elapsed(),
                        ));
                    }
                    // Lightweight `probe_foreground` timed out or hit a transient AX error;
                    // fall through to one bounded `observe_background` verification below before
                    // declaring `app_unresponsive`.
                }
            }
        }

        // Live security verification via `observe_background_with_identity` (`background: true`).
        // Always start a fresh slow-read timer so a slow `probe_foreground` stall never
        // pre-poisons a fast `observe_background` fallback read.
        // Retry briefly on transient mid-animation window transitions (`window_offscreen_transition`
        // / `window_not_ready`) while input budget remains and no privacy curtain is active (#6588).
        const MUTATION_FG_TRANSITION_MAX_RETRIES: usize = 3;
        const MUTATION_FG_TRANSITION_RETRY_DELAY: std::time::Duration =
            std::time::Duration::from_millis(150);
        let observe_started = Instant::now();
        let mut transition_attempt = 0usize;
        let mut reread_unattested = true;
        let (fresh_obs, probe_peer) = loop {
            if self.privacy_curtain.is_active(device_id) {
                return Err(refused(
                    "privacy_curtain_active",
                    "privacy curtain active before mutating action",
                ));
            }
            match self.sidecar.observe_background_with_identity(target).await {
                // One read of a page that keeps changing can come back unattested (#7028). The Home
                // escape judges that first frame itself.
                Ok((r, _))
                    if reread_unattested
                        && !allow_unlocked_home_escape
                        && crate::input_budget::has_input_budget()
                        && self.is_rereadable_frame(device_id, &r).await =>
                {
                    reread_unattested = false;
                    tokio::time::sleep(MUTATION_FG_TRANSITION_RETRY_DELAY).await;
                }
                Ok((r, peer)) if r.verdict == CommandVerdict::Confirmed => break (r, peer),
                Ok((mut r, _)) => {
                    crate::refusal::normalize_policy_denied_receipt(&mut r);
                    self.remember_denied_foreground(device_id, method, &r.detail)
                        .await;
                    self.note_receipt_lock(device_id, &r);
                    let code = r.error_code.as_deref();
                    if r.effect == ActionEffect::NotSent
                        && code.is_some_and(crate::refusal::is_transient_transition_observe_code)
                        && transition_attempt < MUTATION_FG_TRANSITION_MAX_RETRIES
                        && crate::input_budget::has_input_budget()
                        && !self.privacy_curtain.is_active(device_id)
                    {
                        transition_attempt += 1;
                        tokio::time::sleep(MUTATION_FG_TRANSITION_RETRY_DELAY).await;
                        continue;
                    }
                    if is_unreadable_foreground_code(code) {
                        let unread =
                            ForegroundUnread::classify(code, None, observe_started.elapsed());
                        if allow_unlocked_home_escape {
                            return self
                                .home_escape_without_foreground(
                                    device_id,
                                    method,
                                    prev_fg.as_deref(),
                                    expected_peer,
                                    FailedRead::answered(&r.detail, unread, observe_started),
                                )
                                .await;
                        }
                        if matches!(
                            code,
                            None | Some(
                                "foreground_app_unknown" | "ax_timeout" | "app_unresponsive"
                            )
                        ) {
                            return Err(foreground_unread_refusal(
                                method,
                                unread,
                                observe_started.elapsed(),
                            ));
                        }
                    }
                    let code = code.unwrap_or("foreground_app_unknown");
                    return Err(refused(
                        code,
                        "could not verify live foreground app before mutating",
                    ));
                }
                Err(PhoneError::Busy { code, reason }) => {
                    if allow_unlocked_home_escape && is_accessibility_busy(&code) {
                        return self
                            .home_escape_without_foreground(
                                device_id,
                                method,
                                prev_fg.as_deref(),
                                expected_peer,
                                FailedRead::unanswered(ForegroundUnread::Slow, observe_started),
                            )
                            .await;
                    }
                    return Err(refused(&code, &reason));
                }
                Err(PhoneError::PolicyDenied { code, reason })
                    if crate::ios_diagnostics::is_ddi_not_mounted_code(&code) =>
                {
                    return Err(refused(&code, &reason));
                }
                Err(err) if super::lock_gate::error_names_lock(&err) => {
                    self.note_error_lock(device_id, &err);
                    return Err(super::lock_gate::locked_refusal(method));
                }
                Err(err) => {
                    let unread =
                        ForegroundUnread::classify(None, Some(&err), observe_started.elapsed());
                    if allow_unlocked_home_escape && escape_eligible_error(&err) {
                        return self
                            .home_escape_without_foreground(
                                device_id,
                                method,
                                prev_fg.as_deref(),
                                expected_peer,
                                FailedRead::unanswered(unread, observe_started),
                            )
                            .await;
                    }
                    return Err(foreground_unread_refusal(
                        method,
                        unread,
                        observe_started.elapsed(),
                    ));
                }
            }
        };
        if let Some(cap_peer) = expected_peer
            && cap_peer != probe_peer
        {
            *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return Err(refused(
                "control_locked",
                "sidecar daemon identity changed during foreground verification; retry",
            ));
        }
        self.remember_denied_foreground(device_id, method, &fresh_obs.detail)
            .await;
        self.note_lock_evidence(device_id, &fresh_obs.detail);
        if let Some(leak) =
            detect_sensitive_surface_leak(&self.sensitive_denylist, &fresh_obs.detail)
        {
            if allow_unlocked_home_escape
                && leak.code == "surface_metadata_invalid"
                && reports_curtain(&fresh_obs.detail)
                && !self.privacy_curtain.is_active(device_id)
                && detect_sensitive_surface_leak_excluding_unattested(
                    &self.sensitive_denylist,
                    &fresh_obs.detail,
                )
                .is_none()
            {
                let unread = ForegroundUnread::classify(
                    Some("screen_not_readable"),
                    None,
                    observe_started.elapsed(),
                );
                return self
                    .home_escape_without_foreground(
                        device_id,
                        method,
                        prev_fg.as_deref(),
                        Some(probe_peer),
                        FailedRead::answered(&fresh_obs.detail, unread, observe_started),
                    )
                    .await;
            }
            // Every app the frame named is remembered, as the escape above does, so a later read that
            // names none still refuses to leave a denied one.
            let bundles = LiveEvidence::from_payload(&fresh_obs.detail).bundles;
            self.remember_denied_bundle(device_id, method, &bundles)
                .await;
            return Err(leaked(&leak, &fresh_obs.detail));
        }
        let mut fresh_guard = parse_cached_observation(&fresh_obs);
        fresh_guard.surface_screened = detail_has_attested_surface_metadata(&fresh_obs.detail);
        if let Some(platform) = fresh_guard.platform {
            self.note_device_platform(device_id, platform);
        }
        let fresh_fg = fresh_guard.foreground_bundle.clone();
        let fresh_locked = fresh_guard.locked;
        let fresh_secure = fresh_guard.secure_screen_detected;
        let fresh_boxes_complete = fresh_guard.secure_boxes_complete;
        let fg_changed = matches!(
            (prev_fg.as_deref(), fresh_fg.as_deref()),
            (Some(prev), Some(curr)) if !prev.eq_ignore_ascii_case(curr)
        );
        self.merge_background_probe_into_cache(device_id, fresh_guard, !fg_changed);

        if fresh_locked == Some(true) {
            return Err(refused(
                "device_locked",
                "device locked before mutating action",
            ));
        }
        let has_nonempty_fg = fresh_fg
            .as_deref()
            .is_some_and(|bundle| !bundle.trim().is_empty());
        let mut unlocked_home_escape = false;
        if fresh_secure {
            let can_escape = allow_unlocked_home_escape
                && fresh_locked == Some(false)
                && has_nonempty_fg
                && caps.foreground_binding
                && expected_peer == Some(probe_peer);
            if !can_escape {
                return Err(refused(
                    "secure_screen_detected",
                    "secure screen detected before mutating action",
                ));
            }
            unlocked_home_escape = true;
        }
        let platform = self.resolve_device_platform(device_id).await;
        if let PolicyDecision::Deny { code, reason } = self.policy_guard.evaluate(&PolicyContext {
            device_id: device_id.clone(),
            platform,
            foreground_bundle: fresh_fg.clone(),
            allow_control: true,
            method: method.to_owned(),
            is_mutating: true,
            secret_handle: None,
        }) {
            if code == "foreground_app_unknown" && !has_nonempty_fg {
                let unread = ForegroundUnread::classify(None, None, observe_started.elapsed());
                // The escape needs the read to clear the device curtain explicitly.
                let curtain_clear = fresh_obs
                    .detail
                    .get("privacyCurtainActive")
                    .and_then(Value::as_bool)
                    == Some(false);
                if allow_unlocked_home_escape && !curtain_clear {
                    return Err(refused(
                        "privacy_curtain_active",
                        "the phone did not report its privacy curtain clear before the Home press",
                    ));
                }
                if allow_unlocked_home_escape {
                    return self
                        .home_escape_without_foreground(
                            device_id,
                            method,
                            prev_fg.as_deref(),
                            Some(probe_peer),
                            FailedRead::answered(&fresh_obs.detail, unread, observe_started),
                        )
                        .await;
                }
                return Err(foreground_unread_refusal(
                    method,
                    unread,
                    observe_started.elapsed(),
                ));
            }
            return Err(refused(&code, &reason));
        }
        if !unlocked_home_escape && !leaves_app && fg_changed {
            return Err(refused(
                "foreground_changed",
                "foreground app changed since last observation; re-observe before acting",
            ));
        }
        if require_fresh_secure_boxes && !fresh_boxes_complete {
            return Err(CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("screen_not_readable".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": method,
                    "code": "screen_not_readable",
                    "reason": "live screen could not be fully read to screen the swipe for secure elements; observe and retry",
                }),
            });
        }
        Ok(VerifiedSidecarForeground {
            bundle: fresh_fg,
            expected_peer: Some(probe_peer),
        })
    }
}
