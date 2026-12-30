//! Synchronous QuickJS evaluation for a future per-thread screen child.
//!
//! This is not a sandbox or a host-call interface; run it in the isolated child. A cell is a
//! global script with top-level await. `screen.state` and other globals persist until `reset`.
//! Suspended promises require reset, since their code could otherwise resume in a later cell.
//! Likewise, queued jobs left by an interrupted cell require reset. Promise tracking retains
//! at most 8192 promises per cell; exceeding that conservative bound also requires reset.
//! There is no external event loop in this primitive.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use rquickjs::promise::{PromiseHookType, PromiseState};
use rquickjs::{Context, Ctx, Error as JsError, Function, Persistent, Runtime, Value};
use serde_json::Value as JsonValue;

// v1: ScreenRunLimits.ts:3 and ScreenRunChild.ts:128-131,295-301,493-526 @ 916b5ccc1b2.
pub const SOURCE_BYTES: usize = 64 * 1024;
pub const RETURN_BYTES: usize = 64 * 1024;
pub const CONSOLE_BYTES: usize = 16 * 1024;
pub const CONSOLE_LINES: usize = 64;
pub const MEMORY_BYTES: usize = 16 * 1024 * 1024;
pub const STACK_BYTES: usize = 256 * 1024;
pub const SYNC_CPU_SLICE: Duration = Duration::from_millis(60);
pub const DANGEROUS_GLOBALS: [&str; 3] = ["WebAssembly", "Atomics", "SharedArrayBuffer"];
pub const PROTOCOL_FRAME_BYTES: usize = 1024 * 1024;
pub const CODE_RETURN_BYTES: usize = 512 * 1024;
pub const CODE_CONSOLE_BYTES: usize = 64 * 1024;
pub const CODE_CONSOLE_LINES: usize = 256;
pub const CODE_CALLS_PER_CELL: usize = 128;
pub const CODE_PENDING_CALLS: usize = 32;
pub const CODE_PARALLEL_MAX: usize = 32;
const ERROR_NAME_BYTES: usize = 80;
const ERROR_MESSAGE_BYTES: usize = 1024;

/// Default limits and lowering-only ceilings for Universal Code Mode (`mode: "code"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeCellLimits {
    pub source_bytes: usize,
    pub arg_bytes: usize,
    pub return_bytes: usize,
    pub console_bytes: usize,
    pub console_lines: usize,
    pub heap_bytes: usize,
    pub stack_bytes: usize,
    pub cell_wall_ms: u64,
    pub calls_per_cell: usize,
    pub pending_calls: usize,
    pub parallel_max: usize,
}

impl Default for CodeCellLimits {
    fn default() -> Self {
        Self {
            source_bytes: SOURCE_BYTES,
            arg_bytes: SOURCE_BYTES,
            return_bytes: CODE_RETURN_BYTES,
            console_bytes: CODE_CONSOLE_BYTES,
            console_lines: CODE_CONSOLE_LINES,
            heap_bytes: MEMORY_BYTES,
            stack_bytes: STACK_BYTES,
            cell_wall_ms: 30_000,
            calls_per_cell: CODE_CALLS_PER_CELL,
            pending_calls: CODE_PENDING_CALLS,
            parallel_max: CODE_PARALLEL_MAX,
        }
    }
}

/// Deletes dangerous globals from `globalThis` before any guest code runs, failing closed if any
/// entry remains present.
pub fn strip_dangerous_globals(ctx: &Ctx<'_>) -> rquickjs::Result<()> {
    let globals = ctx.globals();
    for name in DANGEROUS_GLOBALS {
        if globals.contains_key(name)? {
            globals.remove(name)?;
        }
        if globals.contains_key(name)? {
            return Err(JsError::Unknown);
        }
    }
    Ok(())
}

/// Monotonic thread CPU timestamp (nanoseconds) from `CLOCK_THREAD_CPUTIME_ID` on Unix and
/// `GetThreadTimes` on Windows, which moves in steps of one clock tick, 15.6 ms by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CpuTimestamp(u128);

