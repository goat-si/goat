//! Thread title generation (P5-T, owner decision 2026-11-30), lifted from v1 at 916b5ccc1b2:
//! apps/server/src/orchestration-v2/ThreadTitleRegenerationService.ts (`execute`: the thread's
//! messages through `formatThreadTitleContext`, the previous title, the person's title
//! instructions and background model, "unchanged" for "New thread" or the same title, the fixed
//! failure sentences) and OwnedEffectDeadline.ts:88-105 (the 120 s deadline). Lane C's contract
//! (crates/goat2-contracts/TITLE_REGENERATION.md): the pending record is written before
//! command_result answers; the completion clears it only when it matches.
//!
//! The job runs off the thread's actor, as one tracked task per request: it waits for the host's
//! one title slot and for host pressure below critical (lane E: a burst of titles must not start a
//! burst of provider processes; a run start slot is not used, since a generation can hold it for
//! two minutes and a title must never hold up a run), and a failure is only a completion record,
//! never a thread error; a panic in the generation settles as a failure, and a completion that
//! cannot be saved is retried, then settled by the next request. GOAT 2 deltas: a second request
//! while a job runs is refused (the store keeps one pending request; v1 replaced it); a title
//! change made while the job ran wins (the completion is "unchanged"; v1 dropped the pending
//! request on a rename). A person's first message requests the automatic title in its own append
//! (`initial_title_request`, written by the actor), with v1's two retries. That first title starts
//! its provider process only once the thread's first run reached its engine (or ended), at most
//! `FIRST_RUN_WAIT` later, so it never competes with the person's first prompt (SB-07).

use std::time::Duration;

use goat2_contracts::{
    LastTitleRegeneration, LogEvent, RequestId, ThreadCard, ThreadChanged, ThreadId, ThreadKind,
    TitleRegeneration, TitleRegenerationOutcome, TitleSource, TurnItemBody,
};
use goat2_engine_api::TextGenerationRequest;

use super::rules::{format_ms, now_ms};
use super::title_prompt::{
    Role, TitleMessage, TitlePromptInput, build_thread_title_prompt, format_thread_title_context,
    output_schema, read_title,
};
use crate::api::Reason;
use crate::core::Host;
use crate::core::actor::Refusal;

/// v1 `OwnedEffectDeadline.generateTitle`.
pub const TITLE_DEADLINE: Duration = Duration::from_secs(120);
/// v1 `GENERATION_FAILED_MESSAGE`: only sentences the host wrote reach the thread.
pub const GENERATION_FAILED: &str = "Title generation failed.";
/// v1's deadline message.
pub const TIMED_OUT: &str = "Title generation took longer than two minutes.";
/// v1's message for a thread without messages.
pub const NO_MESSAGES: &str = "This thread has no messages to title yet.";
/// GOAT 2: the store keeps one pending request per thread.
pub const ALREADY_PENDING: &str = "A title is already being generated for this thread.";
/// Most the automatic first-message title waits for the thread's own first run to reach its
/// engine before it starts a provider process (SB-07); the wait counts toward [TITLE_DEADLINE].
pub const FIRST_RUN_WAIT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Renamed(String),
    Unchanged,
    Failed(&'static str),
}

