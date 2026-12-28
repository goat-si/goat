//! P4-F: a child started with `thread.start`, `task.create` or `thread.launch` keeps its parent's
//! model and options (reasoning effort included) unless the call names others, and a model switch
//! on the same provider carries only the options the new model accepts.
use crate::HostMcp as _;
use goat2_contracts::{
    ModelSelection, ProviderOptionSelection, ProviderOptionSelectionValue, RuntimeMode,
    ServerProviderModel, ThreadId, ThreadKind, ThreadStartMcpOptions, ThreadStartMcpTarget,
};

use crate::api::{McpHost, TaskCreateArgs, WsHost, thread_start_input};
use crate::core::Host;
use crate::core::bot_work_kind_tests::{active, launch, make_host_with, started_card};
use crate::core::commands::{NewThread, create_thread, engine_config};
use crate::engine::fake::FakeScript;

const TERRA: &str = "gpt-6.1-terra";
const MINI: &str = "gpt-6.1-mini";

fn text(id: &str, value: &str) -> ProviderOptionSelection {
    ProviderOptionSelection {
        id: id.into(),
        value: ProviderOptionSelectionValue::Text(value.into()),
    }
}

fn flag(id: &str, value: bool) -> ProviderOptionSelection {
    ProviderOptionSelection {
        id: id.into(),
        value: ProviderOptionSelectionValue::Flag(value),
    }
}

/// Terra knows reasoningEffort up to xhigh and fastMode; mini knows reasoningEffort up to high.
fn model(slug: &str, efforts: &[&str], fast_mode: bool) -> ServerProviderModel {
    let mut descriptors = vec![serde_json::json!({
        "type": "select", "id": "reasoningEffort", "label": "Reasoning", "role": "reasoning",
        "options": efforts.iter().map(|e| serde_json::json!({"id": e, "label": e})).collect::<Vec<_>>(),
    })];
    if fast_mode {
        descriptors.push(serde_json::json!({"type": "boolean", "id": "fastMode", "label": "Fast"}));
    }
    serde_json::from_value(serde_json::json!({
        "slug": slug, "name": slug, "isCustom": false, "supportsTextGeneration": true,
        "capabilities": {"optionDescriptors": descriptors},
    }))
    .unwrap()
}

fn parent_selection() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: TERRA.into(),
        options: Some(vec![
            text("reasoningEffort", "xhigh"),
            flag("fastMode", true),
        ]),
    }
}

/// A host whose codex lists terra and mini with option descriptors, and a parent thread on
/// terra at xhigh with fastMode.
async fn host_and_parent() -> (Host, tempfile::TempDir, crate::api::Caller) {
    let (host, dir, codex) = make_host_with(
        |_| {},
        FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        },
    )
    .await;
    let mut probe = host.provider_registry().current().unwrap()[0].probe.clone();
    probe.models = vec![
        model(TERRA, &["low", "medium", "high", "xhigh"], true),
        model(MINI, &["low", "medium", "high"], false),
    ];
    codex.set_probe(Ok(probe));
    host.command(goat2_contracts::ClientFrame::RefreshProviders {
        cwd: None,
        machine: None,
        req_id: "models".into(),
        client_request_id: "models-refresh".into(),
        instance_id: None,
        refresh_models: Some(true),
    })
    .await
    .unwrap();
    let caller = parent(&host, dir.path(), "parent", parent_selection());
    (host, dir, caller)
}

fn parent(
    host: &Host,
    dir: &std::path::Path,
    id: &str,
    selection: ModelSelection,
) -> crate::api::Caller {
    let card = create_thread(
        host,
        Some(ThreadId::new(id)),
        NewThread {
            kind: ThreadKind::User,
            title: id.into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_config(
                &selection,
                RuntimeMode::FullAccess,
                dir.display().to_string(),
            ),
            project_id: None,
        },
    )
    .unwrap();
    active(host, &card.id, ThreadKind::User)
}

fn target(
    model: Option<&str>,
    options: Option<Vec<ProviderOptionSelection>>,
) -> ThreadStartMcpTarget {
    ThreadStartMcpTarget {
        model: model.map(str::to_owned),
        options: options.map(ThreadStartMcpOptions::List),
        ..crate::api::thread_start_target()
    }
}

