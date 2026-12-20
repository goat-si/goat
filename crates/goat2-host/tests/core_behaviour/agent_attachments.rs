//! Lane AT (docs/design/agent-attachments.md): an agent's `attachments` are local file paths of
//! its own thread's boundary, uploaded into the receiving thread so its input carries real
//! attachments whose stored bytes are the file's.

use super::*;
use goat2_host::api::{ThreadLaunchArgs, ThreadSendArgs};
use serde_json::json;
use sha2::{Digest, Sha256};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot-really-a-png-but-the-magic-matches";

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn reason(result: &SurfaceResult) -> Option<&str> {
    match result {
        SurfaceResult::Error { error } => Some(error.reason.as_str()),
        _ => None,
    }
}

fn data_dir(t: &T) -> std::path::PathBuf {
    t._dir.as_ref().expect("test data dir").path().to_path_buf()
}

/// A user thread whose workspace is `cwd` (outside the host's data folder), running.
async fn start_in(t: &T, key: &str, cwd: &std::path::Path) -> ThreadId {
    let value = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(selection()),
            runtime_mode: None,
            cwd: Some(cwd.to_string_lossy().into_owned()),
            text: Some("go".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    let id = value.thread_id.unwrap();
    eventually("parent running", || running(t, &id)).await;
    id
}

/// The accepted inputs of `id` whose clientRequestId ends with `suffix`.
fn inputs(t: &T, id: &ThreadId, suffix: &str) -> Vec<goat2_contracts::InputAccepted> {
    t.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(input) if input.client_request_id.ends_with(suffix) => {
                Some(input)
            }
            _ => None,
        })
        .collect()
}

/// The stored bytes of an input's attachment, read from the receiving thread's folder.
fn stored(t: &T, thread: &ThreadId, attachment: &goat2_contracts::ChatAttachment) -> Vec<u8> {
    let blob = attachment.blob.as_ref().expect("attachment has its blob");
    std::fs::read(
        data_dir(t)
            .join("threads")
            .join(thread.as_str())
            .join(&blob.path),
    )
    .expect("blob readable")
}

async fn start_child(t: &T, parent: &Caller, task: &str) -> ThreadId {
    let started = t
        .host
        .mcp()
        .thread_start(
            parent,
            ThreadStartMcpInput {
                capabilities: None,
                task: task.into(),
                ..thread_start_input("")
            },
        )
        .await;
    child_id(&started)
}

fn send(id: &ThreadId, key: &str, paths: &[std::path::PathBuf]) -> ThreadSendArgs {
    serde_json::from_value(json!({
        "threadId": id,
        "text": "see attached",
        "clientRequestId": key,
        "attachments": paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>(),
    }))
    .unwrap()
}

#[tokio::test]
async fn a_child_gets_an_image_whose_stored_bytes_are_the_file() {
    let t = setup(manual()).await;
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws.path().join("shots")).unwrap();
    let shot = ws.path().join("shots").join("screen.png");
    std::fs::write(&shot, PNG).unwrap();
    let parent = start_in(&t, "att-a1", ws.path()).await;
    let pc = caller(&t, &parent).await;
    let child = start_child(&t, &pc, "look at what I send").await;

    let sent = t
        .host
        .mcp()
        .thread_send(&pc, send(&child, "a1", std::slice::from_ref(&shot)))
        .await;
    assert!(matches!(sent, SurfaceResult::Ok { .. }), "{sent:?}");
    let got = inputs(&t, &child, ":send:a1");
    assert_eq!(got.len(), 1, "one input");
    let attachments = &got[0].attachments;
    assert_eq!(attachments.len(), 1);
    let a = &attachments[0];
    assert_eq!(a.kind, goat2_contracts::ChatAttachmentType::Image);
    assert_eq!(a.name, "screen.png");
    assert_eq!(a.mime_type, "image/png");
    assert_eq!(a.size_bytes, PNG.len() as u64);
    assert_eq!(
        sha(&stored(&t, &child, a)),
        sha(PNG),
        "SHA-256 of the stored bytes"
    );

    // A keyed retry finds the first input and moves nothing.
    let again = t
        .host
        .mcp()
        .thread_send(&pc, send(&child, "a1", std::slice::from_ref(&shot)))
        .await;
    let SurfaceResult::Ok { value, .. } = &again else {
        panic!("retry: {again:?}")
    };
    assert_eq!(value["deduplicated"], json!(true));
    assert_eq!(inputs(&t, &child, ":send:a1").len(), 1);
}

