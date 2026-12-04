//! CLI dispatch only: this test refuses the development binary before invoking systemd.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

#[cfg(target_os = "linux")]
#[test]
fn service_install_is_enabled_without_opt_in() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/service-test-fixtures");
    std::fs::create_dir_all(&root).unwrap();
    let dir = tempfile::tempdir_in(root).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_goat2-host"))
        .args(["service", "install", "--data-dir"])
        .arg(dir.path().join("data"))
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .env("USER", "service-test")
        .env_remove("GOAT2_SERVICE_MUTATE")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("refusing binary"), "{stderr}");
    assert!(!stderr.contains("not enabled in this build"));
}

#[test]
fn service_config_errors_do_not_echo_environment_values() {
    let dir = tempfile::tempdir().unwrap();
    for (setting, other) in [
        ("GOAT2_ENGINE", "GOAT2_HOST_OWNER"),
        ("GOAT2_HOST_OWNER", "GOAT2_ENGINE"),
    ] {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_goat2-host"));
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        let output = cmd
            .args(["serve", "--data-dir"])
            .arg(dir.path())
            .env(setting, "private-canary-value")
            .env(
                other,
                if other == "GOAT2_ENGINE" {
                    "fake"
                } else {
                    "service"
                },
            )
            .env("GOAT2_HOST_PORT", "0")
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(setting), "{stderr}");
        assert!(
            !stderr.contains("private-canary-value"),
            "setting value leaked"
        );
    }
}