impl Host {
    /// v1 `thread.title.regenerate`: record the request on the card, then generate the title in
    /// the background (lane C C5-7 `regenerate_thread_title`).
    pub async fn regenerate_thread_title(&self, id: &ThreadId) -> Result<(), Refusal> {
        let request_id = RequestId::new(format!("title_{}", uuid::Uuid::new_v4().simple()));
        let now = format_ms(now_ms());
        // A job for this thread still running answers its own request; a pending request with no
        // job (its completion could not be saved) is settled here, in the new request's write.
        let mut running = self.inner.title_running.lock().expect("title jobs");
        if running.contains(id) {
            return Err(Refusal::new(Reason::NotAllowed, ALREADY_PENDING));
        }
        let mut found = false;
        let mut start_title = String::new();
        let appended = self
            .append_decided(id, |card| {
                found = true;
                start_title = card.title.clone();
                let mut events = Vec::new();
                if let Some(stale) = &card.title_regeneration {
                    events.push(LogEvent::ThreadChanged(Box::new(ThreadChanged {
                        last_title_regeneration: Some(LastTitleRegeneration {
                            request_id: stale.request_id.clone(),
                            outcome: TitleRegenerationOutcome::Failed,
                            message: Some(GENERATION_FAILED.to_owned()),
                            completed_at: now.clone(),
                        }),
                        ..Default::default()
                    })));
                }
                events.push(LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    title_regeneration: Some(TitleRegeneration {
                        request_id: request_id.clone(),
                        started_at: now.clone(),
                    }),
                    ..Default::default()
                })));
                events
            })
            .map_err(|e| match e {
                crate::store::StoreError::ThreadMissing(_) => {
                    Refusal::new(Reason::ThreadNotFound, "thread not found")
                }
                other => Refusal::new(
                    Reason::Internal,
                    format!("the request was not saved: {other}"),
                ),
            })?;
        let Some(appended) = appended.filter(|_| found) else {
            return Err(Refusal::new(Reason::ThreadNotFound, "thread not found"));
        };
        let start_seq = appended.lines.last().map_or(0, |l| l.seq);
        running.insert(id.clone());
        drop(running);
        let job = Job {
            host: self.clone(),
            id: id.clone(),
            request_id,
            start_title,
            initial: None,
            start_seq,
            released: Default::default(),
        };
        let task = tokio::spawn(job.run());
        self.track(&task);
        Ok(())
    }
}