#[tokio::test]
async fn thread_start_and_an_attachment_only_launch_carry_their_files() {
    let t = setup(manual()).await;
    let ws = tempfile::tempdir().unwrap();
    let log = ws.path().join("build.log");
    std::fs::write(&log, b"error: something\n").unwrap();
    let parent = start_in(&t, "att-start", ws.path()).await;
    let pc = caller(&t, &parent).await;

    let started = t
        .host
        .mcp()
        .thread_start(
            &pc,
            ThreadStartMcpInput {
                capabilities: None,
                task: "read the log".into(),
                attachments: Some(vec![log.to_string_lossy().into_owned()]),
                ..thread_start_input("")
            },
        )
        .await;
    let child = child_id(&started);
    let first = inputs(&t, &child, ":start");
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].attachments.len(), 1);
    let a = &first[0].attachments[0];
    assert_eq!(
        (a.kind.clone(), a.name.as_str(), a.mime_type.as_str()),
        (
            goat2_contracts::ChatAttachmentType::File,
            "build.log",
            "text/plain"
        )
    );
    assert_eq!(stored(&t, &child, a), b"error: something\n");

    let args: ThreadLaunchArgs = serde_json::from_value(json!({
        "title": "with a file only",
        "cwd": ws.path(),
        "attachments": [log.to_string_lossy()],
    }))
    .unwrap();
    let launched = t.host.mcp().thread_launch(&pc, args).await;
    let SurfaceResult::Ok { value, .. } = &launched else {
        panic!("launch: {launched:?}")
    };
    let id = ThreadId::new(value["threadId"].as_str().unwrap());
    let first = inputs(&t, &id, ":launch");
    assert_eq!(first.len(), 1, "an attachment-only launch starts its run");
    assert_eq!(first[0].text, "");
    assert_eq!(
        stored(&t, &id, &first[0].attachments[0]),
        b"error: something\n"
    );
}

#[tokio::test]
async fn paths_outside_the_boundary_secrets_links_and_oversize_files_are_refused() {
    let t = setup(manual()).await;
    let ws = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let outside = elsewhere.path().join("notes.txt");
    std::fs::write(&outside, b"x").unwrap();
    std::fs::write(ws.path().join(".env"), b"TOKEN=1").unwrap();
    std::fs::write(ws.path().join("server.pem"), b"k").unwrap();
    let mut big = PNG.to_vec();
    big.resize(11 * 1024 * 1024, 0);
    std::fs::write(ws.path().join("big.png"), &big).unwrap();
    std::fs::write(ws.path().join("ok.txt"), b"ok").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, ws.path().join("link.txt")).unwrap();
    let parent = start_in(&t, "att-refuse", ws.path()).await;
    let pc = caller(&t, &parent).await;
    let child = start_child(&t, &pc, "wait").await;

    let refused = |paths: Vec<std::path::PathBuf>, key: &str| {
        let args = send(&child, key, &paths);
        let host = t.host.clone();
        let pc = pc.clone();
        async move { host.mcp().thread_send(&pc, args).await }
    };
    let r = refused(vec![outside.clone()], "r1").await;
    assert_eq!(reason(&r), Some("attachment_outside_boundary"), "{r:?}");
    let r = refused(vec![ws.path().join(".env")], "r2").await;
    assert_eq!(reason(&r), Some("attachment_secret_path"), "{r:?}");
    let r = refused(vec![ws.path().join("server.pem")], "r3").await;
    assert_eq!(reason(&r), Some("attachment_secret_path"), "{r:?}");
    let r = refused(vec![ws.path().join("big.png")], "r4").await;
    assert_eq!(reason(&r), Some("payload_too_large"), "{r:?}");
    #[cfg(unix)]
    {
        let r = refused(vec![ws.path().join("link.txt")], "r5").await;
        assert_eq!(reason(&r), Some("attachment_symlink"), "{r:?}");
    }
    let r = refused(vec![ws.path().join("ok.txt"); 9], "r6").await;
    assert_eq!(reason(&r), Some("invalid_params"), "{r:?}");
    // One bad path refuses the whole call: the good file did not go either.
    let r = refused(vec![ws.path().join("ok.txt"), outside.clone()], "r7").await;
    assert_eq!(reason(&r), Some("attachment_outside_boundary"), "{r:?}");
    for key in ["r1", "r2", "r3", "r4", "r5", "r6", "r7"] {
        assert!(
            inputs(&t, &child, &format!(":send:{key}")).is_empty(),
            "{key} sent nothing"
        );
    }
}

