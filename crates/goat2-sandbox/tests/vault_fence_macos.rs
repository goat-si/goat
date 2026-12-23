//! The Vault fence on a real Mac: the profile text is tested everywhere, but only macOS can load it.
//!
//! Everything lives in a temporary home folder. The Keychain is only asked for its list of keychains, and the same
//! question without the fence must work, so a refusal means something.
#![cfg(target_os = "macos")]

use std::io::{self, Read, Seek, Write};
use std::net::TcpListener;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use goat2_sandbox::{FenceInputs, VaultFencePolicy};

struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // Not canonical on purpose: /var is a link to /private/var, and both names must be covered.
        let home = dir.path().join("home");
        let data = home.join(".goat2");
        for file in [
            "secrets/a.bin",
            "settings.json",
            "host.json",
            "statev2.sqlite",
            "claude-home/.credentials.json",
            "added-later/x",
        ] {
            write(&data.join(file), "canary");
        }
        for file in ["worktrees/w1/file", "threads/t1/file", "threads/t2/file"] {
            write(&data.join(file), "shown");
        }
        Self {
            _dir: dir,
            home,
            data,
        }
    }

    fn policy(&self, port: u16) -> VaultFencePolicy {
        VaultFencePolicy::for_host(&FenceInputs {
            data_dir: &self.data,
            home: Some(&self.home),
            runtime_dir: None,
            state_home: None,
            session_bus_address: None,
            host_port: Some(port),
            session_dirs: &[self.data.join("threads/t1")],
            session_read_only_dirs: &[],
            extra_hidden_sockets: &[],
        })
        .unwrap()
    }

    /// Run a shell script behind the fence. Fails when the program was not started.
    fn run(&self, policy: &VaultFencePolicy, script: &str) -> Output {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&serde_json::to_vec(policy).unwrap())
            .unwrap();
        file.rewind().unwrap();
        let (mut status, status_write) = io::pipe().unwrap();
        let (policy_fd, status_fd) = (file.as_raw_fd(), status_write.as_raw_fd());
        let mut command = Command::new(env!("CARGO_BIN_EXE_goat2-sandbox-exec"));
        command
            .args(["--vault-fence", "--policy-fd", "3", "--status-fd", "4"])
            .args(["--", "/bin/sh", "-c", script])
            .current_dir(self.data.join("worktrees/w1"))
            .stdin(Stdio::null());
        // SAFETY: only fcntl and dup2 on descriptors that stay open until after the spawn.
        unsafe {
            command.pre_exec(move || {
                // Out of the way first, so no target number is still in use as a source.
                let policy = libc::fcntl(policy_fd, libc::F_DUPFD_CLOEXEC, 50);
                let status = libc::fcntl(status_fd, libc::F_DUPFD_CLOEXEC, 50);
                if policy < 0
                    || status < 0
                    || libc::dup2(policy, 3) < 0
                    || libc::dup2(status, 4) < 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let output = command.output().unwrap();
        drop(status_write);
        let mut said = String::new();
        status.read_to_string(&mut said).unwrap();
        assert_eq!(
            said,
            "exec\n",
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }
}

/// A script that prints the number of each line that succeeds.
fn numbered(lines: &[String]) -> String {
    let mut script = String::new();
    for (i, line) in lines.iter().enumerate() {
        script.push_str(&format!("( {line} ) >/dev/null 2>&1 && echo {i}\n"));
    }
    script + "echo end\n"
}

fn unfenced(script: &str) -> String {
    let output = Command::new("/bin/sh").args(["-c", script]).output();
    String::from_utf8(output.unwrap().stdout).unwrap()
}

#[test]
fn hidden_files_are_gone_and_the_rest_works_as_before() {
    let fixture = Fixture::new();
    let policy = fixture.policy(1);
    let real = std::fs::canonicalize(&fixture.data).unwrap();
    let mut attacks = Vec::new();
    for data in [fixture.data.display(), real.display()] {
        for file in [
            "settings.json",
            "host.json",
            "statev2.sqlite",
            "secrets/a.bin",
            "claude-home/.credentials.json",
            "added-later/x",
        ] {
            attacks.push(format!("cat {data}/{file}"));
        }
        attacks.push(format!(
            "ln {data}/settings.json {data}/worktrees/w1/linked"
        ));
        attacks.push(format!(
            "cp -c {data}/settings.json {data}/worktrees/w1/cloned"
        ));
        attacks.push(format!("echo x > {data}/new"));
        attacks.push(format!("mv {data} {data}-moved"));
    }
    attacks.push("cat ../../settings.json".to_owned());
    attacks.push("echo x > ../../threads/t2/file".to_owned());
    let ran = fixture.run(&policy, &numbered(&attacks));
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        "end\n",
        "{attacks:#?}"
    );

    let work = "cat file ../../threads/t1/file ../../threads/t2/file && echo new > made && echo new > ../../threads/t1/made";
    let ran = fixture.run(&policy, work);
    let stderr = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        "shownshownshown",
        "{stderr}"
    );
    for made in ["worktrees/w1/made", "threads/t1/made"] {
        assert_eq!(
            std::fs::read_to_string(fixture.data.join(made)).unwrap(),
            "new\n"
        );
    }
    // As the host saves its settings: a new file under the same name.
    let new = fixture.home.join("new");
    write(&new, "canary two");
    std::fs::rename(&new, fixture.data.join("settings.json")).unwrap();
    let ran = fixture.run(&policy, "cat ../../settings.json 2>/dev/null; echo end");
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "end\n");
}

#[test]
fn only_the_host_port_is_closed() {
    let host = TcpListener::bind("127.0.0.1:0").unwrap();
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let ports = [&host, &other].map(|listener| listener.local_addr().unwrap().port());
    let script = numbered(&ports.map(|port| format!("/usr/bin/nc -z -w 5 127.0.0.1 {port}")));
    assert_eq!(unfenced(&script), "0\n1\nend\n");
    let fixture = Fixture::new();
    let ran = fixture.run(&fixture.policy(ports[0]), &script);
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "1\nend\n");
}

#[test]
fn the_keychain_does_not_answer() {
    // "show-keychain-info" has to ask the Keychain service. It prints settings and no items.
    let script = numbered(&["/usr/bin/security show-keychain-info".to_owned()]);
    if unfenced(&script) != "0\nend\n" {
        panic!(
            "the login keychain is locked or missing here, so this test says nothing. Unlock it and run again"
        );
    }
    let fixture = Fixture::new();
    let ran = fixture.run(&fixture.policy(1), &script);
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "end\n");
}
