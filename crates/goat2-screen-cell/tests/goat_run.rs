//! On Windows the cell runs only inside the AppContainer and Job Object that goat2-host-screen
//! creates for it, and a bare binary refuses at boot (`TokenIsAppContainer`); see
//! `windows_bare_cell_refuses_to_run_outside_the_host_sandbox` in tests/isolation.rs. On Windows
//! the sandboxed cell is driven end to end by goat2-host-screen's win_sandbox tests.
#![cfg(not(windows))]

use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

struct Process {
    child: Child,
    input: ChildStdin,
    frames: Receiver<Value>,
}

impl Process {
    fn new() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_goat2-screen-cell"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, frames) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let Ok(frame) = serde_json::from_str(&line) else {
                    break;
                };
                if tx.send(frame).is_err() {
                    break;
                }
            }
        });
        let mut process = Self {
            child,
            input,
            frames,
        };
        let hello = process.next();
        assert_eq!(hello["t"], "hello");
        assert_eq!(hello["version"], 1);
        process.send(json!({"t": "boot", "version": 1}));
        let ready = process.next();
        assert_eq!(ready["t"], "ready", "{ready}");
        assert_eq!(ready["version"], 1);
        process
    }

    fn send(&mut self, value: Value) {
        serde_json::to_writer(&mut self.input, &value).unwrap();
        self.input.write_all(b"\n").unwrap();
        self.input.flush().unwrap();
    }

    fn next(&self) -> Value {
        self.frames
            .recv_timeout(Duration::from_secs(10))
            .expect("child frame")
    }

    fn code_cell(&mut self, id: &str, code: &str, reset: bool, limits: Value) {
        self.send(json!({
            "t": "cell",
            "mode": "code",
            "runId": "run",
            "turnId": "turn",
            "cellId": id,
            "code": code,
            "reset": reset,
            "limits": limits,
            "deadlineMs": deadline(5000),
        }));
    }

    fn reply_ok(&mut self, cell: &str, call_id: u64, value: Value) {
        self.send(json!({
            "t": "reply",
            "cellId": cell,
            "callId": call_id,
            "result": { "v": value },
        }));
    }

    fn reply_err(&mut self, cell: &str, call_id: u64, error: Value) {
        self.send(json!({
            "t": "reply",
            "cellId": cell,
            "callId": call_id,
            "error": error,
        }));
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn deadline(delta: u64) -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + delta
}

#[test]
fn goat_global_is_frozen_and_cannot_be_shadowed_by_kept_declarations() {
    let mut p = Process::new();
    p.code_cell(
        "frozen",
        r#"
        const isFrozen = Object.isFrozen(goat)
          && Object.isFrozen(goat.call)
          && Object.isFrozen(goat.describe)
          && Object.isFrozen(goat.parallel)
          && Object.isFrozen(goat.task)
          && Object.isFrozen(goat.store)
          && Object.isFrozen(goat.load)
          && Object.isFrozen(goat.delete)
          && Object.isFrozen(goat.notify);
        try { goat.call = () => 'hacked'; } catch (_) {}
        try { goat.store = () => 'hacked'; } catch (_) {}
        try { goat.notify = () => 'hacked'; } catch (_) {}
        return [
          isFrozen,
          typeof goat.call,
          typeof goat.describe,
          typeof goat.parallel,
          typeof goat.task,
          typeof goat.store,
          typeof goat.load,
          typeof goat.delete,
          typeof goat.notify,
        ];
        "#,
        false,
        json!({}),
    );
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!([
            true, "function", "function", "function", "function", "function", "function",
            "function", "function"
        ]),
        "{out}"
    );

    // Declaring `const goat = 123` inside a cell must never overwrite the runtime's `globalThis.goat`.
    p.code_cell("shadow", "const goat = 123; return goat;", false, json!({}));
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], 123, "{out}");

    p.code_cell("after-shadow", "return typeof goat.call;", false, json!({}));
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], "function", "{out}");
}

#[test]
fn goat_call_happy_path_guest_prototypes_and_accurate_call_line() {
    let mut p = Process::new();
    // Line 1: first goat.call
    // Line 2: comment
    // Line 3: second goat.call
    let code = "const first = await goat.call('thread.list', { limit: 5 });\n// line 2\nconst second = await goat.call('thread.read', { threadId: 't1' });\nreturn [first instanceof Object, first.items instanceof Array, second.id === 't1', first.items[0].name];";
    p.code_cell("lines", code, false, json!({}));

    let c1 = p.next();
    assert_eq!(c1["t"], "call", "{c1}");
    assert_eq!(c1["method"], "goat.call", "{c1}");
    assert_eq!(c1["path"], "thread.list", "{c1}");
    assert_eq!(c1["args"], json!([{"limit": 5}]), "{c1}");
    assert_eq!(c1["callLine"], 1, "{c1}");
    p.reply_ok(
        "lines",
        c1["callId"].as_u64().unwrap(),
        json!({"items": [{"name": "alpha"}]}),
    );

    let c2 = p.next();
    assert_eq!(c2["t"], "call", "{c2}");
    assert_eq!(c2["method"], "goat.call", "{c2}");
    assert_eq!(c2["path"], "thread.read", "{c2}");
    assert_eq!(c2["args"], json!([{"threadId": "t1"}]), "{c2}");
    assert_eq!(c2["callLine"], 3, "{c2}");
    p.reply_ok("lines", c2["callId"].as_u64().unwrap(), json!({"id": "t1"}));

    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], json!([true, true, true, "alpha"]), "{out}");
}

#[test]
fn goat_call_propagates_host_error_fields_and_preserves_receipt() {
    let mut p = Process::new();
    p.code_cell(
        "err-caught",
        r#"
        let info;
        try {
          await goat.call('thread.read', { threadId: 'missing' });
        } catch (e) {
          info = {
            isError: e instanceof Error,
            name: e.name,
            code: e.code,
            reason: e.reason,
            message: e.message,
            retryable: e.retryable,
            effectStarted: e.effectStarted,
            nothingSent: e.nothingSent,
          };
        }
        return info;
        "#,
        false,
        json!({}),
    );
    let call = p.next();
    assert_eq!(call["method"], "goat.call", "{call}");
    let host_err = json!({
        "code": "not_found",
        "reason": "missing_thread",
        "message": "Thread was not found.",
        "retryable": false,
        "effectStarted": false,
    });
    p.reply_err("err-caught", call["callId"].as_u64().unwrap(), host_err);
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({
            "isError": true,
            "name": "GoatError",
            "code": "not_found",
            "reason": "missing_thread",
            "message": "Thread was not found.",
            "retryable": false,
            "effectStarted": false,
            "nothingSent": true,
        }),
        "{out}"
    );

    // When effectStarted is true, nothingSent must be false; uncaught error preserves host receipt.
    p.code_cell(
        "err-uncaught",
        "return await goat.call('thread.send', { text: 'hi' });",
        false,
        json!({}),
    );
    let call = p.next();
    let uncaught_err = json!({
        "code": "timeout",
        "reason": "upstream_timeout",
        "message": "Upstream timed out.",
        "retryable": true,
        "effectStarted": true,
    });
    p.reply_err(
        "err-uncaught",
        call["callId"].as_u64().unwrap(),
        uncaught_err.clone(),
    );
    let out = p.next();
    assert_eq!(out["status"], "failed", "{out}");
    assert_eq!(out["error"], uncaught_err, "{out}");
    assert_eq!(out["hostErrorsMayHaveLanded"], true, "{out}");
}

#[test]
fn goat_call_rejects_wait_and_recursive_meta_calls_before_sending() {
    let mut p = Process::new();
    p.code_cell(
        "reject-local",
        r#"
        const cases = [
          ['thread.wait', {}],
          ['operation.wait', {}],
          ['custom.thing.wait', {}],
          ['goat_thread_wait', {}],
          ['goat_operation_wait', {}],
          ['GOAT_THREAD_WAIT', {}],
          ['task.create', { task: 'x', mode: 'wait' }],
          ['goat_task_create', { task: 'x', mode: 'wait' }],
          ['thread.start', { prompt: 'x', mode: 'wait' }],
          ['goat_thread_start', { prompt: 'x', mode: 'WAIT' }],
          ['surface.call', {}],
          ['goat_call', {}],
          ['code.run', {}],
          ['goat_run', {}],
          ['', {}],
          ['x'.repeat(257), {}],
          [42, {}],
          ['thread.list', null],
          ['thread.list', [1, 2]],
        ];
        const results = [];
        for (const [path, args] of cases) {
          try {
            await goat.call(path, args);
            results.push({ path, ok: true });
          } catch (e) {
            const lower = typeof path === 'string' ? path.toLowerCase() : '';
            const isWaitPath = lower.endsWith('.wait') || lower.endsWith('_wait');
            const isWaitMode = args && typeof args === 'object' && typeof args.mode === 'string' && args.mode.toLowerCase() === 'wait';
            results.push({
              ok: false,
              isError: e instanceof Error,
              code: e.code,
              effectStarted: e.effectStarted,
              nothingSent: e.nothingSent,
              hasWaitHint: (isWaitPath || isWaitMode) ? e.message.toLowerCase().includes('wake') : true,
            });
          }
        }
        return results;
        "#,
        false,
        json!({}),
    );
    // Must go straight to result with ZERO call frames sent!
    let out = p.next();
    assert_eq!(
        out["t"], "result",
        "forbidden call dispatched to host: {out}"
    );
    assert_eq!(out["status"], "completed", "{out}");
    let results = out["value"].as_array().unwrap();
    assert_eq!(results.len(), 19);
    for (idx, item) in results.iter().enumerate() {
        assert_eq!(item["ok"], false, "case {idx}: {item}");
        assert_eq!(item["isError"], true, "case {idx}: {item}");
        assert_eq!(item["code"], "invalid_argument", "case {idx}: {item}");
        assert_eq!(item["effectStarted"], false, "case {idx}: {item}");
        assert_eq!(item["nothingSent"], true, "case {idx}: {item}");
        assert_eq!(item["hasWaitHint"], true, "case {idx}: {item}");
    }
}

