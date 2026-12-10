//! PERF-P1-07 on a real Linux machine: an agent child is adopted into a limited scope in the
//! background, a session process joins it, and dropping the owning placement stops the scope,
//! ending a process that still runs in it. Where the machine cannot do it, the child stays where it
//! is and the status says why.
#![cfg(target_os = "linux")]

use goat2_engine_api::agent_memory_limit::{self, LimitState, MemoryLimit};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn sleeper() -> Child {
    let mut command = Command::new("sleep");
    command
        .arg("60")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.process_group(0);
    goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()).expect("sleep starts")
}

fn cgroup(pid: u32) -> String {
    let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
    text.lines()
        .find_map(|l| l.strip_prefix("0::"))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Polls an observable condition (no fixed wait) for up to ten seconds.
fn eventually(mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20)); // discipline-allow: test-fixed-sleep poll interval of a bounded wait on cgroup state
    }
    done()
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_scope_applies_joins_and_stops_with_its_owner() {
    let status = tokio::task::spawn_blocking(agent_memory_limit::status)
        .await
        .unwrap();
    eprintln!(
        "agent memory limit on this machine: {:?} ({:?})",
        status.state, status.reason
    );
    let mut agent = sleeper();
    let mut detached = sleeper();
    let before = cgroup(agent.id());

    // A child that does not opt in is never moved.
    let none = agent_memory_limit::place(agent.id(), &MemoryLimit::None);
    assert!(none.is_settled());
    assert_eq!(none.wait().await, None);
    assert_eq!(cgroup(agent.id()), before);

    let owner = agent_memory_limit::place(agent.id(), &MemoryLimit::Own);
    let scope = owner.wait().await;
    if status.state != LimitState::Available {
        // Fallback: no scope, unchanged cgroup, and a reason for diagnostics.
        assert_eq!(scope, None);
        assert_eq!(cgroup(agent.id()), before);
        assert!(status.reason.is_some(), "{status:?}");
        if status.state == LimitState::Unavailable {
            // The child asked for a limit and runs without one: diagnostics count it and say why.
            let after = tokio::task::spawn_blocking(agent_memory_limit::status)
                .await
                .unwrap();
            assert!(after.fell_back > status.fell_back, "{after:?}");
            assert_eq!(after.last_fallback, status.reason, "{after:?}");
            assert_eq!(after.confined, status.confined, "{after:?}");
        }
        let _ = (agent.kill(), detached.kill(), agent.wait(), detached.wait());
        return;
    }
    let scope = scope.expect("an available host adopts the agent");
    assert_eq!(owner.current().as_ref(), Some(&scope));
    let path = cgroup(agent.id());
    assert!(path.ends_with(&format!("/{}", scope.unit())), "{path}");
    let max = std::fs::read_to_string(format!("/sys/fs/cgroup{path}/memory.max")).unwrap();
    assert!(
        max.trim().parse::<u64>().is_ok(),
        "memory.max is a limit: {max}"
    );

    // A second process joins (as a terminal does); it stands for a detached descendant.
    let joined = agent_memory_limit::place(detached.id(), &MemoryLimit::Join(scope.clone()));
    assert_eq!(joined.wait().await.as_ref(), Some(&scope));
    assert_eq!(cgroup(detached.id()), path);
    drop(joined); // a join owns nothing: the scope stays
    assert!(std::path::Path::new(&format!("/sys/fs/cgroup{path}")).exists());

    // The agent's own process exits first (as after a group kill); the detached one keeps the scope
    // alive until the owner is dropped, which stops the scope and ends it.
    let _ = (agent.kill(), agent.wait());
    assert_eq!(detached.try_wait().unwrap(), None);
    drop(owner);
    assert!(
        eventually(|| detached.try_wait().unwrap().is_some()),
        "the stopped scope did not end its last process"
    );
    let dir = format!("/sys/fs/cgroup{path}");
    assert!(
        eventually(|| !std::path::Path::new(&dir).exists()),
        "scope {} left behind",
        scope.unit()
    );
    let after = tokio::task::spawn_blocking(agent_memory_limit::status)
        .await
        .unwrap();
    assert!(after.confined >= status.confined + 2, "{after:?}");
}
