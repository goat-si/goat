//! Closed decoders of project, thread lifecycle, bot and asset frames and `list_refs`.

use super::*;

/// A JSON object that refuses a repeated key, as a struct decoder does.
pub(super) struct UniqueObject(serde_json::Map<String, serde_json::Value>);
impl<'de> Deserialize<'de> for UniqueObject {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = UniqueObject;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut access: A,
            ) -> Result<UniqueObject, A::Error> {
                let mut map = serde_json::Map::new();
                while let Some((key, value)) = access.next_entry::<String, serde_json::Value>()? {
                    if map.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom("duplicate field"));
                    }
                }
                Ok(UniqueObject(map))
            }
        }
        d.deserialize_map(Visitor)
    }
}

/// A flat project command (C5-15): the frame's `reqId` and `clientRequestId` are taken out and the
/// rest decodes as the agent tool's input T, so the frame has exactly that input's rules. Every
/// failure is the fixed `invalid client frame`, which quotes nothing.
pub(super) fn keyed_project_input<'de, D, T>(d: D) -> Result<(String, String, T), D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    keyed_project_input_on(d, false)
        .map(|(req_id, client_request_id, input, _)| (req_id, client_request_id, input))
}

/// [keyed_project_input] that also takes an optional closed `machine` out of the frame (lane RP).
pub(super) fn keyed_project_input_on<'de, D, T>(
    d: D,
    allow_machine: bool,
) -> Result<(String, String, T, Option<crate::MachineRef>), D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    fn invalid<E: serde::de::Error>() -> E {
        E::custom("invalid client frame")
    }
    fn take_id<E: serde::de::Error>(
        map: &mut serde_json::Map<String, serde_json::Value>,
        key: &str,
    ) -> Result<String, E> {
        client_frame_id(map.remove(key).ok_or_else(invalid)?).map_err(|_| invalid())
    }
    let UniqueObject(mut map) = UniqueObject::deserialize(d).map_err(|_| invalid())?;
    let req_id = take_id(&mut map, "reqId")?;
    let client_request_id = take_id(&mut map, "clientRequestId")?;
    let machine = match allow_machine.then(|| map.remove("machine")).flatten() {
        Some(value) => Some(closed_machine_ref(value).map_err(|_| invalid())?),
        None => None,
    };
    let input = T::deserialize(serde_json::Value::Object(map)).map_err(|_| invalid())?;
    Ok((req_id, client_request_id, input, machine))
}

