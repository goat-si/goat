//! Generation lifecycle: spawning, initializing, readiness waits and stopping a helper child.

use super::*;

pub(super) enum CallOutcome {
    NotSent,
    NoAnswer,
    BrowserNotInstalled,
    Answered(Value),
}

impl Inner {
    pub(super) fn notify(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }

    pub(super) fn is_init_backed_off(&self) -> bool {
        let mut backoff = self.init_backoff.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(until) = backoff.failed_until {
            if Instant::now() < until {
                return true;
            }
            backoff.failed_until = None;
        }
        false
    }

    pub(super) fn record_init_failure(&self) {
        let mut backoff = self.init_backoff.lock().unwrap_or_else(|e| e.into_inner());
        backoff.failed_until = Some(Instant::now() + backoff.duration);
    }

    pub(super) fn clear_init_failure(&self) {
        let mut backoff = self.init_backoff.lock().unwrap_or_else(|e| e.into_inner());
        backoff.failed_until = None;
    }

    pub(super) fn record_verified_browser(&self, available: bool) {
        let mut cache = self.browser_probe.lock().unwrap_or_else(|e| e.into_inner());
        cache.readiness = Some(if available {
            BrowserHelperReadiness::Ready
        } else {
            BrowserHelperReadiness::BrowserNotInstalled
        });
        cache.verified = true;
        cache.checked_at = Instant::now();
    }

    pub(super) fn build_std_command(&self) -> std::process::Command {
        self.build_std_command_with_env(|k| std::env::var_os(k))
    }

    pub(super) fn build_std_command_with_env<F>(&self, lookup: F) -> std::process::Command
    where
        F: Fn(&str) -> Option<OsString>,
    {
        let mut command = std::process::Command::new(&self.config.program);
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
        command
            .args(&self.config.args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in ALLOWED_ENV_VARS {
            if let Some(value) = lookup(key) {
                command.env(key, value);
            }
        }
        if self.config.run_as_node {
            command.env("ELECTRON_RUN_AS_NODE", "1");
        }
        if let Some(exe) = &self.config.executable_path {
            command.env(ENV_BROWSER_HELPER_EXECUTABLE, exe);
        }
        if let Some(shell_dir) = &self.config.chrome_headless_shell_dir {
            command.env(ENV_CHROME_HEADLESS_SHELL_DIR, shell_dir);
        }
        command
    }

    pub(super) fn init_params(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("protocol".to_owned(), json!(PROTOCOL_VERSION));
        if let Some(exe) = &self.config.executable_path
            && let Some(s) = exe.to_str().filter(|s| !s.is_empty())
        {
            obj.insert("executablePath".to_owned(), json!(s));
        }
        if let Some(shell_dir) = &self.config.chrome_headless_shell_dir
            && let Some(s) = shell_dir.to_str().filter(|s| !s.is_empty())
        {
            obj.insert("chromeHeadlessShellDir".to_owned(), json!(s));
        }
        if let Some(max_per_thread) = self.config.max_tabs_per_thread {
            obj.insert("maxTabsPerThread".to_owned(), json!(max_per_thread));
        }
        if let Some(max_total) = self.config.max_tabs_total {
            obj.insert("maxTabsTotal".to_owned(), json!(max_total));
        }
        if let Some(idle_ms) = self.config.idle_timeout_ms {
            obj.insert("idleTimeoutMs".to_owned(), json!(idle_ms));
        }
        Value::Object(obj)
    }

    pub(super) fn spawn(self: &Arc<Self>) -> Result<SpawnedGeneration, ReadyError> {
        let mut command = Command::from(self.build_std_command());
        command.kill_on_drop(true);
        #[cfg(unix)]
        {
            command.process_group(0);
        }
        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
        // The whole tree is owned (Windows job): Playwright's chrome-headless-shell ends with the
        // helper, on a stop and when the host dies (#4771). Unix uses the process group above.
        let (mut child, tree) =
            goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut command, |command| {
                goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
            })
            .map_err(|_| ReadyError::Unavailable)?;
        let stdin = child.stdin.take().ok_or(ReadyError::Unavailable)?;
        let stdout = child.stdout.take().ok_or(ReadyError::Unavailable)?;
        let (writer, receiver) = mpsc::channel(MAX_PENDING + 4);
        let (cancel_writer, cancel_rx) = mpsc::unbounded_channel();
        let (status, _) = watch::channel(GenStatus::Starting);
        let (stop, _) = watch::channel(false);
        let (reader_done, _) = watch::channel(false);
        let gen_seq = self.gen_counter.fetch_add(1, Ordering::Relaxed) + 1;
        let generation = Arc::new(Generation {
            owner: Arc::downgrade(self),
            gen_seq,
            epoch: OnceLock::new(),
            next_wire_id: AtomicU64::new(1),
            next_req_seq: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            writer,
            cancel_writer,
            status,
            stop,
            reader_done,
            retired: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            blocked_hosts: AtomicBool::new(false),
        });
        Ok((
            generation,
            (child, tree),
            stdin,
            stdout,
            receiver,
            cancel_rx,
        ))
    }

