#[test]
fn service_environment_configuration_errors_never_echo_values() {
    let secret = "config-secret-canary";
    let max = super::parse_max_runs(Some(secret)).unwrap_err();
    let settle = super::parse_auto_settle_after(Some(std::ffi::OsStr::new(secret))).unwrap_err();
    assert!(max.contains("GOAT2_MAX_RUNS") && !max.contains(secret));
    assert!(settle.contains("GOAT2_AUTO_SETTLE_AFTER_SECS") && !settle.contains(secret));
}

/// host.json's secrets never reach Debug output, directly or through StartError.
#[test]
fn host_json_debug_redacts_the_token_and_the_relay_credential() {
    let record = HostJson {
        token: Some("TOKEN-SENTINEL".into()),
        screen_relay_credential: Some("RELAY-SENTINEL".into()),
        ..HostJson::default()
    };
    let error = StartError::AlreadyRunning {
        data_dir: "/d".into(),
        holder: Some(Box::new(record.clone())),
    };
    for printed in [
        format!("{record:?}"),
        format!("{error:?}"),
        error.to_string(),
    ] {
        assert!(!printed.contains("SENTINEL"), "{printed}");
    }
}
use super::test_support::fake_cfg;
use super::*;
use goat2_host_service::host_process::{local_request, private_staging_dir};

/// G36 H3 part 2: with no capable desktop attached the relay sends no guide, so the
/// adapter answers None and the engine shows nothing.
#[tokio::test]
async fn the_relay_guide_shows_nothing_without_a_desktop() {
    use crate::cua::engine::PermissionGuide;
    let guide = RelayGuide(std::sync::Arc::new(crate::screen::relay::TabRelay::new()));
    let shown = guide
        .show(
            &goat2_contracts::ThreadId::new("t"),
            "accessibility",
            std::path::Path::new(
                "/Applications/GOAT 2 (Dev).app/Contents/Helpers/GOAT 2 Computer Use (Dev).app",
            ),
            "GOAT 2 Computer Use (Dev)",
            tokio::time::Instant::now() + std::time::Duration::from_secs(2),
        )
        .await;
    assert_eq!(shown, None);
    assert_eq!(
        guide
            .show(
                &goat2_contracts::ThreadId::new("t"),
                "microphone",
                std::path::Path::new("/x.app"),
                "GOAT 2 Computer Use (Dev)",
                tokio::time::Instant::now() + std::time::Duration::from_secs(2),
            )
            .await,
        None
    );
    guide.close("unknown-id").await;
}

/// The raise never lowers the soft limit, stays within the hard limit and the cap, and a
/// second call changes nothing. (Other tests in this process raise it too: host starts and
/// require_open_files, so the first reading is only a lower bound.)
#[cfg(unix)]
#[test]
fn raising_the_open_file_limit_never_lowers_it_and_is_idempotent() {
    let (soft, hard) = open_file_limits().unwrap();
    let (before, after) = raise_open_file_limit();
    assert!(before >= soft, "{before} below the earlier reading {soft}");
    assert!(after >= before, "lowered from {before} to {after}");
    assert!(after <= hard, "{after} over the hard limit {hard}");
    assert!(
        after <= open_file_cap().max(before),
        "{after} over the cap {}",
        open_file_cap()
    );
    assert_eq!(open_file_limits().unwrap(), (after, hard));
    assert_eq!(raise_open_file_limit(), (after, after));
    assert_eq!(open_file_limits().unwrap(), (after, hard));
}

#[test]
fn max_runs_env_is_validated() {
    assert_eq!(parse_max_runs(None), Ok(None));
    assert_eq!(parse_max_runs(Some("")), Ok(None));
    assert_eq!(parse_max_runs(Some("2")), Ok(Some(2)));
    assert_eq!(parse_max_runs(Some("4")), Ok(Some(4)));
    assert!(parse_max_runs(Some("0")).is_err());
    assert!(parse_max_runs(Some("5")).is_err());
    assert!(parse_max_runs(Some("65")).is_err());
    assert!(parse_max_runs(Some("two")).is_err());
}

#[test]
fn auto_settle_after_env_is_validated() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::time::Duration;
    let parse = |v: &str| super::parse_auto_settle_after(Some(OsStr::new(v)));
    assert_eq!(super::parse_auto_settle_after(None), Ok(None));
    assert_eq!(parse(" "), Ok(None));
    assert_eq!(parse("off"), Ok(Some(None)));
    assert_eq!(parse("90"), Ok(Some(Some(Duration::from_secs(90)))));
    for bad in ["0", "-1", "1.5", "7d", "OFF"] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    // Not UTF-8: refused, never read as unset.
    assert!(super::parse_auto_settle_after(Some(OsStr::from_bytes(b"9\xff"))).is_err());
}

