use super::*;
use goat2_contracts::MeshHello;

#[path = "pen_links_quiet_tests.rs"]
mod pen_links_quiet_tests;
#[path = "pen_links_s4c_tests.rs"]
mod pen_links_s4c_tests;

#[path = "pen_links_join_tests.rs"]
mod pen_links_join_tests;
#[path = "pen_links_memory_sync_tests.rs"]
mod pen_links_memory_sync_tests;
#[path = "pen_links_probe_wait_tests.rs"]
mod pen_links_probe_wait_tests;

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const T: &str = "2026-11-30T00:00:00Z";

/// A release bundle ships goat2-pen beside goat2-host (server archive root, desktop resources/bin, the macOS app's
/// Contents/Resources/bin); that copy wins over one on PATH or in ~/.local/bin, so an installed GOAT runs the Pen it
/// shipped with.
#[test]
fn pen_binary_prefers_the_copy_beside_the_host_executable() {
    let root = tempfile::tempdir().expect("tempdir");
    let name = goat2_mesh::pen::binary_name(PenChannel::Release);
    let bundle = root.path().join("bundle");
    let on_path = root.path().join("path");
    let home = root.path().join("home");
    let local_bin = home.join(".local").join("bin");
    for dir in [&bundle, &on_path, &local_bin] {
        std::fs::create_dir_all(dir).expect("mkdir");
        let bin = dir.join(&name);
        std::fs::write(&bin, b"pen").expect("write pen");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
    }
    let path_var = || Some(std::env::join_paths([&on_path]).expect("PATH"));
    assert_eq!(
        resolve_pen_binary(&name, Some(&bundle), path_var(), Some(home.clone())),
        Some(bundle.join(&name))
    );
    // Without a bundled copy: PATH, then ~/.local/bin.
    let empty = root.path().join("empty");
    std::fs::create_dir_all(&empty).expect("mkdir");
    assert_eq!(
        resolve_pen_binary(&name, Some(&empty), path_var(), Some(home.clone())),
        Some(on_path.join(&name))
    );
    assert_eq!(
        resolve_pen_binary(&name, Some(&empty), None, Some(home.clone())),
        Some(local_bin.join(&name))
    );
    // A directory with the Pen's name beside the host is no binary.
    let dir_named_pen = root.path().join("dirpen");
    std::fs::create_dir_all(dir_named_pen.join(&name)).expect("mkdir");
    assert_eq!(
        resolve_pen_binary(&name, Some(&dir_named_pen), None, None),
        None
    );
    assert_eq!(
        goat2_mesh::pen::binary_name(PenChannel::Dev),
        format!("goat2-dev-pen-rust{}", std::env::consts::EXE_SUFFIX)
    );
}

#[test]
fn host_holds_fold_with_ui_and_survive_disconnect() {
    let mut state = InterestState::default();
    state.host_holds.insert("held".into());
    state.set_interest(1, "held", MachineInterest::Focus);
    state.set_interest(1, "other", MachineInterest::Visible);
    assert_eq!(state.folded().get("held"), Some(&MachineInterest::Focus));
    assert!(state.disconnect(1));
    assert_eq!(state.folded().get("held"), Some(&MachineInterest::Visible));
    assert!(!state.folded().contains_key("other"));
    state.host_holds.remove("held");
    assert!(state.folded().is_empty());
}

fn hello(device: &str) -> PeerHello {
    PeerHello {
        hello: MeshHello {
            protocol_version: 1,
            min_protocol_version: 1,
            capabilities: vec!["cards".into()],
            host_version: "1".into(),
        },
        machine: serde_json::from_value(
            serde_json::json!({"nodeId": device, "name": "Peer's chosen name"}),
        )
        .unwrap(),
    }
}

/// decide with this host's member list naming node A "Mac mini".
fn d(bindings: &Bindings, alerts: &IdentityAlerts, node: &str, device: &str) -> Decision {
    decide(bindings, alerts, node, &hello(device), T, |n| {
        (n == A).then(|| "Mac mini".to_owned())
    })
}

fn links(bindings: Arc<Bindings>, alerts: Arc<IdentityAlerts>) -> Arc<PenLinks> {
    PenLinks::new(
        PenNode::locate(
            Some("/nonexistent/pen"),
            Path::new("/"),
            Path::new("/"),
            PenChannel::Dev,
        ),
        PathBuf::from("/nonexistent/goat2-dev-pen"),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        alerts,
    )
}

#[tokio::test]
async fn unreadable_6212_cache_is_distinct_from_empty() {
    let data = tempfile::tempdir().unwrap();
    let empty = Bindings::load(data.path());
    assert!(empty.readable());
    std::fs::create_dir_all(data.path().join("mesh/cache.json")).unwrap();
    let pen = links(
        Arc::new(Bindings::load(data.path())),
        Arc::new(IdentityAlerts::default()),
    );
    assert!(!pen.bindings_readable());
    pen.stop();
}

#[tokio::test]
async fn cached_member_is_not_purged_before_first_pen_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("remote.sqlite");
    let mut cache = goat2_thread_store::remote_card_cache::RemoteCardCache::open(&path).unwrap();
    cache
        .atomic_replace_machine_with_generation("device-a", "epoch", "epoch", 7, &[])
        .unwrap();
    cache
        .atomic_replace_machine_with_generation("device-b", "epoch", "epoch", 8, &[])
        .unwrap();
    drop(cache);
    let remote = RemoteLinks::with_cache(&path).unwrap();
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    bindings.check_and_bind("device-b", B, T).unwrap();
    let pen = PenLinks::new(
        PenNode::locate(
            Some("/nonexistent/pen"),
            Path::new("/"),
            Path::new("/"),
            PenChannel::Dev,
        ),
        PathBuf::from("/nonexistent/goat2-dev-pen"),
        "self".into(),
        remote.clone(),
        bindings,
        Arc::new(IdentityAlerts::default()),
    );
    pen.reconcile_links();
    assert_eq!(remote.hub().answer(None).machines.len(), 2);
    // A snapshot that lacks a member takes it out of memory but keeps its disk cache (Pen may report it late).
    pen.sync(&[member(A)]);
    assert_eq!(remote.hub().answer(None).machines.len(), 1);
    pen.sync(&[]);
    assert!(remote.hub().answer(None).machines.is_empty());
    pen.stop();
    remote.stop_all();
    {
        let cache = goat2_thread_store::remote_card_cache::RemoteCardCache::open(&path).unwrap();
        assert_eq!(
            cache
                .load_machine_cursor("device-a")
                .unwrap()
                .unwrap()
                .remote_seq,
            7
        );
        assert_eq!(
            cache
                .load_machine_cursor("device-b")
                .unwrap()
                .unwrap()
                .remote_seq,
            8
        );
    }
    drop(pen);
    drop(remote);

    // Forgetting a device (its binding gone) is the explicit decision that purges its disk cache at the next
    // snapshot after a restart; the still-bound machine keeps its cache and resumes.
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let remote = RemoteLinks::with_cache(&path).unwrap();
    assert_eq!(remote.hub().answer(None).machines.len(), 2);
    let pen = PenLinks::new(
        PenNode::locate(
            Some("/nonexistent/pen"),
            Path::new("/"),
            Path::new("/"),
            PenChannel::Dev,
        ),
        PathBuf::from("/nonexistent/goat2-dev-pen"),
        "self".into(),
        remote.clone(),
        bindings,
        Arc::new(IdentityAlerts::default()),
    );
    pen.sync(&[member(A), member(B)]);
    pen.stop();
    remote.stop_all();
    let cache = goat2_thread_store::remote_card_cache::RemoteCardCache::open(&path).unwrap();
    assert_eq!(
        cache
            .load_machine_cursor("device-a")
            .unwrap()
            .unwrap()
            .remote_seq,
        7
    );
    assert!(cache.load_machine_cursor("device-b").unwrap().is_none());
}

/// Owner rule: a hello whose device id is bound to another Pen node is refused (no link) and raises an identity
/// alert naming the refused node with fixed text and the host-known holder, never the peer's name; nothing rebinds.
#[test]
fn a_device_id_held_by_another_node_is_refused_with_an_identity_alert() {
    let (bindings, alerts) = (Bindings::in_memory(), IdentityAlerts::default());
    assert_eq!(
        d(&bindings, &alerts, A, "device-x"),
        Decision::Link(hello("device-x").machine)
    );
    assert_eq!(
        d(&bindings, &alerts, B, "device-x"),
        Decision::Refused(Refusal::DeviceHeld { holder: A.into() })
    );
    assert_eq!(
        bindings.device_of(A).as_deref(),
        Some("device-x"),
        "never rebound"
    );
    assert_eq!(bindings.device_of(B), None);
    let list = alerts.list();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].kind, FleetAlertKind::Identity);
    assert_eq!(
        (
            list[0].machine.node_id.as_str(),
            list[0].machine.name.as_str()
        ),
        (B, UNKNOWN_MACHINE)
    );
    assert_eq!(list[0].key, format!("{B}:identity"));
    let holder = list[0].holder.as_ref().unwrap();
    assert_eq!(
        (holder.node_id.as_str(), holder.name.as_str()),
        ("device-x", "Mac mini"),
        "from this host's list"
    );
    assert!(!serde_json::to_string(&list[0]).unwrap().contains("chosen"));
    // a node that comes back with another device id is refused too (no holder: that id is unbound)
    assert_eq!(
        d(&bindings, &alerts, A, "device-y"),
        Decision::Refused(Refusal::NodeChanged {
            before: "device-x".into()
        })
    );
}

/// Owner rule: "Forget device" clears the binding and the machine pairs again on its next hello; only its own node
/// may take it back during the hold. forget never moves a device id; a refused node id is not a device id.
#[tokio::test]
async fn forget_then_the_next_hello_pairs_again() {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    let pen = links(bindings.clone(), alerts.clone());
    d(&bindings, &alerts, A, "device-x");
    d(&bindings, &alerts, B, "device-x");
    assert!(!pen.forget(B), "a refused Pen node id is not a device id");
    assert!(pen.forget("device-x"));
    assert_eq!(bindings.device_of(A), None);
    assert_eq!(
        d(&bindings, &alerts, B, "device-x"),
        Decision::Refused(Refusal::DeviceHeld { holder: A.into() })
    );
    assert_eq!(
        d(&bindings, &alerts, A, "device-x"),
        Decision::Link(hello("device-x").machine),
        "re-paired"
    );
    assert!(!pen.forget("never-seen"));
}

/// trust_machine: moves the device id the person saw to the refused node, only while that is still what the node
/// claims and another node still holds it; the former holder is refused afterwards.
#[tokio::test]
async fn trust_moves_the_device_only_on_current_information() {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    let pen = links(bindings.clone(), alerts.clone());
    d(&bindings, &alerts, A, "device-x");
    d(&bindings, &alerts, B, "device-x");
    assert_eq!(
        pen.trust(B, "device-other"),
        Trust::Changed,
        "not what it claims"
    );
    assert_eq!(pen.trust(A, "device-x"), Trust::NoAlert);
    assert_eq!(pen.trust(B, "device-x"), Trust::Done);
    assert!(pen.alerts().is_empty());
    assert_eq!(bindings.device_of(B).as_deref(), Some("device-x"));
    assert_eq!(
        d(&bindings, &alerts, A, "device-x"),
        Decision::Refused(Refusal::DeviceHeld { holder: B.into() })
    );
    assert_eq!(pen.trust(B, "device-x"), Trust::NoAlert, "already trusted");
}

/// The table lives in the mesh cache file: a binding survives a restart, unknown fields of the file are kept.
#[test]
fn bindings_persist_in_the_mesh_cache_and_keep_unknown_fields() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
    std::fs::write(
        dir.path().join("mesh/cache.json"),
        r#"{"machines":[],"future":1}"#,
    )
    .unwrap();
    let bindings = Bindings::load(dir.path());
    bindings.check_and_bind("device-x", A, T).unwrap();
    let again = Bindings::load(dir.path());
    assert_eq!(again.device_of(A).as_deref(), Some("device-x"));
    let raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("mesh/cache.json")).unwrap())
            .unwrap();
    assert_eq!(raw["future"], 1);
}

fn member(node: &str) -> SnapshotMember {
    SnapshotMember {
        node_id: node.into(),
        noise_pub: "x".into(),
        name: "member".into(),
        online: true,
    }
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn relay_samples_follow_current_bindings_and_keep_the_last_sample_on_failure() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("channel"), "dev\n").unwrap();
    let node = PenNode {
        dir: dir.path().to_owned(),
        channel: PenChannel::Dev,
    };
    let listener = UnixListener::bind(node.socket_path()).unwrap();
    let (answers, mut answer_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (requests, mut request_rx) = tokio::sync::mpsc::unbounded_channel();
    let (completed, mut completion_rx) = tokio::sync::mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let mut socket = BufReader::new(socket);
            let mut request = String::new();
            socket.read_line(&mut request).await.unwrap();
            requests.send(request).unwrap();
            let Some(answer) = answer_rx.recv().await else {
                break;
            };
            socket
                .get_mut()
                .write_all(format!("{answer}\n").as_bytes())
                .await
                .unwrap();
            let mut rest = Vec::new();
            socket.read_to_end(&mut rest).await.unwrap();
            completed.send(()).unwrap();
        }
    });
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    d(&bindings, &alerts, A, "device-a");
    d(&bindings, &alerts, B, "device-b");
    let (changed, mut changes) = watch::channel(0u64);
    let pen = PenLinks::with_on_change(
        node,
        PathBuf::from("/nonexistent/pen"),
        "self".into(),
        RemoteLinks::new(),
        bindings.clone(),
        alerts,
        Some(Arc::new(move || {
            changed.send_modify(|n| *n += 1);
        })),
    );
    let mut offline = member(B);
    offline.online = false;
    let mut offline_a = member(A);
    offline_a.online = false;
    // The relay figure is only served on fleet feeds, which hold an observer (Perf-R7).
    let _observer = pen.acquire_observer();
    pen.sync(&[offline_a, offline]);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if pen
                .members
                .lock()
                .unwrap()
                .values()
                .all(|m| m.task.is_finished())
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    changes.borrow_and_update();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), request_rx.recv())
            .await
            .expect("Pen request in time")
            .unwrap(),
        "{\"op\":\"ls\"}\n"
    );
    let report = serde_json::json!({"trafficReading":1,"members":[
        {"nodeId":A,"self":false,"traffic24h":{"in":3,"out":4,"relays":[{"url":"https://private.example","in":3,"out":4}]}},
        {"nodeId":B,"self":false,"traffic24h":{"in":8,"out":9,"relays":[{"url":"","in":8,"out":9}]}},
        {"nodeId":"cccccccccccccccccccccccccc","self":false,"traffic24h":{"in":50,"out":50,"relays":[{"url":"","in":50,"out":50}]}}
    ]}).to_string();
    answers.send(report.clone()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while pen.fleet_relay_usage().is_none() {
            changes.changed().await.unwrap();
        }
    })
    .await
    .expect("first relay sample");
    let usage = pen.fleet_relay_usage().unwrap();
    assert_eq!(usage.bytes_today, 24);
    assert_eq!(usage.per_machine_bytes.get("device-a"), Some(&7));
    assert_eq!(usage.per_machine_bytes.get("device-b"), Some(&17));
    assert_eq!(usage.per_machine_bytes.len(), 2);
    assert_eq!(usage.cap_bytes, 30_000_000_000);
    assert_eq!(usage.device_warning_bytes, 5_000_000_000);
    tokio::time::timeout(Duration::from_secs(10), completion_rx.recv())
        .await
        .expect("sample completes in time")
        .unwrap();
    let previous_wakes = *changes.borrow_and_update();
    tokio::time::advance(Duration::from_secs(120)).await;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), request_rx.recv())
            .await
            .expect("Pen request in time")
            .unwrap(),
        "{\"op\":\"ls\"}\n"
    );
    answers.send(report).unwrap();
    tokio::time::timeout(Duration::from_secs(10), completion_rx.recv())
        .await
        .expect("sample completes in time")
        .unwrap();
    tokio::time::advance(Duration::from_secs(120)).await;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), request_rx.recv())
            .await
            .expect("Pen request in time")
            .unwrap(),
        "{\"op\":\"ls\"}\n"
    );
    answers.send("invalid".into()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), completion_rx.recv())
        .await
        .expect("failed sample completes in time")
        .unwrap();
    // the sampler applies an answer before its connection ends; one more yield lets a (wrong) clear land first
    tokio::task::yield_now().await;
    assert_eq!(
        *changes.borrow_and_update(),
        previous_wakes,
        "neither the same sample nor a failed one wakes subscribers"
    );
    assert_eq!(
        pen.fleet_relay_usage().map(|u| u.bytes_today),
        Some(24),
        "a failed sample keeps the last valid report"
    );
    tokio::time::advance(Duration::from_secs(120)).await;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), request_rx.recv())
            .await
            .expect("Pen request in time")
            .unwrap(),
        "{\"op\":\"ls\"}\n"
    );
    answers
        .send(
            serde_json::json!({"trafficReading":1,"members":[
                {"nodeId":A,"self":false,"traffic24h":{"in":3,"out":4,"relays":[{"url":"","in":3,"out":4}]}},
                {"nodeId":B,"self":false,"traffic24h":{"in":8,"out":9,"relays":[{"url":"","in":8,"out":9}]}}
            ]})
            .to_string(),
        )
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), completion_rx.recv())
        .await
        .expect("next sample completes in time")
        .unwrap();
    bindings.forget_device("device-a");
    assert_eq!(pen.fleet_relay_usage().unwrap().bytes_today, 17);
    pen.sync(&[member(A)]);
    assert_eq!(pen.fleet_relay_usage().unwrap().bytes_today, 0);
    pen.stop();
    assert!(pen.fleet_relay_usage().is_none());
    server.abort();
}

/// Lane E P2-1: a member that leaves the mesh loses its link and alert at once, but its binding stays (identity
/// memory, not access): another node claiming its device id is still refused, the former node rebinds on its return.
#[tokio::test]
async fn a_member_leaving_keeps_its_binding_and_loses_its_alert() {
    const C: &str = "cccccccccccccccccccccccccc";
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    let pen = links(bindings.clone(), alerts.clone());
    pen.sync(&[member(A), member(B)]);
    d(&bindings, &alerts, A, "device-x");
    d(&bindings, &alerts, B, "device-x");
    assert_eq!(pen.alerts().len(), 1);
    pen.sync(&[member(A)]);
    assert!(pen.alerts().is_empty(), "B left: its alert goes");
    pen.sync(&[member(C)]);
    assert_eq!(
        bindings.device_of(A).as_deref(),
        Some("device-x"),
        "A left: its binding stays"
    );
    assert_eq!(
        d(&bindings, &alerts, C, "device-x"),
        Decision::Refused(Refusal::DeviceHeld { holder: A.into() })
    );
    pen.sync(&[member(A), member(C)]);
    assert_eq!(
        d(&bindings, &alerts, A, "device-x"),
        Decision::Link(hello("device-x").machine),
        "the former node rebinds"
    );
    drop(pen);
    assert_eq!(
        bindings.device_of(A).as_deref(),
        Some("device-x"),
        "dropping the links (a session restart) keeps bindings"
    );
}

