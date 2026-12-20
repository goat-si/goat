// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! Additive desktop notification center contracts (`list_notifications`,
//! `notification_action`, `dismiss_notification`, `wait_notification`).
//!
//! Every mutating operation (`notification_action`, `dismiss_notification`)
//! takes a [`NotificationIdentity`] tuple returned by `list_notifications` or
//! `wait_notification` so the core runtime can re-validate the target
//! notification immediately before acting (TOCTOU protection).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    validate_typed_output, Platform, SchemaMode, ToolAnnotations, ToolContract, ToolInput,
    ToolOutput, MULTI_CALL_SESSION_DESCRIPTION,
};

/// Immutable identity tuple used to re-validate a desktop notification before
/// invoking an action or dismissing it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NotificationIdentity {
    /// Platform- or backend-assigned notification identifier.
    pub notification_id: String,
    /// Optional originating application bundle/app identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    /// Optional human-readable originating application name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    /// Notification title text observed when the notification was listed.
    pub title: String,
    /// Content digest of the notification body for TOCTOU verification.
    pub body_digest: String,
    /// Optional epoch timestamp in milliseconds when the notification was posted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posted_at_ms: Option<u64>,
}

/// One invokable action button advertised by a desktop notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NotificationActionSpec {
    /// Stable action identifier passed to `notification_action`.
    pub action_id: String,
    /// Visible action label shown in the notification banner/center.
    pub label: String,
}

/// Snapshot of one visible desktop notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NotificationRecord {
    /// Re-validatable identity tuple required for action/dismiss calls.
    pub identity: NotificationIdentity,
    /// Optional redacted/bounded preview of the notification body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_preview: Option<String>,
    /// Available interactive actions exposed by this notification.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<NotificationActionSpec>,
}

/// Input arguments for `list_notifications`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListNotificationsInput {
    /// Optional application identifier filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    /// Optional case-insensitive title substring filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_contains: Option<String>,
    /// Optional maximum number of notifications to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// For multi-call work, prefer a short public session label and repeat it on every call that
    /// accepts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

impl ToolInput for ListNotificationsInput {
    const TOOL_NAME: &'static str = "list_notifications";
}

/// Output payload for `list_notifications`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ListNotificationsOutput {
    /// Whether desktop notification inspection is supported on this backend.
    pub supported: bool,
    /// Matching visible desktop notifications.
    pub notifications: Vec<NotificationRecord>,
}

impl ToolOutput for ListNotificationsOutput {}

/// Input arguments for `notification_action`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NotificationActionInput {
    /// Exact notification identity tuple re-validated before dispatching the action.
    pub identity: NotificationIdentity,
    /// Action identifier from `NotificationRecord.actions`.
    pub action_id: String,
    /// For multi-call work, prefer a short public session label and repeat it on every call that
    /// accepts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

impl ToolInput for NotificationActionInput {
    const TOOL_NAME: &'static str = "notification_action";
}

/// Output payload for `notification_action`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NotificationActionOutput {
    /// Whether the action was dispatched after identity re-validation.
    pub dispatched: bool,
    /// Notification identifier acted upon.
    pub notification_id: String,
    /// Action identifier invoked.
    pub action_id: String,
}

impl ToolOutput for NotificationActionOutput {}

/// Input arguments for `dismiss_notification` (alias: `dismiss`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DismissNotificationInput {
    /// Exact notification identity tuple re-validated before dismissing.
    pub identity: NotificationIdentity,
    /// For multi-call work, prefer a short public session label and repeat it on every call that
    /// accepts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

impl ToolInput for DismissNotificationInput {
    const TOOL_NAME: &'static str = "dismiss_notification";
}

/// Output payload for `dismiss_notification`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DismissNotificationOutput {
    /// Whether the notification was dismissed after identity re-validation.
    pub dismissed: bool,
    /// Notification identifier dismissed.
    pub notification_id: String,
}

impl ToolOutput for DismissNotificationOutput {}

/// Input arguments for `wait_notification`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaitNotificationInput {
    /// Optional application identifier filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    /// Optional case-insensitive title substring filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_contains: Option<String>,
    /// Maximum wait duration in milliseconds; `0` performs one immediate check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Optional polling interval in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_interval_ms: Option<u64>,
    /// For multi-call work, prefer a short public session label and repeat it on every call that
    /// accepts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

impl ToolInput for WaitNotificationInput {
    const TOOL_NAME: &'static str = "wait_notification";
}

/// Output payload for `wait_notification`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WaitNotificationOutput {
    /// Whether a matching notification arrived before the deadline.
    pub matched: bool,
    /// Number of notification-center observations performed.
    pub attempts: u32,
    /// Matching notification when `matched` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification: Option<NotificationRecord>,
}

impl ToolOutput for WaitNotificationOutput {}

fn all_platforms() -> Vec<Platform> {
    vec![Platform::Macos, Platform::Windows, Platform::Linux]
}

fn ensure_session_description(schema: &mut serde_json::Value) {
    if let Some(session) = schema.pointer_mut("/properties/session") {
        if let Some(obj) = session.as_object_mut() {
            obj.insert(
                "description".into(),
                serde_json::Value::String(MULTI_CALL_SESSION_DESCRIPTION.into()),
            );
        }
    }
}

fn build_contract<I: ToolInput, O: ToolOutput>(
    description: &str,
    aliases: &[&str],
    capabilities: &[&str],
    annotations: ToolAnnotations,
) -> ToolContract {
    let mut input_schema = I::input_schema();
    ensure_session_description(&mut input_schema);
    ToolContract {
        name: I::TOOL_NAME.into(),
        description: description.into(),
        platforms: all_platforms(),
        aliases: aliases.iter().map(|s| (*s).into()).collect(),
        capabilities: capabilities.iter().map(|s| (*s).into()).collect(),
        annotations,
        schema_mode: SchemaMode::PortableSubset,
        cursor_semantics: None,
        input_schema,
        success_output_schema: Some(O::output_schema()),
        error_output_schema: None,
        output_validator: validate_typed_output::<O>,
    }
}

/// Published additive contracts for desktop notification center tools.
pub fn contracts() -> Vec<ToolContract> {
    vec![
        build_contract::<ListNotificationsInput, ListNotificationsOutput>(
            "List currently visible desktop notifications with re-validatable identities.",
            &[],
            &["notifications.read"],
            ToolAnnotations {
                read_only: true,
                destructive: false,
                idempotent: true,
                open_world: false,
            },
        ),
        build_contract::<NotificationActionInput, NotificationActionOutput>(
            "Invoke an action on a desktop notification after re-validating its NotificationIdentity.",
            &[],
            &["notifications.action"],
            ToolAnnotations {
                read_only: false,
                destructive: false,
                idempotent: false,
                open_world: false,
            },
        ),
        build_contract::<DismissNotificationInput, DismissNotificationOutput>(
            "Dismiss a desktop notification after re-validating its NotificationIdentity.",
            &["dismiss"],
            &["notifications.dismiss"],
            ToolAnnotations {
                read_only: false,
                destructive: true,
                idempotent: true,
                open_world: false,
            },
        ),
        build_contract::<WaitNotificationInput, WaitNotificationOutput>(
            "Wait for a matching desktop notification to appear within timeout_ms (always checks at least once).",
            &[],
            &["notifications.read", "notifications.wait"],
            ToolAnnotations {
                read_only: true,
                destructive: false,
                idempotent: true,
                open_world: false,
            },
        ),
    ]
}
