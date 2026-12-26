//! Focused integration tests for media-only turns (empty/whitespace prompt text with validated
//! attachments) across `SendInput`, `StartThread`, and MCP `thread.send`, plus empty-turn
//! rejection and video attachment metadata projection (`durationMs`, `width`, `height`).

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    AttachmentUploadRequest, ChatAttachment, ChatAttachmentType, ClientFrame, InputMode, ItemId,
    LogEvent, MachineRef, ModelSelection, ParentRef, RuntimeMode, ThreadId, ThreadKind,
    WorkspaceStrategy,
};
use serde_json::json;

use crate::api::{Caller, McpHost, SurfaceResult, ThreadSendArgs, WsHost};
use crate::core::commands::{NewThread, create_thread, engine_config};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::surface::HostMcp;

/// Minimal valid ISO BMFF MP4 container (15s, 1280x720) parsed by `video_metadata`.
fn synthetic_mp4_15s_1280x720() -> Vec<u8> {
    let bx = |fourcc: &[u8; 4], payload: &[u8]| -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    };
    let mut ftyp_p = Vec::new();
    ftyp_p.extend_from_slice(b"isom");
    ftyp_p.extend_from_slice(&0u32.to_be_bytes());
    ftyp_p.extend_from_slice(b"isom");
    let ftyp = bx(b"ftyp", &ftyp_p);

    let mut mvhd_p = vec![0u8; 20];
    mvhd_p[12..16].copy_from_slice(&1000u32.to_be_bytes());
    mvhd_p[16..20].copy_from_slice(&15_000u32.to_be_bytes());
    let mvhd = bx(b"mvhd", &mvhd_p);

    let mut tkhd_p = vec![0u8; 84];
    tkhd_p[40..44].copy_from_slice(&0x0001_0000i32.to_be_bytes());
    tkhd_p[56..60].copy_from_slice(&0x0001_0000i32.to_be_bytes());
    tkhd_p[76..80].copy_from_slice(&(1280u32 << 16).to_be_bytes());
    tkhd_p[80..84].copy_from_slice(&(720u32 << 16).to_be_bytes());
    let tkhd = bx(b"tkhd", &tkhd_p);

    let mut hdlr_p = vec![0u8; 24];
    hdlr_p[8..12].copy_from_slice(b"vide");
    let mdia = bx(b"mdia", &bx(b"hdlr", &hdlr_p));
    let trak = bx(b"trak", &[tkhd, mdia].concat());
    let moov = bx(b"moov", &[mvhd, trak].concat());
    [ftyp, moov].concat()
}

async fn open_host(
    auto_finish: bool,
) -> (tempfile::TempDir, tempfile::TempDir, Host, Arc<FakeEngine>) {
    let dir = tempfile::Builder::new()
        .prefix("goat-media-data-")
        .tempdir()
        .unwrap();
    let ws = tempfile::Builder::new()
        .prefix("goat-media-ws-")
        .tempdir()
        .unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish,
        ..Default::default()
    }));
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "t".into(),
            ws.path().display().to_string(),
        )
        .with_peer_tools(Arc::new(crate::McpDispatch)),
        Arc::new(store),
        fake.clone(),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.set_machine(MachineRef {
        node_id: "media-test-local".into(),
        name: "media-test-local".into(),
    });
    host.start(&[]).await.unwrap();
    (dir, ws, host, fake)
}

fn default_model() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5".into(),
        options: None,
    }
}

async fn upload_video_for_test(
    host: &Host,
    thread_id: Option<&ThreadId>,
    key: &str,
    name: &str,
    bytes: &[u8],
) -> ChatAttachment {
    let uploads = host.files_state().uploads().clone();
    let prepared = uploads
        .create(
            thread_id,
            key,
            AttachmentUploadRequest::File {
                name: name.into(),
                mime_type: "video/mp4".into(),
                size_bytes: bytes.len() as u64,
            },
        )
        .expect("prepare upload");
    let token = prepared
        .relative_url
        .rsplit('/')
        .next()
        .expect("upload token in relative_url")
        .to_owned();
    uploads
        .put(
            token,
            Some(bytes.len() as u64),
            axum::body::Body::from(bytes.to_vec()),
        )
        .await
        .expect("publish upload bytes")
}

async fn wait_for_active_run(host: &Host, thread_id: &ThreadId) -> goat2_contracts::RunId {
    let (mut rx, _) = host.watch(thread_id);
    let check = || {
        host.store()
            .card(thread_id)
            .and_then(|c| c.active_run_id)
            .filter(|r| {
                host.runtime_of(thread_id)
                    .and_then(|rt| rt.active_run)
                    .as_ref()
                    == Some(r)
            })
    };
    if let Some(run) = check() {
        return run;
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let _ = rx.recv().await;
            if let Some(run) = check() {
                return run;
            }
        }
    })
    .await
    .expect("active run started within timeout")
}

