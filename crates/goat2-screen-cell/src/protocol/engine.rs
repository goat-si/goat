use super::*;

impl Bridge {
    pub(super) fn pending_places(&self) -> usize {
        self.pending
            .values()
            .map(|p| p.place)
            .collect::<BTreeSet<_>>()
            .len()
    }

    pub(super) fn arguments(
        &self,
        args: &str,
        binding: Option<u64>,
    ) -> Result<(Json, Option<Json>), &'static str> {
        if args.len() > self.limits.args {
            return Err("screen call limit exceeded");
        }
        let mut data: Json = serde_json::from_str(args).map_err(|_| "invalid screen arguments")?;
        if binding.is_none() && carries_target(&data) {
            return Err("missing screen binding");
        }
        let target = if let Some(key) = binding {
            let target = self
                .bindings
                .get(&key)
                .ok_or("invalid screen binding")?
                .clone();
            data.as_array_mut()
                .and_then(|a| a.first_mut())
                .and_then(Json::as_object_mut)
                .ok_or("invalid screen arguments")?
                .remove("targetRef");
            if carries_target(&data) {
                return Err("nested target reference");
            }
            data.as_array_mut()
                .and_then(|a| a.first_mut())
                .and_then(Json::as_object_mut)
                .ok_or("invalid screen arguments")?
                .insert("targetRef".into(), target.clone());
            Some(target)
        } else {
            None
        };
        if serde_json::to_vec(&data)
            .map_err(|_| "invalid screen arguments")?
            .len()
            > self.limits.args
        {
            return Err("screen call limit exceeded");
        }
        Ok((data, target))
    }

    pub(super) fn record_journal(
        &mut self,
        call_id: u64,
        method: &str,
        ok: bool,
        error: Option<&Json>,
    ) {
        if self.journal.len() >= MAX_JOURNAL_ENTRIES {
            self.journal_truncated = true;
            return;
        }
        let mut entry = json!({
            "callId": call_id,
            "method": method,
            "ok": ok,
        });
        if let Some(err) = error {
            if let Some(code) = err.get("code").and_then(Json::as_str) {
                entry["errorCode"] = json!(code);
            }
            if host_error_may_have_landed(err) {
                entry["mayHaveLanded"] = json!(true);
            }
        }
        let size = serde_json::to_vec(&entry).map_or(usize::MAX, |bytes| bytes.len());
        if size <= MAX_JOURNAL_BYTES.saturating_sub(self.journal_bytes) {
            self.journal_bytes += size;
            self.journal.push(entry);
        } else {
            self.journal_truncated = true;
        }
    }

    pub(super) fn reply_binding(&mut self, pending: &Pending, envelope: &Json) -> Option<u64> {
        let value = &envelope["v"];
        let reference = value.get("targetRef").unwrap_or(value);
        let id = reference.get("id")?.as_str()?;
        let generation = reference.get("generation")?.as_u64()?;
        if id.is_empty()
            || id.len() > 256
            || serde_json::to_vec(reference).ok()?.len() > MAX_BINDING_BYTES
        {
            return None;
        }
        if matches!(
            pending.method.as_str(),
            "select_tab"
                | "open_tab"
                | "claim_external_tab"
                | "bind_app"
                | "launch_app"
                | "phone_bind"
        ) {
            // Keys are passed as JS numbers and must remain exactly representable.
            if self.bindings.len() >= MAX_BINDINGS || self.next_binding >= (1u64 << 53) - 1 {
                return None;
            }
            self.next_binding += 1;
            let key = self.next_binding;
            self.bindings.insert(key, reference.clone());
            Some(key)
        } else if matches!(
            pending.method.as_str(),
            "observe" | "get_accessibility_tree" | "phone_observe"
        ) {
            let key = pending.binding?;
            let old = self.bindings.get_mut(&key)?;
            if old.get("id").and_then(Json::as_str) == Some(id)
                && ["kind", "environmentId", "runId", "turnId"]
                    .iter()
                    .all(|field| old.get(*field) == reference.get(*field))
                && old
                    .get("generation")
                    .and_then(Json::as_u64)
                    .is_some_and(|n| generation > n)
            {
                *old = reference.clone();
            }
            None
        } else {
            None
        }
    }
}
pub(super) fn throw_json_error(ctx: &Ctx<'_>, payload: &str) -> rquickjs::Error {
    match rquickjs::String::from_str(ctx.clone(), payload) {
        Ok(s) => ctx.throw(s.into_value()),
        Err(err) => err,
    }
}

