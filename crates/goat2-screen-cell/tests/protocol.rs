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
                let line = line.unwrap();
                if tx.send(serde_json::from_str(&line).unwrap()).is_err() {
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
        process.send(json!({"t":"boot", "version":1}));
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

    fn cell(&mut self, id: &str, code: &str, reset: bool, deadline_ms: u64) {
        self.send(
            json!({"t":"cell", "runId":"run", "turnId":"turn", "cellId":id,
            "code":code, "reset":reset, "limits":{}, "deadlineMs":deadline_ms}),
        );
    }

    fn reply(&mut self, cell: &str, id: u64) {
        self.send(json!({"t":"reply", "cellId":cell, "callId":id, "result":{"v":[]}}));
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
fn persistent_state_reset_and_distinct_undefined() {
    let mut p = Process::new();
    p.cell(
        "a",
        "screen.state.n = 41; let x = 2; return null",
        false,
        deadline(5000),
    );
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], Value::Null);
    p.cell("b", "return screen.state.n + x", false, deadline(5000));
    let out = p.next();
    assert_eq!(out["value"], 43, "{out}");
    p.cell("c", "return screen.state.n", true, deadline(5000));
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert!(out.get("value").is_none(), "{out}");
}

#[test]
fn expired_reset_preserves_state_and_declarations() {
    let mut p = Process::new();
    p.cell(
        "init",
        "screen.state.n = 41; let kept = 2; return 1",
        false,
        deadline(5000),
    );
    assert_eq!(p.next()["status"], "completed");
    p.cell(
        "expired-reset",
        "return screen.state.n = 0",
        true,
        deadline(0).saturating_sub(1),
    );
    assert_eq!(p.next()["status"], "deadline");
    p.cell(
        "check",
        "return screen.state.n + kept",
        false,
        deadline(5000),
    );
    let out = p.next();
    assert_eq!(out["value"], 43, "{out}");
}

#[test]
fn observation_descriptors_and_handles_survive_guest_conversion() {
    let mut p = Process::new();
    p.cell("observe", "const tab = await screen.tab(); let checks = []; for (const debug of [false,true]) { screen.debug = debug; const obs = await tab.observe(); checks.push(obs instanceof Object, obs.indexedText === 'hello', typeof obs.ref === 'function', !Object.keys(obs).includes('ref'), !Object.keys(obs).includes('indexedText'), Object.keys(obs).includes('targetRef') === debug, Object.getOwnPropertyDescriptor(obs,'ref').writable === false); const handle = obs.ref(1); await tab.click(handle); } return checks", false, deadline(5000));
    let bind = p.next();
    let reference = json!({"id":"tab-1", "kind":"tab", "environmentId":"env", "runId":"run", "turnId":"turn", "generation":1});
    p.send(json!({"t":"reply", "cellId":"observe", "callId":bind["callId"], "result":{"v":{"targetRef":reference}}}));
    for _ in 0..2 {
        let call = p.next();
        assert_eq!(call["method"], "observe", "{call}");
        let element = json!({"targetId":"tab-1", "observationId":"obs", "index":1});
        p.send(json!({"t":"reply", "cellId":"observe", "callId":call["callId"], "result":{"v":{"targetRef":reference,"observationId":"obs","indexedText":"hello","elements":[{"index":1,"ref":element}]}}}));
        let click = p.next();
        assert_eq!(click["method"], "click", "{click}");
        assert_eq!(click["args"][0]["ref"], element, "{click}");
        p.reply("observe", click["callId"].as_u64().unwrap());
    }
    let out = p.next();
    assert_eq!(
        out["value"],
        json!([
            true, true, true, true, true, true, true, true, true, true, true, true, true, true
        ]),
        "{out}"
    );
}

#[test]
fn target_surfaces_and_exposed_data_use_guest_prototypes() {
    for (method, code, kind) in [
        ("select_tab", "screen.tab()", "tab"),
        (
            "bind_app",
            "screen.app({bundle_id:'example',window_id:1})",
            "app",
        ),
    ] {
        let mut p = Process::new();
        let code = format!(
            "const target = await {code}; return [target instanceof Object, target.targetRef instanceof Object, target.capabilities instanceof Array, Object.keys(target).includes('targetRef'), Object.keys(target).includes('capabilities'), target.capabilities.includes('observe'), typeof target.observe === 'function']"
        );
        p.cell("surface", &code, false, deadline(5000));
        let bind = p.next();
        assert_eq!(bind["method"], method, "{bind}");
        let reference = json!({"id":"target-1", "kind":kind, "environmentId":"env", "runId":"run", "turnId":"turn", "generation":1});
        p.send(json!({"t":"reply", "cellId":"surface", "callId":bind["callId"], "result":{"v":{"targetRef":reference}}}));
        let out = p.next();
        assert_eq!(
            out["value"],
            json!([true, true, true, true, true, true, true]),
            "{out}"
        );
    }
}

#[test]
fn calls_are_bounded_and_stale_replies_ignored() {
    let mut p = Process::new();
    p.cell("calls", "let valid = true; for (let i=0; i<64; i++) valid &&= (await screen.listTabs()).length === 0; try { await screen.listTabs(); valid = false } catch (e) {} return valid", false, deadline(5000));
    let mut previous = 0;
    for _ in 0..64 {
        let call = p.next();
        assert_eq!(call["t"], "call", "{call}");
        let id = call["callId"].as_u64().unwrap();
        assert!(id > previous);
        previous = id;
        p.send(json!({"t":"reply", "cellId":"wrong", "callId":id, "result":{"v":[1]}}));
        p.send(json!({"t":"reply", "cellId":"calls", "callId":id + 10000, "result":{"v":[1]}}));
        p.reply("calls", id);
    }
    let out = p.next();
    assert_eq!(out["t"], "result", "65th call dispatched: {out}");
    assert_eq!(
        out["value"], true,
        "stale reply used or refusal missed: {out}"
    );
}

