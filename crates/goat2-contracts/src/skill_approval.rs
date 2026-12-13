//! Fail-closed Skill Modification Diff Proposal Card & First-Reply-Wins CAS Approval Gate
//! contracts (`[P0 H4-#7]`, Part 6-02 §2.2).
//!
//! Security invariants enforced at the wire boundary:
//! - `always_allow_forbidden` MUST serialize and deserialize strictly as `true` (`false` is
//!   rejected; JSON Schema emits `"const": true`; TypeScript emits `true`).
//! - `SkillApprovalDecision` contains ONLY `approve_once` and `reject` (no `always_allow`).
//! - `base_content_sha256` is validated as 64 lowercase hex characters: `create` requires
//!   [`SKILL_ABSENT_BASE_SHA256`] (64 zeros) and `modify` / `delete` / `rename` forbid it.
//! - `SkillApprovalReply` uses `deny_unknown_fields` and carries ONLY decision metadata (never
//!   file contents or target paths, preventing diff-to-write bait-and-switch).
//! - `decision_token` is redacted in `Debug` output and omitted from [`SkillApprovalTombstone`].

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use ts_rs::TS;

/// Canonical `base_content_sha256` sentinel for `create` proposals targeting a not-yet-existing
/// skill file (distinct from `SHA-256("")`, preventing collisions with existing 0-byte files).
pub const SKILL_ABSENT_BASE_SHA256: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

/// Returns `true` iff `value` is exactly 64 lowercase hexadecimal characters.
pub fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate_non_empty(value: &str, field: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("{field} must be non-empty"));
    }
    Ok(())
}

fn validate_sha256(value: &str, field: &str) -> Result<(), String> {
    if !is_valid_sha256_hex(value) {
        return Err(format!(
            "{field} must be 64 lowercase hexadecimal characters"
        ));
    }
    Ok(())
}

fn serialize_always_true<S: Serializer>(value: &bool, serializer: S) -> Result<S::Ok, S::Error> {
    if !*value {
        return Err(ser::Error::custom(
            "alwaysAllowForbidden must be true for all skill modification proposals",
        ));
    }
    serializer.serialize_bool(true)
}

fn deserialize_always_true<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    if bool::deserialize(deserializer)? {
        Ok(true)
    } else {
        Err(de::Error::custom(
            "alwaysAllowForbidden must be true for all skill modification proposals",
        ))
    }
}

/// Ownership scope of a proposed skill file mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillApprovalScope {
    BotLocal,
    Workspace,
    User,
}

/// Mutation kind gated by the skill modification approval card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillMutationOperation {
    Create,
    Modify,
    Delete,
    Rename,
}

/// Line classification inside a [`SkillUnifiedHunk`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillDiffLineKind {
    Context,
    Deletion,
    Addition,
}

/// One rendered line in a structured skill modification diff hunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillDiffLine {
    pub kind: SkillDiffLineKind,
    pub text: String,
}

/// One structured unified diff hunk displayed on the Skill Modification Diff Proposal Card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillUnifiedHunk {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub header: Option<String>,
    pub lines: Vec<SkillDiffLine>,
}

/// Only valid human decisions for a skill mutation proposal: `"Always allow"` is permanently
/// forbidden and structurally absent from this enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillApprovalDecision {
    ApproveOnce,
    Reject,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawSkillModificationProposal {
    proposal_id: String,
    decision_token: String,
    scope: SkillApprovalScope,
    operation: SkillMutationOperation,
    target_path: String,
    #[serde(default)]
    previous_path: Option<String>,
    base_content_sha256: String,
    unified_hunks: Vec<SkillUnifiedHunk>,
    #[serde(default)]
    is_binary: bool,
    #[serde(deserialize_with = "deserialize_always_true")]
    always_allow_forbidden: bool,
    #[serde(default)]
    reason: Option<String>,
}

