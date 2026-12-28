//! Production Tier-1 [`PhoneEngine`] backed by [`Goat2PhoneAdapter`].

use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use goat2_contracts::ThreadId;
use goat2_phone::{
    ActionEffect, CommandReceipt, CommandTarget, CommandVerdict, ControlLockDenied, CoverRecheck,
    DeviceDescriptor, DigitizerEdge, FillSecretMode, Goat2PhoneAdapter, LiveInputEvent,
    PhoneCommand, PhoneError as AdapterError, SecretHandle, SnapshotId, SwipeMotion, SwipeRequest,
    select_preferred_device_id,
};
use serde_json::{Value, json};

use super::{
    DenyAllPhonePolicy, Effect, PhoneAccessDecision, PhoneAccessPolicy, PhoneBinding, PhoneCallCtx,
    PhoneEngine, PhoneError, PhoneMethod, PhoneReadiness, PhoneReply, SafeRefusalCode,
};

/// How long a coordinate tap holds the touch down before lifting it. iOS HID drops a touch whose
/// begin and end arrive back to back as a no-op; this matches a short human tap.
pub(super) const PHONE_TAP_DWELL: std::time::Duration = std::time::Duration::from_millis(80);

#[path = "phone_engine_apps.rs"]
mod apps;
#[path = "phone_engine_assert.rs"]
mod assert;
#[path = "phone_engine_batch.rs"]
mod batch;
#[path = "phone_engine_budget.rs"]
mod budget;
#[path = "phone_engine_collab.rs"]
mod collab;
#[path = "phone_engine_curtain.rs"]
mod curtain;
#[path = "phone_engine_fill.rs"]
mod fill;
#[path = "phone_engine_gestures.rs"]
mod gestures;
#[path = "phone_engine_guards.rs"]
mod guards;
#[path = "phone_engine_handlers.rs"]
mod handlers;
#[path = "phone_engine_long_text.rs"]
mod long_text;
#[path = "phone_engine_rebind.rs"]
mod rebind;
#[path = "phone_engine_recovery.rs"]
mod recovery;
#[path = "phone_engine_refusals.rs"]
mod refusals;
#[path = "phone_engine_support.rs"]
mod support;
#[path = "phone_engine_surface.rs"]
mod surface;
#[path = "phone_engine_tools.rs"]
mod tools;
#[path = "phone_engine_type.rs"]
mod type_text;
#[path = "phone_engine_unplugged.rs"]
mod unplugged;
#[path = "phone_engine_wait_auth.rs"]
mod wait_auth;
#[path = "phone_engine_waits.rs"]
mod waits;
pub use self::recovery::LastPhoneAction;
use self::refusals::*;
use self::support::*;
use super::is_unchanged;

/// Production Tier-1 [`PhoneEngine`] backed by [`Goat2PhoneAdapter`].
pub struct Goat2PhoneEngine {
    adapter: Arc<Goat2PhoneAdapter>,
    access_policy: RwLock<Arc<dyn PhoneAccessPolicy>>,
    /// Switch for `phone.fillSecret` with a host secret ref (off by default). It stays off until a
    /// production driver can type a host-resolved value and prove the focused secure field at
    /// delivery, and a ref can be bound to the app it is for (devlog
    /// `2026-12-08-r3-phone-fill-secret.md`). Off, host refs refuse `secret_fill_unsupported` unsent.
    host_secret_fill: bool,
    /// Yield clocks per device: a person's touch or typing pauses agent mutations on that phone.
    collab: crate::screen::collab::LiveCollabBoard,
    /// The open `phone.waitAuth` handoffs, published for the host (see [super::PhoneWaitAuthBoard]).
    wait_auths: super::PhoneWaitAuthBoard,
    /// Per-device coordinate calibration, candidate hints, and bounded secret-free action ring.
    diagnostics: recovery::PhoneEngineDiagnostics,
    /// Per-caller isolated screenshot cache with immediate eviction on pause, lock, curtain,
    /// or transition into any protected/sensitive app.
    screenshot_cache: Arc<super::observe_image::CallerScreenshotCache>,
    /// What the host does with a phone beside its screen (see [tools]).
    tools: RwLock<Option<Arc<dyn goat2_phone::PhoneDeviceTools>>>,
    filled_secrets: tools::FilledSecrets,
}

impl std::fmt::Debug for Goat2PhoneEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Goat2PhoneEngine")
            .field("adapter", &self.adapter)
            .finish_non_exhaustive()
    }
}