async fn wait_for_run_finished(host: &Host, thread_id: &ThreadId) {
    let (mut rx, _) = host.watch(thread_id);
    let done = || {
        host.store()
            .read_after(thread_id, 0)
            .ok()
            .is_some_and(|lines| {
                lines
                    .iter()
                    .any(|l| matches!(l.event, LogEvent::RunFinished(_)))
            })
    };
    if done() {
        return;
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let _ = rx.recv().await;
            if done() {
                return;
            }
        }
    })
    .await
    .expect("run finished within timeout");
}

#[tokio::test]
async fn send_input_rejects_empty_text_without_attachments_and_preserves_workspace() {
    let (_dir, _ws, host, _fake) = open_host(true).await;
    let thread_id = create_thread(
        &host,
        Some(ThreadId::new("thr_empty_send")),
        NewThread {
            kind: ThreadKind::User,
            title: "New thread".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_config(
                &default_model(),
                RuntimeMode::FullAccess,
                host.options().default_cwd.clone(),
            ),
            project_id: None,
        },
    )
    .unwrap()
    .id;

    let err = WsHost::command(
        &host,
        ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "req-empty-1".into(),
            client_request_id: "empty-send-1".into(),
            thread_id: thread_id.clone(),
            text: "   \n\t ".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: Some(WorkspaceStrategy::Root { branch: None }),
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        },
    )
    .await
    .expect_err("whitespace-only turn with no attachments must be rejected");
    assert_eq!(err.reason, "invalid_request");
    assert!(
        err.message.contains("attachment"),
        "expected attachment hint in error, got: {}",
        err.message
    );
    // Workspace must not be mutated before empty-turn rejection.
    let card = host.store().card(&thread_id).unwrap();
    assert!(
        card.workspace.is_none(),
        "empty SendInput must not mutate card workspace"
    );

    host.shutdown().await;
}

#[tokio::test]
async fn send_input_and_start_thread_admit_media_only_video_turns_with_metadata_projection() {
    let (_dir, _ws, host, fake) = open_host(true).await;
    let mp4 = synthetic_mp4_15s_1280x720();

    // 1. StartThread with empty text + draft video attachment seeds card title from sniffed video
    // metadata and triggers initial title generation (never skipped as trivial or custom).
    let draft = upload_video_for_test(&host, None, "draft-vid-1", "demo.mp4", &mp4).await;
    assert_eq!(draft.duration_ms, Some(15_000));
    assert_eq!(draft.width, Some(1280));
    assert_eq!(draft.height, Some(720));

    // Strip client-supplied video fields to verify StartThread uses host-sniffed draft metadata.
    let client_draft = ChatAttachment {
        duration_ms: None,
        width: None,
        height: None,
        ..draft.clone()
    };
    let started = WsHost::command(
        &host,
        ClientFrame::StartThread {
            machine: None,
            req_id: "req-start-media".into(),
            client_request_id: "start-media-only-1".into(),
            kind: ThreadKind::User,
            title: None,
            bot_id: None,
            parent: None,
            side_chat_of: None,
            project_id: None,
            cwd: Some(host.options().default_cwd.clone()),
            additional_workspace_roots: None,
            workspace_strategy: None,
            model_selection: Some(default_model()),
            runtime_mode: Some(RuntimeMode::FullAccess),
            interaction_mode: None,
            text: Some("   ".into()),
            mode: None,
            attachments: Some(vec![client_draft]),
            context_records: None,
        },
    )
    .await
    .expect("media-only StartThread must succeed");
    let thread_id = started.thread_id.expect("started thread id");
    wait_for_run_finished(&host, &thread_id).await;

    let card = host.store().card(&thread_id).unwrap();
    assert_eq!(card.title, "demo.mp4", "readable until the automatic title");
    let lines = host.store().read_after(&thread_id, 0).unwrap();
    assert!(
        lines.iter().any(|l| matches!(
            &l.event,
            LogEvent::ThreadChanged(c) if c.title_regeneration.is_some()
        )),
        "media-only first turn must trigger initial title generation"
    );

    // Delivered engine input carries the video attachment with sniffed metadata intact.
    let delivered_atts = fake.input_attachments();
    assert!(
        delivered_atts.iter().any(|(tid, atts)| {
            tid == &thread_id
                && atts.iter().any(|a| {
                    a.name == "demo.mp4"
                        && a.duration_ms == Some(15_000)
                        && a.width == Some(1280)
                        && a.height == Some(720)
                })
        }),
        "engine must receive video attachment with sniffed metadata: {delivered_atts:?}"
    );

    // 2. Follow-up SendInput with empty text + uploaded video attachment succeeds cleanly.
    let follow_att =
        upload_video_for_test(&host, Some(&thread_id), "follow-vid-1", "clip2.mp4", &mp4).await;
    WsHost::command(
        &host,
        ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "req-follow-media".into(),
            client_request_id: "follow-media-only-1".into(),
            thread_id: thread_id.clone(),
            text: "".into(),
            mode: InputMode::Followup,
            attachments: Some(vec![follow_att]),
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        },
    )
    .await
    .expect("media-only SendInput must succeed");

    // title_messages surfaces video metadata for title regeneration prompts.
    let title_msgs = goat2_host_kit::title_messages::title_messages(
        |before, limit| host.store().read_page(&thread_id, before, limit),
        |blob| host.store().read_blob(&thread_id, blob),
        u64::MAX,
    )
    .unwrap();
    let ctx = goat2_host_kit::title_prompt::format_thread_title_context(&title_msgs);
    assert!(
        ctx.contains("demo.mp4 (1280x720, 15s)"),
        "title regeneration context must surface video metadata, got:\n{ctx}"
    );

    host.shutdown().await;
}

