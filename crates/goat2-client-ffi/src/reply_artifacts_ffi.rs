//! The artifact cards of a bot chat for Swift and Kotlin (goat2_client_core::domains::artifacts::place_reply_artifacts).
//! Synchronous and panic-contained: a failure reads as "no cards", and the links in the text stay.

use std::panic::{AssertUnwindSafe, catch_unwind};

use goat2_client_core::domains::artifacts as core;

/// One line of a chat, in the order of the log.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiReplyArtifactEntry {
    /// A finished reply that the person sees.
    Reply {
        id: String,
        run_id: Option<String>,
        markdown: String,
    },
    /// A finished tool call. Only one that made or changed an artifact gives a card. output_json is the output, or
    /// outputMeta when the output was left out.
    Call {
        id: String,
        run_id: Option<String>,
        tool_name: String,
        input_json: String,
        output_json: String,
    },
}

/// An artifact to show under the row anchor_id: a reply, or the call when no reply of its run follows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiReplyArtifactCard {
    pub anchor_id: String,
    pub artifact_id: String,
    pub title: Option<String>,
    pub kind: Option<String>,
    /// None opens the latest version.
    pub version: Option<i32>,
    /// The machine a link names. None is the machine of the chat.
    pub host: Option<String>,
}

impl From<FfiReplyArtifactEntry> for core::ReplyArtifactEntry {
    fn from(v: FfiReplyArtifactEntry) -> Self {
        match v {
            FfiReplyArtifactEntry::Reply {
                id,
                run_id,
                markdown,
            } => Self::Reply {
                id,
                run_id,
                markdown,
            },
            FfiReplyArtifactEntry::Call {
                id,
                run_id,
                tool_name,
                input_json,
                output_json,
            } => Self::Call {
                id,
                run_id,
                tool_name,
                input_json,
                output_json,
            },
        }
    }
}

impl From<core::ReplyArtifactCard> for FfiReplyArtifactCard {
    fn from(v: core::ReplyArtifactCard) -> Self {
        Self {
            anchor_id: v.anchor_id,
            artifact_id: v.artifact_id,
            title: v.title,
            kind: v.kind,
            version: v.version,
            host: v.host,
        }
    }
}

/// The artifact cards of a chat, in feed order.
#[uniffi::export]
pub fn place_reply_artifacts(entries: Vec<FfiReplyArtifactEntry>) -> Vec<FfiReplyArtifactCard> {
    catch_unwind(AssertUnwindSafe(|| {
        let entries: Vec<_> = entries.into_iter().map(Into::into).collect();
        core::place_reply_artifacts(&entries)
            .into_iter()
            .map(Into::into)
            .collect()
    }))
    .unwrap_or_default()
}
