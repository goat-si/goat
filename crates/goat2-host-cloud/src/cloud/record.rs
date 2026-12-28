//! How what a provider says gets into a session's row, from the dispatcher or from a driver's task that outlives its request.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use chrono::{DateTime, SecondsFormat, Utc};
use goat2_contracts::{CloudAgentLifecycle, CloudAgentProviderIdKnown};

use super::redact::Redactor;
use super::sessions::{SessionBook, SessionRow};
use super::timeline::Note;
use super::turns::Turn;
use super::urls;
use crate::drivers::{Said, SessionUpdate};

/// Characters kept of a provider's text.
pub(super) const MAX_TEXT: usize = 2000;

pub(super) fn time(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Whether a provider's session id can be kept. Its format is checked where an address is built from it.
pub(super) fn plain_id(id: &str) -> bool {
    (1..=256).contains(&id.len()) && !id.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Whether the session works or is about to.
fn at_work(lifecycle: &CloudAgentLifecycle) -> bool {
    lifecycle.is_active() || *lifecycle == CloudAgentLifecycle::Submitting
}

fn notes_of(said: Vec<Said>) -> Vec<Note> {
    (said.into_iter())
        .map(|said| match said {
            Said::Agent(text) => Note::Agent(text),
            Said::Steps(count) => Note::Steps(count),
        })
        .collect()
}

/// Writes what the provider said into a row, and answers what it adds to the conversation. Addresses are checked and the page is built
/// from the session's id.
#[must_use]
pub(super) fn apply(
    row: &mut SessionRow,
    provider: CloudAgentProviderIdKnown,
    update: SessionUpdate,
) -> Vec<Note> {
    fn set<T>(field: &mut Option<T>, value: Option<T>) {
        if value.is_some() {
            *field = value;
        }
    }
    let short = |text: String| text.chars().take(MAX_TEXT).collect::<String>();
    let now = time(Utc::now());
    let state = &mut row.state;
    let before = state.lifecycle.clone();
    if let Some(lifecycle) = update.lifecycle {
        state.lifecycle = lifecycle;
    }
    if at_work(&state.lifecycle) {
        state.completed_at = None;
    } else if at_work(&before)
        // Such a session may go on where this machine does not see it.
        && !matches!(
            state.lifecycle,
            CloudAgentLifecycle::Unknown(_) | CloudAgentLifecycle::Unconfirmed
        )
    {
        state.completed_at = Some(now.clone());
    }
    let id = update.session_id.filter(|id| plain_id(id));
    set(&mut state.session_id, id);
    let page = (state.session_id.as_deref()).and_then(|id| urls::session_page(provider, id));
    state.url = page.or_else(|| urls::home_page(provider).map(str::to_owned));
    set(&mut state.title, update.title.map(short));
    set(&mut state.branch, update.branch.map(short));
    let pull_request = (update.pull_request_url).and_then(|url| urls::pull_request_page(&url).ok());
    let mut notes = notes_of(update.said);
    if pull_request.is_some() && pull_request != state.pull_request_url {
        notes.extend(pull_request.clone().map(Note::PullRequest));
    }
    set(&mut state.pull_request_url, pull_request);
    set(&mut state.keep_awake, update.keep_awake);
    set(&mut state.spent_cents, update.spent_cents);
    set(&mut state.max_cost_cents, update.max_cost_cents);
    set(&mut state.resources, update.resources);
    set(&mut state.diff_stats, update.diff_stats);
    // A message explains the state it came with.
    state.message = update.message.map(short);
    state.message_is_note = (state.message.is_some() && update.is_note).then_some(true);
    if state.lifecycle == CloudAgentLifecycle::Failed && before != CloudAgentLifecycle::Failed {
        notes.push(Note::Failed(state.message.clone()));
    }
    set(&mut row.stream_position, update.stream_position);
    state.updated_at = now;
    notes
}

/// Writes what a provider says into a session's row and conversation, redacted. It does not hold the session's turn, so a driver's task
/// can keep it for as long as the work goes on, and a person can still act on the session.
#[derive(Clone)]
pub struct SessionWriter {
    book: Arc<SessionBook>,
    id: String,
    provider: CloudAgentProviderIdKnown,
    redactor: Arc<Redactor>,
    /// The end of the step's work is written. The answer to the step itself can come later and must not undo it.
    over: Arc<AtomicBool>,
    /// The person's message until it is in the conversation. It comes before whatever the agent says to it.
    prompt: Arc<Mutex<Option<Note>>>,
}

impl SessionWriter {
    /// Writes what is known now.
    pub async fn settle(&self, update: SessionUpdate) {
        self.write(update, false).await;
    }

    /// Writes how the step's work ended.
    pub async fn settle_end(&self, update: SessionUpdate) {
        self.write(update, true).await;
    }

    async fn write(&self, update: SessionUpdate, over: bool) {
        if let Some(update) = self.redactor.value(&update) {
            let mut notes = Vec::new();
            let write = |row: &mut SessionRow| {
                notes = apply(row, self.provider, update);
                if over {
                    // Set while the row is locked, so the step's answer sees both or neither.
                    self.over.store(true, Ordering::SeqCst);
                    // A turn whose program is gone may still run at the provider.
                    if !matches!(
                        row.state.lifecycle,
                        CloudAgentLifecycle::Unknown(_) | CloudAgentLifecycle::Unconfirmed
                    ) {
                        row.state.completed_at = Some(time(Utc::now()));
                    }
                }
            };
            self.book.update(&self.id, write).await;
            if over {
                notes.splice(0..0, self.prompt());
            }
            self.book.tell(&self.id, notes).await;
        }
    }

    /// Adds to the conversation what the agent said while it goes on. The session's state stays as it is.
    pub async fn hear(&self, said: Vec<Said>) {
        let update = SessionUpdate {
            said,
            ..SessionUpdate::default()
        };
        if let Some(update) = self.redactor.value(&update) {
            let mut notes = notes_of(update.said);
            notes.splice(0..0, self.prompt());
            self.book.tell(&self.id, notes).await;
        }
    }

    /// The person's message, unless it is in the conversation already.
    fn prompt(&self) -> Option<Note> {
        (self.prompt.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

/// Writes the answer to a start or a message. An end that is written already stays, with what was said about it.
pub(super) fn apply_answer(
    row: &mut SessionRow,
    record: Option<&SessionRecord>,
    provider: CloudAgentProviderIdKnown,
    update: SessionUpdate,
) -> Vec<Note> {
    let over = record.is_some_and(|record| record.writer.over.load(Ordering::SeqCst));
    let kept = over.then(|| {
        let state = &row.state;
        (
            state.lifecycle.clone(),
            state.message.clone(),
            state.message_is_note,
            state.completed_at.clone(),
        )
    });
    let notes = apply(row, provider, update);
    if let Some((lifecycle, message, message_is_note, completed_at)) = kept {
        row.state.lifecycle = lifecycle;
        row.state.message = message;
        row.state.message_is_note = message_is_note;
        row.state.completed_at = completed_at;
    }
    notes
}

/// The row of the session a step is about, and the session's turn. A driver's task that keeps it keeps every other step waiting, so one
/// that outlives the step takes only the [SessionRecord::writer].
#[derive(Clone)]
pub struct SessionRecord {
    writer: SessionWriter,
    turn: Turn,
}

impl SessionRecord {
    pub(super) fn new(
        book: Arc<SessionBook>,
        id: String,
        provider: CloudAgentProviderIdKnown,
        redactor: Arc<Redactor>,
        turn: Turn,
        prompt: Option<String>,
    ) -> Self {
        let writer = SessionWriter {
            book,
            id,
            provider,
            redactor,
            over: Arc::default(),
            prompt: Arc::new(Mutex::new(prompt.map(Note::Prompt))),
        };
        Self { writer, turn }
    }

    /// The person's message, unless the agent was quicker to answer it.
    pub(super) fn prompt(&self) -> Option<Note> {
        self.writer.prompt()
    }

    pub fn writer(&self) -> SessionWriter {
        self.writer.clone()
    }

    /// Writes what is known now, redacted.
    pub async fn settle(&self, update: SessionUpdate) {
        self.writer.settle(update).await;
    }

    /// Whether a person asked to end the session's work since the step arrived.
    pub fn halted(&self) -> bool {
        self.turn.halted()
    }
}
