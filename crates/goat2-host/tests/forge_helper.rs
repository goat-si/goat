//! End-to-end tests of the Rust supervisor with the Node test fixtures.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::{
    ffi::OsString,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};

use goat2_host::forge::{
    ForgeBackend, ForgeError, ForgeService, PullRequestRef,
    helper::{HelperBackend, HelperConfig},
};
use serde_json::{Value, json};
use tempfile::TempDir;

fn scratch() -> TempDir {
    let path = PathBuf::from(
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .expect("home directory"),
    )
    .join(".cache/goat2/scratch/forge");
    std::fs::create_dir_all(&path).unwrap();
    tempfile::Builder::new()
        .prefix("helper-test-")
        .tempdir_in(path)
        .unwrap()
}
fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/forge-helper/test/fixtures")
        .join(name)
}
/// Loader hook for fixtures that import the lifted v1 sources.
#[cfg(unix)]
fn v1_hooks() -> PathBuf {
    helper_dependencies();
    fixture("../support/v1Hooks.ts")
}
/// The Node fixtures import the helper's dependencies (`effect` and the
/// workspace contracts). A fresh checkout has none, so install them once with
/// the repository's frozen lockfile, then reuse them: a stamp of the lockfile
/// and the helper manifest skips the install until either changes.
fn helper_dependencies() {
    static READY: OnceLock<()> = OnceLock::new();
    READY.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let helper = root.join("apps/forge-helper");
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for input in [root.join("pnpm-lock.yaml"), helper.join("package.json")] {
            std::hash::Hash::hash(
                &std::fs::read(&input)
                    .unwrap_or_else(|error| panic!("read {}: {error}", input.display())),
                &mut hasher,
            );
        }
        let key = format!("{:016x}\n", std::hash::Hasher::finish(&hasher));
        let stamp = helper.join("node_modules/.goat2-test-install");
        let installed = || helper.join("node_modules/effect").is_dir();
        if installed() && std::fs::read_to_string(&stamp).ok().as_deref() == Some(key.as_str()) {
            return;
        }
        let preflight = std::process::Command::new(root.join("scripts/disk-preflight.sh"))
            .current_dir(&root)
            .output()
            .expect("run scripts/disk-preflight.sh before installing forge-helper dependencies");
        assert!(
            preflight.status.success(),
            "forge-helper dependencies need installing and scripts/disk-preflight.sh refused the install:\n{}{}",
            String::from_utf8_lossy(&preflight.stdout),
            String::from_utf8_lossy(&preflight.stderr)
        );
        let install = std::process::Command::new("pnpm")
            .current_dir(&root)
            .args([
                "install",
                "--frozen-lockfile",
                "--filter",
                "@goat2/forge-helper...",
                "--config.confirmModulesPurge=false",
            ])
            .output()
            .unwrap_or_else(|error| {
                panic!("forge-helper dependencies need installing and `pnpm` could not start: {error}")
            });
        assert!(
            install.status.success() && installed(),
            "`pnpm install --frozen-lockfile --filter @goat2/forge-helper...` failed:\n{}{}",
            String::from_utf8_lossy(&install.stdout),
            String::from_utf8_lossy(&install.stderr)
        );
        std::fs::write(&stamp, key).expect("write the forge-helper install stamp");
    });
}
fn key(number: u32) -> PullRequestRef {
    PullRequestRef {
        cwd: "/repo".into(),
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(number).unwrap(),
    }
}
fn summary(number: u32) -> Value {
    json!({"host":"github.com", "repository":"owner/repo", "number": number, "url":"https://example.test/pr", "state":"open", "title":format!("PR {number}"), "headBranch":"feature", "baseBranch":"main", "isDraft":false, "updatedAt":null, "syncedAt":"now"})
}
fn node_executable() -> &'static Path {
    static NODE: OnceLock<PathBuf> = OnceLock::new();
    NODE.get_or_init(|| {
        helper_dependencies();
        let output = std::process::Command::new("node")
            .args(["-p", "process.execPath"])
            .output()
            .expect("resolve the Node executable from PATH");
        assert!(output.status.success(), "Node executable lookup failed");
        let stdout = String::from_utf8(output.stdout).expect("Node executable path is UTF-8");
        let path = PathBuf::from(stdout.trim_end_matches(['\r', '\n']));
        assert!(
            path.is_absolute() && path.is_file(),
            "invalid Node executable path"
        );
        path
    })
}
fn config(entry: &str, args: Vec<OsString>, timeout: Duration) -> HelperConfig {
    let mut all = vec![fixture(entry).into_os_string()];
    all.extend(args);
    HelperConfig {
        program: node_executable().into(),
        args: all,
        initialize: json!({"protocol":1,"driver":"fake","fake":{"pullRequests":[summary(1), summary(2)]}}),
        timeout,
        initialization_timeout: None,
        run_as_node: false,
    }
}
fn supervised(events: &Path, extra: Value, timeout: Duration) -> Arc<HelperBackend> {
    supervised_with_initialization_timeout(events, extra, timeout, None)
}
fn supervised_with_initialization_timeout(
    events: &Path,
    extra: Value,
    timeout: Duration,
    initialization_timeout: Option<Duration>,
) -> Arc<HelperBackend> {
    let mut settings = extra.as_object().unwrap().clone();
    settings.insert("eventFile".into(), json!(events));
    let mut config = config(
        "supervised-main.ts",
        vec![
            "--config".into(),
            serde_json::to_string(&settings).unwrap().into(),
        ],
        timeout,
    );
    config.initialization_timeout = initialization_timeout;
    Arc::new(HelperBackend::new(config))
}
fn events(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
async fn wait_event(path: &Path, event: &str, count: usize) -> Vec<Value> {
    wait_event_with_timeout(path, event, count, Duration::from_secs(10)).await
}
async fn wait_event_with_timeout(
    path: &Path,
    event: &str,
    count: usize,
    limit: Duration,
) -> Vec<Value> {
    tokio::time::timeout(limit, async {
        loop {
            let all = events(path);
            if all.iter().filter(|e| e["event"] == event).count() >= count {
                return all;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture event deadline")
}

// The fixture and its child both attest readiness by writing their own PIDs. A guard also
// cleans up the detached processes when this regression is run against the old code.
#[cfg(unix)]
struct TreeGuard(Vec<i32>);
#[cfg(unix)]
impl Drop for TreeGuard {
    fn drop(&mut self) {
        for pid in &self.0 {
            // SAFETY: these PIDs belong to fixture processes started by this test.
            unsafe {
                libc::kill(*pid, libc::SIGKILL);
            }
        }
    }
}
#[cfg(unix)]
async fn wait_pid_file(path: &Path) -> i32 {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(value) = std::fs::read_to_string(path)
                && let Ok(pid) = value.parse::<i32>()
                && pid > 0
            {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture PID readiness")
}
#[cfg(unix)]
fn stopped(pid: i32) -> bool {
    // SAFETY: signal 0 only queries the fixture process.
    if unsafe { libc::kill(pid, 0) } != 0 {
        return std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    }
    let output = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let state = String::from_utf8(output.stdout).unwrap();
    state.trim().is_empty() || state.trim_start().starts_with('Z')
}
#[cfg(unix)]
async fn wait_stopped(pid: i32) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !stopped(pid) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("fixture process {pid} still running"));
}

#[cfg(unix)]
#[tokio::test]
async fn provider_tree_dies_on_helper_sigkill_and_generation_retirement() {
    for crash in [true, false] {
        let dir = scratch();
        let helper_file = dir.path().join("helper");
        let child_file = dir.path().join("child");
        let descendant_file = dir.path().join("descendant");
        let retire_file = dir.path().join("retire");
        let group_file = dir.path().join("group");
        let hook = v1_hooks();
        let backend = Arc::new(HelperBackend::new(HelperConfig {
            program: node_executable().into(),
            args: vec![
                "--import".into(),
                hook.into_os_string(),
                fixture("provider-tree-main.ts").into_os_string(),
                helper_file.as_os_str().into(),
                child_file.as_os_str().into(),
                descendant_file.as_os_str().into(),
                retire_file.as_os_str().into(),
                group_file.as_os_str().into(),
                "after".into(),
            ],
            initialize: json!({"protocol":1,"driver":"fake"}),
            timeout: Duration::from_secs(30),
            initialization_timeout: None,
            run_as_node: false,
        }));
        let pending = tokio::spawn({
            let backend = backend.clone();
            async move { backend.read_pull_request(&key(1)).await }
        });
        let mut guard = TreeGuard(Vec::new());
        let helper = wait_pid_file(&helper_file).await;
        guard.0.push(helper);
        let group = wait_pid_file(&group_file).await;
        guard.0.push(group);
        let child = wait_pid_file(&child_file).await;
        guard.0.push(child);
        let descendant = wait_pid_file(&descendant_file).await;
        guard.0.push(descendant);
        assert!(!stopped(child) && !stopped(descendant));
        if crash {
            // SAFETY: this is the helper started by this test, not its process group.
            assert_eq!(unsafe { libc::kill(helper, libc::SIGKILL) }, 0);
        } else {
            std::fs::write(retire_file, b"retire").unwrap();
        }
        assert!(
            tokio::time::timeout(Duration::from_secs(10), pending)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        wait_stopped(helper).await;
        guard.0.retain(|pid| *pid != helper);
        wait_stopped(child).await;
        guard.0.retain(|pid| *pid != child);
        wait_stopped(descendant).await;
        guard.0.retain(|pid| *pid != descendant);
        wait_stopped(group).await;
        guard.0.retain(|pid| *pid != group);
        backend.shutdown().await.unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn obsolete_group_announcement_retires_helper() {
    let dir = scratch();
    let helper_file = dir.path().join("helper");
    let child_file = dir.path().join("child");
    let descendant_file = dir.path().join("descendant");
    let announcement_file = dir.path().join("announced");
    let backend = Arc::new(HelperBackend::new(HelperConfig {
        program: node_executable().into(),
        args: vec![
            fixture("raw-group-main.ts").into_os_string(),
            helper_file.as_os_str().into(),
            child_file.as_os_str().into(),
            descendant_file.as_os_str().into(),
            announcement_file.as_os_str().into(),
        ],
        initialize: json!({"protocol":1,"driver":"fake"}),
        timeout: Duration::from_secs(30),
        initialization_timeout: None,
        run_as_node: false,
    }));
    let pending = tokio::spawn({
        let backend = backend.clone();
        async move { backend.read_pull_request(&key(1)).await }
    });
    let mut guard = TreeGuard(Vec::new());
    let helper = wait_pid_file(&helper_file).await;
    guard.0.push(helper);
    let child = wait_pid_file(&child_file).await;
    guard.0.push(child);
    let descendant = wait_pid_file(&descendant_file).await;
    guard.0.push(descendant);
    wait_pid_file(&announcement_file).await;
    assert!(
        tokio::time::timeout(Duration::from_secs(10), pending)
            .await
            .unwrap()
            .unwrap()
            .is_err()
    );
    wait_stopped(helper).await;
    guard.0.retain(|pid| *pid != helper);
    // This deliberately non-cooperative fixture has no lifeline. The test owns
    // and individually stops it, rather than signalling its numeric group ID.
    for pid in [child, descendant] {
        // SAFETY: both are live fixture processes owned by this test.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
        wait_stopped(pid).await;
        guard.0.retain(|value| *value != pid);
    }
    backend.shutdown().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn helper_death_before_handoff_never_launches_credentialed_child() {
    let dir = scratch();
    let helper_file = dir.path().join("helper");
    let child_file = dir.path().join("child");
    let descendant_file = dir.path().join("descendant");
    let group_file = dir.path().join("group");
    let backend = Arc::new(HelperBackend::new(HelperConfig {
        program: node_executable().into(),
        args: vec![
            "--import".into(),
            v1_hooks().into_os_string(),
            fixture("provider-tree-main.ts").into_os_string(),
            helper_file.as_os_str().into(),
            child_file.as_os_str().into(),
            descendant_file.as_os_str().into(),
            dir.path().join("retire").into_os_string(),
            group_file.as_os_str().into(),
            "before".into(),
        ],
        initialize: json!({"protocol":1,"driver":"fake"}),
        timeout: Duration::from_secs(30),
        initialization_timeout: None,
        run_as_node: false,
    }));
    let pending = tokio::spawn({
        let backend = backend.clone();
        async move { backend.read_pull_request(&key(1)).await }
    });
    let mut guard = TreeGuard(Vec::new());
    let helper = wait_pid_file(&helper_file).await;
    guard.0.push(helper);
    let wrapper = wait_pid_file(&group_file).await;
    guard.0.push(wrapper);
    assert!(!stopped(wrapper));
    #[cfg(target_os = "linux")]
    {
        let env = std::fs::read(format!("/proc/{wrapper}/environ")).unwrap();
        assert!(
            !env.windows(b"synthetic-provider-token".len())
                .any(|w| w == b"synthetic-provider-token")
        );
    }
    // SAFETY: this PID is the test's helper, and its wrapper is waiting for launch data.
    assert_eq!(unsafe { libc::kill(helper, libc::SIGKILL) }, 0);
    assert!(
        tokio::time::timeout(Duration::from_secs(10), pending)
            .await
            .unwrap()
            .unwrap()
            .is_err()
    );
    wait_stopped(helper).await;
    guard.0.retain(|pid| *pid != helper);
    wait_stopped(wrapper).await;
    guard.0.retain(|pid| *pid != wrapper);
    assert!(
        !child_file.exists(),
        "the CLI that checks the synthetic token never started"
    );
    assert!(!descendant_file.exists());
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn lazy_start_coalescing_and_different_key_startup_share_one_initialize() {
    let dir = scratch();
    let event_file = dir.path().join("events.jsonl");
    let release = dir.path().join("release");
    let backend = supervised(
        &event_file,
        json!({"initializeReleaseFile":release}),
        Duration::from_secs(30),
    );
    let service = ForgeService::new(backend.clone());
    let one = service.open_surface(key(1));
    let two = service.open_surface(key(2));
    assert!(!event_file.exists());
    let first_service = service.clone();
    let first = tokio::spawn(async move { first_service.read(one).await });
    let second_service = service.clone();
    let second = tokio::spawn(async move { second_service.read(two).await });
    let all = wait_event(&event_file, "initialize", 1).await;
    assert_eq!(all.iter().filter(|e| e["event"] == "spawn").count(), 1);
    assert_eq!(all.iter().filter(|e| e["event"] == "initialize").count(), 1);
    assert_eq!(all.iter().filter(|e| e["event"] == "call").count(), 0);
    std::fs::write(release, b"release").unwrap();
    assert_eq!(first.await.unwrap().unwrap().title, "PR 1");
    assert_eq!(second.await.unwrap().unwrap().title, "PR 2");
    assert_eq!(
        events(&event_file)
            .iter()
            .filter(|e| e["event"] == "call")
            .count(),
        2
    );
    assert_eq!(service.read(one).await.unwrap().title, "PR 1");
    assert_eq!(
        events(&event_file)
            .iter()
            .filter(|e| e["event"] == "call")
            .count(),
        2
    );
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn direct_exit_settles_and_next_read_restarts() {
    let dir = scratch();
    let event_file = dir.path().join("events.jsonl");
    let release = dir.path().join("release");
    let backend = supervised_with_initialization_timeout(
        &event_file,
        json!({"crashOnGet":1,"holdStdoutMs":if cfg!(unix) { 20000 } else { 0 },"initializeReleaseFile":release}),
        Duration::from_secs(5),
        Some(Duration::from_secs(30)),
    );
    let service = ForgeService::new(backend.clone());
    let first = service.open_surface(key(1));
    let next = service.open_surface(key(2));

    // Both generations wait in initialize until their helper has started, so
    // the short read budgets below measure crash handling, not process startup.
    let bootstrap = tokio::spawn({
        let backend = backend.clone();
        async move { backend.read_pull_request(&key(1)).await }
    });
    wait_event(&event_file, "initialize", 1).await;
    bootstrap.abort();
    let _ = bootstrap.await;
    std::fs::write(&release, b"release").unwrap();
    let crashing = tokio::spawn({
        let service = service.clone();
        async move { service.read(first).await }
    });
    wait_event(&event_file, "call", 1).await;
    std::fs::remove_file(&release).unwrap();
    assert_eq!(crashing.await.unwrap(), Err(ForgeError::Transport));

    let bootstrap = tokio::spawn({
        let backend = backend.clone();
        async move { backend.read_pull_request(&key(2)).await }
    });
    wait_event(&event_file, "initialize", 2).await;
    bootstrap.abort();
    let _ = bootstrap.await;
    std::fs::write(&release, b"release").unwrap();
    assert_eq!(service.read(next).await.unwrap().title, "PR 2");
    let all = wait_event(&event_file, "spawn", 2).await;
    let pids: Vec<_> = all
        .iter()
        .filter(|e| e["event"] == "spawn")
        .map(|e| e["pid"].as_u64().unwrap())
        .collect();
    assert_eq!(pids.len(), 2);
    assert_ne!(pids[0], pids[1]);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn last_waiter_drop_and_timeout_cancel_the_dispatched_request() {
    let dir = scratch();
    let event_file = dir.path().join("events.jsonl");
    let release = dir.path().join("release");
    let backend = supervised_with_initialization_timeout(
        &event_file,
        json!({"delayMs":12000,"initializeReleaseFile":release}),
        Duration::from_secs(4),
        Some(Duration::from_secs(30)),
    );
    let bootstrap = tokio::spawn({
        let backend = backend.clone();
        async move { backend.read_pull_request(&key(1)).await }
    });
    wait_event(&event_file, "initialize", 1).await;
    bootstrap.abort();
    let _ = bootstrap.await;
    std::fs::write(release, b"release").unwrap();
    let service = ForgeService::new(backend.clone());
    let id = service.open_surface(key(1));
    let s = service.clone();
    let pending = tokio::spawn(async move { s.read(id).await });
    wait_event(&event_file, "call", 1).await;
    pending.abort();
    let _ = pending.await;
    wait_event(&event_file, "cancel", 1).await;
    assert_eq!(service.read(id).await, Err(ForgeError::Timeout));
    wait_event(&event_file, "cancel", 2).await;
    assert_eq!(
        events(&event_file)
            .iter()
            .filter(|e| e["event"] == "call")
            .count(),
        2
    );
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn raw_invalid_summaries_fail_closed_and_max_u32_is_accepted() {
    for mode in [
        "wrong_identity",
        "missing_updated_at",
        "null_author",
        "unknown_field",
        "invalid_author",
        "unknown_author",
        "count_negative",
        "count_fractional",
        "count_overflow",
        "null_count",
        "missing_title",
        "malformed_json",
        "invalid_utf8",
        "oversized",
        "unknown_envelope",
        "wrong_id",
    ] {
        let dir = scratch();
        let state_file = dir.path().join("state");
        let backend = Arc::new(HelperBackend::new(config(
            "raw-main.ts",
            vec![
                "--mode".into(),
                format!("{mode},valid").into(),
                "--state-file".into(),
                state_file.as_os_str().into(),
            ],
            Duration::from_secs(30),
        )));
        let service = ForgeService::new(backend.clone());
        let id = service.open_surface(key(1));
        assert_eq!(service.read(id).await, Err(ForgeError::Transport), "{mode}");
        assert_eq!(
            service.read(id).await.unwrap().title,
            "fixture",
            "a later valid response must replace the failure: {mode}"
        );
        assert_eq!(service.read(id).await.unwrap().title, "fixture");
        assert_eq!(std::fs::read_to_string(state_file).unwrap(), "2");
        backend.shutdown().await.unwrap();
    }
    let backend = Arc::new(HelperBackend::new(config(
        "raw-main.ts",
        vec!["--mode".into(), "count_max".into()],
        Duration::from_secs(30),
    )));
    let service = ForgeService::new(backend.clone());
    let id = service.open_surface(key(1));
    assert_eq!(service.read(id).await.unwrap().additions, Some(u32::MAX));
    backend.shutdown().await.unwrap();
}

// A separate test process receives a canary and a changed nice value without mutating this
// concurrently-running test process. The probe observes the live fixture's process group/priority.
#[cfg(unix)]
#[test]
fn helper_inherits_only_allowlisted_environment_and_has_own_niced_group() {
    use std::os::unix::process::CommandExt;
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args(["--exact", "helper_environment_probe", "--nocapture"])
        .env("GOAT2_FORGE_TEST_SECRET", "forge-canary-do-not-inherit");
    // SAFETY: this runs in the test subprocess before exec; it changes only that subprocess.
    unsafe {
        child.pre_exec(|| {
            let nice = libc::getpriority(libc::PRIO_PROCESS, 0);
            if libc::setpriority(libc::PRIO_PROCESS, 0, (nice + 5).min(19)) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    assert!(child.status().unwrap().success());
}

#[cfg(unix)]
#[test]
fn helper_environment_probe() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let dir = scratch();
        let event_file = dir.path().join("events.jsonl");
        let backend = supervised(&event_file, json!({}), Duration::from_secs(30));
        let service = ForgeService::new(backend.clone());
        let id = service.open_surface(key(1));
        assert_eq!(service.read(id).await.unwrap().title, "PR 1");
        let all = wait_event(&event_file, "spawn", 1).await;
        let pid = all.iter().find(|e| e["event"] == "spawn").unwrap()["pid"]
            .as_u64()
            .unwrap() as i32;
        // SAFETY: these functions only query the observed fixture and current process.
        unsafe {
            assert_eq!(libc::getpgid(pid), pid);
            let parent_nice = libc::getpriority(libc::PRIO_PROCESS, 0);
            let child_nice = libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t);
            assert_eq!(child_nice, (parent_nice + 10).min(19));
        }
        #[cfg(target_os = "linux")]
        {
            let environment = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
            let names: Vec<_> = environment
                .split(|b| *b == 0)
                .filter(|entry| !entry.is_empty())
                .map(|entry| entry.split(|b| *b == b'=').next().unwrap())
                .collect();
            assert!(
                !environment
                    .windows(b"forge-canary-do-not-inherit".len())
                    .any(|w| w == b"forge-canary-do-not-inherit")
            );
            for name in names {
                assert!(
                    [
                        b"PATH".as_slice(),
                        b"HOME",
                        b"TMPDIR",
                        b"TEMP",
                        b"TMP",
                        b"LANG",
                        b"LC_ALL",
                        b"SYSTEMROOT",
                        b"WINDIR"
                    ]
                    .contains(&name)
                );
            }
        }
        backend.shutdown().await.unwrap();
    });
}

#[tokio::test]
async fn shared_read_survives_one_close_and_invalidation_cancels_last_waiter() {
    let dir = scratch();
    let event_file = dir.path().join("events.jsonl");
    let backend = supervised(&event_file, json!({"delayMs":700}), Duration::from_secs(30));
    let service = ForgeService::new(backend.clone());
    let first = service.open_surface(key(1));
    let second = service.open_surface(key(1));
    let mut a = Box::pin(service.read(first));
    let mut b = Box::pin(service.read(second));
    assert!(futures_util::poll!(a.as_mut()).is_pending());
    assert!(futures_util::poll!(b.as_mut()).is_pending());
    let (a, b, ()) = tokio::join!(a, b, async {
        wait_event(&event_file, "call", 1).await;
        assert!(service.close_surface(first));
    });
    assert_eq!(a, Err(ForgeError::SurfaceClosed));
    assert_eq!(b.unwrap().title, "PR 1");
    assert_eq!(
        events(&event_file)
            .iter()
            .filter(|e| e["event"] == "call")
            .count(),
        1
    );
    assert_eq!(
        events(&event_file)
            .iter()
            .filter(|e| e["event"] == "cancel")
            .count(),
        0
    );

    service.invalidate(&key(1));
    let s = service.clone();
    let old = tokio::spawn(async move { s.read(second).await });
    wait_event(&event_file, "call", 2).await;
    service.invalidate(&key(1));
    assert_eq!(old.await.unwrap(), Err(ForgeError::Invalidated));
    wait_event(&event_file, "cancel", 1).await;
    assert_eq!(service.read(second).await.unwrap().title, "PR 1");
    assert_eq!(
        events(&event_file)
            .iter()
            .filter(|e| e["event"] == "call")
            .count(),
        3
    );
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn production_entry_rejects_fake_and_drops_untrusted_stderr() {
    let backend = Arc::new(HelperBackend::new(config(
        "noisy-main.ts",
        vec![],
        Duration::from_secs(30),
    )));
    let service = ForgeService::new(backend.clone());
    let id = service.open_surface(key(1));
    let error = service.read(id).await.unwrap_err();
    assert_eq!(error, ForgeError::Unavailable);
    assert!(!format!("{error:?} {error}").contains("noise"));
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_is_bounded_with_a_delayed_inflight_call() {
    let dir = scratch();
    let event_file = dir.path().join("events.jsonl");
    let release = dir.path().join("release");
    let backend = supervised_with_initialization_timeout(
        &event_file,
        json!({"delayMs":30000,"initializeReleaseFile":release}),
        Duration::from_secs(4),
        Some(Duration::from_secs(30)),
    );
    let bootstrap = tokio::spawn({
        let backend = backend.clone();
        async move { backend.read_pull_request(&key(1)).await }
    });
    wait_event(&event_file, "initialize", 1).await;
    bootstrap.abort();
    let _ = bootstrap.await;
    std::fs::write(release, b"release").unwrap();
    let service = ForgeService::new(backend.clone());
    let id = service.open_surface(key(1));
    let pending = tokio::spawn(async move { service.read(id).await });
    wait_event(&event_file, "call", 1).await;
    assert!(!pending.is_finished());
    let shutdown = tokio::time::timeout(Duration::from_secs(8), backend.shutdown())
        .await
        .expect("shutdown deadline");
    assert!(matches!(
        shutdown,
        Ok(()) | Err(ForgeError::Timeout | ForgeError::Transport)
    ));
    assert!(matches!(
        pending.await.unwrap(),
        Err(ForgeError::Timeout | ForgeError::Transport | ForgeError::Cancelled)
    ));

    // Hold the initialization response so the helper cannot flush its shutdown
    // reply. Its own shutdown grace is longer than the host's deadline.
    let dir = scratch();
    let event_file = dir.path().join("events.jsonl");
    let frame_file = dir.path().join("frames.jsonl");
    let release = dir.path().join("release");
    let backend = supervised_with_initialization_timeout(
        &event_file,
        json!({"initializeReleaseFile":release,"frameFile":frame_file}),
        Duration::from_secs(2),
        Some(Duration::from_secs(30)),
    );
    let bootstrap = tokio::spawn({
        let backend = backend.clone();
        async move { backend.read_pull_request(&key(1)).await }
    });
    wait_event(&event_file, "initialize", 1).await;
    bootstrap.abort();
    let _ = bootstrap.await;

    let shutdown = tokio::time::timeout(Duration::from_secs(4), async {
        let shutdown = tokio::spawn({
            let backend = backend.clone();
            async move { backend.shutdown().await }
        });
        // The fixture must have received shutdown, not just the initial request.
        loop {
            if events(&frame_file)
                .iter()
                .any(|frame| frame["method"] == "shutdown")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        shutdown.await.unwrap()
    })
    .await
    .expect("shutdown deadline with blocked output");
    assert_eq!(shutdown, Err(ForgeError::Timeout));
}

#[tokio::test]
async fn shutdown_drains_sixty_four_delayed_reads() {
    let dir = scratch();
    let event_file = dir.path().join("events.jsonl");
    let frame_file = dir.path().join("frames.jsonl");
    let release = dir.path().join("release");
    let backend = supervised(
        &event_file,
        json!({"readReleaseFile":release, "frameFile":frame_file}),
        Duration::from_secs(60),
    );
    let mut reads = Vec::new();
    for _ in 0..64 {
        let backend = backend.clone();
        reads.push(tokio::spawn(async move {
            backend.read_pull_request(&key(1)).await
        }));
    }
    wait_event(&event_file, "call", 64).await;
    assert!(reads.iter().all(|read| !read.is_finished()));

    let extra = backend.read_pull_request(&key(1)).await.unwrap_err();
    assert_eq!(extra.downcast_ref::<ForgeError>(), Some(&ForgeError::Busy));
    let shutdown = tokio::spawn({
        let backend = backend.clone();
        async move { backend.shutdown().await }
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while !events(&frame_file)
            .iter()
            .any(|frame| frame["method"] == "shutdown")
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("shutdown request readiness");
    std::fs::write(release, b"release").unwrap();
    assert_eq!(shutdown.await.unwrap(), Ok(()));
    for read in reads {
        assert_eq!(read.await.unwrap().unwrap().title, "PR 1");
    }
    assert_eq!(
        events(&event_file)
            .iter()
            .filter(|e| e["event"] == "call")
            .count(),
        64
    );
}

#[tokio::test]
async fn staggered_startup_joiner_keeps_its_own_deadline() {
    let dir = scratch();
    let event_file = dir.path().join("events.jsonl");
    let release = dir.path().join("release");
    // The generation outlives bootstrap and both joiners' individual budgets.
    let backend = supervised_with_initialization_timeout(
        &event_file,
        json!({"initializeReleaseFile": release}),
        Duration::from_secs(4),
        Some(Duration::from_secs(30)),
    );
    let bootstrap = tokio::spawn({
        let backend = backend.clone();
        async move { backend.read_pull_request(&key(1)).await }
    });
    wait_event(&event_file, "initialize", 1).await;
    bootstrap.abort();
    let _ = bootstrap.await;
    let first_key = key(1);
    let second_key = key(2);
    let mut first = Box::pin(backend.read_pull_request(&first_key));
    assert!(futures_util::poll!(first.as_mut()).is_pending());
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut second = Box::pin(backend.read_pull_request(&second_key));
    assert!(futures_util::poll!(second.as_mut()).is_pending());
    let error = first.await.unwrap_err();
    assert_eq!(
        error.downcast_ref::<ForgeError>(),
        Some(&ForgeError::Timeout)
    );
    std::fs::write(release, b"release").unwrap();
    assert_eq!(second.await.unwrap().title, "PR 2");
    let all = events(&event_file);
    assert_eq!(all.iter().filter(|e| e["event"] == "spawn").count(), 1);
    let calls: Vec<_> = all
        .iter()
        .filter(|e| e["event"] == "call")
        .map(|e| e["number"].as_u64().unwrap())
        .collect();
    assert_eq!(calls, vec![2]);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn stalled_initialization_expires_and_a_later_read_starts_a_new_generation() {
    let dir = scratch();
    let event_file = dir.path().join("events.jsonl");
    let release = dir.path().join("release");
    let backend = supervised_with_initialization_timeout(
        &event_file,
        json!({"initializeReleaseFile": release}),
        Duration::from_secs(60),
        Some(Duration::from_secs(25)),
    );
    let bootstrap = tokio::spawn({
        let backend = backend.clone();
        async move { backend.read_pull_request(&key(1)).await }
    });
    wait_event(&event_file, "initialize", 1).await;
    // Startup has a bounded ten-second readiness wait. Leave ample generation
    // lifetime after that wait, then observe expiry from a fresh caller whose
    // own request budget cannot be mistaken for the initialization deadline.
    bootstrap.abort();
    let _ = bootstrap.await;
    let ready_at = tokio::time::Instant::now();
    let observed = tokio::spawn({
        let backend = backend.clone();
        async move { backend.read_pull_request(&key(1)).await }
    });
    let error = tokio::time::timeout(Duration::from_secs(27), observed)
        .await
        .expect("stalled generation did not expire")
        .unwrap()
        .unwrap_err();
    assert!(
        ready_at.elapsed() >= Duration::from_secs(4),
        "generation expired before it had stalled for four seconds after readiness"
    );
    assert_eq!(
        error.downcast_ref::<ForgeError>(),
        Some(&ForgeError::Timeout)
    );
    // The caller's budget is longer than the generation's, so this timeout
    // came from the stalled generation. A later read must start a replacement.
    let second = tokio::spawn({
        let backend = backend.clone();
        async move { backend.read_pull_request(&key(2)).await }
    });
    wait_event(&event_file, "initialize", 2).await;
    std::fs::write(release, b"release").unwrap();
    assert_eq!(second.await.unwrap().unwrap().title, "PR 2");
    let all = events(&event_file);
    assert_eq!(all.iter().filter(|e| e["event"] == "spawn").count(), 2);
    let calls: Vec<_> = all
        .iter()
        .filter(|e| e["event"] == "call")
        .map(|e| e["number"].as_u64().unwrap())
        .collect();
    assert_eq!(calls, vec![2]);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn dropping_during_initialize_never_dispatches_the_abandoned_get() {
    let dir = scratch();
    let event_file = dir.path().join("events.jsonl");
    let release = dir.path().join("release");
    let backend = supervised(
        &event_file,
        json!({"initializeReleaseFile":release}),
        Duration::from_secs(30),
    );
    let service = ForgeService::new(backend.clone());
    let abandoned = service.open_surface(key(1));
    let retained = service.open_surface(key(2));
    let s = service.clone();
    let read = tokio::spawn(async move { s.read(abandoned).await });
    wait_event(&event_file, "initialize", 1).await;
    read.abort();
    let _ = read.await;
    std::fs::write(release, b"release").unwrap();
    assert_eq!(service.read(retained).await.unwrap().title, "PR 2");
    let calls: Vec<_> = events(&event_file)
        .into_iter()
        .filter(|e| e["event"] == "call")
        .map(|e| e["number"].as_u64().unwrap())
        .collect();
    assert_eq!(calls, vec![2]);
    assert_eq!(
        events(&event_file)
            .iter()
            .filter(|e| e["event"] == "cancel")
            .count(),
        0
    );
    backend.shutdown().await.unwrap();
}

fn credential_metadata(account: &str) -> goat2_host::forge::credentials::CredentialMetadata {
    goat2_host::forge::credentials::CredentialMetadata {
        provider: "github".into(),
        origin: "https://github.com".into(),
        account: Some(account.into()),
        secret_kind: None,
    }
}
fn scoped_surface(
    service: &ForgeService,
    store: &Arc<goat2_host::forge::credentials::CredentialStore>,
    account: &str,
    secret: &str,
    operation: goat2_host::forge::ForgeOperation,
) -> goat2_host::forge::SurfaceId {
    use goat2_host::forge::{ExecutionContext, credentials::CredentialMaterial};
    use goat2_host::secrets::SecretValue;
    let id = store
        .create(
            credential_metadata(account),
            CredentialMaterial::Value(SecretValue::new(secret)),
        )
        .unwrap();
    service
        .open_scoped_surface(
            key(1),
            ExecutionContext {
                execution: "fixture-host".into(),
                operation,
            },
            Arc::new(store.source(id, None)),
        )
        .unwrap()
}

#[tokio::test]
async fn scoped_detail_status_and_summary_round_trip_and_isolate_accounts() {
    use goat2_host::forge::{ForgeOperation, credentials::CredentialStore};
    let dir = scratch();
    let event_file = dir.path().join("events.jsonl");
    let frame_file = dir.path().join("frames.jsonl");
    let backend = supervised(
        &event_file,
        json!({"extended":true,"frameFile":frame_file}),
        Duration::from_secs(30),
    );
    let service = ForgeService::with_credentials(backend.clone());
    let store = CredentialStore::open(dir.path().join("credentials")).unwrap();
    let a = scoped_surface(
        &service,
        &store,
        "account-a",
        "CANARY-scoped-a",
        ForgeOperation::PullRequestDetail,
    );
    let b = scoped_surface(
        &service,
        &store,
        "account-b",
        "CANARY-scoped-b",
        ForgeOperation::PullRequestDetail,
    );
    let status = scoped_surface(
        &service,
        &store,
        "account-a",
        "CANARY-scoped-a",
        ForgeOperation::ProviderStatus,
    );
    let summary = scoped_surface(
        &service,
        &store,
        "account-a",
        "CANARY-scoped-a",
        ForgeOperation::PullRequestSummary,
    );
    assert_eq!(
        service.read_detail(a).await.unwrap().body.as_deref(),
        Some("account-a")
    );
    assert_eq!(
        service.read_detail(b).await.unwrap().body.as_deref(),
        Some("account-b")
    );
    assert_eq!(
        service.read_detail(a).await.unwrap().body.as_deref(),
        Some("account-a")
    );
    assert_eq!(
        events(&event_file)
            .iter()
            .filter(|e| e["event"] == "call")
            .count(),
        2
    );
    let providers = service.read_providers(status).await.unwrap();
    assert_eq!(providers[0].auth.account.as_deref(), Some("account-a"));
    service.read_providers(status).await.unwrap();
    assert_eq!(
        events(&event_file)
            .iter()
            .filter(|e| e["event"] == "providers")
            .count(),
        2
    );
    assert_eq!(service.read(summary).await.unwrap().title, "PR 1");
    let frames = std::fs::read_to_string(&frame_file).unwrap();
    let calls: Vec<Value> = frames
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(calls.iter().any(|call| call["method"] == "pr.detail"
        && call["params"]["credential"]["value"] == "CANARY-scoped-a"));
    assert!(calls.iter().any(|call| call["method"] == "forge.providers"
        && call["params"]["credential"]["value"] == "CANARY-scoped-a"));
    assert!(
        calls
            .iter()
            .find(|call| call["method"] == "initialize")
            .unwrap()["params"]
            .get("credential")
            .is_none()
    );
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn fixed_provider_errors_and_malformed_detail_status_fail_closed_without_cache() {
    use goat2_host::forge::{ForgeOperation, credentials::CredentialStore};
    for (mode, operation, expected) in [
        (
            "payload_too_large",
            ForgeOperation::PullRequestDetail,
            ForgeError::PayloadTooLarge,
        ),
        (
            "origin_viewer_unavailable",
            ForgeOperation::ProviderStatus,
            ForgeError::OriginViewerUnavailable,
        ),
        (
            "unknown_error",
            ForgeOperation::ProviderStatus,
            ForgeError::Transport,
        ),
        (
            "detail_canary_body",
            ForgeOperation::PullRequestDetail,
            ForgeError::Transport,
        ),
        (
            "detail_canary_url",
            ForgeOperation::PullRequestDetail,
            ForgeError::Transport,
        ),
        (
            "status_canary",
            ForgeOperation::ProviderStatus,
            ForgeError::Transport,
        ),
        (
            "detail_null",
            ForgeOperation::PullRequestDetail,
            ForgeError::Transport,
        ),
        (
            "detail_bad_check",
            ForgeOperation::PullRequestDetail,
            ForgeError::Transport,
        ),
        (
            "detail_wrong_identity",
            ForgeOperation::PullRequestDetail,
            ForgeError::Transport,
        ),
        (
            "status_unknown_account",
            ForgeOperation::ProviderStatus,
            ForgeError::Transport,
        ),
        (
            "status_missing_nullable",
            ForgeOperation::ProviderStatus,
            ForgeError::Transport,
        ),
        (
            "status_extra",
            ForgeOperation::ProviderStatus,
            ForgeError::Transport,
        ),
    ] {
        let dir = scratch();
        let state_file = dir.path().join("raw-index");
        let backend = Arc::new(HelperBackend::new(config(
            "raw-main.ts",
            vec![
                "--mode".into(),
                format!("{mode},valid").into(),
                "--state-file".into(),
                state_file.as_os_str().to_owned(),
            ],
            Duration::from_secs(30),
        )));
        let service = ForgeService::with_credentials(backend.clone());
        let store = CredentialStore::open(dir.path().join("credentials")).unwrap();
        let surface = scoped_surface(&service, &store, "account-a", "CANARY-raw", operation);
        let first = match operation {
            ForgeOperation::PullRequestDetail => service.read_detail(surface).await.map(|_| ()),
            ForgeOperation::ProviderStatus => service.read_providers(surface).await.map(|_| ()),
            _ => unreachable!(),
        };
        assert_eq!(first, Err(expected), "{mode}");
        let second = match operation {
            ForgeOperation::PullRequestDetail => service.read_detail(surface).await.map(|_| ()),
            ForgeOperation::ProviderStatus => service.read_providers(surface).await.map(|_| ()),
            _ => unreachable!(),
        };
        assert_eq!(second, Ok(()), "{mode}");
        assert_eq!(std::fs::read_to_string(state_file).unwrap(), "2", "{mode}");
        backend.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn rotation_or_disconnect_after_dispatch_never_sends_credential_to_child() {
    use goat2_host::forge::{
        ExecutionContext, ForgeOperation,
        credentials::{CredentialMaterial, CredentialStore},
    };
    use goat2_host::secrets::SecretValue;
    for disconnect in [false, true] {
        let dir = scratch();
        let event_file = dir.path().join("events.jsonl");
        let frame_file = dir.path().join("frames.jsonl");
        let release = dir.path().join("release");
        let backend = supervised(
            &event_file,
            json!({"extended":true,"frameFile":frame_file,"initializeReleaseFile":release}),
            Duration::from_secs(30),
        );
        let service = ForgeService::with_credentials(backend.clone());
        let store = CredentialStore::open(dir.path().join("credentials")).unwrap();
        let id = store
            .create(
                credential_metadata("account-a"),
                CredentialMaterial::Value(SecretValue::new("CANARY-never-write")),
            )
            .unwrap();
        let surface = service
            .open_scoped_surface(
                key(1),
                ExecutionContext {
                    execution: "fixture-host".into(),
                    operation: ForgeOperation::PullRequestDetail,
                },
                Arc::new(store.source(id.clone(), None)),
            )
            .unwrap();
        let reader = service.clone();
        let call = tokio::spawn(async move { reader.read_detail(surface).await });
        wait_event(&event_file, "initialize", 1).await;
        if disconnect {
            store.disconnect(&id).unwrap();
        } else {
            store
                .rotate(
                    &id,
                    credential_metadata("account-a"),
                    CredentialMaterial::Value(SecretValue::new("different")),
                )
                .unwrap();
        }
        std::fs::write(&release, "ready").unwrap();
        assert_eq!(call.await.unwrap(), Err(ForgeError::Invalidated));
        backend.shutdown().await.unwrap();
        let frames = std::fs::read_to_string(&frame_file).unwrap();
        assert!(!frames.contains("CANARY-never-write"));
        assert!(!frames.contains("pr.detail"));
    }
}

#[tokio::test]
async fn provider_status_coalesces_current_waiters_but_is_not_cached() {
    use futures_util::poll;
    use goat2_host::forge::{
        ExecutionContext, ForgeOperation,
        credentials::{CredentialMaterial, CredentialStore},
    };
    use goat2_host::secrets::SecretValue;
    let dir = scratch();
    let event_file = dir.path().join("events.jsonl");
    let release = dir.path().join("release");
    let backend = supervised(
        &event_file,
        json!({"extended":true,"providerReleaseFile":release}),
        Duration::from_secs(30),
    );
    let service = ForgeService::with_credentials(backend.clone());
    let store = CredentialStore::open(dir.path().join("credentials")).unwrap();
    let id = store
        .create(
            credential_metadata("account-a"),
            CredentialMaterial::Value(SecretValue::new("CANARY-status")),
        )
        .unwrap();
    let source = Arc::new(store.source(id, None));
    let context = ExecutionContext {
        execution: "fixture-host".into(),
        operation: ForgeOperation::ProviderStatus,
    };
    let surface = service
        .open_scoped_surface(key(1), context.clone(), source.clone())
        .unwrap();
    let other = service
        .open_scoped_surface(key(2), context, source)
        .unwrap();
    let first_service = service.clone();
    let first = tokio::spawn(async move { first_service.read_providers(surface).await });
    wait_event(&event_file, "providers", 1).await;
    let mut second = Box::pin(service.read_providers(other));
    assert!(poll!(second.as_mut()).is_pending());
    std::fs::write(&release, "ready").unwrap();
    assert_eq!(first.await.unwrap().unwrap()[0].kind, "github");
    assert_eq!(second.await.unwrap()[0].kind, "github");
    assert_eq!(
        events(&event_file)
            .iter()
            .filter(|e| e["event"] == "providers")
            .count(),
        1
    );
    service.read_providers(surface).await.unwrap();
    assert_eq!(
        events(&event_file)
            .iter()
            .filter(|e| e["event"] == "providers")
            .count(),
        2
    );
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn supervised_helper_propagates_new_fixed_errors_without_fixture_text() {
    use goat2_host::forge::{ForgeOperation, credentials::CredentialStore};
    for (code, expected) in [
        ("payload_too_large", ForgeError::PayloadTooLarge),
        ("rate_limited", ForgeError::RateLimited { retry_at: None }),
        (
            "origin_viewer_unavailable",
            ForgeError::OriginViewerUnavailable,
        ),
    ] {
        let dir = scratch();
        let event_file = dir.path().join("events.jsonl");
        let backend = supervised(
            &event_file,
            json!({"extended":true,"errorCode":code}),
            Duration::from_secs(30),
        );
        let service = ForgeService::with_credentials(backend.clone());
        let store = CredentialStore::open(dir.path().join("credentials")).unwrap();
        let surface = scoped_surface(
            &service,
            &store,
            "account-a",
            "CANARY-error",
            ForgeOperation::PullRequestDetail,
        );
        let error = service.read_detail(surface).await.unwrap_err();
        assert_eq!(error, expected);
        assert!(!format!("{error:?} {error}").contains("CANARY-error"));
        backend.shutdown().await.unwrap();
    }
}

async fn restart_preserves_pause(mechanism: &str) {
    use goat2_host::forge::{
        ExecutionContext, ForgeOperation,
        credentials::{CredentialMaterial, CredentialStore},
    };
    use goat2_host::secrets::SecretValue;
    let dir = scratch();
    let event_file = dir.path().join("events.jsonl");
    let backend = supervised(
        &event_file,
        json!({"extended":true,"pauseMode":mechanism,"crashOnGet":2}),
        Duration::from_secs(30),
    );
    let service = ForgeService::with_credentials(backend.clone());
    let store = CredentialStore::open(dir.path().join("credentials")).unwrap();
    let a_id = store
        .create(
            credential_metadata("account-a"),
            CredentialMaterial::Value(SecretValue::new("CANARY-recovery-a")),
        )
        .unwrap();
    let b_id = store
        .create(
            credential_metadata("account-b"),
            CredentialMaterial::Value(SecretValue::new("CANARY-recovery-b")),
        )
        .unwrap();
    let context = ExecutionContext {
        execution: "fixture-host".into(),
        operation: ForgeOperation::PullRequestSummary,
    };
    let a = service
        .open_scoped_surface(key(1), context.clone(), Arc::new(store.source(a_id, None)))
        .unwrap();
    let b_source = Arc::new(store.source(b_id, None));
    let crash = service
        .open_scoped_surface(key(2), context.clone(), b_source.clone())
        .unwrap();
    let b = service
        .open_scoped_surface(key(1), context, b_source)
        .unwrap();
    let first = service.read(a).await;
    if mechanism == "primary-quota-reserve" {
        assert!(first.is_ok());
    } else {
        assert!(matches!(
            first,
            Err(ForgeError::RateLimited { retry_at: Some(_) })
        ));
    }
    assert_eq!(service.read(crash).await, Err(ForgeError::Transport));
    service.invalidate(&key(1));
    let result = service.read(a).await;
    assert!(matches!(
        result,
        Err(ForgeError::RateLimited { retry_at: Some(_) })
    ));
    assert!(!format!("{result:?}").contains("CANARY"));
    assert!(service.read(b).await.is_ok());
    let all = wait_event(&event_file, "spawn", 2).await;
    let restores: Vec<_> = all.iter().filter(|e| e["event"] == "restored").collect();
    assert_eq!(restores.len(), 1);
    assert_eq!(restores[0]["account"], "account-a");
    assert_eq!(restores[0]["mechanisms"], json!([mechanism]));
    assert!(!serde_json::to_string(&all).unwrap().contains("CANARY"));
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn supervised_restart_preserves_primary_reserve() {
    restart_preserves_pause("primary-quota-reserve").await;
}

#[tokio::test]
async fn supervised_restart_preserves_rate_limit_backoff() {
    restart_preserves_pause("rate-limit-backoff").await;
}
