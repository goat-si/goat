//! Child starts: fork worktree options, model selection, role prefixes and started values.

use super::*;
use crate::api::child_options::{descriptor_id, override_options};

pub(super) fn fork_worktree_options(
    workspace: Option<crate::api::ForkWorkspace>,
) -> Option<goat2_contracts::ForkWorktreeOptions> {
    match workspace {
        None | Some(crate::api::ForkWorkspace::Current) => None,
        Some(crate::api::ForkWorkspace::Worktree {
            include_uncommitted,
        }) => Some(goat2_contracts::ForkWorktreeOptions {
            include_uncommitted: include_uncommitted.unwrap_or(true),
        }),
    }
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
/// Options inherit on the same instance (another model keeps only those it accepts, P4-F); each
/// requested id replaces its inherited value, an empty list clears them; options the model's
/// descriptors do not allow are refused as `invalid_request`.
#[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
pub(super) fn child_selection(
    host: &Host,
    parent: &goat2_contracts::ThreadCard,
    args: &ThreadStartMcpInput,
    // A continued round goes on with the account its thread has, whatever became of it.
    keep_account: bool,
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
    let refused = |why| Box::new(crate::mcp::remote_dispatch::account_refused(why));
    // A child that names no account gets one that can take work, of the provider it names or else its parent's. A
    // registry agent started from a local command has only the one.
    let own_provider = host.provider_registry().account_selector_of(&own);
    let other_driver = target.driver.clone().filter(|driver| {
        own_provider
            .as_ref()
            .is_none_or(|own| own.driver != *driver)
    });
    let same_provider = !explicit && other_driver.is_none();
    let selector = match &other_driver {
        _ if explicit || keep_account => None,
        Some(driver) => Some(goat2_contracts::AccountSelector::driver(driver)),
        None => own_provider,
    };
    let chosen = selector
        .map(|selector| {
            let model = requested_model
                .as_deref()
                .or(same_provider.then_some(inherited.model.as_str()));
            host.provider_registry()
                .select_omitted_account(&selector, model)
        })
        .transpose()
        .map_err(refused)?;
    if explicit
        && !keep_account
        && let Some(named) = &target.provider_instance_id
    {
        host.provider_registry()
            .check_named_account(named)
            .map_err(refused)?;
    }
    let wanted = target
        .provider_instance_id
        .clone()
        .or(chosen)
        .unwrap_or_else(|| own.clone());
    if same_provider
        && let Some(model) = &requested_model
        && let Some(other) = host.provider_registry().model_elsewhere(&own, model)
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
    let entry = host.provider_registry().current().and_then(|list| {
        list.into_iter()
            .find(|e| e.instance_id.to_string() == wanted)
    });
    // v1 checks the instance's constraints whether named or inherited (:842-869). An inherited
    // instance without a saved record is a built-in one, so only a named one must exist.
    let instance = host.provider_registry().instance(&wanted);
    if let Err(violation) = host
        .provider_registry()
        .check_model_provider_allowed(&wanted)
    {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            crate::providers::ERR_MODEL_PROVIDER_NOT_ALLOWED,
            violation.message,
            false,
        )));
    }
    if let Some(refusal) = host.provider_registry().retired_refusal(&wanted) {
        return Err(unavailable("provider_unavailable", refusal));
    }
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
        // The published list can be missing or older than the last check.
        if explicit && !keep_account {
            host.provider_registry()
                .check_signed_in(&wanted)
                .map_err(refused)?;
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
    // Another account of the same provider keeps the model and its options. A named one does when it has the model.
    let sibling = {
        let providers = host.provider_registry();
        let own = providers.account_selector_of(&own);
        own.is_some() && providers.account_selector_of(&wanted) == own
    };
    let same = wanted == own
        || same_provider
        || (sibling && (models.is_empty() || advertised(&inherited.model).is_some()));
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
    // Options inherit on the same instance and model (v1 inheritsOptions, filtered to ids the
    // model still knows); a model switch on the same instance keeps only what that model accepts.
    let canonical = |m: &str| advertised(m).map_or(m.to_owned(), |a| a.slug.clone());
    let base = crate::api::child_options::inherited_child_options(
        inherited.options.as_deref(),
        same,
        canonical(&model) == canonical(&inherited.model),
        model_descriptors.as_deref(),
    );
    let base = match (&thinking, &requested_options) {
        (Some(t), r) if r.as_ref().is_none_or(|r| !r.is_empty()) => {
            override_options(base, Some(vec![t.clone()]))
        }
        _ => base,
    };
    let options = override_options(base, requested_options.clone());
    // Plan-mode callers can never escalate a child out of Plan mode by clearing options,
    // overriding a Plan option to non-Plan, or switching to a model/provider that drops Plan.
    let options = if host.is_thread_in_plan_mode(&parent.id) {
        if requested_options
            .as_ref()
            .is_some_and(|req| crate::core::options_drop_plan_mode(req))
        {
            return Err(Box::new(
                crate::core::interaction_mode_escalation_denied_error("Child task"),
            ));
        }
        let child_runtime_mode = crate::core::commands::start_runtime_mode(
            args.runtime_mode.clone(),
            Some(&parent.engine.runtime_mode),
        );
        let candidate = goat2_contracts::ModelSelection {
            instance_id: wanted.clone().into(),
            model: model.clone(),
            options: options.clone(),
        };
        if requested_options.as_ref().is_some_and(Vec::is_empty)
            || parent.engine.interaction_mode.is_some()
            || crate::core::is_plan_mode_selection(&child_runtime_mode, &candidate)
        {
            options
        } else {
            let plan_opts = crate::core::plan_mode_options_of(parent);
            if plan_opts.is_empty() {
                options
            } else {
                override_options(options, Some(plan_opts))
            }
        }
    } else {
        options
    };
    Ok(goat2_contracts::ModelSelection {
        instance_id: wanted.into(),
        model,
        options,
    })
}

