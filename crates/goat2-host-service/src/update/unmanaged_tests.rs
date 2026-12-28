use super::*;
use std::cell::RefCell;

/// A server record that a fake stop/start moves between versions; nothing real runs.
struct Fake {
    running: RefCell<Option<String>>,
    events: RefCell<Vec<String>>,
    stop_fails: bool,
    /// What each look after a failed stop finds, the last one from then on.
    after_failed_stop: RefCell<Vec<FailedStop>>,
    busy: u64,
    /// Binaries whose start fails outright (spawn error).
    start_fails: Vec<&'static str>,
    /// What a start of this binary brings up (None: it never answers).
    starts: Vec<(&'static str, Option<&'static str>)>,
    /// A keepalive loop brings this version up as soon as the old server stops.
    keepalive: Option<&'static str>,
    /// What the placement check before the stop answers (#4763).
    placement: Result<(), String>,
}

impl Fake {
    fn new(starts: Vec<(&'static str, Option<&'static str>)>) -> Self {
        Self {
            running: RefCell::new(Some("goat2-v0.4.0".into())),
            events: RefCell::new(Vec::new()),
            stop_fails: false,
            after_failed_stop: RefCell::new(vec![FailedStop::Running]),
            busy: 0,
            start_fails: Vec::new(),
            starts,
            keepalive: None,
            placement: Ok(()),
        }
    }
}

impl UnmanagedHost for Fake {
    fn preflight(&self) -> Result<(), String> {
        if self.placement.is_err() {
            self.events.borrow_mut().push("preflight refused".into());
        }
        self.placement.clone()
    }
    fn busy_threads(&self) -> Result<u64, String> {
        Ok(self.busy)
    }
    fn stop(&self, pid: u32) -> Result<(), String> {
        self.events.borrow_mut().push(format!("stop {pid}"));
        if self.stop_fails {
            return Err("pid 7 named in host.json does not answer as that server".into());
        }
        *self.running.borrow_mut() = self.keepalive.map(str::to_owned);
        Ok(())
    }
    fn after_failed_stop(&self, _pid: u32) -> FailedStop {
        let mut left = self.after_failed_stop.borrow_mut();
        let now = if left.len() > 1 {
            left.remove(0)
        } else {
            left[0]
        };
        if now == FailedStop::Gone {
            *self.running.borrow_mut() = None;
        }
        now
    }
    fn start(&self, exe: &Path) -> Result<(), String> {
        let exe = exe.to_string_lossy().into_owned();
        self.events.borrow_mut().push(format!("start {exe}"));
        if self.start_fails.contains(&exe.as_str()) {
            return Err("No such file or directory (os error 2)".into());
        }
        if let Some((_, version)) = self.starts.iter().find(|(path, _)| *path == exe)
            && self.running.borrow().is_none()
        {
            *self.running.borrow_mut() = version.map(str::to_owned);
        }
        Ok(())
    }
    fn running_version(&self) -> Option<String> {
        self.running.borrow().clone()
    }
    fn pause(&self, _wait: std::time::Duration) {}
}

const WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// #4763: a server this updater starts must not die with it (a job that kills its processes on
/// close and allows no breakaway). That is checked before the old server is stopped, so a refusal
/// leaves the old server running.
#[test]
fn a_placement_refusal_stops_nothing() {
    let mut fake = Fake::new(vec![("/v/0.5.0/goat2-host", Some("goat2-v0.5.0"))]);
    fake.placement = Err("this updater runs in a job that kills its processes on close".into());
    let err = restart_unmanaged(
        &fake,
        7,
        Path::new("/v/0.5.0/goat2-host"),
        Some(Path::new("/v/0.4.0/goat2-host")),
        "goat2-v0.5.0",
        WAIT,
    )
    .unwrap_err();
    assert!(err.contains("kills its processes on close"), "{err}");
    assert!(err.contains("Not restarting"), "{err}");
    assert_eq!(*fake.events.borrow(), ["preflight refused"]);
    assert_eq!(fake.running_version().as_deref(), Some("goat2-v0.4.0"));
}

#[test]
fn the_old_server_is_stopped_and_the_new_version_started_in_its_place() {
    let fake = Fake::new(vec![("/v/0.5.0/goat2-host", Some("goat2-v0.5.0"))]);
    let done = restart_unmanaged(
        &fake,
        7,
        Path::new("/v/0.5.0/goat2-host"),
        Some(Path::new("/v/0.4.0/goat2-host")),
        "goat2-v0.5.0",
        WAIT,
    );
    assert_eq!(done, Ok(()));
    assert_eq!(
        *fake.events.borrow(),
        ["stop 7", "start /v/0.5.0/goat2-host"]
    );
}

#[test]
fn a_keepalive_that_starts_the_new_version_first_is_enough() {
    let mut fake = Fake::new(Vec::new());
    fake.keepalive = Some("goat2-v0.5.0");
    let done = restart_unmanaged(
        &fake,
        7,
        Path::new("/v/0.5.0/goat2-host"),
        None,
        "goat2-v0.5.0",
        WAIT,
    );
    assert_eq!(done, Ok(()));
    assert_eq!(*fake.events.borrow(), ["stop 7"]);
}