impl CpuTimestamp {
    #[cfg(unix)]
    pub fn now() -> Option<Self> {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is a valid, aligned out-pointer to `libc::timespec`.
        if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) } == 0
            && ts.tv_sec >= 0
            && ts.tv_nsec >= 0
        {
            let ns = (ts.tv_sec as u128)
                .saturating_mul(1_000_000_000)
                .saturating_add(ts.tv_nsec as u128);
            Some(Self(ns))
        } else {
            None
        }
    }

    #[cfg(windows)]
    pub fn now() -> Option<Self> {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThread() -> *mut std::ffi::c_void;
            fn GetThreadTimes(
                thread: *mut std::ffi::c_void,
                created: *mut u64,
                exited: *mut u64,
                kernel: *mut u64,
                user: *mut u64,
            ) -> i32;
        }
        let [mut created, mut exited, mut kernel, mut user] = [0_u64; 4];
        // SAFETY: the pseudo handle needs no closing, and each out-pointer is a live, aligned `u64`,
        // which has the size and little-endian layout of the `FILETIME` written to it.
        let ok = unsafe {
            GetThreadTimes(
                GetCurrentThread(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        };
        // FILETIME counts 100 ns.
        (ok != 0).then(|| Self((u128::from(kernel) + u128::from(user)) * 100))
    }

    pub fn checked_add(self, duration: Duration) -> Self {
        Self(self.0.saturating_add(duration.as_nanos()))
    }

    pub fn saturating_duration_since(self, earlier: Self) -> Duration {
        let ns = self.0.saturating_sub(earlier.0);
        let secs = (ns / 1_000_000_000).min(u64::MAX as u128) as u64;
        let subsec_nanos = (ns % 1_000_000_000) as u32;
        Duration::new(secs, subsec_nanos)
    }
}

/// Deadline for a single synchronous JS slice, in thread CPU time so OS preemption under load never
/// counts against guest work. The same wall time must pass too: the coarse Windows clock alone
/// reports 60 ms after as little as 47 ms. Without a thread clock only the wall time counts.
#[derive(Clone, Copy)]
pub struct SyncSliceDeadline {
    cpu: Option<CpuTimestamp>,
    wall: Instant,
}

impl SyncSliceDeadline {
    pub fn arm(slice: Duration, cell_end: Instant) -> Self {
        Self {
            cpu: CpuTimestamp::now().map(|now| now.checked_add(slice)),
            wall: (Instant::now() + slice).min(cell_end),
        }
    }

