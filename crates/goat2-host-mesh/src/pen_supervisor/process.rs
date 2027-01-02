use super::*;
/// Spawns a real child process via `tokio::process::Command`.
#[derive(Debug, Clone)]
pub struct RealProcessSpawner {
    pen_subcommand: bool,
}

impl RealProcessSpawner {
    /// Production spawner invoking `<binary> up <PEN_UP_ARGS...> <extra_args...>`.
    pub fn pen() -> Self {
        Self {
            pen_subcommand: true,
        }
    }

    /// Raw spawner invoking `<binary> <extra_args...>` directly (useful for testing with a fake child).
    pub fn raw() -> Self {
        Self {
            pen_subcommand: false,
        }
    }
}

impl Default for RealProcessSpawner {
    fn default() -> Self {
        Self::pen()
    }
}

impl ProcessSpawner for RealProcessSpawner {
    fn spawn(&self, config: &SupervisorConfig) -> Result<Box<dyn PenProcess>, String> {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        use goat2_engine_api::vault_fence::program;
        // Pen runs without the Vault fence and looks up tailscale and ssh itself.
        let binary = program::unchangeable(&config.binary)
            .map_err(|err| format!("failed to spawn {}: {err}", config.binary.display()))?;
        let mut cmd = tokio::process::Command::new(binary);
        cmd.no_console_window();
        if let Some(path) = program::unchangeable_path() {
            cmd.env("PATH", path);
        }
        if self.pen_subcommand {
            cmd.args(["up", "--foreground", "--service", "--zero-relay-anonymous"]);
            // Seeds a relay-less node with the channel's relays (P0 2026-12-09); an env var so older binaries start.
            cmd.env(config.channel.default_relays_env(), "1");
        }
        // Spawned from `run_supervisor_loop` on a persistent Tokio worker thread (never a
        // short-lived blocking thread). Set `GOAT2_PEN_EXIT_ON_STDIN_EOF=1` ONLY when the pipe
        // succeeds and is attached to stdin; never pair it with `Stdio::null()` (immediate EOF).
        #[cfg(unix)]
        let parent_death_pipe = if self.pen_subcommand {
            match goat2_engine_api::spawn_guard::create_locked(std::io::pipe) {
                Ok((reader, writer)) => {
                    cmd.stdin(Stdio::from(reader));
                    cmd.env("GOAT2_PEN_EXIT_ON_STDIN_EOF", "1");
                    Some(writer)
                }
                Err(_) => {
                    cmd.stdin(Stdio::null());
                    None
                }
            }
        } else {
            cmd.stdin(Stdio::null());
            None
        };
        #[cfg(not(unix))]
        cmd.stdin(Stdio::null());
        cmd.args(&config.extra_args)
            .envs(
                config
                    .extra_env
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str())),
            )
            .env(config.channel.home_env(), &config.pen_home)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        // Last, over anything inherited: only the user's own node writes ~/.ssh/goat2-pen (P0 2026-12-22).
        let home = goat2_engine_api::home::host_home();
        if let Some(dir) =
            goat2_mesh::pen::isolated_ssh_dir(config.channel, &config.pen_home, home.as_deref())
        {
            cmd.env(config.channel.ssh_dir_env(), dir);
        }
        let mut child = goat2_engine_api::spawn_guard::OwnedChild::spawn(&mut cmd)
            .map_err(|err| format!("failed to spawn {}: {err}", config.binary.display()))?;
        let stderr_buf = Arc::new(std::sync::Mutex::new(VecDeque::with_capacity(
            MAX_STDERR_TAIL_BYTES,
        )));
        let stderr_task = spawn_stderr_drain(child.stderr.take(), Arc::clone(&stderr_buf));
        Ok(Box::new(RealPenProcess {
            child,
            #[cfg(unix)]
            _parent_death_pipe: parent_death_pipe,
            #[cfg(unix)]
            graceful_stop_timeout: config.graceful_stop_timeout,
            stderr_buf,
            stderr_task,
            last_stderr_tail: None,
        }))
    }
}

pub(super) fn spawn_stderr_drain(
    stderr: Option<tokio::process::ChildStderr>,
    buf: Arc<std::sync::Mutex<VecDeque<u8>>>,
) -> Option<tokio::task::JoinHandle<()>> {
    let mut stderr = stderr?;
    Some(tokio::spawn(async move {
        use tokio::io::AsyncReadExt as _;
        let mut chunk = [0u8; 1024];
        loop {
            match stderr.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut tail = buf.lock().unwrap_or_else(|e| e.into_inner());
                    for &b in &chunk[..n] {
                        if tail.len() == MAX_STDERR_TAIL_BYTES {
                            tail.pop_front();
                        }
                        tail.push_back(b);
                    }
                }
            }
        }
    }))
}

