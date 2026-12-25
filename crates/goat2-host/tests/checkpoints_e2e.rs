//! Turn checkpoints through the real server (lane P3-D): a run's baseline before the engine turn,
//! its checkpoint when it ends, and the Changes tab frames `vcs_diff` / `vcs_patch`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

// Reuse the terminal tests' core protocol fixture with a real host and WebSocket router.
#[cfg(unix)]
use goat2_host::terminal::frame;
// The shared core fixture also understands TUI handoffs, whose wire payload is crate-private.
#[cfg(unix)]
mod tui {
    pub const LAUNCH_SOCKET: &str = "GOAT2_TERMINAL_LAUNCH_SOCKET";

    #[derive(serde::Deserialize)]
    pub struct Payload {
        pub args: Vec<std::ffi::OsString>,
        pub env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    }
}
#[cfg(unix)]
#[allow(dead_code)]
#[path = "../../goat2-host-terminal/src/terminal/fake_core.rs"]
mod fake_core;

#[cfg(unix)]
struct Scratch(std::path::PathBuf);

#[cfg(unix)]
impl Scratch {
    fn new() -> Self {
        let path = std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME"))
            .join(".cache/goat2/scratch/cs/checkpoints-managed-worktree");
        if path.exists() {
            std::fs::remove_dir_all(&path).expect("remove this test's previous scratch");
        }
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

#[cfg(unix)]
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn until(ws: &mut Ws, pred: impl Fn(&Value) -> bool) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            let value: Value = serde_json::from_str(&text).unwrap();
            if pred(&value) {
                return value;
            }
        }
    }
}

async fn ask(ws: &mut Ws, frame: Value) -> Value {
    let req = frame["reqId"].as_str().unwrap().to_owned();
    ws.send(Message::text(frame.to_string())).await.unwrap();
    until(ws, |f| f["reqId"] == req.as_str()).await
}