/// v1 `hasTitleSetBeforeFirstMessage` (orchestration-v2/threadTitleGenerationEffect.ts:24-35): a title a
/// person chose (`titleSource: person`) or one set on purpose before the first message is kept;
/// an empty title, "New thread", a "<parent> thread N" placeholder or the seed made from the first
/// message gets the automatic title. A side chat always does.
pub fn title_set_before_first_message(
    title: &str,
    first_message: &str,
    side_chat: bool,
    person: bool,
) -> bool {
    if person {
        return true;
    }
    let title = title.trim();
    let placeholder = title
        .rsplit_once(" thread ")
        .is_some_and(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    // Seeds: the host's first non-blank line (core/commands.rs first_line_title) and the
    // composer's first 80 characters.
    let first_line = first_message
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let seeds = [
        goat2_contracts::text::clamp_chars(first_line, 80),
        first_message.chars().take(80).collect::<String>(),
    ];
    !side_chat
        && !title.is_empty()
        && title != "New thread"
        && !placeholder
        && !seeds.iter().any(|seed| seed.trim() == title)
}

/// Whether a person's message on this card may be its first one (v1 `getMessageCount === 0`):
/// no input, run or engine session yet. A card cached before lane A folded `lastActivityAt` has
/// it absent; such a thread has an engine ref once it ran, so it is never taken for a new one.
pub(crate) fn never_used(card: &ThreadCard) -> bool {
    card.last_activity_at.is_none()
        && card.active_run_id.is_none()
        && card.latest_run_completed_at.is_none()
        && card.engine_ref.is_none()
}

/// v1 `thread.message.send` (Orchestrator.ts:5277-5310): a person's first message records a
/// pending title request in the same commit as the message, unless the title was set on purpose
/// ([title_set_before_first_message]) or a request is already pending. Bot threads keep their
/// bot's name. The caller writes the returned change in the message's own append, so a crash
/// keeps both or neither (a pending request found at restart is settled by the store).
/// Part 4 P4-D: a trivial first message ([goat2_host_kit::title_prompt::trivial_first_message])
/// starts no model call: the change sets the message itself as the title (no pending request).
pub(crate) fn initial_title_request(
    card: &ThreadCard,
    first_message: &str,
    request_id: &RequestId,
    now: &str,
) -> Option<ThreadChanged> {
    let wanted = never_used(card)
        && card.kind != ThreadKind::Bot
        && card.title_regeneration.is_none()
        && !first_message.trim().is_empty()
        && !title_set_before_first_message(
            &card.title,
            first_message,
            card.side_chat_of.is_some(),
            card.title_source == Some(TitleSource::Person),
        );
    if wanted && goat2_host_kit::title_prompt::trivial_first_message(first_message) {
        let title = first_message
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        return (title != card.title).then(|| ThreadChanged {
            title: Some(title),
            ..Default::default()
        });
    }
    wanted.then(|| ThreadChanged {
        title_regeneration: Some(TitleRegeneration {
            request_id: request_id.clone(),
            started_at: now.to_owned(),
        }),
        ..Default::default()
    })
}

impl Host {
    /// Starts the job for a first-message title request the caller committed
    /// ([initial_title_request]) while holding the running set, with the thread already in it.
    pub(crate) fn spawn_initial_title(
        &self,
        id: &ThreadId,
        request_id: RequestId,
        start_title: String,
        first_message: String,
        start_seq: u64,
    ) {
        let job = Job {
            host: self.clone(),
            id: id.clone(),
            request_id,
            start_title,
            initial: Some(first_message),
            start_seq,
            released: Default::default(),
        };
        let task = tokio::spawn(job.run());
        self.track(&task);
    }
}

/// One title request's background work.
struct Job {
    host: Host,
    id: ThreadId,
    request_id: RequestId,
    start_title: String,
    /// The first message, for the automatic first-message title (v1 kind "initial"); `None` for an
    /// explicit regeneration.
    initial: Option<String>,
    /// The log position of the request: a title change after it is the person's (or another
    /// writer's) and wins over the generated one.
    start_seq: u64,
    /// Set when the completion's write took the thread out of the running set, so the exit guard
    /// leaves alone a newer job's entry.
    released: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Aborts the task when dropped (the job ended, timed out or was aborted at shutdown), so a
/// provider process never outlives its job.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Tells a blocking scan to stop at its next page when the job's future is dropped.
struct CancelOnDrop(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Takes the thread out of the running set however the job ends (panic, abort, an unsaved
/// completion), unless the completion's write already did.
struct Running(
    Host,
    ThreadId,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
);

impl Drop for Running {
    fn drop(&mut self) {
        if self.2.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if let Ok(mut running) = self.0.inner.title_running.lock() {
            running.remove(&self.1);
        }
    }
}

impl Job {
    async fn run(self) {
        let _running = Running(
            self.host.clone(),
            self.id.clone(),
            std::sync::Arc::clone(&self.released),
        );
        let deadline = self.host.inner.opts.title_deadline;
        // Generation runs as its own task, so a panic in it settles as a failure (v1 catches every
        // cause) instead of leaving the request pending.
        let deadline_at = tokio::time::Instant::now() + deadline;
        // The generation reports through a channel; a panic closes it. The task is tracked, so a
        // host shutdown waits for it too, and aborted when this job ends early.
        let (tx, rx) = tokio::sync::oneshot::channel();
        let work = tokio::spawn({
            let host = self.host.clone();
            let id = self.id.clone();
            let previous = self.start_title.clone();
            let initial = self.initial.clone();
            async move {
                let _ =
                    tx.send(generate(&host, &id, &previous, initial.as_deref(), deadline_at).await);
            }
        });
        self.host.track(&work);
        let work = AbortOnDrop(work);
        // Shutdown sets its flag before it drains the tracked tasks: a task tracked after the
        // drain sees the flag here and is aborted with this job instead of outliving the host.
        if self
            .host
            .inner
            .shutting_down
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let outcome = match tokio::time::timeout(deadline, rx).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => {
                tracing::warn!(thread = %self.id, "title generation stopped unexpectedly");
                Outcome::Failed(GENERATION_FAILED)
            }
            Err(_) => Outcome::Failed(TIMED_OUT),
        };
        drop(work);
        // A failed write is retried; if it still fails, the request stays pending and the next
        // request settles it (regenerate_thread_title), or the store does at the next start.
        for (attempt, wait) in [0u64, 1, 2].into_iter().enumerate() {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            match self.complete(&outcome).await {
                Ok(()) => return,
                Err(e) if attempt < 2 => {
                    tracing::warn!(thread = %self.id, error = %e, "title generation: retrying the completion")
                }
                Err(e) => {
                    tracing::warn!(thread = %self.id, error = %e, "title generation: the completion was not saved")
                }
            }
        }
    }

    /// Write the completion on the card, only for the pending request it answers. A title changed
    /// while the job ran stays (the completion says "unchanged"). The log scan for such a change
    /// and the write are one decision: the write commits only on the card the scan read up to, and
    /// is decided again when anything landed in between.
    async fn complete(&self, outcome: &Outcome) -> crate::store::StoreResult<()> {
        for _ in 0..8 {
            let Some(card) = self.host.store().card(&self.id) else {
                return Ok(());
            };
            if card.title_regeneration.as_ref().map(|p| &p.request_id) != Some(&self.request_id) {
                return Ok(());
            }
            let cursor = crate::store::card_cursor(&card);
            let renamed_meanwhile = if matches!(outcome, Outcome::Renamed(_)) {
                let store = std::sync::Arc::clone(self.host.store());
                let (id, after, upto) = (self.id.clone(), self.start_seq, card.applied_seq);
                tokio::task::spawn_blocking(move || {
                    store.read_after(&id, after).map(|lines| {
                        lines.iter().any(|l| {
                            l.seq <= upto
                                && matches!(&l.event, LogEvent::ThreadChanged(c) if c.title.is_some())
                        })
                    })
                })
                .await
                .map_err(|e| std::io::Error::other(e.to_string()))??
            } else {
                false
            };
            let outcome = match outcome {
                Outcome::Renamed(_)
                    if renamed_meanwhile
                        || card.title != self.start_title
                        // The first-message title never replaces a person's title (lane C C5-7).
                        || (self.initial.is_some()
                            && card.title_source == Some(TitleSource::Person)) =>
                {
                    Outcome::Unchanged
                }
                other => other.clone(),
            };
            let (kind, message, title) = match outcome {
                Outcome::Renamed(title) => (TitleRegenerationOutcome::Renamed, None, Some(title)),
                Outcome::Unchanged => (TitleRegenerationOutcome::Unchanged, None, None),
                Outcome::Failed(message) => (
                    TitleRegenerationOutcome::Failed,
                    Some(message.to_owned()),
                    None,
                ),
            };
            let renamed = title.is_some();
            let events = vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                last_title_regeneration: Some(LastTitleRegeneration {
                    request_id: self.request_id.clone(),
                    outcome: kind,
                    message,
                    completed_at: format_ms(now_ms()),
                }),
                title,
                title_source: renamed.then_some(Some(TitleSource::Auto)),
                ..Default::default()
            }))];
            // The completion and leaving the running set are one step under the set's lock, so a
            // request that sees the completed card is never refused as still running (P5-K
            // report); the lock is taken before the write, as a regeneration takes it.
            let written = {
                let mut running = self.host.inner.title_running.lock().expect("title jobs");
                let written = self.host.append_if(&self.id, &cursor, events);
                if matches!(written, Ok(Some(_))) {
                    running.remove(&self.id);
                    self.released
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                }
                written
            };
            if written?.is_some() {
                return Ok(());
            }
        }
        Err(std::io::Error::other("the thread kept changing while the title was saved").into())
    }
}

