//! The folders of GOAT's own helpers, as a program behind the Vault fence sees them. With the real launcher and the real policy.
#![cfg(unix)]

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use goat2_engine_api::vault_fence::{HostFolder, compile_profile, probe_machine};
use goat2_host_kit::fenced_start::{fenced_command, find_for_work_blocking};
use goat2_host_projects::vault_fence::{
    Chosen, FenceConfig, HostEnv, Running, VaultFence, vault_fence_for_this_thread,
};
use goat2_host_testkit as _;

const CANARY: &str = "canary-7d20";

fn fence(home: &Path) -> Arc<VaultFence> {
    let install = home.join("apps/goat/versions/1");
    std::fs::create_dir_all(&install).unwrap();
    std::fs::write(install.join("goat2-host"), "host").unwrap();
    std::fs::set_permissions(
        install.join("goat2-host"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let built = std::env::current_exe().unwrap();
    let built = built.ancestors().nth(2).unwrap().join("goat2-sandbox-exec");
    std::fs::copy(built, install.join("goat2-sandbox-exec"))
        .expect("run cargo build -p goat2-sandbox first");
    std::fs::create_dir_all(home.join(".goat2")).unwrap();
    VaultFence::new(FenceConfig {
        data_dir: home.join(".goat2"),
        env: HostEnv {
            home: Some(home.to_path_buf()),
            missing_names_stay_open: !cfg!(target_os = "macos"),
            host_folders: Some(goat2_host_projects::vault_fence::HostFolders::OF_THIS_PROCESS),
            ..HostEnv::default()
        },
        host_program: Some(install.join("goat2-host")),
        probe: Arc::new(probe_machine),
        compile: Arc::new(compile_profile),
        chosen: Arc::new(Chosen::default),
        running: Running::new(),
    })
}

/// Perl is part of macOS and of the Linux systems that these tests run on. It says "in" when the socket takes the connection.
fn tries(work: &Path, folder: &Path) -> String {
    let script = r#"use Socket; socket(my $s, PF_UNIX, SOCK_STREAM, 0) or die;
        print connect($s, sockaddr_un("$ARGV[0]/s")) ? "in" : "out"; print -e "$ARGV[0]/kept" ? " seen" : " unseen";
        if (open(my $f, "<", "$ARGV[0]/kept")) { print " ", <$f> } if (open(my $f, ">", "$ARGV[0]/kept")) { print $f "planted" }"#;
    let configure = |command: &mut Command| {
        command.args(["-e", script]).arg(folder).current_dir(work);
    };
    let found = find_for_work_blocking(Path::new("/usr/bin/perl"), work, &[]).unwrap();
    let output = match found.fence {
        Some(request) => {
            let command = fenced_command(request, &found.path, false, configure);
            let child = command.spawn_std().unwrap().confirm_blocking().unwrap();
            child.wait_with_output().unwrap()
        }
        None => {
            let mut command = Command::new(found.path);
            configure(&mut command);
            command.output().unwrap()
        }
    };
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    String::from_utf8(output.stdout).unwrap()
}

/// A helper's folder with its socket and a file that it reads.
fn helper(folder: HostFolder) -> (HostFolder, UnixListener) {
    let socket = UnixListener::bind(folder.path().join("s")).unwrap();
    let mut kept = std::fs::File::create(folder.path().join("kept")).unwrap();
    kept.write_all(CANARY.as_bytes()).unwrap();
    (folder, socket)
}

#[test]
#[ignore = "starts the real launcher: run cargo build -p goat2-sandbox first"]
fn no_agent_reaches_a_helper_that_ran_before_the_fence_or_starts_with_it() {
    // Short, because the sockets lie below it.
    let dir = tempfile::Builder::new()
        .prefix("g2f")
        .tempdir_in("/tmp")
        .unwrap();
    let home = std::fs::canonicalize(dir.path()).unwrap();
    let work = home.join("work");
    std::fs::create_dir_all(&work).unwrap();

    let (before, _socket) = helper(HostFolder::new_in(Path::new("/tmp"), "g2p-").unwrap());
    // The control: the same program gets in where nothing holds it back.
    assert_eq!(tries(&work, before.path()), format!("in seen {CANARY}"));
    std::fs::write(before.path().join("kept"), CANARY).unwrap();

    let _seen = vault_fence_for_this_thread(Some(fence(&home)));
    let (after, _other) = helper(HostFolder::new_in(Path::new("/tmp"), "g2p-").unwrap());
    let private: PathBuf = home.join(".goat2/cache/private-starts");
    assert_eq!(after.path().parent(), Some(&*private));

    for folder in [before.path(), after.path()] {
        assert_eq!(tries(&work, folder), "out unseen", "{folder:?}");
        assert_eq!(
            std::fs::read_to_string(folder.join("kept")).unwrap(),
            CANARY
        );
    }
}
