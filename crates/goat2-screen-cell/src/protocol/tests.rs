use super::*;
use std::{
    io::Write,
    sync::{Arc, Condvar, Mutex},
};

/// #6352: a screen cell keeps its 30 s default but may ask for up to 120 s; code cells stay at
/// 30 s, and every other limit still only lowers.
#[test]
fn screen_cells_may_raise_cell_wall_to_two_minutes() {
    let wall =
        |mode, ms: u64| Limits::parse(&json!({ "cellWallMs": ms }), mode).map(|limits| limits.wall);
    assert_eq!(
        Limits::parse(&json!({}), CellMode::Screen).unwrap().wall,
        30_000
    );
    assert_eq!(wall(CellMode::Screen, 120_000), Ok(120_000));
    assert_eq!(wall(CellMode::Screen, 45_000), Ok(45_000));
    assert!(wall(CellMode::Screen, 120_001).is_err());
    assert!(wall(CellMode::Code, 30_001).is_err());
    assert!(Limits::parse(&json!({ "callsPerCell": 65 }), CellMode::Screen).is_err());
}

#[test]
fn reset_rebuild_precedes_cell_budget_and_host_expiry() {
    let time = Cell::new(1000);
    let start = Instant::now();
    let end = cell_deadline(
        10_000,
        500,
        || {
            time.set(2000);
            Ok(())
        },
        || (time.get(), start + Duration::from_millis(time.get() - 1000)),
    )
    .unwrap();
    assert_eq!(end, Some(start + Duration::from_millis(1500)));
    time.set(1000);
    let end = cell_deadline(
        1500,
        500,
        || {
            time.set(2000);
            Ok(())
        },
        || (time.get(), start + Duration::from_millis(time.get() - 1000)),
    )
    .unwrap();
    assert!(end.is_none());
}

#[test]
fn app_notes_match_name_and_bundle_on_macos() {
    let rt = Runtime::new().unwrap();
    let ctx = Context::full(&rt).unwrap();
    ctx.with(|ctx| {
        let note: Function = ctx
            .eval(format!(
                "((__platform, name) => {{ {NOTES} return __note('app', name); }})"
            ))
            .unwrap();
        let name: String = note.call(("darwin", "Finder")).unwrap();
        let bundle: String = note.call(("darwin", "com.apple.finder")).unwrap();
        assert_eq!(name, bundle);
        assert!(name.contains("Finder"));
        let linux: Option<String> = note.call(("linux", "Finder")).unwrap();
        assert!(linux.is_none());
    });
}

