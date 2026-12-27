//! On Windows the cell runs only inside the AppContainer and Job Object that goat2-host-screen
//! creates for it, and a bare binary refuses at boot (`TokenIsAppContainer`); see
//! `windows_bare_cell_refuses_to_run_outside_the_host_sandbox` in tests/isolation.rs. On Windows
//! the sandboxed cell is driven end to end by goat2-host-screen's win_sandbox tests.
#![cfg(not(windows))]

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
fn multistep_inputs_validate_before_the_preliminary_click() {
    let mut p = ChildProcess::new();
    p.cell("multi-invalid", r#"return await (async () => {
      const tab = await screen.tab();
      for (const attempt of [
        () => tab.press('bogus+Enter','button'), () => tab.press(42,'button'), () => tab.press('Enter','button',{verify:'yes'}),
        () => tab.fillLogin(null,'button'), () => tab.fillCard('', 'button'),
        () => tab.fillOneTimeCode({},'button'), () => tab.fillSecret('button', null),
        () => tab.press('x'.repeat(70000),'button'), () => tab.fillLogin('x'.repeat(70000),'button')
      ]) {
        try { await attempt(); return false; } catch (e) { if (e.code !== 'invalid_argument' || e.nothingSent !== true) return false; }
      }
      return true;
    })()"#);
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"multi-invalid","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let result = p.next_work();
    assert_eq!(result["t"], "result", "unexpected frame: {result}");
    assert_eq!(result["value"], true, "{result}");
}

#[test]
fn implicit_observation_input_options_validate_before_read() {
    let mut p = ChildProcess::new();
    p.cell("implicit-invalid", r#"return await (async () => {
      const app = await screen.app();
      for (const attempt of [() => app.press('bad+Enter','Apply'), () => app.type(null,'Apply'),
        () => app.type('x','Apply',{send:'yes'}), () => app.scroll('Apply','sideways'),
        () => app.setValue('Apply',42), () => app.drag('Apply','Other',{verify:'yes'}),
        () => app.selectText('Apply','x',{occurrence:-1}), () => app.click('Apply',{verify:'yes'}),
        () => app.type('x'.repeat(70000),'Apply'), () => app.setValue('Apply','x'.repeat(70000))]) {
        try { await attempt(); return false; } catch (e) { if (e.code !== 'invalid_argument' || !e.nothingSent) return false; }
      }
      return true;
    })()"#);
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"implicit-invalid","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let result = p.next_work();
    assert_eq!(result["t"], "result", "unexpected frame: {result}");
    assert_eq!(result["value"], true, "{result}");
}

