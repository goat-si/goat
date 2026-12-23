// Parity-Pair: packages/goat2-client/runtime/notes/outbox.ts
//! Rows of the durable note outbox and the rules that move them (`packages/goat2-client/runtime/notes/outbox.ts`).
//!
//! The caller stores the row a rule returns before it acts on it. Nothing here does I/O or reads a clock.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::path::{NotesWireError, note_outbox_path};
use super::store::{MAX_NOTE_BODY_BYTES, MAX_NOTE_TITLE_CHARS};
use super::wire::NoteStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteOutboxState {
    Pending,
    Conflict,
}

/// One unsent edit, in a form that reads both native rows and rows the React Native app saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteOutboxRow {
    pub environment_id: String,
    pub path: String,
    #[serde(default)]
    pub title: Option<String>,
    pub body: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub base_revision: Option<String>,
    #[serde(alias = "localUpdatedAt")]
    pub local_updated_at_ms: u64,
    pub state: NoteOutboxState,
    #[serde(default)]
    pub conflict_remote_json: Option<String>,
    #[serde(default, deserialize_with = "read_in_flight")]
    pub in_flight: bool,
}

/// The React Native app stores the sent edit itself, or null.
fn read_in_flight<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(value.is_object() || value == Value::Bool(true))
}

/// One edit to queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteOutboxEdit {
    pub environment_id: String,
    pub path: String,
    pub title: Option<String>,
    pub body: String,
    pub status: Option<String>,
    pub tags: Vec<String>,
    pub base_revision: Option<String>,
    pub now_ms: u64,
}

impl NoteOutboxEdit {
    /// Checks the edit and makes its path canonical. A path the contract refuses is kept as written: the text stays
    /// queued, and the hub request for it fails.
    pub fn validated(mut self) -> Result<Self, NotesWireError> {
        self.path = note_outbox_path(&self.path);
        if self
            .title
            .as_ref()
            .is_some_and(|title| title.chars().count() > MAX_NOTE_TITLE_CHARS)
        {
            return Err(NotesWireError::InvalidField {
                field: "title",
                reason: format!("has at most {MAX_NOTE_TITLE_CHARS} characters"),
            });
        }
        if self.body.len() > MAX_NOTE_BODY_BYTES {
            return Err(NotesWireError::BodyTooLarge {
                bytes: self.body.len() as u64,
                max: MAX_NOTE_BODY_BYTES as u64,
            });
        }
        if let Some(status) = &self.status {
            serde_json::from_value::<NoteStatus>(Value::String(status.clone())).map_err(|_| {
                NotesWireError::InvalidField {
                    field: "status",
                    reason: "must be idea, doing or done".to_owned(),
                }
            })?;
        }
        Ok(self)
    }
}

impl NoteOutboxRow {
    /// Reads a stored row. A request cannot outlive its process, so the row comes back as not in flight, together
    /// with whether it was.
    pub fn restore(raw: &str) -> Result<(Self, bool), NotesWireError> {
        let invalid = |error: serde_json::Error| NotesWireError::InvalidJson {
            reason: error.to_string(),
        };
        let value: Value = serde_json::from_str(raw).map_err(invalid)?;
        let current = value
            .get("current")
            .filter(|current| !current.is_null())
            .map(Value::to_string);
        let mut row: Self = serde_json::from_value(value).map_err(invalid)?;
        row.conflict_remote_json = row.conflict_remote_json.or(current);
        let was_in_flight = std::mem::replace(&mut row.in_flight, false);
        Ok((row, was_in_flight))
    }

    /// Queues `edit` over the row already kept for the same note. The first edit's base stays, and the version always
    /// grows, so an older reply cannot acknowledge this edit.
    pub fn with_edit(previous: Option<&Self>, edit: NoteOutboxEdit) -> Self {
        let Some(previous) = previous else {
            return Self {
                environment_id: edit.environment_id,
                path: edit.path,
                title: edit.title,
                body: edit.body,
                status: edit.status,
                tags: edit.tags,
                base_revision: edit.base_revision,
                local_updated_at_ms: edit.now_ms,
                state: NoteOutboxState::Pending,
                conflict_remote_json: None,
                in_flight: false,
            };
        };
        Self {
            title: edit.title.or_else(|| previous.title.clone()),
            body: edit.body,
            status: edit.status.or_else(|| previous.status.clone()),
            tags: edit.tags,
            local_updated_at_ms: edit
                .now_ms
                .max(previous.local_updated_at_ms.saturating_add(1)),
            path: edit.path,
            ..previous.clone()
        }
    }

    pub fn sent(mut self) -> Result<Self, NotesWireError> {
        if self.state == NoteOutboxState::Conflict || self.in_flight {
            return Err(NotesWireError::InvalidTransition {
                reason: "already in-flight or conflicted".to_owned(),
            });
        }
        self.in_flight = true;
        Ok(self)
    }

    /// Makes a sent edit pending again after its request ended without a saved reply. `flight` is the version that was
    /// sent. A `sent` version that names another request changes nothing, so a late failure cannot release a newer send.
    pub fn clear_in_flight(self, flight: Option<u64>, sent: Option<u64>) -> Option<Self> {
        let named = sent.is_none() || sent == flight;
        (self.in_flight && named).then_some(Self {
            in_flight: false,
            ..self
        })
    }

    pub fn conflicted(self, remote_note_json: String) -> Self {
        Self {
            state: NoteOutboxState::Conflict,
            conflict_remote_json: Some(remote_note_json),
            in_flight: false,
            ..self
        }
    }

    /// Ends a conflict. `None` means the hub's version won and the row goes away.
    pub fn resolved(
        self,
        keep_mine: bool,
        new_base_revision: Option<String>,
    ) -> Result<Option<Self>, NotesWireError> {
        if self.state != NoteOutboxState::Conflict {
            return Err(NotesWireError::InvalidTransition {
                reason: "entry not in conflict".to_owned(),
            });
        }
        Ok(keep_mine.then_some(Self {
            state: NoteOutboxState::Pending,
            base_revision: new_base_revision,
            conflict_remote_json: None,
            in_flight: false,
            ..self
        }))
    }
}
