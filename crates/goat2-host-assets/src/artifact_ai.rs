//! P3 `IsolatedTextCompletion`: the text-only model call an artifact with `capabilities.ai` may
//! make (`docs/design/artifacts-p2-p4.md` section 3).
//!
//! It runs only when the provider driver proves, from the launch it would make, that the model has
//! no tools, MCP servers, file or shell access or hooks and works in a private empty folder
//! ([goat2_engine_api::EngineFactory::text_completion_isolation] and
//! [goat2_engine_api::TextCompletionIsolation::is_tool_free]). Every other provider is refused
//! before any call (`provider_not_isolated`). A guest viewer (a published copy) or an offline
//! viewer (an offline snapshot) has no live channel to a model: it gets `no_live_channel` and no
//! call is made.

use std::path::PathBuf;
use std::time::Duration;

use goat2_contracts::{ArtifactCapabilities, ArtifactSnapshotErrorCode as Code};
use goat2_engine_api::{EngineFactory, ProviderTarget, TextGenerationRequest};
use serde_json::{Value, json};

use crate::artifact_snapshot::{SnapshotError, refuse};

/// Largest prompt an artifact may send, in UTF-8 bytes.
pub const MAX_PROMPT_BYTES: usize = 64 * 1024;
/// Longest a completion may run.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(120);

/// Where the artifact asking for a completion is being viewed.
pub enum CompletionChannel<'a> {
    /// In the owner's GOAT, with a provider to run on.
    Live {
        factory: &'a dyn EngineFactory,
        target: &'a ProviderTarget,
    },
    /// A guest reading a published copy.
    Guest,
    /// An owner device showing an offline snapshot with no connection.
    Offline,
}

/// One completion.
#[derive(Debug, Clone)]
pub struct IsolatedCompletionRequest {
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub prompt: String,
    /// A private, empty folder the caller made for this call.
    pub cwd: PathBuf,
    pub timeout: Duration,
}

/// The answer schema: one string.
fn answer_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "text": { "type": "string" } },
        "required": ["text"],
        "additionalProperties": false
    })
}

/// The tool-free text completion bridge.
pub struct IsolatedTextCompletion;

impl IsolatedTextCompletion {
    /// Whether `channel` may run a completion for an artifact with `capabilities`, checked
    /// without calling the model. The same checks [Self::complete] makes first.
    pub fn admit(
        capabilities: &ArtifactCapabilities,
        channel: &CompletionChannel<'_>,
    ) -> Result<(), SnapshotError> {
        if !capabilities.ai {
            return Err(refuse(
                Code::AiNotDeclared,
                "this artifact did not ask for AI",
            ));
        }
        let (factory, target) = match channel {
            CompletionChannel::Live { factory, target } => (*factory, *target),
            CompletionChannel::Guest | CompletionChannel::Offline => {
                return Err(refuse(
                    Code::NoLiveChannel,
                    "AI is not available here: this copy has no live connection to a model",
                ));
            }
        };
        match factory.text_completion_isolation(target) {
            Some(isolation) if isolation.is_tool_free() => Ok(()),
            _ => Err(refuse(
                Code::ProviderNotIsolated,
                "this provider cannot prove it answers without tools",
            )),
        }
    }

    /// Runs one completion and returns the model's text.
    pub async fn complete(
        capabilities: &ArtifactCapabilities,
        channel: CompletionChannel<'_>,
        request: IsolatedCompletionRequest,
    ) -> Result<String, SnapshotError> {
        Self::admit(capabilities, &channel)?;
        let CompletionChannel::Live { factory, target } = channel else {
            return Err(refuse(Code::NoLiveChannel, "no live channel"));
        };
        if request.prompt.trim().is_empty() || request.prompt.len() > MAX_PROMPT_BYTES {
            return Err(refuse(
                Code::InvalidRequest,
                "the prompt is empty or longer than 64 KiB",
            ));
        }
        let answer = factory
            .generate_text_isolated(
                target,
                TextGenerationRequest {
                    thread_id: None,
                    model: request.model,
                    reasoning_effort: request.reasoning_effort,
                    prompt: request.prompt,
                    output_schema: answer_schema(),
                    cwd: request.cwd,
                    timeout: request.timeout.min(MAX_TIMEOUT),
                },
            )
            .await
            .map_err(|error| match error {
                // The driver re-checked the launch it was about to make and it was not tool-free.
                goat2_engine_api::EngineError::Unsupported(_) => refuse(
                    Code::ProviderNotIsolated,
                    "this provider cannot prove it answers without tools",
                ),
                _ => refuse(Code::ProviderFailed, "the model did not answer"),
            })?;
        answer
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| refuse(Code::ProviderFailed, "the model's answer had no text"))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use goat2_contracts::ProviderInstanceId;
    use goat2_engine_api::{EngineError, EngineHandle, SessionSpec, TextCompletionIsolation};

    use super::*;

    /// A driver that reports a fixed isolation and records whether the model was called.
    struct FakeDriver {
        isolation: Option<TextCompletionIsolation>,
        /// The launch-time re-check fails (a managed MCP config appeared after admission).
        refuse_at_launch: bool,
        calls: Mutex<Vec<TextGenerationRequest>>,
    }

