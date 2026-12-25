//! Import from Codex (#7315) on running hosts: list, import, continue, delete and import again, and
//! the same over Pen 2. Reader and converter rules are tested in goat2-host-projects.
//!
//! The host finds the Codex home through the environment, so this binary holds one test: it points
//! `HOME` and `CODEX_HOME` at a synthetic home before the first runtime starts.
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use goat2_contracts::{ClientFrame, ThreadCard, ThreadId};
use goat2_host::api::WsHost;
use goat2_host::core::Host;
use goat2_host::ws::peer::{MESH_CAPABILITIES, PeerRole};
use goat2_host::ws::phone::{PhoneFramePolicy, phone_frame_policy};
use goat2_host::ws::router;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod remote_settings_support;
use remote_settings_support::*;

type Snapshot = BTreeMap<PathBuf, (u64, SystemTime, String)>;

/// Path, size, time and SHA-256 of every file and folder under `dir`.
fn snapshot(dir: &Path) -> Snapshot {
    let mut out = Snapshot::new();
    let mut open = vec![dir.to_path_buf()];
    while let Some(dir) = open.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let (path, meta) = (entry.path(), entry.metadata().unwrap());
            let hash = if meta.is_dir() {
                open.push(path.clone());
                String::new()
            } else {
                format!("{:x}", Sha256::digest(std::fs::read(&path).unwrap()))
            };
            out.insert(path, (meta.len(), meta.modified().unwrap(), hash));
        }
    }
    out
}

fn id(n: u32) -> String {
    format!("019b7d00-0000-7000-8000-{n:012x}")
}

fn thread(n: u32) -> ThreadId {
    ThreadId::new(format!("codex-{}", id(n)))
}

/// A session with one finished turn, last written an hour ago.
fn session(codex: &Path, n: u32, archived: bool, cwd: &Path) {
    let at = "2026-01-02T03:04:05.000Z";
    let line = |kind: &str, payload: Value| {
        json!({"timestamp": at, "type": kind, "payload": payload}).to_string()
    };
    let item = |kind: &str, text: String| {
        let content = json!([{"type": "text", "text": text}]);
        let item = json!({"type": kind, "id": "x", "content": content});
        line("event_msg", json!({"type": "item_completed", "item": item}))
    };
    let lines = [
        line(
            "session_meta",
            json!({"id": id(n), "timestamp": at, "cwd": cwd, "originator": "Codex Desktop",
                "source": "vscode"}),
        ),
        line(
            "event_msg",
            json!({"type": "task_started", "turn_id": "t1"}),
        ),
        line(
            "turn_context",
            json!({"turn_id": "t1", "model": "codex-own-model"}),
        ),
        item("UserMessage", format!("QUESTION_{n}")),
        item("AgentMessage", format!("ANSWER_{n}")),
        line(
            "event_msg",
            json!({"type": "task_complete", "turn_id": "t1"}),
        ),
    ];
    let dir = codex.join(if archived {
        "archived_sessions"
    } else {
        "sessions/2026/01/02"
    });
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("rollout-2026-01-02T03-04-05-{}.jsonl", id(n)));
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let file = std::fs::File::options().append(true).open(&path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
}

fn frame(kind: &str, key: &str, extra: Value) -> Value {
    let mut frame = json!({"type": kind, "reqId": key, "clientRequestId": key});
    let extra = extra.as_object().unwrap().clone();
    frame.as_object_mut().unwrap().extend(extra);
    frame
}

/// The answer of a host's own window: the value, or the refusal's reason.
async fn own(host: &Host, frame: Value) -> Result<Value, String> {
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    match WsHost::command(host, frame).await {
        Ok(value) => Ok(serde_json::to_value(value).unwrap()),
        Err(error) => Err(error.reason),
    }
}

/// The answer of a window to a frame sent over its socket.
async fn asked(ws: &mut UiSocket, frame: Value) -> Value {
    let key = frame["reqId"].clone();
    send_json(ws, frame).await;
    read_until(ws, |v| v["type"] == "command_result" && v["reqId"] == key).await
}

fn import(key: &str, ids: &[u32]) -> Value {
    let ids: Vec<String> = ids.iter().map(|n| id(*n)).collect();
    frame("import_codex_threads", key, json!({"threadIds": ids}))
}

fn there(mut frame: Value) -> Value {
    frame["machine"] = remote_machine();
    frame
}

fn card(host: &Host, n: u32) -> Option<ThreadCard> {
    host.store().card(&thread(n))
}

