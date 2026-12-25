//! The last picture of the window an agent used, taken when its run ends.
//!
//! [CuaAppEngine::finish_cursor_run] is the one hook every finished run passes. It only queues the run's id;
//! the worker takes the picture afterwards. It never asks a person, never starts or restarts a driver, and
//! gives up whenever anything else is using the computer.

use super::*;
use crate::cua::desktop::ephemeral_screenshot::EphemeralWindowFrame;
use std::time::Instant;

/// Longer than this and there is no picture: the next call waits for the engine meanwhile.
const CAPTURE_LIMIT: Duration = Duration::from_secs(2);
const MAX_THREADS: usize = 256;

/// Why a read may look at the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Admission {
    /// Checks the app's approval, asking the person when there is none yet.
    Ask,
    /// The run's own last input was admitted to this window; [final_capture_ready] rechecked it.
    LastInput,
}

impl CuaAppEngine {
    /// Starts taking a last picture for runs that end. Without it runs end as before.
    pub fn start_run_end_worker(self: &Arc<Self>) {
        let (ended, mut runs) = tokio::sync::mpsc::unbounded_channel::<String>();
        if self.ended_runs.set(ended).is_err() {
            return;
        }
        let engine = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Some(run) = runs.recv().await {
                let Some(engine) = engine.upgrade() else {
                    return;
                };
                engine.run_ended(&run).await;
            }
        });
    }

    pub(super) fn note_run_ended(&self, run_id: &str) {
        if let Some(ended) = self.ended_runs.get() {
            let _ = ended.send(run_id.to_owned());
        }
    }

    async fn run_ended(&self, run_id: &str) {
        let mut guard = self.inner.lock().await;
        let inner = &mut *guard;
        inner
            .foreground_window_leases
            .retain(|(_, run, _)| run.as_str() != run_id);
        let last = inner
            .last_input
            .iter()
            .find(|(_, ctx)| ctx.run_id.as_str() == run_id)
            .map(|(thread, _)| thread.clone());
        let Some(mut ctx) = last.and_then(|thread| inner.last_input.remove(&thread)) else {
            return;
        };
        if !self.final_capture_ready(inner, &ctx).await {
            return;
        }
        ctx.deadline = tokio::time::Instant::now() + CAPTURE_LIMIT;
        let activity = self.activity_handle();
        let session = activity.session_expiry(&ctx.thread);
        let shot = self
            .capture_ephemeral_locked(inner, &ctx, &json!({}), Admission::LastInput)
            .await;
        if shot.is_ok()
            && let Some(binding) = ctx.binding
        {
            inner
                .ephemeral_frames
                .shelve_final(&ctx.thread, binding.window_id, Instant::now());
        }
        // Taking the picture is no use of the computer: nothing of it may outlast the run. Still under the
        // engine lock, so a newer run's own traces are never touched.
        activity.put_session_expiry(&ctx.thread, session);
        self.clear_live_targets(&ctx.thread);
        self.unbind_run_overlay(run_id);
    }

    /// Everything a read would otherwise ask for or repair. Any doubt means no picture.
    async fn final_capture_ready(&self, inner: &mut Inner, ctx: &AppCallCtx) -> bool {
        self.drain_revocations(inner);
        if self.desk.plan_mode(&ctx.thread).await {
            return false;
        }
        if !self.may_show_final_frame()
            || self.pause().is_paused()
            || self.is_stop_fenced()
            || goat2_contracts::is_remote_app_thread(&ctx.thread)
            || !self
                .in_flight_threads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        {
            return false;
        }
        let Some(bound) = Self::bound_key(ctx).and_then(|key| inner.bound.get(&key)) else {
            return false;
        };
        let app = bound.bundle_id.as_deref().unwrap_or(&bound.app_id);
        if matches!(
            self.desk.answer(&ctx.thread, &ctx.run_id, app).await,
            Some(AppAnswer::Deny)
        ) {
            return false;
        }
        let person = inner
            .person_runs
            .get(&(ctx.thread.clone(), ctx.run_id.clone()))
            .copied()
            .unwrap_or(false);
        let denied = matches!(
            inner
                .approvals
                .verdict_in_run(&ctx.thread, &ctx.run_id, app, person),
            AppVerdict::Denied | AppVerdict::Excluded
        );
        let healthy = inner
            .driver
            .as_ref()
            .is_some_and(|driver| !driver.is_connection_lost())
            && [0, inner.generation].contains(&bound.connection_generation)
            && !inner.timeout_suspect
            && !inner.session_recycle_pending
            && !inner.unconfirmed_stop_fence
            && inner.crash_loop_cooldown_until.is_none()
            && !self
                .capture_cancel_dirty
                .load(std::sync::atomic::Ordering::Acquire);
        healthy && !denied && !crate::cua::approvals::is_excluded(app)
    }

    fn may_show_final_frame(&self) -> bool {
        self.is_enabled()
            && self.screen_capture_enabled()
            && !self.is_emergency_stopped()
            && !self.is_session_locked()
    }

    /// The last picture of `thread`, once. None after a stop, a lock or a turned-off setting, also when
    /// that happened while this call waited.
    pub async fn take_final_frame(&self, thread: &ThreadId) -> Option<EphemeralWindowFrame> {
        if !self.may_show_final_frame() {
            return None;
        }
        let mut inner = self.inner.lock().await;
        if !self.may_show_final_frame() {
            inner.ephemeral_frames.purge_all();
            return None;
        }
        inner.ephemeral_frames.take_final(thread, Instant::now())
    }
}

impl Inner {
    /// Remembers the thread's newest admitted input, and forgets the picture of an earlier run.
    pub(super) fn note_admitted_input(&mut self, ctx: &AppCallCtx) {
        self.ephemeral_frames.forget_final(&ctx.thread);
        if self.last_input.len() >= MAX_THREADS && !self.last_input.contains_key(&ctx.thread) {
            self.last_input.clear();
        }
        let mut ctx = ctx.clone();
        ctx.secret_requests = None;
        self.last_input.insert(ctx.thread.clone(), ctx);
    }
}
