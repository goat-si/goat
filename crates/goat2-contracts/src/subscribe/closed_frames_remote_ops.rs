//! Closed decoders for scheduled tasks, webhooks, app events, bot waits, team routines, SSH, fleet updates, join, identity and imports.

use super::closed_frames::*;
use super::*;

closed_frame!(closed_list_scheduled_tasks, (String, String, Option<String>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] project_id: Option<String>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
}, |r: Raw| (r.req_id, r.client_request_id, r.project_id, r.machine));
fn frame_error<E: serde::de::Error>() -> E {
    E::custom("invalid client frame")
}
fn present_end<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let at = String::deserialize(d)?;
    if !crate::serde_util::is_rfc3339(&at) {
        return Err(frame_error());
    }
    Ok(Some(at))
}
fn nullable_end<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<String>>, D::Error> {
    crate::serde_util::rfc3339_opt::deserialize(d).map(Some)
}
fn grace_period<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let seconds = u32::deserialize(d)?;
    if seconds > crate::WEBHOOK_ROTATION_GRACE_MAX_SECONDS {
        return Err(frame_error());
    }
    Ok(Some(seconds))
}
fn replay_body<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let body = String::deserialize(d)?;
    if body.len() > crate::WEBHOOK_REPLAY_BODY_MAX_BYTES {
        return Err(frame_error());
    }
    Ok(Some(body))
}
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
    Option<crate::MachineRef>,
    Option<String>,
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
        #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
        #[serde(default, deserialize_with = "present_end")] expires_at: Option<String>,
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
        r.machine,
        r.expires_at,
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
    Option<crate::MachineRef>,
    Option<Option<String>>,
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
        #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
        #[serde(default, deserialize_with = "nullable_end")] expires_at: Option<Option<String>>,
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
        r.machine,
        r.expires_at,
    )
);
closed_frame!(closed_delete_scheduled_task, (String, String, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id, r.machine));
closed_frame!(closed_run_scheduled_task, (String, String, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id, r.machine));
closed_frame!(closed_rotate_scheduled_task_webhook_token, (String, String, String, Option<u32>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String,
    #[serde(default, deserialize_with = "grace_period")] grace_period_seconds: Option<u32>
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id, r.grace_period_seconds));
closed_frame!(closed_list_webhook_deliveries, (String, String, String, Option<String>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] delivery_id: Option<String>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id, r.delivery_id, r.machine));
closed_frame!(closed_test_webhook_task, (String, String, String, Option<String>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] body: Option<String>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id, r.body, r.machine));
closed_frame!(closed_test_gate_script, (String, String, String, Option<String>, Option<u32>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] gate_script: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] gate_timeout_ms: Option<u32>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id, r.gate_script, r.gate_timeout_ms, r.machine));
closed_frame!(closed_pause_thread_automations, (String, String, ThreadId), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "client_frame_id")] thread_id: String
}, |r: Raw| (r.req_id, r.client_request_id, ThreadId(r.thread_id)));
closed_frame!(closed_replay_webhook_delivery, (String, String, String, String, Option<crate::MachineRef>, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String,
    delivery_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "replay_body")] payload_override: Option<String>
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id, r.delivery_id, r.machine, r.payload_override));
closed_frame!(closed_rotate_webhook_token, (String, String, String, Option<u32>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String,
    #[serde(default, deserialize_with = "grace_period")] grace_period_seconds: Option<u32>
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id, r.grace_period_seconds));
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
    closed_list_codex_threads,
    (String, String, Option<bool>, Option<crate::CodexCatalogCursor>, Option<crate::MachineRef>),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] archived: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] before: Option<crate::CodexCatalogCursor>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    },
    |r: Raw| (r.req_id, r.client_request_id, r.archived, r.before, r.machine)
);
closed_frame!(
    closed_import_codex_threads,
    (String, String, Vec<String>, Option<crate::MachineRef>),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        #[serde(deserialize_with = "crate::codex_import::import_thread_ids")] thread_ids: Vec<String>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    },
    |r: Raw| (r.req_id, r.client_request_id, r.thread_ids, r.machine)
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
