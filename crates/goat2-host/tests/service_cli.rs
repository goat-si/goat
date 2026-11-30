//! CLI dispatch only: this test refuses the development binary before invoking systemd.
#[cfg(target_os = "linux")]
#[test]
fn service_install_needs_the_mutation_opt_in_until_s4c() {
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
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("not enabled in this build"), "{stderr}");
}

#[cfg(target_os = "linux")]
#[test]
fn service_install_with_the_opt_in_refuses_the_development_binary() {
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
        .env("GOAT2_SERVICE_MUTATE", "1")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("refusing binary"), "{stderr}");
}

#[test]
fn service_config_errors_do_not_echo_environment_values() {
    for (setting, other) in [
        ("GOAT2_ENGINE", "GOAT2_HOST_OWNER"),
        ("GOAT2_HOST_OWNER", "GOAT2_ENGINE"),
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_goat2-host"))
            .arg("serve")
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
            .env_remove("GOAT2_SERVICE_UNIT")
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
