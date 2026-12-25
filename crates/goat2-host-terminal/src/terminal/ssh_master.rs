//! Terminal-side owner of the shared SSH mux in `goat2-mesh`.
//!
//! This module reserves control sockets and, when asked, starts `ssh` with the mux argv.
//! It does not build a shell command. Host preparation stays on its own non-shared ssh.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use goat2_engine_api::process::scrub_inherited_env_for_child_tool;
use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
use goat2_mesh::ssh_mux::{MuxError, MuxTarget, SshMux, master_args};

/// The process-side view of [`SshMux`].
pub struct SharedSshMux {
    inner: SshMux,
}

impl SharedSshMux {
    pub fn open(root: &Path) -> Result<Self, MuxError> {
        Ok(Self {
            inner: SshMux::open(root)?,
        })
    }

    pub fn acquire(
        &mut self,
        target: &MuxTarget,
        alive: impl Fn(&Path) -> bool,
    ) -> Result<PathBuf, MuxError> {
        self.inner.acquire(target, alive)
    }

    pub fn args(&self, socket: &Path, target: &MuxTarget) -> Vec<String> {
        master_args(socket, target)
    }

    pub fn release(&mut self, target: &MuxTarget) -> Result<(), MuxError> {
        self.inner.release(target)
    }

    pub fn cancel(&mut self) -> Result<(), MuxError> {
        self.inner.cancel()
    }

    pub fn cleanup(&mut self) -> Result<(), MuxError> {
        self.inner.cleanup()
    }
}

/// Start `program` with `args` after scrubbing host identity from the child environment.
pub fn spawn_master(program: &Path, args: &[String]) -> io::Result<std::process::Child> {
    let mut cmd = Command::new(goat2_engine_api::vault_fence::program::unchangeable(
        program,
    )?);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    NoConsoleWindow::no_console_window(&mut cmd);
    scrub_inherited_env_for_child_tool(&mut cmd);
    spawn_locked(|| cmd.spawn())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_terminal_mux_uses_the_mesh_argv_and_cleans_its_own_socket() {
        let dir = tempfile::tempdir().unwrap();
        let mut mux = SharedSshMux::open(dir.path()).unwrap();
        let target = MuxTarget::parse("goat", "example.com", 22).unwrap();
        let socket = mux.acquire(&target, |_| false).unwrap();
        let args = mux.args(&socket, &target);
        assert!(args.iter().any(|arg| arg == "BatchMode=yes"));
        assert!(args.iter().any(|arg| arg == "--"));
        assert_eq!(args.last().map(String::as_str), Some("goat@example.com"));
        mux.cleanup().unwrap();
        assert!(
            mux.acquire(
                &MuxTarget::parse("goat", "other.example", 22).unwrap(),
                |_| false
            )
            .is_ok()
        );
    }

    #[test]
    fn spawn_master_fails_closed_when_the_program_is_missing() {
        let error = spawn_master(Path::new("/no/such/goat2-ssh"), &["-N".to_owned()]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
