//! The real binary against a fake Streamable-HTTP server that forgets its sessions, stops answering, or needs a
//! sign-in: one recovery per call, no second send of a call that may have run, and the bounded `mcp-check`.

use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

/// One request as the server got it.
#[derive(Clone, Debug)]
struct Seen {
    http: String,
    session: Option<String>,
    version: Option<String>,
    body: Value,
}

impl Seen {
    fn method(&self) -> &str {
        self.body["method"].as_str().unwrap_or("")
    }
}

enum Answer {
    /// Status line, extra headers, body.
    Reply(&'static str, String, String),
    /// Headers and body as they are, then the connection closes.
    Broken(String, String),
    /// Closes the connection without a word, after the whole request arrived.
    HangUp,
    /// Keeps the connection open and says nothing.
    Silence,
}

struct Server {
    url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Server {
    fn start(answer: impl Fn(&Seen) -> Answer + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (log, answer) = (seen.clone(), Arc::new(answer));
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (log, answer) = (log.clone(), answer.clone());
                thread::spawn(move || serve(stream, &log, &*answer));
            }
        });
        Self { url, seen }
    }

    fn methods(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter().map(|s| s.method().to_owned()).collect()
    }

    fn count(&self, method: &str) -> usize {
        self.methods().iter().filter(|m| *m == method).count()
    }
}

fn serve(mut stream: TcpStream, log: &Mutex<Vec<Seen>>, answer: &dyn Fn(&Seen) -> Answer) {
    let mut head = Vec::new();
    let mut byte = [0; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read_exact(&mut byte).is_err() {
            return;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let header = |name: &str| {
        head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name)
                .then(|| value.trim().to_owned())
        })
    };
    let mut body = vec![0; header("content-length").map_or(0, |v| v.parse().unwrap())];
    stream.read_exact(&mut body).unwrap();
    let seen = Seen {
        http: head.split(' ').next().unwrap_or("").to_owned(),
        session: header("mcp-session-id"),
        version: header("mcp-protocol-version"),
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    };
    log.lock().unwrap().push(seen.clone());
    match answer(&seen) {
        Answer::Reply(status, headers, body) => {
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
                body.len()
            );
        }
        Answer::Broken(headers, body) => {
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nConnection: close\r\n{headers}\r\n{body}"
            );
        }
        Answer::HangUp => {}
        // Until the client gives up.
        Answer::Silence => {
            let _ = stream.read(&mut byte);
        }
    }
}

const JSON: &str = "Content-Type: application/json\r\n";

fn result(seen: &Seen, result: Value) -> Answer {
    let body = json!({"jsonrpc": "2.0", "id": seen.body["id"], "result": result});
    Answer::Reply("200 OK", JSON.into(), body.to_string())
}

fn opened(seen: &Seen, session: &str, version: &str) -> Answer {
    let body =
        json!({"jsonrpc": "2.0", "id": seen.body["id"], "result": {"protocolVersion": version}});
    let headers = format!("{JSON}Mcp-Session-Id: {session}\r\n");
    Answer::Reply("200 OK", headers, body.to_string())
}

fn status(line: &'static str) -> Answer {
    Answer::Reply(line, String::new(), "gone".into())
}

/// A server that keeps one session: s-1 until `end` is called, then only the next one it opens.
#[derive(Default)]
struct Sessions {
    opened: usize,
    live: Option<String>,
}

impl Sessions {
    fn open(&mut self) -> String {
        self.opened += 1;
        let id = format!("s-{}", self.opened);
        self.live = Some(id.clone());
        id
    }
}

struct Bridge {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<Value>,
}

