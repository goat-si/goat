//! Tests for per-server MCP telemetry: parsing, attribution (including adversarial look-alikes),
//! lifecycle by generation, call accounting, bounds, privacy and a real process tree.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

const T0: i64 = 1_796_000_000_000; // a fixed registration time (ms)

fn stdio(name: &str, command: &str, args: &[&str]) -> McpServerLaunch {
    McpServerLaunch {
        name: name.to_owned(),
        provider_name: format!("{name}_goat"),
        launch: McpLaunch::Stdio {
            command: command.to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        },
    }
}

fn http(name: &str) -> McpServerLaunch {
    McpServerLaunch {
        name: name.to_owned(),
        provider_name: format!("{name}_goat"),
        launch: McpLaunch::Http,
    }
}

fn row(pid: u32, ppid: u32, sess: &str, rss_kib: u64, command: &str) -> ProcessSample {
    ProcessSample::new(pid, ppid, pid, sess, rss_kib * 1024, T0 - 500, command)
}

fn root(pid: u32) -> ProcessSample {
    ProcessSample::new(
        pid,
        1,
        pid,
        &pid.to_string(),
        100 * 1024,
        T0 - 1000,
        "codex app-server",
    )
}

fn kinds(map: &[(u32, &str)]) -> impl Fn(u32) -> ExeKind {
    let map: HashMap<u32, String> = map.iter().map(|(p, b)| (*p, (*b).to_owned())).collect();
    move |pid| {
        map.get(&pid)
            .map(|b| exe_kind_for_basename(b))
            .unwrap_or(ExeKind::OTHER)
    }
}

fn live(thread: &str, pgen: u64, pgid: u32) -> LiveEngine {
    LiveEngine {
        thread_id: thread.to_owned(),
        pgen,
        pgid: Some(pgid),
    }
}

fn server<'a>(snap: &'a McpTelemetrySnapshot, name: &str) -> &'a McpServerTelemetry {
    snap.servers
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("server {name} missing"))
}

fn table(rows: Vec<ProcessSample>) -> ProcessTable {
    ProcessTable::from_rows(rows, ProcessTableStatus::Ok)
}

#[test]
fn parses_linux_and_macos_rows_with_rss_in_bytes_and_utc_start() {
    let text = "  4242     1  4242  4242  2048 Fri Dec  4 16:46:21 2026 node /srv/a.js --x y\n\
                  77  4242    77     0     8 Sat Dec 05 01:02:03 2026 /bin/sh\n\
                garbage line\n";
    let (rows, capped) = parse_ps_samples(text);
    assert!(!capped);
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].pid, rows[0].ppid, rows[0].pgid), (4242, 1, 4242));
    assert_eq!(rows[0].rss_bytes, 2048 * 1024);
    assert_eq!(rows[0].session, "4242");
    assert_eq!(rows[0].command(), "node /srv/a.js --x y");
    let expected = DateTime::parse_from_rfc3339("2026-12-04T16:46:21Z")
        .unwrap()
        .timestamp_millis();
    assert_eq!(rows[0].started_at_ms, expected);
    assert_eq!(rows[1].session, "0");
    assert_eq!(rows[1].command(), "/bin/sh");
}

#[test]
fn parsing_stops_at_the_row_cap_and_says_so() {
    let line = "1 1 1 1 1 Fri Dec  4 16:46:21 2026 x\n";
    let text = line.repeat(MAX_PROCESS_ROWS + 1);
    let (rows, capped) = parse_ps_samples(&text);
    assert_eq!(rows.len(), MAX_PROCESS_ROWS);
    assert!(capped);
}

#[test]
fn names_server_accepts_codex_claude_and_gemini_forms_only() {
    assert!(names_server("fs_goat.read_file", "fs_goat"));
    assert!(names_server("mcp__fs_goat__read_file", "fs_goat"));
    assert!(names_server("mcp_fs_goat_read_file", "fs_goat"));
    assert!(!names_server("fs_goat.", "fs_goat"));
    assert!(!names_server("fs_goatx.read", "fs_goat"));
    assert!(!names_server("shell", "fs_goat"));
    assert!(!names_server("goat-direct.goat_call", "goat"));
}

