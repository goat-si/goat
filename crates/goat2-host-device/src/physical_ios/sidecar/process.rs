//! Process lifecycle, token file staging, readiness handshake, and shutdown fencing for
//! [`SidecarBackend`].

use super::super::PhysicalIosError;
use super::{
    SIDECAR_READY_MAX_BYTES, SIDECAR_READY_TIMEOUT, SidecarBackend, SidecarResult, random_secret,
    sidecar_command, unavailable,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::Ordering,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{Child, Command},
    sync::watch,
};
use uuid::Uuid;

pub struct SidecarTokenFile {
    pub run_dir: PathBuf,
    pub path: PathBuf,
    pub token: String,
}

impl SidecarTokenFile {
    pub fn new(tools_dir: &Path) -> Result<Self, PhysicalIosError> {
        fs::create_dir_all(tools_dir)
            .map_err(|_| unavailable("Cannot prepare sidecar directory"))?;
        let run_dir = tools_dir.join(format!("run-{}", Uuid::new_v4()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&run_dir)
            .map_err(|_| unavailable("Cannot create private sidecar directory"))?;
        let path = run_dir.join("token");
        let result = (|| {
            let meta = fs::symlink_metadata(&run_dir)
                .map_err(|_| unavailable("Cannot inspect sidecar directory"))?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(unavailable("Invalid sidecar directory"));
            }
            goat2_host_kit::staging::make_staging_private(&run_dir)
                .map_err(|_| unavailable("Cannot secure sidecar directory"))?;
            let token = random_secret();
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
            }
            let mut f = options
                .open(&path)
                .map_err(|_| unavailable("Cannot create sidecar token"))?;
            f.write_all(token.as_bytes())
                .and_then(|_| f.flush())
                .map_err(|_| unavailable("Cannot write sidecar token"))?;
            Ok(token)
        })();
        result
            .map(|token| Self {
                run_dir: run_dir.clone(),
                path: path.clone(),
                token,
            })
            .inspect_err(|_| {
                let _ = fs::remove_file(&path);
                let _ = fs::remove_dir(&run_dir);
            })
    }
}

impl Drop for SidecarTokenFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(&self.run_dir);
    }
}

pub fn parse_ready_line(line: &str, expected_nonce: &str) -> Result<u16, PhysicalIosError> {
    let err = || unavailable("Invalid sidecar ready message");
    if line.len() > SIDECAR_READY_MAX_BYTES {
        return Err(err());
    }
    let v: Value = serde_json::from_str(line).map_err(|_| err())?;
    let port = v
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0);
    let nonce_ok = crate::http_guard::constant_time_token_eq(
        v.get("nonce").and_then(Value::as_str).unwrap_or(""),
        expected_nonce,
    );
    if v.get("v").and_then(Value::as_u64) != Some(1)
        || v.get("ready").and_then(Value::as_bool) != Some(true)
        || !nonce_ok
    {
        return Err(err());
    }
    port.ok_or_else(err)
}

struct Running {
    child: Child,
    token: SidecarTokenFile,
    port: u16,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

type SpawnedChild = (
    u64,
    Option<tokio::process::ChildStdout>,
    Option<tokio::process::ChildStderr>,
);

/// Closes process trees when dropped, so every exit of a stop (an error included) ends them.
struct CloseTrees(Vec<goat2_engine_api::spawn_guard::ProcessTree>);

impl Drop for CloseTrees {
    fn drop(&mut self) {
        for tree in &self.0 {
            tree.close();
        }
    }
}

#[derive(Default)]
pub(super) struct SpawnGate {
    sealed: bool,
    next_id: u64,
    pub(super) starting: HashMap<u64, Child>,
    running: Option<Running>,
    /// The process trees of the children above (Windows jobs; empty no-ops on Unix): pymobiledevice3
    /// tunnels and installers a child starts end with the sidecar on stop and shutdown, and when
    /// the host dies (#4771). Trees with nothing left running are dropped at the next spawn.
    trees: Vec<goat2_engine_api::spawn_guard::ProcessTree>,
}

async fn kill_and_reap(child: &mut Child) {
    let _ = child.kill().await;
    let _ = child.wait().await;
}

impl SidecarBackend {
    fn is_live(r: &mut Running) -> SidecarResult<bool> {
        Ok(r.child
            .try_wait()
            .map_err(|_| unavailable("Cannot inspect sidecar"))?
            .is_none())
    }

    pub(super) fn live_running_endpoint(&self) -> Option<(u16, String)> {
        let mut gate = self.gate();
        gate.running.as_mut().and_then(|r| {
            Self::is_live(r)
                .ok()
                .filter(|&ok| ok)
                .map(|_| (r.port, r.token.token.clone()))
        })
    }

    fn bump_stop_epoch(&self) {
        let next = self
            .stop_epoch
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        self.stop_tx.send_replace(next);
    }