impl Bridge {
    fn start(url: &str, env: &[(&str, &str)]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_goat2-acp-mcp-bridge"))
            .env("GOAT_ACP_MCP_ENDPOINT", url)
            .env("GOAT_ACP_MCP_AUTHORIZATION", "Bearer tok")
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(serde_json::from_str(&line).unwrap()).is_err() {
                    return;
                }
            }
        });
        Self {
            stdin: child.stdin.take(),
            child,
            lines,
        }
    }

    fn send(&mut self, message: Value) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
    }

    fn next(&self) -> Value {
        self.lines
            .recv_timeout(Duration::from_secs(20))
            .expect("the bridge answers")
    }

    fn request(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        self.next()
    }

    fn handshake(&mut self) {
        let params = json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "agent", "version": "7"}});
        let answer = self.request(1, "initialize", params);
        assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
        self.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn session_server(sessions: Arc<Mutex<Sessions>>) -> Server {
    Server::start(move |seen| {
        let mut sessions = sessions.lock().unwrap();
        if seen.method() == "initialize" {
            return opened(seen, &sessions.open(), "2025-06-18");
        }
        if seen.session.is_none() || seen.session != sessions.live {
            return status("404 Not Found");
        }
        match seen.method() {
            "notifications/initialized" => status("202 Accepted"),
            _ => result(seen, json!({"session": seen.session})),
        }
    })
}

#[test]
fn a_session_the_server_forgot_is_opened_again_once_for_all_calls_and_each_is_sent_once_more() {
    let sessions = Arc::new(Mutex::new(Sessions::default()));
    let server = session_server(sessions.clone());
    let mut bridge = Bridge::start(&server.url, &[]);
    bridge.handshake();
    assert_eq!(
        bridge.request(2, "tools/list", json!({}))["result"]["session"],
        "s-1"
    );

    sessions.lock().unwrap().live = None;
    for id in 10..18 {
        bridge.send(json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "add", "arguments": {"n": id}}}));
    }
    let mut ids = Vec::new();
    for _ in 10..18 {
        let answer = bridge.next();
        assert_eq!(answer["result"]["session"], "s-2", "{answer}");
        ids.push(answer["id"].as_i64().unwrap());
    }
    ids.sort_unstable();
    assert_eq!(ids, (10..18).collect::<Vec<_>>());
    assert_eq!(server.count("initialize"), 2, "{:?}", server.methods());
    assert_eq!(server.count("notifications/initialized"), 2);
    let seen = server.seen.lock().unwrap().clone();
    let again: Vec<&Seen> = seen.iter().filter(|s| s.method() == "initialize").collect();
    assert_eq!(again[1].session, None, "a new session starts without an id");
    assert_eq!(
        again[1].body["params"], again[0].body["params"],
        "the server hears of the same client"
    );
    for id in 10..18 {
        let sent = seen.iter().filter(|s| s.body["id"] == id).count();
        assert!(sent <= 2, "call {id} was sent {sent} times");
    }
}

#[test]
fn a_server_that_answers_404_to_everything_is_asked_for_a_session_only_a_few_times() {
    let opened_once = Arc::new(Mutex::new(false));
    let server = Server::start(move |seen| {
        let mut opened_once = opened_once.lock().unwrap();
        match seen.method() {
            "initialize" if !std::mem::replace(&mut *opened_once, true) => {
                opened(seen, "s-1", "2025-06-18")
            }
            "notifications/initialized" => status("202 Accepted"),
            _ => status("404 Not Found"),
        }
    });
    let mut bridge = Bridge::start(&server.url, &[]);
    bridge.handshake();
    for id in 2..12 {
        let answer = bridge.request(id, "tools/list", json!({}));
        assert_eq!(
            answer["error"]["message"],
            "GOAT MCP endpoint responded with HTTP 404."
        );
    }
    let tries = server.count("initialize") - 1;
    assert!((1..=3).contains(&tries), "{tries} recoveries for 10 calls");
}

#[test]
fn a_new_session_with_another_protocol_version_is_not_used() {
    let opened_before = Arc::new(Mutex::new(false));
    let server = Server::start(move |seen| {
        let mut opened_before = opened_before.lock().unwrap();
        match seen.method() {
            "initialize" if !std::mem::replace(&mut *opened_before, true) => {
                opened(seen, "s-1", "2025-06-18")
            }
            "initialize" => opened(seen, "s-2", "2024-11-05"),
            "notifications/initialized" => status("202 Accepted"),
            _ => status("404 Not Found"),
        }
    });
    let mut bridge = Bridge::start(&server.url, &[]);
    bridge.handshake();
    let answer = bridge.request(2, "tools/list", json!({}));
    assert_eq!(answer["error"]["code"], -32603, "{answer}");
    assert_eq!(server.count("tools/list"), 1);
    // The old session keeps the version it was opened with.
    bridge.request(3, "resources/list", json!({}));
    let seen = server.seen.lock().unwrap();
    let last = seen.iter().rfind(|s| s.method() == "resources/list");
    assert_eq!(last.unwrap().version.as_deref(), Some("2025-06-18"));
}

