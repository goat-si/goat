use super::*;
use goat2_mesh::pen::PenChannel;

// Slice 2a review r1 P1: with the switch not live the host sets no GOAT2_PEN_DIRECT (Pen keeps what the host
// inherited); when live, every spawn reads the current setting.
#[test]
fn the_spawn_environment_is_untouched_until_the_switch_is_live_and_read_at_every_spawn() {
    assert!(lan_spawn_env(None, PenChannel::Release).is_none());
    let dir = tempfile::tempdir().unwrap();
    let lan = crate::pen_lan::LanParts {
        switch: Arc::new(goat2_host_kit::lan_switch::LanSwitch::new(false)),
        settings: Arc::new(goat2_host_kit::settings::SettingsStore::open(dir.path())),
    };
    lan.settings
        .update(|s| s.lan_connections = Some(false))
        .unwrap();
    let env = lan_spawn_env(Some(lan.clone()), PenChannel::Dev).expect("live switch");
    assert_eq!(
        (env.0)(),
        vec![("GOAT2_DEV_PEN_DIRECT".to_owned(), "off".to_owned())]
    );
    lan.settings
        .update(|s| s.lan_connections = Some(true))
        .unwrap();
    assert_ne!(
        (env.0)()[0].1,
        "off",
        "the next spawn follows the changed setting"
    );
}

// Review r2 P1: a fresh install whose off cannot be stored (a frozen settings file) starts no Pen, which would
// listen now or after the next host run; once stored, or for an existing node, the start goes ahead.
#[test]
fn a_fresh_install_starts_pen_only_once_its_lan_setting_is_stored() {
    let parts = |frozen: bool| {
        let dir = tempfile::tempdir().unwrap();
        if frozen {
            std::fs::write(dir.path().join("settings.json"), r#"{"version":999}"#).unwrap();
        }
        let lan = crate::pen_lan::LanParts {
            switch: Arc::new(goat2_host_kit::lan_switch::LanSwitch::new(false)),
            settings: Arc::new(goat2_host_kit::settings::SettingsStore::open(dir.path())),
        };
        (dir, lan)
    };
    let (_frozen_dir, frozen) = parts(true);
    assert!(!fresh_install_settled(Some(&frozen), true));
    assert_eq!(frozen.settings.get().lan_connections, None);
    assert!(
        fresh_install_settled(Some(&frozen), false),
        "an existing node migrates as before"
    );
    let (_dir, ok) = parts(false);
    assert!(fresh_install_settled(Some(&ok), true));
    assert_eq!(ok.settings.get().lan_connections, Some(false));
    assert!(fresh_install_settled(None, true), "the switch is not live");
}

#[test]
fn phone_push_target_tracks_scratch_credentials() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use goat2_host_core::push::sign::{PushSigner, SeedSigner, node_id};
    let dir = tempfile::tempdir().unwrap();
    assert!(push_target(dir.path()).is_none());
    std::fs::write(
        dir.path().join("push-relay.json"),
        r#"{"baseUrl":"https://push.example"}"#,
    )
    .unwrap();
    assert!(push_target(dir.path()).is_none());
    let pen = pen_node(dir.path()).dir;
    std::fs::create_dir_all(&pen).unwrap();
    std::fs::write(
        pen.join("identity.json"),
        serde_json::json!({"signSeed": URL_SAFE_NO_PAD.encode([7; 32])}).to_string(),
    )
    .unwrap();
    let node = node_id(&SeedSigner::new(&[7; 32]).public_key());
    let claims = URL_SAFE_NO_PAD
        .encode(serde_json::json!({"nodeId": node, "accountId": "account"}).to_string());
    std::fs::write(pen.join("entitlement.token"), format!("e.{claims}.x")).unwrap();
    let target = push_target(dir.path()).unwrap();
    assert_eq!(target.base_url, "https://push.example");
    assert_eq!(target.account_id, "account");
}

#[test]
fn phone_push_target_defaults_without_push_relay_json_when_signed_in() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use goat2_host_core::push::sign::{PushSigner, SeedSigner, node_id};
    let dir = tempfile::tempdir().unwrap();
    let pen = pen_node(dir.path()).dir;
    std::fs::create_dir_all(&pen).unwrap();
    std::fs::write(
        pen.join("identity.json"),
        serde_json::json!({"signSeed": URL_SAFE_NO_PAD.encode([7; 32])}).to_string(),
    )
    .unwrap();
    let node = node_id(&SeedSigner::new(&[7; 32]).public_key());
    let claims = URL_SAFE_NO_PAD
        .encode(serde_json::json!({"nodeId": node, "accountId": "account"}).to_string());
    std::fs::write(pen.join("entitlement.token"), format!("e.{claims}.x")).unwrap();

    let target = push_target(dir.path())
        .expect("signed-in host without push-relay.json must derive default push relay");
    let expected = goat2_host_mesh::phones::allowed_relays(PenChannel::Release)
        .into_iter()
        .next()
        .expect("release channel must define primary dedicated relay");
    assert_eq!(target.base_url, expected);
    assert_eq!(target.account_id, "account");
}