/// Structured Skill Modification Diff Proposal Card payload (`[P0 H4-#7]`).
#[derive(Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillModificationProposal {
    pub proposal_id: String,
    pub decision_token: String,
    pub scope: SkillApprovalScope,
    pub operation: SkillMutationOperation,
    pub target_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub previous_path: Option<String>,
    pub base_content_sha256: String,
    pub unified_hunks: Vec<SkillUnifiedHunk>,
    /// `true` when either side is not UTF-8 text; `unified_hunks` is then empty.
    pub is_binary: bool,
    #[ts(type = "true")]
    #[schemars(schema_with = "crate::serde_util::true_schema")]
    pub always_allow_forbidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
}

impl fmt::Debug for SkillModificationProposal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SkillModificationProposal")
            .field("proposal_id", &self.proposal_id)
            .field("decision_token", &"<redacted>")
            .field("scope", &self.scope)
            .field("operation", &self.operation)
            .field("target_path", &self.target_path)
            .field("previous_path", &self.previous_path)
            .field("base_content_sha256", &self.base_content_sha256)
            .field("unified_hunks", &self.unified_hunks)
            .field("is_binary", &self.is_binary)
            .field("always_allow_forbidden", &self.always_allow_forbidden)
            .field("reason", &self.reason)
            .finish()
    }
}

impl SkillModificationProposal {
    /// Validates all fail-closed invariants on this proposal.
    pub fn validate(&self) -> Result<(), String> {
        validate_non_empty(&self.proposal_id, "proposalId")?;
        validate_non_empty(&self.decision_token, "decisionToken")?;
        validate_non_empty(&self.target_path, "targetPath")?;
        validate_sha256(&self.base_content_sha256, "baseContentSha256")?;
        if !self.always_allow_forbidden {
            return Err(
                "alwaysAllowForbidden must be true for all skill modification proposals".into(),
            );
        }
        match self.operation {
            SkillMutationOperation::Create => {
                if self.base_content_sha256 != SKILL_ABSENT_BASE_SHA256 {
                    return Err(
                        "create proposals must use the absent-file baseContentSha256 sentinel"
                            .into(),
                    );
                }
                if self.previous_path.is_some() {
                    return Err("previousPath is only valid for rename proposals".into());
                }
            }
            SkillMutationOperation::Modify | SkillMutationOperation::Delete => {
                if self.base_content_sha256 == SKILL_ABSENT_BASE_SHA256 {
                    return Err(
                        "modify and delete proposals require a non-zero baseContentSha256".into(),
                    );
                }
                if self.previous_path.is_some() {
                    return Err("previousPath is only valid for rename proposals".into());
                }
            }
            SkillMutationOperation::Rename => {
                if self.base_content_sha256 == SKILL_ABSENT_BASE_SHA256 {
                    return Err("rename proposals require a non-zero baseContentSha256".into());
                }
                let prev = self
                    .previous_path
                    .as_deref()
                    .ok_or_else(|| "rename proposals require previousPath".to_owned())?;
                validate_non_empty(prev, "previousPath")?;
            }
        }
        Ok(())
    }
}

impl Serialize for SkillModificationProposal {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.validate().map_err(ser::Error::custom)?;

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire<'a> {
            proposal_id: &'a str,
            decision_token: &'a str,
            scope: SkillApprovalScope,
            operation: SkillMutationOperation,
            target_path: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            previous_path: Option<&'a str>,
            base_content_sha256: &'a str,
            unified_hunks: &'a [SkillUnifiedHunk],
            is_binary: bool,
            #[serde(serialize_with = "serialize_always_true")]
            always_allow_forbidden: &'a bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            reason: Option<&'a str>,
        }

        Wire {
            proposal_id: &self.proposal_id,
            decision_token: &self.decision_token,
            scope: self.scope,
            operation: self.operation,
            target_path: &self.target_path,
            previous_path: self.previous_path.as_deref(),
            base_content_sha256: &self.base_content_sha256,
            unified_hunks: &self.unified_hunks,
            is_binary: self.is_binary,
            always_allow_forbidden: &self.always_allow_forbidden,
            reason: self.reason.as_deref(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SkillModificationProposal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawSkillModificationProposal::deserialize(deserializer)?;
        let proposal = Self {
            proposal_id: raw.proposal_id,
            decision_token: raw.decision_token,
            scope: raw.scope,
            operation: raw.operation,
            target_path: raw.target_path,
            previous_path: raw.previous_path,
            base_content_sha256: raw.base_content_sha256,
            unified_hunks: raw.unified_hunks,
            is_binary: raw.is_binary,
            always_allow_forbidden: raw.always_allow_forbidden,
            reason: raw.reason,
        };
        proposal.validate().map_err(de::Error::custom)?;
        Ok(proposal)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawSkillApprovalReply {
    proposal_id: String,
    decision_token: String,
    base_content_sha256: String,
    decision: SkillApprovalDecision,
    actor: String,
    #[serde(default)]
    comment: Option<String>,
}

/// First-Reply-Wins CAS approval reply keyed by `(proposal_id, decision_token, base_content_sha256)`.
/// Carries zero file contents or paths (server-side payload binding prevents bait-and-switch).
#[derive(Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillApprovalReply {
    pub proposal_id: String,
    pub decision_token: String,
    pub base_content_sha256: String,
    pub decision: SkillApprovalDecision,
    pub actor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub comment: Option<String>,
}

impl fmt::Debug for SkillApprovalReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SkillApprovalReply")
            .field("proposal_id", &self.proposal_id)
            .field("decision_token", &"<redacted>")
            .field("base_content_sha256", &self.base_content_sha256)
            .field("decision", &self.decision)
            .field("actor", &self.actor)
            .field("comment", &self.comment)
            .finish()
    }
}