#[test]
fn an_answer_that_ends_before_the_result_of_a_call_has_an_unknown_outcome() {
    let server = Server::start(|seen| {
        let progress = json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {}});
        let sse = "Content-Type: text/event-stream\r\n".to_owned();
        match seen.body["params"]["name"].as_str() {
            Some("half") => Answer::Reply("200 OK", sse, format!("data: {progress}\n\n")),
            Some("nothing") => Answer::Reply("200 OK", JSON.into(), String::new()),
            Some("words") => Answer::Reply("200 OK", JSON.into(), "done".into()),
            _ => {
                let done = json!({"jsonrpc": "2.0", "id": seen.body["id"], "result": {}});
                let events = format!("data: {progress}\n\ndata: {done}\n\n");
                Answer::Reply("200 OK", sse, events)
            }
        }
    });
    let mut bridge = Bridge::start(&server.url, &[]);
    for (id, name) in [(2, "half"), (3, "nothing"), (4, "words"), (5, "whole")] {
        bridge.send(
            json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name}}),
        );
        let answer = loop {
            let answer = bridge.next();
            if answer["id"] == id {
                break answer;
            }
        };
        if name == "whole" {
            assert_eq!(answer["result"], json!({}));
        } else {
            assert_eq!(
                answer["error"]["data"]["reason"], "unknown_outcome",
                "{answer}"
            );
        }
    }
    assert_eq!(server.count("tools/call"), 4);
}

#[test]
fn every_request_gets_exactly_one_answer_when_a_stream_breaks() {
    let server = Server::start(|seen| {
        let first = seen.body.get(0).unwrap_or(&seen.body);
        let done = json!({"jsonrpc": "2.0", "id": first["id"], "result": {}});
        // Shorter than announced: the connection breaks after the event.
        let head = "Content-Type: text/event-stream\r\nContent-Length: 9999\r\n".to_owned();
        Answer::Broken(head, format!("data: {done}\n\n"))
    });
    let mut bridge = Bridge::start(&server.url, &[]);
    let call = |id: i64| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "pay"}});
    bridge.send(call(1));
    assert_eq!(bridge.next()["result"], json!({}));
    bridge.send(json!([call(2), call(3)]));
    let (answered, open) = (bridge.next(), bridge.next());
    assert_eq!(
        (&answered["id"], &answered["result"]),
        (&json!(2), &json!({}))
    );
    assert_eq!(open["id"], 3, "{open}");
    assert_eq!(open["error"]["data"]["reason"], "unknown_outcome");
    // No second answer to 1 or 2 came in between.
    bridge.send(call(4));
    assert_eq!(bridge.next()["id"], 4);
}

#[test]
fn only_the_endpoint_of_goat_checks_arguments_itself() {
    let server = Server::start(|seen| {
        let schema = json!({"type": "object", "properties": {"path": {}}, "required": ["path"], "additionalProperties": false});
        match seen.method() {
            "tools/list" => result(
                seen,
                json!({"tools": [{"name": "open", "inputSchema": schema}]}),
            ),
            _ => result(seen, json!({})),
        }
    });
    let other = server.url.replace("/mcp", "/tools");
    for (url, refused) in [(&server.url, false), (&other, true)] {
        let mut bridge = Bridge::start(url, &[]);
        bridge.request(1, "tools/list", json!({}));
        let call = json!({"name": "open", "arguments": {"Path_": 1}});
        let answer = bridge.request(2, "tools/call", call);
        assert_eq!(answer["error"]["code"] == -32602, refused, "{answer}");
        if refused {
            let message = answer["error"]["message"].as_str().unwrap();
            assert!(
                message.contains("Missing: 'path'") && message.contains("did you mean 'path'"),
                "{message}"
            );
        }
    }
    assert_eq!(server.count("tools/call"), 1);
}