pub(super) fn is_forbidden_goat_path(path: &str) -> bool {
    if path.is_empty() || path.len() > 256 || path.trim() != path {
        return true;
    }
    let lower = path.to_ascii_lowercase();
    lower == "wait"
        || lower.ends_with(".wait")
        || lower.ends_with("_wait")
        || matches!(
            lower.as_str(),
            "surface.call"
                | "goat_call"
                | "code.run"
                | "goat_run"
                | "screen.run"
                | "goat_screen_run"
        )
}

pub(super) fn is_task_goat_path(path: &str) -> bool {
    matches!(
        path.to_ascii_lowercase().as_str(),
        "task.create" | "goat_task_create" | "thread.start" | "goat_thread_start"
    )
}

pub(super) fn is_valid_kv_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= KV_MAX_KEY_BYTES && !key.bytes().any(|b| b <= 0x1f || b == 0x7f)
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.rt.set_interrupt_handler(None);
        // Break the cross-realm references before releasing the two contexts.
        self.ctx.as_ref().unwrap().with(|ctx| {
            let _ = ctx.globals().remove("screen");
            let _ = ctx.globals().remove("sleep");
            let _ = ctx.globals().remove("setTimeout");
            let _ = ctx.globals().remove("clearTimeout");
            let _ = ctx.globals().remove("console");
            let _ = ctx.globals().remove("goat");
        });
        self.tracked.borrow_mut().clear();
        self.dispatch.take();
        self.receipt.take();
        self.reset_results.take();
        self.read_results.take();
        self.read_emitted.take();
        self.scope.take();
        self.ctx.take();
        self.trusted.take();
        self.rt.run_gc();
    }
}
impl Engine {
    pub(super) fn arm_sync_slice(&self, cell_end: Instant) {
        self.slice_deadline
            .set(Some(SyncSliceDeadline::arm(SYNC_CPU_SLICE, cell_end)));
    }

    pub(super) fn disarm_sync_slice(&self) {
        self.slice_deadline.set(None);
    }

