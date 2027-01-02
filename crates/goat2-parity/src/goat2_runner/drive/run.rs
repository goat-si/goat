//! Replay a scenario and reduce the collected observations to its expected trace.

use super::*;

/// Why this runner cannot drive the scenario, if it cannot.
pub fn unsupported(scenario: &LoadedScenario) -> Option<String> {
    let s = &scenario.scenario;
    if s.streams.len() > 1 {
        return Some("the GOAT 2 runner replays one recording per scenario so far".into());
    }
    s.steps.iter().find_map(|step| match step {
        Step::Mcp { .. } | Step::AwaitCall { .. } => {
            Some("MCP steps through the GOAT 2 host are not driven yet".to_owned())
        }
        Step::AdvanceClock { .. } | Step::ReleaseGate { .. } => {
            Some("v1 replay clock/gate steps have no GOAT 2 counterpart".to_owned())
        }
        _ => None,
    })
}

pub fn run(scenario_dir: &Path) -> Result<ObservedTrace, String> {
    run_for(scenario_dir, None)
}

/// [run], or with `provider` the scenario's provider variant
/// ([LoadedScenario::load_for_provider]): the same steps and expectation, answered by that
/// provider's recording.
pub fn run_for(scenario_dir: &Path, provider: Option<&str>) -> Result<ObservedTrace, String> {
    let scenario = match provider {
        Some(provider) => LoadedScenario::load_for_provider(scenario_dir, provider)?,
        None => LoadedScenario::load(scenario_dir)?,
    };
    if let Some(reason) = unsupported(&scenario) {
        return Ok(trace(
            &scenario,
            Outcome::Unsupported { reason },
            Vec::new(),
            BTreeMap::new(),
            false,
        ));
    }
    let base = std::env::temp_dir().join(format!(
        "goat2-parity-goat2-{}-{}",
        std::process::id(),
        token()
    ));
    std::fs::create_dir_all(base.join("workspace")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(base.join("fake")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(base.join("acp")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(base.join("hc/state")).map_err(|e| e.to_string())?;
    install_core_sentinel(&base)?;
    let result = run_in(&scenario, &base);
    // Diagnosis: keep the data dir, host stderr and fake reports of this run.
    if std::env::var_os("GOAT2_PARITY_KEEP_DIR").is_some() {
        eprintln!("kept {}", base.display());
    } else {
        let _ = std::fs::remove_dir_all(&base);
    }
    result
}

fn run_in(scenario: &LoadedScenario, base: &Path) -> Result<ObservedTrace, String> {
    // The recording covers the conversation. Memory's post-turn discovery can open a
    // catalog session and route background suggestions to the replay agent. Configure
    // the fresh host once, before any turn, and keep its settings across restarts.
    let data = base.join("data");
    std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
    goat2_host_kit::settings::SettingsStore::open(&data)
        .update(|settings| settings.memory_enabled = false)?;
    let workspace = base.join("workspace");
    let workspace_text = workspace.to_string_lossy().into_owned();
    let stream = scenario.scenario.streams.iter().next();
    let engine = stream.map_or(Engine::Codex, |(_, s)| s.engine.clone());
    let mut model = "gpt-5.4".to_owned();
    let mut transcript = None;
    if let Some((_, stream)) = stream {
        let bytes =
            std::fs::read(scenario.dir.join(&stream.transcript)).map_err(|e| e.to_string())?;
        let path = base.join("transcript.ndjson");
        std::fs::write(&path, materialize_transcript(&bytes, &workspace_text)?)
            .map_err(|e| e.to_string())?;
        if let Some(recorded) = crate::transcript::parse(&bytes).ok().and_then(|records| {
            records.into_iter().find_map(|r| match r {
                crate::transcript::Record::Start { metadata, .. } => {
                    metadata?.get("model")?.as_str().map(str::to_owned)
                }
                _ => None,
            })
        }) {
            model = recorded;
        }
        transcript = Some(path);
    }
    let decls = &scenario.scenario.threads;
    let mut aliases: BTreeMap<String, AliasMap> = decls
        .keys()
        .map(|alias| (alias.clone(), AliasMap::default()))
        .collect();
    let mut failure: Option<String> = None;
    // (thread alias, input alias) of every input the host took, in step order.
    let mut taken: Vec<(String, String)> = Vec::new();
    let first_start = wall_ms();
    let mut session = Session {
        host: Some(start_host(base, transcript.as_deref(), &engine, None)?),
        host_starts: vec![first_start],
        ..Session::default()
    };
    // The cards seen before the first cards_caught_up are the host's own (preexisting):
    // subscribe only once its start has made them.
    session
        .host
        .as_ref()
        .expect("host is running")
        .wait_operational(Instant::now() + STEP_TIMEOUT)?;
    session.send(&ClientFrame::SubscribeCards {
        include_remote: None,
        sub_id: "cards".into(),
        after: None,
        options: None,
        project_page: None,
        event_log_id: None,
    })?;
    if !session.pump(Instant::now() + STEP_TIMEOUT, |s| s.cards_caught_up) {
        return Err("the host never sent cards_caught_up".into());
    }
    // An absent thread gets an id the host never made.
    for (alias, decl) in decls {
        if decl.absent {
            session.threads.insert(
                alias.clone(),
                ThreadId::from(format!("parity-absent-{alias}")),
            );
        }
    }
    let mut released: u64 = 0;
    let release = |n: u64| {
        let tmp = base.join("fake/.release.tmp");
        let _ = std::fs::write(&tmp, n.to_string());
        let _ = std::fs::rename(&tmp, base.join("fake/release"));
    };
    let started = |s: &Session| -> Vec<(String, ThreadId)> {
        s.threads
            .iter()
            .filter(|(alias, _)| !decls[*alias].absent)
            .map(|(a, t)| (a.clone(), t.clone()))
            .collect()
    };
    let mut previous: Option<&str> = None;
    for step in &scenario.scenario.steps {
        // A host that asked for a terminal core fails the run at the step it answered.
        if let Some(contact) = core_contact(base, previous) {
            failure = Some(contact);
            break;
        }
        previous = Some(step_id(step));
        if let Step::RestartHost {
            id,
            stop,
            pause_ms,
            auto_settle_after_secs,
        } = step
        {
            if let Some(mut host) = session.host.take() {
                if stop.as_ref() == Some(&HostStop::Clean) {
                    if let Err(e) = stop_cleanly(&mut host) {
                        failure = Some(format!("{id}: {e}"));
                        // Back in place, so the end of the run reads it (its Drop kills it).
                        session.host = Some(host);
                        break;
                    }
                } else {
                    // A crash, as v1's restart scenarios model it (snapshot before
                    // teardown): kill the host without letting it settle anything.
                    let _ = host.child.kill();
                    let _ = host.child.wait();
                }
            }
            // Time passes while no host runs (a quiet period longer than a quiet time).
            std::thread::sleep(Duration::from_millis(pause_ms.unwrap_or(0)));
            let key = session.max_key;
            for (_, thread) in started(&session) {
                let after = session.latest.get(&thread).copied().unwrap_or(0);
                session.seen.push(Seen::Restarted { thread, after, key });
            }
            session.generation += 1;
            session.host_starts.push(wall_ms());
            session.host = Some(start_host(
                base,
                transcript.as_deref(),
                &engine,
                auto_settle_after_secs.as_ref(),
            )?);
            session.cards_caught_up = false;
            session.caught_up.clear();
            session.send(&ClientFrame::SubscribeCards {
                include_remote: None,
                sub_id: "cards".into(),
                after: None,
                options: None,
                project_page: None,
                event_log_id: None,
            })?;
            if !session.pump(Instant::now() + STEP_TIMEOUT, |s| s.cards_caught_up) {
                failure = Some(format!(
                    "{id}: the restarted host never sent cards_caught_up"
                ));
                break;
            }
            for (alias, _) in started(&session) {
                session.subscribe(&alias)?;
            }
            // Let the new host's start work land before the next step (the auto-settle
            // sweep writes at start): every thread caught up, then quiet for a moment.
            let threads: Vec<ThreadId> = started(&session).into_iter().map(|(_, t)| t).collect();
            if !session.pump(Instant::now() + STEP_TIMEOUT, |s| {
                threads.iter().all(|t| s.caught_up.contains(t))
            }) {
                failure = Some(format!("{id}: a thread subscription never caught up"));
                break;
            }
            session.last_change = Some(Instant::now());
            session.pump(Instant::now() + STEP_TIMEOUT, |s| {
                s.last_change.is_some_and(|t| t.elapsed() > QUIET)
            });
            continue;
        }
        if let Step::Await {
            id, thread, until, ..
        } = step
        {
            let cond = until.clone();
            // A wait for a run to end lets the fake finish one more turn.
            let ends = match &cond {
                AwaitCond::Idle => true,
                AwaitCond::RunStatus { status, .. } => status != "running",
                AwaitCond::Steerable { .. } => false,
            };
            if ends {
                released += 1;
                release(released);
            }
            if !session.pump(Instant::now() + STEP_TIMEOUT, |s| {
                s.fold(thread).is_some_and(|f| f.holds(&cond))
            }) {
                failure = Some(format!("timed out at {id}"));
                break;
            }
            continue;
        }
        // A terminal frame: every reply to it is one terminal.refused; none is recorded when
        // the host stays silent (the comparison then misses the refusal).
        if let Some((step_id, step_thread, _)) = terminal_step(step) {
            let frame = match terminal_frame(step, &session.threads, &workspace_text) {
                Ok(Some(frame)) => frame,
                Ok(None) => unreachable!("a terminal step"),
                Err(e) => {
                    failure = Some(format!("{step_id}: {e}"));
                    break;
                }
            };
            session.errors.clear();
            session.send_value(&frame.value)?;
            let req_id = frame.req_id.clone();
            let replied = |s: &Session| {
                !s.errors.is_empty() || req_id.as_ref().is_some_and(|r| s.results.contains_key(r))
            };
            if session.pump(Instant::now() + TERMINAL_REPLY, replied) {
                session.pump(Instant::now() + TERMINAL_SETTLE, |_| false);
            } else {
                eprintln!(
                    "{step_id}: the host did not answer the {} frame",
                    frame.frame_type
                );
            }
            let mut replies = std::mem::take(&mut session.errors);
            replies.extend(req_id.as_ref().and_then(|r| session.results.remove(r)));
            let after = session
                .threads
                .get(step_thread)
                .and_then(|t| session.latest.get(t).copied());
            for reply in replies {
                let (code, terminal) = terminal_refusal(&frame, &reply);
                if code == TerminalRefusal::Other {
                    // Host replies never repeat terminal input, so the reply is safe to show.
                    eprintln!("{step_id}: unrecognised host reply {reply}");
                }
                session.seen.push(Seen::Terminal {
                    thread: step_thread.clone(),
                    after,
                    key: session.max_key,
                    step: step_id.clone(),
                    code,
                    terminal,
                });
            }
            continue;
        }
        // A queue command names an input the host may not have logged yet.
        let named: Vec<String> = match step {
            Step::QueueEdit { input, .. }
            | Step::QueueCancel { input, .. }
            | Step::QueuePromote { input, .. } => vec![input.clone()],
            Step::QueueReorder { order, .. } => order.clone(),
            _ => Vec::new(),
        };
        if !named.is_empty()
            && !session.pump(Instant::now() + STEP_TIMEOUT, |s| {
                let inputs = s.inputs();
                named.iter().all(|a| inputs.contains_key(a))
            })
        {
            failure = Some(format!("inputs {named:?} were never accepted"));
            break;
        }
        // A resolve waits for its request to open.
        if let Step::Resolve {
            id,
            thread,
            request,
            ..
        } = step
        {
            let n: usize = request[1..].parse().unwrap_or(usize::MAX);
            if !session.pump(Instant::now() + STEP_TIMEOUT, |s| {
                s.fold(thread).is_some_and(|f| f.requests.len() >= n)
            }) {
                failure = Some(format!("{id}: request {request} never opened"));
                break;
            }
        }
        let inputs = session.inputs();
        let requests: BTreeMap<String, Vec<RequestId>> = session
            .threads
            .keys()
            .filter_map(|a| Some((a.clone(), session.fold(a)?.requests.clone())))
            .collect();
        let frame = match command_for_step(
            step,
            &StepContext {
                decls,
                threads: &session.threads,
                inputs: &inputs,
                requests: &requests,
                workspace: &workspace_text,
                model: &model,
                instance: engine.instance_id(),
            },
        ) {
            Ok(Some(frame)) => frame,
            Ok(None) => continue,
            Err(e) => {
                failure = Some(e);
                break;
            }
        };
        match step {
            Step::Send {
                thread,
                input,
                mode,
                ..
            } => aliases
                .get_mut(thread)
                .expect("declared")
                .register_request_mode(input.clone(), input.clone(), mode.clone()),
            Step::Start {
                thread,
                input: Some(input),
                ..
            } => aliases
                .get_mut(thread)
                .expect("declared")
                .register_request_mode(input.clone(), input.clone(), SendMode::Start),
            _ => {}
        }
        let req_id = match &frame {
            ClientFrame::SendInput { req_id, .. }
            | ClientFrame::StartThread { req_id, .. }
            | ClientFrame::StopThread { req_id, .. }
            | ClientFrame::EditQueued { req_id, .. }
            | ClientFrame::CancelQueued { req_id, .. }
            | ClientFrame::PromoteToSteer { req_id, .. }
            | ClientFrame::ReorderQueued { req_id, .. }
            | ClientFrame::ArchiveThread { req_id, .. }
            | ClientFrame::ResolveRequest { req_id, .. } => req_id.clone(),
            _ => unreachable!("command_for_step returns commands only"),
        };
        let result = match session.command(&req_id, &frame) {
            Ok(r) => r,
            Err(e) => {
                failure = Some(e);
                break;
            }
        };
        let (step_id, step_thread) = match step {
            Step::Send { id, thread, .. }
            | Step::Start { id, thread, .. }
            | Step::Archive { id, thread, .. }
            | Step::Resolve { id, thread, .. }
            | Step::Interrupt { id, thread, .. }
            | Step::QueueEdit { id, thread, .. }
            | Step::QueueCancel { id, thread, .. }
            | Step::QueuePromote { id, thread, .. }
            | Step::QueueReorder { id, thread, .. } => (id.clone(), thread.clone()),
            _ => unreachable!("only commands reach the host"),
        };
        if result["ok"] != true {
            let code = result["error"]["reason"]
                .as_str()
                .unwrap_or("error")
                .to_owned();
            let after = session
                .threads
                .get(&step_thread)
                .and_then(|t| session.latest.get(t).copied());
            let key = session.max_key;
            let refused = |input| Seen::Refused {
                thread: step_thread.clone(),
                after,
                key,
                input,
                command: step_id.clone(),
                code: code.clone(),
            };
            match step {
                Step::Send { input, .. } if session.threads.contains_key(&step_thread) => {
                    session.seen.push(refused(Some(input.clone())))
                }
                Step::Start { .. } | Step::Archive { .. } | Step::Resolve { .. } => {
                    session.seen.push(refused(None))
                }
                _ => {
                    failure = Some(format!("{req_id} refused: {}", result["error"]));
                    break;
                }
            }
            continue;
        }
        // An input the host took: the end of the run waits for its input.accepted line.
        match step {
            Step::Send { thread, input, .. }
            | Step::Start {
                thread,
                input: Some(input),
                ..
            } => taken.push((thread.clone(), input.clone())),
            _ => {}
        }
        if let ClientFrame::StartThread { .. } = frame {
            let Some(id) = result["value"]["threadId"].as_str() else {
                failure = Some("start_thread returned no threadId".into());
                break;
            };
            session.threads.insert(step_thread.clone(), id.into());
            session.subscribe(&step_thread)?;
        }
    }
    release(u64::MAX);
    // Let the host finish: every input it took seen on its thread (a command's answer can
    // come before the thread's lines, and on a loaded machine by more than QUIET: without this
    // the quiet test passed with no thread holding an input yet, and the run ended with no
    // events), every thread that took input idle, and quiet for a moment; or give up after
    // the step timeout.
    session.pump(Instant::now() + STEP_TIMEOUT, |s| {
        taken
            .iter()
            .all(|(thread, input)| s.fold(thread).is_some_and(|f| f.inputs.contains_key(input)))
            && s.folds
                .values()
                .filter(|f| !f.inputs.is_empty())
                .all(Fold::idle)
            && s.last_change.is_some_and(|t| t.elapsed() > QUIET)
    });
    if let Some(contact) = core_contact(base, previous) {
        failure.get_or_insert(contact);
    }
    if let Some(strays) = session.stray_threads() {
        failure.get_or_insert(strays);
    }
    let failures: Vec<String> = session
        .folds
        .values()
        .flat_map(|f| f.failures.clone())
        .collect();
    let by_id: BTreeMap<ThreadId, String> = session
        .threads
        .iter()
        .map(|(alias, id)| (id.clone(), alias.clone()))
        .collect();
    for map in aliases.values_mut() {
        map.register_workspace(workspace_text.clone());
        for (id, alias) in &by_id {
            map.register_thread(id.to_string(), alias.clone());
        }
        for start in &session.host_starts {
            map.register_host_start(*start);
        }
    }
    // Each thread's evidence in its own order (log seq; a card change, refusal or restart
    // after the line it followed), then merged across threads by card order.
    let mut per_thread: BTreeMap<String, Vec<(u64, u8, Key, Seen)>> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    let seen = std::mem::take(&mut session.seen);
    for item in seen {
        let (alias, position, rank, key) = match &item {
            Seen::Line { thread, seq, .. } => (
                by_id.get(thread).cloned(),
                *seq,
                0,
                session.line_key(thread, *seq),
            ),
            Seen::Needs {
                thread,
                applied,
                key,
                ..
            } => (by_id.get(thread).cloned(), *applied, 1, *key),
            Seen::Refused {
                thread, after, key, ..
            } => (Some(thread.clone()), after.unwrap_or(0), 2, *key),
            Seen::Restarted { thread, after, key } => (by_id.get(thread).cloned(), *after, 2, *key),
            Seen::Terminal {
                thread, after, key, ..
            } => (Some(thread.clone()), after.unwrap_or(0), 2, *key),
        };
        // Cards of threads the scenario does not name are not its evidence.
        let Some(alias) = alias else { continue };
        if !order.contains(&alias) {
            order.push(alias.clone());
        }
        per_thread
            .entry(alias)
            .or_default()
            .push((position, rank, key, item));
    }
    drop(session);
    let stream_report = transcript.as_ref().map(|path| match &engine {
        Engine::Acp { .. } => {
            crate::fake_acp::claim_count(path).map(|n| fake_reports(&base.join("acp"), n))
        }
        Engine::Claude | Engine::Pi => {
            crate::fake_claude::claim_count(path).map(|n| fake_reports(&base.join("acp"), n))
        }
        Engine::Codex => {
            crate::fake_codex::claim_count(path).map(|n| fake_reports(&base.join("fake"), n))
        }
    });
    let mut merged: Vec<(Key, usize, usize, Vec<TraceEvent>)> = Vec::new();
    let mut incomplete = false;
    for (alias, mut items) in per_thread {
        items.sort_by_key(|(position, rank, _, _)| (*position, *rank));
        let rank = order.iter().position(|a| a == &alias).unwrap_or(usize::MAX);
        let map = aliases.get_mut(&alias).expect("declared");
        let mut floor: Key = (0, 0);
        for (i, (_, _, key, item)) in items.into_iter().enumerate() {
            floor = floor.max(key);
            let events = match item {
                Seen::Line { text, .. } => match map.map_line(&alias, &text, &mut incomplete) {
                    Ok(mapped) => mapped,
                    Err(e) => {
                        failure.get_or_insert(format!("mapping: {e}"));
                        Vec::new()
                    }
                },
                Seen::Needs { asks, resends, .. } => vec![TraceEvent::NeedsCount {
                    thread: alias.clone(),
                    asks,
                    resends,
                }],
                Seen::Refused {
                    input: Some(input),
                    code,
                    ..
                } => vec![TraceEvent::InputRefused {
                    thread: alias.clone(),
                    input,
                    code,
                }],
                Seen::Refused {
                    input: None,
                    command,
                    code,
                    ..
                } => vec![TraceEvent::CommandRefused {
                    thread: alias.clone(),
                    command,
                    code,
                }],
                Seen::Restarted { .. } => vec![TraceEvent::HostRestarted {
                    thread: alias.clone(),
                }],
                Seen::Terminal {
                    step,
                    code,
                    terminal,
                    ..
                } => vec![TraceEvent::TerminalRefused {
                    thread: alias.clone(),
                    step,
                    code,
                    terminal,
                }],
            };
            merged.push((floor, rank, i, events));
        }
    }
    merged.sort_by_key(|(key, rank, i, _)| (*key, *rank, *i));
    let mut events: Vec<TraceEvent> = merged.into_iter().flat_map(|m| m.3).collect();
    alias_stamps(&mut events);
    let host_err = std::fs::read_to_string(base.join("host.stderr")).unwrap_or_default();
    let mut streams = BTreeMap::new();
    if let (Some((name, _)), Some(report)) = (stream, stream_report) {
        let report = report?;
        if failure.is_none()
            && report
                .outbound_mismatches
                .iter()
                .any(|m| m.contains("never started"))
        {
            let refusal: Vec<&str> = host_err
                .lines()
                .filter(|l| l.contains("ERROR") || l.contains("WARN") || l.contains("refus"))
                .collect();
            let said = if failures.is_empty() {
                refusal.join(" | ")
            } else {
                failures.join(" | ")
            };
            failure = Some(format!("no engine session started: {said}"));
        }
        streams.insert(name.clone(), report);
    }
    let outcome = match failure {
        Some(reason) => Outcome::Error { reason },
        None => Outcome::Ok,
    };
    Ok(trace(scenario, outcome, events, streams, incomplete))
}

/// Process entry point: --scenario DIR --out FILE.
pub fn main_with_args(args: &[String]) -> Result<(), String> {
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
            .ok_or(format!("expected {flag}"))
    };
    let dir = PathBuf::from(value("--scenario")?);
    let out = PathBuf::from(value("--out")?);
    let provider = value("--provider").ok();
    let trace = run_for(&dir, provider.as_deref())?;
    let tmp = out.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(&trace).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &out).map_err(|e| e.to_string())
}
