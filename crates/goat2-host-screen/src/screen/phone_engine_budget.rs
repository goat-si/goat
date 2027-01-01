//! Input sends only when the cell can still see its outcome (#6352).
//!
//! On a physical iPhone with a busy app one input takes several seconds (the host's foreground
//! check plus the device round trip). An input started just before the cell's deadline was cut off
//! in flight and came back `unknown_outcome` even when it never landed. An input now needs
//! [`PHYSICAL_INPUT_BUDGET`] (physical phones) or [`VIRTUAL_INPUT_BUDGET`] (simulators, emulators and
//! phones the host has not identified yet) left in the cell, or it refuses `deadline_exceeded` with
//! nothing sent. Control calls (claim, release, emergency stop, HID release) never need budget.

use std::time::Duration;

use goat2_phone::Platform;

use super::*;

/// Cell time an input needs on a physical phone before it is sent.
pub(super) const PHYSICAL_INPUT_BUDGET: Duration = Duration::from_secs(10);
/// Cell time an input needs on a simulator, an emulator or an unidentified phone.
pub(super) const VIRTUAL_INPUT_BUDGET: Duration = Duration::from_secs(2);

/// Methods that send input to the phone. A change through the host's tools (`phone_engine_tools`)
/// asks for the same budget itself, because those methods also read.
pub(super) fn sends_input(method: PhoneMethod) -> bool {
    matches!(
        method,
        PhoneMethod::PhoneTap
            | PhoneMethod::PhoneType
            | PhoneMethod::PhoneSwipe
            | PhoneMethod::PhonePress
            | PhoneMethod::PhoneOpenApp
            | PhoneMethod::PhoneOpenUrl
            | PhoneMethod::PhoneClipboard
            | PhoneMethod::PhoneFillSecret
            | PhoneMethod::PhoneFillLogin
            | PhoneMethod::PhonePressKey
            | PhoneMethod::PhoneScrollUntilVisible
            | PhoneMethod::PhonePinch
            | PhoneMethod::PhoneRotate
    )
}

impl Goat2PhoneEngine {
    /// The cell time one input on `device_id` needs before it is sent.
    pub(super) fn input_budget(&self, device_id: &str) -> Duration {
        match self.adapter.cached_device_platform(device_id) {
            Some(Platform::PhysicalIos | Platform::PhysicalAndroid) => PHYSICAL_INPUT_BUDGET,
            _ => VIRTUAL_INPUT_BUDGET,
        }
    }

    /// Refuses `deadline_exceeded`, nothing sent, when the cell has less than the input budget left.
    pub(super) fn require_input_budget(
        &self,
        ctx: &PhoneCallCtx,
        device_id: &str,
    ) -> Result<(), PhoneError> {
        require_time_left(ctx, self.input_budget(device_id))
    }

    /// Runs `phone.tap` when the cell has time for the input and for the hold it asks for: a hold
    /// cut off by the cell's deadline would end with an unknown outcome.
    pub(super) async fn tap_within_budget(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        let hold = super::handlers::tap_hold(args)?.unwrap_or_default();
        let needed = self.input_budget(&binding.device_id) + hold;
        require_time_left(ctx, needed)?;
        scoped(ctx, needed, || self.handle_tap(binding, args)).await
    }

    /// Scopes the active cell input budget around an adapter write so the adapter re-checks the
    /// remaining deadline margin immediately before sending on the wire (after any slow
    /// accessibility/foreground probes).
    pub(super) fn with_input_budget<'a, F: std::future::Future + Send + 'a>(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        call: impl FnOnce() -> F,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = F::Output> + Send + 'a>> {
        scoped(ctx, self.input_budget(&binding.device_id), call)
    }
}

/// Tells a read when the cell ends, so it reads again only while there is time for the answer.
pub(super) fn with_read_budget<'a, F: std::future::Future + Send + 'a>(
    ctx: &PhoneCallCtx,
    call: impl FnOnce() -> F,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = F::Output> + Send + 'a>> {
    scoped(ctx, Duration::ZERO, call)
}

