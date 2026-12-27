//! Part 10 first run and account menu through a live host (lane goat2_p10_owner_ui): the "machineIdentity"
//! capability, "identity_read" / "identity_set" on the host's command path against a scripted Pen node, and the
//! phone refusal.
// The scripted Pen node listens on a Unix socket, so this file is Unix-only.
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::{Arc, Mutex};

use goat2_contracts::{ClientFrame, IdentityAccountMode, SharedNameReason, TailscaleState};
use goat2_fleet::naming::TailscaleRead;
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::identity::IdentityProbes;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::phone::phone_frame_allowed;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

struct NoTailscale;
impl IdentityProbes for NoTailscale {
    fn tailscale(&self) -> TailscaleRead {
        TailscaleRead::missing()
    }
    fn system_full_name(&self) -> Option<String> {
        Some("Jun Kim".into())
    }
    fn machine_label(&self) -> String {
        "cursor".into()
    }
}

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

/// A Pen node named "cursor" with no owner record yet, applying "name" and "owner".
fn scripted_pen(data: &Path) -> Arc<Mutex<Vec<String>>> {
    std::fs::create_dir_all(data.join("pen")).unwrap();
    std::fs::write(data.join("pen/channel"), "release\n").unwrap();
    let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();
    let ops = Arc::new(Mutex::new(Vec::new()));
    let state = Arc::new(Mutex::new(("cursor".to_owned(), None::<String>)));
    let seen = ops.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (seen, state) = (seen.clone(), state.clone());
            tokio::spawn(async move {
                let mut r = BufReader::new(stream);
                let mut line = String::new();
                if r.read_line(&mut line).await.is_err() {
                    return;
                }
                let op: Value = serde_json::from_str(&line).unwrap();
                seen.lock()
                    .unwrap()
                    .push(op["op"].as_str().unwrap().to_owned());
                let answer = {
                    let mut s = state.lock().unwrap();
                    match op["op"].as_str().unwrap() {
                        "name" => s.0 = op["name"].as_str().unwrap().to_owned(),
                        "owner" => s.1 = Some(op["ownerName"].as_str().unwrap().to_owned()),
                        _ => {}
                    }
                    if op["op"] == "ls" {
                        json!({"self": "n1", "members": [{"nodeId": "n1", "name": s.0, "self": true}], "locked": true})
                    } else {
                        let mut v = json!({"nodeId": "n1", "name": s.0, "members": 1});
                        if let Some(o) = &s.1 {
                            v["owner"] = json!({"ownerName": o, "updatedAt": 1});
                        }
                        v
                    }
                };
                let mut bytes = serde_json::to_vec(&answer).unwrap();
                bytes.push(b'\n');
                let _ = r.into_inner().write_all(&bytes).await;
            });
        }
    });
    ops
}

#[tokio::test]
async fn first_run_names_run_on_the_host_command_path() {
    // A Unix socket path is short (SUN_LEN): the data folder is under /tmp (the AGENTS.md exception for sockets).
    let dir = tempfile::Builder::new()
        .prefix("p10ws")
        .tempdir_in("/tmp")
        .unwrap();
    let data = std::fs::canonicalize(dir.path()).unwrap();
    let ops = scripted_pen(&data);
    let host = open_test_host(&data);
    assert!(
        WsHost::serves_machine_identity(&host),
        "host_status.machineIdentity"
    );
    host.set_identity_probes(Arc::new(NoTailscale));

    let read = |id: &str| ClientFrame::IdentityRead {
        req_id: id.into(),
        client_request_id: "read-1".into(),
    };
    let before = host
        .command(read("r1"))
        .await
        .expect("identity_read")
        .identity
        .expect("identity");
    assert_eq!(before.machine_name.as_deref(), Some("cursor"));
    assert_eq!(before.shared_name, Some(SharedNameReason::ImageHostname));
    assert_eq!(before.suggested_owner_name.as_deref(), Some("Jun Kim"));
    assert_eq!(before.account, IdentityAccountMode::Anonymous);
    assert_eq!(before.tailscale, TailscaleState::Missing);
    assert!(before.needs_confirmation);

    let after = host
        .command(ClientFrame::IdentitySet {
            req_id: "r2".into(),
            client_request_id: "set-1".into(),
            owner_name: Some("Jun Kim".into()),
            machine_name: Some("cc-11".into()),
        })
        .await
        .expect("identity_set")
        .identity
        .expect("identity");
    assert_eq!(after.owner_name.as_deref(), Some("Jun Kim"));
    assert_eq!(after.machine_name.as_deref(), Some("cc-11"));
    assert!(!after.needs_confirmation);

    // The same read id reads Pen again (never a replayed answer).
    let again = host
        .command(read("r3"))
        .await
        .expect("identity_read")
        .identity
        .expect("identity");
    assert_eq!(again.machine_name.as_deref(), Some("cc-11"));
    assert!(!again.needs_confirmation);
    let seen = ops.lock().unwrap().clone();
    assert_eq!(seen.iter().filter(|o| *o == "owner").count(), 1, "{seen:?}");
    assert_eq!(seen.iter().filter(|o| *o == "name").count(), 1, "{seen:?}");

    let bad = host
        .command(ClientFrame::IdentitySet {
            req_id: "r4".into(),
            client_request_id: "set-2".into(),
            owner_name: Some("bad\u{0}name".into()),
            machine_name: None,
        })
        .await
        .expect_err("a control character is refused");
    assert_eq!(bad.reason, "invalid_request");

    for frame in [
        read("p1"),
        ClientFrame::IdentitySet {
            req_id: "p2".into(),
            client_request_id: "p2".into(),
            owner_name: None,
            machine_name: None,
        },
    ] {
        assert!(
            !phone_frame_allowed(&frame),
            "phones never rename the owner or this machine: {frame:?}"
        );
    }
}

