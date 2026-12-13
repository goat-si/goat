//! Wire types for `thread.side_chat.create` / `create_side_chat`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{InputId, ThreadId};

/// Result of creating a side chat thread (`create_side_chat` / `thread.side_chat.create`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSideChatCreateResult {
    pub thread_id: ThreadId,
    pub parent_thread_id: ThreadId,
    pub title: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "InputId")]
    pub input_id: Option<InputId>,
}
