use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

async fn accept_tagged(listener: &UnixListener) -> (u8, UnixStream) {
    let (mut stream, _) = tokio::time::timeout(Duration::from_secs(10), listener.accept())
        .await
        .expect("timed out waiting for fake CLI rendezvous")
        .expect("accept failed");
    let tag = tokio::time::timeout(Duration::from_secs(10), stream.read_u8())
        .await
        .expect("timed out reading fake CLI tag")
        .expect("read tag failed");
    (tag, stream)
}

#[tokio::test]
async fn version_and_initialize_run_in_parallel() {
    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("barrier.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let fake_cli = dir.path().join("fake-claude");
    let script = r#"#!/usr/bin/env python3
import json, os, socket, sys

args = sys.argv[1:]
sock_path = os.environ.get("TEST_BARRIER_SOCK")

def rendezvous(tag):
    if not sock_path:
        return
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(30)
        s.connect(sock_path)
        s.sendall(tag)
        s.recv(1)

if args == ["--version"]:
    rendezvous(b"v")
    print("2.1.332 (Claude Code)")
    sys.exit(0)

if args == ["auth", "status"]:
    print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty"}))
    sys.exit(0)

rendezvous(b"i")
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") != "control_request":
        continue
    rid = frame["request_id"]
    sub = frame["request"].get("subtype")
    if sub == "initialize":
        resp = {
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": rid,
                "response": {
                    "commands": [{"name": "parallel-cmd", "description": "Discovered in parallel"}],
                    "models": [{"value": "gateway/parallel-1", "displayName": "Parallel 1"}],
                },
            },
        }
    elif sub == "get_usage":
        resp = {
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": rid,
                "response": {"rate_limits_available": False},
            },
        }
    else:
        resp = {"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": "unexpected"}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;
    install_fake_cli(&fake_cli, script);

    let mut opts = LaunchOptions {
        binary: fake_cli,
        ..LaunchOptions::default()
    };
    opts.env
        .push(("CLAUDE_CONFIG_DIR".into(), dir.path().display().to_string()));
    opts.env
        .push(("TEST_BARRIER_SOCK".into(), sock_path.display().to_string()));
    for key in [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ] {
        opts.env.push((key.into(), String::new()));
    }

    let instance_id = ProviderInstanceId::new("claudeAgent");
    let probe_task = tokio::spawn(async move { probe_with_usage(&opts, &instance_id).await });

    // Both `--version` and the `initialize` probe must connect before either is released.
    // Sequential execution would block forever waiting for the second connection.
    let (tag1, mut conn1) = accept_tagged(&listener).await;
    let (tag2, mut conn2) = accept_tagged(&listener).await;
    let mut tags = [tag1, tag2];
    tags.sort();
    assert_eq!(
        tags,
        [b'i', b'v'],
        "expected both version and init concurrently"
    );

    conn1.write_all(b"g").await.unwrap();
    conn2.write_all(b"g").await.unwrap();
    drop(conn1);
    drop(conn2);

    let full = probe_task.await.unwrap();
    assert_eq!(full.probe.status, ServerProviderState::Ready);
    assert_eq!(full.probe.version.as_deref(), Some("2.1.332"));
    assert!(
        full.probe
            .models
            .iter()
            .any(|m| m.slug == "gateway/parallel-1")
    );
    assert!(
        full.probe
            .slash_commands
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .any(|c| c.name == "parallel-cmd")
    );
    assert_eq!(full.usage, ProbeUsageUpdate::Clear);
}