#[tokio::test]
async fn mcp_thread_send_rejects_empty_and_admits_media_only_turns() {
    let (dir, _ws, host, _fake) = open_host(false).await;
    let parent = create_thread(
        &host,
        Some(ThreadId::new("thr_parent_media")),
        NewThread {
            kind: ThreadKind::User,
            title: "parent".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_config(
                &default_model(),
                RuntimeMode::FullAccess,
                host.options().default_cwd.clone(),
            ),
            project_id: None,
        },
    )
    .unwrap()
    .id;
    WsHost::command(
        &host,
        ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "req-p-start".into(),
            client_request_id: "p-start-1".into(),
            thread_id: parent.clone(),
            text: "start parent".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        },
    )
    .await
    .unwrap();
    let active_run = wait_for_active_run(&host, &parent).await;
    let caller = Caller {
        thread_id: parent.clone(),
        run_id: active_run,
        process_generation: host
            .runtime_of(&parent)
            .map_or(1, |rt| rt.process_generation),
        kind: ThreadKind::User,
    };
    let child = create_thread(
        &host,
        Some(ThreadId::new("thr_child_media")),
        NewThread {
            kind: ThreadKind::Worker,
            title: "child".into(),
            bot_id: None,
            parent: Some(ParentRef::new(
                parent.clone(),
                ItemId::new("it_spawn_media"),
            )),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_config(
                &default_model(),
                RuntimeMode::FullAccess,
                host.options().default_cwd.clone(),
            ),
            project_id: None,
        },
    )
    .unwrap()
    .id;

    // 1. Omitted text + no attachments -> deserializes cleanly, rejected with invalid_params.
    let empty_args: ThreadSendArgs = serde_json::from_value(json!({
        "threadId": child.as_str(),
        "clientRequestId": "mcp-empty-1"
    }))
    .expect("ThreadSendArgs allows omitted text");
    match host.mcp().thread_send(&caller, empty_args).await {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "invalid_params"),
        other => panic!("expected invalid_params for empty thread.send, got {other:?}"),
    }

    // 2. Whitespace-only text + whitespace-only attachment path -> rejected with invalid_params.
    let blank_att_args: ThreadSendArgs = serde_json::from_value(json!({
        "threadId": child.as_str(),
        "text": "   ",
        "attachments": ["   "],
        "clientRequestId": "mcp-empty-2"
    }))
    .unwrap();
    match host.mcp().thread_send(&caller, blank_att_args).await {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "invalid_params"),
        other => panic!("expected invalid_params for blank attachment path, got {other:?}"),
    }

    // 3. Omitted text + valid local MP4 attachment inside caller's thread artifacts folder -> accepted!
    let artifacts_dir = dir
        .path()
        .join("threads")
        .join(parent.as_str())
        .join("artifacts");
    std::fs::create_dir_all(&artifacts_dir).unwrap();
    let mp4_path = artifacts_dir.join("demo.mp4");
    std::fs::write(&mp4_path, synthetic_mp4_15s_1280x720()).unwrap();
    let media_args: ThreadSendArgs = serde_json::from_value(json!({
        "threadId": child.as_str(),
        "attachments": [mp4_path.to_string_lossy()],
        "clientRequestId": "mcp-media-only-1"
    }))
    .unwrap();
    match host.mcp().thread_send(&caller, media_args).await {
        SurfaceResult::Ok { value, .. } => {
            assert!(value["inputId"].is_string(), "expected inputId: {value:?}");
        }
        other => panic!("expected media-only thread.send to succeed, got {other:?}"),
    }

    // Parent's ChildStarted.task surfaces the video attachment metadata instead of "".
    let parent_lines = host.store().read_after(&parent, 0).unwrap();
    let child_task = parent_lines.iter().find_map(|l| match &l.event {
        LogEvent::ChildStarted(cs) if cs.child_thread_id == child => Some(cs.task.as_str()),
        _ => None,
    });
    assert_eq!(
        child_task,
        Some("[Attachments: demo.mp4 (1280x720, 15s)]"),
        "media-only ChildStarted.task should project sniffed video metadata"
    );

    // Child's InputAccepted carries the uploaded video attachment with sniffed metadata.
    let child_lines = host.store().read_after(&child, 0).unwrap();
    let has_video = child_lines.iter().any(|l| match &l.event {
        LogEvent::InputAccepted(inp) => {
            inp.text.is_empty()
                && inp.attachments.iter().any(|a| {
                    a.kind == ChatAttachmentType::File
                        && a.name == "demo.mp4"
                        && a.duration_ms == Some(15_000)
                        && a.width == Some(1280)
                        && a.height == Some(720)
                })
        }
        _ => false,
    });
    assert!(
        has_video,
        "child log missing media-only InputAccepted with video metadata"
    );

    host.shutdown().await;
}
