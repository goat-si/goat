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
    use goat2_contracts::{ServerProviderAuthStatus, ServerProviderState};
    let selection = host.inner.settings.get().text_generation_model_selection;
    if host
        .inner
        .providers
        .factory_for_start(selection.instance_id.as_str())
        .is_err()
    {
        return false;
    }
    host.inner.providers.current().is_some_and(|providers| {
        providers.iter().any(|provider| {
            provider.instance_id == selection.instance_id
                && provider.enabled
                && provider.probe.installed
                && matches!(
                    provider.probe.status,
                    ServerProviderState::Ready | ServerProviderState::Warning
                )
                && provider.probe.auth.status != ServerProviderAuthStatus::Unauthenticated
                && !provider.probe.models.iter().any(|model| {
                    model.slug == selection.model && model.supports_text_generation == Some(false)
                })
        })
    })
}

/// Collect bounded, historical thread messages away from the async executor.
pub(crate) async fn thread_context(
    host: &crate::core::Host,
    thread_id: &goat2_contracts::ThreadId,
) -> Option<String> {
    let card = host.store().card(thread_id)?;
    let title = card.title.to_string();
    let end = card.applied_seq + 1;
    let store = host.store().clone();
    let thread = thread_id.clone();
    tokio::task::spawn_blocking(move || {
        use crate::git_text_history::Message;
        use goat2_contracts::{DeliveryOutcome, InputId, InputSource, LogEvent};
        use std::collections::HashMap;
        let mut delivered: HashMap<InputId, (u64, String)> = HashMap::new();
        let mut edits: HashMap<InputId, String> = HashMap::new();
        let mut found = Vec::new();
        let mut text_bytes = 0usize;
        let mut before = end;
        'pages: for _ in 0..400 {
            let (lines, more) = store.read_page(&thread, before, 512).ok()?;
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
                                crate::core::instructions::with_message_sender_note(&sender, &text);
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
                                    String::from_utf8(store.read_blob(&thread, blob).ok()?).ok()?,
                                ),
                                None => None,
                            }
                        } else {
                            None
                        };
                        if let Some(message) =
                            crate::git_text_history::from_item(&done.item, blob.as_deref())
                        {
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
        Some(format!("{prefix}{history}"))
    })
    .await
    .ok()
    .flatten()
}

#[async_trait]
impl GitTextGenerator for EngineGitTextGenerator {
    async fn generate(
        &self,
        cwd: &Path,
        prompt: &str,
        output_schema: Value,
    ) -> Result<Value, GitActionError> {
        let failure = || GitActionError::Unavailable("Text generation failed.".into());
        let selection = self.settings.get().text_generation_model_selection;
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
        let result = host
            .inner
            .forge
            .git_run_action(
                StackedActionInput {
                    cwd: work,
                    action: GitStackedAction::Commit,
                    commit_message: None,
                    feature_branch: false,
                    branch_name: None,
                    file_paths: None,
                    pr_title: None,
                    pr_body: None,
                    pr_base_branch: None,
                    pr_draft: false,
                },
                None,
            )
            .await;
        assert!(result.is_ok());
        assert_eq!(factory.requests.lock().unwrap().len(), 1);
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
        host.inner
            .settings
            .update(|settings| {
                settings.text_generation_model_selection.instance_id = "missing-provider".into()
            })
            .unwrap();
        assert!(
            !crate::api::WsHost::host_status(&host)
                .unwrap()
                .git_text_generation
        );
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