    fn spawn_tracked(
        &self,
        cmd: &mut Command,
        epoch: u64,
        err: &str,
    ) -> SidecarResult<SpawnedChild> {
        let mut gate = self.gate();
        if gate.sealed || self.stop_epoch.load(Ordering::Acquire) != epoch {
            return Err(unavailable("Sidecar stopped during startup"));
        }
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        cmd.no_console_window();
        let (mut child, tree) = goat2_engine_api::spawn_guard::ProcessTree::spawn(cmd, |cmd| {
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
        })
        .map_err(|_| unavailable(err))?;
        gate.trees.retain(|tree| tree.alive() != Some(false));
        gate.trees.push(tree);
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let id = gate.next_id;
        gate.next_id = gate.next_id.wrapping_add(1);
        gate.starting.insert(id, child);
        Ok((id, stdout, stderr))
    }

    pub(super) async fn run_cancellable(
        &self,
        cmd: &mut Command,
        epoch: u64,
        rx: &mut watch::Receiver<u64>,
        timeout: Duration,
    ) -> SidecarResult<std::process::ExitStatus> {
        self.run_cancellable_inner(cmd, epoch, rx, timeout, None)
            .await
    }

    pub(super) async fn run_cancellable_inner(
        &self,
        cmd: &mut Command,
        epoch: u64,
        rx: &mut watch::Receiver<u64>,
        timeout: Duration,
        ready_file: Option<&Path>,
    ) -> SidecarResult<std::process::ExitStatus> {
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let (id, _, _) = self.spawn_tracked(cmd, epoch, "Sidecar installer could not start")?;
        if let Some(ready) = ready_file {
            let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while !ready.exists() {
                if tokio::time::Instant::now() >= ready_deadline {
                    self.abort_starting(id).await;
                    return Err(PhysicalIosError::Timeout);
                }
                tokio::select! {
                    biased;
                    _ = rx.changed() => {
                        self.abort_starting(id).await;
                        return Err(unavailable("Sidecar stopped during startup"));
                    }
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {}
                }
            }
        }
        let deadline = tokio::time::Instant::now() + timeout;
        // Keep child in gate.starting until try_wait() confirms exit so seal_shutdown()
        // and stop_sidecar() can always kill/reap it independently of this task.
        loop {
            let poll = {
                let mut gate = self.gate();
                match gate.starting.get_mut(&id).map(Child::try_wait) {
                    Some(Ok(Some(status))) => {
                        gate.starting.remove(&id);
                        Ok(Some(status))
                    }
                    Some(Ok(None)) => Ok(None),
                    Some(Err(_)) => Err(()),
                    None => return Err(unavailable("Sidecar stopped during startup")),
                }
            };
            match poll {
                Ok(Some(status)) => return Ok(status),
                Err(()) => {
                    self.abort_starting(id).await;
                    return Err(unavailable("Sidecar installer failed"));
                }
                Ok(None) => tokio::select! {
                    biased;
                    _ = rx.changed() => {
                        self.abort_starting(id).await;
                        return Err(unavailable("Sidecar stopped during startup"));
                    }
                    _ = tokio::time::sleep_until(deadline) => {
                        self.abort_starting(id).await;
                        return Err(PhysicalIosError::Timeout);
                    }
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {}
                },
            }
        }
    }

    pub(super) async fn execute(
        &self,
        cmd: &mut Command,
        epoch: u64,
        rx: &mut watch::Receiver<u64>,
        timeout: Duration,
    ) -> SidecarResult<()> {
        self.run_cancellable(cmd, epoch, rx, timeout)
            .await?
            .success()
            .then_some(())
            .ok_or_else(|| unavailable("Sidecar installation failed"))
    }