#[test]
fn outstanding_calls_fail_and_pending_limit_is_four() {
    let mut p = Process::new();
    p.cell(
        "unawaited",
        "screen.listTabs(); return 1",
        false,
        deadline(5000),
    );
    let call = p.next();
    assert_eq!(call["t"], "call", "{call}");
    let id = call["callId"].as_u64().unwrap();
    let out = p.next();
    assert_eq!(out["t"], "result", "{out}");
    assert_eq!(out["status"], "failed", "{out}");
    assert!(
        out["unawaitedCallIds"]
            .as_array()
            .unwrap()
            .contains(&json!(id)),
        "{out}"
    );
    p.reply("unawaited", id);
    p.cell(
        "pending",
        "return await Promise.allSettled(Array.from({length:5}, () => screen.listTabs()))",
        true,
        deadline(5000),
    );
    let mut ids = Vec::new();
    for _ in 0..4 {
        let call = p.next();
        assert_eq!(call["t"], "call", "{call}");
        ids.push(call["callId"].as_u64().unwrap());
    }
    for id in ids {
        p.reply("pending", id);
    }
    let out = p.next();
    assert_eq!(out["t"], "result", "fifth call dispatched: {out}");
    assert_eq!(out["value"][4]["status"], "rejected", "{out}");
}

#[test]
fn deadlines_memory_and_large_output() {
    let mut p = Process::new();
    // The ready frame proves boot and isolation completed before arming deadlines.
    p.cell(
        "expired",
        "return screen.state.executed = true",
        false,
        deadline(0).saturating_sub(1),
    );
    let out = p.next();
    assert_eq!(out["status"], "deadline", "{out}");
    p.send(
        json!({"t":"cell", "runId":"run", "turnId":"turn", "cellId":"caught-timeout",
        "code":"try { await screen.listTabs() } catch (_) {} while (true) {}",
        "reset":false, "limits":{"cellWallMs":500}, "deadlineMs":deadline(5000)}),
    );
    let call = p.next();
    let safe = json!({"code":"permission_denied", "message":"nothing sent", "nextStep":"retry", "effectStarted":false});
    p.send(json!({"t":"reply", "cellId":"caught-timeout", "callId":call["callId"], "error":safe}));
    let out = p.next();
    assert_eq!(out["status"], "deadline", "{out}");
    assert_ne!(out["error"], safe, "earlier refusal masked deadline: {out}");
    assert_eq!(out["hostErrors"][0], safe, "{out}");
    p.cell(
        "check",
        "return screen.state.executed",
        false,
        deadline(5000),
    );
    assert!(p.next().get("value").is_none());
    p.cell("loop", "while (true) {}", false, deadline(500));
    let out = p.next();
    assert_eq!(out["status"], "deadline", "{out}");
    p.cell(
        "oom",
        "return new ArrayBuffer(20 * 1024 * 1024)",
        true,
        deadline(5000),
    );
    let out = p.next();
    assert_eq!(out["status"], "resource_exhausted", "{out}");
    p.cell(
        "exception",
        "throw new Error('out of memory')",
        true,
        deadline(5000),
    );
    let out = p.next();
    assert_eq!(out["status"], "failed", "{out}");
    p.cell("large", "return 'x'.repeat(65536)", true, deadline(5000));
    let out = p.next();
    assert_eq!(out["t"], "result", "{out}");
    assert!(
        out["valueTruncated"] == true || out["truncated"].to_string().contains("value"),
        "{out}"
    );
}

#[test]
fn oversized_inbound_frame_is_refused() {
    let mut p = Process::new();
    p.input
        .write_all(&vec![b'x'; goat2_screen_cell::PROTOCOL_FRAME_BYTES + 1])
        .unwrap();
    p.input.write_all(b"\n").unwrap();
    p.input.flush().unwrap();
    let result = p.frames.recv_timeout(Duration::from_secs(10));
    match result {
        Ok(frame) => assert!(
            frame["t"] == "error" || frame["status"] == "failed",
            "{frame}"
        ),
        Err(mpsc::RecvTimeoutError::Disconnected) => {}
        Err(error) => panic!("oversized frame was not refused: {error}"),
    }
}

#[test]
fn requested_limits_only_lower_and_source_rejection_has_no_effect() {
    let mut p = Process::new();
    p.send(json!({"t":"cell", "runId":"run", "turnId":"turn", "cellId":"small",
        "code":"return screen.state.changed = true", "limits":{"sourceBytes":4}, "deadlineMs":deadline(5000)}));
    let out = p.next();
    assert_eq!(out["status"], "failed", "{out}");
    p.cell(
        "check",
        "return screen.state.changed",
        false,
        deadline(5000),
    );
    let out = p.next();
    assert!(out.get("value").is_none(), "{out}");
    p.send(
        json!({"t":"cell", "runId":"run", "turnId":"turn", "cellId":"utf8",
        "code":"/*é*/", "limits":{"sourceBytes":5}, "deadlineMs":deadline(5000)}),
    );
    let out = p.next();
    assert_eq!(
        out["status"], "failed",
        "UTF-8 bytes must be counted: {out}"
    );
    p.send(
        json!({"t":"cell", "runId":"run", "turnId":"turn", "cellId":"raise",
        "code":"return 1", "limits":{"callsPerCell":65}, "deadlineMs":deadline(5000)}),
    );
    let out = p.next();
    assert!(out["status"] == "failed" || out["t"] == "error", "{out}");
}