/// The title the model gives for the thread's messages, or why there is none. Admission comes
/// first, so threads waiting for the title slot read nothing.
async fn generate(
    host: &Host,
    id: &ThreadId,
    previous_title: &str,
    initial: Option<&str>,
    deadline_at: tokio::time::Instant,
) -> Outcome {
    let Some(card) = host.store().card(id) else {
        return Outcome::Failed(GENERATION_FAILED);
    };
    let settings = host.inner.settings.get();
    // The saved background model, or a ready fallback when its provider is off (#4245).
    let Some(selection) =
        crate::git_text::text_generation_route(&host.inner.providers, &host.inner.settings)
    else {
        tracing::warn!(thread = %id, "title generation: no provider can run the background model");
        return Outcome::Failed(GENERATION_FAILED);
    };
    let (factory, target, _engine_kind) = match host
        .inner
        .providers
        .factory_for_start(selection.instance_id.as_str())
    {
        Ok(found) => found,
        Err(why) => {
            tracing::warn!(thread = %id, %why, "title generation: no provider for the background model");
            return Outcome::Failed(GENERATION_FAILED);
        }
    };
    // Admission: one title at a time on this host (its own limit, so it never holds a run's start
    // slot for the length of a generation), and none while the host is under critical pressure.
    // The waits count toward the deadline.
    if initial.is_some() {
        first_run_reached_engine(host, id).await;
    }
    let Ok(title_slot) = std::sync::Arc::clone(&host.inner.title_jobs)
        .acquire_owned()
        .await
    else {
        return Outcome::Failed(GENERATION_FAILED);
    };
    let mut pressure = host.watch_pressure();
    while pressure.borrow().level == crate::pressure::Level::Critical {
        if pressure.changed().await.is_err() {
            break;
        }
    }
    let (title_slot, context) = match initial {
        // v1 kind "initial": the first message alone (buildThreadTitlePrompt limits it).
        Some(message) => (title_slot, message.to_owned()),
        None => match read_context(host, id, &card, title_slot).await {
            Ok(read) => read,
            Err(outcome) => return outcome,
        },
    };
    if context.trim().is_empty() {
        return Outcome::Failed(NO_MESSAGES);
    }
    let _title_slot = title_slot;
    let project_title = card.project_id.as_ref().and_then(|pid| {
        let projects = host.inner.forge.projects().as_ref().ok()?;
        Some(projects.get(pid, false)?.title.as_str().to_owned())
    });
    let prompt = build_thread_title_prompt(&TitlePromptInput {
        message: &context,
        project_title: project_title.as_deref(),
        previous_title: initial.is_none().then_some(previous_title),
        instructions: &settings.thread_title_instructions,
    });
    generate_title(
        host,
        id,
        &card,
        &selection,
        &factory,
        &target,
        prompt,
        previous_title,
        initial.is_some(),
        deadline_at,
    )
    .await
}

