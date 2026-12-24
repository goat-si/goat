#[cfg(not(windows))]
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin},
    sync::mpsc::{self, Receiver},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[cfg(unix)]
use goat2_screen_cell::CpuTimestamp;
use goat2_screen_cell::{STACK_BYTES, ScreenCell, Status};
use rquickjs::{Context, Runtime};
use serde_json::{Value, json};

// On Windows the cell runs only inside the AppContainer and Job Object that goat2-host-screen
// creates for it, and a bare binary refuses at boot (`TokenIsAppContainer`); see
// `windows_bare_cell_refuses_to_run_outside_the_host_sandbox` in tests/isolation.rs. On Windows
// the sandboxed cell is driven end to end by goat2-host-screen's win_sandbox tests.
#[cfg(not(windows))]
struct ChildProcess {
    child: Child,
    input: ChildStdin,
    frames: Receiver<Value>,
}

#[cfg(not(windows))]
impl ChildProcess {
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

    fn cell_with_limits(
        &mut self,
        id: &str,
        code: &str,
        reset: bool,
        limits: Value,
        deadline_ms: u64,
    ) {
        self.send(json!({
            "t": "cell",
            "runId": "run",
            "turnId": "turn",
            "cellId": id,
            "code": code,
            "reset": reset,
            "limits": limits,
            "deadlineMs": deadline_ms,
        }));
    }

    fn cell(&mut self, id: &str, code: &str, reset: bool, deadline_ms: u64) {
        self.cell_with_limits(id, code, reset, json!({}), deadline_ms);
    }
}

#[cfg(not(windows))]
impl Drop for ChildProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(not(windows))]
fn deadline(delta_ms: u64) -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + delta_ms
}

fn measure_max_recursion_depth(stack_bytes: usize) -> usize {
    let runtime = Runtime::new().unwrap();
    runtime.set_max_stack_size(stack_bytes);
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| {
        ctx.eval(
            "(() => { let depth = 0; function dive() { depth++; return dive(); } try { dive(); } catch (_) {} return depth; })()",
        )
        .unwrap()
    })
}

#[test]
fn stack_cap_constant_and_runtime_limit_are_256_kib() {
    assert_eq!(STACK_BYTES, 256 * 1024);

    let one_mib_depth = measure_max_recursion_depth(1024 * 1024);
    assert!(
        one_mib_depth > 100,
        "expected measurable 1 MiB recursion depth, got {one_mib_depth}"
    );

    let mut cell = ScreenCell::new().unwrap();
    let depth_result = cell.evaluate(
        "(() => { let depth = 0; function dive() { depth++; return dive(); } try { dive(); } catch (_) {} return depth; })()",
        Duration::from_secs(3),
    );
    assert_eq!(depth_result.status, Status::Completed, "{depth_result:?}");
    let cell_depth = depth_result.value.unwrap().as_u64().unwrap() as usize;
    assert!(
        cell_depth < one_mib_depth / 2,
        "ScreenCell recursion depth ({cell_depth}) should be well below 1 MiB depth ({one_mib_depth})"
    );

    let overflow = cell.evaluate(
        "(function recurse() { return recurse(); })()",
        Duration::from_secs(3),
    );
    assert_eq!(overflow.status, Status::ResourceExhausted, "{overflow:?}");
    assert_eq!(
        cell.evaluate("1 + 2", Duration::from_secs(3)).value,
        Some(json!(3))
    );
}

#[cfg(not(windows))]
#[test]
fn child_enforces_256_kib_stack_cap_and_rejects_higher_stack_limit() {
    let mut p = ChildProcess::new();

    // Exactly 256 KiB is allowed.
    p.cell_with_limits(
        "at-cap",
        "return 42",
        false,
        json!({"stackBytes": 256 * 1024}),
        deadline(5000),
    );
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], 42, "{out}");

    // Anything above 256 KiB is rejected.
    for (id, stack_bytes) in [("over-by-one", 256 * 1024 + 1), ("one-mib", 1024 * 1024)] {
        p.cell_with_limits(
            id,
            "return 1",
            false,
            json!({"stackBytes": stack_bytes}),
            deadline(5000),
        );
        let out = p.next();
        assert_eq!(
            out["status"], "failed",
            "stackBytes={stack_bytes} must be refused: {out}"
        );
    }

    // Infinite recursion aborts cleanly with resource_exhausted and leaves runtime usable.
    p.cell(
        "overflow",
        "function recurse() { return recurse(); } return recurse()",
        false,
        deadline(5000),
    );
    let out = p.next();
    assert_eq!(out["status"], "resource_exhausted", "{out}");

    p.cell("after-overflow", "return 7", false, deadline(5000));
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], 7, "{out}");
}

