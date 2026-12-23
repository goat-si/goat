use super::test_support::fake_cfg;
use super::*;

#[test]
fn service_environment_configuration_errors_never_echo_values() {
    let secret = "config-secret-canary";
    let max = super::parse_max_runs(Some(secret)).unwrap_err();
    let settle = super::parse_auto_settle_after(Some(std::ffi::OsStr::new(secret))).unwrap_err();
    assert!(max.contains("GOAT2_MAX_RUNS") && !max.contains(secret));
    assert!(settle.contains("GOAT2_AUTO_SETTLE_AFTER_SECS") && !settle.contains(secret));
}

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
/// raise_open_file_limit, so the first reading is only a lower bound.)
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
    // Codex, Claude and the ACP engines, plus the host's SDK selection (Node Exit EH-1: Muse and
    // OpenCode native, Cursor on an available helper; engine::sdk tests cover every switch).
    let sdk = crate::engine::sdk::host_sdk_factories(dir.path());
    let mut expected = vec!["antigravity", "claudeAgent", "codex", "fx", "grok"];
    expected.extend(sdk.keys().map(String::as_str));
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

/// The host compares its phone list at the start: a value from a phone may be used then, and nothing is blocked
/// for want of a comparison.
#[tokio::test]
async fn a_started_host_has_compared_its_phones() {
    use goat2_host_mesh::secret_intake::{BurnId, BurnSource};
    let dir = super::test_support::private_tempdir();
    let running = start(fake_host(dir.path())).await.unwrap();
    let intake = running.host.secret_intake().unwrap();
    let now_ms = goat2_host_ports::thread_rules::now_ms();
    for (request_id, node) in [("own", None), ("linked", Some("hub"))] {
        let id = BurnId {
            request_id,
            thread_id: "thr_1",
            target_node_id: "me",
            canonical_origin: None,
        };
        let source = BurnSource {
            device: "phone",
            key: "key",
            node,
        };
        let ledger = intake.ledger().unwrap();
        ledger
            .check_and_burn(&id, request_id, &source, now_ms)
            .unwrap();
    }
    assert_eq!(intake.check_scope("own", now_ms), Ok(()));
    assert!(
        intake.check_scope("linked", now_ms).is_err(),
        "no Pen snapshot yet"
    );
    running.shutdown().await;
}

fn fake_host(data_dir: &std::path::Path) -> HostConfig {
    HostConfig {
        data_dir: data_dir.to_path_buf(),
        port: 0,
        ui_token: Some("t".into()),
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

/// Agents reach their tools on their own port and nothing else there, so the main port can be closed to them.
#[tokio::test]
async fn the_agent_listener_serves_what_agents_need_and_nothing_else() {
    let dir = super::test_support::private_tempdir();
    let running = start(fake_host(dir.path())).await.unwrap();
    let main = format!("http://127.0.0.1:{}", running.ready.port);
    let agents = running.agent_listener.mcp_url.clone();
    let agents = agents.strip_suffix("/mcp").unwrap().to_owned();
    assert_ne!(agents, main);
    let client = reqwest::Client::new();
    let status = async |base: &str, path: &str| {
        let sent = client.get(format!("{base}{path}")).bearer_auth("t").send();
        sent.await.unwrap().status().as_u16()
    };
    for path in ["/mcp", "/mcp/gateway/x", "/api/attachments/upload/x"] {
        assert_eq!(
            status(&agents, path).await,
            status(&main, path).await,
            "{path}"
        );
    }
    // Known there: the upload address only takes PUT and POST.
    assert_eq!(status(&agents, "/api/attachments/upload/x").await, 405);
    assert_ne!(status(&agents, "/mcp").await, 404);
    for path in [
        "/ws",
        "/health",
        "/diagnostics",
        "/help/docs",
        "/api/account/status",
        "/api/connectors/snapshot",
        "/api/fleet/drain-state",
        "/v1/bots/b/messages",
    ] {
        assert_ne!(
            status(&main, path).await,
            404,
            "{path} exists on the main port"
        );
        assert_eq!(status(&agents, path).await, 404, "{path}");
    }
    let from_elsewhere = async |base: &str| {
        let sent = client
            .get(format!("{base}/mcp"))
            .header("host", "evil.example")
            .send();
        sent.await.unwrap().status()
    };
    let refused = from_elsewhere(&agents).await;
    assert!(refused.is_client_error());
    assert_eq!(refused, from_elsewhere(&main).await);
    running.shutdown().await;
    assert!(client.get(format!("{agents}/mcp")).send().await.is_err());
}