pub(super) type CreateProjectFields = (
    String,
    String,
    crate::ProjectText,
    Option<crate::ProjectText>,
    Option<bool>,
    Option<ModelSelection>,
    Option<Vec<crate::ProjectScript>>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_create_project<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<CreateProjectFields, D::Error> {
    let (req_id, client_request_id, input, machine): (_, _, crate::ProjectCreateInput, _) =
        keyed_project_input_on(d, true)?;
    Ok((
        req_id,
        client_request_id,
        input.title,
        input.workspace_root,
        input.create_workspace_root_if_missing,
        input.default_model_selection,
        input.scripts,
        machine,
    ))
}

pub(super) type UpdateProjectFields = (
    String,
    String,
    crate::ProjectId,
    Option<crate::ProjectText>,
    Option<crate::ProjectText>,
    Option<Option<ModelSelection>>,
    Option<bool>,
    Option<bool>,
    Option<Option<crate::KnownProjectIcon>>,
    Option<Option<crate::ProjectText>>,
    Option<Option<crate::card::ThreadEnvModeKnown>>,
    Option<Vec<crate::ProjectScript>>,
    Option<Vec<crate::TaskFolderMemberInput>>,
    Option<Option<crate::ProjectSecrets>>,
    Option<bool>,
    Option<bool>,
);
pub(super) fn closed_update_project<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<UpdateProjectFields, D::Error> {
    let (req_id, client_request_id, input): (_, _, crate::ProjectUpdateInput) =
        keyed_project_input(d)?;
    Ok((
        req_id,
        client_request_id,
        input.project_id,
        input.title,
        input.workspace_root,
        input.default_model_selection,
        input.auto_pull,
        input.repository_actions_enabled,
        input.project_icon,
        input.favicon_path,
        input.default_thread_env_mode,
        input.scripts,
        input.member_roots,
        input.secrets,
        input.pinned,
        input.archived,
    ))
}

pub(super) fn closed_delete_project<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<(String, String, crate::ProjectId, Option<bool>), D::Error> {
    let (req_id, client_request_id, input): (_, _, crate::ProjectDeleteInput) =
        keyed_project_input(d)?;
    Ok((req_id, client_request_id, input.project_id, input.force))
}

closed_frame!(closed_retry_thread, (String, String, ThreadId, Option<crate::MachineRef>, Option<bool>, Option<RunId>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] skip_setup: Option<bool>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] expected_run_id: Option<RunId>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.skip_setup, r.expected_run_id));
pub(super) fn lowercase_sha256<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let digest =
        String::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok(digest)
}
closed_frame!(closed_approve_worktree_script, (String, String, ThreadId, Option<crate::MachineRef>, RunId, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    expected_run_id: RunId, #[serde(deserialize_with = "lowercase_sha256")] expected_digest: String
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.expected_run_id, r.expected_digest));
closed_frame!(closed_forget_machine, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::machine::read_id")] node_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.node_id));
closed_frame!(closed_trust_machine, (String, String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::machine::read_pen_node")] pen_node_id: String,
    #[serde(deserialize_with = "crate::machine::read_id")] device_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.pen_node_id, r.device_id));
closed_frame!(closed_delete_thread, (String, String, ThreadId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine));
closed_frame!(closed_list_delete_receipts, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_restore_deleted_thread, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "client_frame_id")] receipt_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.receipt_id));
closed_frame!(closed_purge_delete_receipt, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "client_frame_id")] receipt_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.receipt_id));
closed_frame!(closed_archive_bot, (String, String, BotId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, bot_id: BotId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.bot_id, r.machine));
closed_frame!(closed_restore_bot, (String, String, BotId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, bot_id: BotId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.bot_id, r.machine));
closed_frame!(closed_bot_chat_tab, (String, String, BotId, crate::BotChatTabAction, Option<crate::MachineRef>, Option<Box<crate::ExpectedPoolOwner>>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, bot_id: BotId,
    action: crate::BotChatTabAction,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] expected_pool_owner: Option<Box<crate::ExpectedPoolOwner>>
}, |r: Raw| (r.req_id, r.client_request_id, r.bot_id, r.action, r.machine, r.expected_pool_owner));
closed_frame!(closed_delete_bot, (String, String, BotId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, bot_id: BotId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.bot_id, r.machine));
closed_frame!(closed_reset_bot_memory, (String, String, BotId, Option<crate::MachineRef>, Option<Box<crate::ExpectedPoolOwner>>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, bot_id: BotId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] expected_pool_owner: Option<Box<crate::ExpectedPoolOwner>>
}, |r: Raw| (r.req_id, r.client_request_id, r.bot_id, r.machine, r.expected_pool_owner));
closed_frame!(closed_clear_session, (String, String, ThreadId, Option<crate::SessionClearReason>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] reason: Option<crate::SessionClearReason>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.reason, r.machine));
closed_frame!(closed_rewind_branch, (
    String,
    String,
    ThreadId,
    RunId,
    Option<String>,
    Vec<crate::ChatAttachment>,
    Vec<crate::ComposerContextRecord>,
    Option<u32>,
    Option<String>,
    Option<crate::MachineRef>,
    Option<crate::InputId>
), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    target_run_id: RunId,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] new_text: Option<String>,
    #[serde(default)] attachments: Vec<crate::ChatAttachment>,
    #[serde(default)] context_records: Vec<crate::ComposerContextRecord>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] restore_checkpoint_turn: Option<u32>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] expected_plan_hash: Option<String>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] edited_input_id: Option<crate::InputId>
}, |r: Raw| (
    r.req_id,
    r.client_request_id,
    r.thread_id,
    r.target_run_id,
    r.new_text,
    r.attachments,
    r.context_records,
    r.restore_checkpoint_turn,
    r.expected_plan_hash,
    r.machine,
    r.edited_input_id
));
closed_frame!(closed_switch_branch, (String, String, ThreadId, RunId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    target_run_id: RunId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.target_run_id, r.machine));
closed_frame!(closed_list_bots, (String, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.machine));
closed_frame!(closed_pool_primary_set, (String, String, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::pool_brain::read_optional_machine_id")] primary: Option<String>
}, |r: Raw| (r.req_id, r.client_request_id, r.primary));
closed_frame!(closed_subscribe_thread_groups, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_subscribe_external_jobs, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_external_job_list, (String, crate::ExternalJobListState, Option<String>, Option<u32>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, state: crate::ExternalJobListState,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] cursor: Option<String>, #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] limit: Option<u32>
}, |r: Raw| (r.req_id, r.state, r.cursor, r.limit));
closed_frame!(closed_external_job_detail, (String, crate::ExternalJobId, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, job_id: crate::ExternalJobId,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] completed_cursor: Option<String>
}, |r: Raw| (r.req_id, r.job_id, r.completed_cursor));
closed_frame!(closed_external_job_mark_read, (String, String, crate::ExternalJobId), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, job_id: crate::ExternalJobId
}, |r: Raw| (r.req_id, r.client_request_id, r.job_id));
closed_frame!(closed_external_job_stop_running, (String, String, crate::ExternalJobId), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, job_id: crate::ExternalJobId
}, |r: Raw| (r.req_id, r.client_request_id, r.job_id));
closed_frame!(closed_external_job_archive, (String, String, crate::ExternalJobId, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, job_id: crate::ExternalJobId, archived: bool
}, |r: Raw| (r.req_id, r.client_request_id, r.job_id, r.archived));
closed_frame!(closed_orchestration_change, (String, String, crate::OrchestrationRequest), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    request: crate::OrchestrationRequest
}, |r: Raw| (r.req_id, r.client_request_id, r.request));
closed_frame!(closed_stop_held_turn, (String, String, ThreadId, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(deserialize_with = "client_frame_id")] native_turn_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.native_turn_id, r.machine));
closed_frame!(closed_persistence_control, (String, String, ThreadId, crate::PersistenceControlAction, RunId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "client_frame_id")] thread_id: String,
    action: crate::PersistenceControlAction,
    #[serde(deserialize_with = "client_frame_id")] expected_run_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, ThreadId(r.thread_id), r.action, RunId(r.expected_run_id), r.machine));