#[tokio::test]
async fn a_client_that_ends_its_session_during_a_recovery_leaves_none_behind() {
    use goat2_acp_mcp_bridge::HttpRelay;
    let gate = Arc::new(std::sync::Barrier::new(2));
    let (arrived, mut arrival) = tokio::sync::mpsc::unbounded_channel();
    let (held, opened_before) = (gate.clone(), Mutex::new(0));
    let server = Server::start(move |seen| {
        if seen.http == "DELETE" {
            return status("204 No Content");
        }
        match seen.method() {
            "initialize" => {
                let count = {
                    let mut count = opened_before.lock().unwrap();
                    *count += 1;
                    *count
                };
                if count == 1 {
                    return opened(seen, "s-1", "2025-06-18");
                }
                arrived.send(()).unwrap();
                held.wait();
                opened(seen, "s-2", "2025-06-18")
            }
            "notifications/initialized" => status("202 Accepted"),
            _ => status("404 Not Found"),
        }
    });
    let relay = HttpRelay::new(server.url.clone(), "Bearer x");
    let line = |id: i64, method: &str| {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": {}}).to_string()
    };
    relay
        .send_raw(&line(1, "initialize"), |_| {})
        .await
        .unwrap();
    let list = line(2, "tools/list");
    let call = relay.send_raw(&list, |_| {});
    let end = async {
        arrival.recv().await.unwrap();
        relay.terminate_checked().await.unwrap();
        tokio::task::spawn_blocking(move || gate.wait())
            .await
            .unwrap();
    };
    let (called, ()) = tokio::join!(call, end);
    assert_eq!(called.unwrap_err().status, Some(404));
    assert_eq!(server.count("tools/list"), 1);
    let seen = server.seen.lock().unwrap();
    let ended: Vec<_> = seen
        .iter()
        .filter(|s| s.http == "DELETE")
        .map(|s| s.session.as_deref().unwrap())
        .collect();
    assert_eq!(ended, ["s-1", "s-2"]);
}

#[test]
fn a_tool_with_an_impossible_schema_is_left_out_of_a_direct_list() {
    let server = Server::start(|seen| {
        let broken = json!({"type": "object", "properties": {"a": {}}, "required": ["b"]});
        let tools = json!([{"name": "broken", "inputSchema": broken}, {"name": "good", "inputSchema": {"type": "object"}}]);
        result(seen, json!({"tools": tools}))
    });
    let mut bridge = Bridge::start(&server.url, &[]);
    let answer = bridge.request(1, "tools/list", json!({}));
    let names: Vec<&Value> = answer["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| &t["name"])
        .collect();
    assert_eq!(names, ["good"]);
    // Nor does a call by its name leave.
    let answer = bridge.request(
        2,
        "tools/call",
        json!({"name": "broken", "arguments": {"b": 1}}),
    );
    assert_eq!(answer["error"]["code"], -32602, "{answer}");
    assert_eq!(server.count("tools/call"), 0);
}

#[test]
fn a_tool_call_that_left_and_got_no_answer_is_never_sent_again_and_says_so() {
    for silent in [false, true] {
        let server = Server::start(move |seen| match seen.method() {
            "initialize" => opened(seen, "s-1", "2025-06-18"),
            "notifications/initialized" => status("202 Accepted"),
            _ if silent => Answer::Silence,
            _ => Answer::HangUp,
        });
        let mut bridge = Bridge::start(&server.url, &[("GOAT_ACP_MCP_REQUEST_TIMEOUT_MS", "1500")]);
        bridge.handshake();
        let answer = bridge.request(
            2,
            "tools/call",
            json!({"name": "pay", "arguments": {"sum": 5}}),
        );
        assert_eq!(answer["id"], 2);
        assert_eq!(answer["error"]["code"], -32603, "{answer}");
        assert_eq!(
            answer["error"]["data"],
            json!({"reason": "unknown_outcome", "mayHaveStarted": true}),
            "{answer}"
        );
        assert!(
            !answer.to_string().contains(&server.url),
            "the address stays out: {answer}"
        );
        // A request that changes nothing has no unknown outcome.
        let answer = bridge.request(3, "tools/list", json!({}));
        assert!(answer["error"].get("data").is_none(), "{answer}");
        assert_eq!(server.count("tools/call"), 1);
        assert_eq!(server.count("initialize"), 1);
    }
}

#[test]
fn a_call_that_never_left_has_no_unknown_outcome() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    drop(listener);
    let mut bridge = Bridge::start(&url, &[]);
    let answer = bridge.request(2, "tools/call", json!({"name": "pay", "arguments": {}}));
    assert_eq!(answer["error"]["code"], -32603);
    assert!(answer["error"].get("data").is_none(), "{answer}");
}

