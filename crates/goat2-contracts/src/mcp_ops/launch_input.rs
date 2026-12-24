//! MCP `thread.launch` input and its closed wire decoder.
use super::*;

/// Launch a top-level thread. A caller is woken on run end by default; notifyOnCompletion=false
/// opts out. Workspace is bound before the agent starts. v1 agentSurface/entries/thread.ts:606-684.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadLaunchMcpInput {
    pub title: LaunchTitle,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<LaunchReference>", length(max = 4))]
    pub references: Option<Vec<LaunchReference>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub project_id: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub scratch: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub generate_title: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional, as = "Option<crate::project_ops::ClosedModelSelection>")]
    #[schemars(with = "crate::project_ops::ClosedModelSelection")]
    pub model_selection: Option<crate::ModelSelection>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchMemoryCeiling")]
    pub memory_grant_ceiling: Option<LaunchMemoryCeiling>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchPermissionProfile")]
    pub permission_profile_ceiling: Option<LaunchPermissionProfile>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchGoatclawRole")]
    pub goatclaw_role: Option<LaunchGoatclawRole>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::RuntimeModeKnown")]
    pub runtime_mode: Option<crate::RuntimeModeKnown>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchInteractionMode")]
    pub interaction_mode: Option<LaunchInteractionMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::WorkspaceStrategy")]
    pub workspace_strategy: Option<crate::WorkspaceStrategy>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String", length(max = 120000))]
    pub message: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<LaunchAttachment>", length(max = 8))]
    pub attachments: Option<Vec<LaunchAttachment>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub standing_instructions: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub notify_on_completion: Option<bool>,
    /// False makes an independent thread: no parent, no launchedBy and no completion wake.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub linked: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub notify_webhook: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchNotifyTarget")]
    pub notify_target: Option<LaunchNotifyTarget>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchLineage")]
    pub launched_by: Option<LaunchLineage>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchReportBinding")]
    pub report: Option<LaunchReportBinding>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchNotes")]
    pub provider_notes: Option<LaunchNotes>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "LaunchPlacement")]
    pub placement: Option<LaunchPlacement>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "KeyedClientRequestId")]
    pub client_request_id: Option<KeyedClientRequestId>,
    /// What this work is for ([crate::BotWorkKind]); only a bot's thread (its session thread, or
    /// a thread that carries a kind) may set it. The host records it on the new thread's card as `botWorkKind`. Absent: the
    /// host records GOAT 1's rule for a bot (a worktree outside Scratch is coding, anything else
    /// general) and nothing for other callers. Null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::BotWorkKindKnown")]
    pub bot_work_kind: Option<crate::BotWorkKindKnown>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadLaunchRaw {
    title: LaunchTitle,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    references: Option<Vec<LaunchReference>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    project_id: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    scratch: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    generate_title: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_optional_launch_model"
    )]
    model_selection: Option<crate::ModelSelection>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    memory_grant_ceiling: Option<LaunchMemoryCeiling>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    permission_profile_ceiling: Option<LaunchPermissionProfile>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    goatclaw_role: Option<LaunchGoatclawRole>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    runtime_mode: Option<crate::RuntimeModeKnown>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    interaction_mode: Option<LaunchInteractionMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    workspace_strategy: Option<crate::WorkspaceStrategy>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    message: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    attachments: Option<Vec<LaunchAttachment>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    standing_instructions: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    notify_on_completion: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    linked: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    notify_webhook: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    notify_target: Option<LaunchNotifyTarget>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    launched_by: Option<LaunchLineage>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    report: Option<LaunchReportBinding>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    provider_notes: Option<LaunchNotes>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    placement: Option<LaunchPlacement>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    client_request_id: Option<KeyedClientRequestId>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    bot_work_kind: Option<crate::BotWorkKindKnown>,
}
impl ThreadLaunchRaw {
    fn valid(&self) -> bool {
        let bounded_model = self
            .model_selection
            .as_ref()
            .is_none_or(|m| checked_launch_model(m).is_some());
        let bounded_workspace = self.workspace_strategy.as_ref().is_none_or(|w| {
            w.repo_source_url().is_ok()
                && serde_json::to_value(w)
                    .ok()
                    .and_then(|v| serde_json::from_value::<crate::WorkspaceStrategy>(v).ok())
                    .is_some()
        });
        let references_ok = self.references.as_ref().is_none_or(|refs| {
            refs.len() <= 4
                && refs.iter().all(|r| {
                    (1..=8).contains(&r.files.len())
                        && r.repository_key
                            .as_str()
                            .split('/')
                            .all(|p| !p.is_empty() && p != "." && p != "..")
                        && r.files.iter().all(|path| {
                            !path.as_str().contains(['\\', ':'])
                                && path.as_str().chars().all(|c| c >= ' ' && c != '\u{7f}')
                                && path.as_str().split('/').all(|part| {
                                    !part.is_empty()
                                        && part != "."
                                        && part != ".."
                                        && !part.eq_ignore_ascii_case(".git")
                                })
                        })
                })
        });
        let attachments_ok = self.attachments.as_ref().is_none_or(|a| {
            a.len() <= 8
                && a.iter().all(|a| match a {
                    LaunchAttachment::Image {
                        mime_type,
                        size_bytes,
                        ..
                    } => {
                        mime_type
                            .as_str()
                            .to_ascii_lowercase()
                            .starts_with("image/")
                            && *size_bytes <= 10 * 1024 * 1024
                    }
                    LaunchAttachment::File { size_bytes, .. } => {
                        (1..=50 * 1024 * 1024).contains(size_bytes)
                    }
                })
        });
        let profile_ok = self.permission_profile_ceiling.as_ref().is_none_or(|p| {
            p.max_lanes.0 <= crate::limits::MAX_SAFE_WIRE_INTEGER
                && p.max_turns
                    .as_ref()
                    .is_none_or(|n| n.0 > 0 && n.0 <= crate::limits::MAX_SAFE_WIRE_INTEGER)
                && p.max_wall_clock_ms
                    .as_ref()
                    .is_none_or(|n| n.0 > 0 && n.0 <= crate::limits::MAX_SAFE_WIRE_INTEGER)
        });
        bounded_model
            && bounded_workspace
            && references_ok
            && attachments_ok
            && profile_ok
            && self.message.as_ref().is_none_or(|m| utf16_len(m) <= 120000)
            && self
                .placement
                .as_ref()
                .is_none_or(|p| p.attempt <= i32::MAX as u32)
    }
}
impl<'de> Deserialize<'de> for ThreadLaunchMcpInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut r = ThreadLaunchRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid thread launch input"))?;
        if !r.valid() {
            return Err(de::Error::custom("invalid thread launch input"));
        }
        r.model_selection = r.model_selection.as_ref().and_then(checked_launch_model);
        Ok(Self {
            title: r.title,
            references: r.references,
            project_id: r.project_id,
            scratch: r.scratch,
            generate_title: r.generate_title,
            model_selection: r.model_selection,
            memory_grant_ceiling: r.memory_grant_ceiling,
            permission_profile_ceiling: r.permission_profile_ceiling,
            goatclaw_role: r.goatclaw_role,
            runtime_mode: r.runtime_mode,
            interaction_mode: r.interaction_mode,
            workspace_strategy: r.workspace_strategy,
            message: r.message,
            attachments: r.attachments,
            standing_instructions: r.standing_instructions,
            notify_on_completion: r.notify_on_completion,
            linked: r.linked,
            notify_webhook: r.notify_webhook,
            notify_target: r.notify_target,
            launched_by: r.launched_by,
            report: r.report,
            provider_notes: r.provider_notes,
            placement: r.placement,
            client_request_id: r.client_request_id,
            bot_work_kind: r.bot_work_kind,
        })
    }
}
impl Serialize for ThreadLaunchMcpInput {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut r = ThreadLaunchRaw {
            title: self.title.clone(),
            references: self.references.clone(),
            project_id: self.project_id.clone(),
            scratch: self.scratch,
            generate_title: self.generate_title,
            model_selection: self.model_selection.clone(),
            memory_grant_ceiling: self.memory_grant_ceiling,
            permission_profile_ceiling: self.permission_profile_ceiling.clone(),
            goatclaw_role: self.goatclaw_role,
            runtime_mode: self.runtime_mode,
            interaction_mode: self.interaction_mode,
            workspace_strategy: self.workspace_strategy.clone(),
            message: self.message.clone(),
            attachments: self.attachments.clone(),
            standing_instructions: self.standing_instructions,
            notify_on_completion: self.notify_on_completion,
            linked: self.linked,
            notify_webhook: self.notify_webhook,
            notify_target: self.notify_target.clone(),
            launched_by: self.launched_by.clone(),
            report: self.report.clone(),
            provider_notes: self.provider_notes.clone(),
            placement: self.placement.clone(),
            client_request_id: self.client_request_id.clone(),
            bot_work_kind: self.bot_work_kind,
        };
        if !r.valid() {
            return Err(serde::ser::Error::custom("invalid thread launch input"));
        }
        r.model_selection = r.model_selection.as_ref().and_then(checked_launch_model);
        r.serialize(s)
    }
}