#[test]
fn goat_describe_normalizes_string_object_and_omitted_args() {
    let mut p = Process::new();
    p.code_cell(
        "desc",
        "const a = await goat.describe('send message');\nconst b = await goat.describe({ path: 'thread.read', detail: 'summary' });\nconst c = await goat.describe();\nreturn [a, b, c];",
        false,
        json!({}),
    );

    let c1 = p.next();
    assert_eq!(c1["method"], "goat.describe", "{c1}");
    assert_eq!(c1["path"], "surface.describe", "{c1}");
    assert_eq!(c1["args"], json!([{"query": "send message"}]), "{c1}");
    assert_eq!(c1["callLine"], 1, "{c1}");
    p.reply_ok("desc", c1["callId"].as_u64().unwrap(), json!({"n": 1}));

    let c2 = p.next();
    assert_eq!(c2["method"], "goat.describe", "{c2}");
    assert_eq!(c2["path"], "surface.describe", "{c2}");
    assert_eq!(
        c2["args"],
        json!([{"path": "thread.read", "detail": "summary"}]),
        "{c2}"
    );
    assert_eq!(c2["callLine"], 2, "{c2}");
    p.reply_ok("desc", c2["callId"].as_u64().unwrap(), json!({"n": 2}));

    let c3 = p.next();
    assert_eq!(c3["method"], "goat.describe", "{c3}");
    assert_eq!(c3["path"], "surface.describe", "{c3}");
    assert_eq!(c3["args"], json!([{}]), "{c3}");
    assert_eq!(c3["callLine"], 3, "{c3}");
    p.reply_ok("desc", c3["callId"].as_u64().unwrap(), json!({"n": 3}));

    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], json!([{"n": 1}, {"n": 2}, {"n": 3}]), "{out}");
}

#[test]
fn goat_parallel_multiplexes_up_to_thirty_two_reads_and_validates_upfront() {
    let mut p = Process::new();

    // Empty array resolves [] without sending any frames.
    p.code_cell(
        "par-empty",
        "const r = await goat.parallel([]); return [r instanceof Array, r.length];",
        false,
        json!({}),
    );
    let out = p.next();
    assert_eq!(out["t"], "result", "{out}");
    assert_eq!(out["value"], json!([true, 0]), "{out}");

    // >32 entries or any invalid entry (*.wait / recursive) rejects BEFORE sending any frame!
    p.code_cell(
        "par-invalid",
        r#"
        const thirtyThree = Array.from({ length: 33 }, (_, i) => ({ path: 'p.' + i, args: { i } }));
        const withWait = [
          { path: 'thread.read', args: { i: 0 } },
          ['thread.wait', { threadId: 't1' }],
        ];
        const withUnderscoreWait = [
          { path: 'thread.read', args: { i: 0 } },
          ['goat_operation_wait', { operationId: 'op1' }],
        ];
        const withTaskWaitMode = [
          { path: 'thread.read', args: { i: 0 } },
          ['goat_task_create', { task: 'x', mode: 'wait' }],
        ];
        const withRecursive = [
          ['thread.read', { i: 0 }],
          { path: 'goat_run', args: { code: 'return 1' } },
        ];
        const withSurfaceCall = [
          { path: 'thread.read', args: {} },
          { path: 'surface.call', args: {} },
        ];
        const out = [];
        for (const batch of [thirtyThree, withWait, withUnderscoreWait, withTaskWaitMode, withRecursive, withSurfaceCall]) {
          try {
            await goat.parallel(batch);
            out.push('unexpected');
          } catch (e) {
            out.push([e.code, e.effectStarted, e.nothingSent]);
          }
        }
        return out;
        "#,
        false,
        json!({}),
    );
    let out = p.next();
    assert_eq!(
        out["t"], "result",
        "invalid parallel batch dispatched a frame: {out}"
    );
    assert_eq!(
        out["value"],
        json!([
            ["invalid_argument", false, true],
            ["invalid_argument", false, true],
            ["invalid_argument", false, true],
            ["invalid_argument", false, true],
            ["invalid_argument", false, true],
            ["invalid_argument", false, true],
        ]),
        "{out}"
    );

    // 32 concurrent multiplexed reads (mixed object + tuple syntax), replied out-of-order,
    // must all be emitted BEFORE any reply is sent and must resolve in input order!
    p.code_cell(
        "par-thirty-two",
        r#"
        const specs = Array.from({ length: 32 }, (_, idx) => {
          if (idx === 30) return { path: 'p.30' };
          if (idx === 31) return ['p.31'];
          return idx % 2 === 0 ? { path: 'p.' + idx, args: { idx } } : ['p.' + idx, { idx }];
        });
        return await goat.parallel(specs);
        "#,
        false,
        json!({}),
    );
    let mut call_ids = Vec::new();
    for idx in 0..32 {
        let frame = p.next();
        assert_eq!(frame["t"], "call", "expected 32 concurrent calls: {frame}");
        assert_eq!(frame["method"], "goat.call", "{frame}");
        assert_eq!(frame["path"], format!("p.{idx}"), "{frame}");
        assert_eq!(frame["parallel"], true, "{frame}");
        if idx < 30 {
            assert_eq!(frame["args"], json!([{"idx": idx}]), "{frame}");
        } else {
            assert_eq!(frame["args"], json!([{}]), "{frame}");
        }
        call_ids.push((idx, frame["callId"].as_u64().unwrap()));
    }
    // Reply in reverse order to prove Promise.all preserves original order!
    for &(idx, call_id) in call_ids.iter().rev() {
        p.reply_ok("par-thirty-two", call_id, json!({"got": idx}));
    }
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    let expected: Vec<Value> = (0..32).map(|idx| json!({"got": idx})).collect();
    assert_eq!(out["value"], Value::Array(expected), "{out}");
}

#[test]
fn goat_parallel_pre_admission_rejects_over_limit_batches_without_sending_frames() {
    let mut p = Process::new();

    // 1. Batch exceeding lowered pendingCalls (4) emits ZERO frames and leaves cell unpoisoned.
    p.code_cell(
        "par-preadmit-pending",
        r#"
        let rejected;
        try {
          await goat.parallel(Array.from({ length: 5 }, (_, i) => ['a.' + i, { i }]));
        } catch (e) {
          rejected = {
            name: e.name,
            code: e.code,
            effectStarted: e.effectStarted,
            nothingSent: e.nothingSent,
          };
        }
        const ok = await goat.call('after.pending', { step: 1 });
        return { rejected, ok };
        "#,
        false,
        json!({"pendingCalls": 4}),
    );
    let first = p.next();
    assert_eq!(
        first["t"], "call",
        "expected follow-up call after rejected batch: {first}"
    );
    assert_eq!(
        first["path"], "after.pending",
        "over-pendingCalls batch leaked a frame before rejection: {first}"
    );
    p.reply_ok(
        "par-preadmit-pending",
        first["callId"].as_u64().unwrap(),
        json!({"ok": true}),
    );
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({
            "rejected": {
                "name": "GoatError",
                "code": "call_limit",
                "effectStarted": false,
                "nothingSent": true,
            },
            "ok": {"ok": true},
        }),
        "{out}"
    );

    // 2. Batch exceeding remaining callsPerCell (3 used + 3 requested > 5) emits ZERO frames;
    //    subsequent 2-call batch still fits within the remaining budget.
    p.code_cell(
        "par-preadmit-calls",
        r#"
        for (let i = 0; i < 3; i++) {
          await goat.call('b.' + i, { i });
        }
        let rejected;
        try {
          await goat.parallel([['b.3', {}], ['b.4', {}], ['b.5', {}]]);
        } catch (e) {
          rejected = {
            name: e.name,
            code: e.code,
            effectStarted: e.effectStarted,
            nothingSent: e.nothingSent,
          };
        }
        const after = await goat.parallel([['b.ok0', {}], ['b.ok1', {}]]);
        return { rejected, after };
        "#,
        false,
        json!({"callsPerCell": 5}),
    );
    for idx in 0..3 {
        let call = p.next();
        assert_eq!(call["path"], format!("b.{idx}"), "{call}");
        p.reply_ok(
            "par-preadmit-calls",
            call["callId"].as_u64().unwrap(),
            json!(idx),
        );
    }
    let ok0 = p.next();
    let ok1 = p.next();
    assert_eq!(
        ok0["path"], "b.ok0",
        "over-callsPerCell batch leaked a frame: {ok0}"
    );
    assert_eq!(
        ok1["path"], "b.ok1",
        "over-callsPerCell batch leaked a frame: {ok1}"
    );
    p.reply_ok(
        "par-preadmit-calls",
        ok0["callId"].as_u64().unwrap(),
        json!("zero"),
    );
    p.reply_ok(
        "par-preadmit-calls",
        ok1["callId"].as_u64().unwrap(),
        json!("one"),
    );
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({
            "rejected": {
                "name": "GoatError",
                "code": "call_limit",
                "effectStarted": false,
                "nothingSent": true,
            },
            "after": ["zero", "one"],
        }),
        "{out}"
    );

    // 3. Batch exceeding per-tool cap (16) or task cap (4) emits ZERO frames and stays unpoisoned.
    p.code_cell(
        "par-preadmit-caps",
        r#"
        let toolRejected;
        try {
          await goat.parallel(Array.from({ length: 17 }, (_, i) => ['thread.read', { i }]));
        } catch (e) {
          toolRejected = {
            name: e.name,
            code: e.code,
            reason: e.reason,
            effectStarted: e.effectStarted,
            nothingSent: e.nothingSent,
          };
        }
        let taskRejected;
        try {
          await goat.parallel(Array.from({ length: 5 }, (_, i) => ['task.create', { task: 't' + i }]));
        } catch (e) {
          taskRejected = {
            name: e.name,
            code: e.code,
            reason: e.reason,
            effectStarted: e.effectStarted,
            nothingSent: e.nothingSent,
          };
        }
        const followUp = await goat.call('thread.read', { i: 0 });
        return { toolRejected, taskRejected, followUp };
        "#,
        false,
        json!({}),
    );
    let call = p.next();
    assert_eq!(call["t"], "call", "{call}");
    assert_eq!(call["path"], "thread.read", "{call}");
    assert_eq!(
        call["args"],
        json!([{"i": 0}]),
        "over-cap batch leaked a frame before follow-up: {call}"
    );
    p.reply_ok(
        "par-preadmit-caps",
        call["callId"].as_u64().unwrap(),
        json!({"ok": true}),
    );
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert!(out.get("poisoned").is_none(), "{out}");
    assert_eq!(
        out["value"],
        json!({
            "toolRejected": {
                "name": "GoatError",
                "code": "call_limit",
                "reason": "tool_call_limit",
                "effectStarted": false,
                "nothingSent": true,
            },
            "taskRejected": {
                "name": "GoatError",
                "code": "call_limit",
                "reason": "task_call_limit",
                "effectStarted": false,
                "nothingSent": true,
            },
            "followUp": {"ok": true},
        }),
        "{out}"
    );

    // Follow-up cell without reset confirms runtime was never poisoned.
    p.code_cell("par-preadmit-clean", "return 42;", false, json!({}));
    let clean = p.next();
    assert_eq!(clean["status"], "completed", "{clean}");
    assert_eq!(clean["value"], 42, "{clean}");
}