#[test]
fn sync_cpu_slice_aborts_infinite_loop_well_before_wall_deadline_in_lib() {
    let mut cell = ScreenCell::new().unwrap();

    let start = Instant::now();
    let result = cell.evaluate("while (true) {}", Duration::from_secs(10));
    let elapsed = start.elapsed();
    assert_eq!(result.status, Status::Deadline, "{result:?}");
    assert!(
        elapsed < Duration::from_secs(2),
        "60ms CPU slice should abort tight loop long before 10s wall deadline (took {elapsed:?})"
    );

    // Interrupt must not be catchable by guest JS try/catch.
    let start = Instant::now();
    let uncatchable = cell.evaluate(
        "try { while (true) {} } catch (_) { 'escaped' }",
        Duration::from_secs(10),
    );
    assert_eq!(uncatchable.status, Status::Deadline, "{uncatchable:?}");
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "uncatchable loop exceeded 60ms slice"
    );

    // Serialization and hostile error getters are also bounded by the 60ms slice.
    let start = Instant::now();
    let to_json = cell.evaluate(
        "({ toJSON() { while (true) {} } })",
        Duration::from_secs(10),
    );
    assert_eq!(to_json.status, Status::Deadline, "{to_json:?}");
    assert!(start.elapsed() < Duration::from_secs(2));

    let start = Instant::now();
    let getter = cell.evaluate(
        "throw { get name() { while (true) {} } }",
        Duration::from_secs(10),
    );
    assert_eq!(getter.status, Status::Deadline, "{getter:?}");
    assert!(start.elapsed() < Duration::from_secs(2));

    // Normal evaluation still works afterwards.
    assert_eq!(
        cell.evaluate("2 + 2", Duration::from_secs(3)).value,
        Some(json!(4))
    );
}

#[cfg(not(windows))]
#[test]
fn child_sync_cpu_slice_aborts_infinite_loop_well_before_wall_deadline() {
    let mut p = ChildProcess::new();

    for (id, code) in [
        ("tight-loop", "while (true) {}"),
        (
            "uncatchable-loop",
            "try { while (true) {} } catch (_) { return 'escaped'; }",
        ),
        ("hostile-to-json", "return { toJSON() { while (true) {} } }"),
        (
            "hostile-error-getter",
            "throw { get name() { while (true) {} } }",
        ),
    ] {
        let start = Instant::now();
        p.cell_with_limits(
            id,
            code,
            false,
            json!({"cellWallMs": 30000}),
            deadline(30000),
        );
        let out = p.next();
        let elapsed = start.elapsed();
        assert_eq!(out["status"], "deadline", "{id}: {out}");
        assert!(
            elapsed < Duration::from_secs(2),
            "{id}: 60ms sync CPU slice should abort well before 30s wall deadline (took {elapsed:?})"
        );
    }

    p.cell("recovered", "return 99", false, deadline(5000));
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], 99, "{out}");
}

#[cfg(not(windows))]
#[test]
fn child_async_host_wait_is_not_aborted_by_60ms_sync_cpu_slice() {
    let mut p = ChildProcess::new();
    p.cell(
        "slow-host",
        "const a = await screen.listTabs(); const b = await screen.listTabs(); return [a.length, b.length]",
        false,
        deadline(10_000),
    );

    for _ in 0..2 {
        let call = p.next();
        assert_eq!(call["t"], "call", "{call}");
        assert_eq!(call["method"], "list_tabs", "{call}");
        // Deliberately exceed the 60ms synchronous CPU slice while waiting on host I/O.
        thread::sleep(Duration::from_millis(150));
        p.send(json!({
            "t": "reply",
            "cellId": "slow-host",
            "callId": call["callId"],
            "result": {"v": []},
        }));
    }

    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], json!([0, 0]), "{out}");

    // A tight loop AFTER an async host reply still trips the 60ms sync CPU slice.
    p.cell(
        "loop-after-reply",
        "await screen.listTabs(); while (true) {}",
        false,
        deadline(30_000),
    );
    let call = p.next();
    assert_eq!(call["t"], "call", "{call}");
    let start = Instant::now();
    p.send(json!({
        "t": "reply",
        "cellId": "loop-after-reply",
        "callId": call["callId"],
        "result": {"v": []},
    }));
    let out = p.next();
    let elapsed = start.elapsed();
    assert_eq!(out["status"], "deadline", "{out}");
    assert!(
        elapsed < Duration::from_secs(2),
        "loop after async reply should abort within 60ms slice (took {elapsed:?})"
    );
}