    pub(super) async fn ensure_running(&self) -> Result<(u16, String), PhysicalIosError> {
        let mut rx = self.stop_tx.subscribe();
        let start_epoch = *rx.borrow_and_update();
        {
            let mut gate = self.gate();
            if let Some(r) = gate.running.as_mut()
                && Self::is_live(r)?
            {
                return Ok((r.port, r.token.token.clone()));
            }
            gate.running = None;
            if gate.sealed {
                return Err(unavailable("Sidecar shut down"));
            }
        }
        let python = match &self.config.python_override {
            Some(p) => p.clone(),
            None => self.ensure_installed_cancellable(&mut rx).await?,
        };
        #[cfg(test)]
        if let Some((entered, release)) = &self.pre_spawn_barrier {
            entered.notify_one();
            release.notified().await;
        }
        let script = self
            .config
            .script_override
            .clone()
            .unwrap_or_else(|| self.tools_dir().join("bridge_script.py"));
        let token = SidecarTokenFile::new(&self.tools_dir())?;
        let nonce = random_secret();
        let mut cmd = sidecar_command(python);
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        cmd.arg("-u")
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (k, v) in &self.config.extra_env {
            cmd.env(k, v);
        }
        cmd.env("GOAT_PHYSICAL_IOS_TOKEN_FILE", &token.path)
            .env("GOAT_PHYSICAL_IOS_READY_NONCE", &nonce);
        let (start_id, stdout, stderr) =
            self.spawn_tracked(&mut cmd, start_epoch, "Cannot start sidecar")?;
        let Some(stdout) = stdout else {
            self.abort_starting(start_id).await;
            return Err(unavailable("Cannot read sidecar readiness"));
        };
        if let Some(mut stderr) = stderr {
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
            });
        }
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        let read = tokio::select! {
            biased;
            _ = rx.changed() => {
                self.abort_starting(start_id).await;
                return Err(unavailable("Sidecar stopped during startup"));
            }
            read = tokio::time::timeout(SIDECAR_READY_TIMEOUT, async {
                (&mut reader)
                    .take((SIDECAR_READY_MAX_BYTES + 1) as u64)
                    .read_until(b'\n', &mut line)
                    .await
            }) => read,
        };
        if !matches!(read, Ok(Ok(n)) if n > 0) || line.last() != Some(&b'\n') {
            self.abort_starting(start_id).await;
            return Err(unavailable("Sidecar readiness timed out or was invalid"));
        }
        let Some(port) = std::str::from_utf8(&line)
            .ok()
            .and_then(|s| parse_ready_line(s, &nonce).ok())
        else {
            self.abort_starting(start_id).await;
            return Err(unavailable("Invalid sidecar ready message"));
        };
        tokio::spawn(async move {
            let _ = tokio::io::copy(&mut reader, &mut tokio::io::sink()).await;
        });
        let healthy = tokio::select! {
            biased;
            _ = rx.changed() => {
                self.abort_starting(start_id).await;
                return Err(unavailable("Sidecar stopped during startup"));
            }
            r = self.client
                .get(format!("http://127.0.0.1:{port}/healthz"))
                .bearer_auth(&token.token)
                .timeout(SIDECAR_READY_TIMEOUT)
                .send() => r.is_ok_and(|r| r.status().is_success()),
        };
        if !healthy {
            self.abort_starting(start_id).await;
            return Err(unavailable("Sidecar health check failed"));
        }
        let outcome = {
            let mut gate = self.gate();
            let stopped = gate.sealed || self.stop_epoch.load(Ordering::Acquire) != start_epoch;
            match gate.starting.remove(&start_id) {
                Some(child) if !stopped => {
                    if let Some(r) = gate.running.as_mut()
                        && Self::is_live(r)?
                    {
                        Ok(((r.port, r.token.token.clone()), Some(child)))
                    } else {
                        let result = (port, token.token.clone());
                        gate.running = Some(Running { child, token, port });
                        Ok((result, None))
                    }
                }
                other => Err(other),
            }
        };
        match outcome {
            Ok((result, dup)) => {
                if let Some(mut dup) = dup {
                    kill_and_reap(&mut dup).await;
                }
                Ok(result)
            }
            Err(child) => {
                if let Some(mut child) = child {
                    kill_and_reap(&mut child).await;
                }
                Err(unavailable("Sidecar stopped during startup"))
            }
        }
    }

    async fn abort_starting(&self, id: u64) {
        if let Some(child) = self.gate().starting.get_mut(&id) {
            let _ = child.start_kill();
        }
        for _ in 0..100 {
            let done = {
                let mut gate = self.gate();
                match gate.starting.get_mut(&id).map(Child::try_wait) {
                    Some(Ok(Some(_))) => gate.starting.remove(&id).is_some(),
                    None => true,
                    _ => false,
                }
            };
            if done {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub(super) fn seal_shutdown_inner(&self) {
        let mut gate = self.gate();
        gate.sealed = true;
        self.bump_stop_epoch();
        for child in gate.starting.values_mut() {
            let _ = child.start_kill();
        }
        for tree in gate.trees.drain(..) {
            tree.close();
        }
    }

    pub(super) async fn stop_sidecar_inner(&self) -> SidecarResult<()> {
        let (starting, running, trees) = {
            let mut gate = self.gate();
            self.bump_stop_epoch();
            (
                gate.starting.drain().map(|(_, c)| c).collect::<Vec<_>>(),
                gate.running.take(),
                std::mem::take(&mut gate.trees),
            )
        };
        // Whatever the stop below does, everything the sidecar's children started ends with it.
        let _close_trees = CloseTrees(trees);
        for mut child in starting {
            kill_and_reap(&mut child).await;
        }
        if let Some(mut running) = running {
            let url = format!("http://127.0.0.1:{}/internal/shutdown", running.port);
            let _ = self
                .client
                .post(url)
                .bearer_auth(&running.token.token)
                .timeout(Duration::from_secs(3))
                .send()
                .await;
            if !matches!(
                tokio::time::timeout(Duration::from_secs(3), running.child.wait()).await,
                Ok(Ok(_))
            ) {
                running
                    .child
                    .kill()
                    .await
                    .map_err(|_| unavailable("Cannot stop sidecar"))?;
            }
        }
        Ok(())
    }
}
