//! Closed-schema wire frame builders for `PAR-12` + `PAR-08` settings slice.
//!
//! Every builder validates all inputs against the exact `goat2-contracts::ClientFrame` field
//! constraints and emits canonical camelCase JSON with `skip_serializing_if = "Option::is_none"`
//! so closed / `present_nonnull` host deserializers accept every produced frame without drift.

use std::fmt;

use serde::Serialize;

use crate::domains::settings_suite::frames_validate::{
    MAX_APP_EVENT_TEST_TEXT_CHARS, MAX_BOT_NOTES_TEXT_BYTES, MAX_CWD_UTF16, MAX_FLEET_HOSTS,
    MAX_PROACTIVE_ACTION_JSON_BYTES, MAX_WEBHOOK_TEST_BODY_CHARS, is_plain_line, validate_app_name,
    validate_client_frame_id, validate_control_reason, validate_entity_id, validate_machine_ref,
    validate_proactive_action, validate_proactive_action_json_keys,
};
use crate::domains::settings_suite::types::{
    ProactiveActionInput, SETTINGS_SUITE_SCHEMA_VERSION, SettingsSuiteDomainError,
    WireMachineRefInput,
};

/// Built and validated `ClientFrame` wire payload with envelope metadata.
#[derive(Clone, PartialEq, Eq)]
pub struct BuiltClientFrame {
    pub schema_version: i32,
    pub frame_type: &'static str,
    pub req_id: String,
    pub client_request_id: String,
    pub frame_json: String,
}

impl fmt::Debug for BuiltClientFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BuiltClientFrame")
            .field("schema_version", &self.schema_version)
            .field("frame_type", &self.frame_type)
            .field("req_id", &self.req_id)
            .field("client_request_id", &self.client_request_id)
            .field(
                "frame_json",
                &format!("[REDACTED {} bytes]", self.frame_json.len()),
            )
            .finish()
    }
}

fn serialize_frame<T: Serialize>(
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    frame: &T,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let frame_json = serde_json::to_string(frame).map_err(|err| {
        SettingsSuiteDomainError::SerializationFailed {
            reason: err.to_string(),
        }
    })?;
    Ok(BuiltClientFrame {
        schema_version: SETTINGS_SUITE_SCHEMA_VERSION,
        frame_type,
        req_id,
        client_request_id,
        frame_json,
    })
}