/// The engine tree used by the attribution tests: root 100 with a configured binary server (and a
/// grandchild), an npx server launched through its node shebang, look-alikes and helpers.
fn fixture() -> (McpTelemetry, ProcessTable, impl Fn(u32) -> ExeKind) {
    let t = McpTelemetry::new();
    let config = t.session_config(
        "codex",
        true,
        &[
            stdio("fs", "node", &["/srv/fs-server.js", "--root", "/data"]),
            stdio("pkg", "npx", &["-y", "@scope/pkg"]),
            http("remote"),
        ],
    );
    t.session_registered("thr_a", 3, config, T0);
    let rows = vec![
        root(100),
        row(101, 100, "100", 1000, "node /srv/fs-server.js --root /data"),
        row(1011, 101, "100", 500, "node /srv/worker.js"),
        row(102, 100, "100", 300, "node /usr/bin/npx -y @scope/pkg"),
        // A tool command in its own session repeating the server's launch text.
        row(
            103,
            100,
            "103",
            10,
            "bash -c node /srv/fs-server.js --root /data",
        ),
        // Same session, other executable, same argument text.
        row(104, 100, "100", 10, "grep /srv/fs-server.js --root /data"),
        // A tool command in its own session running exactly the server's launch: not a candidate,
        // so it neither counts nor makes the real server ambiguous.
        row(107, 100, "107", 10, "node /srv/fs-server.js --root /data"),
        row(105, 100, "100", 40, "/opt/goat/goat2-acp-mcp-bridge"),
        row(106, 100, "100", 20, "/x/codex-code-mode-host"),
        // Not a child of the engine.
        row(200, 1, "200", 999, "node /srv/fs-server.js --root /data"),
    ];
    let k = kinds(&[
        (101, "node"),
        (102, "node"),
        (103, "bash"),
        (104, "grep"),
        (105, "goat2-acp-mcp-bridge"),
        (106, "codex-code-mode-host"),
        (107, "node"),
    ]);
    (t, table(rows), k)
}

#[test]
fn attributes_configured_launches_with_their_subtrees_and_leaves_look_alikes_unattributed() {
    let (t, table, k) = fixture();
    let snap = t.snapshot(&[live("thr_a", 3, 100)], &table, &k, T0 + 10);

    let fs = server(&snap, "fs");
    assert_eq!(fs.transport, McpTransportKind::Stdio);
    assert_eq!(fs.attribution, McpAttribution::LaunchMatch);
    assert_eq!(fs.live_sessions, 1);
    assert_eq!((fs.process_count, fs.rss_bytes), (2, 1500 * 1024));
    assert!(!fs.threads[0].ambiguous);
    assert_eq!(fs.threads[0].processes[0].pid, 101);

    let pkg = server(&snap, "pkg");
    assert_eq!((pkg.process_count, pkg.rss_bytes), (1, 300 * 1024));

    let goat = server(&snap, BUILTIN_SERVER);
    assert_eq!(goat.attribution, McpAttribution::InHost);
    assert_eq!(goat.process_count, 1);

    let remote = server(&snap, "remote");
    assert_eq!(remote.transport, McpTransportKind::Http);
    assert_eq!((remote.process_count, remote.live_sessions), (0, 1));

    let engine = &snap.engines[0];
    assert_eq!(engine.root, RootStatus::Verified);
    assert_eq!(engine.root_pid, Some(100));
    let mut unattributed: Vec<(u32, ChildCategory)> = engine
        .unattributed
        .iter()
        .map(|c| (c.pid, c.category))
        .collect();
    unattributed.sort();
    assert_eq!(
        unattributed,
        vec![
            (103, ChildCategory::Shell),
            (104, ChildCategory::Other),
            (106, ChildCategory::CodexHelper),
            (107, ChildCategory::Node),
        ]
    );
}