/// Lane E P2-2: a cache file that does not parse is moved aside, never overwritten; the new file holds only new
/// bindings.
#[test]
fn an_unparsable_cache_is_kept_aside() {
    let dir = tempfile::tempdir().unwrap();
    let mesh = dir.path().join("mesh");
    std::fs::create_dir_all(&mesh).unwrap();
    std::fs::write(mesh.join("cache.json"), b"{not json").unwrap();
    let bindings = Bindings::load(dir.path());
    assert_eq!(bindings.device_of(A), None);
    bindings.check_and_bind("device-y", B, T).unwrap();
    let aside: Vec<_> = std::fs::read_dir(&mesh)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("cache.json.unreadable-"))
        .collect();
    assert_eq!(aside.len(), 1, "{aside:?}");
    assert_eq!(std::fs::read(mesh.join(&aside[0])).unwrap(), b"{not json");
    let raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(mesh.join("cache.json")).unwrap()).unwrap();
    assert_eq!(raw["bindings"].as_array().unwrap().len(), 1);
    assert_eq!(raw["bindings"][0]["deviceId"], "device-y");
}

/// Pool cc-03 P2-2: a new binding that cannot be written is not made (no alert, table unchanged), so a restart can
/// never hand its device id to whichever node says it first; it binds once the file can be written.
#[test]
fn a_binding_that_cannot_be_written_is_not_made() {
    let dir = tempfile::tempdir().unwrap();
    let bindings = Bindings::load(dir.path());
    std::fs::write(dir.path().join("mesh"), b"a file where the folder goes").unwrap();
    let alerts = IdentityAlerts::default();
    assert_eq!(
        d(&bindings, &alerts, A, "device-x"),
        Decision::Refused(Refusal::NotSaved)
    );
    assert_eq!(bindings.device_of(A), None);
    assert!(alerts.list().is_empty(), "not an identity problem");
    std::fs::remove_file(dir.path().join("mesh")).unwrap();
    assert_eq!(
        d(&bindings, &alerts, A, "device-x"),
        Decision::Link(hello("device-x").machine)
    );
    assert_eq!(
        Bindings::load(dir.path()).device_of(A).as_deref(),
        Some("device-x")
    );
}

#[tokio::test]
async fn relay_counters_drain_state_and_fleet_telemetry_projection() {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    let pen = links(bindings.clone(), alerts.clone());
    pen.sync(&[member(A), member(B)]);
    assert_eq!(
        d(&bindings, &alerts, A, "device-a"),
        Decision::Link(hello("device-a").machine)
    );
    assert_eq!(
        d(&bindings, &alerts, B, "device-b"),
        Decision::Link(hello("device-b").machine)
    );

    // Record relayed traffic on A and direct traffic on B.
    pen.record_relay_traffic(
        A,
        1024,
        512,
        Some("https://relay-a.example.invalid".to_owned()),
    );
    pen.record_relay_traffic(A, 256, 128, None);
    pen.record_connection_path(B, false, None);
    pen.record_relay_traffic(B, 64, 32, None);

    let ca = pen.relay_counters_for_device("device-a");
    assert_eq!(ca.bytes_in, 1280);
    assert_eq!(ca.bytes_out, 640);
    assert_eq!(ca.total_bytes(), 1920);
    assert_eq!(ca.relayed_connections, 1);
    assert_eq!(
        ca.active_relay_url.as_deref(),
        Some("https://relay-a.example.invalid")
    );
    assert!(ca.is_relayed());

    let cb = pen.relay_counters_for_device("device-b");
    assert_eq!(cb.bytes_in, 64);
    assert_eq!(cb.bytes_out, 32);
    assert_eq!(cb.direct_connections, 1);
    assert!(!cb.is_relayed());

    let agg = pen.aggregate_relay_counters();
    assert_eq!(agg.bytes_in, 1344);
    assert_eq!(agg.bytes_out, 672);
    assert_eq!(agg.total_bytes(), 2016);
    assert_eq!(agg.relayed_connections, 1);
    assert_eq!(agg.direct_connections, 1);
    assert_eq!(
        agg.active_relay_url.as_deref(),
        Some("https://relay-a.example.invalid")
    );

    // Drain state defaults to Active and updates cleanly per device.
    assert_eq!(pen.machine_drain_state("device-a"), DrainState::Active);
    pen.set_machine_drain_state("device-a", DrainState::Cordoned);
    assert_eq!(pen.machine_drain_state("device-a"), DrainState::Cordoned);
    assert_eq!(pen.machine_drain_state("device-b"), DrainState::Active);

    // fleet_machine_telemetry projects FleetMachine + DrainState + RelayTrafficCounters.
    let telemetry = pen.fleet_machine_telemetry();
    assert_eq!(telemetry.len(), 2);
    assert_eq!(telemetry[0].machine.status.machine.node_id, "device-a");
    assert_eq!(telemetry[0].drain_state, DrainState::Cordoned);
    assert_eq!(telemetry[0].relay, Some(ca));
    assert_eq!(telemetry[1].machine.status.machine.node_id, "device-b");
    assert_eq!(telemetry[1].drain_state, DrainState::Active);
    assert_eq!(telemetry[1].relay, Some(cb));

    // Resetting back to Active removes the override.
    pen.set_machine_drain_state("device-a", DrainState::Active);
    assert_eq!(pen.machine_drain_state("device-a"), DrainState::Active);
}

#[tokio::test]
async fn relay_telemetry_tracks_active_links_without_reconnect_inflation_or_unverified_override() {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    let pen = links(bindings.clone(), alerts.clone());
    pen.sync(&[member(A), member(B)]);
    assert_eq!(
        d(&bindings, &alerts, A, "device-a"),
        Decision::Link(hello("device-a").machine)
    );
    assert_eq!(
        d(&bindings, &alerts, B, "device-b"),
        Decision::Link(hello("device-b").machine)
    );

    // Repeated reconnects on the same peer must NOT inflate direct_connections / relayed_connections.
    for _ in 0..5 {
        pen.record_connection_path(A, false, None);
    }
    pen.record_relay_traffic(A, 100, 50, None);
    let ca = pen.relay_counters_for_node(A);
    assert_eq!(ca.direct_connections, 1);
    assert_eq!(ca.relayed_connections, 0);
    assert_eq!(ca.active_relay_url, None);
    assert!(!ca.is_relayed());
    assert_eq!(pen.active_path_for_node(A), Some(MachinePath::Direct));

    // Unverified remote self-report must NOT mark a locally direct link as relayed.
    pen.record_reported_relay_url(A, Some("https://spoofed-relay.example.invalid".to_owned()));
    pen.record_relay_traffic(
        A,
        200,
        25,
        Some("https://spoofed-relay.example.invalid".to_owned()),
    );
    let ca_after_report = pen.relay_counters_for_node(A);
    assert_eq!(ca_after_report.direct_connections, 1);
    assert_eq!(ca_after_report.relayed_connections, 0);
    assert_eq!(ca_after_report.active_relay_url, None);
    assert!(!ca_after_report.is_relayed());
    assert_eq!(ca_after_report.bytes_in, 300);
    assert_eq!(ca_after_report.bytes_out, 75);
    assert_eq!(pen.active_path_for_node(A), Some(MachinePath::Direct));
    assert_eq!(
        pen.reported_relay_url_for_node(A).as_deref(),
        Some("https://spoofed-relay.example.invalid")
    );

    // Repeated relayed reconnects on B stay at relayed_connections = 1.
    for _ in 0..4 {
        pen.record_connection_path(B, true, Some("https://relay-b.example.invalid".to_owned()));
    }
    pen.record_relay_traffic(B, 512, 256, None);
    let cb = pen.relay_counters_for_node(B);
    assert_eq!(cb.direct_connections, 0);
    assert_eq!(cb.relayed_connections, 1);
    assert_eq!(
        cb.active_relay_url.as_deref(),
        Some("https://relay-b.example.invalid")
    );
    assert!(cb.is_relayed());

    // Aggregate reflects exactly 1 direct + 1 relayed active link.
    let agg = pen.aggregate_relay_counters();
    assert_eq!(agg.direct_connections, 1);
    assert_eq!(agg.relayed_connections, 1);
    assert_eq!(agg.bytes_in, 812);
    assert_eq!(agg.bytes_out, 331);

    // Disconnecting B clears its active path and active_relay_url while preserving monotonic bytes.
    pen.record_connection_disconnected(B);
    let cb_disc = pen.relay_counters_for_node(B);
    assert_eq!(cb_disc.direct_connections, 0);
    assert_eq!(cb_disc.relayed_connections, 0);
    assert_eq!(cb_disc.active_relay_url, None);
    assert!(!cb_disc.is_relayed());
    assert_eq!(cb_disc.bytes_in, 512);
    assert_eq!(cb_disc.bytes_out, 256);
    assert_eq!(pen.active_path_for_node(B), None);

    // Aggregate now reports 1 direct and 0 relayed, with preserved monotonic bytes.
    let agg_after_disc = pen.aggregate_relay_counters();
    assert_eq!(agg_after_disc.direct_connections, 1);
    assert_eq!(agg_after_disc.relayed_connections, 0);
    assert_eq!(agg_after_disc.active_relay_url, None);
    assert_eq!(agg_after_disc.bytes_in, 812);
    assert_eq!(agg_after_disc.bytes_out, 331);

    // Reconnecting B as direct switches cleanly without stale relay URL.
    pen.record_connection_path(B, false, None);
    let cb_direct = pen.relay_counters_for_node(B);
    assert_eq!(cb_direct.direct_connections, 1);
    assert_eq!(cb_direct.relayed_connections, 0);
    assert_eq!(cb_direct.active_relay_url, None);
    assert!(!cb_direct.is_relayed());
    let agg_both_direct = pen.aggregate_relay_counters();
    assert_eq!(agg_both_direct.direct_connections, 2);
    assert_eq!(agg_both_direct.relayed_connections, 0);
}

#[tokio::test]
async fn unlinked_fleet_machines_state_reflects_pen_online_flag() {
    assert_eq!(
        PenLinksConfig::default().max_active_links,
        DEFAULT_MAX_ACTIVE_LINKS
    );
    assert_eq!(
        PenLinksConfig::default().idle_evict_after,
        DEFAULT_IDLE_EVICT_AFTER
    );

    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    bindings.check_and_bind("device-a", A, T).unwrap();
    bindings.check_and_bind("device-b", B, T).unwrap();
    let pen = links(bindings, alerts);
    pen.sync(&[
        SnapshotMember {
            node_id: A.into(),
            noise_pub: "x".into(),
            name: "Online Peer".into(),
            online: true,
        },
        SnapshotMember {
            node_id: B.into(),
            noise_pub: "y".into(),
            name: "Offline Peer".into(),
            online: false,
        },
    ]);

    let machines = pen.fleet_machines();
    assert_eq!(machines.len(), 2);
    let a = machines
        .iter()
        .find(|m| m.status.machine.node_id == "device-a")
        .unwrap();
    assert_eq!(
        a.status.link.as_ref().unwrap().phase,
        goat2_contracts::MachineLinkPhase::Idle
    );
    let b = machines
        .iter()
        .find(|m| m.status.machine.node_id == "device-b")
        .unwrap();
    assert_eq!(a.status.state, MachineState::Online);
    assert!(a.status.path.is_none());
    assert_eq!(b.status.state, MachineState::Offline);
    assert!(b.status.path.is_none());
    // #5550/#5551: each row names the Pen node its device is bound to, so a join handshake's node id finds it.
    assert_eq!(a.pen_node_id.as_deref(), Some(A));
    assert_eq!(b.pen_node_id.as_deref(), Some(B));
    pen.stop();
}

#[derive(Clone, Default)]
struct SharedLogBuffer(Arc<Mutex<Vec<u8>>>);

impl SharedLogBuffer {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(|p| p.into_inner())).into_owned()
    }
}

struct SharedLogWriter(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for SharedLogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SharedLogBuffer {
    type Writer = SharedLogWriter;
    fn make_writer(&'a self) -> Self::Writer {
        SharedLogWriter(self.0.clone())
    }
}

fn capture_warnings(buf: &SharedLogBuffer) -> impl tracing::Subscriber + Send + Sync {
    goat2_host_testkit::keep_tracing_callsites_live();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .with_writer(buf.clone())
        .finish()
}

struct NeverConnectTransport;

impl PeerTransport for NeverConnectTransport {
    fn open(&self, _target: ServiceTarget) -> TransportFuture {
        Box::pin(async { std::future::pending().await })
    }
}

struct IdleCardConn;

impl CardConn for IdleCardConn {
    async fn next(&mut self) -> Option<SourceFrame> {
        std::future::pending().await
    }
}

struct IdleCardSource;

impl CardSource for IdleCardSource {
    type Conn = IdleCardConn;
    async fn open(
        &mut self,
        _after: Option<(goat2_contracts::Epoch, u64)>,
    ) -> Result<Self::Conn, LinkError> {
        Ok(IdleCardConn)
    }
}

#[tokio::test]
async fn attach_link_refusal_logs_clear_reason_with_device_and_node_id() {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    let remote_links = RemoteLinks::new();
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self".into(),
        remote_links.clone(),
        bindings,
        alerts,
        None,
    );

    // 1. Pre-attach device-a so attach_link hits AttachError::Attached.
    remote_links
        .add(
            goat2_fleet::machine_ref("device-a", "Peer A").unwrap(),
            IdleCardSource,
            DialRank::Direct,
        )
        .unwrap();
    let attached_logs = SharedLogBuffer::default();
    let sub = capture_warnings(&attached_logs);
    tracing::subscriber::with_default(sub, || {
        pen.attach_link("device-a", &member(A), 0);
    });
    let attached_text = attached_logs.text();
    assert!(
        attached_text.contains(A)
            && attached_text.contains("device-a")
            && attached_text.contains("already has an active link"),
        "expected Attached refusal to name node, device, and reason; got: {attached_text}"
    );

    // 2. Fill the remaining remote machine slots so attach_link hits AttachError::Full.
    let cap = remote_links.hub().machine_cap();
    for i in 1..cap {
        remote_links
            .add(
                goat2_fleet::machine_ref(&format!("filler-{i}"), "Filler").unwrap(),
                IdleCardSource,
                DialRank::Direct,
            )
            .unwrap();
    }
    let full_logs = SharedLogBuffer::default();
    let sub = capture_warnings(&full_logs);
    tracing::subscriber::with_default(sub, || {
        pen.attach_link("device-full", &member(B), 0);
    });
    let full_text = full_logs.text();
    assert!(
        full_text.contains(B)
            && full_text.contains("device-full")
            && full_text.contains("cap")
            && !full_text.contains("second link under one device id"),
        "expected Full refusal to name node, device, and cap; got: {full_text}"
    );

    pen.stop();
    remote_links.stop_all();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_reconcile_links_never_collides_or_drops_wanted_link() {
    const PEER_NODE: &str = "dbxre3aaqcxl6mfhqcmbyq3r7e";
    const PEER_DEVICE: &str = "device-peer-concurrent";

    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    bindings.check_and_bind(PEER_DEVICE, PEER_NODE, T).unwrap();
    let remote_links = RemoteLinks::new();
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self".into(),
        remote_links.clone(),
        bindings,
        alerts,
        None,
    );
    pen.sync(&[member(PEER_NODE)]);

    let handle = tokio::runtime::Handle::current();
    let logs = SharedLogBuffer::default();

    for round in 0..40u64 {
        // Start from Summary (unlinked), then concurrently elevate from 4 threads
        // simulating simultaneous open_machine + set_machine_interest from Nightly + phone.
        pen.set_machine_interest(1, None, PEER_DEVICE, MachineInterest::Summary)
            .unwrap();
        pen.set_machine_interest(2, None, PEER_DEVICE, MachineInterest::Summary)
            .unwrap();
        pen.set_machine_interest(3, None, PEER_DEVICE, MachineInterest::Summary)
            .unwrap();
        pen.release_machine(PEER_DEVICE);
        assert!(!remote_links.has_link(PEER_DEVICE));

        let barrier = Arc::new(std::sync::Barrier::new(4));
        std::thread::scope(|scope| {
            for idx in 0..4u64 {
                let pen = pen.clone();
                let barrier = barrier.clone();
                let handle = handle.clone();
                let logs = logs.clone();
                scope.spawn(move || {
                    let _enter = handle.enter();
                    let sub = capture_warnings(&logs);
                    tracing::subscriber::with_default(sub, || {
                        barrier.wait();
                        match (round + idx) % 4 {
                            0 => {
                                pen.set_machine_interest(
                                    1,
                                    None,
                                    PEER_DEVICE,
                                    MachineInterest::Focus,
                                )
                                .unwrap();
                            }
                            1 => {
                                pen.set_machine_interest(
                                    2,
                                    None,
                                    PEER_DEVICE,
                                    MachineInterest::Visible,
                                )
                                .unwrap();
                            }
                            2 => {
                                pen.hold_machine(PEER_DEVICE);
                            }
                            _ => {
                                pen.set_machine_interest(
                                    3,
                                    None,
                                    PEER_DEVICE,
                                    MachineInterest::Summary,
                                )
                                .unwrap();
                            }
                        }
                    });
                });
            }
        });

        assert!(
            remote_links.has_link(PEER_DEVICE),
            "round {round}: wanted peer link must stay attached after concurrent interest updates"
        );
    }

    let captured = logs.text();
    assert!(
        captured.trim().is_empty(),
        "concurrent reconcile_links must never log duplicate-link refusals, got:\n{captured}"
    );
    pen.stop();
}

#[tokio::test]
async fn stopped_pen_links_never_attaches_late_links() {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    bindings.check_and_bind("device-a", A, T).unwrap();
    let remote_links = RemoteLinks::new();
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self".into(),
        remote_links.clone(),
        bindings,
        alerts,
        None,
    );
    pen.sync(&[member(A)]);
    pen.stop();

    // Late sync / interest / hold after stop() must never attach a zombie link into RemoteLinks.
    pen.sync(&[member(A)]);
    pen.hold_machine("device-a");
    let _ = pen.set_machine_interest(1, None, "device-a", MachineInterest::Focus);
    assert!(
        !remote_links.has_link("device-a"),
        "stopped PenLinks must never attach a zombie link into shared RemoteLinks"
    );
}

/// Regression (Slice 3 findings #3 & #5):
/// - An aborted `PenCardSource` carrying a stale `link_gen` cannot mark a newer live link
///   disconnected or raise a stale identity/version alert.
/// - `PenLinks::stop()` clears this session's members from shared `IdentityAlerts`.
#[tokio::test]
async fn stale_link_gen_callbacks_are_ignored_and_stop_clears_alerts() {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    bindings.check_and_bind("device-a", A, T).unwrap();
    let remote_links = RemoteLinks::new();
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self".into(),
        remote_links.clone(),
        bindings,
        alerts.clone(),
        None,
    );
    pen.sync(&[member(A), member(B)]);
    pen.set_machine_interest(1, None, "device-a", MachineInterest::Focus)
        .unwrap();

    let current_gen = {
        let held = pen.members.lock().unwrap();
        held.get(A).unwrap().link_gen
    };
    let stale_gen = current_gen.wrapping_sub(1);

    // Live link connects at current_gen.
    let conn_gen = pen
        .on_link_connected(A, "device-a", current_gen, hello("device-a"))
        .expect("current link_gen must connect");
    assert!(pen.is_member_connected(A));

    // Stale link_gen connect / disconnect / identity / version callbacks must be ignored.
    assert!(
        pen.on_link_connected(A, "device-a", stale_gen, hello("device-a"))
            .is_none(),
        "stale link_gen connect must be rejected"
    );
    pen.on_link_disconnected(A, stale_gen, conn_gen);
    assert!(
        pen.is_member_connected(A),
        "stale link_gen disconnect must not clobber live link"
    );
    pen.on_card_identity_refused(A, "device-a", stale_gen);
    assert!(
        pen.is_member_connected(A) && alerts.claimed(A).is_none(),
        "stale link_gen identity refusal must not raise alert or drop live link"
    );
    pen.on_card_version_mismatch(A, "device-a", stale_gen);
    assert!(
        pen.is_member_connected(A) && !pen.is_version_mismatch(A),
        "stale link_gen version mismatch must not clobber live link"
    );

    // Raise an alert on member B, then stop() the session: shared IdentityAlerts must be cleared.
    alerts.raise(
        B,
        "device-a",
        Refusal::DeviceHeld { holder: A.into() },
        None,
    );
    assert!(alerts.claimed(B).is_some());
    pen.stop();
    assert!(
        alerts.claimed(B).is_none(),
        "stop() must clear alerts belonging to this Pen session"
    );
}