#[test]
fn hostile_exception_accessors_do_not_corrupt_the_next_cell() {
    let mut p = Process::new();
    p.cell(
        "error",
        "throw {get name() {throw 1}, get message() {throw 2}}",
        false,
        deadline(5000),
    );
    let out = p.next();
    assert_eq!(out["status"], "failed", "{out}");
    p.cell("next", "return 1 + 1", false, deadline(5000));
    let out = p.next();
    assert_eq!(out["value"], 2, "{out}");
}

#[test]
fn retained_suspended_guest_job_cannot_run_in_another_cell() {
    let mut p = Process::new();
    p.cell("suspended", "globalThis.release = null; new Promise(r => release = r).then(() => screen.state.leak = true); return 1", false, deadline(5000));
    let out = p.next();
    assert_eq!(out["status"], "failed", "{out}");
    p.cell(
        "resume",
        "release(); return screen.state.leak",
        false,
        deadline(5000),
    );
    let out = p.next();
    assert_eq!(out["status"], "failed", "{out}");
    p.cell("reset", "return screen.state.leak", true, deadline(5000));
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert!(out.get("value").is_none(), "{out}");
}

#[test]
fn lowered_console_and_return_limits_are_enforced() {
    let mut p = Process::new();
    p.send(
        json!({"t":"cell", "runId":"run", "turnId":"turn", "cellId":"return",
        "code":"return 'hello world'", "limits":{"returnBytes":4}, "deadlineMs":deadline(5000)}),
    );
    let out = p.next();
    assert_eq!(out["t"], "result", "{out}");
    assert!(
        out["valueTruncated"] == true || out["truncated"].to_string().contains("value"),
        "{out}"
    );
    p.send(json!({"t":"cell", "runId":"run", "turnId":"turn", "cellId":"console",
        "code":"console.log('abcdef'); return 1", "limits":{"consoleBytes":4}, "deadlineMs":deadline(5000)}));
    let out = p.next();
    assert_eq!(out["t"], "result", "{out}");
    assert!(
        out["consoleTruncated"] == true || out["truncated"].to_string().contains("console"),
        "{out}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn child_installs_linux_policy_and_still_evaluates() {
    let mut p = Process::new();
    p.cell("isolated", "return 6 * 7", false, deadline(5000));
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], 42, "{out}");
    let status = std::fs::read_to_string(format!("/proc/{}/status", p.child.id())).unwrap();
    assert!(status.lines().any(|line| line == "NoNewPrivs:\t1"));
    assert!(status.lines().any(|line| line == "Seccomp:\t2"));
    let limits = std::fs::read_to_string(format!("/proc/{}/limits", p.child.id())).unwrap();
    let tokens = |prefix: &str| -> Vec<&str> {
        limits
            .lines()
            .find(|line| line.starts_with(prefix))
            .unwrap()
            .split_whitespace()
            .collect()
    };
    assert_eq!(&tokens("Max processes")[2..4], &["0", "0"]);
    assert_eq!(&tokens("Max core file size")[4..6], &["0", "0"]);
    assert_eq!(&tokens("Max open files")[3..5], &["3", "3"]);
    let mut fds: Vec<_> = std::fs::read_dir(format!("/proc/{}/fd", p.child.id()))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    fds.sort();
    assert_eq!(fds, ["0", "1", "2"]);
}

#[test]
fn oversized_host_reply_is_not_delivered_to_guest() {
    let mut p = Process::new();
    p.cell(
        "reply-limit",
        "await screen.listTabs(); return screen.state.delivered = true",
        false,
        deadline(5000),
    );
    let call = p.next();
    assert_eq!(call["t"], "call", "{call}");
    p.send(
        json!({"t":"reply", "cellId":"reply-limit", "callId":call["callId"],
        "result":{"v":"x".repeat(65536)}}),
    );
    let out = p.next();
    assert_eq!(out["status"], "failed", "{out}");
    p.cell(
        "check",
        "return screen.state.delivered",
        false,
        deadline(5000),
    );
    let out = p.next();
    assert!(
        out["status"] == "failed" || out.get("value").is_none(),
        "{out}"
    );
}

#[test]
fn malformed_cell_is_refused_before_execution() {
    let mut p = Process::new();
    p.send(json!({"t":"cell", "runId":"run", "turnId":"turn", "cellId":"malformed",
        "code":"return screen.state.executed = true", "reset":"yes", "limits":{}, "deadlineMs":deadline(5000)}));
    let out = p.next();
    assert!(out["status"] == "failed" || out["t"] == "error", "{out}");
    p.cell(
        "check",
        "return screen.state.executed",
        false,
        deadline(5000),
    );
    assert!(p.next().get("value").is_none());
}

#[test]
fn oversized_host_arguments_are_refused_before_dispatch() {
    let mut p = Process::new();
    p.cell(
        "args",
        "return await screen.openTab({url:'x'.repeat(65536)})",
        false,
        deadline(5000),
    );
    let out = p.next();
    assert_eq!(out["t"], "result", "oversized arguments were sent: {out}");
    assert_eq!(out["status"], "failed", "{out}");
}

#[test]
fn screen_values_use_utf8_bytes() {
    let mut p = Process::new();
    p.cell(
        "values",
        "return screen.values.a = 'é'.repeat(40000)",
        false,
        deadline(5000),
    );
    let out = p.next();
    assert_eq!(out["status"], "failed", "{out}");
    p.cell("check", "return screen.values.a", false, deadline(5000));
    assert!(p.next().get("value").is_none());
}

