//! Shared client frame field decoders and the closed decoders of machine, screen, phone, storage, scheduling, SSH and device frames.

use super::*;

pub(super) fn closed_live_view_remote_guard<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<(String, String, crate::LiveViewRemoteGuardAction), D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        action: crate::LiveViewRemoteGuardAction,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((r.req_id, r.client_request_id, r.action))
}

pub(super) fn cleanup_patch_present<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::storage_cleanup::StorageCleanupSettingsPatch>, D::Error> {
    crate::storage_cleanup::StorageCleanupSettingsPatch::deserialize(d)
        .map(Some)
        .map_err(|_| serde::de::Error::custom("invalid client frame"))
}
pub(super) fn cleanup_patch_nullable<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<crate::storage_cleanup::WorktreeCleanupPatch>>, D::Error> {
    Option::<crate::storage_cleanup::WorktreeCleanupPatch>::deserialize(d)
        .map(Some)
        .map_err(|_| serde::de::Error::custom("invalid client frame"))
}

pub(crate) fn client_frame_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let id =
        String::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if id.is_empty() || id.encode_utf16().count() > crate::limits::CLIENT_FRAME_ID_MAX_UTF16 {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok(id)
}

pub(super) fn provider_cwd<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let value =
        String::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    let trimmed = value.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    if trimmed.is_empty() || trimmed.encode_utf16().count() > 4096 {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok(Some(trimmed.to_owned()))
}

pub(crate) fn present_client_frame_id<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    client_frame_id(d).map(Some)
}

pub(super) fn optional_client_run_id<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<RunId>, D::Error> {
    client_frame_id(d).map(|id| Some(RunId(id)))
}

pub(super) fn merge_thread_id<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<ThreadId, D::Error> {
    client_frame_id(d).map(ThreadId)
}

pub(super) fn fork_parent<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<ThreadId>, D::Error> {
    merge_thread_id(d).map(Some)
}

pub(super) fn merge_run_id<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<RunId>, D::Error> {
    client_frame_id(d).map(|id| Some(RunId(id)))
}

pub(super) fn fork_title<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let title = String::deserialize(d)?;
    if title.chars().count() > crate::limits::CARD_TITLE_MAX_CHARS {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((!title.trim().is_empty()).then_some(title))
}

// Commands have a closed nested machine reference even though wire records are open.
#[derive(JsonSchema)]
#[allow(dead_code)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ClosedMachineRef {
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    node_id: String,
    #[schemars(
        length(min = 1, max = 256),
        regex(
            pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029][^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"
        )
    )]
    name: String,
}
pub(super) fn closed_machine_ref<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<crate::MachineRef, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        node_id: String,
        name: String,
    }
    let raw = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    serde_json::from_value(serde_json::json!({"nodeId":raw.node_id,"name":raw.name}))
        .map_err(|_| serde::de::Error::custom("invalid client frame"))
}
pub(crate) fn closed_optional_machine_ref<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::MachineRef>, D::Error> {
    closed_machine_ref(d).map(Some)
}
closed_frame!(closed_locate_thread, (String, String, ThreadId), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id));
closed_frame!(closed_open_machine, (String, String, crate::MachineRef), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, #[serde(deserialize_with = "closed_machine_ref")] machine: crate::MachineRef
}, |r: Raw| (r.req_id, r.client_request_id, r.machine));
closed_frame!(closed_refresh_providers, (String, String, Option<ProviderInstanceId>, Option<String>, Option<bool>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default)] instance_id: Option<ProviderInstanceId>,
    #[serde(default, deserialize_with = "provider_cwd")] cwd: Option<String>,
    #[serde(default)] refresh_models: Option<bool>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.instance_id, r.cwd, r.refresh_models, r.machine));
