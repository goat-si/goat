use crate::isolation;
use goat2_screen_cell::{
    CODE_CALLS_PER_CELL, CODE_CONSOLE_BYTES, CODE_PARALLEL_MAX, CODE_PENDING_CALLS,
    CODE_RETURN_BYTES, CodeCellLimits, PROTOCOL_FRAME_BYTES, STACK_BYTES, SYNC_CPU_SLICE,
    SyncSliceDeadline, strip_dangerous_globals,
};
use rquickjs::{
    Array, Context, Ctx, Exception, Function, Persistent, Runtime, Value,
    promise::{PromiseHookType, PromiseState},
};
use serde_json::{Value as Json, json};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    io,
    rc::Rc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

mod console;
use console::Console;
mod engine;
mod evaluate;
mod transport;

#[cfg(test)]
use engine::*;
use evaluate::*;
use transport::*;

const FRAME: usize = PROTOCOL_FRAME_BYTES;
const MAX_BINDINGS: usize = 4096;
const MAX_BINDING_BYTES: usize = 2048;
const MAX_JOURNAL_ENTRIES: usize = 128;
const MAX_JOURNAL_BYTES: usize = 16 * 1024;
const MAX_PARTIAL_BYTES: usize = 16 * 1024;
const MAX_GOAT_CALLS_PER_TOOL: usize = 16;
const MAX_GOAT_TASKS_PER_CELL: usize = 4;
const KV_MAX_KEY_BYTES: usize = 128;
const KV_MAX_VALUE_BYTES: usize = 16 * 1024;
const MAX_NOTIFY_PER_CELL: u32 = 32;
// Send messages intact for host redaction before display truncation.
const MAX_NOTIFY_WIRE_BYTES: usize = 8 * 1024;
const MAX_NOTIFY_WIRE_TOTAL_BYTES: usize = 64 * 1024;
const PRELUDE: &str = include_str!("prelude.js");
const GOAT_PRELUDE: &str = include_str!("goat_prelude.js");
const NOTES: &str = include_str!("notes.js");
const APP_BATCH: &str = include_str!("app_batch.js");
const LOCATORS: &str = concat!(
    include_str!("element_box.js"),
    include_str!("prelude_locators.js")
);
const LOCATOR_PAGE: &str = include_str!("locator_page.js");
const COLLECT: &str = include_str!("prelude_collect.js");
const EXTRACT_PAGE: &str = include_str!("extract_page.js");
const CRAWL: &str = include_str!("prelude_crawl.js");
const CRAWL_PAGE: &str = include_str!("crawl_page.js");
/// The most calls one admitted group holds: an app.batch of 25 steps. A plain Promise.all group is cut
/// at 16 by the prelude.
const GROUP_MAX: usize = 25;
/// v1 ScreenCellScope.ts (cells run as async function bodies, top-level bindings kept), trusted
/// context only.
const CELL_SCOPE: &str = include_str!("cell_scope.js");
/// v1 keepDeclarations: the guest's __screenKeep, installed after screen and console.
const KEEP_DECLARATIONS: &str = include_str!("keep_declarations.js");

thread_local! {
    static OUTPUT_DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CellMode {
    Screen,
    Code,
}

impl CellMode {
    fn parse(v: Option<&Json>) -> Result<Self, &'static str> {
        match v {
            None => Ok(Self::Screen),
            Some(Json::String(s)) if s == "screen" => Ok(Self::Screen),
            Some(Json::String(s)) if s == "code" => Ok(Self::Code),
            _ => Err("invalid cell mode"),
        }
    }
}

#[derive(Clone)]
struct Limits {
    source: usize,
    heap: usize,
    stack: usize,
    calls: usize,
    pending: usize,
    args: usize,
    output: usize,
    console: usize,
    console_lines: usize,
    wall: u64,
}
const SCREEN_CALLS_PER_CELL_MAX: usize = 64;
/// The longest `cellWallMs` a screen cell may ask for; its default stays 30 s
/// (`goat2_contracts::SCREEN_CELL_WALL_MAX_MS`, #6352).
const SCREEN_CELL_WALL_MAX_MS: u64 = 120_000;