impl SkillApprovalReply {
    pub fn validate(&self) -> Result<(), String> {
        validate_non_empty(&self.proposal_id, "proposalId")?;
        validate_non_empty(&self.decision_token, "decisionToken")?;
        validate_sha256(&self.base_content_sha256, "baseContentSha256")?;
        validate_non_empty(&self.actor, "actor")?;
        Ok(())
    }
}

impl Serialize for SkillApprovalReply {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.validate().map_err(ser::Error::custom)?;

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire<'a> {
            proposal_id: &'a str,
            decision_token: &'a str,
            base_content_sha256: &'a str,
            decision: SkillApprovalDecision,
            actor: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            comment: Option<&'a str>,
        }

        Wire {
            proposal_id: &self.proposal_id,
            decision_token: &self.decision_token,
            base_content_sha256: &self.base_content_sha256,
            decision: self.decision,
            actor: &self.actor,
            comment: self.comment.as_deref(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SkillApprovalReply {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawSkillApprovalReply::deserialize(deserializer)?;
        let reply = Self {
            proposal_id: raw.proposal_id,
            decision_token: raw.decision_token,
            base_content_sha256: raw.base_content_sha256,
            decision: raw.decision,
            actor: raw.actor,
            comment: raw.comment,
        };
        reply.validate().map_err(de::Error::custom)?;
        Ok(reply)
    }
}

/// Terminal state recorded in an immutable [`SkillApprovalTombstone`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillApprovalResolutionStatus {
    ApprovedAndApplied,
    Rejected,
    AbortedBaseDrift,
    /// Approved, but the apply step refused or failed (unsafe path, I/O error) before the skill
    /// file changed.
    ApplyFailed,
}

/// Immutable resolved tombstone returned to subsequent replies once a proposal completes.
/// Deliberately omits `decision_token` so secrets are never echoed in tombstones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillApprovalTombstone {
    pub proposal_id: String,
    pub base_content_sha256: String,
    pub status: SkillApprovalResolutionStatus,
    pub winning_actor: String,
    pub resolved_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub applied_content_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub actual_disk_sha256: Option<String>,
}

