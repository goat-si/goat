use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::ProviderOptionSelectionValue;
use goat2_engine_api::TextGenerationRequest;
use serde_json::Value;

use crate::forge::git_actions::{GitActionError, text_generation::GitTextGenerator};

pub(crate) struct EngineGitTextGenerator {
    providers: Arc<crate::providers::Providers>,
    settings: Arc<crate::settings::SettingsStore>,
}

impl EngineGitTextGenerator {
    pub(crate) fn new(
        providers: Arc<crate::providers::Providers>,
        settings: Arc<crate::settings::SettingsStore>,
    ) -> Self {
        Self {
            providers,
            settings,
        }
    }
}

fn valid_generated_value(schema: &Value, answer: &Value) -> bool {
    jsonschema::validator_for(schema).is_ok_and(|validator| validator.is_valid(answer))
}

pub(crate) fn ready(host: &crate::core::Host) -> bool {
    providers_ready(&host.inner.providers, &host.inner.settings)
}

/// The readiness behind HostStatus.gitTextGeneration and EngineGitTextGenerator::available: some
/// model can run, the saved one or a fallback (crate::text_generation_route, #4245).
fn providers_ready(
    providers: &crate::providers::Providers,
    settings: &crate::settings::SettingsStore,
) -> bool {
    providers.current().is_some()
        && crate::text_generation_route::text_generation_route(providers, settings).is_some()
}

/// Whether the saved text generation selection can run on these provider snapshots, following
/// GOAT 1's eligibility (packages/shared/src/serverSettingsTextGeneration.ts:270-300 @ 064e2b2814d):
/// the instance is enabled, installed, ready or warning, not unauthenticated (unknown auth is
/// allowed, as in v1), and the model is not marked unable to generate text (unknown capability is
/// allowed, as in v1: no GOAT 2 probe reports it yet). A model the catalog does not list counts only
/// while the catalog is still empty (v1 :169-172, "a runtime may dispatch a saved model before
/// discovery fills its catalog"); with a filled catalog v1 falls back to the catalog default
/// (:173-179), which GOAT 2's generator does not do, so readiness is false there instead of
/// advertising a model the provider no longer offers. (v1's awaitingFirstCheck, provider-level
/// capability and quota checks have no GOAT 2 probe fields yet.)
pub(crate) fn selection_ready(
    selection: &goat2_contracts::ModelSelection,
    providers: &[goat2_contracts::ServerProviderEntry],
) -> bool {
    use goat2_contracts::{ServerProviderAuthStatus, ServerProviderState};
    providers.iter().any(|provider| {
        let models = &provider.probe.models;
        let listed = models.iter().find(|model| model.slug == selection.model);
        provider.instance_id == selection.instance_id
            && provider.enabled
            && provider.probe.installed
            && matches!(
                provider.probe.status,
                ServerProviderState::Ready | ServerProviderState::Warning
            )
            && provider.probe.auth.status != ServerProviderAuthStatus::Unauthenticated
            && match listed {
                Some(model) => model.supports_text_generation != Some(false),
                None => models.is_empty(),
            }
    })
}

/// Collect bounded, historical thread messages away from the async executor.
pub(crate) async fn thread_context(
    host: &crate::core::Host,
    thread_id: &goat2_contracts::ThreadId,
) -> Option<String> {
    let card = host.store().card(thread_id)?;
    let store = host.store().clone();
    let thread = thread_id.clone();
    let values = host.inner.secrets.approval_values().clone();
    tokio::task::spawn_blocking(move || {
        thread_context_from_store(store.as_ref(), &thread, &card, values.as_ref())
    })
    .await
    .ok()
    .flatten()
}