closed_frame!(closed_set_machine_interest, (String, String, crate::MachineRef, MachineInterest), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, #[serde(deserialize_with = "closed_machine_ref")] machine: crate::MachineRef, level: MachineInterest
}, |r: Raw| (r.req_id, r.client_request_id, r.machine, r.level));
closed_frame!(closed_retry_machine, (String, String, crate::MachineRef), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, #[serde(deserialize_with = "closed_machine_ref")] machine: crate::MachineRef
}, |r: Raw| (r.req_id, r.client_request_id, r.machine));
closed_frame!(closed_set_machine_enabled, (String, String, crate::MachineRef, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, #[serde(deserialize_with = "closed_machine_ref")] machine: crate::MachineRef, enabled: bool
}, |r: Raw| (r.req_id, r.client_request_id, r.machine, r.enabled));
closed_frame!(closed_subscribe_fleet, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_subscribe_fleet_summary, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_subscribe_fleet_usage, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
pub(super) fn screen_relay_version_out<S: serde::Serializer>(
    version: &u8,
    s: S,
) -> Result<S::Ok, S::Error> {
    if *version != crate::screen_relay::SCREEN_RELAY_VERSION {
        return Err(serde::ser::Error::custom("invalid client frame"));
    }
    s.serialize_u8(*version)
}
closed_frame!(closed_desktop_screen_attach, (String, u8, crate::screen_relay::ScreenRelayEpoch, crate::screen_relay::ScreenRelayCredential, Option<crate::screen_relay::ScreenRelayMachine>, Option<crate::screen_relay::ScreenRelayCapabilities>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, version: u8, epoch: crate::screen_relay::ScreenRelayEpoch, relay_credential: crate::screen_relay::ScreenRelayCredential, #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] machine: Option<crate::screen_relay::ScreenRelayMachine>, #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] capabilities: Option<crate::screen_relay::ScreenRelayCapabilities>
}, |r: Raw| (r.req_id, r.version, r.epoch, r.relay_credential, r.machine, r.capabilities));
closed_frame!(closed_screen_tab_reply, (crate::screen_relay::ScreenRelayRequestId, crate::screen_relay::ScreenTabOutcome), {
    id: crate::screen_relay::ScreenRelayRequestId, outcome: crate::screen_relay::ScreenTabOutcome
}, |r: Raw| (r.id, r.outcome));
closed_frame!(closed_permission_guide_reply, (crate::screen_relay::ScreenRelayRequestId, crate::screen_relay::PermissionGuideOutcome), {
    id: crate::screen_relay::ScreenRelayRequestId, outcome: crate::screen_relay::PermissionGuideOutcome
}, |r: Raw| (r.id, r.outcome));
closed_frame!(closed_show_permission_guide, (crate::screen_relay::ScreenRelayRequestId, u32, u64, crate::screen_relay::PermissionGuidePermission, crate::screen_relay::PermissionGuideTarget), {
    id: crate::screen_relay::ScreenRelayRequestId, budget_ms: u32, #[serde(with = "crate::serde_util::safe_u64")] deadline_at_ms: u64, permission: crate::screen_relay::PermissionGuidePermission, target: crate::screen_relay::PermissionGuideTarget
}, |r: Raw| (r.id, r.budget_ms, r.deadline_at_ms, r.permission, r.target));
closed_frame!(closed_close_permission_guide, crate::screen_relay::ScreenRelayRequestId, {
    id: crate::screen_relay::ScreenRelayRequestId
}, |r: Raw| r.id);
closed_frame!(closed_screen_tab_cancel, crate::screen_relay::ScreenRelayRequestId, {
    id: crate::screen_relay::ScreenRelayRequestId
}, |r: Raw| r.id);
pub(super) fn present_owner_metadata<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let value = String::deserialize(d)?;
    if value.chars().count() > 4096 {
        return Err(serde::de::Error::custom("invalid browser owner metadata"));
    }
    Ok(Some(value))
}
// discipline-allow: suppression-reason a closed decoder returns the variant's fields as one tuple, in wire order.
#[allow(clippy::type_complexity)]
pub(super) fn closed_screen_tab_event<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        crate::screen_relay::ScreenRelayThreadKey,
        crate::screen_relay::ScreenTabRef,
        crate::screen_relay::ScreenTabEventKind,
        Option<crate::screen_relay::ScreenTabController>,
        Option<String>,
        Option<String>,
        Option<crate::screen_relay::ScreenTabReset>,
        Option<crate::screen_relay::ScreenTabNavPhase>,
        Option<bool>,
        Option<bool>,
        Option<u64>,
    ),
    D::Error,
> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        thread_key: crate::screen_relay::ScreenRelayThreadKey,
        tab_ref: crate::screen_relay::ScreenTabRef,
        kind: crate::screen_relay::ScreenTabEventKind,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        controller: Option<crate::screen_relay::ScreenTabController>,
        #[serde(default, deserialize_with = "present_owner_metadata")]
        title: Option<String>,
        #[serde(default, deserialize_with = "present_owner_metadata")]
        url: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        reset: Option<crate::screen_relay::ScreenTabReset>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        nav_phase: Option<crate::screen_relay::ScreenTabNavPhase>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        can_go_back: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        can_go_forward: Option<bool>,
        #[serde(default, deserialize_with = "crate::screen_relay::present_safe_u64")]
        surface_generation: Option<u64>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.thread_key,
        r.tab_ref,
        r.kind,
        r.controller,
        r.title,
        r.url,
        r.reset,
        r.nav_phase,
        r.can_go_back,
        r.can_go_forward,
        r.surface_generation,
    ))
}
closed_frame!(closed_phones, (String, Vec<crate::PhoneRow>), {
    sub_id: String, #[serde(deserialize_with = "crate::phone::read_phones")] phones: Vec<crate::PhoneRow>
}, |r: Raw| (r.sub_id, r.phones));
closed_frame!(closed_phone_pairing, (String, String, String, String, String, String, String), {
    sub_id: String,
    #[serde(deserialize_with = "crate::phone::read_phone_id")] pairing_id: String,
    #[serde(deserialize_with = "crate::phone::read_invite_id")] invite_id: String,
    #[serde(deserialize_with = "crate::phone::read_code")] code: String,
    #[serde(deserialize_with = "crate::phone::read_name")] name: String,
    #[serde(deserialize_with = "crate::phone::read_platform")] platform: String,
    #[serde(deserialize_with = "crate::phone::read_time")] expires_at: String
}, |r: Raw| (r.sub_id, r.pairing_id, r.invite_id, r.code, r.name, r.platform, r.expires_at));
closed_frame!(closed_phone_pairing_ended, (String, String, crate::PhonePairingOutcome), {
    sub_id: String,
    #[serde(deserialize_with = "crate::phone::read_phone_id")] pairing_id: String,
    outcome: crate::PhonePairingOutcome
}, |r: Raw| (r.sub_id, r.pairing_id, r.outcome));
closed_frame!(closed_phone_invite_ended, (String, String, crate::PhoneInviteEndReason), {
    sub_id: String,
    #[serde(deserialize_with = "crate::phone::read_invite_id")] invite_id: String,
    reason: crate::PhoneInviteEndReason
}, |r: Raw| (r.sub_id, r.invite_id, r.reason));
closed_frame!(closed_subscribe_artifacts, (String, Option<crate::MachineRef>), { #[serde(deserialize_with = "client_frame_id")] sub_id: String, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef> }, |r: Raw| (r.sub_id, r.machine));
closed_frame!(closed_artifact_updated, (String, crate::ArtifactRecord, bool), { sub_id: String, artifact: crate::ArtifactRecord, #[serde(default)] deleted: bool }, |r: Raw| (r.sub_id, r.artifact, r.deleted));
closed_frame!(closed_subscribe_storage_cleanup, (String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] sub_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.sub_id, r.machine));
closed_frame!(closed_storage_cleanup_report, (String, Option<crate::storage_cleanup::StorageCleanupReport>), { sub_id: String, #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] report: Option<crate::storage_cleanup::StorageCleanupReport> }, |r: Raw| (r.sub_id, r.report));
closed_frame!(closed_storage_cleanup_run, (String, crate::storage_cleanup::StorageCleanupRun), { sub_id: String, run: crate::storage_cleanup::StorageCleanupRun }, |r: Raw| (r.sub_id, r.run));
closed_frame!(closed_run_storage_cleanup, (String, String, bool, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default)] background: bool,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.background, r.machine));
closed_frame!(closed_respond_worktree_cleanup_preview, (String, String, crate::storage_cleanup::CleanupPreviewId, crate::storage_cleanup::CleanupPreviewResponse, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    preview_id: crate::storage_cleanup::CleanupPreviewId,
    response: crate::storage_cleanup::CleanupPreviewResponse,
    #[serde(default)] background: bool
}, |r: Raw| (r.req_id, r.client_request_id, r.preview_id, r.response, r.background));
closed_frame!(closed_get_thread_workspace_status, (String, String, ThreadId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine));
closed_frame!(closed_list_worktrees, (String, String, Option<crate::ProjectText>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::worktree_inventory::path::optional")] repo: Option<crate::ProjectText>
}, |r: Raw| (r.req_id, r.client_request_id, r.repo));
closed_frame!(closed_clean_worktree_build_artifacts, (String, String, crate::ProjectText), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::worktree_inventory::path::deserialize")] path: crate::ProjectText
}, |r: Raw| (r.req_id, r.client_request_id, r.path));
closed_frame!(closed_list_scheduled_tasks, (String, String, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] project_id: Option<String>
}, |r: Raw| (r.req_id, r.client_request_id, r.project_id));
pub(super) type CreateScheduledTaskFields = (
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    crate::ScheduledTaskSchedule,
    Option<crate::ScheduledTaskNotificationPolicy>,
    Option<bool>,
    Option<String>,
    Option<bool>,
    Option<String>,
    Option<u32>,
);
closed_frame!(
    closed_create_scheduled_task,
    CreateScheduledTaskFields,
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] project_id: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] title: Option<String>,
        prompt: String,
        schedule: crate::ScheduledTaskSchedule,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] notification_policy: Option<crate::ScheduledTaskNotificationPolicy>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] enabled: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] bound_thread_id: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] fresh_session: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] gate_script: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] gate_timeout_ms: Option<u32>,
    },
    |r: Raw| (
        r.req_id,
        r.client_request_id,
        r.project_id,
        r.title,
        r.prompt,
        r.schedule,
        r.notification_policy,
        r.enabled,
        r.bound_thread_id,
        r.fresh_session,
        r.gate_script,
        r.gate_timeout_ms,
    )
);
pub(super) type UpdateScheduledTaskFields = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<crate::ScheduledTaskSchedule>,
    Option<crate::ScheduledTaskNotificationPolicy>,
    Option<bool>,
    Option<Option<String>>,
    Option<bool>,
    Option<Option<String>>,
    Option<Option<u32>>,
);
closed_frame!(
    closed_update_scheduled_task,
    UpdateScheduledTaskFields,
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        scheduled_task_id: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] title: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] prompt: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] schedule: Option<crate::ScheduledTaskSchedule>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] notification_policy: Option<crate::ScheduledTaskNotificationPolicy>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] enabled: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nullable")] bound_thread_id: Option<Option<String>>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] fresh_session: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nullable")] gate_script: Option<Option<String>>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nullable")] gate_timeout_ms: Option<Option<u32>>,
    },
    |r: Raw| (
        r.req_id,
        r.client_request_id,
        r.scheduled_task_id,
        r.title,
        r.prompt,
        r.schedule,
        r.notification_policy,
        r.enabled,
        r.bound_thread_id,
        r.fresh_session,
        r.gate_script,
        r.gate_timeout_ms,
    )
);
closed_frame!(closed_delete_scheduled_task, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id));
closed_frame!(closed_run_scheduled_task, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id));
closed_frame!(closed_rotate_scheduled_task_webhook_token, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id));
closed_frame!(closed_list_webhook_deliveries, (String, String, String, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] delivery_id: Option<String>
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id, r.delivery_id));
closed_frame!(closed_test_webhook_task, (String, String, String, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] body: Option<String>
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id, r.body));
closed_frame!(closed_replay_webhook_delivery, (String, String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String,
    delivery_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id, r.delivery_id));
