use std::time::{Duration, Instant};

use goat2_screen_cell::{CONSOLE_BYTES, RETURN_BYTES, SOURCE_BYTES, ScreenCell, Status};
use serde_json::json;

fn run(cell: &mut ScreenCell, source: &str) -> goat2_screen_cell::Evaluation {
    cell.evaluate(source, Duration::from_secs(3))
}

#[test]
fn state_is_plain_persistent_and_reset_replaces_the_context() {
    let mut cell = ScreenCell::new().unwrap();
    assert_eq!(
        run(
            &mut cell,
            "Object.getPrototypeOf(screen.state) === Object.prototype"
        )
        .value,
        Some(json!(true))
    );
    assert_eq!(
        run(&mut cell, "screen.state.count = 41").status,
        Status::Completed
    );
    assert_eq!(
        run(&mut cell, "screen.state.count += 1").value,
        Some(json!(42))
    );
    cell.reset().unwrap();
    assert_eq!(run(&mut cell, "screen.state.count").value, None);
}

#[test]
fn undefined_and_null_have_distinct_results() {
    let mut cell = ScreenCell::new().unwrap();
    let undefined = run(&mut cell, "undefined");
    assert_eq!(
        (undefined.status, undefined.value),
        (Status::Completed, None)
    );
    let null = run(&mut cell, "null");
    assert_eq!(
        (null.status, null.value),
        (Status::Completed, Some(json!(null)))
    );
    assert_eq!(
        run(&mut cell, "({x: null, y: undefined})").value,
        Some(json!({"x": null}))
    );
}

#[test]
fn source_cap_counts_utf8_bytes_and_rejects_before_execution() {
    let mut cell = ScreenCell::new().unwrap();
    let source = format!("/*{}*/", "é".repeat((SOURCE_BYTES - 4) / 2));
    assert_eq!(source.len(), SOURCE_BYTES);
    assert_eq!(run(&mut cell, &source).status, Status::Completed);
    let too_long = format!("screen.state.bad = 1;/*{}*/", "é".repeat(SOURCE_BYTES / 2));
    assert_eq!(run(&mut cell, &too_long).status, Status::Failed);
    assert_eq!(run(&mut cell, "screen.state.bad").value, None);
}

#[test]
fn interruption_covers_execution_jobs_and_serialization() {
    let mut cell = ScreenCell::new().unwrap();
    let start = Instant::now();
    let result = cell.evaluate("while (true) {}", Duration::from_millis(30));
    assert_eq!(result.status, Status::Deadline);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(run(&mut cell, "2 + 2").value, Some(json!(4)));
    let result = cell.evaluate(
        "({toJSON() { while (true) {} }})",
        Duration::from_millis(30),
    );
    assert_eq!(result.status, Status::Deadline);
    let result = cell.evaluate(
        "Promise.resolve().then(() => { while (true) {} })",
        Duration::from_millis(30),
    );
    assert_eq!(result.status, Status::Deadline);
    cell.reset().unwrap();
    let result = cell.evaluate(
        "function again() { Promise.resolve().then(again) }; again(); 1",
        Duration::from_millis(30),
    );
    assert_eq!(result.status, Status::Deadline);
    cell.reset().unwrap();
    let result = cell.evaluate(
        "Promise.resolve().then(() => { while (true) {} }); \
         Promise.resolve().then(() => screen.state.leaked = true); 1",
        Duration::from_millis(30),
    );
    assert_eq!(result.status, Status::Deadline);
    assert!(run(&mut cell, "1").error.unwrap().message.contains("Reset"));
    cell.reset().unwrap();
    assert_eq!(run(&mut cell, "screen.state.leaked").value, None);
    assert_eq!(run(&mut cell, "1").value, Some(json!(1)));
    assert_eq!(
        cell.evaluate("screen.state.x = 1", Duration::ZERO).status,
        Status::Deadline
    );
    assert_eq!(run(&mut cell, "screen.state.x").value, None);
}

#[test]
fn memory_and_stack_exhaustion_are_reported_and_recoverable() {
    let mut cell = ScreenCell::new().unwrap();
    let memory = run(&mut cell, "new ArrayBuffer(20 * 1024 * 1024)");
    assert_eq!(memory.status, Status::ResourceExhausted, "{memory:?}");
    let stack = run(&mut cell, "(function recurse() { return recurse() })()");
    assert_eq!(stack.status, Status::ResourceExhausted, "{stack:?}");
    assert_eq!(run(&mut cell, "7").value, Some(json!(7)));
}

