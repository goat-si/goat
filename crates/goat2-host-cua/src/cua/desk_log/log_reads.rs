//! What the desk reads from a thread's log: always-allowed apps, person-started runs, mentioned
//! apps and each request's latest state.

use super::*;

/// Read approved names from structured `RequestOpened.computer_use_app`, never the clamped
/// summary. A later `Withdrawn` overrides `AcceptForSession`. Deduplicate by driver key, drop the
/// oldest beyond 256 and sort by name.
pub fn always_allowed_apps_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
) -> Vec<String> {
    let mut asked: std::collections::HashMap<RequestId, String> = Default::default();
    let mut revokes: std::collections::HashMap<RequestId, String> = Default::default();
    let mut allowed: Vec<(String, String)> = Vec::new();
    for event in events {
        match event {
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                // Code-cell CUA approvals (`goat_run`) are strictly per-request and can never
                // escalate into session-wide `AlwaysAllow`.
                if o.code_cell_approval.is_none()
                    && let Some(app) = approval_app(o, thread)
                {
                    asked.insert(o.request_id.clone(), app);
                } else if let Some(app) = revoked_app(o, thread) {
                    revokes.insert(o.request_id.clone(), app);
                }
            }
            LogEvent::RequestResolved(r) => {
                if let Some(app) = asked.remove(&r.request_id)
                    && r.outcome == RequestOutcome::AcceptForSession
                    && !crate::cua::approvals::is_ephemeral_pid_key(&app)
                {
                    let key = app_key(&app);
                    allowed.retain(|(k, _)| *k != key);
                    allowed.push((key, app));
                } else if let Some(app) = revokes.remove(&r.request_id)
                    && r.outcome == RequestOutcome::Withdrawn
                {
                    let key = app_key(&app);
                    allowed.retain(|(k, _)| *k != key);
                }
            }
            _ => {}
        }
    }
    let skip = allowed.len().saturating_sub(256);
    let mut apps: Vec<String> = allowed.into_iter().skip(skip).map(|(_, app)| app).collect();
    apps.sort();
    apps
}

/// A top-level person thread or bot's own thread (main or member), excluding children, workers and
/// bot channel conversations. [person_started_in] checks individual runs.
pub fn person_facing_thread(card: &ThreadCard) -> bool {
    card.parent.is_none() && matches!(card.kind, ThreadKind::User | ThreadKind::Bot)
}

/// Whether an `InputAccepted` event was authored directly by a person in the web/mobile UI.
pub fn is_person_authored_input(i: &goat2_contracts::InputAccepted) -> bool {
    i.from == InputSource::User
        && i.kind.is_none()
        && i.created_by.as_ref().is_none_or(|a| *a == Actor::User)
        && i.sender_thread_id.is_none()
        && i.creation_source
            .as_ref()
            .is_none_or(|s| *s == CreationSource::Web || *s == CreationSource::Mobile)
}

/// Whether an `InputAccepted` event was dispatched by a local GOAT thread via MCP
/// (`thread.launch`, `task.create`, `thread.start`, `thread.send`).
pub fn is_dispatched_agent_input(i: &goat2_contracts::InputAccepted) -> bool {
    matches!(i.from, InputSource::User | InputSource::System)
        && i.kind.is_none()
        && i.created_by == Some(Actor::Agent)
        && i.sender_thread_id.is_some()
        && i.creation_source == Some(CreationSource::Mcp)
}

/// Preserve the `peer_launch.rs` prompt shape in `DeskEvents` for a human steer during a Pen 2
/// launch. A candidate alone grants nothing. [is_remote_launch_input_for] checks the exact key.
pub fn is_remote_launch_input_candidate(i: &goat2_contracts::InputAccepted) -> bool {
    i.from == InputSource::User
        && i.kind.is_none()
        && i.created_by == Some(Actor::Agent)
        && i.sender_thread_id.is_none()
        && i.creation_source == Some(CreationSource::Mcp)
        && i.client_request_id.starts_with("remote:")
}

