//! Approvals and questions a session was asking when its agent process ended.
//!
//! A process that ends takes its JSON-RPC requests with it, but the person still sees the question. When the
//! same session starts again, each unanswered request is shown again under the key it had, and the number
//! that keys are made from goes on where it was, so no new request can take an old key. An agent that asks
//! the same thing again gets that key, and the answer when the person gave one in between. The same is true
//! for a request the agent repeats while it is still open: it stays one prompt.
//!
//! A request is the same only when everything the person saw is the same ([fingerprint]). A call whose
//! command changed under the same id is another request, so an earlier answer never reaches it.
//!
//! What was shown stays in memory for as long as the host runs. On disk goes only what gives a repeated
//! request its key after a host restart: keys and digests, with no text and no answers.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::*;

/// Sessions whose requests are kept, oldest dropped first.
const MAX_SESSIONS: usize = 128;
/// Requests kept for one session.
const MAX_REQUESTS: usize = 32;
/// Copies of one open request that wait for its answer.
const MAX_COPIES: usize = 8;
/// A journal is a few short lines for each request.
const MAX_JOURNAL_BYTES: u64 = 64 * 1024;
/// A session nobody opened for this long is not going to be asked again.
const JOURNAL_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// How long the end of a process takes to follow the failure of its prompt.
const SAME_END: Duration = Duration::from_secs(15);

/// One request as the person saw it.
#[derive(Debug, Clone)]
pub(super) struct HeldRequest {
    pub key: String,
    /// [State::request_counter] when it opened.
    pub sequence: u64,
    pub fingerprint: String,
    pub kind: RequestKind,
    pub summary: String,
    /// None when only the journal knows it.
    pub item: Option<Box<TurnItem>>,
    /// The person answered while no process was asking. It stays until the agent has it.
    pub answer: Option<RequestAnswer>,
    /// What the session let the agent do when the person answered.
    pub answered_in: Option<ApprovalMode>,
}

/// The access mode, and whether the session was in plan mode.
pub(super) type ApprovalMode = (goat2_contracts::RuntimeMode, bool);

impl HeldRequest {
    /// The person has it in front of them and has not answered.
    fn is_shown(&self) -> bool {
        self.item.is_some() && self.answer.is_none()
    }

    /// Takes it away from the person again.
    pub(super) fn closing(&self) -> Option<EngineEvent> {
        self.is_shown().then(|| EngineEvent::RequestClosed {
            key: self.key.clone(),
        })
    }

