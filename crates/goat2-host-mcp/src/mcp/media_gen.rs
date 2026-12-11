//! Lazy MCP tools for official BYOK media generation & editing:
//! `media.generate_image`, `media.edit_image`, `media.generate_video`.
//!
//! Registered in `catalog/media.json` without a `listing` tier so `prompt-budget` grows by +0 B,
//! kept at `effect: "write"` (blocked in Plan mode, never auto-approved as read-only), and
//! dispatched directly into Layer 2 `goat2-host-media-gen` without adding dependencies, fields, or
//! locks to `goat2-host-core`.

use goat2_contracts::{
    MediaEditImageArgs, MediaGenerateImageArgs, MediaGenerateVideoArgs, RuntimeMode,
};
use goat2_host_media_gen::{MediaExecutionContext, MediaGenError, MediaGenService};
use serde_json::Value;

use crate::api::{Caller, ErrorCode, SurfaceResult};

use super::Service;

pub const MEDIA_PATHS: &[&str] = &[
    "media.generate_image",
    "media.edit_image",
    "media.generate_video",
];

pub fn handles(path: &str) -> bool {
    MEDIA_PATHS.contains(&path)
}

pub fn validate(path: &str, args: &Value) -> Option<Result<(), String>> {
    match path {
        "media.generate_image" => Some(
            serde_json::from_value::<MediaGenerateImageArgs>(args.clone())
                .map(|_| ())
                .map_err(|e| e.to_string()),
        ),
        "media.edit_image" => Some(
            serde_json::from_value::<MediaEditImageArgs>(args.clone())
                .map(|_| ())
                .map_err(|e| e.to_string()),
        ),
        "media.generate_video" => Some(
            serde_json::from_value::<MediaGenerateVideoArgs>(args.clone())
                .map(|_| ())
                .map_err(|e| e.to_string()),
        ),
        _ => None,
    }
}

pub async fn dispatch(
    service: &Service,
    caller: &Caller,
    path: &str,
    args: Value,
) -> SurfaceResult {
    let host = service.host.as_ref();
    let (Some(assets), Some(data_dir)) = (host.asset_service(), host.data_dir()) else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "media_gen_unavailable",
            "Media generation is not available on this host.",
            false,
        );
    };
    let media_ctx = host.media_caller_context(caller).await;
    let exec_ctx = MediaExecutionContext {
        thread_id: Some(caller.thread_id.clone()),
        workspace_root: media_ctx.as_ref().and_then(|c| c.workspace_root.clone()),
        runtime_mode: media_ctx
            .as_ref()
            .map(|c| c.runtime_mode.clone())
            .unwrap_or(RuntimeMode::ApprovalRequired),
        is_plan_mode: media_ctx.as_ref().is_some_and(|c| c.is_plan_mode),
        is_phone_caller: false,
    };
    let engine = MediaGenService::new(assets, data_dir);

    let outcome = match path {
        "media.generate_image" => {
            let parsed = match serde_json::from_value::<MediaGenerateImageArgs>(args) {
                Ok(v) => v,
                Err(e) => {
                    return SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        e.to_string(),
                        false,
                    );
                }
            };
            engine.generate_image(&exec_ctx, &parsed).await
        }
        "media.edit_image" => {
            let parsed = match serde_json::from_value::<MediaEditImageArgs>(args) {
                Ok(v) => v,
                Err(e) => {
                    return SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        e.to_string(),
                        false,
                    );
                }
            };
            engine.edit_image(&exec_ctx, &parsed).await
        }
        "media.generate_video" => {
            let parsed = match serde_json::from_value::<MediaGenerateVideoArgs>(args) {
                Ok(v) => v,
                Err(e) => {
                    return SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        e.to_string(),
                        false,
                    );
                }
            };
            engine.generate_video(&exec_ctx, &parsed).await
        }
        _ => {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "unknown_path",
                "Unknown media path.",
                false,
            );
        }
    };

    match outcome {
        Ok(result) => SurfaceResult::ok(result),
        Err(err) => map_error(err),
    }
}

fn map_error(err: MediaGenError) -> SurfaceResult {
    let code = match err {
        MediaGenError::InvalidRequest(_)
        | MediaGenError::UnsupportedCapability(_)
        | MediaGenError::ParamConflict(_)
        | MediaGenError::DeprecatedOrShutdown(_) => ErrorCode::InvalidRequest,
        MediaGenError::AuthMissing(_) | MediaGenError::PathDenied(_) => {
            ErrorCode::FailedPrecondition
        }
        MediaGenError::IdempotencyConflict(_) => ErrorCode::Conflict,
        MediaGenError::QuotaExceeded(_) => ErrorCode::ResourceExhausted,
        MediaGenError::SafetyBlocked(_) => ErrorCode::FailedPrecondition,
        MediaGenError::SsrfBlocked(_) => ErrorCode::PermissionDenied,
        MediaGenError::Timeout(_) => ErrorCode::Unavailable,
        MediaGenError::Cancelled(_) => ErrorCode::Cancelled,
        MediaGenError::Provider(_) | MediaGenError::Storage(_) => ErrorCode::Unavailable,
    };
    SurfaceResult::err(code, err.code(), err.safe_message(), err.retryable())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn media_tools_are_lazy_discoverable_and_blocked_in_plan_mode() {
        for path in super::MEDIA_PATHS {
            let entry = crate::mcp::entry(path).expect("media path registered in catalog");
            assert!(
                entry.get("listing").is_none(),
                "{path} must be lazy (no listing tier) to keep prompt-budget at +0 B"
            );
            assert_eq!(entry["effect"], "write", "{path} must be write effect");
            assert_eq!(
                entry["keyRequired"], true,
                "{path} must require clientRequestId"
            );
            assert!(
                !crate::mcp::plan_mode_allows_path(path, entry),
                "{path} must be blocked in Plan mode"
            );
            assert!(
                crate::mcp::brain_fenced_path(path, entry),
                "{path} must be brain-fenced"
            );
        }
    }

    #[test]
    fn validates_image_edit_and_video_args() {
        assert!(matches!(
            super::validate(
                "media.generate_image",
                &json!({"prompt": "A studio product render", "clientRequestId": "k1"})
            ),
            Some(Ok(()))
        ));
        assert!(matches!(
            super::validate(
                "media.edit_image",
                &json!({
                    "prompt": "Make background matte black",
                    "referenceImages": ["assets/in.png"],
                    "maskPath": "assets/mask.png",
                    "clientRequestId": "k2"
                })
            ),
            Some(Ok(()))
        ));
        assert!(matches!(
            super::validate(
                "media.generate_video",
                &json!({
                    "prompt": "Slow pan across studio desk",
                    "durationSeconds": 6,
                    "keyframes": [{"timestampSeconds": 2.0, "imagePath": "assets/kf.png"}],
                    "clientRequestId": "k3"
                })
            ),
            Some(Ok(()))
        ));
        assert!(matches!(
            super::validate("media.generate_image", &json!({"prompt": 123})),
            Some(Err(_))
        ));
    }
}