#[test]
fn a_new_version_that_never_answers_gets_the_previous_binary_started_again() {
    let fake = Fake::new(vec![
        ("/v/0.5.0/goat2-host", None),
        ("/v/0.4.0/goat2-host", Some("goat2-v0.4.0")),
    ]);
    let failed = restart_unmanaged(
        &fake,
        7,
        Path::new("/v/0.5.0/goat2-host"),
        Some(Path::new("/v/0.4.0/goat2-host")),
        "goat2-v0.5.0",
        WAIT,
    )
    .unwrap_err();
    assert!(
        failed.contains("did not answer on goat2-v0.5.0"),
        "{failed}"
    );
    assert!(
        failed.contains("previous binary was started again"),
        "{failed}"
    );
    assert_eq!(fake.running_version().as_deref(), Some("goat2-v0.4.0"));
}

#[test]
fn a_new_binary_that_cannot_start_gets_the_previous_binary_started_again() {
    let mut fake = Fake::new(vec![("/v/0.4.0/goat2-host", Some("goat2-v0.4.0"))]);
    fake.start_fails = vec!["/v/0.5.0/goat2-host"];
    let failed = restart_unmanaged(
        &fake,
        7,
        Path::new("/v/0.5.0/goat2-host"),
        Some(Path::new("/v/0.4.0/goat2-host")),
        "goat2-v0.5.0",
        WAIT,
    )
    .unwrap_err();
    assert!(failed.contains("could not start goat2-v0.5.0"), "{failed}");
    assert!(
        failed.contains("previous binary was started again."),
        "{failed}"
    );
    assert_eq!(fake.running_version().as_deref(), Some("goat2-v0.4.0"));
}

#[test]
fn a_server_with_working_threads_is_never_stopped() {
    let mut fake = Fake::new(vec![("/v/0.5.0/goat2-host", Some("goat2-v0.5.0"))]);
    fake.busy = 2;
    let failed = restart_unmanaged(
        &fake,
        7,
        Path::new("/v/0.5.0/goat2-host"),
        None,
        "goat2-v0.5.0",
        WAIT,
    )
    .unwrap_err();
    assert!(failed.contains("2 threads are working"), "{failed}");
    assert!(
        fake.events.borrow().is_empty(),
        "nothing stopped or started"
    );
    // #4750: a person's "Force update now" (--interrupt-running) restarts it anyway.
    restart_unmanaged_with(
        &fake,
        7,
        Path::new("/v/0.5.0/goat2-host"),
        None,
        "goat2-v0.5.0",
        WAIT,
        true,
    )
    .unwrap();
    assert_eq!(fake.running_version().as_deref(), Some("goat2-v0.5.0"));
}

/// "Installed" alone reads as if the running server were updated too.
#[test]
fn an_update_that_leaves_an_older_server_running_says_so() {
    let server = |running: bool, version: &str| serde_json::json!({"running": running, "owner": "service", "version": version});
    let left = still_running(&server(true, "goat2-v0.4.0"), "goat2-v0.5.0");
    assert!(left.contains("still goat2-v0.4.0"), "{left}");
    assert!(left.contains("goat2 host restart"), "{left}");
    let current = still_running(&server(true, "goat2-v0.5.0"), "goat2-v0.5.0");
    assert_eq!(current, " The running server is already goat2-v0.5.0.");
    assert_eq!(
        still_running(&server(false, "goat2-v0.4.0"), "goat2-v0.5.0"),
        ""
    );
    assert_eq!(still_running(&serde_json::Value::Null, "goat2-v0.5.0"), "");
    // The GOAT app runs its own server, also while it is kept in the background: a restart from here cannot move it.
    for owner in ["app", "service"] {
        let app = serde_json::json!({"running": true, "owner": owner, "ownerId": "app-1", "version": "goat2-v0.4.0"});
        let left = still_running(&app, "goat2-v0.5.0");
        assert!(left.contains("the GOAT app"), "{left}");
        assert!(!left.contains("host restart"), "{left}");
    }
}

/// The status an update decides on names the app that owns the server.
#[test]
fn the_server_status_names_its_owning_app() {
    let dir = tempfile::tempdir().unwrap();
    let record = serde_json::json!({
        "pid": 1, "pgid": 1, "port": 1, "generation": 1, "instance": "i", "owner": "service",
        "ownerId": "app-1", "version": "goat2-v0.4.0", "dataDir": dir.path(),
    });
    std::fs::write(dir.path().join("host.json"), record.to_string()).unwrap();
    let soon = std::time::Duration::from_millis(200);
    let status = crate::host_process::service_host(dir.path(), soon);
    assert_eq!(status["dataDir"], serde_json::json!(dir.path()), "{status}");
    assert_eq!(status["ownerId"], "app-1", "{status}");
}

