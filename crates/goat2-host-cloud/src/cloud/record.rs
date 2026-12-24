//! How what a provider says gets into a session's row, from the dispatcher or from a driver's task that outlives its request.

use std::sync::Arc;

use chrono::{DateTime, SecondsFormat, Utc};
use goat2_contracts::CloudAgentProviderIdKnown;

use super::redact::Redactor;
use super::sessions::{SessionBook, SessionRow};
use super::turns::Turn;
use super::urls;
use crate::drivers::SessionUpdate;

/// Characters kept of a provider's text.
pub(super) const MAX_TEXT: usize = 2000;

pub(super) fn time(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Whether a provider's session id can be kept. Its format is checked where an address is built from it.
pub(super) fn plain_id(id: &str) -> bool {
    (1..=256).contains(&id.len()) && !id.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Writes what the provider said into a row. Addresses are checked and the page is built from the session's id.
pub(super) fn apply(
    row: &mut SessionRow,
    provider: CloudAgentProviderIdKnown,
    update: SessionUpdate,
) {
    fn set<T>(field: &mut Option<T>, value: Option<T>) {
        if value.is_some() {
            *field = value;
        }
    }
    let short = |text: String| text.chars().take(MAX_TEXT).collect::<String>();
    let state = &mut row.state;
    if let Some(lifecycle) = update.lifecycle {
        state.lifecycle = lifecycle;
    }
    let id = update.session_id.filter(|id| plain_id(id));
    set(&mut state.session_id, id);
    let page = (state.session_id.as_deref()).and_then(|id| urls::session_page(provider, id));
    state.url = page.or_else(|| urls::home_page(provider).map(str::to_owned));
    set(&mut state.title, update.title.map(short));
    set(&mut state.branch, update.branch.map(short));
    let pull_request = (update.pull_request_url).and_then(|url| urls::pull_request_page(&url).ok());
    set(&mut state.pull_request_url, pull_request);
    set(&mut state.keep_awake, update.keep_awake);
    set(&mut state.spent_cents, update.spent_cents);
    set(&mut state.max_cost_cents, update.max_cost_cents);
    set(&mut state.resources, update.resources);
    // A message explains the state it came with.
    state.message = update.message.map(short);
    set(&mut row.stream_position, update.stream_position);
    state.updated_at = time(Utc::now());
}

/// The row of the session a step is about, and the session's turn. A driver's task can keep it after the request ended.
#[derive(Clone)]
pub struct SessionRecord {
    pub(super) book: Arc<SessionBook>,
    pub(super) id: String,
    pub(super) provider: CloudAgentProviderIdKnown,
    pub(super) redactor: Arc<Redactor>,
    pub(super) turn: Turn,
}

impl SessionRecord {
    /// Writes what is known now, redacted.
    pub async fn settle(&self, update: SessionUpdate) {
        if let Some(update) = self.redactor.value(&update) {
            let write = |row: &mut SessionRow| apply(row, self.provider, update);
            self.book.update(&self.id, write).await;
        }
    }

    /// Whether a person asked to end the session's work since the step arrived.
    pub fn halted(&self) -> bool {
        self.turn.halted()
    }
}