#[test]
fn evaluation_retains_state_and_distinguishes_null() {
    let mut engine = Engine::new(0).unwrap();
    let mut input = Input::empty();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let frame =
        json!({"cellId":"a", "code":"screen.state.n = 2; return null", "deadlineMs":now_ms()+5000});
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits.clone(),
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], Json::Null);
    let frame = json!({"cellId":"b", "code":"return screen.state.n", "deadlineMs":now_ms()+5000});
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["value"], 2, "{out}");
}
/// G30 (v1 parity): a cell is an async function body (v1 ScreenCellScope.ts plainCell,
/// ScreenRunChild.ts startCell @ 916b5ccc1b2): return gives its value, a cell without return
/// gives none, top-level await works, and top-level declarations reach later cells (keptCell).
#[test]
fn cells_run_as_async_function_bodies_and_keep_their_declarations() {
    let mut engine = Engine::new(0).unwrap();
    let mut input = Input::empty();
    let mut run = |id: &str, code: &str| {
        let frame = json!({"cellId":id, "code":code, "deadlineMs":now_ms()+5000});
        evaluate(
            &mut engine,
            &mut input,
            &frame,
            Limits::parse(&json!({}), CellMode::Screen).unwrap(),
            Instant::now() + Duration::from_secs(5),
        )
    };
    let out = run("a", "return 1");
    assert_eq!(
        (out["status"].clone(), out["value"].clone()),
        (json!("completed"), json!(1)),
        "{out}"
    );
    let out = run("b", "1 + 1");
    assert_eq!(out["status"], "completed", "{out}");
    assert!(out.get("value").is_none(), "no return, no value: {out}");
    let out = run(
        "c",
        "const v = await Promise.resolve(7); let w = 1; function twice(n) { return n * 2 } class K {}; return v",
    );
    assert_eq!(out["value"], 7, "{out}");
    let out = run("d", "w = 20; return twice(v) + w + (typeof K)");
    assert_eq!(
        out["value"], "34function",
        "kept bindings, writable let: {out}"
    );
    let out = run("e", "return w");
    assert_eq!(out["value"], 20, "a later cell sees the write: {out}");
    let out = run("f", "'use strict'; const z = 3; return z + v");
    assert_eq!(out["value"], 10, "a strict body runs and keeps: {out}");
    let out = run("g", "screen.state.n = 5; throw new Error('boom')");
    assert_eq!(out["status"], "failed", "{out}");
    assert!(out.to_string().contains("boom"), "{out}");
    // Review P1 (G30 r1): a declaration still uninitialized when the cell fails must not
    // erase the cell's own error while its bindings are saved.
    let out = run("g2", "throw new Error('early'); const later = 1");
    assert!(out.to_string().contains("early"), "{out}");
    let out = run(
        "g3",
        "const r = await Promise.reject(new Error('rejected')); return r",
    );
    assert!(out.to_string().contains("rejected"), "{out}");
    // Review P2: cells compile sloppy as in v1, so an undeclared assignment works.
    let out = run("g4", "undeclared = 4; return undeclared");
    assert_eq!(out["value"], 4, "{out}");
    let out = run(
        "g5",
        "'use strict'; try { undeclared2 = 1; return 'sloppy' } catch { return 'strict' }",
    );
    assert_eq!(out["value"], "strict", "{out}");
    let out = run("h", "return screen.state.n");
    assert_eq!(
        out["value"], 5,
        "screen.state persists across a failed cell: {out}"
    );
    let out = run("i", "return screen");
    assert_eq!(
        out["status"], "completed",
        "the runtime's own names are never kept over: {out}"
    );
}

#[test]
fn host_promise_ignores_stale_replies_and_resolves() {
    let mut engine = Engine::new(0).unwrap();
    let mut input = Input::from_bytes(b"{\"t\":\"reply\",\"cellId\":\"old\",\"callId\":1,\"result\":[1]}\n{\"t\":\"reply\",\"cellId\":\"a\",\"callId\":1,\"result\":[2]}\n".to_vec());
    let frame =
        json!({"cellId":"a", "code":"return await screen.listTabs()", "deadlineMs":now_ms()+5000});
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        Limits::parse(&json!({}), CellMode::Screen).unwrap(),
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], json!([2]), "{out}");
}
#[test]
fn reset_drops_a_suspended_context() {
    let mut engine = Engine::new(0).unwrap();
    let mut input = Input::empty();
    let frame =
        json!({"cellId":"a", "code":"new Promise(() => {}); return 1", "deadlineMs":now_ms()+5000});
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        Limits::parse(&json!({}), CellMode::Screen).unwrap(),
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "failed", "{out}");
    engine = Engine::new(1).unwrap();
    let frame = json!({"cellId":"b", "code":"return 2", "deadlineMs":now_ms()+5000});
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        Limits::parse(&json!({}), CellMode::Screen).unwrap(),
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["value"], 2, "{out}");
}

