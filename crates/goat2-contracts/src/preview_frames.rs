//! Live preview frame wire contracts (desktop computer use and GOAT browser).
//!
//! Ported from GOAT 1 `packages/contracts/src/previewSession.ts:116-186` @ `916b5ccc1b2`:
//! desktop CUA frames capped at 480 px wide, browser live view capped at 960 px wide,
//! 500 ms minimum interval (2 fps), and 256 KiB per JPEG frame. Never carries page title or URL.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Which live surface a `subscribe_preview_frames` subscription watches.
/// Absent on the wire defaults to `Desktop` for backward compatibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PreviewFrameSurface {
    #[default]
    Desktop,
    Browser,
}

/// Why a live preview card currently shows no live picture.
/// Matches v1 `PreviewSessionNoPicture` (`packages/contracts/src/previewSession.ts:132-143`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PreviewFrameNoPicture {
    ScreenRecordingNotGranted,
    WindowUnknown,
    WindowGone,
    AppNotApproved,
    Private,
    Paused,
    Stopped,
    Unsupported,
    CaptureFailed,
}

/// Wire MIME type for live preview frames (v1 `Schema.Literal("image/jpeg")`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub enum PreviewFrameMime {
    #[serde(rename = "image/jpeg")]
    ImageJpeg,
}

/// One live preview update on a `subscribe_preview_frames` subscription.
/// Matches v1 `PreviewSessionFrameEvent` (`packages/contracts/src/previewSession.ts:159-186`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PreviewFrameEvent {
    #[serde(rename_all = "camelCase")]
    Frame {
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        seq: u64,
        #[schemars(range(min = 1, max = 960))]
        width: u32,
        #[schemars(range(min = 1, max = 4096))]
        height: u32,
        mime: PreviewFrameMime,
        /// Base64-encoded JPEG image bytes (decoded <= 256 KiB).
        #[schemars(length(min = 1, max = 349528))]
        data: String,
        /// Host wall-clock epoch ms when capture began (before pixels were read).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_util::safe_u64_nonnull"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        captured_at: Option<u64>,
        /// How old the pixels were in ms when the host emitted this frame.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_util::safe_u64_nonnull"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        age_ms: Option<u64>,
    },
    #[serde(rename_all = "camelCase")]
    Unavailable { reason: PreviewFrameNoPicture },
}