/// Identifying metadata for a Pen-2-launched `ThreadKind::User` thread used to recognize its own
/// initial remote-launch prompt (`peer_launch.rs:767-815`) during run provenance inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteLaunchOrigin {
    pub thread_id: ThreadId,
    pub origin_thread_id: String,
}

/// Match `remote:{thread_id}:launch` or `remote:{peer_node_id}:{origin_thread_id}:launch:{key}`.
/// Split only the nonempty peer ID, match the exact origin prefix and require a nonblank key.
pub fn is_remote_launch_input_for(
    i: &goat2_contracts::InputAccepted,
    origin: &RemoteLaunchOrigin,
) -> bool {
    if !is_remote_launch_input_candidate(i)
        || origin.thread_id.as_str().is_empty()
        || origin.origin_thread_id.is_empty()
    {
        return false;
    }
    if i.client_request_id == format!("remote:{}:launch", origin.thread_id) {
        return true;
    }
    let Some(rest) = i.client_request_id.strip_prefix("remote:") else {
        return false;
    };
    let Some((peer_node_id, after_peer)) = rest.split_once(':') else {
        return false;
    };
    if peer_node_id.is_empty() {
        return false;
    }
    let Some(after_origin) = after_peer.strip_prefix(origin.origin_thread_id.as_str()) else {
        return false;
    };
    after_origin
        .strip_prefix(":launch:")
        .is_some_and(|key| !key.trim().is_empty())
}

/// System wake keys for PR watches and background waits. Scheduled firings, approved escalations
/// and merge receipts are also System inputs but never use these keys.
pub const HOST_WAKE_SYSTEM_PREFIXES: [&str; 2] = ["pr-watch:", "background-wait:"];

/// Host-relayed child or peer reports, PR updates and background results carry no author, sender
/// or creation source. Any such metadata rules out a wake.
pub fn is_host_wake_input(i: &goat2_contracts::InputAccepted) -> bool {
    if i.kind.is_some()
        || i.created_by.is_some()
        || i.sender_thread_id.is_some()
        || i.creation_source.is_some()
    {
        return false;
    }
    match &i.from {
        InputSource::Child { .. } => true,
        InputSource::System => HOST_WAKE_SYSTEM_PREFIXES
            .iter()
            .any(|prefix| i.client_request_id.starts_with(prefix)),
        _ => false,
    }
}

/// Only person-started runs inherit Always allow. Require a logged start on a
/// [person_facing_thread] with at least one direct user input and only direct user inputs or
/// [is_host_wake_input] data. Wakes alone, agent, system-authored commands, MCP and provider
/// inputs fail closed.
pub fn person_started_in<'a>(
    card: &ThreadCard,
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
) -> bool {
    if !person_facing_thread(card) {
        return false;
    }
    let mut person_inputs = std::collections::HashSet::new();
    let mut wake_inputs = std::collections::HashSet::new();
    let mut started = None;
    for event in events {
        match event {
            LogEvent::InputAccepted(i) if is_person_authored_input(i) => {
                person_inputs.insert(i.input_id.clone());
            }
            LogEvent::InputAccepted(i) if is_host_wake_input(i) => {
                wake_inputs.insert(i.input_id.clone());
            }
            LogEvent::RunStarted(s) if s.run_id == *run => started = Some(s.input_ids.clone()),
            _ => {}
        }
    }
    started.is_some_and(|inputs| {
        inputs.iter().any(|id| person_inputs.contains(id))
            && inputs
                .iter()
                .all(|id| person_inputs.contains(id) || wake_inputs.contains(id))
    })
}

/// An agent-dispatched input in a run whose sender run provenance must be verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchedInputRef {
    pub input_id: goat2_contracts::InputId,
    pub sender_thread_id: ThreadId,
    pub from_user: bool,
}

