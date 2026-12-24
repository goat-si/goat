//! A pseudo-terminal for claude --cloud, which starts a session only in an interactive terminal.
//!
//! It is not the program's controlling terminal: that would need a hook that makes std fork, and the program only checks
//! that its input and output are a terminal. So closing it sends no hangup, and the program's group is killed at the end.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use goat2_engine_api::owned_groups::{self, OwnedGroup};
use goat2_engine_api::process::GroupGuard;
use goat2_engine_api::spawn_guard::create_locked;
use tokio::process::Child;
use tokio::sync::mpsc;

use crate::drivers::codex::cli;

/// Wide, so an address is not broken into two lines.
const COLUMNS: u16 = 1000;
const ROWS: u16 = 60;

pub(super) struct Terminal {
    master: Arc<File>,
    output: mpsc::Receiver<Vec<u8>>,
    child: Child,
    group: GroupGuard,
    _recorded: Option<OwnedGroup>,
}

/// Both ends of a new terminal, closed in every program this process starts.
fn open() -> io::Result<(OwnedFd, OwnedFd)> {
    let (mut master, mut slave): (libc::c_int, libc::c_int) = (-1, -1);
    let mut size = libc::winsize {
        ws_row: ROWS,
        ws_col: COLUMNS,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    create_locked(|| {
        // SAFETY: out-pointers to locals. No name buffer or terminal settings are asked for.
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut size,
            )
        };
        if opened != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openpty returned two open descriptors that nothing else owns.
        let pair = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        for fd in [pair.0.as_raw_fd(), pair.1.as_raw_fd()] {
            // SAFETY: fcntl on an owned descriptor.
            if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(pair)
    })
}

impl Terminal {
    pub(super) fn start(mut command: Command) -> io::Result<Self> {
        let (master, slave) = open()?;
        command
            .env("TERM", "xterm-256color")
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        // This process's copies of the program's end close with the command inside.
        let child = cli::spawn(command)?;
        let group = GroupGuard::new(child.id());
        let recorded = owned_groups::register_child(&child)
            .map_err(|why| io::Error::other(why.to_string()))?;
        let master = Arc::new(File::from(master));
        let (send, output) = mpsc::channel(64);
        let from = Arc::clone(&master);
        // A blocking read of its own: it ends when the program's group is gone and its end of the terminal is closed.
        std::thread::Builder::new()
            .name("claude-cloud-terminal".into())
            .spawn(move || {
                let mut buffer = [0; 8192];
                while let Ok(count @ 1..) = (&*from).read(&mut buffer) {
                    if send.blocking_send(buffer[..count].to_vec()).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            master,
            output,
            child,
            group,
            _recorded: recorded,
        })
    }

    /// The next part of what the program showed. None once it is gone.
    pub(super) async fn next(&mut self) -> Option<Vec<u8>> {
        self.output.recv().await
    }

    /// Presses keys.
    pub(super) fn press(&self, keys: &[u8]) -> io::Result<()> {
        (&*self.master).write_all(keys)
    }

    /// Ends the program and everything it started, and waits for it.
    pub(super) async fn end(mut self) {
        self.group.kill_now();
        let _ = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await;
    }
}