closed_frame!(closed_rotate_webhook_token, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id));
closed_frame!(closed_list_app_event_catalog, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_test_app_event_task, (String, String, String, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] text: Option<String>
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id, r.text));
closed_frame!(closed_list_app_event_attempts, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id));
closed_frame!(closed_list_bot_waits, (String, String, Option<crate::BotId>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] bot_id: Option<crate::BotId>
}, |r: Raw| (r.req_id, r.client_request_id, r.bot_id));
closed_frame!(closed_cancel_bot_wait, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    wait_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.wait_id));
closed_frame!(closed_list_team_routines, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String
}, |r: Raw| (r.req_id, r.client_request_id));

pub(super) type SshHostPrepareFields = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<u16>,
    Option<bool>,
);
closed_frame!(
    closed_ssh_host_prepare,
    SshHostPrepareFields,
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        host: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] archive: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] binary: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] sha256: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] base_url: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] version: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] data_dir: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] join_code: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] port: Option<u16>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] force_upgrade: Option<bool>,
    },
    |r: Raw| (
        r.req_id,
        r.client_request_id,
        r.host,
        r.archive,
        r.binary,
        r.sha256,
        r.base_url,
        r.version,
        r.data_dir,
        r.join_code,
        r.port,
        r.force_upgrade,
    )
);
closed_frame!(
    closed_fleet_update_check,
    (String, String, Option<bool>, Option<bool>, Option<Vec<String>>),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] include_runtimes: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] force: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] hosts: Option<Vec<String>>,
    },
    |r: Raw| (r.req_id, r.client_request_id, r.include_runtimes, r.force, r.hosts)
);
closed_frame!(
    closed_fleet_update_apply,
    (String, String, Vec<String>, Vec<String>, Option<bool>),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        #[serde(default)] server_ids: Vec<String>,
        #[serde(default)] runtime_ids: Vec<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] force: Option<bool>,
    },
    |r: Raw| (r.req_id, r.client_request_id, r.server_ids, r.runtime_ids, r.force)
);
closed_frame!(
    closed_opencodex_sync,
    (String, String, Option<Vec<String>>),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] hosts: Option<Vec<String>>,
    },
    |r: Raw| (r.req_id, r.client_request_id, r.hosts)
);
closed_frame!(closed_ssh_hosts_list, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(
    closed_ssh_connect,
    (String, String, String, Option<String>, Option<u16>, Option<String>),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        #[serde(deserialize_with = "crate::ssh_connect::ssh_target")] target: String,
        #[serde(default, deserialize_with = "crate::ssh_connect::ssh_user_opt")] user: Option<String>,
        #[serde(default, deserialize_with = "crate::ssh_connect::ssh_port_opt")] port: Option<u16>,
        #[serde(default, deserialize_with = "crate::ssh_connect::ssh_trust_token_opt")] trust_token: Option<String>,
    },
    |r: Raw| (r.req_id, r.client_request_id, r.target, r.user, r.port, r.trust_token)
);
closed_frame!(closed_ssh_forget, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::ssh_connect::ssh_target")] alias: String,
}, |r: Raw| (r.req_id, r.client_request_id, r.alias));
closed_frame!(closed_code_join_start, (String, String, String, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::code_join::join_address")] address: String,
    #[serde(default, deserialize_with = "crate::code_join::join_name_opt")] name: Option<String>,
}, |r: Raw| (r.req_id, r.client_request_id, r.address, r.name));
closed_frame!(closed_code_join_finish, (String, String, String, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::code_join::request_id")] join_id: String,
    confirm: bool,
}, |r: Raw| (r.req_id, r.client_request_id, r.join_id, r.confirm));
closed_frame!(closed_lan_lease, (String, String, String, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "lan_lease_id")] lease_id: String,
    release: bool,
}, |r: Raw| (r.req_id, r.client_request_id, r.lease_id, r.release));