closed_frame!(closed_goal_control, (String, String, ThreadId, crate::GoalControlAction, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, action: crate::GoalControlAction,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.action, r.machine));
closed_frame!(closed_hold_queue, (String, String, ThreadId, Option<crate::MachineRef>, Option<bool>, Option<u64>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] held: Option<bool>,
    #[serde(default, with = "crate::serde_util::safe_u64_nonnull")] expected_queue_revision: Option<u64>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.held, r.expected_queue_revision));
closed_frame!(closed_list_queued, (String, String, ThreadId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine));
closed_frame!(closed_create_side_chat, (String, String, ThreadId, Option<crate::MachineRef>, Option<String>, Option<String>, Option<ModelSelection>, Option<Vec<crate::ComposerContextRecord>>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] title: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] prompt: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] model_selection: Option<ModelSelection>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] context_records: Option<Vec<crate::ComposerContextRecord>>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.title, r.prompt, r.model_selection, r.context_records));
closed_frame!(closed_pre_compact_fork, (String, String, ThreadId, Option<crate::MachineRef>, Option<bool>, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] force: Option<bool>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] title: Option<String>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.force, r.title));
closed_frame!(closed_stop_agents, (String, String, ThreadId, Option<crate::MachineRef>, Vec<crate::StopAgentTarget>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(deserialize_with = "crate::stop_agents::targets")] targets: Vec<crate::StopAgentTarget>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.targets));
closed_frame!(closed_set_thread_parent, (String, String, ThreadId, Option<ThreadId>, Option<bool>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: crate::ProjectText,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")] parent_thread_id: Option<crate::ProjectText>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] detach: Option<bool>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (
    r.req_id,
    r.client_request_id,
    ThreadId::from(r.thread_id.as_str()),
    r.parent_thread_id.map(|id| ThreadId::from(id.as_str())),
    r.detach,
    r.machine,
));
closed_frame!(closed_set_thread_project, (String, String, ThreadId, Option<crate::ProjectId>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: crate::ProjectText,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")] project_id: Option<crate::ProjectText>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (
    r.req_id,
    r.client_request_id,
    ThreadId::from(r.thread_id.as_str()),
    r.project_id.map(|id| crate::ProjectId::new(id.as_str())),
    r.machine,
));
closed_frame!(closed_regenerate_thread_title, (String, String, ThreadId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine));
closed_frame!(closed_change_thread_workspace, (String, String, ThreadId, Option<crate::MachineRef>, crate::WorkspaceStrategy, Option<Option<crate::AbsoluteWorktreePath>>, Option<Option<crate::GitRefName>>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>, workspace_strategy: crate::WorkspaceStrategy,
    #[serde(default, deserialize_with = "crate::serde_util::present_nullable")] expected_worktree_path: Option<Option<crate::AbsoluteWorktreePath>>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nullable")] expected_branch: Option<Option<crate::GitRefName>>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.workspace_strategy, r.expected_worktree_path, r.expected_branch));
closed_frame!(closed_handoff_worktree, (String, String, ThreadId, Option<crate::MachineRef>, crate::GitRefName, Option<crate::GitRefName>, Option<bool>, Option<bool>, Option<crate::ContinuationPrompt>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>, branch: crate::GitRefName,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] base_ref: Option<crate::GitRefName>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] start_from_origin: Option<bool>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] run_setup_script: Option<bool>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] continuation_prompt: Option<crate::ContinuationPrompt>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.branch, r.base_ref, r.start_from_origin, r.run_setup_script, r.continuation_prompt));
closed_frame!(closed_offload_thread, (String, String, ThreadId, Option<crate::MachineRef>, String, Option<String>, Option<bool>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(deserialize_with = "client_frame_id")] source_node_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] target_node_id: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] abandon: Option<bool>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.source_node_id, r.target_node_id, r.abandon));
closed_frame!(closed_delete_finished_threads, (String, String, ThreadId, Option<crate::MachineRef>, Option<ThreadId>, Option<Vec<crate::ThreadCleanupTarget>>, Option<bool>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] cursor: Option<ThreadId>,
    #[serde(default, deserialize_with = "crate::thread_cleanup::read_targets")] threads: Option<Vec<crate::ThreadCleanupTarget>>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] include_unsaved: Option<bool>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.cursor, r.threads, r.include_unsaved));
closed_frame!(closed_settle_thread, (String, String, ThreadId, Option<crate::MachineRef>, Option<RunId>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    expected_latest_run_id: Option<RunId>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.expected_latest_run_id));
closed_frame!(closed_unsettle_thread, (String, String, ThreadId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine));
closed_frame!(closed_handoff_take_over, (String, String, ThreadId, crate::ids::RequestId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, request_id: crate::ids::RequestId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.request_id, r.machine));
closed_frame!(closed_snooze_thread, (String, String, ThreadId, Option<crate::MachineRef>, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(deserialize_with = "valid_snooze_timestamp")]
    snoozed_until: String
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.snoozed_until));
closed_frame!(closed_unsnooze_thread, (String, String, ThreadId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine));
closed_frame!(closed_set_auto_settle, (String, String, ThreadId, Option<crate::MachineRef>, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>, enabled: bool
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.enabled));
closed_frame!(closed_create_asset_url, (String, String, ThreadId, Option<crate::MachineRef>, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    attachment_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.attachment_id));
closed_frame!(closed_artifact_list, (String, String, Option<String>, Option<ThreadId>, Option<crate::ArtifactKind>, Option<u32>, Option<String>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] project_id: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] thread_id: Option<ThreadId>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] kind: Option<crate::ArtifactKind>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] limit: Option<u32>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] cursor: Option<String>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.project_id, r.thread_id, r.kind, r.limit, r.cursor, r.machine));
closed_frame!(closed_artifact_get, (String, String, crate::ArtifactId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.machine));
closed_frame!(closed_artifact_read_text, (String, String, crate::ArtifactId, Option<u32>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] version: Option<u32>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.version, r.machine));
closed_frame!(closed_artifact_create, (String, String, String, crate::ArtifactKind, String, Option<String>, Option<ThreadId>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    title: String,
    kind: crate::ArtifactKind,
    text: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] project_id: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] thread_id: Option<ThreadId>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.title, r.kind, r.text, r.project_id, r.thread_id, r.machine));
