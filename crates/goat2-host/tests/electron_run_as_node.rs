//! A standalone `goat2-host` started from a shell that carries `ELECTRON_RUN_AS_NODE` (a shell
//! under an Electron app's Node-mode backend) drops it before it starts anything: the login-shell
//! probe, project scripts, git, terminals and agents all inherit the host's environment, and an
//! Electron app (`code`, Cursor, Slack, GOAT) started from any of them would run as Node and exit.
//! The login-shell probe of `serve` is the first shell the host starts; `SHELL` here is a
//! stand-in that writes only whether the variable is present, then runs the probe in `/bin/sh`.
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SHELL: &str = "#!/bin/sh
if [ -n \"${ELECTRON_RUN_AS_NODE+x}\" ]; then seen=present; else seen=absent; fi
printf %s \"$seen\" > \"$RUN_AS_NODE_TEST_MARKER.tmp\" && mv \"$RUN_AS_NODE_TEST_MARKER.tmp\" \"$RUN_AS_NODE_TEST_MARKER\"
exec /bin/sh -c \"$2\"
";

#[test]
fn the_host_drops_an_inherited_electron_run_as_node_before_its_first_shell() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let shell = dir.path().join("login-shell");
    std::fs::write(&shell, SHELL).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let marker = dir.path().join("marker");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_goat2-host"));
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    let mut serve = cmd
        .args(["serve", "--port", "0", "--data-dir"])
        .arg(&data)
        .env("GOAT2_ENGINE", "fake")
        .env_remove("GOAT2_SHELL_PROBE")
        .env("SHELL", &shell)
        .env("RUN_AS_NODE_TEST_MARKER", &marker)
        .env("ELECTRON_RUN_AS_NODE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // The probe runs before the server starts, so a running server has run it.
    let deadline = Instant::now() + Duration::from_secs(30);
    while goat2_host::server::status(&data)["running"] != true {
        if Instant::now() >= deadline || serve.try_wait().unwrap().is_some() {
            let _ = serve.kill();
            let _ = serve.wait();
            panic!("the server never answered");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let seen = std::fs::read_to_string(&marker);
    let report = goat2_host::server::request_stop(&data).unwrap();
    assert_eq!(report["stopped"], true, "{report}");
    let _ = serve.wait();
    assert_eq!(
        seen.expect("the host ran its login-shell probe in SHELL"),
        "absent"
    );
}