/// PERF-P0-09: an opted-in server runs behind the bridge's on-demand proxy
/// (`goat2-acp-mcp-bridge lazy-stdio ... -- <command> <args>`), so the engine's direct child is the
/// proxy and the real server is its grandchild. The proxy counts for the server its launch names
/// (with its reaper and server below it), never for the built-in goat server, whose bridge is the
/// only other bridge child.
#[test]
fn an_on_demand_proxy_counts_for_its_server_and_not_for_the_builtin() {
    let t = McpTelemetry::new();
    let config = t.session_config(
        "codex",
        true,
        &[
            stdio("fs", "node", &["/srv/fs-server.js", "--root", "/data"]),
            stdio("idle", "uvx", &["idle-server"]),
            stdio("dash", "uvx", &["dash-server"]),
        ],
    );
    t.session_registered("thr_a", 3, config, T0);
    let bridge = "/Applications/GOAT Nightly.app/Contents/MacOS/goat2-acp-mcp-bridge";
    let cache = "--cache /Users/me/Library/Application Support/GOAT/cache/mcp-lazy/ab.json";
    let rows = vec![
        root(100),
        // fs: proxy, its reaper and the real server it started.
        row(
            201,
            100,
            "100",
            4000,
            &format!(
                "{bridge} lazy-stdio --idle-secs 120 {cache} -- node /srv/fs-server.js --root /data"
            ),
        ),
        row(
            202,
            201,
            "100",
            1000,
            &format!("{bridge} lazy-reaper --grace-ms 3000"),
        ),
        row(
            203,
            201,
            "100",
            50_000,
            "node /srv/fs-server.js --root /data",
        ),
        // idle: the server was reclaimed, only the proxy is left.
        row(
            211,
            100,
            "100",
            3000,
            &format!("{bridge} lazy-stdio -- uvx idle-server"),
        ),
        // A proxy for a launch this session was not given.
        row(
            221,
            100,
            "100",
            2000,
            &format!("{bridge} lazy-stdio --idle-secs 120 -- node /srv/other.js"),
        ),
        // The built-in goat server's bridge (an ACP-style launch).
        row(
            231,
            100,
            "100",
            6000,
            &format!("{bridge} http://127.0.0.1:4100/mcp"),
        ),
        // A data folder whose path holds " -- ".
        row(
            241,
            100,
            "100",
            2500,
            &format!("{bridge} lazy-stdio --cache /srv/a -- b/ab.json -- uvx dash-server"),
        ),
    ];
    let k = kinds(&[
        (201, "goat2-acp-mcp-bridge"),
        (202, "goat2-acp-mcp-bridge"),
        (203, "node"),
        (211, "goat2-acp-mcp-bridge"),
        (221, "goat2-acp-mcp-bridge"),
        (231, "goat2-acp-mcp-bridge"),
        (241, "goat2-acp-mcp-bridge"),
    ]);
    let snap = t.snapshot(&[live("thr_a", 3, 100)], &table(rows), &k, T0 + 10);

    let fs = server(&snap, "fs");
    assert_eq!(
        (fs.process_count, fs.rss_bytes),
        (3, (4000 + 1000 + 50_000) * 1024)
    );
    assert_eq!(fs.threads[0].processes[0].pid, 201);
    assert!(!fs.threads[0].ambiguous);

    let idle = server(&snap, "idle");
    assert_eq!((idle.process_count, idle.rss_bytes), (1, 3000 * 1024));

    let dash = server(&snap, "dash");
    assert_eq!((dash.process_count, dash.rss_bytes), (1, 2500 * 1024));

    let goat = server(&snap, BUILTIN_SERVER);
    assert_eq!((goat.process_count, goat.rss_bytes), (1, 6000 * 1024));
    assert_eq!(goat.threads[0].processes[0].pid, 231);

    let unattributed: Vec<(u32, ChildCategory)> = snap.engines[0]
        .unattributed
        .iter()
        .map(|c| (c.pid, c.category))
        .collect();
    assert_eq!(unattributed, vec![(221, ChildCategory::Goat)]);
}

#[test]
fn two_children_matching_one_launch_attribute_neither() {
    let t = McpTelemetry::new();
    let config = t.session_config("codex", false, &[stdio("fs", "fs-server", &["--a"])]);
    t.session_registered("thr_a", 1, config, T0);
    let rows = vec![
        root(100),
        row(101, 100, "100", 10, "/bin/fs-server --a"),
        row(102, 100, "100", 10, "fs-server --a"),
    ];
    let snap = t.snapshot(&[live("thr_a", 1, 100)], &table(rows), &kinds(&[]), T0);
    let fs = server(&snap, "fs");
    assert_eq!(fs.process_count, 0);
    assert!(fs.threads[0].ambiguous);
    assert_eq!(snap.engines[0].unattributed.len(), 2);
}