/// A lan_lease id: 1-64 ASCII letters, digits, '_' or '-'.
pub(super) fn lan_lease_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("invalid lease id"))
    }
}
closed_frame!(closed_code_join_answer, (String, String, String, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::code_join::request_id")] id: String,
    accept: bool,
}, |r: Raw| (r.req_id, r.client_request_id, r.id, r.accept));
closed_frame!(closed_account_join_answer, (String, String, String, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::account_join::approval_subject")] id: String,
    accept: bool,
}, |r: Raw| (r.req_id, r.client_request_id, r.id, r.accept));
closed_frame!(closed_machine_invite_create, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_machine_join_invite, (String, String, String, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::machine_invite::invite_token")] token: String,
    #[serde(default, deserialize_with = "crate::machine_invite::optional_machine_name")] name: Option<String>,
}, |r: Raw| (r.req_id, r.client_request_id, r.token, r.name));
closed_frame!(closed_tailnet_peers_list, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_identity_read, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_identity_set, (String, String, Option<String>, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] owner_name: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] machine_name: Option<String>,
}, |r: Raw| (r.req_id, r.client_request_id, r.owner_name, r.machine_name));
closed_frame!(
    closed_import_from_dev,
    (String, String),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    },
    |r: Raw| (r.req_id, r.client_request_id)
);
closed_frame!(
    closed_dismiss_dev_import_offer,
    (String, String),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    },
    |r: Raw| (r.req_id, r.client_request_id)
);
closed_frame!(
    closed_import_goat1_threads,
    (String, String, Option<String>, bool),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] from: Option<String>,
        #[serde(default)] dry_run: bool,
    },
    |r: Raw| (r.req_id, r.client_request_id, r.from, r.dry_run)
);