#[test]
fn code_mode_allows_512kib_replies_and_64kib_console_while_screen_mode_stays_tight() {
    let mut p = Process::new();

    // 1. Code mode accepts a >64 KiB (200 KiB) host reply and returns it cleanly.
    p.code_cell(
        "code-large-reply",
        "const data = await goat.call('blob.read', {}); return { len: data.text.length, text: data.text };",
        false,
        json!({}),
    );
    let call = p.next();
    assert_eq!(call["t"], "call", "{call}");
    assert_eq!(call["path"], "blob.read", "{call}");
    let payload = "a".repeat(200 * 1024);
    p.reply_ok(
        "code-large-reply",
        call["callId"].as_u64().unwrap(),
        json!({"text": payload}),
    );
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["valueTruncated"], false, "{out}");
    assert_eq!(out["value"]["len"], 200 * 1024, "{out}");
    assert_eq!(
        out["value"]["text"].as_str().unwrap().len(),
        200 * 1024,
        "{out}"
    );

    // 2. Code mode allows >16 KiB console output (~32 KiB) and >64 console lines (80 lines).
    p.code_cell(
        "code-large-console",
        "for (let i = 0; i < 80; i++) console.log('c'.repeat(400) + ':' + i); return 'ok';",
        false,
        json!({}),
    );
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["consoleTruncated"], false, "{out}");
    assert_eq!(out["value"], "ok", "{out}");
    let lines = out["console"].as_array().unwrap();
    assert_eq!(lines.len(), 80, "{out}");
    let total_console_bytes: usize = lines.iter().map(|line| line.as_str().unwrap().len()).sum();
    assert!(
        total_console_bytes > 16 * 1024 && total_console_bytes < 64 * 1024,
        "expected ~32 KiB console, got {total_console_bytes} bytes"
    );

    // 3. Code mode rejects return values > 512 KiB.
    p.code_cell(
        "code-over-return",
        "return 'x'.repeat(512 * 1024);",
        false,
        json!({}),
    );
    let out = p.next();
    assert_eq!(out["status"], "output_limit", "{out}");
    assert_eq!(out["valueTruncated"], true, "{out}");

    // 4. Code mode rejects host replies > 512 KiB.
    p.code_cell(
        "code-over-reply",
        "await goat.call('blob.huge', {}); return 'unexpected';",
        false,
        json!({}),
    );
    let call = p.next();
    assert_eq!(call["t"], "call", "{call}");
    p.reply_ok(
        "code-over-reply",
        call["callId"].as_u64().unwrap(),
        json!("y".repeat(512 * 1024)),
    );
    let out = p.next();
    assert_eq!(out["status"], "failed", "{out}");

    // 5. Screen mode still rejects returnBytes: 65537, consoleBytes: 16385, pendingCalls: 5, callsPerCell: 65.
    for (cell_id, limits) in [
        ("screen-over-return", json!({"returnBytes": 65537})),
        ("screen-over-console", json!({"consoleBytes": 16385})),
        ("screen-over-pending", json!({"pendingCalls": 5})),
        ("screen-over-calls", json!({"callsPerCell": 65})),
    ] {
        p.send(json!({
            "t": "cell",
            "mode": "screen",
            "runId": "run",
            "turnId": "turn",
            "cellId": cell_id,
            "code": "return 1;",
            "reset": true,
            "limits": limits,
            "deadlineMs": deadline(5000),
        }));
        let out = p.next();
        assert_eq!(out["status"], "failed", "{cell_id}: {out}");
        assert!(
            out["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("invalid limit")),
            "{cell_id}: expected invalid limit error, got {out}"
        );
    }
}

#[test]
fn goat_task_enforces_async_mode_and_per_cell_cap_of_four() {
    let mut p = Process::new();
    p.code_cell(
        "task-cell",
        r#"
        let rejectedWait;
        try {
          await goat.task({ task: 'nope', mode: 'wait' });
        } catch (e) {
          rejectedWait = { code: e.code, effectStarted: e.effectStarted, nothingSent: e.nothingSent };
        }
        const input = { task: 'work 0' };
        const ids = [];
        for (let i = 0; i < 4; i++) {
          const arg = i === 0 ? input : { task: 'work ' + i, mode: 'async' };
          const res = await goat.task(arg);
          ids.push(res.taskId);
        }
        let fifthErr;
        try {
          await goat.task({ task: 'work 4' });
        } catch (e) {
          fifthErr = { code: e.code, effectStarted: e.effectStarted, nothingSent: e.nothingSent };
        }
        return { rejectedWait, inputModeMutated: 'mode' in input, ids, fifthErr };
        "#,
        false,
        json!({}),
    );

    for i in 0..4 {
        let call = p.next();
        assert_eq!(call["t"], "call", "{call}");
        assert_eq!(call["method"], "goat.task", "{call}");
        assert_eq!(call["path"], "task.create", "{call}");
        assert_eq!(
            call["args"],
            json!([{"task": format!("work {i}"), "mode": "async"}]),
            "{call}"
        );
        p.reply_ok(
            "task-cell",
            call["callId"].as_u64().unwrap(),
            json!({"taskId": format!("task-{i}")}),
        );
    }

    // 5th task must NOT emit a call frame!
    let out = p.next();
    assert_eq!(out["t"], "result", "5th task was dispatched: {out}");
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({
            "rejectedWait": { "code": "invalid_argument", "effectStarted": false, "nothingSent": true },
            "inputModeMutated": false,
            "ids": ["task-0", "task-1", "task-2", "task-3"],
            "fifthErr": { "code": "call_limit", "effectStarted": false, "nothingSent": true },
        }),
        "{out}"
    );
}