/// Regression (R1-P1-1): a stopped `PenLinks` session must never mutate its successor's shared
/// bindings, identity alerts, or active card links when `forget()` or `trust()` runs after `stop()`.
#[tokio::test]
async fn stopped_session_forget_and_trust_never_mutate_successor_state() {
    let bindings = Arc::new(Bindings::in_memory());
    let alerts = Arc::new(IdentityAlerts::default());
    let remote_links = RemoteLinks::new();

    let old_session = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self".into(),
        remote_links.clone(),
        bindings.clone(),
        alerts.clone(),
        None,
    );
    old_session.sync(&[member(A), member(B)]);
    old_session.stop();

    let new_session = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self".into(),
        remote_links.clone(),
        bindings.clone(),
        alerts.clone(),
        None,
    );
    bindings.check_and_bind("device-a", A, T).unwrap();
    new_session.sync(&[member(A), member(B)]);
    new_session
        .set_machine_interest(1, None, "device-a", MachineInterest::Focus)
        .unwrap();
    alerts.raise(
        B,
        "device-a",
        Refusal::DeviceHeld { holder: A.into() },
        None,
    );
    assert!(remote_links.has_link("device-a"));

    assert!(
        !old_session.forget("device-a"),
        "stopped session must refuse forget()"
    );
    assert_eq!(
        old_session.trust(B, "device-a"),
        Trust::Changed,
        "stopped session must refuse trust()"
    );
    assert_eq!(bindings.device_of(A).as_deref(), Some("device-a"));
    assert!(remote_links.has_link("device-a"));
    assert_eq!(alerts.claimed(B).as_deref(), Some("device-a"));

    new_session.stop();
}

/// Regression (R1-P1-2 & R1-P1-3): leaving and rejoining allocates monotonically increasing
/// `member_gen` / `link_gen` / `conn_gen` across incarnations so stale card/RPC callbacks from a
/// prior incarnation can never quarantine, disconnect, or record status onto the rejoined peer.
#[tokio::test]
async fn leave_rejoin_allocates_monotonic_generations_and_fences_stale_card_and_rpc_callbacks() {
    let bindings = Arc::new(Bindings::in_memory());
    let alerts = Arc::new(IdentityAlerts::default());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let remote_links = RemoteLinks::new();
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self".into(),
        remote_links.clone(),
        bindings.clone(),
        alerts.clone(),
        None,
    );

    // Incarnation 1.
    pen.sync(&[member(A)]);
    pen.set_machine_interest(1, None, "device-a", MachineInterest::Focus)
        .unwrap();
    let (member_gen_1, link_gen_1) = {
        let held = pen.members.lock().unwrap();
        let m = held.get(A).unwrap();
        (m.member_gen, m.link_gen)
    };
    let conn_gen_1 = pen
        .on_link_connected(A, "device-a", link_gen_1, hello("device-a"))
        .expect("incarnation 1 connects");

    // Leave and rejoin -> incarnation 2 must receive strictly newer generation ids.
    pen.sync(&[]);
    pen.sync(&[member(A)]);
    let (member_gen_2, link_gen_2) = {
        let held = pen.members.lock().unwrap();
        let m = held.get(A).unwrap();
        (m.member_gen, m.link_gen)
    };
    assert!(member_gen_2 > member_gen_1);
    assert!(link_gen_2 > link_gen_1);
    let conn_gen_2 = pen
        .on_link_connected(A, "device-a", link_gen_2, hello("device-a"))
        .expect("incarnation 2 connects");
    assert!(conn_gen_2 > conn_gen_1);
    pen.on_link_path(
        A,
        link_gen_2,
        conn_gen_2,
        &PenPath::Direct(DirectClass::Lan),
    );

    // Stale incarnation 1 card & RPC callbacks must be ignored completely.
    pen.on_link_path(A, link_gen_1, conn_gen_1, &PenPath::Relay(None));
    assert_eq!(pen.active_path_for_node(A), Some(MachinePath::Direct));
    pen.on_link_disconnected(A, link_gen_1, conn_gen_1);
    assert!(pen.is_member_connected(A));
    assert_eq!(pen.active_path_for_node(A), Some(MachinePath::Direct));
    pen.on_card_identity_refused(A, "device-a", link_gen_1);
    assert!(pen.is_member_connected(A));
    assert!(alerts.claimed(A).is_none());
    pen.on_rpc_identity_refused(A, "device-a", member_gen_1, "stale rpc");
    assert!(pen.is_member_connected(A));
    assert!(alerts.claimed(A).is_none());
    assert!(!pen.is_valid_rpc_incarnation(A, "device-a", member_gen_1));
    assert!(pen.is_valid_rpc_incarnation(A, "device-a", member_gen_2));

    // After stop(), even incarnation 2 fails validation so in-flight RPCs never return Ok.
    pen.stop();
    assert!(!pen.is_valid_rpc_incarnation(A, "device-a", member_gen_2));
}

#[tokio::test]
async fn stale_rpc_cannot_evict_replace_or_mark_legacy_newer_generation_mux_conn() {
    struct GatedRefusingTransport {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }
    impl PeerTransport for GatedRefusingTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            let entered = self.entered.clone();
            let release = self.release.clone();
            Box::pin(async move {
                entered.notify_one();
                release.notified().await;
                Err(LinkError::Refused)
            })
        }
    }

    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let links = RemoteLinks::new();
    let bindings = Arc::new(Bindings::in_memory());
    let alerts = Arc::new(IdentityAlerts::default());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(GatedRefusingTransport {
            entered: entered.clone(),
            release: release.clone(),
        }),
        "self".into(),
        links,
        bindings,
        alerts,
        None,
    );

    pen.sync(&[member(A)]);
    let member_gen_1 = {
        let held = pen.members.lock().unwrap();
        held.get(A).unwrap().member_gen
    };

    // Case 1: an in-flight RPC passes the fast path for incarnation 1 and blocks on the per-peer
    // dial lock while the member leaves and rejoins as incarnation 2 with a healthy mux conn.
    let dial_lock = {
        let mut pool = pen.mux_pool.lock().unwrap();
        pool.dial_locks
            .entry(A.to_owned())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    let held_dial = dial_lock.lock().await;

    let target = ServiceTarget {
        node_id: A.to_owned(),
        noise_pub: "k".to_owned(),
    };
    let pen_for_stale = pen.clone();
    let target_for_stale = target.clone();
    let stale_task = tokio::spawn(async move {
        pen_for_stale
            .get_or_dial_mux_conn(A, "device-a", member_gen_1, &target_for_stale)
            .await
    });
    // Deterministically wait until `stale_task` cloned `dial_lock` and reached `.lock().await`.
    tokio::time::timeout(Duration::from_secs(2), async {
        while Arc::strong_count(&dial_lock) < 3 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("stale_task should pass fast path and wait on dial_lock");

    // Member leaves and rejoins as incarnation 2 and installs a healthy mux stream.
    pen.sync(&[]);
    pen.sync(&[member(A)]);
    let member_gen_2 = {
        let held = pen.members.lock().unwrap();
        held.get(A).unwrap().member_gen
    };
    assert!(member_gen_2 > member_gen_1);

    let (client_io, _server_io) = tokio::io::duplex(4096);
    let ws = tokio_tungstenite::WebSocketStream::from_raw_socket(
        Box::pin(client_io) as PeerIo,
        tokio_tungstenite::tungstenite::protocol::Role::Client,
        None,
    )
    .await;
    let gen2_conn = MuxPeerConn::from_socket(ws, hello("device-a"), member_gen_2, 1);
    {
        let mut pool = pen.mux_pool.lock().unwrap();
        pool.conns.insert(A.to_owned(), gen2_conn.clone());
    }

    // Release the dial lock so the stale incarnation-1 RPC resumes.
    drop(held_dial);
    let stale_res = stale_task.await.unwrap();
    assert!(matches!(
        stale_res,
        Err(MuxFetchOutcome::Error(PeerStatusError::NotFound))
    ));

    // Incarnation 2's healthy mux stream must remain untouched and not marked legacy.
    {
        let pool = pen.mux_pool.lock().unwrap();
        let current = pool
            .conns
            .get(A)
            .expect("incarnation 2 mux connection must not be evicted by stale RPC");
        assert!(Arc::ptr_eq(current, &gen2_conn));
        assert!(
            !pool.legacy_no_mux.contains(A),
            "stale RPC must never mark incarnation 2 as legacy_no_mux"
        );
    }

    // Case 2: fast-path stale RPC when pool has no conn also fails closed without dialing.
    {
        let mut pool = pen.mux_pool.lock().unwrap();
        pool.conns.remove(A);
    }
    let stale_fast = pen
        .get_or_dial_mux_conn(A, "device-a", member_gen_1, &target)
        .await;
    assert!(matches!(
        stale_fast,
        Err(MuxFetchOutcome::Error(PeerStatusError::NotFound))
    ));

    // Case 3: an RPC for incarnation 2 enters `dial_path`, then the member leaves and rejoins as
    // incarnation 3 before `dial_path` returns `Refused`; incarnation 3 must not be marked legacy.
    let pen_for_mid_dial = pen.clone();
    let target_for_mid_dial = target.clone();
    let mid_dial_task = tokio::spawn(async move {
        pen_for_mid_dial
            .get_or_dial_mux_conn(A, "device-a", member_gen_2, &target_for_mid_dial)
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .expect("mid_dial_task should reach transport dial");

    pen.sync(&[]);
    pen.sync(&[member(A)]);
    let member_gen_3 = {
        let held = pen.members.lock().unwrap();
        held.get(A).unwrap().member_gen
    };
    assert!(member_gen_3 > member_gen_2);

    release.notify_one();
    let mid_dial_res = mid_dial_task.await.unwrap();
    assert!(matches!(
        mid_dial_res,
        Err(MuxFetchOutcome::Error(PeerStatusError::NotFound))
    ));
    {
        let pool = pen.mux_pool.lock().unwrap();
        assert!(
            !pool.legacy_no_mux.contains(A),
            "stale refused dial must never mark incarnation 3 as legacy_no_mux"
        );
    }

    pen.stop();
}

fn sample_peer_status(device: &str, collected_at: &str) -> PeerHostStatus {
    serde_json::from_value(serde_json::json!({
        "machine": { "nodeId": device, "name": "Peer Worker" },
        "serverVersion": "1",
        "platform": "macos",
        "arch": "aarch64",
        "collectedAt": collected_at,
        "protocolVersion": 1,
        "minProtocolVersion": 1,
        "capabilities": ["cards", "host_status"],
        "threads": { "running": 0, "waiting": 0, "queued": 0, "subagentsRunning": 0 },
        "providers": []
    }))
    .unwrap()
}

struct ScriptedCall {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    outcome: Option<PeerHostStatus>,
}

struct ScriptedStatusTransport {
    device: String,
    calls: Mutex<std::collections::VecDeque<ScriptedCall>>,
    fallback_outcome: Option<PeerHostStatus>,
}

impl PeerTransport for ScriptedStatusTransport {
    fn open(&self, _target: ServiceTarget) -> TransportFuture {
        let scripted = self.calls.lock().unwrap().pop_front();
        let fallback = self.fallback_outcome.clone();
        let device = self.device.clone();
        Box::pin(async move {
            let outcome = match scripted {
                Some(call) => {
                    call.entered.notify_one();
                    call.release.notified().await;
                    call.outcome
                }
                None => fallback,
            };
            let Some(status) = outcome else {
                return Err(LinkError::Refused);
            };
            let (client_io, server_io) = tokio::io::duplex(16 * 1024);
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server_io)
                    .await
                    .expect("accept scripted status ws");
                let h = hello(&device);
                let hello_frame = HostFrame::MeshHello {
                    hello: h.hello,
                    machine: h.machine,
                };
                ws.send(Message::Text(
                    serde_json::to_string(&hello_frame).unwrap().into(),
                ))
                .await
                .unwrap();
                ws.send(Message::Text(
                    serde_json::to_string(&status).unwrap().into(),
                ))
                .await
                .unwrap();
                let _ = ws.close(None).await;
            });
            Ok(Box::pin(client_io) as PeerIo)
        })
    }
}

fn state_of(pen: &PenLinks, device: &str) -> MachineState {
    pen.fleet_machines()
        .into_iter()
        .find(|m| m.status.machine.node_id == device)
        .expect("machine row")
        .status
        .state
}

#[tokio::test]
async fn stale_ok_status_cannot_clear_newer_link_disconnect_after_detach() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let transport = Arc::new(ScriptedStatusTransport {
        device: "device-a".into(),
        calls: Mutex::new(std::collections::VecDeque::from([ScriptedCall {
            entered: entered.clone(),
            release: release.clone(),
            outcome: Some(sample_peer_status("device-a", "2026-12-04T00:00:01Z")),
        }])),
        fallback_outcome: None,
    });
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        transport,
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    // Force legacy single-shot status path so the call hits `ScriptedStatusTransport::open` once.
    pen.mux_pool
        .lock()
        .unwrap()
        .legacy_no_mux
        .insert(A.to_owned());

    // Start an in-flight status RPC before the active link drops.
    let pen_rpc = pen.clone();
    let rpc =
        tokio::spawn(async move { pen_rpc.fetch_host_status_for_member(A, "device-a").await });
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .expect("status RPC should enter transport");

    // While the RPC is in flight: link connects, then drops (host_unreachable = true), then detaches.
    let link_gen = {
        let held = pen.members.lock().unwrap();
        held.get(A).unwrap().link_gen
    };
    let conn_gen = pen
        .on_link_connected(A, "device-a", link_gen, hello("device-a"))
        .expect("link connected");
    pen.on_link_disconnected(A, link_gen, conn_gen);
    assert_eq!(state_of(&pen, "device-a"), MachineState::GoatOff);

    // Now release the earlier pre-disconnect `Ok(status)` reply.
    release.notify_one();
    let res = rpc.await.unwrap();
    assert!(
        res.is_ok(),
        "superseded status RPC should still return Ok to its caller, got {res:?}"
    );
    assert_eq!(
        state_of(&pen, "device-a"),
        MachineState::GoatOff,
        "stale pre-disconnect Ok status must NOT clear host_unreachable back to Online"
    );
    assert!(
        pen.cached_status(A).is_none(),
        "stale pre-disconnect Ok status must NOT overwrite member last_status"
    );
    pen.stop();
}

#[tokio::test]
async fn stale_unreachable_status_cannot_override_newer_link_connect_and_clean_detach() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let transport = Arc::new(ScriptedStatusTransport {
        device: "device-a".into(),
        calls: Mutex::new(std::collections::VecDeque::from([ScriptedCall {
            entered: entered.clone(),
            release: release.clone(),
            outcome: None,
        }])),
        fallback_outcome: Some(sample_peer_status("device-a", "2026-12-04T00:00:02Z")),
    });
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        transport,
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    pen.mux_pool
        .lock()
        .unwrap()
        .legacy_no_mux
        .insert(A.to_owned());

    // Start an in-flight status RPC that will eventually fail with Unreachable.
    let pen_rpc = pen.clone();
    let rpc =
        tokio::spawn(async move { pen_rpc.fetch_host_status_for_member(A, "device-a").await });
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .expect("status RPC should enter transport");

    // While the RPC is in flight: peer recovers, link connects, then detaches cleanly (Summary/LRU).
    let link_gen = {
        let held = pen.members.lock().unwrap();
        held.get(A).unwrap().link_gen
    };
    let _conn_gen = pen
        .on_link_connected(A, "device-a", link_gen, hello("device-a"))
        .expect("link connected");
    // Wait for `on_link_connected`'s follow-up status fetch to settle BEFORE detaching, so the
    // stale pre-connect Unreachable reply below is deterministically the last event to arrive.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while pen.cached_status(A).is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "on_link_connected status fetch did not settle"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    {
        let mut held = pen.members.lock().unwrap();
        let m = held.get_mut(A).unwrap();
        m.connected = false;
        m.link_gen = pen.next_gen();
    }
    assert_eq!(state_of(&pen, "device-a"), MachineState::Online);

    // Now release the earlier pre-connect Unreachable failure.
    release.notify_one();
    let err = rpc.await.unwrap().unwrap_err();
    assert!(matches!(err, PeerStatusError::Unreachable(_)), "{err:?}");
    assert_eq!(
        state_of(&pen, "device-a"),
        MachineState::Online,
        "stale pre-connect Unreachable failure must NOT flip a healthy detached machine to GoatOff"
    );
    pen.stop();
}

#[tokio::test]
async fn out_of_order_concurrent_status_rpcs_keep_newer_observation() {
    let entered_1 = Arc::new(tokio::sync::Notify::new());
    let release_1 = Arc::new(tokio::sync::Notify::new());
    let entered_2 = Arc::new(tokio::sync::Notify::new());
    let release_2 = Arc::new(tokio::sync::Notify::new());
    let entered_3 = Arc::new(tokio::sync::Notify::new());
    let release_3 = Arc::new(tokio::sync::Notify::new());
    let entered_4 = Arc::new(tokio::sync::Notify::new());
    let release_4 = Arc::new(tokio::sync::Notify::new());
    release_2.notify_one();
    release_4.notify_one();

    let transport = Arc::new(ScriptedStatusTransport {
        device: "device-a".into(),
        calls: Mutex::new(std::collections::VecDeque::from([
            ScriptedCall {
                entered: entered_1.clone(),
                release: release_1.clone(),
                outcome: Some(sample_peer_status("device-a", "2026-12-04T00:00:01Z")),
            },
            ScriptedCall {
                entered: entered_2.clone(),
                release: release_2,
                outcome: None,
            },
            ScriptedCall {
                entered: entered_3.clone(),
                release: release_3.clone(),
                outcome: None,
            },
            ScriptedCall {
                entered: entered_4.clone(),
                release: release_4,
                outcome: Some(sample_peer_status("device-a", "2026-12-04T00:00:04Z")),
            },
        ])),
        fallback_outcome: None,
    });
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        transport,
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    pen.mux_pool
        .lock()
        .unwrap()
        .legacy_no_mux
        .insert(A.to_owned());

    // A member shows GoatOff after two unreachable outcomes in a row (UNREACHABLE_AFTER_FAILURES): one earlier
    // failure makes RPC #2 the second.
    let generation = pen.members.lock().unwrap().get(A).unwrap().member_gen;
    pen.on_rpc_unreachable(A, "device-a", generation, pen.next_gen());
    assert_eq!(state_of(&pen, "device-a"), MachineState::Online);

    // Direction 1: older RPC #1 (Ok) starts first, newer RPC #2 (Unreachable) finishes first -> GoatOff must hold.
    let pen_1 = pen.clone();
    let rpc_1 =
        tokio::spawn(async move { pen_1.fetch_host_status_for_member(A, "device-a").await });
    tokio::time::timeout(Duration::from_secs(2), entered_1.notified())
        .await
        .unwrap();
    let res_2 = pen.fetch_host_status_for_member(A, "device-a").await;
    assert!(matches!(res_2, Err(PeerStatusError::Unreachable(_))));
    assert_eq!(state_of(&pen, "device-a"), MachineState::GoatOff);

    release_1.notify_one();
    assert!(rpc_1.await.unwrap().is_ok());
    assert_eq!(
        state_of(&pen, "device-a"),
        MachineState::GoatOff,
        "older Ok RPC finishing after newer Unreachable must not clear GoatOff"
    );

    // Direction 2: older RPC #3 (Unreachable) starts first, newer RPC #4 (Ok) finishes first -> Online must hold.
    let pen_3 = pen.clone();
    let rpc_3 =
        tokio::spawn(async move { pen_3.fetch_host_status_for_member(A, "device-a").await });
    tokio::time::timeout(Duration::from_secs(2), entered_3.notified())
        .await
        .unwrap();
    let res_4 = pen.fetch_host_status_for_member(A, "device-a").await;
    assert!(res_4.is_ok(), "{res_4:?}");
    assert_eq!(state_of(&pen, "device-a"), MachineState::Online);
    // one newer failure after #4: a late #3 counted as a second one would show GoatOff
    pen.on_rpc_unreachable(A, "device-a", generation, pen.next_gen());
    assert_eq!(state_of(&pen, "device-a"), MachineState::Online);

    release_3.notify_one();
    assert!(matches!(
        rpc_3.await.unwrap(),
        Err(PeerStatusError::Unreachable(_))
    ));
    assert_eq!(
        state_of(&pen, "device-a"),
        MachineState::Online,
        "older Unreachable RPC finishing after newer Ok must not regress Online to GoatOff"
    );

    pen.stop();
}