/// A child-completion or local-launch wake input in an ancestor run whose exact child run must be
/// validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildWakeRef {
    pub input_id: goat2_contracts::InputId,
    pub child_thread_id: ThreadId,
    /// Durably parsed child run id when `client_request_id` carries it (`child:<tid>:<run_id>`,
    /// `local-complete:<corr>:<run_id>`, `local-preparation:<corr>:<run_id>`,
    /// `local-report:<corr>:run:<run_id>:key:<k>` / `:seq:<n>`,
    /// `local-question:<corr>:<run_id>:<sha256>`).
    pub durable_child_run_id: Option<RunId>,
    /// SHA-256 hex digest of `RequestOpened.request_id` for legacy 3-part
    /// `local-question:<corr>:<sha256>` wakes written before durable `run_id` embedding.
    pub legacy_question_request_hash: Option<String>,
    /// True when this wake arrived as a mid-run steer rather than starting the run.
    pub is_steer: bool,
}

/// Result of inspecting a run's initial inputs and mid-run steers (`InputSteering`/`InputDelivered`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunInputProvenance {
    /// Missing run, empty inputs, or any input/steer came from an unauthorized source.
    Unauthorized,
    /// Every input and active/delivered steer is either person-authored or traceable to one of the
    /// listed agent/child dependencies (which the caller must recursively validate).
    Authorized {
        agent_deps: Vec<DispatchedInputRef>,
        child_wake_deps: Vec<ChildWakeRef>,
    },
}