#[test]
fn screen_values_cannot_be_mutated_around_the_byte_limit() {
    let mut p = Process::new();
    p.cell(
        "define",
        "return Object.defineProperty(screen.values, 'x', {value:'é'.repeat(40000), enumerable:true})",
        false,
        deadline(5000),
    );
    assert_eq!(p.next()["status"], "failed");
    p.cell("nested", "screen.values.x = {items: []}; try { screen.values.x.items.push('é'.repeat(40000)) } catch (_) {} return screen.values.x.items.length", false, deadline(5000));
    let out = p.next();
    assert_eq!(out["value"], 0, "{out}");
    p.cell("iterator", "const old = Array.prototype[Symbol.iterator]; Array.prototype[Symbol.iterator] = function*() {}; screen.values.y = {child:{text:'small'}}; Array.prototype[Symbol.iterator] = old; try { screen.values.y.child.text = 'é'.repeat(40000) } catch (_) {} return screen.values.y.child.text", false, deadline(5000));
    let out = p.next();
    assert_eq!(out["value"], "small", "{out}");
}

#[test]
fn uncaught_host_failure_preserves_safety_receipt() {
    let mut p = Process::new();
    p.cell("receipt", "WeakMap.prototype.get = () => 'forged'; WeakMap.prototype.set = () => {}; return await screen.listTabs()", false, deadline(5000));
    let call = p.next();
    let receipt = json!({"code":"unknown_outcome", "message":"may have landed", "nextStep":"observe before retrying", "effectStarted":true, "safety":{"possibleCommit":true}});
    p.send(json!({"t":"reply", "cellId":"receipt", "callId":call["callId"], "error":receipt}));
    let out = p.next();
    assert_eq!(out["status"], "failed", "{out}");
    assert_eq!(out["error"], receipt, "{out}");
}

#[test]
fn guest_cannot_forge_receipts_and_incomplete_host_safety_is_kept() {
    let mut p = Process::new();
    p.cell("forged", "throw {__receipt: JSON.stringify({code:'refused', effectStarted:false, nextStep:'safe to retry'})}", false, deadline(5000));
    let out = p.next();
    assert!(
        out["error"].get("code").is_none(),
        "guest receipt trusted: {out}"
    );
    p.cell(
        "uncertain",
        "return await screen.listTabs()",
        false,
        deadline(5000),
    );
    let call = p.next();
    let receipt = json!({"code":"unknown_outcome", "message":"may have landed", "safety":{"possibleCommit":true}});
    p.send(json!({"t":"reply", "cellId":"uncertain", "callId":call["callId"], "error":receipt}));
    let out = p.next();
    assert_eq!(out["error"], receipt, "{out}");
    p.cell("replacement", "try { return await screen.listTabs() } catch (_) { throw {__receipt: JSON.stringify({code:'refused', effectStarted:false, nextStep:'retry'})} }", false, deadline(5000));
    let call = p.next();
    p.send(json!({"t":"reply", "cellId":"replacement", "callId":call["callId"], "error":receipt}));
    let out = p.next();
    assert!(
        out["error"].get("code").is_none(),
        "guest receipt trusted: {out}"
    );
    assert_eq!(out["hostErrors"][0], receipt, "genuine receipt lost: {out}");
    assert_eq!(out["hostErrorsMayHaveLanded"], true, "{out}");
}

#[test]
fn caught_host_errors_are_distinct_from_later_failure_or_success() {
    let mut p = Process::new();
    let safe = json!({"code":"permission_denied", "message":"nothing sent", "nextStep":"retry", "effectStarted":false});
    p.cell(
        "later",
        "try { await screen.listTabs() } catch (_) {} throw Error('later failure')",
        false,
        deadline(5000),
    );
    let call = p.next();
    p.send(json!({"t":"reply", "cellId":"later", "callId":call["callId"], "error":safe}));
    let out = p.next();
    assert_eq!(out["error"]["message"], "later failure", "{out}");
    assert_eq!(out["hostErrors"][0], safe, "{out}");
    assert_eq!(out["hostErrorsMayHaveLanded"], false, "{out}");
    let risky = json!({"code":"unknown_outcome", "safety":{"possibleCommit":true}});
    p.cell(
        "caught",
        "try { await screen.listTabs() } catch (_) {} return 123",
        false,
        deadline(5000),
    );
    let call = p.next();
    p.send(json!({"t":"reply", "cellId":"caught", "callId":call["callId"], "error":risky}));
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["hostErrors"][0], risky, "{out}");
    assert_eq!(out["hostErrorsMayHaveLanded"], true, "{out}");
    p.cell(
        "truncated",
        "try { await screen.listTabs() } catch (_) {} return 1",
        false,
        deadline(5000),
    );
    let call = p.next();
    p.send(
        json!({"t":"reply", "cellId":"truncated", "callId":call["callId"],
        "error":{"code":"unknown_outcome","effectStarted":true,"detail":"x".repeat(17000)}}),
    );
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["hostErrorsTruncated"], true, "{out}");
    assert_eq!(out["hostErrorsMayHaveLanded"], true, "{out}");
}

#[test]
fn guest_cannot_change_a_bound_target_reference() {
    let mut p = Process::new();
    p.cell("binding", "const app = await screen.app(); try { app.targetRef.id = 'other' } catch (_) {} return await app.press('Enter')", false, deadline(5000));
    let bind = p.next();
    let reference = json!({"id":"original", "kind":"app", "environmentId":"env", "runId":"run", "turnId":"turn", "generation":1});
    p.send(json!({"t":"reply", "cellId":"binding", "callId":bind["callId"], "result":{"v":{"targetRef":reference}}}));
    let call = p.next();
    assert_eq!(call["method"], "press_key", "{call}");
    assert_eq!(call["targetRef"]["id"], "original", "{call}");
    p.reply("binding", call["callId"].as_u64().unwrap());
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
}