#[test]
fn push_relay_default_respects_channels_opt_outs_and_runtime_guard() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use goat2_host_core::push::sign::{PushSigner, SeedSigner, node_id};

    let write_creds = |data_dir: &Path, acct: &str| {
        let pen = pen_node(data_dir).dir;
        std::fs::create_dir_all(&pen).unwrap();
        std::fs::write(
            pen.join("identity.json"),
            serde_json::json!({"signSeed": URL_SAFE_NO_PAD.encode([7; 32])}).to_string(),
        )
        .unwrap();
        let node = node_id(&SeedSigner::new(&[7; 32]).public_key());
        let claims = URL_SAFE_NO_PAD
            .encode(serde_json::json!({"nodeId": node, "accountId": acct}).to_string());
        std::fs::write(pen.join("entitlement.token"), format!("e.{claims}.x")).unwrap();
    };

    // 1. Fake-engine isolation (`allow_default = false`) stays None without explicit push-relay.json.
    let dir = tempfile::tempdir().unwrap();
    assert!(push_relay_for_server(dir.path(), false).is_none());

    // 2. Real host (`allow_default = true`) arms default relay before sign-in, refuses creds until
    //    signed in, and activates immediately upon sign-in without restarting Doorbell.
    let expected_release = goat2_host_mesh::phones::allowed_relays(PenChannel::Release)
        .into_iter()
        .next()
        .unwrap();
    let relay = push_relay_for_server(dir.path(), true).expect("real host arms default relay");
    assert_eq!(relay.cfg.base_url, expected_release);
    assert!(
        relay.creds.load().is_err(),
        "unsigned-in host must refuse credentials cleanly"
    );
    assert!(
        push_target(dir.path()).is_none(),
        "unsigned-in host must not advertise PhoneHello.push"
    );

    // Sign in while running -> GuardedPenCredentials and push_target succeed immediately.
    write_creds(dir.path(), "acct-live");
    assert_eq!(relay.creds.load().unwrap().account_id, "acct-live");
    assert_eq!(push_target(dir.path()).unwrap().base_url, expected_release);

    // 3. Runtime opt-outs immediately block GuardedPenCredentials and push_target (no leak).
    // 3a. push-relay.json enabled: false
    std::fs::write(dir.path().join("push-relay.json"), r#"{"enabled":false}"#).unwrap();
    assert!(relay.creds.load().is_err());
    assert!(push_target(dir.path()).is_none());
    assert!(push_relay_for_server(dir.path(), true).is_none());
    std::fs::remove_file(dir.path().join("push-relay.json")).unwrap();
    assert!(relay.creds.load().is_ok());

    // 3b. push-relay.json switches to another URL -> stale startup relay refuses credentials.
    std::fs::write(
        dir.path().join("push-relay.json"),
        r#"{"baseUrl":"https://other.example"}"#,
    )
    .unwrap();
    assert!(relay.creds.load().is_err());
    assert_eq!(
        push_target(dir.path()).unwrap().base_url,
        "https://other.example"
    );
    std::fs::remove_file(dir.path().join("push-relay.json")).unwrap();
    assert!(relay.creds.load().is_ok());

    // 3c. pen/config.json relaysOff: true
    let pen = pen_node(dir.path()).dir;
    std::fs::write(pen.join("config.json"), r#"{"relaysOff":true}"#).unwrap();
    assert!(relay.creds.load().is_err());
    assert!(push_target(dir.path()).is_none());

    // 3d. pen/config.json private-only relay
    std::fs::write(
        pen.join("config.json"),
        r#"{"relays":["https://private.corp.example"]}"#,
    )
    .unwrap();
    assert!(relay.creds.load().is_err());
    assert!(push_target(dir.path()).is_none());

    // 3e. pen/config.json allowlisted worker relay still maps to dedicated primary push relay.
    std::fs::write(
        pen.join("config.json"),
        r#"{"relays":["https://pen-relay.pos090001.workers.dev"]}"#,
    )
    .unwrap();
    assert!(relay.creds.load().is_ok());
    assert_eq!(push_target(dir.path()).unwrap().base_url, expected_release);

    // 3f. pen/down and pen/left markers block credentials and push_target.
    std::fs::write(pen.join("down"), "").unwrap();
    assert!(relay.creds.load().is_err());
    assert!(push_target(dir.path()).is_none());
    std::fs::remove_file(pen.join("down")).unwrap();

    std::fs::write(pen.join("left"), "").unwrap();
    assert!(relay.creds.load().is_err());
    assert!(push_target(dir.path()).is_none());
    std::fs::remove_file(pen.join("left")).unwrap();

    // 3g. OtherChannel mismatch blocks credentials and push_target.
    std::fs::write(pen.join("channel"), "dev\n").unwrap();
    assert!(relay.creds.load().is_err());
    assert!(push_target(dir.path()).is_none());
    std::fs::write(pen.join("channel"), "release\n").unwrap();
    assert!(relay.creds.load().is_ok());

    // 4. Dev channel (.goat2-dev) resolves Dev primary relay and rejects release channel record.
    let dev_parent = tempfile::tempdir().unwrap();
    let dev_dir = dev_parent.path().join(".goat2-dev");
    write_creds(&dev_dir, "acct-dev");
    let expected_dev = goat2_host_mesh::phones::allowed_relays(PenChannel::Dev)
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(push_target(&dev_dir).unwrap().base_url, expected_dev);
    std::fs::write(pen_node(&dev_dir).dir.join("channel"), "release\n").unwrap();
    assert!(push_target(&dev_dir).is_none());
}

#[test]
fn the_channel_and_node_come_from_the_data_folder() {
    assert_eq!(
        pen_channel(Path::new("/Users/u/.goat2-dev")),
        PenChannel::Dev
    );
    assert_eq!(
        pen_channel(Path::new("/Users/u/.goat2")),
        PenChannel::Release
    );
    assert_eq!(pen_channel(Path::new("/tmp/scratch")), PenChannel::Release);
    assert_eq!(pen_channel(Path::new("/tmp/x-dev")), PenChannel::Release);
    let dev = pen_node(Path::new("/Users/u/.goat2-dev"));
    assert_eq!(
        (dev.dir, dev.channel),
        (PathBuf::from("/Users/u/.goat2-dev/pen"), PenChannel::Dev)
    );
    // a scratch data folder (every test host) finds no node: nothing is registered anywhere
    let scratch = tempfile::tempdir().unwrap();
    assert!(pen_node(scratch.path()).check_channel().is_err());
}

/// What a fake node's watch connection number n sends: these lines, then it closes (true) or holds the line open.
#[cfg(unix)]
type WatchScript = fn(usize) -> (Vec<String>, bool);

/// A fake Pen node on a real control socket in a fresh data folder: its watch connections follow the script,
/// service.register is answered and held (service.clients answered); every event is reported. With outage set, the
/// first watch the script closes stays open until the host registered, then the control socket goes away for that
/// long and the watch closes: new connections (the watch opened again) fail meanwhile, the open registration stays.
#[cfg(unix)]
async fn fake_pen_with_outage(
    script: WatchScript,
    outage: Option<Duration>,
) -> (
    tempfile::TempDir,
    PathBuf,
    mpsc::UnboundedReceiver<&'static str>,
) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
    // a Unix socket path is short (SUN_LEN): the default temp folder on macOS is too deep, so this socket's folder
    // is under /tmp (the AGENTS.md exception for sockets); it goes with the TempDir
    let dir = tempfile::Builder::new()
        .prefix("rdpen")
        .tempdir_in("/tmp")
        .unwrap();
    let data = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(data.join("pen")).unwrap();
    std::fs::write(data.join("pen/channel"), "release\n").unwrap();
    let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();
    let (seen, events) = mpsc::unbounded_channel::<&'static str>();
    let watches = Arc::new(AtomicUsize::new(0));
    // an outage request carries the ack sent once the socket file is gone
    let (outage_tx, mut outage_rx) = mpsc::unbounded_channel::<tokio::sync::oneshot::Sender<()>>();
    let (registered_tx, registered_rx) = tokio::sync::watch::channel(false);
    let sock = data.join("pen/control.sock");
    tokio::spawn(async move {
        let mut listener = listener;
        loop {
            let (stream, _) = tokio::select! {
                accepted = listener.accept() => accepted.unwrap(),
                Some(gone) = outage_rx.recv() => {
                    let _ = std::fs::remove_file(&sock);
                    let _ = gone.send(());
                    if let Some(outage) = outage {
                        tokio::time::sleep(outage).await;
                    }
                    listener = tokio::net::UnixListener::bind(&sock).unwrap();
                    let _ = seen.send("socket_back");
                    continue;
                }
            };
            let (seen, watches, outage_tx) = (seen.clone(), watches.clone(), outage_tx.clone());
            let (registered_tx, mut registered_rx) = (registered_tx.clone(), registered_rx.clone());
            tokio::spawn(async move {
                let mut r = BufReader::new(stream);
                let mut line = String::new();
                r.read_line(&mut line).await.unwrap();
                let op: serde_json::Value = serde_json::from_str(&line).unwrap();
                if op["op"] == "watch.snapshot" {
                    let n = watches.fetch_add(1, Ordering::SeqCst);
                    let _ = seen.send("watch");
                    let (lines, close) = script(n);
                    // a reader that went away (the host reopened its watch) ends this connection
                    let sent = r.get_mut().write_all(lines.concat().as_bytes()).await;
                    if close && n == 0 && outage.is_some() && sent.is_ok() {
                        // the host registers on this watch's first snapshot; only then does the socket go away
                        tokio::time::timeout(
                            Duration::from_secs(10),
                            registered_rx.wait_for(|r| *r),
                        )
                        .await
                        .expect("the host registered")
                        .unwrap();
                        let (gone_tx, gone) = tokio::sync::oneshot::channel();
                        let _ = outage_tx.send(gone_tx);
                        let _ = gone.await;
                    }
                    if close || sent.is_err() {
                        return;
                    }
                    let mut rest = String::new();
                    while r.read_line(&mut rest).await.unwrap_or(0) > 0 {}
                } else if op["op"] == "service.register" {
                    let _ = seen.send("register");
                    let answer = serde_json::json!({"t": "registered", "id": "r1", "name": "goat2", "port": op["port"]});
                    r.get_mut()
                        .write_all(format!("{answer}\n").as_bytes())
                        .await
                        .unwrap();
                    let _ = registered_tx.send(true);
                    loop {
                        let mut next = String::new();
                        if r.read_line(&mut next).await.unwrap_or(0) == 0 {
                            let _ = seen.send("register_closed");
                            return;
                        }
                        let v: serde_json::Value = serde_json::from_str(&next).unwrap();
                        let answer = goat2_mesh::pen::taken_list_answer(&v);
                        r.get_mut()
                            .write_all(format!("{answer}\n").as_bytes())
                            .await
                            .unwrap();
                    }
                }
            });
        }
    });
    (dir, data, events)
}

/// One snapshot line: this node alone, with one relay (the phone list's node info shows which line was applied).
#[cfg(unix)]
fn snapshot_line(seq: u64, relay: &str) -> String {
    let me = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    serde_json::json!({"t": "snapshot", "gen": seq, "mesh": "mmmmmmmmmmmmmmmmmmmmmmmmmm", "self": me,
        "members": [{"nodeId": me, "noisePub": "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY", "name": "Me", "online": true}],
        "revoked": [], "relays": [{"url": relay, "uplink": "up"}]})
    .to_string()
        + "\n"
}

/// Runs the Pen service against the fake until the phone list shows relay, then checks the run's registration:
/// exactly one, never closed. Returns how many watches were opened.
#[cfg(unix)]
async fn run_until_applied(script: WatchScript, relay: &str) -> usize {
    run_until_applied_with_outage(script, None, relay).await
}

/// [run_until_applied] against [fake_pen_with_outage].
#[cfg(unix)]
async fn run_until_applied_with_outage(
    script: WatchScript,
    outage: Option<Duration>,
    relay: &str,
) -> usize {
    let (_dir, data, mut events) = fake_pen_with_outage(script, outage).await;
    let host = scratch_host(&data);
    let phones = Arc::new(crate::phones::Phones::in_memory());
    let mut mesh = scratch_mesh(&data, None);
    mesh.phones = phones.clone();
    let run = spawn(host, data.clone(), WsOptions::default(), mesh);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let relays = phones.node_for_test().map(|n| n.relays);
        if relays == Some(vec![relay.to_owned()]) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "not applied: {relays:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut got = Vec::new();
    while let Ok(e) = events.try_recv() {
        got.push(e);
    }
    run.abort();
    assert_eq!(
        got.iter().filter(|e| **e == "register").count(),
        1,
        "{got:?}"
    );
    assert!(!got.contains(&"register_closed"), "the run ended: {got:?}");
    got.iter().filter(|e| **e == "watch").count()
}

/// Lane D G1b: a watch that skips gens is opened again inside the run (one registration, never closed), and the
/// reopened watch's snapshot is applied.
#[cfg(unix)]
#[tokio::test]
async fn a_watch_that_skips_gens_is_opened_again_without_ending_the_run() {
    let watches = run_until_applied(
        |n| match n {
            0 => (
                vec![
                    snapshot_line(1, "https://first.example"),
                    snapshot_line(5, "https://first.example"),
                ],
                false,
            ),
            _ => (vec![snapshot_line(7, "https://second.example")], false),
        },
        "https://second.example",
    )
    .await;
    assert_eq!(watches, 2);
}

/// Lane D G1c: right as the host registers, the node publishes a burst of gens (200 members coming online). The run
/// keeps its one watch and applies the newest.
#[cfg(unix)]
#[tokio::test]
async fn a_burst_of_snapshots_at_registration_keeps_the_watch_and_the_run() {
    let watches = run_until_applied(
        |_| {
            let mut lines: Vec<String> = (1..40)
                .map(|g| snapshot_line(g, "https://early.example"))
                .collect();
            lines.push(snapshot_line(40, "https://newest.example"));
            (lines, false)
        },
        "https://newest.example",
    )
    .await;
    assert_eq!(watches, 1, "never reopened");
}

