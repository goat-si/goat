use super::*;
#[cfg(unix)]
use serde_json::json;
use std::collections::BTreeMap;
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
fn mock_mcp_script() -> &'static str {
    // Minimal newline-delimited JSON-RPC 2.0 stdio server in POSIX sh:
    // - Reads each JSON line on stdin, extracts `"id"` (numeric or string) and `"method"`.
    // - If method == "crash_now", exits immediately with code 42 without answering.
    // - If method == "notify_then_echo", emits an unsolicited server notification first, then answers.
    // - Otherwise replies with `{"jsonrpc":"2.0","id":<id>,"result":{"pid":$$,"method":"<method>","env":"$MCP_TEST_SECRET","tag":"<tag>"}}`.
    r#"
while IFS= read -r line; do
  [ -z "$line" ] && continue
  id=$(printf '%s' "$line" | sed -n -e 's/.*"id":\("[^"]*"\).*/\1/p' -e 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  method=$(printf '%s' "$line" | sed -n 's/.*"method":"\([^"]*\)".*/\1/p')
  tag=$(printf '%s' "$line" | sed -n 's/.*"tag":"\([^"]*\)".*/\1/p')
  case "$method" in
    crash_now)
      exit 42
      ;;
    notify_then_echo)
      printf '{"jsonrpc":"2.0","method":"notifications/tools/list_changed","params":{}}\n'
      printf '{"jsonrpc":"2.0","id":%s,"result":{"pid":%s,"method":"%s","env":"%s","tag":"%s"}}\n' "$id" "$$" "$method" "${MCP_TEST_SECRET:-}" "$tag"
      ;;
    *)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"pid":%s,"method":"%s","env":"%s","tag":"%s"}}\n' "$id" "$$" "$method" "${MCP_TEST_SECRET:-}" "$tag"
      ;;
  esac
done
"#
}

