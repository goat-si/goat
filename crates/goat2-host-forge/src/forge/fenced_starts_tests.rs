use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;

use goat2_engine_api::vault_fence::fence_for_this_thread;
use goat2_host_kit::fenced_start::test_support::{BEHIND, FakeFence};
use tokio::io::AsyncReadExt;

use super::*;

/// Prints what it was started with.
fn program(folder: &Path) -> PathBuf {
    let path = folder.join("gh");
    let text = format!(
        "#!/bin/sh\necho \"$*|$(pwd -P)|$ADDED|${{HOME-none}}|${{{BEHIND}-plain}}\"\necho error >&2\nexit 4\n"
    );
    goat2_engine_api::spawn_guard::create_locked(|| {
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    });
    path
}

fn plain(command: &mut tokio::process::Command) -> io::Result<(Child, ProcessTree)> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
        .map(|child| (child, ProcessTree::default()))
}

async fn said(started: io::Result<Started>) -> (String, Option<i32>, bool) {
    let started = started.unwrap().ignore_errors();
    let is_fenced = started.is_fenced;
    let mut child = started.child;
    let mut text = String::new();
    let mut output = child.stdout.take().unwrap();
    output.read_to_string(&mut text).await.unwrap();
    (text, child.wait().await.unwrap().code(), is_fenced)
}

#[tokio::test]
async fn both_starts_have_the_same_setup_and_a_refusal_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let program = program(&folder);
    let configure = |command: &mut Command| {
        command
            .args(["pr", "list"])
            .current_dir(&folder)
            .env_clear()
            .env("ADDED", "added");
    };
    let line = format!("pr list|{}|added|none|", folder.display());
    {
        let _none = fence_for_this_thread(None);
        let started = start(&program, &folder, &[], false, configure, plain).await;
        let expected = (format!("{line}plain\n"), Some(4), false);
        assert_eq!(said(started).await, expected);
    }
    {
        let (fence, _seen) = FakeFence::working().on_this_thread();
        let started = start(&program, &folder, &[&folder], false, configure, plain).await;
        assert_eq!(said(started).await, (format!("{line}1\n"), Some(4), true));
        assert_eq!(fence.asked().len(), 1);
        assert_eq!(fence.starts().len(), 1);
    }
    let never = |_: &mut tokio::process::Command| -> io::Result<(Child, ProcessTree)> {
        panic!("a plain start although a fence is installed")
    };
    for fence in [
        FakeFence::refusing("kernel_too_old"),
        FakeFence::launcher_refuses(),
    ] {
        let (_fence, _seen) = fence.on_this_thread();
        let started = start(&program, &folder, &[], false, configure, never).await;
        let error = started.err().expect("nothing starts");
        assert!(refusal(&error).unwrap().contains("saved secrets"));
    }
}

/// The program gets its credential in its environment, so an old one must not reach it.
#[tokio::test]
async fn nothing_goes_on_with_a_credential_that_changed() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let program = program(&folder);
    let (_fence, _seen) = FakeFence::working().on_this_thread();
    for changes_after in [0, 1] {
        let asked = std::cell::Cell::new(0);
        let is_current = || {
            asked.set(asked.get() + 1);
            asked.get() <= changes_after
        };
        let started = start_while(
            is_current,
            &program,
            &folder,
            &[],
            false,
            |_: &mut Command| {},
            plain,
        );
        let error = started.await.err().expect("nothing goes on");
        assert!(is_outdated(&error), "{error}");
        assert_eq!(asked.get(), changes_after + 1);
    }
}

#[tokio::test]
async fn a_credential_lies_in_a_hidden_folder_while_a_fence_is_installed() {
    {
        let _none = fence_for_this_thread(None);
        let folder = CredentialFolder::new("goat2-test-").await.unwrap();
        assert!(matches!(folder, CredentialFolder::Temporary(_)));
        let name = folder
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(name.starts_with("goat2-test-"));
    }
    let (fence, _seen) = FakeFence::working().on_this_thread();
    let folder = CredentialFolder::new("goat2-test-").await.unwrap();
    let path = folder.path().to_path_buf();
    assert!(path.starts_with(fence.folder()) && path.is_dir());
    drop(folder);
    assert!(!path.exists());
}

/// Being behind the fence does not keep a program from handing its credential on.
#[tokio::test]
async fn a_program_that_agents_can_change_gets_no_credential() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let program = program(&folder);
    let token = |command: &mut Command| {
        command.env("ADDED", "token");
    };
    let (fence, _seen) = FakeFence::working().with_writable(&folder).on_this_thread();
    let started = start_while(|| true, &program, &folder, &[], false, token, plain).await;
    let error = started.err().expect("nothing starts");
    assert!(refusal(&error).is_some(), "{error}");
    assert!(fence.starts().is_empty());
    // Without a credential it starts, behind the fence.
    let started = start(&program, &folder, &[], false, |_: &mut Command| {}, plain).await;
    assert!(said(started).await.2);
}

/// gh starts git, and git its helpers.
#[tokio::test]
async fn a_program_with_a_credential_finds_only_programs_that_agents_cannot_change() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let program = folder.join("gh");
    goat2_engine_api::spawn_guard::create_locked(|| {
        std::fs::write(&program, "#!/bin/sh\necho \"$PATH\"\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    });
    let (_fence, _seen) = FakeFence::working().on_this_thread();
    let expected = program::unchangeable_path().unwrap();
    let own = |command: &mut Command| {
        command.env("PATH", "/planted:/usr/bin:/bin");
    };
    let started = start_while(|| true, &program, &folder, &[], false, own, plain).await;
    assert_eq!(said(started).await.0.trim_end(), expected.to_str().unwrap());
    let started = start(&program, &folder, &[], false, own, plain).await;
    assert_eq!(said(started).await.0, "/planted:/usr/bin:/bin\n");
}
