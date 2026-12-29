//! Provider sign-in for ACP registry agents, ported from GOAT v1 (goat-si/goat 916b5ccc1b2):
//! - `packages/provider-acp-registry/src/server/auth.ts`: method discovery on `initialize`
//!   (:135-187), sign-in on a fresh agent process (:234-335: `authenticate` for agent methods,
//!   never for env_var ones, then a session check), URL sign-in as a browser interaction with
//!   consent (:251-276), sign-out (:336-363) and failure details (:32-40).
//! - `packages/provider-core/src/server/providerAuthFlow.ts`: the flow rules (a new flow id per
//!   start, `starting` -> `waiting` -> `verifying` -> `succeeded`/`failed`/`cancelled`, a
//!   five-minute expiry, the user-facing messages, refusals of stale flows and interactions).
//!
//! GOAT 2 differences (lane P2-B fix round, owner wire): an env_var method asks for its variables
//! in a `credentials` interaction (v1 asked the person to set them in provider settings,
//! driverSnapshots.ts:165); the values reach the agent only through its environment and the host
//! stores them as the instance's environment variables, where v1 keeps them. On Unix, `terminal`
//! auth methods run in a pseudo-terminal (`openpty`, modeled on `goat2-engine-claude/src/auth.rs`
//! and v1 `providerLoginTerminal.ts`), surfacing live output and any login URL and then opening a
//! fresh ACP session to verify the persisted credentials. On non-Unix platforms without a login
//! terminal, terminal methods are omitted as v1 does without a PTY (auth.ts:168).
//!
//! GOAT 2 additions (P2-B sign-in fix round, from P2-M's check with real agents): a failed ACP
//! request's detail carries the agent's `error.data` text after its message (Qwen Code answers
//! "Internal error" with the reason in `data.details`), and a sign-in link the agent prints on
//! stderr while `authenticate` runs (Cline's device-code login sends no elicitation) becomes the
//! flow's `authorizationUrl`, with the device code in its message. v1 auth.ts handles neither.

use std::time::Duration;

mod flow;
mod operations;
#[cfg(windows)]
mod pty_windows;
mod redaction;
mod run;
#[cfg(any(unix, windows))]
mod terminal;
#[cfg(test)]
mod tests;

pub use flow::{FlowHandle, SignInFlows};
pub use operations::{
    credential_names, discover_methods, provider_auth_methods, run_on_agent,
    settable_credential_name, sign_in, sign_out,
};
pub use redaction::{MIN_REDACTED_CHARS, error_text, failure_detail};
pub(crate) use redaction::{device_code, stderr_sign_in_url};
pub use run::{SignInAction, SignInOutcome, SignInRun};

#[cfg(windows)]
use pty_windows as pty;

/// v1 providerAuthFlow.ts:80 `timeoutMs` default.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(300);
/// v1 auth.ts:182-186: method discovery (v1 30 s). Shorter here so it ends, with v1's message,
/// before the GOAT 2 host's 30 s bound on a provider status check (`providers::PROBE_DEADLINE`)
/// that lists the methods of an idle sign-in.
pub const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(25);
/// v1 auth.ts:355-359: sign-out (v1 60 s). Shorter here so it ends, with v1's message, before the
/// GOAT 2 host's 30 s bound on a driver call a command waits on (`providers::DRIVER_CALL_DEADLINE`),
/// leaving time to forget the sign-in afterwards.
pub const SIGN_OUT_TIMEOUT: Duration = Duration::from_secs(25);

const NOT_ACTIVE: &str = "This sign-in is no longer active in this client.";
const INTERACTION_GONE: &str = "This sign-in interaction is no longer available.";
const RESPONSE_IN_PROGRESS: &str = "A sign-in response is already in progress.";
const ENTER_VALUES: &str = "Enter a value for every field.";
const STARTING: &str = "Starting sign-in.";
const WAITING: &str = "Complete sign-in to continue.";
const VERIFYING: &str = "Checking provider sign-in.";
const SUCCEEDED: &str = "Sign-in complete.";
const CANCELLED: &str = "Sign-in cancelled.";
const EXPIRED: &str = "Sign-in expired. Start again.";
const START_FAILED: &str = "Could not start the selected ACP agent.";
const UNSETTABLE_NAME: &str =
    "This sign-in method asks for an environment variable GOAT 2 cannot set.";

// Kept in `sign_in.rs` so `crates/goat2-host/tests/vault_fence_starts.rs` (`Asks`, 1 `Command::new`)
// and `scripts/lib/ratchet-source.ts` (`PRE_EXEC_ALLOWLIST`, 1 `pre_exec`) continue to match this
// exact file path without modifying sibling allowlists.
#[cfg(unix)]
mod pty {
    //! A pseudo-terminal running one ACP login command as its own session leader (so kill reaches
    //! everything it started), modeled on `goat2-engine-claude/src/auth.rs` and v1
    //! `providerLoginTerminal.ts`.

    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::process::{Launch, resolve_program};

    pub struct Terminal {
        master: Arc<File>,
        child: Mutex<Child>,
        pid: i32,
        cancelled: AtomicBool,
        reaped: Arc<Mutex<bool>>,
    }

    pub struct Reader(Arc<File>);

