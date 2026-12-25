//! Lazy MCP tools for official BYOK media generation & editing:
//! `media.generate_image`, `media.edit_image`, `media.generate_video`.
//!
//! Registered in `catalog/media.json` without a `listing` tier so `prompt-budget` grows by +0 B,
//! kept at `effect: "write"` (blocked in Plan mode, never auto-approved as read-only), and
//! dispatched directly into Layer 2 `goat2-host-media-gen` without adding dependencies, fields, or
//! locks to `goat2-host-core`.

use std::path::PathBuf;
use std::sync::Arc;

use goat2_contracts::{
    MediaCapabilitiesResponse, MediaEditImageArgs, MediaGenerateImageArgs, MediaGenerateVideoArgs,
    MediaOperation, RuntimeMode,
};
use goat2_host_assets::assets::AssetService;
use goat2_host_media_gen::{MediaExecutionContext, MediaGenError, MediaGenService};
use goat2_host_ports::core::instructions::ImageTools;
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, McpHost, SurfaceResult};

use super::Service;

pub const MEDIA_PATHS: &[&str] = &[
    "media.generate_image",
    "media.edit_image",
    "media.generate_video",
];

/// Compact metadata for one logged-in / configured media model exposed to MCP callers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaGateModel {
    pub provider: String,
    pub model_id: String,
    pub display_name: String,
    pub route_kind: Option<String>,
    pub route_detail: Option<String>,
    pub supports_transparent_background: bool,
    pub supports_mask: bool,
}

/// Configured providers & models available for one `media.*` operation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaOpGate {
    pub providers: Vec<String>,
    pub models: Vec<MediaGateModel>,
}

impl MediaOpGate {
    fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    fn provider_enum(&self) -> Value {
        let mut values = Vec::with_capacity(self.providers.len() + 1);
        values.push(json!("auto"));
        for p in &self.providers {
            values.push(json!(p));
        }
        Value::Array(values)
    }

    fn available_models_json(&self) -> Value {
        Value::Array(
            self.models
                .iter()
                .map(|m| {
                    let mut obj = serde_json::Map::new();
                    obj.insert("provider".to_owned(), json!(m.provider));
                    obj.insert("modelId".to_owned(), json!(m.model_id));
                    obj.insert("displayName".to_owned(), json!(m.display_name));
                    if let Some(rk) = &m.route_kind {
                        obj.insert("routeKind".to_owned(), json!(rk));
                    }
                    if let Some(rd) = &m.route_detail {
                        obj.insert("routeDetail".to_owned(), json!(rd));
                    }
                    if m.supports_transparent_background {
                        obj.insert("supportsTransparentBackground".to_owned(), json!(true));
                    }
                    if m.supports_mask {
                        obj.insert("supportsMask".to_owned(), json!(true));
                    }
                    Value::Object(obj)
                })
                .collect(),
        )
    }
}

/// Dynamic visibility & schema filter for `media.*` MCP tools based on live logged-in / configured
/// capabilities (mirrors `SlackToolGate` without touching `goat2-host-core`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaToolGate {
    pub generate_image: MediaOpGate,
    pub edit_image: MediaOpGate,
    pub generate_video: MediaOpGate,
}

impl MediaToolGate {
    pub fn empty() -> Self {
        Self::default()
    }

    /// Build a test gate exposing all three `media.*` tools with deterministic entries.
    #[cfg(test)]
    pub fn all_for_tests() -> Self {
        let img_model = MediaGateModel {
            provider: "google".to_owned(),
            model_id: "gemini-nano-banana-3".to_owned(),
            display_name: "Gemini Nano Banana 3".to_owned(),
            route_kind: Some("byok".to_owned()),
            route_detail: Some("GEMINI_API_KEY".to_owned()),
            supports_transparent_background: true,
            supports_mask: true,
        };
        let vid_model = MediaGateModel {
            provider: "xai".to_owned(),
            model_id: "grok-imagine-video-1.5".to_owned(),
            display_name: "Grok Imagine Video 1.5".to_owned(),
            route_kind: Some("byok".to_owned()),
            route_detail: Some("XAI_API_KEY".to_owned()),
            supports_transparent_background: false,
            supports_mask: false,
        };
        Self {
            generate_image: MediaOpGate {
                providers: vec!["google".to_owned()],
                models: vec![img_model.clone()],
            },
            edit_image: MediaOpGate {
                providers: vec!["google".to_owned()],
                models: vec![img_model],
            },
            generate_video: MediaOpGate {
                providers: vec!["xai".to_owned()],
                models: vec![vid_model],
            },
        }
    }