// discipline-allow: suppression-reason serde's serialize_with passes the variant's fields one by one.
#[allow(clippy::too_many_arguments)]
pub(super) fn write_remove_worktree<S: serde::Serializer>(
    req_id: &String,
    client_request_id: &String,
    path: &Option<crate::ProjectText>,
    thread_id: &Option<ThreadId>,
    machine: &Option<crate::MachineRef>,
    force: &Option<bool>,
    delete_branch: &Option<bool>,
    delete_unsaved_branch: &Option<bool>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if path.is_some() == thread_id.is_some() || (machine.is_some() && thread_id.is_none()) {
        return Err(serde::ser::Error::custom("invalid client frame"));
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Raw<'a> {
        req_id: &'a String,
        client_request_id: &'a String,
        #[serde(
            skip_serializing_if = "Option::is_none",
            serialize_with = "crate::worktree_inventory::path::serialize_optional"
        )]
        path: &'a Option<crate::ProjectText>,
        #[serde(skip_serializing_if = "Option::is_none")]
        thread_id: &'a Option<ThreadId>,
        #[serde(skip_serializing_if = "Option::is_none")]
        machine: &'a Option<crate::MachineRef>,
        #[serde(skip_serializing_if = "Option::is_none")]
        force: &'a Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        delete_branch: &'a Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        delete_unsaved_branch: &'a Option<bool>,
    }
    Raw {
        req_id,
        client_request_id,
        path,
        thread_id,
        machine,
        force,
        delete_branch,
        delete_unsaved_branch,
    }
    .serialize(serializer)
}

// discipline-allow: suppression-reason a closed decoder returns the variant's fields as one tuple, in wire order.
#[allow(clippy::type_complexity)]
pub(super) fn closed_remove_worktree<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        Option<crate::ProjectText>,
        Option<ThreadId>,
        Option<crate::MachineRef>,
        Option<bool>,
        Option<bool>,
        Option<bool>,
    ),
    D::Error,
> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        #[serde(
            default,
            deserialize_with = "crate::worktree_inventory::path::optional"
        )]
        path: Option<crate::ProjectText>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        force: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        delete_branch: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        delete_unsaved_branch: Option<bool>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if r.path.is_some() == r.thread_id.is_some() || (r.machine.is_some() && r.thread_id.is_none()) {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.path,
        r.thread_id,
        r.machine,
        r.force,
        r.delete_branch,
        r.delete_unsaved_branch,
    ))
}
closed_frame!(closed_restore_thread_workspace, (String, String, ThreadId, Option<crate::MachineRef>, crate::storage_cleanup::WorkspaceRestoreMode), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    mode: crate::storage_cleanup::WorkspaceRestoreMode
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.mode));
closed_frame!(closed_revert_checkpoint, (String, String, ThreadId, Option<crate::MachineRef>, Option<u32>, bool, Option<bool>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] turn: Option<u32>,
    restore_files: bool,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] undo: Option<bool>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.turn, r.restore_files, r.undo));
closed_frame!(closed_subscribe_phones, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_create_phone_invite, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_list_computer_use_apps, (String, String, ThreadId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine));
closed_frame!(closed_list_desktop_apps, (String, String, Option<ThreadId>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] thread_id: Option<ThreadId>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id));
closed_frame!(closed_native_app_icon_url, (String, String, crate::desktop_apps::NativeAppIconRef), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    app: crate::desktop_apps::NativeAppIconRef
}, |r: Raw| (r.req_id, r.client_request_id, r.app));
fn closed_surface_icon_hash<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let raw = String::deserialize(d)?;
    if crate::tool_output_meta::is_valid_surface_icon_hash(&raw) {
        Ok(raw)
    } else {
        Err(serde::de::Error::custom("invalid surface icon hash"))
    }
}
closed_frame!(closed_surface_icon_url, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "closed_surface_icon_hash")] icon_hash: String
}, |r: Raw| (r.req_id, r.client_request_id, r.icon_hash));
fn closed_tab_favicon_origin<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let raw = String::deserialize(d)?;
    if raw.is_empty()
        || raw.len() > 512
        || (!raw.starts_with("http://") && !raw.starts_with("https://"))
    {
        return Err(serde::de::Error::custom("invalid tab favicon origin"));
    }
    Ok(raw)
}
closed_frame!(closed_screen_tab_favicon, (crate::screen_relay::ScreenRelayThreadKey, String, String, crate::screen_relay::SurfaceFaviconDataUrl), {
    thread_key: crate::screen_relay::ScreenRelayThreadKey,
    #[serde(deserialize_with = "client_frame_id")] tab_id: String,
    #[serde(deserialize_with = "closed_tab_favicon_origin")] origin: String,
    data_url: crate::screen_relay::SurfaceFaviconDataUrl
}, |r: Raw| (r.thread_key, r.tab_id, r.origin, r.data_url));
closed_frame!(closed_revoke_computer_use_app, (String, String, ThreadId, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    #[serde(deserialize_with = "crate::computer_use_permissions::read_app")] app: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.app, r.machine));
closed_frame!(closed_stop_computer_use, (String, String, Option<String>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::computer_use_permissions::read_control_reason_opt")] reason: Option<String>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.reason, r.machine));
closed_frame!(closed_resume_computer_use, (String, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.machine));
closed_frame!(closed_fleet_routing, (String, String, crate::FleetRoutingRequest, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    request: crate::FleetRoutingRequest,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.request, r.machine));
closed_frame!(closed_device_settings, (String, String, crate::DeviceSettingsRequest, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    request: crate::DeviceSettingsRequest,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.request, r.machine));
closed_frame!(closed_computer_use_permissions, (String, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.machine));
closed_frame!(closed_computer_use_install_driver, (String, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.machine));
closed_frame!(closed_answer_phone_pairing, (String, String, String, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::phone::read_phone_id")] pairing_id: String, accept: bool
}, |r: Raw| (r.req_id, r.client_request_id, r.pairing_id, r.accept));
closed_frame!(closed_cancel_phone_invite, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::phone::read_invite_id")] invite_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.invite_id));
closed_frame!(closed_remove_phones, (String, String, Vec<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::phone::read_phone_ids")] phone_ids: Vec<String>
}, |r: Raw| (r.req_id, r.client_request_id, r.phone_ids));
closed_frame!(closed_subscribe_host_status, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_subscribe_projects, (String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] sub_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.sub_id, r.machine));
closed_frame!(closed_subscribe_project_clones, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_keybindings_get, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_client_settings_update, (String, String, crate::ClientPreferencesPatch), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    patch: crate::ClientPreferencesPatch
}, |r: Raw| (r.req_id, r.client_request_id, r.patch));
closed_frame!(closed_measure_storage, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String
}, |r: Raw| (r.req_id, r.client_request_id));
/// `compact_storage`: reqId, clientRequestId, dryRun, minIdleDays.
type CompactStorageFields = (String, String, Option<bool>, Option<u32>);
pub(super) fn closed_compact_storage<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<CompactStorageFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        dry_run: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        min_idle_days: Option<u32>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if r.min_idle_days
        .is_some_and(|days| days > crate::STORAGE_COMPACT_MAX_IDLE_DAYS)
    {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((r.req_id, r.client_request_id, r.dry_run, r.min_idle_days))
}
closed_frame!(closed_keybindings_save, (String, String, Vec<crate::KeybindingEntry>, Option<bool>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    rules: Vec<crate::KeybindingEntry>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] if_absent: Option<bool>
}, |r: Raw| (r.req_id, r.client_request_id, r.rules, r.if_absent));
closed_frame!(closed_read_appearance, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_update_appearance, (String, String, Option<String>, Option<Option<String>>, Option<Vec<crate::EnvironmentThemeRecord>>, Option<crate::AppearanceThemeAction>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] theme_mode: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nullable")] theme_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] custom_themes: Option<Vec<crate::EnvironmentThemeRecord>>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] theme_action: Option<crate::AppearanceThemeAction>
}, |r: Raw| (r.req_id, r.client_request_id, r.theme_mode, r.theme_id, r.custom_themes, r.theme_action));
closed_frame!(closed_cancel_project_clone, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "client_frame_id")] clone_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.clone_id));
closed_frame!(closed_clone_project, (String, String, crate::ProjectText, crate::ProjectText, Option<crate::ProjectText>, Option<crate::SourceControlCloneProtocol>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    remote_url: crate::ProjectText,
    destination_path: crate::ProjectText,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] title: Option<crate::ProjectText>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] protocol: Option<crate::SourceControlCloneProtocol>
}, |r: Raw| (r.req_id, r.client_request_id, r.remote_url, r.destination_path, r.title, r.protocol));
closed_frame!(closed_fork_thread, (Option<crate::bot::BotSessionCapabilities>, String, String, ThreadId, Option<ThreadId>, Option<RunId>, Option<String>, Option<ForkWorktreeOptions>, Option<crate::MachineRef>), {
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] capabilities: Option<crate::bot::BotSessionCapabilities>,
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    #[serde(default, deserialize_with = "fork_parent")] parent: Option<ThreadId>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] run_id: Option<RunId>,
    #[serde(default, deserialize_with = "fork_title")] title: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] worktree: Option<ForkWorktreeOptions>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.capabilities, r.req_id, r.client_request_id, r.thread_id, r.parent, r.run_id, r.title, r.worktree, r.machine));
closed_frame!(closed_merge_back, (String, String, ThreadId, ThreadId, Option<RunId>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "merge_thread_id")] thread_id: ThreadId,
    #[serde(deserialize_with = "merge_thread_id")] target_thread_id: ThreadId,
    #[serde(default, deserialize_with = "merge_run_id")] run_id: Option<RunId>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.target_thread_id, r.run_id, r.machine));
closed_frame!(closed_memory_turn_receipt, (String, String, ThreadId, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    #[serde(deserialize_with = "client_frame_id")] turn_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.turn_id, r.machine));
closed_frame!(closed_open_project_folder, (String, String, crate::ProjectText, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, workspace_root: crate::ProjectText,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.workspace_root, r.machine));