    /// The person gave an answer they expect the agent to act on.
    fn expects_action(&self) -> bool {
        self.answer.as_ref().is_some_and(|answer| {
            !matches!(
                answer.outcome,
                RequestOutcome::Decline | RequestOutcome::Cancel
            )
        })
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Kept {
    /// The highest [State::request_counter] a key was made from.
    pub sequence: u64,
    pub requests: Vec<HeldRequest>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Journal {
    version: u32,
    sequence: u64,
    requests: Vec<JournalEntry>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct JournalEntry {
    key: String,
    sequence: u64,
    fingerprint: String,
    kind: RequestKind,
}

fn locked<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The kept requests of a factory's sessions, by provider instance and session. Clones of the factory share
/// it, so it outlives the sessions it is about.
#[derive(Default)]
pub(super) struct HeldRequests {
    sessions: Mutex<VecDeque<((String, String), Kept)>>,
    journals: OnceLock<PathBuf>,
    /// The revision last written for each journal: a slow writer never puts an older list back.
    written: Mutex<HashMap<PathBuf, u64>>,
    revision: std::sync::atomic::AtomicU64,
}

impl HeldRequests {
    /// Keep a journal of each session in `dir`. Set once.
    pub(super) fn keep_journals_in(&self, dir: PathBuf) {
        let _ = self.journals.set(dir);
    }

    fn keeps_journals(&self) -> bool {
        self.journals.get().is_some()
    }

    fn journal(&self, instance: &str, session: &str) -> Option<PathBuf> {
        let name = digest([instance, session]);
        Some(self.journals.get()?.join(format!("{name}.json")))
    }

    /// Keep what the ended session was asking. Nothing to keep forgets the session.
    pub(super) fn put(&self, instance: &str, session: &str, kept: Kept) {
        if session.is_empty() {
            return;
        }
        let id = (instance.to_owned(), session.to_owned());
        let mut sessions = locked(&self.sessions);
        sessions.retain(|(known, _)| *known != id);
        if kept.requests.is_empty() {
            return;
        }
        while sessions.len() >= MAX_SESSIONS {
            sessions.pop_front();
        }
        sessions.push_back((id, kept));
    }

    /// What this session was asking when it last ended. Reads the journal when this host did not see that.
    pub(super) fn take(&self, instance: &str, session: &str) -> Option<Kept> {
        let mut sessions = locked(&self.sessions);
        let known = sessions
            .iter()
            .position(|((i, s), _)| i == instance && s == session);
        if let Some((_, kept)) = known.and_then(|index| sessions.remove(index)) {
            return Some(kept);
        }
        drop(sessions);
        read_journal(&self.journal(instance, session)?)
    }

    /// Write the session's open requests, off the async runtime when there is one.
    fn record(self: &Arc<Self>, instance: &str, session: &str, kept: Kept) {
        let Some(path) = self.journal(instance, session) else {
            return;
        };
        let revision = self.revision.fetch_add(1, Ordering::SeqCst) + 1;
        let held = Arc::clone(self);
        let write = move || {
            let mut written = locked(&held.written);
            if written.get(&path).is_some_and(|last| *last > revision) {
                return;
            }
            // Best effort: without it a repeated request is a new prompt after a host restart.
            let _ = write_journal(&path, &kept);
            if kept.requests.is_empty() {
                written.remove(&path);
            } else {
                written.insert(path, revision);
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(write)),
            Err(_) => write(),
        }
    }
}

fn read_journal(path: &Path) -> Option<Kept> {
    use std::io::Read;
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(MAX_JOURNAL_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_JOURNAL_BYTES {
        return None;
    }
    let journal: Journal = serde_json::from_slice(&bytes).ok()?;
    if journal.version != 1 {
        return None;
    }
    let requests = journal.requests.into_iter().take(MAX_REQUESTS);
    Some(Kept {
        sequence: journal.sequence,
        requests: requests
            .map(|entry| HeldRequest {
                key: entry.key,
                sequence: entry.sequence,
                fingerprint: entry.fingerprint,
                kind: entry.kind,
                summary: String::new(),
                item: None,
                answer: None,
                answered_in: None,
            })
            .collect(),
    })
}

fn write_journal(path: &Path, kept: &Kept) -> std::io::Result<()> {
    if kept.requests.is_empty() {
        return match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    let Some(dir) = path.parent() else {
        return Ok(());
    };
    if !dir.is_dir() {
        std::fs::create_dir_all(dir)?;
    }
    drop_old_journals(dir);
    let journal = Journal {
        version: 1,
        sequence: kept.sequence,
        requests: kept
            .requests
            .iter()
            .map(|request| JournalEntry {
                key: request.key.clone(),
                sequence: request.sequence,
                fingerprint: request.fingerprint.clone(),
                kind: request.kind.clone(),
            })
            .collect(),
    };
    let part = path.with_extension("part");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&part)?;
    std::io::Write::write_all(&mut file, &serde_json::to_vec(&journal)?)?;
    drop(file);
    std::fs::rename(&part, path)
}

fn drop_old_journals(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > JOURNAL_AGE));
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn digest<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

/// Two requests are the same when `method`, the id the agent gave the request and all of `shown` agree. None
/// without an id: nothing then tells a repeated request from a second one.
pub(super) fn fingerprint(method: &str, id: Option<&str>, shown: &Value) -> Option<String> {
    let id = id.map(str::trim).filter(|id| !id.is_empty())?;
    Some(digest([method, id, &shown.to_string()]))
}

/// [fingerprint] of a `session/request_permission`: the call and the choices, without what changes while a
/// call runs.
pub(super) fn permission_fingerprint(params: &Value, options: &[Value]) -> Option<String> {
    let call = params.get("toolCall")?;
    let part = |key: &str| call.get(key).cloned().unwrap_or(Value::Null);
    let shown = json!([
        params.get("sessionId"),
        part("name"),
        part("title"),
        part("kind"),
        part("rawInput"),
        part("locations"),
        part("content"),
        options,
    ]);
    fingerprint(
        "session/request_permission",
        text_field(call, "toolCallId").as_deref(),
        &shown,
    )
}

/// The agent's requests that one answer goes to: the first, and any copy it sent while that one was open.
pub(super) struct Responders(Vec<ValueResponder>);

impl From<ValueResponder> for Responders {
    fn from(first: ValueResponder) -> Self {
        Self(vec![first])
    }
}

impl Responders {
    pub(super) fn respond(self, value: Value) -> Result<(), agent_client_protocol::Error> {
        // The copy that came last is the one a restarted part of the agent still waits for.
        let mut last = Ok(());
        for responder in self.0 {
            last = responder.respond(value.clone());
        }
        last
    }
}

impl Pending {
    fn responders(&mut self) -> &mut Responders {
        match self {
            Self::Permission { responder, .. }
            | Self::Elicitation { responder, .. }
            | Self::ExtQuestion { responder, .. } => responder,
        }
    }
}

/// A request that was just received and gets an entry of [State::pending] ([State::file_request]).
pub(super) struct Filed {
    pub key: String,
    pub responder: ValueResponder,
    /// The earlier process asked it, and the person was told.
    pub held: Option<HeldRequest>,
}

impl State {
    /// The key for a request with `fingerprint`, `fresh` when nobody asked it before. None for a copy of an
    /// open request: it waits for the same answer.
    pub(super) fn file_request(
        &mut self,
        fingerprint: Option<&str>,
        responder: ValueResponder,
        fresh: impl FnOnce(&mut Self) -> String,
    ) -> Option<Filed> {
        if let Some(fingerprint) = fingerprint {
            let open = self.asked.iter().find(|r| r.fingerprint == fingerprint);
            if let Some(pending) = open.and_then(|r| self.pending.get_mut(&r.key)) {
                let copies = &mut pending.responders().0;
                if copies.len() >= MAX_COPIES {
                    // The oldest copy's connection inside the agent is long gone.
                    drop(copies.remove(0));
                }
                copies.push(responder);
                return None;
            }
            let held = self.held.iter().position(|r| r.fingerprint == fingerprint);
            if let Some(index) = held {
                let held = self.held.remove(index);
                return Some(Filed {
                    key: held.key.clone(),
                    responder,
                    held: Some(held),
                });
            }
        }
        Some(Filed {
            key: fresh(self),
            responder,
            held: None,
        })
    }

    /// An approval the person gave while the session was in another mode does not count in `mode`: the request
    /// is then a new one to them.
    pub(super) fn drop_outdated_approval(&mut self, fingerprint: &str, mode: &ApprovalMode) {
        let before = self.held.len();
        self.held.retain(|held| {
            held.fingerprint != fingerprint
                || !held.expects_action()
                || held.answered_in.as_ref() == Some(mode)
        });
        self.journal_stale |= self.held.len() != before;
    }

    /// Remember an open request, and whether the person already has it in front of them. An answer they gave
    /// before the agent asked again goes out with [Shared::answer_repeated_requests].
    pub(super) fn note_asked(
        &mut self,
        fingerprint: Option<String>,
        held: Option<HeldRequest>,
        now: HeldRequest,
    ) -> bool {
        self.journal_stale = true;
        let known = held.as_ref().is_some_and(|held| held.item.is_some());
        let (answer, answered_in) = held
            .map(|held| (held.answer, held.answered_in))
            .unwrap_or_default();
        if let Some(answer) = &answer {
            self.repeated_answers
                .push((now.key.clone(), answer.clone()));
        }
        if let Some(fingerprint) = fingerprint
            && self.asked.len() < MAX_REQUESTS
        {
            self.asked.push(HeldRequest {
                fingerprint,
                answer,
                answered_in,
                ..now
            });
        }
        known
    }

    /// A request left [State::pending]. `unresolved`: the turn failed under it, so if that was the end of the
    /// process it is asked again.
    pub(super) fn note_closed(&mut self, key: &str, unresolved: bool) {
        let Some(index) = self.asked.iter().position(|r| r.key == key) else {
            return;
        };
        self.journal_stale = true;
        let request = self.asked.remove(index);
        if unresolved {
            self.unresolved.push(request);
            self.unresolved_since = Some(std::time::Instant::now());
        }
    }

    /// The agent goes on without what was open in a failed turn.
    pub(super) fn drop_unresolved(&mut self) {
        self.journal_stale |= !self.unresolved.is_empty();
        self.unresolved.clear();
    }

    /// The answer to a request no process is asking right now.
    pub(super) fn answer_held(
        &mut self,
        key: &str,
        answer: &RequestAnswer,
        mode: ApprovalMode,
    ) -> bool {
        let held = self
            .held
            .iter_mut()
            .find(|r| r.key == key && r.answer.is_none());
        let Some(held) = held else {
            return false;
        };
        held.answer = Some(answer.clone());
        held.answered_in = Some(mode);
        self.journal_stale = true;
        true
    }

    /// The first turn after a restart ended: what the agent did not ask again it no longer waits for.
    pub(super) fn settle_held(&mut self, out: &mut Vec<EngineEvent>) {
        for held in std::mem::take(&mut self.held) {
            self.journal_stale = true;
            if let Some(closing) = held.closing() {
                out.push(closing);
            } else if held.expects_action()
                && let Some(turn) = self.turn.as_mut()
            {
                let message = format!(
                    "The agent did not ask again after it restarted, so your answer was not used: {}",
                    held.summary
                );
                turn.projector.notice(message, true, out);
            }
        }
    }

    fn open_requests(&self) -> Kept {
        let lists = self.held.iter().chain(&self.unresolved).chain(&self.asked);
        Kept {
            sequence: self.request_counter,
            requests: lists.take(MAX_REQUESTS).cloned().collect(),
        }
    }
}

impl Shared {
    pub(super) fn approval_mode(&self, state: &State) -> ApprovalMode {
        let access = self.policy.lock().expect("policy").runtime_mode.clone();
        (access, state.in_plan_mode())
    }

    /// Sessions that ask nobody keep nothing: probes, one-off sessions and sandboxed ones.
    fn holds_requests(&self) -> bool {
        !self.probe && !self.text_generation && self.strict_mcp_only_tools.is_none()
    }

    /// A resumed session is ready: show again what its last process was asking.
    pub(super) async fn restore_held_requests(&self) {
        if !self.holds_requests() {
            return;
        }
        let held = Arc::clone(&self.held_requests);
        let (instance, session) = (self.provider_instance_key.clone(), self.session_id());
        let kept = tokio::task::spawn_blocking(move || held.take(&instance, &session)).await;
        let Ok(Some(kept)) = kept else {
            return;
        };
        let mut state = self.state();
        state.request_counter = state.request_counter.max(kept.sequence);
        for request in &kept.requests {
            state.question_keys.insert(request.key.clone());
            if request.is_shown() {
                emit(
                    self,
                    EngineEvent::SessionRequestOpened {
                        key: request.key.clone(),
                        item_id: None,
                        kind: request.kind.clone(),
                        summary: request.summary.clone(),
                        item: request.item.clone(),
                    },
                );
            }
        }
        state.held = kept.requests;
    }

    /// The process ended: keep what it was asking for the next one, unless the person stopped it.
    pub(super) fn keep_held_requests(&self, state: &mut State) {
        if !self.holds_requests() {
            return;
        }
        // The prompt fails when the process dies, a moment before its end is known. A turn that failed
        // longer ago is not what the process ended on.
        if state
            .unresolved_since
            .is_some_and(|at| at.elapsed() > SAME_END)
        {
            state.drop_unresolved();
        }
        let kept = state.open_requests();
        let (instance, session) = (&self.provider_instance_key, self.session_id());
        self.held_requests.record(instance, &session, kept.clone());
        self.held_requests.put(instance, &session, kept);
        state.journal_stale = false;
    }

    /// Bring the journal up to date after the open requests changed.
    pub(super) fn journal_requests(&self) {
        if !self.held_requests.keeps_journals() {
            return;
        }
        let kept = {
            let mut state = self.state();
            if !std::mem::take(&mut state.journal_stale) || !self.holds_requests() {
                return;
            }
            state.open_requests()
        };
        self.held_requests
            .record(&self.provider_instance_key, &self.session_id(), kept);
    }

    /// Give the agent the answers the person gave before it asked again. They pass the same checks as an
    /// answer given now.
    pub(super) fn answer_repeated_requests(self: &Arc<Self>) {
        let answers = std::mem::take(&mut self.state().repeated_answers);
        for (key, answer) in answers {
            let session = AcpSession {
                shared: Arc::clone(self),
            };
            tokio::spawn(async move { session.answer_request(&key, answer).await });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(key: &str, fingerprint: &str) -> HeldRequest {
        HeldRequest {
            key: key.into(),
            sequence: 3,
            fingerprint: fingerprint.into(),
            kind: RequestKind::Question,
            summary: "Which PRIVATE branch?".into(),
            item: None,
            answer: Some(RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: Some("PRIVATE answer".into()),
                answers: None,
            }),
            answered_in: None,
        }
    }

    fn kept(sequence: u64, keys: &[&str]) -> Kept {
        Kept {
            sequence,
            requests: keys.iter().map(|key| request(key, "print")).collect(),
        }
    }

    /// After a host restart the journal still gives a repeated request its key and the next number, and
    /// holds nothing the person read or wrote.
    #[test]
    fn a_journal_outlives_the_host_without_any_text() {
        let dir = tempfile::tempdir().unwrap();
        let held = Arc::new(HeldRequests::default());
        held.keep_journals_in(dir.path().join("held"));
        held.record("agent", "session", kept(7, &["elicitation:q-1"]));
        let path = held.journal("agent", "session").unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(!written.contains("PRIVATE"), "{written}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        let restarted = Arc::new(HeldRequests::default());
        restarted.keep_journals_in(dir.path().join("held"));
        assert!(restarted.take("other", "session").is_none());
        let back = restarted.take("agent", "session").unwrap();
        assert_eq!(back.sequence, 7);
        assert_eq!(back.requests[0].key, "elicitation:q-1");
        assert!(back.requests[0].answer.is_none() && !back.requests[0].is_shown());

        restarted.record("agent", "session", kept(8, &[]));
        assert!(!path.exists(), "nothing is open any more");
        std::fs::write(&path, vec![b' '; MAX_JOURNAL_BYTES as usize + 1]).unwrap();
        assert!(restarted.take("agent", "session").is_none(), "too large");
        std::fs::write(&path, "{").unwrap();
        assert!(
            restarted.take("agent", "session").is_none(),
            "not a journal"
        );
    }

    #[test]
    fn sessions_are_bounded_and_taken_once() {
        let held = HeldRequests::default();
        for n in 0..=MAX_SESSIONS {
            held.put("agent", &format!("s-{n}"), kept(1, &["permission:1"]));
        }
        assert!(held.take("agent", "s-0").is_none(), "the oldest made room");
        assert!(held.take("agent", "s-1").is_some());
        assert!(held.take("agent", "s-1").is_none());
        held.put("agent", "s-2", kept(1, &[]));
        assert!(held.take("agent", "s-2").is_none(), "nothing was open");
    }

    /// The process ended before a kept answer went out: the next one still gets it.
    #[test]
    fn a_kept_answer_stays_until_it_is_delivered() {
        let (shared, _events) = super::super::test_support::test_shared();
        let mut state = shared.state();
        let held = request("permission:3", "print");
        let now = HeldRequest {
            answer: None,
            ..held.clone()
        };
        state.note_asked(Some("print".into()), Some(held), now);
        assert_eq!(state.repeated_answers.len(), 1);
        state.note_closed("permission:3", true);
        let kept = state.open_requests();
        assert_eq!(kept.requests.len(), 1);
        assert!(
            kept.requests[0].answer.is_some(),
            "the answer is still there"
        );
        state.unresolved.clear();
        state.note_asked(Some("print".into()), None, request("permission:3", "print"));
        state.note_closed("permission:3", false);
        assert!(state.open_requests().requests.is_empty(), "delivered");
    }

    #[test]
    fn a_changed_call_is_another_request() {
        let ask = |command: &str, status: &str| {
            json!({"sessionId": "s", "toolCall": {"toolCallId": "c", "status": status,
                "rawInput": {"command": command}}})
        };
        let print = |params: &Value| permission_fingerprint(params, &[]);
        assert!(print(&ask("make", "pending")).is_some());
        assert_eq!(
            print(&ask("make", "pending")),
            print(&ask("make", "in_progress"))
        );
        assert_ne!(
            print(&ask("make", "pending")),
            print(&ask("rm -rf .", "pending"))
        );
        let mut unnamed = ask("make", "pending");
        unnamed["toolCall"]["toolCallId"] = json!(" ");
        assert_eq!(print(&unnamed), None);
    }
}
