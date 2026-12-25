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

#[tokio::test]
async fn git_starts_in_its_folder_behind_the_fence_and_an_install_holds_it_up() {
    let (work, private) = (Path::new("/work"), Path::new("/data/checkpoints/a"));
    {
        let _none = fence_for_this_thread(None);
        let found = find_for_work(Path::new("git"), work, &[private])
            .await
            .unwrap();
        assert_eq!((&*found.path, found.fence), (Path::new("git"), None));
        assert_eq!(sign_in_hint(), "");
        assert!(private_folder().await.unwrap().is_none());
    }
    let (fence, seen) = FakeFence::working().on_this_thread();
    let found = find_for_work(Path::new("sh"), work, &[private])
        .await
        .unwrap();
    assert!(found.path.is_absolute() && found.fence.is_some());
    let asked = &fence.asked()[0];
    assert!(asked.contains("\"/work\"") && asked.contains("\"/data/checkpoints/a\""));
    assert!(sign_in_hint().contains("Vault fence"));
    let folder = private_folder().await.unwrap().unwrap();
    let path = folder.path().to_path_buf();
    assert!(path.is_dir());
    drop(folder);
    assert!(!path.exists());
    drop(seen);

    let (fence, _seen) = FakeFence::installing(3).on_this_thread();
    let found = find_for_work(Path::new("sh"), work, &[]).await.unwrap();
    assert!(found.fence.is_some());
    assert_eq!(fence.asked().len(), 4);
}

#[test]
fn only_a_fenced_program_can_have_never_run() {
    assert!(never_ran(true, Some(126)));
    assert!(!never_ran(false, Some(126)));
    assert!(!never_ran(true, Some(1)) && !never_ran(true, None));
}

#[test]
fn a_fenced_start_gets_what_the_plain_one_has() {
    let (fence, _seen) = FakeFence::working().on_this_thread();
    let found = find_for_work_blocking(Path::new("sh"), Path::new("/work"), &[]).unwrap();
    let mut plain = Command::new("sh");
    plain
        .args(["-c", "echo $ADDED; echo \"[$HOME]\"; pwd; exit 3"])
        .env("ADDED", "added")
        .env_remove("HOME")
        .current_dir("/usr");
    let fenced = fenced_like(found.fence.unwrap(), &found.path, false, &plain);
    let child = fenced.spawn_std().unwrap().confirm_blocking().unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.stdout, b"added\n[]\n/usr\n");
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output, plain.output().unwrap());
    assert_eq!(fence.starts().len(), 1);
}

#[test]
fn only_a_failed_sign_in_behind_the_fence_gets_the_hint() {
    let failed = "fatal: could not read Username for 'https://example.invalid'";
    let _none = fence_for_this_thread(None);
    assert_eq!(sign_in_hint_for(true, failed), "");
    let (_fence, _seen) = FakeFence::working().on_this_thread();
    assert!(sign_in_hint_for(true, failed).contains("Vault fence"));
    assert_eq!(sign_in_hint_for(false, failed), "");
    assert_eq!(sign_in_hint_for(true, "fatal: not a git repository"), "");
}

/// What agents could change never runs without the fence, and without a fence nothing is looked at.
#[tokio::test]
async fn a_changed_tool_starts_behind_the_fence_or_not_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let tool = folder.join("adb");
    goat2_engine_api::spawn_guard::create_locked(|| {
        std::fs::write(&tool, "#!/bin/sh\necho ran\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    });
    {
        let _none = fence_for_this_thread(None);
        assert_eq!(
            unchangeable(Path::new("curl")).await.unwrap(),
            Path::new("curl")
        );
        assert_eq!(unchangeable(&tool).await.unwrap(), tool);
        assert!(find_tool(&tool).await.unwrap().fence.is_none());
    }
    let (fence, _seen) = FakeFence::working().with_writable(&folder).on_this_thread();
    // The system's own, wherever PATH leads.
    let of_system = unchangeable(Path::new("ps")).await.unwrap();
    assert!(of_system.is_absolute() && of_system.ends_with("ps"));
    assert!(find_tool(Path::new("ps")).await.unwrap().fence.is_none());
    assert!(fence.asked().is_empty());

    let refused = unchangeable(&tool).await.unwrap_err();
    let refused = FenceStartError::of(&refused).unwrap();
    assert!(matches!(
        refused.failure,
        FenceFailure::AgentWritable { .. }
    ));
    let found = find_tool(&tool).await.unwrap();
    assert!(found.path == tool && found.fence.is_some());
    assert!(find_tool(&folder.join("missing")).await.is_err());

    let mut command = tokio::process::Command::new(&tool);
    command.stdout(std::process::Stdio::piped());
    let child = spawn_behind_fence(&mut command).await.unwrap();
    assert_eq!(child.wait_with_output().await.unwrap().stdout, b"ran\n");
    assert_eq!(fence.starts().len(), 1);
}
