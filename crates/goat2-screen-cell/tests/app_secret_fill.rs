//! app.fillSecret / app.fillLogin send the observed element targets the host resolves, and
//! app.hover keeps the element's help text from the hover receipt.
#![cfg(not(windows))]

use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Cell {
    process: Child,
    stdin: ChildStdin,
    frames: Receiver<Value>,
}

impl Cell {
    fn new() -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_goat2-screen-cell"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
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
        let mut cell = Self {
            process,
            stdin,
            frames,
        };
        assert_eq!(cell.next()["t"], "hello");
        cell.send(json!({"t":"boot","version":1}));
        assert_eq!(cell.next()["t"], "ready");
        cell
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

    fn reply(&mut self, id: &str, call: &Value, result: Value) {
        self.send(json!({"t":"reply","cellId":id,"callId":call["callId"],"result":result}));
    }
}

impl Drop for Cell {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

const SECRET: &str = "secret-ref:0123456789abcdef0123456789abcdef";
const LOGIN: &str = "secret-ref:fedcba9876543210fedcba9876543210";

#[test]
fn app_fill_secret_and_fill_login_send_observed_element_targets() {
    let mut p = Cell::new();
    let id = "app-fill";
    p.cell(
        id,
        &format!(
            r#"return await (async () => {{
      const app = await screen.app();
      const obs = await app.observe();
      const secret = await app.fillSecret(2, '{SECRET}');
      const login = await app.fillLogin('{LOGIN}', 'Email', obs.ref(2));
      const focused = await app.fillLogin('{LOGIN}');
      const bad = [];
      for (const call of [
        () => app.fillSecret(2, ''),
        () => app.fillSecret({{ window: [10, 20] }}, '{SECRET}'),
        () => app.fillSecret([10, 20], '{SECRET}'),
        () => app.fillSecret(undefined, '{SECRET}'),
        () => app.fillSecret(9, '{SECRET}'),
        () => app.fillLogin('{LOGIN}', {{ window: [1, 2] }}),
        () => app.fillLogin('{LOGIN}', 1, {{ ...obs.ref(2) }}),
        () => screen.app_fill_secret({{ targetRef: app.targetRef, secretRef: '{SECRET}', target: {{ elementRef: {{ targetId: 'one', observationId: 'obs', index: 2 }} }} }}),
        () => screen.app_fill_login({{ targetRef: app.targetRef, secretRef: '{LOGIN}', usernameTarget: {{ x: 1, y: 2 }} }}),
      ]) {{
        try {{ await call(); bad.push('accepted'); }}
        catch (e) {{ bad.push(e.code + ':' + e.nothingSent); }}
      }}
      return {{ secret, login, focused, bad }};
    }})()"#
        ),
    );
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.reply(id, &bind, json!({"v":{"targetRef":reference}}));
    let observation = p.next_work();
    assert_eq!(
        observation["method"], "get_accessibility_tree",
        "{observation}"
    );
    let element = |index| json!({"targetId":"one","observationId":"obs","index":index});
    let elements = json!([
      {"index":1,"name":"Email","role":"AXTextField","ref":element(1)},
      {"index":2,"name":"Password","role":"AXSecureTextField","ref":element(2)}
    ]);
    p.reply(
        id,
        &observation,
        json!({"v":{"targetRef":reference,"observationId":"obs","elements":elements}}),
    );
    let filled = json!({"filled":true,"secretRef":"[REDACTED:secret]","delivery":"complete"});
    for (method, arg) in [
        (
            "app_fill_secret",
            json!({"secretRef":SECRET,"target":{"elementRef":element(2)}}),
        ),
        (
            "app_fill_login",
            json!({"secretRef":LOGIN,"usernameTarget":{"elementRef":element(1)},"passwordTarget":{"elementRef":element(2)}}),
        ),
        ("app_fill_login", json!({"secretRef":LOGIN})),
    ] {
        let call = p.next_work();
        assert_eq!(call["method"], method, "{call}");
        let mut expected = arg;
        expected["targetRef"] = reference.clone();
        assert_eq!(call["args"], json!([expected]), "{call}");
        p.reply(id, &call, json!({"v":filled,"c":"confirmed"}));
    }
    let result = p.next_work();
    assert_eq!(result["t"], "result", "{result}");
    assert_eq!(result["value"]["secret"], filled, "{result}");
    assert_eq!(result["value"]["login"], filled, "{result}");
    assert_eq!(result["value"]["focused"], filled, "{result}");
    assert_eq!(
        result["value"]["bad"],
        json!([
            "invalid_argument:true",
            "invalid_argument:true",
            "invalid_argument:true",
            "invalid_argument:true",
            "stale_reference:true",
            "invalid_argument:true",
            "stale_reference:true",
            "invalid_argument:true",
            "invalid_argument:true",
        ]),
        "{result}"
    );
}

#[test]
fn app_hover_receipt_keeps_the_element_help_text() {
    let mut p = Cell::new();
    let id = "app-hover-help";
    p.cell(
        id,
        r#"return await (async () => {
      const app = await screen.app();
      const shown = await app.hover({window:[12,14]});
      const plain = await app.hover({window:[30,40]});
      return { shown, plain };
    })()"#,
    );
    let bind = p.next_work();
    let reference = json!({"id":"one","kind":"app","environmentId":"env","runId":"run","turnId":"turn","generation":1});
    p.reply(id, &bind, json!({"v":{"targetRef":reference}}));
    let hover = p.next_work();
    assert_eq!(hover["method"], "hover", "{hover}");
    p.reply(
        id,
        &hover,
        json!({"v":{"hovered":true,"hoverRoute":"ax_alternate_ui","helpText":"Saves the draft"},"c":"confirmed"}),
    );
    let plain = p.next_work();
    assert_eq!(plain["method"], "hover", "{plain}");
    p.reply(
        id,
        &plain,
        json!({"v":{"hovered":true,"hoverRoute":"ax_alternate_ui"},"c":"confirmed"}),
    );
    let result = p.next_work();
    assert_eq!(
        result["value"],
        json!({
            "shown": {"ok":true,"verdict":"confirmed","hovered":true,"hoverRoute":"ax_alternate_ui","helpText":"Saves the draft"},
            "plain": {"ok":true,"verdict":"confirmed","hovered":true,"hoverRoute":"ax_alternate_ui"}
        }),
        "{result}"
    );
}