#[test]
fn channel_input_timeout_framing_eof_and_oversized() {
    // 1. Timeout returns Ok(None) cleanly without busy-looping.
    let (tx, rx) = std::sync::mpsc::sync_channel(8);
    let mut input = ChannelInput::from_receiver(rx);
    let start = Instant::now();
    let res = input
        .read(Some(Instant::now() + Duration::from_millis(25)))
        .unwrap();
    assert!(res.is_none());
    assert!(start.elapsed() >= Duration::from_millis(15));

    // 2. Split chunks and multi-frame chunks decode cleanly.
    tx.send(ReadChunk::Data(b"{\"t\":\"one\"".to_vec()))
        .unwrap();
    tx.send(ReadChunk::Data(
        b",\"n\":1}\n{\"t\":\"two\",\"n\":2}\n".to_vec(),
    ))
    .unwrap();
    assert_eq!(
        input
            .read(Some(Instant::now() + Duration::from_secs(1)))
            .unwrap(),
        Some(json!({"t": "one", "n": 1}))
    );
    assert_eq!(
        input
            .read(Some(Instant::now() + Duration::from_secs(1)))
            .unwrap(),
        Some(json!({"t": "two", "n": 2}))
    );

    // 3. EOF returns UnexpectedEof.
    tx.send(ReadChunk::Eof).unwrap();
    let err = input.read(None).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);

    // 4. Oversized frame returns InvalidData.
    let oversized = vec![b'a'; FRAME + 2];
    let mut reader_input = ChannelInput::from_reader(std::io::Cursor::new(oversized));
    let err = reader_input.read(None).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    // 5. from_reader decodes framed lines then reports UnexpectedEof at EOF.
    let mut cursor_input =
        ChannelInput::from_reader(std::io::Cursor::new(b"{\"ok\":true}\n".to_vec()));
    assert_eq!(cursor_input.read(None).unwrap(), Some(json!({"ok": true})));
    let err = cursor_input.read(None).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
}

#[test]
fn code_mode_limits_keep_screen_defaults_and_allow_code_ceilings() {
    use goat2_screen_cell::CODE_CONSOLE_LINES;

    let screen = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    assert_eq!(screen.calls, 64);
    assert_eq!(screen.pending, 4);
    assert_eq!(screen.output, 65536);
    assert_eq!(screen.console, 16384);
    assert_eq!(screen.console_lines, 64);
    assert!(Limits::parse(&json!({"callsPerCell": 64}), CellMode::Screen).is_ok());
    assert!(Limits::parse(&json!({"callsPerCell": 65}), CellMode::Screen).is_err());
    assert!(Limits::parse(&json!({"pendingCalls": 5}), CellMode::Screen).is_err());
    assert!(Limits::parse(&json!({"returnBytes": 65537}), CellMode::Screen).is_err());
    assert!(Limits::parse(&json!({"consoleBytes": 16385}), CellMode::Screen).is_err());

    let code = Limits::parse(&json!({}), CellMode::Code).unwrap();
    assert_eq!(code.calls, CODE_CALLS_PER_CELL);
    assert_eq!(code.pending, CODE_PENDING_CALLS);
    assert_eq!(code.output, CODE_RETURN_BYTES);
    assert_eq!(code.console, CODE_CONSOLE_BYTES);
    assert_eq!(code.console_lines, CODE_CONSOLE_LINES);
    assert_eq!(
        (
            code.calls,
            code.pending,
            code.output,
            code.console,
            code.console_lines
        ),
        (128, 32, 524288, 65536, 256)
    );
    let code_high = Limits::parse(
        &json!({
            "callsPerCell": 128,
            "pendingCalls": 32,
            "returnBytes": 524288,
            "consoleBytes": 65536,
        }),
        CellMode::Code,
    )
    .unwrap();
    assert_eq!(code_high.calls, 128);
    assert_eq!(code_high.pending, 32);
    assert_eq!(code_high.output, 524288);
    assert_eq!(code_high.console, 65536);
    let code_lowered = Limits::parse(
        &json!({
            "callsPerCell": 64,
            "pendingCalls": 8,
            "returnBytes": 131072,
            "consoleBytes": 32768,
        }),
        CellMode::Code,
    )
    .unwrap();
    assert_eq!(code_lowered.calls, 64);
    assert_eq!(code_lowered.pending, 8);
    assert_eq!(code_lowered.output, 131072);
    assert_eq!(code_lowered.console, 32768);
    assert!(Limits::parse(&json!({"callsPerCell": 129}), CellMode::Code).is_err());
    assert!(Limits::parse(&json!({"pendingCalls": 33}), CellMode::Code).is_err());
    assert!(Limits::parse(&json!({"returnBytes": 524289}), CellMode::Code).is_err());
    assert!(Limits::parse(&json!({"consoleBytes": 65537}), CellMode::Code).is_err());
}

