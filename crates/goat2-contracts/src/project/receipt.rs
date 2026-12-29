//! Keyed project call receipts and `projects.json` version/receipt codecs.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::{Map, Value};
use ts_rs::TS;

use super::{PROJECTS_FILE_VERSION, ProjectText, impl_unknown_tagged_map_schema};
use crate::ids::ProjectId;

crate::open_enum! {
    /// The keyed tool a receipt records (v1 `commandType`, ProjectService.ts:276-355).
    pub enum ProjectReceiptTool => ProjectReceiptToolKnown {
        Create => "project.create",
        Update => "project.update",
        Delete => "project.delete",
    }
}

crate::open_enum! {
    /// Whether the recorded call took effect. A rejected call is replayed too, never re-planned
    /// (v1 ProjectService.ts:315-321, 336-354).
    pub enum ProjectReceiptStatus => ProjectReceiptStatusKnown {
        Accepted => "accepted",
        Rejected => "rejected",
    }
}

/// Why a recorded call was rejected (v1 `ProjectMutationError` causes).
/// Tags are snake_case like every GOAT 2 persisted tag; v1 encoded them as ProjectWorkspaceConflictError / ProjectCommandMissingProjectError / ProjectCommandInvariantError (ProjectService.ts:338-350).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum KnownProjectReceiptError {
    /// Another project already holds this workspace.
    WorkspaceConflict {
        workspace_root: ProjectText,
        conflicting_project_id: ProjectId,
    },
    MissingProject,
    Invariant {
        detail: String,
    },
}

const KNOWN_RECEIPT_ERRORS: [&str; 3] = ["workspace_conflict", "missing_project", "invariant"];

/// A rejection of a type this build does not know, kept as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct UnknownProjectReceiptError(pub Map<String, Value>);

impl_unknown_tagged_map_schema!(UnknownProjectReceiptError, "type", KNOWN_RECEIPT_ERRORS);

/// A recorded rejection: a known cause, or one from a newer build kept as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum ProjectReceiptError {
    Known(KnownProjectReceiptError),
    Unknown(UnknownProjectReceiptError),
}

impl<'de> Deserialize<'de> for ProjectReceiptError {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let map = Map::<String, Value>::deserialize(deserializer)?;
        match map.get("type") {
            Some(Value::String(t)) if KNOWN_RECEIPT_ERRORS.contains(&t.as_str()) => {
                KnownProjectReceiptError::deserialize(Value::Object(map))
                    .map(Self::Known)
                    .map_err(de::Error::custom)
            }
            Some(Value::String(_)) => Ok(Self::Unknown(UnknownProjectReceiptError(map))),
            _ => Err(de::Error::custom("a receipt error needs a string type")),
        }
    }
}

/// A keyed call receipt, atomically persisted with its effect. A retry with the same key,
/// tool, project ID and args digest returns the stored result or rejection; any difference is
/// refused. The host prunes receipts after 24 hours and on each write to at most 200.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(extend("allOf" = [
    {"if": {"properties": {"status": {"const": "accepted"}}}, "then": {"required": ["result"]}},
    {"if": {"properties": {"status": {"const": "rejected"}}}, "then": {"required": ["error"], "not": {"required": ["result"]}}}
]))]
pub struct ProjectReceipt {
    pub client_request_id: crate::project_ops::KeyedClientRequestId,
    pub tool: ProjectReceiptTool,
    pub project_id: ProjectId,
    /// Lowercase SHA-256 of canonical normalized arguments with clientRequestId removed.
    #[serde(
        deserialize_with = "digest_string",
        serialize_with = "serialize_digest"
    )]
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    pub args_digest: String,
    /// RFC 3339 UTC.
    pub at: String,
    pub status: ProjectReceiptStatus,
    /// Success as first returned. Rejected calls must not carry a result.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectReceiptResult")]
    pub result: Option<ProjectReceiptResult>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectReceiptError")]
    pub error: Option<ProjectReceiptError>,
}

