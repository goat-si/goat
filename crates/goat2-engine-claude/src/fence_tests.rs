use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use goat2_engine_api::vault_fence::{
    FenceDecision, FixedFence, ThreadFence, fence_for_this_thread,
};

use super::*;

fn fence(writable: &Path) -> ThreadFence {
    let mut fence = FixedFence::new(FenceDecision::Plain);
    fence.writable = writable.to_path_buf();
    fence_for_this_thread(fence.shared())
}

fn options(home: &Path, args: &[&str]) -> LaunchOptions {
    LaunchOptions {
        launch_args: args.iter().map(|word| word.to_string()).collect(),
        env: vec![("CLAUDE_CONFIG_DIR".into(), home.display().to_string())],
        account: Some("claude".into()),
        ..LaunchOptions::default()
    }
}

#[tokio::test]
async fn it_reads_nothing_that_agents_write() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let mut args = vec![OsString::from("--settings"), "{}".into()];
    {
        let _none = fence_for_this_thread(None);
        finish_args(&mut args);
        assert_eq!(args.len(), 2);
        let any = options(&home, &["--plugin-dir", "x", "--"]);
        assert_eq!(kind(&any).await.unwrap(), ProgramFence::default());
        let mut folder = None;
        outside_projects(&mut folder);
        assert_eq!(folder, None);
    }
    let _seen = fence(Path::new("/nonexistent"));
    finish_args(&mut args);
    assert_eq!(args[2..], ["--setting-sources", "user"]);
    let ProgramFence::Unfenced { account, homes, .. } =
        kind(&options(&home, &["--verbose", "--model=x"]))
            .await
            .unwrap()
    else {
        panic!("it never runs behind the fence");
    };
    assert_eq!(account.as_deref(), Some("claude"));
    assert!(homes.contains(&home));
    for words in [
        &["--setting-sources", "project"][..],
        &["--setting-sources=user,project"],
        &["--plugin-dir", "x"],
        &["--mcp-config={}"],
        &["--agents", "{}"],
        &["--verbose", "--"],
    ] {
        let error = kind(&options(&home, words)).await.unwrap_err().to_string();
        assert!(error.contains("launch argument --"), "{error}");
    }
}

/// Every kind of start of the program, as the program sees it.
#[tokio::test]
async fn a_check_runs_outside_the_project_and_a_changed_home_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let program = root.join("claude");
    let said = root.join("said");
    goat2_engine_api::spawn_guard::create_locked(|| {
        let text = format!("#!/bin/sh\necho \"$PWD $*\" >> '{}'\n", said.display());
        std::fs::write(&program, text).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    });
    let home = root.join("home");
    std::fs::create_dir(&home).unwrap();
    let mut options = options(&home, &[]);
    options.binary = program;
    {
        let _seen = fence(Path::new("/nonexistent"));
        crate::probe::run(&options, &["--version"]).await.unwrap();
        assert_eq!(std::fs::read_to_string(&said).unwrap(), "/ --version\n");
    }
    std::fs::remove_file(&said).unwrap();
    let _seen = fence(&home);
    crate::probe::run(&options, &["--version"])
        .await
        .unwrap_err();
    assert!(!said.exists());
    // The host's answer is what counts. A caller that does not ask gets nothing.
    let launch = crate::process::Launch::new("/bin/echo");
    assert!(crate::process::ChildProcess::spawn(&launch).is_err());
}
