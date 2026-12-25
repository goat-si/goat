//! Closed decoders of the artifact library frames.

use super::*;

closed_frame!(closed_artifact_query, (String, String, Option<crate::ArtifactView>, Option<String>, Option<crate::ArtifactSearchIn>, Option<crate::ArtifactKind>, Option<crate::ArtifactPurpose>, Option<String>, Option<ThreadId>, Option<crate::ArtifactSourceKind>, Option<crate::ArtifactSort>, Option<u32>, Option<String>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] view: Option<crate::ArtifactView>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] query: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull", rename = "in")] search_in: Option<crate::ArtifactSearchIn>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] kind: Option<crate::ArtifactKind>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] purpose: Option<crate::ArtifactPurpose>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] project_id: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] thread_id: Option<ThreadId>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] source_kind: Option<crate::ArtifactSourceKind>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] sort: Option<crate::ArtifactSort>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] limit: Option<u32>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] cursor: Option<String>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.view, r.query, r.search_in, r.kind, r.purpose, r.project_id, r.thread_id, r.source_kind, r.sort, r.limit, r.cursor, r.machine));
closed_frame!(closed_artifact_facets, (String, String, Option<crate::ArtifactView>, Option<String>, Option<crate::ArtifactSearchIn>, Option<crate::ArtifactKind>, Option<crate::ArtifactPurpose>, Option<String>, Option<ThreadId>, Option<crate::ArtifactSourceKind>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] view: Option<crate::ArtifactView>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] query: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull", rename = "in")] search_in: Option<crate::ArtifactSearchIn>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] kind: Option<crate::ArtifactKind>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] purpose: Option<crate::ArtifactPurpose>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] project_id: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] thread_id: Option<ThreadId>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] source_kind: Option<crate::ArtifactSourceKind>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.view, r.query, r.search_in, r.kind, r.purpose, r.project_id, r.thread_id, r.source_kind, r.machine));
closed_frame!(closed_artifact_set_archived, (String, String, crate::ArtifactId, bool, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    archived: bool,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.archived, r.machine));
closed_frame!(closed_artifact_set_purpose, (String, String, crate::ArtifactId, Option<crate::ArtifactPurpose>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")] purpose: Option<crate::ArtifactPurpose>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.purpose, r.machine));
closed_frame!(closed_artifact_share, (String, String, crate::ArtifactId, crate::ArtifactShareAction), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    action: crate::ArtifactShareAction
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.action));
closed_frame!(closed_artifact_mark_opened, (String, String, crate::ArtifactId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.machine));
closed_frame!(closed_artifact_previews, (String, String, Vec<crate::ArtifactVersionId>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    version_ids: Vec<crate::ArtifactVersionId>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.version_ids, r.machine));
