use std::os::unix::fs::PermissionsExt;

use goat2_engine_api::vault_fence::fence_for_this_thread;

use super::test_support::FakeFence;
use super::*;

/// The system programs that GOAT looks up through this module on this system.
const NAMES: &[&str] = if cfg!(target_os = "macos") {
    &["ps", "lsof", "route", "ifconfig", "tmutil"]
} else {
    &["ps"]
};

#[tokio::test]
async fn a_system_program_is_never_one_from_path() {
    let (_fence, _seen) = FakeFence::working().on_this_thread();
    for name in NAMES.iter().copied() {
        for command in [
            system_command(name).unwrap(),
            system_command_off_runtime(name).await.unwrap().into_std(),
        ] {
            let folder = Path::new(command.get_program()).parent().unwrap();
            let system = ["/bin", "/usr/bin", "/sbin", "/usr/sbin"].map(Path::new);
            assert!(system.contains(&folder), "{name}: {folder:?}");
        }
    }
}

#[tokio::test]
async fn without_a_fence_the_name_and_the_environment_stay_as_they_are() {
    let _none = fence_for_this_thread(None);
    for command in [
        system_command("ps").unwrap(),
        system_command_off_runtime("ps").await.unwrap().into_std(),
    ] {
        assert_eq!(command.get_program(), "ps");
        assert_eq!(command.get_envs().count(), 0);
    }
    assert_eq!(work_request(Path::new("/work")).await.unwrap(), None);
    let found = find_program("node").await.unwrap();
    assert_eq!(
        (found.path.as_path(), found.fence),
        (Path::new("node"), None)
    );
}

#[test]
fn variables_that_name_code_are_removed_and_others_stay() {
    let mut command = Command::new("/bin/ps");
    let code = [
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
        "GLIBC_TUNABLES",
        "NODE_OPTIONS",
        "NODE_PATH",
        "PYTHONPATH",
        "BUN_INSTALL",
    ];
    let other = ["PATH", "HOME", "NODE_ENV", "LANG"];
    let inherited = code.iter().chain(&other).map(|name| (*name).into());
    remove_code_variables_of(&mut command, inherited);
    let removed: Vec<_> = command.get_envs().collect();
    assert_eq!(removed.len(), code.len(), "{removed:?}");
    for name in code {
        assert!(removed.contains(&(OsStr::new(name), None)), "{name}");
    }
}

#[tokio::test]
async fn a_start_in_a_folder_is_asked_about_once_and_a_refusal_is_an_error() {
    let folder = Path::new("/work");
    let (fence, seen) = FakeFence::working().on_this_thread();
    assert!(work_request(folder).await.unwrap().is_some());
    assert_eq!(fence.asked().len(), 1);
    assert!(fence.asked()[0].contains("Work { folder: \"/work\""));
    drop(seen);
    let (_fence, _seen) = FakeFence::refusing("installation_unusable").on_this_thread();
    let error = work_request(folder).await.unwrap_err();
    let refusal = FenceStartError::of(&error).expect("the fence is the reason");
    assert_eq!(refusal.failure.code(), "installation_unusable");
}

const PLANTED: &str = "GOAT_KIT_TEST_PLANTED";

/// In a process of its own, because it needs a `PATH` of its own.
#[test]
fn planted_programs_run_without_a_fence_and_not_with_one() {
    if let Some(mode) = std::env::var_os(PLANTED) {
        let fence = (mode == "fenced").then(|| std::sync::Arc::new(FakeFence::working()) as _);
        let _seen = fence_for_this_thread(fence);
        for name in NAMES {
            // A wrong argument: the real ones only complain about it.
            let _ = system_command(name).unwrap().arg("--planted").output();
        }
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    for name in NAMES {
        let program = folder.path().join(name);
        let text = format!(
            "#!/bin/sh\necho {name} >> '{}/ran'\n",
            folder.path().display()
        );
        std::fs::write(&program, text).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let ran = |mode: &str| {
        let _ = std::fs::remove_file(folder.path().join("ran"));
        let mut again = Command::new(std::env::current_exe().unwrap());
        goat2_engine_api::process::scrub_host_runtime_env(&mut again);
        let test = "fenced_start::tests::planted_programs_run_without_a_fence_and_not_with_one";
        let output = again
            .args(["--exact", test])
            .env(PLANTED, mode)
            .env("PATH", format!("{}:/usr/bin:/bin", folder.path().display()))
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        let ran = std::fs::read_to_string(folder.path().join("ran")).unwrap_or_default();
        ran.lines().map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(ran("plain"), NAMES);
    assert_eq!(ran("fenced"), Vec::<String>::new());
}