use std::os::unix::process::CommandExt;

/// A process group whose leader's command name (the `comm` in [process_identity]) is `name`,
/// alive until killed (about 30 s at most). Panics if the leader does not stay alive.
///
/// Linux: a shell script named `name` that sleeps about 30 s, one second at a time (the
/// kernel names a script's process after the script).
/// Never a symlink to /bin/sleep there: uutils coreutils (Ubuntu 26.04's /bin/sleep, one multicall
/// binary) picks the utility from the name it was run by and exits at once ("Requested utility
/// `codex` does not match executable name"). Never `exec sleep` either: that renames the leader.
/// macOS: ps names a script's process after its interpreter (/bin/sh), so the leader is
/// /bin/sleep run through a symlink named `name` (ps shows that link's path).
fn group_named(dir: &Path, name: &str) -> std::process::Child {
    let path = dir.join(name);
    #[cfg(target_os = "linux")]
    let mut command = {
        use std::os::unix::fs::PermissionsExt;
        // About 30 s, like the macOS leader's sleep 30: a test that panics before its own
        // cleanup leaves no group behind for good.
        std::fs::write(
            &path,
            "#!/bin/sh\ni=0\nwhile [ $i -lt 30 ]; do sleep 1; i=$((i + 1)); done\n",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::process::Command::new(&path)
    };
    #[cfg(not(target_os = "linux"))]
    let mut command = {
        std::os::unix::fs::symlink("/bin/sleep", &path).unwrap();
        let mut command = std::process::Command::new(&path);
        command.arg("30");
        command
    };
    command.process_group(0);
    // A script just written can be briefly busy (ETXTBSY) while a process another test forked
    // at that moment still holds the write descriptor; try again a few times.
    let mut tries = 0;
    let mut child = loop {
        match command.spawn() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 50 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            spawned => break spawned.unwrap(),
        }
    };
    // Tests that expect the group to survive (or to be killed) mean nothing if it already
    // exited on its own.
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(
        child.try_wait().unwrap().is_none(),
        "{name} ({}) exited right after spawning",
        path.display()
    );
    child
}

fn alive(child: &mut std::process::Child) -> bool {
    child.try_wait().unwrap().is_none()
}

/// Opening the store can wait for a lock the previous host still held for a moment; engine
/// groups that host recorded meanwhile are still cleaned up (host.json is read after the lock).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_that_waited_for_the_store_lock_kills_the_leftovers_recorded_meanwhile() {
    let dir = super::test_support::private_tempdir();
    let (held, _) = LaneAStore::open(dir.path()).unwrap();
    let mut codex = group_named(dir.path(), "codex");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let data = dir.path().to_path_buf();
    let starting = tokio::spawn(async move { start(fake_cfg(&data, 0)).await });
    // The new host is waiting for the lock; the old one records its engine group, then goes.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let record = HostJson {
        pid: 1,
        pgid: 1,
        engine_groups: vec![GroupRecord {
            pgid: codex.id() as i32,
            identity: process_identity(codex.id() as i32).unwrap(),
        }],
        ..HostJson::default()
    };
    std::fs::write(
        dir.path().join("host.json"),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    drop(held);
    let running = starting.await.unwrap().unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(
        !alive(&mut codex),
        "the group recorded while the host waited is killed"
    );
    running.shutdown().await;
}

/// A host restarted in one process (as the host tests do): the previous host's last `Host`
/// clone is dropped by a task on this current-thread runtime after `shutdown` returned, which
/// releases the store lock. The new host waits for that lock without blocking the runtime, so
/// the task runs and the restart is not refused as `AlreadyRunning`.
#[tokio::test]
async fn a_restart_waits_for_a_runtime_task_that_drops_the_previous_host() {
    let dir = super::test_support::private_tempdir();
    let first = start(fake_cfg(dir.path(), 0)).await.unwrap();
    let lingering = first.host.clone();
    let (restarting, restart_began) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = restart_began.await;
        drop(lingering);
    });
    first.shutdown().await;
    // The clone can drop only once the restart has begun, i.e. while it waits for the lock.
    restarting.send(()).unwrap();
    let again = start(fake_cfg(dir.path(), 0)).await;
    assert!(again.is_ok(), "{:?}", again.as_ref().err());
    again.unwrap().shutdown().await;
}

