//! One-shot OpenCode 1 structured text generation.

use crate::{
    common::{
        failures::{FailureCategory, FailureSignal, failure_category, safe_failure},
        step_end::{StepFailure, error_names_schema_failure},
        text_generation::parse_json_reply,
    },
    runtime::http::Request,
    seam::TextParams,
};
use goat2_engine_api::{EngineError, RefusalReason, agent_memory_limit::MemoryLimit};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

struct Scratch(PathBuf);
impl Scratch {
    fn create() -> Result<Self, EngineError> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or_else(|| EngineError::Transport("OpenCode text generation failed.".into()))?;
        let root = PathBuf::from(home).join(".cache/goat2/scratch/opencode-native-v1io/text");
        std::fs::create_dir_all(&root)
            .map_err(|_| EngineError::Transport("OpenCode text generation failed.".into()))?;
        let dir = root.join(uuid::Uuid::new_v4().to_string());
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&dir)
            .map_err(|_| EngineError::Transport("OpenCode text generation failed.".into()))?;
        Ok(Self(dir))
    }
}

struct Cleanup {
    server: Option<super::server::V1Server>,
    session: Option<String>,
    abort: bool,
}
impl Cleanup {
    async fn finish(mut self) {
        if let Some(server) = self.server.take() {
            if let Some(id) = self.session.take() {
                if self.abort {
                    let _ = server
                        .http
                        .call(
                            Request::post(format!("/session/{id}/abort"))
                                .timeout(Duration::from_secs(5)),
                        )
                        .await;
                }
                let _ = server
                    .http
                    .call(Request::delete(format!("/session/{id}")).timeout(Duration::from_secs(5)))
                    .await;
            }
            server.server.close().await;
        }
    }
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            let session = self.session.take();
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move {
                    if let Some(id) = session {
                        let _ = server
                            .http
                            .call(
                                Request::post(format!("/session/{id}/abort"))
                                    .timeout(Duration::from_secs(5)),
                            )
                            .await;
                        let _ = server
                            .http
                            .call(
                                Request::delete(format!("/session/{id}"))
                                    .timeout(Duration::from_secs(5)),
                            )
                            .await;
                    }
                    server.server.close().await;
                });
            }
        }
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Port of `apps/engine-helper/src/engines/opencode/textGeneration.ts:94-219`.
pub(crate) async fn generate(params: TextParams) -> Result<Value, EngineError> {
    let timeout = if params.timeout.is_zero() {
        Duration::from_secs(180)
    } else {
        params.timeout
    };
    goat2_engine_api::retry_schema_failures(timeout, |timeout| {
        attempt(TextParams {
            timeout,
            ..params.clone()
        })
    })
    .await
}

/// One generation within `params.timeout`, its server and session gone when it returns.
async fn attempt(params: TextParams) -> Result<Value, EngineError> {
    let model = params.model.trim();
    let Some((provider, model_id)) = model
        .split_once('/')
        .filter(|(a, b)| !a.is_empty() && !b.is_empty())
    else {
        return Err(EngineError::NotAllowed(
            "OpenCode model selection must use the 'provider/model' format.".into(),
        ));
    };
    let scratch = Scratch::create()?;
    let timed = async {
        let server = super::server::open(
            scratch.0.clone(),
            params.launch.clone(),
            params.external.clone(),
            &[],
            MemoryLimit::None,
        )
        .await?;
        let mut cleanup = Cleanup {
            server: Some(server),
            session: None,
            abort: false,
        };
        let Some(server) = cleanup.server.as_ref() else {
            return Err(EngineError::Transport(
                "OpenCode text generation failed.".into(),
            ));
        };
        let created = server.http.call(Request::post("/session").json(json!({"title":"GOAT text generation","permission":[{"permission":"*","pattern":"*","action":"deny"}]}))).await;
        let result = match created {
            Ok(session) => {
                if let Some(id) = session
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                {
                    let encoded = id
                        .bytes()
                        .map(|b| {
                            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                                char::from(b).to_string()
                            } else {
                                format!("%{b:02X}")
                            }
                        })
                        .collect::<String>();
                    cleanup.session = Some(encoded.clone());
                    cleanup.abort = true;
                    let mut body = json!({"model":{"providerID":provider,"modelID":model_id},"tools":{"*":false},"parts":[{"type":"text","text":params.prompt}]});
                    if let Some(variant) = params
                        .reasoning_effort
                        .as_deref()
                        .map(str::trim)
                        .filter(|v| !v.is_empty() && *v != "goat:default")
                    {
                        body["variant"] = json!(variant);
                    }
                    let request = server
                        .http
                        .call(Request::post(format!("/session/{encoded}/message")).json(body));
                    let answer = tokio::select! {
                        result = request => result.map_err(|_| EngineError::Transport("OpenCode text generation failed.".into())).and_then(decode_reply),
                        _ = server.server.exited() => Err(EngineError::Transport("OpenCode server exited unexpectedly.".into())),
                    };
                    cleanup.abort = answer.is_err();
                    answer
                } else {
                    Err(EngineError::Transport(
                        "OpenCode session.create returned no session payload.".into(),
                    ))
                }
            }
            Err(_) => Err(EngineError::Transport(
                "OpenCode text generation failed.".into(),
            )),
        };
        cleanup.finish().await;
        result
    };
    tokio::time::timeout(params.timeout, timed)
        .await
        .unwrap_or_else(|_| {
            Err(EngineError::Transport(
                "OpenCode text generation timed out.".into(),
            ))
        })
}