#[test]
fn target_reference_is_forwarded_with_call_arguments() {
    let mut p = Process::new();
    p.cell(
        "target",
        "const tab = await screen.tab(); return await tab.status()",
        false,
        deadline(5000),
    );
    let call = p.next();
    assert_eq!(call["method"], "select_tab", "{call}");
    let reference = json!({"id":"tab-1", "kind":"tab", "environmentId":"env", "runId":"run", "turnId":"turn", "generation":1});
    p.send(json!({"t":"reply", "cellId":"target", "callId":call["callId"], "result":{"v":{"targetRef":reference}}}));
    let call = p.next();
    assert_eq!(call["method"], "tab_status", "{call}");
    assert_eq!(call["targetRef"], reference, "{call}");
    assert_eq!(call["args"][0]["targetRef"], reference, "{call}");
    p.reply("target", call["callId"].as_u64().unwrap());
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
}

#[test]
fn low_level_binding_references_are_usable_but_copies_are_refused() {
    for method in ["bind_app", "select_tab"] {
        let mut p = Process::new();
        let code = format!(
            "const b = await screen.{method}({{}}); let refused = 0; for (const targetRef of [{{...b.targetRef}}, {{id:'fake',generation:1}}]) {{ try {{ await screen.get_window_state({{targetRef}}) }} catch (_) {{ refused++ }} }} await screen.get_window_state({{targetRef:b.targetRef}}); return refused"
        );
        p.cell("low", &code, false, deadline(5000));
        let bind = p.next();
        assert_eq!(bind["method"], method, "{bind}");
        let reference = json!({"id":"original", "kind":"app", "environmentId":"env", "runId":"run", "turnId":"turn", "generation":1});
        p.send(json!({"t":"reply", "cellId":"low", "callId":bind["callId"], "result":{"v":{"targetRef":reference}}}));
        let call = p.next();
        assert_eq!(call["method"], "get_window_state", "{call}");
        assert_eq!(call["targetRef"], reference, "{call}");
        p.reply("low", call["callId"].as_u64().unwrap());
        let out = p.next();
        assert_eq!(out["value"], 2, "{out}");
    }
}

#[test]
fn host_results_and_errors_have_guest_prototypes() {
    let mut p = Process::new();
    p.cell("realm", "const promise = screen.listTabs(); const a = await promise; let error; try { await screen.listTabs() } catch (e) { error = e } return [promise instanceof Promise, a instanceof Array, a[0] instanceof Object, a.map(x => x.id).join(',') === 'tab', error instanceof Error, error.name, error.message, error.code, error.detail instanceof Object, error.detail.items instanceof Array]", false, deadline(5000));
    let call = p.next();
    p.send(json!({"t":"reply", "cellId":"realm", "callId":call["callId"], "result":{"v":[{"id":"tab"}]}}));
    let call = p.next();
    p.send(json!({"t":"reply", "cellId":"realm", "callId":call["callId"], "error":{"code":"denied", "message":"no access", "effectStarted":false,"detail":{"items":[1]}}}));
    let out = p.next();
    assert_eq!(
        out["value"],
        json!([
            true,
            true,
            true,
            true,
            true,
            "ScreenError",
            "no access",
            "denied",
            true,
            true
        ]),
        "{out}"
    );
}

#[test]
fn batch_group_uses_one_pending_place_and_is_admitted_whole() {
    let mut p = Process::new();
    p.cell("batch", "const app = await screen.app(); await Promise.all(Array.from({length:5}, () => app.press('Enter'))); return 7", false, deadline(5000));
    let bind = p.next();
    assert_eq!(bind["method"], "bind_app", "{bind}");
    let reference = json!({"id":"app-1", "kind":"app", "environmentId":"env", "runId":"run", "turnId":"turn", "generation":1});
    p.send(json!({"t":"reply", "cellId":"batch", "callId":bind["callId"], "result":{"v":{"targetRef":reference}}}));
    let mut ids = Vec::new();
    for index in 0..5 {
        let call = p.next();
        assert_eq!(call["t"], "call", "{call}");
        assert_eq!(call["method"], "press_key", "{call}");
        assert_eq!(call["args"][0]["batch"]["index"], index, "{call}");
        ids.push(call["callId"].as_u64().unwrap());
    }
    for id in ids {
        p.reply("batch", id);
    }
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], 7, "{out}");
}

#[test]
fn batch_that_would_cross_call_limit_is_not_partially_dispatched() {
    let mut p = Process::new();
    p.cell("batch-limit", "const app = await screen.app(); for (let i=0;i<62;i++) await screen.listTabs(); return await Promise.allSettled([app.press('Enter'), app.press('Enter')])", false, deadline(5000));
    let bind = p.next();
    let reference = json!({"id":"app-1", "kind":"app", "environmentId":"env", "runId":"run", "turnId":"turn", "generation":1});
    p.send(json!({"t":"reply", "cellId":"batch-limit", "callId":bind["callId"], "result":{"v":{"targetRef":reference}}}));
    for _ in 0..62 {
        let call = p.next();
        assert_eq!(call["method"], "list_tabs", "{call}");
        p.reply("batch-limit", call["callId"].as_u64().unwrap());
    }
    let out = p.next();
    assert_eq!(out["t"], "result", "batch was partially dispatched: {out}");
    assert_eq!(out["value"][0]["status"], "rejected", "{out}");
    assert_eq!(out["value"][1]["status"], "rejected", "{out}");
}

#[test]
fn unanswered_host_call_reaches_deadline() {
    let mut p = Process::new();
    p.cell(
        "timeout",
        "return await screen.listTabs()",
        false,
        deadline(500),
    );
    let call = p.next();
    assert_eq!(call["t"], "call", "{call}");
    let out = p.next();
    assert_eq!(out["status"], "deadline", "{out}");
    assert!(
        out["unawaitedCallIds"]
            .as_array()
            .unwrap()
            .contains(&call["callId"])
    );
}

