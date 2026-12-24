//! The loop is the installer's own text ([super::test_support::write_script] reads it from the installer), run by the
//! real sh, setsid and flock, with a stub host.
use super::test_support::write_script;
use super::*;

#[test]
fn only_the_installers_script_is_read_and_its_quoting_is_undone() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("it's data");
    std::fs::create_dir_all(&data).unwrap();
    assert_eq!(owner(dir.path(), &data).unwrap(), Owner::None);
    write_script(dir.path(), &data, Path::new("/bin/goat2-host"), 30);
    let Owner::This(script) = owner(dir.path(), &data).unwrap() else {
        panic!("not this data folder's");
    };
    assert_eq!(script.data_dir, data);
    assert_eq!(script.host, "/bin/goat2-host");
    assert!(matches!(
        owner(dir.path(), &dir.path().join("other")).unwrap(),
        Owner::Other(_)
    ));
    std::fs::write(dir.path().join(SCRIPT), "#!/bin/sh\ndata='/x'\n").unwrap();
    assert!(
        owner(dir.path(), &data)
            .unwrap_err()
            .contains("left unchanged")
    );
    for bad in ["x", "'a'b'", "'a", "\"a\""] {
        assert_eq!(unquote(bad), None, "{bad}");
    }
}

#[cfg(target_os = "linux")]
mod linux_loop {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    /// The loop's text at 06094dbd0b: no trap, and the sleep inherits the lock (3 s here in place of 30).
    const FIRST_LOOP: &str = r#"exec 9>"$prefix/keepalive.lock"
flock -n 9 || exit 0
echo $$ > "$prefix/keepalive.pid"
while :; do
 if ! "$host" status --data-dir "$data" >/dev/null 2>&1; then
  setsid "$host" serve --data-dir "$data" >> "$prefix/host.log" 2>&1 < /dev/null 9>&- &
 fi
 sleep 3
done
"#;

    /// A prefix with a running loop, and everything it started ended on drop.
    struct Fixture {
        dir: tempfile::TempDir,
        child: Option<Child>,
    }

    fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done() {
            // discipline-allow: test-wall-clock bounded poll for a real child process, whose time cannot be faked
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            // discipline-allow: test-fixed-sleep bounded poll for a real child process, whose time cannot be faked
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    impl Fixture {
        fn prefix(&self) -> PathBuf {
            self.dir.path().join("prefix")
        }
        fn data(&self) -> PathBuf {
            self.dir.path().join("data")
        }
        fn starts(&self) -> usize {
            std::fs::read_to_string(self.dir.path().join("starts")).map_or(0, |s| s.lines().count())
        }

        /// A stub host: `status` fails unless `<data>/up` exists; `serve` counts itself, then runs `serve`.
        fn new(serve: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let f = Self { dir, child: None };
            std::fs::create_dir_all(f.prefix()).unwrap();
            std::fs::create_dir_all(f.data()).unwrap();
            let host = f.dir.path().join("goat2-host");
            let root = f.dir.path().display();
            std::fs::write(
                &host,
                format!("#!/bin/sh\ncase $1 in\n status) [ -f '{root}/data/up' ];;\n serve) echo $$ >> '{root}/starts'\n {serve};;\nesac\n"),
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&host, std::fs::Permissions::from_mode(0o755)).unwrap();
            write_script(&f.prefix(), &f.data(), &host, 1);
            f
        }

        /// Starts the loop as the installer does and waits until it has written its pid and started a host.
        fn start(&mut self) -> u32 {
            let mut cmd = Command::new(self.prefix().join(SCRIPT));
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0);
            let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).unwrap();
            let pid = child.id();
            self.child = Some(child);
            wait_for("the loop's pid file", || {
                std::fs::read_to_string(self.prefix().join(PID_FILE))
                    .is_ok_and(|s| s.trim() == pid.to_string())
            });
            wait_for("the first start", || self.starts() > 0);
            pid
        }

        fn loop_alive(&mut self) -> bool {
            self.child.as_mut().unwrap().try_wait().unwrap().is_none()
        }

        /// The loop starts a host every second; three seconds without one mean it is gone.
        fn assert_nothing_starts(&self) {
            let before = self.starts();
            // discipline-allow: test-fixed-sleep the absence of a restart by a real loop can only be watched for several of its intervals
            std::thread::sleep(Duration::from_secs(3));
            assert_eq!(self.starts(), before, "the keepalive started a host again");
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    fn starting(f: &Fixture, stopped: &Stopped) -> Vec<u32> {
        let mut pids = starting_hosts(&f.data());
        pids.extend(stopped.pending_starts());
        pids
    }

    fn sleeper() -> Child {
        let mut cmd = Command::new("sleep");
        cmd.arg("60").stdin(Stdio::null()).stdout(Stdio::null());
        goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).unwrap()
    }