#[derive(Clone)]
enum TrustedInputKind {
    Person,
    Agent(DispatchedInputRef),
    ChildWake {
        input_id: goat2_contracts::InputId,
        child_thread_id: ThreadId,
        durable_child_run_id: Option<RunId>,
        legacy_question_request_hash: Option<String>,
    },
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn parse_child_wake_run_id(
    client_request_id: &str,
    child_thread_id: &ThreadId,
) -> Option<RunId> {
    let prefix = format!("child:{}:", child_thread_id.as_str());
    if let Some(run_id) = client_request_id.strip_prefix(&prefix) {
        if run_id.is_empty() || run_id == "restart" {
            return None;
        }
        return Some(RunId::new(run_id.to_owned()));
    }
    if let Some(rest) = client_request_id
        .strip_prefix("local-complete:")
        .or_else(|| client_request_id.strip_prefix("local-preparation:"))
        && let Some((corr, run_id)) = rest.rsplit_once(':')
        && !corr.is_empty()
        && !run_id.is_empty()
    {
        return Some(RunId::new(run_id.to_owned()));
    }
    if let Some(rest) = client_request_id.strip_prefix("local-report:")
        && let Some((corr, after_run)) = rest.split_once(":run:")
        && !corr.is_empty()
    {
        let key_pos = after_run.find(":key:").map(|idx| (idx, 5usize));
        let seq_pos = after_run.find(":seq:").map(|idx| (idx, 5usize));
        let split = match (key_pos, seq_pos) {
            (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
        if let Some((idx, delim_len)) = split {
            let run_id = &after_run[..idx];
            let tail = &after_run[idx + delim_len..];
            if !run_id.is_empty() && !run_id.contains(':') && !tail.is_empty() {
                return Some(RunId::new(run_id.to_owned()));
            }
        }
    }
    if let Some(rest) = client_request_id.strip_prefix("local-question:")
        && let Some((before_hash, hash)) = rest.rsplit_once(':')
        && is_sha256_hex(hash)
        && let Some((corr, run_id)) = before_hash.rsplit_once(':')
        && !corr.is_empty()
        && !run_id.is_empty()
        && !run_id.contains(':')
    {
        return Some(RunId::new(run_id.to_owned()));
    }
    None
}

fn parse_legacy_local_question_hash(client_request_id: &str) -> Option<String> {
    let rest = client_request_id.strip_prefix("local-question:")?;
    let (corr, hash) = rest.split_once(':')?;
    if !corr.is_empty() && !hash.contains(':') && is_sha256_hex(hash) {
        Some(hash.to_owned())
    } else {
        None
    }
}

/// Inspect starting inputs, pending steers and deliveries except declines and refusals. A missing
/// run, empty start or unauthorized source fails closed. With a person driving,
/// [is_host_wake_input] reports and updates count as data without child dependencies. Otherwise
/// verify each owned local child wake and reject other wakes. Remote data alone never authorizes
/// FullAccess.
pub fn inspect_run_inputs_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
    allowed_senders: &std::collections::HashSet<ThreadId>,
    allow_child_wakes: bool,
) -> RunInputProvenance {
    inspect_run_inputs_before(
        events,
        run,
        allowed_senders,
        allow_child_wakes,
        &std::collections::HashSet::new(),
    )
}

/// Judge [inspect_run_inputs_in] at dispatch time. A person's `late_steers` neither authorize nor
/// disqualify earlier actions. Other late inputs still undergo checks. With an on-time person
/// input, verified local ancestors in `allowed_senders` may provide data without sender-run
/// checks. Agent inputs from other threads still fail closed.
pub fn inspect_run_inputs_before<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
    allowed_senders: &std::collections::HashSet<ThreadId>,
    allow_child_wakes: bool,
    late_steers: &std::collections::HashSet<goat2_contracts::InputId>,
) -> RunInputProvenance {
    inspect_run_inputs_with_origin(
        events,
        run,
        allowed_senders,
        allow_child_wakes,
        late_steers,
        None,
    )
}

/// For a Pen 2 user thread, waive only its exact [is_remote_launch_input_for] prompt in the
/// starting batch when an on-time person input drives the run. A remote prompt steered in later or
/// lacking that person input is unauthorized.
pub fn inspect_run_inputs_with_origin<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
    allowed_senders: &std::collections::HashSet<ThreadId>,
    allow_child_wakes: bool,
    late_steers: &std::collections::HashSet<goat2_contracts::InputId>,
    remote_launch: Option<&RemoteLaunchOrigin>,
) -> RunInputProvenance {
    let mut trusted_inputs: std::collections::HashMap<goat2_contracts::InputId, TrustedInputKind> =
        std::collections::HashMap::new();
    let mut wake_inputs = std::collections::HashSet::new();
    let mut remote_launch_inputs = std::collections::HashSet::new();
    let mut started: Option<Vec<goat2_contracts::InputId>> = None;
    let mut in_flight_steers = std::collections::HashSet::new();
    let mut delivered_inputs = std::collections::HashSet::new();
    // Inputs the engine took into `run` as steers, by their latest outcome: only these (and the
    // run's start inputs) can make it a person's run.
    let mut accepted_steers = std::collections::HashSet::new();
    for event in events {
        match event {
            LogEvent::InputAccepted(i) => {
                if is_host_wake_input(i) {
                    wake_inputs.insert(i.input_id.clone());
                } else if let Some(origin) = remote_launch
                    && is_remote_launch_input_for(i, origin)
                {
                    remote_launch_inputs.insert(i.input_id.clone());
                }
                if is_person_authored_input(i) {
                    trusted_inputs.insert(i.input_id.clone(), TrustedInputKind::Person);
                } else if !allowed_senders.is_empty()
                    && is_dispatched_agent_input(i)
                    && let Some(sender) = i
                        .sender_thread_id
                        .as_ref()
                        .filter(|sender| allowed_senders.contains(*sender))
                {
                    trusted_inputs.insert(
                        i.input_id.clone(),
                        TrustedInputKind::Agent(DispatchedInputRef {
                            input_id: i.input_id.clone(),
                            sender_thread_id: sender.clone(),
                            from_user: i.from == InputSource::User,
                        }),
                    );
                } else if allow_child_wakes
                    && i.kind.is_none()
                    && let InputSource::Child { thread_id } = &i.from
                {
                    let durable_child_run_id =
                        parse_child_wake_run_id(&i.client_request_id, thread_id);
                    let legacy_question_request_hash = if durable_child_run_id.is_none() {
                        parse_legacy_local_question_hash(&i.client_request_id)
                    } else {
                        None
                    };
                    trusted_inputs.insert(
                        i.input_id.clone(),
                        TrustedInputKind::ChildWake {
                            input_id: i.input_id.clone(),
                            child_thread_id: thread_id.clone(),
                            durable_child_run_id,
                            legacy_question_request_hash,
                        },
                    );
                }
            }
            LogEvent::RunStarted(s) if s.run_id == *run => {
                started = Some(s.input_ids.clone());
            }
            LogEvent::InputSteering(s) if s.run_id == *run => {
                in_flight_steers.insert(s.input_id.clone());
            }
            LogEvent::InputDelivered(d) if d.run_id == *run => {
                in_flight_steers.remove(&d.input_id);
                if d.outcome == goat2_contracts::DeliveryOutcome::Accepted {
                    accepted_steers.insert(d.input_id.clone());
                } else {
                    accepted_steers.remove(&d.input_id);
                }
                if !matches!(
                    d.outcome,
                    goat2_contracts::DeliveryOutcome::Declined
                        | goat2_contracts::DeliveryOutcome::Refused
                ) {
                    delivered_inputs.insert(d.input_id.clone());
                }
            }
            _ => {}
        }
    }
    let Some(inputs) = started.filter(|inputs| !inputs.is_empty()) else {
        return RunInputProvenance::Unauthorized;
    };
    let started_set: std::collections::HashSet<&goat2_contracts::InputId> = inputs.iter().collect();
    let mut seen_inputs = std::collections::HashSet::new();
    let mut agent_deps = Vec::new();
    let mut child_wake_deps = Vec::new();
    let mut has_person = false;
    let mut untrusted_wakes = false;
    for id in inputs
        .iter()
        .chain(in_flight_steers.iter())
        .chain(delivered_inputs.iter())
    {
        if !seen_inputs.insert(id.clone()) {
            continue;
        }
        match trusted_inputs.get(id) {
            // A person's input counts once it started the run or the engine accepted it as a
            // steer (still in flight, unknown or declined: neither authorizes nor poisons), and
            // only when it reached the run before the dispatch being judged.
            Some(TrustedInputKind::Person) => {
                has_person |= (started_set.contains(id) || accepted_steers.contains(id))
                    && !late_steers.contains(id);
            }
            Some(TrustedInputKind::Agent(dep)) => agent_deps.push(dep.clone()),
            Some(TrustedInputKind::ChildWake {
                input_id,
                child_thread_id,
                durable_child_run_id,
                legacy_question_request_hash,
            }) => {
                child_wake_deps.push(ChildWakeRef {
                    input_id: input_id.clone(),
                    child_thread_id: child_thread_id.clone(),
                    durable_child_run_id: durable_child_run_id.clone(),
                    legacy_question_request_hash: legacy_question_request_hash.clone(),
                    is_steer: !started_set.contains(id),
                });
            }
            None if wake_inputs.contains(id)
                || (remote_launch_inputs.contains(id) && started_set.contains(id)) =>
            {
                untrusted_wakes = true;
            }
            None => return RunInputProvenance::Unauthorized,
        }
    }
    if has_person {
        // The person's run: wakes, ancestors' inputs, and the thread's own remote-launch start
        // input are data, so none of them needs a provenance check.
        child_wake_deps.clear();
        agent_deps.clear();
    } else if untrusted_wakes {
        return RunInputProvenance::Unauthorized;
    }
    RunInputProvenance::Authorized {
        agent_deps,
        child_wake_deps,
    }
}