    pub fn is_expired(self, wall_now: Instant) -> bool {
        wall_now >= self.wall
            && self.cpu.is_none_or(|end| {
                // Fail closed if the thread CPU clock stops reporting mid-slice.
                CpuTimestamp::now().is_none_or(|now| now >= end)
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Completed,
    Failed,
    Deadline,
    ResourceExhausted,
    OutputLimit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestError {
    pub name: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Evaluation {
    pub status: Status,
    /// `None` means no JSON value (including JS `undefined`); `Some(Null)` is explicit null.
    pub value: Option<JsonValue>,
    pub error: Option<GuestError>,
    pub console: Vec<String>,
    pub console_truncated: bool,
    pub value_truncated: bool,
}

impl Evaluation {
    fn empty(status: Status) -> Self {
        Self {
            status,
            value: None,
            error: None,
            console: Vec::new(),
            console_truncated: false,
            value_truncated: false,
        }
    }

    fn failure(status: Status, name: &str, message: &str) -> Self {
        let mut result = Self::empty(status);
        result.error = Some(GuestError {
            name: name.to_owned(),
            message: message.to_owned(),
        });
        result
    }
}

#[derive(Default)]
struct Capture {
    lines: Vec<String>,
    bytes: usize,
    truncated: bool,
}

#[derive(Clone, Copy)]
struct InterruptBudget {
    cell_end: Instant,
    slice_end: SyncSliceDeadline,
}

type Deadline = Rc<Cell<Option<InterruptBudget>>>;

fn deadline_exceeded_message(
    deadline: &Deadline,
    slice_tripped: &Rc<Cell<bool>>,
) -> Option<&'static str> {
    if deadline.get().is_some_and(|b| Instant::now() >= b.cell_end) {
        Some("Cell deadline exceeded.")
    } else if slice_tripped.get() {
        Some("Synchronous CPU slice exceeded.")
    } else {
        None
    }
}

/// Owns one runtime and context. Construct and use it on the same thread.
pub struct ScreenCell {
    // Context precedes runtime so it is dropped first.
    context: Context,
    runtime: Runtime,
    deadline: Deadline,
    slice_tripped: Rc<Cell<bool>>,
    capture: Rc<RefCell<Capture>>,
    needs_reset: bool,
    promises: Rc<RefCell<Vec<Persistent<Value<'static>>>>>,
    promise_overflow: Rc<Cell<bool>>,
}

impl ScreenCell {
    pub fn new() -> rquickjs::Result<Self> {
        let runtime = Runtime::new()?;
        runtime.set_memory_limit(MEMORY_BYTES);
        runtime.set_max_stack_size(STACK_BYTES);
        let promises = Rc::new(RefCell::new(Vec::new()));
        let promise_overflow = Rc::new(Cell::new(false));
        let tracked = Rc::clone(&promises);
        let overflow = Rc::clone(&promise_overflow);
        runtime.set_promise_hook(Some(Box::new(move |ctx, kind, value, _| {
            if kind == PromiseHookType::Init {
                let mut promises = tracked.borrow_mut();
                if promises.len() < 8192 {
                    promises.push(Persistent::save(&ctx, value));
                } else {
                    overflow.set(true);
                }
            }
        })));
        let deadline: Deadline = Rc::new(Cell::new(None));
        let slice_tripped = Rc::new(Cell::new(false));
        let interrupt_deadline = Rc::clone(&deadline);
        let interrupt_slice_tripped = Rc::clone(&slice_tripped);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let Some(budget) = interrupt_deadline.get() else {
                return false;
            };
            let now = Instant::now();
            if now >= budget.cell_end {
                return true;
            }
            if budget.slice_end.is_expired(now) {
                interrupt_slice_tripped.set(true);
                return true;
            }
            false
        })));
        let context = Context::full(&runtime)?;
        let capture = Rc::new(RefCell::new(Capture::default()));
        context.with(|ctx| {
            strip_dangerous_globals(&ctx)?;
            let capture = Rc::clone(&capture);
            let log = Function::new(ctx.clone(), move |line: rquickjs::String<'_>| {
                let text = line.to_cstring()?;
                let bytes = text.as_bytes();
                let mut output = capture.borrow_mut();
                if output.lines.len() >= CONSOLE_LINES
                    || bytes.len() > CONSOLE_BYTES.saturating_sub(output.bytes)
                {
                    output.truncated = true;
                } else {
                    // QuickJS can represent lone surrogates; lossy UTF-8 may be longer.
                    let line = String::from_utf8_lossy(bytes);
                    if line.len() > CONSOLE_BYTES.saturating_sub(output.bytes) {
                        output.truncated = true;
                    } else {
                        output.bytes += line.len();
                        output.lines.push(line.into_owned());
                    }
                }
                Ok::<(), JsError>(())
            })?;
            // Adapted from ScreenTargetPrelude.ts:869,891 @ 916b5ccc1b2. The capture function
            // is lexical, not a guest-replaceable global; screen.state itself is a plain object.
            let install: Function = ctx.eval(
                "(capture => { const stringify = String; globalThis.screen = Object.freeze({state: {}}); \
                 globalThis.console = Object.freeze({log: (...args) => capture(args.map(stringify).join(' '))}); })",
            )?;
            install.call::<_, ()>((log,))
        })?;
        Ok(Self {
            context,
            runtime,
            deadline,
            slice_tripped,
            capture,
            needs_reset: false,
            promises,
            promise_overflow,
        })
    }

    /// Replaces the entire runtime, clearing globals, state, queued jobs, and prior limits.
    /// If creation fails the old instance is left intact.
    pub fn reset(&mut self) -> rquickjs::Result<()> {
        *self = Self::new()?;
        Ok(())
    }

    /// Evaluates source under a wall-clock budget, including jobs, serialization and error reads.
    /// Limits apply to UTF-8 bytes. The returned console is per evaluation, not per runtime.
    pub fn evaluate(&mut self, source: &str, timeout: Duration) -> Evaluation {
        if self.needs_reset {
            return Evaluation::failure(
                Status::Failed,
                "Error",
                "Reset is required before another cell.",
            );
        }
        if source.len() > SOURCE_BYTES {
            return Evaluation::failure(
                Status::Failed,
                "RangeError",
                "Source exceeds the 64 KiB limit.",
            );
        }
        if timeout.is_zero() {
            return Evaluation::failure(
                Status::Deadline,
                "Error",
                "Cell deadline expired before execution.",
            );
        }
        self.promises.borrow_mut().clear();
        self.promise_overflow.set(false);
        self.slice_tripped.set(false);
        *self.capture.borrow_mut() = Capture::default();
        let now = Instant::now();
        let cell_end = now + timeout;
        let slice_end = SyncSliceDeadline::arm(SYNC_CPU_SLICE, cell_end);
        self.deadline.set(Some(InterruptBudget {
            cell_end,
            slice_end,
        }));
        let mut pending = false;
        let mut result = self.context.with(|ctx| {
            let run = || -> rquickjs::Result<Value<'_>> {
                let promise = ctx.eval_promise(source)?;
                // QuickJS async global evaluation resolves to a completion record { value }.
                let completion: Value = promise.finish()?;
                let mut value: Value = completion
                    .as_object()
                    .ok_or(JsError::Unknown)?
                    .get("value")?;
                // Top-level await and expression promises both need to settle.
                while let Some(promise) = value.as_promise() {
                    value = promise.finish()?;
                }
                ctx.drain_jobs().map_err(|job| match job.into_value(&ctx) {
                    Ok(value) => ctx.throw(value),
                    Err(error) => error,
                })?;
                Ok(value)
            };
            match run() {
                Ok(value) => {
                    let result = serialize(&ctx, value, &self.deadline, &self.slice_tripped);
                    if result.status == Status::Completed || result.status == Status::OutputLimit {
                        // `toJSON` can queue work too; do not let it leak into the next cell.
                        if let Err(job) = ctx.drain_jobs() {
                            let error = match job.into_value(&ctx) {
                                Ok(value) => ctx.throw(value),
                                Err(error) => error,
                            };
                            return evaluation_error(
                                &ctx,
                                error,
                                &self.deadline,
                                &self.slice_tripped,
                            );
                        }
                    }
                    result
                }
                Err(JsError::WouldBlock) => {
                    pending = true;
                    Evaluation::failure(
                        Status::Failed,
                        "Error",
                        "Promise did not settle; reset is required.",
                    )
                }
                Err(error) => evaluation_error(&ctx, error, &self.deadline, &self.slice_tripped),
            }
        });
        if let Some(message) = deadline_exceeded_message(&self.deadline, &self.slice_tripped)
            && result.status != Status::Deadline
        {
            result = Evaluation::failure(Status::Deadline, "Error", message);
        }
        self.deadline.set(None);
        self.slice_tripped.set(false);
        let promises = std::mem::take(&mut *self.promises.borrow_mut());
        let suspended = self.context.with(|ctx| {
            // eval_promise creates the first promise for the script itself. If evaluation
            // throws, QuickJS may leave that internal completion promise pending.
            promises.into_iter().skip(1).any(|promise| {
                promise
                    .restore(&ctx)
                    .ok()
                    .and_then(|value| {
                        value
                            .as_promise()
                            .map(|promise| promise.state() == PromiseState::Pending)
                    })
                    .unwrap_or(true)
            })
        });
        self.needs_reset =
            pending || suspended || self.promise_overflow.get() || self.runtime.is_job_pending();
        if (suspended || self.promise_overflow.get())
            && matches!(result.status, Status::Completed | Status::OutputLimit)
        {
            result = Evaluation::failure(
                Status::Failed,
                "Error",
                if self.promise_overflow.get() {
                    "Promise tracking limit reached; reset is required."
                } else {
                    "A promise remains suspended; reset is required."
                },
            );
        }
        let output = std::mem::take(&mut *self.capture.borrow_mut());
        result.console = output.lines;
        result.console_truncated = output.truncated;
        if result.status == Status::Completed && output.truncated {
            result.status = Status::OutputLimit;
        }
        result
    }
}