impl Goat2PhoneEngine {
    /// Constructs a production engine with default iOS, Simulator, Android, and Vision drivers.
    ///
    /// Initializes fail-closed with [`DenyAllPhonePolicy`] until the host attaches its live
    /// [`PhoneAccessPolicy`] via [`Self::attach_access_policy`].
    pub fn new_default() -> Self {
        Self::new(Arc::new(Goat2PhoneAdapter::default()))
    }

    /// Constructs a production engine rooted at the host's `data_dir` so SHA-256-verified
    /// `agent-iphone` sidecar provisioning and auto-install work out of the box.
    ///
    /// Initializes fail-closed with [`DenyAllPhonePolicy`] until the host attaches its live
    /// [`PhoneAccessPolicy`] via [`Self::attach_access_policy`].
    pub fn for_host(data_dir: impl Into<std::path::PathBuf>) -> Self {
        Self::new(Arc::new(Goat2PhoneAdapter::for_host(data_dir)))
    }

    /// Constructs a production engine backed by a shared host-supervised `agent-iphone` daemon
    /// provider so `screen.phone()` and `PhysicalIosService` share one daemon process.
    pub fn for_daemon_provider(provider: Arc<dyn goat2_phone::SidecarDaemonProvider>) -> Self {
        Self::new(Arc::new(Goat2PhoneAdapter::for_daemon_provider(provider)))
    }

    /// Constructs a phone engine attached directly to an existing `agent-iphone` UDS socket.
    pub fn with_sidecar_socket(socket_path: impl Into<std::path::PathBuf>) -> Self {
        Self::new(Arc::new(Goat2PhoneAdapter::with_sidecar_socket(
            socket_path,
        )))
    }

    /// Constructs a phone engine wrapping an explicit [`Goat2PhoneAdapter`], fail-closed until
    /// a [`PhoneAccessPolicy`] is attached.
    pub fn new(adapter: Arc<Goat2PhoneAdapter>) -> Self {
        Self::with_access_policy(adapter, Arc::new(DenyAllPhonePolicy))
    }

    /// Constructs a phone engine with an explicit [`Goat2PhoneAdapter`] and [`PhoneAccessPolicy`].
    pub fn with_access_policy(
        adapter: Arc<Goat2PhoneAdapter>,
        policy: Arc<dyn PhoneAccessPolicy>,
    ) -> Self {
        Self {
            adapter,
            access_policy: RwLock::new(policy),
            host_secret_fill: true,
            collab: crate::screen::collab::LiveCollabBoard::default(),
            wait_auths: super::PhoneWaitAuthBoard::default(),
            diagnostics: recovery::PhoneEngineDiagnostics::default(),
            screenshot_cache: Arc::new(super::observe_image::CallerScreenshotCache::new()),
            tools: RwLock::new(None),
            filled_secrets: tools::FilledSecrets::default(),
        }
    }

    /// Returns the per-caller isolated screenshot cache owned by this engine.
    pub fn screenshot_cache(&self) -> &Arc<super::observe_image::CallerScreenshotCache> {
        &self.screenshot_cache
    }

    /// Configures host clipboard capability scoping (`None` by default, fail-closed).
    pub fn set_clipboard_scope(&self, scope: goat2_phone::ClipboardCapabilityScope) {
        self.adapter.set_clipboard_scope(scope);
    }

    /// Replaces the URL scheme validation policy for `phone.openUrl`.
    pub fn set_url_policy(&self, policy: goat2_phone::UrlOpenPolicy) {
        self.adapter.set_url_policy(policy);
    }

    /// Returns the bounded secret-free `lastActions` ring (last 10 actions) for `device_id`.
    pub fn last_actions(&self, device_id: &str) -> Vec<LastPhoneAction> {
        self.diagnostics.last_actions_for(device_id)
    }

    /// Turns host-secret-ref fills on (see [`Self::host_secret_fill`]'s field docs).
    pub fn with_host_secret_fill(mut self, enabled: bool) -> Self {
        self.host_secret_fill = enabled;
        self
    }

    /// Replaces the active [`PhoneAccessPolicy`].
    pub fn attach_access_policy(&self, policy: Arc<dyn PhoneAccessPolicy>) {
        *self
            .access_policy
            .write()
            .unwrap_or_else(|p| p.into_inner()) = policy;
    }

    pub(super) fn access_policy(&self) -> Arc<dyn PhoneAccessPolicy> {
        Arc::clone(&self.access_policy.read().unwrap_or_else(|p| p.into_inner()))
    }