/// A start dropped while it waits for a held store lock leaves nothing behind: the run the
/// previous host left active is settled by the next open, which reports it (review r1 P1: an
/// open detached from the dropped start settled it and its report was lost).
#[tokio::test]
async fn a_start_dropped_while_it_waits_for_the_lock_leaves_the_settling_to_the_next_open() {
    use crate::store::ThreadStore;
    use goat2_contracts::{
        EngineConfig, FollowUpMode, LogEvent, RunId, RunStarted, ThreadCreated, ThreadId,
        ThreadKind,
    };
    let dir = super::test_support::private_tempdir();
    let (held, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new("left-running");
    let engine: EngineConfig = serde_json::from_value(serde_json::json!({
        "providerInstanceId": "codex", "modelSelection": {"instanceId": "codex", "model": "m"},
        "runtimeMode": "full-access", "cwd": dir.path()
    }))
    .unwrap();
    held.create(
        &id,
        ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "left running".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            engine,
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
        },
    )
    .unwrap();
    held.append(
        &id,
        vec![LogEvent::RunStarted(RunStarted {
            run_id: RunId::new("run"),
            input_ids: vec![],
            generation: 1,
            engine_ref: None,
        })],
    )
    .unwrap();
    let dropped = tokio::time::timeout(
        std::time::Duration::from_millis(200),
        start(fake_cfg(dir.path(), 0)),
    )
    .await;
    assert!(dropped.is_err(), "the start waits for the held lock");
    drop(held);
    // Within the dropped start's lock wait: an open it left behind would take the lock now.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_store, report) = LaneAStore::open(dir.path()).unwrap();
    assert!(
        report.settled.iter().any(|s| s.thread_id == id.as_str()),
        "{}",
        serde_json::to_value(&report).unwrap()
    );
}

#[test]
fn leftover_groups_are_killed_only_when_the_leader_identity_matches() {
    let dir = super::test_support::private_tempdir();
    let mut codex = group_named(dir.path(), "codex");
    let mut other = group_named(dir.path(), "sleepy");
    std::thread::sleep(std::time::Duration::from_millis(100));
    let record = |child: &std::process::Child| GroupRecord {
        pgid: child.id() as i32,
        identity: process_identity(child.id() as i32).unwrap(),
    };
    // `other` stands for a reused group id: same pgid and start time, but the leader recorded
    // was a `codex` engine. Only the command name tells them apart.
    let mut reused = record(&other);
    let now = reused.identity.clone();
    reused.identity = now.replace("sleepy", "codex");
    assert_ne!(reused.identity, now, "the identity names the leader: {now}");
    let previous = HostJson {
        pid: 1,
        pgid: 1,
        engine_groups: vec![record(&codex), reused],
        ..HostJson::default()
    };
    let report = kill_leftovers(&previous);
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(!alive(&mut codex), "recorded engine group killed: {report}");
    assert!(
        alive(&mut other),
        "a group whose identity changed is left alone: {report}"
    );
    let _ = other.kill();
}

#[test]
fn a_late_older_snapshot_never_replaces_a_newer_one() {
    let dir = super::test_support::private_tempdir();
    let path = dir.path().join("host.json");
    let snapshots = HostJsonSnapshots::new(path.clone(), HostJson::default());
    let group = |pgid| GroupRecord {
        pgid,
        identity: format!("leader {pgid}"),
    };
    let (older, newer) = (1, 2);
    // The newer snapshot (two live engines) is written first; the older one (one engine)
    // finishes late and must not replace it.
    assert!(snapshots.write(newer, vec![group(10), group(11)]));
    assert!(!snapshots.write(older, vec![group(10)]));
    let on_disk = read_host_json(&path).unwrap();
    assert_eq!(on_disk.engine_groups, vec![group(10), group(11)]);
}

#[test]
fn a_failed_write_does_not_count_as_written() {
    let dir = super::test_support::private_tempdir();
    let data = dir.path().join("data");
    let path = data.join("host.json");
    let snapshots = HostJsonSnapshots::new(path.clone(), HostJson::default());
    let group = |pgid| GroupRecord {
        pgid,
        identity: format!("leader {pgid}"),
    };
    // The data dir is missing: snapshot 2 cannot be written.
    assert!(!snapshots.write(2, vec![group(10), group(11)]));
    // Snapshot 1 is still newer than anything on disk, so it is written once it can be.
    prepare_data_dir(&data).unwrap();
    assert!(snapshots.write(1, vec![group(10)]));
    assert_eq!(
        read_host_json(&path).unwrap().engine_groups,
        vec![group(10)]
    );
}