/// Require a nonempty logged start. All starting inputs and pending or delivered steers must come
/// directly from a person ([is_person_authored_input]) or a verified local ancestor
/// ([is_dispatched_agent_input]). Other sources, including child wakes, fail closed.
pub fn run_inputs_authorized_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    run: &RunId,
    allowed_senders: &std::collections::HashSet<ThreadId>,
) -> bool {
    matches!(
        inspect_run_inputs_in(events, run, allowed_senders, false),
        RunInputProvenance::Authorized { .. }
    )
}

/// Return the canonical bundle ID for a person-authored `@App` or `@Window` mention on this thread
/// unless excluded or superseded by a `Withdrawn` revoke for that app.
pub fn mentioned_app_admitted_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
    app: &str,
) -> Option<String> {
    if crate::cua::approvals::is_excluded(app) || crate::cua::approvals::is_ephemeral_pid_key(app) {
        return None;
    }
    let key = app_key(app);
    let mut revokes = std::collections::HashSet::new();
    let mut admitted: Option<String> = None;
    for event in events {
        match event {
            LogEvent::InputAccepted(i) if is_person_authored_input(i) => {
                for record in &i.context_records {
                    let bundle_id = match record {
                        goat2_contracts::ComposerContextRecord::App { app_bundle_id, .. }
                        | goat2_contracts::ComposerContextRecord::Window {
                            app_bundle_id, ..
                        } => app_bundle_id,
                        _ => continue,
                    };
                    if !bundle_id.is_empty()
                        && !crate::cua::approvals::is_excluded(bundle_id)
                        && app_key(bundle_id) == key
                    {
                        admitted = Some(bundle_id.clone());
                    }
                }
            }
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                if let Some(found) = revoked_app(o, thread)
                    && app_key(&found) == key
                {
                    revokes.insert(o.request_id.clone());
                }
            }
            LogEvent::RequestResolved(r)
                if revokes.remove(&r.request_id) && r.outcome == RequestOutcome::Withdrawn =>
            {
                admitted = None;
            }
            _ => {}
        }
    }
    admitted
}

