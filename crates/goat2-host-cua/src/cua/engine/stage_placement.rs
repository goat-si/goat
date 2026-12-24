//! Puts the window an agent holds in front beside GOAT, and puts it back.
//!
//! The desktop shell asks (a person turned the setting on); GOAT's own signed helper moves the window. The
//! automation driver still may not move windows. Placing needs the live foreground lease of exactly that
//! window and runs under the engine lock, so it never overlaps an agent's input. Restoring needs only the
//! record of what was moved: it works after a stop, a lock or a turned-off setting, and leaves a window the
//! person has moved since.

use super::*;
use crate::cua::helper::{HelperServiceManager, ServiceCallError};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};

const FRAME: &str = "windowFrame";
const PLACE: &str = "placeWindow";
/// Helper feature that offers both calls.
const FEATURE: &str = "placeWindow";
/// How long a request may wait for its turn. The shell gives up after 5 s.
const TURN_LIMIT: Duration = Duration::from_secs(3);
/// Well above the helper's own 2.5 s for one call: running out here costs every thread the helper connection.
const RPC_LIMIT: Duration = Duration::from_secs(6);
const RPC_WAIT: Duration = Duration::from_millis(500);
/// Points a window may differ by and still count as where GOAT put it.
const TOLERANCE: f64 = 4.0;