/// The bounded, redacted thread history for PR text (must run on a blocking thread). Every piece
/// of thread text (title, delivered inputs, items) passes the same redaction as provider handoff
/// (core/handoff.rs: live P3-V approval values, then the shared credential/token/private-home
/// rules) before selection, and the rendered context passes it once more, so neither a live
/// secret nor a credential-shaped value reaches the text generation provider.
pub(crate) fn thread_context_from_store(
    store: &dyn crate::store::ThreadStore,
    thread: &goat2_contracts::ThreadId,
    card: &goat2_contracts::ThreadCard,
    values: &crate::secrets::approval_values::ApprovalValues,
) -> Option<String> {
    let redact = |text: &str| crate::core::handoff::redact_handoff_text(values, text);
    let title = redact(&card.title.to_string());
    let end = card.applied_seq + 1;
    {
        use crate::git_text_history::Message;
        use goat2_contracts::{DeliveryOutcome, InputId, InputSource, LogEvent};
        use std::collections::HashMap;
        let mut delivered: HashMap<InputId, (u64, String)> = HashMap::new();
        let mut edits: HashMap<InputId, String> = HashMap::new();
        let mut found = Vec::new();
        let mut text_bytes = 0usize;
        let mut before = end;
        'pages: for _ in 0..400 {
            let (lines, more) = store.read_page(thread, before, 512).ok()?;
            let Some(first) = lines.first() else {
                break;
            };
            before = first.seq;
            for line in lines.into_iter().rev() {
                match line.event {
                    LogEvent::InputDelivered(d) if d.outcome == DeliveryOutcome::Accepted => {
                        delivered
                            .entry(d.input_id)
                            .or_insert((line.seq, d.run_id.to_string()));
                    }
                    LogEvent::InputChanged(change) if delivered.contains_key(&change.input_id) => {
                        if let Some(text) = change.text {
                            edits.entry(change.input_id).or_insert(text);
                        }
                    }
                    LogEvent::InputAccepted(input)
                        if !matches!(input.from, InputSource::System) =>
                    {
                        if let Some((seq, run)) = delivered.remove(&input.input_id) {
                            let text = edits.remove(&input.input_id).unwrap_or(input.text);
                            let sender = crate::core::instructions::MessageSender {
                                raw_text: &text,
                                created_by: input.created_by.as_ref(),
                                creation_source: input.creation_source.as_ref(),
                                sender_thread_id: input.sender_thread_id.as_ref(),
                                ..Default::default()
                            };
                            let text =
                                redact(&crate::core::instructions::with_message_sender_note(
                                    &sender, &text,
                                ));
                            text_bytes = text_bytes.saturating_add(text.len());
                            found.push((
                                seq,
                                Message {
                                    role: "user",
                                    kind: "user_message",
                                    thread: thread.to_string(),
                                    run: Some(run),
                                    id: input.input_id.to_string(),
                                    provider_thread: None,
                                    status: "completed".into(),
                                    text,
                                },
                            ));
                        }
                    }
                    LogEvent::ItemCompleted(done) => {
                        let uses_blob = matches!(
                            &done.item.body,
                            goat2_contracts::TurnItemBody::AssistantMessage { .. }
                                | goat2_contracts::TurnItemBody::ProposedPlan { .. }
                                | goat2_contracts::TurnItemBody::CommandExecution { .. }
                        );
                        let blob = if uses_blob {
                            match &done.blob {
                                Some(blob) => Some(
                                    String::from_utf8(store.read_blob(thread, blob).ok()?).ok()?,
                                ),
                                None => None,
                            }
                        } else {
                            None
                        };
                        if let Some(mut message) =
                            crate::git_text_history::from_item(&done.item, blob.as_deref(), &redact)
                        {
                            message.text = redact(&message.text);
                            text_bytes = text_bytes.saturating_add(message.text.len());
                            found.push((line.seq, message));
                        }
                    }
                    _ => {}
                }
                if text_bytes > 16 * 1024 * 1024 {
                    break 'pages;
                }
            }
            if !more {
                break;
            }
        }
        found.sort_by_key(|(seq, _)| *seq);
        let messages: Vec<_> = found.into_iter().map(|(_, message)| message).collect();
        let prefix = format!("Thread: {title}\n\n");
        let history = crate::git_text_history::select_with_budget(
            &messages,
            16_000usize.saturating_sub(prefix.len()),
        )?;
        Some(redact(&format!("{prefix}{history}")))
    }
}

#[async_trait]
impl GitTextGenerator for EngineGitTextGenerator {
    fn available(&self) -> bool {
        providers_ready(&self.providers, &self.settings)
    }

