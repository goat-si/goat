//! One isolated screen-cell process. The caller owns its thread and turn lifecycle.
use serde_json::{Value, json};
use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::watch,
    time::timeout,
};

const FRAME_LIMIT: u64 = 256 * 1024;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const BACKSTOP: Duration = Duration::from_secs(2);

#[derive(Default)]
struct CallBudget(u8);
impl CallBudget {
    fn admit(&mut self) -> bool {
        if self.0 >= 16 {
            return false;
        }
        self.0 += 1;
        true
    }
}

#[derive(Default)]
pub(super) struct Bindings {
    pub(super) turn: String,
    refs: std::collections::HashMap<String, StoredRef>,
    /// Tab targetRefs minted this turn ([super::tabs]).
    pub(super) tabs: std::collections::HashMap<String, super::tabs::StoredTab>,
    /// Active post-fill secret readback guards keyed by desktop `tab_id` -> set of filled origins.
    /// Persists across turn resets and cross-origin navigations (protecting against BFCache
    /// history-back restoration) until the tab closes.
    pub(super) secret_filled_origins:
        std::collections::HashMap<String, std::collections::HashSet<String>>,
    /// Desktop `tab_id`s on which the agent invoked `tab_evaluate`. Persists across turn resets
    /// until the tab cleanly navigates, reloads, or closes.
    pub(super) script_tainted_tabs: std::collections::HashSet<String>,
}

/// A host-minted app targetRef. The host is the only validator: a cell ref is accepted when
/// every field except generation equals the minted ref and its generation lies between the
/// minted one and the highest generation an engine reply carried for this id (owner ruling;
/// whether an older generation is still valid is the engine's call).
struct StoredRef {
    minted: Value,
    binding: super::app_port::AppBinding,
    highest_generation: u64,
}

fn generation(reference: &Value) -> Option<u64> {
    reference.get("generation")?.as_u64()
}

fn without_generation(reference: &Value) -> Option<serde_json::Map<String, Value>> {
    let mut object = reference.as_object()?.clone();
    object.remove("generation");
    Some(object)
}

impl Bindings {
    fn mint(&mut self, id: String, minted: Value, binding: super::app_port::AppBinding) {
        let highest_generation = generation(&minted).unwrap_or(1);
        self.refs.insert(
            id,
            StoredRef {
                minted,
                binding,
                highest_generation,
            },
        );
    }

    fn resolve(
        &self,
        turn: &str,
        target: Option<&Value>,
        argument: Option<&Value>,
    ) -> Option<super::app_port::AppBinding> {
        let reference = target?;
        if self.turn != turn || argument != Some(reference) {
            return None;
        }
        let id = reference.get("id")?.as_str()?;
        let stored = self.refs.get(id)?;
        let wanted = generation(reference)?;
        let minted = generation(&stored.minted)?;
        (without_generation(reference)? == without_generation(&stored.minted)?
            && (minted..=stored.highest_generation).contains(&wanted))
        .then_some(stored.binding)
    }

    /// Record a higher generation an engine reply carried for the ref the host accepted for
    /// that same call (v1 bumps it when observe follows a sheet). Only that ref can be raised:
    /// a reply to a call on target A never raises target B, and a targetless call raises
    /// nothing. Looks at a targetRef at the top level of the reply value and under
    /// value.observation.
    fn learn(&mut self, accepted: Option<&Value>, value: &Value) {
        let Some(accepted_id) = accepted
            .and_then(|reference| reference.get("id"))
            .and_then(Value::as_str)
        else {
            return;
        };
        for reference in [
            value.get("targetRef"),
            value.get("observation").and_then(|o| o.get("targetRef")),
        ]
        .into_iter()
        .flatten()
        {
            let (Some(id), Some(seen), Some(shape)) = (
                reference.get("id").and_then(Value::as_str),
                generation(reference),
                without_generation(reference),
            ) else {
                continue;
            };
            if id != accepted_id {
                continue;
            }
            if let Some(stored) = self.refs.get_mut(id)
                && without_generation(&stored.minted).as_ref() == Some(&shape)
                && seen > stored.highest_generation
            {
                stored.highest_generation = seen;
            }
        }
    }
}

pub(super) async fn spawn_retry<T>(mut spawn: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    #[cfg(unix)]
    let mut attempts = 0u64;
    loop {
        match spawn() {
            #[cfg(unix)]
            Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(20 * attempts)).await;
            }
            result => return result,
        }
    }
}

/// The app engine's refusal while computer-use permission waits for the person (P3-U G36).
pub(crate) const PERMISSION_PENDING: &str = "computer_use_permission_pending";

#[derive(Debug, thiserror::Error)]
pub enum ChildError {
    #[error("screen child I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("screen child sent an invalid frame")]
    Protocol,
    #[error("screen child deadline expired")]
    Deadline,
    #[error("screen child startup stopped")]
    StartupStopped,
}