/// Require an engine approval for this thread, run and non-excluded app (any attempt), matching
/// both request ID and structured `computer_use_app`. Only `AcceptForSession` without a later
/// `Withdrawn` revoke counts.
pub fn always_allowed_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
    app: &str,
) -> bool {
    if crate::cua::approvals::is_excluded(app) || crate::cua::approvals::is_ephemeral_pid_key(app) {
        return false;
    }
    let key = app_key(app);
    let mut ours = std::collections::HashSet::new();
    let mut revokes = std::collections::HashSet::new();
    let mut allowed = false;
    for event in events {
        match event {
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                if o.code_cell_approval.is_none()
                    && let Some(found) = approval_app(o, thread)
                    && app_key(&found) == key
                {
                    ours.insert(o.request_id.clone());
                } else if let Some(found) = revoked_app(o, thread)
                    && app_key(&found) == key
                {
                    revokes.insert(o.request_id.clone());
                }
            }
            LogEvent::RequestResolved(r) => {
                if ours.remove(&r.request_id) && r.outcome == RequestOutcome::AcceptForSession {
                    allowed = true;
                } else if revokes.remove(&r.request_id) && r.outcome == RequestOutcome::Withdrawn {
                    allowed = false;
                }
            }
            _ => {}
        }
    }
    allowed
}

/// Whether a request is one of the desk's app approvals (any attempt); the actor closes them
/// with their run.
pub fn is_desk_request(id: &RequestId) -> bool {
    id.as_str().starts_with("cua_")
}

/// The person's approval outcome as an app answer; None decides nothing.
pub fn answer_of(outcome: &RequestOutcome) -> Option<AppAnswer> {
    match outcome {
        RequestOutcome::Accept => Some(AppAnswer::AllowOnce),
        RequestOutcome::AcceptForSession => Some(AppAnswer::AlwaysAllow),
        RequestOutcome::Decline => Some(AppAnswer::Deny),
        _ => None,
    }
}