#[test]
fn the_real_engine_registers_codex_claude_and_the_acp_drivers() {
    let dir = super::test_support::private_tempdir();
    let cfg = |engine| HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: None,
        engine,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let real = super::built_in_factories(&cfg(EngineChoice::Codex), dir.path());
    // Codex, Claude, the ACP engines and the SDK engines register. Cursor, OpenCode and Muse
    // register with or without an engine helper unless a switch is `0` (Node Exit EH-1); the SDK
    // set is the host's own selection over this process's environment and helper
    // (engine::sdk tests cover each case without reading the environment).
    let (_, sdk) = crate::engine::sdk::host_sdk_factories(
        dir.path(),
        goat2_engine_sdk::HelperLaunch::from_env,
    );
    if ![
        "GOAT2_CURSOR_NATIVE",
        "GOAT2_MUSE_NATIVE",
        "GOAT2_OPENCODE_NATIVE",
    ]
    .iter()
    .any(|name| {
        goat2_engine_api::native_switch::explicit(std::env::var_os(name).as_deref()) == Some(false)
    }) {
        for kind in ["cursor", "muse", "opencode"] {
            assert!(
                sdk.contains_key(kind),
                "{kind} is not registered by default"
            );
        }
    }
    let mut expected = vec![
        "antigravity",
        "claudeAgent",
        "codex",
        "fx",
        "grok",
        "omo",
        "pi",
    ];
    let sdk_only: Vec<&str> = sdk
        .keys()
        .map(String::as_str)
        .filter(|kind| !expected.contains(kind))
        .collect();
    expected.extend(sdk_only);
    expected.sort();
    assert_eq!(
        real.keys().map(String::as_str).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        real["claudeAgent"].capabilities(),
        goat2_engine_claude::claude_capabilities()
    );
    use goat2_engine_acp::AcpFlavor;
    use goat2_engine_acp::agents::{antigravity::Antigravity, fx::Fx, grok::Grok};
    assert_eq!(real["grok"].capabilities(), Grok::default().capabilities());
    assert_eq!(real["fx"].capabilities(), Fx::default().capabilities());
    assert_eq!(
        real["antigravity"].capabilities(),
        Antigravity::default().capabilities()
    );
    assert!(dir.path().join("claude-home").is_dir());
    assert!(
        crate::engine::acp::antigravity_profile(dir.path())
            .join("antigravity-acp/settings.json")
            .is_file()
    );
    let fake = super::built_in_factories(&cfg(EngineChoice::Fake), dir.path());
    assert_eq!(fake.keys().collect::<Vec<_>>(), vec!["codex"]);
}

#[tokio::test]
async fn a_second_host_is_refused_before_it_signals_anything() {
    let dir = super::test_support::private_tempdir();
    let cfg = |owner| HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("t".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner,
        owner_id: None,
    };
    let first = start(cfg(HostOwner::App)).await.unwrap();
    // The running host's engine group, as host.json would record it.
    let mut engine = group_named(dir.path(), "codex");
    std::thread::sleep(std::time::Duration::from_millis(100));
    let mut recorded = read_host_json(&dir.path().join("host.json")).unwrap();
    recorded.engine_groups = vec![GroupRecord {
        pgid: engine.id() as i32,
        identity: process_identity(engine.id() as i32).unwrap(),
    }];
    write_host_json(&dir.path().join("host.json"), &recorded).unwrap();
    // GOAT v1's thread store split (ADR-0024 "Before"): a headless `serve` beside the app's
    // server started a second store. Here it is refused and changes nothing.
    let second = start(cfg(HostOwner::Service)).await;
    // A SIGKILL lands asynchronously; give it time before looking.
    std::thread::sleep(std::time::Duration::from_millis(150));
    match &second {
        Err(StartError::AlreadyRunning {
            holder: Some(holder),
            ..
        }) => assert_eq!(holder.pid, std::process::id()),
        other => panic!("expected AlreadyRunning, got {:?}", other.as_ref().err()),
    }
    assert!(alive(&mut engine), "the running host's engine is untouched");
    let on_disk = read_host_json(&dir.path().join("host.json")).unwrap();
    assert_eq!(
        on_disk.instance, first.instance,
        "host.json still names the first host"
    );
    assert_eq!(on_disk.owner, HostOwner::App);
    let health = reqwest::get(format!("http://127.0.0.1:{}/health", first.ready.port))
        .await
        .unwrap();
    assert_eq!(health.status(), 200);
    let health: serde_json::Value = health.json().await.unwrap();
    assert_eq!(health["instance"], first.instance.as_str());
    let _ = engine.kill();
    first.shutdown().await;
}

