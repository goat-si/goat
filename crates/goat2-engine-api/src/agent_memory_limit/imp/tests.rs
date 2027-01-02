// discipline-allow: test-bloat-ratio these tests cover imp.rs beside this folder, whose lines count under another path
use super::*;
use std::os::unix::fs::PermissionsExt;

fn machine(busctl: Option<&str>) -> Machine {
    Machine {
        max: None,
        high: None,
        tool_max: None,
        tool_high: None,
        physical: None,
        runtime_dir: std::env::var("XDG_RUNTIME_DIR")
            .ok()
            .or(Some("/run/user/0".into())),
        bus_address: None,
        busctl: busctl.map(PathBuf::from),
        sleep: ["/usr/bin/sleep", "/bin/sleep"]
            .iter()
            .map(PathBuf::from)
            .find(|p| p.is_file()),
    }
}

fn inside_agent_scope() -> bool {
    let own = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    policy::cgroup_path(&own).is_some_and(policy::inside_agent_scope)
}

/// Tests that change the kept answer run one at a time.
static GLOBAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// An owning placement for `pid` and the state its background work gets.
fn placement_for(pid: u32) -> (super::super::Placement, Arc<Shared>) {
    let (result, _) = tokio::sync::watch::channel(None);
    let shared = Arc::new(Shared {
        pid,
        start_time: start_time(pid),
        result,
        released: std::sync::atomic::AtomicBool::new(false),
        owned: Mutex::new(None),
    });
    let placement = super::super::Placement {
        shared: Some(Arc::clone(&shared)),
        owner: true,
    };
    (placement, shared)
}

/// An available answer that calls `busctl`, with the default limits.
fn available_with(busctl: PathBuf) -> Probe {
    let config = policy::config(None, None).unwrap().unwrap();
    let tool = policy::tool_config(None, None, &config, None).unwrap();
    Probe {
        state: LimitState::Available,
        reason: None,
        transient: false,
        config: Some(config),
        tool,
        features: Mutex::new(Features::ALL),
        oom_group: None,
        busctl: Some(busctl),
        bound: None,
        bus_env: Vec::new(),
    }
}