/// A window frame in screen points, origin at the top left of the main display.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StageFrame {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl StageFrame {
    pub fn is_valid(&self) -> bool {
        [self.x, self.y]
            .iter()
            .all(|v| v.is_finite() && v.abs() <= 100_000.0)
            && [self.w, self.h]
                .iter()
                .all(|v| v.is_finite() && (1.0..=100_000.0).contains(v))
    }

    fn same_place(&self, other: &Self) -> bool {
        (self.x - other.x).abs() <= TOLERANCE && (self.y - other.y).abs() <= TOLERANCE
    }

    fn matches(&self, other: &Self) -> bool {
        self.same_place(other)
            && (self.w - other.w).abs() <= TOLERANCE
            && (self.h - other.h).abs() <= TOLERANCE
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StageRequest {
    pub pid: u32,
    pub window_id: u64,
    pub frame: StageFrame,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum StageAnswer {
    Placed {
        frame: StageFrame,
    },
    /// Nothing moved.
    Refused {
        code: &'static str,
    },
    /// The helper did not confirm; the record is kept, so ask for a restore.
    Unknown,
    Restored,
    /// The window is no longer where GOAT put it, so it stays there.
    Left,
    /// Nothing is placed.
    None,
    /// Not possible right now; the record is kept.
    Pending,
}

/// Moves a window through the helper. Tests answer in its place.
#[async_trait]
pub(super) trait StageRpc: Send + Sync {
    fn helper(&self, driver: &CuaDriver) -> Option<String>;
    /// Keeps the helper running until the answer is dropped, whatever happens to the driver.
    async fn hold(&self, helper: &str) -> Option<Box<dyn Send + Sync>>;
    async fn call(
        &self,
        helper: &str,
        method: &'static str,
        params: Value,
        may_send: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Value, ServiceCallError>;
}

pub(super) struct HelperStage;

#[async_trait]
impl StageRpc for HelperStage {
    fn helper(&self, driver: &CuaDriver) -> Option<String> {
        driver
            .helper()
            .filter(|h| h.features.iter().any(|f| f == FEATURE))
            .map(|h| h.bundle_id.clone())
    }

    async fn hold(&self, helper: &str) -> Option<Box<dyn Send + Sync>> {
        let hold = HelperServiceManager::global()
            .hold_active_service(helper, RPC_WAIT)
            .await?;
        Some(Box::new(hold))
    }

    async fn call(
        &self,
        helper: &str,
        method: &'static str,
        params: Value,
        may_send: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Value, ServiceCallError> {
        HelperServiceManager::global()
            .call_active_service_rpc_checked(helper, method, params, RPC_LIMIT, RPC_WAIT, may_send)
            .await
    }
}

struct Placement {
    helper: String,
    app: String,
    pid: u32,
    window_id: u64,
    previous: StageFrame,
    requested: StageFrame,
    /// Where the window ended up; None while the helper's answer is missing.
    applied: Option<StageFrame>,
    _hold: Box<dyn Send + Sync>,
}

impl Placement {
    fn params(&self, frame: Option<StageFrame>) -> Value {
        params(self.pid, self.window_id, &self.app, frame)
    }

    fn put_there_by_goat(&self, now: &StageFrame) -> bool {
        match &self.applied {
            Some(applied) => now.matches(applied),
            // Without an answer the window may have only its new size or only its new place, rounded by its app.
            None => now.same_place(&self.requested) || now.same_place(&self.previous),
        }
    }
}

fn params(pid: u32, window_id: u64, app: &str, frame: Option<StageFrame>) -> Value {
    let mut params = json!({"pid": pid, "windowId": window_id, "apps": [app]});
    if let Some(frame) = frame {
        params["frame"] = json!(frame);
    }
    params
}

fn frame_of(answer: &Value) -> Option<StageFrame> {
    serde_json::from_value::<StageFrame>(answer.get("frame")?.clone())
        .ok()
        .filter(StageFrame::is_valid)
}

/// The one placement of this host. The mutex covers a whole place or restore.
#[derive(Default)]
pub(super) struct StageState {
    placed: tokio::sync::Mutex<Option<Placement>>,
    /// Raised by every restore: a placement that started before it must not move the window any more.
    withdrawn: AtomicU64,
    /// Windows moved while an agent's call held the engine. What it read of them is wrong.
    moved: std::sync::Mutex<Vec<u64>>,
}

impl CuaAppEngine {
    /// Moves the held window to `request.frame`. Run it in its own task: it must finish what it started.
    pub async fn stage_place(&self, request: StageRequest) -> StageAnswer {
        let refused = |code| StageAnswer::Refused { code };
        let turn = tokio::time::Instant::now() + TURN_LIMIT;
        let ticket = self.stage.withdrawn.load(Ordering::SeqCst);
        if !request.frame.is_valid() {
            return refused("bad_request");
        }
        let Ok(mut placed) = tokio::time::timeout_at(turn, self.stage.placed.lock()).await else {
            return refused("busy");
        };
        if placed.is_some() {
            return refused("already_staged");
        }
        let Ok(mut inner) = tokio::time::timeout_at(turn, self.inner.lock()).await else {
            return refused("busy");
        };
        if !self.is_enabled() || self.is_emergency_stopped() || self.is_session_locked() {
            return refused("computer_use_stopped");
        }
        if self
            .check_host_pid_exclusion(u64::from(request.pid))
            .is_some()
        {
            return refused("app_excluded");
        }
        let held = self.foreground_mark.get().filter(|mark| {
            mark.window.pid == request.pid
                && mark.window.window_id == request.window_id
                && inner.foreground_window_leases.contains(&(
                    mark.thread.clone(),
                    mark.run.clone(),
                    request.window_id,
                ))
        });
        let Some(held) = held else {
            return refused("not_held");
        };
        let app = inner.bound.iter().find_map(|((thread, _), bound)| {
            (thread == &held.thread && bound.window_id == request.window_id)
                .then(|| bound.bundle_id.clone())
                .flatten()
        });
        let helper = inner.driver.as_ref().and_then(|d| self.stage_rpc.helper(d));
        let (Some(app), Some(helper)) = (app, helper) else {
            return refused("unsupported");
        };
        let Some(hold) = self.stage_rpc.hold(&helper).await else {
            return refused("unsupported");
        };
        let may_send = || {
            self.stage.withdrawn.load(Ordering::SeqCst) == ticket
                && self.is_enabled()
                && !self.is_emergency_stopped()
                && !self.is_session_locked()
        };
        let read = params(request.pid, request.window_id, &app, None);
        let answer = self.stage_rpc.call(&helper, FRAME, read, &may_send).await;
        let Some(previous) = answer.ok().as_ref().and_then(frame_of) else {
            return refused("window_unavailable");
        };
        // Recorded before anything moves, so a lost answer or a cancelled request can still be undone.
        let placement = placed.insert(Placement {
            helper,
            app,
            pid: request.pid,
            window_id: request.window_id,
            previous,
            requested: request.frame,
            applied: None,
            _hold: hold,
        });
        let answer = self
            .stage_rpc
            .call(
                &placement.helper,
                PLACE,
                placement.params(Some(request.frame)),
                &may_send,
            )
            .await;
        if matches!(answer, Err(ServiceCallError::NotSent(_))) {
            *placed = None;
            return refused("withdrawn");
        }
        self.note_moved_window(request.window_id);
        self.retire_moved_windows(&mut inner);
        drop(inner);
        self.mark_staged_window(Some(request.window_id));
        match answer.ok().as_ref().and_then(frame_of) {
            Some(frame) => {
                placement.applied = Some(frame);
                StageAnswer::Placed { frame }
            }
            None => StageAnswer::Unknown,
        }
    }

    /// Puts the placed window back where it was.
    pub async fn stage_restore(&self) -> StageAnswer {
        self.stage.withdrawn.fetch_add(1, Ordering::SeqCst);
        let Ok(mut placed) = tokio::time::timeout(TURN_LIMIT, self.stage.placed.lock()).await
        else {
            return StageAnswer::Pending;
        };
        let Some(placement) = placed.as_mut() else {
            return StageAnswer::None;
        };
        // An input in progress finishes first when it is quick. A stopped engine never blocks the way back.
        let mut inner = tokio::time::timeout(Duration::from_secs(1), self.inner.lock())
            .await
            .ok();
        let now = match self.stage_call(placement, FRAME, None).await {
            Ok(answer) => frame_of(&answer),
            // Only a window that is certainly gone ends this. An app that does not answer, a minimized or a
            // full-screen window is tried again.
            Err(ServiceCallError::Refused { code, .. }) if code == "window_gone" => {
                *placed = None;
                self.mark_staged_window(None);
                return StageAnswer::Left;
            }
            Err(_) => None,
        };
        let answer = match now {
            None => return StageAnswer::Pending,
            Some(now) if now.matches(&placement.previous) => StageAnswer::Restored,
            Some(now) if placement.put_there_by_goat(&now) => {
                // Until the helper confirms, the window may be anywhere between the two places.
                placement.requested = now;
                placement.applied = None;
                self.note_moved_window(placement.window_id);
                let moved = self
                    .stage_call(placement, PLACE, Some(placement.previous))
                    .await;
                // Once more: a call that ran beside the move may have used up the first note.
                self.note_moved_window(placement.window_id);
                if moved.is_err() {
                    return StageAnswer::Pending;
                }
                StageAnswer::Restored
            }
            Some(_) => StageAnswer::Left,
        };
        if let Some(inner) = inner.as_mut() {
            self.retire_moved_windows(inner);
        }
        drop(inner);
        *placed = None;
        self.mark_staged_window(None);
        answer
    }

    async fn stage_call(
        &self,
        placement: &Placement,
        method: &'static str,
        frame: Option<StageFrame>,
    ) -> Result<Value, ServiceCallError> {
        self.stage_rpc
            .call(&placement.helper, method, placement.params(frame), &|| true)
            .await
    }

    fn note_moved_window(&self, window_id: u64) {
        self.stage
            .moved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(window_id);
    }

    /// Every call and batch starts with this, so none uses a position read before GOAT moved the window.
    pub(super) fn retire_moved_windows(&self, inner: &mut Inner) {
        let moved =
            std::mem::take(&mut *self.stage.moved.lock().unwrap_or_else(|e| e.into_inner()));
        for bound in inner.bound.values_mut() {
            if moved.contains(&bound.window_id) {
                input_reply::retire_driver_reads(bound);
            }
        }
    }

    /// The staged window keeps its border while it is staged, whatever the border setting says.
    fn mark_staged_window(&self, window_id: Option<u64>) {
        self.overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_staged(window_id);
        self.sync_overlay_settings();
    }
}