    /// Returns true while global emergency stop or global privacy curtain is active.
    pub fn is_emergency_stopped(&self) -> bool {
        self.adapter.is_emergency_stopped()
    }

    /// Returns true while `device_id` is stopped/curtained by emergency stop or pause.
    pub fn is_device_stopped(&self, device_id: &str) -> bool {
        self.adapter.is_device_stopped(device_id)
    }

    /// Returns the wrapped [`Goat2PhoneAdapter`].
    pub fn adapter(&self) -> &Arc<Goat2PhoneAdapter> {
        &self.adapter
    }

    async fn require_readiness(&self, thread: &ThreadId) -> Result<(), PhoneError> {
        match self.access_policy().check_readiness(thread).await {
            PhoneReadiness::Ready => Ok(()),
            PhoneReadiness::NotReady { code, next_step } => {
                Err(PhoneError::not_sent(code, next_step))
            }
        }
    }

    async fn require_mutation(&self, thread: &ThreadId, device_id: &str) -> Result<(), PhoneError> {
        match self.access_policy().check_mutation(thread, device_id).await {
            PhoneAccessDecision::Allowed => Ok(()),
            PhoneAccessDecision::Denied { code, next_step } => {
                Err(PhoneError::not_sent(code, next_step))
            }
        }
    }

