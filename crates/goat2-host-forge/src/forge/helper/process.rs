//! Helper process lifecycle: spawn with the allowlisted environment, priority lowering,
//! initialization, pause bookkeeping and child exit observation.

use super::*;

pub(super) fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(MAX_ID as u128) as u64
}
pub(super) fn wire_identity(identity: &CredentialIdentity) -> Value {
    let mut value = json!({"provider": identity.provider(), "origin": identity.origin(), "account": identity.account(), "sourceFingerprint": identity.source_fingerprint()});
    if let Some((id, generation)) = identity.configured() {
        value["credentialId"] = json!(id.as_str());
        value["generation"] = json!(generation);
    }
    value
}

impl Inner {
    /// Hands a credential's stored pauses to a helper process with every request until the
    /// process answers one with its own pause report ([receive_frame]): a refused, cancelled or
    /// still running first request cannot lose them, and a concurrent one restores them too.
    pub(super) fn restore_frame(
        &self,
        generation: &Generation,
        mut frame: PreparedFrame,
    ) -> Result<PreparedFrame, ForgeError> {
        let Some(identity) = &frame.identity else {
            return Ok(frame);
        };
        if generation
            .restored
            .lock()
            .expect("forge restored poisoned")
            .contains(identity)
        {
            return Ok(frame);
        }
        let mut pauses = self.pauses.lock().expect("forge pauses poisoned");
        pauses.retain(|_, until| *until > epoch_ms());
        let updates: Vec<_> = pauses
            .iter()
            .filter(|((key, _), _)| key == identity)
            .map(|((_, mechanism), until)| json!({"mechanism":mechanism.wire(),"until":until}))
            .collect();
        if !updates.is_empty() {
            let mut value: Value =
                serde_json::from_slice(&frame.bytes).map_err(|_| ForgeError::Transport)?;
            value["params"]["pauses"] = json!(updates);
            let mut bytes = serde_json::to_vec(&value).map_err(|_| ForgeError::Transport)?;
            if bytes.len() > FRAME_MAX {
                return Err(ForgeError::Transport);
            }
            bytes.push(b'\n');
            frame.bytes = bytes;
        }
        Ok(frame)
    }
    /// The helper generation that is ready now, without starting or waiting for one.
    pub(super) fn ready_generation(&self) -> Option<Arc<Generation>> {
        match &*self.machine.lock().expect("forge supervisor poisoned") {
            Machine::Ready(generation) if !generation.retired.load(Ordering::SeqCst) => {
                Some(generation.clone())
            }
            _ => None,
        }
    }
    pub(super) async fn ready(
        self: &Arc<Self>,
        deadline: tokio::time::Instant,
    ) -> Result<Arc<Generation>, ForgeError> {
        let mut changed = self.changed.subscribe();
        let generation = loop {
            let candidate = {
                let mut machine = self.machine.lock().expect("forge supervisor poisoned");
                match &*machine {
                    Machine::Ready(g) | Machine::Starting(g)
                        if !g.retired.load(Ordering::SeqCst) =>
                    {
                        Some(g.clone())
                    }
                    Machine::Ready(_) | Machine::Starting(_) => None,
                    Machine::Stopping(_) => None,
                    Machine::Stopped => {
                        let (generation, child, stdin, stdout, receiver) = self.spawn()?;
                        *machine = Machine::Starting(generation.clone());
                        // Initialization belongs to the generation, not the read that happened
                        // to start it. By default two request budgets let a caller joining
                        // during the first budget keep its own deadline, while bounding startup.
                        let initialize_deadline = tokio::time::Instant::now()
                            + self
                                .config
                                .initialization_timeout
                                .unwrap_or_else(|| self.config.timeout.saturating_mul(2));
                        launch_tasks(
                            generation.clone(),
                            child,
                            stdin,
                            stdout,
                            receiver,
                            self.config.initialize.clone(),
                            initialize_deadline,
                        );
                        Some(generation)
                    }
                }
            };
            if let Some(generation) = candidate {
                break generation;
            }
            tokio::time::timeout_at(deadline, changed.changed())
                .await
                .map_err(|_| ForgeError::Timeout)?
                .map_err(|_| ForgeError::Transport)?;
        };
        let mut status = generation.status.subscribe();
        loop {
            let current = *status.borrow_and_update();
            match current {
                Status::Ready => return Ok(generation),
                Status::Dead(error) => return Err(error),
                Status::Starting => tokio::time::timeout_at(deadline, status.changed())
                    .await
                    .map_err(|_| ForgeError::Timeout)?
                    .map_err(|_| ForgeError::Transport)?,
            }
        }
    }

