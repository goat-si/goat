//! Ending a Go daemon no service runs, on real processes ([ControlSocketProbe]'s `stop_external`).

use super::*;

/// A program that runs for a minute, as `name` in `dir`, killed and reaped on drop.
struct Program(std::process::Child);

impl Program {
    #[cfg(windows)]
    fn start(dir: &Path, name: &str) -> Program {
        use goat2_engine_api::spawn_guard::NoConsoleWindow as _;
        let ping =
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\ping.exe");
        let program = dir.join(name);
        std::fs::copy(ping, &program).unwrap();
        let mut cmd = std::process::Command::new(program);
        cmd.args(["-n", "60", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .no_console_window();
        Program(cmd.spawn().unwrap())
    }

    #[cfg(unix)]
    fn start(_dir: &Path, _name: &str) -> Program {
        Program(
            std::process::Command::new("sleep")
                .arg("60")
                .stdin(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    /// Whether it ends within ten seconds.
    fn ends(&mut self) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if self.0.try_wait().unwrap().is_some() {
                return true;
            }
            // discipline-allow: test-fixed-sleep bounded poll of a child's end, never a sleep then read
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn probe(home: &Path) -> ControlSocketProbe {
    let node = PenNode {
        dir: home.to_path_buf(),
        channel: PenChannel::Release,
    };
    ControlSocketProbe::new(node, Duration::from_millis(200))
}

#[cfg(unix)]
#[tokio::test]
async fn an_unmanaged_go_daemon_is_ended_without_a_down_marker() {
    let dir = tempfile::tempdir().unwrap();
    let mut daemon = Program::start(dir.path(), "goat2-pen");
    let stopped = probe(dir.path()).stop_external(Some(daemon.0.id())).await;
    assert_eq!(stopped, Ok(()));
    assert!(daemon.ends());
    assert!(!dir.path().join("down").exists());
}

/// What the node answers when it is asked again: it runs as `pid`.
#[cfg(windows)]
fn runs_as(pid: u32) -> NodeAnswer {
    NodeAnswer::Go(ExternalPenStatus {
        pid: Some(pid),
        ..ExternalPenStatus::default()
    })
}

#[cfg(windows)]
#[tokio::test]
async fn windows_ends_the_go_daemon_its_node_still_names() {
    let dir = tempfile::tempdir().unwrap();
    let mut daemon = Program::start(dir.path(), "goat2-pen.exe");
    let pid = daemon.0.id();
    let stopped = end_go_daemon(PenChannel::Release, pid, async { runs_as(pid) }).await;
    assert_eq!(stopped, Ok(()));
    assert!(daemon.ends());
}

/// A Go program of another node (its pid reused by one, or never this node's) and any other program are left alone.
#[cfg(windows)]
#[tokio::test]
async fn windows_leaves_every_other_process_alone() {
    let dir = tempfile::tempdir().unwrap();
    for (name, answer) in [
        ("goat2-pen.exe", Some(NodeAnswer::Absent("gone".into()))),
        ("goat2-pen.exe", Some(runs_as(4))),
        ("goat2-pen.exe", Some(NodeAnswer::Unverified("late".into()))),
        (
            "goat2-pen.exe",
            Some(NodeAnswer::Rust(ExternalPenStatus::default())),
        ),
        ("other.exe", None),
        ("goat2-dev-pen.exe", None),
        ("goat2-pen-rust.exe", None),
    ] {
        let mut other = Program::start(dir.path(), name);
        let pid = other.0.id();
        let gone = matches!(answer, Some(NodeAnswer::Absent(_)));
        let answer = answer.unwrap_or_else(|| runs_as(pid));
        let ended = end_go_daemon(PenChannel::Release, pid, async { answer }).await;
        assert_eq!(ended.is_ok(), gone, "{name}: {ended:?}");
        assert!(other.0.try_wait().unwrap().is_none(), "{name} was ended");
        drop(other);
    }
}

#[tokio::test]
async fn no_pid_and_this_process_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    for pid in [None, Some(0), Some(1), Some(std::process::id())] {
        let refused = probe(dir.path()).stop_external(pid).await;
        assert_eq!(
            refused,
            Err("the node reported no pid to stop".to_owned()),
            "{pid:?}"
        );
    }
}