/// Result of attempting an atomic First-Reply-Wins CAS commit on a skill approval proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum SkillApprovalCommitOutcome {
    /// This reply won the CAS race and committed the terminal state.
    Committed { tombstone: SkillApprovalTombstone },
    /// A prior reply already resolved this proposal; returns the winning tombstone.
    AlreadyResolved { tombstone: SkillApprovalTombstone },
    /// Disk content drifted from `base_content_sha256` before apply; aborted fail-closed without
    /// mutating the skill file.
    #[serde(rename_all = "camelCase")]
    AbortedBaseDrift {
        tombstone: SkillApprovalTombstone,
        expected_sha256: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        actual_sha256: Option<String>,
    },
    /// The approval won, but applying it failed before the skill file changed (a link appeared
    /// on the path, or an I/O error).
    ApplyFailed {
        tombstone: SkillApprovalTombstone,
        reason: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_sha() -> String {
        "a".repeat(64)
    }

    #[test]
    fn proposal_rejects_always_allow_forbidden_false_and_invalid_hashes() {
        let valid = serde_json::json!({
            "proposalId": "prop-1",
            "decisionToken": "tok-secret-123",
            "scope": "workspace",
            "operation": "modify",
            "targetPath": "skills/demo/SKILL.md",
            "baseContentSha256": valid_sha(),
            "unifiedHunks": [{
                "oldStart": 1,
                "oldCount": 1,
                "newStart": 1,
                "newCount": 1,
                "lines": [
                    { "kind": "deletion", "text": "old" },
                    { "kind": "addition", "text": "new" }
                ]
            }],
            "alwaysAllowForbidden": true
        });
        let parsed: SkillModificationProposal =
            serde_json::from_value(valid.clone()).expect("valid proposal parses");
        assert!(parsed.always_allow_forbidden);
        assert!(!format!("{parsed:?}").contains("tok-secret-123"));

        // alwaysAllowForbidden: false MUST fail closed.
        let mut bad_flag = valid.clone();
        bad_flag["alwaysAllowForbidden"] = serde_json::json!(false);
        assert!(serde_json::from_value::<SkillModificationProposal>(bad_flag).is_err());

        // Modify with absent-file sentinel (64 zeros) MUST fail closed.
        let mut modify_zero = valid.clone();
        modify_zero["baseContentSha256"] = serde_json::json!(SKILL_ABSENT_BASE_SHA256);
        assert!(serde_json::from_value::<SkillModificationProposal>(modify_zero).is_err());

        // Create with non-zero hash MUST fail closed.
        let mut create_nonzero = valid.clone();
        create_nonzero["operation"] = serde_json::json!("create");
        assert!(serde_json::from_value::<SkillModificationProposal>(create_nonzero).is_err());

        // Create with absent-file sentinel succeeds.
        let mut create_ok = valid.clone();
        create_ok["operation"] = serde_json::json!("create");
        create_ok["baseContentSha256"] = serde_json::json!(SKILL_ABSENT_BASE_SHA256);
        assert!(serde_json::from_value::<SkillModificationProposal>(create_ok).is_ok());

        // Rename without previousPath fails closed.
        let mut rename_missing = valid;
        rename_missing["operation"] = serde_json::json!("rename");
        assert!(serde_json::from_value::<SkillModificationProposal>(rename_missing).is_err());
    }

    #[test]
    fn reply_rejects_always_allow_and_unknown_fields_and_redacts_token() {
        let valid = serde_json::json!({
            "proposalId": "prop-1",
            "decisionToken": "secret-token-xyz",
            "baseContentSha256": valid_sha(),
            "decision": "approve_once",
            "actor": "user:alice"
        });
        let parsed: SkillApprovalReply =
            serde_json::from_value(valid.clone()).expect("valid reply parses");
        assert!(!format!("{parsed:?}").contains("secret-token-xyz"));

        // "always_allow" is rejected at deserialization.
        let mut always_allow = valid.clone();
        always_allow["decision"] = serde_json::json!("always_allow");
        assert!(serde_json::from_value::<SkillApprovalReply>(always_allow).is_err());

        // Unknown fields (e.g. injected content) are rejected by deny_unknown_fields.
        let mut injected = valid;
        injected["newContent"] = serde_json::json!("pwned");
        assert!(serde_json::from_value::<SkillApprovalReply>(injected).is_err());

        // Generated JSON Schemas must also reject additionalProperties to match wire serde.
        let proposal_schema =
            serde_json::to_value(schemars::schema_for!(SkillModificationProposal))
                .expect("serialize proposal schema");
        assert_eq!(
            proposal_schema.get("additionalProperties"),
            Some(&serde_json::json!(false))
        );
        let reply_schema = serde_json::to_value(schemars::schema_for!(SkillApprovalReply))
            .expect("serialize reply schema");
        assert_eq!(
            reply_schema.get("additionalProperties"),
            Some(&serde_json::json!(false))
        );
    }
}