    /// Build a live [MediaToolGate] from a host's `MediaGenService::capabilities_live().await`.
    pub async fn resolve_for_host(host: &dyn McpHost) -> Self {
        let (Some(assets), Some(data_dir)) = (host.asset_service(), host.data_dir()) else {
            return Self::empty();
        };
        let caps = MediaGenService::new(assets, data_dir)
            .capabilities_live()
            .await;
        Self::from_capabilities(&caps)
    }

    /// Project only `configured == true` models per media operation into the MCP gate.
    pub fn from_capabilities(caps: &MediaCapabilitiesResponse) -> Self {
        let mut gate = Self::default();
        for model in caps.models.iter().filter(|m| m.configured) {
            let item = MediaGateModel {
                provider: model.provider.clone(),
                model_id: model.model_id.clone(),
                display_name: model.display_name.clone(),
                route_kind: model.route_kind.as_ref().map(|r| r.as_str().to_owned()),
                route_detail: model.route_detail.clone(),
                supports_transparent_background: model.supports_transparent_background,
                supports_mask: model.supports_mask,
            };
            let push_into = |target: &mut MediaOpGate| {
                if !target.providers.iter().any(|p| p == &item.provider) {
                    target.providers.push(item.provider.clone());
                }
                target.models.push(item.clone());
            };
            if model.operations.contains(&MediaOperation::GenerateImage) {
                push_into(&mut gate.generate_image);
            }
            if model.operations.contains(&MediaOperation::EditImage) {
                push_into(&mut gate.edit_image);
            }
            if model.operations.contains(&MediaOperation::GenerateVideo) {
                push_into(&mut gate.generate_video);
            }
        }
        gate
    }

    pub fn op_for(&self, path: &str) -> Option<&MediaOpGate> {
        match path {
            "media.generate_image" => Some(&self.generate_image),
            "media.edit_image" => Some(&self.edit_image),
            "media.generate_video" => Some(&self.generate_video),
            _ => None,
        }
    }

    /// True when `path` is a `media.*` tool with 0 enabled & configured models.
    pub fn hides(&self, path: &str) -> bool {
        self.op_for(path).is_some_and(MediaOpGate::is_empty)
    }

    /// Narrow `inputSchema.properties.provider.enum` and inject `availableModels` on a visible
    /// described `media.*` entry.
    pub fn apply_to_described_entry(&self, path: &str, obj: &mut serde_json::Map<String, Value>) {
        let Some(op) = self.op_for(path) else {
            return;
        };
        if op.is_empty() {
            return;
        }
        if let Some(schema) = obj.get_mut("inputSchema").and_then(Value::as_object_mut) {
            self.filter_listed_schema(path, schema);
        }
        obj.insert("availableModels".to_owned(), op.available_models_json());
    }

