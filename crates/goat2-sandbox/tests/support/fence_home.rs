//! A home folder with GOAT's data in it, for tests that start the real launcher.
//!
//! Not every test file that shares this module uses all of it.
#![allow(dead_code)]

use std::io::{self, Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use goat2_sandbox::{
    FenceDataDir, FenceInputs, InstallInputs, VaultFencePolicy, install_paths,
    prepare_terminal_folders,
};

pub struct Fixture {
    _dir: tempfile::TempDir,
    pub home: PathBuf,
    pub data: PathBuf,
    /// Holds the launcher these tests start.
    pub install: PathBuf,
    /// The data folders as a host that starts now records them.
    pub recorded: Vec<FenceDataDir>,
}

pub fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

impl Fixture {
    pub fn new() -> Self {
        Self::with(|_| {})
    }

    /// `prepare` gets the empty home folder.
    pub fn with(prepare: impl FnOnce(&Path)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        // Not canonical on purpose: /var is a link to /private/var, and both names must be covered.
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        prepare(&home);
        let data = home.join(".goat2");
        let install = home.join("apps/goat/versions/1");
        std::fs::create_dir_all(&install).unwrap();
        let copied = Command::new("/bin/cp")
            .arg(env!("CARGO_BIN_EXE_goat2-sandbox-exec"))
            .arg(install.join("goat2-sandbox-exec"))
            .status();
        assert!(copied.unwrap().success());
        write(&install.join("goat2-host"), "program");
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
        for file in [
            "worktrees/w1/file",
            "threads/t1/goat.jsonl",
            "threads/t1/artifacts/file",
            "threads/t2/file",
        ] {
            write(&data.join(file), "shown");
        }
        Self {
            recorded: FenceDataDir::record_all(&data, Some(&home)).unwrap(),
            install,
            _dir: dir,
            home,
            data,
        }
    }

    pub fn policy(&self, host_ports: &[u16]) -> VaultFencePolicy {
        let host_program = self.install.join("goat2-host");
        let installed = InstallInputs {
            host_program: &host_program,
            launcher: &self.install.join("goat2-sandbox-exec"),
            links: &[],
            files: &[],
        };
        VaultFencePolicy::for_host(&FenceInputs {
            data_dirs: &self.recorded,
            install_paths: &install_paths(&installed, Some(&self.home)).unwrap(),
            host_program: &host_program,
            terminal_folders: &prepare_terminal_folders(&self.home, None, None).unwrap(),
            home: Some(&self.home),
            runtime_dir: None,
            state_home: None,
            session_bus_address: None,
            host_ports,
            thread_dir: Some(&self.data.join("threads/t1")),
            session_dirs: &[],
            session_read_only_dirs: &[],
            extra_hidden_sockets: &[],
            hidden_prefixes: &[],
            workspaces: &[],
            zdotdir: None,
            settings_paths: &Vec::from_iter(goat2_sandbox::system_tool_paths()),
            tmux_tmpdir: None,
            display: None,
            wayland_display: None,
        })
        .unwrap()
    }

    /// Run a shell script behind the fence. Fails when the program was not started.
    pub fn run(&self, policy: &VaultFencePolicy, script: &str) -> Output {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&serde_json::to_vec(policy).unwrap())
            .unwrap();
        file.rewind().unwrap();
        let (mut status, status_write) = io::pipe().unwrap();
        let (policy_fd, status_fd) = (file.as_raw_fd(), status_write.as_raw_fd());
        let mut command = Command::new(self.install.join("goat2-sandbox-exec"));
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

    /// The launcher as a host starts it for an agent: the policy comes first on standard input.
    pub fn agent_stdio(&self, program: &[&str]) -> Command {
        let mut command = Command::new(self.install.join("goat2-sandbox-exec"));
        command
            .args(["--vault-fence", "--agent-stdio", "--"])
            .args(program)
            .current_dir(&self.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// Behind the fence, none of these shell lines may succeed.
    pub fn all_fail(&self, attacks: &[String]) {
        let ran = self.run(&self.policy(&[1]), &numbered(attacks));
        let said = String::from_utf8_lossy(&ran.stdout);
        assert_eq!(said, "end\n", "{attacks:#?}");
    }
}

/// A script that prints the number of each line that succeeds.
pub fn numbered(lines: &[String]) -> String {
    let mut script = String::new();
    for (i, line) in lines.iter().enumerate() {
        script.push_str(&format!("( {line} ) >/dev/null 2>&1 && echo {i}\n"));
    }
    script + "echo end\n"
}

pub fn unfenced(script: &str) -> String {
    let output = Command::new("/bin/sh").args(["-c", script]).output();
    String::from_utf8(output.unwrap().stdout).unwrap()
}