/// Send a message and wait for its run to end.
async fn ask(host: &TestHost, n: u32, text: &str) {
    let id = thread(n);
    let runs = || host.host.store().fold(&id).unwrap().counters.runs;
    let before = runs();
    let send = json!({"threadId": id, "text": text, "mode": "followup"});
    own(&host.host, frame("send_input", text, send))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while runs() == before || card(&host.host, n).unwrap().active_run_id.is_some() {
            // discipline-allow: test-fixed-sleep bounded poll of host state (30 s cap), no child output read
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the run ends");
}

/// The session id the last engine start resumed, and the last prompt.
fn went_on(host: &TestHost, n: u32) -> (Option<String>, String) {
    let id = thread(n);
    let starts = host.fake.start_cwds();
    let (_, _, resumed) = starts.iter().rfind(|(t, ..)| *t == id).unwrap();
    let prompt = host.fake.turn_texts(&id).pop().unwrap();
    (resumed.clone(), prompt)
}

#[test]
fn codex_conversations_come_over_and_the_codex_home_stays_as_it_was() {
    let root = tempfile::tempdir().unwrap();
    let (home, work) = (root.path().join("home"), root.path().join("work"));
    let codex = home.join("codex-home");
    std::fs::create_dir_all(&work).unwrap();
    session(&codex, 1, false, &work);
    session(&codex, 2, true, &work);
    session(&codex, 3, false, &work);
    // SQLite would leave side files next to it, or refuse it.
    std::fs::write(codex.join("state_5.sqlite"), b"not a database").unwrap();
    // SAFETY: this binary holds this one test and no runtime or other thread exists yet.
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("CODEX_HOME", &codex);
    }
    let before = snapshot(&codex);
    let run = |work: std::pin::Pin<Box<dyn std::future::Future<Output = ()>>>| {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build();
        runtime.unwrap().block_on(work);
        assert_eq!(snapshot(&codex), before, "the Codex home changed");
    };
    run(Box::pin(list_import_and_continue()));
    run(Box::pin(delete_and_import_again()));
    run(Box::pin(from_another_machine()));
    run(Box::pin(an_older_machine_is_asked_nothing()));
}

async fn list_import_and_continue() {
    let host = open_test_host("device-a", "Mac A").await;
    let listed = own(&host.host, frame("list_codex_threads", "list", json!({})))
        .await
        .unwrap();
    let catalog = &listed["codexCatalog"];
    assert_eq!(catalog["threads"].as_array().unwrap().len(), 3, "{catalog}");

    let done = own(&host.host, import("import", &[1, 2])).await.unwrap();
    assert_eq!(done["codexImport"]["imported"], 2, "{done}");
    assert_eq!(done["codexImport"]["projectsCreated"], 1, "{done}");
    let active = card(&host.host, 1).unwrap();
    assert_eq!(active.engine.provider_instance_id.as_str(), "codex");
    // This provider lists no model yet: the session keeps its own, and its native resume.
    assert_eq!(active.engine.model_selection.model, "codex-own-model");
    assert_eq!(active.engine_ref.map(|r| r.id), Some(id(1)));
    // The same key answers the same report; another key finds them there.
    let replay = own(&host.host, import("import", &[1, 2])).await.unwrap();
    assert_eq!(replay["codexImport"], done["codexImport"]);
    let again = own(&host.host, import("again", &[1, 2])).await.unwrap();
    assert_eq!(again["codexImport"]["alreadyPresent"], 2, "{again}");

    ask(&host, 1, "NEXT_1").await;
    let (resumed, prompt) = went_on(&host, 1);
    assert_eq!(resumed, Some(id(1)), "the Codex session goes on");
    assert!(!prompt.contains("QUESTION_1"), "Codex has it: {prompt}");

    let open = json!({"threadId": thread(2), "archived": false});
    own(&host.host, frame("archive_thread", "open", open))
        .await
        .unwrap();
    ask(&host, 2, "NEXT_2").await;
    let (resumed, prompt) = went_on(&host, 2);
    assert_eq!(resumed, None, "Codex does not resume an archived session");
    for part in ["QUESTION_2", "ANSWER_2", "NEXT_2"] {
        assert!(prompt.contains(part), "{part} is missing: {prompt}");
    }
    host.host.shutdown().await;
}

