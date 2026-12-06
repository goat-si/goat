//! McpApp rows and thread asset URLs (Part 3, lane P3-R).
//!
//! Source: GOAT v1 @ 916b5ccc1b2: `packages/contracts/src/mcpApps.ts:5-68` (inputs, results,
//! `McpAppRequestErrorReason`) and `packages/contracts/src/assets.ts:95-107`
//! (`AssetCreateUrlResult`: `relativeUrl`, `expiresAt`). In GOAT 2 the UI sends the four app
//! requests as one `mcp_app_request` frame (`request.op`) and the host answers through
//! `command_result`; an asset URL is minted for one thread attachment with `create_asset_url`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// One app request, v1 `McpAppCallToolInput` / `McpAppToolInfoInput` / `McpAppReadResourceInput` /
/// `McpAppUpdateModelContextInput` without the shared `threadId` / `itemId` target, which the
/// frame carries. The host checks the v1 rules (non-blank `name` and `uri`; the producing tool
/// call restricts each app to its source server).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum McpAppRequestBody {
    /// Answer: `commandValue.mcpCallTool`.
    CallTool {
        name: String,
        #[ts(type = "Record<string, unknown>")]
        arguments: serde_json::Map<String, serde_json::Value>,
    },
    /// Answer: `commandValue.mcpToolInfo`.
    ToolInfo { name: String },
    /// Answer: `commandValue.mcpReadResource`.
    ReadResource { uri: String },
    /// Replaces the app's prior context for that conversation; no content clears it. Answer: ok.
    UpdateModelContext {
        conversation_thread_id: crate::ids::ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        content: Option<Vec<serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional, type = "Record<string, unknown>")]
        structured_content: Option<serde_json::Map<String, serde_json::Value>>,
    },
}

/// v1 `McpAppCallToolResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpAppCallToolResult {
    pub content: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub structured_content: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub is_error: Option<bool>,
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub meta: Option<serde_json::Value>,
}

/// v1 `McpAppToolInfo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpAppToolInfo {
    pub callable: bool,
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tool: Option<serde_json::Value>,
}

/// v1 `McpAppReadResourceResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpAppReadResourceResult {
    pub contents: Vec<serde_json::Value>,
}

crate::open_enum! {
    /// v1 `McpAppRequestErrorReason`: the `reason` of a refused `mcp_app_request`
    /// (`commandError.reason`; the `code` is the failure class).
    pub enum McpAppRequestErrorReason {
    NotAnApp => "not-an-app",
    ProviderUnsupported => "provider-unsupported",
    SessionStopped => "session-stopped",
    ToolNotCallable => "tool-not-callable",
    UnsupportedContent => "unsupported-content",
    RequestFailed => "request-failed",
    }
}

/// Natural pixel dimensions of an image asset, sniffed from the image header on mint (v1
/// `AssetImageDimensions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImageDimensions {
    pub width: u32,
    pub height: u32,
}

/// v1 `AssetCreateUrlResult` (`relativeUrl`, `expiresAt`, optional `imageDimensions` and
/// `fileRevision`): a same-origin path on the host's 127.0.0.1 port with a signed token. Re-mint
/// before `expiresAt` (v1 `makeLongLivedAssetUrlFamily`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssetUrl {
    pub relative_url: String,
    /// Unix time in milliseconds.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub expires_at: u64,
    /// Sniffed natural pixel dimensions (EXIF orientation applied for JPEG); omitted for non-images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub image_dimensions: Option<ImageDimensions>,
    /// Strong file revision token (inode/size/mtime) for cache-busting edited assets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub file_revision: Option<String>,
}