/// SB-07: the automatic first-message title stays off the critical path of the person's first
/// prompt. Its provider process starts only once the thread's first run reached its engine, or no
/// run is pending any more (it ended, failed or was cancelled), and at most [FIRST_RUN_WAIT] after
/// the request, so a start stuck behind a sign-in or a full host never holds the title for good.
/// The thread's live feed wakes the check; a short tick covers lines that publish nothing live.
async fn first_run_reached_engine(host: &Host, id: &ThreadId) {
    const TICK: Duration = Duration::from_millis(100);
    let until = tokio::time::Instant::now() + FIRST_RUN_WAIT;
    let (mut live, _) = host.watch(id);
    loop {
        let Some(fold) = host.store().fold(id) else {
            return;
        };
        let reached = fold.active_run_id.is_some() && fold.active_run_reached_engine;
        let nothing_pending = fold.active_run_id.is_none() && fold.queued_inputs.is_empty();
        let now = tokio::time::Instant::now();
        if reached || nothing_pending || now >= until {
            return;
        }
        match tokio::time::timeout_at(until.min(now + TICK), live.recv()).await {
            Err(_) | Ok(Ok(_)) | Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
            Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => {
                tokio::time::sleep_until(until.min(now + TICK)).await;
            }
        }
    }
}

/// The thread's formatted contents for a regeneration, read in bounded pages while holding the
/// title slot (handed back with the result).
async fn read_context(
    host: &Host,
    id: &ThreadId,
    card: &goat2_contracts::ThreadCard,
    title_slot: tokio::sync::OwnedSemaphorePermit,
) -> Result<(tokio::sync::OwnedSemaphorePermit, String), Outcome> {
    let store = std::sync::Arc::clone(host.store());
    let thread = id.clone();
    let end = card.applied_seq + 1;
    // The scan holds the title slot until it really ends (a timed-out job's scan cannot overlap the
    // next one) and stops between pages once this job is gone.
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _cancel_on_drop = CancelOnDrop(std::sync::Arc::clone(&cancel));
    let scan = tokio::task::spawn_blocking(move || {
        let messages = title_messages(
            |before, limit| {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return Err(std::io::Error::other("the title job ended").into());
                }
                store.read_page(&thread, before, limit)
            },
            |blob| store.read_blob(&thread, blob),
            end,
        );
        (title_slot, messages)
    })
    .await;
    let (title_slot, messages) = match scan {
        Ok((slot, messages)) => (slot, messages),
        Err(_) => return Err(Outcome::Failed(GENERATION_FAILED)),
    };
    let messages = match messages {
        Ok(messages) => messages,
        Err(e) => {
            tracing::warn!(thread = %id, error = %e, "title generation: the thread could not be read");
            return Err(Outcome::Failed(GENERATION_FAILED));
        }
    };
    Ok((title_slot, format_thread_title_context(&messages)))
}