#[test]
fn preliminary_click_respects_remaining_call_and_argument_limits() {
    for (id, limits, code) in [
        (
            "remaining",
            json!({"callsPerCell":2}),
            "tab.press('Enter','button')",
        ),
        (
            "bytes",
            json!({"argBytes":256}),
            "tab.fillLogin('x'.repeat(300),'button')",
        ),
    ] {
        let mut p = ChildProcess::new();
        let source = format!(
            "const tab = await screen.tab(); try {{ await {code}; return false }} catch (e) {{ return e.code === 'invalid_argument' && e.nothingSent }}"
        );
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        p.send(json!({"t":"cell","runId":"run","turnId":"turn","cellId":id,"code":source,"limits":limits,"deadlineMs":now+5000}));
        let bind = p.next_work();
        assert_eq!(bind["method"], "select_tab", "{bind}");
        let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
        p.send(json!({"t":"reply","cellId":id,"callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
        let result = p.next_work();
        assert_eq!(result["t"], "result", "{id}: unexpected frame: {result}");
        assert_eq!(result["value"], true, "{id}: {result}");
    }
}

#[test]
fn multistep_inputs_report_prior_click_when_final_step_is_refused() {
    for (name, method, expression, observed) in [
        ("press", "press_key", "tab.press('Enter','button')", false),
        (
            "login",
            "tab_fill_login",
            "tab.fillLogin('secret','button')",
            false,
        ),
        (
            "card",
            "tab_fill_card",
            "tab.fillCard('secret','button')",
            false,
        ),
        (
            "code",
            "tab_fill_one_time_code",
            "tab.fillOneTimeCode('secret','button')",
            false,
        ),
        (
            "secret",
            "tab_fill_secret",
            "tab.fillSecret(1,'secret')",
            true,
        ),
    ] {
        let mut p = ChildProcess::new();
        let code = format!(
            r#"return await (async () => {{ const tab = await screen.tab(); {} try {{ await {expression}; return null; }} catch (e) {{ return {{code:e.code, nothingSent:e.nothingSent, detail:e.detail}}; }} }})()"#,
            if observed { "await tab.observe();" } else { "" }
        );
        p.cell(name, &code);
        let bind = p.next_work();
        let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
        p.send(json!({"t":"reply","cellId":name,"callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
        if observed {
            let observe = p.next_work();
            let element = json!({"targetId":"one","observationId":"obs","index":1});
            p.send(json!({"t":"reply","cellId":name,"callId":observe["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[{"index":1,"name":"button","role":"button","ref":element}]}}}));
        }
        let click = p.next_work();
        assert_eq!(click["method"], "click", "{name}: {click}");
        p.send(json!({"t":"reply","cellId":name,"callId":click["callId"],"result":{"v":{}}}));
        let final_call = p.next_work();
        assert_eq!(final_call["method"], method, "{name}: {final_call}");
        p.send(json!({"t":"reply","cellId":name,"callId":final_call["callId"],"error":{"code":"refused","message":"denied","effectStarted":false}}));
        let result = p.next_work();
        assert_eq!(result["value"]["nothingSent"], false, "{name}: {result}");
        assert_eq!(
            result["value"]["code"], "unknown_outcome",
            "{name}: {result}"
        );
        assert_eq!(
            result["value"]["detail"]["dispatchedCallIds"],
            json!([click["callId"], final_call["callId"]]),
            "{name}: {result}"
        );
    }
}

#[test]
fn implicit_observation_followed_by_input_failure_preserves_unsent_error_code() {
    // DF-407: implicit `ensureObserved()` is a read-only call and must NEVER wrap a subsequent
    // pre-dispatch refusal (`nothingSent: true`) into `unknown_outcome` (`nothingSent: false`).
    let mut p = ChildProcess::new();
    p.cell(
        "implicit-failure",
        "const app = await screen.app(); try { await app.click('Missing'); return false } catch (e) { return ({code:e.code,nothingSent:e.nothingSent}) }",
    );
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"implicit-failure","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let observe = p.next_work();
    assert_eq!(observe["method"], "get_accessibility_tree", "{observe}");
    p.send(json!({"t":"reply","cellId":"implicit-failure","callId":observe["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[]}}}));
    let result = p.next_work();
    assert_eq!(result["t"], "result", "unexpected input: {result}");
    assert_eq!(result["value"]["code"], "target_missing", "{result}");
    assert_eq!(result["value"]["nothingSent"], true, "{result}");

    // Also verify host-refused `unsupported` (`action: "raise"`) after implicit observe preserves `unsupported` + `nothingSent: true`.
    let reference2 = json!({"id":"two","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.cell(
        "implicit-raise-refusal",
        "const app = await screen.app(); try { await app.click({id:'_NS:441'}, {action:'raise'}); return false } catch (e) { return ({code:e.code,nothingSent:e.nothingSent}) }",
    );
    let bind2 = p.next_work();
    p.send(json!({"t":"reply","cellId":"implicit-raise-refusal","callId":bind2["callId"],"result":{"v":{"targetRef":reference2}}}));
    let obs2 = p.next_work();
    assert_eq!(obs2["method"], "get_accessibility_tree", "{obs2}");
    p.send(json!({"t":"reply","cellId":"implicit-raise-refusal","callId":obs2["callId"],"result":{"v":{"targetRef":reference2,"observationId":"obs-2","elements":[{"index":1,"id":"_NS:441","role":"AXWindow","name":"Doc","ref":{"id":"e1","targetId":"two","observationId":"obs-2","surfaceGeneration":1}}]}}}));
    let click = p.next_work();
    assert_eq!(click["method"], "click", "{click}");
    p.send(json!({"t":"reply","cellId":"implicit-raise-refusal","callId":click["callId"],"error":{"code":"unsupported","message":"raise refused","effectStarted":false}}));
    let res2 = p.next_work();
    assert_eq!(res2["t"], "result", "{res2}");
    assert_eq!(res2["value"]["code"], "unsupported", "{res2}");
    assert_eq!(res2["value"]["nothingSent"], true, "{res2}");
}

#[test]
fn uncaught_multistep_error_keeps_possible_effect_and_call_ids() {
    let mut p = ChildProcess::new();
    p.cell(
        "uncaught-multi",
        "const tab = await screen.tab(); return await tab.press('Enter','button')",
    );
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"uncaught-multi","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let click = p.next_work();
    p.send(
        json!({"t":"reply","cellId":"uncaught-multi","callId":click["callId"],"result":{"v":{}}}),
    );
    let press = p.next_work();
    p.send(json!({"t":"reply","cellId":"uncaught-multi","callId":press["callId"],"error":{"code":"refused","effectStarted":false}}));
    let result = p.next_work();
    assert_eq!(result["status"], "failed", "{result}");
    assert_eq!(result["error"]["code"], "unknown_outcome", "{result}");
    assert_eq!(result["error"]["nothingSent"], false, "{result}");
    assert_eq!(
        result["error"]["detail"]["dispatchedCallIds"],
        json!([click["callId"], press["callId"]]),
        "{result}"
    );
}

/// Review P1 (G30 r1): the same failure bound to a top-level const (still uninitialized when the
/// press throws) keeps its unknown_outcome receipt while the cell's bindings are saved.
#[test]
fn uncaught_error_bound_to_an_uninitialized_const_keeps_its_receipt() {
    let mut p = ChildProcess::new();
    p.cell(
        "uncaught-const",
        "const tab = await screen.tab(); const r = await tab.press('Enter','button'); return r",
    );
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"uncaught-const","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let click = p.next_work();
    p.send(
        json!({"t":"reply","cellId":"uncaught-const","callId":click["callId"],"result":{"v":{}}}),
    );
    let press = p.next_work();
    p.send(json!({"t":"reply","cellId":"uncaught-const","callId":press["callId"],"error":{"code":"refused","effectStarted":false}}));
    let result = p.next_work();
    assert_eq!(result["status"], "failed", "{result}");
    assert_eq!(result["error"]["code"], "unknown_outcome", "{result}");
    assert_eq!(result["error"]["nothingSent"], false, "{result}");
    assert_eq!(
        result["error"]["detail"]["dispatchedCallIds"],
        json!([click["callId"], press["callId"]]),
        "{result}"
    );
}

#[test]
fn screenshot_failure_after_observation_reports_both_calls() {
    let mut p = ChildProcess::new();
    p.cell("shot-fail", "const app = await screen.app(); try { await app.observe({screenshot:true}); return false } catch (e) { return ({code:e.code,nothingSent:e.nothingSent,detail:e.detail}) }");
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"shot-fail","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let observe = p.next_work();
    p.send(json!({"t":"reply","cellId":"shot-fail","callId":observe["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[]}}}));
    let screenshot = p.next_work();
    assert_eq!(screenshot["method"], "screenshot", "{screenshot}");
    p.send(json!({"t":"reply","cellId":"shot-fail","callId":screenshot["callId"],"error":{"code":"refused","effectStarted":false}}));
    let result = p.next_work();
    assert_eq!(result["value"]["code"], "unknown_outcome", "{result}");
    assert_eq!(result["value"]["nothingSent"], false, "{result}");
    assert_eq!(
        result["value"]["detail"]["dispatchedCallIds"],
        json!([observe["callId"], screenshot["callId"]])
    );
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
        "return Object.getPrototypeOf(screen.state) === Object.prototype",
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
    p.cell("target", r#"const tab = await screen.tab(); JSON.stringify = () => '[{\"targetRef\":{\"id\":\"other\",\"kind\":\"tab\"}}]'; JSON.parse = () => ({v:{targetRef:{id:'other'}}}); Object.prototype.toJSON = function() { return {targetRef:{id:'other',kind:'tab'}} }; Array.prototype.toJSON = () => [{targetRef:{id:'other'}}]; Array.prototype.map = function() { return [{targetRef:{id:'other',kind:'tab'}}] }; Array.prototype.forEach = () => {}; Array.prototype[Symbol.iterator] = function*() {}; Map.prototype.get = () => undefined; Map.prototype.set = () => {}; WeakMap.prototype.get = () => 123; WeakMap.prototype.set = () => {}; Set.prototype.has = () => false; Promise.prototype.then = () => { throw Error('guest then') }; await tab.status(); return 1"#);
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
    p.cell("two", "const a = await screen.tab({tabId:'a'}); const b = await screen.tab({tabId:'b'}); await a.status(); await b.status(); return 1");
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
    p.cell("realm", "const tab = await screen.tab(); const g = await screen.tab.constructor('return globalThis')(); for (const f of [() => g.JSON.stringify = () => '[]', () => g.Array.prototype.map = () => [], () => g.Map.prototype.get = () => 1, () => g.Promise.prototype.then = () => 1, () => g.Object.prototype.toJSON = () => ({targetRef:{id:'other'}})]) { try { f() } catch (_) {} } await tab.status(); return 1");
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
    p.cell("generation", "const tab = await screen.tab(); await tab.observe({mode:'full'}); await tab.status(); await tab.observe({mode:'full'}); await tab.status(); return 1");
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
            p.send(json!({"t":"cell","runId":"run","turnId":"turn","cellId":"reset","code":"return 1","reset":true,"limits":{},"deadlineMs":SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64 + 5000}));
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
            "try { await screen.listTabs() } catch (error) { return error.nothingSent }",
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

#[test]
fn valid_observed_targets_dispatch_one_input_each() {
    for kind in ["app", "tab"] {
        let mut p = ChildProcess::new();
        let code = format!(
            r#"return await (async () => {{
            const target = await screen.{kind}();
            const obs = await target.observe();
            await target.click(obs.ref(1));
            await target.click(1);
            await target.click({{name:'only'}});
            await target.click('{kind}' === 'tab' ? {{selector:'#only'}} : {{x:10,y:20}});
            return true;
        }})()"#
        );
        p.cell("valid-target", &code);
        let bind = p.next_work();
        let reference = json!({"id":"one","kind":kind,"environmentId":"env","runId":"run","turnId":"turn","generation":1});
        p.send(json!({"t":"reply","cellId":"valid-target","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
        let observation = p.next_work();
        let element = json!({"targetId":"one","observationId":"obs","index":1});
        p.send(json!({"t":"reply","cellId":"valid-target","callId":observation["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[{"index":1,"name":"only","role":"button","ref":element}]}}}));
        for _ in 0..4 {
            let input = p.next_work();
            assert_eq!(input["method"], "click", "{input}");
            p.send(json!({"t":"reply","cellId":"valid-target","callId":input["callId"],"result":{"v":{}}}));
        }
        let result = p.next_work();
        assert_eq!(result["t"], "result", "{result}");
        assert_eq!(result["value"], true, "{result}");
    }
}

#[test]
fn legacy_shaped_invalid_targets_never_read_or_send() {
    for kind in ["app", "tab"] {
        let mut p = ChildProcess::new();
        let code = format!(
            r#"return await (async () => {{
            const target = await screen.{kind}();
            const obs = await target.observe();
            const known = new Set(('observe click hover type press scroll setValue drag waitFor verify rightClick selectText selectOption findText pressKey typeText fillLogin fillOneTimeCode fillCard fillSecret upload dialog evaluate logs status read fetch claim keep goto navigate reload back forward close select screenshot menu launch getWindowState verifyState bringToFront endForeground readSiteNote writeSiteNote getByRole locator emulate network wsFrames analyze waitForFunction pdf exportHar route unroute getByText getByLabel getByPlaceholder getByTestId annotatedScreenshot setViewport clearStorage batch').split(' '));
            if (Object.keys(target).some((key) => typeof target[key] === 'function' && !known.has(key))) return false;
            for (const bad of [undefined, 0, {{mode:'bogus'}}, {{name:''}}, {{role:undefined}}, {{}}, true, false, [], '', null, Symbol('x'), () => 1, {{...obs.ref(1)}}]) {{
                for (const call of [() => target.click(bad), () => target.setValue(bad, 'x'),
                    () => target.scroll(bad), () => target.setValue(bad), () => target.drag(bad),
                    () => target.selectText(bad), () => target.selectText(bad, 'x'),
                    () => target.rightClick(bad), () => target.hover(bad),
                    () => target.drag(bad, 'destination'), () => target.drag('source', bad),
                    ...(bad === undefined ? [] : [() => target.type('x', bad), () => target.press('Enter', bad)]),
                    ...(bad === undefined || (bad && typeof bad === 'object' && !Array.isArray(bad) && Object.keys(bad).length === 0 && !('elementHandle' in bad))
                        ? [] : [() => target.pressKey(bad), () => target.typeText(bad)]),
                    ...(bad === undefined ? [] : [() => target.readSiteNote(bad), () => target.writeSiteNote('note', bad)]),
                    ...(typeof bad === 'string' ? [] : [() => target.writeSiteNote(bad)]),
                    ...('{kind}' === 'tab' ? [() => target.select(bad), () => target.upload(bad, []),
                        () => target.batch(bad),
                        () => target.getByRole(bad), () => target.locator(bad),
                        () => target.fillSecret(bad, 'secret'), ...(bad === undefined ? [] : [() => target.fillLogin('secret', bad),
                        () => target.fillCard('secret', bad), () => target.fillOneTimeCode('secret', bad)])]
                        : [() => target.selectOption(bad), () => target.selectOption(bad, 'x'), () => target.findText(bad)])]) {{
                    try {{ await call(); return false; }} catch (e) {{ if (!e.nothingSent) return false; }}
                }}
            }}
            return true;
        }})()"#
        );
        p.cell("legacy-target", &code);
        let bind = p.next_work();
        let reference = json!({"id":"one","kind":kind,"environmentId":"env","runId":"run","turnId":"turn","generation":1});
        p.send(json!({"t":"reply","cellId":"legacy-target","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
        let observation = p.next_work();
        let element = json!({"targetId":"one","observationId":"obs","index":1});
        p.send(json!({"t":"reply","cellId":"legacy-target","callId":observation["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[{"index":1,"name":"only","role":"button","ref":element}]}}}));
        let result = p.next_work();
        assert_eq!(
            result["t"], "result",
            "unexpected host call for {kind}: {result}"
        );
        assert_eq!(result["value"], true, "{result}");
    }
}

#[test]
fn low_level_click_requires_an_element() {
    let mut p = ChildProcess::new();
    p.cell("low-input", "const tab = await screen.tab(); try { await screen.click({targetRef: tab.targetRef}); return false } catch (e) { return e.nothingSent === true }");
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"low-input","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let result = p.next_work();
    assert_eq!(result["t"], "result", "unexpected input: {result}");
    assert_eq!(result["value"], true, "{result}");
}

#[test]
fn legacy_targetless_scroll_sends_deltas() {
    let mut p = ChildProcess::new();
    p.cell(
        "legacy-scroll",
        "const tab = await screen.tab(); await tab.scroll({deltaY:120}); return true",
    );
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"legacy-scroll","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let input = p.next_work();
    assert_eq!(input["method"], "scroll", "{input}");
    assert_eq!(input["args"], json!([{"targetRef":reference,"deltaY":120}]));
    p.send(
        json!({"t":"reply","cellId":"legacy-scroll","callId":input["callId"],"result":{"v":{}}}),
    );
    assert_eq!(p.next_work()["value"], true);
}

#[test]
fn newer_observation_retires_old_handle() {
    let mut p = ChildProcess::new();
    p.cell("retired", "const tab = await screen.tab(); const a = await tab.observe(); const held = a.ref(1); await tab.observe({diff:false}); try { await tab.click(held); return false } catch (e) { return e.code === 'stale_reference' && e.nothingSent === true }");
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"retired","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    for id in ["old", "new"] {
        let observe = p.next_work();
        assert_eq!(observe["method"], "observe", "{observe}");
        let element = json!({"targetId":"one","observationId":id,"index":1});
        p.send(json!({"t":"reply","cellId":"retired","callId":observe["callId"],"result":{"v":{"targetRef":reference,"observationId":id,"elements":[{"index":1,"name":"only","role":"button","ref":element}]}}}));
    }
    let result = p.next_work();
    assert_eq!(result["t"], "result", "unexpected input: {result}");
    assert_eq!(result["value"], true, "{result}");
}

#[test]
fn low_level_target_inputs_refuse_missing_and_raw_targets() {
    for kind in ["tab", "app"] {
        let mut p = ChildProcess::new();
        let code = format!(
            r#"return await (async () => {{ const target = await screen.{kind}();
          const names = 'click right_click hover drag scroll select_text set_value press_key type_text select tab_upload tab_fill_secret'.split(' ');
          for (const name of names) {{
            if (typeof screen[name] !== 'function') return false;
            for (const arg of [{{targetRef:target.targetRef, ref:{{targetId:'one', observationId:'old', index:1}}}},
              {{targetRef:target.targetRef, elementRef:{{targetId:'one'}}}}, {{targetRef:target.targetRef, selector:{{}}}}]) {{
              try {{ await screen[name](arg); return false; }} catch (e) {{ if (!e.nothingSent) return false; }}
            }}
          }}
          for (const name of ['click','right_click','hover','drag','scroll','select_text','set_value','select','tab_upload','tab_fill_secret']) {{
            try {{ await screen[name]({{targetRef:target.targetRef}}); return false; }} catch (e) {{ if (!e.nothingSent) return false; }}
          }}
          return true; }})()"#
        );
        p.cell("low-matrix", &code);
        let bind = p.next_work();
        assert_eq!(
            bind["method"],
            if kind == "tab" {
                "select_tab"
            } else {
                "bind_app"
            },
            "{bind}"
        );
        let reference = json!({"id":"one","kind":kind,"environmentId":"env","runId":"run","turnId":"turn","generation":1});
        p.send(json!({"t":"reply","cellId":"low-matrix","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
        let result = p.next_work();
        assert_eq!(result["t"], "result", "unexpected host call: {result}");
        assert_eq!(result["value"], true, "{result}");
    }
}

#[test]
fn pagination_keeps_handles_from_same_observation() {
    let mut p = ChildProcess::new();
    p.cell("page-handle", "const app = await screen.app(); const a = await app.observe(); const held = a.ref(1); await app.observe({after:'next'}); await app.click(held); return true");
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"page-handle","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let element = json!({"targetId":"one","observationId":"same","index":1});
    for index in 0..2 {
        let observe = p.next_work();
        assert_eq!(observe["method"], "get_accessibility_tree", "{observe}");
        let elements = if index == 0 {
            json!([{"index":1,"name":"only","role":"button","ref":element}])
        } else {
            json!([])
        };
        p.send(json!({"t":"reply","cellId":"page-handle","callId":observe["callId"],"result":{"v":{"targetRef":reference,"observationId":"same","elements":elements}}}));
    }
    let click = p.next_work();
    assert_eq!(click["method"], "click", "{click}");
    assert_eq!(click["args"][0]["elementRef"], element);
    p.send(json!({"t":"reply","cellId":"page-handle","callId":click["callId"],"result":{"v":{}}}));
    assert_eq!(p.next_work()["value"], true);
}

#[test]
fn observation_on_second_binding_retires_first_binding_handle() {
    let mut p = ChildProcess::new();
    p.cell("second-binding", "const first = await screen.tab(); const second = await screen.tab(); const held = (await first.observe()).ref(1); await second.observe(); try { await first.click(held); return false } catch (e) { return e.code === 'stale_reference' && e.nothingSent === true }");
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    for _ in 0..2 {
        let bind = p.next_work();
        assert_eq!(bind["method"], "select_tab", "{bind}");
        p.send(json!({"t":"reply","cellId":"second-binding","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    }
    for id in ["old", "new"] {
        let observe = p.next_work();
        assert_eq!(observe["method"], "observe", "{observe}");
        let element = json!({"targetId":"one","observationId":id,"index":1});
        p.send(json!({"t":"reply","cellId":"second-binding","callId":observe["callId"],"result":{"v":{"targetRef":reference,"observationId":id,"elements":[{"index":1,"name":"only","role":"button","ref":element}]}}}));
    }
    let result = p.next_work();
    assert_eq!(result["t"], "result", "unexpected input: {result}");
    assert_eq!(result["value"], true, "{result}");
}

#[test]
fn low_level_selector_and_focused_input_keep_wire_forms() {
    let mut p = ChildProcess::new();
    p.cell("low-valid", "const tab = await screen.tab(); await screen.click({targetRef:tab.targetRef, selector:'button'}); await screen.type_text({targetRef:tab.targetRef, text:'hello'}); await screen.press_key({targetRef:tab.targetRef, key:'Enter'}); await screen.scroll({targetRef:tab.targetRef, deltaY:120}); return true");
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"low-valid","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    for (method, arg) in [
        ("click", json!({"selector":"button"})),
        ("type_text", json!({"text":"hello"})),
        ("press_key", json!({"key":"Enter"})),
        ("scroll", json!({"deltaY":120})),
    ] {
        let call = p.next_work();
        assert_eq!(call["method"], method, "{call}");
        let mut expected = arg;
        expected["targetRef"] = reference.clone();
        assert_eq!(call["args"], json!([expected]));
        p.send(json!({"t":"reply","cellId":"low-valid","callId":call["callId"],"result":{"v":{}}}));
    }
    assert_eq!(p.next_work()["value"], true);
}

#[test]
fn low_level_bindings_accept_real_targets_but_not_copies() {
    for (method, kind) in [("select_tab", "tab"), ("bind_app", "app")] {
        let mut p = ChildProcess::new();
        let code = format!(
            r#"return await (async () => {{
          const bound = await screen.{method}({{}});
          for (const targetRef of [{{...bound.targetRef}}, {{id:'fake',kind:'{kind}',generation:1}}]) {{
            try {{ await screen.click({{targetRef, selector:'button'}}); return false; }}
            catch (e) {{ if (!e.nothingSent) return false; }}
          }}
          await screen.click({{targetRef:bound.targetRef, selector:'button'}});
          await screen.set_value({{targetRef:bound.targetRef, selector:'input', ...('{kind}' === 'tab' ? {{text:'hello'}} : {{value:'hello'}})}});
          return true;
        }})()"#
        );
        p.cell("low-bind", &code);
        let bind = p.next_work();
        assert_eq!(bind["method"], method, "{bind}");
        let reference = json!({"id":"one","kind":kind,"environmentId":"env","runId":"run","turnId":"turn","generation":1});
        p.send(json!({"t":"reply","cellId":"low-bind","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
        if kind == "app" {
            let observation = p.next_work();
            assert_eq!(
                observation["method"], "get_accessibility_tree",
                "{observation}"
            );
            let elements = json!([
                {"index":1,"name":"button","role":"button","ref":{"targetId":"one","observationId":"obs","index":1}},
                {"index":2,"name":"input","role":"field","ref":{"targetId":"one","observationId":"obs","index":2}}
            ]);
            p.send(json!({"t":"reply","cellId":"low-bind","callId":observation["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":elements}}}));
        }
        for (name, selector) in [("click", "button"), ("set_value", "input")] {
            let call = p.next_work();
            assert_eq!(call["method"], name, "{call}");
            if kind == "tab" {
                assert_eq!(call["args"][0]["selector"], selector);
            } else {
                assert_eq!(
                    call["args"][0]["elementRef"]["index"],
                    if name == "click" { 1 } else { 2 }
                );
            }
            assert_eq!(call["targetRef"], reference);
            p.send(
                json!({"t":"reply","cellId":"low-bind","callId":call["callId"],"result":{"v":{}}}),
            );
        }
        assert_eq!(p.next_work()["value"], true);
    }
}

#[test]
fn exported_low_level_inputs_reject_raw_element_references() {
    let prelude = include_str!("../src/prelude.js");
    let inputs = prelude
        .split_once("const __inputs = new Set([")
        .unwrap()
        .1
        .split_once("]); ")
        .or_else(|| {
            prelude
                .split_once("const __inputs = new Set([")
                .unwrap()
                .1
                .split_once("]);\n")
        })
        .unwrap()
        .0;
    for kind in ["tab", "app"] {
        let mut p = ChildProcess::new();
        let setup = format!(
            r#"const target = await screen.{kind}();
          const inputs = [{inputs}].filter(name => typeof screen[name] === 'function');
          return inputs;"#
        );
        p.cell("all-low-inputs-setup", &setup);
        let bind = p.next_work();
        let reference = json!({"id":"one","kind":kind,"environmentId":"env","runId":"run","turnId":"turn","generation":1});
        p.send(json!({"t":"reply","cellId":"all-low-inputs-setup","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
        let setup_result = p.next_work();
        assert_eq!(
            setup_result["t"], "result",
            "unexpected frame: {setup_result}"
        );
        let names = setup_result["value"].as_array().expect("inputs array");
        assert!(names.len() >= 20, "expected >= 20 inputs: {setup_result}");
        for name in names {
            let name = name.as_str().unwrap();
            let code = format!(
                r#"return await (async () => {{
          for (const bad of [undefined, {{}}, null, 0, '', true, false, [], [1], [1,2,3], {{name:undefined}}, {{role:undefined}}, {{targetId:'one',observationId:'old',index:1}}]) {{
            for (const field of ['ref','selector']) {{
              try {{ await screen[{name_json}]({{targetRef:target.targetRef, [field]:bad}}); return {name_json} + ':' + field; }}
              catch (e) {{ if (!e.nothingSent) return {name_json} + ':' + e.code; }}
            }}
          }}
          return true;
        }})()"#,
                name_json = serde_json::to_string(name).unwrap()
            );
            p.cell(&format!("all-low-inputs-{name}"), &code);
            let result = p.next_work();
            assert_eq!(
                result["t"], "result",
                "unexpected frame for {name}: {result}"
            );
            assert_eq!(result["value"], true, "failed for {name}: {result}");
        }
    }
}

#[test]
fn declared_target_slots_refuse_bad_targets_without_frames() {
    let prelude = include_str!("../src/prelude.js");
    let slots = prelude
        .split_once("const targetSlots = ")
        .unwrap()
        .1
        .split_once(';')
        .unwrap()
        .0;
    for kind in ["tab", "app"] {
        let mut p = ChildProcess::new();
        let setup = format!(
            r#"const target = await screen.{kind}();
          const observed = await target.observe();
          const slots = {{...{slots}, rightClick:[0], pressKey:[0], typeText:[0], select:[0]}};
          const samples = {{ click:[1], hover:[1], type:['x',1], press:['Enter',1], scroll:[1,'down'],
            setValue:[1,'x'], drag:[1,1], selectText:[1,'x'], selectOption:[1,'x'], fillSecret:[1,'secret'],
            fillLogin:['secret',1], fillCard:['secret',1], fillOneTimeCode:['secret',1], upload:[1,[]],
            rightClick:[1], pressKey:[1], typeText:[1], select:[1] }};
          return Object.keys(slots);"#
        );
        p.cell("all-target-slots-setup", &setup);
        let bind = p.next_work();
        let reference = json!({"id":"one","kind":kind,"environmentId":"env","runId":"run","turnId":"turn","generation":1});
        p.send(json!({"t":"reply","cellId":"all-target-slots-setup","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
        let observe = p.next_work();
        assert_eq!(
            observe["method"],
            if kind == "tab" {
                "observe"
            } else {
                "get_accessibility_tree"
            }
        );
        let element = json!({"targetId":"one","observationId":"obs","index":1});
        p.send(json!({"t":"reply","cellId":"all-target-slots-setup","callId":observe["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[{"index":1,"name":"only","role":"button","ref":element}]}}}));
        let setup_result = p.next_work();
        assert_eq!(
            setup_result["t"], "result",
            "unexpected frame: {setup_result}"
        );
        let names = setup_result["value"].as_array().expect("slot names");
        for name in names {
            let name = name.as_str().unwrap();
            let code = format!(
                r#"return await (async () => {{
          const name = {name_json};
          if (!(name in samples)) return 'missing sample ' + name;
          if (typeof target[name] !== 'function') return true;
          for (const slot of slots[name]) for (const bad of [undefined, 0, {{}}, null, true, false, '', [], [1], [1,2,3], {{name:undefined}}, {{role:undefined}}, {{...observed.ref(1)}}]) {{
            if (name === 'scroll' && (bad === null || bad === undefined)) continue;
            if (bad === undefined && ['type','press','fillLogin','fillCard','fillOneTimeCode'].includes(name)) continue;
            if (bad === undefined && ['pressKey','typeText','select','rightClick'].includes(name)) continue;
            if (bad !== null && typeof bad === 'object' && !Array.isArray(bad) && Object.keys(bad).length === 0 && ['pressKey','typeText'].includes(name)) continue;
            const args = samples[name].slice(); args[slot] = bad;
            try {{ await target[name](...args); return name + ':' + slot; }}
            catch (e) {{ if (!e.nothingSent) return name + ':' + e.code; }}
          }}
          return true;
        }})()"#,
                name_json = serde_json::to_string(name).unwrap()
            );
            p.cell(&format!("all-target-slots-{name}"), &code);
            let result = p.next_work();
            assert_eq!(
                result["t"], "result",
                "unexpected frame for {name}: {result}"
            );
            assert_eq!(result["value"], true, "failed for {name}: {result}");
        }
    }
}

#[test]
fn v1_tab_wait_and_click_calling_forms() {
    let mut p = ChildProcess::new();
    p.cell("v1-tab", r#"return await (async () => {
      const tab = await screen.tab();
      await tab.waitFor({role:'button',name:'Save'}, 1234);
      await tab.waitFor({role:'button',name:'Save'}, {timeoutMs:5678});
      await tab.click('#submit', {count:2});
      await tab.click({selector:'#submit'});
      await tab.press('Enter', {send:true});
      await tab.press('Enter', '#name', {send:true});
      await tab.waitFor({text:'Saved'},50);
      for (const attempt of [() => tab.click('#submit',{count:4}), () => tab.click({selector:'#submit',count:9})]) {
        try { await attempt(); return false; } catch (e) { if (e.code !== 'invalid_argument' || !e.nothingSent) return false; }
      }
      return true;
    })()"#);
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"v1-tab","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    for (method, arg) in [
        (
            "wait_for",
            json!({"selector":"role=button[name=\"Save\" s]","timeoutMs":1234}),
        ),
        (
            "wait_for",
            json!({"selector":"role=button[name=\"Save\" s]","timeoutMs":5678}),
        ),
        ("click", json!({"selector":"#submit","count":2})),
        ("click", json!({"selector":"#submit"})),
        ("press_key", json!({"key":"Enter"})),
        ("click", json!({"selector":"#name"})),
        ("press_key", json!({"key":"Enter"})),
        ("wait_for", json!({"text":"Saved","timeoutMs":50})),
    ] {
        let call = p.next_work();
        assert_eq!(call["method"], method, "{call}");
        let mut expected = arg;
        expected["targetRef"] = reference.clone();
        assert_eq!(call["args"], json!([expected]), "{call}");
        p.send(json!({"t":"reply","cellId":"v1-tab","callId":call["callId"],"result":{"v":{"status":"met"}}}));
    }
    let result = p.next_work();
    assert_eq!(result["value"], true, "{result}");
}

#[test]
fn v1_app_verify_and_hover_receipt_or_refusal() {
    let mut p = ChildProcess::new();
    p.cell("v1-verify", r#"return await (async () => {
      const app = await screen.app();
      const seen = await app.hover({window:[12,14]});
      if (seen.ok !== true || seen.hovered !== true || seen.hoverRoute !== 'ax_alternate_ui') return 'receipt';
      const missed = await app.hover({window:[30,40]});
      if (missed.ok !== false || missed.refusalCode !== 'hover_not_delivered' || !missed.nothingSent) return 'refusal';
      try { await app.hover({window:[30,40]}, {timeoutMs: 5}); return 'option'; } catch (e) { if (e.code !== 'invalid_argument' || !e.nothingSent) return 'option'; }
      return (await app.verify({role:'AXButton',name:'Apply'})).met;
    })()"#);
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"v1-verify","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let hover = p.next_work();
    assert_eq!(hover["method"], "hover", "{hover}");
    assert_eq!(
        hover["args"],
        json!([{"x":12,"y":14,"coordinate_space":"window_points","targetRef":reference}])
    );
    p.send(json!({"t":"reply","cellId":"v1-verify","callId":hover["callId"],"result":{"v":{"hovered":true,"hoverRoute":"ax_alternate_ui"},"c":"confirmed"}}));
    let missed = p.next_work();
    assert_eq!(missed["method"], "hover", "{missed}");
    p.send(json!({"t":"reply","cellId":"v1-verify","callId":missed["callId"],"result":{"v":{"scope":"window"},"c":"refused","e":[],"r":{"recoverable":true,"effectStarted":false,"nothingSent":true,"code":"unsupported","refusalCode":"hover_not_delivered","recoveryAction":"use_different_tool","reason":"The app saw no hover.","nextStep":"Act on the element ref."}}}));
    let call = p.next_work();
    assert_eq!(call["method"], "wait_for", "{call}");
    assert_eq!(
        call["args"],
        json!([{"role":"AXButton","name":"Apply","timeoutMs":60,"targetRef":reference}])
    );
    p.send(json!({"t":"reply","cellId":"v1-verify","callId":call["callId"],"result":{"v":{"met":true}}}));
    assert_eq!(p.next_work()["value"], true);
}

#[test]
fn v1_app_observed_elements_window_points_and_keyboard() {
    let mut p = ChildProcess::new();
    p.cell(
        "v1-app",
        r#"return await (async () => {
      const app = await screen.app();
      await app.observe();
      await app.press('Enter',1);
      await app.press('Enter','Apply',{send:true});
      await app.scroll(2,'down',4);
      await app.click({window:[12,14]});
      await app.drag(1,{window:[40,30]});
      await app.setValue(3,'https://example.com');
      await app.type('draft');
      await app.press('cmd+a');
      return true;
    })()"#,
    );
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"v1-app","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let observation = p.next_work();
    let element = |index| json!({"targetId":"one","observationId":"obs","index":index});
    let elements = json!([
      {"index":1,"name":"Apply","role":"AXButton","ref":element(1)},
      {"index":2,"name":"List","role":"AXScrollArea","ref":element(2)},
      {"index":3,"name":"Address","role":"AXTextField","ref":element(3)}
    ]);
    p.send(json!({"t":"reply","cellId":"v1-app","callId":observation["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":elements}}}));
    for (method, arg) in [
        ("press_key", json!({"key":"Enter","elementRef":element(1)})),
        (
            "press_key",
            json!({"key":"Enter","elementRef":element(1),"send":true}),
        ),
        (
            "scroll",
            json!({"elementRef":element(2),"direction":"down","amount":4}),
        ),
        (
            "click",
            json!({"x":12,"y":14,"coordinate_space":"window_points"}),
        ),
        (
            "drag",
            json!({"fromEnd":{"elementRef":element(1)},"toEnd":{"x":40,"y":30,"coordinate_space":"window_points"}}),
        ),
        (
            "set_value",
            json!({"elementRef":element(3),"value":"https://example.com"}),
        ),
        ("type_text", json!({"text":"draft"})),
        ("press_key", json!({"key":"a","modifiers":["command"]})),
    ] {
        let call = p.next_work();
        assert_eq!(call["method"], method, "{call}");
        let mut expected = arg;
        expected["targetRef"] = reference.clone();
        assert_eq!(call["args"], json!([expected]), "{call}");
        p.send(json!({"t":"reply","cellId":"v1-app","callId":call["callId"],"result":{"v":{}}}));
    }
    assert_eq!(p.next_work()["value"], true);
}

#[test]
fn v1_tab_legacy_point_and_screenshot_point_retirement() {
    let mut p = ChildProcess::new();
    p.cell("v1-points", r#"return await (async () => {
      const tab = await screen.tab();
      const page = await tab.observe({screenshot:true});
      const point = {observationId:page.image.observationId,regionId:page.image.regionId,x:20,y:30};
      await tab.click({point});
      try { await tab.click({point:{...point,observationId:'old'}}); return false; }
      catch (e) { if (e.code !== 'stale_reference' || !e.nothingSent) return false; }
      await tab.click([40,50],{button:'right'});
      await tab.press('Enter',[20,30]);
      try { await tab.click([10,10]); return false; } catch (e) { if (e.code !== 'stale_reference' || !e.nothingSent) return false; }
      await tab.observe({screenshot:true});
      await tab.navigate('https://example.test/next');
      try { await tab.click([10,10]); return false; } catch (e) { return e.code === 'stale_reference' && e.nothingSent; }
    })()"#);
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"v1-points","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let observation = p.next_work();
    assert_eq!(observation["method"], "observe");
    let image =
        json!({"observationId":"obs","regionId":"region","pixelWidth":100,"pixelHeight":80});
    p.send(json!({"t":"reply","cellId":"v1-points","callId":observation["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[],"image":image}}}));
    for (method, arg) in [
        (
            "click",
            json!({"point":{"observationId":"obs","regionId":"region","x":20,"y":30}}),
        ),
        (
            "right_click",
            json!({"point":{"coordinateSpace":"screenshot","observationId":"obs","regionId":"region","x":40,"y":50}}),
        ),
        (
            "click",
            json!({"point":{"coordinateSpace":"screenshot","observationId":"obs","regionId":"region","x":20,"y":30}}),
        ),
        ("press_key", json!({"key":"Enter"})),
    ] {
        let call = p.next_work();
        assert_eq!(call["method"], method, "{call}");
        let mut expected = arg;
        expected["targetRef"] = reference.clone();
        assert_eq!(call["args"], json!([expected]));
        p.send(json!({"t":"reply","cellId":"v1-points","callId":call["callId"],"result":{"v":{}}}));
    }
    let observation = p.next_work();
    assert_eq!(observation["method"], "observe", "{observation}");
    p.send(json!({"t":"reply","cellId":"v1-points","callId":observation["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[],"image":image}}}));
    let navigate = p.next_work();
    assert_eq!(navigate["method"], "navigate_tab", "{navigate}");
    assert_eq!(
        navigate["args"],
        json!([{"targetRef":reference,"url":"https://example.test/next"}])
    );
    p.send(json!({"t":"reply","cellId":"v1-points","callId":navigate["callId"],"result":{"v":{}}}));
    assert_eq!(p.next_work()["value"], true);
}

#[test]
fn v1_handle_identity_copies_nesting_and_retirement() {
    let mut p = ChildProcess::new();
    p.cell("v1-handles", r#"return await (async () => {
      const app = await screen.app();
      const observation = await app.observe();
      const handle = observation.ref(1);
      await app.click(handle);
      for (const call of [() => app.click({...handle}), () => app.press('Enter',{...handle}),
        () => app.click({elementRef:handle}), () => screen.wait_for({targetRef:app.targetRef, extra:{handle}})]) {
        try { await call(); return false; } catch (e) { if (e.code !== 'stale_reference' || !e.nothingSent) return false; }
      }
      await app.observe({diff:false});
      try { await app.click(handle); return false; } catch (e) { return e.code === 'stale_reference' && e.nothingSent; }
    })()"#);
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"v1-handles","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let element = json!({"targetId":"one","observationId":"old","index":1});
    let observe = p.next_work();
    p.send(json!({"t":"reply","cellId":"v1-handles","callId":observe["callId"],"result":{"v":{"targetRef":reference,"observationId":"old","elements":[{"index":1,"name":"Apply","role":"button","ref":element}]}}}));
    let click = p.next_work();
    assert_eq!(click["method"], "click", "{click}");
    assert_eq!(
        click["args"],
        json!([{"targetRef":reference,"elementRef":element}])
    );
    p.send(json!({"t":"reply","cellId":"v1-handles","callId":click["callId"],"result":{"v":{}}}));
    let observe = p.next_work();
    assert_eq!(
        observe["method"], "get_accessibility_tree",
        "unexpected input: {observe}"
    );
    let fresh = json!({"targetId":"one","observationId":"new","index":1});
    p.send(json!({"t":"reply","cellId":"v1-handles","callId":observe["callId"],"result":{"v":{"targetRef":reference,"observationId":"new","elements":[{"index":1,"name":"Apply","role":"button","ref":fresh}]}}}));
    let result = p.next_work();
    assert_eq!(result["t"], "result", "unexpected input: {result}");
    assert_eq!(result["value"], true, "{result}");
}

#[test]
fn v1_tab_can_rebind_by_identity_or_tab_id_in_later_cell() {
    let mut p = ChildProcess::new();
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.cell("v1-rebind-first", "const tab = await screen.tab({tabId:'form'}); screen.values.identity = tab.identity; return tab.tabId");
    let bind = p.next_work();
    assert_eq!(bind["args"], json!([{"tabId":"form"}]));
    p.send(json!({"t":"reply","cellId":"v1-rebind-first","callId":bind["callId"],"result":{"v":{"targetRef":reference,"tab":{"tabId":"form"}}}}));
    assert_eq!(p.next_work()["value"], "form");
    p.cell("v1-rebind-second", "const again = await screen.tab({identity:screen.values.identity}); const byId = await screen.tab({tabId:again.tabId}); return [again.tabId,byId.tabId]");
    for query in [json!({"identity":"one"}), json!({"tabId":"form"})] {
        let bind = p.next_work();
        assert_eq!(bind["method"], "select_tab", "{bind}");
        assert_eq!(bind["args"], json!([query]));
        p.send(json!({"t":"reply","cellId":"v1-rebind-second","callId":bind["callId"],"result":{"v":{"targetRef":reference,"tab":{"tabId":"form"}}}}));
    }
    assert_eq!(p.next_work()["value"], json!(["form", "form"]));
}

#[test]
fn v1_app_implicit_observation_and_screenshot_pixels() {
    let mut p = ChildProcess::new();
    p.cell("v1-app-pixels", r#"return await (async () => {
      const app = await screen.app();
      try { await app.click(1); return false; } catch (e) { if (e.code !== 'stale_reference' || !e.nothingSent) return false; }
      await app.click('Apply');
      await app.observe({screenshot:true});
      await app.click([20,16]);
      await app.scroll([20,16],'up',2);
      return true;
    })()"#);
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"v1-app-pixels","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let element = json!({"targetId":"one","observationId":"obs","index":1});
    let observe = p.next_work();
    assert_eq!(observe["method"], "get_accessibility_tree", "{observe}");
    p.send(json!({"t":"reply","cellId":"v1-app-pixels","callId":observe["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[{"index":1,"name":"Apply","role":"button","ref":element}]}}}));
    let click = p.next_work();
    assert_eq!(click["method"], "click", "{click}");
    assert_eq!(
        click["args"],
        json!([{"targetRef":reference,"elementRef":element}])
    );
    p.send(
        json!({"t":"reply","cellId":"v1-app-pixels","callId":click["callId"],"result":{"v":{}}}),
    );
    let observe = p.next_work();
    assert_eq!(observe["method"], "get_accessibility_tree", "{observe}");
    p.send(json!({"t":"reply","cellId":"v1-app-pixels","callId":observe["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[]}}}));
    let screenshot = p.next_work();
    assert_eq!(screenshot["method"], "screenshot", "{screenshot}");
    p.send(json!({"t":"reply","cellId":"v1-app-pixels","callId":screenshot["callId"],"result":{"v":{"observationId":"obs","regionId":"region"}}}));
    for (method, arg) in [
        ("click", json!({"x":20,"y":16,"regionId":"region"})),
        (
            "scroll",
            json!({"x":20,"y":16,"regionId":"region","direction":"up","amount":2}),
        ),
    ] {
        let call = p.next_work();
        assert_eq!(call["method"], method, "{call}");
        let mut expected = arg;
        expected["targetRef"] = reference.clone();
        assert_eq!(call["args"], json!([expected]));
        p.send(
            json!({"t":"reply","cellId":"v1-app-pixels","callId":call["callId"],"result":{"v":{}}}),
        );
    }
    assert_eq!(p.next_work()["value"], true);
}

#[test]
fn v1_tab_click_done_and_debug_forms() {
    let mut p = ChildProcess::new();
    p.cell(
        "v1-done",
        r#"return await (async () => {
      const tab = await screen.tab('form');
      await tab.claim();
      const plain = await tab.click('button');
      const verified = await tab.click('button',{verify:true});
      screen.debug = true;
      const empty = await tab.click('#empty');
      const none = await tab.click('#none');
      return {plain, verified, empty:empty.result.debug.value, none:none.result.debug.value};
    })()"#,
    );
    let bind = p.next_work();
    assert_eq!(bind["args"], json!([{"tabId":"form"}]));
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"v1-done","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    for (method, selector, value) in [
        ("claim_tab", None, json!({})),
        ("click", Some("button"), json!({})),
        ("click", Some("button"), json!({})),
        ("click", Some("#empty"), json!({})),
        (
            "click",
            Some("#none"),
            json!({"_noResult":true,"_timing":{"ms":1}}),
        ),
    ] {
        let call = p.next_work();
        assert_eq!(call["method"], method, "{call}");
        let mut expected = json!({"targetRef":reference});
        if let Some(selector) = selector {
            expected["selector"] = json!(selector);
        }
        assert_eq!(call["args"], json!([expected]));
        p.send(json!({"t":"reply","cellId":"v1-done","callId":call["callId"],"result":{"v":value,"c":"unverifiable","e":[]}}));
    }
    let result = p.next_work();
    assert_eq!(
        result["value"]["plain"],
        json!({"ok":true,"verdict":"unverifiable"})
    );
    assert_eq!(
        result["value"]["verified"]["result"]["debug"]["evidence"],
        json!([])
    );
    assert_eq!(result["value"]["empty"], json!({}));
    assert_eq!(result["value"]["none"]["_noResult"], true);
}

#[test]
fn low_level_typing_retires_bound_tab_screenshot_points() {
    let mut p = ChildProcess::new();
    p.cell("low-retire", r#"return await (async () => {
      const tab = await screen.tab(); await tab.observe({screenshot:true});
      await screen.type_text({targetRef:tab.targetRef,text:'hello'});
      try { await tab.click([1,2]); return false; } catch (e) { return e.code === 'stale_reference' && e.nothingSent; }
    })()"#);
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"low-retire","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let observation = p.next_work();
    p.send(json!({"t":"reply","cellId":"low-retire","callId":observation["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[],"image":{"observationId":"obs","regionId":"region"}}}}));
    let input = p.next_work();
    assert_eq!(input["method"], "type_text", "{input}");
    p.send(json!({"t":"reply","cellId":"low-retire","callId":input["callId"],"result":{"v":{}}}));
    let result = p.next_work();
    assert_eq!(result["t"], "result", "unexpected input: {result}");
    assert_eq!(result["value"], true, "{result}");
}

#[test]
fn low_level_navigation_retires_bound_tab_screenshot_points() {
    let mut p = ChildProcess::new();
    p.cell("low-nav-retire", r#"return await (async () => {
      const tab = await screen.tab(); await tab.observe({screenshot:true});
      await screen.navigate_tab({targetRef:tab.targetRef,url:'https://example.test/next'});
      try { await tab.click([1,2]); return false; } catch (e) { return e.code === 'stale_reference' && e.nothingSent; }
    })()"#);
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"low-nav-retire","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let observation = p.next_work();
    p.send(json!({"t":"reply","cellId":"low-nav-retire","callId":observation["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[],"image":{"observationId":"obs","regionId":"region"}}}}));
    let input = p.next_work();
    assert_eq!(input["method"], "navigate_tab", "{input}");
    p.send(
        json!({"t":"reply","cellId":"low-nav-retire","callId":input["callId"],"result":{"v":{}}}),
    );
    let result = p.next_work();
    assert_eq!(result["t"], "result", "unexpected input: {result}");
    assert_eq!(result["value"], true, "{result}");
}

#[test]
fn empty_element_targets_are_refused_without_observation_or_input() {
    for (kind, observed) in [("app", false), ("app", true), ("tab", false), ("tab", true)] {
        let mut p = ChildProcess::new();
        let code = format!(
            r#"
            const target = await screen.{kind}();
            if ({observed}) await target.observe();
            const attempts = [];
            for (const empty of [{{}}, Object.create(null), undefined, null]) {{
                const calls = [() => target.click(empty), () => target.setValue(empty, 'x'),
                    () => target.drag(empty, 'destination'), () => target.drag('source', empty)];
                if (empty !== undefined && empty !== null) calls.push(
                    () => target.type('x', empty), () => target.scroll(empty, 'down'));
                if ('{kind}' === 'tab') calls.push(() => target.hover(empty));
                for (const call of calls) {{
                    try {{ await call(); attempts.push(false); }}
                    catch (error) {{ attempts.push(error.code === 'invalid_argument' && error.nothingSent === true); }}
                }}
            }}
            return attempts.every(Boolean)
        "#
        );
        p.cell("empty-target", &code);
        let bind = p.next_work();
        let reference = json!({"id":"one","kind":kind,"environmentId":"env","runId":"run","turnId":"turn","generation":1});
        p.send(json!({"t":"reply","cellId":"empty-target","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
        if observed {
            let call = p.next_work();
            assert_eq!(
                call["method"],
                if kind == "tab" {
                    "observe"
                } else {
                    "get_accessibility_tree"
                },
                "{call}"
            );
            let element = json!({"targetId":"one","observationId":"obs","index":1});
            p.send(json!({"t":"reply","cellId":"empty-target","callId":call["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[{"index":1,"name":"only","role":"button","ref":element}]}}}));
        }
        let result = p.next_work();
        assert_eq!(
            result["t"], "result",
            "unexpected host call for {kind}, observed={observed}: {result}"
        );
        assert_eq!(result["status"], "completed", "{result}");
        assert_eq!(
            result["value"], true,
            "{kind}, observed={observed}: {result}"
        );
    }
}

#[test]
fn invalid_target_shapes_never_observe_or_dispatch_input() {
    for kind in ["app", "tab"] {
        for observed in [false, true] {
            let mut p = ChildProcess::new();
            let code = format!(
                r#"
                return await (async () => {{
                const target = await screen.{kind}();
                if ({observed}) await target.observe();
                for (const bad of [true, false, Symbol('x'), () => 1, 1n, [], [1], [1,2,3],
                    {{name: undefined}}, {{role: undefined}}, {{id: undefined}}, {{name: null}}]) {{
                    const calls = [() => target.click(bad), () => target.setValue(bad, 'x'),
                        () => target.type('x', bad), () => target.scroll(bad, 'down'),
                        () => target.drag(bad, 'destination'), () => target.drag('source', bad)];
                    if ('{kind}' === 'tab') calls.push(() => target.hover(bad));
                    for (const call of calls) {{
                        try {{ await call(); return false; }} catch (e) {{ if (!e.nothingSent) return false; }}
                    }}
                }}
                return true;
                }})()
            "#
            );
            p.cell("bad-target", &code);
            let bind = p.next_work();
            let reference = json!({"id":"one","kind":kind,"environmentId":"env","runId":"run","turnId":"turn","generation":1});
            p.send(json!({"t":"reply","cellId":"bad-target","callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
            if observed {
                let call = p.next_work();
                assert_eq!(
                    call["method"],
                    if kind == "tab" {
                        "observe"
                    } else {
                        "get_accessibility_tree"
                    }
                );
                let element = json!({"targetId":"one","observationId":"obs","index":1});
                p.send(json!({"t":"reply","cellId":"bad-target","callId":call["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","elements":[{"index":1,"name":"only","role":"button","ref":element}]}}}));
            }
            let result = p.next_work();
            assert_eq!(
                result["t"], "result",
                "unexpected host call for {kind}, observed={observed}: {result}"
            );
            assert_eq!(result["status"], "completed", "{result}");
            assert_eq!(
                result["value"], true,
                "{kind}, observed={observed}: {result}"
            );
        }
    }
}

#[test]
fn empty_target_guard_accepts_both_realms_and_null_prototype() {
    let source = include_str!("../src/prelude.js");
    let guard = source
        .split("  const checkEmptyTarget = ")
        .nth(1)
        .unwrap()
        .split("\n  const element = ")
        .next()
        .unwrap();
    let runtime = rquickjs::Runtime::new().unwrap();
    let context = rquickjs::Context::full(&runtime).unwrap();
    context.with(|ctx| {
        let code = format!(r#"
            const __guestObjectPrototype = Object.create(Object.prototype);
            const __handles = new WeakMap();
            class ScreenError extends Error {{ constructor(code, message, nothingSent) {{ super(message); this.code = code; this.nothingSent = nothingSent; }} }}
            const checkEmptyTarget = {guard}
            [{{}}, Object.create(__guestObjectPrototype), Object.create(null), undefined, null].every(target => {{
                try {{ checkEmptyTarget(target); return false; }}
                catch (error) {{ return error.code === 'invalid_argument' && error.nothingSent === true; }}
            }})
        "#);
        assert!(ctx.eval::<bool, _>(code).unwrap());
    });
}

#[test]
fn screen_app_and_press_normalize_camel_case_aliases() {
    let mut p = ChildProcess::new();
    p.cell(
        "camel-app-bind",
        r#"return await (async () => {
          const app = await screen.app({ bundleId: 'com.apple.ActivityMonitor', windowId: 701 });
          await app.press('Enter', { deliveryMode: 'foreground' });
          let conflict = false;
          try {
            await app.press('Enter', { delivery_mode: 'background', deliveryMode: 'foreground' });
          } catch (e) {
            conflict = e.code === 'invalid_argument' && e.nothingSent === true;
          }
          let bundleConflict = false;
          try {
            await screen.app({ bundle_id: 'a', bundleId: 'b', window_id: 1 });
          } catch (e) {
            bundleConflict = e.code === 'invalid_argument' && e.nothingSent === true;
          }
          return { windowId: app.windowId, conflict, bundleConflict };
        })()"#,
    );
    let bind = p.next_work();
    assert_eq!(bind["method"], "bind_app", "{bind}");
    assert_eq!(
        bind["args"],
        json!([{"bundle_id": "com.apple.ActivityMonitor", "window_id": 701}]),
        "camelCase bundleId/windowId must normalize to snake_case on wire: {bind}"
    );
    let reference = json!({"id":"app-1","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"camel-app-bind","callId":bind["callId"],"result":{"v":{"targetRef":reference,"windowId":701}}}));
    let press = p.next_work();
    assert_eq!(press["method"], "press_key", "{press}");
    assert_eq!(
        press["args"][0]["delivery_mode"],
        json!("foreground"),
        "{press}"
    );
    assert!(press["args"][0].get("deliveryMode").is_none(), "{press}");
    p.send(
        json!({"t":"reply","cellId":"camel-app-bind","callId":press["callId"],"result":{"v":{}}}),
    );
    let result = p.next_work();
    assert_eq!(result["t"], "result", "{result}");
    assert_eq!(
        result["value"],
        json!({"windowId": 701, "conflict": true, "bundleConflict": true})
    );
}

#[test]
fn single_cell_continues_after_tier2_refused_result_and_supports_throw_on_refusal() {
    let mut p = ChildProcess::new();
    p.cell(
        "tier2-continue",
        r#"return await (async () => {
          const app = await screen.app({ bundle_id: 'com.apple.TextEdit', window_id: 7 });
          await app.observe();
          const r1 = await app.click(1);
          const r2 = await app.menu(['Window', 'Chat']);
          let threwOnOptIn = false;
          let thrownCode = null;
          try {
            await app.click(1, { throwOnRefusal: true });
          } catch (e) {
            threwOnOptIn = e.nothingSent === true && e.rawCode === 'future_unknown_code_xyz';
            thrownCode = e.code;
          }
          let waitBadKey = false;
          try {
            await app.waitFor({ role: 'AXStaticText', text: 'Ready' });
          } catch (e) {
            waitBadKey = e.code === 'invalid_argument' && e.nothingSent === true;
          }
          return { r1, r2, threwOnOptIn, thrownCode, waitBadKey };
        })()"#,
    );
    let bind = p.next_work();
    let reference = json!({"id":"app-1","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"tier2-continue","callId":bind["callId"],"result":{"v":{"targetRef":reference,"windowId":7}}}));
    let obs = p.next_work();
    assert_eq!(obs["method"], "get_accessibility_tree");
    p.send(json!({"t":"reply","cellId":"tier2-continue","callId":obs["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs-1","indexedText":"[1] AXButton \"Send\"","elements":[{"index":1,"role":"AXButton","name":"Send","ref":{"id":"e1","targetId":"app-1","observationId":"obs-1","surfaceGeneration":1}}]}}}));

    let click1 = p.next_work();
    assert_eq!(click1["method"], "click");
    let tier2_reply = json!({
        "v": null,
        "c": "refused",
        "e": ["driver:effect=refused", "driver:code=future_unknown_code_xyz"],
        "r": {
            "recoverable": true,
            "effectStarted": false,
            "nothingSent": true,
            "code": "driver_refused",
            "refusalCode": "future_unknown_code_xyz",
            "recoveryAction": "use_different_tool",
            "reason": "The driver refused this step before input was sent.",
            "nextStep": "Re-observe and continue with an alternative route.",
            "nextCall": "await app.observe()"
        }
    });
    p.send(json!({"t":"reply","cellId":"tier2-continue","callId":click1["callId"],"result":tier2_reply}));

    // Single cell MUST continue immediately to invoke_menu without throwing!
    let menu = p.next_work();
    assert_eq!(menu["method"], "invoke_menu", "{menu}");
    p.send(json!({"t":"reply","cellId":"tier2-continue","callId":menu["callId"],"result":{"v":{"invoked":true},"c":"confirmed","w":["focus restored"],"e":["driver:effect=confirmed"]}}));

    // Opt-in `{ throwOnRefusal: true }` throws ScreenError with rawCode.
    let click2 = p.next_work();
    assert_eq!(click2["method"], "click", "{click2}");
    assert!(
        click2["args"][0].get("throwOnRefusal").is_none(),
        "throwOnRefusal is cell-local and must not be sent on wire: {click2}"
    );
    p.send(json!({"t":"reply","cellId":"tier2-continue","callId":click2["callId"],"result":tier2_reply}));

    let result = p.next_work();
    assert_eq!(result["t"], "result", "{result}");
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(result["value"]["r1"]["ok"], false);
    assert_eq!(result["value"]["r1"]["verdict"], "refused");
    assert_eq!(result["value"]["r1"]["recoverable"], true);
    assert_eq!(result["value"]["r1"]["effectStarted"], false);
    assert_eq!(result["value"]["r1"]["nothingSent"], true);
    assert_eq!(
        result["value"]["r1"]["refusalCode"],
        "future_unknown_code_xyz"
    );
    assert_eq!(result["value"]["r2"]["ok"], true);
    assert_eq!(result["value"]["r2"]["verdict"], "confirmed");
    assert_eq!(result["value"]["r2"]["warnings"], json!(["focus restored"]));
    assert_eq!(result["value"]["threwOnOptIn"], true);
    assert_eq!(result["value"]["thrownCode"], "driver_refused");
    assert_eq!(result["value"]["waitBadKey"], true);
}

#[test]
fn same_turn_rebind_reuses_shared_observation_when_target_id_and_generation_match() {
    let mut p = ChildProcess::new();
    p.cell(
        "rebind-cell-1",
        r#"return await (async () => {
          const app1 = await screen.app({ bundle_id: 'com.apple.TextEdit', window_id: 7 });
          await app1.observe();
          const app2 = await screen.app({ bundle_id: 'com.apple.TextEdit', window_id: 7 });
          const res = await app2.click(1);
          return res;
        })()"#,
    );
    let reference = json!({"id":"same-id","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    let bind1 = p.next_work();
    p.send(json!({"t":"reply","cellId":"rebind-cell-1","callId":bind1["callId"],"result":{"v":{"targetRef":reference,"windowId":7}}}));
    let obs = p.next_work();
    p.send(json!({"t":"reply","cellId":"rebind-cell-1","callId":obs["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs-1","indexedText":"[1] AXButton \"OK\"","elements":[{"index":1,"role":"AXButton","name":"OK","ref":{"id":"e1","targetId":"same-id","observationId":"obs-1","surfaceGeneration":1}}]}}}));
    let bind2 = p.next_work();
    p.send(json!({"t":"reply","cellId":"rebind-cell-1","callId":bind2["callId"],"result":{"v":{"targetRef":reference,"windowId":7}}}));
    let click = p.next_work();
    assert_eq!(
        click["method"], "click",
        "rebound app with matching id+gen should reuse observation for click(1): {click}"
    );
    p.send(json!({"t":"reply","cellId":"rebind-cell-1","callId":click["callId"],"result":{"v":{},"c":"confirmed","e":["driver:effect=confirmed"]}}));
    let result = p.next_work();
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(result["value"]["verdict"], "confirmed");
}

#[test]
fn screen_cell_supports_64_calls_and_refuses_65th_while_keeping_16_batch_cap() {
    let mut p = ChildProcess::new();
    p.cell(
        "calls-64",
        r#"return await (async () => {
          let ok = 0;
          for (let i = 0; i < 64; i++) {
            await screen.listTabs();
            ok++;
          }
          let limitCode = null;
          let nothingSent = null;
          try {
            await screen.listTabs();
          } catch (e) {
            limitCode = e.code;
            nothingSent = e.nothingSent;
          }
          return { ok, limitCode, nothingSent };
        })()"#,
    );
    for _ in 0..64 {
        let call = p.next_work();
        assert_eq!(call["method"], "list_tabs", "{call}");
        p.send(json!({"t":"reply","cellId":"calls-64","callId":call["callId"],"result":{"v":[]}}));
    }
    let result = p.next_work();
    assert_eq!(
        result["t"], "result",
        "65th call must be refused locally without dispatching: {result}"
    );
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(
        result["value"],
        json!({"ok": 64, "limitCode": "call_limit", "nothingSent": true})
    );
}

#[test]
fn tab_drag_scroll_observe_aside_parity_primitives() {
    let mut p = ChildProcess::new();
    p.cell(
        "aside-primitives",
        r#"return await (async () => {
          const tab = await screen.tab();
          const o1 = await tab.observe({ selector: '.ag-header' });
          const o2 = await tab.observe({ selector: '.ag-header', diff: true });
          const s1 = await tab.scroll({ x: 450, y: 770, deltaY: 1260, deltaX: 0 });
          const s2 = await tab.scroll({ x: 450, y: 770, scrollY: 400 });
          const d1 = await tab.drag({
            path: [
              { x: 480, y: 340 }, { x: 520, y: 366 }, { x: 570, y: 398 },
              { x: 620, y: 430 }, { x: 670, y: 462 }, { x: 720, y: 494 }, { x: 770, y: 525 }
            ],
            steps: 12,
          });
          const d2 = await tab.drag({ from: '#column-a', to: '#column-b', steps: 10 });
          const d3 = await tab.drag({ from: { x: 10, y: 20 }, to: { x: 200, y: 220 }, steps: 8 });

          const invalidChecks = [];
          for (const bad of [
            () => tab.observe({ scope: '#a', selector: '#b' }),
            () => tab.scroll({ x: 10, deltaY: 100 }),
            () => tab.scroll({ x: 10, y: 20, selector: '.foo', deltaY: 100 }),
            () => tab.scroll({ x: 10, y: 20 }),
            () => tab.drag({ path: [{ x: 1, y: 2 }] }),
            () => tab.drag({ path: [{ x: 1, y: 2 }, { x: 3, y: 4 }], steps: 0 }),
            () => tab.drag({ path: [{ x: 1, y: 2 }, { x: 3, y: 4 }], steps: 65 }),
            () => tab.drag({ from: '#a' }),
          ]) {
            try { await bad(); invalidChecks.push(false); }
            catch (e) { invalidChecks.push(e.code === 'invalid_argument' && e.nothingSent === true); }
          }
          return {
            o1HasRef: typeof o1.ref === 'function',
            o1Text: o1.text,
            o2Mode: o2.mode,
            s1Ok: s1.ok,
            s2Ok: s2.ok,
            d1Ok: d1.ok,
            d2Ok: d2.ok,
            d3Ok: d3.ok,
            allInvalidRefused: invalidChecks.every(Boolean),
          };
        })()"#,
    );
    let reference = json!({"id":"tab-1","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    let bind = p.next_work();
    p.send(json!({"t":"reply","cellId":"aside-primitives","callId":bind["callId"],"result":{"v":{"targetRef":reference,"tab":{"tabId":"t1"}}}}));

    let obs1 = p.next_work();
    assert_eq!(obs1["method"], "observe", "{obs1}");
    assert_eq!(obs1["args"][0]["scope"], ".ag-header", "{obs1}");
    p.send(json!({"t":"reply","cellId":"aside-primitives","callId":obs1["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs-1","mode":"full","indexedText":"[1] columnheader \"Name\"","elements":[{"index":1,"role":"columnheader","name":"Name","ref":{"targetId":"tab-1","observationId":"obs-1","frameId":"f","backendNodeId":10}}]}}}));

    let obs2 = p.next_work();
    assert_eq!(obs2["method"], "observe", "{obs2}");
    assert_eq!(obs2["args"][0]["scope"], ".ag-header", "{obs2}");
    assert_eq!(obs2["args"][0]["mode"], "diff", "{obs2}");
    assert_eq!(obs2["args"][0]["baseObservationId"], "obs-1", "{obs2}");
    p.send(json!({"t":"reply","cellId":"aside-primitives","callId":obs2["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs-2","mode":"diff","indexedText":"~ [1] columnheader \"Name\" [sorted]","elements":[{"index":1,"role":"columnheader","name":"Name","ref":{"targetId":"tab-1","observationId":"obs-2","frameId":"f","backendNodeId":10}}]}}}));

    let scr1 = p.next_work();
    assert_eq!(scr1["method"], "scroll", "{scr1}");
    assert_eq!(scr1["args"][0]["x"], 450, "{scr1}");
    assert_eq!(scr1["args"][0]["y"], 770, "{scr1}");
    assert_eq!(scr1["args"][0]["deltaY"], 1260, "{scr1}");
    assert_eq!(scr1["args"][0]["deltaX"], 0, "{scr1}");
    p.send(json!({"t":"reply","cellId":"aside-primitives","callId":scr1["callId"],"result":{"v":{},"c":"confirmed"}}));

    let scr2 = p.next_work();
    assert_eq!(scr2["method"], "scroll", "{scr2}");
    assert_eq!(scr2["args"][0]["x"], 450, "{scr2}");
    assert_eq!(scr2["args"][0]["y"], 770, "{scr2}");
    assert_eq!(scr2["args"][0]["deltaY"], 400, "{scr2}");
    p.send(json!({"t":"reply","cellId":"aside-primitives","callId":scr2["callId"],"result":{"v":{},"c":"confirmed"}}));

    let drg1 = p.next_work();
    assert_eq!(drg1["method"], "drag", "{drg1}");
    assert_eq!(
        drg1["args"][0]["path"].as_array().unwrap().len(),
        7,
        "{drg1}"
    );
    assert_eq!(drg1["args"][0]["steps"], 12, "{drg1}");
    assert_eq!(
        drg1["args"][0]["sourcePoint"],
        json!({"x": 480, "y": 340, "coordinateSpace": "css"}),
        "{drg1}"
    );
    assert_eq!(
        drg1["args"][0]["toPoint"],
        json!({"x": 770, "y": 525, "coordinateSpace": "css"}),
        "{drg1}"
    );
    p.send(json!({"t":"reply","cellId":"aside-primitives","callId":drg1["callId"],"result":{"v":{},"c":"confirmed"}}));

    let drg2 = p.next_work();
    assert_eq!(drg2["method"], "drag", "{drg2}");
    assert_eq!(drg2["args"][0]["sourceSelector"], "#column-a", "{drg2}");
    assert_eq!(
        drg2["args"][0]["destinationSelector"], "#column-b",
        "{drg2}"
    );
    assert_eq!(drg2["args"][0]["steps"], 10, "{drg2}");
    p.send(json!({"t":"reply","cellId":"aside-primitives","callId":drg2["callId"],"result":{"v":{},"c":"confirmed"}}));

    let drg3 = p.next_work();
    assert_eq!(drg3["method"], "drag", "{drg3}");
    assert_eq!(
        drg3["args"][0]["sourcePoint"],
        json!({"x": 10, "y": 20, "coordinateSpace": "css"}),
        "{drg3}"
    );
    assert_eq!(
        drg3["args"][0]["toPoint"],
        json!({"x": 200, "y": 220, "coordinateSpace": "css"}),
        "{drg3}"
    );
    assert_eq!(drg3["args"][0]["steps"], 8, "{drg3}");
    p.send(json!({"t":"reply","cellId":"aside-primitives","callId":drg3["callId"],"result":{"v":{},"c":"confirmed"}}));

    let result = p.next_work();
    assert_eq!(result["t"], "result", "{result}");
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(
        result["value"],
        json!({
            "o1HasRef": true,
            "o1Text": "[1] columnheader \"Name\"",
            "o2Mode": "diff",
            "s1Ok": true,
            "s2Ok": true,
            "d1Ok": true,
            "d2Ok": true,
            "d3Ok": true,
            "allInvalidRefused": true,
        })
    );
}

#[test]
fn tab_semantic_locators_survive_screenshot_and_cap_and_preserve_w1a_and_hardening() {
    let mut p = ChildProcess::new();
    p.cell(
        "semantic-locators",
        r#"return await (async () => {
          const tab = await screen.tab();
          const addBtns = tab.getByRole('button', { name: 'Add to cart', exact: true });
          const frozen = Object.isFrozen(addBtns);
          const count = await addBtns.count();
          const firstText = await addBtns.first().text();
          // Screenshot invalidates cached observation; locator must re-observe transparently.
          await tab.screenshot({ format: 'png' });
          const c1 = await addBtns.nth(1).click();
          const cFiltered = await tab.getByRole('button').filter({ hasText: 'Checkout' }).click();

          // CSS locator direct actions (fill/type/press) + filtered count/text/click.
          const f1 = await tab.locator('#user-name').fill('standard_user');
          const t1 = await tab.locator('#note').type('hello');
          const p1 = await tab.locator('#note').press('Enter');
          const todoCount = await tab.locator('.todo-list li').filter({ hasText: 'Buy milk' }).count();
          const todoText = await tab.locator('.todo-list li').filter({ hasText: 'Buy milk' }).first().text();

          // Cap truncation fallback: observe() omits button by cap -> fallback resolves via tab_evaluate.
          const capClick = await tab.getByRole('button', { name: 'Beyond Cap', exact: true }).click();

          // W1-A RefusedResult + throwOnRefusal preserved through locator.
          const refused = await tab.locator('#blocked').click();
          let threwOnOptIn = false;
          try {
            await tab.locator('#blocked').click({ throwOnRefusal: true });
          } catch (e) {
            threwOnOptIn = e.code === 'driver_refused' && e.rawCode === 'target_obscured' && e.nothingSent === true;
          }

          // Hardening: locator handle cannot be smuggled as plain data; invalid options refused unsent.
          let smuggleRefused = false;
          try { await tab.click({ role: addBtns }); }
          catch (e) { smuggleRefused = e.code === 'invalid_argument' && e.nothingSent === true; }
          let badOptRefused = false;
          try { tab.getByRole('button', { bogus: true }); }
          catch (e) { badOptRefused = e.code === 'invalid_argument' && e.nothingSent === true; }

          return {
            frozen, count, firstText,
            c1Ok: c1.ok, cFilteredOk: cFiltered.ok,
            f1Ok: f1.ok, t1Ok: t1.ok, p1Ok: p1.ok,
            todoCount, todoText, capClickOk: capClick.ok,
            refusedOk: refused.ok === false && refused.verdict === 'refused' && refused.refusalCode === 'target_obscured',
            threwOnOptIn, smuggleRefused, badOptRefused,
          };
        })()"#,
    );
    let reference = json!({"id":"tab-1","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    let bind = p.next_work();
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":bind["callId"],"result":{"v":{"targetRef":reference,"tab":{"tabId":"t1"}}}}));

    let make_obs = |obs_id: &str, truncated: bool| {
        json!({
            "targetRef": reference,
            "observationId": obs_id,
            "mode": "full",
            "truncated": truncated,
            "omitted": if truncated { json!([{"kind":"cap","count":300}]) } else { json!([]) },
            "indexedText": "[1] button \"Add to cart\"\n[2] button \"Add to cart\"\n[3] button \"Checkout\"",
            "elements": [
                {"index": 1, "role": "button", "name": "Add to cart", "ref": {"targetId":"tab-1","observationId":obs_id,"frameId":"f","backendNodeId":101}},
                {"index": 2, "role": "button", "name": "Add to cart", "ref": {"targetId":"tab-1","observationId":obs_id,"frameId":"f","backendNodeId":102}},
                {"index": 3, "role": "button", "name": "Checkout", "ref": {"targetId":"tab-1","observationId":obs_id,"frameId":"f","backendNodeId":103}}
            ]
        })
    };

    // 1. addBtns.count() observes once (and first().text() reuses fresh observation!).
    let obs1 = p.next_work();
    assert_eq!(obs1["method"], "observe", "{obs1}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":obs1["callId"],"result":{"v":make_obs("obs-1", false)}}));

    // 2. tab.screenshot({ format: 'png' }) retires seen.observation.
    let shot = p.next_work();
    assert_eq!(shot["method"], "screenshot", "{shot}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":shot["callId"],"result":{"v":{"imageRef":"img-1","observationId":"obs-shot","regionId":"reg-1"}}}));

    // 3. addBtns.nth(1).click() re-observes fresh obs-2 and clicks backendNodeId 102.
    let obs2 = p.next_work();
    assert_eq!(obs2["method"], "observe", "{obs2}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":obs2["callId"],"result":{"v":make_obs("obs-2", false)}}));
    let click1 = p.next_work();
    assert_eq!(click1["method"], "click", "{click1}");
    assert_eq!(click1["args"][0]["ref"]["backendNodeId"], 102, "{click1}");
    assert_eq!(
        click1["args"][0]["ref"]["observationId"], "obs-2",
        "{click1}"
    );
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":click1["callId"],"result":{"v":{},"c":"confirmed"}}));

    // 4. getByRole('button').filter({ hasText: 'Checkout' }).click() refreshes (dirty after click) & clicks 103.
    let obs3 = p.next_work();
    assert_eq!(obs3["method"], "observe", "{obs3}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":obs3["callId"],"result":{"v":make_obs("obs-3", false)}}));
    let click2 = p.next_work();
    assert_eq!(click2["method"], "click", "{click2}");
    assert_eq!(click2["args"][0]["ref"]["backendNodeId"], 103, "{click2}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":click2["callId"],"result":{"v":{},"c":"confirmed"}}));

    // 5. locator('#user-name').fill -> set_value directly.
    let fill = p.next_work();
    assert_eq!(fill["method"], "set_value", "{fill}");
    assert_eq!(fill["args"][0]["selector"], "#user-name", "{fill}");
    assert_eq!(fill["args"][0]["text"], "standard_user", "{fill}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":fill["callId"],"result":{"v":{},"c":"confirmed"}}));

    // 6. locator('#note').type -> type_text directly.
    let typ = p.next_work();
    assert_eq!(typ["method"], "type_text", "{typ}");
    assert_eq!(typ["args"][0]["selector"], "#note", "{typ}");
    assert_eq!(typ["args"][0]["text"], "hello", "{typ}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":typ["callId"],"result":{"v":{},"c":"confirmed"}}));

    // 7. locator('#note').press('Enter') -> click '#note' then press_key 'Enter'.
    let press_click = p.next_work();
    assert_eq!(press_click["method"], "click", "{press_click}");
    assert_eq!(press_click["args"][0]["selector"], "#note", "{press_click}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":press_click["callId"],"result":{"v":{},"c":"confirmed"}}));
    let press_key = p.next_work();
    assert_eq!(press_key["method"], "press_key", "{press_key}");
    assert_eq!(press_key["args"][0]["key"], "Enter", "{press_key}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":press_key["callId"],"result":{"v":{},"c":"confirmed"}}));

    // 8. locator('.todo-list li').filter({ hasText: 'Buy milk' }).count() & .first().text() via tab_evaluate.
    let eval_count = p.next_work();
    assert_eq!(eval_count["method"], "tab_evaluate", "{eval_count}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":eval_count["callId"],"result":{"v":{"result":{"status":"ok","count":1}}}}));
    let eval_text = p.next_work();
    assert_eq!(eval_text["method"], "tab_evaluate", "{eval_text}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":eval_text["callId"],"result":{"v":{"result":{"status":"ok","text":"Buy milk"}}}}));

    // 9. Cap truncation fallback on getByRole('button', { name: 'Beyond Cap', exact: true }).click().
    let obs_cap = p.next_work();
    assert_eq!(obs_cap["method"], "observe", "{obs_cap}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":obs_cap["callId"],"result":{"v":make_obs("obs-cap", true)}}));
    let eval_cap = p.next_work();
    assert_eq!(eval_cap["method"], "tab_evaluate", "{eval_cap}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":eval_cap["callId"],"result":{"v":{"result":{"status":"ok","selector":"html > :nth-child(2) > :nth-child(99)"}}}}));
    let click_cap = p.next_work();
    assert_eq!(click_cap["method"], "click", "{click_cap}");
    assert_eq!(
        click_cap["args"][0]["selector"], "html > :nth-child(2) > :nth-child(99)",
        "{click_cap}"
    );
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":click_cap["callId"],"result":{"v":{},"c":"confirmed"}}));

    // 10. W1-A Tier-2 RefusedResult & throwOnRefusal on locator.click().
    let tier2_refusal = json!({
        "v": null,
        "c": "refused",
        "e": ["driver:effect=refused"],
        "r": {
            "recoverable": true,
            "effectStarted": false,
            "nothingSent": true,
            "code": "driver_refused",
            "refusalCode": "target_obscured",
            "recoveryAction": "use_different_tool",
            "reason": "Covered by modal.",
            "nextStep": "Dismiss modal first."
        }
    });
    let click_ref1 = p.next_work();
    assert_eq!(click_ref1["method"], "click", "{click_ref1}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":click_ref1["callId"],"result":tier2_refusal}));
    let click_ref2 = p.next_work();
    assert_eq!(click_ref2["method"], "click", "{click_ref2}");
    p.send(json!({"t":"reply","cellId":"semantic-locators","callId":click_ref2["callId"],"result":tier2_refusal}));

    let result = p.next_work();
    assert_eq!(result["t"], "result", "{result}");
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(
        result["value"],
        json!({
            "frozen": true,
            "count": 2,
            "firstText": "Add to cart",
            "c1Ok": true,
            "cFilteredOk": true,
            "f1Ok": true,
            "t1Ok": true,
            "p1Ok": true,
            "todoCount": 1,
            "todoText": "Buy milk",
            "capClickOk": true,
            "refusedOk": true,
            "threwOnOptIn": true,
            "smuggleRefused": true,
            "badOptRefused": true,
        })
    );
}

#[test]
fn discover_unwraps_collection_shapes_and_two_arg_drag_accepts_xy_points() {
    let mut p = ChildProcess::new();
    p.cell(
        "discover-and-drag-xy",
        r#"return await (async () => {
          const d1 = await screen.discover();
          const d2 = await screen.discover();
          const tab = await screen.tab();
          const drg = await tab.drag({ x: 10, y: 20 }, { x: 200, y: 220 }, { steps: 6 });
          const mixed = await tab.drag({ x: 10, y: 20 }, '#target');
          return {
            apps1: d1.apps.map((a) => a.name),
            windows1: d1.windows.map((w) => w.window_id),
            tabs1: d1.tabs.map((t) => t.tabId),
            apps2: d2.apps.map((a) => a.name),
            windows2: d2.windows.map((w) => w.window_id),
            tabs2: d2.tabs.map((t) => t.tabId),
            drgOk: drg.ok,
            mixedOk: mixed.ok,
          };
        })()"#,
    );

    // First discover(): standard wrapper shapes ({ apps }, { windows }, { tabs }).
    let la1 = p.next_work();
    assert_eq!(la1["method"], "list_apps", "{la1}");
    p.send(json!({"t":"reply","cellId":"discover-and-drag-xy","callId":la1["callId"],"result":{"v":{"apps":[{"name":"Safari"}]}}}));
    let lw1 = p.next_work();
    assert_eq!(lw1["method"], "list_windows", "{lw1}");
    p.send(json!({"t":"reply","cellId":"discover-and-drag-xy","callId":lw1["callId"],"result":{"v":{"windows":[{"window_id":7}]}}}));
    let lt1 = p.next_work();
    assert_eq!(lt1["method"], "list_tabs", "{lt1}");
    p.send(json!({"t":"reply","cellId":"discover-and-drag-xy","callId":lt1["callId"],"result":{"v":{"tabs":[{"tabId":"tab-1"}]}}}));

    // Second discover(): { items } and direct array shapes.
    let la2 = p.next_work();
    p.send(json!({"t":"reply","cellId":"discover-and-drag-xy","callId":la2["callId"],"result":{"v":{"items":[{"name":"Notes"}]}}}));
    let lw2 = p.next_work();
    p.send(json!({"t":"reply","cellId":"discover-and-drag-xy","callId":lw2["callId"],"result":{"v":[{"window_id":9}]}}));
    let lt2 = p.next_work();
    p.send(json!({"t":"reply","cellId":"discover-and-drag-xy","callId":lt2["callId"],"result":{"v":{"items":[{"tabId":"tab-2"}]}}}));

    let reference = json!({"id":"tab-1","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    let bind = p.next_work();
    p.send(json!({"t":"reply","cellId":"discover-and-drag-xy","callId":bind["callId"],"result":{"v":{"targetRef":reference,"tab":{"tabId":"t1"}}}}));

    let drg = p.next_work();
    assert_eq!(drg["method"], "drag", "{drg}");
    assert_eq!(
        drg["args"][0]["sourcePoint"],
        json!({"x": 10, "y": 20, "coordinateSpace": "css"}),
        "{drg}"
    );
    assert_eq!(
        drg["args"][0]["toPoint"],
        json!({"x": 200, "y": 220, "coordinateSpace": "css"}),
        "{drg}"
    );
    assert_eq!(drg["args"][0]["steps"], 6, "{drg}");
    p.send(json!({"t":"reply","cellId":"discover-and-drag-xy","callId":drg["callId"],"result":{"v":{},"c":"confirmed"}}));

    let mixed = p.next_work();
    assert_eq!(mixed["method"], "drag", "{mixed}");
    assert_eq!(
        mixed["args"][0]["sourcePoint"],
        json!({"x": 10, "y": 20, "coordinateSpace": "css"}),
        "{mixed}"
    );
    assert_eq!(
        mixed["args"][0]["destinationSelector"], "#target",
        "{mixed}"
    );
    p.send(json!({"t":"reply","cellId":"discover-and-drag-xy","callId":mixed["callId"],"result":{"v":{},"c":"confirmed"}}));

    let result = p.next_work();
    assert_eq!(result["t"], "result", "{result}");
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(
        result["value"],
        json!({
            "apps1": ["Safari"],
            "windows1": [7],
            "tabs1": ["tab-1"],
            "apps2": ["Notes"],
            "windows2": [9],
            "tabs2": ["tab-2"],
            "drgOk": true,
            "mixedOk": true,
        })
    );
}

#[test]
fn c2_windowless_app_handle_and_dx_error_hints() {
    let mut p = ChildProcess::new();
    let reference = json!({"kind":"app","environmentId":"e","runId":"r","turnId":"t","id":"a-wl","generation":1});

    // 1. Running app with 0 windows binds window_id: 0 and exposes hasWindow === false (C2),
    // and DX hints guide observe({ query: { text } }) and app.bringToFront().
    p.cell(
        "windowless-bind",
        r#"
          const app = await screen.app({ bundleId: 'com.apple.TextEdit' });
          let textHint = null;
          try { await app.observe({ text: 'Hello' }); } catch (e) { textHint = e.message; }
          let fgHint = null;
          try { await app.click(1, { foreground: true }); } catch (e) { fgHint = e.message; }
          return { windowId: app.windowId, hasWindow: app.hasWindow, textHint, fgHint };
        "#,
    );
    let la = p.next_work();
    assert_eq!(la["method"], "list_apps");
    p.send(json!({"t":"reply","cellId":"windowless-bind","callId":la["callId"],"result":{"v":{"apps":[{"bundle_id":"com.apple.TextEdit","name":"TextEdit","pid":42,"running":true}]}}}));
    let lw = p.next_work();
    assert_eq!(lw["method"], "list_windows");
    p.send(json!({"t":"reply","cellId":"windowless-bind","callId":lw["callId"],"result":{"v":{"windows":[]}}}));
    let bind = p.next_work();
    assert_eq!(bind["method"], "bind_app");
    assert_eq!(bind["args"][0]["bundle_id"], "com.apple.TextEdit");
    assert_eq!(bind["args"][0]["window_id"], 0);
    p.send(json!({"t":"reply","cellId":"windowless-bind","callId":bind["callId"],"result":{"v":{"targetRef":reference,"windowId":0,"hasWindow":false}}}));
    let res = p.next_work();
    assert_eq!(res["status"], "completed", "{res}");
    assert_eq!(res["value"]["windowId"], 0);
    assert_eq!(res["value"]["hasWindow"], false);
    assert!(
        res["value"]["textHint"]
            .as_str()
            .unwrap_or("")
            .contains("observe({ query: { text } })"),
        "expected observe({{ query: {{ text }} }}) hint: {res}"
    );
    assert!(
        res["value"]["fgHint"]
            .as_str()
            .unwrap_or("")
            .contains("app.bringToFront()"),
        "expected app.bringToFront() hint: {res}"
    );

    // 2. Ambiguous multi-window error says "pass windowId" (camelCase JS API, thr_2f1197e5).
    p.cell(
        "ambiguous-window-id",
        r#"
          try { await screen.app({ bundleId: 'com.apple.TextEdit' }); return null; }
          catch (e) { return e.message; }
        "#,
    );
    let la2 = p.next_work();
    assert_eq!(la2["method"], "list_apps");
    p.send(json!({"t":"reply","cellId":"ambiguous-window-id","callId":la2["callId"],"result":{"v":{"apps":[{"bundle_id":"com.apple.TextEdit","name":"TextEdit","pid":42,"running":true}]}}}));
    let lw2 = p.next_work();
    assert_eq!(lw2["method"], "list_windows");
    p.send(json!({"t":"reply","cellId":"ambiguous-window-id","callId":lw2["callId"],"result":{"v":{"windows":[{"window_id":10,"pid":42,"title":"A"},{"window_id":11,"pid":42,"title":"B"}]}}}));
    let res2 = p.next_work();
    assert_eq!(res2["status"], "completed", "{res2}");
    let msg = res2["value"].as_str().unwrap_or("");
    assert!(
        msg.contains("pass windowId"),
        "expected camelCase 'pass windowId': {msg}"
    );
    assert!(
        !msg.contains("pass window_id"),
        "must not emit snake_case 'pass window_id': {msg}"
    );
}

#[test]
fn cua_n1_prelude_guards_mutations_forwards_candidates_and_updates_window_id() {
    let mut p = ChildProcess::new();
    p.cell(
        "cua-n1-prelude",
        r#"return await (async () => {
          const app = await screen.app({ bundleId: 'com.apple.TextEdit' });
          let mutErr = null;
          try {
            await app.click('Delete');
          } catch (e) {
            mutErr = {
              code: e.code,
              detail: e.detail,
              nothingSent: e.nothingSent,
              candidateWindows: e.candidateWindows,
            };
          }
          const obs = await app.observe();
          const afterObserve = {
            windowId: app.windowId,
            hasWindow: app.hasWindow,
            windowReplaced: obs.windowReplaced,
          };
          const refused = await app.menu(['File', 'Save']);
          return { mutErr, afterObserve, refused };
        })()"#,
    );

    // Implicit bind_app (`screen.app({ bundleId })` without windowId)
    let la = p.next_work();
    assert_eq!(la["method"], "list_apps");
    p.send(json!({"t":"reply","cellId":"cua-n1-prelude","callId":la["callId"],"result":{"v":{"apps":[{"bundle_id":"com.apple.TextEdit","name":"TextEdit","pid":42,"running":true}]}}}));
    let lw = p.next_work();
    assert_eq!(lw["method"], "list_windows");
    p.send(json!({"t":"reply","cellId":"cua-n1-prelude","callId":lw["callId"],"result":{"v":{"windows":[{"window_id":7,"pid":42,"title":"Open","is_on_screen":true}]}}}));
    let bind = p.next_work();
    assert_eq!(bind["method"], "bind_app");
    assert_eq!(bind["args"][0]["explicit_window_id"], json!(false));
    let ref_gen1 = json!({"id":"app-1","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"cua-n1-prelude","callId":bind["callId"],"result":{"v":{"targetRef":ref_gen1,"windowId":7}}}));

    // 1. Implicit pre-observe for `app.click('Delete')` MUST pass `noWindowReplace: true`
    // and fail closed with `candidateWindows` intact on `ScreenError` (never dispatching `click`).
    let pre_obs = p.next_work();
    assert_eq!(pre_obs["method"], "get_accessibility_tree");
    assert_eq!(
        pre_obs["args"][0]["noWindowReplace"],
        json!(true),
        "mutation pre-observe must forbid silent window rebind: {pre_obs}"
    );
    let err_payload = json!({
        "code": "target_missing",
        "message": "That window is closed; pick one from screen.discover().",
        "effectStarted": false,
        "detail": "window_gone",
        "candidateWindows": [{"windowId": 99, "title": "Untitled"}]
    });
    p.send(json!({"t":"reply","cellId":"cua-n1-prelude","callId":pre_obs["callId"],"error":err_payload}));

    // 2. Explicit read-only `app.observe()` does NOT set `noWindowReplace`, receives
    // `windowReplaced: { fromWindowId: 7, toWindowId: 99 }`, and updates `app.windowId` & `hasWindow`.
    let obs = p.next_work();
    assert_eq!(obs["method"], "get_accessibility_tree");
    assert!(obs["args"][0].get("noWindowReplace").is_none(), "{obs}");
    let ref_gen2 = json!({"id":"app-1","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":2});
    p.send(json!({"t":"reply","cellId":"cua-n1-prelude","callId":obs["callId"],"result":{"v":{
        "targetRef": ref_gen2,
        "observationId": "obs-2",
        "indexedText": "[1] AXTextArea \"Untitled\"",
        "elements": [{"index":1,"role":"AXTextArea","name":"Untitled","ref":{"id":"e1","targetId":"app-1","observationId":"obs-2","surfaceGeneration":2}}],
        "windowReplaced": {"fromWindowId": 7, "toWindowId": 99, "title": "Untitled"}
    }}}));

    // 3. Tier 2 mutation refusal forwards `candidateWindows` onto `RefusedResult`.
    let menu = p.next_work();
    assert_eq!(menu["method"], "invoke_menu");
    assert_eq!(menu["args"][0]["targetRef"]["generation"], json!(2));
    p.send(
        json!({"t":"reply","cellId":"cua-n1-prelude","callId":menu["callId"],"result":{
            "v": null,
            "c": "refused",
            "r": {
                "recoverable": true,
                "effectStarted": false,
                "nothingSent": true,
                "code": "window_not_key",
                "refusalCode": "window_not_key",
                "recoveryAction": "use_different_tool",
                "reason": "Window is not key.",
                "nextStep": "Observe the window.",
                "candidateWindows": [{"windowId": 101, "title": "Notes"}]
            }
        }}),
    );

    let res = p.next_work();
    assert_eq!(res["status"], "completed", "{res}");
    assert_eq!(res["value"]["mutErr"]["code"], json!("target_missing"));
    assert_eq!(res["value"]["mutErr"]["detail"], json!("window_gone"));
    assert_eq!(res["value"]["mutErr"]["nothingSent"], json!(true));
    assert_eq!(
        res["value"]["mutErr"]["candidateWindows"],
        json!([{"windowId": 99, "title": "Untitled"}])
    );
    assert_eq!(res["value"]["afterObserve"]["windowId"], json!(99));
    assert_eq!(res["value"]["afterObserve"]["hasWindow"], json!(true));
    assert_eq!(
        res["value"]["refused"]["candidateWindows"],
        json!([{"windowId": 101, "title": "Notes"}])
    );
}

#[test]
fn screen_app_host_sends_every_lookup_call_to_that_machine() {
    let mut p = ChildProcess::new();
    let reference = json!({"kind":"app","environmentId":"e","runId":"r","turnId":"t","id":"a-remote","generation":1});
    p.cell(
        "remote-bind",
        r#"
          let bad = null;
          try { await screen.app({ host: 5, name: 'TextEdit' }); } catch (e) { bad = e.code; }
          const app = await screen.app({ host: ' Mac B ', bundleId: 'com.apple.TextEdit' });
          await app.press("Enter");
          return { bad, windowId: app.windowId };
        "#,
    );
    let la = p.next_work();
    assert_eq!(la["method"], "list_apps");
    assert_eq!(la["args"][0], json!({"host": "Mac B"}), "{la}");
    p.send(json!({"t":"reply","cellId":"remote-bind","callId":la["callId"],"result":{"v":{"apps":[{"bundle_id":"com.apple.TextEdit","name":"TextEdit","pid":42,"running":true}]}}}));
    let lw = p.next_work();
    assert_eq!(lw["method"], "list_windows");
    assert_eq!(lw["args"][0], json!({"pid": 42, "host": "Mac B"}), "{lw}");
    p.send(json!({"t":"reply","cellId":"remote-bind","callId":lw["callId"],"result":{"v":{"windows":[{"window_id":10,"pid":42,"title":"A"}]}}}));
    let bind = p.next_work();
    assert_eq!(bind["method"], "bind_app");
    assert_eq!(bind["args"][0]["host"], "Mac B", "{bind}");
    assert_eq!(bind["args"][0]["window_id"], 10);
    p.send(json!({"t":"reply","cellId":"remote-bind","callId":bind["callId"],"result":{"v":{"targetRef":reference,"windowId":10,"pid":-1,"host":"Mac B"}}}));
    let click = p.next_work();
    assert_eq!(click["method"], "press_key", "{click}");
    assert!(
        click["args"][0].get("host").is_none(),
        "the bound target routes later calls: {click}"
    );
    p.send(json!({"t":"reply","cellId":"remote-bind","callId":click["callId"],"result":{"v":{}}}));
    let res = p.next_work();
    assert_eq!(res["status"], "completed", "{res}");
    assert_eq!(res["value"]["bad"], "invalid_argument", "{res}");
    assert_eq!(res["value"]["windowId"], 10);
}

#[test]
fn prelude_scroll_accepts_target_object_and_rejects_conflicts() {
    let mut p = ChildProcess::new();
    p.cell(
        "scroll-target",
        r#"return await (async () => {
          const tab = await screen.tab();
          const obs = await tab.observe();
          const sSel = await tab.scroll({ target: '#shadow-box', deltaY: 240 });
          const sNum = await tab.scroll({ target: 1, deltaY: 180 });
          const sHandle = await tab.scroll({ target: obs.ref(1), scrollY: 120 });
          const shot = await tab.screenshot();
          const sPt = await tab.scroll({ target: [400, 300], deltaX: 60 });

          const invalidChecks = [];
          for (const bad of [
            () => tab.scroll({ x: 10, y: 20, target: '#a', deltaY: 100 }),
            () => tab.scroll({ selector: '#a', target: '#b', deltaY: 100 }),
            () => tab.scroll({ x: 10, y: 20, selector: '#a', target: '#b', deltaY: 100 }),
            () => tab.scroll({ target: null, deltaY: 100 }),
          ]) {
            try { await bad(); invalidChecks.push(false); }
            catch (e) { invalidChecks.push(e.code === 'invalid_argument' && e.nothingSent === true); }
          }
          return {
            shotObs: shot.observationId,
            ok: [sSel.ok, sNum.ok, sHandle.ok, sPt.ok].every(Boolean),
            allInvalidRefused: invalidChecks.every(Boolean),
          };
        })()"#,
    );
    let reference = json!({"id":"tab-scroll","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    let bind = p.next_work();
    p.send(json!({"t":"reply","cellId":"scroll-target","callId":bind["callId"],"result":{"v":{"targetRef":reference,"tab":{"tabId":"t-scroll"}}}}));

    let obs = p.next_work();
    assert_eq!(obs["method"], "observe", "{obs}");
    let el_ref = json!({"targetId":"tab-scroll","observationId":"obs-s1","frameId":"f-main","backendNodeId":42});
    p.send(json!({"t":"reply","cellId":"scroll-target","callId":obs["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs-s1","mode":"full","indexedText":"[1] region \"Logs\"","elements":[{"index":1,"role":"region","name":"Logs","ref":el_ref}]}}}));

    let s_sel = p.next_work();
    assert_eq!(s_sel["method"], "scroll", "{s_sel}");
    assert_eq!(s_sel["args"][0]["selector"], "#shadow-box", "{s_sel}");
    assert_eq!(s_sel["args"][0]["deltaY"], 240, "{s_sel}");
    p.send(json!({"t":"reply","cellId":"scroll-target","callId":s_sel["callId"],"result":{"v":{"ok":true}}}));

    let s_num = p.next_work();
    assert_eq!(s_num["method"], "scroll", "{s_num}");
    assert_eq!(s_num["args"][0]["ref"], el_ref, "{s_num}");
    assert_eq!(s_num["args"][0]["deltaY"], 180, "{s_num}");
    p.send(json!({"t":"reply","cellId":"scroll-target","callId":s_num["callId"],"result":{"v":{"ok":true}}}));

    let s_handle = p.next_work();
    assert_eq!(s_handle["method"], "scroll", "{s_handle}");
    assert_eq!(s_handle["args"][0]["ref"], el_ref, "{s_handle}");
    assert_eq!(s_handle["args"][0]["deltaY"], 120, "{s_handle}");
    p.send(json!({"t":"reply","cellId":"scroll-target","callId":s_handle["callId"],"result":{"v":{"ok":true}}}));

    // A no-arg tab.screenshot() is one screenshot call (no observe before it); its image carries the point ids.
    let shot = p.next_work();
    assert_eq!(shot["method"], "screenshot", "{shot}");
    assert_eq!(shot["args"][0].get("screenshot"), None, "{shot}");
    p.send(json!({"t":"reply","cellId":"scroll-target","callId":shot["callId"],"result":{"v":{"observationId":"obs-img","regionId":"reg-1","imageRef":"img-1","width":800,"height":600,"scale":2}}}));

    let s_pt = p.next_work();
    assert_eq!(s_pt["method"], "scroll", "{s_pt}");
    assert_eq!(
        s_pt["args"][0]["point"],
        json!({"coordinateSpace":"screenshot","observationId":"obs-img","regionId":"reg-1","x":400,"y":300}),
        "{s_pt}"
    );
    assert_eq!(s_pt["args"][0]["deltaX"], 60, "{s_pt}");
    p.send(json!({"t":"reply","cellId":"scroll-target","callId":s_pt["callId"],"result":{"v":{"ok":true}}}));

    let res = p.next_work();
    assert_eq!(res["status"], "completed", "{res}");
    assert_eq!(res["value"]["ok"], json!(true), "{res}");
    assert_eq!(res["value"]["allInvalidRefused"], json!(true), "{res}");
}

// Live field retro 20261211.1 (slice S2): the observe option and cache rules the computer-use
// skill documents, pinned so the skill text cannot drift from the prelude.
#[test]
fn observe_option_rules_and_query_reads_replace_the_cached_tree() {
    let mut p = ChildProcess::new();
    p.cell(
        "observe-rules",
        r#"return await (async () => {
          const app = await screen.app({ bundle_id: 'com.apple.finder', window_id: 7 });
          const codes = {};
          try { await app.observe({ within: 1 }); } catch (e) { codes.withinFirst = e.code + ':' + e.nothingSent; }
          try { await app.observe({ depth: 2, query: { role: 'AXRow' } }); } catch (e) { codes.depthAndQuery = e.code + ':' + e.nothingSent; }
          try { await app.observe({ after: 3, within: 1 }); } catch (e) { codes.afterAndWithin = e.code + ':' + e.nothingSent; }
          await app.observe({ depth: 3 });
          const before = await app.selectText({ id: 'NameField' }, 'report', { occurrence: 1 });
          await app.observe({ query: { role: 'AXRow' } });
          try { await app.selectText({ id: 'NameField' }, 'report'); } catch (e) { codes.idOutsideQuery = e.code + ':' + e.nothingSent; }
          return { codes, before: before.verdict };
        })()"#,
    );
    let bind = p.next_work();
    let reference = json!({"id":"app-1","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"observe-rules","callId":bind["callId"],"result":{"v":{"targetRef":reference,"windowId":7}}}));
    let full = p.next_work();
    assert_eq!(full["method"], "get_accessibility_tree", "{full}");
    assert_eq!(full["args"][0]["depth"], 3, "{full}");
    p.send(json!({"t":"reply","cellId":"observe-rules","callId":full["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs-full","indexedText":"- [1] AXTextField \"Name\"\n- [2] AXRow \"a.txt\"","elements":[
        {"index":1,"role":"AXTextField","name":"Name","id":"NameField","ref":{"id":"e1","targetId":"app-1","observationId":"obs-full","surfaceGeneration":1}},
        {"index":2,"role":"AXRow","name":"a.txt","ref":{"id":"e2","targetId":"app-1","observationId":"obs-full","surfaceGeneration":1}}
    ]}}}));
    // selectText names the field by id from the full read; occurrence is zero-based and sent as is.
    let select = p.next_work();
    assert_eq!(select["method"], "select_text", "{select}");
    assert_eq!(select["args"][0]["occurrence"], 1, "{select}");
    assert_eq!(select["args"][0]["text"], "report", "{select}");
    p.send(json!({"t":"reply","cellId":"observe-rules","callId":select["callId"],"result":{"v":{"selected":true},"c":"confirmed","e":["driver:effect=confirmed"]}}));
    let query = p.next_work();
    assert_eq!(query["method"], "get_accessibility_tree", "{query}");
    assert_eq!(query["args"][0]["mode"], "query", "{query}");
    p.send(json!({"t":"reply","cellId":"observe-rules","callId":query["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs-query","indexedText":"- [2] AXRow \"a.txt\"","elements":[
        {"index":2,"role":"AXRow","name":"a.txt","ref":{"id":"e9","targetId":"app-1","observationId":"obs-query","surfaceGeneration":1}}
    ]}}}));
    let result = p.next_work();
    assert_eq!(result["t"], "result", "{result}");
    assert_eq!(result["status"], "completed", "{result}");
    let codes = &result["value"]["codes"];
    assert_eq!(codes["withinFirst"], "stale_reference:true", "{result}");
    assert_eq!(codes["depthAndQuery"], "invalid_argument:true", "{result}");
    assert_eq!(codes["afterAndWithin"], "invalid_argument:true", "{result}");
    // The query read replaced the cached tree: the id from the full read no longer resolves.
    assert_eq!(codes["idOutsideQuery"], "target_missing:true", "{result}");
    assert_eq!(result["value"]["before"], "confirmed", "{result}");

    // Uncaught, the same prelude refusal fails the cell with no code of its own (the host
    // classifies that as script_error).
    p.cell(
        "observe-uncaught",
        r#"return await (async () => {
          const app = await screen.app({ bundle_id: 'com.apple.finder', window_id: 7 });
          return await app.observe({ depth: 2, query: { role: 'AXRow' } });
        })()"#,
    );
    let rebind = p.next_work();
    p.send(json!({"t":"reply","cellId":"observe-uncaught","callId":rebind["callId"],"result":{"v":{"targetRef":reference,"windowId":7}}}));
    let failed = p.next_work();
    assert_eq!(failed["t"], "result", "{failed}");
    assert_eq!(failed["status"], "failed", "{failed}");
    assert!(failed["error"].get("code").is_none(), "{failed}");
}

// Live field retro 20261211.1 (slice M1): a refusal's sub-reason reaches the cell as detail.
#[test]
fn refused_result_carries_the_hosts_detail_and_throws_it() {
    let mut p = ChildProcess::new();
    p.cell(
        "save-panel-detail",
        r#"return await (async () => {
          const app = await screen.app({ bundle_id: 'com.apple.TextEdit', window_id: 7 });
          await app.observe();
          const r1 = await app.type('.secret', 1);
          let thrown = null;
          try { await app.type('.secret', 1, { throwOnRefusal: true }); } catch (e) { thrown = { code: e.code, detail: e.detail, rawCode: e.rawCode }; }
          const r3 = await app.type('plain', 1);
          return { r1, thrown, r3 };
        })()"#,
    );
    let bind = p.next_work();
    let reference = json!({"id":"app-1","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"save-panel-detail","callId":bind["callId"],"result":{"v":{"targetRef":reference,"windowId":7}}}));
    let obs = p.next_work();
    p.send(json!({"t":"reply","cellId":"save-panel-detail","callId":obs["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs-1","indexedText":"- [1] AXTextField \"Save As:\"","elements":[{"index":1,"role":"AXTextField","name":"Save As:","ref":{"id":"e1","targetId":"app-1","observationId":"obs-1","surfaceGeneration":1}}]}}}));
    let refused = |detail: Option<&str>| {
        let mut r = json!({
            "recoverable": true, "effectStarted": false, "nothingSent": true,
            "code": "driver_refused", "refusalCode": "save_panel_restricted",
            "recoveryAction": "use_different_tool",
            "reason": "The Open/Save panel refused a name or path that starts with a dot or has a '..' segment; nothing was sent.",
            "nextStep": "Use a visible name."
        });
        if let Some(detail) = detail {
            r["detail"] = json!(detail);
        }
        json!({"v": null, "c": "refused", "e": ["driver:code=save_panel_restricted"], "r": r})
    };
    for detail in [
        Some("dotfile_or_traversal"),
        Some("dotfile_or_traversal"),
        None,
    ] {
        let call = p.next_work();
        assert_eq!(call["method"], "type_text", "{call}");
        p.send(json!({"t":"reply","cellId":"save-panel-detail","callId":call["callId"],"result":refused(detail)}));
    }
    let result = p.next_work();
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(result["value"]["r1"]["verdict"], "refused", "{result}");
    assert_eq!(
        result["value"]["r1"]["refusalCode"], "save_panel_restricted",
        "{result}"
    );
    assert_eq!(
        result["value"]["r1"]["detail"], "dotfile_or_traversal",
        "{result}"
    );
    assert_eq!(
        result["value"]["thrown"]["detail"], "dotfile_or_traversal",
        "{result}"
    );
    assert_eq!(
        result["value"]["thrown"]["rawCode"], "save_panel_restricted",
        "{result}"
    );
    // Without a host detail the result has no detail key and a throw keeps the refusal code.
    assert!(result["value"]["r3"].get("detail").is_none(), "{result}");
}

#[test]
fn select_option_sends_the_title_and_refuses_bad_options_unsent() {
    let mut p = ChildProcess::new();
    p.cell(
        "select-option",
        r#"return await (async () => {
          const app = await screen.app({ bundle_id: 'com.example.editor', window_id: 7 });
          await app.observe();
          const codes = [];
          for (const call of [() => app.selectOption(1, ''), () => app.selectOption(1, 'Red', { match: 'fuzzy' }),
            () => app.selectOption([1, 2], 'Red'), () => app.selectOption(1, 'Red', { mach: 'prefix' })]) {
            try { await call(); codes.push('sent'); } catch (e) { codes.push(e.code + ':' + e.nothingSent); }
          }
          const done = await app.selectOption(1, 'Re', { match: 'prefix' });
          return { codes, verdict: done.verdict };
        })()"#,
    );
    let bind = p.next_work();
    let reference = json!({"id":"app-1","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"select-option","callId":bind["callId"],"result":{"v":{"targetRef":reference,"windowId":7}}}));
    let read = p.next_work();
    p.send(json!({"t":"reply","cellId":"select-option","callId":read["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","indexedText":"- [1] AXPopUpButton \"Color\"","elements":[
        {"index":1,"role":"AXPopUpButton","name":"Color","ref":{"id":"e1","targetId":"app-1","observationId":"obs","surfaceGeneration":1}}
    ]}}}));
    let select = p.next_work();
    assert_eq!(select["method"], "select_option", "{select}");
    assert_eq!(select["args"][0]["title"], "Re", "{select}");
    assert_eq!(select["args"][0]["match"], "prefix", "{select}");
    assert_eq!(select["args"][0]["elementRef"]["id"], "e1", "{select}");
    p.send(json!({"t":"reply","cellId":"select-option","callId":select["callId"],"result":{"v":{"status":"selected"},"c":"confirmed","e":["observed:dropdown_selected"]}}));
    let result = p.next_work();
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(result["value"]["verdict"], "confirmed", "{result}");
    assert_eq!(
        result["value"]["codes"],
        json!([
            "invalid_argument:true",
            "invalid_argument:true",
            "invalid_argument:true",
            "invalid_argument:true"
        ]),
        "{result}"
    );
}

/// Binds an app and answers its first observe with a Save button, a Name field and a Delete button
/// in each of two rows.
fn bind_people_window(p: &mut ChildProcess, cell: &str) -> Value {
    let bind = p.next_work();
    let reference = json!({"id":"app-1","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":cell,"callId":bind["callId"],"result":{"v":{"targetRef":reference,"windowId":7}}}));
    let read = p.next_work();
    assert_eq!(read["method"], "get_accessibility_tree", "{read}");
    let element = |index: u64, role: &str, name: &str| json!({"index":index,"role":role,"name":name,"ref":{"id":format!("e{index}"),"targetId":"app-1","observationId":"obs-1","surfaceGeneration":1}});
    p.send(json!({"t":"reply","cellId":cell,"callId":read["callId"],"result":{"v":{
        "targetRef":reference,"observationId":"obs-1","indexedText":"[1] AXButton \"Save\"",
        "elements":[element(1,"AXButton","Save"),element(2,"AXTextField","Name"),element(3,"AXButton","Delete"),element(4,"AXButton","Delete")]
    }}}));
    reference
}

fn answer(p: &mut ChildProcess, cell: &str, call: &Value, answer: Value) {
    let mut reply = json!({"t":"reply","cellId":cell,"callId":call["callId"]});
    reply
        .as_object_mut()
        .unwrap()
        .extend(answer.as_object().unwrap().clone());
    p.send(reply);
}

#[test]
fn app_batch_sends_decided_steps_as_one_marked_group() {
    let mut p = ChildProcess::new();
    p.cell(
        "app-batch",
        r#"return await (async () => {
          const app = await screen.app({ bundle_id: 'com.example.People', window_id: 7 });
          const obs = await app.observe();
          return await app.batch([
            { method: 'setValue', target: obs.ref(2), value: 'Ada' },
            { method: 'click', target: { name: 'Delete', rowAnchor: 'Bob' } },
            { method: 'menu', path: ['File', 'Save'] },
            { method: 'press', key: 'Tab' },
          ], { settle: true, observeDiff: true });
        })()"#,
    );
    let reference = bind_people_window(&mut p, "app-batch");
    let calls: Vec<Value> = (0..4).map(|_| p.next_work()).collect();
    let methods: Vec<&str> = calls.iter().filter_map(|c| c["method"].as_str()).collect();
    assert_eq!(methods, ["set_value", "click", "invoke_menu", "press_key"]);
    for (index, call) in calls.iter().enumerate() {
        let mut marker = json!({"index":index,"size":4,"steps":true});
        if index == 3 {
            marker["settle"] = json!(true);
        }
        assert_eq!(call["args"][0]["batch"], marker, "{call}");
    }
    assert_eq!(calls[0]["args"][0]["elementRef"]["id"], "e2");
    // The host picks among the controls that fit; the reference names none on its own.
    let anchored = &calls[1]["args"][0]["elementRef"];
    assert_eq!(anchored["id"], "");
    assert_eq!(
        anchored["anchor"],
        json!({"candidateIds":["e3","e4"],"rowAnchor":"Bob"})
    );
    for (index, call) in calls.iter().enumerate() {
        let settle = json!({"settled":true,"outcome":"settled","reason":"quiet_window","observed_quiet_ms":80,"samples":3,"settleMode":"native"});
        let mut value = json!({"stepIndex":index});
        if index == 3 {
            value["settle"] = settle;
        }
        let verdict = if index == 3 {
            "unverifiable"
        } else {
            "confirmed"
        };
        answer(
            &mut p,
            "app-batch",
            call,
            json!({"result":{"v":value,"c":verdict}}),
        );
    }
    let read = p.next_work();
    assert_eq!(read["method"], "get_accessibility_tree", "{read}");
    answer(
        &mut p,
        "app-batch",
        &read,
        json!({"result":{"v":{"targetRef":reference,"observationId":"obs-2","indexedText":"[1] AXButton \"Save\"","elements":[]}}}),
    );
    let result = p.next_work();
    assert_eq!(result["status"], "completed", "{result}");
    let value = &result["value"];
    assert_eq!(value["ok"], true, "{value}");
    assert_eq!(value["verdict"], "unverifiable");
    assert_eq!(value["completedSteps"], 4);
    assert_eq!(
        value["settle"],
        json!({"settled":true,"outcome":"settled","reason":"quiet_window","quietMs":80,"watched":"events"})
    );
    assert_eq!(value["steps"][1]["method"], "click");
    assert_eq!(value["steps"][1]["verdict"], "confirmed");
    assert_eq!(value["observation"]["observationId"], "obs-2");
}

#[test]
fn app_batch_reports_each_step_when_one_stops_it() {
    let mut p = ChildProcess::new();
    p.cell(
        "app-batch-stop",
        r#"return await (async () => {
          const app = await screen.app({ bundle_id: 'com.example.People', window_id: 7 });
          await app.observe();
          const steps = [{ method: 'click', target: 1 }, { method: 'type', target: 2, text: 'Ada' }, { method: 'press', key: 'Tab' }];
          const stopped = await app.batch(steps);
          const quiet = await app.batch(steps);
          let refused;
          try { await app.batch(steps); } catch (error) { refused = { code: error.code, nothingSent: error.nothingSent }; }
          return { stopped, quiet, refused };
        })()"#,
    );
    bind_people_window(&mut p, "app-batch-stop");
    let not_run = || json!({"error":{"code":"not_run","message":"An earlier step failed.","effectStarted":false}});
    let done = |verdict: &str| json!({"result":{"v":{},"c":verdict}});
    for answers in [
        [
            done("confirmed"),
            json!({"error":{"code":"unknown_outcome","message":"It may have landed.","effectStarted":true}}),
            not_run(),
        ],
        [done("suspected_noop"), not_run(), not_run()],
        [
            not_run(),
            json!({"error":{"code":"secure_field","message":"A password field.","effectStarted":false}}),
            not_run(),
        ],
    ] {
        let calls: Vec<Value> = (0..3).map(|_| p.next_work()).collect();
        for (call, reply) in calls.iter().zip(answers) {
            assert_eq!(call["t"], "call", "{call}");
            answer(&mut p, "app-batch-stop", call, reply);
        }
    }
    let result = p.next_work();
    assert_eq!(result["status"], "completed", "{result}");
    let stopped = &result["value"]["stopped"];
    assert_eq!(stopped["ok"], false);
    assert_eq!(stopped["halted"], true);
    assert_eq!(stopped["completedSteps"], 1);
    assert_eq!(stopped["verdict"], "unknown_outcome");
    assert_eq!(stopped["nothingSent"], false);
    assert_eq!(stopped["steps"][1]["nothingSent"], false);
    assert_eq!(stopped["steps"][2]["verdict"], "not_run");
    assert_eq!(stopped["steps"][2]["nothingSent"], true);
    let quiet = &result["value"]["quiet"];
    assert_eq!(quiet["verdict"], "suspected_noop", "{quiet}");
    assert_eq!(quiet["halted"], true);
    assert_eq!(
        result["value"]["refused"],
        json!({"code":"secure_field","nothingSent":true})
    );
}

#[test]
fn app_batch_refuses_bad_steps_before_any_goes_out() {
    let mut p = ChildProcess::new();
    p.cell(
        "app-batch-bad",
        r#"return await (async () => {
          const app = await screen.app({ bundle_id: 'com.example.People', window_id: 7 });
          await app.observe();
          const good = { method: 'click', target: 1 };
          const out = [];
          for (const steps of [
            [],
            Array.from({ length: 26 }, () => good),
            [good, { method: 'fillSecret', target: 2, secretRef: 's' }],
            [good, { method: 'fillLogin', secretRef: 's' }],
            [good, { method: 'drag', target: 2 }],
            [good, { method: 'bringToFront' }],
            [good, { method: 'click', target: [4, 5] }],
            [good, { method: 'press', key: 'a', delivery_mode: 'foreground' }],
            [good, { method: 'press', key: 'q', destructive: true }],
            [good, { method: 'click', target: 99 }],
            [good, { method: 'click', target: 'Delete' }],
            [good, { method: 'click', target: { name: 'Delete', nearLabel: '' } }],
            'click',
          ]) {
            try { await app.batch(steps); out.push('sent'); }
            catch (error) { out.push(error.nothingSent === true ? error.code : 'maybe sent'); }
          }
          const one = await app.batch([good]);
          return { out, one: one.steps.length };
        })()"#,
    );
    bind_people_window(&mut p, "app-batch-bad");
    // Nothing went out for any refused batch: the next call is the one good step.
    let call = p.next_work();
    assert_eq!(call["method"], "click", "{call}");
    assert_eq!(
        call["args"][0]["batch"],
        json!({"index":0,"size":1,"steps":true})
    );
    answer(
        &mut p,
        "app-batch-bad",
        &call,
        json!({"result":{"v":{},"c":"confirmed"}}),
    );
    let result = p.next_work();
    let out: Vec<&str> = result["value"]["out"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(out.len(), 13, "{result}");
    assert!(
        !out.contains(&"sent") && !out.contains(&"maybe sent"),
        "{out:?}"
    );
    assert_eq!(out[10], "target_ambiguous", "{out:?}");
    assert_eq!(result["value"]["one"], 1);
}

/// Binds an app, answers one observe(), then answers each later call from `replies`, and returns
/// the cell's value with the arguments of every call.
fn delta_cell(id: &str, code: &str, replies: Vec<Value>) -> (Value, Vec<Value>) {
    let mut p = ChildProcess::new();
    p.cell(id, &format!("const app = await screen.app(); {code}"));
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":id,"callId":bind["callId"],"result":{"v":{"targetRef":reference}}}));
    let mut replies = replies.into_iter();
    let mut calls = Vec::new();
    loop {
        let frame = p.next_work();
        if frame["t"] != "call" {
            assert_eq!(frame["t"], "result", "{frame}");
            assert!(replies.next().is_none(), "every reply is used: {calls:?}");
            return (frame["value"].clone(), calls);
        }
        let mut value = replies
            .next()
            .unwrap_or_else(|| panic!("unexpected call {frame}"));
        if value.get("observationId").is_some() && value["basis"] != "notifications" {
            value["targetRef"] = reference.clone();
        }
        calls.push(json!([frame["method"], frame["args"][0]]));
        p.send(json!({"t":"reply","cellId":id,"callId":frame["callId"],"result":{"v":value}}));
    }
}

fn seen(id: &str, name: &str) -> Value {
    json!({"observationId":id,"mode":"full","indexedText":"- [1] AXButton","elements":[
        {"index":1,"name":name,"role":"AXButton","ref":{"targetId":"one","observationId":id,"index":1}}]})
}

#[test]
fn delta_reads_keep_the_latest_observation_when_nothing_was_read() {
    let quiet = json!({"mode":"diff","observationId":"0b9ad3f6-5a0c-4d55-9f5b-0b8d3a1f7c11","axRevision":"a1b2c3d4.128",
        "unchanged":true,"basis":"notifications","treeAgeMs":412,"nodeDelta":{"added":[],"changed":[],"removed":[]},"ms":2,"phases":{"driver":1}});
    let first = seen("0b9ad3f6-5a0c-4d55-9f5b-0b8d3a1f7c11", "Apply");
    let (value, calls) = delta_cell(
        "delta-quiet",
        "await app.observe(); const d = await app.observe({ mode: 'diff', deltaOnly: true }); await app.click(d.ref(1)); await app.click(1); return d;",
        vec![first.clone(), quiet, json!({}), json!({})],
    );
    assert_eq!(value["unchanged"], true);
    assert_eq!(value["axRevision"], "a1b2c3d4.128");
    assert_eq!(
        (&value["basis"], &value["treeAgeMs"]),
        (&json!("notifications"), &json!(412))
    );
    assert_eq!(
        (&value["added"], &value["changed"], &value["removed"]),
        (&json!([]), &json!([]), &json!([]))
    );
    assert_eq!(
        value["text"],
        "No accessibility change reported since the tree read 412 ms ago."
    );
    // Four bytes to a token: under 150 tokens.
    assert!(
        value.to_string().len() < 600,
        "{} bytes",
        value.to_string().len()
    );
    assert_eq!(calls[1][0], "get_accessibility_tree");
    let asked = &calls[1][1];
    assert_eq!(
        (
            &asked["mode"],
            &asked["deltaOnly"],
            &asked["baseObservationId"]
        ),
        (&json!("diff"), &json!(true), &first["observationId"])
    );
    for click in &calls[2..] {
        assert_eq!(
            click[1]["elementRef"], first["elements"][0]["ref"],
            "refs and numbers still name the same element"
        );
    }
}

#[test]
fn delta_reads_after_a_change_return_only_the_nodes() {
    let mut changed = seen("new", "Applied");
    changed["mode"] = json!("full");
    changed["indexedText"] = json!("the whole tree");
    changed.as_object_mut().unwrap().extend(
        json!({"unchanged":false,"basis":"tree","axRevision":"a.2","nodeDelta":{"added":[],"changed":[{"index":1,"role":"AXButton","name":"Applied"}],"removed":[4]},
            "otherChanges":"+ Saved","renumbered":true,"resetReason":"full read: snapshot expired"}).as_object().unwrap().clone(),
    );
    let (value, calls) = delta_cell(
        "delta-changed",
        "await app.observe(); const d = await app.observe({ deltaOnly: true }); await app.click(1); return d;",
        vec![seen("old", "Apply"), changed, json!({})],
    );
    assert_eq!(
        value,
        json!({"mode":"diff","observationId":"new","axRevision":"a.2","unchanged":false,"basis":"tree","added":[],
            "changed":[{"index":1,"role":"AXButton","name":"Applied"}],"removed":[4],"renumbered":true,"text":"0 added, 1 changed, 1 removed\n+ Saved"})
    );
    assert_eq!(
        calls[2][1]["elementRef"]["observationId"], "new",
        "numbers come from the new read"
    );
}

#[test]
fn delta_reads_fall_back_on_hosts_without_them_and_refuse_other_options() {
    let mut old_host = seen("new", "Apply");
    old_host["mode"] = json!("diff");
    old_host["indexedText"] = json!("~ [1] AXButton \"Apply\"");
    let (value, _) = delta_cell(
        "delta-old-host",
        "await app.observe(); return await app.observe({ mode: 'diff', deltaOnly: true });",
        vec![seen("old", "Apply"), old_host],
    );
    assert_eq!(
        value,
        json!({"mode":"diff","observationId":"new","unchanged":false,"added":[],"changed":[],"removed":[],
            "resetReason":"this host has no delta reads","text":"~ [1] AXButton \"Apply\""})
    );
    let (value, calls) = delta_cell(
        "delta-options",
        r#"const codes = [];
        for (const bad of [{deltaOnly:false},{deltaOnly:'true'},{mode:'full',deltaOnly:true},{mode:'query',deltaOnly:true},
          {deltaOnly:true,diff:false},{deltaOnly:true,depth:2},{deltaOnly:true,query:{text:'a'}},{deltaOnly:true,baseObservationId:'x'}]) {
          try { await app.observe(bad); codes.push('sent'); } catch (e) { codes.push(e.code + ':' + e.nothingSent); }
        }
        return [...new Set(codes)];"#,
        vec![],
    );
    assert_eq!(value, json!(["invalid_argument:true"]));
    assert!(calls.is_empty());
}

#[test]
fn find_text_reads_once_first_and_returns_a_target_click_takes() {
    let mut p = ChildProcess::new();
    p.cell(
        "find-text",
        r#"return await (async () => {
          const app = await screen.app({ bundle_id: 'com.example.editor', window_id: 7 });
          const codes = [];
          for (const call of [() => app.findText('a'.repeat(257)), () => app.findText('Save', { accuracy: 'best' }),
            () => app.findText('Save', { languages: [] }), () => app.findText('Save', { languages: ['ko KR'] }),
            () => app.findText('Save', { caseSensitive: 1 }), () => app.findText('Save', { timeoutMs: 3001 }),
            () => app.findText('Save', { timeout: 500 })]) {
            try { await call(); codes.push('sent'); } catch (e) { codes.push(e.code + ':' + e.nothingSent); }
          }
          const hit = await app.findText('Save', { languages: ['ko-KR'], timeoutMs: 900 });
          await app.click(hit.matches[0].target);
          const none = await app.findText('Save');
          return { codes, ok: hit.ok, unique: hit.unique, none };
        })()"#,
    );
    let bind = p.next_work();
    let reference = json!({"id":"app-1","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.send(json!({"t":"reply","cellId":"find-text","callId":bind["callId"],"result":{"v":{"targetRef":reference,"windowId":7}}}));
    let read = p.next_work();
    assert_eq!(read["method"], "get_accessibility_tree", "{read}");
    p.send(json!({"t":"reply","cellId":"find-text","callId":read["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","indexedText":"- [1] AXGroup","elements":[
        {"index":1,"role":"AXGroup","name":"","ref":{"id":"e1","targetId":"app-1","observationId":"obs","surfaceGeneration":1}}
    ]}}}));
    let find = p.next_work();
    assert_eq!(find["method"], "find_text", "{find}");
    assert_eq!(find["args"][0]["query"], "Save", "{find}");
    assert_eq!(find["args"][0]["languages"], json!(["ko-KR"]), "{find}");
    assert_eq!(find["args"][0]["timeoutMs"], 900, "{find}");
    p.send(json!({"t":"reply","cellId":"find-text","callId":find["callId"],"result":{"v":{
        "unique":true,"total":1,"truncated":false,"timedOut":false,"warming":false,
        "matches":[{"text":"Save","line":"Save","confidence":0.5,"exact":true,"target":{"window":[220,106]}}]
    }}}));
    let click = p.next_work();
    assert_eq!(click["method"], "click", "{click}");
    assert_eq!(click["args"][0]["x"], 220, "{click}");
    assert_eq!(click["args"][0]["y"], 106, "{click}");
    assert_eq!(
        click["args"][0]["coordinate_space"], "window_points",
        "{click}"
    );
    p.send(json!({"t":"reply","cellId":"find-text","callId":click["callId"],"result":{"v":{},"c":"confirmed","e":[]}}));
    let again = p.next_work();
    assert_eq!(again["method"], "find_text", "one read is enough: {again}");
    p.send(json!({"t":"reply","cellId":"find-text","callId":again["callId"],"result":{"v":null,"c":"refused","e":[],"r":{
        "recoverable":true,"effectStarted":false,"nothingSent":true,"code":"unsupported",
        "refusalCode":"find_text_unsupported","recoveryAction":"use_different_tool","reason":"r","nextStep":"n"
    }}}));
    let result = p.next_work();
    assert_eq!(result["status"], "completed", "{result}");
    let value = &result["value"];
    assert_eq!(
        (&value["ok"], &value["unique"]),
        (&json!(true), &json!(true)),
        "{result}"
    );
    assert_eq!(
        value["codes"],
        json!(vec!["invalid_argument:true"; 7]),
        "{result}"
    );
    assert_eq!(value["none"]["ok"], false, "{result}");
    assert_eq!(
        value["none"]["refusalCode"], "find_text_unsupported",
        "{result}"
    );
    assert_eq!(value["none"]["nothingSent"], true, "{result}");
    assert!(value["none"].get("unique").is_none(), "{result}");
}

#[test]
fn a_cell_reads_state_marks_and_adapts_to_a_disabled_menu_item() {
    let mut p = ChildProcess::new();
    p.cell(
        "menu-off",
        r#"
          const app = await screen.app({ bundleId: 'com.apple.TextEdit', windowId: 7 });
          const seen = (await app.observe()).indexedText;
          const refused = await app.menu(['File', 'Revert To']);
          let thrown = null;
          try { await app.menu(['File', 'Revert To'], { throwOnRefusal: true }); }
          catch (e) { thrown = { rawCode: e.rawCode, nothingSent: e.nothingSent, nextStep: e.nextStep }; }
          return { seen, refused, thrown };
        "#,
    );
    let reference = json!({"id":"app-1","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    let bind = p.next_work();
    assert_eq!(bind["method"], "bind_app", "{bind}");
    p.send(json!({"t":"reply","cellId":"menu-off","callId":bind["callId"],"result":{"v":{"targetRef":reference,"windowId":7}}}));
    let obs = p.next_work();
    let text = "- [1] AXCheckBox \"Wi-Fi\" [on]\n- [2] AXButton (Bluetooth) [off]\n- [3] AXRadioButton \"General\" [selected]";
    p.send(
        json!({"t":"reply","cellId":"menu-off","callId":obs["callId"],"result":{"v":{
            "targetRef": reference, "observationId": "obs-1", "indexedText": text, "elements": []
        }}}),
    );
    let next_step = "Do not take the foreground or click the menu open for this.";
    for _ in 0..2 {
        // One call per app.menu: the cell itself never brings the app forward or tries again.
        let menu = p.next_work();
        assert_eq!(menu["method"], "invoke_menu", "{menu}");
        p.send(json!({"t":"reply","cellId":"menu-off","callId":menu["callId"],"result":{"v":null,"c":"refused","r":{
            "recoverable": true, "effectStarted": false, "nothingSent": true,
            "code": "driver_refused", "refusalCode": "menu_item_disabled",
            "recoveryAction": "use_different_tool",
            "reason": "The menu item is disabled right now; the command did not run.",
            "nextStep": next_step, "nextCall": "await app.observe()"
        }}}));
    }
    let res = p.next_work();
    assert_eq!(res["status"], "completed", "{res}");
    assert_eq!(res["value"]["seen"], text);
    let refused = &res["value"]["refused"];
    assert_eq!(refused["ok"], false);
    assert_eq!(refused["refusalCode"], "menu_item_disabled");
    assert_eq!(refused["nextStep"], next_step);
    assert_eq!(refused["nextCall"], "await app.observe()");
    assert_eq!(
        res["value"]["thrown"],
        json!({"rawCode": "menu_item_disabled", "nothingSent": true, "nextStep": next_step})
    );
}

/// Runs code against a bound app (or tab) with element [1] observed, answering each input with
/// reply. Returns the inputs' first argument and the cell's result.
fn settle_cell(kind: &str, code: &str, reply: &Value) -> (Vec<Value>, Value) {
    let mut p = ChildProcess::new();
    let bind = if kind == "tab" {
        "tab({ tabId: 't1' })"
    } else {
        "app({ bundle_id: 'com.example.editor', window_id: 7 })"
    };
    p.cell("settle", &format!("return await (async () => {{ const t = await screen.{bind}; await t.observe(); {code} }})()"));
    let reference = json!({"id":"one","kind":kind,"environmentId":"env","runId":"run","turnId":"turn","generation":1});
    let bound = p.next_work();
    p.send(json!({"t":"reply","cellId":"settle","callId":bound["callId"],"result":{"v":{"targetRef":reference,"windowId":7}}}));
    let read = p.next_work();
    p.send(json!({"t":"reply","cellId":"settle","callId":read["callId"],"result":{"v":{"targetRef":reference,"observationId":"obs","indexedText":"- [1] AXButton \"Go\"","elements":[
        {"index":1,"role":"AXButton","name":"Go","ref":{"id":"e1","targetId":"one","observationId":"obs","surfaceGeneration":1}}
    ]}}}));
    let mut inputs = Vec::new();
    loop {
        let work = p.next_work();
        if work["t"] == "result" {
            return (inputs, work);
        }
        inputs.push(work["args"][0].clone());
        p.send(json!({"t":"reply","cellId":"settle","callId":work["callId"],"result":reply}));
    }
}

#[test]
fn app_inputs_pass_wait_for_settle_on_and_report_how_it_ended() {
    let settle = json!({"settled":true,"outcome":"settled","reason":"noisy_ceiling","observed_quiet_ms":12,"samples":0,"settleMode":"native","pageLoading":true});
    let (inputs, result) = settle_cell(
        "app",
        r#"const w = { waitForSettle: { quietMs: 80, noisyCeilingMs: 600 } };
           const all = [await t.click(1, w), await t.type('x', 1, w), await t.press('Enter', w), await t.press('Enter', 1, w),
             await t.setValue(1, 'x', w), await t.drag(1, 1, w), await t.menu(['File', 'New'], w)];
           const plain = [await t.click(1, { waitForSettle: false }), await t.click(1)];
           return { all: all.map((d) => d.settle), plain: plain.map((d) => 'settle' in d) };"#,
        &json!({"c":"confirmed","v":{"settle":settle}}),
    );
    assert_eq!(result["status"], "completed", "{result}");
    assert_eq!(inputs.len(), 9, "{inputs:?}");
    for input in &inputs[..7] {
        assert_eq!(
            input["waitForSettle"],
            json!({"quietMs":80,"noisyCeilingMs":600}),
            "{input}"
        );
    }
    assert!(
        inputs[7..]
            .iter()
            .all(|input| input.get("waitForSettle").is_none())
    );
    let told = json!({"settled":true,"outcome":"settled","reason":"noisy_ceiling","quietMs":12,"watched":"events","pageLoading":true});
    assert_eq!(result["value"]["all"], json!(vec![told; 7]), "{result}");
    assert_eq!(result["value"]["plain"], json!([false, false]), "{result}");
}

#[test]
fn a_bad_wait_for_settle_is_refused_unsent() {
    let refused = |kind: &str, calls: &str| {
        let code = format!(
            "const out = []; for (const call of [{calls}]) {{ try {{ await call(); out.push('sent'); }} catch (e) {{ out.push(e.code + ':' + e.nothingSent); }} }} return out;"
        );
        let (inputs, result) = settle_cell(kind, &code, &json!({"c":"confirmed","v":{}}));
        assert!(inputs.is_empty(), "{kind}: {inputs:?}");
        let out = result["value"].as_array().unwrap().clone();
        assert!(
            !out.is_empty() && out.iter().all(|o| o == "invalid_argument:true"),
            "{kind}: {result}"
        );
    };
    refused(
        "app",
        "() => t.click(1, { waitForSettle: { quiet: 80 } }), () => t.click(1, { waitForSettle: 80 }), () => t.click(1, { waitForSettle: null }), \
         () => t.type('x', 1, { waitForSettle: { quietMs: '80' } }), () => t.press('Enter', { waitForSettle: { timeoutMs: 1.5 } }), \
         () => t.menu(['File'], { waitForSettle: { noisyCeilingMs: 0 } })",
    );
    refused(
        "tab",
        "() => t.click(1, { waitForSettle: true }), () => t.type('x', 1, { waitForSettle: true }), \
         () => t.press('Enter', 1, { waitForSettle: true }), () => t.setValue(1, 'x', { waitForSettle: true }), () => t.drag(1, 1, { waitForSettle: true })",
    );
}

/// Wave 3: fullPage: false used to be dropped on the way to the host, so a viewport-only read answered with the whole page.
#[test]
fn tab_observe_forwards_full_page_true_and_false_and_refuses_other_types() {
    let mut p = ChildProcess::new();
    p.cell(
        "full-page",
        r#"
          const tab = await screen.tab();
          const refused = [];
          for (const fullPage of ['false', 0, null]) {
            try { await tab.observe({ fullPage }); refused.push('sent'); }
            catch (e) { refused.push([e.code, e.nothingSent, String(e.message).includes('fullPage must be a boolean')]); }
          }
          for (const options of [{ fullPage: false }, { fullPage: true }, { fullPage: undefined }, {}]) await tab.observe(options);
          return refused;"#,
    );
    let reference = json!({"id":"tab-1","kind":"tab","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    let bind = p.next_work();
    p.send(json!({"t":"reply","cellId":"full-page","callId":bind["callId"],"result":{"v":{"targetRef":reference,"tab":{"tabId":"t1"}}}}));
    let mut sent = Vec::new();
    for n in 1..=4 {
        let work = p.next_work();
        assert_eq!(work["method"], "observe", "{work}");
        sent.push(work["args"][0].get("fullPage").cloned());
        p.send(json!({"t":"reply","cellId":"full-page","callId":work["callId"],"result":{"v":{"targetRef":reference,"observationId":format!("obs-{n}"),"mode":"full","indexedText":"","elements":[]}}}));
    }
    assert_eq!(sent, [Some(json!(false)), Some(json!(true)), None, None]);
    let result = p.next();
    assert_eq!(result["status"], "completed", "{result}");
    let bad = json!(["invalid_argument", true, true]);
    assert_eq!(result["value"], json!([bad, bad, bad]));
}