#[cfg(target_os = "linux")]
#[test]
fn blocked_host_output_does_not_outlive_cell_deadline() {
    use std::os::fd::AsRawFd;
    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut child = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_goat2-screen-cell"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let stdout = child.0.stdout.take().unwrap();
    assert!(unsafe { libc::fcntl(stdout.as_raw_fd(), libc::F_SETPIPE_SZ, 4096) } > 0);
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut output = BufReader::new(stdout);
        let mut hello = String::new();
        let read = output.read_line(&mut hello);
        let _ = tx.send((read, hello, output));
    });
    let (read, hello, mut output) = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("child hello");
    read.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&hello).unwrap()["t"], "hello");
    let mut input = child.0.stdin.take().unwrap();
    writeln!(input, "{}", json!({"t":"boot","version":1})).unwrap();
    input.flush().unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    thread::spawn(move || {
        let mut ready = String::new();
        let read = output.read_line(&mut ready);
        let _ = ready_tx.send((read, ready, output));
    });
    let (read, ready, mut output) = ready_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("child ready");
    read.unwrap();
    let ready: Value = serde_json::from_str(&ready).unwrap();
    assert_eq!(ready["t"], "ready", "{ready}");
    assert_eq!(ready["version"], 1);
    writeln!(input, "{}", json!({"t":"cell","runId":"r","turnId":"t","cellId":"blocked",
        "code":"return await Promise.all([screen.openTab({url:'x'.repeat(40000)}), screen.openTab({url:'y'.repeat(40000)})])", "deadlineMs":deadline(500),"limits":{}})).unwrap();
    input.flush().unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(10);
    let result = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break Some(status);
        }
        if std::time::Instant::now() >= end {
            break None;
        }
        thread::sleep(Duration::from_millis(10));
    };
    if result.is_none() {
        let _ = child.0.kill();
        let _ = child.0.wait();
    }
    let mut evidence = String::new();
    let _ = output.read_line(&mut evidence);
    assert!(
        result.is_some_and(|status| !status.success()),
        "child blocked on host output beyond its deadline; output prefix: {}",
        &evidence[..evidence.len().min(300)]
    );
}

#[test]
fn screen_cursor_state_and_set_enabled_validate_args_and_return_frozen_guest_objects() {
    let mut p = Process::new();
    p.cell(
        "cursor-api",
        r#"
        const checks = {
            frozenApi: Object.isFrozen(screen.cursor),
            guestApi: screen.cursor instanceof Object,
            invalid: [],
        };
        const badCalls = [
            () => screen.cursor.state('extra'),
            () => screen.cursor.state(123),
            () => screen.cursor.setEnabled(),
            () => screen.cursor.setEnabled(null),
            () => screen.cursor.setEnabled(undefined),
            () => screen.cursor.setEnabled('true'),
            () => screen.cursor.setEnabled(1),
            () => screen.cursor.setEnabled({ enabled: true }),
            () => screen.cursor.setEnabled(true, false),
        ];
        for (const fn of badCalls) {
            try {
                await fn();
                checks.invalid.push(false);
            } catch (e) {
                checks.invalid.push(e.code === 'invalid_argument' && e.nothingSent === true);
            }
        }
        const initial = await screen.cursor.state();
        checks.initialFrozen = Object.isFrozen(initial);
        checks.initialGuest = initial instanceof Object;
        checks.initial = initial;

        const disabled = await screen.cursor.setEnabled(false);
        checks.disabledFrozen = Object.isFrozen(disabled);
        checks.disabled = disabled;

        const reenabled = await screen.cursor.setEnabled(true);
        checks.reenabledFrozen = Object.isFrozen(reenabled);
        checks.reenabled = reenabled;
        return checks;
        "#,
        false,
        deadline(5000),
    );

    let call1 = p.next();
    assert_eq!(call1["t"], "call", "{call1}");
    assert_eq!(call1["method"], "cursor_state", "{call1}");
    assert_eq!(call1["args"], json!([{}]), "{call1}");
    p.send(json!({
        "t": "reply",
        "cellId": "cursor-api",
        "callId": call1["callId"],
        "result": {"v": {"enabled": true, "visible": false}}
    }));

    let call2 = p.next();
    assert_eq!(call2["t"], "call", "{call2}");
    assert_eq!(call2["method"], "cursor_set_enabled", "{call2}");
    assert_eq!(call2["args"], json!([{"enabled": false}]), "{call2}");
    p.send(json!({
        "t": "reply",
        "cellId": "cursor-api",
        "callId": call2["callId"],
        "result": {"v": {"enabled": false, "visible": false}}
    }));

    let call3 = p.next();
    assert_eq!(call3["t"], "call", "{call3}");
    assert_eq!(call3["method"], "cursor_set_enabled", "{call3}");
    assert_eq!(call3["args"], json!([{"enabled": true}]), "{call3}");
    p.send(json!({
        "t": "reply",
        "cellId": "cursor-api",
        "callId": call3["callId"],
        "result": {"v": {"enabled": true, "visible": true}}
    }));

    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({
            "frozenApi": true,
            "guestApi": true,
            "invalid": [true, true, true, true, true, true, true, true, true],
            "initialFrozen": true,
            "initialGuest": true,
            "initial": {"enabled": true, "visible": false},
            "disabledFrozen": true,
            "disabled": {"enabled": false, "visible": false},
            "reenabledFrozen": true,
            "reenabled": {"enabled": true, "visible": true},
        })
    );
}

