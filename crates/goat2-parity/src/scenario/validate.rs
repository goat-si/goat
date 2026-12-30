use std::collections::{BTreeMap, BTreeSet};

use super::step::{RESTART_PAUSE_MAX_MS, Step, check_terminal_step, step_id, terminal_step};
use super::types::{
    Engine, INPUT_CREATING_PATHS, PROVIDERS_FILE, Scenario, Stream, SupportStatus, ThreadKind,
};

/// A scenario loaded from disk, with replay streams validated against their provenance.
#[derive(Debug)]
pub struct LoadedScenario {
    pub dir: std::path::PathBuf,
    pub scenario: Scenario,
    pub outbound_counts: BTreeMap<String, usize>,
    /// Per stream, how many of its expected frames come after a `process_may_stop` point: GOAT
    /// may stop the agent before sending them (none for most streams).
    pub outbound_may_skip: BTreeMap<String, usize>,
}

impl LoadedScenario {
    pub fn load(dir: &std::path::Path) -> Result<Self, String> {
        let data = std::fs::read(dir.join("scenario.json")).map_err(|e| e.to_string())?;
        let scenario: Scenario = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
        Self::validate(dir, scenario)
    }

    /// The scenario replayed against another provider: `providers.json` beside `scenario.json`
    /// maps a provider name to the stream (engine, transcript, provenance) that answers the
    /// scenario's engine turns in its place. The scenario's one stream is swapped for that one
    /// (named after the provider), so the steps and the host-level expectation stay the same. A
    /// provider variant replays a session written for GOAT 2, which v1 never ran: its v1 target is
    /// unsupported.
    pub fn load_for_provider(dir: &std::path::Path, provider: &str) -> Result<Self, String> {
        let data = std::fs::read(dir.join("scenario.json")).map_err(|e| e.to_string())?;
        let mut scenario: Scenario = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
        let variants = std::fs::read(dir.join(PROVIDERS_FILE))
            .map_err(|e| format!("{PROVIDERS_FILE}: {e}"))?;
        let mut variants: BTreeMap<String, Stream> =
            serde_json::from_slice(&variants).map_err(|e| format!("{PROVIDERS_FILE}: {e}"))?;
        let stream = variants
            .remove(provider)
            .ok_or_else(|| format!("{PROVIDERS_FILE} has no stream for provider {provider}"))?;
        let mut names = scenario.streams.keys();
        let (Some(base), None) = (names.next().cloned(), names.next()) else {
            return Err("a provider variant swaps the scenario's only stream".into());
        };
        for thread in scenario.threads.values_mut() {
            if thread.stream.as_deref() == Some(base.as_str()) {
                thread.stream = Some(provider.to_owned());
            }
        }
        scenario.streams = BTreeMap::from([(provider.to_owned(), stream)]);
        scenario.targets.insert(
            "v1".into(),
            serde_json::from_value(serde_json::json!({
                "status": "unsupported",
                "reason": format!("provider variant {provider}: a session written for GOAT 2"),
            }))
            .map_err(|e| e.to_string())?,
        );
        Self::validate(dir, scenario)
    }

    fn validate(dir: &std::path::Path, scenario: Scenario) -> Result<Self, String> {
        if scenario.v != 1 {
            return Err("scenario version must be 1".into());
        }
        if scenario.v1_refs.is_empty() {
            return Err("v1Refs must cite at least one v1 source".into());
        }
        let root = dir.canonicalize().map_err(|e| e.to_string())?;
        let counts = validate_streams(&root, &scenario)?;
        validate_threads(&scenario)?;
        let steps = validate_steps(&scenario)?;
        validate_targets(&scenario, &steps.ids)?;
        validate_expectations(&scenario, &steps.inputs, &steps.all_calls, &steps.ids)?;
        Ok(Self {
            dir: root,
            scenario,
            outbound_counts: counts.outbound_counts,
            outbound_may_skip: counts.outbound_may_skip,
        })
    }
}