fn serialize<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
    deadline: &Deadline,
    slice_tripped: &Rc<Cell<bool>>,
) -> Evaluation {
    let json = match ctx.json_stringify(value) {
        Ok(Some(json)) => json,
        Ok(None) => return Evaluation::empty(Status::Completed),
        Err(error) => return evaluation_error(ctx, error, deadline, slice_tripped),
    };
    let text = match json.to_cstring() {
        Ok(text) => text,
        Err(error) => return evaluation_error(ctx, error, deadline, slice_tripped),
    };
    if text.as_bytes().len() > RETURN_BYTES {
        let mut result = Evaluation::empty(Status::OutputLimit);
        result.value_truncated = true;
        return result;
    }
    match serde_json::from_slice(text.as_bytes()) {
        Ok(value) => {
            let mut result = Evaluation::empty(Status::Completed);
            result.value = Some(value);
            result
        }
        Err(_) => Evaluation::failure(Status::Failed, "Error", "Could not decode the JSON result."),
    }
}

// Only copy a bounded prefix into Rust, including when a guest throws a huge string.
fn bounded_string(value: &Value<'_>, limit: usize) -> Option<String> {
    let string = value.as_string()?.clone().to_cstring().ok()?;
    let bytes = string.as_bytes();
    let mut result = String::new();
    for ch in String::from_utf8_lossy(&bytes[..bytes.len().min(limit)]).chars() {
        if result.len() + ch.len_utf8() > limit {
            break;
        }
        result.push(ch);
    }
    Some(result)
}

