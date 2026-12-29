//! P0 2026-12-22: a test host on a temporary data folder started the machine's own goat2-pen with only GOAT2_PEN_HOME
//! moved. That node replaced the owner's ~/.ssh/goat2-pen/config and known_hosts, and live SSH broke. The host gives
//! every Pen it starts outside the default data folders an ssh folder of its own, and a test host starts none.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use goat2_host_testkit::{private_tempdir, test_self_exe};

const LIVE: &str = "goat2-pen-cc-06 ssh-ed25519 AAAA\n";

/// Copies in a child process, so no fork of a sibling test inherits a writable handle to the executable (Linux then
/// refuses to start it, ETXTBSY).
fn copy_executable(from: &Path, to: &Path) {
    let copied = Command::new("cp").arg(from).arg(to).status().unwrap();
    assert!(copied.success());
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A home whose ssh files another node owns, and a folder with goat2-host beside a fake Pen of each channel.
struct Machine {
    root: tempfile::TempDir,
    home: PathBuf,
    bin: PathBuf,
}

impl Machine {
    /// The fake writes known_hosts where a goat2-pen from before the guard does, then says what it was given.
    fn new() -> Self {
        let root = private_tempdir();
        let (home, bin) = (root.path().join("home"), root.path().join("bin"));
        std::fs::create_dir_all(&bin).unwrap();
        for name in ["goat2-pen", "goat2-dev-pen"] {
            let owned = home.join(".ssh").join(name);
            std::fs::create_dir_all(&owned).unwrap();
            std::fs::write(owned.join("known_hosts"), LIVE).unwrap();
            let var = if name == "goat2-pen" {
                "GOAT2_PEN_SSH_DIR"
            } else {
                "GOAT2_DEV_PEN_SSH_DIR"
            };
            let proof = root.path().join("started");
            let source = root.path().join(format!("{name}.src"));
            std::fs::write(
                &source,
                format!(
                    "#!/bin/sh\n[ \"$1\" = up ] || exit 0\n\
                     dir=\"${{{var}:-$HOME/.ssh/{name}}}\"\n\
                     mkdir -p \"$dir\" && echo 'the test node' > \"$dir/known_hosts\"\n\
                     printf '%s' \"${{{var}-unset}}\" > '{p}.tmp' && mv '{p}.tmp' '{p}'\n\
                     trap 'exit 0' TERM INT\nwhile true; do sleep 1; done\n",
                    p = proof.display()
                ),
            )
            .unwrap();
            copy_executable(&source, &bin.join(format!("{name}-rust")));
        }
        // the host runs the Pen beside its own executable, and a built one may lie in the target folder
        let (built, host) = (env!("CARGO_BIN_EXE_goat2-host"), bin.join("goat2-host"));
        if std::fs::hard_link(built, &host).is_err() {
            copy_executable(Path::new(built), &host);
        }
        Self { root, home, bin }
    }

    fn path_var(&self) -> std::ffi::OsString {
        let old = std::env::var_os("PATH").unwrap_or_default();
        std::env::join_paths(std::iter::once(self.bin.clone()).chain(std::env::split_paths(&old)))
            .unwrap()
    }

    fn known_hosts(&self, name: &str) -> String {
        std::fs::read_to_string(self.home.join(".ssh").join(name).join("known_hosts")).unwrap()
    }

    /// Runs the real goat2-host on data, outside the testkit's protection, until its Pen started; the ssh folder
    /// variable that Pen was given ("unset" for none).
    fn pen_ssh_dir(&self, data: &Path, inherited: Option<(&str, &Path)>) -> String {
        std::fs::create_dir_all(data).unwrap();
        std::fs::set_permissions(data, std::fs::Permissions::from_mode(0o700)).unwrap();
        let proof = self.root.path().join("started");
        let _ = std::fs::remove_file(&proof);
        let mut cmd = Command::new(self.bin.join("goat2-host"));
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        for name in [
            "GOAT2_MANAGED_PEN",
            "GOAT2_PEN_SSH_DIR",
            "GOAT2_DEV_PEN_SSH_DIR",
        ] {
            cmd.env_remove(name);
        }
        cmd.args(["serve", "--port", "0", "--data-dir"])
            .arg(data)
            .env("HOME", &self.home)
            .env("PATH", self.path_var())
            .env("GOAT2_ENGINE", "fake")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some((name, dir)) = inherited {
            cmd.env(name, dir);
        }
        let _host = Host {
            child: cmd.spawn().unwrap(),
            data: data.to_path_buf(),
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        while !proof.is_file() {
            // discipline-allow: test-wall-clock bounds the wait for the fake child's proof, not a deadline under test
            assert!(Instant::now() < deadline, "the host never started its Pen");
            // discipline-allow: test-fixed-sleep bounded poll for the fake child's proof, never a fixed wait
            std::thread::sleep(Duration::from_millis(50));
        }
        std::fs::read_to_string(&proof).unwrap()
    }
}

/// Stops the host, and with it the Pen it started, also when a check fails.
struct Host {
    child: Child,
    data: PathBuf,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = goat2_host::server::request_stop(&self.data);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_host_on_a_scratch_data_folder_never_touches_the_owners_ssh_files() {
    let m = Machine::new();
    for (data, pen, var) in [
        ("scratch", "goat2-pen", "GOAT2_PEN_SSH_DIR"),
        ("dev/.goat2-dev", "goat2-dev-pen", "GOAT2_DEV_PEN_SSH_DIR"),
    ] {
        let data = m.root.path().join(data);
        let own = data.join("pen").join("ssh");
        assert_eq!(m.pen_ssh_dir(&data, None), own.display().to_string());
        assert_eq!(m.known_hosts(pen), LIVE);
        assert!(own.join("known_hosts").is_file());
        // A value from the person's shell can name their real folder: it never reaches such a Pen.
        let live = m.home.join(".ssh").join(pen);
        assert_eq!(
            m.pen_ssh_dir(&data, Some((var, &live))),
            own.display().to_string()
        );
        assert_eq!(m.known_hosts(pen), LIVE);
    }
}

#[test]
fn the_default_data_folders_keep_the_users_ssh_files() {
    let m = Machine::new();
    for (folder, pen) in [(".goat2", "goat2-pen"), (".goat2-dev", "goat2-dev-pen")] {
        assert_eq!(m.pen_ssh_dir(&m.home.join(folder), None), "unset");
        assert_eq!(m.known_hosts(pen), "the test node\n");
    }
    // The same folder through a symlink is still the default one.
    let m = Machine::new();
    let real = m.root.path().join("disk").join("goat2");
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, m.home.join(".goat2")).unwrap();
    assert_eq!(m.pen_ssh_dir(&real, None), "unset");
}

/// The testkit turns the managed Pen off before main, so a goat2-pen on PATH is never a test host's. This test runs
/// itself again with one there.
#[test]
fn a_test_host_never_starts_the_machines_own_pen() {
    const PROBE: &str = "GOAT2_TEST_MANAGED_PEN_PROBE";
    if std::env::var_os(PROBE).is_some() {
        for data in ["data", ".goat2-dev"] {
            let dir = private_tempdir();
            assert!(goat2_host::pen_service::supervisor_config(&dir.path().join(data)).is_none());
        }
        return;
    }
    let m = Machine::new();
    let out = Command::new(test_self_exe())
        .args(["--exact", "a_test_host_never_starts_the_machines_own_pen"])
        .env(PROBE, "1")
        .env("PATH", m.path_var())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}