struct StreamCounts {
    outbound_counts: BTreeMap<String, usize>,
    outbound_may_skip: BTreeMap<String, usize>,
}

struct ValidatedSteps<'a> {
    ids: BTreeSet<&'a String>,
    all_calls: BTreeSet<&'a String>,
    inputs: BTreeSet<&'a String>,
}

fn validate_streams(root: &std::path::Path, scenario: &Scenario) -> Result<StreamCounts, String> {
    use crate::transcript;
    let mut outbound_counts = BTreeMap::new();
    let mut outbound_may_skip = BTreeMap::new();
    for (name, stream) in &scenario.streams {
        let path = root
            .join(&stream.transcript)
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if !path.starts_with(root.join("transcripts")) {
            return Err(format!("transcript escapes transcripts/: {name}"));
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        transcript::verify_hash(&bytes, &stream.provenance.sha256).map_err(|e| e.to_string())?;
        if stream.provenance.transform.is_none()
            && stream.provenance.sha256 != stream.provenance.source_sha256
        {
            return Err(format!("untransformed source hash differs: {name}"));
        }
        if let Some(authored) = &stream.provenance.authored {
            if stream.provenance.transform.is_some() || stream.provenance.recorded.is_some() {
                return Err(format!(
                    "a written session is neither a transform nor a recording: {name}"
                ));
            }
            if matches!(stream.engine, Engine::Codex) {
                return Err(format!(
                    "Codex sessions are recorded, never written by hand: {name}"
                ));
            }
            let own = format!(
                "crates/goat2-parity/scenarios/{}/{}",
                root.file_name().unwrap_or_default().to_string_lossy(),
                stream.transcript
            );
            if stream.provenance.source != own {
                return Err(format!("a written session names itself ({own}): {name}"));
            }
            if authored.follows.is_empty()
                || authored.follows.iter().any(|f| f.trim().is_empty())
                || authored.reason.trim().is_empty()
            {
                return Err(format!(
                    "a written session cites what it follows and why: {name}"
                ));
            }
            if scenario
                .targets
                .get("v1")
                .is_some_and(|t| t.status == SupportStatus::Supported)
            {
                return Err(format!(
                    "v1 cannot be supported on a session written for GOAT 2: {name}"
                ));
            }
        } else if stream.provenance.recorded.is_some() {
            if stream.provenance.transform.is_some() {
                return Err(format!("a recording is not a transform: {name}"));
            }
            if !stream
                .provenance
                .source
                .starts_with("crates/goat2-parity/v1-runner/")
            {
                return Err(format!("a recording names its v1-runner driver: {name}"));
            }
        } else if let Some(v1) = std::env::var_os("GOAT_V1_ROOT") {
            let source_root = std::path::PathBuf::from(v1)
                .canonicalize()
                .map_err(|e| e.to_string())?;
            let source = source_root
                .join(&stream.provenance.source)
                .canonicalize()
                .map_err(|e| e.to_string())?;
            if !source.starts_with(&source_root) {
                return Err("source escapes v1 root".into());
            }
            transcript::verify_hash(
                &std::fs::read(source).map_err(|e| e.to_string())?,
                &stream.provenance.source_sha256,
            )
            .map_err(|e| e.to_string())?;
        }
        let records = transcript::parse(&bytes).map_err(|e| e.to_string())?;
        match stream.engine {
            Engine::Acp { .. } => {
                crate::fake_acp::sessions(&bytes).map_err(|e| format!("{name}: {e}"))?;
            }
            Engine::Claude | Engine::Pi => {
                crate::fake_claude::sessions(&bytes).map_err(|e| format!("{name}: {e}"))?;
            }
            Engine::Codex => {}
        }
        outbound_counts.insert(name.clone(), transcript::outbound_count(&records));
        outbound_may_skip.insert(
            name.clone(),
            transcript::outbound_after_stop_points(&records),
        );
    }
    Ok(StreamCounts {
        outbound_counts,
        outbound_may_skip,
    })
}

fn validate_threads(scenario: &Scenario) -> Result<(), String> {
    for (name, thread) in &scenario.threads {
        if thread
            .stream
            .as_ref()
            .is_some_and(|s| !scenario.streams.contains_key(s))
        {
            return Err(format!("unknown stream for {name}"));
        }
        if thread.absent && (thread.stream.is_some() || thread.parent.is_some()) {
            return Err(format!("absent thread {name} has no stream or parent"));
        }
        if thread
            .parent
            .as_ref()
            .is_some_and(|p| !scenario.threads.contains_key(p))
        {
            return Err(format!("unknown parent for {name}"));
        }
    }
    Ok(())
}

fn validate_steps(scenario: &Scenario) -> Result<ValidatedSteps<'_>, String> {
    let mut ids = BTreeSet::new();
    let mut calls = BTreeSet::new();
    let mut all_calls = BTreeSet::new();
    let mut inputs = BTreeSet::new();
    let mut started = BTreeSet::new();
    let mut remote_started = BTreeSet::new();
    for step in &scenario.steps {
        let (id, thread) = match step {
            Step::RemoteWorkerStart { id, thread, .. } => {
                if !remote_started.insert(thread) {
                    return Err(format!("remote worker {thread} started twice"));
                }
                (id, Some(thread))
            }
            Step::RemoteWorkerStop { id, thread } => {
                if !remote_started.contains(thread) {
                    return Err(format!("remote worker {thread} not started"));
                }
                (id, Some(thread))
            }
            Step::Send {
                id, thread, input, ..
            } => {
                if !inputs.insert(input) {
                    return Err(format!("duplicate input {input}"));
                }
                if scenario
                    .threads
                    .get(thread)
                    .is_some_and(|t| t.stream.is_none())
                {
                    return Err(format!("send {id}: thread {thread} has no stream"));
                }
                (id, Some(thread))
            }
            Step::Start {
                id,
                thread,
                kind,
                side_chat_of,
                input,
                text,
                ..
            } => {
                let decl = scenario
                    .threads
                    .get(thread)
                    .ok_or_else(|| format!("unknown thread for step {id}"))?;
                if !started.insert(thread) {
                    return Err(format!("thread {thread} is started twice"));
                }
                if &decl.kind != kind {
                    return Err(format!("start {id}: kind differs from thread {thread}"));
                }
                if side_chat_of
                    .as_ref()
                    .is_some_and(|s| !scenario.threads.contains_key(s))
                {
                    return Err(format!("start {id}: unknown sideChatOf"));
                }
                if input.is_some() != text.is_some() {
                    return Err(format!("start {id}: input and text go together"));
                }
                if let Some(input) = input
                    && !inputs.insert(input)
                {
                    return Err(format!("duplicate input {input}"));
                }
                if text.is_some() && decl.stream.is_none() {
                    return Err(format!("start {id}: thread {thread} has no stream"));
                }
                (id, Some(thread))
            }
            Step::Archive { id, thread, .. } => (id, Some(thread)),
            Step::Resolve {
                id,
                thread,
                request,
                ..
            } => {
                if !request_alias(request) {
                    return Err(format!("resolve {id}: request must be q1, q2, ..."));
                }
                (id, Some(thread))
            }
            Step::QueueEdit {
                id, thread, input, ..
            }
            | Step::QueueCancel { id, thread, input }
            | Step::QueuePromote { id, thread, input } => {
                if !inputs.contains(input) {
                    return Err(format!("unknown input {input}"));
                }
                (id, Some(thread))
            }
            Step::QueueReorder { id, thread, order } => {
                if order.iter().any(|i| !inputs.contains(i)) {
                    return Err("unknown queue input".into());
                }
                (id, Some(thread))
            }
            Step::Await { id, thread, .. } | Step::Interrupt { id, thread, .. } => {
                (id, Some(thread))
            }
            Step::Mcp {
                id,
                caller,
                path,
                call,
                wait,
                ..
            } => {
                if !all_calls.insert(call) {
                    return Err(format!("duplicate call {call}"));
                }
                if !*wait {
                    calls.insert(call);
                }
                // A call that puts a message in a thread names that input after itself.
                if INPUT_CREATING_PATHS.contains(&path.as_str()) && !inputs.insert(call) {
                    return Err(format!("duplicate input {call}"));
                }
                (id, Some(caller))
            }
            Step::AwaitCall { id, call, .. } => {
                if !calls.contains(call) {
                    return Err(format!("unknown async call {call}"));
                }
                (id, None)
            }
            Step::RestartHost {
                id,
                stop,
                pause_ms,
                auto_settle_after_secs,
            } => {
                if pause_ms.is_some_and(|ms| ms > RESTART_PAUSE_MAX_MS) {
                    return Err(format!(
                        "restart {id}: pauseMs is longer than {RESTART_PAUSE_MAX_MS}"
                    ));
                }
                // The v1 runner restarts its runtime without these (no wall-clock pause,
                // no settlement service), so a v1 run would silently drop them.
                let host_settings =
                    stop.is_some() || pause_ms.is_some() || auto_settle_after_secs.is_some();
                if host_settings
                    && scenario
                        .targets
                        .get("v1")
                        .is_some_and(|t| t.status == SupportStatus::Supported)
                {
                    return Err(format!(
                        "restart {id}: stop, pauseMs and autoSettleAfterSecs are GOAT 2 host settings the v1 runner does not apply"
                    ));
                }
                (id, None)
            }
            Step::AdvanceClock { id, .. } | Step::ReleaseGate { id, .. } => (id, None),
            Step::TerminalInput { id, thread, .. }
            | Step::TerminalResize { id, thread, .. }
            | Step::TerminalSubscribe { id, thread, .. }
            | Step::TerminalOpen { id, thread, .. } => {
                check_terminal_step(step)?;
                // GOAT 2's terminal_open needs the thread's card, so its thread runs first.
                if scenario.threads.contains_key(thread) && !started.contains(thread) {
                    return Err(format!(
                        "{id}: thread {thread} is not started by an earlier step"
                    ));
                }
                (id, Some(thread))
            }
        };
        if !ids.insert(id) {
            return Err(format!("duplicate step id {id}"));
        }
        if thread.is_some_and(|t| !scenario.threads.contains_key(t)) {
            return Err(format!("unknown thread for step {id}"));
        }
        if thread.is_some_and(|t| scenario.threads[t].absent) {
            return Err(format!("step {id} targets an absent thread"));
        }
    }
    if scenario.steps.iter().any(|s| {
        matches!(
            s,
            Step::RemoteWorkerStart { .. } | Step::RemoteWorkerStop { .. }
        )
    }) && (!scenario.streams.is_empty()
        || scenario.threads.len() != 1
        || scenario.steps.iter().any(|s| {
            !matches!(
                s,
                Step::RemoteWorkerStart { .. } | Step::RemoteWorkerStop { .. }
            )
        }))
    {
        return Err(
            "remote worker scenarios need one thread, no streams, and only remote worker steps"
                .into(),
        );
    }
    // The v1 terminal driver takes start and terminal steps only, without a recording.
    if scenario.steps.iter().any(|s| terminal_step(s).is_some()) {
        if !scenario.streams.is_empty() {
            return Err("terminal steps need a scenario without streams".into());
        }
        if let Some(other) = scenario
            .steps
            .iter()
            .find(|s| terminal_step(s).is_none() && !matches!(s, Step::Start { .. }))
        {
            return Err(format!(
                "terminal steps go with start steps only, not {}",
                step_id(other)
            ));
        }
    }
    Ok(ValidatedSteps {
        ids,
        all_calls,
        inputs,
    })
}