#[tokio::test]
async fn version_failure_cancels_initialize_probe_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("cancel.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let fake_cli = dir.path().join("fake-claude");
    let script = r#"#!/usr/bin/env python3
import os, socket, sys

args = sys.argv[1:]
sock_path = os.environ.get("TEST_CANCEL_SOCK")

if args == ["--version"]:
    if not sock_path:
        print("2.1.332 (Claude Code)")
        sys.exit(0)
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(30)
        s.connect(sock_path)
        s.sendall(b"v")
        s.recv(1)
    sys.exit(1)

if sock_path:
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(60)
        s.connect(sock_path)
        s.sendall(b"i")
        # Stay blocked until cancelled and killed by the probe.
        s.recv(1)
"#;
    install_fake_cli(&fake_cli, script);

    let mut opts = LaunchOptions {
        binary: fake_cli,
        ..LaunchOptions::default()
    };
    opts.env
        .push(("CLAUDE_CONFIG_DIR".into(), dir.path().display().to_string()));
    opts.env
        .push(("TEST_CANCEL_SOCK".into(), sock_path.display().to_string()));
    let instance_id = ProviderInstanceId::new("claudeAgent");

    let probe_task = tokio::spawn(async move { probe_with_usage(&opts, &instance_id).await });

    let mut version_conn = None;
    let mut init_conn = None;
    for _ in 0..2 {
        let (tag, conn) = accept_tagged(&listener).await;
        match tag {
            b'v' => version_conn = Some(conn),
            b'i' => init_conn = Some(conn),
            other => panic!("unexpected tag {other}"),
        }
    }
    let mut version_conn = version_conn.expect("version connected");
    let mut init_conn = init_conn.expect("init connected");

    // Trigger `--version` failure while leaving the `initialize` child blocked on its socket.
    version_conn.write_all(b"f").await.unwrap();
    drop(version_conn);

    // Immediate cancellation kills the `initialize` child, closing its peer socket (EOF).
    let init_eof = tokio::time::timeout(Duration::from_secs(10), init_conn.read_u8())
        .await
        .expect("initialize child was not killed promptly after version failure");
    assert!(
        init_eof.is_err(),
        "expected EOF when cancelled initialize child is killed, got {init_eof:?}"
    );

    let full = tokio::time::timeout(Duration::from_secs(10), probe_task)
        .await
        .expect("probe did not settle after version failure")
        .unwrap();
    assert_eq!(full.probe.status, ServerProviderState::Error);
    assert_eq!(full.probe.version, None);
    assert_eq!(full.usage, ProbeUsageUpdate::Clear);
}

#[tokio::test]
async fn slow_usage_timeout_preserves_initialize_capabilities_and_models() {
    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("usage.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let fake_cli = dir.path().join("fake-claude");
    let script = r#"#!/usr/bin/env python3
import json, os, socket, sys

args = sys.argv[1:]
sock_path = os.environ.get("TEST_USAGE_SOCK")

if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)

if args == ["auth", "status"]:
    print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty"}))
    sys.exit(0)

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") != "control_request":
        continue
    rid = frame["request_id"]
    sub = frame["request"].get("subtype")
    if sub == "initialize":
        resp = {
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": rid,
                "response": {
                    "account": {"email": "kept@example.com"},
                    "commands": [{"name": "keep-cmd", "description": "Kept across usage timeout"}],
                    "models": [{"value": "gateway/keep-me", "displayName": "Keep Me"}],
                },
            },
        }
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif sub == "get_usage":
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(60)
            s.connect(sock_path)
            s.sendall(b"u")
            # Block until killed by the independent usage timeout.
            s.recv(1)