/// Secrets a machine passed on wait for the first snapshot, and are blocked and removed by the one that revokes it.
#[cfg(unix)]
#[tokio::test]
async fn a_snapshot_that_revokes_a_machine_blocks_what_it_passed_on() {
    use goat2_host_mesh::secret_intake::{BurnId, BurnSource, HostKeys, SecretIntake};
    const BAD_HUB: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    const GOOD_HUB: &str = "cccccccccccccccccccccccccc";
    fn with_member(line: &str, node_id: &str) -> String {
        let member = format!(r#""members":[{{"nodeId":"{node_id}","noisePub":"k","name":"Hub"}},"#);
        line.replace(r#""members":["#, &member)
    }
    let (_dir, data, _events) = fake_pen_with_outage(
        |n| match n {
            0 => {
                let line = snapshot_line(1, "https://first.example");
                (
                    vec![with_member(&with_member(&line, GOOD_HUB), BAD_HUB)],
                    true,
                )
            }
            _ => {
                let revoked = format!(r#""revoked":[{{"nodeId":"{BAD_HUB}","name":"Hub"}}]"#);
                let line = snapshot_line(9, "https://second.example");
                let line = with_member(&line, GOOD_HUB);
                (vec![line.replace(r#""revoked":[]"#, &revoked)], false)
            }
        },
        None,
    )
    .await;
    let mut mesh = scratch_mesh(&data, None);
    let phones = mesh.phones.clone();
    let intake = Arc::new(SecretIntake::open_in(
        &data,
        Box::new(HostKeys {
            pen_home: data.clone(),
            phones: phones.clone(),
        }),
    ));
    let now_ms = goat2_host_ports::thread_rules::now_ms();
    for node in [BAD_HUB, GOOD_HUB] {
        let id = BurnId {
            request_id: node,
            thread_id: "thr_1",
            target_node_id: "me",
            canonical_origin: None,
        };
        let source = BurnSource {
            device: "phone",
            key: "key",
            node: Some(node),
        };
        let ledger = intake.ledger().unwrap();
        ledger.check_and_burn(&id, node, &source, now_ms).unwrap();
        assert!(intake.check_scope(node, now_ms).is_err(), "no snapshot yet");
    }
    let (removed_tx, mut removed) = tokio::sync::mpsc::unbounded_channel();
    intake.set_remove_answer(Box::new(move |answer| {
        removed_tx.send(answer.request_id.clone()).is_ok()
    }));
    mesh.secret_intake = Some(intake.clone());
    let run = spawn(
        scratch_host(&data),
        data.clone(),
        WsOptions::default(),
        mesh,
    );
    let first = tokio::time::timeout(Duration::from_secs(20), removed.recv()).await;
    run.abort();
    assert_eq!(first.expect("the revoke arrived").as_deref(), Some(BAD_HUB));
    assert!(removed.try_recv().is_err(), "nothing else is removed");
    assert_eq!(intake.check_scope(GOOD_HUB, now_ms), Ok(()));
}

/// A node that closes the watch (it drops a watcher it finds behind) gets it opened again within the run.
#[cfg(unix)]
#[tokio::test]
async fn a_watch_the_node_closes_is_opened_again_without_ending_the_run() {
    let watches = run_until_applied(
        |n| match n {
            0 => (vec![snapshot_line(1, "https://first.example")], true),
            _ => (vec![snapshot_line(9, "https://second.example")], false),
        },
        "https://second.example",
    )
    .await;
    assert_eq!(watches, 2);
}

/// A watch the node closes while its control socket is gone for a moment (a reopen fails, Pen restarting its
/// listener) is tried again under the reopen floor; the run, its one registration and its links stay. One failed
/// open used to end the run and wait 30 s before registering again.
#[cfg(unix)]
#[tokio::test]
async fn a_watch_that_cannot_be_opened_again_at_once_keeps_the_run() {
    let watches = run_until_applied_with_outage(
        |n| match n {
            0 => (vec![snapshot_line(1, "https://first.example")], true),
            _ => (vec![snapshot_line(9, "https://second.example")], false),
        },
        Some(Duration::from_millis(1500)),
        "https://second.example",
    )
    .await;
    assert_eq!(watches, 2);
}

/// A watch opened again that connects but never sends a snapshot leaves the member list stale: the run ends after
/// SNAPSHOT_STALE_LIMIT and its registration closes (every stream it admitted closes with it), so a member removed
/// meanwhile keeps no access.
#[cfg(unix)]
#[tokio::test]
async fn a_member_list_that_stays_stale_ends_the_run() {
    let (_dir, data, mut events) = fake_pen_with_outage(
        |n| match n {
            0 => (vec![snapshot_line(1, "https://first.example")], true),
            _ => (Vec::new(), false),
        },
        None,
    )
    .await;
    let run = spawn(
        scratch_host(&data),
        data.clone(),
        WsOptions::default(),
        scratch_mesh(&data, None),
    );
    let started = tokio::time::Instant::now();
    let ended = tokio::time::timeout(SNAPSHOT_STALE_LIMIT + Duration::from_secs(10), async {
        while let Some(e) = events.recv().await {
            if e == "register_closed" {
                return true;
            }
        }
        false
    })
    .await;
    run.abort();
    assert_eq!(
        ended,
        Ok(true),
        "the run ended once its member list stayed stale"
    );
    assert!(
        started.elapsed() >= SNAPSHOT_STALE_LIMIT,
        "not before the limit: a reopen keeps the run"
    );
}

/// Perform the real 3-line Pen delivery proof over loopback TCP for the given canonical identity JSON `j`.
async fn prove_loopback(
    port: u16,
    channel: PenChannel,
    key: &ServiceKey,
    service: &str,
    j: &str,
) -> tokio::net::TcpStream {
    use hmac::{Hmac, Mac as _};
    use sha2::Sha256;
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let nd = [0x11u8; 32];
    let line1 = format!("PENSVC/1 {}\n", goat2_mesh::pen::encode_key32(&nd));
    stream.write_all(line1.as_bytes()).await.unwrap();

    let mut reader = BufReader::new(stream);
    let mut line2 = String::new();
    reader.read_line(&mut line2).await.unwrap();
    let mut parts = line2.trim_end_matches('\n').split(' ');
    let ng_str = parts.next().unwrap();
    let ng = goat2_mesh::pen::decode_key32(ng_str).unwrap();

    let mut mac = <Hmac<Sha256>>::new_from_slice(key.bytes()).unwrap();
    let label = format!("{}-svc/1 pen", channel.proto());
    mac.update(label.as_bytes());
    mac.update(&nd);
    mac.update(&ng);
    mac.update(j.as_bytes());
    let b: [u8; 32] = mac.finalize().into_bytes().into();
    let line3 = format!("{j} {}\n", goat2_mesh::pen::encode_key32(&b));
    let mut stream = reader.into_inner();
    let _ = service;
    stream.write_all(line3.as_bytes()).await.unwrap();
    stream
}

#[tokio::test]
async fn dispatch_delivery_routes_client_only_to_phones_and_drops_unlisted() {
    let dir = tempfile::tempdir().unwrap();
    let phone_id = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let phone_key = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
    let other_key = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";
    std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
    std::fs::write(
        dir.path().join("mesh/phones.json"),
        serde_json::to_vec(&serde_json::json!({
            "phones": [{
                "id": phone_id,
                "noisePub": phone_key,
                "name": "Pixel",
                "platform": "android",
                "pairedAt": "2026-12-01T00:00:00Z"
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let phones = Arc::new(crate::phones::Phones::load(dir.path()));

    let key = ServiceKey::random();
    let mesh = "mmmmmmmmmmmmmmmmmmmmmmmmmm";
    let self_id = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let member_id = "cccccccccccccccccccccccccc";
    let (_pin_tx, pin) = watch::channel(goat2_mesh::pen::DeliveryPin {
        channel: PenChannel::Release,
        key: key.clone(),
        name: SERVICE.into(),
        mesh: mesh.into(),
        self_id: self_id.into(),
    });
    let mut listener = listen_deliveries(pin).await.unwrap();
    let access = PeerAccess::new(self_id);
    access.set_members(
        [self_id.to_owned(), member_id.to_owned()]
            .into_iter()
            .collect(),
    );

    let temp_web = goat2_host_mesh::temp_web_sessions::TemporaryWebSessions::in_memory();
    let (pairings, mut pairing_rx) = mpsc::channel(4);
    let (phone_streams, mut phone_rx) = mpsc::channel(4);
    let (peers, mut peer_rx) = mpsc::channel(4);

    // 1. Listed phone -> routed to phone_streams only (never peers or pairings)
    let listed_j = format!(
        r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","client":{{"id":"{phone_id}","noisePub":"{phone_key}"}},"stream":"{SERVICE}"}}"#
    );
    let _s1 = prove_loopback(listener.port, PenChannel::Release, &key, SERVICE, &listed_j).await;
    let delivery = listener.deliveries.recv().await.unwrap();
    dispatch_delivery(
        delivery,
        &access,
        None,
        &phones,
        &temp_web,
        &pairings,
        &phone_streams,
        &peers,
    );
    let (_, client) = phone_rx
        .try_recv()
        .expect("listed client routed to phone_streams");
    assert!(matches!(
        client,
        PhoneDeliveryClient::Client(ref c) if c.id == phone_id
    ));
    assert!(peer_rx.try_recv().is_err(), "client must never enter peers");
    assert!(pairing_rx.try_recv().is_err());

    // 2. Unlisted phone (mismatched noisePub) -> dropped, enters neither phone_streams nor peers
    let bad_key_j = format!(
        r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","client":{{"id":"{phone_id}","noisePub":"{other_key}"}},"stream":"{SERVICE}"}}"#
    );
    let _s2 = prove_loopback(
        listener.port,
        PenChannel::Release,
        &key,
        SERVICE,
        &bad_key_j,
    )
    .await;
    let delivery = listener.deliveries.recv().await.unwrap();
    dispatch_delivery(
        delivery,
        &access,
        None,
        &phones,
        &temp_web,
        &pairings,
        &phone_streams,
        &peers,
    );
    assert!(phone_rx.try_recv().is_err(), "mismatched key refused");
    assert!(peer_rx.try_recv().is_err());

    // 3. Member delivery -> routed to peers only
    let member_j = format!(
        r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","caller":{{"nodeId":"{member_id}","signPub":"{phone_key}","noisePub":"{other_key}","name":"peer-1"}},"stream":"{SERVICE}"}}"#
    );
    let _s3 = prove_loopback(listener.port, PenChannel::Release, &key, SERVICE, &member_j).await;
    let delivery = listener.deliveries.recv().await.unwrap();
    dispatch_delivery(
        delivery,
        &access,
        None,
        &phones,
        &temp_web,
        &pairings,
        &phone_streams,
        &peers,
    );
    let (_, peer) = peer_rx.try_recv().expect("member routed to peers");
    assert_eq!(peer.node_id, member_id);
    assert!(phone_rx.try_recv().is_err());

    // 4. TemporaryWeb v2 delivery -> routed to phone_streams as TemporaryWeb, never peers
    let future_exp = u64::try_from(chrono::Utc::now().timestamp_millis() + 3_600_000).unwrap();
    let temp_j = format!(
        r#"{{"v":2,"mesh":"{mesh}","self":"{self_id}","tempWeb":{{"sessionId":"tws_0123456789abcdef","noisePub":"{other_key}","origin":"https://app.trygoat.ai","expiresAtMs":{future_exp},"idleTimeoutMs":1800000,"approverPhoneId":"{phone_id}"}},"stream":"{SERVICE}"}}"#
    );
    let _s4 = prove_loopback(listener.port, PenChannel::Release, &key, SERVICE, &temp_j).await;
    let delivery = listener.deliveries.recv().await.unwrap();
    dispatch_delivery(
        delivery,
        &access,
        None,
        &phones,
        &temp_web,
        &pairings,
        &phone_streams,
        &peers,
    );
    let (_, temp_client) = phone_rx
        .try_recv()
        .expect("tempWeb delivery routed to phone_streams");
    assert!(matches!(
        temp_client,
        PhoneDeliveryClient::TemporaryWeb(ref t) if t.session_id == "tws_0123456789abcdef"
    ));
    assert!(peer_rx.try_recv().is_err());
}

/// A machine that ran no GOAT is probed once a minute. A stream it opens to us resets that, unless the stream is
/// refused.
#[tokio::test]
async fn a_member_s_stream_makes_the_host_probe_that_machine_again() {
    use crate::pen_links::{Bindings, PeerTransport, PenLinks, TransportFuture};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct NoGoat(AtomicUsize);
    impl PeerTransport for NoGoat {
        fn open(&self, _: goat2_mesh::pen::ServiceTarget) -> TransportFuture {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(goat2_mesh::link::LinkError::Refused) })
        }
    }

    let (self_id, member) = ("bbbbbbbbbbbbbbbbbbbbbbbbbb", "cccccccccccccccccccccccccc");
    let mesh = "mmmmmmmmmmmmmmmmmmmmmmmmmm";
    let noise_pub = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";
    let key = ServiceKey::random();
    let (_pin_tx, pin) = watch::channel(goat2_mesh::pen::DeliveryPin {
        channel: PenChannel::Release,
        key: key.clone(),
        name: SERVICE.into(),
        mesh: mesh.into(),
        self_id: self_id.into(),
    });
    let mut listener = listen_deliveries(pin).await.unwrap();
    let mut streams = Vec::new();
    let mut deliveries = Vec::new();
    for _ in 0..2 {
        let caller = serde_json::json!({
            "nodeId": member, "signPub": noise_pub, "noisePub": noise_pub, "name": "peer",
        });
        let line = format!(
            r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","caller":{caller},"stream":"{SERVICE}"}}"#
        );
        let port = listener.port;
        streams.push(prove_loopback(port, PenChannel::Release, &key, SERVICE, &line).await);
        deliveries.push(listener.deliveries.recv().await.unwrap());
    }

    tokio::time::pause();
    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind("device-c", member, "2026-12-01T00:00:00Z")
        .unwrap();
    let probes = Arc::new(NoGoat(AtomicUsize::new(0)));
    let links = PenLinks::with_transport(
        probes.clone(),
        self_id.into(),
        crate::remote_links::RemoteLinks::new(),
        bindings,
        Arc::default(),
        None,
    );
    links.sync(&[goat2_mesh::pen::SnapshotMember {
        node_id: member.into(),
        noise_pub: noise_pub.into(),
        name: "peer".into(),
        online: true,
    }]);
    let _observer = links.acquire_observer();
    let during = async |secs: u64| {
        let before = probes.0.load(Ordering::SeqCst);
        // discipline-allow: test-fixed-sleep paused virtual clock; no real child or wall time
        tokio::time::sleep(Duration::from_secs(secs)).await;
        probes.0.load(Ordering::SeqCst) - before
    };
    during(600).await;

    let access = PeerAccess::new(self_id);
    let phones = crate::phones::Phones::in_memory();
    let temp_web = goat2_host_mesh::temp_web_sessions::TemporaryWebSessions::in_memory();
    let (pairings, _pairing_rx) = mpsc::channel(4);
    let (phone_streams, _phone_rx) = mpsc::channel(4);
    let (peers, mut peer_rx) = mpsc::channel(4);
    let admitted = [self_id.to_owned(), member.to_owned()];
    for (delivery, expected) in deliveries.into_iter().zip([0, 1]) {
        if expected == 1 {
            access.set_members(admitted.clone().into());
        }
        dispatch_delivery(
            delivery,
            &access,
            Some(&links),
            &phones,
            &temp_web,
            &pairings,
            &phone_streams,
            &peers,
        );
        assert_eq!(peer_rx.try_recv().is_ok(), expected == 1);
        assert_eq!(during(15).await, expected);
    }
    links.stop();
}

#[test]
fn close_phones_on_drop_closes_phone_gate() {
    let gate = PhoneGate::new();
    assert!(!gate.is_closed());
    {
        let _guard = ClosePhonesOnDrop(gate.clone());
        assert!(!gate.is_closed());
    }
    assert!(gate.is_closed());
}

/// Build a valid length-prefixed JSON wire frame carrying one `RaftRequest` (PreVote from
/// `sender_node_id`).
fn encode_prevote_frame(frame_id: u64, sender_node_id: u64) -> Vec<u8> {
    let req_val = serde_json::json!({
        "lineage": { "n": 1, "id": "" },
        "rpc": {
            "type": "preVote",
            "body": {
                "vote": {
                    "leader_id": { "term": 1, "node_id": sender_node_id },
                    "committed": false
                },
                "last_log_id": null,
                "leadership_transfer_from": null
            }
        }
    });
    let req: crate::control_plane::RaftRequest =
        serde_json::from_value(req_val).expect("valid RaftRequest");
    assert_eq!(req.sender(), sender_node_id);
    let body = serde_json::to_vec(&serde_json::json!({
        "id": frame_id,
        "req": req,
    }))
    .unwrap();
    let mut wire = (body.len() as u32).to_be_bytes().to_vec();
    wire.extend_from_slice(&body);
    wire
}

#[tokio::test]
async fn dispatch_raft_delivery_admits_verified_member_and_rejects_client_and_non_member() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let dir = tempfile::tempdir().unwrap();
    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::standalone(
            dir.path().to_path_buf(),
            "machine-1".into(),
        ),
    )
    .await
    .unwrap();
    cp.wait_for_leader(Duration::from_secs(10)).await.unwrap();

    let key = ServiceKey::random();
    let mesh = "mmmmmmmmmmmmmmmmmmmmmmmmmm";
    let self_id = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let member_id = "cccccccccccccccccccccccccc";
    let outsider_id = "dddddddddddddddddddddddddd";
    let phone_id = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let key_a = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
    let key_b = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";

    cp.peers().upsert_peer(crate::control_plane::PeerEndpoint {
        node_id: 2,
        machine_id: "machine-2".into(),
        pen_node_id: member_id.into(),
        noise_pub: None,
    });

    let (_pin_tx, pin) = watch::channel(goat2_mesh::pen::DeliveryPin {
        channel: PenChannel::Release,
        key: key.clone(),
        name: RAFT_SERVICE.into(),
        mesh: mesh.into(),
        self_id: self_id.into(),
    });
    let mut listener = listen_deliveries(pin).await.unwrap();
    let access = PeerAccess::new(self_id);
    access.set_members(
        [self_id.to_owned(), member_id.to_owned()]
            .into_iter()
            .collect(),
    );

    // 1. Phone client delivery on goat2-raft is always refused.
    let client_j = format!(
        r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","client":{{"id":"{phone_id}","noisePub":"{key_a}"}},"stream":"{RAFT_SERVICE}"}}"#
    );
    let _s1 = prove_loopback(
        listener.port,
        PenChannel::Release,
        &key,
        RAFT_SERVICE,
        &client_j,
    )
    .await;
    let delivery = listener.deliveries.recv().await.unwrap();
    assert!(
        !dispatch_raft_delivery(delivery, &access, &cp),
        "Client delivery must be refused on goat2-raft"
    );

    // 2. Non-member and self deliveries are refused.
    let outsider_j = format!(
        r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","caller":{{"nodeId":"{outsider_id}","signPub":"{key_a}","noisePub":"{key_b}","name":"outsider"}},"stream":"{RAFT_SERVICE}"}}"#
    );
    let _s2 = prove_loopback(
        listener.port,
        PenChannel::Release,
        &key,
        RAFT_SERVICE,
        &outsider_j,
    )
    .await;
    let delivery = listener.deliveries.recv().await.unwrap();
    assert!(
        !dispatch_raft_delivery(delivery, &access, &cp),
        "Non-member delivery must be refused on goat2-raft"
    );

    let self_j = format!(
        r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","caller":{{"nodeId":"{self_id}","signPub":"{key_a}","noisePub":"{key_b}","name":"self-host"}},"stream":"{RAFT_SERVICE}"}}"#
    );
    let _s3 = prove_loopback(
        listener.port,
        PenChannel::Release,
        &key,
        RAFT_SERVICE,
        &self_j,
    )
    .await;
    let delivery = listener.deliveries.recv().await.unwrap();
    assert!(
        !dispatch_raft_delivery(delivery, &access, &cp),
        "Self delivery must be refused on goat2-raft"
    );

    // 3. Inactive control plane fails closed even for a verified member.
    let member_j = format!(
        r#"{{"v":1,"mesh":"{mesh}","self":"{self_id}","caller":{{"nodeId":"{member_id}","signPub":"{key_a}","noisePub":"{key_b}","name":"peer-2"}},"stream":"{RAFT_SERVICE}"}}"#
    );
    let disabled_cp = crate::control_plane::ControlPlaneHandle::disabled();
    let _s4 = prove_loopback(
        listener.port,
        PenChannel::Release,
        &key,
        RAFT_SERVICE,
        &member_j,
    )
    .await;
    let delivery = listener.deliveries.recv().await.unwrap();
    assert!(
        !dispatch_raft_delivery(delivery, &access, &disabled_cp),
        "Disabled control plane must fail closed"
    );

    // 4. Verified member delivery roundtrips a real framed RaftRequest -> RaftResponse over Prefixed.
    let mut s5 = prove_loopback(
        listener.port,
        PenChannel::Release,
        &key,
        RAFT_SERVICE,
        &member_j,
    )
    .await;
    let frame_bytes = encode_prevote_frame(42, 2);
    s5.write_all(&frame_bytes).await.unwrap();
    s5.flush().await.unwrap();

    let delivery = listener.deliveries.recv().await.unwrap();
    assert!(
        dispatch_raft_delivery(delivery, &access, &cp),
        "Verified member delivery must be admitted"
    );

    let len = tokio::time::timeout(Duration::from_secs(5), s5.read_u32())
        .await
        .expect("reply length timeout")
        .expect("reply length read") as usize;
    let mut buf = vec![0u8; len];
    tokio::time::timeout(Duration::from_secs(5), s5.read_exact(&mut buf))
        .await
        .expect("reply body timeout")
        .expect("reply body read");
    let reply_json: serde_json::Value = serde_json::from_slice(&buf).unwrap();
    assert_eq!(reply_json["id"], 42);
    let res: crate::control_plane::RaftResponse =
        serde_json::from_value(reply_json["res"].clone()).expect("valid RaftResponse");
    assert!(
        matches!(res, crate::control_plane::RaftResponse::Reply(_)),
        "expected RaftResponse::Reply, got {res:?}"
    );

    drop(s5);
    cp.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn fake_pen_registers_goat2_raft_when_control_plane_is_active() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    let dir = tempfile::Builder::new()
        .prefix("rdpenraft")
        .tempdir_in("/tmp")
        .unwrap();
    let data = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(data.join("pen")).unwrap();
    std::fs::write(data.join("pen/channel"), "release\n").unwrap();
    let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();

    let (reg_tx, mut reg_rx) = mpsc::unbounded_channel::<String>();
    let fake_node = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let reg_tx = reg_tx.clone();
            tokio::spawn(async move {
                let mut r = BufReader::new(stream);
                let mut line = String::new();
                if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let op: serde_json::Value = serde_json::from_str(&line).unwrap();
                if op["op"] == "watch.snapshot" {
                    let snap = snapshot_line(1, "https://relay.example");
                    if r.get_mut().write_all(snap.as_bytes()).await.is_err() {
                        return;
                    }
                    let mut rest = String::new();
                    while r.read_line(&mut rest).await.unwrap_or(0) > 0 {}
                } else if op["op"] == "service.register" {
                    let name = op["name"].as_str().unwrap_or("").to_owned();
                    let _ = reg_tx.send(name.clone());
                    let answer = serde_json::json!({
                        "t": "registered",
                        "id": format!("reg-{name}"),
                        "name": name,
                        "port": op["port"],
                    });
                    if r.get_mut()
                        .write_all(format!("{answer}\n").as_bytes())
                        .await
                        .is_err()
                    {
                        return;
                    }
                    loop {
                        let mut next = String::new();
                        if r.read_line(&mut next).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let v: serde_json::Value = serde_json::from_str(&next).unwrap();
                        let answer = goat2_mesh::pen::taken_list_answer(&v);
                        if r.get_mut()
                            .write_all(format!("{answer}\n").as_bytes())
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            });
        }
    });

    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::standalone(data.clone(), "machine-1".into()),
    )
    .await
    .unwrap();
    cp.wait_for_leader(Duration::from_secs(10)).await.unwrap();

    let host = scratch_host(&data);
    let mut mesh = scratch_mesh(&data, None);
    mesh.control_plane = Some(cp.clone());

    let run = spawn(host, data.clone(), WsOptions::default(), mesh);
    let mut seen = BTreeSet::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while seen.len() < 2 {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let name = tokio::time::timeout(remaining, reg_rx.recv())
            .await
            .expect("timed out waiting for Pen service registrations")
            .expect("fake Pen node closed");
        seen.insert(name);
    }

    assert!(seen.contains(SERVICE), "expected {SERVICE} in {seen:?}");
    assert!(
        seen.contains(RAFT_SERVICE),
        "expected {RAFT_SERVICE} in {seen:?}"
    );

    run.abort();
    fake_node.abort();
    cp.shutdown().await;
}

#[test]
fn spawn_supervisor_returns_none_for_uninitialized_and_left_mesh_dirs() {
    // 1. A scratch data directory without `<data_dir>/pen` is a fresh install: it is supervised (the managed
    //    goat2-pen makes the node), see a_fresh_install_starts_its_managed_pen_with_lan_off.
    let scratch = tempfile::tempdir().unwrap();
    assert!(should_supervise(&pen_node(scratch.path())));

    // 2. Initialized node that has left its mesh (`pen/left` present) never spawns a supervisor.
    let left = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(left.path().join("pen")).unwrap();
    std::fs::write(left.path().join("pen/channel"), "release\n").unwrap();
    std::fs::write(left.path().join("pen/left"), "").unwrap();
    assert!(spawn_supervisor(left.path()).is_none());

    // 3. Mismatched channel record (`dev` in a release data dir) never spawns a supervisor.
    let wrong_channel = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(wrong_channel.path().join("pen")).unwrap();
    std::fs::write(wrong_channel.path().join("pen/channel"), "dev\n").unwrap();
    assert!(spawn_supervisor(wrong_channel.path()).is_none());

    // 4. Initialized node marked down (`pen/down` present) never spawns a supervisor.
    let down = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(down.path().join("pen")).unwrap();
    std::fs::write(down.path().join("pen/channel"), "release\n").unwrap();
    std::fs::write(down.path().join("pen/down"), "").unwrap();
    assert!(spawn_supervisor(down.path()).is_none());
}

fn scratch_mesh(data: &Path, lan: Option<crate::pen_lan::LanParts>) -> MeshParts {
    MeshParts {
        links: crate::remote_links::RemoteLinks::new(),
        bindings: Arc::new(crate::pen_links::Bindings::load(data)),
        alerts: Arc::new(Default::default()),
        current: Arc::new(std::sync::Mutex::new(None)),
        phones: Arc::new(crate::phones::Phones::in_memory()),
        secret_intake: None,
        on_change: None,
        lan,
        control_plane: None,
        drain_registry: None,
        local_device_id: None,
        raft_reconnect_policy: RaftReconnectPolicy::default(),
        speech: None,
        devices: None,
        diagnostics: None,
    }
}

fn scratch_host(data: &Path) -> Arc<dyn WsHost> {
    let (store, _) = crate::store::LaneAStore::open_unsynced(data).unwrap();
    Arc::new(
        crate::core::Host::open(
            crate::core::HostOptions::new(data.to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(data).unwrap(),
        )
        .unwrap(),
    )
}

// P0 fresh install (the sign-in catch-22): on a new machine (no <data>/pen at all) the host starts its managed
// goat2-pen at once, with this node's folder and connections on this network stored and passed off, so the
// control socket the account routes need comes up. The fake child stands in for goat2-pen: it records what it was
// started with and claims the folder like Pen's state.OpenDir.
#[cfg(unix)]
#[tokio::test]
async fn a_fresh_install_starts_its_managed_pen_with_lan_off() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let proof = root.path().join("started");
    let script = format!(
        "mkdir -p \"$GOAT2_PEN_HOME\" && echo release > \"$GOAT2_PEN_HOME/channel\" && \
         printf '%s\\n%s\\n%s\\n' \"$$\" \"$GOAT2_PEN_HOME\" \"$GOAT2_PEN_DIRECT\" > '{p}.tmp' && \
         mv '{p}.tmp' '{p}'; trap 'exit 0' TERM INT; while true; do sleep 1; done",
        p = proof.display()
    );
    let lan = crate::pen_lan::LanParts {
        switch: Arc::new(goat2_host_kit::lan_switch::LanSwitch::new(false)),
        settings: Arc::new(goat2_host_kit::settings::SettingsStore::open(&data)),
    };
    assert_eq!(lan.settings.get().lan_connections, None);
    let pen = ManagedPen {
        config: Box::new(move |dir: &Path| {
            let mut cfg = crate::pen_supervisor::SupervisorConfig::for_data_dir(
                dir,
                PathBuf::from("/bin/sh"),
            );
            cfg.extra_args = vec!["-c".into(), script.clone()];
            cfg.graceful_stop_timeout = Duration::from_secs(2);
            Some(cfg)
        }),
        spawner: Some(Arc::new(crate::pen_supervisor::RealProcessSpawner::raw())),
    };
    let handle = spawn_managed_with(
        scratch_host(&data),
        data.clone(),
        WsOptions::default(),
        scratch_mesh(&data, Some(lan.clone())),
        pen,
    );

    // Bounded wait for the child to prove it started.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !proof.is_file() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a fresh install did not start its managed goat2-pen"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let started = std::fs::read_to_string(&proof).unwrap();
    let lines: Vec<&str> = started.lines().collect();
    assert_eq!(lines[1], data.join("pen").display().to_string());
    assert_eq!(
        lines[2], "off",
        "the first Pen of a fresh install never listens on the LAN"
    );
    assert_eq!(lan.settings.get().lan_connections, Some(false));
    assert_eq!(pen_node(&data).check_channel(), Ok(()));

    // Host shutdown stops and reaps the child.
    let pid: u32 = lines[0].parse().unwrap();
    handle.abort();
    let _ = handle.await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while crate::server::process_gone(pid) != Some(true) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the managed goat2-pen outlived the host"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

// #4766: host shutdown signals the managed-Pen task, which stops goat2-pen with SIGTERM and its grace and reaps it
// before the task ends (an abort dropped the supervisor and returned while goat2-pen still ran, so the process
// exited before the grace). The fake child takes its time on TERM and records that it got it; it writes its pid
// only once its TERM trap is in place.
#[cfg(unix)]
#[tokio::test]
async fn the_stop_signal_ends_the_managed_pen_with_sigterm_before_the_task_ends() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir_all(data.join("pen")).unwrap();
    std::fs::write(data.join("pen/channel"), "release\n").unwrap();
    let proof = root.path().join("started");
    let termed = root.path().join("termed");
    let script = format!(
        "trap 'sleep 1; : > \"{t}\"; exit 0' TERM; \
         printf '%s\\n' \"$$\" > '{p}.tmp' && mv '{p}.tmp' '{p}'; while true; do sleep 1; done",
        p = proof.display(),
        t = termed.display()
    );
    let pen = ManagedPen {
        config: Box::new(move |dir: &Path| {
            let mut cfg = crate::pen_supervisor::SupervisorConfig::for_data_dir(
                dir,
                PathBuf::from("/bin/sh"),
            );
            cfg.extra_args = vec!["-c".into(), script.clone()];
            cfg.graceful_stop_timeout = Duration::from_secs(5);
            Some(cfg)
        }),
        spawner: Some(Arc::new(crate::pen_supervisor::RealProcessSpawner::raw())),
    };
    let (stop, stopping) = watch::channel(false);
    let handle = spawn_managed_until(
        scratch_host(&data),
        data.clone(),
        WsOptions::default(),
        scratch_mesh(&data, None),
        pen,
        stopping,
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !proof.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the managed goat2-pen never started"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let pid: u32 = std::fs::read_to_string(&proof)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(15), handle)
        .await
        .expect("the managed Pen task did not end")
        .unwrap();
    assert!(
        termed.exists(),
        "goat2-pen did not get its SIGTERM grace before the task ended"
    );
    assert_eq!(crate::server::process_gone(pid), Some(true));
}

/// Phase 4b, through production's lookup, supervisor and service task, in a process of its own (the implementation is
/// one per process): a goat2-pen-rust that keeps exiting gives way to goat2-pen, which then runs; forced by
/// GOAT_PEN_IMPL=rust it never does.
#[cfg(unix)]
#[test]
fn a_failing_default_rust_pen_gives_way_to_a_running_go_pen_unless_forced() {
    for (child, forced) in [
        ("failing_rust_falls_back_child", None),
        ("forced_rust_fails_closed_child", Some("rust")),
    ] {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(root.path().join("data/pen")).unwrap();
        std::fs::write(root.path().join("data/pen/channel"), "release\n").unwrap();
        let log = root.path().display();
        for (name, body) in [
            (
                "goat2-pen-rust",
                format!("echo x >> '{log}/rust-starts'; echo 'pen: broken build' >&2; exit 1"),
            ),
            (
                "goat2-pen",
                format!(
                    "trap 'exit 0' TERM INT; echo $$ > '{log}/go.tmp' && /bin/mv '{log}/go.tmp' '{log}/go-pid'; while true; do /bin/sleep 1; done"
                ),
            ),
        ] {
            let path = bin.join(name);
            let script = format!("#!/bin/sh\n[ \"$1\" = up ] || exit 2\n{body}\n");
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "--ignored", "--nocapture"])
            .arg(format!("pen_service::tests::{child}"))
            .env_clear()
            .env("PATH", &bin)
            .env("HOME", root.path())
            .env("PEN_FALLBACK_ROOT", root.path());
        // empty counts as unset; without it the testkit would pick Go for this process
        cmd.env("GOAT_PEN_IMPL", forced.unwrap_or(""));
        let out = cmd.output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[cfg(unix)]
async fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what}: {:?}",
            goat2_mesh::pen::impl_status()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Starts the managed Pen as the host does and answers its folder, its task and the stop signal.
#[cfg(unix)]
fn start_production_pen() -> (PathBuf, tokio::task::JoinHandle<()>, watch::Sender<bool>) {
    let root =
        PathBuf::from(std::env::var_os("PEN_FALLBACK_ROOT").expect("run by its parent test"));
    let data = root.join("data");
    goat2_host_mesh::pen_node::init_from_settings(&data);
    let (stop, stopping) = watch::channel(false);
    let mut mesh = scratch_mesh(&data, None);
    mesh.diagnostics =
        Some(crate::diagnostics::HostDiagnostics::open(data.clone(), "test".into()).unwrap());
    let task = spawn_managed_until(
        scratch_host(&data),
        data,
        WsOptions::default(),
        mesh,
        // production's lookup and spawner without its GOAT2_MANAGED_PEN check: this test binary turns that off so no
        // test starts the machine's own goat2-pen, and only the scratch folder's executables are on PATH here
        ManagedPen {
            config: Box::new(|dir: &Path| {
                let binary = crate::pen_links::pen_binary(pen_channel(dir))?;
                Some(crate::pen_supervisor::SupervisorConfig::for_data_dir(
                    dir, binary,
                ))
            }),
            spawner: None,
        },
        stopping,
    );
    (root, task, stop)
}

#[cfg(unix)]
fn rust_starts(root: &Path) -> usize {
    std::fs::read_to_string(root.join("rust-starts")).map_or(0, |s| s.lines().count())
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "run by a_failing_default_rust_pen_gives_way_to_a_running_go_pen_unless_forced"]
async fn failing_rust_falls_back_child() {
    let (root, task, stop) = start_production_pen();
    let go = root.join("go-pid");
    wait_until("Go never ran", || go.exists()).await;
    let bound = goat2_host_mesh::pen_supervisor::MAX_RUST_START_FAILURES as usize;
    assert_eq!(rust_starts(&root), bound);
    let status = goat2_mesh::pen::impl_status();
    assert_eq!(status.active, goat2_contracts::PenImplChoice::Go);
    assert_eq!(
        status.fallback_reason,
        Some(goat2_contracts::PenImplFallbackReason::StartFailed)
    );
    let detail = status.fallback_detail.unwrap();
    assert!(detail.contains("pen: broken build"), "{detail}");
    let pid: u32 = std::fs::read_to_string(&go)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    stop.send(true).unwrap();
    task.await.unwrap();
    assert_eq!(crate::server::process_gone(pid), Some(true));
    assert_eq!(rust_starts(&root), bound, "Rust was not tried again");
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "run by a_failing_default_rust_pen_gives_way_to_a_running_go_pen_unless_forced"]
async fn forced_rust_fails_closed_child() {
    let (root, task, stop) = start_production_pen();
    let past = goat2_host_mesh::pen_supervisor::MAX_RUST_START_FAILURES as usize + 1;
    wait_until("Rust was not tried again", || rust_starts(&root) >= past).await;
    let status = goat2_mesh::pen::impl_status();
    assert_eq!(
        (status.active, status.fallback_reason, status.blocked),
        (
            goat2_contracts::PenImplChoice::Rust,
            None,
            Some(goat2_contracts::PenImplBlocked::NotRunning)
        )
    );
    assert!(!root.join("go-pid").exists(), "Go never starts");
    stop.send(true).unwrap();
    task.await.unwrap();
}

#[tokio::test]
async fn spawn_managed_runs_and_aborts_cleanly_in_scratch_dir() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_path_buf();
    let mesh = scratch_mesh(&data, None);
    // No goat2-pen binary here (a test never starts the machine's real one).
    let pen = ManagedPen {
        config: Box::new(|_: &Path| None),
        spawner: None,
    };
    let handle: tokio::task::JoinHandle<()> =
        spawn_managed_with(scratch_host(&data), data, WsOptions::default(), mesh, pen);
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!handle.is_finished());
    handle.abort();
    let _ = handle.await;
}

// Fresh install, review P2: the service loop found no node and waits RETRY; the managed Pen turning healthy (it
// made the node and its socket answers) wakes it, so the node's control socket is dialled at once. Paused clock:
// without the wake the dial would come only after RETRY.
#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn a_managed_pen_turning_healthy_wakes_the_service_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_path_buf();
    std::fs::create_dir_all(data.join("pen")).unwrap();
    let wake = Arc::new(tokio::sync::Notify::new());
    let mesh = scratch_mesh(&data, None);
    let run = spawn_woken(
        scratch_host(&data),
        data.clone(),
        WsOptions::default(),
        mesh,
        Some(wake.clone()),
        None,
    );
    let _run = AbortOnDrop(run);
    tokio::time::sleep(Duration::from_millis(10)).await;
    std::fs::write(data.join("pen/channel"), "release\n").unwrap();
    let listener = tokio::net::UnixListener::bind(pen_node(&data).socket_path()).unwrap();
    let (health, rx) = watch::channel(crate::pen_supervisor::PenHealthSnapshot::default());
    let _ready = AbortOnDrop(tokio::spawn(wake_when_healthy(rx, wake)));
    health.send_modify(|s| s.state = crate::pen_supervisor::PenHealthState::Healthy);
    let started = tokio::time::Instant::now();
    tokio::time::timeout(RETRY / 2, listener.accept())
        .await
        .expect("the service dials the new node before RETRY")
        .unwrap();
    assert!(started.elapsed() < RETRY / 2);
}

#[cfg(unix)]
#[tokio::test]
async fn goat2_raft_recovers_after_initial_failure_and_disconnect_with_health_reporting() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    let dir = tempfile::Builder::new()
        .prefix("rdpenraftrec")
        .tempdir_in("/tmp")
        .unwrap();
    let data = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(data.join("pen")).unwrap();
    std::fs::write(data.join("pen/channel"), "release\n").unwrap();
    let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();

    let raft_attempts = Arc::new(AtomicUsize::new(0));
    let goat2_attempts = Arc::new(AtomicUsize::new(0));
    let (drop_raft_tx, drop_raft_rx) = tokio::sync::watch::channel(false);
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<String>();

    let fake_node = {
        let raft_attempts = raft_attempts.clone();
        let goat2_attempts = goat2_attempts.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let raft_attempts = raft_attempts.clone();
                let goat2_attempts = goat2_attempts.clone();
                let mut drop_raft_rx = drop_raft_rx.clone();
                let event_tx = event_tx.clone();
                tokio::spawn(async move {
                    let mut r = BufReader::new(stream);
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let op: serde_json::Value = serde_json::from_str(&line).unwrap();
                    if op["op"] == "watch.snapshot" {
                        let snap = snapshot_line(1, "https://relay.example");
                        if r.get_mut().write_all(snap.as_bytes()).await.is_err() {
                            return;
                        }
                        let mut rest = String::new();
                        while r.read_line(&mut rest).await.unwrap_or(0) > 0 {}
                    } else if op["op"] == "service.register" {
                        let name = op["name"].as_str().unwrap_or("").to_owned();
                        if name == SERVICE {
                            goat2_attempts.fetch_add(1, Ordering::SeqCst);
                            let _ = event_tx.send("goat2:registered".into());
                            let answer = serde_json::json!({
                                "t": "registered",
                                "id": "reg-goat2",
                                "name": name,
                                "port": op["port"],
                            });
                            if r.get_mut()
                                .write_all(format!("{answer}\n").as_bytes())
                                .await
                                .is_err()
                            {
                                return;
                            }
                            loop {
                                let mut next = String::new();
                                if r.read_line(&mut next).await.unwrap_or(0) == 0 {
                                    return;
                                }
                                let v: serde_json::Value = serde_json::from_str(&next).unwrap();
                                let answer = goat2_mesh::pen::taken_list_answer(&v);
                                if r.get_mut()
                                    .write_all(format!("{answer}\n").as_bytes())
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        } else if name == RAFT_SERVICE {
                            let attempt = raft_attempts.fetch_add(1, Ordering::SeqCst) + 1;
                            if attempt == 1 {
                                // Simulate initial registration failure.
                                let err = serde_json::json!({"t": "error", "error": "temporary raft failure"});
                                let _ = r.get_mut().write_all(format!("{err}\n").as_bytes()).await;
                                let _ = event_tx.send("raft:failed-1".into());
                                return;
                            }
                            let answer = serde_json::json!({
                                "t": "registered",
                                "id": format!("reg-raft-{attempt}"),
                                "name": name,
                                "port": op["port"],
                            });
                            if r.get_mut()
                                .write_all(format!("{answer}\n").as_bytes())
                                .await
                                .is_err()
                            {
                                return;
                            }
                            let _ = event_tx.send(format!("raft:registered-{attempt}"));
                            if attempt == 2 {
                                // Wait for test signal, then drop the goat2-raft registration.
                                let _ = drop_raft_rx.wait_for(|v| *v).await;
                                let _ = event_tx.send("raft:dropped-2".into());
                                return;
                            }
                            let mut rest = String::new();
                            while r.read_line(&mut rest).await.unwrap_or(0) > 0 {}
                        }
                    }
                });
            }
        })
    };

    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::standalone(data.clone(), "machine-1".into()),
    )
    .await
    .unwrap();
    cp.wait_for_leader(Duration::from_secs(10)).await.unwrap();

    let host = scratch_host(&data);
    let mut mesh = scratch_mesh(&data, None);
    mesh.control_plane = Some(cp.clone());
    mesh.raft_reconnect_policy = RaftReconnectPolicy {
        initial_delay: Duration::from_millis(20),
        max_delay: Duration::from_millis(100),
        stable_after: Duration::from_secs(60),
    };

    let run = spawn(host, data.clone(), WsOptions::default(), mesh);

    // Wait until attempt 2 registers goat2-raft cleanly after attempt 1 failed.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut saw_failed_1 = false;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let ev = tokio::time::timeout(remaining, event_rx.recv())
            .await
            .expect("timed out waiting for initial raft recovery")
            .expect("fake pen closed");
        if ev == "raft:failed-1" {
            saw_failed_1 = true;
        }
        if ev == "raft:registered-2" {
            break;
        }
    }
    assert!(saw_failed_1, "attempt 1 must have failed first");

    // Poll health until Registered with reconnect_attempts == 1.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let health = cp.health_snapshot().await;
        if let Some(ref rs) = health.raft_service
            && rs.state == crate::control_plane::RaftServiceState::Registered
            && rs.reconnect_attempts == 1
            && rs.last_error.is_none()
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "expected Registered health after first recovery, got {:?}",
            health.raft_service
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Now drop attempt 2 and verify automatic recovery to attempt 3 while goat2 stays up.
    drop_raft_tx.send_replace(true);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let ev = tokio::time::timeout(remaining, event_rx.recv())
            .await
            .expect("timed out waiting for post-disconnect raft recovery")
            .expect("fake pen closed");
        if ev == "raft:registered-3" {
            break;
        }
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let health = cp.health_snapshot().await;
        if let Some(ref rs) = health.raft_service
            && rs.state == crate::control_plane::RaftServiceState::Registered
            && rs.reconnect_attempts == 2
            && rs.last_error.is_none()
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "expected Registered health with 2 reconnect attempts, got {:?}",
            health.raft_service
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        goat2_attempts.load(Ordering::SeqCst),
        1,
        "primary goat2 registration must never be disrupted during goat2-raft recovery"
    );

    // Exiting the run resets raft service health cleanly via DetachControlPlaneOnDrop.
    run.abort();
    let _ = run.await;
    assert_eq!(cp.raft_service_health(), None);

    fake_node.abort();
    cp.shutdown().await;
}

