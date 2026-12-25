//! A pseudo-terminal running one CLI command as its own session leader (so a kill reaches
//! everything it started), with the driver's environment rules.
#![cfg(unix)]

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::launch::LaunchOptions;

pub struct Terminal {
    master: Arc<File>,
    child: Mutex<Child>,
    pid: i32,
    /// The command was reaped: its process group id may belong to someone else now.
    reaped: Arc<AtomicBool>,
}

pub struct Reader(Arc<File>);

impl Reader {
    /// Blocking read; 0 or an error once the command and everything holding the terminal
    /// have exited.
    pub fn read(&self, buffer: &mut [u8]) -> std::io::Result<usize> {
        (&*self.0).read(buffer)
    }
}

impl Terminal {
    pub fn spawn(
        launch: &LaunchOptions,
        args: &[&str],
        extra_env: &[(&str, String)],
    ) -> std::io::Result<Self> {
        let mut master: libc::c_int = -1;
        let mut slave: libc::c_int = -1;
        let mut size = libc::winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // openpty never sets close-on-exec, so the pair is made and marked under the host's spawn
        // lock (goat2_engine_api::spawn_guard): no guarded spawn on another thread inherits the
        // login terminal in between.
        let (master, slave) = goat2_engine_api::spawn_guard::create_locked(|| {
            // SAFETY: out-pointers to locals; no name buffer or termios requested. The size goes
            // as a raw pointer: libc declares it `*mut` on macOS and `*const` on Linux, and `*mut`
            // coerces to both (a `&mut` would trip clippy's unnecessary_mut_passed on Linux).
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
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: openpty returned two open descriptors that nothing else owns.
            let pair = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
            for fd in [pair.0.as_raw_fd(), pair.1.as_raw_fd()] {
                // SAFETY: fcntl on an owned descriptor.
                if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(pair)
        })?;
        // What the person types is not echoed back by the terminal (a secret); the CLI shows
        // only what it prints itself.
        // SAFETY: termios read and write on an owned descriptor.
        unsafe {
            let mut termios: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(slave.as_raw_fd(), &mut termios) == 0 {
                termios.c_lflag &= !(libc::ECHO | libc::ECHONL);
                libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, &termios);
            }
        }
        let mut command = Command::new(&launch.binary);
        command.args(args);
        goat2_engine_api::process::scrub_host_runtime_env(&mut command);
        let (removed, set) = crate::probe::cli_env(launch);
        for name in removed {
            command.env_remove(name);
        }
        for (key, value) in set {
            command.env(key, value);
        }
        command.env("TERM", "xterm-256color");
        for (key, value) in extra_env {
            command.env(key, value);
        }
        goat2_engine_api::node_inspector::remove_inspector_node_options(&mut command, true);
        let mut command = crate::fence::open_blocking(launch, command)?;
        command
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        // Kept as a pre_exec hook (allowlisted, scripts/lib/ratchet-source.ts): a sign-in CLI needs the terminal as its
        // controlling terminal, which takes setsid + TIOCSCTTY in the child, and std has no spawn option for either.
        // The hook makes std fork, and on macOS a fork while another host thread is inside a libSystem initializer can
        // kill the child before exec (goat2-engine-acp `process.rs`). Accepted: this runs only when a person signs in
        // to Claude, and a killed child shows as a failed sign-in they can retry.
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        // Under the host's spawn lock (goat2_engine_api::spawn_guard); the pre_exec hook runs in the
        // forked child and never touches the lock.
        let child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())?;
        // The parent's copies of the terminal's other end close with `command`.
        drop(command);
        let pid = child.id() as i32;
        Ok(Self {
            master: Arc::new(File::from(master)),
            child: Mutex::new(child),
            pid,
            reaped: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn reader(&self) -> Reader {
        Reader(self.master.clone())
    }

    pub fn pid(&self) -> u32 {
        self.pid.max(0) as u32
    }

    pub fn write(&self, data: &[u8]) -> std::io::Result<()> {
        let mut master = &*self.master;
        master.write_all(data)?;
        master.flush()
    }

    pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
        let size = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: TIOCSWINSZ with a valid winsize on an owned descriptor.
        if unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ as _, &size) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// The exit code once the command exited (inner None when a signal ended it).
    pub fn try_wait(&self) -> Option<Option<i32>> {
        let mut child = self.child.lock().ok()?;
        match child.try_wait() {
            Ok(Some(status)) => {
                self.reaped.store(true, Ordering::SeqCst);
                Some(status.code())
            }
            Ok(None) => None,
            Err(_) => {
                self.reaped.store(true, Ordering::SeqCst);
                Some(None)
            }
        }
    }

    /// TERM, then KILL, to the command's whole session.
    pub fn kill(&self) {
        // Once reaped, the group id may name another process group: nothing is sent.
        if self.reaped.load(Ordering::SeqCst) {
            return;
        }
        // SAFETY: signals to the process group this terminal's command leads.
        unsafe {
            libc::kill(-self.pid, libc::SIGTERM);
        }
        let pid = self.pid;
        let reaped = self.reaped.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            if reaped.load(Ordering::SeqCst) {
                return;
            }
            // SAFETY: as above; the command has not been reaped, so the group is still its.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        });
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            if matches!(child.try_wait(), Ok(None)) {
                // SAFETY: as in `kill`.
                unsafe {
                    libc::kill(-self.pid, libc::SIGKILL);
                }
                let _ = child.wait();
            }
            // Reaped here or before: a delayed SIGKILL from `kill` must not reach a reused
            // process group id.
            self.reaped.store(true, Ordering::SeqCst);
        }
    }
}
