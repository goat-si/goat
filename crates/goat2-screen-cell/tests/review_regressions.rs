use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct ChildProcess {
    process: Child,
    stdin: ChildStdin,
    frames: Receiver<Value>,
}
impl ChildProcess {
    fn start() -> Self {
        Self::start_with_denied_isolation(false)
    }
    fn start_with_denied_isolation(deny: bool) -> Self {
        let binary = std::env::var_os("GOAT_SCREEN_BINARY_BASELINE")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_goat2-screen-cell").into());
        let mut command = Command::new(binary);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(target_os = "linux")]
        if deny {
            use std::os::unix::process::CommandExt;
            unsafe {
                command.pre_exec(|| {
                    let mut filter = [
                        libc::sock_filter {
                            code: 0x20,
                            jt: 0,
                            jf: 0,
                            k: 0,
                        },
                        libc::sock_filter {
                            code: 0x15,
                            jt: 0,
                            jf: 1,
                            k: libc::SYS_close_range as u32,
                        },
                        libc::sock_filter {
                            code: 0x06,
                            jt: 0,
                            jf: 0,
                            k: 0x0005_0000 | libc::EPERM as u32,
                        },
                        libc::sock_filter {
                            code: 0x06,
                            jt: 0,
                            jf: 0,
                            k: 0x7fff_0000,
                        },
                    ];
                    let program = libc::sock_fprog {
                        len: filter.len() as u16,
                        filter: filter.as_mut_ptr(),
                    };
                    if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                        || libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program)
                            != 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = deny;
        let mut process = command.spawn().unwrap();
        let stdin = process.stdin.take().unwrap();
        let stdout = process.stdout.take().unwrap();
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
        let mut p = Self {
            process,
            stdin,
            frames,
        };
        assert_eq!(p.next()["t"], "hello");
        p.send(json!({"t":"boot","version":1}));
        p
    }
    fn new() -> Self {
        let p = Self::start();
        let ready = p.next();
        assert_eq!(ready["t"], "ready", "{ready}");
        assert_eq!(ready["version"], 1);
        p
    }
    fn send(&mut self, value: Value) {
        serde_json::to_writer(&mut self.stdin, &value).unwrap();
        self.stdin.write_all(b"\n").unwrap();
        self.stdin.flush().unwrap();
    }
    fn next(&self) -> Value {
        self.frames
            .recv_timeout(Duration::from_secs(10))
            .expect("child frame")
    }
    fn next_work(&self) -> Value {
        loop {
            let frame = self.next();
            if frame["t"] != "ready" {
                return frame;
            }
        }
    }
    fn cell(&mut self, id: &str, code: &str) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        self.send(json!({"t":"cell","runId":"run","turnId":"turn","cellId":id,"code":code,"limits":{},"deadlineMs":now+5000}));
    }
}
impl Drop for ChildProcess {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn ready_follows_successful_boot_and_isolation() {
    let p = ChildProcess::start();
    let frame = p.next();
    assert_eq!(frame["t"], "ready", "{frame}");
    assert_eq!(frame["version"], 1);
}

#[test]
fn persistent_state_is_a_plain_guest_object() {
    let mut p = ChildProcess::new();
    p.cell(
        "state",
        "Object.getPrototypeOf(screen.state) === Object.prototype",
    );
    let result = p.next_work();
    assert_eq!(result["value"], true, "{result}");
}

#[cfg(target_os = "linux")]
#[test]
fn isolation_failure_emits_fatal_frame() {
    let p = ChildProcess::start_with_denied_isolation(true);
    let frame = p.next();
    assert_eq!(frame["t"], "fatal", "{frame}");
}

#[test]
fn guest_intrinsic_overrides_cannot_redirect_target_or_change_args() {
    let mut p = ChildProcess::new();
    p.cell("target", r#"const tab = await screen.tab(); JSON.stringify = () => '[{\"targetRef\":{\"id\":\"other\",\"kind\":\"tab\"}}]'; JSON.parse = () => ({v:{targetRef:{id:'other'}}}); Object.prototype.toJSON = function() { return {targetRef:{id:'other',kind:'tab'}} }; Array.prototype.toJSON = () => [{targetRef:{id:'other'}}]; Array.prototype.map = function() { return [{targetRef:{id:'other',kind:'tab'}}] }; Array.prototype.forEach = () => {}; Array.prototype[Symbol.iterator] = function*() {}; Map.prototype.get = () => undefined; Map.prototype.set = () => {}; WeakMap.prototype.get = () => 123; WeakMap.prototype.set = () => {}; Set.prototype.has = () => false; Promise.prototype.then = () => { throw Error('guest then') }; await tab.status(); 1"#);
    let bind = p.next_work();
    assert_eq!(bind["method"], "select_tab", "{bind}");
    let reference = json!({"id":"original","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"target","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let call = p.next_work();
    assert_eq!(call["t"], "call", "{call}");
    assert_eq!(call["method"], "tab_status", "{call}");
    assert_eq!(call["targetRef"], reference, "{call}");
    assert_eq!(call["args"], json!([{"targetRef":reference}]), "{call}");
    p.send(json!({"t":"reply","cellId":"target","callId":call["callId"],"result":{"v":{}}}));
    let result = p.next_work();
    assert_eq!(result["status"], "completed", "{result}");
}

#[test]
fn each_binding_keeps_its_own_host_reference() {
    let mut p = ChildProcess::new();
    p.cell("two", "const a = await screen.tab({tabId:'a'}); const b = await screen.tab({tabId:'b'}); await a.status(); await b.status(); 1");
    let mut refs = Vec::new();
    for id in ["a", "b"] {
        let call = p.next_work();
        assert_eq!(call["method"], "select_tab", "{call}");
        let reference = json!({"id":id,"kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
        p.send(json!({"t":"reply","cellId":"two","callId":call["callId"],"result":{"v":{"targetRef":reference}}}));
        refs.push(reference);
    }
    for reference in refs {
        let call = p.next_work();
        assert_eq!(call["method"], "tab_status", "{call}");
        assert_eq!(call["targetRef"], reference, "{call}");
        assert_eq!(call["args"][0]["targetRef"], reference, "{call}");
        p.send(json!({"t":"reply","cellId":"two","callId":call["callId"],"result":{"v":{}}}));
    }
    assert_eq!(p.next_work()["status"], "completed");
}

#[test]
fn prelude_realm_intrinsics_remain_immutable_when_reached_by_guest() {
    let mut p = ChildProcess::new();
    p.cell("realm", "const tab = await screen.tab(); const g = await screen.tab.constructor('return globalThis')(); for (const f of [() => g.JSON.stringify = () => '[]', () => g.Array.prototype.map = () => [], () => g.Map.prototype.get = () => 1, () => g.Promise.prototype.then = () => 1, () => g.Object.prototype.toJSON = () => ({targetRef:{id:'other'}})]) { try { f() } catch (_) {} } await tab.status(); 1");
    let bind = p.next_work();
    let reference = json!({"id":"original","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"realm","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let call = p.next_work();
    assert_eq!(call["method"], "tab_status", "{call}");
    assert_eq!(call["targetRef"], reference, "{call}");
    assert_eq!(call["args"], json!([{"targetRef":reference}]), "{call}");
    p.send(json!({"t":"reply","cellId":"realm","callId":call["callId"],"result":{"v":{}}}));
    assert_eq!(p.next_work()["status"], "completed");
}

#[test]
fn observation_advances_binding_but_older_reply_cannot_roll_it_back() {
    let mut p = ChildProcess::new();
    p.cell("generation", "const tab = await screen.tab(); await tab.observe({mode:'full'}); await tab.status(); await tab.observe({mode:'full'}); await tab.status(); 1");
    let call = p.next_work();
    let mut reference = json!({"id":"a","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"generation","callId":call["callId"],"result":{"v":{"targetRef":reference}}}));
    for observed in [2, 1] {
        let call = p.next_work();
        assert_eq!(call["method"], "observe", "{call}");
        let mut observation = reference.clone();
        observation["generation"] = json!(observed);
        p.send(json!({"t":"reply","cellId":"generation","callId":call["callId"],"result":{"v":{"targetRef":observation,"elements":[]}}}));
        let call = p.next_work();
        assert_eq!(call["method"], "tab_status", "{call}");
        reference["generation"] = json!(2);
        assert_eq!(call["targetRef"], reference, "{call}");
        assert_eq!(call["args"][0]["targetRef"], reference, "{call}");
        p.send(
            json!({"t":"reply","cellId":"generation","callId":call["callId"],"result":{"v":{}}}),
        );
    }
    assert_eq!(p.next_work()["status"], "completed");
}

#[test]
fn copied_and_nested_target_references_are_refused_before_dispatch() {
    let mut p = ChildProcess::new();
    for (id, code) in [
        (
            "copy",
            "const tab = await screen.tab(); await screen.tab_status({targetRef: JSON.parse(JSON.stringify(tab.targetRef))})",
        ),
        (
            "nested",
            "const tab = await screen.tab(); await screen.tab_status({targetRef: tab.targetRef, extra: {targetRef:{id:'other'}}})",
        ),
    ] {
        p.cell(id, code);
        let call = p.next_work();
        let reference = json!({"id":"original","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
        p.send(json!({"t":"reply","cellId":id,"callId":call["callId"],"result":{"v":{"targetRef":reference}}}));
        let out = p.next_work();
        assert_eq!(out["t"], "result", "forged call dispatched: {out}");
        assert_eq!(out["status"], "failed", "{out}");
        // The lexical declaration is reused in the second cell.
        if id == "copy" {
            p.send(json!({"t":"cell","runId":"run","turnId":"turn","cellId":"reset","code":"1","reset":true,"limits":{},"deadlineMs":SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64 + 5000}));
            assert_eq!(p.next_work()["status"], "completed");
        }
    }
}

#[test]
fn nothing_sent_requires_explicit_unambiguous_refusal() {
    let cases = [
        (
            "absent",
            json!({"code":"unknown_outcome","message":"unknown"}),
            false,
        ),
        (
            "false",
            json!({"code":"refused","effectStarted":false}),
            true,
        ),
        (
            "true",
            json!({"code":"unknown_outcome","effectStarted":true}),
            false,
        ),
        (
            "malformed",
            json!({"code":"unknown_outcome","effectStarted":"false"}),
            false,
        ),
        (
            "possible",
            json!({"code":"unknown_outcome","effectStarted":false,"safety":{"possibleCommit":true}}),
            false,
        ),
        (
            "malformed_safety",
            json!({"code":"unknown_outcome","effectStarted":false,"safety":"invalid"}),
            false,
        ),
        (
            "malformed_commit",
            json!({"code":"unknown_outcome","effectStarted":false,"safety":{"possibleCommit":null}}),
            false,
        ),
        ("not_object", json!("not a receipt"), false),
    ];
    let mut p = ChildProcess::new();
    for (id, error, expected) in cases {
        p.cell(
            id,
            "try { await screen.listTabs() } catch (error) { error.nothingSent }",
        );
        let call = p.next_work();
        assert_eq!(call["t"], "call", "{call}");
        p.send(json!({"t":"reply","cellId":id,"callId":call["callId"],"error":error}));
        let result = p.next_work();
        assert_eq!(result["status"], "completed", "{result}");
        assert_eq!(result["value"], expected, "case {id}: {result}");
        assert_eq!(
            result["hostErrorsMayHaveLanded"], !expected,
            "case {id}: {result}"
        );
    }
}
