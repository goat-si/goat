//! Regression test for #6601: when the process owning a `SidecarTransport` is terminated abruptly
//! on Windows (no `Drop`, no `shutdown()`), the lazily spawned `agent-iphone` sidecar and any
//! grandchild it started must exit with it via its Windows kill-on-close Job Object.
//!
//! Uses a custom harness (`harness = false`) so the test binary itself acts as the native
//! `--version` / `serve --socket ...` fake sidecar, owner, and grandchild without any shell or
//! external script interpreter.

#![cfg_attr(not(windows), forbid(unsafe_code))]
#![cfg_attr(windows, deny(unsafe_code))]

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    win::entry();
}

#[cfg(windows)]
mod win {
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use goat2_engine_api::windows_process::{ProcessIdentity, identity, is_alive, terminate_if};
    use goat2_phone::SIDECAR_VERSION;
    use goat2_phone::sidecar::{SidecarConfig, SidecarTransport, derive_windows_pipe_name};

    const TEST_NAME: &str = "sidecar_exits_when_owner_killed_abruptly";

    pub fn entry() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.first().map(String::as_str) == Some("--version") {
            println!("agent-iphone {SIDECAR_VERSION}");
            return;
        }
        if args.first().map(String::as_str) == Some("serve") {
            run_sidecar_role(&args[1..]);
            return;
        }
        if args.first().map(String::as_str) == Some("--role") {
            match args.get(1).map(String::as_str) {
                Some("owner") => {
                    let dir = PathBuf::from(args.get(2).expect("owner role requires dir"));
                    run_owner_role(&dir);
                    return;
                }
                Some("grandchild") => {
                    // discipline-allow: test-fixed-sleep stays alive until its inherited job ends it
                    std::thread::sleep(Duration::from_secs(120));
                    return;
                }
                other => panic!("unknown role {other:?}"),
            }
        }
        let mut list = false;
        let mut ignored_only = false;
        let mut exact = false;
        let mut after_double_dash = false;
        let mut filters: Vec<&str> = Vec::new();
        let mut skips: Vec<&str> = Vec::new();
        let mut i = 0;
        while i < args.len() {
            let arg = args[i].as_str();
            if after_double_dash {
                filters.push(arg);
                i += 1;
                continue;
            }
            match arg {
                "--" => after_double_dash = true,
                "--list" => list = true,
                "--ignored" => ignored_only = true,
                "--exact" => exact = true,
                "--skip" => {
                    if let Some(val) = args.get(i + 1) {
                        skips.push(val.as_str());
                        i += 1;
                    }
                }
                "--color" | "--format" | "--test-threads" | "--logfile" | "--shuffle-seed"
                | "--report-time" | "--ensure-time" | "-Z" => {
                    // Consume the flag's separate value so it is not treated as a test filter.
                    i += 1;
                }
                _ if arg.starts_with("--skip=") => {
                    skips.push(&arg["--skip=".len()..]);
                }
                _ if arg.starts_with('-') => {}
                _ => filters.push(arg),
            }
            i += 1;
        }
        if ignored_only {
            return;
        }
        let matches = |pat: &str| {
            if exact {
                TEST_NAME == pat
            } else {
                TEST_NAME.contains(pat)
            }
        };
        let selected = (filters.is_empty() || filters.iter().any(|p| matches(p)))
            && !skips.iter().any(|p| matches(p));
        if !selected {
            return;
        }
        if list {
            println!("{TEST_NAME}: test");
            return;
        }
        sidecar_exits_when_owner_killed_abruptly();
    }

    fn run_sidecar_role(args: &[String]) {
        let socket_path = args
            .windows(2)
            .find(|w| w[0] == "--socket")
            .map(|w| PathBuf::from(&w[1]))
            .expect("serve requires --socket <path>");
        let pipe_name =
            derive_windows_pipe_name(&socket_path).expect("derive Windows named pipe name");
        let dir = socket_path
            .parent()
            .expect("socket path must have a parent dir");

        let exe = std::env::current_exe().expect("current_exe");
        let mut grandchild = Command::new(&exe)
            .args(["--role", "grandchild"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn grandchild");

        let pids = format!("{} {}", std::process::id(), grandchild.id());
        std::fs::write(dir.join("pids.tmp"), pids).expect("write pids.tmp");
        std::fs::rename(dir.join("pids.tmp"), dir.join("pids")).expect("publish pids");

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async move {
            use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
            use tokio::net::windows::named_pipe::ServerOptions;

            let server = ServerOptions::new()
                .first_pipe_instance(true)
                .create(&pipe_name)
                .expect("create named pipe server");

            println!(r#"{{"ready":true}}"#);
            let _ = std::io::stdout().flush();

            if server.connect().await.is_ok() {
                let (read_half, mut write_half) = tokio::io::split(server);
                let mut reader = BufReader::new(read_half);
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_ok() {
                    let req: serde_json::Value =
                        serde_json::from_str(line.trim()).unwrap_or_default();
                    let id = req.get("id").cloned().unwrap_or(serde_json::json!(1));
                    let resp = serde_json::json!({
                        "id": id,
                        "ok": true,
                        "result": { "ok": true }
                    });
                    let _ = write_half.write_all(format!("{resp}\n").as_bytes()).await;
                    let _ = write_half.flush().await;
                }
            }
            // discipline-allow: test-fixed-sleep stays alive until its job closes
            tokio::time::sleep(Duration::from_secs(120)).await;
            let _ = grandchild.kill();
            let _ = grandchild.wait();
        });
    }

    fn run_owner_role(dir: &Path) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let host_exe = dir.join("goat2-host.exe");
            std::fs::write(&host_exe, b"stub").expect("write stub host exe");
            let cfg = SidecarConfig {
                socket_path: Some(dir.join("daemon.sock")),
                attach_existing_socket: false,
                daemon_provider: None,
                data_dir: Some(dir.to_path_buf()),
                host_exe: Some(host_exe),
                dex_path: None,
                auto_install: false,
                request_timeout: Duration::from_secs(10),
                guard_toggles: Default::default(),
            };
            let transport = SidecarTransport::new(cfg);
            let _status = transport
                .status()
                .await
                .expect("SidecarTransport::status must succeed against fake sidecar");
            std::fs::write(dir.join("owner-ready"), b"ok").expect("write owner-ready");
            // Keep `transport` alive without running Drop until the parent hard-kills us.
            // discipline-allow: test-fixed-sleep owner waits until parent calls TerminateProcess
            tokio::time::sleep(Duration::from_secs(120)).await;
            drop(transport);
        });
    }

    struct Reaper {
        owner: Option<std::process::Child>,
        descendants: Vec<(u32, ProcessIdentity)>,
    }

    impl Drop for Reaper {
        fn drop(&mut self) {
            if let Some(mut owner) = self.owner.take() {
                let _ = owner.kill();
                let _ = owner.wait();
            }
            for (pid, expected) in &self.descendants {
                let _ = terminate_if(*pid, |actual| actual == expected);
            }
        }
    }

    fn same_process_alive(pid: u32, expected: &ProcessIdentity) -> bool {
        is_alive(pid) && identity(pid).as_ref() == Some(expected)
    }

    fn sidecar_exits_when_owner_killed_abruptly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = std::env::current_exe().expect("current_exe");

        let owner = Command::new(&exe)
            .args(["--role", "owner"])
            .arg(dir.path())
            .env("GOAT2_PHONE_BIN", &exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn owner");

        let mut reaper = Reaper {
            owner: Some(owner),
            descendants: Vec::new(),
        };

        // Wait (bounded) for the owner to prove it spawned the sidecar, completed an RPC, and the
        // sidecar published its own and its grandchild's PIDs before arming the termination timer.
        let started = Instant::now();
        let pids_text = loop {
            let pids = std::fs::read_to_string(dir.path().join("pids")).ok();
            let ready = dir.path().join("owner-ready").is_file();
            if let (Some(text), true) = (pids, ready) {
                break text;
            }
            let owner_left = reaper
                .owner
                .as_mut()
                .expect("owner")
                .try_wait()
                .expect("try_wait")
                .is_some();
            assert!(
                started.elapsed() < Duration::from_secs(30) && !owner_left,
                "owner failed to start sidecar and complete RPC before timeout"
            );
            // discipline-allow: test-fixed-sleep bounded poll waiting for child start proof
            std::thread::sleep(Duration::from_millis(20));
        };

        let pids: Vec<u32> = pids_text
            .split_whitespace()
            .map(|p| p.parse().expect("numeric pid"))
            .collect();
        assert_eq!(pids.len(), 2, "expected sidecar and grandchild pids");
        for &pid in &pids {
            let id = identity(pid).unwrap_or_else(|| panic!("pid {pid} not alive before kill"));
            reaper.descendants.push((pid, id));
        }

        // Hard-kill owner (TerminateProcess): no Drop, no shutdown handler runs.
        let mut owner = reaper.owner.take().expect("owner");
        owner.kill().expect("kill owner");
        owner.wait().expect("wait owner");

        // Both the sidecar and its grandchild must terminate automatically when the owner dies.
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if reaper
                .descendants
                .iter()
                .all(|(pid, id)| !same_process_alive(*pid, id))
            {
                return;
            }
            // discipline-allow: test-fixed-sleep bounded poll waiting for job termination
            std::thread::sleep(Duration::from_millis(25));
        }

        let still_alive: Vec<u32> = reaper
            .descendants
            .iter()
            .filter(|(pid, id)| same_process_alive(*pid, id))
            .map(|(pid, _)| *pid)
            .collect();
        panic!("sidecar process tree survived hard kill of owner (still alive: {still_alive:?})");
    }
}