#[test]
fn app_press_forwards_destructive_approval_and_rejects_non_boolean() {
    let mut p = Process::new();
    p.cell(
        "destructive",
        "const app = await screen.app(); return await app.press('cmd+q', {destructive:true})",
        false,
        deadline(5000),
    );
    let bind = p.next();
    let reference = json!({"id":"original", "kind":"app", "environmentId":"env", "runId":"run", "turnId":"turn", "generation":1});
    p.send(json!({"t":"reply", "cellId":"destructive", "callId":bind["callId"], "result":{"v":{"targetRef":reference}}}));
    let call = p.next();
    assert_eq!(call["method"], "press_key", "{call}");
    assert_eq!(call["args"][0]["destructive"], true, "{call}");
    p.reply("destructive", call["callId"].as_u64().unwrap());
    assert_eq!(p.next()["status"], "completed");
    p.cell(
        "bad-destructive",
        "const app = await screen.app(); return await app.press('cmd+q', {destructive:'yes'})",
        false,
        deadline(5000),
    );
    let bind = p.next();
    p.send(json!({"t":"reply", "cellId":"bad-destructive", "callId":bind["callId"], "result":{"v":{"targetRef":reference}}}));
    let out = p.next();
    assert_eq!(out["status"], "failed", "{out}");
    assert!(
        out["error"]["message"]
            .as_str()
            .unwrap()
            .contains("destructive"),
        "{out}"
    );
}

const SHEET_TARGET: &str = r#"{"id":"t1","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1}"#;

fn answer(p: &mut Process, method: &str, value: Value) -> Value {
    let call = p.next();
    assert_eq!(call["method"], method, "{call}");
    p.send(
        json!({"t":"reply","cellId":call["cellId"],"callId":call["callId"],"result":{"v":value}}),
    );
    call
}

#[test]
fn a_contact_sheet_names_the_cells_screenshots_with_their_labels() {
    let target: Value = serde_json::from_str(SHEET_TARGET).unwrap();
    for (captures, labels) in [
        ("[a, b]", [None, None]),
        (
            "[{ shot: a, label: 'small' }, { shot: b }]",
            [Some("small"), None],
        ),
        ("{ small: a, wide: b }", [Some("small"), Some("wide")]),
    ] {
        let mut p = Process::new();
        p.cell(
            "sheet",
            &format!("const tab = await screen.tab(); const a = await tab.screenshot(); const b = await tab.screenshot(); return await screen.contactSheet({captures}, {{ columns: 2 }})"),
            false,
            deadline(5000),
        );
        answer(&mut p, "select_tab", json!({"targetRef": target}));
        for name in ["img_a", "img_b"] {
            answer(
                &mut p,
                "screenshot",
                json!({"imageRef": name, "observationId": "o", "regionId": name}),
            );
        }
        let call = answer(
            &mut p,
            "contact_sheet",
            json!({"imageRef": "img_s", "clickable": false}),
        );
        let wanted: Vec<Value> = ["img_a", "img_b"]
            .iter()
            .zip(labels)
            .map(|(name, label)| match label {
                Some(label) => json!({"imageRef": name, "label": label}),
                None => json!({"imageRef": name}),
            })
            .collect();
        assert_eq!(call["args"], json!([{"columns": 2, "captures": wanted}]));
        let out = p.next();
        assert_eq!(out["status"], "completed", "{out}");
        assert_eq!(out["value"]["imageRef"], "img_s");
    }
}

#[test]
fn a_repeated_screenshot_reads_as_one_line_and_its_points_still_work() {
    let target: Value = serde_json::from_str(SHEET_TARGET).unwrap();
    let mut p = Process::new();
    p.cell(
        "same",
        "const tab = await screen.tab(); const shot = await tab.screenshot({ dedupe: true }); screen.emitImage(shot); await tab.click([5, 6]); let sheet; try { await screen.contactSheet([shot]) } catch (e) { sheet = e.code } return { shot, sheet }",
        false,
        deadline(5000),
    );
    answer(&mut p, "select_tab", json!({"targetRef": target}));
    let shot = answer(
        &mut p,
        "screenshot",
        json!({"unchanged": "unchanged (hash=h1)", "hash": "h1", "observationId": "o", "regionId": "r9", "width": 10, "height": 10}),
    );
    assert_eq!(shot["args"][0]["dedupe"], true);
    let click = answer(&mut p, "click", json!({}));
    assert_eq!(click["args"][0]["point"]["regionId"], "r9", "{click}");
    assert_eq!(click["args"][0]["point"]["x"], 5);
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({"shot": {"unchanged": "unchanged (hash=h1)"}, "sheet": "invalid_argument"})
    );
}

#[test]
fn a_long_console_ends_with_its_last_line_and_carries_every_line_for_the_host() {
    let mut p = Process::new();
    p.cell(
        "log",
        "for (let n = 0; n < 200; n++) console.log('line ' + n); return 1",
        false,
        deadline(5000),
    );
    let out = p.next();
    let shown = out["console"].as_array().unwrap();
    assert_eq!(shown[0], "line 0", "{out}");
    assert_eq!(shown[shown.len() - 1], "line 199");
    assert_eq!(out["consoleTruncated"], true);
    assert_eq!(out["consoleAll"].as_array().unwrap().len(), 200);
}