#[test]
fn forbidden_wait_and_task_goat_paths_match_both_dot_and_underscore_names() {
    for path in [
        "wait",
        "thread.wait",
        "operation.wait",
        "goat_thread_wait",
        "goat_operation_wait",
        "GOAT_THREAD_WAIT",
        "custom_wait",
        "surface.call",
        "goat_call",
        "goat_run",
        "goat_screen_run",
    ] {
        assert!(
            is_forbidden_goat_path(path),
            "expected {path} to be forbidden"
        );
    }
    for path in ["thread.list", "task.create", "goat_task_create", "waitlist"] {
        assert!(
            !is_forbidden_goat_path(path),
            "expected {path} to be allowed"
        );
    }
    for path in [
        "task.create",
        "goat_task_create",
        "thread.start",
        "goat_thread_start",
        "GOAT_TASK_CREATE",
        "Thread.Start",
    ] {
        assert!(is_task_goat_path(path), "expected {path} to be a task path");
    }
    assert!(!is_task_goat_path("thread.read"));
    assert!(!is_task_goat_path("task.list"));
}

#[test]
fn kv_key_validation_enforces_utf8_bounds() {
    assert!(is_valid_kv_key("a"));
    assert!(is_valid_kv_key(&"k".repeat(KV_MAX_KEY_BYTES)));
    assert!(is_valid_kv_key(&"é".repeat(KV_MAX_KEY_BYTES / 2)));
    assert!(!is_valid_kv_key(""));
    assert!(!is_valid_kv_key(&"k".repeat(KV_MAX_KEY_BYTES + 1)));
    assert!(!is_valid_kv_key(&"é".repeat(KV_MAX_KEY_BYTES / 2 + 1)));
    assert!(!is_valid_kv_key("bad\0key"));
    assert!(!is_valid_kv_key("bad\nkey"));
    assert!(!is_valid_kv_key("bad\x1fkey"));
    assert!(!is_valid_kv_key("bad\x7fkey"));
}

struct SharedBufferWriter {
    buf: Arc<Mutex<Vec<u8>>>,
    flushes: Arc<Mutex<usize>>,
}

impl Write for SharedBufferWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        *self.flushes.lock().unwrap() += 1;
        Ok(())
    }
}

struct GateWriter {
    gate: Arc<(Mutex<(bool, bool)>, Condvar)>,
    written: Arc<Mutex<Vec<u8>>>,
}

impl Write for GateWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let (lock, cvar) = &*self.gate;
        let mut guard = lock.lock().unwrap();
        guard.0 = true; // entered write
        cvar.notify_all();
        while !guard.1 {
            guard = cvar.wait(guard).unwrap();
        }
        drop(guard);
        self.written.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct BrokenPipeWriter;