#[tokio::test]
async fn keyed_retries_answer_first_even_after_the_file_moved() {
    let t = setup(manual()).await;
    let ws = tempfile::tempdir().unwrap();
    let shot = ws.path().join("shot.png");
    std::fs::write(&shot, PNG).unwrap();
    let parent = start_in(&t, "att-retry", ws.path()).await;
    let pc = caller(&t, &parent).await;
    let child = start_child(&t, &pc, "wait").await;

    let first = t
        .host
        .mcp()
        .thread_send(&pc, send(&child, "k-move", std::slice::from_ref(&shot)))
        .await;
    assert!(matches!(first, SurfaceResult::Ok { .. }), "{first:?}");
    let launch = || -> ThreadLaunchArgs {
        serde_json::from_value(json!({
            "title": "keyed",
            "cwd": ws.path(),
            "message": "look",
            "clientRequestId": "launch-1",
            "attachments": [shot.to_string_lossy()],
        }))
        .unwrap()
    };
    let launched = t.host.mcp().thread_launch(&pc, launch()).await;
    let SurfaceResult::Ok { value: one, .. } = &launched else {
        panic!("launch: {launched:?}")
    };
    // The file is gone: retries still get their first answers, and nothing is made twice.
    std::fs::remove_file(&shot).unwrap();
    let again = t
        .host
        .mcp()
        .thread_send(&pc, send(&child, "k-move", std::slice::from_ref(&shot)))
        .await;
    let SurfaceResult::Ok { value, .. } = &again else {
        panic!("send retry: {again:?}")
    };
    assert_eq!(value["deduplicated"], json!(true));
    let relaunched = t.host.mcp().thread_launch(&pc, launch()).await;
    let SurfaceResult::Ok { value: two, .. } = &relaunched else {
        panic!("launch retry: {relaunched:?}")
    };
    assert_eq!(two["threadId"], one["threadId"], "the same thread");
    assert_eq!(two["deduplicated"], json!(true));
    // The same key with other arguments is a conflict.
    let mut other = launch();
    other.message = Some("something else".into());
    let mismatch = t.host.mcp().thread_launch(&pc, other).await;
    assert_eq!(
        reason(&mismatch),
        Some("idempotency_mismatch"),
        "{mismatch:?}"
    );
}

#[tokio::test]
async fn a_refused_launch_attachment_makes_no_thread() {
    let t = setup(manual()).await;
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join(".env"), b"TOKEN=1").unwrap();
    let parent = start_in(&t, "att-nothread", ws.path()).await;
    let pc = caller(&t, &parent).await;
    let before = t.host.store().cards().len();
    let args: ThreadLaunchArgs = serde_json::from_value(json!({
        "title": "secret",
        "cwd": ws.path(),
        "message": "x",
        "attachments": [ws.path().join(".env").to_string_lossy()],
    }))
    .unwrap();
    let refused = t.host.mcp().thread_launch(&pc, args).await;
    assert_eq!(
        reason(&refused),
        Some("attachment_secret_path"),
        "{refused:?}"
    );
    assert_eq!(t.host.store().cards().len(), before, "no thread was made");
}