    pub(super) async fn ready(
        self: &Arc<Self>,
        deadline: Instant,
    ) -> Result<Arc<Generation>, ReadyError> {
        let mut changed = self.changed.subscribe();
        let generation = loop {
            if self.closed.load(Ordering::SeqCst) {
                return Err(ReadyError::Unavailable);
            }
            if Instant::now() >= deadline {
                return Err(ReadyError::Deadline);
            }
            let candidate = {
                let mut machine = self.machine.lock().unwrap_or_else(|e| e.into_inner());
                if self.closed.load(Ordering::SeqCst) {
                    return Err(ReadyError::Unavailable);
                }
                match &*machine {
                    Machine::Ready(g) | Machine::Starting(g)
                        if !g.retired.load(Ordering::SeqCst)
                            && !g.closing.load(Ordering::SeqCst) =>
                    {
                        Some(g.clone())
                    }
                    Machine::Ready(_) | Machine::Starting(_) | Machine::Stopping(_) => {
                        if self.is_init_backed_off() {
                            return Err(ReadyError::Unavailable);
                        }
                        None
                    }
                    Machine::Stopped => {
                        if self.is_init_backed_off() {
                            return Err(ReadyError::Unavailable);
                        }
                        let spawned = match self.spawn() {
                            Ok(spawned) => spawned,
                            Err(err) => {
                                self.record_init_failure();
                                return Err(err);
                            }
                        };
                        let generation = spawned.0.clone();
                        *machine = Machine::Starting(generation.clone());
                        let init_deadline = Instant::now() + self.config.init_timeout;
                        launch_generation_tasks(spawned, self.init_params(), init_deadline);
                        Some(generation)
                    }
                }
            };
            if let Some(generation) = candidate {
                break generation;
            }
            tokio::time::timeout_at(deadline, changed.changed())
                .await
                .map_err(|_| ReadyError::Deadline)?
                .map_err(|_| ReadyError::Unavailable)?;
        };

        let mut status = generation.status.subscribe();
        loop {
            let current = *status.borrow_and_update();
            match current {
                GenStatus::Ready => {
                    if self.closed.load(Ordering::SeqCst) {
                        return Err(ReadyError::Unavailable);
                    }
                    return Ok(generation);
                }
                GenStatus::Dead => return Err(ReadyError::Unavailable),
                GenStatus::Starting => {
                    tokio::time::timeout_at(deadline, status.changed())
                        .await
                        .map_err(|_| ReadyError::Deadline)?
                        .map_err(|_| ReadyError::Unavailable)?;
                }
            }
        }
    }
}

pub(super) fn launch_generation_tasks(
    spawned: SpawnedGeneration,
    init_params: Value,
    init_deadline: Instant,
) {
    let (generation, child, stdin, stdout, receiver, cancel_rx) = spawned;
    tokio::spawn(writer_task(generation.clone(), stdin, receiver, cancel_rx));
    tokio::spawn({
        let generation = generation.clone();
        async move {
            reader_task(generation.clone(), stdout).await;
            let _ = generation.reader_done.send_replace(true);
        }
    });
    let (child, tree) = child;
    tokio::spawn(child_task(generation.clone(), child, tree));
    tokio::spawn(initialize_generation(
        generation,
        init_params,
        init_deadline,
    ));
}

pub(super) async fn initialize_generation(
    generation: Arc<Generation>,
    init_params: Value,
    init_deadline: Instant,
) {
    let outcome = generation
        .call_payload(
            OutboundPayload::Raw {
                method: "initialize",
                params: init_params,
            },
            init_deadline,
            false,
        )
        .await;
    let CallOutcome::Answered(result) = outcome else {
        generation.retire();
        return;
    };
    let Some(obj) = result.as_object() else {
        generation.retire();
        return;
    };
    if obj.get("protocol").and_then(Value::as_u64) != Some(PROTOCOL_VERSION) {
        generation.retire();
        return;
    }
    let Some(epoch) = obj
        .get("epoch")
        .and_then(Value::as_str)
        .and_then(ScreenRelayEpoch::new)
    else {
        generation.retire();
        return;
    };
    let Some(browser_available) = obj.get("browserAvailable").and_then(Value::as_bool) else {
        generation.retire();
        return;
    };
    let _ = generation.epoch.set(epoch);
    let lists_blocked_hosts = obj
        .get("capabilities")
        .and_then(Value::as_array)
        .is_some_and(|caps| {
            caps.iter()
                .any(|c| c.as_str() == Some(BLOCKED_HOSTS_CAPABILITY))
        });
    generation
        .blocked_hosts
        .store(lists_blocked_hosts, Ordering::SeqCst);
    if let Some(owner) = generation.owner.upgrade() {
        let mut machine = owner.machine.lock().unwrap_or_else(|e| e.into_inner());
        if !owner.closed.load(Ordering::SeqCst)
            && matches!(&*machine, Machine::Starting(g) if Arc::ptr_eq(g, &generation))
            && !generation.retired.load(Ordering::SeqCst)
            && !generation.closing.load(Ordering::SeqCst)
        {
            owner.record_verified_browser(browser_available);
            owner.clear_init_failure();
            *machine = Machine::Ready(generation.clone());
            let _ = generation.status.send_replace(GenStatus::Ready);
            owner.notify();
            return;
        }
    }
    generation.retire();
}