#[test]
fn one_child_matching_two_identical_launches_is_attributed_to_neither() {
    let t = McpTelemetry::new();
    let config = t.session_config(
        "claudeAgent",
        false,
        &[stdio("a", "srv", &["--x"]), stdio("b", "srv", &["--x"])],
    );
    t.session_registered("thr_a", 1, config, T0);
    let rows = vec![root(100), row(101, 100, "100", 10, "srv --x")];
    let snap = t.snapshot(&[live("thr_a", 1, 100)], &table(rows), &kinds(&[]), T0);
    assert_eq!(server(&snap, "a").process_count, 0);
    assert_eq!(server(&snap, "b").process_count, 0);
    assert_eq!(snap.engines[0].unattributed.len(), 1);
}

#[test]
fn an_empty_argument_launch_matches_only_the_bare_command() {
    let t = McpTelemetry::new();
    let config = t.session_config("codex", false, &[stdio("bare", "/opt/bin/bare-mcp", &[])]);
    t.session_registered("thr_a", 1, config, T0);
    let rows = vec![
        root(100),
        row(101, 100, "100", 10, "bare-mcp --extra"),
        row(102, 100, "100", 10, "/usr/local/bin/bare-mcp"),
    ];
    let snap = t.snapshot(&[live("thr_a", 1, 100)], &table(rows), &kinds(&[]), T0);
    let bare = server(&snap, "bare");
    assert_eq!(bare.process_count, 1);
    assert_eq!(bare.threads[0].processes[0].pid, 102);
}

#[test]
fn a_reused_or_missing_root_attributes_nothing() {
    let (t, _, k) = fixture();
    // The pid now belongs to a process that started after the session registered.
    let late = ProcessSample::new(100, 1, 100, "100", 1, T0 + 5_000, "other");
    let rows = vec![
        late,
        row(101, 100, "100", 1000, "node /srv/fs-server.js --root /data"),
    ];
    let snap = t.snapshot(&[live("thr_a", 3, 100)], &table(rows), &k, T0);
    assert_eq!(snap.engines[0].root, RootStatus::Unverified);
    assert_eq!(snap.engines[0].root_pid, None);
    assert_eq!(server(&snap, "fs").process_count, 0);

    // Not a group leader.
    let (t, _, k) = fixture();
    let not_leader = ProcessSample::new(100, 1, 7, "100", 1, T0 - 1000, "x");
    let snap = t.snapshot(&[live("thr_a", 3, 100)], &table(vec![not_leader]), &k, T0);
    assert_eq!(snap.engines[0].root, RootStatus::Unverified);

    // No process group reported.
    let (t, table, k) = fixture();
    let engine = LiveEngine {
        thread_id: "thr_a".into(),
        pgen: 3,
        pgid: None,
    };
    let snap = t.snapshot(&[engine], &table, &k, T0);
    assert_eq!(snap.engines[0].root, RootStatus::Unknown);
    assert_eq!(server(&snap, "fs").process_count, 0);
}

#[test]
fn a_config_counts_only_while_its_generation_is_live() {
    let (t, table, k) = fixture();
    // The thread runs a newer generation that was never published here: the old config is dropped.
    let snap = t.snapshot(&[live("thr_a", 4, 100)], &table, &k, T0);
    assert!(snap.engines.is_empty());
    let fs = server(&snap, "fs");
    assert_eq!((fs.live_sessions, fs.process_count), (0, 0));
    assert!(fs.threads.is_empty());
    assert!(t.lock().sessions.is_empty());
}

