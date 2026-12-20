//! Closed-schema artifact WebSocket `ClientFrame` & paged `artifact.read` JSON-RPC builders.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::export_and_validate::{
    validate_artifact_id, validate_artifact_title, validate_client_request_id, validate_frame_id,
    validate_kind, validate_positive_version, validate_promote_path, validate_text_size,
    validate_thread_id,
};
use super::types::{
    ARTIFACT_ENVELOPE_SCHEMA_VERSION, ARTIFACT_LIST_PAGE_LIMIT, ARTIFACT_READ_MAX_BYTES,
    ArtifactStoreError, ArtifactWireFrame,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactListInput {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub limit: Option<i32>,
    #[serde(default)]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactReadTextInput {
    pub artifact_id: String,
    #[serde(default)]
    pub version: Option<i32>,
}

/// Paged `artifact.read` RPC arguments (`startLine`/`startByte`/`endLine`/`maxBytes`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactPagedReadInput {
    pub artifact_id: String,
    #[serde(default)]
    pub version: Option<i32>,
    #[serde(default)]
    pub start_line: Option<i32>,
    #[serde(default)]
    pub start_byte: Option<i32>,
    #[serde(default)]
    pub end_line: Option<i32>,
    #[serde(default)]
    pub max_bytes: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactCreateInput {
    pub title: String,
    pub kind: String,
    pub text: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactUpdateInput {
    pub artifact_id: String,
    pub expected_version: i32,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub old_text: Option<String>,
    #[serde(default)]
    pub new_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactPromoteInput {
    pub thread_id: String,
    pub path: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactPinInput {
    pub artifact_id: String,
    pub version: i32,
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactStarInput {
    pub artifact_id: String,
    pub starred: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactRenameInput {
    pub artifact_id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactRestoreInput {
    pub artifact_id: String,
    pub version: i32,
    pub expected_version: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactDeleteInput {
    pub artifact_id: String,
    pub expected_version: i32,
}

fn encode_frame(
    method: &str,
    client_request_id: &str,
    map: Map<String, Value>,
    phone_allowed: bool,
    required_scope: Option<&str>,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let payload_json = serde_json::to_string(&Value::Object(map)).map_err(|e| {
        ArtifactStoreError::InvalidInput {
            field: "payload",
            reason: e.to_string(),
        }
    })?;
    Ok(ArtifactWireFrame {
        schema_version: ARTIFACT_ENVELOPE_SCHEMA_VERSION,
        method: method.to_owned(),
        client_request_id: client_request_id.to_owned(),
        payload_json,
        phone_allowed,
        required_scope: required_scope.map(str::to_owned),
    })
}

fn base_req_map(
    frame_type: &str,
    req_id: &str,
    client_request_id: &str,
) -> Result<(String, Map<String, Value>), ArtifactStoreError> {
    let rid = validate_frame_id("reqId", req_id)?;
    let cid = validate_client_request_id(client_request_id)?;
    let mut map = Map::new();
    map.insert("type".to_owned(), Value::String(frame_type.to_owned()));
    map.insert("reqId".to_owned(), Value::String(rid.to_owned()));
    map.insert("clientRequestId".to_owned(), Value::String(cid.to_owned()));
    Ok((cid.to_owned(), map))
}

/// Builds a closed-schema `subscribe_artifacts` WebSocket frame (1-hop, never emits `machine`).
pub fn build_subscribe_artifacts_frame(
    sub_id: &str,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let sid = validate_frame_id("subId", sub_id)?;
    let mut map = Map::new();
    map.insert(
        "type".to_owned(),
        Value::String("subscribe_artifacts".to_owned()),
    );
    map.insert("subId".to_owned(), Value::String(sid.to_owned()));
    encode_frame(
        "subscribe_artifacts",
        sid,
        map,
        true,
        Some("orchestration:read"),
    )
}

/// Builds a closed-schema `artifact_list` WebSocket frame (omits `None` fields for `present_nonnull`).
pub fn build_artifact_list_frame(
    req_id: &str,
    client_request_id: &str,
    input: &ArtifactListInput,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let (cid, mut map) = base_req_map("artifact_list", req_id, client_request_id)?;
    if let Some(project_id) = input.project_id.as_deref() {
        let pid = validate_frame_id("projectId", project_id)?;
        map.insert("projectId".to_owned(), Value::String(pid.to_owned()));
    }
    if let Some(thread_id) = input.thread_id.as_deref() {
        let tid = validate_thread_id(thread_id)?;
        map.insert("threadId".to_owned(), Value::String(tid.to_owned()));
    }
    if let Some(kind) = input.kind.as_deref() {
        let k = validate_kind(kind)?;
        map.insert("kind".to_owned(), Value::String(k.to_owned()));
    }
    if let Some(limit) = input.limit {
        if !(1..=ARTIFACT_LIST_PAGE_LIMIT).contains(&limit) {
            return Err(ArtifactStoreError::InvalidInput {
                field: "limit",
                reason: format!("must be between 1 and {ARTIFACT_LIST_PAGE_LIMIT}"),
            });
        }
        map.insert("limit".to_owned(), Value::from(limit));
    }
    if let Some(cursor) = input.cursor.as_deref() {
        let c = validate_frame_id("cursor", cursor)?;
        map.insert("cursor".to_owned(), Value::String(c.to_owned()));
    }
    encode_frame("artifact_list", &cid, map, true, Some("orchestration:read"))
}

/// Builds a closed-schema `artifact_get` WebSocket frame.
pub fn build_artifact_get_frame(
    req_id: &str,
    client_request_id: &str,
    artifact_id: &str,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let (cid, mut map) = base_req_map("artifact_get", req_id, client_request_id)?;
    let aid = validate_artifact_id(artifact_id)?;
    map.insert("artifactId".to_owned(), Value::String(aid.to_owned()));
    encode_frame("artifact_get", &cid, map, true, Some("orchestration:read"))
}

/// Builds a closed-schema `artifact_read_text` WebSocket frame.
pub fn build_artifact_read_text_frame(
    req_id: &str,
    client_request_id: &str,
    input: &ArtifactReadTextInput,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let (cid, mut map) = base_req_map("artifact_read_text", req_id, client_request_id)?;
    let aid = validate_artifact_id(&input.artifact_id)?;
    map.insert("artifactId".to_owned(), Value::String(aid.to_owned()));
    if let Some(version) = input.version {
        let v = validate_positive_version("version", version)?;
        map.insert("version".to_owned(), Value::from(v));
    }
    encode_frame(
        "artifact_read_text",
        &cid,
        map,
        true,
        Some("orchestration:read"),
    )
}

/// Builds a closed-schema paged `artifact.read` JSON-RPC payload (`startLine`/`startByte`/`endLine`/`maxBytes`).
pub fn build_artifact_paged_read_rpc(
    client_request_id: &str,
    input: &ArtifactPagedReadInput,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let cid = validate_client_request_id(client_request_id)?;
    let aid = validate_artifact_id(&input.artifact_id)?;
    if let Some(v) = input.version {
        validate_positive_version("version", v)?;
    }
    if let Some(sl) = input.start_line
        && sl < 1
    {
        return Err(ArtifactStoreError::InvalidInput {
            field: "startLine",
            reason: "lines start at 1".to_owned(),
        });
    }
    if let Some(el) = input.end_line
        && el < 1
    {
        return Err(ArtifactStoreError::InvalidInput {
            field: "endLine",
            reason: "lines start at 1".to_owned(),
        });
    }
    if let (Some(sl), Some(el)) = (input.start_line, input.end_line)
        && el < sl
    {
        return Err(ArtifactStoreError::InvalidInput {
            field: "endLine",
            reason: "endLine cannot be before startLine".to_owned(),
        });
    }
    if let Some(sb) = input.start_byte
        && sb < 0
    {
        return Err(ArtifactStoreError::InvalidInput {
            field: "startByte",
            reason: "must be >= 0".to_owned(),
        });
    }
    if let Some(mb) = input.max_bytes
        && !(1..=ARTIFACT_READ_MAX_BYTES).contains(&mb)
    {
        return Err(ArtifactStoreError::InvalidInput {
            field: "maxBytes",
            reason: format!("must be between 1 and {ARTIFACT_READ_MAX_BYTES}"),
        });
    }

    let mut args = Map::new();
    args.insert("artifactId".to_owned(), Value::String(aid.to_owned()));
    if let Some(v) = input.version {
        args.insert("version".to_owned(), Value::from(v));
    }
    if let Some(sl) = input.start_line {
        args.insert("startLine".to_owned(), Value::from(sl));
    }
    if let Some(sb) = input.start_byte {
        args.insert("startByte".to_owned(), Value::from(sb));
    }
    if let Some(el) = input.end_line {
        args.insert("endLine".to_owned(), Value::from(el));
    }
    if let Some(mb) = input.max_bytes {
        args.insert("maxBytes".to_owned(), Value::from(mb));
    }

    let mut envelope = Map::new();
    envelope.insert(
        "method".to_owned(),
        Value::String("artifact.read".to_owned()),
    );
    envelope.insert("clientRequestId".to_owned(), Value::String(cid.to_owned()));
    envelope.insert("args".to_owned(), Value::Object(args));

    encode_frame(
        "artifact.read",
        cid,
        envelope,
        true,
        Some("orchestration:read"),
    )
}

/// Builds a closed-schema `artifact_create` WebSocket frame (`phone_allowed: false` per `phone_policy.rs`).
pub fn build_artifact_create_frame(
    req_id: &str,
    client_request_id: &str,
    input: &ArtifactCreateInput,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let (cid, mut map) = base_req_map("artifact_create", req_id, client_request_id)?;
    let title = validate_artifact_title(&input.title)?;
    let kind = validate_kind(&input.kind)?;
    validate_text_size(&input.text)?;
    map.insert("title".to_owned(), Value::String(title));
    map.insert("kind".to_owned(), Value::String(kind.to_owned()));
    map.insert("text".to_owned(), Value::String(input.text.clone()));
    if let Some(project_id) = input.project_id.as_deref() {
        let pid = validate_frame_id("projectId", project_id)?;
        map.insert("projectId".to_owned(), Value::String(pid.to_owned()));
    }
    if let Some(thread_id) = input.thread_id.as_deref() {
        let tid = validate_thread_id(thread_id)?;
        map.insert("threadId".to_owned(), Value::String(tid.to_owned()));
    }
    encode_frame("artifact_create", &cid, map, false, Some("local_ui_only"))
}

/// Builds a closed-schema `artifact_update` WebSocket frame (full text) or patch RPC (`oldText`+`newText`).
pub fn build_artifact_update_frame(
    req_id: &str,
    client_request_id: &str,
    input: &ArtifactUpdateInput,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let aid = validate_artifact_id(&input.artifact_id)?;
    let expected = validate_positive_version("expectedVersion", input.expected_version)?;

    match (&input.text, &input.old_text, &input.new_text) {
        (Some(text), None, None) => {
            validate_text_size(text)?;
            let (cid, mut map) = base_req_map("artifact_update", req_id, client_request_id)?;
            map.insert("artifactId".to_owned(), Value::String(aid.to_owned()));
            map.insert("expectedVersion".to_owned(), Value::from(expected));
            map.insert("text".to_owned(), Value::String(text.clone()));
            encode_frame(
                "artifact_update",
                &cid,
                map,
                true,
                Some("orchestration:operate"),
            )
        }
        (None, Some(old_text), Some(new_text)) => {
            let rid = validate_frame_id("reqId", req_id)?;
            let cid = validate_client_request_id(client_request_id)?;
            if old_text.is_empty() {
                return Err(ArtifactStoreError::InvalidInput {
                    field: "oldText",
                    reason: "cannot be empty for patch update".to_owned(),
                });
            }
            validate_text_size(old_text)?;
            validate_text_size(new_text)?;
            let mut args = Map::new();
            args.insert("artifactId".to_owned(), Value::String(aid.to_owned()));
            args.insert("expectedVersion".to_owned(), Value::from(expected));
            args.insert("oldText".to_owned(), Value::String(old_text.clone()));
            args.insert("newText".to_owned(), Value::String(new_text.clone()));
            args.insert("clientRequestId".to_owned(), Value::String(cid.to_owned()));

            let mut envelope = Map::new();
            envelope.insert(
                "method".to_owned(),
                Value::String("artifact.update".to_owned()),
            );
            envelope.insert("reqId".to_owned(), Value::String(rid.to_owned()));
            envelope.insert("clientRequestId".to_owned(), Value::String(cid.to_owned()));
            envelope.insert("args".to_owned(), Value::Object(args));
            encode_frame(
                "artifact.update",
                cid,
                envelope,
                true,
                Some("orchestration:operate"),
            )
        }
        _ => Err(ArtifactStoreError::InvalidInput {
            field: "text",
            reason: "pass either `text`, or both `oldText` and `newText`".to_owned(),
        }),
    }
}

/// Builds a closed-schema `artifact_promote` WebSocket frame (`phone_allowed: false` per `phone_policy.rs`).
pub fn build_artifact_promote_frame(
    req_id: &str,
    client_request_id: &str,
    input: &ArtifactPromoteInput,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let (cid, mut map) = base_req_map("artifact_promote", req_id, client_request_id)?;
    let tid = validate_thread_id(&input.thread_id)?;
    let path = validate_promote_path(&input.path)?;
    map.insert("threadId".to_owned(), Value::String(tid.to_owned()));
    map.insert("path".to_owned(), Value::String(path.to_owned()));
    if let Some(raw_title) = input.title.as_deref() {
        let title = validate_artifact_title(raw_title)?;
        map.insert("title".to_owned(), Value::String(title));
    }
    if let Some(raw_kind) = input.kind.as_deref() {
        let kind = validate_kind(raw_kind)?;
        map.insert("kind".to_owned(), Value::String(kind.to_owned()));
    }
    encode_frame("artifact_promote", &cid, map, false, Some("local_ui_only"))
}

/// Builds a closed-schema `artifact_set_pinned` WebSocket frame.
pub fn build_artifact_set_pinned_frame(
    req_id: &str,
    client_request_id: &str,
    input: &ArtifactPinInput,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let (cid, mut map) = base_req_map("artifact_set_pinned", req_id, client_request_id)?;
    let aid = validate_artifact_id(&input.artifact_id)?;
    let version = validate_positive_version("version", input.version)?;
    map.insert("artifactId".to_owned(), Value::String(aid.to_owned()));
    map.insert("version".to_owned(), Value::from(version));
    map.insert("pinned".to_owned(), Value::Bool(input.pinned));
    encode_frame(
        "artifact_set_pinned",
        &cid,
        map,
        true,
        Some("orchestration:operate"),
    )
}

/// Builds a closed-schema `artifact_set_starred` WebSocket frame.
pub fn build_artifact_set_starred_frame(
    req_id: &str,
    client_request_id: &str,
    input: &ArtifactStarInput,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let (cid, mut map) = base_req_map("artifact_set_starred", req_id, client_request_id)?;
    let aid = validate_artifact_id(&input.artifact_id)?;
    map.insert("artifactId".to_owned(), Value::String(aid.to_owned()));
    map.insert("starred".to_owned(), Value::Bool(input.starred));
    encode_frame(
        "artifact_set_starred",
        &cid,
        map,
        true,
        Some("orchestration:operate"),
    )
}

/// Builds a closed-schema `artifact_rename` WebSocket frame.
pub fn build_artifact_rename_frame(
    req_id: &str,
    client_request_id: &str,
    input: &ArtifactRenameInput,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let (cid, mut map) = base_req_map("artifact_rename", req_id, client_request_id)?;
    let aid = validate_artifact_id(&input.artifact_id)?;
    let title = validate_artifact_title(&input.title)?;
    map.insert("artifactId".to_owned(), Value::String(aid.to_owned()));
    map.insert("title".to_owned(), Value::String(title));
    encode_frame(
        "artifact_rename",
        &cid,
        map,
        true,
        Some("orchestration:operate"),
    )
}

/// Builds a closed-schema `artifact_restore` WebSocket frame.
pub fn build_artifact_restore_frame(
    req_id: &str,
    client_request_id: &str,
    input: &ArtifactRestoreInput,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let (cid, mut map) = base_req_map("artifact_restore", req_id, client_request_id)?;
    let aid = validate_artifact_id(&input.artifact_id)?;
    let version = validate_positive_version("version", input.version)?;
    let expected = validate_positive_version("expectedVersion", input.expected_version)?;
    map.insert("artifactId".to_owned(), Value::String(aid.to_owned()));
    map.insert("version".to_owned(), Value::from(version));
    map.insert("expectedVersion".to_owned(), Value::from(expected));
    encode_frame(
        "artifact_restore",
        &cid,
        map,
        true,
        Some("orchestration:operate"),
    )
}

/// Builds a closed-schema `artifact_delete` WebSocket frame.
pub fn build_artifact_delete_frame(
    req_id: &str,
    client_request_id: &str,
    input: &ArtifactDeleteInput,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let (cid, mut map) = base_req_map("artifact_delete", req_id, client_request_id)?;
    let aid = validate_artifact_id(&input.artifact_id)?;
    let expected = validate_positive_version("expectedVersion", input.expected_version)?;
    map.insert("artifactId".to_owned(), Value::String(aid.to_owned()));
    map.insert("expectedVersion".to_owned(), Value::from(expected));
    encode_frame(
        "artifact_delete",
        &cid,
        map,
        true,
        Some("orchestration:operate"),
    )
}
