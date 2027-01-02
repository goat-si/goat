// discipline-allow: test-bloat-ratio only a real scope shows what an idle stop ends and what it spares
//! PERF-P1-07 on a real Linux machine: an agent child is adopted into a limited scope in the
//! background, a session process joins it, and dropping the owning placement stops the scope,
//! ending a process that still runs in it. A command that runs out of memory in its own scope dies
//! alone. Where the machine cannot do it, the child stays where it is and the status says why; with
//! `GOAT2_TEST_REQUIRE_MEMORY_SCOPES=1` that is a failure, so a run meant to prove scopes cannot pass
//! without them.
#![cfg(target_os = "linux")]

use goat2_engine_api::agent_memory_limit::{self, LimitState, MemoryLimit};
use goat2_engine_api::{
    EngineError, EngineInput, EngineSession, RequestAnswer, SteerResult, TurnSettings,
    TurnStartResult,
};
use std::io::{BufRead, BufReader, Write};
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

fn require_scopes(status: &agent_memory_limit::LimitStatus) {
    let required = std::env::var_os("GOAT2_TEST_REQUIRE_MEMORY_SCOPES").is_some_and(|v| v == "1");
    assert!(
        !required || status.state == LimitState::Available,
        "memory scopes are required here: {status:?}"
    );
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
    require_scopes(&status);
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

/// The session of an agent, which names its process as every engine does.
struct Session(u32);

#[async_trait::async_trait]
impl EngineSession for Session {
    async fn start_turn(&self, _: Vec<EngineInput>, _: &TurnSettings) -> TurnStartResult {
        unreachable!()
    }
    async fn steer(&self, _: &str, _: Vec<EngineInput>) -> SteerResult {
        unreachable!()
    }
    async fn interrupt(&self, _: &str) -> Result<(), EngineError> {
        unreachable!()
    }
    async fn answer_request(&self, _: &str, _: RequestAnswer) -> Result<(), EngineError> {
        unreachable!()
    }
    async fn shutdown(&self) {}
    fn process_group_id(&self) -> Option<i32> {
        i32::try_from(self.0).ok()
    }
}

/// goat-si/goat#8154: an agent is stopped because it is idle. What one of its commands left running on its own goes
/// on, with a limit as before. What still descends from the agent ends with it.
#[tokio::test(flavor = "multi_thread")]
async fn an_idle_stop_spares_only_what_left_the_agents_tree() {
    let status = tokio::task::spawn_blocking(agent_memory_limit::status)
        .await
        .unwrap();
    require_scopes(&status);
    if status.state != LimitState::Available {
        return;
    }
    // The second command's shell has ended when the agent names what it left running.
    let script = r#"read go
setsid sleep 60 >/dev/null & child=$!
left=$(setsid sh -c 'sleep 60 >/dev/null & echo $$ $!; exec >/dev/null; wait' &)
echo $child $left
wait"#;
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut agent =
        goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()).expect("sh starts");
    let id = agent.id();
    let owner = agent_memory_limit::place(id, &MemoryLimit::Own);
    let scope = owner.wait().await.expect("the agent's scope");
    agent.stdin.take().unwrap().write_all(b"go\n").unwrap();
    let stdout = agent.stdout.take().unwrap();
    let line = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).map(|_| line)
    });
    let Ok(line) = tokio::time::timeout(Duration::from_secs(30), line).await else {
        // Ends the shell, so its open output does not hold up the runtime.
        drop(owner);
        panic!("the agent's commands did not start in time");
    };
    let line = line.unwrap().unwrap();
    let pids: Vec<u32> = (line.split_whitespace())
        .map(|pid| pid.parse().unwrap())
        .collect();
    let [child, left, its_child] = pids[..] else {
        panic!("{line:?}");
    };
    let path = cgroup(id);
    for pid in [child, left, its_child] {
        assert_eq!(cgroup(pid), path);
    }

    let kept = Session(id).keep_detached().await.unwrap();
    let kept = kept.expect("a scope of its own");
    assert_ne!(kept, scope);
    let own = cgroup(left);
    assert!(own.ends_with(kept.unit()), "{own}");
    assert_eq!(
        (cgroup(its_child), cgroup(child)),
        (own.clone(), path.clone())
    );
    let limit = |path: &str| std::fs::read_to_string(format!("/sys/fs/cgroup{path}/memory.max"));
    assert_eq!(limit(&own).unwrap(), limit(&path).unwrap());

    let exists = |path: String| std::path::Path::new(&path).exists();
    drop(owner);
    assert!(eventually(|| agent.try_wait().unwrap().is_some()));
    assert!(eventually(|| !exists(format!("/proc/{child}"))));
    assert!(eventually(|| !exists(format!("/sys/fs/cgroup{path}"))));
    assert!(exists(format!("/proc/{left}")) && exists(format!("/proc/{its_child}")));
    // Nobody stops that scope. It goes when the last of them ends.
    let kill = goat2_engine_api::spawn_guard::GroupSignal::Kill;
    assert!(goat2_engine_api::spawn_guard::signal_group(left, kill));
    assert!(eventually(|| !exists(format!("/sys/fs/cgroup{own}"))));
}