impl Limits {
    fn parse(v: &Json, mode: CellMode) -> Result<Self, String> {
        let (max_calls, max_pending, max_output, max_console) = match mode {
            CellMode::Screen => (SCREEN_CALLS_PER_CELL_MAX as u64, 4u64, 65536u64, 16384u64),
            CellMode::Code => (
                CODE_CALLS_PER_CELL as u64,
                CODE_PENDING_CALLS as u64,
                CODE_RETURN_BYTES as u64,
                CODE_CONSOLE_BYTES as u64,
            ),
        };
        let mut out = match mode {
            CellMode::Screen => Self {
                source: 65536,
                heap: 16 * 1024 * 1024,
                stack: STACK_BYTES,
                calls: SCREEN_CALLS_PER_CELL_MAX,
                pending: 4,
                args: 65536,
                output: 65536,
                console: 16384,
                console_lines: 64,
                wall: 30000,
            },
            CellMode::Code => {
                let code = CodeCellLimits::default();
                Self {
                    source: code.source_bytes,
                    heap: code.heap_bytes,
                    stack: code.stack_bytes,
                    calls: code.calls_per_cell,
                    pending: code.pending_calls,
                    args: code.arg_bytes,
                    output: code.return_bytes,
                    console: code.console_bytes,
                    console_lines: code.console_lines,
                    wall: code.cell_wall_ms,
                }
            }
        };
        let map = v.as_object().ok_or("limits must be an object")?;
        for (key, value) in map {
            let max = match key.as_str() {
                "sourceBytes" => out.source as u64,
                "heapBytes" => out.heap as u64,
                "stackBytes" => out.stack as u64,
                "callsPerCell" => max_calls,
                "pendingCalls" => max_pending,
                "argBytes" => out.args as u64,
                "returnBytes" => max_output,
                "consoleBytes" => max_console,
                "cellWallMs" => match mode {
                    CellMode::Screen => SCREEN_CELL_WALL_MAX_MS,
                    CellMode::Code => out.wall,
                },
                // These ceilings belong to host adapters; validate the request here too.
                "treeBytes" => 128 * 1024,
                "imageBytes" => 2 * 1024 * 1024,
                "journalEntries" => 64,
                "activeChildren" => 4,
                _ => return Err(format!("unknown limit {key}")),
            };
            let n = value
                .as_u64()
                .filter(|n| *n > 0 && *n <= max)
                .ok_or_else(|| format!("invalid limit {key}"))?;
            match key.as_str() {
                "sourceBytes" => out.source = n as usize,
                "heapBytes" => out.heap = n as usize,
                "stackBytes" => out.stack = n as usize,
                "callsPerCell" => out.calls = n as usize,
                "pendingCalls" => out.pending = n as usize,
                "argBytes" => out.args = n as usize,
                "returnBytes" => out.output = n as usize,
                "consoleBytes" => out.console = n as usize,
                "cellWallMs" => out.wall = n,
                "treeBytes" | "imageBytes" | "journalEntries" | "activeChildren" => {}
                _ => {}
            }
        }
        Ok(out)
    }
}
const MAX_SLEEP_MS: u64 = 30_000;
const MAX_PENDING_TIMERS: usize = 32;

struct Bridge {
    run: String,
    turn: String,
    cell: String,
    mode: CellMode,
    deadline_ms: u64,
    cell_start: Instant,
    next_id: u64,
    count: usize,
    tool_counts: BTreeMap<String, usize>,
    task_count: usize,
    aborted: Rc<Cell<bool>>,
    limits: Limits,
    pending: BTreeMap<u64, Pending>,
    timers: BTreeMap<u64, Instant>,
    bindings: BTreeMap<u64, Json>,
    next_binding: u64,
    group: Option<Group>,
    output_failed: bool,
    last_host_error: Option<Json>,
    host_errors: Vec<Json>,
    host_error_bytes: usize,
    host_errors_truncated: bool,
    host_errors_may_have_landed: bool,
    journal: Vec<Json>,
    journal_bytes: usize,
    journal_truncated: bool,
    console: Console,
    notify_count: u32,
    notify_bytes: usize,
    notifications_truncated: bool,
}
struct Group {
    expected: Vec<(String, String, Option<u64>)>,
    index: usize,
    place: u64,
}
struct Pending {
    method: String,
    place: u64,
    binding: Option<u64>,
}
fn carries_target(value: &Json) -> bool {
    match value {
        Json::Object(map) => map.contains_key("targetRef") || map.values().any(carries_target),
        Json::Array(items) => items.iter().any(carries_target),
        _ => false,
    }
}

struct Engine {
    dispatch: Option<Persistent<Function<'static>>>,
    receipt: Option<Persistent<Function<'static>>>,
    reset_results: Option<Persistent<Function<'static>>>,
    read_results: Option<Persistent<Function<'static>>>,
    /// Reads the imageRefs the cell passed to screen.emitImage (trusted array, JSON or '').
    read_emitted: Option<Persistent<Function<'static>>>,
    /// {plainCell, sloppyProbe, keptCell} from CELL_SCOPE, in the trusted context.
    scope: Option<Persistent<rquickjs::Object<'static>>>,
    bridge: Rc<RefCell<Bridge>>,
    aborted: Rc<Cell<bool>>,
    deadline: Rc<Cell<Option<Instant>>>,
    slice_deadline: Rc<Cell<Option<SyncSliceDeadline>>>,
    slice_tripped: Rc<Cell<bool>>,
    tracked: Rc<RefCell<Vec<Persistent<Value<'static>>>>>,
    overflow: Rc<Cell<bool>>,
    poisoned: bool,
    ctx: Option<Context>,
    trusted: Option<Context>,
    rt: Runtime,
}