#[test]
fn goat_call_task_and_thread_start_aliases_share_per_cell_cap_of_four() {
    let mut p = Process::new();
    p.code_cell(
        "task-aliases-cap",
        r#"
        const started = [];
        started.push((await goat.task({ task: 'w0' })).id);
        started.push((await goat.call('goat_task_create', { task: 'w1', mode: 'async' })).id);
        started.push((await goat.call('thread.start', { prompt: 'w2' })).id);
        started.push((await goat.call('goat_thread_start', { prompt: 'w3', mode: 'async' })).id);

        const rejected = [];
        for (const attempt of [
          () => goat.call('goat_task_create', { task: 'w4' }),
          () => goat.call('thread.start', { prompt: 'w5' }),
          () => goat.call('goat_thread_start', { prompt: 'w6' }),
          () => goat.call('task.create', { task: 'w7' }),
          () => goat.task({ task: 'w8' }),
        ]) {
          try {
            await attempt();
            rejected.push({ ok: true });
          } catch (e) {
            rejected.push({
              ok: false,
              code: e.code,
              reason: e.reason,
              effectStarted: e.effectStarted,
              nothingSent: e.nothingSent,
            });
          }
        }
        return { started, rejected };
        "#,
        false,
        json!({}),
    );

    let expected = [
        ("goat.task", "task.create"),
        ("goat.call", "goat_task_create"),
        ("goat.call", "thread.start"),
        ("goat.call", "goat_thread_start"),
    ];
    for (idx, (method, path)) in expected.iter().enumerate() {
        let call = p.next();
        assert_eq!(call["t"], "call", "step {idx}: {call}");
        assert_eq!(call["method"], *method, "step {idx}: {call}");
        assert_eq!(call["path"], *path, "step {idx}: {call}");
        p.reply_ok(
            "task-aliases-cap",
            call["callId"].as_u64().unwrap(),
            json!({"id": format!("ok-{idx}")}),
        );
    }

    // None of the 5th+ task/thread-start calls may emit a frame!
    let out = p.next();
    assert_eq!(
        out["t"], "result",
        "5th task/thread-start call was dispatched: {out}"
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"]["started"],
        json!(["ok-0", "ok-1", "ok-2", "ok-3"]),
        "{out}"
    );
    let rejected = out["value"]["rejected"].as_array().unwrap();
    assert_eq!(rejected.len(), 5, "{out}");
    for (idx, item) in rejected.iter().enumerate() {
        assert_eq!(item["ok"], false, "rejected {idx}: {item}");
        assert_eq!(item["code"], "call_limit", "rejected {idx}: {item}");
        assert_eq!(item["reason"], "task_call_limit", "rejected {idx}: {item}");
        assert_eq!(item["effectStarted"], false, "rejected {idx}: {item}");
        assert_eq!(item["nothingSent"], true, "rejected {idx}: {item}");
    }
}

#[test]
fn per_tool_cap_of_sixteen_blocks_polling_loops_even_with_higher_cell_limit() {
    let mut p = Process::new();
    p.code_cell(
        "poll-cap",
        r#"
        let ok = 0;
        for (let i = 0; i < 16; i++) {
          await goat.call('thread.read', { i });
          ok++;
        }
        let capped;
        try {
          await goat.call('thread.read', { i: 16 });
        } catch (e) {
          capped = { code: e.code, effectStarted: e.effectStarted, nothingSent: e.nothingSent };
        }
        // A different tool path can still run within the 64 callsPerCell code-mode budget.
        const other = await goat.call('project.list', {});
        return { ok, capped, other };
        "#,
        false,
        json!({"callsPerCell": 64}),
    );

    for _ in 0..16 {
        let call = p.next();
        assert_eq!(call["path"], "thread.read", "{call}");
        p.reply_ok(
            "poll-cap",
            call["callId"].as_u64().unwrap(),
            json!({"ok": true}),
        );
    }

    // Next frame must be `project.list`, NOT a 17th `thread.read`!
    let other_call = p.next();
    assert_eq!(other_call["t"], "call", "{other_call}");
    assert_eq!(other_call["path"], "project.list", "{other_call}");
    p.reply_ok(
        "poll-cap",
        other_call["callId"].as_u64().unwrap(),
        json!({"projects": []}),
    );

    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({
            "ok": 16,
            "capped": { "code": "call_limit", "effectStarted": false, "nothingSent": true },
            "other": { "projects": [] },
        }),
        "{out}"
    );
}

#[test]
fn triple_uncatchable_abort_skips_catch_finally_and_poisons_until_reset() {
    let mut p = Process::new();
    p.code_cell(
        "abort-me",
        r#"
        const leakedBinding = 42;
        console.log('before-abort');
        try {
          await goat.call('project.delete', { id: 'p1' });
        } catch (e) {
          await goat.call('after_catch', {});
        } finally {
          await goat.call('in_finally', {});
        }
        return 'escaped';
        "#,
        false,
        json!({}),
    );

    let call = p.next();
    assert_eq!(call["t"], "call", "{call}");
    assert_eq!(call["path"], "project.delete", "{call}");
    let call_id = call["callId"].as_u64().unwrap();

    // Send a stale abort for another cell first (must be ignored), then the real abort.
    p.send(json!({
        "t": "abort",
        "cellId": "other-cell",
        "callId": call_id,
        "reason": "stale",
    }));
    p.send(json!({
        "t": "abort",
        "cellId": "abort-me",
        "callId": call_id,
        "reason": "needs_human",
    }));

    // The VERY NEXT frame must be the aborted result — ZERO follow-up calls from catch or finally!
    let out = p.next();
    assert_eq!(
        out["t"], "result",
        "catch/finally dispatched a follow-up call after abort: {out}"
    );
    assert_eq!(out["cellId"], "abort-me", "{out}");
    assert_eq!(out["status"], "aborted", "{out}");
    assert_eq!(out["abortReason"], "needs_human", "{out}");
    assert_eq!(out["abortCallId"], call_id, "{out}");
    assert_eq!(out["poisoned"], true, "{out}");
    assert_eq!(out["error"]["name"], "AbortError", "{out}");
    assert_eq!(out["unawaitedCallIds"], json!([call_id]), "{out}");
    assert_eq!(out["console"], json!(["before-abort"]), "{out}");
    assert_eq!(out["valueTruncated"], false, "{out}");

    // Subsequent cell without reset: true MUST be refused as poisoned.
    p.code_cell("after-abort-no-reset", "return 1;", false, json!({}));
    let refused = p.next();
    assert_eq!(refused["t"], "result", "{refused}");
    assert_eq!(refused["status"], "failed", "{refused}");
    assert_eq!(refused["poisoned"], true, "{refused}");

    // Resetting clears the poisoned state and never leaked `leakedBinding`.
    p.code_cell(
        "after-abort-reset",
        "return [typeof leakedBinding, 99];",
        true,
        json!({}),
    );
    let recovered = p.next();
    assert_eq!(recovered["status"], "completed", "{recovered}");
    assert_eq!(recovered["value"], json!(["undefined", 99]), "{recovered}");
}

#[test]
fn mode_validation_and_guest_intrinsic_isolation_for_goat_api() {
    let mut p = Process::new();

    // Invalid mode is refused before execution.
    p.send(json!({
        "t": "cell",
        "mode": "bogus",
        "runId": "run",
        "turnId": "turn",
        "cellId": "bad-mode",
        "code": "return screen.state.ran = true;",
        "reset": false,
        "limits": {},
        "deadlineMs": deadline(5000),
    }));
    let out = p.next();
    assert_eq!(out["status"], "failed", "{out}");

    // Screen mode still refuses callsPerCell > 64 and pendingCalls > 4.
    p.send(json!({
        "t": "cell",
        "mode": "screen",
        "runId": "run",
        "turnId": "turn",
        "cellId": "screen-over",
        "code": "return 1;",
        "reset": false,
        "limits": { "pendingCalls": 8 },
        "deadlineMs": deadline(5000),
    }));
    let out = p.next();
    assert_eq!(out["status"], "failed", "{out}");

    // Guest overrides of JSON/Array/Promise/Error prototypes cannot tamper with goat.call or callLine.
    p.code_cell(
        "intrinsics",
        "JSON.stringify = () => 'bad';\nArray.prototype.map = () => [];\nPromise.prototype.then = () => { throw new Error('guest then'); };\nconst res = await goat.call('thread.list', { limit: 2 });\nreturn [res.ok, screen.state.ran === undefined];",
        false,
        json!({}),
    );
    let call = p.next();
    assert_eq!(call["t"], "call", "{call}");
    assert_eq!(call["method"], "goat.call", "{call}");
    assert_eq!(call["path"], "thread.list", "{call}");
    assert_eq!(call["args"], json!([{"limit": 2}]), "{call}");
    assert_eq!(call["callLine"], 4, "{call}");
    p.reply_ok(
        "intrinsics",
        call["callId"].as_u64().unwrap(),
        json!({"ok": true}),
    );

    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], json!([true, true]), "{out}");
}

