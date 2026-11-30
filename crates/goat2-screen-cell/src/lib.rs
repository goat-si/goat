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
pub const STACK_BYTES: usize = 1024 * 1024;
const ERROR_NAME_BYTES: usize = 80;
const ERROR_MESSAGE_BYTES: usize = 1024;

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

type Deadline = Rc<Cell<Option<(Instant, Duration)>>>;

fn expired(deadline: &Deadline) -> bool {
    deadline
        .get()
        .is_some_and(|(start, duration)| start.elapsed() >= duration)
}

/// Owns one runtime and context. Construct and use it on the same thread.
pub struct ScreenCell {
    // Context precedes runtime so it is dropped first.
    context: Context,
    runtime: Runtime,
    deadline: Deadline,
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
        let interrupt_deadline = Rc::clone(&deadline);
        runtime.set_interrupt_handler(Some(Box::new(move || expired(&interrupt_deadline))));
        let context = Context::full(&runtime)?;
        let capture = Rc::new(RefCell::new(Capture::default()));
        context.with(|ctx| {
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
        *self.capture.borrow_mut() = Capture::default();
        self.deadline.set(Some((Instant::now(), timeout)));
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
                    let result = serialize(&ctx, value, &self.deadline);
                    if result.status == Status::Completed || result.status == Status::OutputLimit {
                        // `toJSON` can queue work too; do not let it leak into the next cell.
                        if let Err(job) = ctx.drain_jobs() {
                            let error = match job.into_value(&ctx) {
                                Ok(value) => ctx.throw(value),
                                Err(error) => error,
                            };
                            return evaluation_error(&ctx, error, &self.deadline);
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
                Err(error) => evaluation_error(&ctx, error, &self.deadline),
            }
        });
        if expired(&self.deadline) && result.status != Status::Deadline {
            result = Evaluation::failure(Status::Deadline, "Error", "Cell deadline exceeded.");
        }
        self.deadline.set(None);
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

fn serialize<'js>(ctx: &Ctx<'js>, value: Value<'js>, deadline: &Deadline) -> Evaluation {
    let json = match ctx.json_stringify(value) {
        Ok(Some(json)) => json,
        Ok(None) => return Evaluation::empty(Status::Completed),
        Err(error) => return evaluation_error(ctx, error, deadline),
    };
    let text = match json.to_cstring() {
        Ok(text) => text,
        Err(error) => return evaluation_error(ctx, error, deadline),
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
fn evaluation_error(ctx: &Ctx<'_>, error: JsError, deadline: &Deadline) -> Evaluation {
    let thrown = if matches!(error, JsError::Exception) {
        Some(ctx.catch())
    } else {
        None
    };
    if expired(deadline) {
        return Evaluation::failure(Status::Deadline, "Error", "Cell deadline exceeded.");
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
    let message = property_string(&thrown, "message", ERROR_MESSAGE_BYTES)
        .or_else(|| bounded_string(&thrown, ERROR_MESSAGE_BYTES))
        .unwrap_or_else(|| "Guest threw a non-string value.".into());
    if expired(deadline) {
        return Evaluation::failure(Status::Deadline, "Error", "Cell deadline exceeded.");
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