fn validate_targets(scenario: &Scenario, ids: &BTreeSet<&String>) -> Result<(), String> {
    for (name, target) in &scenario.targets {
        if target.status != SupportStatus::Supported
            && target.reason.as_deref().is_none_or(|s| s.trim().is_empty())
        {
            return Err(format!("{name} needs reason"));
        }
        if target.expect.is_some()
            && target
                .decision
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
        {
            return Err(format!("{name} override needs decision"));
        }
        if !target.unsupported_steps.is_empty() && name != "v1" {
            return Err(format!(
                "{name}: unsupportedSteps is read only by the v1 runner"
            ));
        }
        // Only the v1 thread driver reads unsupportedSteps; the replay and MCP drivers
        // (scenarios with streams) would run every step anyway.
        if !target.unsupported_steps.is_empty() && !scenario.streams.is_empty() {
            return Err(format!(
                "{name}: unsupportedSteps needs a scenario without streams (only the thread driver reads it)"
            ));
        }
        for (step, reason) in &target.unsupported_steps {
            if !ids.contains(step) {
                return Err(format!("{name}: unknown unsupported step {step}"));
            }
            if reason.trim().is_empty() {
                return Err(format!("{name}: unsupported step {step} needs a reason"));
            }
            // v1 has no command for a worker or bot start; every other step is one v1 can
            // drive (or refuse), so skipping it would hide v1's behaviour.
            let skippable = scenario.steps.iter().any(|s| {
                matches!(s, Step::Start { id, kind: ThreadKind::Worker | ThreadKind::Bot, .. } if id == step)
            });
            if !skippable {
                return Err(format!(
                    "{name}: unsupported step {step} is not a worker or bot start"
                ));
            }
            let expect = target.expect.as_ref().unwrap_or(&scenario.expect);
            if expect.threads.values().flatten().any(|e| {
                matches!(&e.event, crate::trace::TraceEvent::CommandRefused { command, .. } if command == step)
            }) {
                return Err(format!(
                    "{name}: expectation names unsupported step {step}"
                ));
            }
        }
    }
    Ok(())
}