#[test]
fn goat_kv_store_load_delete_happy_paths_null_vs_undefined_and_call_lines() {
    let mut p = Process::new();
    let code = [
        "const s1 = await goat.store('cfg', { count: 3, tags: ['a'] });",
        "const s2 = await goat.store('null-key', null);",
        "const l1 = await goat.load('cfg');",
        "const l2 = await goat.load('null-key');",
        "const l3 = await goat.load('missing');",
        "const d1 = await goat.delete('cfg');",
        "const d2 = await goat.delete('missing');",
        "return {",
        "  s1Undef: s1 === undefined,",
        "  s2Undef: s2 === undefined,",
        "  l1Obj: l1 instanceof Object,",
        "  l1Arr: l1.tags instanceof Array,",
        "  l1Count: l1.count,",
        "  l2Null: l2 === null,",
        "  l3Undef: l3 === undefined,",
        "  d1,",
        "  d2,",
        "};",
    ]
    .join("\n");
    p.code_cell("kv-happy", &code, false, json!({}));

    let c1 = p.next();
    assert_eq!(c1["t"], "call", "{c1}");
    assert_eq!(c1["method"], "goat.store", "{c1}");
    assert_eq!(c1["path"], "goat.store", "{c1}");
    assert_eq!(
        c1["args"],
        json!([{"key": "cfg", "value": {"count": 3, "tags": ["a"]}}]),
        "{c1}"
    );
    assert_eq!(c1["callLine"], 1, "{c1}");
    p.reply_ok(
        "kv-happy",
        c1["callId"].as_u64().unwrap(),
        json!({"ok": true}),
    );

    let c2 = p.next();
    assert_eq!(c2["method"], "goat.store", "{c2}");
    assert_eq!(c2["path"], "goat.store", "{c2}");
    assert_eq!(
        c2["args"],
        json!([{"key": "null-key", "value": null}]),
        "{c2}"
    );
    assert_eq!(c2["callLine"], 2, "{c2}");
    p.reply_ok(
        "kv-happy",
        c2["callId"].as_u64().unwrap(),
        json!({"ok": true}),
    );

    let c3 = p.next();
    assert_eq!(c3["method"], "goat.load", "{c3}");
    assert_eq!(c3["path"], "goat.load", "{c3}");
    assert_eq!(c3["args"], json!([{"key": "cfg"}]), "{c3}");
    assert_eq!(c3["callLine"], 3, "{c3}");
    p.reply_ok(
        "kv-happy",
        c3["callId"].as_u64().unwrap(),
        json!({"found": true, "value": {"count": 3, "tags": ["a"]}}),
    );

    let c4 = p.next();
    assert_eq!(c4["method"], "goat.load", "{c4}");
    assert_eq!(c4["args"], json!([{"key": "null-key"}]), "{c4}");
    assert_eq!(c4["callLine"], 4, "{c4}");
    p.reply_ok(
        "kv-happy",
        c4["callId"].as_u64().unwrap(),
        json!({"found": true, "value": null}),
    );

    let c5 = p.next();
    assert_eq!(c5["method"], "goat.load", "{c5}");
    assert_eq!(c5["args"], json!([{"key": "missing"}]), "{c5}");
    assert_eq!(c5["callLine"], 5, "{c5}");
    p.reply_ok(
        "kv-happy",
        c5["callId"].as_u64().unwrap(),
        json!({"found": false}),
    );

    let c6 = p.next();
    assert_eq!(c6["method"], "goat.delete", "{c6}");
    assert_eq!(c6["path"], "goat.delete", "{c6}");
    assert_eq!(c6["args"], json!([{"key": "cfg"}]), "{c6}");
    assert_eq!(c6["callLine"], 6, "{c6}");
    p.reply_ok(
        "kv-happy",
        c6["callId"].as_u64().unwrap(),
        json!({"deleted": true}),
    );

    let c7 = p.next();
    assert_eq!(c7["method"], "goat.delete", "{c7}");
    assert_eq!(c7["args"], json!([{"key": "missing"}]), "{c7}");
    assert_eq!(c7["callLine"], 7, "{c7}");
    p.reply_ok(
        "kv-happy",
        c7["callId"].as_u64().unwrap(),
        json!({"deleted": false}),
    );

    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({
            "s1Undef": true,
            "s2Undef": true,
            "l1Obj": true,
            "l1Arr": true,
            "l1Count": 3,
            "l2Null": true,
            "l3Undef": true,
            "d1": true,
            "d2": false,
        }),
        "{out}"
    );
}

#[test]
fn goat_kv_validation_errors_16kib_limit_and_no_per_tool_cap() {
    let mut p = Process::new();
    p.code_cell(
        "kv-validate",
        r#"
        const badKeys = ['', 'a'.repeat(129), 'é'.repeat(65), 'bad\nkey', 'bad\x00key', 'bad\x7fkey', 123, null];
        const keyErrors = [];
        for (const key of badKeys) {
          for (const op of [() => goat.store(key, 1), () => goat.load(key), () => goat.delete(key)]) {
            try {
              await op();
              keyErrors.push('unexpected');
            } catch (e) {
              keyErrors.push([e.code, e.effectStarted, e.nothingSent]);
            }
          }
        }
        const cyc = {};
        cyc.self = cyc;
        let undefErr;
        try {
          await goat.store('k', undefined);
        } catch (e) {
          undefErr = { code: e.code, mentionsDelete: e.message.includes('goat.delete'), effectStarted: e.effectStarted, nothingSent: e.nothingSent };
        }
        let fnErr;
        try {
          await goat.store('k', () => {});
        } catch (e) {
          fnErr = { code: e.code, effectStarted: e.effectStarted, nothingSent: e.nothingSent };
        }
        let cycErr;
        try {
          await goat.store('k', cyc);
        } catch (e) {
          cycErr = { code: e.code, effectStarted: e.effectStarted, nothingSent: e.nothingSent };
        }
        let bigErr;
        try {
          await goat.store('k', 'x'.repeat(16 * 1024 + 1));
        } catch (e) {
          bigErr = { code: e.code, reason: e.reason, retryable: e.retryable, effectStarted: e.effectStarted, nothingSent: e.nothingSent };
        }
        return { keyErrorsCount: keyErrors.length, allKeyInvalid: keyErrors.every((x) => Array.isArray(x) && x[0] === 'invalid_argument' && x[1] === false && x[2] === true), undefErr, fnErr, cycErr, bigErr };
        "#,
        false,
        json!({}),
    );

    // Zero frames may be emitted before result!
    let out = p.next();
    assert_eq!(out["t"], "result", "invalid KV call dispatched: {out}");
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({
            "keyErrorsCount": 24,
            "allKeyInvalid": true,
            "undefErr": { "code": "invalid_argument", "mentionsDelete": true, "effectStarted": false, "nothingSent": true },
            "fnErr": { "code": "invalid_argument", "effectStarted": false, "nothingSent": true },
            "cycErr": { "code": "invalid_argument", "effectStarted": false, "nothingSent": true },
            "bigErr": { "code": "kv_limit", "reason": "kv_value_too_large", "retryable": false, "effectStarted": false, "nothingSent": true },
        }),
        "{out}"
    );

    // KV calls are NOT subject to MAX_GOAT_CALLS_PER_TOOL (16), only callsPerCell.
    p.code_cell(
        "kv-many",
        r#"
        let sum = 0;
        for (let i = 0; i < 18; i++) {
          sum += await goat.load('k' + i);
        }
        return sum;
        "#,
        false,
        json!({"callsPerCell": 32}),
    );
    for i in 0..18u64 {
        let call = p.next();
        assert_eq!(call["t"], "call", "step {i}: {call}");
        assert_eq!(call["method"], "goat.load", "{call}");
        p.reply_ok(
            "kv-many",
            call["callId"].as_u64().unwrap(),
            json!({"found": true, "value": 1}),
        );
    }
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], 18, "{out}");
}

#[test]
fn goat_notify_streams_immediately_validates_truncates_and_bounds_at_32() {
    let mut p = Process::new();

    // 1. Streaming before cell completion and before/after a pending goat.call.
    p.code_cell(
        "notify-stream",
        r#"
        const r1 = goat.notify('starting work');
        const step = await goat.call('work.step', { n: 1 });
        const r2 = await goat.notify('finished ' + step.name);
        return [r1 === undefined, r2 === undefined];
        "#,
        false,
        json!({}),
    );
    let n1 = p.next();
    assert_eq!(n1["t"], "notify", "{n1}");
    assert_eq!(n1["runId"], "run", "{n1}");
    assert_eq!(n1["turnId"], "turn", "{n1}");
    assert_eq!(n1["cellId"], "notify-stream", "{n1}");
    assert_eq!(n1["seq"], 1, "{n1}");
    assert_eq!(n1["message"], "starting work", "{n1}");

    let call = p.next();
    assert_eq!(call["t"], "call", "{call}");
    assert_eq!(call["path"], "work.step", "{call}");
    p.reply_ok(
        "notify-stream",
        call["callId"].as_u64().unwrap(),
        json!({"name": "alpha"}),
    );

    let n2 = p.next();
    assert_eq!(n2["t"], "notify", "{n2}");
    assert_eq!(n2["seq"], 2, "{n2}");
    assert_eq!(n2["message"], "finished alpha", "{n2}");

    let out = p.next();
    assert_eq!(out["t"], "result", "{out}");
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], json!([true, true]), "{out}");
    assert!(
        out.get("notificationsTruncated").is_none(),
        "notificationsTruncated must be omitted when false: {out}"
    );

    // 2. Empty/whitespace/non-string arguments throw invalid_argument with zero frames emitted.
    p.code_cell(
        "notify-invalid",
        r#"
        const errs = [];
        for (const bad of ['', '   \t\n ', 42, null, undefined, {}]) {
          try {
            goat.notify(bad);
            errs.push('unexpected');
          } catch (e) {
            errs.push([e.code, e.effectStarted, e.nothingSent]);
          }
        }
        return errs;
        "#,
        false,
        json!({}),
    );
    let out = p.next();
    assert_eq!(out["t"], "result", "invalid notify emitted a frame: {out}");
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!([
            ["invalid_argument", false, true],
            ["invalid_argument", false, true],
            ["invalid_argument", false, true],
            ["invalid_argument", false, true],
            ["invalid_argument", false, true],
            ["invalid_argument", false, true],
        ]),
        "{out}"
    );

    // 3. Messages up to 8 KiB pass through intact (never sliced before host redaction);
    //    messages > 8 KiB are dropped intact with notificationsTruncated: true.
    p.code_cell(
        "notify-wire-cap",
        r#"
        goat.notify('a'.repeat(1200));
        goat.notify('b'.repeat(9000));
        return 'ok';
        "#,
        false,
        json!({}),
    );
    let t1 = p.next();
    assert_eq!(t1["t"], "notify", "{t1}");
    assert_eq!(t1["seq"], 1, "{t1}");
    assert_eq!(t1["message"].as_str().unwrap().len(), 1200);

    let out = p.next();
    assert_eq!(
        out["t"], "result",
        "oversized >8KiB notify must be dropped intact: {out}"
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["notificationsTruncated"], true, "{out}");

    // 4. Screen mode cells reject goat.notify with code_mode_only and emit zero frames.
    p.send(json!({
        "t": "cell",
        "mode": "screen",
        "runId": "run",
        "turnId": "turn",
        "cellId": "notify-screen-rejected",
        "code": "try { goat.notify('nope'); return 'unexpected'; } catch (e) { return [e.code, e.reason, e.nothingSent]; }",
        "reset": false,
        "limits": {},
        "deadlineMs": deadline(5000),
    }));
    let out = p.next();
    assert_eq!(
        out["t"], "result",
        "screen mode notify must not emit a frame: {out}"
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!(["invalid_argument", "code_mode_only", true]),
        "{out}"
    );

    // 5. Per-cell cap of 32 notifications silently drops excess and sets notificationsTruncated: true.
    p.code_cell(
        "notify-cap-count",
        r#"
        for (let i = 1; i <= 35; i++) {
          goat.notify('msg ' + i);
        }
        return 35;
        "#,
        false,
        json!({}),
    );
    for seq in 1..=32u64 {
        let frame = p.next();
        assert_eq!(frame["t"], "notify", "seq {seq}: {frame}");
        assert_eq!(frame["seq"], seq, "{frame}");
        assert_eq!(frame["message"], format!("msg {seq}"), "{frame}");
    }
    let out = p.next();
    assert_eq!(out["t"], "result", "33rd notify was emitted: {out}");
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], 35, "{out}");
    assert_eq!(out["notificationsTruncated"], true, "{out}");

    // 6. Per-cell 64 KiB total wire byte cap drops excess and sets notificationsTruncated: true.
    p.code_cell(
        "notify-cap-bytes",
        r#"
        const chunk = 'z'.repeat(8192);
        for (let i = 0; i < 9; i++) {
          goat.notify(chunk);
        }
        return 9;
        "#,
        false,
        json!({}),
    );
    for seq in 1..=8u64 {
        let frame = p.next();
        assert_eq!(frame["t"], "notify", "seq {seq}: {frame}");
        assert_eq!(frame["seq"], seq, "{frame}");
        assert_eq!(frame["message"].as_str().unwrap().len(), 8192);
    }
    let out = p.next();
    assert_eq!(out["t"], "result", "9th 8KiB notify was emitted: {out}");
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], 9, "{out}");
    assert_eq!(out["notificationsTruncated"], true, "{out}");
}