    fn require_binding<'a>(&self, ctx: &'a PhoneCallCtx) -> Result<&'a PhoneBinding, PhoneError> {
        let binding = ctx.binding.as_ref().ok_or_else(|| {
            PhoneError::new(
                "stale_reference",
                "Phone target is not bound in this cell.",
                Effect::NotSent,
            )
            .with_next_step("Call screen.phone() to bind a phone device first.")
        })?;
        // A phone of another machine never runs here, even under a same-named local device id.
        if binding.host.is_some() {
            return Err(remote_binding_refused());
        }
        Ok(binding)
    }

    fn check_privacy_curtain(&self, device_id: &str) -> Result<(), PhoneError> {
        if let Some(trigger) =
            curtain::CurtainTrigger::of(&self.adapter.privacy_curtain(), device_id)
        {
            self.screenshot_cache.evict_device(device_id);
            return Err(curtain::privacy_curtain_error(trigger));
        }
        Ok(())
    }

    /// Observe refuses only under an emergency stop or a protected step; a paused phone can still
    /// be observed, and the observation reports that curtain (#6348).
    fn check_explicit_privacy_curtain(&self, device_id: &str) -> Result<(), PhoneError> {
        match curtain::CurtainTrigger::of(&self.adapter.privacy_curtain(), device_id) {
            Some(
                trigger @ (curtain::CurtainTrigger::EmergencyStop
                | curtain::CurtainTrigger::ProtectedStep),
            ) => {
                self.screenshot_cache.evict_device(device_id);
                Err(curtain::privacy_curtain_error(trigger))
            }
            _ => Ok(()),
        }
    }

    /// The trigger of the host curtain on `device_id`, for `phone.observe()`.
    fn curtain_trigger(&self, device_id: &str) -> Option<&'static str> {
        curtain::CurtainTrigger::of(&self.adapter.privacy_curtain(), device_id)
            .map(curtain::CurtainTrigger::as_str)
    }

    fn command_target(binding: &PhoneBinding) -> CommandTarget {
        match binding.control_epoch {
            Some(epoch) => CommandTarget::with_epoch(&binding.device_id, epoch),
            None => CommandTarget::new(&binding.device_id),
        }
    }

    pub(super) async fn call_inner(
        &self,
        ctx: PhoneCallCtx,
        method: PhoneMethod,
        args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        if budget::sends_input(method)
            && let Some(binding) = ctx.binding.as_ref()
        {
            self.require_input_budget(&ctx, &binding.device_id)?;
        }
        match method {
            PhoneMethod::PhoneBind => {
                self.require_readiness(&ctx.thread).await?;
                self.handle_bind(&ctx, &args).await
            }
            PhoneMethod::PhoneDescribe => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                let mut summary = self
                    .adapter
                    .describe_summary(Some(&binding.device_id))
                    .await;
                if !summary_has_lock_for(&summary, &binding.device_id)
                    && let Some(lock) = self.adapter.lock_state(&binding.device_id).await
                    && let Some(obj) = summary.as_object_mut()
                {
                    obj.insert("lock".into(), json!(lock));
                }
                let decision = self
                    .access_policy()
                    .check_mutation(&ctx.thread, &binding.device_id)
                    .await;
                let device_stopped = self.is_device_stopped(&binding.device_id)
                    || summary_lock_is_paused(&summary, &binding.device_id);
                reconcile_describe_summary(
                    &mut summary,
                    &binding.device_id,
                    &decision,
                    self.is_emergency_stopped(),
                    device_stopped,
                );
                let collab = self.collab_state_with_paused(
                    &binding.device_id,
                    matches!(decision, PhoneAccessDecision::Denied { .. }),
                    device_stopped,
                );
                let policy_paused = matches!(
                    decision,
                    PhoneAccessDecision::Denied { code, .. } if is_paused_denial_code(code)
                );
                let pause_source = (device_stopped || policy_paused).then(|| {
                    self.adapter
                        .pause_source(&binding.device_id)
                        .unwrap_or(goat2_phone::PauseSource::Operator)
                });
                if let Some(obj) = summary.as_object_mut() {
                    obj.insert("collabState".into(), json!(collab.as_str()));
                    if let Some(src) = pause_source {
                        obj.insert("pauseSource".into(), json!(src.as_str()));
                    }
                }
                self.diagnostics
                    .attach_last_actions(&binding.device_id, &mut summary);
                Ok(PhoneReply {
                    value: summary,
                    effect: Effect::NotSent,
                    image: None,
                })
            }
            PhoneMethod::PhoneObserve => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                let reply = self.handle_observe(&ctx, binding, &args).await?;
                if !is_unchanged(&reply.value) {
                    self.collab_observed(&binding.device_id);
                }
                Ok(reply)
            }
            PhoneMethod::PhoneTap => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                Box::pin(self.tap_within_budget(&ctx, binding, &args)).await
            }
            PhoneMethod::PhoneType => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.require_input_budget(&ctx, &binding.device_id)?;
                self.with_input_budget(&ctx, &binding.device_id, self.handle_type(binding, &args))
                    .await
            }
            PhoneMethod::PhoneSwipe => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.require_input_budget(&ctx, &binding.device_id)?;
                self.with_input_budget(&ctx, &binding.device_id, self.handle_swipe(binding, &args))
                    .await
            }
            PhoneMethod::PhoneScrollUntilVisible => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.require_input_budget(&ctx, &binding.device_id)?;
                self.with_input_budget(
                    &ctx,
                    &binding.device_id,
                    self.handle_scroll_until_visible(binding, &args),
                )
                .await
            }
            PhoneMethod::PhonePinch => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.require_input_budget(&ctx, &binding.device_id)?;
                self.with_input_budget(&ctx, &binding.device_id, self.handle_pinch(binding, &args))
                    .await
            }
            PhoneMethod::PhoneRotate => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.require_input_budget(&ctx, &binding.device_id)?;
                self.with_input_budget(&ctx, &binding.device_id, self.handle_rotate(binding, &args))
                    .await
            }
            PhoneMethod::PhonePress => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.require_input_budget(&ctx, &binding.device_id)?;
                self.with_input_budget(&ctx, &binding.device_id, self.handle_press(binding, &args))
                    .await
            }
            PhoneMethod::PhoneOpenApp => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.screenshot_cache.evict_device(&binding.device_id);
                self.require_input_budget(&ctx, &binding.device_id)?;
                self.with_input_budget(
                    &ctx,
                    &binding.device_id,
                    self.handle_open_app(&ctx, binding, &args),
                )
                .await
            }
            PhoneMethod::PhoneOpenUrl => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.require_input_budget(&ctx, &binding.device_id)?;
                self.with_input_budget(
                    &ctx,
                    &binding.device_id,
                    self.handle_open_url(&ctx, binding, &args),
                )
                .await
            }
            PhoneMethod::PhoneClipboard => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                self.with_input_budget(
                    &ctx,
                    &binding.device_id,
                    self.handle_clipboard(&ctx, binding, &args),
                )
                .await
            }
            PhoneMethod::PhoneFillSecret => {
                let binding = self.require_binding(&ctx)?;
                self.screenshot_cache.evict_device(&binding.device_id);
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.require_input_budget(&ctx, &binding.device_id)?;
                self.with_input_budget(
                    &ctx,
                    &binding.device_id,
                    self.handle_fill_secret(&ctx, binding, &args),
                )
                .await
            }
            PhoneMethod::PhoneFillLogin => {
                let binding = self.require_binding(&ctx)?;
                self.screenshot_cache.evict_device(&binding.device_id);
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.require_input_budget(&ctx, &binding.device_id)?;
                self.with_input_budget(
                    &ctx,
                    &binding.device_id,
                    self.handle_fill_login(&ctx, binding, &args),
                )
                .await
            }
            PhoneMethod::PhoneClaimControl => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.handle_claim_control(&ctx, binding, &args).await
            }
            PhoneMethod::PhoneReleaseControl => {
                let binding = self.require_binding(&ctx)?;
                self.handle_release_control(&ctx, binding).await
            }
            PhoneMethod::PhonePressKey => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.require_input_budget(&ctx, &binding.device_id)?;
                self.with_input_budget(
                    &ctx,
                    &binding.device_id,
                    self.handle_press_key(binding, &args),
                )
                .await
            }
            PhoneMethod::PhoneWaitFor | PhoneMethod::PhoneWaitGone => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                self.handle_wait_text(&ctx, binding, &args, method == PhoneMethod::PhoneWaitFor)
                    .await
            }
            PhoneMethod::PhoneWaitStable => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                self.handle_wait_stable(&ctx, binding, &args).await
            }
            PhoneMethod::PhoneListApps => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                self.handle_list_apps(&ctx, binding, &args).await
            }
            PhoneMethod::PhoneAssert => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                let assertion = assert::parse_assertion(&args)?;
                Box::pin(self.handle_assert(&ctx, binding, &assertion)).await
            }
            PhoneMethod::PhoneSyslog
            | PhoneMethod::PhoneRecord
            | PhoneMethod::PhoneDnd
            | PhoneMethod::PhoneVoiceover
            | PhoneMethod::PhoneFiles => {
                use goat2_phone::PhoneSetting::{DoNotDisturb, ScreenReader};
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                match method {
                    PhoneMethod::PhoneSyslog => {
                        Box::pin(self.handle_syslog(&ctx, binding, &args)).await
                    }
                    PhoneMethod::PhoneRecord => {
                        Box::pin(self.handle_record(&ctx, binding, &args)).await
                    }
                    PhoneMethod::PhoneDnd => {
                        Box::pin(self.handle_setting(&ctx, binding, &args, DoNotDisturb)).await
                    }
                    PhoneMethod::PhoneVoiceover => {
                        Box::pin(self.handle_setting(&ctx, binding, &args, ScreenReader)).await
                    }
                    _ => Box::pin(self.handle_files(&ctx, binding, &args)).await,
                }
            }
            PhoneMethod::PhoneReleaseHid => {
                let binding = self.require_binding(&ctx)?;
                self.handle_release_hid(binding).await
            }
            PhoneMethod::PhoneWaitAuth => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                self.screenshot_cache.evict_device(&binding.device_id);
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.handle_wait_auth(&ctx, binding, &args).await
            }
            PhoneMethod::PhoneBatch => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                Box::pin(self.handle_batch(&ctx, binding, &args)).await
            }
            PhoneMethod::PhoneEmergencyStop => {
                let stop_all = match args.get("all") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(flag)) => *flag,
                    Some(_) => {
                        return Err(invalid_arg(
                            "phone.emergencyStop({ all }) requires a boolean all flag.",
                        ));
                    }
                };
                let report = if stop_all {
                    let mut report = self.emergency_stop_all().await;
                    if let Some(obj) = report.as_object_mut() {
                        obj.insert("scope".into(), json!("all"));
                    }
                    report
                } else if let Some(binding) = ctx.binding.as_ref() {
                    self.screenshot_cache.evict_device(&binding.device_id);
                    let mut report = serde_json::to_value(
                        self.adapter.emergency_stop_device(&binding.device_id).await,
                    )
                    .unwrap_or_else(|_| json!({ "privacyCurtainActive": true }));
                    if let Some(obj) = report.as_object_mut() {
                        obj.insert("deviceId".into(), json!(binding.device_id));
                        obj.insert("scope".into(), json!("device"));
                    }
                    report
                } else {
                    let mut report = self.emergency_stop_all().await;
                    if let Some(obj) = report.as_object_mut() {
                        obj.insert("scope".into(), json!("all"));
                    }
                    report
                };
                Ok(PhoneReply {
                    value: report,
                    effect: Effect::Started,
                    image: None,
                })
            }
        }
    }
}