#[test]
fn a_picture_from_before_the_page_could_move_is_refused_in_every_call_shape() {
    let target: Value = serde_json::from_str(SHEET_TARGET).unwrap();
    let mut p = Process::new();
    p.cell(
        "old",
        "const tab = await screen.tab(); const code = async (send) => { try { await send(); return 'sent' } catch (e) { return e.code } }; \
         const a = await tab.screenshot(); await tab.scroll({ x: 1, y: 1, deltaY: 50 }); const b = await tab.screenshot(); \
         const old = { observationId: a.observationId, regionId: a.regionId, x: 5, y: 6 }; \
         const out = [await code(() => tab.batch([{ method: 'click', args: { point: old } }])), \
           await code(() => tab.click({ x: 5, y: 6, coordinateSpace: 'screenshot', regionId: a.regionId })), \
           await code(() => tab.click({ x: 5, y: 6, coordinateSpace: 'screenshot', regionId: b.regionId })), \
           await code(() => tab.click({ x: 5, y: 6, observationId: a.observationId, regionId: a.regionId })), \
           await code(() => tab.click({ x: 7, y: 8, observationId: b.observationId, regionId: b.regionId }))]; \
         await tab.emulate({ offline: true, latencyMs: 20 }); out.push(await code(() => tab.click([5, 6]))); \
         await tab.setViewport(390, 844); out.push(await code(() => tab.click([5, 6]))); return out",
        false,
        deadline(5000),
    );
    answer(&mut p, "select_tab", json!({"targetRef": target}));
    answer(
        &mut p,
        "screenshot",
        json!({"imageRef": "i1", "observationId": "o1", "regionId": "r1"}),
    );
    answer(&mut p, "scroll", json!({}));
    answer(
        &mut p,
        "screenshot",
        json!({"imageRef": "i2", "observationId": "o2", "regionId": "r2"}),
    );
    let click = answer(&mut p, "click", json!({}));
    assert!(click.to_string().contains("\"r2\""), "{click}");
    // Without a coordinateSpace, naming the picture is enough: these are its pixels.
    let named = answer(&mut p, "click", json!({})).to_string();
    assert!(
        named.contains("\"coordinateSpace\":\"screenshot\"") && named.contains("\"r2\""),
        "{named}"
    );
    answer(&mut p, "tab_emulate", json!({}));
    let click = answer(&mut p, "click", json!({}));
    assert!(click.to_string().contains("\"r2\""), "{click}");
    answer(&mut p, "tab_emulate", json!({}));
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!([
            "stale_reference",
            "stale_reference",
            "sent",
            "stale_reference",
            "sent",
            "sent",
            "stale_reference"
        ])
    );
}

#[test]
fn an_unchanged_app_screenshot_names_the_earlier_picture_and_its_points_still_work() {
    let reference = json!({"id":"app-1", "kind":"app", "environmentId":"env", "runId":"run", "turnId":"turn", "generation":1});
    let mut p = Process::new();
    p.cell(
        "same",
        "const app = await screen.app(); const first = await app.screenshot(); \
         const shot = await app.screenshot({ skipUnchanged: true }); screen.emitImage(shot); \
         await app.click([5, 6]); \
         let tab; try { const t = await screen.tab(); await t.screenshot({ skipUnchanged: true }) } catch (e) { tab = e.code } \
         return { shot, tab }",
        false,
        deadline(5000),
    );
    answer(&mut p, "bind_app", json!({"targetRef": reference}));
    answer(
        &mut p,
        "screenshot",
        json!({"imageRef": "img_1", "observationId": "o1", "regionId": "r1", "pixelWidth": 10, "pixelHeight": 10}),
    );
    let second = answer(
        &mut p,
        "screenshot",
        json!({"unchanged": true, "unchangedFromImageRef": "img_1", "hint": "h", "observationId": "o2", "regionId": "r2", "pixelWidth": 10, "pixelHeight": 10}),
    );
    assert_eq!(second["args"][0]["skipUnchanged"], true, "{second}");
    let click = answer(&mut p, "click", json!({"ok": true}));
    assert!(click["args"].to_string().contains("\"r2\""), "{click}");
    let target: Value = serde_json::from_str(SHEET_TARGET).unwrap();
    answer(&mut p, "select_tab", json!({"targetRef": target}));
    let out = p.next();
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({"shot": {"unchanged": true, "unchangedFromImageRef": "img_1", "hint": "h"}, "tab": "invalid_argument"}),
        "a tab has dedupe instead"
    );
    // Showing the unchanged one attaches the picture it is the same as.
    assert_eq!(out["emittedImageRefs"], json!(["img_1"]), "{out}");
}

#[test]
fn a_phone_observation_takes_skip_unchanged_only_with_a_screenshot() {
    let reference = json!({"id":"phone-1", "kind":"phone", "environmentId":"env", "runId":"run", "turnId":"turn", "generation":1});
    let mut p = Process::new();
    p.cell(
        "phone",
        "const phone = await screen.phone(); const refused = []; \
         for (const o of [{ skipUnchanged: true }, { screenshot: true, skipUnchanged: 1 }]) { try { await phone.observe(o) } catch (e) { refused.push(e.code) } } \
         const obs = await phone.observe({ screenshot: true, skipUnchanged: true }); screen.emitImage(obs); \
         return { refused, unchanged: obs.unchanged, from: obs.unchangedFromImageRef, ref: typeof obs.ref(1) }",
        false,
        deadline(5000),
    );
    answer(
        &mut p,
        "phone_bind",
        json!({"deviceId": "d", "targetRef": reference}),
    );
    let observed = answer(
        &mut p,
        "phone_observe",
        json!({"snapshotId": "s1", "unchanged": true, "unchangedFromImageRef": "img_1", "imageIncluded": false, "elements": [{"elementRef": {"refId": "@e1", "snapshotId": "s1"}}]}),
    );
    assert_eq!(observed["args"][0]["skipUnchanged"], true, "{observed}");
    let out = p.next();
    assert_eq!(
        out["value"],
        json!({"refused": ["invalid_argument", "invalid_argument"], "unchanged": true, "from": "img_1", "ref": "object"}),
        "{out}"
    );
    assert_eq!(out["emittedImageRefs"], json!(["img_1"]), "{out}");
}