#[test]
fn calls_count_once_per_item_per_server_and_thread() {
    let t = McpTelemetry::new();
    let config = t.session_config("codex", true, &[stdio("fs", "fs-server", &[])]);
    t.session_registered("thr_a", 2, config, T0);
    assert!(t.record_tool_call_at("thr_a", Some(2), "i1", "fs_goat.read", T0 + 1));
    assert!(!t.record_tool_call_at("thr_a", Some(2), "i1", "fs_goat.read", T0 + 2));
    assert!(t.record_tool_call_at("thr_a", Some(2), "i2", "mcp__fs_goat__read", T0 + 3));
    assert!(t.record_tool_call_at("thr_a", Some(2), "i3", "goat-direct.goat_call", T0 + 4));
    assert!(t.record_tool_call_at("thr_b", None, "i1", "mcp__goat__goat_call", T0 + 5));
    // Not an MCP tool, or a server this thread was not given.
    assert!(!t.record_tool_call_at("thr_a", Some(2), "i4", "shell", T0 + 6));
    assert!(!t.record_tool_call_at("thr_a", Some(2), "i5", "other_goat.read", T0 + 7));
    // An item from an older generation does not resolve this generation's servers.
    assert!(!t.record_tool_call_at("thr_a", Some(1), "i6", "fs_goat.read", T0 + 8));

    let snap = t.snapshot(
        &[live("thr_a", 2, 100)],
        &table(vec![root(100)]),
        &kinds(&[]),
        T0 + 9,
    );
    let fs = server(&snap, "fs");
    assert_eq!(fs.calls, 2);
    assert_eq!(fs.last_call_at.as_deref(), Some(rfc3339(T0 + 3).as_str()));
    assert_eq!(fs.threads.len(), 1);
    assert_eq!(
        (fs.threads[0].thread_id.as_str(), fs.threads[0].calls),
        ("thr_a", 2)
    );
    let goat = server(&snap, BUILTIN_SERVER);
    assert_eq!(goat.calls, 2);
    let per_thread: HashMap<&str, (u64, bool)> = goat
        .threads
        .iter()
        .map(|r| (r.thread_id.as_str(), (r.calls, r.live)))
        .collect();
    assert_eq!(per_thread["thr_a"], (1, true));
    assert_eq!(per_thread["thr_b"], (1, false));
}

#[test]
fn thread_rows_server_rows_and_sessions_stay_bounded() {
    let t = McpTelemetry::new();
    for i in 0..=MAX_THREADS_PER_SERVER {
        let thread = format!("thr_{i:04}");
        assert!(t.record_tool_call_at(&thread, None, "i", "goat.x", T0 + i as i64));
    }
    let snap = t.snapshot(&[], &table(vec![]), &kinds(&[]), T0);
    let goat = server(&snap, BUILTIN_SERVER);
    assert_eq!(goat.calls, MAX_THREADS_PER_SERVER as u64 + 1);
    assert!(goat.threads_evicted);
    assert!(goat.threads_truncated);
    assert_eq!(goat.threads.len(), MAX_LISTED);
    assert_eq!(
        t.lock().servers[BUILTIN_SERVER].threads.len(),
        MAX_THREADS_PER_SERVER
    );
    // The oldest caller went first.
    assert!(
        !t.lock().servers[BUILTIN_SERVER]
            .threads
            .contains_key("thr_0000")
    );

    for i in 0..=MAX_SESSIONS {
        let config = t.session_config("codex", false, &[]);
        t.session_registered(&format!("thr_s{i}"), 1, config, T0);
    }
    assert_eq!(t.lock().sessions.len(), MAX_SESSIONS);
    assert!(!t.lock().sessions.contains_key("thr_s0"));

    let many: Vec<McpServerLaunch> = (0..=MAX_SERVERS).map(|i| http(&format!("s{i}"))).collect();
    let config = t.session_config("codex", false, &many);
    assert!(config.servers_truncated);
    assert_eq!(config.servers.len(), MAX_SERVERS_PER_SESSION);
    for chunk in many.chunks(MAX_SERVERS_PER_SESSION) {
        let config = t.session_config("codex", false, chunk);
        t.session_registered("thr_many", 1, config, T0);
    }
    assert_eq!(t.lock().servers.len(), MAX_SERVERS);
    assert!(t.lock().servers_truncated);
}

