use super::*;

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}
pub(super) fn failure(cell: &str, status: &str, message: &str) -> Json {
    json!({"t":"result","cellId":cell,"status":status,"error":{"name":"Error","message":message},"unawaitedCallIds":[],"console":[],"consoleTruncated":false,"valueTruncated":false})
}

pub(super) fn deadline_message(end: Instant, slice_tripped: &Cell<bool>) -> Option<&'static str> {
    if expired(end) {
        Some("Cell deadline exceeded.")
    } else if slice_tripped.get() {
        Some("Synchronous CPU slice exceeded.")
    } else {
        None
    }
}

pub(super) fn read_property_string(
    ctx: &Ctx<'_>,
    object: &rquickjs::Object<'_>,
    key: &str,
) -> Option<String> {
    match object.get::<_, String>(key) {
        Ok(value) => Some(value),
        Err(error) => {
            if matches!(error, rquickjs::Error::Exception) {
                let _ = ctx.catch();
            }
            None
        }
    }
}

pub(super) fn js_error(
    ctx: &Ctx<'_>,
    err: rquickjs::Error,
    end: Instant,
    slice_tripped: &Cell<bool>,
    receipt: &Persistent<Function<'static>>,
) -> (&'static str, String, Option<(Json, bool)>) {
    let thrown = if matches!(err, rquickjs::Error::Exception) {
        Some(ctx.catch())
    } else {
        None
    };
    if let Some(message) = deadline_message(end, slice_tripped) {
        return ("deadline", message.into(), None);
    }
    if matches!(err, rquickjs::Error::Allocation) {
        return (
            "resource_exhausted",
            "QuickJS allocation failed.".into(),
            None,
        );
    }
    let mut name = String::new();
    let mut candidate = None;
    let message = if let Some(v) = thrown {
        candidate = receipt
            .clone()
            .restore(ctx)
            .ok()
            .and_then(|get| match get.call::<_, Option<String>>((v.clone(),)) {
                Ok(found) => found,
                Err(error) => {
                    if matches!(error, rquickjs::Error::Exception) {
                        let _ = ctx.catch();
                    }
                    None
                }
            })
            .filter(|s| s.len() <= 65536)
            .and_then(|s| {
                let (partial, data) = s
                    .strip_prefix("partial:")
                    .map_or((false, s.as_str()), |data| (true, data));
                serde_json::from_str(data)
                    .ok()
                    .map(|value| (value, partial))
            });
        if let Some(message) = deadline_message(end, slice_tripped) {
            return ("deadline", message.into(), None);
        }
        name = v
            .as_object()
            .and_then(|o| read_property_string(ctx, o, "name"))
            .unwrap_or_default();
        if let Some(message) = deadline_message(end, slice_tripped) {
            return ("deadline", message.into(), None);
        }
        v.as_object()
            .and_then(|o| read_property_string(ctx, o, "message"))
            .or_else(|| v.as_string().and_then(|s| s.to_string().ok()))
            .unwrap_or_else(|| "Guest exception".into())
    } else {
        err.to_string()
    };
    if let Some(message) = deadline_message(end, slice_tripped) {
        return ("deadline", message.into(), None);
    }
    let status = if (name == "InternalError"
        && (message.contains("out of memory") || message.contains("stack overflow")))
        || (name == "RangeError" && message == "Maximum call stack size exceeded")
    {
        "resource_exhausted"
    } else {
        "failed"
    };
    (status, message.chars().take(1024).collect(), candidate)
}
pub(super) fn expired(end: Instant) -> bool {
    Instant::now() >= end
}

pub(super) fn valid_id(value: &Json) -> bool {
    value
        .as_str()
        .is_some_and(|id| !id.is_empty() && id.len() <= 256)
}