    #[test]
    fn the_installers_loop_is_stopped_and_never_starts_a_host_again() {
        let mut f = Fixture::new("exit 0");
        let pid = f.start();
        assert_eq!(running(&f.prefix()).unwrap(), Some(pid));
        // It keeps starting hosts until it is stopped.
        wait_for("a second start", || f.starts() > 1);
        let outcome = stop(&f.prefix(), &f.data()).unwrap();
        let StopOutcome::Stopped(stopped) = &outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(stopped.pid, Some(pid));
        wait_for("the loop's end", || !f.loop_alive());
        wait_for("its last start", || starting(&f, stopped).is_empty());
        assert!(!f.prefix().join(SCRIPT).exists());
        assert!(!f.prefix().join(PID_FILE).exists());
        f.assert_nothing_starts();
        drop(outcome);
        assert!(matches!(
            stop(&f.prefix(), &f.data()).unwrap(),
            StopOutcome::None
        ));
        assert_eq!(running(&f.prefix()).unwrap(), None);
    }

    #[test]
    fn a_pid_file_naming_another_process_signals_nothing() {
        let mut f = Fixture::new("exit 0");
        let pid = f.start();
        let mut other = sleeper();
        std::fs::write(f.prefix().join(PID_FILE), format!("{}\n", other.id())).unwrap();
        let why = stop(&f.prefix(), &f.data()).unwrap_err();
        assert!(why.contains("nothing was signalled"), "{why}");
        assert!(running(&f.prefix()).is_err());
        assert!(
            other.try_wait().unwrap().is_none(),
            "the other process was ended"
        );
        assert!(f.loop_alive());
        assert!(f.prefix().join(SCRIPT).exists());
        let _ = other.kill();
        let _ = other.wait();
        // With the right pid the same loop stops.
        std::fs::write(f.prefix().join(PID_FILE), format!("{pid}\n")).unwrap();
        assert!(matches!(
            stop(&f.prefix(), &f.data()).unwrap(),
            StopOutcome::Stopped(_)
        ));
        wait_for("the loop's end", || !f.loop_alive());
    }

    #[test]
    fn a_missing_pid_file_or_script_fails_closed() {
        let mut f = Fixture::new("exit 0");
        f.start();
        let pid_file = std::fs::read(f.prefix().join(PID_FILE)).unwrap();
        std::fs::remove_file(f.prefix().join(PID_FILE)).unwrap();
        assert!(stop(&f.prefix(), &f.data()).is_err());
        assert!(f.loop_alive());
        std::fs::write(f.prefix().join(PID_FILE), pid_file).unwrap();
        std::fs::remove_file(f.prefix().join(SCRIPT)).unwrap();
        let why = stop(&f.prefix(), &f.data()).unwrap_err();
        assert!(why.contains("data folder is unknown"), "{why}");
        assert!(f.loop_alive());
    }

    #[test]
    fn another_data_folders_loop_is_left_running() {
        let mut f = Fixture::new("exit 0");
        f.start();
        let other = f.dir.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        let StopOutcome::Other(kept) = stop(&f.prefix(), &other).unwrap() else {
            panic!("it was stopped");
        };
        assert_eq!(kept, f.data());
        assert!(f.loop_alive());
        assert!(f.prefix().join(SCRIPT).exists());
    }

    #[test]
    fn a_loop_that_is_not_running_only_loses_its_script() {
        let f = Fixture::new("exit 0");
        // A stale pid file: the loop is gone, so whatever has that pid now is not looked at.
        let mut other = sleeper();
        std::fs::write(f.prefix().join(PID_FILE), format!("{}\n", other.id())).unwrap();
        let StopOutcome::Stopped(stopped) = stop(&f.prefix(), &f.data()).unwrap() else {
            panic!("the script was not taken over");
        };
        assert_eq!(stopped.pid, None);
        assert!(!f.prefix().join(SCRIPT).exists());
        assert!(other.try_wait().unwrap().is_none());
        let _ = other.kill();
        let _ = other.wait();
    }

    #[test]
    fn a_host_started_just_before_the_stop_is_seen_until_it_ends() {
        // The stub never writes host.json or takes the store lock: only its command line shows it.
        let mut f = Fixture::new("while [ ! -f \"$3/go\" ]; do sleep 0.05; done");
        f.start();
        let StopOutcome::Stopped(stopped) = stop(&f.prefix(), &f.data()).unwrap() else {
            panic!("not stopped");
        };
        assert!(!starting(&f, &stopped).is_empty());
        std::fs::write(f.data().join("go"), "").unwrap();
        wait_for("the started hosts' end", || {
            starting(&f, &stopped).is_empty()
        });
        f.assert_nothing_starts();
    }

    #[test]
    fn the_first_shipped_loop_is_stopped_though_its_sleep_keeps_the_lock() {
        let mut f = Fixture::new("exit 0");
        let script = f.prefix().join(SCRIPT);
        let [prefix, data, host] = [f.prefix(), f.data(), f.dir.path().join("goat2-host")];
        let (prefix, data, host) = (prefix.display(), data.display(), host.display());
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n{HEADER}\nset -u\nprefix='{prefix}'\ndata='{data}'\nhost='{host}'\n{FIRST_LOOP}"
            ),
        )
        .unwrap();
        let pid = f.start();
        let StopOutcome::Stopped(stopped) = stop(&f.prefix(), &f.data()).unwrap() else {
            panic!("not stopped");
        };
        assert_eq!(stopped.pid, Some(pid));
        assert!(!f.loop_alive());
        f.assert_nothing_starts();
    }
}
