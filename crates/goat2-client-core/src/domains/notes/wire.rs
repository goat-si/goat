//! Closed requests for the Notes hub (`packages/contracts/src/notesRpc.ts`) and the reading of a write's reply.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::path::{NotesWireError, canonical_note_folder, canonical_note_path, utf16_len};
use crate::contracts::RpcRequestSpec;
use crate::indexes::js_trim;

/// Largest note body the hub accepts (`NOTE_BODY_MAX_BYTES`).
pub const NOTE_HUB_BODY_MAX_BYTES: usize = 1024 * 1024;
const MAX_REQUEST_ID_UTF16: usize = 128;
const MAX_ATTACHMENT_ID_UTF16: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteStatus {
    Idea,
    Doing,
    Done,
}

/// A thread linked to a note. `host` is `None` for the hub itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NoteThreadRef {
    pub thread_id: String,
    pub host: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum NoteWorkTarget {
    Hub { project_id: String },
    Host { host: String, project_path: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum NoteWorkspaceStrategy {
    Root,
    Worktree {
        base_ref: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
    },
}

/// Every request a client can make of the Notes hub.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum NotesHubRequest {
    List {
        #[serde(default)]
        folder: Option<String>,
    },
    Read {
        path: String,
    },
    /// `base_revision: None` creates the note and is refused by the hub when it exists.
    Write {
        path: String,
        body: String,
        #[serde(default)]
        status: Option<NoteStatus>,
        base_revision: Option<String>,
    },
    Update {
        path: String,
        #[serde(default)]
        pinned: Option<bool>,
        #[serde(default)]
        relate: Option<NoteThreadRef>,
        #[serde(default)]
        unrelate: Option<NoteThreadRef>,
    },
    Move {
        from: String,
        to: String,
        base_revision: String,
    },
    Delete {
        path: String,
        base_revision: String,
    },
    Subscribe,
    StartWork {
        path: String,
        request_id: String,
        target: NoteWorkTarget,
        #[serde(default)]
        model_selection: Option<Value>,
        #[serde(default)]
        workspace: Option<NoteWorkspaceStrategy>,
    },
    WorkTargets,
    WorkTargetProjects {
        host: String,
    },
    Attach {
        attachment_id: String,
    },
}

fn field_error(field: &'static str, reason: impl Into<String>) -> NotesWireError {
    NotesWireError::InvalidField {
        field,
        reason: reason.into(),
    }
}

fn required(field: &'static str, raw: &str) -> Result<String, NotesWireError> {
    let text = js_trim(raw);
    if text.is_empty() {
        return Err(field_error(field, "must not be empty"));
    }
    Ok(text.to_owned())
}

fn required_max(field: &'static str, raw: &str, max: usize) -> Result<String, NotesWireError> {
    let text = required(field, raw)?;
    if utf16_len(&text) > max {
        return Err(field_error(field, format!("has at most {max} characters")));
    }
    Ok(text)
}

/// True for the sha256 hex the hub uses as a note revision (`NoteRevision`).
pub fn is_note_revision(raw: &str) -> bool {
    raw.len() == 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn revision(raw: &str) -> Result<&str, NotesWireError> {
    if is_note_revision(raw) {
        Ok(raw)
    } else {
        Err(field_error(
            "baseRevision",
            "must be 64 lowercase hex digits",
        ))
    }
}

fn thread_ref(raw: &NoteThreadRef) -> Result<Value, NotesWireError> {
    let host = raw
        .host
        .as_deref()
        .map(|host| required("host", host))
        .transpose()?;
    Ok(json!({ "threadId": required("threadId", &raw.thread_id)?, "host": host }))
}

fn work_target(raw: &NoteWorkTarget) -> Result<Value, NotesWireError> {
    Ok(match raw {
        NoteWorkTarget::Hub { project_id } => {
            json!({ "type": "hub", "projectId": required("projectId", project_id)? })
        }
        NoteWorkTarget::Host { host, project_path } => json!({
            "type": "host",
            "host": required("host", host)?,
            "projectPath": required("projectPath", project_path)?,
        }),
    })
}

fn workspace_strategy(raw: &NoteWorkspaceStrategy) -> Result<Value, NotesWireError> {
    let NoteWorkspaceStrategy::Worktree { base_ref, branch } = raw else {
        return Ok(json!({ "type": "root" }));
    };
    let mut out = json!({ "type": "worktree", "baseRef": required("baseRef", base_ref)? });
    if let Some(branch) = branch {
        out["branch"] = Value::String(required("branch", branch)?);
    }
    Ok(out)
}

fn model_selection(raw: &Value) -> Result<Value, NotesWireError> {
    for key in ["instanceId", "model"] {
        if raw
            .get(key)
            .and_then(Value::as_str)
            .is_none_or(|text| js_trim(text).is_empty())
        {
            return Err(field_error(
                "modelSelection",
                "needs a non-empty instanceId and model",
            ));
        }
    }
    Ok(raw.clone())
}

/// Builds the RPC for one Notes hub request, with every path canonical and every field checked.
pub fn build_notes_hub_request(
    environment_id: &str,
    request: &NotesHubRequest,
) -> Result<RpcRequestSpec, NotesWireError> {
    let mut params = Map::new();
    let mut put = |key: &str, value: Value| {
        params.insert(key.to_owned(), value);
    };
    let method = match request {
        NotesHubRequest::List { folder } => {
            if let Some(folder) = folder {
                put("folder", canonical_note_folder(folder)?.into());
            }
            "notes.list"
        }
        NotesHubRequest::Read { path } => {
            put("path", canonical_note_path(path)?.into());
            "notes.read"
        }
        NotesHubRequest::Write {
            path,
            body,
            status,
            base_revision,
        } => {
            if body.len() > NOTE_HUB_BODY_MAX_BYTES {
                return Err(NotesWireError::BodyTooLarge {
                    bytes: body.len() as u64,
                    max: NOTE_HUB_BODY_MAX_BYTES as u64,
                });
            }
            put("path", canonical_note_path(path)?.into());
            put("body", body.as_str().into());
            if let Some(status) = status {
                put("status", json!(status));
            }
            put(
                "baseRevision",
                json!(base_revision.as_deref().map(revision).transpose()?),
            );
            "notes.write"
        }
        NotesHubRequest::Update {
            path,
            pinned,
            relate,
            unrelate,
        } => {
            put("path", canonical_note_path(path)?.into());
            if let Some(pinned) = pinned {
                put("pinned", (*pinned).into());
            }
            if let Some(link) = relate {
                put("relate", thread_ref(link)?);
            }
            if let Some(link) = unrelate {
                put("unrelate", thread_ref(link)?);
            }
            "notes.update"
        }
        NotesHubRequest::Move {
            from,
            to,
            base_revision,
        } => {
            put("from", canonical_note_path(from)?.into());
            put("to", canonical_note_path(to)?.into());
            put("baseRevision", revision(base_revision)?.into());
            "notes.move"
        }
        NotesHubRequest::Delete {
            path,
            base_revision,
        } => {
            put("path", canonical_note_path(path)?.into());
            put("baseRevision", revision(base_revision)?.into());
            "notes.delete"
        }
        NotesHubRequest::Subscribe => "notes.subscribe",
        NotesHubRequest::StartWork {
            path,
            request_id,
            target,
            model_selection: model,
            workspace,
        } => {
            put("path", canonical_note_path(path)?.into());
            put(
                "requestId",
                required_max("requestId", request_id, MAX_REQUEST_ID_UTF16)?.into(),
            );
            put("target", work_target(target)?);
            if let Some(model) = model {
                put("modelSelection", model_selection(model)?);
            }
            if let Some(workspace) = workspace {
                put("workspace", workspace_strategy(workspace)?);
            }
            "notes.startWork"
        }
        NotesHubRequest::WorkTargets => "notes.workTargets",
        NotesHubRequest::WorkTargetProjects { host } => {
            put("host", required("host", host)?.into());
            "notes.workTargetProjects"
        }
        NotesHubRequest::Attach { attachment_id } => {
            put(
                "attachmentId",
                required_max("attachmentId", attachment_id, MAX_ATTACHMENT_ID_UTF16)?.into(),
            );
            "notes.attach"
        }
    };
    Ok(RpcRequestSpec {
        environment_id: environment_id.to_owned(),
        method: method.to_owned(),
        params_json: Value::Object(params).to_string(),
        timeout_ms: None,
    })
}

/// What a client does with the reply to `notes.write` (`deliverNoteWrite` in the React Native app).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteWriteReply {
    /// The hub holds this body as `revision`.
    Saved { revision: String },
    /// The hub holds another version. The person chooses between it and the local edit.
    Conflict {
        current_json: String,
        current_revision: String,
    },
    /// A create met an existing note. Read it, then treat it as a conflict.
    Exists,
    /// Nothing is known to be saved, so the edit stays queued.
    Retry { message: String },
}

const RETRY_MESSAGE: &str = "Note could not sync.";

/// The document's revision, when `value` is a whole note stored at `path`.
fn document_revision<'a>(value: &'a Value, path: &str) -> Option<&'a str> {
    let stored = canonical_note_path(value.get("path")?.as_str()?).ok()?;
    value.get("body")?.as_str()?;
    let revision = value.get("revision")?.as_str()?;
    (stored == path && is_note_revision(revision)).then_some(revision)
}