closed_frame!(closed_artifact_promote, (String, String, ThreadId, String, Option<String>, Option<crate::ArtifactKind>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    path: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] title: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] kind: Option<crate::ArtifactKind>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.path, r.title, r.kind, r.machine));
closed_frame!(closed_artifact_set_pinned, (String, String, crate::ArtifactId, u32, bool, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    version: u32,
    pinned: bool,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.version, r.pinned, r.machine));
closed_frame!(closed_artifact_restore, (String, String, crate::ArtifactId, u32, u32, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    version: u32,
    expected_version: u32,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.version, r.expected_version, r.machine));
closed_frame!(closed_artifact_delete, (String, String, crate::ArtifactId, u32, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    expected_version: u32,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.expected_version, r.machine));
closed_frame!(closed_artifact_rename, (String, String, crate::ArtifactId, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    title: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.title, r.machine));
closed_frame!(closed_artifact_update, (String, String, crate::ArtifactId, u32, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    expected_version: u32,
    text: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.expected_version, r.text, r.machine));
closed_frame!(closed_artifact_set_starred, (String, String, crate::ArtifactId, bool, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    starred: bool,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.starred, r.machine));
closed_frame!(closed_artifact_save_to_workspace, (String, String, crate::ArtifactId, Option<u32>, ThreadId, String, bool, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] version: Option<u32>,
    thread_id: ThreadId,
    path: String,
    #[serde(default)] overwrite: bool,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.version, r.thread_id, r.path, r.overwrite, r.machine));
closed_frame!(closed_artifact_render_open, (String, String, crate::ArtifactId, Option<u32>, crate::ArtifactRenderShell, Option<crate::ArtifactRenderCapabilities>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] version: Option<u32>,
    shell: crate::ArtifactRenderShell,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] capabilities: Option<crate::ArtifactRenderCapabilities>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.version, r.shell, r.capabilities, r.machine));
