//! Typed wire messages for `account/gatewayOAuth/{login,read,cancel}` (Codex 0.180.0 schema).

use serde::{Deserialize, Serialize};

/// Gateway OAuth readiness / flow status (`GatewayOAuthStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GatewayOAuthStatus {
    NotReady,
    Started,
    Succeeded,
    Failed,
}

/// Optional explicit target service for `account/gatewayOAuth/login` (`--startup-oauth`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GatewayOAuthTarget {
    ConfigServer,
}

/// `account/gatewayOAuth/login` request params (`GatewayOAuthLoginParams`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayOAuthLoginParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_auth: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<GatewayOAuthTarget>,
}

/// Device-code prompt returned by `account/gatewayOAuth/login` (`GatewayOAuthPrompt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayOAuthPrompt {
    pub login_id: String,
    pub user_code: String,
    pub verification_url: String,
}

/// `account/gatewayOAuth/login` response (`GatewayOAuthLoginResponse`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayOAuthLoginResponse {
    #[serde(default)]
    pub prompt: Option<GatewayOAuthPrompt>,
}

/// `account/gatewayOAuth/read` request params (`GatewayOAuthReadParams`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayOAuthReadParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_provider: Option<String>,
}

/// `account/gatewayOAuth/read` response (`GatewayOAuthReadResponse`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayOAuthReadResponse {
    pub provider_id: String,
    pub provider_name: String,
    pub required: bool,
    #[serde(default)]
    pub status: Option<GatewayOAuthStatus>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub supports_device_auth: bool,
}

/// `account/gatewayOAuth/cancel` response (`GatewayOAuthCancelResponse`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayOAuthCancelResponse {}
