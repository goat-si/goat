//! P0 2026-12-22 (docs/design/devlog/2026-12-22-pen-ssh-config-isolation.md): a node on a temporary GOAT2_PEN_HOME
//! replaced the owner's ~/.ssh/goat2-pen/config and known_hosts and broke live SSH. The real binary on scratch homes,
//! as pen/internal/cli/sshisolation_test.go does for Go: only the default node and an explicit GOAT2_PEN_SSH_DIR change
//! a user's ssh files.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

const FILES: [(&str, &str); 3] = [
    ("config", "Host box\n"),
    ("goat2-pen/config", "# the owner's ssh config\n"),
    (
        "goat2-pen/known_hosts",
        "goat2-pen-cc-06 ssh-ed25519 AAAA\n",
    ),
];

/// A user's home with ssh files another node owns, and a folder of its own for the node under test.
struct Owner {
    home: tempfile::TempDir,
    other: tempfile::TempDir,
    at: SystemTime,
}

impl Owner {
    fn new() -> Owner {
        let dir = |prefix| {
            tempfile::Builder::new()
                .prefix(prefix)
                .tempdir_in("/tmp")
                .unwrap()
        };
        let o = Owner {
            home: dir("sshi-h-"),
            other: dir("sshi-o-"),
            at: SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
        };
        std::fs::create_dir_all(o.ssh().join("goat2-pen")).unwrap();
        for (name, body) in FILES {
            std::fs::write(o.ssh().join(name), body).unwrap();
            // An old time shows a rewrite with equal bytes too.
            std::fs::File::options()
                .write(true)
                .open(o.ssh().join(name))
                .unwrap()
                .set_modified(o.at)
                .unwrap();
        }
        o
    }

    fn ssh(&self) -> PathBuf {
        self.home.path().join(".ssh")
    }

    fn pen(&self, state: &Path, ssh_dir: Option<&Path>, args: &[&str]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_goat2-pen-rust"));
        c.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.home.path())
            .env("GOAT2_PEN_HOME", state)
            .env("GOAT2_PEN_HOSTKEYS", "none")
            .env("GOAT2_PEN_SSH_USER", "none")
            .env("GOAT2_PEN_RELAY_RECOVERY", "off")
            .env("GOAT2_PEN_DIRECT", "off")
            .args(args);
        if let Some(d) = ssh_dir {
            c.env("GOAT2_PEN_SSH_DIR", d);
        }
        c.output().unwrap()
    }

    /// Runs a daemon on state until it is ready (up returns then, its first view written), then stops it.
    fn up_and_down(&self, state: &Path, ssh_dir: Option<&Path>) {
        let up = self.pen(state, ssh_dir, &["up", "--no-service"]);
        let down = self.pen(state, ssh_dir, &["down"]);
        for out in [up, down] {
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    fn untouched(&self) {
        for (name, body) in FILES {
            let p = self.ssh().join(name);
            assert_eq!(std::fs::read_to_string(&p).unwrap(), body, "{name}");
            assert_eq!(
                std::fs::metadata(&p).unwrap().modified().unwrap(),
                self.at,
                "{name} was replaced"
            );
        }
        let count = |d: PathBuf| std::fs::read_dir(d).unwrap().count();
        assert_eq!(
            (count(self.ssh()), count(self.ssh().join("goat2-pen"))),
            (2, 2)
        );
    }
}

#[test]
fn a_node_on_a_temporary_home_never_touches_the_owners_ssh_files() {
    let o = Owner::new();
    let state = o.other.path().join("pen");
    o.up_and_down(&state, None);
    o.untouched();
    assert!(state.join("ssh").join("known_hosts").is_file());
}

#[test]
fn an_explicit_ssh_dir_still_wins() {
    let o = Owner::new();
    let (state, ssh) = (o.other.path().join("pen"), o.other.path().join("s"));
    o.up_and_down(&state, Some(&ssh));
    assert!(ssh.join("known_hosts").is_file());
    let out = o.pen(&state, Some(&ssh), &["ssh-config", "--install"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(ssh.join("goat2-pen").join("config").is_file());
    o.untouched();
}

#[test]
fn the_default_node_named_explicitly_keeps_the_users_ssh_files_current() {
    let o = Owner::new();
    let state = o.home.path().join(".goat2").join("pen");
    o.up_and_down(&state, None);
    let own = o.ssh().join("goat2-pen");
    assert_eq!(
        std::fs::read_to_string(own.join("known_hosts")).unwrap(),
        ""
    );
    assert!(
        std::fs::read_to_string(own.join("config"))
            .unwrap()
            .contains("Host goat2-pen-")
    );
    assert!(!state.join("ssh").exists());
}

#[test]
fn ssh_config_from_a_temporary_home_refuses_to_change_the_owners_files() {
    let o = Owner::new();
    let state = o.other.path().join("pen");
    for flag in ["--write", "--install", "--uninstall"] {
        let out = o.pen(&state, None, &["ssh-config", flag]);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(out.status.code(), Some(1), "{flag}: {err}");
        assert_eq!(
            err,
            format!(
                "pen: {} is in a temporary folder, so its ssh config never replaces or removes the one in {}; set GOAT2_PEN_SSH_DIR to a folder for it\n",
                state.display(),
                o.ssh().display()
            )
        );
        o.untouched();
        assert!(!state.exists(), "{flag} made the Pen home");
    }
    let out = o.pen(&state, None, &["ssh-config"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Host goat2-pen-*"));
    o.untouched();
}