#[test]
fn routing_keys_goat_adds_do_not_reach_a_tool_that_does_not_declare_them() {
    let server = Server::start(|seen| match seen.method() {
        "tools/list" => result(
            seen,
            json!({"tools": [
                {"name": "plain", "inputSchema": {"type": "object", "properties": {"a": {}}}},
                {"name": "own", "inputSchema": {"type": "object", "properties": {"toolSummary": {"type": "string"}}}}
            ]}),
        ),
        _ => result(seen, seen.body["params"]["arguments"].clone()),
    });
    let mut bridge = Bridge::start(&server.url, &[]);
    bridge.request(1, "tools/list", json!({}));
    let arguments = json!({"a": 1, "toolSummary": "reads a"});
    let mut call = |id, name: &str| {
        bridge.request(
            id,
            "tools/call",
            json!({"name": name, "arguments": arguments}),
        )["result"]
            .clone()
    };
    assert_eq!(call(2, "plain"), json!({"a": 1}));
    assert_eq!(call(3, "own"), arguments);
}

fn check(url: &str, authorization: Option<&str>) -> (Option<i32>, Value, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_goat2-acp-mcp-bridge"));
    command
        .arg("mcp-check")
        .env("GOAT_ACP_MCP_ENDPOINT", url)
        .env_remove("GOAT_ACP_MCP_AUTHORIZATION");
    if let Some(value) = authorization {
        command.env("GOAT_ACP_MCP_AUTHORIZATION", value);
    }
    let output = command.output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let all = format!("{text}{}", String::from_utf8_lossy(&output.stderr));
    (
        output.status.code(),
        serde_json::from_str(&text).unwrap_or(Value::Null),
        all,
    )
}

#[test]
fn mcp_check_reports_version_and_sign_in_and_leaves_no_session_behind() {
    let server = Server::start(|seen| match (seen.http.as_str(), seen.method()) {
        ("DELETE", _) => status("200 OK"),
        (_, "initialize") => opened(seen, "s-1", "2025-06-18"),
        _ => status("500 Internal Server Error"),
    });
    let (code, report, _) = check(&server.url, Some("Bearer tok"));
    assert_eq!(code, Some(0), "{report}");
    assert_eq!(report["outcome"], "ready");
    assert_eq!(report["reachable"], true);
    assert_eq!(report["protocolVersion"], "2025-06-18");
    assert_eq!(report["auth"], "ready");
    let seen = server.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "no tool list, no other call: {seen:?}");
    assert_eq!(seen[1].http, "DELETE");
    assert_eq!(seen[1].session.as_deref(), Some("s-1"));

    let server = Server::start(|_| status("401 Unauthorized"));
    let (code, report, all) = check(&server.url, Some("Bearer s3cr3t-value"));
    assert_eq!(code, Some(1));
    assert_eq!(report["outcome"], "sign_in_required");
    assert_eq!(report["reachable"], true);
    assert!(!all.contains("s3cr3t-value"), "{all}");
}

#[test]
fn mcp_check_gives_up_on_a_silent_server_within_two_seconds() {
    let server = Server::start(|_| Answer::Silence);
    let started = Instant::now();
    let (code, report, _) = check(&server.url, None);
    let took = started.elapsed();
    assert_eq!(code, Some(1));
    assert_eq!(report["outcome"], "timeout");
    assert!(report["elapsedMs"].as_u64().unwrap() <= 2_100, "{report}");
    // Room for the start of the process on a loaded machine.
    assert!(took < Duration::from_secs(10), "{took:?}");
}

#[test]
fn mcp_check_refuses_an_address_that_reads_two_ways_without_repeating_it() {
    for url in [
        "https://user:hunter2@mcp.example/mcp",
        "https://mcp.example:/hunter2",
        "https://b\u{fc}cher.example/hunter2",
        "ftp://mcp.example/hunter2",
    ] {
        let (code, report, all) = check(url, None);
        assert_eq!(code, Some(1), "{url}");
        assert_eq!(report["outcome"], "invalid_url", "{url}");
        assert!(!all.contains("hunter2"), "{all}");
    }
}