pub(super) fn host_error_may_have_landed(error: &Json) -> bool {
    if !error["code"].is_string() || error["effectStarted"] != false {
        return true;
    }
    match error.get("safety") {
        None => false,
        Some(Json::Object(safety)) => {
            !matches!(safety.get("possibleCommit"), None | Some(Json::Bool(false)))
        }
        Some(_) => true,
    }
}

pub(super) fn cell_deadline(
    absolute_ms: u64,
    wall_ms: u64,
    rebuild: impl FnOnce() -> io::Result<()>,
    mut clock: impl FnMut() -> (u64, Instant),
) -> io::Result<Option<Instant>> {
    if clock().0 >= absolute_ms {
        return Ok(None);
    }
    rebuild()?;
    let (now, instant) = clock();
    let remaining = absolute_ms.saturating_sub(now).min(wall_ms);
    Ok((remaining > 0).then(|| instant + Duration::from_millis(remaining)))
}

pub(super) fn cell_sources(engine: &Engine, source: &str, id: &str) -> Option<CellSources> {
    let suffix: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
    let call = |name: &str, args: (String, Option<(String, bool)>)| -> Option<String> {
        engine.trusted.as_ref()?.with(|ctx| {
            let scope = engine.scope.as_ref()?.clone().restore(&ctx).ok()?;
            let function: Function = scope.get(name).ok()?;
            let text: rquickjs::Result<String> = match args.1 {
                None => function.call((args.0,)),
                Some((suffix, strict)) => function.call((args.0, suffix, strict)),
            };
            text.map_err(|_| {
                let _ = ctx.catch();
            })
            .ok()
        })
    };
    let probe = call("sloppyProbe", (source.to_owned(), None))?;
    // Only a sloppy body compiles with a with statement appended (v1 compiles the probe).
    let strict = engine.ctx.as_ref()?.with(|ctx| {
        let compiled = ctx.eval_with_options::<Value, _>(probe, sloppy()).is_ok();
        if !compiled {
            let _ = ctx.catch();
        }
        !compiled
    });
    Some(CellSources {
        kept: call("keptCell", (source.to_owned(), Some((suffix, strict))))?,
        plain: call("plainCell", (source.to_owned(), None))?,
    })
}

/// Cells compile sloppy, as v1's quickjs-emscripten evalCode does (rquickjs forces strict by
/// default); a cell may still opt in with 'use strict', which the probe detects.
pub(super) fn sloppy() -> rquickjs::context::EvalOptions {
    let mut options = rquickjs::context::EvalOptions::default();
    options.strict = false;
    options
}

/// Runs the saver that publishes the cell's top-level bindings, after the cell's own outcome is
/// read (v1 ScreenRunChild.ts: "Saving publishes the cell's bindings as globals, so it waits until
/// the cell's own result and error are read"). A pending exception from `outcome` is taken first
/// and thrown again afterwards, so the saver (whose reads may meet an uninitialized binding)
/// cannot clear it; the saver's own failure is cleared and dropped.
pub(super) fn save_after<'js, T>(
    ctx: &rquickjs::Ctx<'js>,
    saver: Option<Function<'js>>,
    outcome: rquickjs::Result<T>,
) -> rquickjs::Result<T> {
    let Some(save) = saver else {
        return outcome;
    };
    let thrown = matches!(outcome, Err(rquickjs::Error::Exception)).then(|| ctx.catch());
    if save.call::<_, ()>(()).is_err() {
        let _ = ctx.catch();
    }
    match thrown {
        Some(thrown) => Err(ctx.throw(thrown)),
        None => outcome,
    }
}

