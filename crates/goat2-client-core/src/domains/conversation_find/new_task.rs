//! NewTask composer draft, provider/model/effort normalizer & sticky-model fallback.
//!
//! Parity with RN `apps/mobile/src/lib/modelOptions.ts`, iOS `NewTaskDraftViewModel.swift` /
//! `NewTaskDraftStore.swift`, and Android `NewTaskSendGate.kt`.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::awareness::AgentChildKind;

const PERSISTENCE_MODE_OPTION_ID: &str = "persistenceMode";

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NewTaskOptionValue {
    Bool(bool),
    String(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderOptionSelection {
    pub id: String,
    pub value: NewTaskOptionValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTaskOptionDescriptor {
    pub id: String,
    #[serde(default)]
    pub allowed_values: Vec<NewTaskOptionValue>,
    #[serde(default)]
    pub default_value: Option<NewTaskOptionValue>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCapabilitiesInput {
    #[serde(default)]
    pub supports_reasoning_effort: bool,
    #[serde(default)]
    pub supported_efforts: Vec<String>,
    #[serde(default)]
    pub default_effort: Option<String>,
    /// `None` = option descriptors omitted (preserve existing options);
    /// `Some(vec)` = filter/normalize against declared descriptors (`Some(vec![])` strips all).
    #[serde(default)]
    pub option_descriptors: Option<Vec<NewTaskOptionDescriptor>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalogEntryInput {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub sub_provider: Option<String>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub is_legacy: bool,
    #[serde(default)]
    pub is_custom: bool,
    #[serde(default)]
    pub capabilities: Option<ModelCapabilitiesInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTaskProviderInput {
    pub instance_id: String,
    pub driver: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub project_enabled_override: Option<bool>,
    #[serde(default = "default_true")]
    pub installed: bool,
    #[serde(default)]
    pub auth_status: Option<String>,
    #[serde(default)]
    pub availability: Option<String>,
    #[serde(default)]
    pub continuation_group_key: Option<String>,
    #[serde(default)]
    pub hidden_models: Vec<String>,
    #[serde(default)]
    pub model_order: Vec<String>,
    #[serde(default)]
    pub update_required_models: Vec<String>,
    #[serde(default)]
    pub models: Vec<ModelCatalogEntryInput>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedModelSelection {
    pub instance_id: String,
    pub model: String,
    #[serde(default)]
    pub model_label: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub options: Vec<ProviderOptionSelection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedModelOption {
    pub key: String,
    pub label: String,
    pub subtitle: String,
    pub provider_key: String,
    pub provider_label: String,
    pub provider_driver: String,
    pub is_default: bool,
    pub is_legacy: bool,
    pub is_hidden: bool,
    pub is_unavailable: bool,
    pub selection: NormalizedModelSelection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewTaskUnavailableModelReason {
    DisabledForProject,
    AntigravityUnavailable,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTaskProjectModelContext {
    #[serde(default)]
    pub providers: Vec<NewTaskProviderInput>,
    #[serde(default)]
    pub locked_provider_instance_id: Option<String>,
    #[serde(default)]
    pub include_hidden: bool,
    #[serde(default)]
    pub draft_selection: Option<NormalizedModelSelection>,
    #[serde(default)]
    pub project_default_selection: Option<NormalizedModelSelection>,
    #[serde(default)]
    pub sticky_selection: Option<NormalizedModelSelection>,
    #[serde(default)]
    pub catalog_loaded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewTaskWorkspaceMode {
    Local,
    Worktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTaskPendingSubmission {
    pub thread_id: String,
    pub command_id: String,
    pub message_id: String,
    pub revision: i32,
    #[serde(default)]
    pub submitted_text: Option<String>,
    #[serde(default)]
    pub submitted_attachment_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTaskDraftNormalizeInput {
    pub draft_id: String,
    pub text: String,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    pub revision: i32,
    #[serde(default)]
    pub pending_submission: Option<NewTaskPendingSubmission>,
    pub model_context: NewTaskProjectModelContext,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTaskDraftNormalized {
    pub draft_id: String,
    pub trimmed_text: String,
    pub has_content: bool,
    pub submission_unchanged: bool,
    pub options: Vec<NormalizedModelOption>,
    pub effective_selection: Option<NormalizedModelSelection>,
    pub unavailable_reason: Option<NewTaskUnavailableModelReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTaskSendGateInput {
    /// What the draft starts: a thread of its own, a subagent or a launched subthread.
    #[serde(default)]
    pub child_kind: AgentChildKind,
    #[serde(default)]
    pub fleet_machine_label: Option<String>,
    /// False when the fleet reports the machine as not selectable. Absent means not known.
    #[serde(default)]
    pub fleet_machine_selectable: Option<bool>,
    pub draft_id: String,
    pub has_project: bool,
    pub text: String,
    pub attachment_count: i32,
    pub failed_attachment_count: i32,
    pub pending_fleet_attachment_count: i32,
    pub is_fleet_draft: bool,
    pub is_clone_blocking: bool,
    pub is_submitting: bool,
    pub is_voice_recording: bool,
    pub is_checking_out: bool,
    pub hydration_failed: bool,
    pub is_environment_connected: bool,
    pub can_operate: bool,
    pub workspace_mode: NewTaskWorkspaceMode,
    pub branch: Option<String>,
    pub is_git_repository: bool,
    pub has_effective_selection: bool,
    pub unavailable_reason: Option<NewTaskUnavailableModelReason>,
}

/// Stable code beside `block_reason`, so clients localize without matching English text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewTaskSendBlockCode {
    CloneInProgress,
    Submitting,
    BranchRequired,
    FleetOffline,
    AttachmentFailed,
    AttachmentUploading,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTaskSendGate {
    pub allowed: bool,
    pub block_reason: Option<String>,
    pub block_code: Option<NewTaskSendBlockCode>,
    pub child_kind: AgentChildKind,
}

/// Canonical display label for a provider instance (`apps/mobile/src/lib/modelOptions.ts:74-86`).
pub fn provider_display_label(
    driver: &str,
    display_name: Option<&str>,
    instance_id: &str,
) -> String {
    if let Some(name) = display_name.map(str::trim).filter(|s| !s.is_empty()) {
        return name.to_owned();
    }
    match driver {
        "codex" => "Codex".into(),
        "claudeAgent" => "Claude".into(),
        "pi" => "Pi".into(),
        "omo" => "OmO".into(),
        "mhc" => "mhc".into(),
        _ => instance_id.to_owned(),
    }
}

/// Strips `persistenceMode` from inherited selections (`withoutPersistence`).
pub fn strip_persistence_option(selection: &NormalizedModelSelection) -> NormalizedModelSelection {
    let mut cloned = selection.clone();
    cloned
        .options
        .retain(|opt| opt.id != PERSISTENCE_MODE_OPTION_ID);
    cloned
}

fn is_provider_enabled_for_project(provider: &NewTaskProviderInput) -> bool {
    match provider.project_enabled_override {
        Some(override_val) => override_val,
        None => provider.enabled,
    }
}

fn is_provider_selectable(provider: &NewTaskProviderInput) -> bool {
    is_provider_enabled_for_project(provider)
        && provider.installed
        && provider.auth_status.as_deref() != Some("unauthenticated")
        && !(provider.driver == "antigravity"
            && provider.availability.as_deref() == Some("unavailable"))
}

fn matches_locked_provider(
    provider: &NewTaskProviderInput,
    locked_id: Option<&str>,
    locked_provider: Option<&NewTaskProviderInput>,
) -> bool {
    let Some(target_id) = locked_id else {
        return true;
    };
    if provider.instance_id == target_id {
        return true;
    }
    let Some(locked) = locked_provider else {
        return false;
    };
    if provider.driver != locked.driver {
        return false;
    }
    if let Some(group_key) = locked.continuation_group_key.as_deref() {
        return provider.continuation_group_key.as_deref() == Some(group_key);
    }
    provider.driver != "antigravity"
}

fn normalize_effort_and_options(
    selection: &NormalizedModelSelection,
    model_name: Option<&str>,
    caps: Option<&ModelCapabilitiesInput>,
) -> NormalizedModelSelection {
    let mut normalized = selection.clone();
    if normalized
        .model_label
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .is_empty()
    {
        normalized.model_label = model_name
            .map(str::to_owned)
            .or_else(|| Some(selection.model.clone()));
    }

    let Some(capabilities) = caps else {
        return normalized;
    };

    if !capabilities.supports_reasoning_effort {
        normalized.effort = None;
    } else if !capabilities.supported_efforts.is_empty() {
        let valid = normalized
            .effort
            .as_deref()
            .filter(|e| capabilities.supported_efforts.iter().any(|s| s == e))
            .map(str::to_owned);
        normalized.effort = valid
            .or_else(|| {
                capabilities
                    .default_effort
                    .as_deref()
                    .filter(|e| capabilities.supported_efforts.iter().any(|s| s == e))
                    .map(str::to_owned)
            })
            .or_else(|| {
                capabilities
                    .supported_efforts
                    .iter()
                    .find(|s| s.as_str() == "medium")
                    .cloned()
            })
            .or_else(|| capabilities.supported_efforts.first().cloned());
    } else if normalized.effort.is_none() {
        normalized.effort = capabilities.default_effort.clone();
    }

    if let Some(descriptors) = &capabilities.option_descriptors {
        let mut by_id: HashMap<&str, &NewTaskOptionValue> = HashMap::new();
        for opt in &normalized.options {
            by_id.insert(opt.id.as_str(), &opt.value);
        }
        let mut filtered = Vec::new();
        for desc in descriptors {
            if let Some(&val) = by_id.get(desc.id.as_str()) {
                let allowed = desc.allowed_values.is_empty() || desc.allowed_values.contains(val);
                if allowed {
                    filtered.push(ProviderOptionSelection {
                        id: desc.id.clone(),
                        value: val.clone(),
                    });
                } else if let Some(def) = &desc.default_value {
                    filtered.push(ProviderOptionSelection {
                        id: desc.id.clone(),
                        value: def.clone(),
                    });
                }
            }
        }
        normalized.options = filtered;
    }

    normalized
}

/// Builds deterministically ordered, normalized provider/model options for NewTask.
pub fn build_normalized_model_options(
    ctx: &NewTaskProjectModelContext,
) -> Vec<NormalizedModelOption> {
    let locked_id = ctx.locked_provider_instance_id.as_deref();
    let locked_provider =
        locked_id.and_then(|id| ctx.providers.iter().find(|p| p.instance_id == id));

    let mut options: Vec<NormalizedModelOption> = Vec::new();
    let mut index_by_key: HashMap<String, usize> = HashMap::new();

    for provider in &ctx.providers {
        if !matches_locked_provider(provider, locked_id, locked_provider)
            || !is_provider_selectable(provider)
        {
            continue;
        }
        let hidden: HashSet<&str> = provider.hidden_models.iter().map(String::as_str).collect();
        let order: HashMap<&str, usize> = provider
            .model_order
            .iter()
            .enumerate()
            .map(|(idx, slug)| (slug.as_str(), idx))
            .collect();
        let update_required: HashSet<&str> = provider
            .update_required_models
            .iter()
            .map(String::as_str)
            .collect();

        let mut visible: Vec<(usize, &ModelCatalogEntryInput)> = provider
            .models
            .iter()
            .enumerate()
            .filter(|(_, m)| ctx.include_hidden || m.is_custom || !hidden.contains(m.slug.as_str()))
            .collect();

        if !order.is_empty() {
            visible.sort_by_key(|(orig_idx, m)| {
                (
                    order.get(m.slug.as_str()).copied().unwrap_or(usize::MAX),
                    *orig_idx,
                )
            });
        }

        let provider_label = provider_display_label(
            &provider.driver,
            provider.display_name.as_deref(),
            &provider.instance_id,
        );

        for (_, model) in visible {
            let key = format!("{}:{}", provider.instance_id, model.slug);
            let base_selection = NormalizedModelSelection {
                instance_id: provider.instance_id.clone(),
                model: model.slug.clone(),
                model_label: Some(model.name.clone()),
                effort: None,
                options: Vec::new(),
            };
            let normalized_sel = normalize_effort_and_options(
                &base_selection,
                Some(&model.name),
                model.capabilities.as_ref(),
            );
            let opt = NormalizedModelOption {
                key: key.clone(),
                label: model.name.clone(),
                subtitle: model.sub_provider.clone().unwrap_or_default(),
                provider_key: provider.instance_id.clone(),
                provider_label: provider_label.clone(),
                provider_driver: provider.driver.clone(),
                is_default: model.is_default,
                is_legacy: model.is_legacy,
                is_hidden: !model.is_custom && hidden.contains(model.slug.as_str()),
                is_unavailable: update_required.contains(model.slug.as_str()),
                selection: normalized_sel,
            };
            if let Some(&pos) = index_by_key.get(&key) {
                options[pos] = opt;
            } else {
                index_by_key.insert(key, options.len());
                options.push(opt);
            }
        }
    }

    options
}

fn is_antigravity_selection(
    ctx: &NewTaskProjectModelContext,
    selection: &NormalizedModelSelection,
) -> bool {
    if let Some(p) = ctx
        .providers
        .iter()
        .find(|p| p.instance_id == selection.instance_id)
    {
        return p.driver == "antigravity";
    }
    selection
        .instance_id
        .to_ascii_lowercase()
        .contains("antigravity")
        || selection.model.to_ascii_lowercase().contains("antigravity")
        || selection
            .model_label
            .as_deref()
            .is_some_and(|l| l.to_ascii_lowercase().contains("antigravity"))
}

fn evaluate_unavailable_reason(
    ctx: &NewTaskProjectModelContext,
    selection: &NormalizedModelSelection,
) -> Option<NewTaskUnavailableModelReason> {
    if !ctx.catalog_loaded {
        return None;
    }
    let provider = ctx
        .providers
        .iter()
        .find(|p| p.instance_id == selection.instance_id);
    if let Some(p) = provider {
        if !is_provider_enabled_for_project(p) {
            return Some(NewTaskUnavailableModelReason::DisabledForProject);
        }
        if p.driver == "antigravity"
            && (!p.installed
                || p.auth_status.as_deref() == Some("unauthenticated")
                || p.availability.as_deref() == Some("unavailable")
                || !p.models.iter().any(|m| m.slug == selection.model))
        {
            return Some(NewTaskUnavailableModelReason::AntigravityUnavailable);
        }
        if !p.installed
            || p.auth_status.as_deref() == Some("unauthenticated")
            || p.update_required_models
                .iter()
                .any(|u| u == &selection.model)
            || !p.models.iter().any(|m| m.slug == selection.model)
        {
            return Some(NewTaskUnavailableModelReason::DisabledForProject);
        }
        return None;
    }
    if is_antigravity_selection(ctx, selection) {
        return Some(NewTaskUnavailableModelReason::AntigravityUnavailable);
    }
    Some(NewTaskUnavailableModelReason::DisabledForProject)
}

fn find_catalog_entry<'a>(
    ctx: &'a NewTaskProjectModelContext,
    selection: &NormalizedModelSelection,
) -> Option<(&'a NewTaskProviderInput, &'a ModelCatalogEntryInput)> {
    let provider = ctx
        .providers
        .iter()
        .find(|p| p.instance_id == selection.instance_id)?;
    let model = provider.models.iter().find(|m| m.slug == selection.model)?;
    Some((provider, model))
}

fn is_selectable_draft(
    ctx: &NewTaskProjectModelContext,
    selection: &NormalizedModelSelection,
) -> bool {
    if !ctx.catalog_loaded {
        return true;
    }
    if is_antigravity_selection(ctx, selection) {
        return true;
    }
    let Some(provider) = ctx
        .providers
        .iter()
        .find(|p| p.instance_id == selection.instance_id)
    else {
        return false;
    };
    if !is_provider_enabled_for_project(provider) {
        // Retain disabled-for-project draft so UI surfaces `DisabledForProject` and blocks send.
        return true;
    }
    provider.installed
        && provider.auth_status.as_deref() != Some("unauthenticated")
        && provider.models.iter().any(|m| m.slug == selection.model)
        && !provider
            .update_required_models
            .iter()
            .any(|u| u == &selection.model)
}

fn is_selectable_inherited(
    ctx: &NewTaskProjectModelContext,
    selection: &NormalizedModelSelection,
) -> bool {
    if !ctx.catalog_loaded {
        return true;
    }
    // Parity with RN `modelOptions.ts:224-226`: keep Antigravity selections unless disabled for
    // the project so UI surfaces `AntigravityUnavailable` rather than silently switching providers.
    if is_antigravity_selection(ctx, selection) {
        if let Some(provider) = ctx
            .providers
            .iter()
            .find(|p| p.instance_id == selection.instance_id)
        {
            return is_provider_enabled_for_project(provider);
        }
        return true;
    }
    let Some((provider, model)) = find_catalog_entry(ctx, selection) else {
        return false;
    };
    if !is_provider_selectable(provider) {
        return false;
    }
    if model.is_legacy {
        return false;
    }
    if !model.is_custom && provider.hidden_models.iter().any(|h| h == &model.slug) {
        return false;
    }
    !provider
        .update_required_models
        .iter()
        .any(|u| u == &model.slug)
}

/// Resolves the effective model selection with deterministic precedence:
/// `explicit draft -> project default (stripped) -> sticky (stripped) -> catalog default -> first`.
pub fn resolve_new_task_selection(
    ctx: &NewTaskProjectModelContext,
) -> (
    Option<NormalizedModelSelection>,
    Option<NewTaskUnavailableModelReason>,
) {
    let normalize_against_catalog = |sel: &NormalizedModelSelection| -> NormalizedModelSelection {
        match find_catalog_entry(ctx, sel) {
            Some((_, model)) => {
                normalize_effort_and_options(sel, Some(&model.name), model.capabilities.as_ref())
            }
            None => sel.clone(),
        }
    };

    if let Some(draft) = &ctx.draft_selection
        && is_selectable_draft(ctx, draft)
    {
        let resolved = normalize_against_catalog(draft);
        let unavailable = evaluate_unavailable_reason(ctx, &resolved);
        return (Some(resolved), unavailable);
    }

    if let Some(project_default) = &ctx.project_default_selection {
        let stripped = strip_persistence_option(project_default);
        if is_selectable_inherited(ctx, &stripped) {
            let resolved = normalize_against_catalog(&stripped);
            let unavailable = evaluate_unavailable_reason(ctx, &resolved);
            return (Some(resolved), unavailable);
        }
    }

    if let Some(sticky) = &ctx.sticky_selection {
        let stripped = strip_persistence_option(sticky);
        if is_selectable_inherited(ctx, &stripped) {
            let resolved = normalize_against_catalog(&stripped);
            let unavailable = evaluate_unavailable_reason(ctx, &resolved);
            return (Some(resolved), unavailable);
        }
    }

    let options = build_normalized_model_options(ctx);
    let picked = options
        .iter()
        .find(|opt| opt.is_default && !opt.is_unavailable && !opt.is_legacy)
        .or_else(|| options.iter().find(|opt| !opt.is_unavailable))
        .map(|opt| strip_persistence_option(&opt.selection));

    (picked, None)
}

/// Normalizes a complete NewTask draft record (text, submission-unchanged flag, options, selection).
pub fn normalize_new_task_draft(input: &NewTaskDraftNormalizeInput) -> NewTaskDraftNormalized {
    let trimmed_text = input.text.trim().to_owned();
    let has_content = !trimmed_text.is_empty() || !input.attachment_ids.is_empty();
    let submission_unchanged = match &input.pending_submission {
        None => false,
        Some(pending) => match &pending.submitted_text {
            Some(submitted_text) => {
                input.text == *submitted_text
                    && input.attachment_ids
                        == pending
                            .submitted_attachment_ids
                            .as_deref()
                            .unwrap_or_default()
            }
            None => input.revision == pending.revision,
        },
    };
    let options = build_normalized_model_options(&input.model_context);
    let (effective_selection, unavailable_reason) =
        resolve_new_task_selection(&input.model_context);

    NewTaskDraftNormalized {
        draft_id: input.draft_id.clone(),
        trimmed_text,
        has_content,
        submission_unchanged,
        options,
        effective_selection,
        unavailable_reason,
    }
}

/// Evaluates the NewTask composer send gate and visible block reason (`NewTaskDraftViewModel.swift`
/// + `NewTaskSendGate.kt`).
pub fn resolve_new_task_send_gate(input: &NewTaskSendGateInput) -> NewTaskSendGate {
    use NewTaskSendBlockCode as Code;
    let noun = input.child_kind.noun();
    let branch_missing = input
        .branch
        .as_deref()
        .map(str::trim)
        .is_none_or(str::is_empty);
    // A fleet draft starts on its machine at once and is never queued on this device.
    let fleet_offline = input.is_fleet_draft
        && (!input.is_environment_connected || input.fleet_machine_selectable == Some(false));

    let block = if input.is_clone_blocking {
        Some((
            Code::CloneInProgress,
            "Wait for the project clone to finish.".to_owned(),
        ))
    } else if input.is_submitting {
        Some((Code::Submitting, format!("Starting the {noun}…")))
    } else if input.workspace_mode == NewTaskWorkspaceMode::Worktree
        && (branch_missing || !input.is_git_repository)
    {
        Some((
            Code::BranchRequired,
            "Choose a base branch before creating a worktree.".to_owned(),
        ))
    } else if fleet_offline {
        let machine = input
            .fleet_machine_label
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .unwrap_or("this machine");
        Some((
            Code::FleetOffline,
            format!("Reconnect to start a {noun} on {machine}."),
        ))
    } else if input.attachment_count > 0 && input.failed_attachment_count > 0 {
        Some((
            Code::AttachmentFailed,
            "Retry or remove the failed attachment".to_owned(),
        ))
    } else if input.attachment_count > 0
        && input.is_fleet_draft
        && input.pending_fleet_attachment_count > 0
    {
        Some((
            Code::AttachmentUploading,
            "Uploading attachments…".to_owned(),
        ))
    } else {
        None
    };

    let interaction_locked = input.is_submitting
        || input.is_voice_recording
        || input.is_checking_out
        || input.hydration_failed;
    let has_content = !input.text.trim().is_empty() || input.attachment_count > 0;
    let may_operate = !input.is_environment_connected || input.can_operate;
    let model_available = !input.is_environment_connected || input.unavailable_reason.is_none();

    let allowed = !input.draft_id.trim().is_empty()
        && input.has_project
        && !input.is_clone_blocking
        && !interaction_locked
        && may_operate
        && block.is_none()
        && input.has_effective_selection
        && has_content
        && model_available;

    let (block_code, block_reason) = block.unzip();
    NewTaskSendGate {
        allowed,
        block_reason,
        block_code,
        child_kind: input.child_kind,
    }
}