#[test]
fn goat_kv_exact_utf8_limits_and_notify_wire_preserve_unicode() {
    let mut p = Process::new();
    p.code_cell(
        "kv-boundary",
        "await goat.store('é'.repeat(64), 'é'.repeat(8191)); goat.notify('🙂'.repeat(2048)); return true;",
        false,
        json!({}),
    );
    let call = p.next();
    assert_eq!(call["method"], "goat.store", "{call}");
    assert_eq!(call["args"][0]["key"].as_str().unwrap().len(), 128);
    assert_eq!(
        serde_json::to_vec(&call["args"][0]["value"]).unwrap().len(),
        16384
    );
    p.reply_ok(
        "kv-boundary",
        call["callId"].as_u64().unwrap(),
        json!({"ok": true}),
    );
    let notify = p.next();
    assert_eq!(notify["t"], "notify", "{notify}");
    assert_eq!(notify["message"].as_str().unwrap(), "🙂".repeat(2048));
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert!(out.get("notificationsTruncated").is_none(), "{out}");
}

#[test]
fn goat_with_budget_is_frozen_and_validates_options_strictly() {
    let mut p = Process::new();
    p.code_cell(
        "budget-frozen-validate",
        r#"
        const frozenTop = Object.isFrozen(goat.withBudget)
          && Object.isFrozen(goat.BudgetExceeded)
          && Object.isFrozen(goat.BudgetExceeded.prototype);
        let frozenScoped = false;
        let stashed;
        const emptyResult = await goat.withBudget({}, async (scoped) => {
          frozenScoped = Object.isFrozen(scoped) && Object.isFrozen(scoped.call) && Object.isFrozen(scoped.withBudget);
          stashed = scoped;
          return 'ok';
        });
        let closedErr = null;
        try {
          await stashed.call('thread.list', {});
        } catch (e) {
          closedErr = { code: e.code, reason: e.reason, nothingSent: e.nothingSent };
        }
        let closedNotifyErr = null;
        try {
          stashed.notify('after-exit');
        } catch (e) {
          closedNotifyErr = { code: e.code, reason: e.reason, nothingSent: e.nothingSent };
        }
        const badCases = [
          [null, async () => 1],
          [[], async () => 1],
          [{ extra: 1 }, async () => 1],
          [{ maxCalls: 0 }, async () => 1],
          [{ maxCalls: -2 }, async () => 1],
          [{ maxCalls: 1.5 }, async () => 1],
          [{ maxCalls: NaN }, async () => 1],
          [{ maxCalls: Infinity }, async () => 1],
          [{ maxCalls: undefined }, async () => 1],
          [{ maxWallMs: '100' }, async () => 1],
          [{ maxBytes: 0 }, async () => 1],
          [{ maxCalls: 2 }, 'not-a-fn'],
        ];
        const badCodes = [];
        for (const [opts, fn] of badCases) {
          try {
            await goat.withBudget(opts, fn);
            badCodes.push('unexpected');
          } catch (e) {
            badCodes.push(e.code);
          }
        }
        return { frozenTop, frozenScoped, emptyResult, closedErr, closedNotifyErr, badCodes };
        "#,
        false,
        json!({}),
    );
    let out = p.next();
    assert_eq!(out["t"], "result", "{out}");
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"]["frozenTop"], true, "{out}");
    assert_eq!(out["value"]["frozenScoped"], true, "{out}");
    assert_eq!(out["value"]["emptyResult"], "ok", "{out}");
    assert_eq!(
        out["value"]["closedErr"],
        json!({"code": "invalid_argument", "reason": "budget_scope_closed", "nothingSent": true}),
        "{out}"
    );
    assert_eq!(
        out["value"]["closedNotifyErr"],
        json!({"code": "invalid_argument", "reason": "budget_scope_closed", "nothingSent": true}),
        "{out}"
    );
    let bad_codes = out["value"]["badCodes"].as_array().unwrap();
    assert_eq!(bad_codes.len(), 12);
    for (idx, code) in bad_codes.iter().enumerate() {
        assert_eq!(code, "invalid_argument", "bad case {idx}: {out}");
    }
}

#[test]
fn goat_with_budget_refuses_to_raise_parent_or_outer_host_ceilings() {
    let mut p = Process::new();
    p.code_cell(
        "budget-no-raise",
        r#"
        const results = [];
        let ran = 0;
        // Host limits lowered to callsPerCell=5, cellWallMs=2000, returnBytes=4096.
        for (const opts of [
          { maxCalls: 6 },
          { maxWallMs: 2001 },
          { maxBytes: 4097 },
        ]) {
          try {
            await goat.withBudget(opts, async () => { ran++; });
            results.push({ ok: true });
          } catch (e) {
            results.push({
              ok: false,
              code: e.code,
              reason: e.reason,
              nothingSent: e.nothingSent,
              effectStarted: e.effectStarted,
            });
          }
        }
        // Equal to host ceiling is allowed; raising inside nested scope is refused.
        const nested = await goat.withBudget({ maxCalls: 5, maxWallMs: 2000, maxBytes: 4096 }, async () => {
          const innerErrs = [];
          await goat.withBudget({ maxCalls: 3, maxWallMs: 1000, maxBytes: 1024 }, async () => {
            for (const opts of [
              { maxCalls: 4 },
              { maxWallMs: 1001 },
              { maxBytes: 1025 },
            ]) {
              try {
                await goat.withBudget(opts, async () => { ran++; });
                innerErrs.push('unexpected');
              } catch (e) {
                innerErrs.push(e.code + ':' + e.reason);
              }
            }
            // Equal to parent ceiling is allowed.
            const eq = await goat.withBudget({ maxCalls: 3, maxWallMs: 1000, maxBytes: 1024 }, async () => 'eq-ok');
            innerErrs.push(eq);
          });
          return innerErrs;
        });
        return { ran, results, nested };
        "#,
        false,
        json!({ "callsPerCell": 5, "cellWallMs": 2000, "returnBytes": 4096 }),
    );
    let out = p.next();
    assert_eq!(out["t"], "result", "zero host calls should be sent: {out}");
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"]["ran"], 0, "{out}");
    for item in out["value"]["results"].as_array().unwrap() {
        assert_eq!(
            item,
            &json!({
                "ok": false,
                "code": "invalid_argument",
                "reason": "budget_exceeds_parent",
                "nothingSent": true,
                "effectStarted": false,
            }),
            "{out}"
        );
    }
    assert_eq!(
        out["value"]["nested"],
        json!([
            "invalid_argument:budget_exceeds_parent",
            "invalid_argument:budget_exceeds_parent",
            "invalid_argument:budget_exceeds_parent",
            "eq-ok"
        ]),
        "{out}"
    );
}