/// Starts the cell: the kept form when it compiles (its run, and the saver for its bindings),
/// else the cell as written, keeping nothing (v1 startCell). The plain form is only a fallback for
/// a kept form that does not compile; once the kept form evaluated, nothing runs a second time.
pub(super) fn start_cell<'js>(
    ctx: &rquickjs::Ctx<'js>,
    cell: &CellSources,
) -> rquickjs::Result<(rquickjs::Promise<'js>, Option<Function<'js>>)> {
    match ctx.eval_with_options::<Value, _>(cell.kept.as_str(), sloppy()) {
        Ok(pair) => {
            let Some(pair) = pair.into_array() else {
                return Err(rquickjs::Error::new_from_js("value", "cell"));
            };
            let run: Function = pair.get(0)?;
            let save: Function = pair.get(1)?;
            match run.call::<_, rquickjs::Promise>(()) {
                Ok(promise) => Ok((promise, Some(save))),
                // Thrown before its first await: keep what it declared, then fail as thrown.
                Err(error) => save_after(ctx, Some(save), Err(error)),
            }
        }
        Err(rquickjs::Error::Exception) => {
            let thrown = ctx.catch();
            let syntax = thrown
                .as_object()
                .and_then(|error| {
                    error
                        .get::<_, Option<rquickjs::String>>("name")
                        .ok()
                        .flatten()
                })
                .and_then(|name| name.to_string().ok())
                .is_some_and(|name| name == "SyntaxError");
            if !syntax {
                return Err(ctx.throw(thrown));
            }
            let function: Function = ctx.eval_with_options(cell.plain.as_str(), sloppy())?;
            Ok((function.call(())?, None))
        }
        Err(error) => Err(error),
    }
}

pub(super) fn reset_partial_results(engine: &Engine) {
    if let (Some(trusted), Some(reset_fn)) =
        (engine.trusted.as_ref(), engine.reset_results.as_ref())
    {
        trusted.with(|ctx| {
            if let Ok(func) = reset_fn.clone().restore(&ctx)
                && let Err(err) = func.call::<_, ()>(())
                && matches!(err, rquickjs::Error::Exception)
            {
                let _ = ctx.catch();
            }
        });
    }
}

/// Most imageRefs one cell may emit with screen.emitImage, and the longest one kept.
const MAX_EMITTED_IMAGES: usize = 16;
const MAX_IMAGE_REF_CHARS: usize = 128;

/// The imageRefs a completed cell passed to screen.emitImage, in order, bounded and deduplicated.
/// The host attaches only those that name a screenshot this cell captured.
pub(super) fn read_emitted_images(engine: &Engine) -> Option<Vec<String>> {
    let read_fn = engine.read_emitted.as_ref()?;
    let raw = engine.trusted.as_ref()?.with(|ctx| {
        let func = read_fn.clone().restore(&ctx).ok()?;
        match func.call::<_, String>(()) {
            Ok(text) => Some(text),
            Err(err) => {
                if matches!(err, rquickjs::Error::Exception) {
                    let _ = ctx.catch();
                }
                None
            }
        }
    })?;
    let items: Vec<Json> = serde_json::from_str(&raw).ok()?;
    let mut refs: Vec<String> = Vec::new();
    for item in items {
        let Some(text) = item.as_str() else { continue };
        if text.is_empty()
            || text.chars().count() > MAX_IMAGE_REF_CHARS
            || refs.iter().any(|r| r == text)
        {
            continue;
        }
        refs.push(text.to_owned());
        if refs.len() == MAX_EMITTED_IMAGES {
            break;
        }
    }
    (!refs.is_empty()).then_some(refs)
}

pub(super) fn read_partial_results(engine: &Engine) -> Option<Vec<Json>> {
    let read_fn = engine.read_results.as_ref()?;
    let raw = engine.trusted.as_ref()?.with(|ctx| {
        let func = read_fn.clone().restore(&ctx).ok()?;
        match func.call::<_, String>(()) {
            Ok(text) => Some(text),
            Err(err) => {
                if matches!(err, rquickjs::Error::Exception) {
                    let _ = ctx.catch();
                }
                None
            }
        }
    })?;
    if raw.is_empty() {
        return None;
    }
    let items: Vec<Json> = serde_json::from_str(&raw).ok()?;
    if items.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    let mut bytes = 2usize; // `[]`
    for item in items {
        let item_bytes = serde_json::to_vec(&item).map_or(usize::MAX, |v| v.len());
        let comma = usize::from(!out.is_empty());
        if bytes.saturating_add(comma).saturating_add(item_bytes) > MAX_PARTIAL_BYTES {
            break;
        }
        bytes += comma + item_bytes;
        out.push(item);
    }
    (!out.is_empty()).then_some(out)
}