fn validate_ids(
    req_id: &str,
    client_request_id: &str,
) -> Result<(String, String), SettingsSuiteDomainError> {
    Ok((
        validate_client_frame_id("reqId", req_id)?,
        validate_client_frame_id("clientRequestId", client_request_id)?,
    ))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SimpleIdsFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TaskIdFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    scheduled_task_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ListWebhookDeliveriesFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    scheduled_task_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReplayWebhookDeliveryFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    scheduled_task_id: String,
    delivery_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TestWebhookTaskFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    scheduled_task_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TestAppEventTaskFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    scheduled_task_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ListComputerUseAppsFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    thread_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    machine: Option<WireMachineRefInput>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MachineOnlyFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    machine: Option<WireMachineRefInput>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StopComputerUseFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    machine: Option<WireMachineRefInput>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RevokeComputerUseAppFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    thread_id: String,
    app: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    machine: Option<WireMachineRefInput>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RescanGlobalSkillsFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    thread_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    machine: Option<WireMachineRefInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    include_built_in: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ListBotNotesFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    bot_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WriteBotNotesFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    bot_id: String,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_revision: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FleetUpdateCheckFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    include_runtimes: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    force: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hosts: Option<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProactiveActionFrame {
    #[serde(rename = "type")]
    frame_type: &'static str,
    req_id: String,
    client_request_id: String,
    action: ProactiveActionInput,
}

/// Build `ClientFrame::RotateWebhookToken`.
pub fn build_rotate_webhook_token_frame(
    req_id: &str,
    client_request_id: &str,
    scheduled_task_id: &str,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let scheduled_task_id = validate_entity_id("scheduledTaskId", scheduled_task_id)?;
    let frame = TaskIdFrame {
        frame_type: "rotate_webhook_token",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        scheduled_task_id,
    };
    serialize_frame("rotate_webhook_token", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::ListWebhookDeliveries`.
pub fn build_list_webhook_deliveries_frame(
    req_id: &str,
    client_request_id: &str,
    scheduled_task_id: &str,
    delivery_id: Option<&str>,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let scheduled_task_id = validate_entity_id("scheduledTaskId", scheduled_task_id)?;
    let delivery_id = delivery_id
        .map(|id| validate_entity_id("deliveryId", id))
        .transpose()?;
    let frame = ListWebhookDeliveriesFrame {
        frame_type: "list_webhook_deliveries",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        scheduled_task_id,
        delivery_id,
    };
    serialize_frame("list_webhook_deliveries", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::ReplayWebhookDelivery`.
pub fn build_replay_webhook_delivery_frame(
    req_id: &str,
    client_request_id: &str,
    scheduled_task_id: &str,
    delivery_id: &str,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let scheduled_task_id = validate_entity_id("scheduledTaskId", scheduled_task_id)?;
    let delivery_id = validate_entity_id("deliveryId", delivery_id)?;
    let frame = ReplayWebhookDeliveryFrame {
        frame_type: "replay_webhook_delivery",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        scheduled_task_id,
        delivery_id,
    };
    serialize_frame("replay_webhook_delivery", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::TestWebhookTask`.
pub fn build_test_webhook_task_frame(
    req_id: &str,
    client_request_id: &str,
    scheduled_task_id: &str,
    body: Option<&str>,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let scheduled_task_id = validate_entity_id("scheduledTaskId", scheduled_task_id)?;
    let body = match body {
        Some(raw) if raw.chars().count() > MAX_WEBHOOK_TEST_BODY_CHARS => {
            return Err(SettingsSuiteDomainError::invalid(
                "body",
                format!("must be at most {MAX_WEBHOOK_TEST_BODY_CHARS} characters"),
            ));
        }
        Some(raw) => Some(raw.to_owned()),
        None => None,
    };
    let frame = TestWebhookTaskFrame {
        frame_type: "test_webhook_task",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        scheduled_task_id,
        body,
    };
    serialize_frame("test_webhook_task", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::ListAppEventCatalog`.
pub fn build_list_app_event_catalog_frame(
    req_id: &str,
    client_request_id: &str,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let frame = SimpleIdsFrame {
        frame_type: "list_app_event_catalog",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
    };
    serialize_frame("list_app_event_catalog", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::ListAppEventAttempts`.
pub fn build_list_app_event_attempts_frame(
    req_id: &str,
    client_request_id: &str,
    scheduled_task_id: &str,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let scheduled_task_id = validate_entity_id("scheduledTaskId", scheduled_task_id)?;
    let frame = TaskIdFrame {
        frame_type: "list_app_event_attempts",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        scheduled_task_id,
    };
    serialize_frame("list_app_event_attempts", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::TestAppEventTask`.
pub fn build_test_app_event_task_frame(
    req_id: &str,
    client_request_id: &str,
    scheduled_task_id: &str,
    text: Option<&str>,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let scheduled_task_id = validate_entity_id("scheduledTaskId", scheduled_task_id)?;
    let text = match text {
        Some(raw) if raw.chars().count() > MAX_APP_EVENT_TEST_TEXT_CHARS => {
            return Err(SettingsSuiteDomainError::invalid(
                "text",
                format!("must be at most {MAX_APP_EVENT_TEST_TEXT_CHARS} characters"),
            ));
        }
        Some(raw) => Some(raw.to_owned()),
        None => None,
    };
    let frame = TestAppEventTaskFrame {
        frame_type: "test_app_event_task",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        scheduled_task_id,
        text,
    };
    serialize_frame("test_app_event_task", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::ListComputerUseApps`.
pub fn build_list_computer_use_apps_frame(
    req_id: &str,
    client_request_id: &str,
    thread_id: &str,
    machine: Option<WireMachineRefInput>,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let thread_id = validate_entity_id("threadId", thread_id)?;
    let machine = validate_machine_ref(machine)?;
    let frame = ListComputerUseAppsFrame {
        frame_type: "list_computer_use_apps",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        thread_id,
        machine,
    };
    serialize_frame("list_computer_use_apps", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::ResumeComputerUse`.
pub fn build_resume_computer_use_frame(
    req_id: &str,
    client_request_id: &str,
    machine: Option<WireMachineRefInput>,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let machine = validate_machine_ref(machine)?;
    let frame = MachineOnlyFrame {
        frame_type: "resume_computer_use",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        machine,
    };
    serialize_frame("resume_computer_use", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::StopComputerUse`.
pub fn build_stop_computer_use_frame(
    req_id: &str,
    client_request_id: &str,
    reason: Option<&str>,
    machine: Option<WireMachineRefInput>,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let reason = validate_control_reason(reason)?;
    let machine = validate_machine_ref(machine)?;
    let frame = StopComputerUseFrame {
        frame_type: "stop_computer_use",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        reason,
        machine,
    };
    serialize_frame("stop_computer_use", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::RevokeComputerUseApp`.
pub fn build_revoke_computer_use_app_frame(
    req_id: &str,
    client_request_id: &str,
    thread_id: &str,
    app: &str,
    machine: Option<WireMachineRefInput>,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let thread_id = validate_entity_id("threadId", thread_id)?;
    let app = validate_app_name(app)?;
    let machine = validate_machine_ref(machine)?;
    let frame = RevokeComputerUseAppFrame {
        frame_type: "revoke_computer_use_app",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        thread_id,
        app,
        machine,
    };
    serialize_frame("revoke_computer_use_app", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::ComputerUsePermissions`.
pub fn build_computer_use_permissions_frame(
    req_id: &str,
    client_request_id: &str,
    machine: Option<WireMachineRefInput>,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let machine = validate_machine_ref(machine)?;
    let frame = MachineOnlyFrame {
        frame_type: "computer_use_permissions",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        machine,
    };
    serialize_frame(
        "computer_use_permissions",
        req_id,
        client_request_id,
        &frame,
    )
}

/// Build `ClientFrame::RescanGlobalSkills`.
pub fn build_rescan_global_skills_frame(
    req_id: &str,
    client_request_id: &str,
    thread_id: Option<&str>,
    machine: Option<WireMachineRefInput>,
    cwd: Option<&str>,
    include_built_in: Option<bool>,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let thread_id = thread_id
        .map(|tid| validate_entity_id("threadId", tid))
        .transpose()?;
    let machine = validate_machine_ref(machine)?;
    let cwd = match cwd {
        Some(path) => {
            let utf16 = path.encode_utf16().count();
            if utf16 == 0 || utf16 > MAX_CWD_UTF16 || !is_plain_line(path) {
                return Err(SettingsSuiteDomainError::invalid(
                    "cwd",
                    format!("must be 1..={MAX_CWD_UTF16} non-control UTF-16 code units"),
                ));
            }
            Some(path.to_owned())
        }
        None => None,
    };
    let frame = RescanGlobalSkillsFrame {
        frame_type: "rescan_global_skills",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        thread_id,
        machine,
        cwd,
        include_built_in,
    };
    serialize_frame("rescan_global_skills", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::ListBotNotes`.
pub fn build_list_bot_notes_frame(
    req_id: &str,
    client_request_id: &str,
    bot_id: &str,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let bot_id = validate_entity_id("botId", bot_id)?;
    let frame = ListBotNotesFrame {
        frame_type: "list_bot_notes",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        bot_id,
    };
    serialize_frame("list_bot_notes", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::WriteBotNotes`.
pub fn build_write_bot_notes_frame(
    req_id: &str,
    client_request_id: &str,
    bot_id: &str,
    text: &str,
    expected_revision: Option<&str>,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let bot_id = validate_entity_id("botId", bot_id)?;
    if text.len() > MAX_BOT_NOTES_TEXT_BYTES {
        return Err(SettingsSuiteDomainError::invalid(
            "text",
            format!("must be at most {MAX_BOT_NOTES_TEXT_BYTES} UTF-8 bytes"),
        ));
    }
    let expected_revision = expected_revision
        .map(|rev| validate_entity_id("expectedRevision", rev))
        .transpose()?;
    let frame = WriteBotNotesFrame {
        frame_type: "write_bot_notes",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        bot_id,
        text: text.to_owned(),
        expected_revision,
    };
    serialize_frame("write_bot_notes", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::FleetUpdateCheck`.
pub fn build_fleet_update_check_frame(
    req_id: &str,
    client_request_id: &str,
    include_runtimes: Option<bool>,
    force: Option<bool>,
    hosts: Option<Vec<String>>,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let hosts = match hosts {
        Some(list) => {
            if list.len() > MAX_FLEET_HOSTS {
                return Err(SettingsSuiteDomainError::invalid(
                    "hosts",
                    format!("must contain at most {MAX_FLEET_HOSTS} host selectors"),
                ));
            }
            let mut validated = Vec::with_capacity(list.len());
            for host in list {
                validated.push(validate_entity_id("hosts[]", &host)?);
            }
            Some(validated)
        }
        None => None,
    };
    let frame = FleetUpdateCheckFrame {
        frame_type: "fleet_update_check",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        include_runtimes,
        force,
        hosts,
    };
    serialize_frame("fleet_update_check", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::ReadAppearance`.
pub fn build_read_appearance_frame(
    req_id: &str,
    client_request_id: &str,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    let frame = SimpleIdsFrame {
        frame_type: "read_appearance",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
    };
    serialize_frame("read_appearance", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::ProactiveAction` from a typed [`ProactiveActionInput`].
pub fn build_proactive_action_frame(
    req_id: &str,
    client_request_id: &str,
    action: ProactiveActionInput,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    let (req_id, client_request_id) = validate_ids(req_id, client_request_id)?;
    validate_proactive_action(&action)?;
    let frame = ProactiveActionFrame {
        frame_type: "proactive_action",
        req_id: req_id.clone(),
        client_request_id: client_request_id.clone(),
        action,
    };
    serialize_frame("proactive_action", req_id, client_request_id, &frame)
}

/// Build `ClientFrame::ProactiveAction` by validating closed-schema JSON for `action`.
pub fn build_proactive_action_frame_from_json(
    req_id: &str,
    client_request_id: &str,
    action_json: &str,
) -> Result<BuiltClientFrame, SettingsSuiteDomainError> {
    if action_json.len() > MAX_PROACTIVE_ACTION_JSON_BYTES {
        return Err(SettingsSuiteDomainError::invalid(
            "actionJson",
            format!("exceeds {MAX_PROACTIVE_ACTION_JSON_BYTES} UTF-8 bytes"),
        ));
    }
    let raw: serde_json::Value =
        serde_json::from_str(action_json).map_err(|_| SettingsSuiteDomainError::InvalidJson {
            reason: "actionJson is not valid JSON".to_owned(),
        })?;
    validate_proactive_action_json_keys(&raw)?;
    let action: ProactiveActionInput =
        serde_json::from_value(raw).map_err(|_| SettingsSuiteDomainError::InvalidJson {
            reason: "actionJson does not match closed ProactiveAction schema".to_owned(),
        })?;
    build_proactive_action_frame(req_id, client_request_id, action)
}
