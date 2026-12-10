use super::*;
use std::os::unix::fs::PermissionsExt;

fn machine(busctl: Option<&str>) -> Machine {
    Machine {
        max: None,
        high: None,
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
    let hanging = Arc::new(Probe {
        state: LimitState::Available,
        reason: None,
        transient: false,
        config: policy::config(None, None).unwrap(),
        busctl: Some(busctl),
        bound: None,
        bus_env: Vec::new(),
    });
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
    let logging = Arc::new(Probe {
        state: LimitState::Available,
        reason: None,
        transient: false,
        config: policy::config(None, None).unwrap(),
        busctl: Some(busctl),
        bound: None,
        bus_env: Vec::new(),
    });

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

/// A scope whose host is gone is stopped at the next check, ending what still runs in it.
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
    let mut orphan = sleeper();
    let unit = format!("{}{gone_pid}-{}-0.scope", policy::UNIT_PREFIX, orphan.id());
    let config = probe.config.clone().unwrap();
    assert!(
        probe
            .call(&policy::start_args(&unit, orphan.id(), &config, None))
            .is_ok()
    );
    let joined = Instant::now() + Duration::from_secs(10);
    while !cgroup_of(orphan.id()).is_some_and(|p| p.ends_with(&unit)) && Instant::now() < joined {
        std::thread::yield_now();
    }
    assert!(cgroup_of(orphan.id()).is_some_and(|p| p.ends_with(&unit)));
    probe.sweep_stale();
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