#[cfg(unix)]
#[tokio::test]
async fn managed_worktree_diff_rollback_and_terminal_use_the_same_directory() {
    use goat2_host::core::{Host, HostOptions};
    use goat2_host::stall::StallRecorder;
    use goat2_host::store::LaneAStore;
    use goat2_host::terminal::TerminalConfig;

    let scratch = Scratch::new();
    let repo = scratch.0.join("repo");
    let data = scratch.0.join("data");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "base"]);

    let core = fake_core::FakeCore::start(vec![]).await;
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let (store, _) = LaneAStore::open(&data).unwrap();
    let mut opts = HostOptions::new(data.clone(), 1, "ui-secret".into(), "/tmp".into());
    opts.terminal_config = Some(TerminalConfig {
        data_dir: data.clone(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = goat2_host::ws::router(Arc::new(host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-secret"))
        .await
        .unwrap();

    let started = ask(
        &mut ws,
        json!({
            "type":"start_thread", "reqId":"start", "clientRequestId":"start",
            "kind":"user", "title":"worktree", "modelSelection":{"instanceId":"codex","model":"m"},
            "cwd":repo.to_str().unwrap(), "text":"edit",
            "workspaceStrategy":{"type":"worktree","baseRef":"main","startFromOrigin":false}
        }),
    )
    .await;
    assert_eq!(started["ok"], true, "{started}");
    let thread_id = started["value"]["threadId"].as_str().unwrap().to_owned();
    let tid = goat2_contracts::ThreadId::from(thread_id.as_str());
    tokio::time::timeout(Duration::from_secs(60), async {
        while fake.active_turn(&tid).is_none() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("managed worktree and engine turn started");
    let card = host.store().card(&tid).unwrap();
    let worktree = std::path::PathBuf::from(
        card.workspace
            .as_ref()
            .unwrap()
            .worktree_path
            .as_ref()
            .unwrap(),
    );
    assert!(
        worktree.starts_with(data.join("worktrees")),
        "{}",
        worktree.display()
    );
    assert_ne!(worktree, repo);
    assert_eq!(card.effective_cwd.as_deref(), worktree.to_str());
    assert_eq!(Path::new(card.resolved_cwd()), worktree.as_path());
    assert!(
        fake.start_cwds()
            .iter()
            .any(|(id, cwd, _)| { id == &tid && Path::new(cwd) == worktree.as_path() })
    );

    let main = ask(&mut ws, json!({
        "type":"start_thread", "reqId":"main-start", "clientRequestId":"main-start",
        "kind":"user", "title":"main checkout", "modelSelection":{"instanceId":"codex","model":"m"},
        "cwd":repo.to_str().unwrap(), "text":"edit main"
    })).await;
    assert_eq!(main["ok"], true, "{main}");
    let main_id = main["value"]["threadId"].as_str().unwrap().to_owned();
    let main_tid = goat2_contracts::ThreadId::from(main_id.as_str());
    tokio::time::timeout(Duration::from_secs(60), async {
        while fake.active_turn(&main_tid).is_none() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("main checkout engine turn started");
    let main_card = host.store().card(&main_tid).unwrap();
    assert_eq!(main_card.effective_cwd.as_deref(), repo.to_str());

    // Each checkout has a distinct file, making cross-thread routing errors visible.
    std::fs::write(repo.join("main-only.txt"), b"main checkout bytes\n").unwrap();
    std::fs::write(worktree.join("a.txt"), "worktree edit\n").unwrap();
    std::fs::write(worktree.join("file2.txt"), b"worktree untracked bytes\n").unwrap();
    assert!(git(&worktree, &["status", "--porcelain"]).contains("?? file2.txt"));
    let live = ask(
        &mut ws,
        json!({"type":"vcs_diff","reqId":"live","threadId":thread_id,"scope":"turn"}),
    )
    .await;
    assert_eq!(live["diff"]["state"], "ready", "{live}");
    assert_eq!(live["diff"]["totals"]["count"], 2, "{live}");
    assert!(fake.finish_turn(&tid, "done"));
    assert!(fake.finish_turn(&main_tid, "done main"));
    let sealed = tokio::time::timeout(Duration::from_secs(30), async {
        let mut n = 0;
        loop {
            n += 1;
            let list = ask(&mut ws, json!({"type":"vcs_diff","reqId":format!("sealed-{n}"),"threadId":thread_id,"scope":"turn"})).await;
            if list["diff"]["state"] == "ready" && list["diff"]["turns"][1]["status"] == "ready" {
                break list;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("sealed checkpoint");
    let paths: Vec<&str> = sealed["diff"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["a.txt", "file2.txt"]);
    let main_sealed = tokio::time::timeout(Duration::from_secs(30), async {
        let mut n = 0;
        loop {
            n += 1;
            let list = ask(&mut ws, json!({"type":"vcs_diff","reqId":format!("main-sealed-{n}"),"threadId":main_id,"scope":"turn"})).await;
            if list["diff"]["state"] == "ready" && list["diff"]["turns"][1]["status"] == "ready" {
                break list;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("main checkout sealed checkpoint");
    assert_eq!(main_sealed["diff"]["files"][0]["path"], "main-only.txt");
    assert_eq!(main_sealed["diff"]["totals"]["count"], 1);

    // Compare every available scope on both threads, with different staged and unstaged paths.
    git(&worktree, &["add", "a.txt"]);
    git(&repo, &["add", "main-only.txt"]);
    for (scope, worktree_paths, main_paths) in [
        ("turn", vec!["a.txt", "file2.txt"], vec!["main-only.txt"]),
        ("thread", vec!["a.txt", "file2.txt"], vec!["main-only.txt"]),
        (
            "uncommitted",
            vec!["a.txt", "file2.txt"],
            vec!["main-only.txt"],
        ),
        ("staged", vec!["a.txt"], vec!["main-only.txt"]),
        ("unstaged", vec!["file2.txt"], vec![]),
        ("branch", vec!["a.txt", "file2.txt"], vec!["main-only.txt"]),
    ] {
        for (id, expected) in [(&thread_id, worktree_paths), (&main_id, main_paths)] {
            let diff = ask(
                &mut ws,
                json!({
                    "type":"vcs_diff", "reqId":format!("{scope}-{id}"), "threadId":id,
                    "scope":scope, "baseRef":"main"
                }),
            )
            .await;
            assert_eq!(diff["diff"]["state"], "ready", "{diff}");
            let paths: Vec<&str> = diff["diff"]["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["path"].as_str().unwrap())
                .collect();
            assert_eq!(paths, expected, "{scope}: {diff}");
        }
    }
    for scope in ["tool-call", "pr"] {
        for id in [&thread_id, &main_id] {
            let diff = ask(
                &mut ws,
                json!({
                    "type":"vcs_diff", "reqId":format!("{scope}-{id}"), "threadId":id, "scope":scope
                }),
            )
            .await;
            assert_eq!(diff["diff"]["state"], "unavailable", "{diff}");
            if scope == "tool-call" {
                assert_eq!(
                    diff["diff"]["message"], "This host does not support the tool-call diff scope.",
                    "{diff}"
                );
            }
        }
    }
    let patch = ask(
        &mut ws,
        json!({
            "type":"vcs_patch", "reqId":"patch", "threadId":thread_id,
            "from":sealed["diff"]["from"], "to":sealed["diff"]["to"], "paths":["a.txt", "file2.txt"]
        }),
    )
    .await;
    let text = patch["patch"]["patch"].as_str().unwrap();
    assert!(text.contains("+worktree edit\n"), "{patch}");
    assert!(text.contains("+worktree untracked bytes\n"), "{patch}");
    assert!(!text.contains("main checkout bytes"), "{patch}");

    let terminal = ask(
        &mut ws,
        json!({
            "type":"terminal_open", "reqId":"terminal", "clientRequestId":"terminal",
            "threadId":thread_id, "cols":80, "rows":24
        }),
    )
    .await;
    assert_eq!(terminal["ok"], true, "{terminal}");
    assert_eq!(
        terminal["value"]["terminal"]["cwd"],
        worktree.to_str().unwrap()
    );
    let terminal_id = terminal["value"]["terminal"]["terminalId"]
        .as_str()
        .unwrap();
    let closed = ask(&mut ws, json!({
        "type":"terminal_close", "reqId":"close", "clientRequestId":"close", "terminalId":terminal_id
    })).await;
    assert_eq!(closed["ok"], true, "{closed}");
    let main_terminal = ask(
        &mut ws,
        json!({
            "type":"terminal_open", "reqId":"main-terminal", "clientRequestId":"main-terminal",
            "threadId":main_id, "cols":80, "rows":24
        }),
    )
    .await;
    assert_eq!(main_terminal["ok"], true, "{main_terminal}");
    assert_eq!(
        main_terminal["value"]["terminal"]["cwd"],
        repo.to_str().unwrap()
    );
    let main_terminal_id = main_terminal["value"]["terminal"]["terminalId"]
        .as_str()
        .unwrap();
    let closed = ask(
        &mut ws,
        json!({
            "type":"terminal_close", "reqId":"main-close", "clientRequestId":"main-close",
            "terminalId":main_terminal_id
        }),
    )
    .await;
    assert_eq!(closed["ok"], true, "{closed}");

    let reverted = ask(
        &mut ws,
        json!({
            "type":"revert_checkpoint", "reqId":"revert", "clientRequestId":"revert",
            "threadId":thread_id, "turn":0, "restoreFiles":true
        }),
    )
    .await;
    assert_eq!(reverted["ok"], true, "{reverted}");
    assert_eq!(
        reverted["value"]["checkpointRevert"]["restoredFiles"], true,
        "{reverted}"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("a.txt")).unwrap(),
        "base\n"
    );
    assert!(!worktree.join("file2.txt").exists());
    assert!(!worktree.join("main-only.txt").exists());
    assert!(!repo.join("file2.txt").exists());
    assert_eq!(std::fs::read(repo.join("a.txt")).unwrap(), b"base\n");
    assert_eq!(
        std::fs::read(repo.join("main-only.txt")).unwrap(),
        b"main checkout bytes\n"
    );

    let undo = ask(
        &mut ws,
        json!({
            "type":"revert_checkpoint", "reqId":"undo", "clientRequestId":"undo",
            "threadId":thread_id, "undo":true, "restoreFiles":true
        }),
    )
    .await;
    assert_eq!(undo["ok"], true, "{undo}");
    assert_eq!(
        std::fs::read_to_string(worktree.join("a.txt")).unwrap(),
        "worktree edit\n"
    );
    assert_eq!(
        std::fs::read(worktree.join("file2.txt")).unwrap(),
        b"worktree untracked bytes\n"
    );
    assert_eq!(
        std::fs::read(repo.join("main-only.txt")).unwrap(),
        b"main checkout bytes\n"
    );

    drop(ws);
    host.shutdown().await;
    server.abort();
    let _ = server.await;
    drop(host);
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn fake_config(data: &Path) -> HostConfig {
    HostConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    }
}

#[path = "checkpoint_commits/reads.rs"]
mod commit_reads;

#[tokio::test]
async fn a_turn_is_checkpointed_and_its_changes_are_served() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    for (name, text) in [("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")] {
        std::fs::write(repo.join(name), text).unwrap();
    }
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "base"]);

    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let cfg = fake_config(&dir.path().join("data"));
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake.clone())))
        .await
        .unwrap();
    let ready = running.ready.clone();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{}?token=ui-secret", ready.ws_url))
        .await
        .unwrap();
    let started = ask(
        &mut ws,
        json!({
            "type":"start_thread","reqId":"r1","clientRequestId":"c1","kind":"user","title":"edit",
            "modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"full-access",
            "cwd": repo.to_str().unwrap(),"text":"change three files"
        }),
    )
    .await;
    assert_eq!(started["ok"], true, "{started}");
    let thread_id = started["value"]["threadId"].as_str().unwrap().to_owned();
    let tid = goat2_contracts::ThreadId::from(thread_id.as_str());
    while fake.active_turn(&tid).is_none() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // The baseline (turn 0) exists before the engine's turn touches anything.
    let refs = git(
        &repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/goat/checkpoints",
        ],
    );
    assert_eq!(refs.lines().count(), 1, "{refs}");
    assert!(refs.trim_end().ends_with("/turn/0"), "{refs}");

    // The agent changes exactly three files.
    std::fs::write(repo.join("a.txt"), "a changed\n").unwrap();
    std::fs::remove_file(repo.join("b.txt")).unwrap();
    std::fs::write(repo.join("d.txt"), "new\n").unwrap();

    // Wave B-2 mid-turn live diff: once the running turn changed files, Turn scope serves them live.
    let live = ask(
        &mut ws,
        json!({"type":"vcs_diff","reqId":"d1","threadId":thread_id,"scope":"turn"}),
    )
    .await;
    assert_eq!(live["type"], "vcs_diff", "{live}");
    assert_eq!(live["diff"]["state"], "ready", "{live}");
    assert_eq!(live["diff"]["turns"][1]["status"], "running", "{live}");
    assert_eq!(live["diff"]["totals"]["count"], 3, "{live}");
    // Uncommitted reads the folder now, while the turn runs.
    let unc = ask(
        &mut ws,
        json!({"type":"vcs_diff","reqId":"d2","threadId":thread_id,"scope":"uncommitted"}),
    )
    .await;
    assert_eq!(unc["diff"]["totals"]["count"], 3, "{unc}");

    assert!(fake.finish_turn(&tid, "done"));
    let mut n = 0;
    let list = loop {
        n += 1;
        let list = ask(
            &mut ws,
            json!({"type":"vcs_diff","reqId":format!("p{n}"),"threadId":thread_id,"scope":"turn"}),
        )
        .await;
        // Wait for the sealed checkpoint, not the live mid-turn diff.
        if list["diff"]["state"] == "ready" && list["diff"]["turns"][1]["status"] == "ready" {
            break list;
        }
        assert!(n < 200, "no checkpoint: {list}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    let files: Vec<(String, String)> = list["diff"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap().to_owned(),
                f["changeType"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        files,
        vec![
            ("a.txt".into(), "change".into()),
            ("b.txt".into(), "deleted".into()),
            ("d.txt".into(), "new".into())
        ]
    );
    assert_eq!(list["diff"]["turn"], 1);
    assert!(list["diff"]["runId"].is_string());

    let patch = ask(
        &mut ws,
        json!({
            "type":"vcs_patch","reqId":"x1","threadId":thread_id,
            "from":list["diff"]["from"],"to":list["diff"]["to"],"paths":["a.txt"]
        }),
    )
    .await;
    assert_eq!(patch["type"], "vcs_patch", "{patch}");
    assert!(
        patch["patch"]["patch"]
            .as_str()
            .unwrap()
            .contains("+a changed\n"),
        "{patch}"
    );
    assert_eq!(patch["patch"]["truncated"], false);

    let contents = ask(
        &mut ws,
        json!({
            "type":"vcs_diff_file_contents","reqId":"fc1","threadId":thread_id,
            "from":list["diff"]["from"],"to":list["diff"]["to"],
            "oldPath":"a.txt","newPath":"a.txt","changeType":"change"
        }),
    )
    .await;
    assert_eq!(contents["type"], "vcs_diff_file_contents", "{contents}");
    assert_eq!(contents["contents"]["oldContents"], "a\n", "{contents}");
    assert_eq!(
        contents["contents"]["newContents"], "a changed\n",
        "{contents}"
    );

    // A second run: once it ends, no answer shows the first run's turn in its place (review r1:
    // run.finished clears the active run before the capture is ready).
    let first_run = list["diff"]["runId"].clone();
    std::fs::write(
        repo.join("c.txt"),
        "c again
",
    )
    .unwrap();
    let sent = ask(&mut ws, json!({
        "type":"send_input","reqId":"s2","clientRequestId":"c2","threadId":thread_id,"text":"again","mode":"followup"
    }))
    .await;
    assert_eq!(sent["ok"], true, "{sent}");
    while fake.active_turn(&tid).is_none() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    std::fs::write(
        repo.join("e.txt"),
        "e
",
    )
    .unwrap();
    assert!(fake.finish_turn(&tid, "done again"));
    let mut n = 0;
    let second = loop {
        n += 1;
        let list = ask(
            &mut ws,
            json!({"type":"vcs_diff","reqId":format!("q{n}"),"threadId":thread_id,"scope":"turn"}),
        )
        .await;
        if list["diff"]["state"] == "ready" {
            assert_ne!(
                list["diff"]["runId"], first_run,
                "the previous turn was shown: {list}"
            );
            break list;
        }
        assert!(n < 400, "no second checkpoint: {list}");
    };
    assert_eq!(second["diff"]["turn"], 2);
    let names: Vec<&str> = second["diff"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    // v1 turn diffs run from the previous turn's checkpoint, so an edit made between turns (c.txt)
    // is the next turn's.
    assert_eq!(names, vec!["c.txt", "e.txt"]);

    git(&repo, &["add", "a.txt"]);
    std::fs::write(repo.join("a.txt"), "later edit\n").unwrap();
    let index = std::fs::read(repo.join(".git/index")).unwrap();
    for (scope, expected) in [("staged", "+a changed"), ("unstaged", "+later edit")] {
        let diff = ask(&mut ws, json!({"type":"vcs_diff","reqId":format!("scope-{scope}"),"threadId":thread_id,"scope":scope})).await;
        assert_eq!(diff["diff"]["state"], "ready", "{diff}");
        assert!(
            diff["diff"]["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["path"] == "a.txt"),
            "{diff}"
        );
        let patch = ask(&mut ws, json!({"type":"vcs_patch","reqId":format!("patch-{scope}"),"threadId":thread_id,"from":diff["diff"]["from"],"to":diff["diff"]["to"],"paths":["a.txt"]})).await;
        assert!(
            patch["patch"]["patch"].as_str().unwrap().contains(expected),
            "{patch}"
        );
        let fc = ask(
            &mut ws,
            json!({
                "type":"vcs_diff_file_contents","reqId":format!("fc-{scope}"),"threadId":thread_id,
                "from":diff["diff"]["from"],"to":diff["diff"]["to"],
                "oldPath":"a.txt","newPath":"a.txt","changeType":"change"
            }),
        )
        .await;
        assert_eq!(fc["type"], "vcs_diff_file_contents", "{fc}");
        assert_eq!(
            fc["contents"]["newContents"],
            if scope == "staged" {
                "a changed\n"
            } else {
                "later edit\n"
            },
            "{fc}"
        );
    }
    assert_eq!(index, std::fs::read(repo.join(".git/index")).unwrap());

    let bad = ask(&mut ws, json!({"type":"vcs_patch","reqId":"x2","threadId":thread_id,"from":"HEAD","to":"HEAD","paths":["a.txt"]})).await;
    assert_eq!(bad["type"], "error");
    assert_eq!(bad["code"], "bad_frame");
    let bad_fc = ask(
        &mut ws,
        json!({
            "type":"vcs_diff_file_contents","reqId":"x2-fc","threadId":thread_id,
            "from":"HEAD","to":"HEAD","oldPath":"a.txt","newPath":"a.txt","changeType":"change"
        }),
    )
    .await;
    assert_eq!(bad_fc["type"], "error", "{bad_fc}");
    assert_eq!(bad_fc["code"], "bad_frame", "{bad_fc}");
    let missing = ask(
        &mut ws,
        json!({"type":"vcs_diff","reqId":"x3","threadId":"nope","scope":"turn"}),
    )
    .await;
    assert_eq!(missing["code"], "thread_not_found");
}

#[tokio::test]
async fn a_run_cut_off_by_a_host_restart_never_reads_as_the_previous_turn() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    let data = dir.path().join("data");
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let running =
        goat2_host::server::start_with_engine(fake_config(&data), Some(Arc::new(fake.clone())))
            .await
            .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    let started = ask(
        &mut ws,
        json!({
            "type":"start_thread","reqId":"r1","clientRequestId":"c1","kind":"user","title":"edit",
            "modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"full-access",
            "cwd": repo.to_str().unwrap(),"text":"first"
        }),
    )
    .await;
    let thread_id = started["value"]["threadId"].as_str().unwrap().to_owned();
    let tid = goat2_contracts::ThreadId::from(thread_id.as_str());
    while fake.active_turn(&tid).is_none() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    std::fs::write(repo.join("a.txt"), "a1\n").unwrap();
    assert!(fake.finish_turn(&tid, "done"));
    let mut n = 0;
    let first_run = loop {
        n += 1;
        let list = ask(
            &mut ws,
            json!({"type":"vcs_diff","reqId":format!("p{n}"),"threadId":thread_id,"scope":"turn"}),
        )
        .await;
        // Wait for run 1's sealed checkpoint, not its live mid-turn diff.
        if list["diff"]["state"] == "ready" && list["diff"]["turns"][1]["status"] == "ready" {
            break list["diff"]["runId"].clone();
        }
        assert!(n < 400, "{list}");
    };
    let sent = ask(&mut ws, json!({"type":"send_input","reqId":"s2","clientRequestId":"c2","threadId":thread_id,"text":"second","mode":"followup"})).await;
    assert_eq!(sent["ok"], true, "{sent}");
    while fake.active_turn(&tid).is_none() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    std::fs::write(repo.join("b.txt"), "b\n").unwrap();
    // Run 2 changed b.txt: Turn scope serves run 2's live diff, never run 1's checkpoint.
    let live = ask(
        &mut ws,
        json!({"type":"vcs_diff","reqId":"w","threadId":thread_id,"scope":"turn"}),
    )
    .await;
    assert_eq!(live["diff"]["state"], "ready", "{live}");
    assert_eq!(live["diff"]["turn"], 2, "{live}");
    assert_eq!(live["diff"]["turns"][2]["status"], "running", "{live}");
    let second_run = live["diff"]["runId"].clone();
    assert_ne!(second_run, first_run);
    drop(ws);
    running.shutdown().await;
    // Model a host that died before the checkpoint service reserved run 2's turn: the index has no
    // entry for it, only the thread log knows the run (final review r2).
    let index_path = data
        .join("threads")
        .join(&thread_id)
        .join("checkpoints/index.json");
    let mut index: Value = serde_json::from_slice(&std::fs::read(&index_path).unwrap()).unwrap();
    index["turns"]
        .as_array_mut()
        .unwrap()
        .retain(|t| t["runId"] != second_run);
    std::fs::write(&index_path, serde_json::to_vec(&index).unwrap()).unwrap();

    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let running =
        goat2_host::server::start_with_engine(fake_config(&data), Some(Arc::new(fake.clone())))
            .await
            .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    for (n, run) in [None, Some(second_run.clone())].into_iter().enumerate() {
        let mut frame = json!({"type":"vcs_diff","reqId":format!("after{n}"),"threadId":thread_id,"scope":"turn"});
        if let Some(run) = run {
            frame["runId"] = run;
        }
        let list = ask(&mut ws, frame).await;
        assert_eq!(
            list["diff"]["runId"], second_run,
            "the previous turn was shown: {list}"
        );
        assert_ne!(list["diff"]["state"], "waiting_for_checkpoint", "{list}");
    }
    running.shutdown().await;
}
