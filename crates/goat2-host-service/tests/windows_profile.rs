#![cfg(windows)]

use goat2_host_service::config::{HostConfig, resolve_data_dir};
use goat2_host_testkit as _;
use std::{path::PathBuf, process::Command};

#[test]
fn windows_profile_and_data_overrides() {
    if let Some(expected) = std::env::var_os("PROFILE_TEST_EXPECTED") {
        let expected = PathBuf::from(expected);
        let resolved = resolve_data_dir(None).unwrap();
        assert_eq!(resolved, expected);
        assert_eq!(
            HostConfig::from_env_and_args([]).unwrap().data_dir,
            expected
        );
        let args = ["--data-dir".to_owned(), r"C:\explicit".to_owned()];
        assert_eq!(
            HostConfig::from_env_and_args(args).unwrap().data_dir,
            PathBuf::from(r"C:\explicit")
        );
        if std::env::var_os("PROFILE_TEST_WRITE").is_some() {
            std::fs::create_dir_all(&resolved).unwrap();
            std::fs::write(resolved.join("marker"), b"profile").unwrap();
        }
        return;
    }

    let probe = || {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.env("GOAT2_HOME", r"C:\inherited");
        goat2_engine_api::process::scrub_host_runtime_env(&mut child);
        child
            .arg("--exact")
            .arg("windows_profile_and_data_overrides")
            .env("HOME", r"C:\other-tool")
            .env("USERPROFILE", r"C:\Users\alice")
            .env("HOMEDRIVE", "D:")
            .env("HOMEPATH", r"\Users\bob");
        child
    };
    let check = |cmd: &mut Command, expected: &str| {
        assert!(
            cmd.env("PROFILE_TEST_EXPECTED", expected)
                .status()
                .unwrap()
                .success()
        );
    };
    check(&mut probe(), r"C:\Users\alice\.goat2");
    check(probe().env_remove("USERPROFILE"), r"D:\Users\bob\.goat2");
    check(
        probe().env_remove("USERPROFILE").env_remove("HOMEDRIVE"),
        r"C:\other-tool\.goat2",
    );
    check(
        probe()
            .env("GOAT2_DATA_DIR", "")
            .env("GOAT2_HOME", r"C:\alias"),
        r"C:\alias",
    );
    check(probe().env("GOAT2_HOME", r"C:\alias"), r"C:\alias");
    check(
        probe()
            .env("GOAT2_HOME", r"C:\alias")
            .env("GOAT2_DATA_DIR", r"C:\data"),
        r"C:\data",
    );

    let root = tempfile::tempdir().unwrap();
    let other = root.path().join("other-tool");
    let profile = root.path().join("alice");
    std::fs::create_dir(&other).unwrap();
    check(
        probe()
            .env("USERPROFILE", &profile)
            .env("HOME", &other)
            .env("PROFILE_TEST_WRITE", "1"),
        profile.join(".goat2").to_str().unwrap(),
    );
    assert!(profile.join(".goat2/marker").is_file());
    // Only the test kit writes there: its git config, under .cache.
    let written: Vec<_> = std::fs::read_dir(other)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name != ".cache")
        .collect();
    assert!(written.is_empty(), "GOAT wrote to HOME: {written:?}");
}