#[test]
fn dangerous_globals_deleted_in_screen_cell() {
    let check_code = r#"
        ['WebAssembly', 'Atomics', 'SharedArrayBuffer'].every((name) =>
            !(name in globalThis)
            && typeof globalThis[name] === 'undefined'
            && !Object.getOwnPropertyNames(globalThis).includes(name)
            && Object.getOwnPropertyDescriptor(globalThis, name) === undefined
        )
    "#;
    let mut cell = ScreenCell::new().unwrap();
    let result = cell.evaluate(check_code, Duration::from_secs(3));
    assert_eq!(result.status, Status::Completed, "{result:?}");
    assert_eq!(result.value, Some(json!(true)), "{result:?}");

    cell.reset().unwrap();
    let after_reset = cell.evaluate(check_code, Duration::from_secs(3));
    assert_eq!(after_reset.status, Status::Completed, "{after_reset:?}");
    assert_eq!(after_reset.value, Some(json!(true)), "{after_reset:?}");
}

#[cfg(not(windows))]
#[test]
fn dangerous_globals_deleted_in_child_guest_and_trusted_realms() {
    let mut p = ChildProcess::new();
    let check_code = r#"
        const names = ['WebAssembly', 'Atomics', 'SharedArrayBuffer'];
        const check = (g) => names.every((name) =>
            !(name in g)
            && typeof g[name] === 'undefined'
            && !Object.getOwnPropertyNames(g).includes(name)
            && Object.getOwnPropertyDescriptor(g, name) === undefined
        );
        const trustedGlobal = await screen.tab.constructor('return globalThis')();
        return { guest: check(globalThis), trusted: check(trustedGlobal) };
    "#;
    p.cell("globals-initial", check_code, false, deadline(5000));
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({"guest": true, "trusted": true}),
        "{out}"
    );

    p.cell("globals-after-reset", check_code, true, deadline(5000));
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({"guest": true, "trusted": true}),
        "{out}"
    );
}

#[test]
fn cli_selftest_exits_zero_and_reports_all_hardening_checks() {
    let start = Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_goat2-screen-cell"))
        .arg("--selftest")
        .output()
        .unwrap();
    let elapsed = start.elapsed();
    assert!(
        output.status.success(),
        "--selftest failed (status {:?}): stdout={} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "--selftest took too long: {elapsed:?}"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let report: Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("expected JSON selftest report, got {stdout:?}: {e}"));
    assert_eq!(report["t"], "selftest", "{report}");
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["stackBytes"], 256 * 1024, "{report}");
    assert_eq!(report["syncCpuSliceMs"], 60, "{report}");
    let isolated = if cfg!(windows) { "host_only" } else { "pass" };
    assert_eq!(report["checks"]["isolation"], isolated, "{report}");
    assert_eq!(report["checks"]["stackOverflow"], "pass", "{report}");
    assert_eq!(report["checks"]["cpuSliceInterrupt"], "pass", "{report}");
    assert_eq!(
        report["checks"]["dangerousGlobalsRemoved"], "pass",
        "{report}"
    );
}

#[cfg(unix)]
#[test]
fn cpu_slice_clock_measures_thread_cpu_time_not_sleep_time() {
    let before_sleep = CpuTimestamp::now().expect("CLOCK_THREAD_CPUTIME_ID available on Unix");
    thread::sleep(Duration::from_millis(80));
    let after_sleep = CpuTimestamp::now().unwrap();
    let sleep_cpu = after_sleep.saturating_duration_since(before_sleep);
    assert!(
        sleep_cpu < Duration::from_millis(20),
        "80ms thread::sleep should not consume thread CPU time (got {sleep_cpu:?})"
    );

    let before_burn = CpuTimestamp::now().unwrap();
    let mut cell = ScreenCell::new().unwrap();
    let result = cell.evaluate("while (true) {}", Duration::from_secs(10));
    let after_burn = CpuTimestamp::now().unwrap();
    assert_eq!(result.status, Status::Deadline, "{result:?}");
    let burn_cpu = after_burn.saturating_duration_since(before_burn);
    assert!(
        burn_cpu >= Duration::from_millis(55) && burn_cpu < Duration::from_secs(2),
        "60ms CPU slice should consume ~60ms of thread CPU time (got {burn_cpu:?})"
    );
}

#[test]
fn cli_rejects_unknown_arguments() {
    for args in [&["--unknown-flag"][..], &["--selftest", "--extra"][..]] {
        let output = Command::new(env!("CARGO_BIN_EXE_goat2-screen-cell"))
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            !output.status.success(),
            "args {args:?} should fail cleanly, got stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stdout.is_empty(),
            "args {args:?} should reject before writing protocol frames, got stdout={}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}