// Lane R-L slice 1b: the ownership proof the app checks before replacing a host (v1 owner
// log + runtime record): the owner log's last line, host.json and /health name the same start
// and the app install that started it; a second start appends its own line.
#[tokio::test]
async fn owner_log_host_json_and_health_name_the_app_that_started_the_host() {
    let dir = super::test_support::private_tempdir();
    let mut cfg = fake_cfg(dir.path(), 0);
    cfg.owner_id = Some("install-1".into());
    let first = start(cfg).await.unwrap();
    let entry = last_owner_generation(dir.path()).unwrap();
    assert_eq!(entry.owner, "app:install-1");
    assert_eq!(entry.instance, first.instance);
    assert_eq!(entry.pid, std::process::id());
    let record = read_host_json(&dir.path().join("host.json")).unwrap();
    assert_eq!(record.owner_id.as_deref(), Some("install-1"));
    assert_eq!(record.generation, entry.generation);
    assert_eq!(record.started_at_ms, entry.started_at_ms);
    assert_eq!(record.data_dir, dir.path().display().to_string());
    let health: serde_json::Value =
        reqwest::get(format!("http://127.0.0.1:{}/health", first.ready.port))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    assert_eq!(health["ownerId"], "install-1");
    assert_eq!(health["instance"], first.instance.as_str());
    assert_eq!(health["dataDir"], dir.path().display().to_string());
    assert_eq!(health["startedAtMs"], entry.started_at_ms);
    assert_eq!(health["pgid"], record.pgid);
    first.shutdown().await;
    let second = start(fake_cfg(dir.path(), 0)).await.unwrap();
    let entry = last_owner_generation(dir.path()).unwrap();
    assert_eq!(entry.owner, "app", "a host started without an owner id");
    assert_eq!(entry.instance, second.instance);
    assert_eq!(
        std::fs::read_to_string(dir.path().join(OWNER_LOG))
            .unwrap()
            .lines()
            .count(),
        2
    );
    second.shutdown().await;
}

#[tokio::test]
async fn status_is_running_only_when_the_host_json_server_answers_as_itself() {
    let dir = super::test_support::private_tempdir();
    assert_eq!(status(dir.path())["running"], false);
    let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
    let st = tokio::task::spawn_blocking({
        let dir = dir.path().to_path_buf();
        move || status(&dir)
    })
    .await
    .unwrap();
    assert_eq!(st["running"], true, "{st}");
    assert_eq!(st["owner"], "app");
    let record = read_host_json(&dir.path().join("host.json")).unwrap();
    assert_eq!(record.token.as_deref(), Some(running.ui_token.as_str()));
    assert_eq!(record.version, version());
    // A record whose port is answered by a different server (another data dir's host).
    let other_dir = super::test_support::private_tempdir();
    let other = start(fake_cfg(other_dir.path(), 0)).await.unwrap();
    let stale = HostJson {
        port: other.ready.port,
        ..record
    };
    write_host_json(&dir.path().join("host.json"), &stale).unwrap();
    let st = tokio::task::spawn_blocking({
        let dir = dir.path().to_path_buf();
        move || status(&dir)
    })
    .await
    .unwrap();
    assert_eq!(st["running"], false, "{st}");
    assert_eq!(st["reason"], "another server answers on the port");
    other.shutdown().await;
    running.shutdown().await;
}

#[tokio::test]
async fn lifecycle_needs_the_token_detach_becomes_service_and_stop_is_signalled() {
    let dir = super::test_support::private_tempdir();
    let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
    let base = format!("http://127.0.0.1:{}", running.ready.port);
    let client = reqwest::Client::new();
    let anon = client
        .get(format!("{base}/lifecycle"))
        .send()
        .await
        .unwrap();
    assert_eq!(anon.status(), 401);
    let wrong = client
        .post(format!("{base}/lifecycle/stop"))
        .bearer_auth("nope")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), 401);
    let st: serde_json::Value = client
        .get(format!("{base}/lifecycle"))
        .bearer_auth(&running.ui_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        st,
        json!({ "busyThreads": 0, "detached": false, "stopping": false })
    );
    let detach = client
        .post(format!("{base}/lifecycle/detach"))
        .bearer_auth(&running.ui_token)
        .send()
        .await
        .unwrap();
    assert_eq!(detach.status(), 200);
    assert!(running.lifecycle.detached());
    let record = read_host_json(&dir.path().join("host.json")).unwrap();
    assert_eq!(record.owner, HostOwner::Service);
    assert_eq!(record.instance, running.instance, "same server, new owner");
    let health: serde_json::Value = client
        .get(format!("{base}/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["owner"], "service");
    let data = dir.path().to_owned();
    assert!(
        !tokio::task::spawn_blocking(move || service_stopping(
            &data,
            std::process::id(),
            std::time::Duration::from_secs(2)
        ))
        .await
        .unwrap()
        .unwrap()
    );
    let data = dir.path().to_owned();
    assert!(
        tokio::task::spawn_blocking(move || service_stopping(
            &data,
            std::process::id().wrapping_add(1),
            std::time::Duration::from_secs(2)
        ))
        .await
        .unwrap()
        .is_err()
    );
    let stop = client
        .post(format!("{base}/lifecycle/stop"))
        .bearer_auth(&running.ui_token)
        .send()
        .await
        .unwrap();
    assert_eq!(stop.status(), 200);
    let data = dir.path().to_owned();
    assert!(
        tokio::task::spawn_blocking(move || service_stopping(
            &data,
            std::process::id(),
            std::time::Duration::from_secs(2)
        ))
        .await
        .unwrap()
        .unwrap()
    );
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        running.lifecycle.stopped(),
    )
    .await
    .expect("stop is signalled");
    running.shutdown().await;
}

