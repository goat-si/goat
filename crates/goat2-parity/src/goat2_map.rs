//! Mapping of log evidence; aliases are resolved by the target harness.
use crate::{
    scenario::SendMode,
    trace::{Origin, QueueOp, RunEnd, TraceEvent},
};
use goat2_contracts::log::{
    DeliveredAs, DeliveryOutcome, InputMode, InputSource, LogEvent, ParsedLine, RunOutcome,
};

#[derive(Debug, thiserror::Error)]
pub enum MappingError {
    #[error("ambiguous input.changed for {0}")]
    Ambiguous(String),
    #[error("invalid log: {0}")]
    Invalid(#[from] serde_json::Error),
    #[error("unmapped id: {0}")]
    Unmapped(String),
}

/// A host literal read as the trace's enum of the same literals; an unknown one is unmapped.
fn literal<T: serde::de::DeserializeOwned>(
    what: &str,
    value: &impl serde::Serialize,
) -> Result<T, MappingError> {
    let raw = serde_json::to_value(value)?;
    serde_json::from_value(raw.clone()).map_err(|_| MappingError::Unmapped(format!("{what} {raw}")))
}

fn map_log_event(thread: &str, event: &LogEvent) -> Result<Vec<TraceEvent>, MappingError> {
    let thread = thread.to_owned();
    let mut out = Vec::new();
    match event {
        LogEvent::InputAccepted(e) => out.push(TraceEvent::InputAccepted {
            thread,
            input: e.input_id.to_string(),
            from: match &e.from {
                InputSource::User => Origin::User,
                InputSource::Child { .. } => Origin::Child,
                InputSource::System => Origin::System,
            },
            mode: match e.mode {
                InputMode::Steer => SendMode::Steer,
                InputMode::Followup | InputMode::Collect | InputMode::Unknown(_) => SendMode::Queue,
                InputMode::Interrupt => SendMode::Interrupt,
            },
            text: Some(e.text.clone()),
        }),
        LogEvent::InputChanged(e) => {
            if (e.text.is_none()
                && e.position.is_none()
                && e.mode.is_none()
                && e.cancelled.is_none())
                || e.mode.as_ref().is_some_and(|m| *m != InputMode::Steer)
                || e.cancelled == Some(false)
            {
                return Err(MappingError::Ambiguous(e.input_id.to_string()));
            }
            let mut add = |op, text, position| {
                out.push(TraceEvent::QueueChanged {
                    thread: thread.clone(),
                    input: e.input_id.to_string(),
                    op,
                    text,
                    position,
                })
            };
            if let Some(text) = &e.text {
                add(QueueOp::Edited, Some(text.clone()), None);
            }
            if let Some(position) = e.position {
                add(QueueOp::Reordered, None, Some(position));
            }
            if e.mode == Some(InputMode::Steer) {
                add(QueueOp::Promoted, None, None);
            }
            if e.cancelled == Some(true) {
                add(QueueOp::Cancelled, None, None);
            }
        }
        LogEvent::InputDelivered(e) => {
            if e.delivered_as == DeliveredAs::Steer && e.outcome == DeliveryOutcome::Accepted {
                out.push(TraceEvent::SteerApplied {
                    thread,
                    run: e.run_id.to_string(),
                    input: e.input_id.to_string(),
                });
            } else if e.outcome == DeliveryOutcome::Refused {
                // Fails closed: the engine refused the delivery and nothing was sent.
                out.push(TraceEvent::InputRefused {
                    thread,
                    input: e.input_id.to_string(),
                    code: "delivery_refused".into(),
                });
            }
        }
        LogEvent::RunStarted(e) => out.push(TraceEvent::RunStarted {
            thread,
            run: e.run_id.to_string(),
            inputs: e.input_ids.iter().map(ToString::to_string).collect(),
        }),
        LogEvent::RunFinished(e) => out.push(TraceEvent::RunFinished {
            thread,
            run: e.run_id.to_string(),
            status: match e.outcome {
                RunOutcome::Completed => RunEnd::Done,
                RunOutcome::Failed => RunEnd::Failed,
                RunOutcome::Interrupted => RunEnd::Interrupted,
                RunOutcome::KnownUnknown | RunOutcome::Unknown(_) => RunEnd::Unknown,
            },
            cause: e.reason.clone(),
        }),
        LogEvent::ChildStarted(e) => out.push(TraceEvent::ChildStarted {
            thread,
            child: e.child_thread_id.to_string(),
        }),
        LogEvent::ChildReported(e) => out.push(TraceEvent::ChildReported {
            thread,
            child: e.child_thread_id.to_string(),
            status: serde_json::to_value(&e.status)?
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        }),
        LogEvent::ThreadCreated(e) => out.push(TraceEvent::ThreadCreated {
            thread,
            thread_kind: literal("thread kind", &e.kind)?,
            side_chat_of: e.side_chat_of.as_ref().map(ToString::to_string),
            parent: e.parent.as_ref().map(|p| p.thread_id.to_string()),
            model: Some(e.engine.model_selection.model.clone()),
            runtime_mode: Some(literal("runtime mode", &e.engine.runtime_mode)?),
            provider: Some(e.engine.provider_instance_id.to_string()),
            cwd: Some(e.engine.cwd.clone()),
        }),
        // Only the archive field is trace evidence; the other changes are thread settings.
        LogEvent::ThreadChanged(e) => {
            if let Some(at) = &e.archived_at {
                out.push(TraceEvent::ThreadArchived {
                    thread,
                    archived: at.is_some(),
                    stamp: at.clone(),
                });
            }
        }
        LogEvent::RequestOpened(e) => out.push(TraceEvent::RequestOpened {
            thread,
            request: e.request_id.to_string(),
            request_kind: literal("request kind", &e.kind)?,
        }),
        LogEvent::RequestResolved(e) => out.push(TraceEvent::RequestResolved {
            thread,
            request: e.request_id.to_string(),
            outcome: literal("request outcome", &e.outcome)?,
        }),
        LogEvent::RunAccepted(_)
        | LogEvent::ItemCompleted(_)
        | LogEvent::UserNotified(_)
        | LogEvent::InputSteering(_)
        | LogEvent::Checkpoint(_) => {}
    }
    Ok(out)
}

/// Replace each raw archive time in `thread.archived` with `a1`, `a2`, ... in first-seen order
/// across all threads, so threads archived in one cascade share a stamp. Run it once over the
/// whole trace, in observation order, after [AliasMap::map] left the raw times in place.
pub fn alias_stamps(events: &mut [TraceEvent]) {
    let mut seen = std::collections::BTreeMap::<String, String>::new();
    for e in events {
        if let TraceEvent::ThreadArchived {
            stamp: Some(stamp), ..
        } = e
        {
            let next = format!("a{}", seen.len() + 1);
            *stamp = seen.entry(stamp.clone()).or_insert(next).clone();
        }
    }
}

/// Correlation state for a single parent thread. Register command request IDs and child IDs
/// before consuming the log. Run and wake aliases are assigned in observed order.
#[derive(Default)]
pub struct AliasMap {
    thread: Option<String>,
    pub requests: std::collections::BTreeMap<String, String>,
    request_modes: std::collections::BTreeMap<String, SendMode>,
    pub children: std::collections::BTreeMap<String, String>,
    /// Host thread ids of every scenario thread, for `sideChatOf` and `parent`.
    threads: std::collections::BTreeMap<String, String>,
    /// The run's workspace folder, written `<workspace>` in a `thread.created` cwd.
    workspace: Option<String>,
    /// Host request ids by alias `q1`, `q2`, ... in open order.
    asks: std::collections::BTreeMap<String, String>,
    inputs: std::collections::BTreeMap<String, String>,
    runs: std::collections::BTreeMap<String, String>,
    wakes: std::collections::BTreeMap<String, (String, String)>,
    bound_wakes: std::collections::BTreeMap<String, (String, String, String)>,
    child_inputs: std::collections::BTreeMap<String, (String, String)>,
    run_count: usize,
    /// Runs started and not yet finished, for the idle-thread steer rule in [AliasMap::map].
    active_runs: std::collections::BTreeSet<String>,
    wake_count: usize,
    child_counts: std::collections::BTreeMap<String, usize>,
}
impl AliasMap {
    pub fn register_request(&mut self, request_id: impl Into<String>, alias: impl Into<String>) {
        self.requests.insert(request_id.into(), alias.into());
    }
    /// Specify the scenario send mode when a log mode alone cannot distinguish start and queue.
    pub fn register_request_mode(
        &mut self,
        request_id: impl Into<String>,
        alias: impl Into<String>,
        mode: SendMode,
    ) {
        let id = request_id.into();
        self.requests.insert(id.clone(), alias.into());
        self.request_modes.insert(id, mode);
    }
    pub fn register_child(&mut self, id: impl Into<String>, alias: impl Into<String>) {
        self.children.insert(id.into(), alias.into());
    }
    /// Name a scenario thread's host id, for the thread references of `thread.created`.
    pub fn register_thread(&mut self, id: impl Into<String>, alias: impl Into<String>) {
        self.threads.insert(id.into(), alias.into());
    }
    /// Name the run's workspace folder: a `thread.created` cwd at or under it is written
    /// `<workspace>` (or `<workspace>/sub`); any other cwd is kept as the host logged it.
    pub fn register_workspace(&mut self, path: impl Into<String>) {
        self.workspace = Some(path.into());
    }
    fn placeholder(&self, cwd: &str) -> String {
        let Some(workspace) = self.workspace.as_deref().map(|w| w.trim_end_matches('/')) else {
            return cwd.to_owned();
        };
        match cwd.strip_prefix(workspace) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => {
                format!("<workspace>{}", rest.trim_end_matches('/'))
            }
            _ => cwd.to_owned(),
        }
    }
    fn thread_alias(&self, id: &str) -> Result<String, MappingError> {
        self.threads
            .get(id)
            .cloned()
            .ok_or_else(|| MappingError::Unmapped(format!("thread {id}")))
    }
    fn ask(&self, id: &str) -> Result<String, MappingError> {
        self.asks
            .get(id)
            .cloned()
            .ok_or_else(|| MappingError::Unmapped(format!("request {id}")))
    }
    /// Bind a child input to a previously observed child.reported wake using harness evidence.
    pub fn bind_child_input(
        &mut self,
        input_id: impl Into<String>,
        wake: &str,
    ) -> Result<(), MappingError> {
        let (child, input_alias) = self
            .wakes
            .remove(wake)
            .ok_or_else(|| MappingError::Unmapped(wake.into()))?;
        let input_id = input_id.into();
        if self.bound_wakes.contains_key(&input_id) || self.inputs.contains_key(&input_id) {
            self.wakes.insert(wake.into(), (child, input_alias));
            return Err(MappingError::Ambiguous(input_id));
        }
        self.bound_wakes
            .insert(input_id, (child, wake.into(), input_alias));
        Ok(())
    }
    fn input(&self, id: &str) -> Result<String, MappingError> {
        self.inputs
            .get(id)
            .cloned()
            .ok_or_else(|| MappingError::Unmapped(id.into()))
    }
    fn run(&self, id: &str) -> Result<String, MappingError> {
        self.runs
            .get(id)
            .cloned()
            .ok_or_else(|| MappingError::Unmapped(id.into()))
    }
    fn child(&self, id: &str) -> Result<String, MappingError> {
        self.children
            .get(id)
            .cloned()
            .ok_or_else(|| MappingError::Unmapped(id.into()))
    }
    pub fn map(&mut self, thread: &str, event: &LogEvent) -> Result<Vec<TraceEvent>, MappingError> {
        use crate::trace::WakeState;
        match &self.thread {
            Some(owner) if owner != thread => {
                return Err(MappingError::Unmapped(format!(
                    "thread {thread} (aliases belong to {owner})"
                )));
            }
            None => self.thread = Some(thread.to_owned()),
            _ => {}
        }
        let mut wake = Vec::new();
        match event {
            LogEvent::InputAccepted(e) => {
                let alias = match &e.from {
                    InputSource::Child { thread_id } => {
                        let child = self.child(thread_id.as_str())?;
                        let (bound_child, wake_alias, input_alias) = self
                            .bound_wakes
                            .remove(e.input_id.as_str())
                            .ok_or_else(|| {
                                MappingError::Unmapped(format!("wake input {}", e.input_id))
                            })?;
                        if bound_child != child {
                            return Err(MappingError::Unmapped(e.input_id.to_string()));
                        }
                        self.child_inputs
                            .insert(e.input_id.to_string(), (child.clone(), wake_alias));
                        input_alias
                    }
                    _ => self
                        .requests
                        .get(&e.client_request_id)
                        .cloned()
                        .ok_or_else(|| MappingError::Unmapped(e.client_request_id.clone()))?,
                };
                self.inputs.insert(e.input_id.to_string(), alias);
            }
            LogEvent::ChildReported(e) => {
                let child = self.child(e.child_thread_id.as_str())?;
                let count = self.child_counts.entry(child.clone()).or_default();
                *count += 1;
                let input_alias = format!("{child}#{count}");
                self.wake_count += 1;
                self.wakes
                    .insert(format!("w{}", self.wake_count), (child, input_alias));
            }
            LogEvent::RunStarted(e) => {
                if !self.runs.contains_key(e.run_id.as_str()) {
                    self.run_count += 1;
                    self.runs
                        .insert(e.run_id.to_string(), format!("r{}", self.run_count));
                }
                for input in &e.input_ids {
                    if let Some((child, w)) = self.child_inputs.get(input.as_str()) {
                        wake.push(TraceEvent::ParentWoken {
                            thread: thread.into(),
                            child: child.clone(),
                            wake: w.clone(),
                            state: WakeState::Started,
                            run: Some(self.run(e.run_id.as_str())?),
                        });
                    }
                }
            }
            LogEvent::RequestOpened(e) if !self.asks.contains_key(e.request_id.as_str()) => {
                let alias = format!("q{}", self.asks.len() + 1);
                self.asks.insert(e.request_id.to_string(), alias);
            }
            LogEvent::InputDelivered(e)
                if e.delivered_as == DeliveredAs::Steer
                    && e.outcome == DeliveryOutcome::Accepted =>
            {
                if let Some((child, w)) = self.child_inputs.get(e.input_id.as_str()) {
                    wake.push(TraceEvent::ParentWoken {
                        thread: thread.into(),
                        child: child.clone(),
                        wake: w.clone(),
                        state: WakeState::Steered,
                        run: Some(self.run(e.run_id.as_str())?),
                    });
                }
            }
            _ => {}
        }
        match event {
            LogEvent::RunStarted(e) => {
                self.active_runs.insert(e.run_id.to_string());
            }
            LogEvent::RunFinished(e) => {
                self.active_runs.remove(e.run_id.as_str());
            }
            _ => {}
        }
        let mut result = map_log_event(thread, event)?;
        if let (LogEvent::InputAccepted(source), Some(TraceEvent::InputAccepted { mode, .. })) =
            (event, result.first_mut())
        {
            // Only followup/collect need the requested start/queue distinction. The substitution is
            // limited to a start or queue request: an observed steer/interrupt, or a requested
            // steer/interrupt observed as followup/collect, keeps the observed mode so the
            // contradiction with the request shows up in compare.
            // GOAT 2 logs a thread's first input (start_thread) and any steer to an idle thread as
            // steer; with no active run it starts a run, which is the scenario's start.
            if source.mode == InputMode::Steer
                && self.active_runs.is_empty()
                && self.request_modes.get(&source.client_request_id) == Some(&SendMode::Start)
            {
                *mode = SendMode::Start;
            }
            if matches!(source.mode, InputMode::Followup | InputMode::Collect) {
                if let Some(requested) = self.request_modes.get(&source.client_request_id) {
                    if matches!(requested, SendMode::Start | SendMode::Queue) {
                        *mode = requested.clone();
                    }
                } else if !matches!(source.from, InputSource::Child { .. }) {
                    return Err(MappingError::Ambiguous(source.input_id.to_string()));
                }
            }
        }
        for e in &mut result {
            use TraceEvent::*;
            match e {
                InputAccepted { input, .. }
                | InputRefused { input, .. }
                | QueueChanged { input, .. } => *input = self.input(input)?,
                RunStarted { run, inputs, .. } => {
                    *run = self.run(run)?;
                    for input in inputs {
                        *input = self.input(input)?;
                    }
                }
                SteerApplied { run, input, .. } => {
                    *run = self.run(run)?;
                    *input = self.input(input)?;
                }
                RunFinished { run, .. } => *run = self.run(run)?,
                ChildStarted { child, .. } | ChildReported { child, .. } => {
                    *child = self.child(child)?
                }
                ThreadCreated {
                    side_chat_of,
                    parent,
                    cwd,
                    ..
                } => {
                    for id in side_chat_of.iter_mut().chain(parent.iter_mut()) {
                        *id = self.thread_alias(id)?;
                    }
                    if let Some(cwd) = cwd {
                        *cwd = self.placeholder(cwd);
                    }
                }
                RequestOpened { request, .. } | RequestResolved { request, .. } => {
                    *request = self.ask(request)?
                }
                ThreadArchived { .. } => {}
                ParentWoken { .. }
                | ToolResult { .. }
                | HostRestarted { .. }
                | CommandRefused { .. }
                | NeedsCount { .. }
                | TerminalRefused { .. } => {
                    unreachable!("not produced by log mapper")
                }
            }
        }
        result.extend(wake);
        Ok(result)
    }
    pub fn map_line(
        &mut self,
        thread: &str,
        line: &str,
        incomplete: &mut bool,
    ) -> Result<Vec<TraceEvent>, MappingError> {
        match goat2_contracts::parse_log_line(line)? {
            ParsedLine::Known(line) => self.map(thread, &line.event),
            ParsedLine::Unknown { .. } => {
                *incomplete = true;
                Ok(Vec::new())
            }
        }
    }
}