/// A cell's sources from the lifted v1 scope: the kept form (with its saver) and the plain
/// async function it falls back to, as v1 ScreenRunChild.ts startCell builds them.
struct CellSources {
    kept: String,
    plain: String,
}

pub fn run() -> io::Result<()> {
    prepare_stdout()?;
    send(&json!({"t":"hello","version":1}))?;
    let mut input = Input::stdin();
    let boot = input
        .read(None)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing boot"))?;
    if boot["t"] != "boot" || boot["version"] != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported boot",
        ));
    }
    let mut engine = Engine::new(0).map_err(io::Error::other)?;
    if let Err(error) = isolation::apply() {
        let _ = send(
            &json!({"t":"fatal","version":1,"message":format!("Screen child isolation failed: {}.", error.to_string().split(':').next().unwrap_or("unknown step"))}),
        );
        return Err(error);
    }
    send(&json!({"t":"ready","version":1}))?;
    loop {
        let frame = match input.read(None) {
            Ok(Some(v)) => v,
            Ok(None) => continue,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => {
                let _ = send(&json!({"t":"error","message":"Invalid input frame."}));
                return Err(e);
            }
        };
        if frame["t"] == "reply" {
            if !valid_id(&frame["cellId"])
                || frame["callId"].as_u64().is_none()
                || frame.get("result").is_some() == frame.get("error").is_some()
            {
                send(&json!({"t":"error","message":"Invalid reply frame."}))?;
            }
            continue;
        }
        if frame["t"] == "abort" {
            if !valid_id(&frame["cellId"]) {
                send(&json!({"t":"error","message":"Invalid abort frame."}))?;
            }
            continue;
        }
        if frame["t"] != "cell" {
            send(&json!({"t":"error","message":"Expected a cell."}))?;
            continue;
        }
        let Some(id) = frame["cellId"].as_str() else {
            send(&json!({"t":"error","message":"Missing cellId."}))?;
            continue;
        };
        if !valid_id(&frame["cellId"]) {
            send(&json!({"t":"error","message":"Invalid cellId."}))?;
            continue;
        }
        if !valid_id(&frame["runId"])
            || !valid_id(&frame["turnId"])
            || frame["code"].as_str().is_none()
            || frame["deadlineMs"].as_u64().is_none()
            || frame.get("reset").is_some_and(|v| !v.is_boolean())
        {
            send(&failure(id, "failed", "Invalid cell frame."))?;
            continue;
        }
        let mode = match CellMode::parse(frame.get("mode")) {
            Ok(mode) => mode,
            Err(e) => {
                send(&failure(id, "failed", e))?;
                continue;
            }
        };
        let limits = match Limits::parse(frame.get("limits").unwrap_or(&json!({})), mode) {
            Ok(v) => v,
            Err(e) => {
                send(&failure(id, "failed", &e))?;
                continue;
            }
        };
        let end = cell_deadline(
            frame["deadlineMs"].as_u64().unwrap(),
            limits.wall,
            || {
                if frame["reset"] == true {
                    let next = engine.bridge.borrow().next_id;
                    engine = Engine::new(next).map_err(io::Error::other)?;
                }
                Ok(())
            },
            || (now_ms(), Instant::now()),
        )?;
        let Some(end) = end else {
            send(&failure(
                id,
                "deadline",
                "Cell deadline expired before execution.",
            ))?;
            continue;
        };
        let result = evaluate(&mut engine, &mut input, &frame, limits, end);
        if engine.bridge.borrow().output_failed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "host call output failed",
            ));
        }
        // Give the parent a bounded interval to read the result even when the
        // execution deadline has just expired. Never block the child forever.
        OUTPUT_DEADLINE
            .with(|deadline| deadline.set(Some(end.max(Instant::now() + Duration::from_secs(1)))));
        let sent = send(&result);
        OUTPUT_DEADLINE.with(|deadline| deadline.set(None));
        sent?;
    }
}