// Review r1 finding 2: a planted host.json.tmp with mode 0644 must not carry the token out.
#[cfg(unix)]
#[test]
fn host_json_is_private_even_over_a_planted_temp_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = super::test_support::private_tempdir();
    let path = dir.path().join("host.json");
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, b"planted").unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).unwrap();
    let record = HostJson {
        token: Some("secret".into()),
        ..HostJson::default()
    };
    write_host_json(&path, &record).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(
        read_host_json(&path).unwrap().token.as_deref(),
        Some("secret")
    );
}

// Final review 570fbc8bc4 finding 5: stop sends the token only to the server host.json names,
// after it answered as that record, and waits for that same instance.
#[tokio::test]
async fn stop_sends_its_token_only_to_the_recorded_instance() {
    let dir = super::test_support::private_tempdir();
    // (The success path runs the real binary: tests/stop_cli.rs.)
    // A record whose port is answered by another server: nothing is sent, it keeps running.
    let other_dir = super::test_support::private_tempdir();
    let other = start(fake_cfg(other_dir.path(), 0)).await.unwrap();
    let stale = HostJson {
        pid: std::process::id(),
        port: other.ready.port,
        instance: "not-the-one-answering".into(),
        token: Some(other.ui_token.clone()),
        ..HostJson::default()
    };
    write_host_json(&dir.path().join("host.json"), &stale).unwrap();
    let data = dir.path().to_path_buf();
    let refused = tokio::task::spawn_blocking(move || request_stop(&data))
        .await
        .unwrap();
    // Its pid (this test process) lives: an error (exit 1), not a quiet "not running".
    assert!(refused.is_err(), "{refused:?}");
    let stop_seen = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        other.lifecycle.stopped(),
    )
    .await;
    assert!(stop_seen.is_err(), "the other server got no stop request");
    other.shutdown().await;
}

// Final review 30e7866181 finding 7 / a20d497715 finding 5: the token is staged in a new folder
// only this user can enter (never a reused one), then renamed; nothing is left behind.
#[cfg(unix)]
#[test]
fn host_json_is_staged_in_a_fresh_private_folder() {
    use std::os::unix::fs::PermissionsExt;
    let dir = super::test_support::private_tempdir();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = dir.path().join("host.json");
    let record = HostJson {
        token: Some("secret".into()),
        ..HostJson::default()
    };
    for _ in 0..3 {
        write_host_json(&path, &record).unwrap();
    }
    assert_eq!(
        read_host_json(&path).unwrap().token.as_deref(),
        Some("secret")
    );
    let left: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "host.json")
        .collect();
    assert!(left.is_empty(), "staging folders left: {left:?}");
    // The folder is private from its creation: mode 0700 before anything is written in it.
    let staged = private_staging_dir(&path).unwrap();
    let mode = std::fs::metadata(&staged).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    std::fs::remove_dir(&staged).unwrap();
}