fn has_valid_receipt_outcome(
    status: &ProjectReceiptStatus,
    result: &Option<ProjectReceiptResult>,
    error: &Option<ProjectReceiptError>,
) -> bool {
    !((*status == ProjectReceiptStatus::Accepted && result.is_none())
        || (*status == ProjectReceiptStatus::Rejected && (result.is_some() || error.is_none())))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UncheckedProjectReceipt {
    client_request_id: crate::project_ops::KeyedClientRequestId,
    tool: ProjectReceiptTool,
    project_id: ProjectId,
    #[serde(deserialize_with = "digest_string")]
    args_digest: String,
    at: String,
    status: ProjectReceiptStatus,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    result: Option<ProjectReceiptResult>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    error: Option<ProjectReceiptError>,
}

impl TryFrom<UncheckedProjectReceipt> for ProjectReceipt {
    type Error = &'static str;
    fn try_from(r: UncheckedProjectReceipt) -> Result<Self, Self::Error> {
        if !has_valid_receipt_outcome(&r.status, &r.result, &r.error) {
            return Err("invalid receipt result for status");
        }
        Ok(Self {
            client_request_id: r.client_request_id,
            tool: r.tool,
            project_id: r.project_id,
            args_digest: r.args_digest,
            at: r.at,
            status: r.status,
            result: r.result,
            error: r.error,
        })
    }
}

impl<'de> Deserialize<'de> for ProjectReceipt {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        UncheckedProjectReceipt::deserialize(d)?
            .try_into()
            .map_err(de::Error::custom)
    }
}

/// Create, update and delete return a project; create may include commitError.
pub type ProjectReceiptResult = crate::project_ops::ProjectCreateResult;

fn is_valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn digest_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if !is_valid_digest(&s) {
        return Err(de::Error::custom(
            "argsDigest must be 64 lowercase hex characters",
        ));
    }
    Ok(s)
}

fn serialize_digest<S: serde::Serializer>(s: &str, serializer: S) -> Result<S::Ok, S::Error> {
    if !is_valid_digest(s) {
        return Err(serde::ser::Error::custom(
            "argsDigest must be 64 lowercase hex characters",
        ));
    }
    serializer.serialize_str(s)
}

/// At most this many receipts in `projects.json`.
pub const PROJECT_RECEIPTS_MAX: usize = 200;

pub(super) fn bounded_receipts<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<ProjectReceipt>, D::Error> {
    let items = Vec::<ProjectReceipt>::deserialize(d)?;
    if items.len() > PROJECT_RECEIPTS_MAX {
        return Err(de::Error::custom(format!(
            "at most {PROJECT_RECEIPTS_MAX} receipts"
        )));
    }
    if items
        .iter()
        .any(|item| !has_valid_receipt_outcome(&item.status, &item.result, &item.error))
    {
        return Err(de::Error::custom("invalid receipt result for status"));
    }
    Ok(items)
}

pub(super) fn serialize_bounded_receipts<S: serde::Serializer>(
    items: &[ProjectReceipt],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if items.len() > PROJECT_RECEIPTS_MAX {
        return Err(serde::ser::Error::custom("at most 200 receipts"));
    }
    if items
        .iter()
        .any(|item| !has_valid_receipt_outcome(&item.status, &item.result, &item.error))
    {
        return Err(serde::ser::Error::custom(
            "invalid receipt result for status",
        ));
    }
    items.serialize(serializer)
}

pub(super) mod projects_file_version {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};
    pub fn serialize<S: Serializer>(v: &u32, s: S) -> Result<S::Ok, S::Error> {
        if *v != super::PROJECTS_FILE_VERSION {
            return Err(ser::Error::custom("unsupported projects.json version"));
        }
        s.serialize_u32(*v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        let v = u32::deserialize(d)?;
        if v != super::PROJECTS_FILE_VERSION {
            return Err(de::Error::custom(format!(
                "unsupported projects.json version {v}"
            )));
        }
        Ok(v)
    }
}