/// Ask the background model for the title and read its answer. The automatic first-message title
/// is tried up to three times, 2 s and 4 s apart, as v1 retries an initial title; a provider's
/// refusal for good (`EngineError::Refused`: auth, permission, quota) ends it at once, as v1 never
/// retries those. A sign-in prompt is left to the thread's own session.
#[allow(clippy::too_many_arguments)]
async fn generate_title(
    host: &Host,
    id: &ThreadId,
    card: &goat2_contracts::ThreadCard,
    selection: &goat2_contracts::ModelSelection,
    factory: &std::sync::Arc<dyn goat2_engine_api::EngineFactory>,
    target: &goat2_engine_api::ProviderTarget,
    prompt: String,
    previous_title: &str,
    initial: bool,
    deadline_at: tokio::time::Instant,
) -> Outcome {
    let _ = host;
    let reasoning_effort =
        crate::core::instructions::extract_reasoning_effort(selection.options.as_deref());
    let attempts = if initial { 3 } else { 1 };
    let mut answer = None;
    for attempt in 0..attempts {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(2 << (attempt - 1))).await;
        }
        let result = factory
            .generate_text(
                target,
                TextGenerationRequest {
                    thread_id: Some(id.clone()),
                    model: selection.model.clone(),
                    reasoning_effort: reasoning_effort.clone(),
                    prompt: prompt.clone(),
                    output_schema: output_schema(),
                    cwd: card.resolved_cwd().to_owned().into(),
                    // What is left of the job's deadline after the waits.
                    timeout: deadline_at.saturating_duration_since(tokio::time::Instant::now()),
                },
            )
            .await;
        match result {
            Ok(value) => {
                answer = Some(value);
                break;
            }
            Err(e) => {
                // Driver errors are fixed text (EngineFactory::generate_text rules); kept in the log.
                tracing::warn!(thread = %id, error = %e, attempt, "title generation failed");
                if matches!(e, goat2_engine_api::EngineError::Refused { .. }) {
                    break;
                }
            }
        }
    }
    let Some(answer) = answer else {
        return Outcome::Failed(GENERATION_FAILED);
    };
    let Some(title) = read_title(&answer) else {
        tracing::warn!(thread = %id, "title generation: the answer did not match its schema");
        return Outcome::Failed(GENERATION_FAILED);
    };
    let title = title.trim();
    // v1: "New thread" is unchanged; a regeneration that keeps the title is unchanged too.
    if title.is_empty() || title == "New thread" || (!initial && title == previous_title.trim()) {
        Outcome::Unchanged
    } else {
        Outcome::Renamed(goat2_contracts::text::clamp_chars(
            title,
            goat2_contracts::limits::CARD_TITLE_MAX_CHARS,
        ))
    }
}

/// Lines per page of the bounded read (as the store pages).
const PAGE: usize = 512;
/// Most pages read backward for recent messages (about 200 000 lines), and forward for the first
/// person message. A thread past them is titled from what was read: past the backward cap, older
/// messages v1 could still have picked are left out (the prompt marks earlier content as
/// truncated); past the forward cap, the prompt starts with the oldest message read instead of
/// the thread's first one.
const MAX_PAGES: usize = 400;
const FIRST_PAGES: usize = 8;