closed_frame!(closed_create_attachment_upload_url, (String, String, Option<ThreadId>, crate::AttachmentUploadRequest), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] thread_id: Option<ThreadId>,
    attachment: crate::AttachmentUploadRequest
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.attachment));
closed_frame!(closed_delete_attachment_upload, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "client_frame_id")] attachment_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.attachment_id));
closed_frame!(closed_mcp_app_request, (String, String, ThreadId, ItemId, crate::mcp_app::McpAppRequestBody, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, item_id: ItemId,
    request: crate::mcp_app::McpAppRequestBody,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.item_id, r.request, r.machine));

pub(super) type ListRefsFields = (
    String,
    String,
    crate::ProjectText,
    Option<crate::VcsListRefsQuery>,
    Option<u32>,
    Option<bool>,
    Option<crate::VcsRefKind>,
    Option<bool>,
    Option<u32>,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
/// `list_refs` is closed like the frames above, and `limit` must be 1..=200 (v1 git.ts:153-155).
pub(super) fn closed_list_refs<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<ListRefsFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        query: Option<crate::VcsListRefsQuery>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cursor: Option<u32>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_matching_remote_refs: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        ref_kind: Option<crate::VcsRefKind>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        refresh: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        limit: Option<u32>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    if r.limit
        .is_some_and(|limit| !(1..=crate::VCS_LIST_REFS_MAX_LIMIT).contains(&limit))
    {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.query,
        r.cursor,
        r.include_matching_remote_refs,
        r.ref_kind,
        r.refresh,
        r.limit,
        r.thread_id,
        r.machine,
    ))
}

closed_frame!(closed_subscribe_board, (String, crate::BoardId, Option<u64>, Option<crate::BoardEpoch>, bool, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, board_id: crate::BoardId,
    #[serde(default, with = "crate::serde_util::safe_u64_nonnull")] after_seq: Option<u64>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] epoch: Option<crate::BoardEpoch>,
    #[serde(default)] v2: bool,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.board_id, r.after_seq, r.epoch, r.v2, r.machine));
closed_frame!(closed_unsubscribe_board, (String, crate::BoardId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, board_id: crate::BoardId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.board_id, r.machine));
closed_frame!(closed_board_action, (String, String, crate::BoardWsAction, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    action: crate::BoardWsAction,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.action, r.machine));