#[test]
fn no_command_argument_or_executable_name_reaches_debug_or_json() {
    let secrets = [
        "sekret-cmd-XYZ",
        "sekret-arg-123",
        "sekret-child-456",
        "sekret-exe-789",
    ];
    let launch = stdio(
        "fs",
        "/home/u/sekret-cmd-XYZ/server",
        &["--token=sekret-arg-123", "--root", "/data"],
    );
    let t = McpTelemetry::new();
    let config = t.session_config("codex", true, std::slice::from_ref(&launch));
    t.session_registered("thr_a", 1, config.clone(), T0);
    let rows = vec![
        root(100),
        row(
            101,
            100,
            "100",
            10,
            "/home/u/sekret-cmd-XYZ/server --token=sekret-arg-123 --root /data",
        ),
        row(102, 100, "100", 10, "worker --password sekret-child-456"),
    ];
    let k = kinds(&[(102, "sekret-exe-789")]);
    let snap = t.snapshot(&[live("thr_a", 1, 100)], &table(rows.clone()), &k, T0);
    assert_eq!(server(&snap, "fs").process_count, 1);
    assert_eq!(
        snap.engines[0].unattributed[0].category,
        ChildCategory::Other
    );

    let outputs = [
        format!("{launch:?}"),
        format!("{config:?}"),
        format!("{:?}", rows[1]),
        format!("{:?}", rows[2]),
        format!("{t:?}"),
        format!("{snap:?}"),
        serde_json::to_string(&snap).unwrap(),
    ];
    for out in &outputs {
        for secret in secrets {
            assert!(!out.contains(secret), "{secret} leaked into {out}");
        }
    }
}

#[test]
fn concurrent_table_reads_coalesce_into_one_ps_run() {
    let t = Arc::new(McpTelemetry::new());
    let runs = Arc::new(AtomicUsize::new(0));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (t, runs) = (t.clone(), runs.clone());
            std::thread::spawn(move || {
                t.process_table_with(|| {
                    runs.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    ProcessTable::from_rows(Vec::new(), ProcessTableStatus::Partial)
                })
                .status()
            })
        })
        .collect();
    for h in handles {
        assert_eq!(h.join().unwrap(), ProcessTableStatus::Partial);
    }
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

#[test]
fn a_failed_read_reports_its_status_and_fixed_error() {
    let t = McpTelemetry::new();
    let snap = t.snapshot(&[], &ProcessTable::failed("ps timed out"), &kinds(&[]), T0);
    assert_eq!(snap.process_table, ProcessTableStatus::Error);
    assert_eq!(snap.process_table_error.as_deref(), Some("ps timed out"));
}

/// Kills the spawned process group when the test ends, also on a failed assertion.
#[cfg(unix)]
struct GroupGuard(std::process::Child);

#[cfg(unix)]
impl Drop for GroupGuard {
    fn drop(&mut self) {
        if let Ok(pgid) = libc::pid_t::try_from(self.0.id()) {
            // SAFETY: signals only the process group this test created.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        let _ = self.0.wait();
    }
}

#[cfg(unix)]
#[test]
fn attributes_a_real_spawned_server_process_from_the_live_process_table() {
    use std::os::unix::process::CommandExt;

    let registered_at = chrono::Utc::now().timestamp_millis();
    let child = std::process::Command::new("sh")
        .args(["-c", "sleep 3601.25 & wait"])
        .process_group(0)
        .spawn()
        .expect("spawn sh");
    let guard = GroupGuard(child);
    let root_pid = guard.0.id();

    // Wait (bounded) until the server process has exec'd (it matches its launch, not the forked
    // shell it starts as) before reading the table under test.
    let launch_args = vec!["3601.25".to_owned()];
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let table = loop {
        let table = read_process_table();
        assert_eq!(table.status(), ProcessTableStatus::Ok);
        if table.has_child_with_launch(root_pid, "sleep", &launch_args) {
            break table;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "sleep child never appeared"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    };

    let t = McpTelemetry::new();
    let config = t.session_config("codex", false, &[stdio("sleeper", "sleep", &["3601.25"])]);
    t.session_registered("thr_real", 1, config, registered_at);
    let snap = t.snapshot(
        &[live("thr_real", 1, root_pid)],
        &table,
        &system_exe_kind,
        chrono::Utc::now().timestamp_millis(),
    );
    assert_eq!(snap.engines[0].root, RootStatus::Verified);
    let sleeper = server(&snap, "sleeper");
    assert_eq!(sleeper.process_count, 1, "{snap:?}");
    assert!(sleeper.rss_bytes > 0);
    assert!(sleeper.oldest_started_at.is_some());
    drop(guard);
}