#[tokio::test]
async fn sync_peer_access_assigns_voter_phone_peer_roles_and_enforces_bound_drain_registry() {
    use goat2_fleet::admission::DrainState;

    let dir = tempfile::tempdir().unwrap();
    let self_pen = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let voter_pen = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let voter3_pen = "ffffffffffffffffffffffffff";
    let peer_pen = "cccccccccccccccccccccccccc";
    let phone_pen = "dddddddddddddddddddddddddd";
    let revoked_pen = "eeeeeeeeeeeeeeeeeeeeeeeeee";
    let key_a = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";

    // Start a 3-voter cluster config so voter_pen and voter3_pen are active Raft voters.
    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::cluster_member(
            dir.path().to_path_buf(),
            "machine-1".into(),
            1,
            "cluster-roles",
            false,
        )
        .with_peers(vec![
            crate::control_plane::ClusterPeerConfig::new(2, "machine-2")
                .with_pen_node_id(voter_pen),
            crate::control_plane::ClusterPeerConfig::new(3, "machine-3")
                .with_pen_node_id(voter3_pen),
        ])
        .with_bootstrap_initial_voters(true),
    )
    .await
    .unwrap();

    // Add paired phone into phones.json.
    std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
    std::fs::write(
        dir.path().join("mesh/phones.json"),
        serde_json::to_vec(&serde_json::json!({
            "phones": [{
                "id": phone_pen,
                "noisePub": key_a,
                "name": "Phone",
                "platform": "ios",
                "pairedAt": "2026-12-01T00:00:00Z"
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let phones = Arc::new(crate::phones::Phones::load(dir.path()));
    let bindings = crate::pen_links::Bindings::in_memory();

    let snapshot = goat2_mesh::pen::Snapshot {
        generation: 1,
        mesh: "mmmmmmmmmmmmmmmmmmmmmmmmmm".into(),
        self_id: self_pen.into(),
        members: vec![
            goat2_mesh::pen::SnapshotMember {
                node_id: self_pen.into(),
                noise_pub: key_a.into(),
                name: "Self".into(),
                online: true,
            },
            goat2_mesh::pen::SnapshotMember {
                node_id: voter_pen.into(),
                noise_pub: key_a.into(),
                name: "Voter".into(),
                online: true,
            },
            goat2_mesh::pen::SnapshotMember {
                node_id: peer_pen.into(),
                noise_pub: key_a.into(),
                name: "Peer".into(),
                online: true,
            },
            goat2_mesh::pen::SnapshotMember {
                node_id: phone_pen.into(),
                noise_pub: key_a.into(),
                name: "Phone".into(),
                online: true,
            },
        ],
        revoked: vec![goat2_mesh::pen::SnapshotRevoked {
            node_id: revoked_pen.into(),
            name: "Revoked".into(),
        }],
        relays: Vec::new(),
        direct: None,
        direct_error: None,
        direct_mode: None,
        lan_advice: None,
    };

    let access = PeerAccess::new(self_pen);
    let drain_registry = Arc::new(crate::control::machine::MachineDrainRegistry::new());
    access.bind_drain_registry(drain_registry.clone(), "machine-1".into());

    // Full Raft cluster peer retains PeerRole::Peer (ControlRaft + RemoteDispatch + MemorySync
    // + ReadUsage), paired phone gets PeerRole::Phone (all capabilities denied), and revoked
    // / non-member nodes fail closed.
    sync_peer_access_and_paths(&access, &snapshot, &phones, Some(&cp), &bindings, None);
    assert_eq!(access.member_role(voter_pen), Some(PeerRole::Peer));
    assert_eq!(access.member_role(peer_pen), Some(PeerRole::Peer));
    assert_eq!(access.member_role(phone_pen), Some(PeerRole::Phone));
    assert!(access.is_revoked(revoked_pen));
    assert!(access.peer_may(voter_pen, PeerCapability::ControlRaft));
    assert!(access.peer_may(voter_pen, PeerCapability::RemoteDispatch));
    assert!(access.peer_may(voter_pen, PeerCapability::MemorySync));
    assert!(access.peer_may(voter_pen, PeerCapability::ReadUsage));
    assert!(access.peer_may(peer_pen, PeerCapability::RemoteDispatch));
    assert!(!access.peer_may(phone_pen, PeerCapability::ReadCards));
    assert!(!access.peer_may(phone_pen, PeerCapability::ControlRaft));
    assert!(!access.peer_may(revoked_pen, PeerCapability::ReadCards));
    assert!(!access.peer_may("zzzzzzzzzzzzzzzzzzzzzzzzzz", PeerCapability::ReadCards));

    // Bound drain registry reports live drain state while keeping stream-level RemoteDispatch
    // open so running work / receipt replays are never cut off (new launches fail closed in
    // handle_remote_launch).
    assert_eq!(drain_registry.cordon("machine-1"), Ok(DrainState::Cordoned));
    assert_eq!(access.reported_drain_state(), Some(DrainState::Cordoned));
    assert!(access.peer_may(peer_pen, PeerCapability::RemoteDispatch));
    assert!(access.peer_may(peer_pen, PeerCapability::ReadHostStatus));

    assert_eq!(drain_registry.uncordon("machine-1"), Ok(DrainState::Active));
    assert_eq!(access.reported_drain_state(), Some(DrainState::Active));
    assert!(access.peer_may(peer_pen, PeerCapability::RemoteDispatch));

    cp.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn stalled_goat2_raft_registration_does_not_block_goat2_snapshots_or_deliveries() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    let dir = tempfile::Builder::new()
        .prefix("rdpenraftstall")
        .tempdir_in("/tmp")
        .unwrap();
    let data = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(data.join("pen")).unwrap();
    std::fs::write(data.join("pen/channel"), "release\n").unwrap();
    let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();

    let (raft_started_tx, mut raft_started_rx) = mpsc::unbounded_channel::<()>();
    let (release_raft_tx, release_raft_rx) = tokio::sync::watch::channel(false);
    let (send_snap2_tx, send_snap2_rx) = tokio::sync::watch::channel(false);

    let fake_node = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let raft_started_tx = raft_started_tx.clone();
            let mut release_raft_rx = release_raft_rx.clone();
            let mut send_snap2_rx = send_snap2_rx.clone();
            tokio::spawn(async move {
                let mut r = BufReader::new(stream);
                let mut line = String::new();
                if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let op: serde_json::Value = serde_json::from_str(&line).unwrap();
                if op["op"] == "watch.snapshot" {
                    let snap1 = snapshot_line(1, "https://relay-1.example");
                    if r.get_mut().write_all(snap1.as_bytes()).await.is_err() {
                        return;
                    }
                    if send_snap2_rx.wait_for(|v| *v).await.is_ok() {
                        let snap2 = snapshot_line(2, "https://relay-2.example");
                        let _ = r.get_mut().write_all(snap2.as_bytes()).await;
                    }
                    let mut rest = String::new();
                    while r.read_line(&mut rest).await.unwrap_or(0) > 0 {}
                } else if op["op"] == "service.register" {
                    let name = op["name"].as_str().unwrap_or("").to_owned();
                    if name == RAFT_SERVICE {
                        // Signal that goat2-raft registration started, then stall until released.
                        let _ = raft_started_tx.send(());
                        let _ = release_raft_rx.wait_for(|v| *v).await;
                    }
                    let answer = serde_json::json!({
                        "t": "registered",
                        "id": format!("reg-{name}"),
                        "name": name,
                        "port": op["port"],
                    });
                    if r.get_mut()
                        .write_all(format!("{answer}\n").as_bytes())
                        .await
                        .is_err()
                    {
                        return;
                    }
                    loop {
                        let mut next = String::new();
                        if r.read_line(&mut next).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let v: serde_json::Value = serde_json::from_str(&next).unwrap();
                        let answer = goat2_mesh::pen::taken_list_answer(&v);
                        if r.get_mut()
                            .write_all(format!("{answer}\n").as_bytes())
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            });
        }
    });

    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::standalone(data.clone(), "machine-1".into()),
    )
    .await
    .unwrap();
    cp.wait_for_leader(Duration::from_secs(10)).await.unwrap();

    let host = scratch_host(&data);
    let phones = Arc::new(crate::phones::Phones::in_memory());
    let mut mesh = scratch_mesh(&data, None);
    mesh.phones = phones.clone();
    mesh.control_plane = Some(cp.clone());
    mesh.raft_reconnect_policy = RaftReconnectPolicy {
        initial_delay: Duration::from_millis(20),
        max_delay: Duration::from_millis(100),
        stable_after: Duration::from_secs(60),
    };

    let run = spawn(host, data.clone(), WsOptions::default(), mesh);

    // Wait until goat2-raft registration is actively stalled inside the child task.
    tokio::time::timeout(Duration::from_secs(5), raft_started_rx.recv())
        .await
        .expect("goat2-raft registration started")
        .expect("channel open");

    // While goat2-raft is STILL stalled, send snapshot #2 and verify the main Pen loop applies
    // it immediately without waiting for goat2-raft.
    send_snap2_tx.send_replace(true);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if phones.node_for_test().map(|n| n.relays)
            == Some(vec!["https://relay-2.example".to_owned()])
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "main Pen loop was blocked while goat2-raft registration was stalled"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        cp.raft_service_health().is_none(),
        "goat2-raft should still be in-flight while snapshot #2 was applied"
    );

    // Now unblock goat2-raft and confirm it completes cleanly to Registered.
    release_raft_tx.send_replace(true);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(health) = cp.raft_service_health()
            && health.state == crate::control_plane::RaftServiceState::Registered
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "goat2-raft did not complete registration after unblocking"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    run.abort();
    let _ = run.await;
    fake_node.abort();
    cp.shutdown().await;
}

/// Two apps of different channels on one machine: Nightly (`~/.goat2`, Release Pen channel,
/// owns `~/.goat2/pen`) and Dev (`~/.goat2-dev`, Dev Pen channel, no Pen node of its own)
/// run side by side without Dev ever touching Nightly's Pen node or displacing its registration.
#[cfg(unix)]
#[tokio::test]
async fn nightly_release_and_dev_without_pen_node_run_side_by_side_without_conflict() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    let home = tempfile::Builder::new()
        .prefix("n14ch")
        .tempdir_in("/tmp")
        .unwrap();
    let home_path = std::fs::canonicalize(home.path()).unwrap();
    let nightly_data = home_path.join(".goat2");
    let dev_data = home_path.join(".goat2-dev");
    std::fs::create_dir_all(nightly_data.join("pen")).unwrap();
    std::fs::create_dir_all(&dev_data).unwrap();
    std::fs::write(nightly_data.join("pen/channel"), "release\n").unwrap();

    assert_eq!(pen_channel(&nightly_data), PenChannel::Release);
    assert_eq!(pen_channel(&dev_data), PenChannel::Dev);
    assert_eq!(pen_node(&nightly_data).dir, nightly_data.join("pen"));
    assert_eq!(pen_node(&dev_data).dir, dev_data.join("pen"));
    assert!(pen_node(&nightly_data).check_channel().is_ok());
    assert!(matches!(
        pen_node(&dev_data).check_channel(),
        Err(goat2_mesh::pen::NodeError::NoRecord(_))
    ));

    let listener = tokio::net::UnixListener::bind(nightly_data.join("pen/control.sock")).unwrap();
    let (seen, mut events) = mpsc::unbounded_channel::<&'static str>();
    let fake_node = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut r = BufReader::new(stream);
                let mut line = String::new();
                if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let op: serde_json::Value = serde_json::from_str(&line).unwrap();
                if op["op"] == "watch.snapshot" {
                    let _ = seen.send("watch");
                    let _ = r
                        .get_mut()
                        .write_all(snapshot_line(1, "https://nightly.example").as_bytes())
                        .await;
                    let mut rest = String::new();
                    while r.read_line(&mut rest).await.unwrap_or(0) > 0 {}
                } else if op["op"] == "service.register" {
                    let _ = seen.send("register");
                    let answer = serde_json::json!({
                        "t": "registered",
                        "id": "r-nightly",
                        "name": "goat2",
                        "port": op["port"],
                    });
                    let _ = r
                        .get_mut()
                        .write_all(format!("{answer}\n").as_bytes())
                        .await;
                    loop {
                        let mut next = String::new();
                        if r.read_line(&mut next).await.unwrap_or(0) == 0 {
                            let _ = seen.send("register_closed");
                            return;
                        }
                        let v: serde_json::Value = serde_json::from_str(&next).unwrap();
                        let answer = goat2_mesh::pen::taken_list_answer(&v);
                        if r.get_mut()
                            .write_all(format!("{answer}\n").as_bytes())
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            });
        }
    });

    let open_host = |dir: &Path| {
        let mesh = scratch_mesh(dir, None);
        (scratch_host(dir), mesh.phones.clone(), mesh)
    };

    let (nightly_host, nightly_phones, nightly_mesh) = open_host(&nightly_data);
    let (dev_host, dev_phones, dev_mesh) = open_host(&dev_data);

    // Deterministically verify Dev's direct session() check fails closed (no Dev Pen node)
    // without touching Nightly's Release Pen socket.
    let dev_ws_host: Arc<dyn WsHost> = dev_host.clone();
    let dev_err = session(
        &dev_ws_host,
        &pen_node(&dev_data),
        WsOptions::default(),
        &dev_mesh,
        None,
    )
    .await
    .expect_err("Dev host without a Dev Pen node must fail closed immediately");
    assert!(
        dev_err.contains(".goat2-dev/pen"),
        "Dev refusal should reference Dev's own Pen folder, got: {dev_err}"
    );

    let nightly_run = spawn(
        nightly_host,
        nightly_data.clone(),
        WsOptions::default(),
        nightly_mesh,
    );
    let dev_run = spawn(dev_host, dev_data.clone(), WsOptions::default(), dev_mesh);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if nightly_phones.node_for_test().map(|n| n.relays)
            == Some(vec!["https://nightly.example".to_owned()])
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "nightly host did not register on its Release Pen node"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        dev_phones.node_for_test().is_none(),
        "Dev host without a Dev Pen node must never attach to Nightly's Release Pen node"
    );

    let mut got = Vec::new();
    while let Ok(ev) = events.try_recv() {
        got.push(ev);
    }
    assert_eq!(
        got.iter().filter(|e| **e == "register").count(),
        1,
        "only Nightly should register on the Release Pen node: {got:?}"
    );
    assert!(
        !got.contains(&"register_closed"),
        "Nightly registration must stay intact: {got:?}"
    );

    nightly_run.abort();
    dev_run.abort();
    fake_node.abort();
}