async fn child(
    host: &Host,
    caller: &crate::api::Caller,
    target: Option<ThreadStartMcpTarget>,
) -> ModelSelection {
    let result = host
        .mcp()
        .thread_start(
            caller,
            crate::api::ThreadStartMcpInput {
                target,
                ..thread_start_input("work")
            },
        )
        .await;
    started_card(host, &result).engine.model_selection
}

#[tokio::test]
async fn a_child_without_a_target_or_with_the_same_model_keeps_the_parents_exact_selection() {
    let (host, _dir, caller) = host_and_parent().await;
    assert_eq!(child(&host, &caller, None).await, parent_selection());
    assert_eq!(
        child(&host, &caller, Some(target(Some(TERRA), None))).await,
        parent_selection()
    );
    let task = host
        .mcp()
        .task_create(
            &caller,
            TaskCreateArgs {
                task: "compare".into(),
                capabilities: None,
                title: None,
                cwd: None,
                host: None,
                model: None,
                target: None,
                runtime_mode: None,
                role: None,
                continue_from: None,
                isolation: None,
                workspace_strategy: None,
                mode: None,
                timeout_ms: None,
                client_request_id: None,
                machine: None,
                bot_work_kind: None,
                interaction_mode: None,
                attachments: None,
            },
        )
        .await;
    assert_eq!(
        started_card(&host, &task).engine.model_selection,
        parent_selection()
    );
}

#[tokio::test]
async fn an_explicit_option_replaces_its_inherited_value_and_keeps_the_others() {
    let (host, _dir, caller) = host_and_parent().await;
    let merged = child(
        &host,
        &caller,
        Some(target(None, Some(vec![text("reasoningEffort", "high")]))),
    )
    .await;
    assert_eq!(merged.model, TERRA);
    assert_eq!(
        merged.options,
        Some(vec![
            text("reasoningEffort", "high"),
            flag("fastMode", true)
        ])
    );
    let cleared = child(&host, &caller, Some(target(None, Some(Vec::new())))).await;
    assert_eq!(
        cleared.options,
        Some(Vec::new()),
        "an empty list clears the inherited options"
    );
}

#[tokio::test]
async fn another_model_on_the_same_provider_carries_only_the_options_it_accepts() {
    let (host, dir, caller) = host_and_parent().await;
    // Mini has no fastMode and no xhigh: nothing it cannot run is carried over.
    assert_eq!(
        child(&host, &caller, Some(target(Some(MINI), None)))
            .await
            .options,
        None
    );
    // Parent on high: mini keeps high (no silent fall back to the provider default effort).
    let on_high = ModelSelection {
        options: Some(vec![
            text("reasoningEffort", "high"),
            flag("fastMode", true),
        ]),
        ..parent_selection()
    };
    let caller = parent(&host, dir.path(), "parent-high", on_high);
    let switched = child(&host, &caller, Some(target(Some(MINI), None))).await;
    assert_eq!(switched.model, MINI);
    assert_eq!(
        switched.options,
        Some(vec![text("reasoningEffort", "high")])
    );
    let explicit = child(
        &host,
        &caller,
        Some(target(
            Some(MINI),
            Some(vec![text("reasoningEffort", "low")]),
        )),
    )
    .await;
    assert_eq!(explicit.options, Some(vec![text("reasoningEffort", "low")]));
}

#[tokio::test]
async fn a_launch_naming_the_parents_model_without_options_keeps_its_options() {
    let (host, dir, caller) = host_and_parent().await;
    let mut args = launch("Same model", dir.path(), None);
    args.model_selection = Some(
        ModelSelection {
            options: None,
            ..parent_selection()
        }
        .into(),
    );
    let same = host.mcp().thread_launch(&caller, args).await;
    assert_eq!(
        started_card(&host, &same).engine.model_selection,
        parent_selection()
    );
    let mut args = launch("Cleared", dir.path(), None);
    args.model_selection = Some(
        ModelSelection {
            options: Some(Vec::new()),
            ..parent_selection()
        }
        .into(),
    );
    let cleared = host.mcp().thread_launch(&caller, args).await;
    assert_eq!(
        started_card(&host, &cleared).engine.model_selection.options,
        Some(Vec::new())
    );
}