"#;
    install_fake_cli(&fake_cli, script);

    let mut opts = LaunchOptions {
        binary: fake_cli,
        ..LaunchOptions::default()
    };
    opts.env
        .push(("CLAUDE_CONFIG_DIR".into(), dir.path().display().to_string()));
    opts.env
        .push(("TEST_USAGE_SOCK".into(), sock_path.display().to_string()));
    for key in [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ] {
        opts.env.push((key.into(), String::new()));
    }
    let instance_id = ProviderInstanceId::new("claudeAgent");

    let probe_task = tokio::spawn(async move {
        probe_with_usage_budget(
            &opts,
            &instance_id,
            Duration::from_secs(60),
            Duration::from_secs(15),
        )
        .await
    });

    // Wait until `initialize` and `auth status` succeeded and `get_usage` is actually in flight.
    let (tag, mut usage_conn) = accept_tagged(&listener).await;
    assert_eq!(tag, b'u');

    // Advance virtual tokio time past the independent usage timeout (8s) without touching
    // wall-clock sleeps.
    tokio::time::pause();
    tokio::time::advance(control::USAGE_PROBE_TIMEOUT + Duration::from_secs(1)).await;
    tokio::time::resume();

    let usage_eof = tokio::time::timeout(Duration::from_secs(10), usage_conn.read_u8())
        .await
        .expect("hanging get_usage child was not killed on independent timeout");
    assert!(usage_eof.is_err());

    let full = tokio::time::timeout(Duration::from_secs(10), probe_task)
        .await
        .expect("probe did not settle after usage timeout")
        .unwrap();
    assert_eq!(full.probe.status, ServerProviderState::Ready);
    assert_eq!(full.probe.auth.email.as_deref(), Some("kept@example.com"));
    assert_eq!(
        full.probe.catalog_freshness,
        Some(goat2_contracts::CatalogFreshness::Live)
    );
    assert!(
        full.probe
            .models
            .iter()
            .any(|m| m.slug == "gateway/keep-me"),
        "initialize model discovery must be preserved when get_usage times out"
    );
    assert!(
        full.probe
            .slash_commands
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .any(|c| c.name == "keep-cmd"),
        "initialize slash commands must be preserved when get_usage times out"
    );
    match full.usage {
        ProbeUsageUpdate::Snapshot(snap) => {
            assert_eq!(
                snap.status,
                Some(goat2_contracts::ProviderUsageStatus::Unavailable)
            );
            assert_eq!(
                snap.status_detail.as_deref(),
                Some("Claude rate-limits check timed out")
            );
        }
        other => panic!("expected unavailable snapshot on usage timeout, got {other:?}"),
    }
}

#[tokio::test]
async fn missing_binary_settles_as_not_installed_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("does-not-exist-claude");
    let opts = LaunchOptions {
        binary: missing,
        ..LaunchOptions::default()
    };
    let full = probe_with_usage(&opts, &ProviderInstanceId::new("claudeAgent")).await;
    assert!(!full.probe.installed);
    assert_eq!(full.probe.cli, Some(ServerProviderCli::Missing));
    assert_eq!(full.probe.status, ServerProviderState::Error);
    assert_eq!(full.usage, ProbeUsageUpdate::Clear);
}

#[tokio::test]
async fn repeated_unauthenticated_probe_skips_speculative_initialize() {
    let dir = tempfile::tempdir().unwrap();
    let init_log = dir.path().join("init_spawns.log");
    let fake_cli = dir.path().join("fake-claude");
    let script = r#"#!/usr/bin/env python3
import json, os, sys

args = sys.argv[1:]
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    print(json.dumps({"loggedIn": False}))
    sys.exit(0)
with open(os.environ["TEST_INIT_LOG"], "a") as f:
    f.write("init\n")
sys.exit(1)
"#;
    install_fake_cli(&fake_cli, script);

    let mut opts = LaunchOptions {
        binary: fake_cli,
        ..LaunchOptions::default()
    };
    opts.env
        .push(("CLAUDE_CONFIG_DIR".into(), dir.path().display().to_string()));
    opts.env
        .push(("TEST_INIT_LOG".into(), init_log.display().to_string()));
    for key in [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ] {
        opts.env.push((key.into(), String::new()));
    }

    let instance_id = ProviderInstanceId::new("claudeAgent");
    let first = probe_with_usage(&opts, &instance_id).await;
    assert_eq!(
        first.probe.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );
    let count_after_first = std::fs::read_to_string(&init_log)
        .unwrap_or_default()
        .lines()
        .count();

    let second = probe_with_usage(&opts, &instance_id).await;
    assert_eq!(
        second.probe.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );
    let count_after_second = std::fs::read_to_string(&init_log)
        .unwrap_or_default()
        .lines()
        .count();
    assert_eq!(
        count_after_second, count_after_first,
        "second probe of unchanged unauthenticated config dir must not speculatively spawn initialize"
    );
}
