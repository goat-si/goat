//! Child model/provider selection, thread list ordering, pagination, and read line capping.

use goat2_contracts::{StartMode, ThreadCard};

use super::helpers::err;
use crate::api::{ErrorCode, SurfaceResult, ThreadStartMcpInput};
use crate::core::Host;

pub(super) fn card_matches_statuses(card: &ThreadCard, busy: bool, wanted: &[String]) -> bool {
    let card_status = serde_json::to_value(&card.status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let outcome = card.latest_run_outcome.as_ref().and_then(|o| {
        serde_json::to_value(o)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
    });
    wanted.iter().any(|filter| match filter.as_str() {
        "running" | "busy" => busy || card_status == "running",
        "idle" => !busy && card_status == "idle",
        "needs_you" | "needsyou" => card.needs_you.is_some() || card_status == "needs_you",
        "completed" => !busy && outcome.as_deref() == Some("completed"),
        "failed" => card_status == "failed" || (!busy && outcome.as_deref() == Some("failed")),
        "cancelled" | "interrupted" => {
            !busy
                && matches!(
                    outcome.as_deref(),
                    Some("interrupted" | "stopped_by_person")
                )
        }
        other => card_status == other || outcome.as_deref() == Some(other),
    })
}

/// The child's provider, model and options (v1 OrchestratorMcpService.resolveTarget,
/// OrchestratorMcpService.ts:796-923, ProviderConstraints.ts:9-34, ModelSelectionValidation.ts,
/// antigravityDelegatedModel.ts and modelOptionOverrides.ts @ 916b5ccc1b2).
/// Without `target.providerInstanceId` the child inherits this thread's instance, and a model
/// another provider lists is refused (G9c: it would run under the wrong driver). With one, the
/// child runs there, and an unknown one is `provider_unavailable`. Named or inherited, an
/// instance that cannot run (turned off, not installed, in error, signed out) is refused as
/// `provider_unavailable`. The model defaults to this thread's
/// on the same instance, else the instance's first listed model; one the instance's list does not
/// hold (slug or alias) is `model_unavailable` (an instance with no list yet takes any id). An
/// Antigravity `<family>-<thinking>` id becomes the family model with that thinking option.
/// Options inherit only on the same instance and model; each requested id replaces its
/// inherited value, others stay, an empty list clears them; options the model's descriptors do
/// not allow are refused as `invalid_request`.
#[allow(clippy::result_large_err)]
pub(super) fn child_selection(
    host: &Host,
    parent: &goat2_contracts::ThreadCard,
    args: &ThreadStartMcpInput,
) -> Result<goat2_contracts::ModelSelection, Box<SurfaceResult>> {
    use goat2_contracts::{
        ProviderOptionDescriptor, ProviderOptionSelection, ProviderOptionSelectionValue,
    };
    let invalid =
        |message: String| Box::new(err(ErrorCode::InvalidRequest, "invalid_params", message));
    let unavailable = |reason: &str, message: String| {
        Box::new(SurfaceResult::err(
            ErrorCode::Unavailable,
            reason,
            message,
            false,
        ))
    };
    let target = args
        .target
        .clone()
        .unwrap_or_else(crate::api::thread_start_target);
    if args.model.is_some() && target.model.is_some() {
        return Err(invalid(
            "Name the model once: target.model (model is its older spelling).".into(),
        ));
    }
    let requested_model = target.model.clone().or_else(|| args.model.clone());
    // v1 TrimmedNonEmptyString (orchestratorMcp.ts:153).
    if requested_model
        .as_deref()
        .is_some_and(|m| m.trim().is_empty())
    {
        return Err(invalid("target.model is empty.".into()));
    }
    let requested_options = target.options.as_ref().map(|o| match o {
        goat2_contracts::ThreadStartMcpOptions::List(list) => list.clone(),
        goat2_contracts::ThreadStartMcpOptions::Map(map) => map
            .iter()
            .map(|(id, value)| ProviderOptionSelection {
                id: id.clone(),
                value: value.clone(),
            })
            .collect(),
    });
    let inherited = &parent.engine.model_selection;
    let own = parent.engine.provider_instance_id.to_string();
    let explicit = target.provider_instance_id.is_some();
    let wanted = target
        .provider_instance_id
        .clone()
        .unwrap_or_else(|| own.clone());
    if !explicit
        && let Some(model) = &requested_model
        && let Some(other) = host.inner.providers.model_elsewhere(&own, model)
    {
        let (own, theirs) = crate::core::commands::provider_names(host, &own, &other);
        return Err(Box::new(err(
            ErrorCode::InvalidRequest,
            "model_provider",
            format!(
                "This thread runs on {own}, and {model} is a {theirs} model. Omit model to give the child this thread's model, or name its provider with target.providerInstanceId."
            ),
        )));
    }
    let entry = host.inner.providers.current().and_then(|list| {
        list.into_iter()
            .find(|e| e.instance_id.to_string() == wanted)
    });
    // v1 checks the instance's constraints whether named or inherited (:842-869). An inherited
    // instance without a saved record is a built-in one, so only a named one must exist.
    let instance = host.inner.providers.instance(&wanted);
    if explicit && instance.is_none() {
        return Err(unavailable(
            "provider_unavailable",
            format!("Provider instance {wanted} is not registered."),
        ));
    }
    {
        let mut constraints = Vec::new();
        if instance.as_ref().is_some_and(|i| !i.enabled)
            || entry.as_ref().is_some_and(|e| !e.enabled)
        {
            constraints.push("Provider instance is disabled.".to_owned());
        } else if let Some(entry) = &entry {
            if !entry.probe.installed {
                constraints.push("Provider executable is not installed.".to_owned());
            }
            if matches!(
                entry.probe.status,
                goat2_contracts::ServerProviderState::Error
                    | goat2_contracts::ServerProviderState::Disabled
            ) {
                constraints.push(entry.probe.message.clone().unwrap_or_else(|| {
                    format!(
                        "Provider status is {}.",
                        serde_json::to_value(entry.probe.status)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_owned))
                            .unwrap_or_default()
                    )
                }));
            }
            if entry.probe.auth.status == goat2_contracts::ServerProviderAuthStatus::Unauthenticated
            {
                constraints.push("Provider is not authenticated.".to_owned());
            }
        }
        if !constraints.is_empty() {
            return Err(unavailable(
                "provider_unavailable",
                format!(
                    "Provider {wanted} cannot run a child task: {}",
                    constraints.join(" ")
                ),
            ));
        }
    }
    let models: &[goat2_contracts::ServerProviderModel] =
        entry.as_ref().map_or(&[], |e| e.probe.models.as_slice());
    let advertised = |model: &str| {
        models.iter().find(|m| m.slug == model).or_else(|| {
            models.iter().find(|m| {
                m.aliases
                    .as_ref()
                    .is_some_and(|a| a.iter().any(|alias| alias.eq_ignore_ascii_case(model)))
            })
        })
    };
    let descriptors = |model: &str| {
        advertised(model)
            .and_then(|m| m.capabilities.as_ref())
            .and_then(|c| c.option_descriptors.clone())
    };
    // v1 antigravityDelegatedModel: "<family>-<thinking>" on Antigravity is the family model with
    // its reasoning option set.
    let mut thinking: Option<ProviderOptionSelection> = None;
    let mut model = requested_model.clone();
    if let (Some(name), Some(entry)) = (&requested_model, &entry)
        && entry.driver == "antigravity"
        && advertised(name).is_none()
        && let Some((family, value)) = name.rsplit_once('-')
        && let Some(id) = descriptors(family).and_then(|d| {
            d.into_iter().find_map(|d| match d {
                ProviderOptionDescriptor::Select {
                    id, options, role, ..
                } if role == Some(goat2_contracts::ProviderOptionRole::Reasoning)
                    && options.iter().any(|c| c.id == value) =>
                {
                    Some(id)
                }
                _ => None,
            })
        })
    {
        thinking = Some(ProviderOptionSelection {
            id,
            value: ProviderOptionSelectionValue::Text(value.to_owned()),
        });
        model = Some(family.to_owned());
    }
    let same = wanted == own;
    let model = match model {
        Some(model) => {
            // v1 refuses a model the instance's list lacks, named or inherited (:888-897).
            if !models.is_empty() && advertised(&model).is_none() {
                return Err(unavailable(
                    "model_unavailable",
                    format!(
                        "Model {} is not advertised by provider {wanted}.",
                        requested_model.as_deref().unwrap_or(&model)
                    ),
                ));
            }
            model
        }
        None if same => inherited.model.clone(),
        None => match models.first() {
            Some(first) => first.slug.clone(),
            None => {
                return Err(unavailable(
                    "model_unavailable",
                    format!("Provider {wanted} has no model available for inheritance."),
                ));
            }
        },
    };
    let model_descriptors = descriptors(&model);
    if let Some(requested) = &requested_options {
        let mut problems = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for selection in requested {
            if !seen.insert(selection.id.clone()) {
                problems.push(format!(
                    "Option {} was specified more than once.",
                    selection.id
                ));
                continue;
            }
            let Some(list) = &model_descriptors else {
                continue;
            };
            match list.iter().find(|d| descriptor_id(d) == selection.id) {
                None => problems.push(format!(
                    "Unknown option {}; supported options: {}.",
                    selection.id,
                    if list.is_empty() {
                        "none".to_owned()
                    } else {
                        list.iter()
                            .map(descriptor_id)
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                )),
                Some(ProviderOptionDescriptor::Boolean { .. })
                    if !matches!(selection.value, ProviderOptionSelectionValue::Flag(_)) =>
                {
                    problems.push(format!("Option {} expects a boolean value.", selection.id));
                }
                Some(ProviderOptionDescriptor::Select { options, .. }) if !matches!(&selection.value, ProviderOptionSelectionValue::Text(v) if options.iter().any(|c| &c.id == v)) =>
                {
                    problems.push(format!(
                        "Option {} must be one of: {}.",
                        selection.id,
                        options
                            .iter()
                            .map(|c| c.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                Some(_) => {}
            }
        }
        if !problems.is_empty() {
            return Err(invalid(format!(
                "Model {model} on provider {wanted} rejected options: {}",
                problems.join(" ")
            )));
        }
    }
    // Options inherit only for the same instance and model (v1 inheritsOptions), filtered to
    // ids the model still knows (knownOptions).
    let canonical = |m: &str| advertised(m).map_or(m.to_owned(), |a| a.slug.clone());
    let inherits = same && canonical(&model) == canonical(&inherited.model);
    let base = if inherits {
        inherited
            .options
            .clone()
            .map(|list| match &model_descriptors {
                Some(d) => list
                    .into_iter()
                    .filter(|o| d.iter().any(|x| descriptor_id(x) == o.id))
                    .collect(),
                None => list,
            })
    } else {
        None
    };
    let base = match (&thinking, &requested_options) {
        (Some(t), r) if r.as_ref().is_none_or(|r| !r.is_empty()) => {
            override_options(base, Some(vec![t.clone()]))
        }
        _ => base,
    };
    let options = override_options(base, requested_options);
    Ok(goat2_contracts::ModelSelection {
        instance_id: wanted.into(),
        model,
        options,
    })
}

/// Prefix the child task prompt with its delegated role, matching GOAT 1
/// (`apps/server/src/mcp/OrchestratorMcpService.ts:875-879`).
pub(crate) fn task_with_role_prefix(
    task: &str,
    role: Option<goat2_contracts::ThreadStartMcpRole>,
) -> String {
    use goat2_contracts::ThreadStartMcpRole as Role;
    let role_str = match role {
        None | Some(Role::General) => return task.to_owned(),
        Some(Role::Implementation) => "implementation",
        Some(Role::Research) => "research",
        Some(Role::Review) => "review",
        Some(Role::Design) => "design",
        Some(Role::Test) => "test",
    };
    format!("Act as the {role_str} sub-agent for this task.\n\n{task}")
}

pub(super) fn child_worktree_strategy(
    parent: Option<&goat2_contracts::ThreadCard>,
) -> goat2_contracts::WorkspaceStrategy {
    let base_ref = parent
        .and_then(|p| p.workspace.as_ref())
        .and_then(|w| w.branch.as_deref().or(w.base_ref.as_deref()))
        .and_then(goat2_contracts::GitRefName::parse)
        .unwrap_or_else(|| goat2_contracts::GitRefName::parse("HEAD").expect("HEAD is valid"));
    goat2_contracts::WorkspaceStrategy::Worktree {
        base_ref,
        branch: None,
        start_from_origin: Some(false),
        submodules: None,
    }
}

/// thread.start's started value (C5-41 ThreadStartMcpStarted) for a child card; options are
/// left out when the child has none.
pub(super) fn started_json(
    child: &goat2_contracts::ThreadCard,
    mode: Option<StartMode>,
) -> serde_json::Value {
    let started = goat2_contracts::ThreadStartMcpStarted {
        child_thread_id: child.id.to_string(),
        title: child.title.clone(),
        link: format!("[{}](goat-thread://v1/{})", child.title, child.id),
        provider_instance_id: Some(child.engine.provider_instance_id.to_string()),
        model: Some(child.engine.model_selection.model.clone()),
        options: child
            .engine
            .model_selection
            .options
            .clone()
            .filter(|o| !o.is_empty()),
        runtime_mode: Some(child.engine.runtime_mode.clone()),
        mode,
    };
    serde_json::to_value(started).unwrap_or(serde_json::Value::Null)
}

fn descriptor_id(d: &goat2_contracts::ProviderOptionDescriptor) -> String {
    match d {
        goat2_contracts::ProviderOptionDescriptor::Select { id, .. }
        | goat2_contracts::ProviderOptionDescriptor::Boolean { id, .. } => id.clone(),
    }
}

/// v1 overrideOptionSelections (modelOptionOverrides.ts): each requested id replaces its
/// inherited value, other inherited values stay, and an empty request clears them.
fn override_options(
    inherited: Option<Vec<goat2_contracts::ProviderOptionSelection>>,
    requested: Option<Vec<goat2_contracts::ProviderOptionSelection>>,
) -> Option<Vec<goat2_contracts::ProviderOptionSelection>> {
    let Some(requested) = requested else {
        return inherited;
    };
    let mut out = if requested.is_empty() {
        Vec::new()
    } else {
        inherited.unwrap_or_default()
    };
    for selection in requested {
        match out.iter_mut().find(|o| o.id == selection.id) {
            Some(slot) => *slot = selection,
            None => out.push(selection),
        }
    }
    Some(out)
}

pub(super) const THREAD_LIST_DEFAULT_LIMIT: u32 = 20;

pub(super) const THREAD_LIST_MAX_LIMIT: u32 = 100;

/// Per-page serialized JSON budget for `thread.read` lines so one page of large messages
/// paginates cleanly instead of hitting the outbound MCP byte cap.
pub(super) const THREAD_READ_PAGE_MAX_BYTES: usize = 24 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ThreadListCursor {
    pub(super) updated_at: String,
    pub(super) id: String,
}

pub(super) fn thread_card_order(
    updated_at: &str,
    id: &str,
    other_updated_at: &str,
    other_id: &str,
) -> std::cmp::Ordering {
    other_updated_at
        .cmp(updated_at)
        .then_with(|| id.cmp(other_id))
}

pub(super) fn paginate_thread_cards(
    mut cards: Vec<ThreadCard>,
    limit: usize,
    after: Option<&ThreadListCursor>,
) -> (Vec<ThreadCard>, bool, Option<String>) {
    cards.sort_by(|a, b| {
        thread_card_order(&a.updated_at, a.id.as_str(), &b.updated_at, b.id.as_str())
    });
    if let Some(cursor) = after {
        cards.retain(|card| {
            thread_card_order(
                &cursor.updated_at,
                &cursor.id,
                &card.updated_at,
                card.id.as_str(),
            ) == std::cmp::Ordering::Less
        });
    }
    let truncated = cards.len() > limit;
    cards.truncate(limit);
    let next_cursor = truncated
        .then(|| {
            cards.last().map(|card| {
                serde_json::to_string(&ThreadListCursor {
                    updated_at: card.updated_at.clone(),
                    id: card.id.as_str().to_owned(),
                })
                .expect("thread list cursor serialization")
            })
        })
        .flatten();
    (cards, truncated, next_cursor)
}

/// Trim oldest lines from the front of an ascending `thread.read` page so the kept tail stays
/// within `max_bytes` while always preserving at least the newest 1 line for forward progress.
/// Returns `(kept_lines, trimmed_any)`.
pub(super) fn cap_thread_read_lines(
    mut lines: Vec<goat2_contracts::LogLine>,
    max_bytes: usize,
) -> (Vec<goat2_contracts::LogLine>, bool) {
    if lines.len() <= 1 {
        return (lines, false);
    }
    let mut total_bytes = 0usize;
    let mut keep_count = 0usize;
    for line in lines.iter().rev() {
        let size = serde_json::to_vec(line).map(|v| v.len()).unwrap_or(0) + 1;
        if keep_count > 0 && total_bytes.saturating_add(size) > max_bytes {
            break;
        }
        total_bytes = total_bytes.saturating_add(size);
        keep_count += 1;
    }
    if keep_count >= lines.len() {
        return (lines, false);
    }
    let drop_count = lines.len() - keep_count;
    lines.drain(..drop_count);
    (lines, true)
}