/// Latest engine approval attempt. With `revoke_base`, a later runless engine `Withdrawn` closes
/// either allow as `ClosedAt(n)`, clearing the answer and advancing the next ask to `n + 1`. Deny
/// survives revocation for the run.
pub fn request_state_in<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    base: &RequestId,
    revoke_base: Option<&RequestId>,
    accept_decides: bool,
) -> RequestState {
    let mut latest: Option<(u32, RequestState, bool)> = None;
    let mut open_revokes = std::collections::HashSet::new();
    for event in events {
        match event {
            LogEvent::RequestOpened(o)
                if o.origin == Some(RequestOrigin::Engine) && o.kind == RequestKind::Approval =>
            {
                if let Some(n) = attempt_number(&o.request_id, base)
                    && latest.as_ref().is_none_or(|(m, _, _)| n >= *m)
                {
                    latest = Some((n, RequestState::Open, o.code_cell_approval.is_some()));
                } else if let Some(revoke) = revoke_base
                    && o.run_id.is_none()
                    && o.computer_use_app.is_some()
                    && is_attempt_of(&o.request_id, revoke)
                {
                    open_revokes.insert(o.request_id.clone());
                }
            }
            LogEvent::RequestResolved(r) => {
                if let Some(n) = attempt_number(&r.request_id, base)
                    && let Some((_, _, is_code_cell)) = latest
                        .as_ref()
                        .filter(|(m, state, _)| *m == n && matches!(state, RequestState::Open))
                {
                    let is_code_cell = *is_code_cell;
                    // Disallow `AcceptForSession` escalation on `goat_run` code-cell approvals.
                    let decided = if is_code_cell && r.outcome == RequestOutcome::AcceptForSession {
                        None
                    } else {
                        answer_of(&r.outcome).filter(|a| accept_decides || *a == AppAnswer::Deny)
                    };
                    latest = Some((
                        n,
                        match decided {
                            Some(answer) => RequestState::Decided(answer),
                            None => RequestState::Closed,
                        },
                        is_code_cell,
                    ));
                } else if open_revokes.remove(&r.request_id)
                    && r.outcome == RequestOutcome::Withdrawn
                    && let Some((
                        n,
                        RequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow),
                        is_code_cell,
                    )) = &latest
                {
                    latest = Some((*n, RequestState::Closed, *is_code_cell));
                }
            }
            _ => {}
        }
    }
    match latest {
        None => RequestState::None,
        Some((n, state, _)) => match state {
            RequestState::Closed => RequestState::ClosedAt(n),
            other => other,
        },
    }
}

/// Return the exact app name from this run's unrevoked allow. `revoke_at_cursor` needs it to
/// record `Withdrawn` even for Allow once alone, preventing `desk.answer()` from reviving it.
pub fn active_run_allowed_app<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
    run: &RunId,
    app: &str,
) -> Option<String> {
    let base = request_id(thread, run, app);
    let revoke_base = revoke_request_base(thread, app);
    let mut latest_name: Option<(u32, String)> = None;
    let collected: Vec<&'a LogEvent> = events.into_iter().collect();
    if !matches!(
        request_state_in(collected.iter().copied(), &base, Some(&revoke_base), true),
        RequestState::Decided(AppAnswer::AllowOnce | AppAnswer::AlwaysAllow)
    ) {
        return None;
    }
    for event in collected {
        if let LogEvent::RequestOpened(o) = event
            && o.origin == Some(RequestOrigin::Engine)
            && o.kind == RequestKind::Approval
            && let Some(n) = attempt_number(&o.request_id, &base)
            && let Some(found) = approval_app(o, thread)
            && latest_name.as_ref().is_none_or(|(m, _)| n >= *m)
        {
            latest_name = Some((n, found));
        }
    }
    latest_name.map(|(_, name)| name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestState {
    None,
    Open,
    Decided(AppAnswer),
    Closed,
    /// The latest attempt (n) closed without a decision (or was invalidated by a revoke).
    ClosedAt(u32),
}

impl RequestState {
    /// The attempt to open now. `None`: one is open or decided already.
    pub fn next_attempt(&self) -> Option<u32> {
        match self {
            Self::Open | Self::Decided(_) => None,
            Self::None | Self::Closed => Some(0),
            Self::ClosedAt(n) => Some(n + 1),
        }
    }
}

#[cfg(test)]
#[path = "log_reads_person_run_tests.rs"]
mod tests;