#[tokio::test]
async fn saturated_dial_gate_does_not_poison_healthy_unlinked_peer_to_goat_off() {
    struct CountingRefusingTransport {
        opens: Arc<AtomicU64>,
    }
    impl PeerTransport for CountingRefusingTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            self.opens.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(LinkError::Refused) })
        }
    }

    let opens = Arc::new(AtomicU64::new(0));
    let remote_links = RemoteLinks::new();
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(CountingRefusingTransport {
            opens: opens.clone(),
        }),
        "self".into(),
        remote_links.clone(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    pen.mux_pool
        .lock()
        .unwrap()
        .legacy_no_mux
        .insert(A.to_owned());

    // Occupy all 4 shared DialGate slots (DIAL_HOLD is 5s > HOST_STATUS_RPC_TIMEOUT 3s).
    let mut held_slots = Vec::new();
    for _ in 0..goat2_mesh::connect::DIAL_SLOTS {
        held_slots.push(remote_links.gate().admit(DialRank::Direct).await);
    }

    // 1. Periodic unlinked probe hitting local gate saturation must NOT dial and must NOT poison
    // the healthy peer into GoatOff.
    pen.probe_unlinked_host_status(A, "device-a").await;
    assert_eq!(
        opens.load(Ordering::SeqCst),
        0,
        "probe must not have dialed while all DialGate slots are held"
    );
    assert_eq!(
        state_of(&pen, "device-a"),
        MachineState::Online,
        "local DialGate saturation must NOT mark a healthy unlinked peer GoatOff"
    );

    // 2. Re-acquire fresh slots: an explicit status RPC has its own dial budget (HOST_STATUS_DIAL_TIMEOUT), so it
    // outlasts the slots' 5 s hold and dials once; one refused dial is not GoatOff (two in a row are).
    drop(held_slots);
    let mut held_slots_2 = Vec::new();
    for _ in 0..goat2_mesh::connect::DIAL_SLOTS {
        held_slots_2.push(remote_links.gate().admit(DialRank::Direct).await);
    }
    let err = pen
        .fetch_host_status_for_member(A, "device-a")
        .await
        .unwrap_err();
    assert!(matches!(err, PeerStatusError::Unreachable(_)), "{err:?}");
    assert_eq!(opens.load(Ordering::SeqCst), 1);
    assert_eq!(
        state_of(&pen, "device-a"),
        MachineState::Online,
        "a single refused status dial must NOT mark the peer GoatOff"
    );

    // 3. Release gate slots: a second remote refusal in a row DOES transition to GoatOff.
    drop(held_slots_2);
    pen.probe_unlinked_host_status(A, "device-a").await;
    assert_eq!(opens.load(Ordering::SeqCst), 2);
    assert_eq!(state_of(&pen, "device-a"), MachineState::GoatOff);

    pen.stop();
}

#[tokio::test]
async fn reboot_rechecks_coalesce_and_stay_bounded_to_four_concurrent_probes() {
    struct ConcurrencyTrackingTransport {
        in_flight: Arc<AtomicU64>,
        max_in_flight: Arc<AtomicU64>,
        total_opens: Arc<AtomicU64>,
    }
    impl PeerTransport for ConcurrencyTrackingTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            let in_flight = self.in_flight.clone();
            let max_in_flight = self.max_in_flight.clone();
            let total_opens = self.total_opens.clone();
            Box::pin(async move {
                total_opens.fetch_add(1, Ordering::SeqCst);
                let cur = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                max_in_flight.fetch_max(cur, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(40)).await;
                in_flight.fetch_sub(1, Ordering::SeqCst);
                Err(LinkError::Refused)
            })
        }
    }

    let in_flight = Arc::new(AtomicU64::new(0));
    let max_in_flight = Arc::new(AtomicU64::new(0));
    let total_opens = Arc::new(AtomicU64::new(0));
    let bindings = Arc::new(Bindings::in_memory());
    let mut online_members = Vec::new();
    let mut offline_members = Vec::new();
    for i in 0..8usize {
        let ch = (b'a' + i as u8) as char;
        let node: String = std::iter::repeat_n(ch, 26).collect();
        let dev = format!("dev-{i}");
        bindings.check_and_bind(&dev, &node, T).unwrap();
        online_members.push(SnapshotMember {
            node_id: node.clone(),
            noise_pub: "k".into(),
            name: format!("Worker {i}"),
            online: true,
        });
        offline_members.push(SnapshotMember {
            node_id: node,
            noise_pub: "k".into(),
            name: format!("Worker {i}"),
            online: false,
        });
    }

    let remote_links = RemoteLinks::new();
    let _sub = remote_links.hub().subscribe();
    let pen = PenLinks::with_transport(
        Arc::new(ConcurrencyTrackingTransport {
            in_flight: in_flight.clone(),
            max_in_flight: max_in_flight.clone(),
            total_opens: total_opens.clone(),
        }),
        "self".into(),
        remote_links,
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&online_members);
    // Mark all 8 members unreachable so offline -> online triggers reboot rechecks.
    {
        let mut held = pen.members.lock().unwrap();
        for m in held.values_mut() {
            m.host_unreachable = true;
        }
    }

    // Flap all 8 members offline -> online three times rapidly.
    for _ in 0..3 {
        pen.sync(&offline_members);
        pen.sync(&online_members);
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while total_opens.load(Ordering::SeqCst) < 8 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "expected bounded reboot rechecks to probe all 8 members, saw {}",
            total_opens.load(Ordering::SeqCst)
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        max_in_flight.load(Ordering::SeqCst) <= 4,
        "reboot rechecks must stay bounded to <= 4 concurrent probes, saw {}",
        max_in_flight.load(Ordering::SeqCst)
    );

    pen.stop();
}

#[tokio::test]
async fn delayed_gate_release_before_deadline_does_not_mark_healthy_remote_goat_off() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let transport = Arc::new(ScriptedStatusTransport {
        device: "device-a".into(),
        calls: Mutex::new(std::collections::VecDeque::from([ScriptedCall {
            entered: entered.clone(),
            release: release.clone(),
            outcome: Some(sample_peer_status("device-a", "2026-12-04T00:00:05Z")),
        }])),
        fallback_outcome: None,
    });
    let remote_links = RemoteLinks::new();
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        transport,
        "self".into(),
        remote_links.clone(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    pen.mux_pool
        .lock()
        .unwrap()
        .legacy_no_mux
        .insert(A.to_owned());

    // Occupy all 4 DialGate slots, start an explicit status RPC, then release the gate shortly
    // before the 3s caller deadline so the healthy remote only gets ~300ms to answer.
    let mut held_slots = Vec::new();
    for _ in 0..goat2_mesh::connect::DIAL_SLOTS {
        held_slots.push(remote_links.gate().admit(DialRank::Direct).await);
    }
    let pen_rpc = pen.clone();
    let rpc =
        tokio::spawn(async move { pen_rpc.fetch_host_status_for_member(A, "device-a").await });

    tokio::time::sleep(Duration::from_millis(2700)).await;
    drop(held_slots);

    // Deterministically wait until the RPC actually passed DialGate and entered `transport.open`.
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .expect("RPC should enter transport right after gate release");

    // Let the 3s caller deadline expire while the healthy remote is still answering (~300ms left).
    let err = rpc.await.unwrap().unwrap_err();
    assert!(matches!(err, PeerStatusError::Unreachable(_)), "{err:?}");
    assert_eq!(
        state_of(&pen, "device-a"),
        MachineState::Online,
        "caller timeout after local DialGate consumed most of the budget must NOT mark healthy remote GoatOff"
    );

    release.notify_one();
    pen.stop();
}

const FLEET: usize = 20;

fn fleet_node(i: usize) -> String {
    let hi = (b'a' + (i / 26) as u8) as char;
    let lo = (b'a' + (i % 26) as u8) as char;
    format!("kid{hi}{lo}aaaaaaaaaaaaaaaaaaaaa")
}

fn fleet_dev(i: usize) -> String {
    format!("fleet-dev-{i:02}")
}

/// A 20-machine fleet (all bound and online, links never connect) under the default caps.
fn child_fleet() -> (Arc<PenLinks>, Arc<RemoteLinks>) {
    let bindings = Arc::new(Bindings::in_memory());
    for i in 1..=FLEET {
        bindings
            .check_and_bind(&fleet_dev(i), &fleet_node(i), T)
            .unwrap();
    }
    let remote_links = RemoteLinks::new();
    let pen = PenLinks::with_transport_and_config(
        Arc::new(NeverConnectTransport),
        "self".into(),
        remote_links.clone(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
        PenLinksConfig::default(),
    );
    pen.sync(
        &(1..=FLEET)
            .map(|i| member(&fleet_node(i)))
            .collect::<Vec<_>>(),
    );
    (pen, remote_links)
}

fn fleet_linked(remote_links: &RemoteLinks) -> HashSet<usize> {
    (1..=FLEET)
        .filter(|i| remote_links.has_link(&fleet_dev(*i)))
        .collect()
}

fn fleet_devs(ids: &[usize]) -> Vec<String> {
    ids.iter().copied().map(fleet_dev).collect()
}

/// P0 remote dispatch visible: on a 20-machine fleet with the default caps (8 + 8), a machine an
/// open thread launched children on keeps a card link past the 8-link cap. Idle host holds give
/// their slots up first, a person's own visible machines are never displaced by children, and the
/// launched-child links stay bounded by `max_child_links`.
#[tokio::test]
async fn launched_child_machines_of_open_threads_stay_linked_past_the_cap_and_idle_holds_go_first()
{
    let config = PenLinksConfig::default();
    assert_eq!(
        (config.max_active_links, config.max_child_links),
        (DEFAULT_MAX_ACTIVE_LINKS, DEFAULT_MAX_CHILD_LINKS)
    );
    assert_eq!((config.max_active_links, config.max_child_links), (8, 8));
    let (pen, remote_links) = child_fleet();
    let linked = || fleet_linked(&remote_links);

    // Week-old dispatch holds on machines 1..=8 fill the 8 slots; nobody looks at them (idle).
    for i in 1..=8 {
        pen.hold_machine(&fleet_dev(i));
    }
    assert_eq!(linked(), (1..=8).collect());

    // The open coordinator launched a child on machine 9: it takes an idle hold's slot.
    pen.set_child_machines(fleet_devs(&[9]));
    let now = linked();
    assert!(
        now.contains(&9),
        "launched-child machine must be linked: {now:?}"
    );
    assert_eq!(now.len(), 8, "still within the base cap: {now:?}");
    assert_eq!(
        now.iter().filter(|i| (1..=8).contains(*i)).count(),
        7,
        "exactly one idle hold gave its slot up: {now:?}"
    );

    // A person's UI shows machines 10..=17 (8 of them): they take every base slot, the idle holds
    // all go, and the child machine stays linked in the extra pool past the 8-link cap.
    for i in 10..=17 {
        pen.set_machine_interest(1, None, &fleet_dev(i), MachineInterest::Visible)
            .unwrap();
    }
    let now = linked();
    assert!(
        (10..=17).all(|i| now.contains(&i)),
        "the person's visible machines are never displaced: {now:?}"
    );
    assert!(
        now.contains(&9),
        "child machine stays linked past the cap: {now:?}"
    );
    assert!(
        !(1..=8).any(|i| now.contains(&i)),
        "idle holds are evicted first: {now:?}"
    );
    assert_eq!(now.len(), 9);
    assert_eq!(pen.interest_level(&fleet_dev(9)), MachineInterest::Visible);

    // Children on 11 machines: the extra pool stays bounded at 8.
    pen.set_child_machines(fleet_devs(&[9, 1, 2, 3, 4, 5, 6, 7, 8, 18, 19]));
    let now = linked();
    assert!((10..=17).all(|i| now.contains(&i)), "{now:?}");
    assert_eq!(
        now.len(),
        config.max_active_links + config.max_child_links,
        "total links stay bounded: {now:?}"
    );

    // The thread is closed: its children's machines lose their extra links again.
    pen.set_child_machines(Vec::new());
    assert_eq!(linked(), (10..=17).collect());
    assert_eq!(pen.interest_level(&fleet_dev(18)), MachineInterest::Summary);
    pen.stop();
}

/// Review r1 P1: a launched child's machine that a person's UI also shows, but that loses the base
/// race to 8 more recently active visible machines, still takes an extra child link.
#[tokio::test]
async fn a_child_machine_the_ui_also_shows_takes_an_extra_link_when_it_misses_the_base_slots() {
    let (pen, remote_links) = child_fleet();
    // Machine 1 first, so it is the least recently active of nine visible machines.
    for i in 1..=9 {
        pen.set_machine_interest(1, None, &fleet_dev(i), MachineInterest::Visible)
            .unwrap();
    }
    assert!(!fleet_linked(&remote_links).contains(&1));
    pen.set_child_machines(fleet_devs(&[1]));
    let now = fleet_linked(&remote_links);
    assert!(
        now.contains(&1),
        "visible child machine must be linked: {now:?}"
    );
    assert_eq!(now.len(), 9, "{now:?}");
    pen.stop();
}

/// Review r1 P1: a long-lived coordinator wants every machine it ever launched onto; the newest
/// launches win the child links even when the machines of old launches were active more recently.
#[tokio::test]
async fn the_newest_launches_win_the_child_links_over_more_recently_active_old_ones() {
    let (pen, remote_links) = child_fleet();
    for i in 13..=20 {
        pen.set_machine_interest(1, None, &fleet_dev(i), MachineInterest::Visible)
            .unwrap();
    }
    // Machines 2..=12 were active more recently than machine 1 (each touched by an open after it).
    for i in 1..=12 {
        pen.set_machine_interest(2, None, &fleet_dev(i), MachineInterest::Visible)
            .unwrap();
        pen.set_machine_interest(2, None, &fleet_dev(i), MachineInterest::Summary)
            .unwrap();
    }
    // Launch order, newest first: 1 (just launched), then the coordinator's old launches 2..=12.
    let order = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    pen.set_child_machines(fleet_devs(&order));
    let now = fleet_linked(&remote_links);
    let children: HashSet<usize> = now.iter().copied().filter(|i| *i <= 12).collect();
    assert_eq!(
        children,
        order[..8].iter().copied().collect(),
        "the 8 newest launches hold the child links: {now:?}"
    );
    assert!((13..=20).all(|i| now.contains(&i)), "{now:?}");
    pen.stop();
}

/// A fleet of n machines (all bound and online, links never connect) under the default caps.
fn fleet_of(n: usize) -> (Arc<PenLinks>, Arc<RemoteLinks>) {
    let bindings = Arc::new(Bindings::in_memory());
    for i in 1..=n {
        bindings
            .check_and_bind(&fleet_dev(i), &fleet_node(i), T)
            .unwrap();
    }
    let remote_links = RemoteLinks::new();
    let pen = PenLinks::with_transport_and_config(
        Arc::new(NeverConnectTransport),
        "self".into(),
        remote_links.clone(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
        PenLinksConfig::default(),
    );
    pen.sync(&(1..=n).map(|i| member(&fleet_node(i))).collect::<Vec<_>>());
    (pen, remote_links)
}

/// Record a status for machine i through the real status path (as a probe or link status answer would).
fn report_threads(pen: &Arc<PenLinks>, i: usize, running: u32, waiting: u32) {
    let node = fleet_node(i);
    let device = fleet_dev(i);
    let member_gen = pen.members.lock().unwrap().get(&node).unwrap().member_gen;
    let status: PeerHostStatus = serde_json::from_value(serde_json::json!({
        "machine": {"nodeId": device, "name": device},
        "serverVersion": "1",
        "platform": "linux",
        "arch": "x86_64",
        "collectedAt": "2026-12-05T00:00:00Z",
        "protocolVersion": 1,
        "minProtocolVersion": 1,
        "threads": {"running": running, "waiting": waiting, "queued": 0, "subagentsRunning": 0},
    }))
    .unwrap();
    let seq = pen.next_gen();
    let outcome = pen.record_host_status(
        &node,
        &device,
        member_gen,
        seq,
        hello(&device),
        &status,
        0,
        0,
        false,
    );
    assert_eq!(outcome, RecordStatusOutcome::Applied);
}

fn linked_of(remote_links: &RemoteLinks, n: usize) -> HashSet<usize> {
    (1..=n)
        .filter(|i| remote_links.has_link(&fleet_dev(*i)))
        .collect()
}

/// Fleet scale F1 (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md: "if 100 machines are working at once, all
/// 100 must be visible"): with 100 machines, every machine whose status shows running or waiting threads gets a card
/// link even though no UI or thread asked for it, the 8 machines a person looks at keep theirs, idle machines get
/// none, and the total stays bounded by the work pool.
#[tokio::test]
async fn every_working_machine_of_a_100_machine_fleet_is_linked_and_idle_ones_are_not() {
    let (pen, remote_links) = fleet_of(100);
    for i in 1..=8 {
        pen.set_machine_interest(1, None, &fleet_dev(i), MachineInterest::Visible)
            .unwrap();
    }
    // 60 machines run or wait on work; none of them is shown, held or a launched child's machine.
    for i in 31..=90 {
        report_threads(&pen, i, (i % 2) as u32, (1 - i % 2) as u32);
    }
    let started = std::time::Instant::now();
    pen.reconcile_links();
    let reconcile = started.elapsed();
    let now = linked_of(&remote_links, 100);
    assert!(
        (1..=8).all(|i| now.contains(&i)),
        "the person's machines stay linked: {now:?}"
    );
    assert!(
        (31..=90).all(|i| now.contains(&i)),
        "every working machine is linked: {now:?}"
    );
    assert!(
        !(9..=30).chain(91..=100).any(|i| now.contains(&i)),
        "idle machines get no link: {now:?}"
    );
    assert_eq!(now.len(), 68);
    assert_eq!(pen.interest_level(&fleet_dev(50)), MachineInterest::Visible);
    assert_eq!(pen.interest_level(&fleet_dev(95)), MachineInterest::Summary);
    eprintln!("100-machine reconcile with 68 links: {reconcile:?}");

    // All 100 working: the work pool is bounded (8 base + 96 work = 104 at most; the 8 shown machines keep theirs).
    for i in (1..=30).chain(91..=100) {
        report_threads(&pen, i, 1, 0);
    }
    pen.reconcile_links();
    let all = linked_of(&remote_links, 100);
    // DEFAULT_MAX_ACTIVE_LINKS + DEFAULT_MAX_WORK_LINKS = 8 + 96.
    assert!(all.len() <= 8 + 96, "{}", all.len());
    assert_eq!(
        all.len(),
        100,
        "100 working machines fit the 8 + 96 budget: {all:?}"
    );

    // A status that starts showing work wakes the reaper's re-check: reconcile_working links it without any other
    // reconcile trigger (when a UI/phone subscriber is attached).
    let (pen2, remote_links2) = fleet_of(20);
    let _sub2 = remote_links2.hub().subscribe();
    report_threads(&pen2, 17, 0, 1);
    pen2.reconcile_working();
    assert_eq!(linked_of(&remote_links2, 20), HashSet::from([17]));
    pen2.stop();

    // An idle status does not drop a working machine's link inside its grace period.
    report_threads(&pen, 50, 0, 0);
    pen.reconcile_links();
    assert!(linked_of(&remote_links, 100).contains(&50));
    pen.stop();
}

/// Owner bug report 2026-12-05: with 8 machines already linked (shown), a 9th machine that starts work later is linked
/// through the reaper's work wake alone (no direct reconcile call), within a bounded wait.
#[tokio::test]
async fn a_ninth_machine_that_starts_work_while_eight_are_linked_is_linked_by_the_work_wake() {
    let (pen, remote_links) = fleet_of(20);
    for i in 1..=8 {
        pen.set_machine_interest(1, None, &fleet_dev(i), MachineInterest::Visible)
            .unwrap();
    }
    report_threads(&pen, 9, 0, 0);
    assert_eq!(linked_of(&remote_links, 20), (1..=8).collect());
    report_threads(&pen, 9, 1, 0);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !remote_links.has_link(&fleet_dev(9)) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the 9th machine never got a work link"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(linked_of(&remote_links, 20), (1..=9).collect());
    pen.stop();
}

/// Answers every dial with a hello and a host status after a fixed delay (a Pen dial plus hello at fleet scale); the
/// machines in `busy` report a running thread.
struct FleetStatusTransport {
    delay: Duration,
    busy: Arc<Mutex<HashSet<usize>>>,
    dials: Arc<std::sync::atomic::AtomicUsize>,
}

impl PeerTransport for FleetStatusTransport {
    fn open(&self, target: ServiceTarget) -> TransportFuture {
        let index = (1..=200).find(|i| fleet_node(*i) == target.node_id);
        let running = index.is_some_and(|i| self.busy.lock().unwrap().contains(&i));
        let delay = self.delay;
        self.dials.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move {
            tokio::time::sleep(delay).await;
            let Some(index) = index else {
                return Err(LinkError::Refused);
            };
            let device = fleet_dev(index);
            let mut status = sample_peer_status(&device, "2026-12-05T00:00:00Z");
            status.threads.running = u32::from(running);
            let (client_io, server_io) = tokio::io::duplex(16 * 1024);
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(server_io).await else {
                    return;
                };
                let h = hello(&device);
                let hello_frame = HostFrame::MeshHello {
                    hello: h.hello,
                    machine: h.machine,
                };
                let _ = ws
                    .send(Message::Text(
                        serde_json::to_string(&hello_frame).unwrap().into(),
                    ))
                    .await;
                let _ = ws
                    .send(Message::Text(
                        serde_json::to_string(&status).unwrap().into(),
                    ))
                    .await;
                let _ = ws.close(None).await;
            });
            Ok(Box::pin(client_io) as PeerIo)
        })
    }
}