fn require_time_left(ctx: &PhoneCallCtx, needed: Duration) -> Result<(), PhoneError> {
    let left = ctx
        .deadline
        .saturating_duration_since(tokio::time::Instant::now());
    if left < needed {
        return Err(refusal("deadline_exceeded"));
    }
    Ok(())
}

fn scoped<'a, F: std::future::Future + Send + 'a>(
    ctx: &PhoneCallCtx,
    min_remaining: Duration,
    call: impl FnOnce() -> F,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = F::Output> + Send + 'a>> {
    let budget = goat2_phone::InputBudget {
        deadline: ctx.deadline,
        min_remaining,
    };
    on_heap(|| goat2_phone::scope_input_budget(budget, call()))
}

/// Makes the future of a call on the heap. Made in the caller, debug builds keep room for it in the caller's stack frame
/// while it runs, once for every call the caller could make, and a worker thread has 2 MiB.
pub(super) fn on_heap<'a, F: std::future::Future + Send + 'a>(
    call: impl FnOnce() -> F,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = F::Output> + Send + 'a>> {
    Box::pin(call())
}

/// Whether the call, or the batch step that ended it, was refused as `tainted_session`.
fn refused_as_tainted(res: &Result<PhoneReply, PhoneError>) -> bool {
    let code = match res {
        Ok(reply) => reply
            .value
            .get("refusal")
            .and_then(|refusal| refusal.get("code"))
            .and_then(Value::as_str),
        Err(err) => Some(err.code()),
    };
    code == Some("tainted_session")
}

#[async_trait]
impl PhoneEngine for Goat2PhoneEngine {
    fn finish_run(&self, run_id: &str) {
        self.screenshot_cache.forget_run(run_id);
    }

    async fn readiness(&self, thread: &ThreadId) -> PhoneReadiness {
        self.access_policy().check_readiness(thread).await
    }

    async fn call(
        &self,
        ctx: PhoneCallCtx,
        method: PhoneMethod,
        args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        if let Some(refusal) = crate::screen::phone_port::fence_refusal(&ctx.thread) {
            return Err(refusal);
        }
        let device_id_hint = ctx.binding.as_ref().map(|b| b.device_id.clone());
        // A session tainted beforehand may have been refused by the host itself.
        let clean_before = match device_id_hint.as_deref() {
            Some(dev_id) => !self.adapter.is_tainted(dev_id).await.unwrap_or(true),
            None => false,
        };
        let res = self.call_inner(ctx, method, args).await;
        if let Some(dev_id) = device_id_hint.as_deref()
            && clean_before
            && refused_as_tainted(&res)
        {
            self.adapter.note_tainted_refusal(dev_id).await;
        }
        match res {
            Ok(reply) => {
                if let Some(dev_id) = device_id_hint
                    .as_deref()
                    .or_else(|| reply.value.get("deviceId").and_then(Value::as_str))
                    && !matches!(method, PhoneMethod::PhoneBind | PhoneMethod::PhoneDescribe)
                {
                    self.diagnostics
                        .record_action(dev_id, method, "ok", reply.effect, None);
                }
                Ok(reply)
            }
            Err(err) => {
                let enriched = match device_id_hint.as_deref() {
                    Some(dev_id) => {
                        if super::surface::is_cache_evicting_refusal(Some(err.code()))
                            || err.raw_code().is_some_and(|raw| {
                                super::surface::is_cache_evicting_refusal(Some(raw.as_str()))
                            })
                        {
                            self.screenshot_cache.evict_device(dev_id);
                        }
                        let err = if err.code() == "control_paused" && err.nothing_sent() {
                            pause_refusal("control_paused", self.adapter.pause_source(dev_id))
                        } else {
                            err
                        };
                        let e = self.diagnostics.enrich_error_candidates(dev_id, err);
                        self.diagnostics.record_action(
                            dev_id,
                            method,
                            "refused",
                            e.effect(),
                            Some(e.code()),
                        );
                        e
                    }
                    None => err,
                };
                Err(enriched)
            }
        }
    }

    async fn emergency_stop_all(&self) -> Value {
        self.screenshot_cache.evict_all();
        let report = self.adapter.emergency_stop_all().await;
        serde_json::to_value(report).unwrap_or_else(|_| json!({ "privacyCurtainActive": true }))
    }