    async fn generate(
        &self,
        cwd: &Path,
        prompt: &str,
        output_schema: Value,
    ) -> Result<Value, GitActionError> {
        let failure = || GitActionError::Unavailable("Text generation failed.".into());
        let selection =
            crate::text_generation_route::text_generation_route(&self.providers, &self.settings)
                .ok_or_else(failure)?;
        let (factory, target, _) = self
            .providers
            .factory_for_start(selection.instance_id.as_str())
            .map_err(|_| failure())?;
        let reasoning_effort = selection
            .options
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find_map(|option| match &option.value {
                ProviderOptionSelectionValue::Text(value) if option.id == "reasoningEffort" => {
                    Some(value.clone())
                }
                _ => None,
            });
        let timeout = Duration::from_secs(180);
        let request = TextGenerationRequest {
            thread_id: None,
            model: selection.model,
            reasoning_effort,
            prompt: prompt.to_owned(),
            output_schema: output_schema.clone(),
            cwd: cwd.to_owned(),
            timeout,
        };
        let answer = tokio::time::timeout(timeout, factory.generate_text(&target, request))
            .await
            .map_err(|_| failure())?
            .map_err(|_| failure())?;
        if !valid_generated_value(&output_schema, &answer) {
            return Err(failure());
        }
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_engine_api::{EngineError, EngineFactory, EngineHandle, ProviderTarget, SessionSpec};
    use std::sync::Mutex;

    struct FakeFactory {
        requests: Mutex<Vec<TextGenerationRequest>>,
        answer: Mutex<Value>,
        fail: std::sync::atomic::AtomicBool,
    }
    #[async_trait]
    impl EngineFactory for FakeFactory {
        async fn start(&self, _: SessionSpec) -> Result<EngineHandle, EngineError> {
            Err(EngineError::Unavailable("unused".into()))
        }
        fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
            crate::engine::codex::codex_capabilities()
        }
        async fn probe_instance(
            &self,
            _: &ProviderTarget,
        ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
            Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":null,"status":"ready","auth":{"status":"authenticated"},"models":[],"checkedAt":"2026-01-01T00:00:00Z"})).unwrap())
        }
        async fn generate_text(
            &self,
            _: &ProviderTarget,
            request: TextGenerationRequest,
        ) -> Result<Value, EngineError> {
            self.requests.lock().unwrap().push(request);
            if self.fail.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(EngineError::Unavailable("private provider detail".into()));
            }
            Ok(self.answer.lock().unwrap().clone())
        }
    }

    #[tokio::test]
    async fn engine_adapter_uses_selection_and_rejects_invalid_json() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let factory = Arc::new(FakeFactory {
            requests: Mutex::new(Vec::new()),
            answer: Mutex::new(json!({"subject":"ok"})),
            fail: std::sync::atomic::AtomicBool::new(false),
        });
        let factories = [(
            "codex".to_owned(),
            factory.clone() as Arc<dyn EngineFactory>,
        )]
        .into_iter()
        .collect();
        let providers = Arc::new(crate::providers::Providers::open(dir.path(), factories));
        let settings = Arc::new(crate::settings::SettingsStore::open(dir.path()));
        let selection = settings.get().text_generation_model_selection;
        let generator = EngineGitTextGenerator::new(providers, settings);
        let schema = json!({"type":"object", "required":["subject"], "properties":{"subject":{"type":"string"}}, "additionalProperties":false});
        assert_eq!(
            generator
                .generate(dir.path(), "private prompt", schema.clone())
                .await
                .unwrap(),
            json!({"subject":"ok"})
        );
        {
            let requests = factory.requests.lock().unwrap();
            assert_eq!(requests[0].model, selection.model);
            assert_eq!(requests[0].reasoning_effort.as_deref(), Some("low"));
            assert_eq!(requests[0].prompt, "private prompt");
            assert_eq!(requests[0].output_schema, schema);
        }
        *factory.answer.lock().unwrap() = json!({"subject":42});
        assert_eq!(
            generator
                .generate(dir.path(), "private prompt", schema.clone())
                .await
                .unwrap_err()
                .to_string(),
            "Text generation failed."
        );
        factory
            .fail
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            generator
                .generate(dir.path(), "private prompt", schema)
                .await
                .unwrap_err()
                .to_string(),
            "Text generation failed."
        );
    }

    #[tokio::test]
    async fn live_host_git_action_reaches_engine_factory() {
        use crate::forge::git_actions::StackedActionInput;
        use goat2_contracts::GitStackedAction;
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        let data = dir.path().join("data");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let git = |args: &[&str]| {
            let status = goat2_host_testkit::git()
                .current_dir(&work)
                .args(args)
                .env("GIT_AUTHOR_NAME", "GOAT Test")
                .env("GIT_AUTHOR_EMAIL", "test@goat.local")
                .env("GIT_COMMITTER_NAME", "GOAT Test")
                .env("GIT_COMMITTER_EMAIL", "test@goat.local")
                .status()
                .unwrap();
            assert!(status.success());
        };
        git(&["init", "--initial-branch=main"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(work.join("file"), "before").unwrap();
        git(&["add", "file"]);
        git(&["commit", "-m", "initial"]);
        std::fs::write(work.join("file"), "after").unwrap();
        let factory = Arc::new(FakeFactory {
            requests: Mutex::new(Vec::new()),
            answer: Mutex::new(json!({"subject":"Generated from host", "body":""})),
            fail: std::sync::atomic::AtomicBool::new(false),
        });
        let factories = [(
            "codex".to_owned(),
            factory.clone() as Arc<dyn EngineFactory>,
        )]
        .into_iter()
        .collect();
        let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
        let opts = crate::core::HostOptions::new(
            data.clone(),
            1,
            "test".into(),
            data.to_string_lossy().into_owned(),
        );
        let host = crate::core::Host::open_with_factories(
            opts,
            Arc::new(store),
            factories,
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        assert!(
            !crate::api::WsHost::host_status(&host)
                .unwrap()
                .git_text_generation
        );
        let blank_commit = || StackedActionInput {
            cwd: work.clone(),
            action: GitStackedAction::Commit,
            commit_message: None,
            feature_branch: false,
            branch_name: None,
            file_paths: None,
            pr_title: None,
            pr_body: None,
            pr_base_branch: None,
            pr_template_path: None,
            pr_target_parent: false,
            validated_fork_target: None,
            pr_draft: false,
        };
        // Not ready yet (providers not probed): the generator is not called, so an empty commit
        // message is refused as without text generation.
        let before = host.inner.forge.git_run_action(blank_commit(), None).await;
        assert!(before.is_err());
        assert_eq!(factory.requests.lock().unwrap().len(), 0);
        let mut providers = host.providers_subscribe();
        tokio::time::timeout(
            Duration::from_secs(10),
            providers.wait_for(|list| list.is_some()),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(
            crate::api::WsHost::host_status(&host)
                .unwrap()
                .git_text_generation
        );
        // Ready: the blank message is generated through the engine factory.
        let result = host.inner.forge.git_run_action(blank_commit(), None).await;
        assert!(result.is_ok());
        assert_eq!(factory.requests.lock().unwrap().len(), 1);
        host.inner
            .settings
            .update(|settings| {
                settings.text_generation_model_selection.instance_id = "missing-provider".into()
            })
            .unwrap();
        // A saved provider this host does not have falls back to the ready Codex instance (v1
        // resolveTextGenerationRoute, #4245), so PR text stays available.
        assert!(
            crate::api::WsHost::host_status(&host)
                .unwrap()
                .git_text_generation
        );
    }

    /// Review R1 P1 (wiring): the PR thread context passes handoff's redaction (live approval
    /// values, then the shared credential rules) before anything reaches the generator.
    #[test]
    fn thread_context_redacts_live_secrets_and_credentials() {
        use crate::store::ThreadStore;
        use goat2_contracts::{
            DeliveredAs, DeliveryOutcome, EngineConfig, FollowUpMode, InputAccepted,
            InputDelivered, InputId, InputMode, InputSource, ItemCompleted, ItemId, LogEvent,
            ModelSelection, ProviderInstanceId, RunId, RunStarted, RuntimeMode, ThreadCreated,
            ThreadId, ThreadKind, TurnItem, TurnItemBody, TurnItemStatus,
        };
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let id = ThreadId::new("thr-git-text");
        store
            .create(
                &id,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    bot_work_kind: None,
                    title: "Ship with SUPER_LIVE_SECRET_9999".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: EngineConfig {
                        interaction_mode: None,
                        provider_instance_id: ProviderInstanceId::new("codex"),
                        model_selection: ModelSelection {
                            instance_id: ProviderInstanceId::new("codex"),
                            model: "gpt-6.1-terra".into(),
                            options: None,
                        },
                        runtime_mode: RuntimeMode::ApprovalRequired,
                        cwd: "/tmp".into(),
                    },
                    follow_up_mode: FollowUpMode::Steer,
                },
            )
            .unwrap();
        let run = RunId::new("run-1");
        store
            .append(
                &id,
                vec![
                    LogEvent::InputAccepted(InputAccepted {
                        context_records: Vec::new(),
                        input_id: InputId::new("in-1"),
                        from: InputSource::User,
                        mode: InputMode::Followup,
                        text: "Fix login, key SUPER_LIVE_SECRET_9999 and Authorization: Bearer sk-abcdef1234567890".into(),
                        attachments: Vec::new(),
                        client_request_id: "req-in-1".into(),
                        kind: None,
                        source: None,
                        request_hash: None,
                        starts_run: false,
                        created_by: None,
                        creation_source: None,
                        sender_thread_id: None,
                        model_override: None,
                    }),
                    LogEvent::RunStarted(RunStarted {
                        run_id: run.clone(),
                        input_ids: vec![InputId::new("in-1")],
                        generation: 1,
                        engine_ref: None,
                    }),
                    LogEvent::InputDelivered(InputDelivered {
                        input_id: InputId::new("in-1"),
                        run_id: run.clone(),
                        delivered_as: DeliveredAs::Turn,
                        outcome: DeliveryOutcome::Accepted,
                    }),
                    LogEvent::ItemCompleted(Box::new(ItemCompleted {
                        run_id: run.clone(),
                        item: TurnItem {
                            id: ItemId::new("cmd-1"),
                            thread_id: id.clone(),
                            run_id: Some(run.clone()),
                            provider_thread_id: None,
                            provider_turn_id: None,
                            native_item_ref: None,
                            parent_item_id: None,
                            ordinal: 1,
                            status: TurnItemStatus::Completed,
                            title: None,
                            started_at: None,
                            completed_at: Some("2026-12-04T00:00:00Z".into()),
                            updated_at: "2026-12-04T00:00:00Z".into(),
                            body: TurnItemBody::CommandExecution {
                                input: "deploy --token SUPER_LIVE_SECRET_9999".into(),
                                command_actions: None,
                                output: Some("curl -H 'Authorization: Bearer sk-abcdef1234567890' ok".into()),
                                output_omitted: None,
                                output_indicates_failure: None,
                                exit_code: Some(0),
                            },
                        },
                        blob: None,
                        engine_locator: None,
                    })),
                ],
            )
            .unwrap();
        let card = store.card(&id).unwrap();
        let values = crate::secrets::approval_values::ApprovalValues::default();
        let values = std::sync::Arc::new(values);
        let _guard = values.register("SUPER_LIVE_SECRET_9999");
        let context =
            thread_context_from_store(&store, &id, &card, values.as_ref()).expect("thread context");
        assert!(context.contains("Fix login"), "{context}");
        assert!(context.contains("deploy --token"), "{context}");
        assert!(!context.contains("SUPER_LIVE_SECRET_9999"), "{context}");
        assert!(!context.contains("sk-abcdef1234567890"), "{context}");
    }

    /// Review R1 P2 (wiring): readiness follows GOAT 1 eligibility and fails closed on a saved model
    /// the filled catalog does not list (GOAT 2 has no catalog-default fallback).
    #[test]
    fn selection_readiness_follows_v1_and_rejects_unlisted_models() {
        let entry =
            |models: serde_json::Value, auth: &str| -> goat2_contracts::ServerProviderEntry {
                let mut value: serde_json::Value = serde_json::from_str(include_str!(
                    "../../goat2-contracts/tests/fixtures/server_provider_entry/codex.json"
                ))
                .unwrap();
                value["instanceId"] = "codex".into();
                value["enabled"] = true.into();
                value["probe"] = serde_json::json!({
                    "installed": true, "version": null, "status": "ready",
                    "auth": {"status": auth}, "models": models,
                    "checkedAt": "2026-01-01T00:00:00Z"
                });
                serde_json::from_value(value).unwrap()
            };
        let model = |slug: &str, supports: Option<bool>| {
            let mut m = serde_json::json!({"slug": slug, "name": slug, "isCustom": false});
            if let Some(flag) = supports {
                m["supportsTextGeneration"] = flag.into();
            }
            m
        };
        let selection = goat2_contracts::ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6-luna".into(),
            options: None,
        };
        // Listed with unknown capability and unknown auth: ready, as in v1.
        assert!(selection_ready(
            &selection,
            &[entry(
                serde_json::json!([model("gpt-6-luna", None)]),
                "unknown"
            )]
        ));
        // Empty catalog (discovery not finished): ready, as in v1.
        assert!(selection_ready(
            &selection,
            &[entry(serde_json::json!([]), "authenticated")]
        ));
        // Filled catalog that does not list the saved model: not ready.
        assert!(!selection_ready(
            &selection,
            &[entry(
                serde_json::json!([model("gpt-6.1-terra", None)]),
                "authenticated"
            )]
        ));
        // Explicitly unable, or unauthenticated: not ready.
        assert!(!selection_ready(
            &selection,
            &[entry(
                serde_json::json!([model("gpt-6-luna", Some(false))]),
                "authenticated"
            )]
        ));
        assert!(!selection_ready(
            &selection,
            &[entry(
                serde_json::json!([model("gpt-6-luna", None)]),
                "unauthenticated"
            )]
        ));
    }

    /// Review R2 P1 (wiring): command output is redacted in full before it is cut to its last
    /// 2,000 UTF-16 units, so a secret the cut splits never leaves as a suffix (inline and blob).
    #[test]
    fn command_output_is_redacted_before_the_tail_cut() {
        let values =
            std::sync::Arc::new(crate::secrets::approval_values::ApprovalValues::default());
        let _guard = values.register("SUPER_LIVE_SECRET_9999");
        let redact = |text: &str| crate::core::handoff::redact_handoff_text(values.as_ref(), text);
        // The tail keeps the last 2,000 units: the cut lands 5 characters into the secret.
        let output = format!(
            "{}SUPER_LIVE_SECRET_9999{}",
            "a".repeat(100),
            "b".repeat(1983)
        );
        let item = |inline: Option<String>| goat2_contracts::TurnItem {
            id: goat2_contracts::ItemId::new("cmd"),
            thread_id: goat2_contracts::ThreadId::new("thr"),
            run_id: None,
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 1,
            status: goat2_contracts::TurnItemStatus::Completed,
            title: None,
            started_at: None,
            completed_at: None,
            updated_at: "2026-12-04T00:00:00Z".into(),
            body: goat2_contracts::TurnItemBody::CommandExecution {
                input: "deploy".into(),
                command_actions: None,
                output: inline,
                output_omitted: None,
                output_indicates_failure: None,
                exit_code: Some(0),
            },
        };
        for (inline, blob) in [(Some(output.clone()), None), (None, Some(output.as_str()))] {
            let message = crate::git_text_history::from_item(&item(inline), blob, &redact).unwrap();
            let text = redact(&message.text);
            assert!(!text.contains("LIVE_SECRET_9999"), "{text}");
            assert!(!text.contains("_SECRET_99"), "{text}");
        }
    }

    #[test]
    fn schema_rejects_invalid_generated_values() {
        use serde_json::json;
        let schema = json!({"type":"object", "required":["subject"], "properties":{"subject":{"type":"string"}}, "additionalProperties":false});
        assert!(super::valid_generated_value(
            &schema,
            &json!({"subject":"ok"})
        ));
        assert!(!super::valid_generated_value(
            &schema,
            &json!({"subject":42})
        ));
        assert!(!super::valid_generated_value(
            &schema,
            &json!({"subject":"ok", "extra":true})
        ));
    }
}