// Final review a20d497715 finding 1: the host decides between detach and the app's stop.
#[tokio::test]
async fn the_host_arbitrates_detach_against_the_apps_stop() {
    let client = reqwest::Client::new();
    let post = |base: String, path: &'static str, token: String| {
        let client = client.clone();
        async move {
            client
                .post(format!("{base}{path}"))
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        }
    };
    // Detached first: the app's stop is refused and nothing stops.
    let dir = super::test_support::private_tempdir();
    let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
    let base = format!("http://127.0.0.1:{}", running.ready.port);
    let token = running.ui_token.clone();
    assert_eq!(
        post(base.clone(), "/lifecycle/detach", token.clone()).await,
        200
    );
    assert_eq!(
        post(base.clone(), "/lifecycle/stop-if-owned", token.clone()).await,
        409
    );
    let stop_seen = tokio::time::timeout(
        std::time::Duration::from_millis(200),
        running.lifecycle.stopped(),
    )
    .await;
    assert!(
        stop_seen.is_err(),
        "a detached host is not stopped by the app"
    );
    // An explicit stop (the CLI) still ends it.
    assert_eq!(post(base, "/lifecycle/stop", token).await, 200);
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        running.lifecycle.stopped(),
    )
    .await
    .unwrap();
    running.shutdown().await;
    // The app's stop first: a late detach is refused.
    let dir = super::test_support::private_tempdir();
    let running = start(fake_cfg(dir.path(), 0)).await.unwrap();
    let base = format!("http://127.0.0.1:{}", running.ready.port);
    let token = running.ui_token.clone();
    assert_eq!(
        post(base.clone(), "/lifecycle/stop-if-owned", token.clone()).await,
        200
    );
    assert_eq!(post(base, "/lifecycle/detach", token).await, 409);
    assert!(!running.lifecycle.detached());
    running.shutdown().await;
}

// Final review a65106bb77 finding 7: the token is staged only in a data dir this user alone can
// change.
#[test]
fn host_json_is_refused_in_a_data_dir_others_can_change() {
    use std::os::unix::fs::PermissionsExt;
    let dir = super::test_support::private_tempdir();
    let path = dir.path().join("host.json");
    let record = HostJson {
        token: Some("secret".into()),
        ..HostJson::default()
    };
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(write_host_json(&path, &record).is_err());
    assert!(!path.exists());
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    write_host_json(&path, &record).unwrap();
}

// P5-N (lidge, umask 0002): an existing data dir of this user's that others may write to is
// tightened at start (write bits only), and host.json is then written.
#[test]
fn an_existing_group_writable_data_dir_of_mine_is_tightened_then_holds_host_json() {
    use std::os::unix::fs::PermissionsExt;
    let top = super::test_support::private_tempdir();
    let data = top.path().join("data");
    std::fs::create_dir(&data).unwrap();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o775)).unwrap();
    prepare_data_dir(&data).unwrap();
    let mode = std::fs::metadata(&data).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755, "only the group/other write bits go");
    let record = HostJson {
        token: Some("secret".into()),
        ..HostJson::default()
    };
    write_host_json(&data.join("host.json"), &record).unwrap();
}

// A missing data dir (and the missing folders above it) is created 0700, whatever the umask.
#[test]
fn a_new_data_dir_is_created_private() {
    use std::os::unix::fs::PermissionsExt;
    let top = super::test_support::private_tempdir();
    let data = top.path().join("above").join("data");
    prepare_data_dir(&data).unwrap();
    for dir in [top.path().join("above"), data.clone()] {
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", dir.display());
    }
    write_host_json(
        &data.join("host.json"),
        &HostJson {
            token: Some("secret".into()),
            ..HostJson::default()
        },
    )
    .unwrap();
}

// Final review 317a85e9ec finding 2: a data dir whose ACL lets others add or delete entries is
// refused like a group-writable one.
#[cfg(target_os = "macos")]
#[test]
fn host_json_is_refused_where_an_acl_lets_others_change_the_data_dir() {
    let dir = super::test_support::private_tempdir();
    let ok = std::process::Command::new("/bin/chmod")
        .args(["+a", "group:everyone allow add_file,delete_child"])
        .arg(dir.path())
        .status()
        .unwrap();
    assert!(ok.success());
    let path = dir.path().join("host.json");
    let record = HostJson {
        token: Some("secret".into()),
        ..HostJson::default()
    };
    assert!(write_host_json(&path, &record).is_err());
    assert!(!path.exists());
    // A read-only entry for others is not a change right.
    let _ = std::process::Command::new("/bin/chmod")
        .arg("-N")
        .arg(dir.path())
        .status();
    let _ = std::process::Command::new("/bin/chmod")
        .args(["+a", "group:everyone allow list,search"])
        .arg(dir.path())
        .status();
    write_host_json(&path, &record).unwrap();
}