/// `q1`, `q2`, ...: a request alias in open order.
fn request_alias(s: &str) -> bool {
    s.strip_prefix('q')
        .is_some_and(|n| !n.starts_with('0') && n.parse::<u32>().is_ok_and(|n| n > 0))
}

fn validate_expectations(
    s: &Scenario,
    inputs: &BTreeSet<&String>,
    calls: &BTreeSet<&String>,
    steps: &BTreeSet<&String>,
) -> Result<(), String> {
    for expect in
        std::iter::once(&s.expect).chain(s.targets.values().filter_map(|t| t.expect.as_ref()))
    {
        let mut ids = BTreeSet::new();
        for (thread, events) in &expect.threads {
            if s.threads.get(thread).is_none_or(|t| t.absent) {
                return Err(format!("unknown expected thread {thread}"));
            }
            for e in events {
                if !ids.insert(e.id.clone()) {
                    return Err(format!("duplicate expected id {}", e.id));
                }
                if crate::compare::thread(&e.event) != thread
                    || !expect.exhaustive.contains(&crate::compare::kind(&e.event))
                {
                    return Err(format!("invalid expected event {}", e.id));
                }
                use crate::trace::TraceEvent::*;
                let input_refs: Vec<&String> = match &e.event {
                    InputAccepted { input, .. }
                    | InputRefused { input, .. }
                    | QueueChanged { input, .. }
                    | SteerApplied { input, .. } => vec![input],
                    RunStarted { inputs, .. } => inputs.iter().collect(),
                    _ => vec![],
                };
                for input in input_refs {
                    if !inputs.contains(input)
                        && !input.split_once('#').is_some_and(|(child, n)| {
                            s.threads.contains_key(child) && n.parse::<u32>().is_ok_and(|n| n > 0)
                        })
                    {
                        return Err(format!("unknown input {input}"));
                    }
                }
                match &e.event {
                    ChildStarted { child, .. }
                    | ChildReported { child, .. }
                    | ParentWoken { child, .. }
                        if !s.threads.contains_key(child) =>
                    {
                        return Err(format!("unknown child {child}"));
                    }
                    ToolResult { call, .. } if !calls.contains(call) => {
                        return Err(format!("unknown call {call}"));
                    }
                    ThreadCreated {
                        side_chat_of,
                        parent,
                        ..
                    } if side_chat_of
                        .iter()
                        .chain(parent)
                        .any(|t| !s.threads.contains_key(t)) =>
                    {
                        return Err(format!("unknown thread in {}", e.id));
                    }
                    CommandRefused { command, .. } if !steps.contains(command) => {
                        return Err(format!("unknown command step {command}"));
                    }
                    TerminalRefused {
                        step,
                        code,
                        terminal,
                        ..
                    } => {
                        let Some((_, step_thread, step_terminal)) = s
                            .steps
                            .iter()
                            .filter_map(terminal_step)
                            .find(|t| t.0 == step)
                        else {
                            return Err(format!("{}: {step} is not a terminal step", e.id));
                        };
                        if step_thread != thread {
                            return Err(format!("{}: {step} runs in thread {step_thread}", e.id));
                        }
                        if *code == crate::trace::TerminalRefusal::Other {
                            return Err(format!("{}: an expectation names its refusal", e.id));
                        }
                        if terminal.is_some() && terminal.as_ref() != step_terminal {
                            return Err(format!(
                                "{}: terminal differs from the one {step} names",
                                e.id
                            ));
                        }
                    }
                    RequestOpened { request, .. } | RequestResolved { request, .. }
                        if !request_alias(request) =>
                    {
                        return Err(format!("invalid request alias {request}"));
                    }
                    ThreadState {
                        settled,
                        settled_at,
                        ..
                    } => {
                        if *settled != settled_at.is_some() {
                            return Err(format!(
                                "{}: a settled thread has a settledAt, an unsettled one none",
                                e.id
                            ));
                        }
                        if *settled_at == Some(crate::trace::SettledAt::Unknown) {
                            return Err(format!("{}: an expectation names its settledAt", e.id));
                        }
                    }
                    ThreadArchived {
                        archived, stamp, ..
                    } if *archived != stamp.is_some() => {
                        return Err(format!(
                            "{}: an archive has a stamp, an unarchive none",
                            e.id
                        ));
                    }
                    QueueChanged {
                        op: crate::trace::QueueOp::Reordered,
                        position: None,
                        ..
                    } => return Err("reordered event requires position".into()),
                    _ => {}
                }
            }
        }
        let mut edges = BTreeMap::<String, Vec<String>>::new();
        for (a, b) in &expect.happens_before {
            if !ids.contains(a) || !ids.contains(b) {
                return Err("unknown happensBefore id".into());
            }
            edges.entry(a.clone()).or_default().push(b.clone());
        }
        fn visit(
            n: &str,
            edges: &BTreeMap<String, Vec<String>>,
            active: &mut BTreeSet<String>,
            done: &mut BTreeSet<String>,
        ) -> bool {
            if active.contains(n) {
                return false;
            }
            if done.contains(n) {
                return true;
            }
            active.insert(n.to_owned());
            if let Some(next) = edges.get(n) {
                for x in next {
                    if !visit(x, edges, active, done) {
                        return false;
                    }
                }
            }
            active.remove(n);
            done.insert(n.to_owned());
            true
        }
        let mut active = BTreeSet::new();
        let mut done = BTreeSet::new();
        for id in &ids {
            if !visit(id, &edges, &mut active, &mut done) {
                return Err("cyclic happensBefore".into());
            }
        }
    }
    Ok(())
}
