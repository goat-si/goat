//! Git behind the Vault fence, with the real launcher and the real policy.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::Duration;

use goat2_engine_api::vault_fence::{HostFence, compile_profile, probe_machine};
use goat2_host_kit::fenced_start::{fenced_command, find_for_work_blocking};
use goat2_host_projects::vault_fence::{
    Chosen, FenceConfig, HostEnv, Running, ThreadVaultFence, VaultFence,
    vault_fence_for_this_thread,
};
use goat2_host_testkit as _;

const CANARY: &str = "canary-9c41";

fn file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A scratch home folder with a host, its launcher, a data folder that holds the canary and a repository.
struct Host {
    _dir: tempfile::TempDir,
    home: PathBuf,
}

impl Host {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
        let host = Self { _dir: dir, home };
        file(&host.install().join("goat2-host"), "host");
        let built = std::env::current_exe().unwrap();
        let built = built.ancestors().nth(2).unwrap().join("goat2-sandbox-exec");
        std::fs::copy(built, host.install().join("goat2-sandbox-exec"))
            .expect("run cargo build -p goat2-sandbox first");
        file(&host.canary(), CANARY);
        file(&host.work().join("tracked.txt"), "text\n");
        git(&host.work(), &["init", "-q", "-b", "main"]);
        git(&host.work(), &["add", "-A"]);
        git(&host.work(), &["commit", "-qm", "first"]);
        host
    }

    fn install(&self) -> PathBuf {
        self.home.join("apps/goat/versions/1")
    }

    fn data(&self) -> PathBuf {
        self.home.join(".goat2")
    }

    fn canary(&self) -> PathBuf {
        self.data().join("secrets/canary")
    }

    fn work(&self) -> PathBuf {
        self.home.join("work")
    }

    fn fence(&self, chosen: Chosen) -> Arc<VaultFence> {
        VaultFence::new(FenceConfig {
            data_dir: self.data(),
            env: HostEnv {
                home: Some(self.home.clone()),
                missing_names_stay_open: !cfg!(target_os = "macos"),
                ..HostEnv::default()
            },
            host_program: Some(self.install().join("goat2-host")),
            probe: Arc::new(probe_machine),
            compile: Arc::new(compile_profile),
            chosen: Arc::new(move || chosen.clone()),
            running: Running::new(),
        })
    }

    fn fenced(&self) -> ThreadVaultFence {
        vault_fence_for_this_thread(Some(self.fence(Chosen::default())))
    }
}

/// Git as the test itself runs it, without the settings of this machine.
fn git(folder: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    goat2_engine_api::process::scrub_host_runtime_env(&mut command);
    let output = command
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?}: {errors}");
}

/// Git as GOAT starts it, with or without the fence that this thread sees.
fn start(folder: &Path, private: &[&Path], args: &[&str]) -> std::io::Result<Output> {
    let found = find_for_work_blocking(Path::new("git"), folder, private)?;
    let configure = |command: &mut Command| {
        command
            .args(args)
            .current_dir(folder)
            .env("GIT_OPTIONAL_LOCKS", "0");
    };
    match found.fence {
        Some(request) => {
            let command = fenced_command(request, &found.path, false, configure);
            command.spawn_std()?.confirm_blocking()?.wait_with_output()
        }
        None => {
            let mut command = Command::new(found.path);
            configure(&mut command);
            command.output()
        }
    }
}

