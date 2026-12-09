//! Host WS command path tests for desktop-to-desktop Pen 2 invites (`machine_invite_create` and
//! `machine_join_invite`): non-replay secret safety, Pen roundtrip, and `LocalUiOnly` phone refusal.
#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;

use goat2_contracts::ClientFrame;
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::phone::phone_frame_allowed;
use goat2_host_testkit as _;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

fn open_test_host(dir: &Path) -> Host {
    let (store, _) = LaneAStore::open(dir).unwrap();
    let engine = Arc::new(FakeEngine::new(FakeScript::default()));
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "test-ui-token".into(),
        dir.display().to_string(),
    );
    let stall = StallRecorder::open(dir).unwrap();
    Host::open(opts, Arc::new(store), engine, stall).unwrap()
}

fn spawn_fake_pen(dir: &Path, replies: Vec<&'static str>) {
    let pen_dir = dir.join("pen");
    std::fs::create_dir_all(&pen_dir).unwrap();
    std::fs::write(pen_dir.join("channel"), "release\n").unwrap();
    let listener = tokio::net::UnixListener::bind(pen_dir.join("control.sock")).unwrap();
    tokio::spawn(async move {
        for reply in replies {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let (read, mut write) = tokio::io::split(stream);
            let mut line = String::new();
            let _ = BufReader::new(read).read_line(&mut line).await;
            let _ = write.write_all(reply.as_bytes()).await;
        }
    });
}

#[tokio::test]
async fn machine_invite_create_is_never_replayed_and_refused_for_phones() {
    let dir = tempfile::Builder::new()
        .prefix("p10miw")
        .tempdir_in("/tmp")
        .unwrap();
    spawn_fake_pen(
        dir.path(),
        vec![
            "{\"token\":\"goat2pen1_onceOnlyToken99\",\"relay\":\"https://relay.example\",\"expiresAt\":1893456000000,\"command\":\"curl -fsSL https://dl.example/i.sh | sh\",\"windowsCommand\":\"irm https://dl.example/i.ps1 | iex\"}\n",
        ],
    );
    let host = open_test_host(dir.path());
    assert!(host.serves_machine_invite());

    let frame = ClientFrame::MachineInviteCreate {
        req_id: "r1".into(),
        client_request_id: "c-invite-1".into(),
    };
    assert!(!phone_frame_allowed(&frame));

    let first = host
        .command(frame.clone())
        .await
        .expect("first invite succeeds");
    let invite = first.machine_invite.expect("machine_invite payload");
    assert_eq!(invite.token, "goat2pen1_onceOnlyToken99");

    // Repeating the same clientRequestId must return invite_already_created and never replay the token.
    let repeat = host.command(frame).await.expect_err("repeat must refuse");
    assert_eq!(repeat.reason.as_str(), "invite_already_created");
}

#[tokio::test]
async fn machine_join_invite_runs_on_host_and_is_refused_for_phones() {
    let dir = tempfile::Builder::new()
        .prefix("p10mjw")
        .tempdir_in("/tmp")
        .unwrap();
    spawn_fake_pen(
        dir.path(),
        vec![
            "{\"ok\":true}\n",
            "{\"self\":\"n2\",\"members\":[{\"nodeId\":\"n1\",\"name\":\"home\"},{\"nodeId\":\"n2\",\"name\":\"laptop\"}]}\n",
        ],
    );
    let host = open_test_host(dir.path());

    let frame = ClientFrame::MachineJoinInvite {
        req_id: "r2".into(),
        client_request_id: "c-join-1".into(),
        token: "goat2pen1_joinToken42".into(),
        name: Some("laptop".into()),
    };
    assert!(!phone_frame_allowed(&frame));

    let joined = host.command(frame).await.expect("join succeeds");
    assert_eq!(joined.machine_join.and_then(|j| j.machines), Some(2));
}