/// An executable shell script named busctl in `dir`.
fn fake_busctl(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("busctl");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn oom_score(pid: u32) -> i32 {
    let text = std::fs::read_to_string(format!("/proc/{pid}/oom_score_adj")).unwrap();
    text.trim().parse().unwrap()
}

fn sleeper() -> std::process::Child {
    let mut command = Command::new("sleep");
    command
        .arg("60")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    crate::spawn_guard::spawn_locked(|| command.spawn()).expect("sleep starts")
}

/// Machines that cannot adopt a child give a reason and no limit, never an error.
#[test]
fn falls_back_with_a_reason() {
    let off = Probe::run(&Machine {
        max: Some("off".into()),
        ..machine(None)
    });
    assert_eq!(off.state, LimitState::Disabled);
    assert!(off.reason.is_some() && !off.transient);

    // A value that is not a usable budget asked for a limit the host cannot give: that is
    // unavailable (a warning, and every agent counted as running without one), never "off".
    for (max, high, var) in [
        ("lots", None, "GOAT2_AGENT_MEMORY_MAX"),
        ("16GB", None, "GOAT2_AGENT_MEMORY_MAX"),
        ("512", None, "GOAT2_AGENT_MEMORY_MAX"),
        ("16G", Some("4K"), "GOAT2_AGENT_MEMORY_HIGH"),
    ] {
        let invalid = Probe::run(&Machine {
            max: Some(max.into()),
            high: high.map(Into::into),
            ..machine(None)
        });
        assert_eq!(invalid.state, LimitState::Unavailable, "{max}: {invalid:?}");
        assert!(!invalid.transient, "{max}: a setting does not fix itself");
        assert!(
            invalid.reason.as_deref().unwrap_or_default().contains(var),
            "{max}: {invalid:?}"
        );
    }

    // The same for a command's limits.
    for (max, high, var) in [
        (Some("lots"), None, "GOAT2_TOOL_MEMORY_MAX"),
        (Some("1G"), Some("4K"), "GOAT2_TOOL_MEMORY_HIGH"),
    ] {
        if !Path::new(CGROUP_ROOT).join("cgroup.controllers").is_file() {
            break;
        }
        let invalid = Probe::run(&Machine {
            tool_max: max.map(Into::into),
            tool_high: high.map(Into::into),
            ..machine(Some("/bin/false"))
        });
        assert_eq!(invalid.state, LimitState::Unavailable, "{invalid:?}");
        assert!(!invalid.transient, "{invalid:?}");
        assert!(
            invalid.reason.as_deref().unwrap_or_default().contains(var),
            "{invalid:?}"
        );
    }

    if !Path::new(CGROUP_ROOT).join("cgroup.controllers").is_file() {
        // No cgroup v2 here: that is itself the fallback under test.
        let probe = Probe::run(&machine(Some("/bin/false")));
        assert_eq!(probe.state, LimitState::Unavailable);
        return;
    }
    if inside_agent_scope() {
        // This test runs inside an agent's scope: the host keeps its agents there.
        let probe = Probe::run(&machine(Some("/bin/false")));
        assert_eq!(probe.state, LimitState::Disabled, "{probe:?}");
        return;
    }
    let no_busctl = Probe::run(&machine(None));
    assert_eq!(no_busctl.state, LimitState::Unavailable, "{no_busctl:?}");
    assert!(
        no_busctl
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("busctl")
    );
    assert!(!no_busctl.transient);

    let no_session = Probe::run(&Machine {
        runtime_dir: None,
        ..machine(Some("/bin/true"))
    });
    assert_eq!(no_session.state, LimitState::Unavailable, "{no_session:?}");

    // A manager that refuses (here: a busctl that always fails) may recover: check again later.
    let refused = Probe::run(&machine(Some("/bin/false")));
    assert_eq!(refused.state, LimitState::Unavailable, "{refused:?}");
    assert!(
        refused
            .reason
            .as_deref()
            .unwrap_or_default()
            .starts_with("systemd refused")
    );
    assert!(refused.transient);
}

/// A headless machine (a VM or container login without a systemd user session) often has
/// a runtime folder but no user bus in it: the real busctl cannot reach a manager, so the
/// host says why and checks again later.
#[test]
fn a_runtime_dir_without_a_user_bus_is_unavailable_and_retried() {
    let Some(busctl) = ["/usr/bin/busctl", "/bin/busctl"]
        .iter()
        .find(|p| Path::new(p).is_file())
    else {
        let probe = Probe::run(&machine(None));
        assert_eq!(probe.state, LimitState::Unavailable, "{probe:?}");
        return;
    };
    if !Path::new(CGROUP_ROOT).join("cgroup.controllers").is_file() || inside_agent_scope() {
        return; // Covered by falls_back_with_a_reason: no check runs here.
    }
    let runtime = tempfile::tempdir().unwrap();
    let probe = Probe::run(&Machine {
        runtime_dir: Some(runtime.path().to_str().unwrap().to_owned()),
        bus_address: None,
        ..machine(Some(busctl))
    });
    assert_eq!(probe.state, LimitState::Unavailable, "{probe:?}");
    assert!(probe.transient, "{probe:?}");
    // Refused at once, or (on a loaded machine) not answered within the call deadline.
    let reason = probe.reason.as_deref().unwrap_or_default();
    assert!(
        reason.starts_with("systemd refused") || reason.contains("did not answer"),
        "{probe:?}"
    );
}

/// An unresponsive manager never holds up a start: every placement returns unsettled at
/// once, each ends without a limit after the call deadline, and placing is suspended so
/// later children do not wait again.
#[tokio::test(flavor = "multi_thread")]
async fn an_unresponsive_manager_never_holds_up_a_start() {
    let dir = tempfile::tempdir().unwrap();
    let busctl = dir.path().join("busctl");
    std::fs::write(&busctl, "#!/bin/sh\nexec sleep 60\n").unwrap();
    std::fs::set_permissions(&busctl, std::fs::Permissions::from_mode(0o755)).unwrap();
    let hanging = Arc::new(available_with(busctl));
    let _global = GLOBAL.lock().await;
    let mut children: Vec<_> = (0..4).map(|_| sleeper()).collect();
    let placements: Vec<_> = children
        .iter()
        .map(|child| {
            let (placement, shared) = placement_for(child.id());
            let hanging = Arc::clone(&hanging);
            start_with(MemoryLimit::Own, shared, move || hanging);
            placement
        })
        .collect();
    // The hanging busctl cannot have answered: the caller got its placement back first.
    assert!(placements.iter().all(|p| !p.is_settled()));
    for placement in &placements {
        assert_eq!(placement.wait().await, None);
    }
    let suspended = fresh().expect("suspended answer kept");
    assert_eq!(suspended.state, LimitState::Unavailable);
    assert!(suspended.transient);
    assert!(
        suspended
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("did not answer")
    );
    *kept() = None;
    for child in &mut children {
        let _ = (child.kill(), child.wait());
    }
}

/// A placement whose owner was dropped (the child stopped) before the answer came does
/// nothing, and so does one whose child exited (its pid may be another process's by then):
/// systemd is never called.
#[tokio::test(flavor = "multi_thread")]
async fn a_released_or_exited_child_is_never_moved() {
    let dir = tempfile::tempdir().unwrap();
    let calls = dir.path().join("calls");
    let busctl = dir.path().join("busctl");
    std::fs::write(
        &busctl,
        format!(
            "#!/bin/sh
echo called >> '{}'
",
            calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&busctl, std::fs::Permissions::from_mode(0o755)).unwrap();
    let logging = Arc::new(available_with(busctl));

    // Owner dropped while the answer is held back; the child is still alive.
    let mut alive = sleeper();
    let (owner, shared) = placement_for(alive.id());
    let watcher = owner.watcher();
    let (go, gate) = std::sync::mpsc::channel::<()>();
    let held = Arc::clone(&logging);
    start_with(MemoryLimit::Own, shared, move || {
        let _ = gate.recv();
        held
    });
    drop(owner);
    go.send(()).unwrap();
    assert_eq!(watcher.wait().await, None);

    // The child exited and was reaped before placing.
    let mut gone = sleeper();
    let (placement, shared) = placement_for(gone.id());
    let _ = (gone.kill(), gone.wait());
    let held = Arc::clone(&logging);
    start_with(MemoryLimit::Own, shared, move || held);
    assert_eq!(placement.wait().await, None);

    let _ = (alive.kill(), alive.wait());
    assert!(!calls.exists(), "systemd was called");
}

/// While placing is suspended (a call timed out), a scope made earlier still stops when its
/// owner is dropped: the kept answer keeps the bus details.
#[tokio::test(flavor = "multi_thread")]
async fn an_owned_scope_stops_while_placing_is_suspended() {
    let _global = GLOBAL.lock().await;
    *kept() = None;
    let mut child = sleeper();
    let owner = super::super::place(child.id(), &MemoryLimit::Own);
    let scope = owner.wait().await;
    let probe = probe();
    if probe.state != LimitState::Available {
        assert_eq!(scope, None);
        let _ = (child.kill(), child.wait());
        *kept() = None;
        return;
    }
    assert!(scope.is_some());
    suspend(&probe, "the systemd user manager did not answer in time");
    assert_eq!(fresh().map(|p| p.state), Some(LimitState::Unavailable));
    drop(owner);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut ended = None;
    while ended.is_none() && Instant::now() < deadline {
        ended = child.try_wait().unwrap();
        tokio::task::yield_now().await;
    }
    let _ = child.kill();
    let _ = child.wait();
    *kept() = None;
    assert!(
        ended.is_some(),
        "the scope was not stopped while placing was suspended"
    );
}

/// A manager that refuses leaves everything where it is and says why, so that the agent is not stopped. What a command put
/// into a scope of its own is not moved by either. Nor is a program of the agent itself when the agent ends in the middle.
#[tokio::test(flavor = "multi_thread")]
async fn what_an_agent_left_running_stays_put_when_it_cannot_move() {
    let _global = GLOBAL.lock().await;
    let real = Probe::run(&Machine::this());
    if real.state != LimitState::Available {
        assert!(real.reason.is_some(), "{real:?}");
        return;
    }
    let adopt = |pid: u32| match real.adopt(pid, start_time(pid)) {
        Ok((scope, _)) => scope,
        Err(failure) => panic!("{}", failure.reason),
    };
    let mut agent = Command::new("/bin/sh");
    agent
        .args([
            "-c",
            "setsid sleep 60 >/dev/null 2>&1 & echo $!; exec >/dev/null; wait",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    std::os::unix::process::CommandExt::process_group(&mut agent, 0);
    let mut agent = crate::spawn_guard::spawn_locked(|| agent.spawn()).unwrap();
    let mut own = String::new();
    let read = (agent.stdout.take().unwrap()).read_to_string(&mut own);
    let own: u32 = own.trim().parse().unwrap();
    let scope = adopt(agent.id());
    // Its shell ends at once, so no live parent leads to it any more.
    let mut shell = Command::new("/bin/sh");
    let script =
        "setsid sh -c 'sleep 60 >/dev/null 2>&1 & echo $$ $!; exec >/dev/null 2>&1; wait' &";
    shell
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    let shell = crate::spawn_guard::spawn_locked(|| shell.spawn()).unwrap();
    let pids = String::from_utf8(shell.wait_with_output().unwrap().stdout).unwrap();
    let (left, its_child) = pids.trim().split_once(' ').unwrap();
    let (left, its_child): (u32, u32) = (left.parse().unwrap(), its_child.parse().unwrap());
    let attached = real.call(&policy::attach_args(scope.unit(), &[left]));
    let apart = adopt(its_child);

    let dir = tempfile::tempdir().unwrap();
    let refusing = available_with(fake_busctl(
        dir.path(),
        "echo 'Call failed: Access denied' >&2\nexit 1",
    ));
    let refused = refusing.keep_detached(agent.id());
    let stayed = cgroup_of(left).unwrap_or_default();
    let moved = real.keep_detached(agent.id());
    let now = [left, its_child].map(|pid| cgroup_of(pid).unwrap_or_default());

    let back = real.call(&policy::attach_args(scope.unit(), &[left]));
    let script = format!(
        "kill -9 {}\nexec '{}' \"$@\"",
        agent.id(),
        real.busctl.as_ref().unwrap().display()
    );
    let mut ending = available_with(fake_busctl(dir.path(), &script));
    ending.bus_env = real.bus_env.clone();
    let broke_off = ending.keep_detached(agent.id());
    let after_its_end = real.keep_detached(agent.id());
    let own_now = cgroup_of(own).unwrap_or_default();
    // SAFETY: plain signals to the two sessions started above, which sleep for a minute.
    unsafe {
        libc::kill(-(left as i32), libc::SIGKILL);
        libc::kill(-(own as i32), libc::SIGKILL);
    }
    let _ = (agent.kill(), agent.wait());

    assert!(read.is_ok() && attached.is_ok() && back.is_ok());
    let why = "systemd refused: Call failed: Access denied";
    assert_eq!(refused, Err(why.to_owned()));
    assert!(stayed.ends_with(scope.unit()), "{stayed}");
    let moved = moved.unwrap().expect("a scope of its own");
    assert_ne!(moved, scope);
    assert!(now[0].ends_with(moved.unit()), "{now:?}");
    assert!(now[1].ends_with(apart.unit()), "{now:?}");
    assert_eq!(broke_off, Err("the agent ended meanwhile".to_owned()));
    assert_eq!(after_its_end, Ok(None));
    assert!(own_now.ends_with(scope.unit()), "{own_now}");
}

/// A systemd too old for a property gets the scope without that property and with the memory
/// limits, and is not asked for it again. Another refusal is not tried again.
#[test]
fn a_property_this_systemd_does_not_know_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let calls = dir.path().join("calls");
    let probe = available_with(fake_busctl(
        dir.path(),
        &format!(
            r#"echo "$*" >> '{}'
for property in OOMPolicy ManagedOOMPreference; do
  case "$*" in *" $property "*)
    echo "Call failed: Cannot set property $property, or unknown property." >&2
    exit 1;;
  esac
done"#,
            calls.display()
        ),
    ));
    let config = probe.config.clone().unwrap();
    let start = || {
        probe.start_scope(|features| {
            policy::start_args("goat2-agent-1-2-0.scope", 2, &config, None, features)
        })
    };
    assert!(start().is_ok());
    let lines = || -> Vec<String> {
        let text = std::fs::read_to_string(&calls).unwrap();
        text.lines().map(str::to_owned).collect()
    };
    let first = lines();
    assert_eq!(first.len(), 3, "{first:?}");
    for call in &first {
        assert!(
            call.contains("MemoryMaxScale") && call.contains("MemoryHighScale"),
            "{call}"
        );
    }
    assert!(first[1].contains("ManagedOOMPreference") && !first[1].contains("OOMPolicy"));
    assert!(!first[2].contains("ManagedOOMPreference"));
    assert_eq!(probe.oom_policy(), None);
    assert!(start().is_ok());
    assert_eq!(lines().len(), 4, "the refusals were remembered");

    let denied = tempfile::tempdir().unwrap();
    let calls = denied.path().join("calls");
    let probe = available_with(fake_busctl(
        denied.path(),
        &format!(
            "echo called >> '{}'\necho 'Call failed: Access denied' >&2\nexit 1",
            calls.display()
        ),
    ));
    let refused = probe.start_scope(|features| {
        policy::start_args("goat2-agent-1-2-0.scope", 2, &config, None, features)
    });
    assert!(refused.is_err_and(|f| f.reason.contains("Access denied")));
    assert_eq!(std::fs::read_to_string(&calls).unwrap(), "called\n");
    assert_eq!(probe.features(), Features::ALL);
}

/// What the kernel or systemd does after an out-of-memory kill, as diagnostics show it.
#[test]
fn the_reported_oom_policy_follows_the_check() {
    let mut probe = available_with(PathBuf::from("/bin/true"));
    assert_eq!(probe.oom_policy(), Some("continue"));
    probe.oom_group = Some(false);
    assert_eq!(probe.oom_policy(), Some("continue"));
    probe.oom_group = Some(true);
    assert_eq!(probe.oom_policy(), Some("kill"));
    probe.state = LimitState::Unavailable;
    assert_eq!(probe.oom_policy(), None);
}

/// A higher score is kept, a lower one is raised, and a process that is gone is ignored.
#[test]
fn the_oom_score_is_only_raised() {
    let mut child = sleeper();
    // CI runners start their jobs with a raised score, which the child inherits.
    let inherited = oom_score(child.id());
    let target = inherited + (1000 - inherited) / 2;
    assert!(target > inherited, "no room above {inherited}");
    assert!(raise_oom_score(child.id(), target));
    assert_eq!(oom_score(child.id()), target);
    assert!(!raise_oom_score(child.id(), target));
    assert!(!raise_oom_score(child.id(), inherited));
    assert_eq!(oom_score(child.id()), target);
    let _ = (child.kill(), child.wait());
    assert!(!raise_oom_score(child.id(), 1000));
}

/// Where a command goes when it cannot get a scope bound to its agent: into the agent's scope when
/// the manager refuses or tool limits are off, into its own when the agent's scope is gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_without_its_own_scope_still_gets_a_limit() {
    let _global = GLOBAL.lock().await;
    let real = Probe::run(&Machine::this());
    if real.state != LimitState::Available {
        assert!(real.reason.is_some(), "{real:?}");
        return;
    }
    let busctl = real.busctl.clone().unwrap();
    let mut children = [sleeper(), sleeper(), sleeper(), sleeper()];
    let [agent, refused, off, orphan] = &children;
    // Below the score under test even where the runner's own is 500 (allowed down to its minimum).
    let _ = std::fs::write(format!("/proc/{}/oom_score_adj", refused.id()), "0");
    let (scope, _) = real
        .adopt(agent.id(), start_time(agent.id()))
        .unwrap_or_else(|failure| panic!("{}", failure.reason));
    let limit = MemoryLimit::ToolOf(scope.clone());
    let in_scope = |pid: u32, unit: &str| cgroup_of(pid).is_some_and(|path| path.ends_with(unit));

    let dir = tempfile::tempdir().unwrap();
    let wrapped = Probe {
        bus_env: real.bus_env.clone(),
        ..available_with(fake_busctl(
            dir.path(),
            &format!(
                r#"case "$*" in *StartTransientUnit*goat2-tool-*)
  echo 'Call failed: Access denied' >&2
  exit 1;;
esac
exec {} "$@""#,
                busctl.display()
            ),
        ))
    };
    let (_placement, shared) = placement_for(refused.id());
    assert_eq!(place_with(&limit, &shared, &wrapped).as_ref(), Some(&scope));
    assert!(shared.owned.lock().unwrap().is_none());
    assert!(in_scope(refused.id(), scope.unit()));
    assert_eq!(oom_score(refused.id()), TOOL_OOM_SCORE_ADJ);
    let why = LAST_FALLBACK.lock().unwrap().clone().unwrap_or_default();
    assert!(why.contains("shares its agent's scope"), "{why}");

    // A command that already ended is no fallback; what it left running still gets a limit.
    let ended_shell = |script: &str| {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]).stdin(Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let shell = crate::spawn_guard::spawn_locked(|| command.spawn()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ended(shell.id()) && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(ended(shell.id()));
        shell
    };
    *LAST_FALLBACK.lock().unwrap() = None;
    let mut done = ended_shell("exit 0");
    let (_placement, shared) = placement_for(done.id());
    assert_eq!(place_with(&limit, &shared, &real), None);
    assert_eq!(*LAST_FALLBACK.lock().unwrap(), None);
    let _ = done.wait();
    let mut left = ended_shell("sleep 60 >/dev/null 2>&1 & exit 0");
    let survivors = policy::descendants(left.id(), &processes());
    assert_eq!(survivors.len(), 1, "{survivors:?}");
    let (_placement, shared) = placement_for(left.id());
    let placed = place_with(&limit, &shared, &real);
    let survivor_cgroup = cgroup_of(survivors[0]).unwrap_or_default();
    // SAFETY: the process group of our own unreaped child, so the id cannot have been reused.
    unsafe { libc::kill(-(left.id() as i32), libc::SIGKILL) };
    let _ = left.wait();
    assert!(placed.is_some());
    assert!(survivor_cgroup.ends_with(".scope"), "{survivor_cgroup}");
    assert!(survivor_cgroup.contains("/goat2-"), "{survivor_cgroup}");

    let shared_budget = Probe {
        tool: None,
        bus_env: real.bus_env.clone(),
        ..available_with(busctl)
    };
    let before = oom_score(off.id());
    let (_placement, shared) = placement_for(off.id());
    assert_eq!(
        place_with(&limit, &shared, &shared_budget).as_ref(),
        Some(&scope)
    );
    assert!(shared.owned.lock().unwrap().is_none());
    assert_eq!(oom_score(off.id()), before);

    let gone = MemoryLimit::ToolOf(AgentScope {
        unit: "goat2-agent-0-0-0.scope".to_owned(),
    });
    let (_placement, shared) = placement_for(orphan.id());
    let own = place_with(&gone, &shared, &real).expect("its own scope");
    assert!(own.unit().starts_with(policy::TOOL_PREFIX), "{own:?}");
    assert_eq!(shared.owned.lock().unwrap().as_ref(), Some(&own));
    assert!(in_scope(orphan.id(), own.unit()));

    for child in &mut children {
        let _ = (child.kill(), child.wait());
    }
}

/// A scope whose host is gone, an agent's or a command's, is stopped at the next check, ending what
/// still runs in it.
#[test]
fn scopes_of_gone_hosts_are_stopped() {
    let probe = Probe::run(&Machine::this());
    if probe.state != LimitState::Available {
        assert!(probe.reason.is_some(), "{probe:?}");
        return;
    }
    let mut gone = Command::new("true");
    let mut gone = crate::spawn_guard::spawn_locked(|| gone.spawn()).unwrap();
    let gone_pid = gone.id();
    gone.wait().unwrap();
    let config = probe.config.clone().unwrap();
    let mut orphans = [policy::UNIT_PREFIX, policy::TOOL_PREFIX].map(|prefix| {
        let orphan = sleeper();
        let unit = format!("{prefix}{gone_pid}-{}-0.scope", orphan.id());
        let args = policy::start_args(&unit, orphan.id(), &config, None, probe.features());
        assert!(probe.call(&args).is_ok());
        let joined = Instant::now() + Duration::from_secs(10);
        while !cgroup_of(orphan.id()).is_some_and(|p| p.ends_with(&unit)) && Instant::now() < joined
        {
            std::thread::yield_now();
        }
        assert!(cgroup_of(orphan.id()).is_some_and(|p| p.ends_with(&unit)));
        orphan
    });
    probe.sweep_stale();
    for orphan in &mut orphans {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut ended = None;
        while ended.is_none() && Instant::now() < deadline {
            ended = orphan.try_wait().unwrap();
            std::thread::yield_now();
        }
        // Reap it either way (a no-op once it ended).
        let _ = orphan.kill();
        let _ = orphan.wait();
        assert!(ended.is_some(), "the gone host's scope was not stopped");
    }
}
