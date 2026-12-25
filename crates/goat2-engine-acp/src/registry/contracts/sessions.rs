//! The session types of the ACP registry: list, import and delete (v1 acpRegistry.ts:146-208).

use super::*;

/// v1 `acpRegistry.ts:146-154`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistrySession {
    pub session_id: String,
    pub cwd: String,
    pub additional_directories: Vec<String>,
    #[serde(deserialize_with = "nullable")]
    pub title: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub updated_at: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub imported_thread_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub native_history_pending: Option<bool>,
}
impl Contract for AcpRegistrySession {
    fn normalize(&mut self) -> Checked<()> {
        field("sessionId", || session_id(&mut self.session_id))?;
        field("cwd", || session_path(&self.cwd))?;
        field("additionalDirectories", || {
            each(&mut self.additional_directories, |s| session_path(s))?;
            max_items(&self.additional_directories, 32)
        })?;
        field("title", || opt(&mut self.title, |s| max_len(s, 1_024)))?;
        field("updatedAt", || {
            opt(&mut self.updated_at, |s| max_len(s, 128))
        })?;
        field("importedThreadId", || {
            opt(&mut self.imported_thread_id, check_entity_id)
        })
    }
}

/// v1 `acpRegistry.ts:163-168`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistryListSessionsInput {
    pub instance_id: String,
    pub project_id: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cursor: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub continuation: Option<String>,
}
impl Contract for AcpRegistryListSessionsInput {
    fn normalize(&mut self) -> Checked<()> {
        field("instanceId", || check_instance_id(&mut self.instance_id))?;
        field("projectId", || check_entity_id(&mut self.project_id))?;
        field("cursor", || opt(&mut self.cursor, |s| max_len(s, 2_048)))?;
        field("continuation", || {
            opt(&mut self.continuation, |s| continuation(s))
        })
    }
}

/// v1 `acpRegistry.ts:171-179`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistryListSessionsResult {
    pub sessions: Vec<AcpRegistrySession>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub truncated: Option<bool>,
    #[serde(deserialize_with = "nullable")]
    pub next_cursor: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub continuation: Option<String>,
    pub can_load: bool,
    pub can_resume: bool,
    pub can_delete: bool,
}
impl Contract for AcpRegistryListSessionsResult {
    fn normalize(&mut self) -> Checked<()> {
        field("sessions", || {
            each(&mut self.sessions, Contract::normalize)?;
            max_items(&self.sessions, 256)
        })?;
        field("nextCursor", || {
            opt(&mut self.next_cursor, |s| max_len(s, 2_048))
        })?;
        field("continuation", || {
            opt(&mut self.continuation, |s| continuation(s))
        })
    }
}

/// v1 `acpRegistry.ts:182-190`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistryImportSessionInput {
    pub instance_id: String,
    pub project_id: String,
    pub session_id: String,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub title: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub updated_at: Option<Option<String>>,
}
impl Contract for AcpRegistryImportSessionInput {
    fn normalize(&mut self) -> Checked<()> {
        field("instanceId", || check_instance_id(&mut self.instance_id))?;
        field("projectId", || check_entity_id(&mut self.project_id))?;
        field("sessionId", || session_id(&mut self.session_id))?;
        field("title", || {
            opt_opt(&mut self.title, |s| trimmed_non_empty(s, Some(1_024)))
        })?;
        field("updatedAt", || {
            opt_opt(&mut self.updated_at, |s| trimmed_non_empty(s, Some(128)))
        })
    }
}

/// v1 `acpRegistry.ts:193-198`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistryImportSessionResult {
    pub thread_id: String,
    pub imported: bool,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub native_history_pending: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub native_history_error: Option<String>,
}
impl Contract for AcpRegistryImportSessionResult {
    fn normalize(&mut self) -> Checked<()> {
        field("threadId", || check_entity_id(&mut self.thread_id))?;
        field("nativeHistoryError", || {
            opt(&mut self.native_history_error, |s| max_len(s, 512))
        })
    }
}

/// v1 `acpRegistry.ts:201-205`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistryDeleteSessionInput {
    pub instance_id: String,
    pub project_id: String,
    pub session_id: String,
}
impl Contract for AcpRegistryDeleteSessionInput {
    fn normalize(&mut self) -> Checked<()> {
        field("instanceId", || check_instance_id(&mut self.instance_id))?;
        field("projectId", || check_entity_id(&mut self.project_id))?;
        field("sessionId", || session_id(&mut self.session_id))
    }
}

/// v1 `acpRegistry.ts:208`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpRegistryDeleteSessionResult {
    pub deleted: True,
}