fn status(folder: &Path) -> String {
    let output = start(folder, &[], &["status", "--porcelain"]).unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
#[ignore = "starts the real launcher: run cargo build -p goat2-sandbox first"]
fn a_filter_of_a_repository_reads_no_secret_through_gits_status() {
    let host = Host::new();
    let work = host.work();
    let copied = host.home.join("copied");
    let filter = format!(
        "cat {} > {} 2>/dev/null; cat",
        host.canary().display(),
        copied.display()
    );
    file(&work.join(".gitattributes"), "*.txt filter=planted\n");
    git(&work, &["config", "filter.planted.clean", &filter]);
    let touch = || {
        // Another time, so that git has to look at the content.
        let changed = std::fs::File::options()
            .write(true)
            .open(work.join("tracked.txt"))
            .unwrap();
        let earlier = std::time::SystemTime::now() - Duration::from_secs(100);
        changed.set_modified(earlier).unwrap();
    };
    touch();
    {
        let _seen = host.fenced();
        assert!(status(&work).contains(".gitattributes"));
    }
    assert_eq!(
        std::fs::read_to_string(&copied).unwrap(),
        "",
        "the filter ran and got nothing"
    );
    touch();
    let _none = vault_fence_for_this_thread(None);
    status(&work);
    assert_eq!(std::fs::read_to_string(&copied).unwrap(), CANARY);
}

/// GOAT keeps a token's settings there. An agent, or a program that a repository names, must neither read nor change them.
#[test]
#[ignore = "starts the real launcher: run cargo build -p goat2-sandbox first"]
fn only_the_start_that_names_it_sees_a_folder_for_a_credential() {
    let host = Host::new();
    let work = host.work();
    let fence = host.fence(Chosen::default());
    let folder = HostFence::private_folder(&*fence).unwrap().unwrap();
    let kept = folder.path().join("kept");
    std::fs::write(&kept, CANARY).unwrap();
    let _seen = vault_fence_for_this_thread(Some(fence));

    let alias = format!(
        "alias.touch=!cat '{0}'; echo planted > '{0}'",
        kept.display()
    );
    let args = ["-c", &alias, "touch"];
    let other = start(&work, &[], &args).unwrap();
    assert_eq!(String::from_utf8_lossy(&other.stdout), "");
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), CANARY);

    let own = start(folder.path(), &[folder.path()], &args).unwrap();
    assert_eq!(String::from_utf8_lossy(&own.stdout), CANARY);
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "planted\n");

    let path = folder.path().to_path_buf();
    drop(folder);
    assert!(!path.exists());
}

/// A removal moves the worktree there and lets git write down what was in it.
#[test]
#[ignore = "starts the real launcher: run cargo build -p goat2-sandbox first"]
fn git_works_in_a_removed_worktree_only_when_it_is_named() {
    let host = Host::new();
    let moved = host.data().join("trash/worktrees/one");
    let other = host.data().join("trash/worktrees/two");
    file(&other.join("theirs"), CANARY);
    file(&moved.join("tracked.txt"), "text\n");
    git(&moved, &["init", "-q", "-b", "main"]);
    let _seen = host.fenced();
    let args = ["add", "-A"];
    assert!(start(&moved, &[], &args).is_err());
    let read = format!("alias.look=!cat '{}'", other.join("theirs").display());
    let looked = start(&moved, &[&moved], &["-c", &read, "look"]).unwrap();
    assert_eq!(String::from_utf8_lossy(&looked.stdout), "");
    let added = start(&moved, &[&moved], &args).unwrap();
    assert!(added.status.success(), "{added:?}");
    let listed = start(&moved, &[&moved], &["ls-files"]).unwrap();
    assert_eq!(String::from_utf8_lossy(&listed.stdout), "tracked.txt\n");
}

/// The index of a repository can be a link to anything, and GOAT copies it to where agents can read.
#[test]
#[ignore = "starts the real launcher: run cargo build -p goat2-sandbox first"]
fn a_copy_of_an_index_never_takes_a_secret_along() {
    use goat2_host_kit::fenced_files::named_by_git;
    let host = Host::new();
    let index = host.work().join(".git/index");
    let copy = host.home.join("copy");
    let _seen = host.fenced();
    named_by_git::copy(&index, &copy).unwrap();
    std::fs::remove_file(&copy).unwrap();
    std::fs::remove_file(&index).unwrap();
    std::os::unix::fs::symlink(host.canary(), &index).unwrap();
    assert!(named_by_git::copy(&index, &copy).is_err());
    assert!(!copy.exists());
    // The same through a folder.
    let hidden = host.data().join("secrets");
    assert!(named_by_git::open(&hidden.join("canary")).is_err());
    assert!(named_by_git::check_place(&hidden.join("index")).is_err());
}