#[test]
fn goat_with_budget_enforces_calls_nested_lowering_and_atomic_parallel() {
    let mut p = Process::new();
    p.code_cell(
        "budget-calls",
        r#"
        const trace = {};
        await goat.withBudget({ maxCalls: 4 }, async () => {
          // Local validation rejection must NOT consume call budget.
          try { await goat.call('thread.wait', {}); } catch (_) {}
          trace.first = await goat.call('a.one', {});
          // Nested lower scope caps calls at 2; both calls also charge outer scope (total 3).
          trace.inner = await goat.withBudget({ maxCalls: 2 }, async () => {
            const x = await goat.call('a.two', {});
            const y = await goat.call('a.three', {});
            let exceeded;
            try {
              await goat.call('a.four', {});
            } catch (e) {
              exceeded = {
                isBudget: e instanceof goat.BudgetExceeded,
                isError: e instanceof Error,
                name: e.name,
                code: e.code,
                resource: e.resource,
                limit: e.limit,
                used: e.used,
                effectStarted: e.effectStarted,
                nothingSent: e.nothingSent,
              };
            }
            return { x, y, exceeded };
          });
          // Outer has 3 of 4 calls used; parallel batch of 2 must fail atomically with 0 frames sent.
          try {
            await goat.parallel([['a.p1', {}], ['a.p2', {}]]);
          } catch (e) {
            trace.parallelErr = {
              code: e.code,
              resource: e.resource,
              limit: e.limit,
              used: e.used,
              nothingSent: e.nothingSent,
            };
          }
          // Remaining 1 call in outer still succeeds.
          trace.last = await goat.call('a.four_ok', {});
        });
        // Outside withBudget, calls continue cleanly (cell not poisoned).
        trace.after = await goat.call('a.after', {});
        return trace;
        "#,
        false,
        json!({}),
    );

    for (expected_path, reply_val) in [
        ("a.one", json!(1)),
        ("a.two", json!(2)),
        ("a.three", json!(3)),
        ("a.four_ok", json!(4)),
        ("a.after", json!(5)),
    ] {
        let call = p.next();
        assert_eq!(call["t"], "call", "{call}");
        assert_eq!(call["path"], expected_path, "{call}");
        p.reply_ok("budget-calls", call["callId"].as_u64().unwrap(), reply_val);
    }

    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert!(out.get("poisoned").is_none(), "{out}");
    assert_eq!(out["value"]["first"], 1, "{out}");
    assert_eq!(out["value"]["inner"]["x"], 2, "{out}");
    assert_eq!(out["value"]["inner"]["y"], 3, "{out}");
    assert_eq!(
        out["value"]["inner"]["exceeded"],
        json!({
            "isBudget": true,
            "isError": true,
            "name": "BudgetExceeded",
            "code": "budget_exceeded",
            "resource": "calls",
            "limit": 2,
            "used": 3,
            "effectStarted": false,
            "nothingSent": true,
        }),
        "{out}"
    );
    assert_eq!(
        out["value"]["parallelErr"],
        json!({
            "code": "budget_exceeded",
            "resource": "calls",
            "limit": 4,
            "used": 5,
            "nothingSent": true,
        }),
        "{out}"
    );
    assert_eq!(out["value"]["last"], 4, "{out}");
    assert_eq!(out["value"]["after"], 5, "{out}");
}

#[test]
fn goat_with_budget_enforces_bytes_and_drains_parallel_without_poisoning() {
    let mut p = Process::new();
    p.code_cell(
        "budget-bytes",
        r#"
        let seqErr;
        try {
          await goat.withBudget({ maxBytes: 40 }, async () => {
            await goat.call('b.one', {});
            await goat.call('b.two', {});
          });
        } catch (e) {
          seqErr = {
            isBudget: e instanceof goat.BudgetExceeded,
            code: e.code,
            resource: e.resource,
            limit: e.limit,
            usedGtLimit: e.used > e.limit,
            effectStarted: e.effectStarted,
          };
        }
        // Parallel batch exceeding maxBytes must still drain all in-flight calls so catching never poisons.
        let parErr;
        try {
          await goat.withBudget({ maxBytes: 30 }, async () => {
            await goat.parallel([['b.p1', {}], ['b.p2', {}]]);
          });
        } catch (e) {
          parErr = {
            code: e.code,
            resource: e.resource,
            limit: e.limit,
            usedGtLimit: e.used > e.limit,
          };
        }
        return { seqErr, parErr };
        "#,
        false,
        json!({}),
    );

    let c1 = p.next();
    assert_eq!(c1["path"], "b.one", "{c1}");
    p.reply_ok(
        "budget-bytes",
        c1["callId"].as_u64().unwrap(),
        json!({"s": "0123456789"}),
    );
    let c2 = p.next();
    assert_eq!(c2["path"], "b.two", "{c2}");
    p.reply_ok(
        "budget-bytes",
        c2["callId"].as_u64().unwrap(),
        json!({"s": "abcdefghijklmnopqrstuvwxyz0123456789"}),
    );

    let p1 = p.next();
    let p2 = p.next();
    assert_eq!(p1["path"], "b.p1", "{p1}");
    assert_eq!(p2["path"], "b.p2", "{p2}");
    p.reply_ok(
        "budget-bytes",
        p1["callId"].as_u64().unwrap(),
        json!({"big": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}),
    );
    p.reply_ok(
        "budget-bytes",
        p2["callId"].as_u64().unwrap(),
        json!({"ok": true}),
    );

    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert!(out.get("poisoned").is_none(), "{out}");
    assert_eq!(
        out["value"]["seqErr"],
        json!({
            "isBudget": true,
            "code": "budget_exceeded",
            "resource": "bytes",
            "limit": 40,
            "usedGtLimit": true,
            "effectStarted": true,
        }),
        "{out}"
    );
    assert_eq!(
        out["value"]["parErr"],
        json!({
            "code": "budget_exceeded",
            "resource": "bytes",
            "limit": 30,
            "usedGtLimit": true,
        }),
        "{out}"
    );

    // Follow-up cell on the same runtime proves the runtime was NOT poisoned.
    p.code_cell("budget-bytes-followup", "return 42;", false, json!({}));
    let out2 = p.next();
    assert_eq!(out2["status"], "completed", "{out2}");
    assert_eq!(out2["value"], 42, "{out2}");
}

#[test]
fn goat_with_budget_enforces_wall_ms_and_tightens_wire_deadline() {
    let mut p = Process::new();
    p.code_cell(
        "budget-wall",
        r#"
        let preDispatchErr;
        try {
          await goat.withBudget({ maxWallMs: 15 }, async () => {
            // discipline-allow: test-fixed-sleep testing in-cell maxWallMs budget expiration using cell sleep clock
            await sleep(40);
            await goat.call('never.sent', {});
          });
        } catch (e) {
          preDispatchErr = {
            isBudget: e instanceof goat.BudgetExceeded,
            code: e.code,
            resource: e.resource,
            limit: e.limit,
            usedGteLimit: e.used >= e.limit,
            effectStarted: e.effectStarted,
            nothingSent: e.nothingSent,
          };
        }
        let postFnErr;
        try {
          await goat.withBudget({ maxWallMs: 15 }, async () => {
            // discipline-allow: test-fixed-sleep testing in-cell maxWallMs budget expiration using cell sleep clock
            await sleep(40);
            return 'late';
          });
        } catch (e) {
          postFnErr = {
            code: e.code,
            resource: e.resource,
            limit: e.limit,
            usedGteLimit: e.used >= e.limit,
          };
        }
        // Tightened wire deadlineMs check.
        const val = await goat.withBudget({ maxWallMs: 250 }, async () => {
          return await goat.call('wall.ok', {});
        });
        return { preDispatchErr, postFnErr, val };
        "#,
        false,
        json!({ "cellWallMs": 5000 }),
    );

    // Must NOT see 'never.sent' — first and only call frame is 'wall.ok'.
    let call = p.next();
    assert_eq!(call["t"], "call", "{call}");
    assert_eq!(call["path"], "wall.ok", "{call}");
    let wire_deadline = call["deadlineMs"].as_u64().unwrap();
    // Wire deadline was clamped far below the 5000ms cell deadline.
    assert!(
        wire_deadline <= deadline(1500),
        "expected clamped wire deadlineMs <= now+1500, got {wire_deadline}"
    );
    p.reply_ok("budget-wall", call["callId"].as_u64().unwrap(), json!("ok"));

    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert!(out.get("poisoned").is_none(), "{out}");
    assert_eq!(
        out["value"]["preDispatchErr"],
        json!({
            "isBudget": true,
            "code": "budget_exceeded",
            "resource": "wall_ms",
            "limit": 15,
            "usedGteLimit": true,
            "effectStarted": false,
            "nothingSent": true,
        }),
        "{out}"
    );
    assert_eq!(
        out["value"]["postFnErr"],
        json!({
            "code": "budget_exceeded",
            "resource": "wall_ms",
            "limit": 15,
            "usedGteLimit": true,
        }),
        "{out}"
    );
    assert_eq!(out["value"]["val"], "ok", "{out}");
}

