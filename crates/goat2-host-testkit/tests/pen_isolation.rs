//! Guard: no test process reaches the user's Pen node or ssh files (P0 2026-12-22,
//! docs/design/devlog/2026-12-22-pen-ssh-config-isolation.md). The testkit sets this before main, whatever the shell
//! that runs the tests exports.

use std::path::Path;
use std::process::Command;

use goat2_host_testkit::test_self_exe;

/// Set on the re-run of this test with a shell's variables that name the user's own node.
const PROBE: &str = "GOAT2_TESTKIT_PEN_ENV_PROBE";

#[test]
fn a_test_process_never_names_the_users_pen_node_or_ssh_folder() {
    assert_eq!(std::env::var("GOAT2_MANAGED_PEN").as_deref(), Ok("off"));
    for pen in ["GOAT2_PEN", "GOAT2_DEV_PEN"] {
        assert_eq!(std::env::var_os(format!("{pen}_HOME")), None);
        assert_eq!(
            std::env::var(format!("{pen}_HOSTKEYS")).as_deref(),
            Ok("none")
        );
        let dir = std::env::var_os(format!("{pen}_SSH_DIR")).expect("an ssh folder");
        let dir = Path::new(&dir);
        assert!(
            dir.ends_with("testkit/pen-ssh") && !dir.components().any(|c| c.as_os_str() == ".ssh"),
            "{}",
            dir.display()
        );
    }
    if std::env::var_os(PROBE).is_some() {
        return;
    }
    let mut probe = Command::new(test_self_exe());
    probe
        .args([
            "--exact",
            "a_test_process_never_names_the_users_pen_node_or_ssh_folder",
        ])
        .env(PROBE, "1")
        .env("GOAT2_MANAGED_PEN", "on");
    for pen in ["GOAT2_PEN", "GOAT2_DEV_PEN"] {
        probe
            .env(format!("{pen}_HOME"), "/home/owner/.goat2/pen")
            .env(format!("{pen}_SSH_DIR"), "/home/owner/.ssh")
            .env(format!("{pen}_HOSTKEYS"), "/etc/ssh/ssh_host_*_key.pub");
    }
    let out = probe.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}