/// Owner bug report 2026-12-05, measured at 100 machines (virtual time): every dial takes 300 ms, the 15 s unlinked
/// probe and the 4-slot dial gate as shipped. A machine that starts work right after a sweep began is linked within
/// one probe interval plus one sweep (100 x 300 ms / 4 = 7.5 s), so at most 22.5 s after its work started.
#[tokio::test(start_paused = true)]
async fn at_100_machines_a_machine_that_starts_work_is_linked_within_one_interval_plus_one_sweep() {
    let busy = Arc::new(Mutex::new(HashSet::new()));
    let bindings = Arc::new(Bindings::in_memory());
    for i in 1..=100 {
        bindings
            .check_and_bind(&fleet_dev(i), &fleet_node(i), T)
            .unwrap();
    }
    let remote_links = RemoteLinks::new();
    let _sub = remote_links.hub().subscribe();
    let pen = PenLinks::with_transport_and_config(
        Arc::new(FleetStatusTransport {
            delay: Duration::from_millis(300),
            busy: busy.clone(),
            dials: Arc::default(),
        }),
        "self".into(),
        remote_links.clone(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
        PenLinksConfig::default(),
    );
    pen.sync(
        &(1..=100)
            .map(|i| member(&fleet_node(i)))
            .collect::<Vec<_>>(),
    );
    // Let the first sweep (at 15 s) finish: every machine probed idle, none linked.
    tokio::time::sleep(Duration::from_secs(15) + Duration::from_millis(7_600)).await;
    assert!((1..=100).all(|i| pen.cached_host_status(&fleet_dev(i)).is_some()));
    assert!(linked_of(&remote_links, 100).is_empty());
    // Machine 77 starts work just after its probe in the next sweep would have read it (worst case: a whole interval).
    let started = tokio::time::Instant::now();
    busy.lock().unwrap().insert(77);
    let deadline = started + Duration::from_secs(60);
    while !remote_links.has_link(&fleet_dev(77)) {
        assert!(tokio::time::Instant::now() < deadline, "never linked");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let took = started.elapsed();
    eprintln!("100 machines, 300 ms dials: linked {took:?} after its work started");
    assert!(took <= Duration::from_millis(22_600), "{took:?}");
    assert_eq!(linked_of(&remote_links, 100), HashSet::from([77]));
    pen.stop();
}

/// Lane goat2_p6_fleet_usage: every machine's provider limits come from the status the probe and
/// the status monitor already hold (no new connection); machines without a reading are left out,
/// and a reading keeps its account key as the machine's host sent it.
#[tokio::test]
async fn fleet_usage_machines_project_last_statuses_with_readings_only() {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    bindings.check_and_bind("device-a", A, T).unwrap();
    bindings.check_and_bind("device-b", B, T).unwrap();
    let pen = links(bindings, alerts);
    pen.sync(&[member(A), member(B)]);
    assert!(pen.fleet_usage_machines().is_empty(), "no status read yet");

    let key =
        goat2_contracts::usage_account_identity("codex", Some("dev@example.com"), Some("acct-1"))
            .unwrap();
    let mut with_usage = sample_peer_status("device-a", "2026-12-05T10:00:00Z");
    with_usage.providers = serde_json::from_value(serde_json::json!([
        {"instanceId": "codex", "driver": "codex", "enabled": true, "status": "ready", "installed": true,
         "usage": {"providerInstanceId": "codex", "checkedAt": "2026-12-05T09:59:00Z",
                   "windows": [{"id": "weekly", "kind": "weekly", "label": "Weekly", "usedPercent": 40}],
                   "accountKey": key.key, "accountLabel": key.label}},
        {"instanceId": "claude", "driver": "claudeAgent", "enabled": true, "status": "ready", "installed": true}
    ]))
    .unwrap();
    {
        let mut held = pen.members.lock().unwrap();
        held.get_mut(A).unwrap().last_status = Some(with_usage);
        held.get_mut(B).unwrap().last_status =
            Some(sample_peer_status("device-b", "2026-12-05T10:00:00Z"));
    }

    let machines = pen.fleet_usage_machines();
    assert_eq!(machines.len(), 1, "device-b has no reading: {machines:?}");
    let a = &machines[0];
    assert_eq!(a.machine.node_id, "device-a");
    let fleet_state = pen
        .fleet_machines()
        .into_iter()
        .find(|m| m.status.machine.node_id == "device-a")
        .unwrap()
        .status
        .state;
    assert_eq!(a.state, fleet_state);
    assert_eq!(a.providers.len(), 1);
    assert_eq!(a.providers[0].instance_id, "codex");
    assert_eq!(
        a.providers[0].usage.account_key.as_deref(),
        Some(key.key.as_str())
    );
    assert_eq!(a.providers[0].usage.windows[0].used_percent, 40.0);
    pen.stop();
}

/// A connected card link whose pipe wrote no path line shows no path (never "direct"); the path its pipe names is the
/// fleet's (relay with its URL, direct with its route), a late line from an older connection changes nothing, and a
/// disconnect clears it (Part 10 #4b; GOAT 1 "route not confirmed", HubLinkLines.tsx:26 @ 916b5ccc1b2).
#[tokio::test]
async fn the_fleet_path_is_what_the_links_pipe_named_and_unknown_without_a_path_line() {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        alerts,
        None,
    );
    pen.sync(&[member(A)]);
    pen.set_machine_interest(1, None, "device-a", MachineInterest::Focus)
        .unwrap();
    let link_gen = pen.members.lock().unwrap().get(A).unwrap().link_gen;
    let row = |pen: &PenLinks| {
        let m = pen
            .fleet_machines()
            .into_iter()
            .find(|m| m.status.machine.node_id == "device-a")
            .unwrap();
        (m.status.state, m.status.path, m.status.direct_route)
    };

    // A relay recorded for an earlier session must not leak into the next one either.
    pen.record_connection_path(A, true, Some("https://old-relay.example.invalid".into()));
    let conn_gen = pen
        .on_link_connected(A, "device-a", link_gen, hello("device-a"))
        .unwrap();
    assert_eq!(row(&pen), (MachineState::Online, None, None));
    let c = pen.relay_counters_for_node(A);
    assert_eq!((c.direct_connections, c.relayed_connections), (0, 0));

    pen.on_link_path(
        A,
        link_gen,
        conn_gen,
        &PenPath::Relay(Some("https://pen-relay.example.invalid".into())),
    );
    assert_eq!(
        row(&pen),
        (MachineState::Online, Some(MachinePath::Relay), None)
    );
    let c = pen.relay_counters_for_node(A);
    assert_eq!(c.relayed_connections, 1);
    assert_eq!(
        c.active_relay_url.as_deref(),
        Some("https://pen-relay.example.invalid")
    );

    // The link reconnects (a network change): the new session went direct over Tailscale.
    pen.on_link_disconnected(A, link_gen, conn_gen);
    assert_eq!(pen.active_route_for_node(A), (None, None));
    let conn_gen2 = pen
        .on_link_connected(A, "device-a", link_gen, hello("device-a"))
        .unwrap();
    pen.on_link_path(A, link_gen, conn_gen, &PenPath::Relay(None));
    assert_eq!(
        row(&pen),
        (MachineState::Online, None, None),
        "a late path line from the old connection must not count"
    );
    pen.on_link_path(
        A,
        link_gen,
        conn_gen2,
        &PenPath::Direct(DirectClass::Tailscale),
    );
    assert_eq!(
        row(&pen),
        (
            MachineState::Online,
            Some(MachinePath::Direct),
            Some(DirectRoute::Tailscale)
        )
    );
    let c = pen.relay_counters_for_node(A);
    assert_eq!((c.direct_connections, c.relayed_connections), (1, 0));
    assert_eq!(c.active_relay_url, None);

    pen.on_link_path(A, link_gen, conn_gen2, &PenPath::Direct(DirectClass::Other));
    assert_eq!(
        row(&pen),
        (MachineState::Online, Some(MachinePath::Direct), None)
    );

    pen.on_link_disconnected(A, link_gen, conn_gen2);
    let (_, path, route) = row(&pen);
    assert_eq!((path, route), (None, None));
    pen.stop();
}

#[test]
fn machine_enabled_persists_and_failed_write_does_not_publish() {
    let dir = tempfile::tempdir().unwrap();
    let bindings = Arc::new(Bindings::load(dir.path()));
    bindings.check_and_bind("device", A, T).unwrap();
    let links = links(bindings, Arc::new(IdentityAlerts::default()));
    assert_eq!(links.machine_enabled("device"), Some(true));
    assert!(links.set_machine_enabled("unknown", false).is_err());
    std::fs::create_dir(dir.path().join("mesh/cache.json.tmp")).unwrap();
    assert!(links.set_machine_enabled("device", false).is_err());
    assert_eq!(links.machine_enabled("device"), Some(true));
    assert_eq!(
        Bindings::load(dir.path()).machine_enabled("device"),
        Some(true)
    );
    std::fs::remove_dir(dir.path().join("mesh/cache.json.tmp")).unwrap();
    links.set_machine_enabled("device", false).unwrap();
    assert_eq!(links.machine_enabled("device"), Some(false));
    assert_eq!(
        Bindings::load(dir.path()).machine_enabled("device"),
        Some(false)
    );
    std::fs::create_dir(dir.path().join("mesh/cache.json.tmp")).unwrap();
    assert!(links.set_machine_enabled("device", false).is_ok());
    assert!(links.set_machine_enabled("device", true).is_err());
    assert_eq!(links.machine_enabled("device"), Some(false));
    assert_eq!(
        Bindings::load(dir.path()).machine_enabled("device"),
        Some(false)
    );
    std::fs::remove_dir(dir.path().join("mesh/cache.json.tmp")).unwrap();
    links.set_machine_enabled("device", true).unwrap();
    assert_eq!(
        Bindings::load(dir.path()).machine_enabled("device"),
        Some(true)
    );
}

#[tokio::test]
async fn disabled_machine_detaches_and_cannot_be_relinked_by_interest_or_work() {
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let remote = RemoteLinks::new();
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self".into(),
        remote.clone(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    pen.set_machine_interest(1, None, "device-a", MachineInterest::Focus)
        .unwrap();
    assert!(remote.has_link("device-a"));
    let old_gen = pen.members.lock().unwrap().get(A).unwrap().member_gen;
    pen.set_machine_enabled("device-a", false).unwrap();
    assert!(!remote.has_link("device-a"));
    assert_eq!(pen.fleet_machines()[0].status.enabled, Some(false));
    assert_eq!(pen.retry_machine("device-a"), Err(MachineOpError::NotFound));
    assert_eq!(pen.retry_machine("unknown"), Err(MachineOpError::NotFound));
    let disabled_gen = pen.members.lock().unwrap().get(A).unwrap().member_gen;
    pen.set_machine_enabled("device-a", false).unwrap();
    assert_eq!(
        pen.members.lock().unwrap().get(A).unwrap().member_gen,
        disabled_gen
    );
    assert!(!pen.is_valid_rpc_incarnation(A, "device-a", old_gen));
    assert!(pen.resolve_peer("device-a").is_none());
    assert!(
        pen.set_machine_interest(1, None, "device-a", MachineInterest::Focus)
            .is_err()
    );
    pen.reconcile_working();
    assert!(!remote.has_link("device-a"));
    pen.set_machine_enabled("device-a", true).unwrap();
    assert!(remote.has_link("device-a"));
    assert!(!pen.is_valid_rpc_incarnation(A, "device-a", old_gen));
    pen.stop();
}

#[tokio::test]
async fn retry_link_status_is_fenced_by_binding_and_generation() {
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = links(bindings, Arc::new(IdentityAlerts::default()));
    pen.sync(&[member(A)]);
    let (member_gen, link_gen) = {
        let members = pen.members.lock().unwrap();
        let m = members.get(A).unwrap();
        (m.member_gen, m.link_gen)
    };
    let connecting = goat2_contracts::MachineLinkStatus {
        phase: goat2_contracts::MachineLinkPhase::Connecting,
        retry_at: None,
        reason: None,
    };
    pen.set_probe_link_status(A, "device-a", member_gen, link_gen, connecting.clone());
    assert_eq!(pen.fleet_machines()[0].status.link, Some(connecting));
    pen.set_machine_enabled("device-a", false).unwrap();
    pen.set_probe_link_status(A, "device-a", member_gen, link_gen, idle_link_status());
    assert_eq!(
        pen.fleet_machines()[0].status.link,
        Some(idle_link_status())
    );
    pen.stop();
}

#[tokio::test]
async fn retry_unlinked_coalesces_while_probe_is_running() {
    struct HoldingTransport(Arc<AtomicU64>);
    impl PeerTransport for HoldingTransport {
        fn open(&self, _: ServiceTarget) -> TransportFuture {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::pending())
        }
    }
    let opens = Arc::new(AtomicU64::new(0));
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let remote = RemoteLinks::new();
    let pen = PenLinks::with_transport(
        Arc::new(HoldingTransport(opens.clone())),
        "self".into(),
        remote.clone(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    pen.retry_machine("device-a").unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while opens.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    for _ in 0..20 {
        pen.retry_machine("device-a").unwrap();
    }
    assert_eq!(opens.load(Ordering::SeqCst), 1);
    assert!(pen.pending_rechecks.lock().unwrap().is_empty());
    assert!(!remote.has_link("device-a"));
    assert_eq!(
        pen.fleet_machines()[0].status.link.as_ref().unwrap().phase,
        goat2_contracts::MachineLinkPhase::Connecting
    );
    pen.stop();
}

#[tokio::test]
async fn identity_alert_cancels_worker_probe_and_settles_status() {
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    pen.retry_machine("device-a").unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while pen.fleet_machines()[0].status.link.as_ref().unwrap().phase
            != goat2_contracts::MachineLinkPhase::Connecting
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let generation = pen.members.lock().unwrap().get(A).unwrap().member_gen;
    pen.on_rpc_identity_refused(A, "device-a", generation, "test refusal");
    tokio::time::timeout(Duration::from_secs(5), async {
        while pen.active_rechecks.lock().unwrap().contains_key(A) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        pen.fleet_machines()[0].status.link,
        Some(idle_link_status())
    );
    assert!(pen.alerts.claimed(A).is_some());
    pen.stop();
}

#[tokio::test]
async fn restarting_probe_worker_releases_aborted_reservations() {
    let bindings = Arc::new(Bindings::in_memory());
    let mut members = Vec::new();
    for i in 0..8 {
        let node: String = std::iter::repeat_n((b'a' + i) as char, 26).collect();
        bindings
            .check_and_bind(&format!("device-{i}"), &node, T)
            .unwrap();
        members.push(SnapshotMember {
            node_id: node,
            noise_pub: "k".into(),
            name: format!("peer-{i}"),
            online: true,
        });
    }
    let remote_links = RemoteLinks::new();
    let _sub = remote_links.hub().subscribe();
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self".into(),
        remote_links,
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&members);
    pen.set_unlinked_probe_interval(Duration::from_millis(10));
    tokio::time::timeout(Duration::from_secs(5), async {
        while pen.active_rechecks.lock().unwrap().len() != 8 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    pen.set_unlinked_probe_interval(Duration::from_secs(60));
    tokio::time::timeout(Duration::from_secs(5), async {
        while !pen.active_rechecks.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("aborted worker must release its reservations");
    pen.retry_machine("device-0").unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !pen
            .active_rechecks
            .lock()
            .unwrap()
            .contains_key(&members[0].node_id)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("replacement worker must reserve again");
    pen.stop();
}

#[tokio::test]
async fn stale_sweep_cleanup_preserves_replacement_reservations() {
    let pen = links(
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    let old = ProbeReservations {
        links: Arc::downgrade(&pen),
        generation: 1,
    };
    {
        let mut active = pen.active_rechecks.lock().unwrap();
        active.insert(A.into(), 2);
        active.insert(B.into(), 1);
    }
    drop(old);
    let active = pen.active_rechecks.lock().unwrap();
    assert_eq!(active.get(A), Some(&2));
    assert!(!active.contains_key(B));
    drop(active);
    pen.stop();
}

#[tokio::test]
async fn card_link_status_ignores_stale_generation() {
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = links(bindings, Arc::new(IdentityAlerts::default()));
    pen.sync(&[member(A)]);
    let generation = pen.members.lock().unwrap().get(A).unwrap().link_gen;
    let source = PenCardSource {
        transport: Arc::new(NeverConnectTransport),
        target: ServiceTarget {
            node_id: A.into(),
            noise_pub: "x".into(),
        },
        device: "device-a".into(),
        link_gen: generation,
        pen_links: Arc::downgrade(&pen),
        text_only: Arc::default(),
    };
    let status = goat2_contracts::MachineLinkStatus {
        phase: goat2_contracts::MachineLinkPhase::Reconnecting,
        retry_at: Some(42),
        reason: Some(goat2_contracts::MachineLinkReason::Unreachable),
    };
    source.link_status_changed(status.clone());
    assert_eq!(pen.fleet_machines()[0].status.link, Some(status));
    pen.set_machine_enabled("device-a", false).unwrap();
    source.link_status_changed(goat2_contracts::MachineLinkStatus {
        phase: goat2_contracts::MachineLinkPhase::Connected,
        retry_at: None,
        reason: None,
    });
    assert_eq!(
        pen.fleet_machines()[0].status.link,
        Some(idle_link_status())
    );
    pen.stop();
}

#[tokio::test]
async fn enabling_idle_machine_wakes_probe() {
    struct CountingTransport(Arc<tokio::sync::Notify>);
    impl PeerTransport for CountingTransport {
        fn open(&self, _: ServiceTarget) -> TransportFuture {
            self.0.notify_one();
            Box::pin(async { Err(LinkError::Refused) })
        }
    }
    let entered = Arc::new(tokio::sync::Notify::new());
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(CountingTransport(entered.clone())),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.set_machine_enabled("device-a", false).unwrap();
    pen.sync(&[member(A)]);
    pen.set_machine_enabled("device-a", true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .expect("reenable should wake a probe");
    pen.stop();
}

#[tokio::test]
async fn disabling_revokes_resolved_outbound_streams_but_preserves_inbound_authorization() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    struct EchoTransport;
    impl PeerTransport for EchoTransport {
        fn open(&self, _: ServiceTarget) -> TransportFuture {
            let (client, mut server) = tokio::io::duplex(1024);
            tokio::spawn(async move {
                let mut byte = [0u8; 1];
                while server.read_exact(&mut byte).await.is_ok() {
                    if server.write_all(&byte).await.is_err() {
                        break;
                    }
                }
            });
            Box::pin(async move { Ok(Box::pin(client) as PeerIo) })
        }
    }
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(EchoTransport),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    let peer = pen.resolve_peer("device-a").unwrap();
    let mut socket = peer.transport.open(peer.target.clone()).await.unwrap();
    socket.write_all(b"a").await.unwrap();
    let mut byte = [0];
    socket.read_exact(&mut byte).await.unwrap();
    assert_eq!(&byte, b"a");
    pen.set_machine_enabled("device-a", false).unwrap();
    assert!(pen.is_authorized_bound_peer(A));
    assert!(peer.transport.open(peer.target.clone()).await.is_err());
    assert!(
        tokio::time::timeout(Duration::from_secs(5), socket.read_exact(&mut byte))
            .await
            .unwrap()
            .is_err()
    );
    pen.set_machine_enabled("device-a", true).unwrap();
    assert!(peer.transport.open(peer.target.clone()).await.is_err());
    assert!(pen.resolve_peer("device-a").is_some());
    pen.stop();
}

#[tokio::test]
async fn disabling_cancels_queued_and_open_status_and_usage_rpcs() {
    struct HoldingTransport {
        opened: Arc<AtomicU64>,
        peers: Mutex<Vec<tokio::io::DuplexStream>>,
    }
    impl PeerTransport for HoldingTransport {
        fn open(&self, _: ServiceTarget) -> TransportFuture {
            self.opened.fetch_add(1, Ordering::SeqCst);
            let (client, peer) = tokio::io::duplex(4096);
            self.peers.lock().unwrap().push(peer);
            Box::pin(async move { Ok(Box::pin(client) as PeerIo) })
        }
    }
    let mut failures = Vec::new();
    for path in ["usage", "legacy", "mux"] {
        for queued in [true, false] {
            let opened = Arc::new(AtomicU64::new(0));
            let transport = Arc::new(HoldingTransport {
                opened: opened.clone(),
                peers: Mutex::new(Vec::new()),
            });
            let bindings = Arc::new(Bindings::in_memory());
            bindings.check_and_bind("device-a", A, T).unwrap();
            let remote = RemoteLinks::new();
            let pen = PenLinks::with_transport(
                transport,
                "self".into(),
                remote.clone(),
                bindings,
                Arc::new(IdentityAlerts::default()),
                None,
            );
            pen.sync(&[member(A)]);
            if path == "legacy" {
                pen.mux_pool.lock().unwrap().legacy_no_mux.insert(A.into());
            }
            let mut slots = Vec::new();
            if queued {
                for _ in 0..goat2_mesh::connect::DIAL_SLOTS {
                    slots.push(remote.gate().admit(DialRank::Direct).await);
                }
            }
            let rpc = async {
                if path == "usage" {
                    pen.fetch_host_usage_for_member(A, "device-a")
                        .await
                        .map(|_| ())
                } else {
                    pen.fetch_host_status_for_member(A, "device-a")
                        .await
                        .map(|_| ())
                }
            };
            tokio::pin!(rpc);
            assert!(
                futures_util::poll!(&mut rpc).is_pending(),
                "{path}: must be in flight"
            );
            assert_eq!(
                opened.load(Ordering::SeqCst),
                u64::from(!queued),
                "{path}: actual open state"
            );
            pen.set_machine_enabled("device-a", false).unwrap();
            let completed = futures_util::poll!(&mut rpc);
            if !matches!(
                completed,
                std::task::Poll::Ready(Err(PeerStatusError::NotFound))
            ) {
                failures.push(format!("{path} queued={queued}: not cancelled"));
            }
            drop(slots);
            if queued {
                if completed.is_pending() {
                    let _ = futures_util::poll!(&mut rpc);
                }
                if opened.load(Ordering::SeqCst) != 0 {
                    failures.push(format!("{path}: dial after disable"));
                }
            }
            pen.stop();
        }
    }
    assert!(failures.is_empty(), "{}", failures.join(", "));
}

#[tokio::test]
async fn disabling_cancels_open_unlinked_probe_without_marking_unreachable() {
    struct HoldingTransport {
        opened: Arc<AtomicU64>,
        peers: Mutex<Vec<tokio::io::DuplexStream>>,
    }
    impl PeerTransport for HoldingTransport {
        fn open(&self, _: ServiceTarget) -> TransportFuture {
            self.opened.fetch_add(1, Ordering::SeqCst);
            let (client, peer) = tokio::io::duplex(4096);
            self.peers.lock().unwrap().push(peer);
            Box::pin(async move { Ok(Box::pin(client) as PeerIo) })
        }
    }
    let opened = Arc::new(AtomicU64::new(0));
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(HoldingTransport {
            opened: opened.clone(),
            peers: Mutex::new(Vec::new()),
        }),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    let probe = pen.probe_unlinked_host_status(A, "device-a");
    tokio::pin!(probe);
    assert!(futures_util::poll!(&mut probe).is_pending());
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    pen.set_machine_enabled("device-a", false).unwrap();
    assert!(
        futures_util::poll!(&mut probe).is_ready(),
        "probe must cancel promptly"
    );
    assert!(!pen.members.lock().unwrap().get(A).unwrap().host_unreachable);
    pen.stop();
}

#[tokio::test]
async fn rpc_guard_preserves_own_identity_refusal_but_fences_disabled_result() {
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    let generation = pen.members.lock().unwrap().get(A).unwrap().member_gen;
    let result: Result<(), PeerStatusError> = pen
        .guard_peer_rpc(A, "device-a", generation, async {
            pen.on_rpc_identity_refused(A, "device-a", generation, "test refusal");
            Err(PeerStatusError::IdentityMismatch)
        })
        .await;
    assert!(matches!(result, Err(PeerStatusError::IdentityMismatch)));
    pen.alerts.clear(A);
    let result: Result<(), PeerStatusError> = pen
        .guard_peer_rpc(A, "device-a", generation, async {
            pen.set_machine_enabled("device-a", false).unwrap();
            Err(PeerStatusError::IdentityMismatch)
        })
        .await;
    assert!(matches!(result, Err(PeerStatusError::NotFound)));
    pen.stop();
}

#[tokio::test(start_paused = true)]
async fn headless_host_with_zero_subscribers_skips_probes_and_work_links_until_subscribed() {
    let busy = Arc::new(Mutex::new(HashSet::from([1usize, 2usize])));
    let dials = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let bindings = Arc::new(Bindings::in_memory());
    for i in 1..=4 {
        bindings
            .check_and_bind(&fleet_dev(i), &fleet_node(i), T)
            .unwrap();
    }
    let remote_links = RemoteLinks::new();
    let pen = PenLinks::with_transport_and_config(
        Arc::new(FleetStatusTransport {
            delay: Duration::from_millis(20),
            busy: busy.clone(),
            dials: dials.clone(),
        }),
        "self".into(),
        remote_links.clone(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
        PenLinksConfig::default(),
    );
    pen.sync(
        &(1..=4)
            .map(|i| SnapshotMember {
                node_id: fleet_node(i),
                noise_pub: "k".into(),
                name: format!("Worker {i}"),
                online: true,
            })
            .collect::<Vec<_>>(),
    );

    // 1. Headless worker (0 UI/phone subscribers, 0 explicit interest/holds):
    //    Periodic probe ticks do NOT dial any peer, and even reported running/attention work
    //    must NOT admit outbound card links.
    tokio::time::sleep(Duration::from_secs(35)).await;
    assert_eq!(
        dials.load(Ordering::SeqCst),
        0,
        "headless host with 0 subscribers must not run periodic unlinked probes"
    );
    report_threads(&pen, 1, 1, 0);
    report_threads(&pen, 2, 0, 1);
    pen.reconcile_working();
    pen.reconcile_links();
    assert!(
        linked_of(&remote_links, 4).is_empty(),
        "headless host with 0 subscribers must open 0 outbound work links"
    );
    assert_eq!(pen.interest_level(&fleet_dev(1)), MachineInterest::Summary);
    assert_eq!(pen.interest_level(&fleet_dev(2)), MachineInterest::Summary);

    // 2. Once a UI/phone subscriber attaches (subscribe_cards includeRemote), the host wakes,
    //    links working peers, and runs unlinked probes normally.
    let sub = remote_links.hub().subscribe();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while linked_of(&remote_links, 4) != HashSet::from([1, 2]) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "host with active subscriber never linked working peers: {:?}",
            linked_of(&remote_links, 4)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(pen.interest_level(&fleet_dev(1)), MachineInterest::Visible);
    assert_eq!(pen.interest_level(&fleet_dev(2)), MachineInterest::Visible);
    assert!(
        dials.load(Ordering::SeqCst) > 0,
        "host with active subscriber must probe unlinked peers"
    );

    // 3. Dropping the last subscriber returns the host to headless mode and detaches work links.
    drop(sub);
    pen.reconcile_working();
    assert!(
        linked_of(&remote_links, 4).is_empty(),
        "dropping last subscriber must detach background work links"
    );
    assert_eq!(pen.interest_level(&fleet_dev(1)), MachineInterest::Summary);
    pen.stop();
}

#[tokio::test(start_paused = true)]
async fn sync_resizes_dial_gate_for_100_machine_fleet_and_shrinks_back() {
    let remote_links = RemoteLinks::new();
    assert_eq!(
        remote_links.gate().capacity(),
        goat2_mesh::connect::DIAL_SLOTS
    );
    let bindings = Arc::new(Bindings::in_memory());
    for i in 1..=100 {
        bindings
            .check_and_bind(&fleet_dev(i), &fleet_node(i), T)
            .unwrap();
    }
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self".into(),
        remote_links.clone(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );

    let fleet_100: Vec<SnapshotMember> = (1..=100).map(|i| member(&fleet_node(i))).collect();
    pen.sync(&fleet_100);
    let want_100 = goat2_mesh::connect::slots_for_mesh_size(100);
    assert_eq!(want_100, 7);
    assert_eq!(
        remote_links.gate().capacity(),
        want_100,
        "sync(100 peers) must resize DialGate to slots_for_mesh_size(100)"
    );

    let mut slots = Vec::new();
    for _ in 0..want_100 {
        slots.push(
            tokio::time::timeout(
                Duration::from_millis(10),
                remote_links.gate().admit(DialRank::Direct),
            )
            .await
            .expect("resized gate admits 7 concurrent slots"),
        );
    }
    assert_eq!(remote_links.gate().in_flight(), want_100);
    drop(slots);

    // Shrinking back to 4 peers shrinks the DialGate back to DIAL_SLOTS (4).
    pen.sync(&fleet_100[..4]);
    assert_eq!(
        remote_links.gate().capacity(),
        goat2_mesh::connect::DIAL_SLOTS
    );
    pen.stop();
}

#[tokio::test(start_paused = true)]
async fn member_probe_ranks_known_relayed_peer_behind_direct_peer() {
    struct RecordingOpenTransport {
        opened: Arc<Mutex<Vec<String>>>,
        notify: Arc<tokio::sync::Notify>,
    }

    impl PeerTransport for RecordingOpenTransport {
        fn open(&self, target: ServiceTarget) -> TransportFuture {
            let opened = self.opened.clone();
            let notify = self.notify.clone();
            Box::pin(async move {
                opened.lock().unwrap().push(target.node_id);
                notify.notify_waiters();
                Err(LinkError::Refused)
            })
        }
    }

    let opened = Arc::new(Mutex::new(Vec::new()));
    let notify = Arc::new(tokio::sync::Notify::new());
    let remote_links = RemoteLinks::new();
    let pen = PenLinks::with_transport(
        Arc::new(RecordingOpenTransport {
            opened: opened.clone(),
            notify: notify.clone(),
        }),
        "self".into(),
        remote_links.clone(),
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
        None,
    );

    // Record A as relayed, then disconnect it: its relayed rank hint must survive disconnect.
    pen.record_connection_path(A, true, Some("https://relay.example".into()));
    pen.record_connection_disconnected(A);
    assert_eq!(pen.dial_rank_for_node(A), DialRank::Relayed);
    assert_eq!(pen.dial_rank_for_node(B), DialRank::Direct);

    // Hold all 4 DialGate slots so both unbound member probes queue behind the gate.
    let mut held = Vec::new();
    for _ in 0..goat2_mesh::connect::DIAL_SLOTS {
        held.push(remote_links.gate().admit(DialRank::Direct).await);
    }

    // Queue A (Relayed) FIRST, then B (Direct) SECOND.
    pen.sync(&[member(A)]);
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    pen.sync(&[member(A), member(B)]);
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }

    // Release one slot: B (Direct) must preempt A (Relayed) even though A queued earlier.
    drop(held.pop());
    tokio::time::timeout(Duration::from_millis(100), async {
        while opened.lock().unwrap().is_empty() {
            notify.notified().await;
        }
    })
    .await
    .expect("direct probe wakes on first freed slot");
    assert_eq!(
        opened.lock().unwrap()[0],
        B,
        "direct probe B must be admitted ahead of known-relayed probe A"
    );
    drop(held);
    pen.stop();
}

#[tokio::test(start_paused = true)]
async fn member_probe_times_out_on_hung_dial_and_hung_read_hello() {
    #[derive(Clone, Copy)]
    enum HangMode {
        DialPath,
        ReadHello,
    }

    struct HangOnceThenHelloTransport {
        mode: HangMode,
        attempts: Arc<std::sync::atomic::AtomicUsize>,
        device: String,
    }

    impl PeerTransport for HangOnceThenHelloTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
            let mode = self.mode;
            let device = self.device.clone();
            Box::pin(async move {
                if attempt == 0 && matches!(mode, HangMode::DialPath) {
                    return futures_util::future::pending().await;
                }
                let (client_io, server_io) = tokio::io::duplex(16 * 1024);
                tokio::spawn(async move {
                    let Ok(mut ws) = tokio_tungstenite::accept_async(server_io).await else {
                        return;
                    };
                    if attempt == 0 && matches!(mode, HangMode::ReadHello) {
                        // Complete WS upgrade, then hang forever before sending MeshHello.
                        let _ = futures_util::future::pending::<()>().await;
                        return;
                    }
                    let h = hello(&device);
                    let frame = HostFrame::MeshHello {
                        hello: h.hello,
                        machine: h.machine,
                    };
                    let _ = ws
                        .send(Message::Text(serde_json::to_string(&frame).unwrap().into()))
                        .await;
                    let _ = futures_util::future::pending::<()>().await;
                });
                Ok(Box::pin(client_io) as PeerIo)
            })
        }
    }

    for (mode, dev) in [
        (HangMode::DialPath, "device-hung-dial"),
        (HangMode::ReadHello, "device-hung-hello"),
    ] {
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let bindings = Arc::new(Bindings::in_memory());
        let pen = PenLinks::with_transport(
            Arc::new(HangOnceThenHelloTransport {
                mode,
                attempts: attempts.clone(),
                device: dev.to_owned(),
            }),
            "self".into(),
            RemoteLinks::new(),
            bindings.clone(),
            Arc::new(IdentityAlerts::default()),
            None,
        );
        pen.sync(&[member(A)]);

        // Advance past OPEN_MACHINE_TIMEOUT (10s) plus the first retry backoff (up to 2s).
        for _ in 0..30 {
            if bindings.device_of(A).as_deref() == Some(dev) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        assert!(
            attempts.load(Ordering::SeqCst) >= 2,
            "hung probe ({dev}) must time out at OPEN_MACHINE_TIMEOUT and retry"
        );
        assert_eq!(
            bindings.device_of(A).as_deref(),
            Some(dev),
            "retry after hung probe timeout ({dev}) must bind the member"
        );
        pen.stop();
    }
}

#[tokio::test(start_paused = true)]
async fn member_probe_initial_jitter_is_bounded_and_interruptible_on_stop() {
    assert_eq!(member_probe_initial_jitter(1, 1.0), Duration::ZERO);
    assert_eq!(member_probe_initial_jitter(3, 1.0), Duration::ZERO);
    assert_eq!(
        member_probe_initial_jitter(4, 1.0),
        goat2_mesh::link::FIRST_DIAL_JITTER
    );
    assert_eq!(
        member_probe_initial_jitter(16, 0.5),
        goat2_mesh::link::FIRST_DIAL_JITTER * 2
    );
    assert_eq!(
        member_probe_initial_jitter(100, 1.0),
        goat2_mesh::link::FIRST_DIAL_JITTER * 16
    );
    assert_eq!(member_probe_initial_jitter(100, f64::NAN), Duration::ZERO);

    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    struct CountingTransport(Arc<std::sync::atomic::AtomicUsize>);
    impl PeerTransport for CountingTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(LinkError::Refused) })
        }
    }

    let pen = PenLinks::with_transport(
        Arc::new(CountingTransport(attempts.clone())),
        "self".into(),
        RemoteLinks::new(),
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
        None,
    );
    let fleet_64: Vec<SnapshotMember> = (1..=64).map(|i| member(&fleet_node(i))).collect();
    pen.sync(&fleet_64);
    // Stop immediately before the 0..4s jitter window elapses; stopped probes must not dial.
    pen.stop();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        0,
        "stop() must interrupt initial probe jitter without dialing"
    );
}

/// P0-B acceptance at the policy layer: 1,000 cycles of real reconcile evictions. A ninth visible machine pushes
/// one of eight out of the active-link cap (LRU) and back, and a working machine's WORK_GRACE runs out and it starts
/// work again. Every eviction is a Detached link: 0 RemoteEvent::Left (so no subscription gets a machine-scoped
/// cards_reset), and every completed card each machine held is still held at the end.
#[tokio::test]
async fn thousand_lru_and_work_grace_evictions_detach_without_losing_a_card_or_a_reset() {
    const CYCLES: usize = 1_000;
    const MACHINES: usize = 10;
    const DONE_PER_MACHINE: u64 = 5;
    let (pen, remote_links) = fleet_of(20);
    let hub = remote_links.hub();
    let mut events = hub.subscribe();

    // Each machine already finished DONE_PER_MACHINE threads this host holds (a link synced them, then went away).
    let fixture = include_str!("../../goat2-contracts/tests/fixtures/thread_card/example.json");
    for i in 1..=MACHINES {
        let device = fleet_dev(i);
        let mut feed = hub
            .attach(goat2_fleet::machine_ref(&device, &device).unwrap())
            .unwrap();
        feed.apply(|p| {
            let mut out = Vec::new();
            for n in 1..=DONE_PER_MACHINE {
                let mut card: goat2_contracts::ThreadCard = serde_json::from_str(fixture).unwrap();
                card.id = goat2_contracts::ThreadId::from(format!("done-{n}").as_str());
                card.card_seq = n;
                card.status = goat2_contracts::ThreadStatus::Idle;
                card.latest_run_outcome = Some(goat2_contracts::LatestRunOutcome::Completed);
                out.extend(p.changed(card));
            }
            out.extend(p.caught_up(goat2_contracts::Epoch::new("remote"), DONE_PER_MACHINE));
            (out, ())
        });
        assert!(hub.detach(&device));
        drop(feed);
    }

    for i in 1..=8 {
        pen.set_machine_interest(1, None, &fleet_dev(i), MachineInterest::Visible)
            .unwrap();
    }
    let worker = fleet_node(MACHINES);
    let mut lru_evictions = 0usize;
    let mut grace_evictions = 0usize;
    for cycle in 0..CYCLES {
        // LRU: a ninth visible machine takes one of the eight base slots, then gives it back
        pen.set_machine_interest(1, None, &fleet_dev(9), MachineInterest::Visible)
            .unwrap();
        let crowded = linked_of(&remote_links, 8);
        assert!(remote_links.has_link(&fleet_dev(9)), "cycle {cycle}");
        lru_evictions += 8 - crowded.len();
        pen.set_machine_interest(1, None, &fleet_dev(9), MachineInterest::Summary)
            .unwrap();
        assert!(!remote_links.has_link(&fleet_dev(9)), "cycle {cycle}");
        assert_eq!(
            linked_of(&remote_links, 8),
            (1..=8).collect(),
            "cycle {cycle}"
        );

        // WORK_GRACE: the worker shows work (linked), then its grace runs out (detached)
        report_threads(&pen, MACHINES, 1, 0);
        pen.reconcile_links();
        assert!(remote_links.has_link(&fleet_dev(MACHINES)), "cycle {cycle}");
        if let Some(m) = pen.members.lock().unwrap().get_mut(&worker) {
            m.last_busy_at =
                std::time::Instant::now().checked_sub(WORK_GRACE + Duration::from_secs(1));
        }
        pen.reconcile_links();
        assert!(
            !remote_links.has_link(&fleet_dev(MACHINES)),
            "cycle {cycle}"
        );
        grace_evictions += 1;
    }
    assert_eq!(lru_evictions, CYCLES, "one LRU eviction per cycle");
    assert_eq!(grace_evictions, CYCLES);

    let mut lefts = 0usize;
    loop {
        match events.try_recv() {
            Ok(goat2_mesh::remote::RemoteEvent::Left { .. }) => lefts += 1,
            Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(_) => break,
        }
    }
    assert_eq!(
        lefts, 0,
        "a policy eviction is never a Left / machine-scoped cards_reset"
    );
    let answer = hub.answer(None);
    for i in 1..=MACHINES {
        let held = answer
            .machines
            .iter()
            .find(|m| m.machine.node_id == fleet_dev(i))
            .unwrap_or_else(|| panic!("machine {i} still held"));
        assert_eq!(
            held.changes.len() as u64,
            DONE_PER_MACHINE,
            "machine {i} lost no card"
        );
    }

    // forget_machine is still the purge: one Left, its cards gone
    assert!(pen.forget(&fleet_dev(9)));
    let left = loop {
        match events.try_recv() {
            Ok(goat2_mesh::remote::RemoteEvent::Left { machine, .. }) => {
                break machine.node_id.clone();
            }
            Ok(_) => {}
            Err(e) => panic!("no Left after forget: {e:?}"),
        }
    };
    assert_eq!(left, fleet_dev(9));
    assert!(
        hub.answer(None)
            .machines
            .iter()
            .all(|m| m.machine.node_id != fleet_dev(9))
    );
    pen.stop();
}

/// A peer whose every dial is refused: a card link never comes up on its own and every host status read fails.
fn status_refusing_links() -> Arc<PenLinks> {
    let transport = Arc::new(ScriptedStatusTransport {
        device: "device-a".into(),
        calls: Mutex::new(std::collections::VecDeque::new()),
        fallback_outcome: None,
    });
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        transport,
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    pen
}

fn current_link_gen(pen: &PenLinks) -> u64 {
    pen.members.lock().unwrap().get(A).unwrap().link_gen
}

/// Spawns `open_machine` for `conn_id` and returns once it has recorded the open and parked on its connect wait.
/// The test runtime is single threaded, so the spawned task runs without a break from its start to its first
/// pending await; seeing the recorded open therefore proves it is waiting for the link.
async fn spawn_open_and_wait_until_parked(
    pen: &Arc<PenLinks>,
    conn_id: u64,
) -> tokio::task::JoinHandle<Result<(), MachineOpError>> {
    let opener = pen.clone();
    let task = tokio::spawn(async move { opener.open_machine(conn_id, None, "device-a").await });
    let ready_by = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let recorded = pen
            .interests
            .lock()
            .unwrap()
            .opened_by_conn
            .get(&conn_id)
            .is_some_and(|opened| opened.iter().any(|d| d == "device-a"));
        if recorded {
            break;
        }
        assert!(
            tokio::time::Instant::now() < ready_by,
            "open_machine never recorded the open"
        );
        tokio::task::yield_now().await;
    }
    task
}

#[tokio::test]
async fn open_machine_reports_a_failed_status_read_after_the_link_comes_up() {
    let pen = status_refusing_links();
    let opening = spawn_open_and_wait_until_parked(&pen, 1).await;
    assert!(
        !pen.is_member_connected(A),
        "the refused card dial must not connect"
    );

    pen.on_link_connected(A, "device-a", current_link_gen(&pen), hello("device-a"))
        .expect("link connected");
    let result = tokio::time::timeout(Duration::from_secs(30), opening)
        .await
        .expect("open_machine settles once the link is up")
        .unwrap();
    assert_eq!(
        result,
        Err(MachineOpError::StatusUnavailable),
        "a connected peer whose status could not be read must not answer Ok"
    );
    assert!(pen.cached_status(A).is_none());
    pen.stop();
}

#[tokio::test]
async fn open_machine_on_a_connected_peer_without_status_reports_a_failed_status_read() {
    let pen = status_refusing_links();
    pen.set_machine_interest(1, None, "device-a", MachineInterest::Focus)
        .unwrap();
    pen.on_link_connected(A, "device-a", current_link_gen(&pen), hello("device-a"))
        .expect("link connected");
    assert!(pen.cached_status(A).is_none());

    let result = tokio::time::timeout(
        Duration::from_secs(30),
        pen.open_machine(2, None, "device-a"),
    )
    .await
    .expect("open_machine settles");
    assert_eq!(result, Err(MachineOpError::StatusUnavailable));
    pen.stop();
}

#[tokio::test]
async fn open_machine_keeps_ok_when_the_status_read_fails_but_an_earlier_status_is_cached() {
    let pen = status_refusing_links();
    pen.members.lock().unwrap().get_mut(A).unwrap().last_status =
        Some(sample_peer_status("device-a", "2026-12-08T00:00:00Z"));
    let opening = spawn_open_and_wait_until_parked(&pen, 1).await;

    pen.on_link_connected(A, "device-a", current_link_gen(&pen), hello("device-a"))
        .expect("link connected");
    let result = tokio::time::timeout(Duration::from_secs(30), opening)
        .await
        .expect("open_machine settles once the link is up")
        .unwrap();
    assert_eq!(
        result,
        Ok(()),
        "the cached status still gives the machine something to show"
    );
    pen.stop();
}

// --- PERF-P1-08: a relayed card link moves onto a direct path; silent peer streams end ---

/// A transport whose direct-only opens reach a stand-in peer host on memory: it sends its mesh_hello (naming
/// `hello_device`) and reports the card subscription it reads. Its path is what `path` says.
struct DirectPeerTransport {
    hello_device: String,
    path: PenPath,
    subscribed: tokio::sync::mpsc::UnboundedSender<String>,
    opens: Arc<std::sync::atomic::AtomicUsize>,
}

impl PeerTransport for DirectPeerTransport {
    fn open(&self, _: ServiceTarget) -> TransportFuture {
        Box::pin(async { Err(LinkError::Unreachable) })
    }

    fn open_primary_relay(&self, target: ServiceTarget, _: String) -> DirectTransportFuture {
        self.open_direct(target)
    }

    fn open_direct(&self, _: ServiceTarget) -> DirectTransportFuture {
        self.opens.fetch_add(1, Ordering::SeqCst);
        let (client_io, server_io) = tokio::io::duplex(16 * 1024);
        let device = self.hello_device.clone();
        let subscribed = self.subscribed.clone();
        tokio::spawn(async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(server_io).await else {
                return;
            };
            let h = hello(&device);
            let frame = HostFrame::MeshHello {
                hello: h.hello,
                machine: h.machine,
            };
            if ws
                .send(Message::Text(serde_json::to_string(&frame).unwrap().into()))
                .await
                .is_err()
            {
                return;
            }
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(text) = msg {
                    let _ = subscribed.send(text.to_string());
                }
            }
        });
        let (_, path) = watch::channel(Some(self.path.clone()));
        Box::pin(async move { Some((Box::pin(client_io) as PeerIo, path)) })
    }
}