/// Isolates this process like a real cell, which includes the probes of [isolation::apply], then runs the
/// built-in hardening checks inside (256 KiB stack overflow rejection, 60ms synchronous CPU slice
/// interrupt, and absence of `WebAssembly`/`Atomics`/`SharedArrayBuffer` across both realms).
///
/// On Windows only the host can build the sandbox, so the report says "host_only" there.
pub fn selftest() -> io::Result<()> {
    let mut engine = Engine::new(0).map_err(io::Error::other)?;
    let isolated = if cfg!(windows) {
        "host_only"
    } else {
        isolation::apply()?;
        "pass"
    };
    let mut input = Input::empty();
    let limits = Limits::parse(&json!({}), CellMode::Screen).map_err(io::Error::other)?;
    if limits.stack != STACK_BYTES {
        return Err(io::Error::other(format!(
            "selftest: expected default stack cap {STACK_BYTES}, got {}",
            limits.stack
        )));
    }
    if Limits::parse(&json!({"stackBytes": STACK_BYTES + 1}), CellMode::Screen).is_ok() {
        return Err(io::Error::other(
            "selftest: stackBytes limit above 256 KiB was not rejected",
        ));
    }

    // 1. Stack overflow rejection and post-overflow recovery.
    let overflow_frame = json!({
        "cellId": "selftest-stack",
        "code": "function recurse() { return recurse(); } return recurse()",
        "deadlineMs": now_ms().saturating_add(5_000),
    });
    let overflow = evaluate(
        &mut engine,
        &mut input,
        &overflow_frame,
        limits.clone(),
        Instant::now() + Duration::from_secs(5),
    );
    if overflow["status"] != "resource_exhausted" {
        return Err(io::Error::other(format!(
            "selftest: stack overflow was not rejected as resource_exhausted: {overflow}"
        )));
    }
    let recovery_frame = json!({
        "cellId": "selftest-stack-recovery",
        "code": "return 1 + 1",
        "deadlineMs": now_ms().saturating_add(5_000),
    });
    let recovery = evaluate(
        &mut engine,
        &mut input,
        &recovery_frame,
        limits.clone(),
        Instant::now() + Duration::from_secs(5),
    );
    if recovery["status"] != "completed" || recovery["value"] != 2 {
        return Err(io::Error::other(format!(
            "selftest: runtime did not recover after stack overflow: {recovery}"
        )));
    }

    // 2. Infinite-loop 60ms synchronous CPU slice interrupt (including uncatchable try/catch).
    for (id, code) in [
        ("selftest-loop", "while (true) {}"),
        (
            "selftest-loop-uncatchable",
            "try { while (true) {} } catch (_) { return 'escaped'; }",
        ),
    ] {
        let start = Instant::now();
        let frame = json!({
            "cellId": id,
            "code": code,
            "deadlineMs": now_ms().saturating_add(5_000),
        });
        let out = evaluate(
            &mut engine,
            &mut input,
            &frame,
            limits.clone(),
            Instant::now() + Duration::from_secs(5),
        );
        let elapsed = start.elapsed();
        if out["status"] != "deadline" || elapsed >= Duration::from_secs(2) {
            return Err(io::Error::other(format!(
                "selftest: {id} did not abort via 60ms CPU slice (elapsed {elapsed:?}): {out}"
            )));
        }
    }

    // 3. Absence of WebAssembly, Atomics, and SharedArrayBuffer in both guest and trusted realms.
    let globals_frame = json!({
        "cellId": "selftest-globals",
        "code": r#"
            const names = ['WebAssembly', 'Atomics', 'SharedArrayBuffer'];
            const check = (g) => names.every((name) =>
                !(name in g)
                && typeof g[name] === 'undefined'
                && !Object.getOwnPropertyNames(g).includes(name)
                && Object.getOwnPropertyDescriptor(g, name) === undefined
            );
            const trustedGlobal = await screen.tab.constructor('return globalThis')();
            return { guest: check(globalThis), trusted: check(trustedGlobal) };
        "#,
        "deadlineMs": now_ms().saturating_add(5_000),
    });
    let globals = evaluate(
        &mut engine,
        &mut input,
        &globals_frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    if globals["status"] != "completed"
        || globals["value"] != json!({"guest": true, "trusted": true})
    {
        return Err(io::Error::other(format!(
            "selftest: dangerous globals remained accessible: {globals}"
        )));
    }

    let report = json!({
        "t": "selftest",
        "ok": true,
        "stackBytes": STACK_BYTES,
        "syncCpuSliceMs": SYNC_CPU_SLICE.as_millis() as u64,
        "checks": {
            "isolation": isolated,
            "stackOverflow": "pass",
            "cpuSliceInterrupt": "pass",
            "dangerousGlobalsRemoved": "pass",
        }
    });
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests;