#[tokio::test]
async fn local_nesting_allows_five_and_refuses_six_on_all_three_routes() {
    let (host, dir, mut caller) = host_and_parent().await;
    let launch_args = || {
        let mut args = launch("nested", dir.path(), None);
        args.message = None;
        args
    };
    let task = || serde_json::from_value(serde_json::json!({"task":"work"})).unwrap();
    for depth in 1..=5 {
        if depth == 5 {
            let result = host.mcp().task_create(&caller, task()).await;
            let worker = started_card(&host, &result);
            assert_eq!(worker.kind, ThreadKind::Worker);
            assert_eq!(worker.parent.unwrap().thread_id, caller.thread_id);
        }
        let result = host.mcp().thread_launch(&caller, launch_args()).await;
        let card = started_card(&host, &result);
        assert_eq!(
            card.launched_by.unwrap().thread_id.as_str(),
            caller.thread_id.as_str()
        );
        caller = active(&host, &card.id, ThreadKind::User);
    }
    let before = host.store().cards().len();
    for result in [
        host.mcp()
            .thread_start(&caller, thread_start_input("work"))
            .await,
        host.mcp().task_create(&caller, task()).await,
        host.mcp().thread_launch(&caller, launch_args()).await,
    ] {
        assert_eq!(
            result.error().map(|e| e.reason.as_str()),
            Some("nesting_depth_exceeded")
        );
    }
    assert_eq!(host.store().cards().len(), before);
}

#[tokio::test]
async fn local_nesting_stops_at_peer_boundaries_and_fails_closed_for_lost_ancestors() {
    use crate::mcp::remote_dispatch::local_depth::child_depth;
    let (host, dir, caller) = host_and_parent().await;
    let result = host
        .mcp()
        .thread_launch(&caller, launch("nested", dir.path(), None))
        .await;
    let mut card = started_card(&host, &result);
    card.launched_by.as_mut().unwrap().thread_id =
        goat2_contracts::ProjectText::parse("missing").unwrap();
    assert!(child_depth(&host, &card).is_none());
    card.launched_by.as_mut().unwrap().environment_id =
        Some(goat2_contracts::ProjectText::parse("peer").unwrap());
    assert!(child_depth(&host, &card).is_some());
}

#[tokio::test]
async fn unlinked_launches_stay_independent_without_resetting_depth() {
    let (host, dir, mut caller) = host_and_parent().await;
    let args = || {
        let mut args = launch("independent", dir.path(), None);
        args.message = None;
        args.linked = Some(false);
        args
    };
    for _ in 1..=5 {
        let result = host.mcp().thread_launch(&caller, args()).await;
        let card = started_card(&host, &result);
        assert!(card.launched_by.is_none() && card.parent.is_none());
        caller = active(&host, &card.id, ThreadKind::User);
    }
    let before = host.store().cards().len();
    let result = host.mcp().thread_launch(&caller, args()).await;
    assert_eq!(
        result.error().map(|error| error.reason.as_str()),
        Some("nesting_depth_exceeded")
    );
    assert_eq!(host.store().cards().len(), before);
}

#[tokio::test]
async fn detached_workers_keep_their_depth_on_both_local_start_routes() {
    use crate::mcp::remote_dispatch::{RemoteDispatchService, local_depth};
    for via_task in [true, false] {
        let (host, dir, _) = make_host_with(
            |_| {},
            FakeScript {
                auto_finish: true,
                ..Default::default()
            },
        )
        .await;
        let mut caller =
            crate::core::bot_work_kind_tests::person_caller(&host, dir.path(), "root", false);
        for _ in 1..=4 {
            let mut args = launch("linked", dir.path(), None);
            args.message = None;
            let launched = host.mcp().thread_launch(&caller, args).await;
            caller = active(&host, &started_card(&host, &launched).id, ThreadKind::User);
        }
        let result = if via_task {
            let args =
                serde_json::from_value(serde_json::json!({"task":"work","mode":"wait"})).unwrap();
            host.mcp().task_create(&caller, args).await
        } else {
            let mut args = thread_start_input("work");
            args.mode = Some(goat2_contracts::StartMode::Wait);
            host.mcp().thread_start(&caller, args).await
        };
        let worker = started_card(&host, &result);
        assert_eq!(worker.kind, ThreadKind::Worker);
        let detached = host.detach_thread(&worker.id, None).await.unwrap();
        assert_eq!(detached.kind, ThreadKind::User);
        assert_eq!(local_depth::child_depth(&host, &detached), None);
        let reopened = RemoteDispatchService::open(Some(dir.path()), None);
        assert_eq!(
            reopened
                .state
                .lock()
                .unwrap()
                .persisted
                .local_launch_depths
                .get(worker.id.as_str()),
            Some(&5)
        );
        host.shutdown().await;
    }
}
