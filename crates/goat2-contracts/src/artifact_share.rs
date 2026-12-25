//! Sharing one artifact version by link (GOAT Artifacts P2, `docs/design/artifacts-publish.md`): the
//! `artifact_share` command of a local window and its answer. A guest never sees these records: the
//! guest page has its own small answer (goat2-host-gateway `artifact_shares`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::artifact::PublishedSnapshotId;

/// Most live links one machine keeps.
pub const ARTIFACT_MAX_LIVE_SHARES: usize = 200;

/// What `artifact_share` does. Every action answers with the artifact's live links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ArtifactShareAction {
    List {},
    /// What a link to this version would show, and what is taken out of it first.
    Review {
        version: u32,
    },
    /// Makes a link to a version whose review the person approved.
    Create {
        version: u32,
        #[schemars(length(min = 64, max = 64))]
        review_sha256: String,
        /// 1 minute to 90 days.
        #[ts(type = "number")]
        ttl_ms: u64,
    },
    /// Ends a link for good and deletes its copy.
    Revoke {
        snapshot_id: PublishedSnapshotId,
    },
}

impl ArtifactShareAction {
    /// Whether it makes or ends a link.
    pub fn changes(&self) -> bool {
        matches!(self, Self::Create { .. } | Self::Revoke { .. })
    }
}

crate::open_enum! {
    /// Why a line changes in the shared copy.
    pub enum ArtifactShareFindingKind => ArtifactShareFindingKindKnown {
        Secret => "secret",
        /// A path in a person's home folder.
        LocalPath => "local_path",
    }
}

/// One line that changes in the shared copy. Line 0 is a secret that spans lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactShareFinding {
    pub line: u32,
    pub kind: ArtifactShareFindingKind,
}

/// What a link to one version would show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactShareReview {
    pub version: u32,
    /// Names this exact review: source, findings, title and text.
    pub review_sha256: String,
    pub findings: Vec<ArtifactShareFinding>,
    pub shared_title: String,
    /// The text a guest would read; omitted when it is the version's own text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub shared_text: Option<String>,
    /// Why this version cannot be shared; omitted when it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocked: Option<crate::ArtifactSnapshotErrorCode>,
}

/// One live link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactShareLink {
    pub snapshot_id: PublishedSnapshotId,
    pub version: u32,
    pub title: String,
    /// How many findings were taken out of the copy.
    pub redactions: u32,
    #[ts(type = "number")]
    pub created_at_ms: u64,
    #[ts(type = "number")]
    pub expires_at_ms: u64,
    /// The whole link. Its secret part follows `#`, which a browser never sends to a server.
    pub url: String,
}

crate::open_enum! {
    /// Who can open this machine's links, by where their listener is.
    pub enum ArtifactShareReach => ArtifactShareReachKnown {
        ThisMachine => "this_machine",
        /// Whoever reaches the address the owner chose for the listener.
        Network => "network",
        /// The owner's public address in front of the listener.
        Public => "public",
    }
}

/// The answer to `artifact_share`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactSharesValue {
    /// The artifact's live links, newest first.
    pub shares: Vec<ArtifactShareLink>,
    pub reach: ArtifactShareReach,
    /// The links' listener runs. False with live links means that another program holds its address
    /// and that they do not open now.
    pub listening: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub review: Option<ArtifactShareReview>,
    /// The link `create` made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub created: Option<PublishedSnapshotId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_are_closed_and_named_by_op() {
        let id = format!("pub_{}", "a".repeat(32));
        for json in [
            serde_json::json!({"op":"list"}),
            serde_json::json!({"op":"review","version":3}),
            serde_json::json!({"op":"create","version":3,"reviewSha256":"0".repeat(64),"ttlMs":60000}),
            serde_json::json!({"op":"revoke","snapshotId":id}),
        ] {
            let action: ArtifactShareAction = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(serde_json::to_value(&action).unwrap(), json);
            let mut extra = json;
            extra["extra"] = serde_json::json!(1);
            assert!(serde_json::from_value::<ArtifactShareAction>(extra).is_err());
        }
    }
}