#[test]
fn interrupt_running_needs_restart_unmanaged() {
    let err = Options::parse(vec![
        "--yes".into(),
        "--interrupt-running".into(),
        "--base-url".into(),
        "https://example.com/releases/".into(),
    ])
    .unwrap_err();
    assert!(err.contains("needs --restart-unmanaged"), "{err}");
}

#[test]
fn a_server_that_cannot_be_stopped_is_left_running() {
    let mut fake = Fake::new(vec![("/v/0.5.0/goat2-host", Some("goat2-v0.5.0"))]);
    fake.stop_fails = true;
    let failed = restart_unmanaged(
        &fake,
        7,
        Path::new("/v/0.5.0/goat2-host"),
        None,
        "goat2-v0.5.0",
        WAIT,
    )
    .unwrap_err();
    assert!(
        failed.starts_with("Could not stop the running server"),
        "{failed}"
    );
    assert_eq!(*fake.events.borrow(), ["stop 7"]);
    assert_eq!(fake.running_version().as_deref(), Some("goat2-v0.4.0"));
}

/// A stop that ran out of time or lost its answer may still end the old server: somebody must start the next one.
#[test]
fn a_server_that_ends_after_its_stop_failed_is_replaced() {
    let mut fake = Fake::new(vec![("/v/0.5.0/goat2-host", Some("goat2-v0.5.0"))]);
    fake.stop_fails = true;
    let update = |fake: &Fake| {
        restart_unmanaged(
            fake,
            7,
            Path::new("/v/0.5.0/goat2-host"),
            Some(Path::new("/v/0.4.0/goat2-host")),
            "goat2-v0.5.0",
            WAIT,
        )
    };
    fake.after_failed_stop = RefCell::new(vec![
        // It got the stop but has not taken it up yet.
        FailedStop::Running,
        FailedStop::Ending,
        FailedStop::Ending,
        FailedStop::Gone,
    ]);
    assert_eq!(update(&fake), Ok(()));
    assert_eq!(
        *fake.events.borrow(),
        ["stop 7", "start /v/0.5.0/goat2-host"]
    );
    // It never ends: the wait is bounded and nothing is started beside it.
    let mut fake = Fake::new(Vec::new());
    fake.stop_fails = true;
    fake.after_failed_stop = RefCell::new(vec![FailedStop::Ending]);
    let failed = update(&fake).unwrap_err();
    assert!(failed.starts_with("Could not stop"), "{failed}");
    assert_eq!(*fake.events.borrow(), ["stop 7"]);
}

/// Its own answer while it closes down would read as the next server's, and nobody would start one.
#[test]
fn a_server_already_on_that_version_is_left_running() {
    for stop_fails in [false, true] {
        let mut fake = Fake::new(Vec::new());
        fake.stop_fails = stop_fails;
        let exe = Path::new("/v/0.4.0/goat2-host");
        let done = restart_unmanaged(&fake, 7, exe, Some(exe), "goat2-v0.4.0", WAIT);
        assert_eq!(done, Ok(()));
        assert!(fake.events.borrow().is_empty(), "nothing stopped");
    }
}

#[test]
fn restart_unmanaged_needs_yes() {
    let err = Options::parse(vec![
        "--restart-unmanaged".into(),
        "--base-url".into(),
        "https://example.com/releases/".into(),
    ])
    .unwrap_err();
    assert!(err.contains("needs --yes"), "{err}");
}

#[test]
fn an_update_past_its_deadline_never_restarts_a_server() {
    assert!(refuse_past_deadline(None, u64::MAX).is_ok());
    assert!(refuse_past_deadline(Some(1_000), 1_000).is_ok());
    let late = refuse_past_deadline(Some(1_000), 1_001).unwrap_err();
    assert!(late.contains("past its deadline"), "{late}");
    let parsed = Options::parse(vec![
        "--yes".into(),
        "--not-after-ms".into(),
        "1796452286577".into(),
        "--base-url".into(),
        "https://example.com/releases/".into(),
    ])
    .unwrap();
    assert_eq!(parsed.not_after_ms, Some(1_796_452_286_577));
}

/// The Update dialog's apply: the restart waits for its host's go (written after the apply
/// answered), never longer than the bound.
#[test]
fn an_update_waits_for_its_go_file_and_never_long() {
    let polls = std::cell::Cell::new(0u32);
    let mut slept = std::time::Duration::ZERO;
    let go = wait_for_go(
        || {
            polls.set(polls.get() + 1);
            polls.get() > 3
        },
        |d| slept += d,
    );
    assert!(go);
    assert_eq!(slept, std::time::Duration::from_millis(750));
    let mut slept = std::time::Duration::ZERO;
    assert!(!wait_for_go(|| false, |d| slept += d));
    assert_eq!(slept, GO_FILE_MAX_WAIT);
    let parsed = Options::parse(vec![
        "--yes".into(),
        "--go-file".into(),
        "/tmp/go".into(),
        "--base-url".into(),
        "https://example.com/releases/".into(),
    ])
    .unwrap();
    assert!(parsed.go_file.as_deref().is_some_and(|p| p.ends_with("go")));
}