struct DirectFixture {
    pen: Arc<PenLinks>,
    source: PenCardSource,
    alerts: Arc<IdentityAlerts>,
    subscribed: tokio::sync::mpsc::UnboundedReceiver<String>,
    opens: Arc<std::sync::atomic::AtomicUsize>,
    link_gen: u64,
    relayed_gen: u64,
}

/// Device A's card link connected through a relay; its source opens direct candidates through `DirectPeerTransport`.
fn direct_fixture(hello_device: &str, path: PenPath) -> DirectFixture {
    let (bindings, alerts) = (
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
    );
    bindings.check_and_bind("device-a", A, T).unwrap();
    let (tx, subscribed) = tokio::sync::mpsc::unbounded_channel();
    let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let transport: Arc<dyn PeerTransport> = Arc::new(DirectPeerTransport {
        hello_device: hello_device.into(),
        path,
        subscribed: tx,
        opens: opens.clone(),
    });
    let pen = PenLinks::with_transport(
        transport.clone(),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        alerts.clone(),
        None,
    );
    pen.sync(&[member(A)]);
    pen.set_machine_interest(1, None, "device-a", MachineInterest::Focus)
        .unwrap();
    let link_gen = pen.members.lock().unwrap().get(A).unwrap().link_gen;
    let relayed_gen = pen
        .on_link_connected(A, "device-a", link_gen, hello("device-a"))
        .unwrap();
    pen.on_link_path(
        A,
        link_gen,
        relayed_gen,
        &PenPath::Relay(Some("https://pen-relay.example.invalid".into())),
    );
    let source = PenCardSource {
        transport,
        target: ServiceTarget {
            node_id: A.into(),
            noise_pub: "x".into(),
        },
        device: "device-a".into(),
        link_gen,
        pen_links: Arc::downgrade(&pen),
        text_only: Arc::default(),
    };
    DirectFixture {
        pen,
        source,
        alerts,
        subscribed,
        opens,
        link_gen,
        relayed_gen,
    }
}

