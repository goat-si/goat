//! `host.json`, the owner log, stop, detach and status through the facade's public server API. Moved out of the server's
//! unit tests; the cases that need its private parsers and process checks stay there.
#![cfg(unix)]

use std::path::Path;

use goat2_host::config::{EngineChoice, HostConfig, HostOwner};
use goat2_host::server::*;
use goat2_host::store::LaneAStore;
use goat2_host_kit::data_dir::prepare_data_dir;
use goat2_host_service::host_process::{local_request, private_staging_dir};
use goat2_host_testkit::private_tempdir;
use serde_json::json;

fn fake_cfg(dir: &Path, port: u16) -> HostConfig {
    HostConfig {
        data_dir: dir.to_path_buf(),
        port,
        ui_token: None,
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: HostOwner::App,
        owner_id: None,
    }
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

/// A host restarted in one process (as the host tests do): the previous host's last `Host`
/// clone is dropped by a task on this current-thread runtime after `shutdown` returned, which
/// releases the store lock. The new host waits for that lock without blocking the runtime, so
/// the task runs and the restart is not refused as `AlreadyRunning`.
#[tokio::test]
async fn a_restart_waits_for_a_runtime_task_that_drops_the_previous_host() {
    let dir = private_tempdir();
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
    use goat2_contracts::{
        EngineConfig, FollowUpMode, LogEvent, RunId, RunStarted, ThreadCreated, ThreadId,
        ThreadKind,
    };
    use goat2_host::store::ThreadStore;
    let dir = private_tempdir();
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
            google_workspace_connectors: None,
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
    // discipline-allow: test-fixed-sleep moved from server/tests.rs; negative check that a cancelled start leaves no lock waiter
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_store, report) = LaneAStore::open(dir.path()).unwrap();
    assert!(
        report.settled.iter().any(|s| s.thread_id == id.as_str()),
        "{}",
        serde_json::to_value(&report).unwrap()
    );
}

#[test]
fn a_late_older_snapshot_never_replaces_a_newer_one() {
    let dir = private_tempdir();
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
    let dir = private_tempdir();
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

// Lane R-L slice 1b: the ownership proof the app checks before replacing a host (v1 owner
// log + runtime record): the owner log's last line, host.json and /health name the same start
// and the app install that started it; a second start appends its own line.
#[tokio::test]
async fn owner_log_host_json_and_health_name_the_app_that_started_the_host() {
    let dir = private_tempdir();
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
    let dir = private_tempdir();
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
    let other_dir = private_tempdir();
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
    let dir = private_tempdir();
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
#[test]
fn host_json_is_private_even_over_a_planted_temp_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = private_tempdir();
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
    let dir = private_tempdir();
    // (The success path runs the real binary: tests/stop_cli.rs.)
    // A record whose port is answered by another server: nothing is sent, it keeps running.
    let other_dir = private_tempdir();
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
#[test]
fn host_json_is_staged_in_a_fresh_private_folder() {
    use std::os::unix::fs::PermissionsExt;
    let dir = private_tempdir();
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
    let dir = private_tempdir();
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
    let dir = private_tempdir();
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
    let dir = private_tempdir();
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
    let top = private_tempdir();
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
    let top = private_tempdir();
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
    let dir = private_tempdir();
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
    let top = private_tempdir();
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
    let real = private_tempdir();
    let ok = std::process::Command::new("/bin/chmod")
        .args(["+a", "group:everyone allow add_file,delete_child"])
        .arg(real.path())
        .status()
        .unwrap();
    assert!(ok.success());
    let links = private_tempdir();
    let link = links.path().join("data");
    std::os::unix::fs::symlink(real.path(), &link).unwrap();
    assert!(write_host_json(&link.join("host.json"), &record).is_err());
    assert!(!real.path().join("host.json").exists());
}

// Final review cdfd3e8de3 finding 3: a host.json that cannot be read is an error, not "nothing to
// stop".
#[test]
fn service_stop_refuses_wrong_pid_owner_or_data_dir() {
    let dir = private_tempdir();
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
    let dir = private_tempdir();
    assert_eq!(request_stop(dir.path()).unwrap()["stopped"], false);
    std::fs::write(dir.path().join("host.json"), b"{").unwrap();
    assert!(request_stop(dir.path()).is_err());
}

// Final review finding 4: macOS ACLs are not the mode. A data dir whose ACL makes new files
// readable by everyone must still give host.json no ACL entry at all.
#[cfg(target_os = "macos")]
#[test]
fn host_json_drops_inherited_acl_entries_on_macos() {
    let dir = private_tempdir();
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
            // discipline-allow: test-fixed-sleep moved from server/tests.rs; slow-drip TCP fixture trickles 1 byte per 500ms to test deadline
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
    let dir = private_tempdir();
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
