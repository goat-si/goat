//! Removing GOAT's session from a Codex home the person also uses, with the installed `codex`. The home
//! is a scratch folder, the model is a local stand-in and every text is synthetic. Ignored by default
//! because it needs `codex` on the PATH:
//!
//! cargo test -p goat2-host-core --lib real_codex -- --ignored --nocapture

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use goat2_contracts::{EngineDriver, EngineRef, ProviderInstanceId};
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use goat2_thread_store::sqlite_space::{Compacted, compact_deleted};
use serde_json::{Value, json};

use crate::engine::{
    EngineFactory, ProviderTarget, SessionHistory, SessionRemoval, SessionRemoved,
};

const GOAT: &str = "SYNTHETIC-CANARY-goat";
const MIXED: &str = "SYNTHETIC-CANARY-mixed";
const PERSON: &str = "SYNTHETIC-CANARY-person";

/// A Responses endpoint that answers every request with the last canary the request holds.
fn model() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            if std::io::Read::read_exact(&mut reader, &mut body).is_err() {
                continue;
            }
            let body = String::from_utf8_lossy(&body).into_owned();
            let answer = [GOAT, MIXED, PERSON]
                .into_iter()
                .max_by_key(|canary| body.rfind(canary).map_or(0, |at| at + 1))
                .unwrap();
            let events = [
                json!({"type": "response.created", "response": {"id": "r"}}),
                json!({"type": "response.output_item.done", "output_index": 0, "item":
                    {"type": "message", "role": "assistant", "id": "m",
                     "content": [{"type": "output_text", "text": format!("answer {answer}")}]}}),
                json!({"type": "response.completed", "response": {"id": "r", "usage":
                    {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}}}),
            ];
            let text: String = events
                .iter()
                .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
                .collect();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\
                 content-length: {}\r\n\r\n{text}",
                text.len()
            );
        }
    });
    port
}

/// The person's own Codex, as its app or CLI would run it.
struct Codex {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
}

impl Codex {
    fn start(home: &Path) -> Self {
        let mut child = Command::new("codex")
            .arg("app-server")
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", home)
            .env("CODEX_HOME", home)
            .env("FAKE_KEY", "none")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut codex = Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            next: 0,
        };
        codex.call(
            "initialize",
            json!({"clientInfo": {"name": "test", "version": "1"}}),
            None,
        );
        codex.send(&json!({"method": "initialized"}));
        codex
    }

    fn send(&mut self, frame: &Value) {
        writeln!(self.input, "{frame}").unwrap();
        self.input.flush().unwrap();
    }

    /// Send a request and read until its answer, and until `then` arrived when given.
    fn call(&mut self, method: &str, params: Value, then: Option<&str>) -> Value {
        self.next += 1;
        let id = self.next;
        self.send(&json!({"id": id, "method": method, "params": params}));
        let mut answer = None;
        loop {
            let mut line = String::new();
            assert_ne!(self.output.read_line(&mut line).unwrap(), 0, "codex ended");
            let frame: Value = serde_json::from_str(&line).unwrap();
            if frame["id"] == id {
                assert!(frame.get("error").is_none(), "{method}: {frame}");
                answer = Some(frame["result"].clone());
            } else if then.is_none_or(|then| frame["method"] != then) {
                continue;
            }
            if let Some(answer) = &answer
                && (then.is_none() || frame["method"] == then.unwrap())
            {
                return answer.clone();
            }
        }
    }

    fn turn(&mut self, thread: &str, text: &str) -> String {
        let started = self.call(
            "turn/start",
            json!({"threadId": thread, "input": [{"type": "text", "text": text}]}),
            Some("turn/completed"),
        );
        started["turn"]["id"].as_str().unwrap().to_owned()
    }

    fn thread(&mut self) -> String {
        let started = self.call("thread/start", json!({"cwd": "/tmp"}), None);
        started["thread"]["id"].as_str().unwrap().to_owned()
    }

    fn end(mut self) {
        drop(self.input);
        self.child.wait().unwrap();
    }
}

fn files_with(dir: &Path, text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_with(&path, text));
        } else if std::fs::read(&path)
            .unwrap_or_default()
            .windows(text.len())
            .any(|w| w == text.as_bytes())
        {
            found.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    found
}

fn removal(home: &Path, thread: &str, known: &str) -> SessionRemoval {
    SessionRemoval {
        session: EngineRef {
            driver: EngineDriver::Codex,
            id: thread.to_owned(),
        },
        target: ProviderTarget {
            instance_id: ProviderInstanceId::new("codex"),
            launch: None,
            home: None,
            shared_home: Some(home.to_path_buf()),
            server_url: None,
            server_password: None,
        },
        history: SessionHistory {
            turns: [known.to_owned()].into(),
            ..SessionHistory::default()
        },
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs codex on the PATH"]
async fn real_codex_loses_only_the_session_that_is_goats_alone() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "model = \"gpt-5\"\nmodel_provider = \"fake\"\n[model_providers.fake]\n\
             name = \"fake\"\nbase_url = \"http://127.0.0.1:{}/v1\"\nwire_api = \"responses\"\n\
             env_key = \"FAKE_KEY\"\n",
            model()
        ),
    )
    .unwrap();
    let factory = CodexEngineFactory::new(CodexEngineOptions::default());
    let mut engine = Codex::start(home);
    let (goat, mixed) = (engine.thread(), engine.thread());
    let goat_turn = engine.turn(&goat, GOAT);
    let mixed_turn = engine.turn(&mixed, MIXED);
    assert!(files_with(home, GOAT).len() >= 2, "rollout and database");
    // Codex refuses while another process has the session open. The host then tries again later.
    let open = factory.remove_session(removal(home, &goat, &goat_turn));
    assert!(open.await.is_err());
    engine.end();

    let mut codex = Codex::start(home);
    let person = codex.thread();
    codex.turn(&person, PERSON);
    codex.call("thread/resume", json!({"threadId": mixed}), None);
    codex.turn(&mixed, "the person goes on in the Codex app");
    let kept = factory.remove_session(removal(home, &mixed, &mixed_turn));
    assert_eq!(kept.await.unwrap(), SessionRemoved::UsedElsewhere);
    // The person's Codex is still open. The session goes, and its pages wait for the database.
    let removed = factory
        .remove_session(removal(home, &goat, &goat_turn))
        .await
        .unwrap();
    let SessionRemoved::Removed { databases } = removed else {
        panic!("{removed:?}");
    };
    assert_eq!(databases.len(), 2, "history and state");
    let compact = || {
        databases
            .iter()
            .map(|path| compact_deleted(path, u64::MAX).unwrap())
            .collect::<Vec<_>>()
    };
    println!(
        "with the person's Codex open: {:?}, still in {:?}",
        compact(),
        files_with(home, GOAT)
    );
    codex.end();
    assert_eq!(compact(), [Compacted::Done; 2]);
    assert_eq!(files_with(home, GOAT), Vec::<String>::new());
    assert!(matches!(
        factory
            .remove_session(removal(home, &goat, &goat_turn))
            .await,
        Ok(SessionRemoved::Missing { .. })
    ));

    // Codex itself still reads the other two.
    let mut codex = Codex::start(home);
    for (thread, canary, turns) in [(&mixed, MIXED, 2), (&person, PERSON, 1)] {
        let read = codex.call(
            "thread/read",
            json!({"threadId": thread, "includeTurns": true}),
            None,
        );
        assert_eq!(read["thread"]["turns"].as_array().unwrap().len(), turns);
        assert!(read.to_string().contains(canary));
    }
    codex.end();
}