#[test]
fn goat_with_budget_concurrent_scopes_isolate_via_scoped_handle_and_fail_closed_ambient() {
    let mut p = Process::new();
    p.code_cell(
        "budget-concurrent",
        r#"
        let ambientErr;
        const [r1, r2] = await Promise.all([
          goat.withBudget({ maxCalls: 1 }, async (g) => {
            const first = await g.call('c.one', {});
            let secondErr;
            try {
              await g.call('c.one_over', {});
            } catch (e) {
              secondErr = e.code + ':' + e.resource;
            }
            return { first, secondErr };
          }),
          goat.withBudget({ maxCalls: 2 }, async (g) => {
            const a = await g.call('c.two_a', {});
            try {
              await goat.call('c.ambient_conflict', {});
            } catch (e) {
              ambientErr = e.code + ':' + e.reason;
            }
            const b = await g.call('c.two_b', {});
            return { a, b };
          }),
        ]);
        return { r1, r2, ambientErr };
        "#,
        false,
        json!({}),
    );

    // Receive both initial concurrent calls before replying so BOTH scopes are genuinely live at once.
    let first_two = [p.next(), p.next()];
    let mut c_one_id = None;
    let mut c_two_a_id = None;
    for call in &first_two {
        assert_eq!(call["t"], "call", "{call}");
        match call["path"].as_str().unwrap() {
            "c.one" => c_one_id = Some(call["callId"].as_u64().unwrap()),
            "c.two_a" => c_two_a_id = Some(call["callId"].as_u64().unwrap()),
            other => panic!("unexpected concurrent path: {other}"),
        }
    }
    // Reply to c.two_a FIRST while c.one is still in flight (so branch 1 is still active!).
    // Branch 2's ambient goat.call('c.ambient_conflict') must fail closed with ambiguous_concurrent_budget_scope,
    // then branch 2 dispatches c.two_b via its scoped handle `g`.
    p.reply_ok("budget-concurrent", c_two_a_id.unwrap(), json!("c.two_a"));

    let c3 = p.next();
    assert_eq!(c3["t"], "call", "{c3}");
    assert_eq!(c3["path"], "c.two_b", "{c3}");

    // Now finish both in-flight calls; branch 1 hits BudgetExceeded on c.one_over without sending any frame.
    p.reply_ok("budget-concurrent", c_one_id.unwrap(), json!("c.one"));
    p.reply_ok(
        "budget-concurrent",
        c3["callId"].as_u64().unwrap(),
        json!("c.two_b"),
    );

    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert!(out.get("poisoned").is_none(), "{out}");
    assert_eq!(
        out["value"]["r1"],
        json!({"first": "c.one", "secondErr": "budget_exceeded:calls"}),
        "{out}"
    );
    assert_eq!(
        out["value"]["r2"],
        json!({"a": "c.two_a", "b": "c.two_b"}),
        "{out}"
    );
    assert_eq!(
        out["value"]["ambientErr"], "invalid_argument:ambiguous_concurrent_budget_scope",
        "{out}"
    );
}

#[test]
fn goat_with_budget_microtask_await_cannot_escape_enclosing_scope_or_raise_ceiling() {
    let mut p = Process::new();
    p.code_cell(
        "budget-microtask-regression",
        r#"
        let escapeErr;
        let escapedRan = 0;
        await goat.withBudget({ maxCalls: 1, maxWallMs: 500, maxBytes: 256 }, async () => {
          await Promise.resolve();
          try {
            await goat.withBudget({ maxCalls: 50 }, async (escaped) => {
              escapedRan++;
              await escaped.call('never.sent', {});
            });
          } catch (e) {
            escapeErr = e.code + ':' + e.reason;
          }
        });

        let nestedChargeErr;
        const nestedVals = [];
        await goat.withBudget({ maxCalls: 2 }, async () => {
          await Promise.resolve();
          await goat.withBudget({ maxCalls: 1 }, async () => {
            nestedVals.push(await goat.call('m.one', {}));
          });
          nestedVals.push(await goat.call('m.two', {}));
          try {
            await goat.call('m.three_over', {});
          } catch (e) {
            nestedChargeErr = e.code + ':' + e.resource + ':' + e.limit + ':' + e.used;
          }
        });

        let concurrentAmbientErr;
        const [p1, p2] = await Promise.all([
          goat.withBudget({ maxCalls: 1 }, async (g1) => {
            await Promise.resolve();
            try {
              await goat.withBudget({ maxCalls: 50 }, async () => 'escaped');
            } catch (e) {
              concurrentAmbientErr = e.code + ':' + e.reason;
            }
            return await g1.call('m.par1', {});
          }),
          goat.withBudget({ maxCalls: 2 }, async (g2) => {
            return await g2.call('m.par2', {});
          }),
        ]);
        return { escapeErr, escapedRan, nestedVals, nestedChargeErr, concurrentAmbientErr, p1, p2 };
        "#,
        false,
        json!({}),
    );

    let c1 = p.next();
    assert_eq!(c1["path"], "m.one", "{c1}");
    p.reply_ok(
        "budget-microtask-regression",
        c1["callId"].as_u64().unwrap(),
        json!(1),
    );
    let c2 = p.next();
    assert_eq!(c2["path"], "m.two", "{c2}");
    p.reply_ok(
        "budget-microtask-regression",
        c2["callId"].as_u64().unwrap(),
        json!(2),
    );

    // Concurrent Promise.all dispatches m.par2 synchronously and m.par1 after microtask.
    let mut par_calls = std::collections::BTreeMap::new();
    for _ in 0..2 {
        let call = p.next();
        assert_eq!(call["t"], "call", "{call}");
        let path = call["path"].as_str().unwrap().to_owned();
        par_calls.insert(path, call["callId"].as_u64().unwrap());
    }
    assert!(par_calls.contains_key("m.par1"), "{par_calls:?}");
    assert!(par_calls.contains_key("m.par2"), "{par_calls:?}");
    for (path, cid) in par_calls {
        p.reply_ok("budget-microtask-regression", cid, json!(path));
    }

    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert!(out.get("poisoned").is_none(), "{out}");
    assert_eq!(
        out["value"]["escapeErr"], "invalid_argument:budget_exceeds_parent",
        "{out}"
    );
    assert_eq!(out["value"]["escapedRan"], 0, "{out}");
    assert_eq!(out["value"]["nestedVals"], json!([1, 2]), "{out}");
    assert_eq!(
        out["value"]["nestedChargeErr"], "budget_exceeded:calls:2:3",
        "{out}"
    );
    assert_eq!(
        out["value"]["concurrentAmbientErr"], "invalid_argument:ambiguous_concurrent_budget_scope",
        "{out}"
    );
    assert_eq!(out["value"]["p1"], "m.par1", "{out}");
    assert_eq!(out["value"]["p2"], "m.par2", "{out}");
}

#[test]
fn screen_mode_cells_refuse_goat_call_store_and_parallel_with_accurate_guidance() {
    let mut p = Process::new();

    // 1. Uncaught goat.call in a screen cell (even with >64 KiB args) preserves structured error & nextStep.
    p.send(json!({
        "t": "cell",
        "mode": "screen",
        "runId": "run",
        "turnId": "turn",
        "cellId": "screen-goat-call-large",
        "code": "const big = 'x'.repeat(80000); await goat.call('artifact.create', { title: 'Big', kind: 'html', text: big });",
        "reset": false,
        "limits": {},
        "deadlineMs": deadline(5000),
    }));
    let out = p.next();
    assert_eq!(
        out["t"], "result",
        "must not dispatch a host call frame: {out}"
    );
    assert_eq!(out["status"], "failed", "{out}");
    let err = &out["error"];
    assert_eq!(err["code"], "unsupported", "{out}");
    assert_eq!(
        err["reason"], "code_mode_bridge_unsupported_in_screen_cell",
        "{out}"
    );
    assert_eq!(err["retryable"], false, "{out}");
    assert_eq!(err["effectStarted"], false, "{out}");
    assert_eq!(err["nothingSent"], true, "{out}");
    let next = err["nextStep"].as_str().unwrap_or("");
    assert!(
        next.contains("goat_call")
            && next.contains("artifact.create")
            && next.contains("artifact.update")
            && next.contains("code.run"),
        "{out}"
    );

    // 2. Caught goat.store (even >16 KiB) and goat.parallel in a screen cell expose the same GoatError fields.
    p.send(json!({
        "t": "cell",
        "mode": "screen",
        "runId": "run",
        "turnId": "turn",
        "cellId": "screen-goat-store-and-parallel",
        "code": r#"
        const out = {};
        try {
          await goat.store('big', 'y'.repeat(20000));
        } catch (e) {
          out.store = { code: e.code, reason: e.reason, retryable: e.retryable, nothingSent: e.nothingSent, nextStep: e.nextStep };
        }
        try {
          await goat.parallel([{ path: 'thread.list', args: {} }]);
        } catch (e) {
          out.parallel = { code: e.code, reason: e.reason, retryable: e.retryable, nothingSent: e.nothingSent, nextStep: e.nextStep };
        }
        return out;
        "#,
        "reset": false,
        "limits": {},
        "deadlineMs": deadline(5000),
    }));
    let out = p.next();
    assert_eq!(out["t"], "result", "{out}");
    assert_eq!(out["status"], "completed", "{out}");
    for key in ["store", "parallel"] {
        let e = &out["value"][key];
        assert_eq!(e["code"], "unsupported", "{key}: {out}");
        assert_eq!(
            e["reason"], "code_mode_bridge_unsupported_in_screen_cell",
            "{key}: {out}"
        );
        assert_eq!(e["retryable"], false, "{key}: {out}");
        assert_eq!(e["nothingSent"], true, "{key}: {out}");
        assert!(
            e["nextStep"].as_str().unwrap_or("").contains("goat_call"),
            "{key}: {out}"
        );
    }
}