pub(super) struct RealPenProcess {
    child: goat2_engine_api::spawn_guard::OwnedChild,
    /// Write end of the child's stdin pipe: closed atomically by the kernel if the host exits or
    /// crashes so `goat2-pen-rust` observes stdin EOF and shuts down instead of orphaning.
    #[cfg(unix)]
    _parent_death_pipe: Option<std::io::PipeWriter>,
    #[cfg(unix)]
    graceful_stop_timeout: Duration,
    stderr_buf: Arc<std::sync::Mutex<VecDeque<u8>>>,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
    last_stderr_tail: Option<String>,
}

impl RealPenProcess {
    pub(super) async fn drain_stderr_bounded(&mut self, timeout: Duration) -> Option<String> {
        if let Some(mut handle) = self.stderr_task.take()
            && tokio::time::timeout(timeout, &mut handle).await.is_err()
        {
            handle.abort();
        }
        let tail = {
            let buf = self.stderr_buf.lock().unwrap_or_else(|e| e.into_inner());
            let bytes: Vec<u8> = buf.iter().copied().collect();
            String::from_utf8_lossy(&bytes).trim().to_owned()
        };
        if tail.is_empty() { None } else { Some(tail) }
    }
}

impl PenProcess for RealPenProcess {
    fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    fn wait(&mut self) -> Pin<Box<dyn Future<Output = PenExitInfo> + Send + '_>> {
        Box::pin(async move {
            match self.child.wait().await {
                Ok(status) => {
                    let stderr_tail = self.drain_stderr_bounded(Duration::from_millis(500)).await;
                    let code = status.code();
                    let reason = if status.success() {
                        "exited cleanly".to_owned()
                    } else if let Some(c) = code {
                        format!("exited with code {c}")
                    } else {
                        "terminated by signal".to_owned()
                    };
                    PenExitInfo {
                        code,
                        reason,
                        stderr_tail,
                    }
                }
                Err(err) => {
                    let stderr_tail = self.drain_stderr_bounded(Duration::from_millis(500)).await;
                    PenExitInfo {
                        code: None,
                        reason: format!("wait error: {err}"),
                        stderr_tail,
                    }
                }
            }
        })
    }

    fn probe_health(&mut self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(async move { matches!(self.child.try_wait(), Ok(None)) })
    }

    fn terminate(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            #[cfg(unix)]
            {
                // Close parent-death pipe early so stdin-EOF shutdown begins alongside SIGTERM.
                let _ = self._parent_death_pipe.take();
            }
            #[cfg(unix)]
            if let Some(pid) = self.child.id()
                && pid > 0
                && pid <= i32::MAX as u32
            {
                // SAFETY: sending SIGTERM to the child PID owned by this process.
                unsafe {
                    libc::kill(pid as libc::pid_t, libc::SIGTERM);
                }
                if tokio::time::timeout(self.graceful_stop_timeout, self.child.wait())
                    .await
                    .is_ok()
                {
                    self.last_stderr_tail =
                        self.drain_stderr_bounded(Duration::from_millis(50)).await;
                    return;
                }
            }
            let _ = self.child.start_kill();
            let _ = self.child.wait().await;
            self.last_stderr_tail = self.drain_stderr_bounded(Duration::from_millis(50)).await;
        })
    }

    fn stderr_tail(&mut self) -> Option<String> {
        self.last_stderr_tail.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::Notify;

    struct HungProc(Arc<Notify>);
    impl Drop for HungProc {
        fn drop(&mut self) {
            self.0.notify_one();
        }
    }
    impl PenProcess for HungProc {
        fn pid(&self) -> Option<u32> {
            Some(4242)
        }
        fn wait(&mut self) -> Pin<Box<dyn Future<Output = PenExitInfo> + Send + '_>> {
            Box::pin(std::future::pending())
        }
        fn probe_health(&mut self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
            Box::pin(async { true })
        }
        fn terminate(&mut self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            Box::pin(std::future::pending())
        }
    }
    struct OneSpawner(Arc<Notify>);
    impl ProcessSpawner for OneSpawner {
        fn spawn(&self, _: &SupervisorConfig) -> Result<Box<dyn PenProcess>, String> {
            Ok(Box::new(HungProc(self.0.clone())))
        }
    }

    #[tokio::test]
    async fn dropping_or_timing_out_supervisor_aborts_task_and_drops_child() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = SupervisorConfig::new(
            "/x/goat2-pen-rust".into(),
            dir.path().into(),
            PenChannel::Release,
        );
        assert!(cfg.graceful_stop_timeout <= Duration::from_millis(4000));
        for cancel_stop in [false, true] {
            let dropped = Arc::new(Notify::new());
            let sup = PenSupervisor::start_with_spawner(
                cfg.clone(),
                Arc::new(OneSpawner(dropped.clone())),
            );
            let mut rx = sup.subscribe();
            tokio::time::timeout(Duration::from_secs(2), rx.wait_for(|s| s.pid == Some(4242)))
                .await
                .unwrap()
                .unwrap();
            let done = dropped.notified();
            if cancel_stop {
                assert!(
                    tokio::time::timeout(Duration::from_millis(20), sup.stop())
                        .await
                        .is_err()
                );
            } else {
                drop(sup);
            }
            tokio::time::timeout(Duration::from_secs(1), done)
                .await
                .expect("supervisor must drop child");
        }
    }
}