/// The least of v1's 8 000-unit context budget one picked message can use: its role prefix, the
/// joiner and at least min(length, 20) units of its text; 0 for a message the formatter drops
/// (no text, no attachments), which can never be picked (`limitTitleMessage` keeps either the
/// whole text or about its budget, and is never given less than 22).
fn min_cost(role: Role, text: &str, attachments: bool) -> i64 {
    if text.trim().is_empty() && !attachments {
        return 0;
    }
    let prefix = match role {
        Role::User => 6,
        Role::Assistant => 11,
    };
    prefix + 2 + text.trim().encode_utf16().count().min(20) as i64
}

/// A kept text cut to its first and last 8 000 UTF-16 units: `limitTitleMessage` keeps at most
/// 4 000 from either end within an 8 000 budget, so the title prompt is the same.
fn cut_ends(text: String) -> String {
    // Trimmed first, as v1's formatter trims before it limits.
    let text = text.trim();
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= 16_000 {
        return text.to_owned();
    }
    let mut out = String::from_utf16_lossy(&units[..8_000]);
    out.push_str(&String::from_utf16_lossy(&units[units.len() - 8_000..]));
    out
}

/// The thread's user messages and final answers in the order the engine got them (v1 reads its
/// user and assistant messages), read in bounded pages: a person's input counts once it was
/// delivered (`input.delivered` accepted), with the edits made while it was queued; a cancelled
/// or still queued input never counts. Pages are read backward from `end` until no older
/// message of either role could still be picked by v1's selection (`min_cost`), then the first
/// person message is found forward. Texts are cut by `cut_ends`.
pub fn title_messages(
    mut read_page: impl FnMut(
        u64,
        usize,
    ) -> crate::store::StoreResult<(Vec<goat2_contracts::LogLine>, bool)>,
    mut read_blob: impl FnMut(&goat2_contracts::BlobRef) -> crate::store::StoreResult<Vec<u8>>,
    end: u64,
) -> crate::store::StoreResult<Vec<TitleMessage>> {
    use goat2_contracts::{DeliveryOutcome, InputId};
    use std::collections::HashMap;
    let mut text_of = |blob: Option<&goat2_contracts::BlobRef>,
                       text: String|
     -> crate::store::StoreResult<String> {
        Ok(cut_ends(match blob {
            Some(blob) => String::from_utf8(read_blob(blob)?)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?,
            None => text,
        }))
    };
    let mut found: Vec<(u64, TitleMessage)> = Vec::new();
    let mut delivered: HashMap<InputId, u64> = HashMap::new();
    let mut edits: HashMap<InputId, String> = HashMap::new();
    let (mut users, mut assistants) = (0i64, 0i64);
    let mut before = end;
    let mut reached_start = false;
    let mut oldest_read = end;
    for _ in 0..MAX_PAGES {
        let (lines, more) = read_page(before, PAGE)?;
        let Some(first) = lines.first() else {
            reached_start = true;
            break;
        };
        before = first.seq;
        oldest_read = first.seq;
        for line in lines.into_iter().rev() {
            match line.event {
                LogEvent::InputDelivered(d) if d.outcome == DeliveryOutcome::Accepted => {
                    delivered.entry(d.input_id).or_insert(line.seq);
                }
                LogEvent::InputChanged(change) => {
                    if let Some(text) = change.text
                        && delivered.contains_key(&change.input_id)
                    {
                        edits.entry(change.input_id).or_insert(text);
                    }
                }
                LogEvent::InputAccepted(input) if input.from.is_human() => {
                    if let Some(at) = delivered.remove(&input.input_id) {
                        let text = cut_ends(edits.remove(&input.input_id).unwrap_or(input.text));
                        users += min_cost(Role::User, &text, !input.attachments.is_empty());
                        found.push((
                            at,
                            TitleMessage {
                                role: Role::User,
                                text,
                                attachments: input
                                    .attachments
                                    .into_iter()
                                    .map(|a| a.name)
                                    .collect(),
                            },
                        ));
                    }
                }
                LogEvent::ItemCompleted(done) => {
                    if let TurnItemBody::AssistantMessage {
                        text,
                        streaming: false,
                        ..
                    } = done.item.body
                    {
                        let text = text_of(done.blob.as_ref(), text)?;
                        assistants += min_cost(Role::Assistant, &text, false);
                        found.push((
                            line.seq,
                            TitleMessage {
                                role: Role::Assistant,
                                text,
                                attachments: Vec::new(),
                            },
                        ));
                    }
                }
                _ => {}
            }
        }
        if !more {
            reached_start = true;
            break;
        }
        // Older messages can no longer be picked once each role's more recent ones would use up
        // the budget, and every delivered input read so far has its text.
        if users >= 8_000 && assistants >= 8_000 && delivered.is_empty() {
            break;
        }
    }
    if !reached_start {
        // The first person message (v1 always keeps it), read forward from the start.
        let mut queued: HashMap<InputId, TitleMessage> = HashMap::new();
        // Windows of PAGE sequence numbers from the start. The store reads backward and may return
        // fewer lines than asked (its byte limit), so each window is read backward until it
        // reaches the window's start, then handled in order.
        let mut lo = 0u64;
        let mut reads = 0;
        'pages: for _ in 0..FIRST_PAGES {
            if lo > oldest_read {
                break;
            }
            let hi = lo + PAGE as u64;
            let mut window: Vec<goat2_contracts::LogLine> = Vec::new();
            let mut before = hi;
            loop {
                reads += 1;
                if reads > FIRST_PAGES * 4 {
                    break 'pages;
                }
                let (lines, more) = read_page(before, PAGE)?;
                let Some(first) = lines.first().map(|l| l.seq) else {
                    break;
                };
                let earlier: Vec<_> = lines.into_iter().filter(|l| l.seq >= lo).collect();
                window.splice(0..0, earlier);
                if first <= lo || !more {
                    break;
                }
                before = first;
            }
            for line in window {
                match line.event {
                    LogEvent::InputAccepted(input) if input.from.is_human() => {
                        queued.insert(
                            input.input_id,
                            TitleMessage {
                                role: Role::User,
                                text: cut_ends(input.text),
                                attachments: input
                                    .attachments
                                    .into_iter()
                                    .map(|a| a.name)
                                    .collect(),
                            },
                        );
                    }
                    LogEvent::InputChanged(change) => {
                        if let (Some(m), Some(text)) =
                            (queued.get_mut(&change.input_id), change.text)
                        {
                            m.text = cut_ends(text);
                        }
                    }
                    LogEvent::InputDelivered(d) if d.outcome == DeliveryOutcome::Accepted => {
                        if let Some(first) = queued.remove(&d.input_id) {
                            // v1's first user section: blank messages (no text, no attachments)
                            // are not sections, so the search goes on past them.
                            if first.text.trim().is_empty() && first.attachments.is_empty() {
                                continue;
                            }
                            if !found.iter().any(|(seq, _)| *seq == line.seq) {
                                found.push((line.seq, first));
                            }
                            break 'pages;
                        }
                    }
                    _ => {}
                }
            }
            lo = hi;
        }
    }
    found.sort_by_key(|(seq, _)| *seq);
    Ok(found.into_iter().map(|(_, m)| m).collect())
}

#[cfg(test)]
mod tests {
    use super::title_set_before_first_message as set;

    #[test]
    fn a_title_set_on_purpose_is_kept_and_seeds_and_placeholders_are_not() {
        let msg = "fix the login page\nand the logout";
        assert!(
            !set("fix the login page", msg, false, false),
            "the host's first-line seed"
        );
        assert!(!set("", msg, false, false));
        assert!(!set("New thread", msg, false, false));
        assert!(
            !set("Release plan thread 2", msg, false, false),
            "a placeholder"
        );
        assert!(
            !set("Chosen Title", msg, true, false),
            "a side chat always gets one"
        );
        assert!(set("Chosen Title", msg, false, false));
        assert!(
            set("fix the login page", msg, false, true),
            "a person's title"
        );
        let long = "x".repeat(100);
        assert!(
            !set(&"x".repeat(80), &long, false, false),
            "the composer's 80-character seed"
        );
    }
}