fn schema_failed() -> EngineError {
    EngineError::SchemaEnforcement {
        message: goat2_engine_api::schema_generation_message("OpenCode"),
    }
}

fn decode_reply(reply: Value) -> Result<Value, EngineError> {
    let parts = reply.get("parts").and_then(Value::as_array);
    if parts
        .into_iter()
        .flatten()
        .any(|part| part.get("type").and_then(Value::as_str) == Some("tool"))
    {
        return Err(EngineError::Transport(
            "OpenCode attempted a tool during text generation.".into(),
        ));
    }
    if let Some(error) = reply
        .pointer("/info/error")
        .filter(|value| value.is_object())
    {
        if error_names_schema_failure(error) {
            return Err(schema_failed());
        }
        let status = error
            .pointer("/data/statusCode")
            .and_then(Value::as_u64)
            .and_then(|n| u16::try_from(n).ok());
        let name = error.get("name").and_then(Value::as_str);
        let category = failure_category(&FailureSignal {
            status,
            name,
            kind: error.get("type").and_then(Value::as_str),
            text: error.pointer("/data/message").and_then(Value::as_str),
        });
        if let Some(category) = category {
            let (message, _, _) = safe_failure("OpenCode", category);
            return Err(match category {
                FailureCategory::Auth => EngineError::Refused {
                    reason: RefusalReason::Auth,
                    message,
                },
                FailureCategory::UsageLimit => EngineError::Refused {
                    reason: RefusalReason::Quota,
                    message,
                },
                FailureCategory::SchemaEnforcement => schema_failed(),
                _ => EngineError::Transport(message),
            });
        }
        let message = match name {
            Some("ContextOverflowError") => {
                "The prompt is too long for the selected model's context window.".to_owned()
            }
            Some("MessageAbortedError") => "OpenCode stopped the generation.".to_owned(),
            _ => status
                .map(|s| format!("The model provider failed the request (HTTP {s})."))
                .unwrap_or_else(|| "OpenCode could not generate the text.".into()),
        };
        return Err(EngineError::Transport(message));
    }
    let last_step = parts
        .into_iter()
        .flatten()
        .rfind(|part| part.get("type").and_then(Value::as_str) == Some("step-finish"))
        .and_then(|part| {
            let field = |key: &str| part.get(key).and_then(Value::as_str);
            StepFailure::of(field("reason"), field("rawFinish"))
        });
    match last_step {
        Some(StepFailure::Schema) => return Err(schema_failed()),
        Some(StepFailure::Error) => {
            return Err(EngineError::Transport(
                "OpenCode could not generate the text.".into(),
            ));
        }
        None => {}
    }
    let text = parts
        .into_iter()
        .flatten()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect::<String>();
    parse_json_reply(&text, "OpenCode").map_err(EngineError::Transport)
}

#[cfg(test)]
#[path = "text_generation_tests.rs"]
mod tests;