/// A booted child, killed when dropped. Only one cell may run at a time.
pub struct ScreenChild {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

pub struct CellRequest<'a> {
    pub run_id: &'a str,
    pub turn_id: &'a str,
    pub cell_id: &'a str,
    pub code: &'a str,
    pub reset: bool,
    pub limits: Value,
    pub wall_ms: u64,
}

/// The packaged helper sits next to the host executable.
pub fn helper_path() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?
        .with_file_name(format!("goat2-screen-cell{}", std::env::consts::EXE_SUFFIX)))
}

impl ScreenChild {
    pub async fn spawn(path: &Path) -> Result<Self, ChildError> {
        Self::spawn_inner(path, None).await
    }

    pub(crate) async fn spawn_cancellable(
        path: &Path,
        cancel: watch::Receiver<bool>,
    ) -> Result<Self, ChildError> {
        Self::spawn_inner(path, Some(cancel)).await
    }

    async fn spawn_inner(
        path: &Path,
        mut cancel: Option<watch::Receiver<bool>>,
    ) -> Result<Self, ChildError> {
        let mut command = Command::new(path);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        {
            command.process_group(0);
            // SAFETY: setpriority is async-signal-safe and touches only the child process.
            unsafe {
                command.pre_exec(|| {
                    let current = libc::getpriority(libc::PRIO_PROCESS, 0);
                    if libc::setpriority(libc::PRIO_PROCESS, 0, (current + 10).min(19)) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        // A freshly installed executable can briefly be held open by another fork. Match the
        // host's Git spawn retry; every error other than ETXTBSY is returned immediately.
        let mut child = tokio::select! {
            biased;
            _ = async {
                match cancel.as_mut() {
                    Some(cancel) => { if !*cancel.borrow() { let _ = cancel.changed().await; } },
                    None => std::future::pending::<()>().await,
                }
            } => return Err(ChildError::StartupStopped),
            result = spawn_retry(|| command.spawn()) => result?,
        };
        let input = child.stdin.take().ok_or(ChildError::Protocol)?;
        let output = BufReader::new(child.stdout.take().ok_or(ChildError::Protocol)?);
        let mut session = Self {
            child,
            input,
            output,
        };
        let handshake = async {
            let hello = session.read_frame().await?;
            if hello["t"] != "hello" || hello["version"] != 1 {
                return Err(ChildError::Protocol);
            }
            session.send(&json!({"t":"boot", "version":1})).await?;
            let ready = session.read_frame().await?;
            if ready["t"] != "ready" || ready["version"] != 1 {
                return Err(ChildError::Protocol);
            }
            Ok(())
        };
        let stopped = async {
            match cancel.as_mut() {
                Some(cancel) => {
                    if !*cancel.borrow() {
                        let _ = cancel.changed().await;
                    }
                }
                None => std::future::pending::<()>().await,
            }
        };
        let boot = async {
            tokio::select! { biased; _ = stopped => Err(ChildError::StartupStopped), result = handshake => result }
        };
        match timeout(STARTUP_TIMEOUT, boot).await {
            Ok(Ok(())) => Ok(session),
            Ok(Err(e)) => {
                session.kill().await;
                Err(e)
            }
            Err(_) => {
                session.kill().await;
                Err(ChildError::Deadline)
            }
        }
    }

    pub async fn kill(&mut self) {
        self.kill_group();
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }

    fn kill_group(&self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            // SAFETY: the child is the leader of its own process group.
            unsafe {
                libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
            }
        }
    }

    pub fn is_alive(&mut self) -> io::Result<bool> {
        Ok(self.child.try_wait()?.is_none())
    }

    async fn send(&mut self, frame: &Value) -> Result<(), ChildError> {
        let mut bytes = serde_json::to_vec(frame).map_err(|_| ChildError::Protocol)?;
        if bytes.len() as u64 > FRAME_LIMIT {
            return Err(ChildError::Protocol);
        }
        bytes.push(b'\n');
        self.input.write_all(&bytes).await?;
        self.input.flush().await?;
        Ok(())
    }

    async fn read_frame(&mut self) -> Result<Value, ChildError> {
        let mut line = Vec::new();
        let n = (&mut self.output)
            .take(FRAME_LIMIT + 2)
            .read_until(b'\n', &mut line)
            .await?;
        if n == 0 || n as u64 > FRAME_LIMIT + 1 || line.last() != Some(&b'\n') {
            return Err(ChildError::Protocol);
        }
        serde_json::from_slice(&line).map_err(|_| ChildError::Protocol)
    }

    /// Start the wall budget only after the child has completed its handshake.
    pub async fn run(&mut self, request: CellRequest<'_>) -> Result<Value, ChildError> {
        self.run_with_engine(
            request,
            "",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_with_engine(
        &mut self,
        request: CellRequest<'_>,
        thread: &str,
        engine: Option<std::sync::Arc<dyn super::app_port::AppEngine>>,
        tab_port: Option<std::sync::Arc<dyn super::relay::TabPort>>,
        secret_requests: Option<std::sync::Arc<crate::secrets::SecretRequests>>,
        bindings: std::sync::Arc<std::sync::Mutex<Bindings>>,
        landed: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<u64>>>,
        images: std::sync::Arc<std::sync::Mutex<Vec<super::app_port::AppImage>>>,
        actions: std::sync::Arc<std::sync::Mutex<super::supervisor::CellActions>>,
    ) -> Result<Value, ChildError> {
        let CellRequest {
            run_id,
            turn_id,
            cell_id,
            code,
            reset,
            limits,
            wall_ms,
        } = request;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ChildError::Protocol)?
            .as_millis();
        let deadline_ms = (now.min(u64::MAX as u128) as u64).saturating_add(wall_ms);
        let remaining = Duration::from_millis(wall_ms).saturating_add(BACKSTOP);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(wall_ms);
        let mut readiness: Option<super::app_port::AppReadiness> = None;
        let mut call_budget = CallBudget::default();
        // The cell's effective reply limits: its own lowering-only request, else the contract
        // defaults (the request was validated against the ceilings on the way in).
        let app_limits = {
            let defaults = super::app_port::AppLimits::default();
            let read = |key: &str, default: u32| {
                limits
                    .get(key)
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .map_or(default, |v| v.min(default))
            };
            super::app_port::AppLimits {
                tree_bytes: read("treeBytes", defaults.tree_bytes),
                return_bytes: read("returnBytes", defaults.return_bytes),
                image_bytes: read("imageBytes", defaults.image_bytes),
            }
        };
        // Call ids must strictly increase within a cell. The possibly-landed set is keyed by
        // id, so a reused id could otherwise let a later NotSent result erase an earlier call
        // that may have landed; a reused id is a protocol violation and ends the cell before
        // it is counted or reaches the engine.
        let mut last_call_id = 0u64;
        {
            let mut table = bindings.lock().unwrap();
            if table.turn != turn_id {
                table.turn = turn_id.into();
                table.refs.clear();
                table.tabs.clear();
            }
        }
        let work = async {
            self.send(&json!({"t":"cell", "runId":run_id, "turnId":turn_id, "cellId":cell_id, "code":code, "reset":reset, "limits":limits, "deadlineMs":deadline_ms})).await?;
            loop {
                let frame = self.read_frame().await?;
                if frame["cellId"] != cell_id {
                    return Err(ChildError::Protocol);
                }
                match frame["t"].as_str() {
                    Some("result") => return Ok(frame),
                    Some("call")
                        if frame["callId"].as_u64().is_some()
                            && frame["runId"] == run_id
                            && frame["turnId"] == turn_id =>
                    {
                        let id = frame["callId"].as_u64().ok_or(ChildError::Protocol)?;
                        if id <= last_call_id {
                            return Err(ChildError::Protocol);
                        }
                        last_call_id = id;
                        if !call_budget.admit() {
                            self.send(&json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"call_limit","message":"The screen cell call limit was reached.","effectStarted":false}})).await?;
                            continue;
                        }
                        // Tab calls go through the desktop relay; any other method on a tab
                        // target is not connected yet (never the app engine's).
                        let method_name = frame["method"].as_str().unwrap_or_default();
                        let tab_target = super::tabs::is_tab_target(&frame);
                        if let Some(method) = super::tabs::TabMethod::route(method_name, tab_target)
                        {
                            let call_id = frame["callId"].as_u64().ok_or(ChildError::Protocol)?;
                            // Only a call that can change the tab can have landed; a read that is
                            // stopped mid-wait is never counted.
                            if method.effecting() {
                                landed.lock().unwrap().insert(call_id);
                            }
                            actions.lock().unwrap().note_tab(method);
                            let ctx = super::tabs::TabCallCtx {
                                thread,
                                run_id,
                                turn_id,
                                deadline,
                                return_bytes: app_limits.return_bytes as usize,
                                image_bytes: app_limits.image_bytes as usize,
                                secrets: secret_requests.as_deref(),
                            };
                            let (body, may_have_landed) = super::tabs::call(
                                tab_port.as_deref(),
                                &ctx,
                                method,
                                &frame,
                                &bindings,
                                &images,
                            )
                            .await;
                            if !may_have_landed {
                                landed.lock().unwrap().remove(&call_id);
                            }
                            let mut reply =
                                json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                            reply
                                .as_object_mut()
                                .unwrap()
                                .extend(body.as_object().cloned().unwrap_or_default());
                            self.send(&reply).await?;
                            continue;
                        }
                        if tab_target {
                            self.send(&json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"unsupported","message":"This tab method is not connected yet; nothing was sent.","nextStep":"Use goto, back, forward, observe, logs or close on a tab for now.","effectStarted":false}})).await?;
                            continue;
                        }
                        let app = frame["method"]
                            .as_str()
                            .and_then(super::app_port::AppMethod::from_wire);
                        if let (Some(method), Some(engine)) = (app, engine.as_ref()) {
                            actions.lock().unwrap().note_app(method);
                            use super::app_port::{AppCallCtx, AppReadiness};
                            let thread_id = goat2_contracts::ThreadId::new(thread);
                            let ready = match &readiness {
                                Some(value) => value.clone(),
                                None => {
                                    let value = engine.readiness(&thread_id).await;
                                    readiness = Some(value.clone());
                                    value
                                }
                            };
                            let response = match ready {
                                AppReadiness::NotReady { code, next_step } => {
                                    json!({"error":{"code":code,"message":next_step,"nextStep":next_step,"effectStarted":false}})
                                }
                                AppReadiness::Ready => {
                                    let mut args = frame["args"]
                                        .as_array()
                                        .and_then(|a| a.first())
                                        .cloned()
                                        .unwrap_or_else(|| json!({}));
                                    let target = frame.get("targetRef");
                                    let argument_target = args.get("targetRef");
                                    let binding = bindings.lock().unwrap().resolve(
                                        turn_id,
                                        target,
                                        argument_target,
                                    );
                                    let targetless = matches!(
                                        method,
                                        super::app_port::AppMethod::ListApps
                                            | super::app_port::AppMethod::ListWindows
                                            | super::app_port::AppMethod::ListMenuBarExtras
                                            | super::app_port::AppMethod::BindApp
                                            | super::app_port::AppMethod::LaunchApp
                                    );
                                    if ((target.is_some() || argument_target.is_some())
                                        && binding.is_none())
                                        || (target.is_none() && !targetless)
                                    {
                                        self.send(&json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"stale_reference","message":"The app target is no longer valid.","effectStarted":false}})).await?;
                                        continue;
                                    }
                                    if let Some(args) = args.as_object_mut() {
                                        args.remove("targetRef");
                                        args.remove("debug");
                                    }
                                    let needs_binding =
                                        matches!(method, super::app_port::AppMethod::BindApp)
                                            || (matches!(
                                                method,
                                                super::app_port::AppMethod::LaunchApp
                                            ) && args["bind"] == true);
                                    // The ref the host accepted for this call, if any: the
                                    // engine's label and the only ref this reply may raise.
                                    let accepted = binding.and(target.cloned());
                                    let ctx = AppCallCtx {
                                        thread: thread_id,
                                        run_id: goat2_contracts::RunId::new(run_id),
                                        turn_id: turn_id.into(),
                                        cell_id: cell_id.into(),
                                        call_id: frame["callId"]
                                            .as_u64()
                                            .ok_or(ChildError::Protocol)?,
                                        binding,
                                        deadline,
                                        target_ref: accepted.clone(),
                                        limits: app_limits,
                                    };
                                    let call_id = ctx.call_id;
                                    landed.lock().unwrap().insert(call_id);
                                    let result = engine.call(ctx, method, args).await;
                                    let effect = match &result {
                                        Ok(reply) => reply.effect,
                                        Err(error) => error.effect(),
                                    };
                                    if !effect.may_have_landed() {
                                        landed.lock().unwrap().remove(&call_id);
                                    }
                                    match result {
                                        Ok(mut reply) => {
                                            bindings
                                                .lock()
                                                .unwrap()
                                                .learn(accepted.as_ref(), &reply.value);
                                            if needs_binding {
                                                let parsed = serde_json::from_value::<
                                                    super::app_port::AppBinding,
                                                >(
                                                    reply
                                                        .value
                                                        .get("binding")
                                                        .unwrap_or(&reply.value)
                                                        .clone(),
                                                );
                                                match parsed {
                                                    Ok(binding) => {
                                                        let id = crate::util::new_id("target");
                                                        let reference = json!({"kind":"app","environmentId":thread,"runId":run_id,"turnId":turn_id,"id":id,"generation":1});
                                                        bindings.lock().unwrap().mint(
                                                            id,
                                                            reference.clone(),
                                                            binding,
                                                        );
                                                        if let Some(object) =
                                                            reply.value.as_object_mut()
                                                        {
                                                            object.insert(
                                                                "targetRef".into(),
                                                                reference,
                                                            );
                                                        }
                                                    }
                                                    Err(_) => {
                                                        self.send(&json!({"t":"reply","cellId":cell_id,"callId":frame["callId"],"error":{"code":"invalid_binding","message":"The app engine returned an invalid binding.","effectStarted":reply.effect.may_have_landed()}})).await?;
                                                        continue;
                                                    }
                                                }
                                            }
                                            // Host backstop (owner ruling): a reply larger than
                                            // the cell's return limit is refused with a typed
                                            // error, never truncated; the effect still counts.
                                            let size = serde_json::to_vec(&reply.value)
                                                .map_or(usize::MAX, |bytes| bytes.len());
                                            if size > app_limits.return_bytes as usize {
                                                let landed = reply.effect.may_have_landed();
                                                json!({"error":{"code":"reply_too_large","message":"The app engine reply exceeded the cell's return limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                                            } else if let Some(image) = reply.image.take() {
                                                // A screenshot travels beside the value (v1
                                                // reply.image). It must name itself as the
                                                // value's imageRef, be png/jpeg, be new in this
                                                // cell and fit the cell's image budget; a refusal
                                                // keeps the call's effect.
                                                let landed = reply.effect.may_have_landed();
                                                let mut held = images.lock().unwrap();
                                                let total: usize =
                                                    held.iter().map(|i| i.bytes.len()).sum();
                                                let named = reply
                                                    .value
                                                    .get("imageRef")
                                                    .and_then(Value::as_str)
                                                    == Some(image.image_ref.as_str());
                                                let repeated = held
                                                    .iter()
                                                    .any(|i| i.image_ref == image.image_ref);
                                                if !image.well_formed() || !named || repeated {
                                                    json!({"error":{"code":"invalid_image","message":"The app engine returned an image that does not match its reply.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                                                } else if total.saturating_add(image.bytes.len())
                                                    > app_limits.image_bytes as usize
                                                {
                                                    json!({"error":{"code":"image_too_large","message":"The screenshot exceeded the cell's image limit.","effectStarted":landed,"safety":{"possibleCommit":landed}}})
                                                } else {
                                                    held.push(image);
                                                    json!({"result":{"v":reply.value}})
                                                }
                                            } else {
                                                json!({"result":{"v":reply.value}})
                                            }
                                        }
                                        Err(error) => {
                                            if error.code() == PERMISSION_PENDING {
                                                actions.lock().unwrap().permission_pending = true;
                                            }
                                            json!({"error":{"code":error.code(),"message":error.message(),"nextStep":error.next_step(),"effectStarted":error.effect().may_have_landed(),"safety":{"possibleCommit":error.effect().may_have_landed()}}})
                                        }
                                    }
                                }
                            };
                            let mut reply =
                                json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"]});
                            reply
                                .as_object_mut()
                                .unwrap()
                                .extend(response.as_object().unwrap().clone());
                            self.send(&reply).await?;
                            continue;
                        }
                        let error = if app.is_some() {
                            json!({"code":"computer_use_unavailable", "message":"Computer use is not available on this device yet", "effectStarted":false, "nextStep":"Computer use is not available on this device yet"})
                        } else {
                            json!({"code":"unavailable", "message":"screen targets are not connected yet", "effectStarted":false, "nextStep":"Connect a screen target."})
                        };
                        self.send(&json!({"t":"reply", "cellId":cell_id, "callId":frame["callId"], "error":error})).await?;
                    }
                    _ => return Err(ChildError::Protocol),
                }
            }
        };
        match timeout(remaining, work).await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(e)) => {
                self.kill().await;
                Err(e)
            }
            Err(_) => {
                self.kill().await;
                Err(ChildError::Deadline)
            }
        }
    }
}