pub(super) fn evaluate(
    engine: &mut Engine,
    input: &mut Input,
    frame: &Json,
    limits: Limits,
    end: Instant,
) -> Json {
    let id = frame["cellId"].as_str().unwrap_or("");
    let source = frame["code"].as_str().unwrap_or("");
    if engine.poisoned {
        let mut out = failure(id, "failed", "Reset is required before another cell.");
        out["poisoned"] = json!(true);
        return out;
    }
    if source.len() > limits.source {
        return failure(id, "failed", "Source limit exceeded.");
    }
    if expired(end) {
        return failure(id, "deadline", "Cell deadline expired before execution.");
    }
    reset_partial_results(engine);
    engine.rt.set_memory_limit(limits.heap);
    engine.rt.set_max_stack_size(limits.stack);
    engine.deadline.set(Some(end));
    engine.slice_tripped.set(false);
    engine.arm_sync_slice(end);
    OUTPUT_DEADLINE.with(|deadline| deadline.set(Some(end)));
    engine.tracked.borrow_mut().clear();
    engine.overflow.set(false);
    {
        let mut b = engine.bridge.borrow_mut();
        b.run = frame["runId"].as_str().unwrap_or("").into();
        b.turn = frame["turnId"].as_str().unwrap_or("").into();
        b.cell = id.into();
        b.mode = CellMode::parse(frame.get("mode")).unwrap_or(CellMode::Screen);
        b.deadline_ms = frame["deadlineMs"]
            .as_u64()
            .unwrap_or(0)
            .min(now_ms().saturating_add(limits.wall));
        b.cell_start = Instant::now();
        b.count = 0;
        b.tool_counts.clear();
        b.task_count = 0;
        b.group = None;
        b.last_host_error = None;
        b.host_errors.clear();
        b.host_error_bytes = 0;
        b.host_errors_truncated = false;
        b.host_errors_may_have_landed = false;
        b.journal.clear();
        b.journal_bytes = 0;
        b.journal_truncated = false;
        b.limits = limits.clone();
        let screen = b.mode == CellMode::Screen;
        b.console = Console::new(limits.console, limits.console_lines, screen);
        b.notify_count = 0;
        b.notify_bytes = 0;
        b.notifications_truncated = false;
        b.timers.clear();
    }
    // GOAT v1 runs every cell as an async function body (ScreenCellScope.ts plainCell, called by
    // ScreenRunChild.ts startCell @ 916b5ccc1b2): return gives the cell's value, await works, and
    // the cell's top-level declarations are kept for later cells (keptCell + __screenKeep).
    let Some(cell) = cell_sources(engine, source, id) else {
        let exceeded = deadline_message(end, &engine.slice_tripped);
        engine.deadline.set(None);
        engine.disarm_sync_slice();
        engine.slice_tripped.set(false);
        OUTPUT_DEADLINE.with(|deadline| deadline.set(None));
        if let Some(message) = exceeded {
            return failure(id, "deadline", message);
        }
        return failure(id, "failed", "The cell could not be prepared.");
    };
    engine.arm_sync_slice(end);
    let mut thrown_receipt = None;
    let mut aborted_info: Option<(String, Option<u64>)> = None;
    let mut result = engine.ctx.as_ref().unwrap().with(|ctx| {
        let mut work = || -> rquickjs::Result<Option<Json>> {
            let (mut promise, mut saver) = start_cell(&ctx, &cell)?;
            loop {
                ctx.drain_jobs().map_err(|e| match e.into_value(&ctx) {
                    Ok(v) => ctx.throw(v),
                    Err(e) => e,
                })?;
                if let Some(settled) = promise.result::<Value>() {
                    // The cell settled (returned or threw): read its error or dump its value
                    // first, then keep its top-level bindings, as v1 does; a cell ended by its
                    // deadline or a reset keeps nothing.
                    let value = match settled {
                        Ok(value) => value,
                        Err(error) => {
                            if deadline_message(end, &engine.slice_tripped).is_some() {
                                return Err(error);
                            }
                            return save_after(&ctx, saver.take(), Err(error));
                        }
                    };
                    if let Some(p) = value.as_promise() {
                        promise = p.clone();
                        continue;
                    }
                    let dumped = (|| {
                        ctx.drain_jobs().map_err(|e| match e.into_value(&ctx) {
                            Ok(v) => ctx.throw(v),
                            Err(e) => e,
                        })?;
                        let Some(output) = ctx.json_stringify(value)? else {
                            return Ok(None);
                        };
                        ctx.drain_jobs().map_err(|e| match e.into_value(&ctx) {
                            Ok(v) => ctx.throw(v),
                            Err(e) => e,
                        })?;
                        output.to_string().map(Some)
                    })();
                    let Some(text) = (if deadline_message(end, &engine.slice_tripped).is_some() {
                        dumped
                    } else {
                        save_after(&ctx, saver.take(), dumped)
                    })?
                    else {
                        return Ok(None);
                    };
                    if text.len() > limits.output {
                        return Err(rquickjs::Error::new_from_js_message(
                            "value",
                            "JSON",
                            "output limit exceeded",
                        ));
                    }
                    return serde_json::from_str(&text)
                        .map(Some)
                        .map_err(|_| rquickjs::Error::Unknown);
                }
                if expired(end) {
                    return Err(rquickjs::Error::WouldBlock);
                }
                let due_timers: Vec<u64> = {
                    let now = Instant::now();
                    let mut b = engine.bridge.borrow_mut();
                    // Due timers fire in wake order (then creation order), like a browser's timer queue.
                    let mut due: Vec<(Instant, u64)> = b
                        .timers
                        .iter()
                        .filter(|(_, wake)| **wake <= now)
                        .map(|(tid, wake)| (*wake, *tid))
                        .collect();
                    due.sort_unstable();
                    let ready: Vec<u64> = due.into_iter().map(|(_, tid)| tid).collect();
                    for tid in &ready {
                        b.timers.remove(tid);
                    }
                    ready
                };
                if !due_timers.is_empty() {
                    for tid in due_timers {
                        engine
                            .dispatch
                            .as_ref()
                            .unwrap()
                            .clone()
                            .restore(&ctx)?
                            .call::<_, ()>((tid, true, "", Option::<u64>::None))?;
                    }
                    continue;
                }
                let (has_pending, next_timer) = {
                    let b = engine.bridge.borrow();
                    (!b.pending.is_empty(), b.timers.values().copied().min())
                };
                if !has_pending && next_timer.is_none() {
                    return Err(rquickjs::Error::WouldBlock);
                }
                let wait_until = next_timer.map_or(end, |t| t.min(end));
                engine.disarm_sync_slice();
                let reply_read = input.read(Some(wait_until));
                engine.arm_sync_slice(end);
                let Some(reply) = reply_read.map_err(|_| rquickjs::Error::Unknown)? else {
                    if !expired(end) && !engine.bridge.borrow().timers.is_empty() {
                        continue;
                    }
                    return Err(rquickjs::Error::WouldBlock);
                };
                if reply["t"] == "abort" {
                    let Some(abort_cell) = reply["cellId"].as_str() else {
                        return Err(rquickjs::Error::new_from_js_message(
                            "frame",
                            "abort",
                            "invalid cellId",
                        ));
                    };
                    if abort_cell != id {
                        continue;
                    }
                    // Triple uncatchable abort: mark sticky abort flag, never dispatch into JS,
                    // drop saver without running save_after(), and exit immediately.
                    engine.aborted.set(true);
                    let abort_reason = reply
                        .get("reason")
                        .and_then(Json::as_str)
                        .unwrap_or("aborted")
                        .to_owned();
                    let abort_call_id = reply.get("callId").and_then(Json::as_u64);
                    if let Some(error) = reply.get("error") {
                        let mut b = engine.bridge.borrow_mut();
                        if let Some(cid) = abort_call_id
                            && let Some(pending) = b.pending.remove(&cid)
                        {
                            b.record_journal(cid, &pending.method, false, Some(error));
                        }
                        b.host_errors_may_have_landed |= host_error_may_have_landed(error);
                        let size = serde_json::to_vec(error).map_or(usize::MAX, |v| v.len());
                        if size <= (16 * 1024usize).saturating_sub(b.host_error_bytes) {
                            b.host_error_bytes += size;
                            b.host_errors.push(error.clone());
                        } else {
                            b.host_errors_truncated = true;
                        }
                        b.last_host_error = Some(error.clone());
                    } else if matches!(abort_reason.as_str(), "taint_abort" | "unknown_outcome") {
                        engine.bridge.borrow_mut().host_errors_may_have_landed = true;
                    }
                    aborted_info = Some((abort_reason, abort_call_id));
                    return Ok(None);
                }
                if reply["t"] != "reply" {
                    return Err(rquickjs::Error::new_from_js_message(
                        "frame",
                        "reply",
                        "unexpected input frame",
                    ));
                }
                let Some(reply_cell) = reply["cellId"].as_str() else {
                    return Err(rquickjs::Error::new_from_js_message(
                        "frame",
                        "reply",
                        "invalid cellId",
                    ));
                };
                if reply_cell != id {
                    continue;
                }
                let Some(call_id) = reply["callId"].as_u64() else {
                    return Err(rquickjs::Error::new_from_js_message(
                        "frame",
                        "reply",
                        "invalid callId",
                    ));
                };
                if !engine.bridge.borrow().pending.contains_key(&call_id) {
                    continue;
                }
                if reply.get("result").is_some() == reply.get("error").is_some() {
                    return Err(rquickjs::Error::new_from_js_message(
                        "frame",
                        "reply",
                        "reply must contain exactly one result or error",
                    ));
                }
                let reply_payload = reply.get("result").or_else(|| reply.get("error")).unwrap();
                if serde_json::to_vec(reply_payload)
                    .map_err(|_| rquickjs::Error::Unknown)?
                    .len()
                    > limits.output
                {
                    let method_name = engine
                        .bridge
                        .borrow()
                        .pending
                        .get(&call_id)
                        .map(|p| p.method.clone());
                    let mut bridge = engine.bridge.borrow_mut();
                    if reply.get("error").is_some() {
                        bridge.host_errors_truncated = true;
                        bridge.host_errors_may_have_landed = true;
                    }
                    if let Some(method_name) = method_name {
                        bridge.record_journal(
                            call_id,
                            &method_name,
                            false,
                            Some(&json!({"code": "reply_too_large", "effectStarted": true})),
                        );
                    }
                    return Err(rquickjs::Error::new_from_js_message(
                        "reply",
                        "JSON",
                        "host reply limit exceeded",
                    ));
                }
                let pair = engine.bridge.borrow_mut().pending.remove(&call_id);
                let Some(pending) = pair else {
                    continue;
                };
                if let Some(error) = reply.get("error") {
                    let may_have_landed = host_error_may_have_landed(error);
                    {
                        let mut b = engine.bridge.borrow_mut();
                        b.record_journal(call_id, &pending.method, false, Some(error));
                        b.host_errors_may_have_landed |= may_have_landed;
                        let size = serde_json::to_vec(error)
                            .map_err(|_| rquickjs::Error::Unknown)?
                            .len();
                        if size <= (16 * 1024usize).saturating_sub(b.host_error_bytes) {
                            b.host_error_bytes += size;
                            b.host_errors.push(error.clone());
                        } else {
                            b.host_errors_truncated = true;
                        }
                        b.last_host_error = Some(error.clone());
                    }
                    if pending.method.starts_with("phone_") && may_have_landed {
                        engine.aborted.set(true);
                        aborted_info = Some(("taint_abort".to_owned(), Some(call_id)));
                        return Ok(None);
                    }
                    engine
                        .dispatch
                        .as_ref()
                        .unwrap()
                        .clone()
                        .restore(&ctx)?
                        .call::<_, ()>((call_id, false, error.to_string(), None::<u64>))?;
                } else {
                    let value = &reply["result"];
                    let envelope = if value.as_object().is_some_and(|o| o.contains_key("v")) {
                        value.clone()
                    } else {
                        json!({"v":value})
                    };
                    let binding = {
                        let mut b = engine.bridge.borrow_mut();
                        b.record_journal(call_id, &pending.method, true, None);
                        b.reply_binding(&pending, &envelope)
                    };
                    engine
                        .dispatch
                        .as_ref()
                        .unwrap()
                        .clone()
                        .restore(&ctx)?
                        .call::<_, ()>((call_id, true, envelope.to_string(), binding))?;
                }
            }
        };
        match work() {
            Ok(value) => {
                let mut result = json!({"t":"result","cellId":id,"status":"completed"});
                if let Some(value) = value {
                    result["value"] = value;
                }
                result
            }
            Err(error) => {
                if error.to_string().contains("output limit exceeded") {
                    let mut result =
                        failure(id, "output_limit", "Return value exceeded its limit.");
                    result["valueTruncated"] = json!(true);
                    result
                } else {
                    let (status, message, candidate) = js_error(
                        &ctx,
                        error,
                        end,
                        &engine.slice_tripped,
                        engine.receipt.as_ref().unwrap(),
                    );
                    thrown_receipt = candidate;
                    failure(id, status, &message)
                }
            }
        }
    });
    if let Some((reason, call_id)) = aborted_info {
        engine.poisoned = true;
        engine.deadline.set(None);
        engine.disarm_sync_slice();
        engine.slice_tripped.set(false);
        OUTPUT_DEADLINE.with(|deadline| deadline.set(None));
        engine.tracked.borrow_mut().clear();
        // Temporarily clear `aborted` under a short bounded deadline so reading the trusted
        // `__screenResults` array is not immediately interrupted by the abort flag, then restore.
        engine.aborted.set(false);
        engine
            .deadline
            .set(Some(Instant::now() + Duration::from_millis(200)));
        let partial = read_partial_results(engine);
        engine.deadline.set(None);
        engine.aborted.set(true);
        let mut b = engine.bridge.borrow_mut();
        let unawaited: Vec<u64> = b.pending.keys().copied().collect();
        let abort_error = if reason == "taint_abort" {
            b.last_host_error.clone().unwrap_or_else(
                || json!({"name": "AbortError", "message": "Cell aborted by host."}),
            )
        } else {
            json!({"name": "AbortError", "message": "Cell aborted by host."})
        };
        let mut aborted_result = json!({
            "t": "result",
            "cellId": id,
            "status": "aborted",
            "abortReason": reason,
            "abortCallId": call_id,
            "poisoned": true,
            "error": abort_error,
            "unawaitedCallIds": unawaited,
            "console": b.console.lines(),
            "consoleTruncated": b.console.truncated(),
            "valueTruncated": false,
            "hostErrors": b.host_errors,
            "hostErrorsTruncated": b.host_errors_truncated,
            "hostErrorsMayHaveLanded": b.host_errors_may_have_landed,
        });
        if b.notifications_truncated {
            aborted_result["notificationsTruncated"] = json!(true);
        }
        if let Some(partial) = partial {
            aborted_result["partial"] = json!(partial);
        }
        if !b.journal.is_empty() {
            aborted_result["journal"] = json!(b.journal);
        }
        if b.journal_truncated {
            aborted_result["journalTruncated"] = json!(true);
        }
        b.pending.clear();
        b.timers.clear();
        return aborted_result;
    }
    let suspended = engine.ctx.as_ref().unwrap().with(|ctx| {
        std::mem::take(&mut *engine.tracked.borrow_mut())
            .into_iter()
            .skip(1)
            .any(|p| {
                p.restore(&ctx)
                    .ok()
                    .and_then(|v| v.as_promise().map(|p| p.state() == PromiseState::Pending))
                    .unwrap_or(true)
            })
    });
    if let Some(message) = deadline_message(end, &engine.slice_tripped) {
        result = failure(id, "deadline", message);
    }
    engine.deadline.set(None);
    engine.disarm_sync_slice();
    engine.slice_tripped.set(false);
    OUTPUT_DEADLINE.with(|deadline| deadline.set(None));
    let mut b = engine.bridge.borrow_mut();
    let unawaited: Vec<u64> = b.pending.keys().copied().collect();
    if !unawaited.is_empty()
        && (result["status"] == "completed" || result["status"] == "output_limit")
    {
        result["status"] = json!("failed");
        result["error"] = json!({"name":"Error","message":"Host calls remain unawaited."});
    }
    if (suspended || engine.overflow.get())
        && (result["status"] == "completed" || result["status"] == "output_limit")
    {
        result["status"] = json!("failed");
        result["error"] = json!({"name":"Error","message":if engine.overflow.get() {
            "Promise tracking limit reached; reset is required."
        } else {
            "A promise remains suspended; reset is required."
        }});
    }
    engine.poisoned = engine.aborted.get()
        || suspended
        || !unawaited.is_empty()
        || engine.overflow.get()
        || engine.rt.is_job_pending();
    if engine.poisoned {
        result["poisoned"] = json!(true);
    }
    result["unawaitedCallIds"] = json!(unawaited);
    result["console"] = json!(b.console.lines());
    result["consoleTruncated"] = json!(b.console.truncated());
    if let Some((all, cut)) = b.console.all() {
        result["consoleAll"] = json!(all);
        if cut {
            result["consoleAllCut"] = json!(true);
        }
    }
    if result.get("valueTruncated").is_none() {
        result["valueTruncated"] = json!(false);
    }
    if b.console.truncated() && result["status"] == "completed" {
        result["status"] = json!("output_limit");
    }
    if result["status"] == "failed"
        && unawaited.is_empty()
        && let Some((receipt, partial)) = thrown_receipt
        && (partial || Some(&receipt) == b.last_host_error.as_ref())
    {
        result["error"] = receipt;
    }
    result["hostErrors"] = json!(b.host_errors);
    result["hostErrorsTruncated"] = json!(b.host_errors_truncated);
    result["hostErrorsMayHaveLanded"] = json!(b.host_errors_may_have_landed);
    if b.notifications_truncated {
        result["notificationsTruncated"] = json!(true);
    }
    if !b.journal.is_empty() {
        result["journal"] = json!(b.journal);
    }
    if b.journal_truncated {
        result["journalTruncated"] = json!(true);
    }
    b.pending.clear();
    b.timers.clear();
    drop(b);
    if result["status"] == "completed"
        && let Some(refs) = read_emitted_images(engine)
    {
        result["emittedImageRefs"] = json!(refs);
    }
    if result["status"] != "completed"
        && let Some(partial) = read_partial_results(engine)
    {
        result["partial"] = json!(partial);
    }
    result
}
