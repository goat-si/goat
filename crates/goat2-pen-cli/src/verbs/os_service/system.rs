//! The real machine behind [Sys]: service manager commands with Go's bound and output, the control socket through the
//! implementation check, the clock, and the user's ids.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use goat2_engine_api::spawn_guard::{NoConsoleWindow as _, spawn_locked};
use goat2_pen_store::Home;

use super::{Answer, COMMAND_TIMEOUT, Mode, Os, Sys};
use crate::verbs::common::{DialAnswer, dial_answer, dial_checked, dial_to_stop};

/// `userRuntimeRoot`.
const USER_RUNTIME_ROOT: &str = "/run/user";

/// This machine.
pub(in crate::verbs) struct System {
    uid: OnceLock<Result<String, String>>,
}

impl System {
    pub(in crate::verbs) fn new() -> System {
        System {
            uid: OnceLock::new(),
        }
    }

    /// The folder `systemctl --user` needs in XDG_RUNTIME_DIR when the session does not say (Go's withUserBus).
    fn user_bus(&self) -> Option<PathBuf> {
        let uid = self.uid().ok()?;
        user_bus_dir(
            std::env::var("XDG_RUNTIME_DIR").ok().as_deref(),
            Path::new(USER_RUNTIME_ROOT),
            &uid,
        )
    }

    /// Runs `name args`, ended after [COMMAND_TIMEOUT]: (success, stdout, the failure's text).
    fn exec(&self, name: &str, args: &[&str]) -> Result<Vec<u8>, String> {
        let shown = format!("{name} {}", args.join(" "));
        let mut cmd = Command::new(name);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .no_console_window();
        if matches!(name, "systemctl" | "loginctl")
            && let Some(dir) = self.user_bus()
        {
            cmd.env("XDG_RUNTIME_DIR", dir);
        }
        let mut child = spawn_locked(|| cmd.spawn()).map_err(|e| format!("{shown}: {e}"))?;
        let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut b = Vec::new();
                if let Some(mut p) = pipe {
                    let _ = p.read_to_end(&mut b);
                }
                let _ = tx.send(b);
            });
            rx
        };
        let out = read(child.stdout.take().map(|p| Box::new(p) as _));
        let err = read(child.stderr.take().map(|p| Box::new(p) as _));
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{shown}: no answer within 15s"));
                }
                Err(e) => return Err(format!("{shown}: {e}")),
            }
        };
        // Go's WaitDelay: a grandchild holding the pipes open does not keep this command waiting
        let grace = Duration::from_secs(1);
        let stdout = out.recv_timeout(grace).unwrap_or_default();
        let stderr = err.recv_timeout(grace).unwrap_or_default();
        if status.success() {
            return Ok(stdout);
        }
        let why = status.code().map_or_else(
            || "signal: killed".to_owned(),
            |c| format!("exit status {c}"),
        );
        let mut both = stdout;
        both.extend_from_slice(&stderr);
        Err(format!(
            "{shown}: {why}: {}",
            String::from_utf8_lossy(&both).trim()
        ))
    }
}

/// Go's `withUserBus` decision: none when XDG_RUNTIME_DIR is set, else `<root>/<uid>` when its `bus` exists.
pub(super) fn user_bus_dir(xdg: Option<&str>, root: &Path, uid: &str) -> Option<PathBuf> {
    if xdg.is_some_and(|x| !x.is_empty()) {
        return None;
    }
    let dir = root.join(uid);
    dir.join("bus").exists().then_some(dir)
}

pub(super) use goat2_pen_node::dashboard::sshconfig::exe_path;

/// Whether `name` is an executable file in PATH (Go's exec.LookPath for launchctl).
fn in_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| {
        goat2_engine_api::path_env::split_paths(&p).any(|d| d.join(name).is_file())
    })
}

impl Sys for System {
    fn os(&self) -> Os {
        Os::this()
    }
    fn user_home(&self) -> Option<PathBuf> {
        goat2_pen_store::dirs::user_home()
    }
    fn env(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
    fn exe(&self) -> Result<PathBuf, String> {
        exe_path()
    }
    fn uid(&self) -> Result<String, String> {
        self.uid
            .get_or_init(|| {
                let out = self.exec("id", &["-u"])?;
                let uid = String::from_utf8_lossy(&out).trim().to_owned();
                if uid.is_empty() || !uid.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(format!("id -u printed {uid:?}"));
                }
                Ok(uid)
            })
            .clone()
    }
    fn account(&self) -> Result<String, String> {
        let out = self.exec("whoami", &[])?;
        let account = String::from_utf8_lossy(&out).trim().to_owned();
        if account.is_empty() || account.contains('\n') {
            return Err(format!("whoami printed {account:?}"));
        }
        Ok(account)
    }
    fn run(&self, name: &str, args: &[&str]) -> Result<(), String> {
        self.exec(name, args).map(drop)
    }
    fn output(&self, name: &str, args: &[&str]) -> Result<String, String> {
        self.exec(name, args)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }
    fn manager_found(&self, mode: Mode) -> bool {
        match mode {
            Mode::Systemd => self
                .run("systemctl", &["--user", "show-environment"])
                .is_ok(),
            Mode::Launchd => in_path("launchctl"),
            _ => false,
        }
    }
    fn probe(&self, home: &Home) -> Answer {
        match dial_answer(home) {
            DialAnswer::Rust(pid) => Answer::Rust(pid),
            DialAnswer::Go(e) => Answer::Go(e),
            DialAnswer::None => Answer::None,
            DialAnswer::Unverified(e) => Answer::Unverified(e),
        }
    }
    fn call(
        &self,
        home: &Home,
        req: &serde_json::Value,
        within: Duration,
    ) -> Result<serde_json::Value, String> {
        // only down's stop may reach a Go daemon
        let dial = if req["op"] == "stop" {
            dial_to_stop
        } else {
            dial_checked
        };
        crate::verbs::revoke::call_on(dial(home), req, Some(within)).map_err(|e| e.text())
    }
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn pause(&self, d: Duration) {
        std::thread::sleep(d);
    }
    fn wait_exit(&self, pid: i64, d: Duration) -> bool {
        crate::verbs::down::wait_exit(pid, d)
    }
    fn random_id(&self) -> Result<String, String> {
        let mut id = [0u8; 8];
        goat2_pen_proto::identity::fill_random(&mut id).map_err(|e| e.to_string())?;
        Ok(id.iter().map(|b| format!("{b:02x}")).collect())
    }
}
