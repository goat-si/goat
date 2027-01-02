// discipline-allow: test-bloat-ratio only a real scope shows what the idle stop in src/engine/actor_timers.rs spares
#![cfg(unix)]

#[cfg(target_os = "linux")]
mod support;
#[cfg(target_os = "linux")]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use std::time::{Duration, Instant};

use goat2_engine_codex::process::{ChildProcess, Launch};
use tokio::io::{AsyncBufReadExt, BufReader};

fn sh(script: &str) -> Launch {
    let mut launch = Launch::new("/bin/sh").arg("-c").arg(script);
    launch.kill_grace = Duration::from_millis(300);
    launch
}

async fn first_line(child: &mut ChildProcess) -> String {
    let stdout = child.take_stdout().unwrap();
    let mut lines = BufReader::new(stdout).lines();
    tokio::time::timeout(Duration::from_secs(15), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks existence.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn priority_of(pid: i32) -> i32 {
    // SAFETY: plain syscall.
    unsafe { libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t) }
}

async fn wait_gone(pid: i32) -> bool {
    within(Duration::from_secs(5), || !alive(pid)).await
}

async fn within(limit: Duration, done: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

#[tokio::test]
async fn child_leads_its_own_group_at_lower_priority() {
    let host = priority_of(0);
    let lowered = (host + 10).min(19);
    // The host lowers the child's priority right after spawn, which is not atomic (src/process.rs
    // module doc): a descendant forked before it keeps the host's. The child first proves it was
    // lowered (bounded, 10 s), then forks, so the descendant must inherit it (AGENTS.md fake-child
    // rule; a fixed order flaked under load on lidge, R-L2).
    let mut child = ChildProcess::spawn(&sh(&format!(
        "i=0; while [ \"$(ps -o nice= -p $$ | tr -d ' ')\" != {lowered} ]; do \
           i=$((i+1)); [ $i -gt 1000 ] && {{ echo never-lowered; exit 1; }}; sleep 0.01; \
         done; sleep 60 & echo $!; wait"
    )))
    .unwrap();
    let pid = child.pid() as i32;
    let line = first_line(&mut child).await;
    let grandchild: i32 = line.trim().parse().unwrap_or_else(|_| panic!("{line}"));
    // SAFETY: plain syscalls.
    let (pgid, grand_pgid) = unsafe { (libc::getpgid(pid), libc::getpgid(grandchild)) };
    assert_eq!(pgid, pid, "child is its own group leader");
    assert_eq!(grand_pgid, pid, "descendants stay in the group");
    assert_eq!(priority_of(pid), lowered);
    assert_eq!(priority_of(grandchild), lowered, "descendants inherit nice");

    let rss = child.group_rss_bytes().unwrap();
    assert!(rss > 0, "group memory is measured");

    child.shutdown().await;
    assert!(
        wait_gone(grandchild).await,
        "shutdown kills the whole group"
    );
    assert_eq!(child.group_rss_bytes().unwrap(), 0);
}

#[tokio::test]
async fn shutdown_kills_descendants_after_the_leader_exits() {
    let mut child = ChildProcess::spawn(&sh("sleep 60 & echo $!; exit 0")).unwrap();
    let grandchild: i32 = first_line(&mut child).await.trim().parse().unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(alive(grandchild), "descendant outlives the leader");
    child.shutdown().await;
    assert!(
        wait_gone(grandchild).await,
        "group kill reaches the orphaned descendant"
    );
}

#[tokio::test]
async fn terminate_group_ends_within_one_kill_grace() {
    // The leader ignores TERM, so the group needs KILL after kill_grace.
    let mut child = ChildProcess::spawn(&sh(
        "trap '' TERM; echo ready; while true; do sleep 1; done",
    ))
    .unwrap();
    first_line(&mut child).await;
    let started = Instant::now();
    let summary = child.terminate_group().await;
    assert!(summary.signalled);
    // kill_grace (300 ms) plus reaping slack.
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "took {:?}",
        started.elapsed()
    );
    assert!(!child.group_alive());
}

#[tokio::test]
async fn drop_kills_the_group() {
    let mut child = ChildProcess::spawn(&sh("sleep 60 & echo $!; wait")).unwrap();
    let grandchild: i32 = first_line(&mut child).await.trim().parse().unwrap();
    drop(child);
    assert!(
        wait_gone(grandchild).await,
        "dropping the handle kills the group"
    );
}

#[tokio::test]
async fn shutdown_ends_within_one_kill_grace() {
    // The leader ignores both a closed stdin and TERM. One deadline covers the stdin grace and
    // TERM (v1 forces a kill 5 s after asking to stop), so this ends near one kill_grace.
    // Two separate waits would take at least 2 x 1.5 s; the bound leaves slack for a busy machine.
    let mut launch = sh("trap '' TERM; echo ready; while true; do sleep 1; done");
    launch.kill_grace = Duration::from_millis(1500);
    let mut child = ChildProcess::spawn(&launch).unwrap();
    first_line(&mut child).await;
    let started = Instant::now();
    let summary = child.shutdown().await;
    assert!(summary.signalled);
    assert!(
        started.elapsed() < Duration::from_millis(2900),
        "took {:?}",
        started.elapsed()
    );
    assert!(!child.group_alive());
}

#[tokio::test]
async fn host_identity_is_not_inherited() {
    // SAFETY: test-only environment mutation before spawning.
    unsafe { std::env::set_var("GOAT_TEST_IDENTITY_MARKER", "leak") };
    let launch =
        sh("echo \"[$GOAT_TEST_IDENTITY_MARKER][$CODEX_THREAD_ID]\"").without_host_identity();
    let mut child = ChildProcess::spawn(&launch).unwrap();
    assert_eq!(first_line(&mut child).await, "[][]");
    child.shutdown().await;
}

#[tokio::test]
async fn the_host_ui_token_is_not_inherited_but_other_host_settings_are() {
    // SAFETY: test-only environment mutation before spawning.
    unsafe {
        std::env::set_var("GOAT2_HOST_TOKEN", "ui-secret");
        std::env::set_var("GOAT2_PASSKEY_BRIDGE_TOKEN", "passkey-secret");
        std::env::set_var("GOAT2_PASSKEY_BRIDGE_SOCKET", "/tmp/passkey.sock");
        std::env::set_var("GOAT2_PASSKEY_HELPER", "/tmp/passkey-helper");
        std::env::set_var("GOAT2_DATA_DIR", "/tmp/live-goat2-data");
        std::env::set_var("GOAT2_HOST_PORT", "3874");
        std::env::set_var("GOAT2_HOST_OWNER", "app");
        std::env::set_var("GOAT2_APP_OWNER_ID", "live-owner-id");
        std::env::set_var("GOAT2_ENGINE_HELPER_ENTRY", "/app/engine-helper.js");
        std::env::set_var("GOAT2_FORGE_HELPER_ENTRY", "/app/forge-helper.js");
        std::env::set_var("ELECTRON_RUN_AS_NODE", "1");
        std::env::set_var("GOAT2_PARITY_FAKE_DIR", "/tmp/parity");
        std::env::set_var("OTEL_EXPORTER_OTLP_HEADERS", "Authorization=Bearer secret");
        std::env::set_var("AGY_LLM_GATEWAY_API_KEY_HELPER", "/usr/bin/helper");
        std::env::set_var("AGY_ADC_AUTH", "1");
        std::env::set_var("AGY_ACCOUNT", "inherited-acct");
    }
    let mut launch = sh(
        "echo \"[$GOAT2_HOST_TOKEN][$GOAT2_PASSKEY_BRIDGE_TOKEN][$GOAT2_PASSKEY_BRIDGE_SOCKET][$GOAT2_PASSKEY_HELPER][$GOAT2_DATA_DIR][$GOAT2_HOST_PORT][$GOAT2_HOST_OWNER][$GOAT2_APP_OWNER_ID][$GOAT2_ENGINE_HELPER_ENTRY][$GOAT2_FORGE_HELPER_ENTRY][$ELECTRON_RUN_AS_NODE][$GOAT2_PARITY_FAKE_DIR][$OTEL_EXPORTER_OTLP_HEADERS][$AGY_LLM_GATEWAY_API_KEY_HELPER][$AGY_ADC_AUTH][$AGY_ACCOUNT]\"",
    )
    .without_host_identity();
    launch
        .env_set
        .push(("AGY_ACCOUNT".into(), "explicit-acct".into()));
    let mut child = ChildProcess::spawn(&launch).unwrap();
    assert_eq!(
        first_line(&mut child).await,
        "[][][][][][][][][][][][/tmp/parity][][][][explicit-acct]"
    );
    child.shutdown().await;
}

/// goat-si/goat#8154: what a command left running on its own outlives Codex's own stop for idleness too. A machine
/// without memory scopes has nothing to show here.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn what_a_command_left_running_outlives_the_idle_stop() {
    use goat2_contracts::RuntimeMode::ApprovalRequired;
    use goat2_engine_api::agent_memory_limit::{LimitState, status};
    use goat2_engine_api::{EngineEvent, EngineFactory};
    use support::fake;

    let state = tokio::task::spawn_blocking(status).await.unwrap().state;
    let required = std::env::var_os("GOAT2_TEST_REQUIRE_MEMORY_SCOPES").is_some_and(|v| v == "1");
    assert!(!required || state == LimitState::Available, "{state:?}");
    if state != LimitState::Available {
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let (codex, left) = (scratch.path().join("codex"), scratch.path().join("left"));
    let mut options = fake::fake_options(&fake::load("codex-0.167.0/basic.json"));
    options.idle_timeout = Some(Duration::from_millis(300));
    // Codex starts once it has its scope and something in there has left its tree.
    let script = format!(
        "#!/bin/sh\nn=0\nwhile ! grep -q goat2-agent- /proc/self/cgroup && [ $n -lt 500 ]; do n=$((n+1)); sleep 0.02; done\n\
         (setsid sleep 60 </dev/null >/dev/null 2>&1 & echo \"$! $(cut -d: -f3 /proc/self/cgroup)\" >'{}')\nexec '{}' \"$@\"\n",
        left.display(),
        options.program.display(),
    );
    test_script::write_script(&codex, &script);
    options.program = codex;
    let factory = goat2_engine_codex::CodexEngineFactory::new(options);
    let mut h = factory
        .start(fake::basic_spec(ApprovalRequired, None))
        .await
        .unwrap();
    let message = fake::text_input("goat-input-1", "Reply with exactly: GOAT2-OK");
    let settings = fake::basic_settings(ApprovalRequired);
    fake::accepted(h.session.start_turn(message, &settings).await);
    fake::until_event(&mut h, fake::is_finished).await;
    let last = fake::next_event(&mut h).await;
    assert!(matches!(last, EngineEvent::Exited { reason } if reason == "idle"));

    let line = std::fs::read_to_string(&left).unwrap();
    let (pid, scope) = line.trim().split_once(' ').unwrap();
    let of_codex = std::path::PathBuf::from(format!("/sys/fs/cgroup{scope}"));
    let ended = within(Duration::from_secs(10), || !of_codex.exists()).await;
    // One that ended with Codex can still be listed, in the scope of Codex.
    let now = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
    // SAFETY: a plain signal to the process that the script started, which sleeps for a minute.
    unsafe { libc::kill(pid.parse().unwrap(), libc::SIGKILL) };
    assert!(scope.contains("/goat2-agent-") && ended, "{line}");
    let has_its_own = now.contains("/goat2-agent-") && !now.contains(scope);
    assert!(has_its_own, "it ended with Codex: {now:?}");
}