/// This machine's row in the fleet feed (Settings > Account title, Settings > Machines, Bot Home > Computers).
fn local_row_name(host: &Host, node_id: &str) -> Option<String> {
    let snapshot = WsHost::fleet(host)?.ok()?;
    snapshot
        .machines
        .iter()
        .find(|m| m.status.machine.node_id == node_id)
        .map(|m| m.status.machine.name.clone())
}

/// #5795: the machine name chosen in Welcome and changed with Edit names names this machine's fleet row (the
/// OS label only until a name is confirmed), wakes open fleet feeds, keeps the node id and survives a restart.
#[tokio::test]
async fn fleet_row_takes_the_machine_name_chosen_in_welcome() {
    // A Unix socket path is short (SUN_LEN): the data folder is under /tmp (the AGENTS.md exception for sockets).
    let dir = tempfile::Builder::new()
        .prefix("p5795")
        .tempdir_in("/tmp")
        .unwrap();
    let data = std::fs::canonicalize(dir.path()).unwrap();
    let _ops = scripted_pen(&data);
    let host = open_test_host(&data);
    host.set_identity_probes(Arc::new(NoTailscale));
    host.set_machine(goat2_contracts::MachineRef {
        node_id: "dev-1".into(),
        name: "devin-box".into(),
    });
    let read = |id: &str| ClientFrame::IdentityRead {
        req_id: id.into(),
        client_request_id: format!("read-{id}"),
    };

    // Pen names the machine "cursor" but nobody confirmed it: the OS label stays.
    let first = host.command(read("r1")).await.unwrap().identity.unwrap();
    assert!(first.needs_confirmation);
    assert_eq!(local_row_name(&host, "dev-1").as_deref(), Some("devin-box"));

    let mut status = WsHost::watch_host_status(&host);
    status.borrow_and_update();
    host.command(ClientFrame::IdentitySet {
        req_id: "s1".into(),
        client_request_id: "set-1".into(),
        owner_name: Some("Jun Kim".into()),
        machine_name: Some("nightly-cedar-qa".into()),
    })
    .await
    .expect("identity_set");
    assert!(
        status.has_changed().unwrap(),
        "a new name wakes the fleet feeds"
    );
    assert_eq!(
        local_row_name(&host, "dev-1").as_deref(),
        Some("nightly-cedar-qa")
    );

    // Account > Edit names.
    host.command(ClientFrame::IdentitySet {
        req_id: "s2".into(),
        client_request_id: "set-2".into(),
        owner_name: None,
        machine_name: Some("nightly-maple-qa".into()),
    })
    .await
    .expect("rename");
    assert_eq!(
        local_row_name(&host, "dev-1").as_deref(),
        Some("nightly-maple-qa")
    );
    drop(host);

    // A restart on the same data folder: the startup read names the row before any client asks.
    let restarted = open_test_host(&data);
    restarted.set_identity_probes(Arc::new(NoTailscale));
    restarted.start(&[]).await.expect("host start");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    let name = loop {
        let name = WsHost::fleet(&restarted)
            .and_then(Result::ok)
            .and_then(|s| s.machines.first().map(|m| m.status.machine.name.clone()));
        if name.as_deref() == Some("nightly-maple-qa") || tokio::time::Instant::now() >= deadline {
            break name;
        }
        // discipline-allow: test-fixed-sleep bounded poll for the host's startup label task (no child process)
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    restarted.shutdown().await;
    assert_eq!(name.as_deref(), Some("nightly-maple-qa"));
}

#[test]
fn host_open_seeds_machine_identity_immediately_before_start() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path());
    let persisted = std::fs::read_to_string(dir.path().join("environment-id"))
        .expect("Host::open writes environment-id");
    let machine = WsHost::this_machine(&host).expect(
        "this_machine() must be populated immediately on Host::open before Host::start/scutil",
    );
    assert_eq!(machine.node_id, persisted.trim());
    assert!(!machine.name.trim().is_empty());
}