async fn pooled_mux(pen: &PenLinks) -> Arc<MuxPeerConn> {
    let (client_io, server_io) = tokio::io::duplex(4096);
    // The far end stays open (held by a task) so the pooled stream is healthy.
    tokio::spawn(async move {
        let _held = server_io;
        std::future::pending::<()>().await;
    });
    let ws = tokio_tungstenite::WebSocketStream::from_raw_socket(
        Box::pin(client_io) as PeerIo,
        tokio_tungstenite::tungstenite::protocol::Role::Client,
        None,
    )
    .await;
    let member_gen = pen.members.lock().unwrap().get(A).unwrap().member_gen;
    let conn = MuxPeerConn::from_socket(ws, hello("device-a"), member_gen, 1);
    pen.mux_pool
        .lock()
        .unwrap()
        .conns
        .insert(A.to_owned(), conn.clone());
    conn
}

/// A direct candidate opens and subscribes from the cursor without touching the link: until it is committed the
/// link stays connected on its relay, and a candidate dropped uncommitted changes nothing. Committed, it is the
/// link's connection (the relayed one's late drop is fenced off), the path is direct, and the pooled mux stream left
/// the pool while a request holding it keeps it open.
#[tokio::test]
async fn a_committed_direct_candidate_takes_over_the_link_and_retires_the_mux_stream() {
    let mut f = direct_fixture("device-a", PenPath::Direct(DirectClass::Tailscale));
    let in_flight = pooled_mux(&f.pen).await;
    let gen_before = f
        .pen
        .mux_pool
        .lock()
        .unwrap()
        .peer_gen
        .get(A)
        .copied()
        .unwrap_or(0);

    let dropped = f
        .source
        .open_direct((goat2_contracts::Epoch::new("e"), 5))
        .await
        .expect("a direct candidate");
    assert!(!dropped.relayed());
    drop(dropped);
    assert!(
        f.pen.is_member_connected(A),
        "an uncommitted candidate's drop reports nothing"
    );
    assert_eq!(f.pen.active_path_for_node(A), Some(MachinePath::Relay));

    let mut candidate = f
        .source
        .open_direct((goat2_contracts::Epoch::new("e"), 5))
        .await
        .expect("a direct candidate");
    let subscribe: serde_json::Value = loop {
        let text = f.subscribed.recv().await.unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        if v["type"] == "subscribe_cards" {
            break v;
        }
    };
    assert_eq!(subscribe["after"]["cardSeq"], 5, "{subscribe}");
    assert_eq!(f.pen.active_path_for_node(A), Some(MachinePath::Relay));
    assert_eq!(
        f.pen.members.lock().unwrap().get(A).unwrap().conn_gen,
        f.relayed_gen
    );
    assert!(f.pen.mux_pool.lock().unwrap().conns.contains_key(A));

    assert!(f.source.commit_upgrade(&mut candidate));
    assert_eq!(f.pen.active_path_for_node(A), Some(MachinePath::Direct));
    assert!(!f.pen.mux_pool.lock().unwrap().conns.contains_key(A));
    assert_eq!(
        f.pen
            .mux_pool
            .lock()
            .unwrap()
            .peer_gen
            .get(A)
            .copied()
            .unwrap_or(0),
        gen_before.wrapping_add(1),
        "a dial started before the retirement cannot put its stream back"
    );
    assert!(
        !in_flight.is_closed(),
        "a request holding the retired stream finishes on it"
    );

    // The relayed connection is dropped right after the commit: fenced, the link stays connected.
    f.pen.on_link_disconnected(A, f.link_gen, f.relayed_gen);
    assert!(f.pen.is_member_connected(A));
    // The committed connection's own end is reported.
    drop(candidate);
    assert!(!f.pen.is_member_connected(A));
    assert_eq!(f.opens.load(Ordering::SeqCst), 2);
    f.pen.stop();
}

/// A candidate whose hello names another machine is dropped and only logged: no identity alert, the relayed link
/// stays connected (it passed the same check when it opened).
#[tokio::test]
async fn a_direct_candidate_with_the_wrong_identity_is_dropped_without_touching_the_link() {
    let f = direct_fixture("device-b", PenPath::Direct(DirectClass::Lan));
    assert!(
        f.source
            .open_direct((goat2_contracts::Epoch::new("e"), 5))
            .await
            .is_none()
    );
    assert!(f.alerts.claimed(A).is_none());
    assert!(f.pen.is_member_connected(A));
    assert_eq!(f.pen.active_path_for_node(A), Some(MachinePath::Relay));
    f.pen.stop();
}

/// A stream whose path is not direct is never a candidate.
#[tokio::test]
async fn a_relayed_stream_is_never_a_direct_candidate() {
    let f = direct_fixture("device-a", PenPath::Relay(None));
    assert!(
        f.source
            .open_direct((goat2_contracts::Epoch::new("e"), 5))
            .await
            .is_none()
    );
    assert!(f.pen.is_member_connected(A));
    f.pen.stop();
}

/// The card link's connection tells a relay from a direct path only by its path line; no line is never relayed.
#[tokio::test]
async fn a_card_connection_is_relayed_only_when_its_path_line_says_so() {
    let f = direct_fixture("device-a", PenPath::Direct(DirectClass::Lan));
    let conn = f
        .source
        .open_direct((goat2_contracts::Epoch::new("e"), 1))
        .await
        .unwrap();
    assert!(!conn.relayed());
    f.pen.stop();
}

/// Runs `check` after letting the runtime's other tasks run (paused clock, one thread).
async fn settle() {
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
}

/// A pooled mux stream whose remote sends nothing for the silence timeout closes (its requests fail and the pool dials
/// a new one); one the remote pings every interval stays open.
#[tokio::test(start_paused = true)]
async fn a_silent_mux_stream_closes_after_the_silence_timeout_and_a_pinged_one_stays() {
    let mux = |server: bool| async move {
        let (client_io, server_io) = tokio::io::duplex(16 * 1024);
        let (client, server_ws) = tokio::join!(
            tokio_tungstenite::client_async("ws://goat2/mesh/mux", Box::pin(client_io) as PeerIo),
            tokio_tungstenite::accept_async(server_io)
        );
        let mut server_ws = server_ws.unwrap();
        let pinger = tokio::spawn(async move {
            if !server {
                let _held = server_ws;
                return std::future::pending::<()>().await;
            }
            let mut every = tokio::time::interval(Duration::from_secs(
                goat2_contracts::limits::PING_INTERVAL_SECS,
            ));
            loop {
                every.tick().await;
                let ping = serde_json::to_string(&HostFrame::Ping { at: T.into() }).unwrap();
                if server_ws.send(Message::Text(ping.into())).await.is_err() {
                    return;
                }
            }
        });
        (
            MuxPeerConn::from_socket(client.unwrap().0, hello("device-a"), 1, 1),
            pinger,
        )
    };

    let (silent, _held) = mux(false).await;
    tokio::time::advance(crate::remote_links::PEER_SILENCE_TIMEOUT - Duration::from_secs(1)).await;
    settle().await;
    assert!(!silent.is_closed(), "closed before the silence timeout");
    tokio::time::advance(Duration::from_secs(2)).await;
    settle().await;
    assert!(silent.is_closed(), "still open after the silence timeout");

    let (pinged, _pinger) = mux(true).await;
    for _ in 0..20 {
        tokio::time::advance(Duration::from_secs(
            goat2_contracts::limits::PING_INTERVAL_SECS,
        ))
        .await;
        settle().await;
    }
    assert!(!pinged.is_closed(), "a pinged stream was closed");
}