    impl Reader {
        pub fn read(&self, buffer: &mut [u8]) -> std::io::Result<usize> {
            (&*self.0).read(buffer)
        }
    }

    impl Terminal {
        pub fn spawn(launch: &Launch) -> std::io::Result<Self> {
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
            // sign-in terminal in between.
            let (master, slave) = goat2_engine_api::spawn_guard::create_locked(|| {
                // SAFETY: out-pointers to stack locals; raw mut pointer coerces to macOS `*mut` and
                // Linux `*const` alike without tripping clippy.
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
                // SAFETY: openpty returned two newly opened descriptors owned exclusively here.
                let pair = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
                for fd in [pair.0.as_raw_fd(), pair.1.as_raw_fd()] {
                    // SAFETY: fcntl on an owned descriptor.
                    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(pair)
            })?;
            // Turn off terminal echo so user-typed secrets are not echoed back by the kernel PTY;
            // only what the CLI prints itself appears in output.
            // SAFETY: termios read/write on an owned descriptor.
            unsafe {
                let mut termios: libc::termios = std::mem::zeroed();
                if libc::tcgetattr(slave.as_raw_fd(), &mut termios) == 0 {
                    termios.c_lflag &= !(libc::ECHO | libc::ECHONL);
                    libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, &termios);
                }
            }
            goat2_engine_api::vault_fence::refuse_unasked()?;
            let child_env = launch.child_environment();
            let path_val = child_env
                .iter()
                .rev()
                .find(|(k, _)| k == "PATH")
                .map(|(_, v)| std::ffi::OsStr::new(v.as_str()));
            let resolved = resolve_program(&launch.program, path_val, launch.cwd.as_deref())?;
            let (args, _) = goat2_engine_api::node_inspector::strip_inspector_args(
                resolved.as_os_str(),
                &launch.args,
                &launch.env_set,
                false,
                launch.cwd.as_deref(),
            );
            let mut command = Command::new(resolved);
            command.args(args);
            command.env_clear();
            for (k, v) in child_env {
                command.env(k, v);
            }
            command.env("TERM", "xterm-256color");
            goat2_engine_api::node_inspector::remove_inspector_node_options(&mut command, false);
            if let Some(cwd) = &launch.cwd {
                command.current_dir(cwd);
            }
            command
                .stdin(Stdio::from(slave.try_clone()?))
                .stdout(Stdio::from(slave.try_clone()?))
                .stderr(Stdio::from(slave));
            // Kept as a pre_exec hook (allowlisted, scripts/lib/ratchet-source.ts): a sign-in CLI needs the terminal as its
            // controlling terminal, which takes setsid + TIOCSCTTY in the child, and std has no spawn option for either.
            // The hook makes std fork, and on macOS a fork while another host thread is inside a libSystem initializer can
            // kill the child before exec (goat2-engine-acp `process.rs`). Accepted: this runs only when a person signs in
            // to an ACP agent, and a killed child shows as a failed sign-in they can retry.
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
            drop(command);
            let pid = child.id() as i32;
            Ok(Self {
                master: Arc::new(File::from(master)),
                child: Mutex::new(child),
                pid,
                cancelled: AtomicBool::new(false),
                reaped: Arc::new(Mutex::new(false)),
            })
        }

        pub fn reader(&self) -> Reader {
            Reader(Arc::clone(&self.master))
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

        pub fn try_wait(&self) -> Option<Option<i32>> {
            let mut child = self.child.lock().ok()?;
            let mut reaped = self.reaped.lock().ok()?;
            if *reaped || self.cancelled.load(Ordering::SeqCst) {
                return None;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    *reaped = true;
                    Some(status.code())
                }
                Ok(None) => None,
                Err(_) => {
                    *reaped = true;
                    Some(None)
                }
            }
        }

        pub fn kill(&self) {
            self.cancelled.store(true, Ordering::SeqCst);
            let reaped = self.reaped.lock().unwrap_or_else(|e| e.into_inner());
            if *reaped {
                return;
            }
            // SAFETY: leader is unreaped (protected by `reaped` lock), so PGID `self.pid`
            // belongs to this terminal process group.
            unsafe {
                libc::kill(-self.pid, libc::SIGTERM);
            }
            drop(reaped);
            let pid = self.pid;
            let reaped = Arc::clone(&self.reaped);
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(2));
                let reaped = reaped.lock().unwrap_or_else(|e| e.into_inner());
                if *reaped {
                    return;
                }
                // SAFETY: child not yet reaped (protected by `reaped` lock) so PGID cannot be reused.
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            });
        }
    }

    impl Drop for Terminal {
        fn drop(&mut self) {
            if let Ok(mut child) = self.child.lock() {
                let mut reaped = self.reaped.lock().unwrap_or_else(|e| e.into_inner());
                if !*reaped {
                    // SAFETY: leader is unreaped so its PID/PGID cannot be reused; kill the
                    // entire process group unconditionally before waiting so grandchildren
                    // trapping SIGTERM or outliving the leader cannot survive and leak the
                    // blocking PTY reader thread.
                    unsafe {
                        libc::kill(-self.pid, libc::SIGKILL);
                    }
                    let _ = child.wait();
                    *reaped = true;
                }
            }
        }
    }
}