    fn attach_access_policy(&self, policy: Arc<dyn PhoneAccessPolicy>) {
        Goat2PhoneEngine::attach_access_policy(self, policy);
    }

    fn attach_state_change_notifier(&self, notifier: Arc<dyn Fn() + Send + Sync>) {
        self.adapter.set_pause_state_listener(notifier);
    }

    async fn pause_device(&self, device_id: &str) {
        self.sync_device_paused(device_id).await;
    }

    async fn resume_device(&self, device_id: &str) {
        self.sync_device_resumed(device_id).await;
    }

    async fn follow_device_resume(&self, device_id: &str) {
        self.adapter.follow_device_resume(device_id).await;
    }

    async fn stop_for_device_support_off(&self) -> Value {
        self.screenshot_cache.evict_all();
        json!(self.adapter.stop_for_device_support_off().await)
    }

    async fn resume_after_device_support_on(&self) {
        if let Err(err) = self.adapter.resume_after_device_support_on().await {
            tracing::warn!(error = %err, "some phones stayed stopped after device support was turned on");
        }
    }

    async fn resume_all(&self) -> Value {
        self.sync_resume_all().await
    }

    fn is_emergency_stopped(&self) -> bool {
        Goat2PhoneEngine::is_emergency_stopped(self)
    }

    fn is_device_stopped(&self, device_id: &str) -> bool {
        Goat2PhoneEngine::is_device_stopped(self, device_id)
    }

    fn phone_guard_sink(&self) -> Option<crate::screen::phone_port::PhoneGuardSink> {
        Some(self.guard_toggles_sink())
    }

    fn companion_registrar(&self) -> Option<Arc<dyn goat2_phone::CompanionDriverRegistrar>> {
        Some(self.adapter.clone())
    }

    fn attach_device_tools(&self, tools: Arc<dyn goat2_phone::PhoneDeviceTools>) {
        self.set_device_tools(tools);
    }

    async fn admit_companion_control(
        &self,
        device_id: &str,
        thread_id: &str,
    ) -> Result<u64, &'static str> {
        self.adapter
            .admit_companion_control(device_id, &format!("screen-cell:{thread_id}"))
            .await
    }

    fn note_human_input(
        &self,
        device_id: &str,
        kind: crate::screen::collab::HumanInputKind,
    ) -> bool {
        self.screenshot_cache.evict_device(device_id);
        self.collab_note_human_input(device_id, kind)
    }

    fn wait_auths(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<Vec<super::super::ActivePhoneWaitAuth>>> {
        Some(self.wait_auths.subscribe())
    }

    async fn revoke_device_control(&self, device_id: &str) {
        self.sync_device_control_disabled(device_id).await;
    }

    async fn release_thread_control(&self, device_id: &str, thread_id: &str) {
        let owner = format!("screen-cell:{thread_id}");
        let Some(lock) = self.adapter.lock_state(device_id).await else {
            return;
        };
        if lock.allow_control
            && !lock.paused
            && lock.owner.as_deref() == Some(owner.as_str())
            && lock.control_epoch > 0
        {
            let _ = self
                .adapter
                .release_control(device_id, Some(&owner), Some(lock.control_epoch))
                .await;
        }
    }

    fn pause_source(&self, device_id: &str) -> Option<&'static str> {
        self.adapter.pause_source(device_id).map(|s| s.as_str())
    }

    async fn recover_transition_pause(&self, device_id: &str, may_start: bool) -> bool {
        self.screenshot_cache.evict_device(device_id);
        self.adapter
            .recover_transition_pause(device_id, may_start, &|| self.is_person_active(device_id))
            .await
    }

    async fn clear_ephemeral_pause(&self, device_id: &str) {
        self.sync_clear_ephemeral_pause(device_id).await;
    }

    async fn control_lease(&self, device_id: &str) -> Option<super::super::PhoneControlLease> {
        self.adapter
            .lock_state(device_id)
            .await
            .map(|lock| super::super::PhoneControlLease {
                owner: lock.owner,
                control_epoch: lock.control_epoch,
            })
    }
}