    #[async_trait::async_trait]
    impl EngineFactory for FakeDriver {
        async fn start(&self, _spec: SessionSpec) -> Result<EngineHandle, EngineError> {
            Err(EngineError::Unsupported("start".into()))
        }
        fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
            unimplemented!("not used by the bridge")
        }
        async fn generate_text(
            &self,
            _target: &ProviderTarget,
            _request: TextGenerationRequest,
        ) -> Result<Value, EngineError> {
            panic!("the bridge must call generate_text_isolated");
        }
        async fn generate_text_isolated(
            &self,
            _target: &ProviderTarget,
            request: TextGenerationRequest,
        ) -> Result<Value, EngineError> {
            if self.refuse_at_launch {
                return Err(EngineError::Unsupported("not tool-free now".into()));
            }
            self.calls.lock().unwrap().push(request);
            Ok(json!({"text": "answer"}))
        }
        fn text_completion_isolation(
            &self,
            _target: &ProviderTarget,
        ) -> Option<TextCompletionIsolation> {
            self.isolation.clone()
        }
    }

    fn driver(isolation: Option<TextCompletionIsolation>) -> FakeDriver {
        FakeDriver {
            isolation,
            refuse_at_launch: false,
            calls: Mutex::new(Vec::new()),
        }
    }

    fn tool_free() -> TextCompletionIsolation {
        TextCompletionIsolation {
            private_empty_cwd: true,
            ..Default::default()
        }
    }

    fn target() -> ProviderTarget {
        ProviderTarget {
            instance_id: ProviderInstanceId::from("claude"),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }
    }

    fn request() -> IsolatedCompletionRequest {
        IsolatedCompletionRequest {
            model: "m".into(),
            reasoning_effort: None,
            prompt: "summarise".into(),
            cwd: PathBuf::from("/nonexistent-private"),
            timeout: Duration::from_secs(600),
        }
    }

    const AI: ArtifactCapabilities = ArtifactCapabilities {
        ai: true,
        storage: false,
        offline_snapshot: false,
        share: false,
    };

    #[tokio::test]
    async fn a_proven_tool_free_driver_answers_with_text_only() {
        let fake = driver(Some(tool_free()));
        let target = target();
        let text = IsolatedTextCompletion::complete(
            &AI,
            CompletionChannel::Live {
                factory: &fake,
                target: &target,
            },
            request(),
        )
        .await
        .unwrap();
        assert_eq!(text, "answer");
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].thread_id, None);
        assert_eq!(calls[0].timeout, MAX_TIMEOUT);
        assert_eq!(calls[0].output_schema["required"], json!(["text"]));
    }

    #[tokio::test]
    async fn drivers_that_prove_nothing_or_expose_any_tool_are_refused_before_a_call() {
        let tools = TextCompletionIsolation {
            tools: vec!["Bash".into()],
            ..tool_free()
        };
        let mcp = TextCompletionIsolation {
            mcp_servers: true,
            ..tool_free()
        };
        let files = TextCompletionIsolation {
            file_access: true,
            ..tool_free()
        };
        let shell = TextCompletionIsolation {
            shell: true,
            ..tool_free()
        };
        let hooks = TextCompletionIsolation {
            hooks: true,
            ..tool_free()
        };
        let shared_cwd = TextCompletionIsolation {
            private_empty_cwd: false,
            ..tool_free()
        };
        for isolation in [
            None,
            Some(tools),
            Some(mcp),
            Some(files),
            Some(shell),
            Some(hooks),
            Some(shared_cwd),
        ] {
            let fake = driver(isolation.clone());
            let target = target();
            let err = IsolatedTextCompletion::complete(
                &AI,
                CompletionChannel::Live {
                    factory: &fake,
                    target: &target,
                },
                request(),
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, Code::ProviderNotIsolated, "{isolation:?}");
            assert!(fake.calls.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn guest_and_offline_viewers_get_the_no_live_channel_answer() {
        for channel in [CompletionChannel::Guest, CompletionChannel::Offline] {
            let err = IsolatedTextCompletion::complete(&AI, channel, request())
                .await
                .unwrap_err();
            assert_eq!(err.code, Code::NoLiveChannel);
        }
    }

    #[tokio::test]
    async fn an_artifact_without_the_ai_capability_or_with_a_bad_prompt_is_refused() {
        let fake = driver(Some(tool_free()));
        let target = target();
        let err = IsolatedTextCompletion::complete(
            &ArtifactCapabilities::default(),
            CompletionChannel::Live {
                factory: &fake,
                target: &target,
            },
            request(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, Code::AiNotDeclared);
        for prompt in [" ".to_owned(), "x".repeat(MAX_PROMPT_BYTES + 1)] {
            let err = IsolatedTextCompletion::complete(
                &AI,
                CompletionChannel::Live {
                    factory: &fake,
                    target: &target,
                },
                IsolatedCompletionRequest {
                    prompt,
                    ..request()
                },
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, Code::InvalidRequest);
        }
        assert!(fake.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_launch_that_stops_being_tool_free_after_admission_is_refused() {
        let fake = FakeDriver {
            refuse_at_launch: true,
            ..driver(Some(tool_free()))
        };
        let target = target();
        let err = IsolatedTextCompletion::complete(
            &AI,
            CompletionChannel::Live {
                factory: &fake,
                target: &target,
            },
            request(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, Code::ProviderNotIsolated);
        assert!(fake.calls.lock().unwrap().is_empty());
    }
}