/// When another host replaces this host's `goat2` registration on the same Pen node, Pen emits
/// `{"t":"replaced","id":old.id}` (`pen/internal/daemon/services.go:500`), and `session`
/// returns the explicit replacement reason naming the displaced registration id.
#[cfg(unix)]
#[tokio::test]
async fn replaced_registration_reports_displaced_id() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    let dir = tempfile::Builder::new()
        .prefix("n14rep")
        .tempdir_in("/tmp")
        .unwrap();
    let data = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(data.join("pen")).unwrap();
    std::fs::write(data.join("pen/channel"), "release\n").unwrap();
    let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();

    let fake_node = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut r = BufReader::new(stream);
                let mut line = String::new();
                if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let op: serde_json::Value = serde_json::from_str(&line).unwrap();
                if op["op"] == "watch.snapshot" {
                    let _ = r
                        .get_mut()
                        .write_all(snapshot_line(1, "https://r.example").as_bytes())
                        .await;
                    let mut rest = String::new();
                    while r.read_line(&mut rest).await.unwrap_or(0) > 0 {}
                } else if op["op"] == "service.register" {
                    let reg = serde_json::json!({
                        "t": "registered",
                        "id": "r1",
                        "name": "goat2",
                        "port": op["port"],
                    });
                    let _ = r.get_mut().write_all(format!("{reg}\n").as_bytes()).await;
                    // Answer the initial service.clients sync so phones.attach succeeds
                    // before the Pen node sends the Replaced event carrying old.id ("r1").
                    let mut next = String::new();
                    if r.read_line(&mut next).await.unwrap_or(0) > 0 {
                        let v: serde_json::Value = serde_json::from_str(&next).unwrap();
                        let clients = goat2_mesh::pen::taken_list_answer(&v);
                        let replaced = serde_json::json!({"t": "replaced", "id": "r1"});
                        let _ = r
                            .get_mut()
                            .write_all(format!("{clients}\n{replaced}\n").as_bytes())
                            .await;
                    }
                }
            });
        }
    });

    let host = scratch_host(&data);
    let mesh = scratch_mesh(&data, None);
    let node = pen_node(&data);
    let reason = tokio::time::timeout(
        Duration::from_secs(5),
        session(&host, &node, WsOptions::default(), &mesh, None),
    )
    .await
    .expect("session must end promptly on replacement")
    .expect("replacement ends the run cleanly");
    assert_eq!(reason, "registration r1 was replaced by another host");

    fake_node.abort();
}