async fn delete_and_import_again() {
    let host =
        open_test_host_configured("device-a", "Mac A", |o| o.soft_delete_receipts = Some(true))
            .await;
    let delete = async |key: &str| {
        let gone = json!({"threadId": thread(1)});
        own(&host.host, frame("delete_thread", key, gone))
            .await
            .unwrap();
        assert!(card(&host.host, 1).is_none());
    };
    let first = own(&host.host, import("first", &[1])).await.unwrap();
    assert_eq!(first["codexImport"]["imported"], 1, "{first}");
    delete("delete-1").await;

    // It can still be restored, so it is counted, not listed, and not imported over the receipt.
    let listed = own(&host.host, frame("list_codex_threads", "list", json!({})))
        .await
        .unwrap();
    assert_eq!(listed["codexCatalog"]["recentlyDeleted"], 1, "{listed}");
    let refused = own(&host.host, import("early", &[1])).await.unwrap();
    let problems = &refused["codexImport"]["problems"];
    assert_eq!(problems[0]["reason"], "recently_deleted", "{refused}");
    assert!(card(&host.host, 1).is_none());

    // The receipt goes: the id is free for a new import, also for code cells and the next delete.
    let receipts = frame("list_delete_receipts", "receipts", json!({}));
    let receipts = own(&host.host, receipts).await.unwrap();
    let receipt = json!({"receiptId": receipts["deleteReceipts"][0]["receiptId"]});
    own(&host.host, frame("purge_delete_receipt", "purge", receipt))
        .await
        .unwrap();
    let journals = host.host.screen_state().cell_journals();
    let fenced = || {
        let fenced = journals.fenced_threads().unwrap();
        fenced.iter().any(|id| id == thread(1).as_str())
    };
    assert!(fenced(), "a delete keeps the id fenced");
    let second = own(&host.host, import("second", &[1])).await.unwrap();
    assert_eq!(second["codexImport"]["imported"], 1, "{second}");
    assert!(!fenced());
    ask(&host, 1, "AFTER_DELETE").await;
    assert_eq!(went_on(&host, 1).0, Some(id(1)));
    delete("delete-2").await;
    host.host.shutdown().await;
}

async fn from_another_machine() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    // A window of another machine needs the trust of a person there, for each of the three frames.
    let list = |key: &str| there(frame("list_codex_threads", key, json!({})));
    let own_thread = own(&mesh.b.host, import("own", &[3])).await.unwrap();
    assert_eq!(own_thread["codexImport"]["imported"], 1, "{own_thread}");
    let placed = card(&mesh.b.host, 3).unwrap();
    assert!(placed.project_id.is_some());
    let out = |key: &str| {
        let to = json!({"threadId": thread(3), "projectId": null});
        there(frame("set_thread_project", key, to))
    };
    for role in [PeerRole::Worker, PeerRole::Voter, PeerRole::Phone] {
        mesh.access.set_member_role("node-a", role);
        for (kind, asking) in [
            ("list", list(&format!("list-{role:?}"))),
            ("import", there(import(&format!("import-{role:?}"), &[1]))),
            ("move", out(&format!("move-{role:?}"))),
        ] {
            let denied = asked(&mut ws, asking).await;
            assert_eq!(denied["ok"], false, "{role:?} {kind}: {denied}");
        }
    }
    assert!(card(&mesh.b.host, 1).is_none());
    // The host adds checkout details to the card by itself, so compare what a move changes.
    let now = card(&mesh.b.host, 3).unwrap();
    assert_eq!(now.project_id, placed.project_id);
    assert_eq!(now.workspace, placed.workspace);
    assert_eq!(now.applied_seq, placed.applied_seq);

    mesh.access.set_member_role("node-a", PeerRole::Peer);
    let listed = asked(&mut ws, list("list")).await;
    let catalog = &listed["value"]["codexCatalog"];
    assert_eq!(catalog["threads"].as_array().unwrap().len(), 2, "{listed}");
    assert_eq!(catalog["alreadyImported"], 1, "{listed}");
    let done = asked(&mut ws, there(import("import", &[1]))).await;
    assert_eq!(done["value"]["codexImport"]["imported"], 1, "{done}");
    assert!(
        card(&mesh.b.host, 1).is_some(),
        "on the machine that was asked"
    );
    assert!(card(&mesh.a.host, 1).is_none(), "and only there");
    let moved = asked(&mut ws, out("move")).await;
    assert_eq!(moved["ok"], true, "{moved}");
    assert_eq!(card(&mesh.b.host, 3).unwrap().project_id, None);

    for asking in [list("p1"), there(import("p2", &[1])), import("p3", &[1])] {
        let asking: ClientFrame = serde_json::from_value(asking).unwrap();
        assert_eq!(phone_frame_policy(&asking), PhoneFramePolicy::LocalUiOnly);
    }
    mesh.close().await;
}

/// A GOAT 2 with every other capability is told to update, and never sees the frame.
async fn an_older_machine_is_asked_nothing() {
    let known: Vec<&'static str> = (MESH_CAPABILITIES.iter().copied())
        .filter(|cap| !cap.contains("codex_import") && !cap.contains("set_project"))
        .collect();
    assert_eq!(known.len() + 2, MESH_CAPABILITIES.len());
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(CapsDialer(known)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let out = json!({"threadId": "t-remote", "projectId": null});
    for asking in [
        frame("list_codex_threads", "list", json!({})),
        import("import", &[1]),
        frame("set_thread_project", "move", out),
    ] {
        let answer = asked(&mut ws, there(asking)).await;
        assert_eq!(answer["error"]["reason"], "remote_outdated", "{answer}");
    }
    a.host.shutdown().await;
    server.abort();
}
