//! The wait for a window to settle after an input, through the driver's own event listeners where it
//! has them and the window list otherwise.
use super::silent_freeze::whole_rows;
use super::*;
use crate::cua::capabilities::WAIT_FOR_WINDOW_SETTLE_TOOL;
use crate::cua::cursor_sync::{host_cursor_session_for_generation, with_cursor_session_for};
use crate::cua::desktop::bound::build_desktop_read_args;
use crate::cua::desktop::driver_replies::driver_refusal_code;
use crate::cua::desktop::observe::{CELL_RESERVE_MS, MIN_CALL_MS, note_event_quiet};
use crate::cua::desktop::observe_read::READ_BOUNDS;
use crate::cua::desktop::settle::{
    SettleProbe, WindowSettleOptions, uia_settle_bounds, wait_for_window_settle,
};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// How long the helper is given to finish the read of a settle that ended before it. The helper
/// bounds that read to one second.
const DRAIN_LIMIT_MS: i64 = 1_500;
const DRAIN_POLL: Duration = Duration::from_millis(50);
/// How long the read that ends a helper settle may take. The input it follows has landed already,
/// so its result must not wait for an app that stopped answering.
const FINISH_READ_LIMIT_MS: i64 = 2_000;

/// The settle one input asked for.
#[derive(Debug, Clone, Copy)]
pub(super) struct SettleRequest {
    opts: WindowSettleOptions,
    /// The caller asked for it. A raise settles by default and then only checks the window list,
    /// because a helper settle reads the window's accessibility tree twice.
    explicit: bool,
}

impl SettleRequest {
    pub(super) fn from_args(tool: &str, args: &Map<String, Value>) -> Option<Self> {
        if let Some(opts) = WindowSettleOptions::from_args(args) {
            return Some(Self {
                opts,
                explicit: true,
            });
        }
        (tool == "bring_to_front"
            && args.get("settle") != Some(&Value::Bool(false))
            && args.get("fast") != Some(&Value::Bool(true)))
        .then_some(Self {
            opts: WindowSettleOptions::default(),
            explicit: false,
        })
    }
}

impl CuaAppEngine {
    /// Waits for the input's window to settle and adds the outcome to its reply. An input that was
    /// refused changed nothing, so nothing is waited for.
    pub(super) async fn settle_after_input(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        request: SettleRequest,
        out: &mut AppReply,
    ) -> Result<(), AppError> {
        let Some((pid, window_id)) = inner.bound.get(key).map(|b| (b.pid, b.window_id)) else {
            return Ok(());
        };
        if window_id == 0
            || out.value.get("category").and_then(Value::as_str) == Some("refused")
            || self.is_emergency_stopped()
            || self.pause().is_paused()
        {
            return Ok(());
        }
        let session = host_cursor_session_for_generation(inner.generation);
        let Some(driver) = inner.driver.as_ref().filter(|d| !d.is_connection_lost()) else {
            return Ok(());
        };
        let via = SettleVia {
            engine: self,
            driver,
            session,
            explicit: request.explicit,
            read: Mutex::new(None),
            fenced: AtomicBool::new(false),
        };
        let settled = wait_for_window_settle(
            &via,
            pid,
            window_id,
            request.opts,
            deadline_ms(ctx.deadline),
        )
        .await;
        let fenced = via.fenced.load(Ordering::Acquire);
        let read = via.read.into_inner().unwrap_or_else(|e| e.into_inner());
        if let Some(rows) = read.and_then(|state| whole_rows(&state, window_id)) {
            Self::carry_read_tokens(inner, ctx, &rows);
        }
        if fenced {
            // The helper still refuses every call but a read of this window. A new session has no
            // such state, and the next call starts it.
            inner.session_recycle_pending = true;
        }
        let value = match settled {
            Ok(settled) => {
                if let Some(quiet) = settled.native_quiet_ms()
                    && let Some(bound) = inner.bound.get_mut(key)
                {
                    note_event_quiet(bound, quiet);
                }
                settled.to_json()
            }
            Err(err) if err.code == "stopped_by_person" => {
                return Err(AppError::new(
                    "stopped_by_person",
                    "A person stopped computer use.",
                    Effect::Unknown,
                ));
            }
            Err(err) => json!({
                "settled": false,
                "outcome": "pending",
                "reason": err.code,
                "observed_quiet_ms": 0,
                "samples": 0,
            }),
        };
        if let Some(map) = out.value.as_object_mut() {
            map.insert("settle".into(), value);
        }
        Ok(())
    }
}

/// The driver as one settle uses it.
struct SettleVia<'a> {
    engine: &'a CuaAppEngine,
    driver: &'a CuaDriver,
    /// The session of this driver generation. The helper ties an unfinished settle to it, and only
    /// a read in the same session ends that state.
    session: String,
    explicit: bool,
    /// The last whole read the settle made. It retired the tokens of every read before it.
    read: Mutex<Option<Value>>,
    /// The helper still waits for a read of the window that did not come.
    fenced: AtomicBool,
}