// Final review f8e1ffddc3 finding 1: an inherited write ACL counts, and a symlinked data dir is
// checked at its target.
#[cfg(target_os = "macos")]
#[test]
fn inherited_acls_and_symlinked_data_dirs_are_checked_at_the_real_folder() {
    let top = super::test_support::private_tempdir();
    let ok = std::process::Command::new("/bin/chmod")
        .args([
            "+a",
            "group:everyone allow add_file,delete_child,directory_inherit",
        ])
        .arg(top.path())
        .status()
        .unwrap();
    assert!(ok.success());
    let data = top.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let listing = std::process::Command::new("/bin/ls")
        .arg("-led")
        .arg(&data)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&listing.stdout).contains("inherited allow"),
        "setup: the data dir inherits the entry"
    );
    let record = HostJson {
        token: Some("secret".into()),
        ..HostJson::default()
    };
    assert!(write_host_json(&data.join("host.json"), &record).is_err());
    // A symlink to a folder with a direct write ACL: refused like the folder itself.
    let real = super::test_support::private_tempdir();
    let ok = std::process::Command::new("/bin/chmod")
        .args(["+a", "group:everyone allow add_file,delete_child"])
        .arg(real.path())
        .status()
        .unwrap();
    assert!(ok.success());
    let links = super::test_support::private_tempdir();
    let link = links.path().join("data");
    std::os::unix::fs::symlink(real.path(), &link).unwrap();
    assert!(write_host_json(&link.join("host.json"), &record).is_err());
    assert!(!real.path().join("host.json").exists());
}

// Final review cdfd3e8de3 finding 3: a host.json that cannot be read is an error, not "nothing to
// stop".
#[test]
fn service_stop_refuses_wrong_pid_owner_or_data_dir() {
    let dir = super::test_support::private_tempdir();
    let path = dir.path().join("host.json");
    let mut record = HostJson {
        pid: 42,
        owner: HostOwner::Service,
        data_dir: dir.path().to_string_lossy().into_owned(),
        ..HostJson::default()
    };
    for (pid, owner, data) in [
        (43, HostOwner::Service, record.data_dir.clone()),
        (42, HostOwner::App, record.data_dir.clone()),
        (42, HostOwner::Service, "foreign".to_owned()),
    ] {
        record.pid = pid;
        record.owner = owner;
        record.data_dir = data;
        std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(
            request_stop_expecting(dir.path(), 42, std::time::Duration::from_secs(1))
                .unwrap_err()
                .contains("does not match")
        );
    }
}

#[test]
fn stop_reports_an_unreadable_host_json() {
    let dir = super::test_support::private_tempdir();
    assert_eq!(request_stop(dir.path()).unwrap()["stopped"], false);
    std::fs::write(dir.path().join("host.json"), b"{").unwrap();
    assert!(request_stop(dir.path()).is_err());
}

// Final review finding 4: macOS ACLs are not the mode. A data dir whose ACL makes new files
// readable by everyone must still give host.json no ACL entry at all.
#[cfg(target_os = "macos")]
#[test]
fn host_json_drops_inherited_acl_entries_on_macos() {
    let dir = super::test_support::private_tempdir();
    let ok = std::process::Command::new("/bin/chmod")
        .args(["+a", "group:everyone allow read,file_inherit"])
        .arg(dir.path())
        .status()
        .unwrap();
    assert!(ok.success());
    let acl = |p: &Path| {
        let out = std::process::Command::new("/bin/ls")
            .arg("-le")
            .arg(p)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    // The setup works: a plain new file inherits the entry.
    let plain = dir.path().join("plain");
    std::fs::write(&plain, b"x").unwrap();
    assert!(acl(&plain).contains("everyone"), "{}", acl(&plain));
    let path = dir.path().join("host.json");
    let record = HostJson {
        token: Some("secret".into()),
        ..HostJson::default()
    };
    write_host_json(&path, &record).unwrap();
    assert!(!acl(&path).contains("everyone"), "{}", acl(&path));
}

// Final review finding 9: a server that trickles its answer cannot stretch the 2 s budget.
#[test]
fn a_local_request_has_one_deadline() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut buf = [0u8; 512];
        let _ = s.read(&mut buf);
        // One byte every 500 ms: every read is fast, the whole answer is slow.
        for b in b"HTTP/1.0 200 OK\r\n\r\n{}" {
            if s.write_all(&[*b]).is_err() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
    let started = std::time::Instant::now();
    assert!(local_request(port, "GET", "/health", None).is_none());
    assert!(started.elapsed() < std::time::Duration::from_millis(2_600));
}

// Review r1 finding 5: an engine-group snapshot finishing after shutdown must not recreate
// host.json.
#[test]
fn no_snapshot_is_written_after_close() {
    let dir = super::test_support::private_tempdir();
    let path = dir.path().join("host.json");
    let base = HostJson {
        instance: "me".into(),
        ..HostJson::default()
    };
    let snapshots = HostJsonSnapshots::new(path.clone(), base);
    assert!(snapshots.write(1, Vec::new()));
    snapshots.close();
    assert!(!path.exists());
    assert!(!snapshots.write(2, Vec::new()), "late snapshot dropped");
    assert!(!path.exists());
}