const RUNAWAY_TEST: &str = "a_runaway_command_is_killed_without_its_agent_or_siblings";
/// The part this process plays in the test: `host`, `allocate`, or unset for the test itself.
const RUNAWAY_ROLE: &str = "GOAT2_TEST_RUNAWAY_ROLE";
/// What the runaway takes at most, eight times its limit: without a working limit it ends instead
/// of filling the machine.
const RUNAWAY_MIB: usize = 512;
/// The runaway's exit code when nothing stopped it.
const NOT_KILLED: i32 = 3;

/// The settings are read once per process, so this test runs itself again with a 64M command limit.
#[test]
fn a_runaway_command_is_killed_without_its_agent_or_siblings() {
    match std::env::var(RUNAWAY_ROLE).as_deref() {
        Ok("allocate") => {
            // Every page is written, so all of it counts.
            let taken: Vec<Vec<u8>> = (0..RUNAWAY_MIB).map(|_| vec![1; 1 << 20]).collect();
            std::hint::black_box(&taken);
            std::process::exit(NOT_KILLED);
        }
        Ok(_) => {
            return tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(runaway_command());
        }
        Err(_) => {}
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([RUNAWAY_TEST, "--exact", "--nocapture"])
        .env(RUNAWAY_ROLE, "host")
        .env("GOAT2_TOOL_MEMORY_MAX", "64M")
        .env_remove("GOAT2_TOOL_MEMORY_HIGH")
        .stdin(Stdio::null());
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()).unwrap();
    assert!(child.wait().unwrap().success());
}