    pub(super) fn spawn(self: &Arc<Self>) -> Result<Spawned, ForgeError> {
        let mut command = Command::new(&self.config.program);
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        command.no_console_window();
        command
            .args(&self.config.args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for key in ALLOWED_ENV_VARS {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        if self.config.run_as_node {
            command.env("ELECTRON_RUN_AS_NODE", "1");
        }
        #[cfg(unix)]
        command.process_group(0);
        // No pre_exec hook: one makes std fork and exec instead of posix_spawn, and on macOS a fork
        // while another host thread is inside a libSystem once-initializer aborts the child before
        // exec (same fix as goat2-engine-acp/src/process.rs). The priority is lowered just below.
        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
        // The whole tree is owned (Windows job): gh, git and credential helpers the helper starts
        // end with it, on a stop and when the host dies (#4771). Unix uses the process group.
        let (mut child, tree) =
            goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut command, |command| {
                goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
            })
            .map_err(|_| ForgeError::Unavailable)?;
        #[cfg(unix)]
        if let Some(pid) = child.id()
            && lower_helper_priority(pid).is_err()
        {
            // A helper that runs but cannot be lowered is refused, as the old pre-exec hook did.
            // Signal only while waitid still sees our unreaped leader, as signal_then_reap does.
            if child_exited_unreaped(pid).is_ok() {
                // SAFETY: the unreaped child is the leader of this helper's group; dropping it
                // then kills and reaps the leader (kill_on_drop).
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
            }
            return Err(ForgeError::Unavailable);
        }
        let stdin = child.stdin.take().ok_or(ForgeError::Transport)?;
        let stdout = child.stdout.take().ok_or(ForgeError::Transport)?;
        let (writer, receiver) = mpsc::channel(QUEUE_CAPACITY + 1);
        let (status, _) = watch::channel(Status::Starting);
        let (stop, _) = watch::channel(false);
        let (reader_done, _) = watch::channel(false);
        let generation = Arc::new(Generation {
            owner: Arc::downgrade(self),
            pending: Mutex::new(PendingState {
                calls: HashMap::new(),
                late: HashMap::new(),
            }),
            writer,
            frame_slots: Arc::new(Semaphore::new(QUEUE_CAPACITY)),
            frame_bytes: Arc::new(Semaphore::new(QUEUE_BYTES)),
            shutdown_slot: Arc::new(Semaphore::new(1)),
            shutdown_bytes: Arc::new(Semaphore::new(SHUTDOWN_BYTES)),
            status,
            stop,
            reader_done,
            retired: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            timeout: self.config.timeout,
            restored: Mutex::new(HashSet::new()),
            refusal_sequences: Mutex::new(HashMap::new()),
            snapshot_revisions: Mutex::new(HashMap::new()),
        });
        Ok((generation, (child, tree), stdin, stdout, receiver))
    }
    pub(super) fn notify(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }
}

/// Lowers a just-spawned helper 10 nice levels below the priority it inherited from the spawning
/// thread, capped at 19, from the host right after the spawn. The inherited value is read from the
/// helper itself, so an already-niced calling thread is respected (Linux keeps a nice value per
/// thread). The helper's whole process group is set: on Linux that reaches every thread the helper
/// started before this call, on macOS the value is per process. A helper that already exited has
/// nothing left to lower; `child_task` observes its exit as before.
///
/// Linux edge: setpriority keeps an EACCES from any thread of the group whose nice is already
/// above the target (the host lacks CAP_SYS_NICE), and the helper is then refused; as root the
/// call would raise that thread back to the target. Both need the helper to renice a thread within
/// microseconds of exec, which the Node helper does not do.
#[cfg(unix)]
pub(super) fn lower_helper_priority(pid: u32) -> io::Result<()> {
    let lower = || {
        // SAFETY: plain syscalls on our own unreaped child and the group it leads. getpriority can
        // legitimately return -1, so errno is cleared first.
        unsafe {
            *errno_location() = 0;
            let inherited = libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t);
            if inherited == -1 && *errno_location() != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::setpriority(libc::PRIO_PGRP, pid as libc::id_t, (inherited + 10).min(19)) != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    };
    match lower() {
        Err(_) if matches!(child_exited_unreaped(pid), Ok(true)) => Ok(()),
        lowered => lowered,
    }
}

fn launch_tasks(
    generation: Arc<Generation>,
    child: (Child, goat2_engine_api::spawn_guard::ProcessTree),
    stdin: ChildStdin,
    stdout: ChildStdout,
    receiver: mpsc::Receiver<Frame>,
    initialize: Value,
    deadline: tokio::time::Instant,
) {
    tokio::spawn(writer_task(generation.clone(), stdin, receiver));
    tokio::spawn({
        let generation = generation.clone();
        async move {
            reader_task(generation.clone(), stdout).await;
            generation.reader_done.send_replace(true);
        }
    });
    let (child, tree) = child;
    tokio::spawn(child_task(generation.clone(), child, tree));
    tokio::spawn(late_cleanup(generation.clone()));
    tokio::spawn(initialize_generation(generation, initialize, deadline));
}

pub(super) async fn initialize_generation(
    generation: Arc<Generation>,
    initialize: Value,
    deadline: tokio::time::Instant,
) {
    let expected_driver = initialize
        .get("driver")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let response = tokio::time::timeout_at(
        deadline,
        generation.call("initialize", initialize, deadline),
    )
    .await;
    let valid = matches!(response, Ok(Ok(ref v)) if v.as_object().is_some_and(|m|
        m.len() == 2 && m.get("protocol") == Some(&json!(1)) && m.get("driver").and_then(Value::as_str) == expected_driver.as_deref()));
    if !valid {
        generation.retire(match response {
            Err(_) => ForgeError::Timeout,
            Ok(Err(e)) => e,
            _ => ForgeError::Transport,
        });
        return;
    }
    if let Some(owner) = generation.owner.upgrade() {
        let mut machine = owner.machine.lock().expect("forge supervisor poisoned");
        if matches!(&*machine, Machine::Starting(g) if Arc::ptr_eq(g, &generation))
            && !generation.retired.load(Ordering::SeqCst)
        {
            *machine = Machine::Ready(generation.clone());
            generation.status.send_replace(Status::Ready);
            owner.notify();
        }
    }
}

// Observe exit without reaping: a zombie still pins the helper's group ID until
// the group has been signalled. Never poll Child::wait before that signal.
#[cfg(unix)]
pub(super) fn child_exited_unreaped(pid: u32) -> io::Result<bool> {
    // SAFETY: zero is a valid initial value for siginfo_t; waitid fills it for our child.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: the PID is our child and info points to valid writable storage.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == 0 {
            break;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    // SAFETY: waitid initialized info, and a zero si_pid means no waitable exit.
    Ok(unsafe { info.si_pid() } != 0)
}

#[cfg(unix)]
pub(super) async fn signal_then_reap<F>(child: &mut Child, pid: u32, signal: F)
where
    F: FnOnce(u32),
{
    // If ownership has unexpectedly been lost, do not signal a possibly reused ID.
    if child_exited_unreaped(pid).is_ok() {
        signal(pid);
    }
    let _ = child.wait().await;
}

async fn child_task(
    generation: Arc<Generation>,
    mut child: Child,
    tree: goat2_engine_api::spawn_guard::ProcessTree,
) {
    let pid = child.id();
    let mut stop = generation.stop.subscribe();
    #[cfg(unix)]
    if let Some(pid) = pid {
        while !*stop.borrow() {
            match child_exited_unreaped(pid) {
                Ok(true) | Err(_) => {
                    generation.retire(ForgeError::Transport);
                    break;
                }
                Ok(false) => {}
            }
            tokio::select! {
                _ = stop.changed() => {},
                _ = tokio::time::sleep(Duration::from_millis(20)) => {},
            }
        }
    }
    #[cfg(not(unix))]
    if !*stop.borrow() {
        tokio::select! {
            _ = stop.changed() => {},
            _ = child.wait() => { generation.retire(ForgeError::Transport); },
        }
    }
    // Another task may have begun retirement while the direct child exited. Wait until that
    // task has published Stopping and settled its pending calls before making it Stopped.
    let mut status = generation.status.subscribe();
    loop {
        if matches!(*status.borrow_and_update(), Status::Dead(_)) {
            break;
        }
        if status.changed().await.is_err() {
            return;
        }
    }
    // Signal while the unreaped leader still pins the numeric process group ID.
    #[cfg(unix)]
    if let Some(pid) = pid {
        signal_then_reap(&mut child, pid, |pid| {
            // SAFETY: the unreaped child is the leader of this helper's group.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        })
        .await;
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        // The whole tree, not only the helper: what it started is in the same job.
        tree.kill(&mut child);
        let _ = child.wait().await;
    }
    // Unix ended the group above; closing the tree (a no-op there) keeps one ending for both.
    tree.close();
    let mut reader_done = generation.reader_done.subscribe();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while !*reader_done.borrow_and_update() {
            if reader_done.changed().await.is_err() {
                break;
            }
        }
    })
    .await;
    if let Some(owner) = generation.owner.upgrade() {
        let mut machine = owner.machine.lock().expect("forge supervisor poisoned");
        if matches!(&*machine, Machine::Stopping(g) if Arc::ptr_eq(g, &generation)) {
            *machine = Machine::Stopped;
            owner.notify();
        }
    }
}