    /// Narrow `inputSchema.properties.provider.enum` and `inputSchema.properties.model.enum` on a
    /// `tools/list` (`full`) `media.*` schema and attach structured `x-availableModels` so
    /// provider-to-model pairing is preserved even when model IDs collide across routes.
    pub fn filter_listed_schema(&self, path: &str, schema: &mut serde_json::Map<String, Value>) {
        let Some(op) = self.op_for(path) else {
            return;
        };
        if op.is_empty() {
            return;
        }
        if let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) {
            if let Some(provider_prop) = props.get_mut("provider").and_then(Value::as_object_mut) {
                provider_prop.insert("enum".to_owned(), op.provider_enum());
            }
            if let Some(model_prop) = props.get_mut("model").and_then(Value::as_object_mut) {
                let mut model_ids: Vec<Value> = Vec::with_capacity(op.models.len());
                let mut route_pairs: Vec<String> = Vec::with_capacity(op.models.len());
                for m in &op.models {
                    let v = json!(m.model_id);
                    if !model_ids.contains(&v) {
                        model_ids.push(v);
                    }
                    route_pairs.push(format!("{}:{}", m.provider, m.model_id));
                }
                model_prop.insert("enum".to_owned(), Value::Array(model_ids));
                let base_desc = model_prop
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("Model identifier.");
                let routes_suffix =
                    format!(" Active provider:model routes: {}.", route_pairs.join(", "));
                if !base_desc.contains("Active provider:model routes:") {
                    model_prop.insert(
                        "description".to_owned(),
                        Value::String(format!("{base_desc}{routes_suffix}")),
                    );
                }
            }
        }
        schema.insert("x-availableModels".to_owned(), op.available_models_json());
    }
}

pub fn handles(path: &str) -> bool {
    MEDIA_PATHS.contains(&path)
}

/// The image routes a session's instructions name (the `HostOptions::image_tools` port): the readiness
/// check of goat_describe and the Full `tools/list`, whose 15 s cache it shares. It runs before the
/// engine starts: the Core `tools/list` an engine waits for never checks a provider.
pub async fn session_image_tools(
    assets: Arc<AssetService>,
    data_dir: PathBuf,
) -> Option<ImageTools> {
    ready_image_tools(&MediaGenService::new(assets, data_dir)).await
}

async fn ready_image_tools(service: &MediaGenService) -> Option<ImageTools> {
    ImageTools::from_capabilities(&service.capabilities_live().await)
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
    let fenced = goat2_host_kit::fenced_files::FencedCaller::of(caller.thread_id.as_str());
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
        fenced,
        may_receive: Some(goat2_host_media_gen::MediaReceiverCheck({
            let (host, thread) = (service.host.clone(), caller.thread_id.clone());
            std::sync::Arc::new(move |receiver| host.may_send_thread_to(&thread, receiver))
        })),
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
        MediaGenError::SsrfBlocked(_) | MediaGenError::WorkspaceData => ErrorCode::PermissionDenied,
        MediaGenError::Timeout(_) => ErrorCode::Unavailable,
        MediaGenError::Cancelled(_) => ErrorCode::Cancelled,
        MediaGenError::CircuitOpen(_) | MediaGenError::Provider(_) | MediaGenError::Storage(_) => {
            ErrorCode::Unavailable
        }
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

    /// A stored key names its route in session instructions; switching the provider off removes it.
    /// The CLI sign-in checks and environment keys are off, so this machine's accounts play no part.
    #[tokio::test]
    async fn session_image_tools_follow_the_stored_key_and_the_provider_switch() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_path_buf();
        let (store, _) = goat2_host_store::LaneAStore::open(&data_dir).unwrap();
        let assets = std::sync::Arc::new(goat2_host_assets::assets::AssetService::new(
            data_dir.join("threads"),
            std::sync::Arc::new(store),
            Some(data_dir.clone()),
        ));
        let service = goat2_host_media_gen::MediaGenService::with_endpoints(
            assets,
            data_dir,
            goat2_host_media_gen::ProviderEndpoints::default(),
            false,
        );
        assert_eq!(super::ready_image_tools(&service).await, None);

        service
            .set_provider_api_key("openai", "test-key")
            .await
            .unwrap();
        let ready = super::ready_image_tools(&service)
            .await
            .expect("a stored key makes its route ready");
        assert_eq!(
            ready.routes,
            [("openai".to_owned(), "gpt-image-2.6-sunburst".to_owned())]
        );
        assert!(ready.transparent && ready.edits);

        service.set_provider_enabled("openai", false).await.unwrap();
        assert_eq!(super::ready_image_tools(&service).await, None);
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