#[test]
fn guest_exceptions_are_bounded_and_hostile_accessors_do_not_panic() {
    let mut cell = ScreenCell::new().unwrap();
    let error = run(
        &mut cell,
        "throw Object.assign(new Error('é'.repeat(2000)), {name: 'n'.repeat(200)})",
    );
    assert_eq!(error.status, Status::Failed);
    let error = error.error.unwrap();
    assert!(error.name.len() <= 80);
    assert!(error.message.len() <= 1024);
    assert!(error.message.starts_with('é'));
    let error = run(
        &mut cell,
        "throw { get name() { throw 1 }, get message() { throw 2 } }",
    );
    assert_eq!(error.status, Status::Failed);
    assert_eq!(error.error.unwrap().name, "Error");
    let error = run(&mut cell, "throw 'bad'");
    assert_eq!(error.error.unwrap().message, "bad");
    let error = cell.evaluate(
        "throw { get name() { while (true) {} } }",
        Duration::from_millis(30),
    );
    assert_eq!(error.status, Status::Deadline);
    assert_eq!(run(&mut cell, "1").value, Some(json!(1)));
}

#[test]
fn console_is_bounded_per_cell_by_lines_and_utf8_bytes() {
    let mut cell = ScreenCell::new().unwrap();
    let result = run(&mut cell, "for (let i=0; i<65; i++) console.log(i); 'done'");
    assert_eq!(result.status, Status::OutputLimit);
    assert_eq!(result.console.len(), 64);
    assert_eq!(result.value, Some(json!("done")));
    assert!(result.console_truncated);
    let result = run(&mut cell, "console.log('é'.repeat(8192)); console.log('x')");
    assert_eq!(result.status, Status::OutputLimit);
    assert_eq!(result.console.len(), 1);
    assert_eq!(result.console[0].len(), CONSOLE_BYTES);
    assert!(result.console_truncated);
    let result = run(&mut cell, "console.log('ok', 2)");
    assert_eq!(result.status, Status::Completed);
    assert_eq!(result.console, ["ok 2"]);
    assert!(!result.console_truncated);
    let result = run(
        &mut cell,
        "console.log('before'); throw new Error('failure')",
    );
    assert_eq!(result.status, Status::Failed);
    assert_eq!(result.console, ["before"]);
}

#[test]
fn json_return_limit_is_in_bytes_and_serialization_errors_are_failures() {
    let mut cell = ScreenCell::new().unwrap();
    // JSON quotes consume two bytes.
    let result = run(&mut cell, "'x'.repeat(65534)");
    assert_eq!(result.status, Status::Completed);
    assert_eq!(
        serde_json::to_vec(&result.value.unwrap()).unwrap().len(),
        RETURN_BYTES
    );
    let result = run(&mut cell, "'é'.repeat(32768)");
    assert_eq!(result.status, Status::OutputLimit);
    assert!(result.value_truncated);
    assert_eq!(result.value, None);
    let result = run(&mut cell, "const x = {}; x.x = x; x");
    assert_eq!(result.status, Status::Failed);
    assert_eq!(result.error.unwrap().name, "TypeError");
}

#[test]
fn promises_settle_jobs_and_rejections_are_not_successes() {
    let mut cell = ScreenCell::new().unwrap();
    assert_eq!(
        run(&mut cell, "await Promise.resolve(12)").value,
        Some(json!(12))
    );
    assert_eq!(
        run(&mut cell, "Promise.resolve().then(() => 23)").value,
        Some(json!(23))
    );
    let result = run(
        &mut cell,
        "Promise.resolve().then(() => { screen.state.job = 9 }); 1",
    );
    assert_eq!(result.status, Status::Completed);
    assert_eq!(run(&mut cell, "screen.state.job").value, Some(json!(9)));
    let result = run(
        &mut cell,
        "({toJSON() { Promise.resolve().then(() => screen.state.serialized = 11); return 3 }})",
    );
    assert_eq!(result.value, Some(json!(3)));
    assert_eq!(
        run(&mut cell, "screen.state.serialized").value,
        Some(json!(11))
    );
    let result = run(&mut cell, "Promise.reject(new TypeError('no'))");
    assert_eq!(result.status, Status::Failed);
    assert_eq!(result.error.unwrap().name, "TypeError");
    let result = run(&mut cell, "await new Promise(() => {})");
    assert_eq!(result.status, Status::Failed);
    assert!(result.error.unwrap().message.contains("did not settle"));
    assert_eq!(run(&mut cell, "1").status, Status::Failed);
    cell.reset().unwrap();
    assert_eq!(run(&mut cell, "1").value, Some(json!(1)));
}

#[test]
fn suspended_guest_promise_requires_reset_even_if_the_cell_returned() {
    let mut cell = ScreenCell::new().unwrap();
    let result = run(
        &mut cell,
        "globalThis.release = null; new Promise(r => release = r).then(() => screen.state.leaked = true); 1",
    );
    assert_eq!(result.status, Status::Failed);
    assert!(result.error.unwrap().message.contains("suspended"));
    assert_eq!(run(&mut cell, "release()").status, Status::Failed);
    cell.reset().unwrap();
    assert_eq!(run(&mut cell, "screen.state.leaked").value, None);
    let result = run(
        &mut cell,
        "globalThis.release = null; new Promise(r => release = r).then(() => screen.state.leaked = true); throw Error('stop')",
    );
    assert_eq!(result.status, Status::Failed);
    assert_eq!(run(&mut cell, "release()").status, Status::Failed);
}