/// A delegated child that never got its first input and was settled `not_started`: the
/// parent's last word on it is that report, or the child's own preparation failed with no input
/// ever accepted (the orphan watchdog and a restart write that before the parent hears of it).
pub(super) fn settled_not_started(
    host: &Host,
    parent_log: &[goat2_contracts::LogLine],
    child: &ThreadId,
) -> Option<ChildOutcome> {
    let store = &host.store();
    let card = store.card(child)?;
    let cursor = goat2_contracts::ThreadCursor {
        epoch: card.epoch.clone(),
        seq: store.last_seq(child).unwrap_or(card.applied_seq),
    };
    let last_word = parent_log.iter().rev().find_map(|l| match &l.event {
        LogEvent::ChildStarted(c) if &c.child_thread_id == child => Some(None),
        LogEvent::ChildReported(r) if &r.child_thread_id == child => Some(Some(r)),
        _ => None,
    });
    if let Some(Some(reported)) = last_word
        && reported.status == goat2_contracts::ChildResultStatus::NotStarted
    {
        return Some(ChildOutcome {
            child_thread_id: child.clone(),
            child_run_id: None,
            status: goat2_contracts::ChildResultStatus::NotStarted,
            summary: reported.summary.clone(),
            cursor,
        });
    }
    let failed = card
        .workspace
        .is_some_and(|w| w.preparation == Some(goat2_contracts::WorktreePreparation::Failed));
    (failed && store.fold(child).is_some_and(|f| f.counters.inputs == 0)).then(|| ChildOutcome {
        child_thread_id: child.clone(),
        child_run_id: None,
        status: goat2_contracts::ChildResultStatus::NotStarted,
        summary: "Child did not start: its workspace preparation failed before its first message."
            .into(),
        cursor,
    })
}

/// A child whose first input was refused never got its task: it must not stay running for its
/// parent (P0-03.3 orphaned children, GOAT 1 #3599). Its waiters go and the parent records it as
/// not started; a keyed retry of the same call registers it again before resending.
pub(super) fn record_child_not_started(
    host: &Host,
    parent: &ThreadId,
    child: &ThreadCard,
    refusal: &str,
) {
    host.detach_child_waiters(&child.id);
    let reported = goat2_contracts::ChildReported {
        child_thread_id: child.id.clone(),
        child_run_id: None,
        status: goat2_contracts::ChildResultStatus::NotStarted,
        summary: goat2_contracts::text::clamp_bytes(
            &format!("Child did not start: its first message was refused: {refusal}"),
            goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES,
        ),
        child_cursor: goat2_contracts::ThreadCursor {
            epoch: child.epoch.clone(),
            seq: host.store().last_seq(&child.id).unwrap_or(0),
        },
    };
    if let Err(error) = host.append(parent, vec![LogEvent::ChildReported(reported)]) {
        tracing::warn!(target: "goat2_host_core::core::mcp_ops", child = %child.id, %error, "could not record a child that did not start");
    }
}

/// Prefix the child task prompt with its delegated role, matching GOAT 1
/// (`apps/server/src/mcp/OrchestratorMcpService.ts:875-879`).
/// A child's first-input attachments (lane AT) uploaded into it under the start's scope, so a
/// replay of the same start finds the uploads it made.
pub(super) async fn upload_start_attachments(
    host: &Host,
    caller: &Caller,
    child: &ThreadId,
    admitted: Vec<crate::assets::agent_files::AdmittedFile>,
) -> Result<Vec<goat2_contracts::ChatAttachment>, SurfaceResult> {
    if admitted.is_empty() {
        return Ok(Vec::new());
    }
    crate::mcp::agent_attachments::upload_into(
        host,
        Some(child),
        admitted,
        &format!("agent:{}:start:{child}", caller.thread_id),
    )
    .await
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
        base_ref: Some(base_ref),
        branch: None,
        start_from_origin: Some(false),
        submodules: None,
        repo_url: None,
        github_repo: None,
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