async fn runaway_command() {
    let status = || async {
        tokio::task::spawn_blocking(agent_memory_limit::status)
            .await
            .unwrap()
    };
    let before = status().await;
    eprintln!("command memory limit on this machine: {before:?}");
    require_scopes(&before);
    if before.state != LimitState::Available {
        assert!(before.reason.is_some(), "{before:?}");
        return;
    }
    assert_eq!(before.tool_memory_max.as_deref(), Some("64M"));

    let mut agent = sleeper();
    let agent_placement = agent_memory_limit::place(agent.id(), &MemoryLimit::Own);
    let agent_scope = agent_placement.wait().await.expect("the agent's scope");
    let agent_score = file(agent.id(), "oom_score_adj");
    let mut sibling = sleeper();
    let limit = MemoryLimit::ToolOf(agent_scope.clone());
    // Below the score under test even where the runner's own is 500 (allowed down to its minimum).
    let lower_score = |pid: u32| {
        let _ = std::fs::write(format!("/proc/{pid}/oom_score_adj"), "0");
    };
    lower_score(sibling.id());
    let sibling_placement = agent_memory_limit::place(sibling.id(), &limit);
    let sibling_scope = sibling_placement.wait().await.expect("the sibling's scope");

    // The command waits for a line, then a child of its shell takes memory without end.
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(format!(
            r#"read go; {RUNAWAY_ROLE}=allocate "$0" {RUNAWAY_TEST} --exact >/dev/null
echo "ended $?"
exec sleep 60"#
        ))
        .arg(std::env::current_exe().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut runaway =
        goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()).expect("sh starts");
    lower_score(runaway.id());
    let runaway_placement = agent_memory_limit::place(runaway.id(), &limit);
    let scope = runaway_placement.wait().await.expect("the command's scope");
    assert!(scope.unit().starts_with("goat2-tool-"), "{scope:?}");
    assert_ne!(scope, sibling_scope);
    let dir = |pid: u32| format!("/sys/fs/cgroup{}", cgroup(pid));
    let (agent_dir, sibling_dir, runaway_dir) =
        (dir(agent.id()), dir(sibling.id()), dir(runaway.id()));
    assert!(runaway_dir.ends_with(scope.unit()), "{runaway_dir}");
    assert!(agent_dir.ends_with(agent_scope.unit()), "{agent_dir}");
    let read = |path: String| std::fs::read_to_string(path).unwrap().trim().to_owned();
    assert_eq!(
        read(format!("{runaway_dir}/memory.max")),
        (64 << 20).to_string()
    );
    for dir in [&agent_dir, &sibling_dir, &runaway_dir] {
        assert_eq!(read(format!("{dir}/memory.oom.group")), "0");
    }
    assert_eq!(file(runaway.id(), "oom_score_adj"), "500");
    assert_eq!(file(sibling.id(), "oom_score_adj"), "500");
    assert_eq!(file(agent.id(), "oom_score_adj"), agent_score);
    // On a machine with swap the kernel would fill that first.
    forbid_swap(scope.unit(), &runaway_dir);

    runaway.stdin.take().unwrap().write_all(b"go\n").unwrap();
    let stdout = runaway.stdout.take().unwrap();
    let line = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).map(|_| line)
    });
    let line = match tokio::time::timeout(Duration::from_secs(60), line).await {
        Ok(line) => line.unwrap().unwrap(),
        Err(_) => {
            let state = memory_state(&runaway_dir);
            // Ends the command, so its open output does not hold up the runtime.
            drop(runaway_placement);
            panic!("the command did not run out of memory in time: {state}");
        }
    };
    // SIGKILL from the kernel; the command's own shell goes on (OOMPolicy=continue).
    assert_eq!(
        line.trim(),
        "ended 137",
        "{NOT_KILLED} means it got {RUNAWAY_MIB} MiB: {}",
        memory_state(&runaway_dir)
    );
    let kills = |dir: &str| -> u64 {
        let events = read(format!("{dir}/memory.events"));
        let line = events.lines().find_map(|l| l.strip_prefix("oom_kill "));
        line.unwrap().parse().unwrap()
    };
    eprintln!(
        "oom kills: command {}, sibling {}, agent {}",
        kills(&runaway_dir),
        kills(&sibling_dir),
        kills(&agent_dir)
    );
    assert!(kills(&runaway_dir) >= 1);
    assert_eq!((kills(&sibling_dir), kills(&agent_dir)), (0, 0));
    assert_eq!(runaway.try_wait().unwrap(), None);
    assert_eq!(sibling.try_wait().unwrap(), None);
    assert_eq!(agent.try_wait().unwrap(), None);

    // Dropping one command's placement stops only its scope.
    drop(runaway_placement);
    assert!(eventually(|| runaway.try_wait().unwrap().is_some()));
    assert!(eventually(|| !std::path::Path::new(&runaway_dir).exists()));
    assert_eq!(sibling.try_wait().unwrap(), None);
    assert_eq!(agent.try_wait().unwrap(), None);

    // Dropping the agent's stops the agent and, though its placement is still held, the sibling.
    drop(agent_placement);
    assert!(eventually(|| agent.try_wait().unwrap().is_some()));
    assert!(
        eventually(|| sibling.try_wait().unwrap().is_some()),
        "the command outlived its agent's scope"
    );
    for dir in [&agent_dir, &sibling_dir] {
        assert!(eventually(|| !std::path::Path::new(dir).exists()), "{dir}");
    }
    drop(sibling_placement);
    let after = status().await;
    assert_eq!(after.tool_scopes_confined, before.tool_scopes_confined + 2);
    assert_eq!(after.confined, before.confined + 3);
}

/// Set `MemorySwapMax=0` on the scope `unit` through systemd. A direct write to `memory.swap.max` is not
/// enough: the cgroup tree can be read-only here, and systemd replaces the value when it reloads.
fn forbid_swap(unit: &str, dir: &str) {
    let mut command = Command::new("busctl");
    command
        .args(["--user", "--timeout=5", "call"])
        .args(["org.freedesktop.systemd1", "/org/freedesktop/systemd1"])
        .args(["org.freedesktop.systemd1.Manager", "SetUnitProperties"])
        .args(["sba(sv)", unit, "true", "1", "MemorySwapMax", "t", "0"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "MemorySwapMax=0 was refused: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // Without swap accounting the kernel has no such file.
    let file = format!("{dir}/memory.swap.max");
    if std::path::Path::new(&file).exists() {
        let is_zero = || std::fs::read_to_string(&file).is_ok_and(|text| text.trim() == "0");
        assert!(eventually(is_zero), "{}", memory_state(dir));
    }
}

/// A scope's memory limits and use, for failure messages.
fn memory_state(dir: &str) -> String {
    ["max", "current", "swap.max", "swap.current", "events"]
        .map(|name| {
            let text = std::fs::read_to_string(format!("{dir}/memory.{name}"));
            let text = text.map_or_else(|e| e.to_string(), |t| t.trim().replace('\n', ", "));
            format!("memory.{name}: {text}")
        })
        .join("; ")
}

fn file(pid: u32, name: &str) -> String {
    let text = std::fs::read_to_string(format!("/proc/{pid}/{name}")).unwrap();
    text.trim().to_owned()
}
