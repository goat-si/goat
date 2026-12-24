use super::*;

#[test]
fn node_and_npm_are_checked_together() {
    for (node, npm, status, says) in [
        (
            Some("v24.19.0"),
            Some("11.17.0"),
            Status::Ok,
            "Node.js v24.19.0 with npm 11.17.0",
        ),
        (
            Some("v16.20.0"),
            Some("8.19.0"),
            Status::Warn,
            "too old for Codex, Pi",
        ),
        (Some("v24.19.0"), None, Status::Warn, "npm is missing"),
        (None, None, Status::Warn, "Node.js is missing"),
    ] {
        let check = node_check(node, npm, "Codex, Pi");
        assert_eq!(check.status, status, "{check:?}");
        assert!(check.summary.contains(says), "{check:?}");
        assert_eq!(check.fix.is_some(), status > Status::Ok);
    }
}

#[test]
fn a_stopped_install_names_the_folder_in_the_way() {
    let dir = tempfile::tempdir().unwrap();
    let modules = if cfg!(windows) {
        "node_modules"
    } else {
        "lib/node_modules"
    };
    assert!(npm_prefix(dir.path()).is_empty());
    let left = dir.path().join(modules).join("@openai/.codex-Ab12Cd34");
    std::fs::create_dir_all(&left).unwrap();
    let checks = npm_prefix(dir.path());
    assert_eq!(checks.len(), 1, "{checks:?}");
    assert_eq!(checks[0].id, "machine.npmLeftovers");
    assert!(
        checks[0]
            .fix
            .as_deref()
            .unwrap()
            .contains(".codex-Ab12Cd34")
    );
}

#[test]
fn what_installers_need_is_named_when_missing() {
    assert_eq!(missing_tools(&|_| true), None);
    let check = missing_tools(&|name| name == "bash").unwrap();
    assert!(check.summary.starts_with("curl missing"), "{check:?}");
    assert_eq!(temporary_folder(&std::env::temp_dir()), None);
    let gone = temporary_folder(Path::new("/no/such/goat2-folder")).unwrap();
    assert_eq!(gone.status, Status::Fail);
    assert_eq!(app_image(&[]), None);
    assert!(
        app_image(&["LD_LIBRARY_PATH"])
            .unwrap()
            .summary
            .contains("LD_LIBRARY_PATH")
    );
}

#[test]
fn windows_policy_and_path_are_read_from_what_windows_says() {
    for (said, status) in [
        (Some("Undefined Undefined"), Status::Ok),
        (Some("RemoteSigned Undefined"), Status::Ok),
        (Some("AllSigned Undefined"), Status::Warn),
        (Some("Undefined Restricted"), Status::Warn),
        (None, Status::Warn),
    ] {
        assert_eq!(powershell_policy(said).status, status, "{said:?}");
    }
    assert_eq!(stale_path(&[]), None);
    let check = stale_path(&[r"C:\Program Files\nodejs".to_owned()]).unwrap();
    assert!(check.summary.contains(r"C:\Program Files\nodejs"));
}

#[cfg(unix)]
#[test]
fn an_answer_is_the_first_line_of_a_program_that_succeeds() {
    let sh = Path::new("/bin/sh");
    assert_eq!(
        answer(sh, &["-c", "echo; echo v24.1.0; echo more"]).as_deref(),
        Some("v24.1.0")
    );
    assert_eq!(answer(sh, &["-c", "echo v1; exit 3"]), None);
    assert_eq!(
        answer(sh, &["-c", "echo $npm_config_logs_max"]).as_deref(),
        Some("0")
    );
    assert_eq!(answer(Path::new("/no/such/program"), &[]), None);
}

/// The version is there at once, whatever the program left running with its output open.
#[cfg(unix)]
#[test]
fn a_program_that_leaves_a_child_behind_is_not_waited_for() {
    let from = Instant::now();
    let said = answer(Path::new("/bin/sh"), &["-c", "sleep 8 & echo v24.19.0"]);
    assert_eq!(said.as_deref(), Some("v24.19.0"));
    assert!(from.elapsed() < Duration::from_secs(7));
}

#[cfg(unix)]
#[test]
fn a_lock_folder_of_another_account_is_named_with_its_fix() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    assert_eq!(install_locks(home.path()), None);
    // SAFETY: geteuid has no preconditions. Root may write everywhere, so there is nothing to test.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let cache = home.path().join(".cache");
    std::fs::create_dir(&cache).unwrap();
    let mode = |m| std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    let check = install_locks(home.path());
    mode(0o755);
    let check = check.unwrap();
    assert_eq!(check.status, Status::Warn);
    assert!(check.fix.unwrap().ends_with("/.cache"));
}