/// Reads a `notes.write` reply or error. A reply that is not a whole document of `path` never counts as saved.
pub fn classify_note_write_reply(
    path: &str,
    reply_json: &str,
) -> Result<NoteWriteReply, NotesWireError> {
    let path = canonical_note_path(path)?;
    let root: Value =
        serde_json::from_str(reply_json).map_err(|error| NotesWireError::InvalidJson {
            reason: error.to_string(),
        })?;
    // The transport may wrap a result or an error once or twice.
    let mut layers = vec![&root];
    let mut at = 0;
    while at < layers.len() && layers.len() < 16 {
        let layer = layers[at];
        for key in ["error", "data", "cause", "result", "value", "note"] {
            layers.extend(layer.get(key).filter(|inner| inner.is_object()));
        }
        at += 1;
    }
    let text = |layer: &Value, key: &str| layer.get(key).and_then(Value::as_str).map(str::to_owned);

    for layer in &layers {
        if let Some(current) = layer.get("current").filter(|value| value.is_object()) {
            return Ok(match document_revision(current, &path) {
                Some(revision) => NoteWriteReply::Conflict {
                    current_json: current.to_string(),
                    current_revision: revision.to_owned(),
                },
                None => NoteWriteReply::Retry {
                    message: text(layer, "message").unwrap_or_else(|| RETRY_MESSAGE.to_owned()),
                },
            });
        }
    }
    if layers
        .iter()
        .any(|layer| text(layer, "reason").as_deref() == Some("exists"))
    {
        return Ok(NoteWriteReply::Exists);
    }
    let failed = layers.iter().any(|layer| {
        layer.get("error").is_some_and(|error| !error.is_null())
            || text(layer, "_tag").is_some_and(|tag| tag.ends_with("Error"))
    });
    if !failed
        && let Some(revision) = layers
            .iter()
            .find_map(|layer| document_revision(layer, &path))
    {
        return Ok(NoteWriteReply::Saved {
            revision: revision.to_owned(),
        });
    }
    let message = layers
        .iter()
        .find_map(|layer| text(layer, "message").or_else(|| text(layer, "error")))
        .filter(|message| !message.trim().is_empty())
        .unwrap_or_else(|| RETRY_MESSAGE.to_owned());
    Ok(NoteWriteReply::Retry { message })
}