#[tokio::test]
async fn primary_candidate_commit_fences_old_relay_telemetry() {
    let url = "https://primary.example.invalid";
    let f = direct_fixture("device-a", PenPath::Relay(Some(url.into())));
    let mut candidate = f
        .source
        .open_primary_relay(
            (goat2_contracts::Epoch::new("e"), 5),
            "https://pen-relay.example.invalid".into(),
        )
        .await
        .unwrap();
    assert!(f.source.commit_upgrade(&mut candidate));
    f.pen.on_link_disconnected(A, f.link_gen, f.relayed_gen);
    f.pen.on_link_path(
        A,
        f.link_gen,
        f.relayed_gen,
        &PenPath::Relay(Some("https://fallback.example.invalid".into())),
    );
    assert!(f.pen.is_member_connected(A));
    assert_eq!(
        f.pen.relay_counters_for_node(A).active_relay_url.as_deref(),
        Some(url)
    );
    f.pen.stop();
}

/// Review P1 (usage fleet ledgers): a ledger cached from an earlier /mesh/usage read is served only while the
/// machine is still the same enabled, bound member with no identity alert. Disabling it, an identity alert or a
/// rejoin (new member incarnation) refuses the cached ledger exactly as an uncached read refuses the machine.
#[tokio::test]
async fn cached_peer_usage_is_refused_once_the_machine_is_disabled_flagged_or_rejoined() {
    fn usage(device: &str) -> PeerHostUsage {
        let aggregate = serde_json::json!({
            "eventCount": 0, "inputTokens": 0, "cacheReadTokens": 0, "cacheWriteTokens": 0, "outputTokens": 0,
            "reasoningTokens": 0, "totalTokens": 0, "cacheHitRate": 0.0, "estimatedCostUsd": 0.0,
            "effectiveCostUsd": 0.0, "pricedEventCount": 0, "unpricedEventCount": 0
        });
        let bucket = |window: &str| {
            serde_json::json!({
                "window": window, "totals": aggregate, "byProvider": [], "byModel": [], "byDay": [], "bySession": []
            })
        };
        serde_json::from_value(serde_json::json!({
            "machine": {"nodeId": device, "name": "peer"},
            "collectedAt": "2026-12-11T00:00:00Z",
            "snapshot": {
                "generatedAt": "2026-12-11T00:00:00Z", "today": bucket("today"), "week7d": bucket("week7d"),
                "month30d": bucket("month30d"), "all": bucket("all")
            }
        }))
        .unwrap()
    }
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let alerts = Arc::new(IdentityAlerts::default());
    let pen = links(bindings, alerts.clone());
    pen.sync(&[member(A)]);

    // A fresh cached ledger of the current, enabled member answers without dialing.
    pen.seed_usage_cache_for_test(A, "device-a", usage("device-a"));
    assert!(
        pen.fetch_host_usage_cached(A, "device-a", false)
            .await
            .is_ok()
    );

    pen.set_machine_enabled("device-a", false).unwrap();
    assert!(
        matches!(
            pen.fetch_host_usage_cached(A, "device-a", false).await,
            Err(PeerStatusError::NotFound)
        ),
        "a disabled machine's cached ledger must not be served"
    );
    pen.set_machine_enabled("device-a", true).unwrap();

    pen.seed_usage_cache_for_test(A, "device-a", usage("device-a"));
    alerts.raise(
        A,
        "device-a",
        Refusal::DeviceHeld { holder: B.into() },
        None,
    );
    assert!(
        pen.fetch_host_usage_cached(A, "device-a", false)
            .await
            .is_err(),
        "a machine with an identity alert must not be served from cache"
    );
    alerts.clear(A);

    pen.seed_usage_cache_for_test(A, "device-a", usage("device-a"));
    pen.sync(&[]);
    pen.sync(&[member(A)]);
    assert!(
        pen.fetch_host_usage_cached(A, "device-a", false)
            .await
            .is_err(),
        "a rejoined member (new incarnation) must not be served the old incarnation's ledger"
    );
}

/// Morning QA #7: one /mesh/usage answer a peer could send (zero totals; only the shape matters here).
fn usage_payload(device: &str) -> String {
    let aggregate = serde_json::json!({
        "eventCount": 0, "inputTokens": 0, "cacheReadTokens": 0, "cacheWriteTokens": 0, "outputTokens": 0,
        "reasoningTokens": 0, "totalTokens": 0, "cacheHitRate": 0.0, "estimatedCostUsd": 0.0,
        "effectiveCostUsd": 0.0, "pricedEventCount": 0, "unpricedEventCount": 0
    });
    let bucket = |window: &str| {
        serde_json::json!({
            "window": window, "totals": aggregate, "byProvider": [], "byModel": [], "byDay": [], "bySession": []
        })
    };
    serde_json::json!({
        "machine": {"nodeId": device, "name": "peer"},
        "collectedAt": "2026-12-12T00:00:00Z",
        "snapshot": {
            "generatedAt": "2026-12-12T00:00:00Z", "today": bucket("today"), "week7d": bucket("week7d"),
            "month30d": bucket("month30d"), "all": bucket("all")
        }
    })
    .to_string()
}

/// Morning QA #7: a peer Pen already reports offline is not dialed for its usage ledger; its read fails at once
/// instead of holding a fleet slot until the per-peer timeout.
#[tokio::test]
async fn an_offline_peer_usage_read_fails_at_once_without_dialing() {
    struct CountingTransport(Arc<AtomicU64>);
    impl PeerTransport for CountingTransport {
        fn open(&self, _: ServiceTarget) -> TransportFuture {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::pending())
        }
    }
    let opened = Arc::new(AtomicU64::new(0));
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(CountingTransport(opened.clone())),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[SnapshotMember {
        node_id: A.into(),
        noise_pub: "x".into(),
        name: "Offline Peer".into(),
        online: false,
    }]);

    let single = tokio::time::timeout(
        Duration::from_secs(1),
        pen.fetch_host_usage_for_member(A, "device-a"),
    )
    .await
    .expect("an offline peer's read fails at once");
    assert!(
        matches!(&single, Err(PeerStatusError::Unreachable(why)) if why.contains("offline")),
        "{single:?}"
    );
    let fleet = tokio::time::timeout(
        Duration::from_secs(1),
        pen.fetch_fleet_usage("self", false, |_| {}),
    )
    .await
    .expect("a fleet read with an offline peer finishes at once");
    assert!(
        matches!(&fleet.answers[..], [(device, _, Err(PeerStatusError::Unreachable(_)))] if device == "device-a"),
        "{:?}",
        fleet.answers
    );
    assert_eq!(opened.load(Ordering::SeqCst), 0, "never dialed");
    pen.stop();
}

/// Morning QA #7: over the Pen 2 relay a cold peer takes seconds to dial and hello, then its first ledger scan
/// takes seconds more. Its answer must still land inside the per-peer read and the fleet budget, where the old
/// 6 s and 8 s bounds read it as "remote host usage request timed out".
#[tokio::test(start_paused = true)]
async fn a_relayed_cold_peer_is_read_within_the_per_peer_and_fleet_budgets() {
    const RELAY_DIAL: Duration = Duration::from_secs(3);
    const COLD_SCAN: Duration = Duration::from_secs(8);
    struct SlowRelayPeer;
    impl PeerTransport for SlowRelayPeer {
        fn open(&self, _: ServiceTarget) -> TransportFuture {
            Box::pin(async move {
                // discipline-allow: test-fixed-sleep paused clock: simulated relay dial latency, no real wait
                tokio::time::sleep(RELAY_DIAL).await;
                let (client_io, server_io) = tokio::io::duplex(64 * 1024);
                tokio::spawn(async move {
                    let Ok(mut ws) = tokio_tungstenite::accept_async(server_io).await else {
                        return;
                    };
                    let mut h = hello("device-a");
                    h.hello.capabilities = vec!["usage".into()];
                    let frame = HostFrame::MeshHello {
                        hello: h.hello,
                        machine: h.machine,
                    };
                    let _ = ws
                        .send(Message::Text(serde_json::to_string(&frame).unwrap().into()))
                        .await;
                    // discipline-allow: test-fixed-sleep paused clock: simulated cold first scan, no real wait
                    tokio::time::sleep(COLD_SCAN).await;
                    let _ = ws
                        .send(Message::Text(usage_payload("device-a").into()))
                        .await;
                    let _ = ws.close(None).await;
                });
                Ok(Box::pin(client_io) as PeerIo)
            })
        }
    }
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(SlowRelayPeer),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);

    let started = tokio::time::Instant::now();
    let single = pen.fetch_host_usage_for_member(A, "device-a").await;
    assert!(single.is_ok(), "single-machine read: {single:?}");
    assert!(started.elapsed() >= RELAY_DIAL + COLD_SCAN);

    let fleet = pen.fetch_fleet_usage("self", false, |_| {}).await;
    assert!(
        matches!(&fleet.answers[..], [(device, _, Ok(_))] if device == "device-a"),
        "fleet read: {:?}",
        fleet.answers
    );
    pen.stop();
}

#[tokio::test]
async fn pen_hub_state_tracks_local_pending_bound_and_revoked_founder() {
    let bindings = Arc::new(Bindings::in_memory());
    let alerts = Arc::new(IdentityAlerts::default());
    let pen = PenLinks::with_transport(
        Arc::new(NeverConnectTransport),
        "self-node".into(),
        RemoteLinks::new(),
        bindings.clone(),
        alerts.clone(),
        None,
    );

    // 1. No founder configured -> Unknown.
    assert_eq!(pen.pen_hub_state(), PenHubState::Unknown);

    // 2. Founder matches self_id -> LocalHub.
    pen.set_founder_node_id(Some("self-node".into()));
    assert_eq!(pen.pen_hub_state(), PenHubState::LocalHub);

    // 3. Remote founder active in snapshot but not yet bound -> RemoteHubPendingBinding.
    pen.set_founder_node_id(Some(A.into()));
    pen.sync(&[member(A)]);
    assert_eq!(
        pen.pen_hub_state(),
        PenHubState::RemoteHubPendingBinding {
            pen_node_id: A.into(),
        }
    );

    // 4. Once TOFU-bound -> RemoteHubBound with exact device_id.
    bindings.check_and_bind("hub-device-1", A, T).unwrap();
    assert_eq!(
        pen.pen_hub_state(),
        PenHubState::RemoteHubBound {
            pen_node_id: A.into(),
            device_id: "hub-device-1".into(),
        }
    );
    assert_eq!(
        pen.remote_pen_hub_device_id().as_deref(),
        Some("hub-device-1")
    );

    // 5. If founder leaves/is revoked from mesh snapshot -> Unknown (allows deterministic fallback).
    pen.sync(&[member(B)]);
    assert_eq!(pen.pen_hub_state(), PenHubState::Unknown);
    pen.stop();
}

#[tokio::test]
async fn sync_memory_all_records_offline_and_dial_errors_without_swallowing() {
    struct FailingDialTransport;
    impl PeerTransport for FailingDialTransport {
        fn open(&self, _: ServiceTarget) -> TransportFuture {
            Box::pin(async { Err(LinkError::Refused) })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let memory =
        crate::memory::MemoryService::open(dir.path().to_path_buf(), "local-device", true, true)
            .unwrap();

    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("peer-offline", A, T).unwrap();
    bindings.check_and_bind("peer-dial-err", B, T).unwrap();

    let access = crate::ws::peer::PeerAccess::new("self-node");
    access.set_members([A.to_owned(), B.to_owned()].into_iter().collect());
    access.set_member_role(A, crate::ws::peer::PeerRole::Peer);
    access.set_member_role(B, crate::ws::peer::PeerRole::Peer);

    let pen = PenLinks::with_transport(
        Arc::new(FailingDialTransport),
        "self-node".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.set_peer_access(access);
    let mut offline_member = member(A);
    offline_member.online = false;
    let mut online_member = member(B);
    online_member.online = true;
    pen.sync(&[offline_member, online_member]);

    let outcomes = pen
        .sync_memory_all(&memory, &crate::memory::sync::SyncRound::automatic())
        .await;
    assert_eq!(outcomes.len(), 2);

    let status = memory.refresh_status_now().await.unwrap();
    let offline_peer = status
        .sync
        .peers
        .iter()
        .find(|p| p.device_id == "peer-offline")
        .expect("offline peer must be recorded in sync.peers");
    assert_eq!(
        offline_peer.state,
        goat2_contracts::MemorySyncPeerState::Idle
    );
    assert_eq!(offline_peer.last_error.as_deref(), Some("peer is offline"));

    let error_peer = status
        .sync
        .peers
        .iter()
        .find(|p| p.device_id == "peer-dial-err")
        .expect("dial error peer must be recorded in sync.peers");
    assert_eq!(
        error_peer.state,
        goat2_contracts::MemorySyncPeerState::Error
    );
    assert!(
        error_peer
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("refused the connection")),
        "expected dial error recorded on peer, got {:?}",
        error_peer.last_error
    );

    pen.stop();
    memory.shutdown();
}

#[tokio::test]
async fn sync_memory_peer_distinguishes_remote_disabled_from_unauthorized_403() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct Http403Transport;
    impl PeerTransport for Http403Transport {
        fn open(&self, target: ServiceTarget) -> TransportFuture {
            Box::pin(async move {
                let (client_io, mut server_io) = tokio::io::duplex(4096);
                let is_disabled = target.node_id == A;
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = server_io.read(&mut buf).await;
                    let resp = if is_disabled {
                        "HTTP/1.1 403 Forbidden\r\nx-goat2-memory-sync-reason: disabled\r\ncontent-length: 20\r\n\r\nmemory_sync_disabled"
                    } else {
                        "HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n"
                    };
                    let _ = server_io.write_all(resp.as_bytes()).await;
                    let _ = server_io.shutdown().await;
                });
                Ok(crate::ws::peer::peer_io(Vec::new(), client_io))
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let memory =
        crate::memory::MemoryService::open(dir.path().to_path_buf(), "local-device", true, true)
            .unwrap();

    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("peer-disabled", A, T).unwrap();
    bindings.check_and_bind("peer-forbidden", B, T).unwrap();

    let access = crate::ws::peer::PeerAccess::new("self-node");
    access.set_members([A.to_owned(), B.to_owned()].into_iter().collect());
    access.set_member_role(A, crate::ws::peer::PeerRole::Peer);
    access.set_member_role(B, crate::ws::peer::PeerRole::Peer);

    let pen = PenLinks::with_transport(
        Arc::new(Http403Transport),
        "self-node".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.set_peer_access(access);
    let mut disabled_member = member(A);
    disabled_member.online = true;
    let mut forbidden_member = member(B);
    forbidden_member.online = true;
    pen.sync(&[disabled_member, forbidden_member]);

    let outcomes = pen
        .sync_memory_all(&memory, &crate::memory::sync::SyncRound::automatic())
        .await;
    assert_eq!(outcomes.len(), 2);

    let status = memory.refresh_status_now().await.unwrap();
    let disabled_peer = status
        .sync
        .peers
        .iter()
        .find(|p| p.device_id == "peer-disabled")
        .expect("disabled peer recorded");
    assert_eq!(
        disabled_peer.state,
        goat2_contracts::MemorySyncPeerState::Disabled
    );
    assert_eq!(
        disabled_peer.last_error.as_deref(),
        Some("Remote machine has Memory Sync disabled")
    );

    let forbidden_peer = status
        .sync
        .peers
        .iter()
        .find(|p| p.device_id == "peer-forbidden")
        .expect("forbidden peer recorded");
    assert_eq!(
        forbidden_peer.state,
        goat2_contracts::MemorySyncPeerState::Error
    );
    assert!(
        forbidden_peer
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("HTTP 403")),
        "expected HTTP 403 error, got {:?}",
        forbidden_peer.last_error
    );

    pen.stop();
    memory.shutdown();
}

/// Audit #9 P0-1: a permanently refused hello (`DeviceHeld`) must notify & warn only on state
/// transitions (not every identical retry), back off exponentially up to 1 h, ignore unrelated
/// binding changes, and wake immediately when the conflicting binding changes.
#[tokio::test(start_paused = true)]
async fn refused_hello_notifies_only_on_transition_backs_off_and_wakes_on_relevant_binding_change()
{
    struct CountingHelloTransport {
        device: String,
        opens: AtomicU64,
    }
    impl PeerTransport for CountingHelloTransport {
        fn open(&self, _target: ServiceTarget) -> TransportFuture {
            self.opens.fetch_add(1, Ordering::SeqCst);
            let device = self.device.clone();
            Box::pin(async move {
                let (client_io, server_io) = tokio::io::duplex(16 * 1024);
                tokio::spawn(async move {
                    let Ok(mut ws) = tokio_tungstenite::accept_async(server_io).await else {
                        return;
                    };
                    let h = hello(&device);
                    let frame = HostFrame::MeshHello {
                        hello: h.hello,
                        machine: h.machine,
                    };
                    let _ = ws
                        .send(Message::Text(serde_json::to_string(&frame).unwrap().into()))
                        .await;
                });
                Ok(Box::pin(client_io) as PeerIo)
            })
        }
    }

    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-x", A, T).unwrap();
    let alerts = Arc::new(IdentityAlerts::default());
    let changes = Arc::new(AtomicU64::new(0));
    let changes_hook = Arc::clone(&changes);
    let transport = Arc::new(CountingHelloTransport {
        device: "device-x".into(),
        opens: AtomicU64::new(0),
    });

    let pen = PenLinks::with_transport(
        transport.clone(),
        "self".into(),
        RemoteLinks::new(),
        Arc::clone(&bindings),
        Arc::clone(&alerts),
        Some(Arc::new(move || {
            changes_hook.fetch_add(1, Ordering::SeqCst);
        })),
    );
    pen.sync(&[member(A), member(B)]);

    // Wait for the initial refusal of node B claiming device-x (already held by A).
    // discipline-allow: test-fixed-sleep start_paused virtual clock; no real wall time
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(alerts.claimed(B).as_deref(), Some("device-x"));
    let opens_after_first = transport.opens.load(Ordering::SeqCst);
    let changes_after_first = changes.load(Ordering::SeqCst);
    assert!(opens_after_first >= 1, "initial probe must run");
    assert!(
        changes_after_first >= 1,
        "initial refusal transition must notify"
    );

    // Over 2 hours of identical refusals:
    // - Exponential backoff (60s -> 120s -> 240s -> 480s -> 960s -> 1920s -> 3600s) means far
    //   fewer than the old 120 retries (1/min): at most 10 total opens in 2 hours.
    // - State did not change, so `on_change` must NOT fire on identical retries!
    // discipline-allow: test-fixed-sleep start_paused virtual clock; no real wall time
    tokio::time::sleep(Duration::from_secs(2 * 60 * 60)).await;
    let extra_opens = transport.opens.load(Ordering::SeqCst) - opens_after_first;
    let extra_changes = changes.load(Ordering::SeqCst) - changes_after_first;
    assert!(
        extra_opens <= 10,
        "expected exponential backoff to 1 h (<= 10 opens in 2 h), got {extra_opens}"
    );
    assert_eq!(
        extra_changes, 0,
        "identical repeated refusals must not fire notify_change(), got {extra_changes}"
    );

    // An unrelated peer binding must NOT wake node B out of its 1 h refusal backoff.
    let opens_before_unrelated = transport.opens.load(Ordering::SeqCst);
    bindings
        .check_and_bind("device-unrelated", "cccccccccccccccccccccccccc", T)
        .unwrap();
    // discipline-allow: test-fixed-sleep start_paused virtual clock; no real wall time
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        transport.opens.load(Ordering::SeqCst) - opens_before_unrelated,
        0,
        "unrelated binding change must not wake a refused peer early"
    );

    // Forgetting the conflicting binding (`device-x`) IS relevant and must wake node B promptly.
    let opens_before_forget = transport.opens.load(Ordering::SeqCst);
    bindings.forget_device("device-x");
    // discipline-allow: test-fixed-sleep start_paused virtual clock; no real wall time
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(
        transport.opens.load(Ordering::SeqCst) > opens_before_forget,
        "forgetting the conflicting binding must wake the refused peer immediately"
    );

    pen.stop();
}