/// macOS has a BSD `sed`, where `\|` is no alternation: the scripts then read an empty id and every call timed out.
/// `--posix` turns the GNU extensions off, so this fails on Linux too when a script needs one.
#[cfg(target_os = "linux")]
#[test]
fn mock_scripts_read_ids_with_posix_sed_only() {
    let script = mock_mcp_script();
    let read_id = script
        .lines()
        .find_map(|line| line.trim().strip_prefix("id="))
        .expect("the script reads an id");
    let strict = read_id.replace("| sed ", "| sed --posix ");
    assert_ne!(strict, read_id);
    for (line, id) in [
        (json!({"id": "goat-7", "method": "ping"}), r#""goat-7""#),
        (json!({"id": 42, "method": "ping"}), "42"),
    ] {
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", &format!(r#"id={strict}; printf '%s' "$id""#)])
            .env("line", line.to_string())
            .output()
            .expect("run sh");
        assert_eq!(String::from_utf8_lossy(&out.stdout), id, "{line}");
    }
    assert_eq!(
        include_str!("stdio_pool_tests.rs").matches(read_id).count(),
        3,
        "every fake server reads its id the same way"
    );
}

#[cfg(unix)]
fn mock_spec(
    cwd: &Path,
    secret: &str,
    principal: &str,
    workspace: &str,
    sandbox: &str,
) -> StdioServerSpec {
    StdioServerSpec {
        server_name: "echo-mcp".to_owned(),
        command: "/bin/sh".to_owned(),
        args: vec!["-c".to_owned(), mock_mcp_script().to_owned()],
        cwd: cwd.to_path_buf(),
        env: BTreeMap::from([("MCP_TEST_SECRET".to_owned(), secret.to_owned())]),
        env_secret_refs: BTreeMap::new(),
        secret_spawn_context: None,
        trust_partition: TrustPartition::new(principal, workspace, sandbox),
        inherit_minimal_env: true,
    }
}

#[cfg(unix)]
async fn wait_until<F>(pool: &SharedMcpStdioPool, timeout: Duration, mut pred: F)
where
    F: FnMut(&PoolStatsSnapshot) -> bool,
{
    let mut rx = pool.subscribe_changes();
    let deadline = tokio::time::timeout(timeout, async {
        loop {
            let snap = pool.stats();
            if pred(&snap) {
                return;
            }
            if rx.changed().await.is_err() {
                break;
            }
        }
    });
    assert!(
        deadline.await.is_ok(),
        "timed out waiting for pool state condition; latest stats={:?}",
        pool.stats()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn identical_keys_share_one_subprocess_and_multiplex_colliding_request_ids() {
    let dir = tempfile::tempdir().unwrap();
    let pool = SharedMcpStdioPool::new(StdioPoolConfig {
        idle_ttl: Duration::from_secs(30),
        request_timeout: Duration::from_secs(5),
        ..Default::default()
    })
    .unwrap();

    let spec_a = mock_spec(dir.path(), "secret-token-alpha", "user-1", "ws-1", "strict");
    let spec_b = mock_spec(dir.path(), "secret-token-alpha", "user-1", "ws-1", "strict");

    // Concurrent acquires for the identical key must race-free share ONE subprocess.
    let (lease_a, lease_b) = tokio::try_join!(pool.acquire(spec_a), pool.acquire(spec_b)).unwrap();
    assert_eq!(lease_a.key(), lease_b.key());
    let pid_a = lease_a.pid().expect("running pid");
    assert_eq!(pid_a, lease_b.pid().expect("running pid"));

    // Both leases send colliding logical JSON-RPC id=1 concurrently; responses must not cross-talk.
    let req_a = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "notify_then_echo",
        "params": { "tag": "caller-a" }
    });
    let req_b = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "tag": "caller-b" }
    });
    let (resp_a, resp_b) = tokio::try_join!(
        lease_a.forward_jsonrpc(req_a),
        lease_b.forward_jsonrpc(req_b)
    )
    .unwrap();

    assert_eq!(resp_a["id"], json!(1));
    assert_eq!(resp_a["result"]["tag"], json!("caller-a"));
    assert_eq!(resp_a["result"]["pid"].as_u64(), Some(u64::from(pid_a)));

    assert_eq!(resp_b["id"], json!(1));
    assert_eq!(resp_b["result"]["tag"], json!("caller-b"));
    assert_eq!(resp_b["result"]["pid"].as_u64(), Some(u64::from(pid_a)));

    let stats = pool.stats();
    assert_eq!(stats.active_servers, 1);
    assert_eq!(stats.total_spawns, 1);
    assert_eq!(stats.total_reuses, 1);
    assert_eq!(stats.servers.len(), 1);
    assert_eq!(stats.servers[0].active_leases, 2);

    // Verify zero secret leakage in Debug and stats JSON.
    let debug_key = format!("{:?}", lease_a.key());
    let stats_json = serde_json::to_string(&stats).unwrap();
    assert!(!debug_key.contains("secret-token-alpha"));
    assert!(!stats_json.contains("secret-token-alpha"));

    drop(lease_a);
    drop(lease_b);
    pool.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn differing_env_cwd_or_trust_partition_strictly_isolates_subprocesses() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let pool = SharedMcpStdioPool::new(StdioPoolConfig {
        idle_ttl: Duration::from_secs(30),
        request_timeout: Duration::from_secs(5),
        ..Default::default()
    })
    .unwrap();

    let base = mock_spec(dir_a.path(), "secret-1", "user-1", "ws-1", "strict");
    let diff_env = mock_spec(dir_a.path(), "secret-2", "user-1", "ws-1", "strict");
    let diff_cwd = mock_spec(dir_b.path(), "secret-1", "user-1", "ws-1", "strict");
    let diff_principal = mock_spec(dir_a.path(), "secret-1", "user-2", "ws-1", "strict");
    let diff_workspace = mock_spec(dir_a.path(), "secret-1", "user-1", "ws-2", "strict");
    let diff_sandbox = mock_spec(dir_a.path(), "secret-1", "user-1", "ws-1", "permissive");

    let l_base = pool.acquire(base).await.unwrap();
    let l_env = pool.acquire(diff_env).await.unwrap();
    let l_cwd = pool.acquire(diff_cwd).await.unwrap();
    let l_principal = pool.acquire(diff_principal).await.unwrap();
    let l_workspace = pool.acquire(diff_workspace).await.unwrap();
    let l_sandbox = pool.acquire(diff_sandbox).await.unwrap();

    let leases = [
        &l_base,
        &l_env,
        &l_cwd,
        &l_principal,
        &l_workspace,
        &l_sandbox,
    ];
    let mut pids = std::collections::HashSet::new();
    let mut keys = std::collections::HashSet::new();
    for lease in leases {
        assert!(keys.insert(lease.key().clone()), "keys must be distinct");
        let pid = lease.pid().expect("pid");
        assert!(
            pids.insert(pid),
            "each isolated partition needs its own PID"
        );
    }

    // Confirm each process actually observed its own isolated env secret.
    let r_base = l_base.request("ping", json!({"tag": "b"})).await.unwrap();
    let r_env = l_env.request("ping", json!({"tag": "e"})).await.unwrap();
    assert_eq!(r_base["env"], json!("secret-1"));
    assert_eq!(r_env["env"], json!("secret-2"));

    let stats = pool.stats();
    assert_eq!(stats.active_servers, 6);
    assert_eq!(stats.total_spawns, 6);
    assert_eq!(stats.total_reuses, 0);

    drop(l_base);
    drop(l_env);
    drop(l_cwd);
    drop(l_principal);
    drop(l_workspace);
    drop(l_sandbox);
    pool.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn ref_count_drop_triggers_idle_teardown_and_reacquire_spawns_fresh_process() {
    let dir = tempfile::tempdir().unwrap();
    let pool = SharedMcpStdioPool::new(StdioPoolConfig {
        idle_ttl: Duration::from_millis(50),
        shutdown_grace: Duration::from_secs(2),
        request_timeout: Duration::from_secs(5),
        ..Default::default()
    })
    .unwrap();

    let spec = mock_spec(dir.path(), "secret-idle", "user-1", "ws-1", "strict");
    let lease_1 = pool.acquire(spec.clone()).await.unwrap();
    let lease_2 = pool.acquire(spec.clone()).await.unwrap();
    let pid_1 = lease_1.pid().expect("pid_1");
    assert_eq!(pid_1, lease_2.pid().expect("pid_2"));

    // Confirm server is responsive before dropping leases.
    let echo = lease_1
        .request("ping", json!({"tag": "warm"}))
        .await
        .unwrap();
    assert_eq!(echo["pid"].as_u64(), Some(u64::from(pid_1)));

    // Drop first lease: ref-count drops 2 -> 1, subprocess MUST stay alive.
    drop(lease_1);
    let stats_mid = pool.stats();
    assert_eq!(stats_mid.active_servers, 1);
    assert_eq!(stats_mid.servers[0].active_leases, 1);

    // Drop final lease: ref-count drops 1 -> 0 -> idle teardown triggers cleanly.
    drop(lease_2);
    wait_until(&pool, Duration::from_secs(5), |s| {
        s.active_servers == 0 && s.total_idle_teardowns == 1
    })
    .await;

    // Next acquire spawns a fresh subprocess with a new PID.
    let lease_3 = pool.acquire(spec).await.unwrap();
    let pid_3 = lease_3.pid().expect("pid_3");
    assert_ne!(pid_3, pid_1);
    let echo_3 = lease_3
        .request("ping", json!({"tag": "after-idle"}))
        .await
        .unwrap();
    assert_eq!(echo_3["pid"].as_u64(), Some(u64::from(pid_3)));
    assert_eq!(pool.stats().total_spawns, 2);

    drop(lease_3);
    pool.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn subprocess_crash_evicts_cleanly_and_respawns_shared_process_on_next_call() {
    let dir = tempfile::tempdir().unwrap();
    let pool = SharedMcpStdioPool::new(StdioPoolConfig {
        idle_ttl: Duration::from_secs(30),
        request_timeout: Duration::from_secs(5),
        ..Default::default()
    })
    .unwrap();

    let spec = mock_spec(dir.path(), "secret-crash", "user-1", "ws-1", "strict");
    let lease_a = pool.acquire(spec.clone()).await.unwrap();
    let lease_b = pool.acquire(spec.clone()).await.unwrap();
    let pid_before = lease_a.pid().expect("pid before");
    assert_eq!(pid_before, lease_b.pid().expect("pid before b"));

    // Prime the child so we know its shell loop is active.
    let ok = lease_a
        .request("ping", json!({"tag": "pre-crash"}))
        .await
        .unwrap();
    assert_eq!(ok["pid"].as_u64(), Some(u64::from(pid_before)));

    // Trigger an abrupt crash inside the child. In-flight call MUST fail closed with ProcessCrashed.
    let err = lease_a
        .request("crash_now", json!({}))
        .await
        .expect_err("crash must fail in-flight call");
    assert!(
        matches!(err, StdioPoolError::ProcessCrashed { .. }),
        "expected ProcessCrashed, got {err:?}"
    );

    // Wait for automatic crash eviction to clear the dead slot from the pool.
    wait_until(&pool, Duration::from_secs(5), |s| {
        s.active_servers == 0 && s.total_evictions >= 1
    })
    .await;

    // Next calls on BOTH surviving leases transparently rebind onto ONE shared respawned subprocess.
    let (resp_a, resp_b) = tokio::try_join!(
        lease_a.request("ping", json!({"tag": "post-a"})),
        lease_b.request("ping", json!({"tag": "post-b"}))
    )
    .unwrap();
    let pid_after_a = lease_a.pid().expect("pid after a");
    let pid_after_b = lease_b.pid().expect("pid after b");
    assert_ne!(pid_after_a, pid_before, "respawn must produce a new PID");
    assert_eq!(
        pid_after_a, pid_after_b,
        "surviving leases must converge onto ONE shared respawned subprocess"
    );
    assert_eq!(resp_a["pid"].as_u64(), Some(u64::from(pid_after_a)));
    assert_eq!(resp_b["pid"].as_u64(), Some(u64::from(pid_after_b)));
    assert_eq!(pool.stats().active_servers, 1);
    assert_eq!(pool.stats().total_spawns, 2);

    drop(lease_a);
    drop(lease_b);
    pool.shutdown().await;
}

#[test]
fn fail_closed_validation_rejects_blank_partitions_missing_cwd_and_invalid_env_keys() {
    let dir = tempfile::tempdir().unwrap();
    let pool = SharedMcpStdioPool::with_default_config();

    let valid_spec = StdioServerSpec {
        server_name: "svc".to_owned(),
        command: "/bin/echo".to_owned(),
        args: vec![],
        cwd: dir.path().to_path_buf(),
        env: BTreeMap::from([("VALID_KEY".to_owned(), "secret-val".to_owned())]),
        env_secret_refs: BTreeMap::new(),
        secret_spawn_context: None,
        trust_partition: TrustPartition::new("user-1", "ws-1", "strict"),
        inherit_minimal_env: true,
    };
    assert!(pool.canonical_key(&valid_spec).is_ok());

    let mut blank_principal = valid_spec.clone();
    blank_principal.trust_partition.principal_id = "   ".to_owned();
    assert!(matches!(
        pool.canonical_key(&blank_principal),
        Err(StdioPoolError::InvalidSpec(_))
    ));

    let mut blank_workspace = valid_spec.clone();
    blank_workspace.trust_partition.workspace_scope.clear();
    assert!(matches!(
        pool.canonical_key(&blank_workspace),
        Err(StdioPoolError::InvalidSpec(_))
    ));

    let mut blank_sandbox = valid_spec.clone();
    blank_sandbox.trust_partition.sandbox_profile.clear();
    assert!(matches!(
        pool.canonical_key(&blank_sandbox),
        Err(StdioPoolError::InvalidSpec(_))
    ));

    let mut missing_cwd = valid_spec.clone();
    missing_cwd.cwd = dir.path().join("does-not-exist");
    assert!(matches!(
        pool.canonical_key(&missing_cwd),
        Err(StdioPoolError::InvalidSpec(_))
    ));

    let mut bad_env_key = valid_spec.clone();
    bad_env_key
        .env
        .insert("1INVALID-KEY".to_owned(), "value".to_owned());
    assert!(matches!(
        pool.canonical_key(&bad_env_key),
        Err(StdioPoolError::InvalidSpec(_))
    ));

    let mut nul_env_val = valid_spec;
    nul_env_val
        .env
        .insert("SAFE_KEY".to_owned(), "bad\0val".to_owned());
    assert!(matches!(
        pool.canonical_key(&nul_env_val),
        Err(StdioPoolError::InvalidSpec(_))
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn forward_jsonrpc_rejects_missing_or_null_id_and_drop_outside_runtime_does_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    let pool = SharedMcpStdioPool::new(StdioPoolConfig {
        idle_ttl: Duration::from_millis(50),
        request_timeout: Duration::from_secs(5),
        ..Default::default()
    })
    .unwrap();
    let spec = mock_spec(dir.path(), "secret-drop", "user-1", "ws-1", "strict");
    let lease = pool.acquire(spec).await.unwrap();

    // Missing or null id is rejected fail-closed instead of hanging until timeout.
    assert!(matches!(
        lease
            .forward_jsonrpc(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await,
        Err(StdioPoolError::InvalidRequest(_))
    ));
    assert!(matches!(
        lease
            .forward_jsonrpc(json!({"jsonrpc": "2.0", "id": null, "method": "ping"}))
            .await,
        Err(StdioPoolError::InvalidRequest(_))
    ));

    // Dropping the lease on an OS thread outside Tokio must NEVER panic.
    let join = std::thread::spawn(move || {
        drop(lease);
    });
    join.join()
        .expect("drop outside Tokio runtime must not panic");

    wait_until(&pool, Duration::from_secs(5), |s| {
        s.active_servers == 0 && s.total_idle_teardowns == 1
    })
    .await;
    pool.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn reacquiring_before_idle_ttl_cancels_teardown_and_reuses_same_pid() {
    let dir = tempfile::tempdir().unwrap();
    let pool = SharedMcpStdioPool::new(StdioPoolConfig {
        idle_ttl: Duration::from_secs(30),
        request_timeout: Duration::from_secs(5),
        ..Default::default()
    })
    .unwrap();

    let spec = mock_spec(dir.path(), "secret-warm", "user-1", "ws-1", "strict");
    let lease_1 = pool.acquire(spec.clone()).await.unwrap();
    let pid_1 = lease_1.pid().expect("pid_1");
    let _ = lease_1
        .request("ping", json!({"tag": "first"}))
        .await
        .unwrap();

    // Drop to 0 leases (arms 30s idle timer), then immediately re-acquire before TTL expires.
    drop(lease_1);
    let lease_2 = pool.acquire(spec).await.unwrap();
    assert_eq!(
        lease_2.pid(),
        Some(pid_1),
        "re-acquire before idle TTL must reuse the warm subprocess"
    );
    let stats = pool.stats();
    assert_eq!(stats.total_spawns, 1);
    assert_eq!(stats.total_reuses, 1);
    assert_eq!(stats.total_idle_teardowns, 0);

    drop(lease_2);
    pool.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn capacity_limit_rejects_excess_keys_and_recovers_after_idle_teardown() {
    let dir = tempfile::tempdir().unwrap();
    let pool = SharedMcpStdioPool::new(StdioPoolConfig {
        idle_ttl: Duration::from_millis(40),
        max_pooled_servers: 1,
        request_timeout: Duration::from_secs(5),
        ..Default::default()
    })
    .unwrap();

    let spec_1 = mock_spec(dir.path(), "s1", "user-1", "ws-1", "strict");
    let spec_2 = mock_spec(dir.path(), "s2", "user-2", "ws-1", "strict");

    let lease_1 = pool.acquire(spec_1).await.unwrap();
    assert!(matches!(
        pool.acquire(spec_2.clone()).await,
        Err(StdioPoolError::CapacityExceeded {
            max_pooled_servers: 1
        })
    ));

    drop(lease_1);
    wait_until(&pool, Duration::from_secs(5), |s| s.active_servers == 0).await;

    let lease_2 = pool.acquire(spec_2).await.unwrap();
    assert!(lease_2.pid().is_some());
    drop(lease_2);
    pool.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn child_env_is_cleared_so_unrelated_host_env_is_not_inherited() {
    let dir = tempfile::tempdir().unwrap();
    let pool = SharedMcpStdioPool::new(StdioPoolConfig {
        idle_ttl: Duration::from_secs(30),
        request_timeout: Duration::from_secs(5),
        ..Default::default()
    })
    .unwrap();

    // Script echoes whether a typical host secret var (HOME / USER / GOAT2_TOKEN) leaked.
    let probe_script = r#"
while IFS= read -r line; do
  [ -z "$line" ] && continue
  id=$(printf '%s' "$line" | sed -n -e 's/.*"id":\("[^"]*"\).*/\1/p' -e 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  printf '{"jsonrpc":"2.0","id":%s,"result":{"home":"%s","allowed":"%s"}}\n' "$id" "${HOME:-}" "${ALLOWED_VAR:-}"
done
"#;
    let spec = StdioServerSpec {
        server_name: "env-hygiene".to_owned(),
        command: "/bin/sh".to_owned(),
        args: vec!["-c".to_owned(), probe_script.to_owned()],
        cwd: dir.path().to_path_buf(),
        env: BTreeMap::from([("ALLOWED_VAR".to_owned(), "present".to_owned())]),
        env_secret_refs: BTreeMap::new(),
        secret_spawn_context: None,
        trust_partition: TrustPartition::new("user-1", "ws-1", "strict"),
        inherit_minimal_env: true,
    };

    let lease = pool.acquire(spec).await.unwrap();
    let res = lease.request("check", json!({})).await.unwrap();
    assert_eq!(res["allowed"], json!("present"));
    assert_eq!(
        res["home"],
        json!(""),
        "non-allowlisted host env vars must not leak into pooled stdio subprocesses"
    );

    drop(lease);
    pool.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn timed_out_request_removes_pending_entry_and_dead_slot_fails_registration_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let pool = SharedMcpStdioPool::new(StdioPoolConfig {
        idle_ttl: Duration::from_secs(30),
        request_timeout: Duration::from_millis(80),
        ..Default::default()
    })
    .unwrap();

    // Server answers "ping" immediately and ignores "drop_reply" (never replies).
    let script = r#"
while IFS= read -r line; do
  [ -z "$line" ] && continue
  id=$(printf '%s' "$line" | sed -n -e 's/.*"id":\("[^"]*"\).*/\1/p' -e 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  method=$(printf '%s' "$line" | sed -n 's/.*"method":"\([^"]*\)".*/\1/p')
  if [ "$method" = "drop_reply" ]; then
    continue
  fi
  printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$id"
done
"#;
    let spec = StdioServerSpec {
        server_name: "timeout-mcp".to_owned(),
        command: "/bin/sh".to_owned(),
        args: vec!["-c".to_owned(), script.to_owned()],
        cwd: dir.path().to_path_buf(),
        env: BTreeMap::new(),
        env_secret_refs: BTreeMap::new(),
        secret_spawn_context: None,
        trust_partition: TrustPartition::new("user-1", "ws-1", "strict"),
        inherit_minimal_env: true,
    };

    let lease = pool.acquire(spec).await.unwrap();
    // Confirm child is ready before arming the short timeout.
    let ok = lease.request("ping", json!({})).await.unwrap();
    assert_eq!(ok["ok"], json!(true));

    let err = lease
        .request("drop_reply", json!({}))
        .await
        .expect_err("silent method must time out");
    assert!(matches!(err, StdioPoolError::RequestTimedOut { .. }));

    // Verify zero leaked entries in `slot.pending.requests` and `in_flight == 0`.
    let slot = lease.slot.lock().unwrap().clone();
    {
        let pending = slot.pending.lock().unwrap();
        assert!(
            pending.requests.is_empty(),
            "timed-out request must be removed from pending map"
        );
    }
    assert_eq!(pool.stats().servers[0].in_flight, 0);

    // Marking slot dead must reject subsequent pending registrations immediately without waiting.
    slot.fail_all_pending("synthetic crash");
    let (tx, _rx) = oneshot::channel();
    assert!(matches!(
        slot.register_pending("late-wire-id".to_owned(), tx),
        Err(StdioPoolError::ProcessCrashed { .. })
    ));

    drop(lease);
    pool.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn stdio_pool_resolves_secret_ref_strictly_at_spawn_time_and_fails_closed_on_revocation_or_wrong_caller()
 {
    use goat2_host_secrets::mcp_env_ref::{
        McpEnvSecretError, McpEnvSecretResolver, McpEnvSpawnContext, McpSpawnCaller,
    };
    use goat2_host_secrets::requests::ZeroizingString;
    use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

    const CANARY: &str = "spawn-time-secret-canary-7731";

    struct MockResolver {
        revoked: AtomicBool,
        expected_revision: u64,
    }

    impl McpEnvSecretResolver for MockResolver {
        fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
            self
        }

        fn is_secret_ref_active_for_caller(
            &self,
            secret_ref: &str,
            ctx: &McpEnvSpawnContext,
            _now_ms: i64,
        ) -> Result<(), McpEnvSecretError> {
            if secret_ref != "mcp-bound:0123456789abcdef0123456789abcdef" {
                return Err(McpEnvSecretError::Missing);
            }
            if self.revoked.load(AtomicOrdering::SeqCst) {
                return Err(McpEnvSecretError::Revoked);
            }
            if ctx.caller != McpSpawnCaller::Bot("bot_allowed".to_owned()) {
                return Err(McpEnvSecretError::CallerNotAllowed);
            }
            if ctx.config_revision != self.expected_revision {
                return Err(McpEnvSecretError::ConfigRevisionMismatch);
            }
            Ok(())
        }

        fn resolve_env_secret(
            &self,
            secret_ref: &str,
            ctx: &McpEnvSpawnContext,
            _now_ms: i64,
        ) -> Result<ZeroizingString, McpEnvSecretError> {
            self.is_secret_ref_active_for_caller(secret_ref, ctx, _now_ms)?;
            Ok(ZeroizingString::new(CANARY))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let resolver = Arc::new(MockResolver {
        revoked: AtomicBool::new(false),
        expected_revision: 42,
    });
    let pool = SharedMcpStdioPool::with_secret_resolver(
        StdioPoolConfig {
            idle_ttl: Duration::from_secs(30),
            ..Default::default()
        },
        Arc::clone(&resolver) as Arc<dyn McpEnvSecretResolver>,
    )
    .unwrap();

    let make_spec = |caller: McpSpawnCaller, secret_ref: &str, rev: u64| StdioServerSpec {
        server_name: "secret-ref-mcp".to_owned(),
        command: "/bin/sh".to_owned(),
        args: vec!["-c".to_owned(), mock_mcp_script().to_owned()],
        cwd: dir.path().to_path_buf(),
        env: BTreeMap::new(),
        env_secret_refs: BTreeMap::from([("MCP_TEST_SECRET".to_owned(), secret_ref.to_owned())]),
        secret_spawn_context: Some(StdioSecretSpawnContext {
            config_revision: rev,
            caller,
            run_id: None,
        }),
        trust_partition: TrustPartition::new("user-1", "ws-1", "strict"),
        inherit_minimal_env: true,
    };

    // 1. Authorized caller spawns child and receives the secret strictly in child env;
    //    spec/key/stats NEVER hold plaintext.
    let ok_spec = make_spec(
        McpSpawnCaller::Bot("bot_allowed".into()),
        "mcp-bound:0123456789abcdef0123456789abcdef",
        42,
    );
    let key = pool.canonical_key(&ok_spec).unwrap();
    assert!(!format!("{ok_spec:?}").contains(CANARY));
    assert!(!format!("{key:?}").contains(CANARY));

    let lease = pool.acquire(ok_spec.clone()).await.unwrap();
    let res = lease.request("echo", json!({})).await.unwrap();
    assert_eq!(res["env"], json!(CANARY));
    let stats_json = serde_json::to_string(&pool.stats()).unwrap();
    assert!(!stats_json.contains(CANARY));

    // 2. Wrong caller fails closed (distinct pool key, never shares allowed caller's subprocess!).
    let wrong_caller_spec = make_spec(
        McpSpawnCaller::Bot("bot_denied".into()),
        "mcp-bound:0123456789abcdef0123456789abcdef",
        42,
    );
    assert_ne!(pool.canonical_key(&wrong_caller_spec).unwrap(), key);
    let err = pool
        .acquire(wrong_caller_spec)
        .await
        .err()
        .expect("wrong caller should fail closed");
    assert!(matches!(err, StdioPoolError::SecretRefUnavailable { .. }));
    assert!(!err.to_string().contains(CANARY));

    // 3. Missing ref fails closed.
    let missing_spec = make_spec(
        McpSpawnCaller::Bot("bot_allowed".into()),
        "mcp-bound:ffffffffffffffffffffffffffffffff",
        42,
    );
    let err = pool
        .acquire(missing_spec)
        .await
        .err()
        .expect("missing ref should fail closed");
    assert!(matches!(err, StdioPoolError::SecretRefUnavailable { .. }));

    // 4. Config revision mismatch fails closed.
    let drifted_spec = make_spec(
        McpSpawnCaller::Bot("bot_allowed".into()),
        "mcp-bound:0123456789abcdef0123456789abcdef",
        43,
    );
    let err = pool
        .acquire(drifted_spec)
        .await
        .err()
        .expect("drifted revision should fail closed");
    assert!(matches!(err, StdioPoolError::SecretRefUnavailable { .. }));

    // 5. P2-7: Revocation evicts an ALREADY-RUNNING pooled child immediately on next acquire!
    resolver.revoked.store(true, AtomicOrdering::SeqCst);
    let err = pool
        .acquire(ok_spec.clone())
        .await
        .err()
        .expect("revoked ref must evict warm pooled child and fail closed");
    assert!(matches!(err, StdioPoolError::SecretRefUnavailable { .. }));
    drop(lease);
    pool.shutdown().await;
    let pool2 = SharedMcpStdioPool::with_secret_resolver(
        StdioPoolConfig::default(),
        resolver as Arc<dyn McpEnvSecretResolver>,
    )
    .unwrap();
    let err = pool2
        .acquire(ok_spec)
        .await
        .err()
        .expect("revoked ref should fail closed on fresh pool");
    assert!(matches!(err, StdioPoolError::SecretRefUnavailable { .. }));
    pool2.shutdown().await;
}