impl Drop for ScreenChild {
    fn drop(&mut self) {
        self.kill_group();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    /// A child that speaks the frame protocol directly, so the host's own checks are tested
    /// without the real child's checks in front of them. The handshake (ready line) proves it
    /// started before the cell deadline is armed.
    fn protocol_child(dir: &std::path::Path, calls: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let body = format!(
            "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\n{calls}echo '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\"}}'\nread end\n"
        );
        let path = dir.join("protocol-child");
        let source = dir.join("protocol-child.src");
        std::fs::write(&source, body).unwrap();
        assert!(
            std::process::Command::new("cp")
                .arg(&source)
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    fn call_line(id: u64, method: &str, args: &str, target: Option<&str>) -> String {
        let target = target
            .map(|t| format!(",\"targetRef\":{t}"))
            .unwrap_or_default();
        format!(
            "echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":{id},\"method\":\"{method}\",\"args\":[{args}]{target}}}'\nread reply\n"
        )
    }

    async fn run_protocol_child(
        calls: &str,
    ) -> (
        Result<Value, ChildError>,
        std::sync::Arc<super::super::app_port::fake::FakeApp>,
        std::collections::BTreeSet<u64>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
        let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
        let mut child = ScreenChild::spawn(&protocol_child(dir.path(), calls))
            .await
            .unwrap();
        let result = child
            .run_with_engine(
                CellRequest {
                    run_id: "run",
                    turn_id: "turn",
                    cell_id: "cell",
                    code: "",
                    reset: false,
                    limits: json!({}),
                    wall_ms: 30_000,
                },
                "thread",
                Some(app.clone()),
                None,
                None,
                Default::default(),
                landed.clone(),
                Default::default(),
                Default::default(),
            )
            .await;
        let landed = landed.lock().unwrap().clone();
        (result, app, landed)
    }

    #[tokio::test]
    async fn a_reused_call_id_ends_the_cell_and_keeps_the_possibly_landed_call() {
        let calls = call_line(1, "launch_app", "{\"name\":\"X\"}", None)
            + &call_line(1, "list_apps", "{}", None);
        let (result, app, landed) = run_protocol_child(&calls).await;
        assert!(matches!(result, Err(ChildError::Protocol)), "{result:?}");
        assert_eq!(
            app.calls().len(),
            1,
            "the reused id never reaches the engine"
        );
        assert!(
            landed.contains(&1),
            "a later result cannot erase a possibly landed call"
        );
    }

    #[tokio::test]
    async fn the_host_refuses_a_seventeenth_call_from_a_child_without_its_own_limit() {
        let calls: String = (1..=17)
            .map(|id| call_line(id, "list_apps", "{}", None))
            .collect();
        let (result, app, _) = run_protocol_child(&calls).await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(app.calls().len(), 16);
    }

    #[tokio::test]
    async fn the_host_refuses_a_forged_target_from_a_child_without_its_own_checks() {
        let calls = call_line(
            1,
            "click",
            "{}",
            Some("{\"kind\":\"app\",\"id\":\"forged\"}"),
        ) + &call_line(2, "click", "{}", None);
        let (result, app, landed) = run_protocol_child(&calls).await;
        assert!(result.is_ok(), "{result:?}");
        assert!(
            app.calls().is_empty(),
            "no engine call for a forged or missing target"
        );
        assert!(landed.is_empty());
    }

    #[test]
    fn host_call_budget_refuses_seventeenth_call() {
        let mut budget = CallBudget::default();
        for _ in 0..16 {
            assert!(budget.admit());
        }
        assert!(!budget.admit());
        assert!(!budget.admit());
    }

    #[test]
    fn references_match_minted_fields_and_a_generation_the_engine_issued() {
        use super::super::app_port::AppBinding;
        let minted = json!({"kind":"app","environmentId":"t","runId":"r","turnId":"one","id":"opaque","generation":1});
        let at = |generation: u64| {
            let mut reference = minted.clone();
            reference["generation"] = json!(generation);
            reference
        };
        let mut table = Bindings {
            turn: "one".into(),
            ..Bindings::default()
        };
        table.mint(
            "opaque".into(),
            minted.clone(),
            AppBinding {
                pid: 2,
                window_id: 3,
            },
        );
        let ok = |table: &Bindings, reference: &Value| {
            table
                .resolve("one", Some(reference), Some(reference))
                .is_some()
        };
        assert!(ok(&table, &minted));
        assert!(
            !ok(&table, &at(2)),
            "a generation the engine never returned"
        );
        assert!(!ok(&table, &at(0)), "below the minted generation");
        // The engine raises it (v1: observe followed a sheet); older issued ones stay accepted.
        table.learn(Some(&minted), &json!({"targetRef": at(3)}));
        assert!(ok(&table, &at(3)));
        assert!(ok(&table, &at(2)));
        assert!(ok(&table, &minted));
        assert!(!ok(&table, &at(4)));
        // A raised ref for another turn teaches nothing; a lower one never lowers it.
        let mut other = at(9);
        other["turnId"] = json!("two");
        table.learn(Some(&minted), &json!({"observation": {"targetRef": other}}));
        table.learn(Some(&minted), &json!({"targetRef": at(2)}));
        assert!(!ok(&table, &at(9)));
        assert!(ok(&table, &at(3)));
        // Only the ref accepted for the call can be raised: a reply to a call on another
        // target, or to a targetless call, raises nothing (review P1).
        let other_minted = json!({"kind":"app","environmentId":"t","runId":"r","turnId":"one","id":"other","generation":1});
        table.mint(
            "other".into(),
            other_minted.clone(),
            AppBinding {
                pid: 4,
                window_id: 5,
            },
        );
        let mut other_raised = other_minted.clone();
        other_raised["generation"] = json!(7);
        table.learn(Some(&minted), &json!({"targetRef": other_raised}));
        table.learn(None, &json!({"targetRef": other_raised}));
        assert!(
            !ok(&table, &other_raised),
            "raised through another target's call"
        );
        table.learn(None, &json!({"targetRef": at(5)}));
        assert!(!ok(&table, &at(5)), "raised through a targetless call");
        table.learn(Some(&other_minted), &json!({"targetRef": other_raised}));
        assert!(ok(&table, &other_raised), "raised through its own call");
        // Every other field must equal the minted ref, the turn must match, and the frame's
        // targetRef must equal the one in the args.
        let mut forged = minted.clone();
        forged["kind"] = json!("tab");
        assert!(!ok(&table, &forged));
        assert!(!ok(&table, &json!({"id":"forged","generation":1})));
        assert!(table.resolve("two", Some(&minted), Some(&minted)).is_none());
        assert!(table.resolve("one", Some(&minted), Some(&at(3))).is_none());
    }

    /// Generation flow through the real dispatcher with a protocol-level child: bind, observe
    /// (the engine raises the generation), then input at the raised, an older issued and a
    /// never-issued generation.
    #[tokio::test]
    async fn the_host_follows_engine_generations_and_refuses_a_generation_never_issued() {
        use super::super::app_port::{AppMethod, Effect};
        let reference = |g: u32| {
            format!(
                r#"{{\"environmentId\":\"thread\",\"generation\":{g},\"id\":\"$ID\",\"kind\":\"app\",\"runId\":\"run\",\"turnId\":\"turn\"}}"#
            )
        };
        let call = |id: u32, method: &str, g: u32| {
            let r = reference(g);
            format!(
                r#"echo "{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":{id},\"method\":\"{method}\",\"args\":[{{\"targetRef\":{r}}}],\"targetRef\":{r}}}"
read reply
"#
            )
        };
        let calls = call_line(1, "bind_app", "{\"name\":\"X\"}", None)
            + r#"ID=$(printf '%s' "$reply" | sed -n 's/.*"id":"\(target[^"]*\)".*/\1/p')
"# + &call(2, "get_window_state", 1)
            + &call(3, "click", 2)
            + &call(4, "click", 1)
            + &call(5, "click", 3);
        let dir = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
        app.reply(
            AppMethod::BindApp,
            json!({"binding": {"pid": 1, "windowId": 2}}),
            Effect::NotSent,
        );
        app.bump_target_ref(AppMethod::GetWindowState);
        let mut child = ScreenChild::spawn(&protocol_child(dir.path(), &calls))
            .await
            .unwrap();
        let result = child
            .run_with_engine(
                CellRequest {
                    run_id: "run",
                    turn_id: "turn",
                    cell_id: "cell",
                    code: "",
                    reset: false,
                    limits: json!({}),
                    wall_ms: 30_000,
                },
                "thread",
                Some(app.clone()),
                None,
                None,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
        let calls = app.calls();
        let seen: Vec<_> = calls
            .iter()
            .map(|c| {
                (
                    c.method,
                    c.ctx
                        .target_ref
                        .as_ref()
                        .and_then(|r| r["generation"].as_u64()),
                )
            })
            .collect();
        assert_eq!(
            seen,
            vec![
                (AppMethod::BindApp, None),
                (AppMethod::GetWindowState, Some(1)),
                (AppMethod::Click, Some(2)),
                (AppMethod::Click, Some(1)),
            ],
            "generation 3 was never issued, so its click never reaches the engine"
        );
        let id = calls[1].ctx.target_ref.as_ref().unwrap()["id"]
            .as_str()
            .unwrap();
        assert!(id.starts_with("target"), "{id}");
        assert_eq!(
            calls[1].ctx.limits,
            super::super::app_port::AppLimits::default(),
            "no lowered limits: the contract defaults"
        );
        assert!(
            calls[1].args.get("targetRef").is_none(),
            "targetRef stays out of args"
        );
    }

    #[tokio::test]
    async fn app_calls_without_engine_explain_unavailability() {
        let mut child = ScreenChild::spawn(&crate::screen::test_support::ensure_helper())
            .await
            .unwrap();
        let result = child.run(CellRequest {
            run_id: "run", turn_id: "turn", cell_id: "cell",
            code: "try { return await screen.list_apps() } catch (e) { return ({code:e.code, nextStep:e.nextStep, nothingSent:e.nothingSent}) }",
            reset: false, limits: json!({}), wall_ms: 30_000,
        }).await.unwrap();
        assert_eq!(
            result["value"],
            json!({"code":"computer_use_unavailable", "nextStep":"Computer use is not available on this device yet", "nothingSent":true})
        );
    }

    #[tokio::test]
    async fn helper_has_own_process_group_and_lower_priority() {
        let mut child = ScreenChild::spawn(&crate::screen::test_support::ensure_helper())
            .await
            .unwrap();
        let pid = child.child.id().unwrap() as libc::pid_t;
        // SAFETY: querying the live child does not change process state.
        let (group, priority) = unsafe {
            (
                libc::getpgid(pid),
                libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t),
            )
        };
        child.kill().await;
        assert_eq!(group, pid);
        assert!(priority >= 10, "priority was {priority}");
    }

    /// The engine sees the cell's lowered limits, and a reply larger than the return limit is
    /// refused with a typed error that keeps whether the call may have acted.
    #[tokio::test]
    async fn app_calls_carry_the_cell_limits_and_oversized_replies_are_refused() {
        use super::super::app_port::{AppLimits, AppMethod, Effect};
        let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
        let calls = call_line(1, "list_apps", "{}", None)
            + record
            + &call_line(2, "launch_app", "{\"name\":\"X\"}", None)
            + record;
        let dir = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
        app.reply(
            AppMethod::ListApps,
            json!({"apps": "x".repeat(200)}),
            Effect::NotSent,
        );
        app.reply(
            AppMethod::LaunchApp,
            json!({"log": "y".repeat(200)}),
            Effect::Started,
        );
        let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
        let path = protocol_child(dir.path(), &calls);
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        let result = child
            .run_with_engine(
                CellRequest {
                    run_id: "run",
                    turn_id: "turn",
                    cell_id: "cell",
                    code: "",
                    reset: false,
                    limits: json!({"returnBytes": 64, "treeBytes": 512}),
                    wall_ms: 30_000,
                },
                "thread",
                Some(app.clone()),
                None,
                None,
                Default::default(),
                landed.clone(),
                Default::default(),
                Default::default(),
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
        let calls = app.calls();
        assert_eq!(calls.len(), 2);
        for call in &calls {
            assert_eq!(
                call.ctx.limits,
                AppLimits {
                    tree_bytes: 512,
                    return_bytes: 64,
                    image_bytes: goat2_contracts::screen_run::SCREEN_IMAGE_BYTES,
                }
            );
        }
        // The child wrote its result line only after recording every reply, so the file is complete.
        let replies: Vec<Value> = std::fs::read_to_string(path.with_extension("replies"))
            .or_else(|_| std::fs::read_to_string(format!("{}.replies", path.display())))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 2);
        assert_eq!(
            replies[0]["error"]["code"], "reply_too_large",
            "{}",
            replies[0]
        );
        assert_eq!(replies[0]["error"]["effectStarted"], false);
        assert_eq!(
            replies[1]["error"]["code"], "reply_too_large",
            "{}",
            replies[1]
        );
        assert_eq!(replies[1]["error"]["effectStarted"], true);
        assert!(landed.lock().unwrap().contains(&2));
        assert!(!landed.lock().unwrap().contains(&1));
    }

    /// Screenshot rules at the host: the image must name itself as the value's imageRef, be
    /// png or jpeg, be new in the cell and fit the cell's image budget; each refusal keeps the
    /// call's effect and nothing refused is held.
    #[tokio::test]
    async fn screenshots_are_checked_against_their_reply_and_the_cell_image_budget() {
        use super::super::app_port::{AppImage, AppMethod, Effect};
        let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
        let calls: String = (1..=4)
            .map(|id| call_line(id, "list_apps", "{}", None) + record)
            .chain(std::iter::once(
                call_line(5, "launch_app", "{\"name\":\"X\"}", None) + record,
            ))
            .collect();
        let image = |r: &str, mime: &'static str, len: usize| AppImage {
            image_ref: r.into(),
            mime_type: mime,
            bytes: vec![1; len],
        };
        let dir = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
        let list = |value: Value, img: AppImage| {
            app.reply_with_image(AppMethod::ListApps, value, img, Effect::NotSent)
        };
        list(json!({"imageRef":"a"}), image("a", "image/png", 4));
        list(json!({"imageRef":"x"}), image("b", "image/png", 1));
        list(json!({"imageRef":"c"}), image("c", "image/gif", 1));
        list(json!({"imageRef":"a"}), image("a", "image/jpeg", 1));
        app.reply_with_image(
            AppMethod::LaunchApp,
            json!({"imageRef":"d"}),
            image("d", "image/png", 8),
            Effect::Started,
        );
        let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
        let held = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let path = protocol_child(dir.path(), &calls);
        let mut child = ScreenChild::spawn(&path).await.unwrap();
        let result = child
            .run_with_engine(
                CellRequest {
                    run_id: "run",
                    turn_id: "turn",
                    cell_id: "cell",
                    code: "",
                    reset: false,
                    limits: json!({"imageBytes": 10}),
                    wall_ms: 30_000,
                },
                "thread",
                Some(app.clone()),
                None,
                None,
                Default::default(),
                landed.clone(),
                held.clone(),
                Default::default(),
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
        // The child wrote its result line only after recording every reply, so the file is complete.
        let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 5);
        assert_eq!(replies[0]["result"]["v"]["imageRef"], "a", "{}", replies[0]);
        for (reply, code, started) in [
            (&replies[1], "invalid_image", false),
            (&replies[2], "invalid_image", false),
            (&replies[3], "invalid_image", false),
            (&replies[4], "image_too_large", true),
        ] {
            assert_eq!(reply["error"]["code"], code, "{reply}");
            assert_eq!(reply["error"]["effectStarted"], started, "{reply}");
        }
        let held = held.lock().unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].image_ref, "a");
        assert!(landed.lock().unwrap().contains(&5));
    }
}