impl SettleVia<'_> {
    async fn call(
        &self,
        tool: &str,
        args: Value,
        deadline_ms: i64,
    ) -> Result<Value, Box<ScreenRunError>> {
        let reply = self
            .driver
            .call_envelope(tool, args, instant_of(deadline_ms))
            .await;
        if self
            .engine
            .dispatch_embedded_daemon_signals_for_driver(self.driver, &reply.envelope)
        {
            return Err(Box::new(fail("stopped_by_person", "Stopped computer use.")));
        }
        Ok(reply.envelope)
    }

    fn keep_read(&self, state: &Value) {
        *self.read.lock().unwrap_or_else(|e| e.into_inner()) = Some(state.clone());
    }

    /// A helper settle that read the window but handed no read over leaves the helper refusing
    /// other calls until the window is read in full. Reads it, once the helper has drained its own.
    async fn finish_reads(
        &self,
        pid: u64,
        window_id: u64,
        deadline_ms: i64,
    ) -> Result<(), Box<ScreenRunError>> {
        let args = with_cursor_session_for(
            build_desktop_read_args(
                pid,
                window_id,
                false,
                false,
                false,
                READ_BOUNDS[0],
                None,
                None,
            ),
            &self.session,
        );
        let last_ms = deadline_ms.saturating_sub(CELL_RESERVE_MS);
        let drained_by = now_ms().saturating_add(DRAIN_LIMIT_MS).min(last_ms);
        loop {
            let read_by = now_ms().saturating_add(FINISH_READ_LIMIT_MS).min(last_ms);
            if read_by.saturating_sub(now_ms()) < MIN_CALL_MS {
                self.fenced.store(true, Ordering::Release);
                return Ok(());
            }
            let reply = self.call("get_window_state", args.clone(), read_by).await?;
            let code = driver_refusal_code(&reply);
            if code == Some("busy") && now_ms() < drained_by {
                tokio::time::sleep(DRAIN_POLL).await;
                continue;
            }
            let state = driver_value(&reply);
            let read = driver_error(&reply, Some("get_window_state"), Some(&args)).is_none()
                && state.is_some_and(|s| {
                    s.get("snapshot_id").is_some_and(Value::is_string)
                        || s.get("degraded") == Some(&Value::Bool(true))
                });
            if read && let Some(state) = state {
                self.keep_read(state);
            }
            if !read && code != Some("window_id_not_found") {
                self.fenced.store(true, Ordering::Release);
            }
            return Ok(());
        }
    }
}

#[async_trait]
impl SettleProbe for SettleVia<'_> {
    async fn try_native_settle(
        &self,
        pid: u64,
        window_id: u64,
        opts: WindowSettleOptions,
        deadline_ms: i64,
    ) -> Option<Result<Value, Box<ScreenRunError>>> {
        let caps = self.driver.probe_capabilities().await;
        let tool = WAIT_FOR_WINDOW_SETTLE_TOOL;
        let by_helper = self.driver.helper_answers(tool);
        let allowed = if by_helper {
            self.explicit && caps.native_settle_noisy_ceiling
        } else if cfg!(windows) {
            self.driver.allow_advertised_settle(&caps)
        } else {
            caps.native_wait_for_window_settle && self.driver.manifest_allows_tool(tool)
        };
        if !allowed {
            return None;
        }
        let (quiet_ms, timeout_ms) = if cfg!(windows) {
            uia_settle_bounds(opts.quiet_ms, opts.timeout_ms)
        } else {
            (opts.quiet_ms, opts.timeout_ms)
        };
        let mut args = json!({
            "pid": pid,
            "window_id": window_id,
            "quiet_ms": quiet_ms,
            "timeout_ms": timeout_ms,
        });
        if caps.native_settle_noisy_ceiling {
            args["noisy_ceiling_ms"] = json!(opts.noisy_ceiling_ms);
        }
        if by_helper {
            args = with_cursor_session_for(args, &self.session);
        }
        let reply = match self.call(tool, args.clone(), deadline_ms).await {
            Ok(reply) => reply,
            Err(stopped) => return Some(Err(stopped)),
        };
        let state = driver_value(&reply);
        let sample = state.and_then(|s| s.get("sample"));
        let error = driver_error(&reply, Some(tool), Some(&args));
        if by_helper {
            // Coverage is only listed once the helper watches the window and starts to read it.
            let watched = state
                .and_then(|s| s.pointer("/settle/coverage"))
                .and_then(Value::as_array)
                .is_some_and(|c| !c.is_empty());
            let withheld = sample.is_some_and(|s| s["unavailable"] == json!(true)) && watched;
            if (withheld || driver_refusal_code(&reply) == Some("sample_failed"))
                && let Err(stopped) = self.finish_reads(pid, window_id, deadline_ms).await
            {
                return Some(Err(stopped));
            }
        }
        if let Some(error) = error {
            // Waiting changes nothing, so listeners that refuse are replaced by the window list.
            if matches!(error.code, "stopped_by_person" | "screen_locked") {
                return Some(Err(Box::new(error)));
            }
            if by_helper {
                let reason = driver_refusal_code(&reply).unwrap_or(error.code);
                return Some(Ok(
                    json!({"settle": {"outcome": "unsupported", "reason": reason}}),
                ));
            }
            return if cfg!(windows) {
                None
            } else {
                Some(Err(Box::new(error)))
            };
        }
        if let Some(state) = state
            && sample.is_some_and(|s| s["unavailable"] == json!(false))
        {
            self.keep_read(state);
        }
        Some(Ok(state.cloned().unwrap_or(Value::Null)))
    }

    async fn list_windows(&self, pid: u64, deadline_ms: i64) -> Result<Value, Box<ScreenRunError>> {
        let args = json!({"pid": pid});
        let reply = self.call("list_windows", args.clone(), deadline_ms).await?;
        if let Some(error) = driver_error(&reply, Some("list_windows"), Some(&args)) {
            return Err(Box::new(error));
        }
        Ok(driver_value(&reply).cloned().unwrap_or(Value::Null))
    }

    fn now_ms(&self) -> i64 {
        now_ms()
    }

    async fn sleep_ms(&self, ms: i64) {
        tokio::time::sleep(Duration::from_millis(ms.max(0) as u64)).await;
    }
}