    pub(super) fn new(next_id: u64) -> rquickjs::Result<Self> {
        let rt = Runtime::new()?;
        rt.set_memory_limit(16 * 1024 * 1024);
        rt.set_max_stack_size(STACK_BYTES);
        let aborted = Rc::new(Cell::new(false));
        let deadline = Rc::new(Cell::new(None::<Instant>));
        let slice_deadline = Rc::new(Cell::new(None::<SyncSliceDeadline>));
        let slice_tripped = Rc::new(Cell::new(false));
        let ab = aborted.clone();
        let d = deadline.clone();
        let sd = slice_deadline.clone();
        let st = slice_tripped.clone();
        rt.set_interrupt_handler(Some(Box::new(move || {
            if ab.get() {
                return true;
            }
            let now = Instant::now();
            if d.get().is_some_and(|t| now >= t) {
                return true;
            }
            if sd.get().is_some_and(|slice| slice.is_expired(now)) {
                st.set(true);
                return true;
            }
            false
        })));
        let tracked = Rc::new(RefCell::new(Vec::new()));
        let tr = tracked.clone();
        let overflow = Rc::new(Cell::new(false));
        let ov = overflow.clone();
        rt.set_promise_hook(Some(Box::new(move |ctx, k, v, _| {
            if k == PromiseHookType::Init {
                let mut p = tr.borrow_mut();
                if p.len() < 8192 {
                    p.push(Persistent::save(&ctx, v));
                } else {
                    ov.set(true);
                }
            }
        })));
        let ctx = Context::full(&rt)?;
        let trusted = Context::full(&rt)?;
        let (guest_object, guest_array, guest_state, guest_promise, guest_error, guest_regexp) =
            ctx.with(|ctx| -> rquickjs::Result<_> {
                strip_dangerous_globals(&ctx)?;
                let object: rquickjs::Object = ctx.globals().get("Object")?;
                let array: rquickjs::Object = ctx.globals().get("Array")?;
                let regexp: rquickjs::Object = ctx.globals().get("RegExp")?;
                let object: Value = object.get("prototype")?;
                let array: Value = array.get("prototype")?;
                let regexp: Value = regexp.get("prototype")?;
                let state: Value = ctx.eval("({})")?;
                let promise: Value = ctx.globals().get("Promise")?;
                let error: Value = ctx.globals().get("Error")?;
                Ok((
                    Persistent::save(&ctx, object),
                    Persistent::save(&ctx, array),
                    Persistent::save(&ctx, state),
                    Persistent::save(&ctx, promise),
                    Persistent::save(&ctx, error),
                    Persistent::save(&ctx, regexp),
                ))
            })?;
        let bridge = Rc::new(RefCell::new(Bridge {
            run: String::new(),
            turn: String::new(),
            cell: String::new(),
            mode: CellMode::Screen,
            deadline_ms: 0,
            cell_start: Instant::now(),
            next_id,
            count: 0,
            tool_counts: BTreeMap::new(),
            task_count: 0,
            aborted: aborted.clone(),
            limits: Limits::parse(&json!({}), CellMode::Screen).unwrap(),
            pending: BTreeMap::new(),
            timers: BTreeMap::new(),
            bindings: BTreeMap::new(),
            next_binding: 0,
            group: None,
            output_failed: false,
            last_host_error: None,
            host_errors: Vec::new(),
            host_error_bytes: 0,
            host_errors_truncated: false,
            host_errors_may_have_landed: false,
            journal: Vec::new(),
            journal_bytes: 0,
            journal_truncated: false,
            console: Console::default(),
            notify_count: 0,
            notify_bytes: 0,
            notifications_truncated: false,
        }));
        let (dispatch, receipt, reset_results, read_results, read_emitted, screen, sleep_fn, timers, console, goat, scope) = trusted.with(|ctx| -> rquickjs::Result<_> {
            strip_dangerous_globals(&ctx)?;
            let b=bridge.clone();
            let host=Function::new(ctx.clone(), move |ctx: Ctx<'_>, method:String, args:Option<String>, binding:Option<u64>| {
                let args=args.unwrap_or_else(||"null".into());
                let mut b=b.borrow_mut();
                if b.aborted.get() {
                    return Err(throw_json_error(&ctx, r#"{"code":"aborted","message":"Cell aborted by host.","effectStarted":false}"#));
                }
                let grouped = b.group.as_ref().is_some_and(|g| g.expected.get(g.index).is_some_and(|(m,a,k)| m == &method && a == &args && *k == binding));
                if b.group.is_some() && !grouped { b.group = None; return Err(Exception::throw_message(&ctx,"invalid admitted batch")); }
                if b.count>=b.limits.calls || (!grouped && b.pending_places()>=b.limits.pending) || args.len()>b.limits.args { return Err(throw_json_error(&ctx, r#"{"code":"call_limit","message":"The screen cell call limit was reached.","effectStarted":false}"#)); }
                let (data,target)=b.arguments(&args,binding).map_err(|e| Exception::throw_message(&ctx,e))?;
                b.next_id+=1; b.count+=1; let id=b.next_id;
                let mut frame=json!({"t":"call","runId":b.run,"turnId":b.turn,"cellId":b.cell,"callId":id,"method":method,"args":data,"deadlineMs":b.deadline_ms});
                if let Some(target)=target { frame["targetRef"]=target; }
                if send(&frame).is_err() { b.output_failed = true; return Err(Exception::throw_message(&ctx,"host output failed")); }
                let place = if let Some(g) = b.group.as_mut() { g.index += 1; g.place } else { id };
                if b.group.as_ref().is_some_and(|g| g.index == g.expected.len()) { b.group = None; }
                b.pending.insert(id,Pending { method, place, binding });
                Ok(id)
            })?;
            let b=bridge.clone();
            let goat_host=Function::new(ctx.clone(), move |ctx: Ctx<'_>, method:String, path:String, args:Option<String>, parallel:bool, call_line:Option<u32>, remaining_wall_ms:Option<f64>| {
                let mut b=b.borrow_mut();
                if b.aborted.get() {
                    return Err(throw_json_error(&ctx, r#"{"code":"aborted","reason":"aborted","message":"Cell aborted by host.","retryable":false,"effectStarted":false}"#));
                }
                if b.mode != CellMode::Code {
                    let api = if method.is_empty() { "goat.call" } else { method.as_str() };
                    return Err(reject_screen_mode_goat_bridge(&ctx, &mut b, api));
                }
                let is_kv = matches!(method.as_str(), "goat.store" | "goat.load" | "goat.delete");
                if is_kv {
                    if path != method {
                        return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"Invalid goat KV call target.","retryable":false,"effectStarted":false}"#));
                    }
                } else if !matches!(method.as_str(), "goat.call" | "goat.describe" | "goat.task") || is_forbidden_goat_path(&path) {
                    return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"Invalid goat call target.","retryable":false,"effectStarted":false}"#));
                }
                let args=args.unwrap_or_else(||"[{}]".into());
                if b.count>=b.limits.calls || b.pending_places()>=b.limits.pending || args.len()>b.limits.args {
                    return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"call_limit","message":"The code cell call limit was reached.","retryable":false,"effectStarted":false}"#));
                }
                if !is_kv && b.tool_counts.get(&path).copied().unwrap_or(0) >= MAX_GOAT_CALLS_PER_TOOL {
                    return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"tool_call_limit","message":"Per-tool call limit (16) reached for this cell.","retryable":false,"effectStarted":false}"#));
                }
                let is_task = !is_kv && (method == "goat.task" || is_task_goat_path(&path));
                let data: Json = serde_json::from_str(&args)
                    .map_err(|_| throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"Invalid goat arguments.","retryable":false,"effectStarted":false}"#))?;
                let Some(arg_obj) = data
                    .as_array()
                    .filter(|arr| arr.len() == 1)
                    .and_then(|arr| arr[0].as_object())
                else {
                    return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"Goat arguments must be a single object.","retryable":false,"effectStarted":false}"#));
                };
                if is_kv {
                    let Some(key) = arg_obj.get("key").and_then(Json::as_str) else {
                        return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"KV key must be a non-empty string up to 128 UTF-8 bytes without control characters.","retryable":false,"effectStarted":false}"#));
                    };
                    if !is_valid_kv_key(key) {
                        return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"KV key must be a non-empty string up to 128 UTF-8 bytes without control characters.","retryable":false,"effectStarted":false}"#));
                    }
                    if method == "goat.store" {
                        let Some(val) = arg_obj.get("value") else {
                            return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"goat.store requires a JSON value.","retryable":false,"effectStarted":false}"#));
                        };
                        if serde_json::to_vec(val).map(|v| v.len()).unwrap_or(usize::MAX) > KV_MAX_VALUE_BYTES {
                            return Err(throw_json_error(&ctx, r#"{"code":"kv_limit","reason":"kv_value_too_large","message":"goat.store value exceeds 16 KiB limit.","retryable":false,"effectStarted":false}"#));
                        }
                    }
                }
                if is_task
                    && arg_obj
                        .get("mode")
                        .and_then(Json::as_str)
                        .is_some_and(|m| m.trim().eq_ignore_ascii_case("wait"))
                {
                    return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"wait_forbidden","message":"Wait mode is forbidden in code cells; use async mode and let GOAT wake you.","retryable":false,"effectStarted":false}"#));
                }
                if is_task && b.task_count >= MAX_GOAT_TASKS_PER_CELL {
                    return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"task_call_limit","message":"Per-cell task creation limit (4) reached.","retryable":false,"effectStarted":false}"#));
                }
                if serde_json::to_vec(&data).map(|v| v.len()).unwrap_or(usize::MAX) > b.limits.args {
                    return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"call_limit","message":"The code cell argument limit was reached.","retryable":false,"effectStarted":false}"#));
                }
                b.next_id += 1;
                b.count += 1;
                if !is_kv {
                    *b.tool_counts.entry(path.clone()).or_insert(0) += 1;
                }
                if is_task {
                    b.task_count += 1;
                }
                let id = b.next_id;
                let effective_deadline_ms = match remaining_wall_ms {
                    Some(rem) if rem.is_finite() && rem >= 0.0 => {
                        let clamped = (rem.floor() as u64).min(b.limits.wall);
                        b.deadline_ms.min(now_ms().saturating_add(clamped))
                    }
                    _ => b.deadline_ms,
                };
                let mut frame = json!({
                    "t": "call",
                    "runId": b.run,
                    "turnId": b.turn,
                    "cellId": b.cell,
                    "callId": id,
                    "method": method,
                    "path": path,
                    "args": data,
                    "deadlineMs": effective_deadline_ms
                });
                if parallel {
                    frame["parallel"] = json!(true);
                }
                if let Some(line) = call_line.filter(|&l| l > 0) {
                    frame["callLine"] = json!(line);
                }
                if send(&frame).is_err() {
                    b.output_failed = true;
                    return Err(Exception::throw_message(&ctx, "host output failed"));
                }
                b.pending.insert(id, Pending { method, place: id, binding: None });
                Ok(id)
            })?;
            let b=bridge.clone();
            let goat_notify=Function::new(ctx.clone(), move |ctx: Ctx<'_>, message: String| {
                let mut b=b.borrow_mut();
                if b.aborted.get() {
                    return Err(throw_json_error(&ctx, r#"{"code":"aborted","reason":"aborted","message":"Cell aborted by host.","retryable":false,"effectStarted":false}"#));
                }
                if b.mode != CellMode::Code {
                    return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"code_mode_only","message":"goat.notify is only available in Code Mode cells.","retryable":false,"effectStarted":false}"#));
                }
                // Never truncate before host redaction: drop oversized messages intact so a
                // secret crossing the 1024-byte display boundary can never be split and leaked.
                if message.len() > MAX_NOTIFY_WIRE_BYTES
                    || b.notify_count >= MAX_NOTIFY_PER_CELL
                    || message.len() > MAX_NOTIFY_WIRE_TOTAL_BYTES.saturating_sub(b.notify_bytes)
                {
                    b.notifications_truncated = true;
                    return Ok(());
                }
                b.notify_count += 1;
                b.notify_bytes += message.len();
                let frame = json!({
                    "t": "notify",
                    "runId": b.run,
                    "turnId": b.turn,
                    "cellId": b.cell,
                    "seq": b.notify_count,
                    "message": message,
                });
                if send(&frame).is_err() {
                    b.output_failed = true;
                    return Err(Exception::throw_message(&ctx, "host output failed"));
                }
                Ok(())
            })?;
            let b=bridge.clone();
            let goat_can_batch=Function::new(ctx.clone(), move |ctx: Ctx<'_>, paths: Vec<String>, arg_lens: Vec<usize>| -> rquickjs::Result<()> {
                let mut b=b.borrow_mut();
                if b.aborted.get() {
                    return Err(throw_json_error(&ctx, r#"{"code":"aborted","reason":"aborted","message":"Cell aborted by host.","retryable":false,"effectStarted":false}"#));
                }
                if b.mode != CellMode::Code {
                    return Err(reject_screen_mode_goat_bridge(&ctx, &mut b, "goat.parallel"));
                }
                if paths.len() != arg_lens.len() || paths.len() > CODE_PARALLEL_MAX {
                    return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"Invalid goat.parallel batch.","retryable":false,"effectStarted":false}"#));
                }
                if b.count.saturating_add(paths.len()) > b.limits.calls
                    || b.pending_places().saturating_add(paths.len()) > b.limits.pending
                {
                    return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"call_limit","message":"The code cell call limit was reached.","retryable":false,"effectStarted":false}"#));
                }
                let mut batch_tool_counts: BTreeMap<&str, usize> = BTreeMap::new();
                let mut batch_tasks: usize = 0;
                for (path, arg_len) in paths.iter().zip(arg_lens.iter().copied()) {
                    if is_forbidden_goat_path(path) {
                        return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"Invalid goat call target.","retryable":false,"effectStarted":false}"#));
                    }
                    if arg_len > b.limits.args {
                        return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"call_limit","message":"The code cell argument limit was reached.","retryable":false,"effectStarted":false}"#));
                    }
                    let existing = b.tool_counts.get(path.as_str()).copied().unwrap_or(0);
                    let added = batch_tool_counts.entry(path.as_str()).or_insert(0);
                    *added += 1;
                    if existing.saturating_add(*added) > MAX_GOAT_CALLS_PER_TOOL {
                        return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"tool_call_limit","message":"Per-tool call limit (16) reached for this cell.","retryable":false,"effectStarted":false}"#));
                    }
                    if is_task_goat_path(path) {
                        batch_tasks += 1;
                        if b.task_count.saturating_add(batch_tasks) > MAX_GOAT_TASKS_PER_CELL {
                            return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"task_call_limit","message":"Per-cell task creation limit (4) reached.","retryable":false,"effectStarted":false}"#));
                        }
                    }
                }
                Ok(())
            })?;
            let b=bridge.clone(); let log=Function::new(ctx.clone(), move |line:String| { b.borrow_mut().console.push(line); })?;
            let b=bridge.clone();
            let group=Function::new(ctx.clone(), move |raw:String, binding:Option<u64>| {
                let Ok(Json::Array(entries))=serde_json::from_str::<Json>(&raw) else { return false; };
                let mut b=b.borrow_mut();
                if b.aborted.get() { return false; }
                if entries.len() < 2 || entries.len() > GROUP_MAX || entries.len() > b.limits.calls.saturating_sub(b.count) || b.pending_places() >= b.limits.pending || b.group.is_some() { return false; }
                let mut expected = Vec::with_capacity(entries.len());
                for entry in entries {
                    let Some(pair) = entry.as_array().filter(|p| p.len() == 2) else { return false; };
                    let (Some(method),Some(args)) = (pair[0].as_str(),pair[1].as_str()) else { return false; };
                    if b.arguments(args,binding).is_err() { return false; }
                    expected.push((method.to_owned(),args.to_owned(),binding));
                }
                let place = b.next_id + 1;
                b.group = Some(Group { expected, index: 0, place });
                true
            })?;
            let bytes = Function::new(ctx.clone(), |text: String| text.len())?;
            let b=bridge.clone();
            let input_fits = Function::new(ctx.clone(), move |args: String| {
                let b = b.borrow();
                args.len() <= b.limits.args && b.limits.calls.saturating_sub(b.count) >= 2
            })?;
            let b=bridge.clone();
            let d_sleep=deadline.clone();
            let native_sleep=Function::new(ctx.clone(), move |ctx: Ctx<'_>, ms: f64| -> rquickjs::Result<u64> {
                let mut b=b.borrow_mut();
                if b.aborted.get() {
                    return Err(throw_json_error(&ctx, r#"{"code":"aborted","reason":"aborted","message":"Cell aborted by host.","retryable":false,"effectStarted":false}"#));
                }
                if !ms.is_finite() || ms < 0.0 {
                    return Err(throw_json_error(&ctx, r#"{"code":"invalid_argument","reason":"invalid_argument","message":"sleep(ms) requires a finite non-negative number of milliseconds; nothing was sent.","retryable":false,"effectStarted":false}"#));
                }
                if b.timers.len() >= MAX_PENDING_TIMERS {
                    return Err(throw_json_error(&ctx, r#"{"code":"call_limit","reason":"timer_limit","message":"Too many concurrent sleep timers in one cell.","retryable":false,"effectStarted":false}"#));
                }
                let now = Instant::now();
                let requested_ms = (ms.ceil() as u64).min(MAX_SLEEP_MS);
                let wake_at = match d_sleep.get() {
                    Some(cell_end) => {
                        let remaining = cell_end.saturating_duration_since(now);
                        let cap = remaining.saturating_sub(Duration::from_millis(50));
                        now + Duration::from_millis(requested_ms).min(cap)
                    }
                    None => now + Duration::from_millis(requested_ms),
                };
                b.next_id += 1;
                let id = b.next_id;
                b.timers.insert(id, wake_at);
                Ok(id)
            })?;
            let b=bridge.clone();
            // Cancels one pending timer of this cell; an id that already fired or never existed is a no-op.
            let native_clear_sleep=Function::new(ctx.clone(), move |id: f64| -> bool {
                id.is_finite() && id >= 0.0 && b.borrow_mut().timers.remove(&(id as u64)).is_some()
            })?;
            let b=bridge.clone();
            let d_budget=deadline.clone();
            // Returns [hostMaxCalls, hostMaxWallMs, hostMaxBytes, monotonicElapsedMs, cellRemainingWallMs, callsLeft].
            let goat_budget_state=Function::new(ctx.clone(), move || -> Vec<f64> {
                let b = b.borrow();
                let now = Instant::now();
                let elapsed_ms = now
                    .saturating_duration_since(b.cell_start)
                    .as_millis()
                    .min(u64::MAX as u128) as f64;
                let remaining_ms = d_budget.get().map_or(b.limits.wall, |end| {
                    end.saturating_duration_since(now)
                        .as_millis()
                        .min(u64::MAX as u128) as u64
                }) as f64;
                vec![
                    b.limits.calls as f64,
                    b.limits.wall as f64,
                    b.limits.output as f64,
                    elapsed_ms,
                    remaining_ms,
                    b.limits.calls.saturating_sub(b.count) as f64,
                ]
            })?;
            let b=bridge.clone();
            let goat_require_code_mode=Function::new(ctx.clone(), move |ctx: Ctx<'_>, api: String| -> rquickjs::Result<()> {
                let mut b=b.borrow_mut();
                if b.aborted.get() {
                    return Err(throw_json_error(&ctx, r#"{"code":"aborted","reason":"aborted","message":"Cell aborted by host.","retryable":false,"effectStarted":false}"#));
                }
                if b.mode != CellMode::Code {
                    let name = if api.is_empty() { "goat.call" } else { api.as_str() };
                    return Err(reject_screen_mode_goat_bridge(&ctx, &mut b, name));
                }
                Ok(())
            })?;
            let guest = Array::new(ctx.clone())?; guest.set(0, guest_object.restore(&ctx)?)?; guest.set(1, guest_array.restore(&ctx)?)?; guest.set(2, guest_state.restore(&ctx)?)?; guest.set(3, guest_promise.restore(&ctx)?)?; guest.set(4, guest_error.restore(&ctx)?)?; guest.set(5, guest_regexp.restore(&ctx)?)?;
            let native_fns = Array::new(ctx.clone())?; native_fns.set(0, host)?; native_fns.set(1, goat_host)?; native_fns.set(2, goat_can_batch)?; native_fns.set(3, goat_notify)?; native_fns.set(4, native_sleep)?; native_fns.set(5, native_clear_sleep)?; native_fns.set(6, goat_budget_state)?; native_fns.set(7, goat_require_code_mode)?;
            let (locator_page, extract_page, crawl_page) = (json!(LOCATOR_PAGE), json!(EXTRACT_PAGE), json!(CRAWL_PAGE));
            let install:Function=ctx.eval(format!("(__natives,__log,__hostGroup,__platform,__bytes,__guest,__inputFits) => {{ const __native = __natives[0], __goatNative = __natives[1], __goatCanBatch = __natives[2], __goatNotify = __natives[3], __nativeSleep = __natives[4], __nativeClearSleep = __natives[5], __goatBudgetState = __natives[6], __goatRequireCodeMode = __natives[7]; const __guestObjectPrototype = __guest[0], __guestArrayPrototype = __guest[1], __guestState = __guest[2], __guestPromise = __guest[3], __guestError = __guest[4], __guestRegExpPrototype = __guest[5]; const pending = new Map(); const receipts = new WeakMap(); const partials = new WeakMap(); const __rememberPartial = Function.prototype.call.bind(WeakMap.prototype.set, partials); const __readPartial = Function.prototype.call.bind(WeakMap.prototype.get, partials); const __rememberReceipt = Function.prototype.call.bind(WeakMap.prototype.set, receipts); const __readReceipt = Function.prototype.call.bind(WeakMap.prototype.get, receipts); const __host = (method,args,key) => {{ const id=__native(method,args,key); return new Promise((resolve,reject)=>pending.set(id,[resolve,reject])); }}; const __goatHost = (method,path,args,parallel,callLine,remainingWallMs) => {{ const id=__goatNative(method,path,args,parallel,callLine,remainingWallMs); return new Promise((resolve,reject)=>pending.set(id,[resolve,reject])); }}; const __sleep = (ms) => {{ if (typeof ms !== 'number' || !Number.isFinite(ms) || ms < 0) throw new ScreenError('invalid_argument', 'sleep(ms) requires a finite non-negative number of milliseconds; nothing was sent.', true); const id=__nativeSleep(ms); return new Promise((resolve,reject)=>pending.set(id,[() => resolve(undefined),reject])); }}; {NOTES}\n{APP_BATCH}\nconst __LOCATOR_PAGE = {locator_page}, __EXTRACT_PAGE = {extract_page}, __CRAWL_PAGE = {crawl_page};\n{LOCATORS}\n{COLLECT}\n{CRAWL}\n{PRELUDE}\n{GOAT_PRELUDE}\n return [(id,ok,payload,bindingKey) => {{ const pair=pending.get(id); if(pair) {{ pending.delete(id); if (ok) pair[0]({{payload,bindingKey,callId:id}}); else pair[1]({{payload,callId:id}}); }} }}, (error) => {{ const partial = __readPartial(error); return partial === undefined ? __readReceipt(error) : 'partial:' + partial; }}, () => {{ __screenResults.length = 0; __resetCellTimers(); __resetGoatBudgets(); }}, () => {{ try {{ return __screenResults.length ? __jsonStringify(__screenResults) : ''; }} catch (_) {{ return ''; }} }}, () => {{ try {{ return __screenEmitted.length ? __jsonStringify(__screenEmitted) : ''; }} catch (_) {{ return ''; }} }}]; }}"))?; let platform = if cfg!(target_os = "macos") { "darwin" } else { std::env::consts::OS }; let functions: Array=install.call((native_fns,log,group,platform,bytes,guest,input_fits))?; let dispatch: Function=functions.get(0)?; let receipt: Function=functions.get(1)?; let reset_results: Function=functions.get(2)?; let read_results: Function=functions.get(3)?; let read_emitted: Function=functions.get(4)?;
            let screen: Value = ctx.globals().get("screen")?;
            let sleep_fn: Value = ctx.globals().get("sleep")?;
            let timers = Array::new(ctx.clone())?;
            timers.set(0, ctx.globals().get::<_, Value>("setTimeout")?)?;
            timers.set(1, ctx.globals().get::<_, Value>("clearTimeout")?)?;
            let console: Value = ctx.globals().get("console")?;
            let goat: Value = ctx.globals().get("goat")?;
            let scope: rquickjs::Object = ctx.eval(CELL_SCOPE)?;
            ctx.eval::<(), _>(include_str!("../freeze_intrinsics.js"))?;
            Ok((Persistent::save(&ctx,dispatch), Persistent::save(&ctx,receipt), Persistent::save(&ctx,reset_results), Persistent::save(&ctx,read_results), Persistent::save(&ctx,read_emitted), Persistent::save(&ctx,screen), Persistent::save(&ctx,sleep_fn), Persistent::save(&ctx,timers), Persistent::save(&ctx,console), Persistent::save(&ctx,goat), Persistent::save(&ctx,scope)))
        })?;
        ctx.with(|ctx| -> rquickjs::Result<()> {
            ctx.globals().set("screen", screen.restore(&ctx)?)?;
            ctx.globals().set("sleep", sleep_fn.restore(&ctx)?)?;
            let timers = timers.restore(&ctx)?;
            ctx.globals().set("setTimeout", timers.get::<Value>(0)?)?;
            ctx.globals().set("clearTimeout", timers.get::<Value>(1)?)?;
            ctx.globals().set("console", console.restore(&ctx)?)?;
            ctx.globals().set("goat", goat.restore(&ctx)?)?;
            // After screen, sleep, the timers, console and goat, so all count as the runtime's own names.
            ctx.eval::<(), _>(KEEP_DECLARATIONS)?;
            Ok(())
        })?;
        Ok(Self {
            ctx: Some(ctx),
            trusted: Some(trusted),
            rt,
            bridge,
            aborted,
            deadline,
            slice_deadline,
            slice_tripped,
            tracked,
            overflow,
            dispatch: Some(dispatch),
            receipt: Some(receipt),
            reset_results: Some(reset_results),
            read_results: Some(read_results),
            read_emitted: Some(read_emitted),
            scope: Some(scope),
            poisoned: false,
        })
    }
}

const SCREEN_CELL_BRIDGE_NEXT_STEP: &str = "Do not retry in goat_screen_run. Call GOAT tools directly with goat_call (for large workspace files, pass path on artifact.create or artifact.update), or use code.run (goat_run) when Code Mode is enabled in this session.";

fn reject_screen_mode_goat_bridge(ctx: &Ctx<'_>, b: &mut Bridge, api: &str) -> rquickjs::Error {
    let err = json!({
        "code": "unsupported",
        "reason": "code_mode_bridge_unsupported_in_screen_cell",
        "message": format!("{api} is not supported inside goat_screen_run screen cells."),
        "retryable": false,
        "effectStarted": false,
        "nothingSent": true,
        "nextStep": SCREEN_CELL_BRIDGE_NEXT_STEP,
    });
    let size = serde_json::to_vec(&err).map_or(usize::MAX, |v| v.len());
    if size <= (16 * 1024usize).saturating_sub(b.host_error_bytes) {
        b.host_error_bytes += size;
        b.host_errors.push(err.clone());
    } else {
        b.host_errors_truncated = true;
    }
    b.last_host_error = Some(err.clone());
    throw_json_error(ctx, &err.to_string())
}