fn property_string(value: &Value<'_>, key: &str, limit: usize) -> Option<String> {
    let object = value.as_object()?;
    match object.get::<_, Value<'_>>(key) {
        Ok(value) => bounded_string(&value, limit),
        Err(error) => {
            if matches!(error, JsError::Exception) {
                object.ctx().catch();
            }
            None
        }
    }
}

// v1 bounds guest errors and distinguishes deadline and allocation failure at
// ScreenRunChild.ts:158-160,580-601 @ 916b5ccc1b2. Stack exhaustion is also a resource limit.
fn evaluation_error(
    ctx: &Ctx<'_>,
    error: JsError,
    deadline: &Deadline,
    slice_tripped: &Rc<Cell<bool>>,
) -> Evaluation {
    let thrown = if matches!(error, JsError::Exception) {
        Some(ctx.catch())
    } else {
        None
    };
    if let Some(message) = deadline_exceeded_message(deadline, slice_tripped) {
        return Evaluation::failure(Status::Deadline, "Error", message);
    }
    if matches!(error, JsError::Allocation) {
        return Evaluation::failure(
            Status::ResourceExhausted,
            "Error",
            "QuickJS allocation failed.",
        );
    }
    let Some(thrown) = thrown else {
        return Evaluation::failure(Status::Failed, "Error", &error.to_string());
    };
    let name = property_string(&thrown, "name", ERROR_NAME_BYTES).unwrap_or_else(|| "Error".into());
    if let Some(message) = deadline_exceeded_message(deadline, slice_tripped) {
        return Evaluation::failure(Status::Deadline, "Error", message);
    }
    let message = property_string(&thrown, "message", ERROR_MESSAGE_BYTES)
        .or_else(|| bounded_string(&thrown, ERROR_MESSAGE_BYTES))
        .unwrap_or_else(|| "Guest threw a non-string value.".into());
    if let Some(message) = deadline_exceeded_message(deadline, slice_tripped) {
        return Evaluation::failure(Status::Deadline, "Error", message);
    }
    let status = if (name == "InternalError"
        && (message.contains("out of memory") || message.contains("stack overflow")))
        || (name == "RangeError" && message == "Maximum call stack size exceeded")
    {
        Status::ResourceExhausted
    } else {
        Status::Failed
    };
    Evaluation {
        error: Some(GuestError { name, message }),
        ..Evaluation::empty(status)
    }
}