impl Write for BrokenPipeWriter {
    fn write(&mut self, _data: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn channel_output_writes_in_order_and_flushes() {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let flushes = Arc::new(Mutex::new(0usize));
    let output = ChannelOutput::from_writer(SharedBufferWriter {
        buf: Arc::clone(&buf),
        flushes: Arc::clone(&flushes),
    });
    for i in 0..5 {
        let line = format!("{{\"seq\":{i}}}\n").into_bytes();
        output
            .send(line, Some(Instant::now() + Duration::from_secs(2)))
            .unwrap();
    }
    let written = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    assert_eq!(
        written,
        "{\"seq\":0}\n{\"seq\":1}\n{\"seq\":2}\n{\"seq\":3}\n{\"seq\":4}\n"
    );
    assert_eq!(*flushes.lock().unwrap(), 5);
}

#[test]
fn channel_output_respects_deadline_when_writer_blocks() {
    let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let written = Arc::new(Mutex::new(Vec::new()));
    let output = ChannelOutput::from_writer(GateWriter {
        gate: Arc::clone(&gate),
        written: Arc::clone(&written),
    });
    let start = Instant::now();
    let err = output
        .send(
            b"blocked\n".to_vec(),
            Some(Instant::now() + Duration::from_millis(30)),
        )
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    assert!(start.elapsed() >= Duration::from_millis(20));

    // Release gate so background writer exits cleanly when dropped.
    let (lock, cvar) = &*gate;
    lock.lock().unwrap().1 = true;
    cvar.notify_all();
}

#[test]
fn channel_output_expired_deadline_fails_immediately_without_enqueuing() {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let flushes = Arc::new(Mutex::new(0usize));
    let output = ChannelOutput::from_writer(SharedBufferWriter {
        buf: Arc::clone(&buf),
        flushes: Arc::clone(&flushes),
    });
    let err = output
        .send(
            b"late\n".to_vec(),
            Some(
                Instant::now()
                    .checked_sub(Duration::from_millis(1))
                    .unwrap_or_else(Instant::now),
            ),
        )
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    assert_eq!(output.state.0.lock().unwrap().enqueued_seq, 0);
    assert!(buf.lock().unwrap().is_empty());
}

#[test]
fn channel_output_propagates_broken_pipe() {
    let output = ChannelOutput::from_writer(BrokenPipeWriter);
    let err1 = output
        .send(
            b"first\n".to_vec(),
            Some(Instant::now() + Duration::from_secs(2)),
        )
        .unwrap_err();
    assert_eq!(err1.kind(), io::ErrorKind::BrokenPipe);

    let err2 = output
        .send(
            b"second\n".to_vec(),
            Some(Instant::now() + Duration::from_secs(2)),
        )
        .unwrap_err();
    assert_eq!(err2.kind(), io::ErrorKind::BrokenPipe);
}

#[test]
fn channel_output_bounded_queue_prevents_unbounded_growth() {
    let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let written = Arc::new(Mutex::new(Vec::new()));
    let output = ChannelOutput::from_writer(GateWriter {
        gate: Arc::clone(&gate),
        written: Arc::clone(&written),
    });

    // First frame enters the blocked writer thread.
    let err = output
        .send(
            b"f0\n".to_vec(),
            Some(Instant::now() + Duration::from_millis(25)),
        )
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    {
        let (lock, cvar) = &*gate;
        let mut guard = lock.lock().unwrap();
        while !guard.0 {
            guard = cvar.wait(guard).unwrap();
        }
    }

    // Fill the bounded queue up to MAX_PENDING_FRAMES.
    for i in 0..ChannelOutput::MAX_PENDING_FRAMES {
        let err = output
            .send(
                format!("q{i}\n").into_bytes(),
                Some(Instant::now() + Duration::from_millis(5)),
            )
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }
    {
        let guard = output.state.0.lock().unwrap();
        assert_eq!(guard.queue.len(), ChannelOutput::MAX_PENDING_FRAMES);
        assert_eq!(
            guard.enqueued_seq,
            (ChannelOutput::MAX_PENDING_FRAMES + 1) as u64
        );
    }

    // Next frame must time out waiting for queue space without growing the queue.
    let err = output
        .send(
            b"overflow\n".to_vec(),
            Some(Instant::now() + Duration::from_millis(25)),
        )
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    {
        let guard = output.state.0.lock().unwrap();
        assert_eq!(guard.queue.len(), ChannelOutput::MAX_PENDING_FRAMES);
        assert_eq!(
            guard.enqueued_seq,
            (ChannelOutput::MAX_PENDING_FRAMES + 1) as u64
        );
    }

    // Unblock writer and confirm queued frames flush and subsequent sends succeed.
    {
        let (lock, cvar) = &*gate;
        lock.lock().unwrap().1 = true;
        cvar.notify_all();
    }
    output
        .send(
            b"final\n".to_vec(),
            Some(Instant::now() + Duration::from_secs(2)),
        )
        .unwrap();
    let all = String::from_utf8(written.lock().unwrap().clone()).unwrap();
    assert!(all.starts_with("f0\nq0\n"), "{all}");
    assert!(all.ends_with("final\n"), "{all}");
    assert!(!all.contains("overflow"), "{all}");
}

include!("cell_tests.rs");
include!("phone_surface_tests.rs");
include!("timer_tests.rs");
