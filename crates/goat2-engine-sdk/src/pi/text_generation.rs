//! One-shot structured text generation for Pi and OmO (`--mode rpc`), ported from GOAT v1
//! `packages/provider-pi/src/server/textGeneration.ts` and `mcpInjection.ts` (`buildPiRpcLaunch`
//! with `ephemeral: true, shortLived: true, disableExtensions: true, disableTools: true`).
//!
//! Launches an ephemeral, tool-less, extension-less `--mode rpc` process in an empty private temp
//! directory so it can never mutate the user's checkout or persist a session. Dropping the future
//! kills the child process group (`ChildProcess::drop`) and removes the temp directory.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use goat2_engine_api::{
    EngineError, MAX_SCHEMA_RETRIES, ProviderTarget, TextGenerationRequest,
    names_schema_enforcement_failure, retry_schema_failures_counting, schema_generation_message,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::session::{
    MODEL_SCOPE, PiFactory, PiProfile, base_launch, call_reason, capabilities, exit_when_idle,
    model_scope_missing, spawn,
};
use super::{LAUNCH_FLAG_OPTIONS, LAUNCH_VALUE_OPTIONS, resolve_launch_args};
use crate::jsonl::Inbound;

const THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// Empty private temp folder for ephemeral Pi/OmO text generation, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn create() -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        use std::hash::{BuildHasher, Hasher};
        let mut random = std::collections::hash_map::RandomState::new().build_hasher();
        random.write_u64(NEXT.fetch_add(1, Ordering::Relaxed));
        let name = format!(
            "goat2-pi-text-{}-{:016x}",
            std::process::id(),
            random.finish()
        );
        let dir = std::env::temp_dir().join(name);
        // The drop removes the folder whole, so one that is there already is never taken over.
        if std::fs::symlink_metadata(&dir).is_ok() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        // Private from the moment it exists, in a temp folder other accounts can write to too.
        goat2_engine_api::private_fs::create_private_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Strip extension and tool-selection flags only in option position, using the same option-arity
/// rules as [`resolve_launch_args`] so `[option, value]` pairs for unrelated value-taking options
/// (e.g. `["--system-prompt", "--tools"]`) are never corrupted.
/// Returns `(sanitized_args, has_offline_flag)`.
fn sanitize_text_generation_args(args: &[String]) -> (Vec<String>, bool) {
    let mut filtered = Vec::new();
    let mut has_offline = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if matches!(
            arg.as_str(),
            "--extension" | "-e" | "--tools" | "-t" | "--exclude-tools" | "-xt"
        ) {
            index += 2;
            continue;
        }
        if matches!(
            arg.as_str(),
            "--no-tools" | "-nt" | "--no-builtin-tools" | "-nbt"
        ) || arg.starts_with("--extension=")
            || arg.starts_with("-e=")
            || arg.starts_with("--tools=")
            || arg.starts_with("-t=")
            || arg.starts_with("--exclude-tools=")
            || arg.starts_with("-xt=")
        {
            index += 1;
            continue;
        }
        if LAUNCH_VALUE_OPTIONS.contains(&arg.as_str()) {
            filtered.push(arg.clone());
            if let Some(value) = args.get(index + 1) {
                filtered.push(value.clone());
            }
            index += 2;
            continue;
        }
        if LAUNCH_FLAG_OPTIONS.contains(&arg.as_str())
            || (arg.starts_with("--") && arg.contains('='))
        {
            if arg == "--offline" {
                has_offline = true;
            }
            filtered.push(arg.clone());
            index += 1;
            continue;
        }
        if arg.starts_with("--") {
            filtered.push(arg.clone());
            index += 1;
            if let Some(next) = args
                .get(index)
                .filter(|next| !next.starts_with('-') && !next.starts_with('@'))
            {
                filtered.push(next.clone());
                index += 1;
            }
            continue;
        }
        filtered.push(arg.clone());
        index += 1;
    }
    (filtered, has_offline)
}

/// Port of v1 `extractJsonObject` (`packages/shared/src/schemaJson.ts:187-233`).
pub(crate) fn extract_json_object(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return trimmed;
    }
    let Some(start) = trimmed.find('{') else {
        return trimmed;
    };
    let slice = &trimmed[start..];
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaping = false;
    for (idx, ch) in slice.char_indices() {
        if in_string {
            if escaping {
                escaping = false;
            } else if ch == '\\' {
                escaping = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return &slice[..=idx];
                }
            }
            _ => {}
        }
    }
    slice
}

/// Port of v1 `piTurnErrorDetail` (`provider-pi/src/server/textGeneration.ts:31-36`):
/// never echoes raw provider error text (can contain credentials), only a leading HTTP status.
fn turn_error_detail(error_message: Option<&str>, name: &str) -> EngineError {
    if error_message.is_some_and(names_schema_enforcement_failure) {
        return EngineError::SchemaEnforcement {
            message: schema_generation_message(name),
        };
    }
    let status = error_message.and_then(|msg| {
        let trimmed = msg.trim_start();
        let code = trimmed.get(..3)?;
        let valid = code.bytes().all(|b| b.is_ascii_digit())
            && (code.starts_with('4') || code.starts_with('5'))
            && trimmed
                .as_bytes()
                .get(3)
                .is_none_or(|b| !b.is_ascii_alphanumeric());
        valid.then_some(code)
    });
    match status {
        Some("401") => EngineError::Refused {
            reason: goat2_engine_api::RefusalReason::Auth,
            message: format!(
                "{name} could not generate text: the model provider returned HTTP 401."
            ),
        },
        Some("403") => EngineError::Refused {
            reason: goat2_engine_api::RefusalReason::Permission,
            message: format!(
                "{name} could not generate text: the model provider returned HTTP 403."
            ),
        },
        Some("429") => EngineError::Refused {
            reason: goat2_engine_api::RefusalReason::Quota,
            message: format!(
                "{name} could not generate text: the model provider returned HTTP 429."
            ),
        },
        Some(code) => EngineError::Transport(format!(
            "{name} could not generate text: the model provider returned HTTP {code}."
        )),
        None => EngineError::Transport(format!(
            "{name} could not generate text: the model provider reported an error."
        )),
    }
}

fn resolve_model_slug(slug: &str, inventory: Option<&Value>) -> Option<(String, String)> {
    if let Some(models) = inventory
        .and_then(|v| v.get("models"))
        .and_then(Value::as_array)
        && let Some(found) = models.iter().find_map(|m| {
            let p = m.get("provider")?.as_str()?;
            let id = m.get("id")?.as_str()?;
            (format!("{p}/{id}") == slug).then(|| (p.to_owned(), id.to_owned()))
        })
    {
        return Some(found);
    }
    slug.split_once('/')
        .filter(|(a, b)| !a.is_empty() && !b.is_empty())
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
}

/// [goat2_engine_api::EngineFactory::generate_text] for Pi and OmO.
pub(super) async fn generate(
    factory: &PiFactory,
    target: &ProviderTarget,
    request: TextGenerationRequest,
) -> Result<Value, EngineError> {
    let name = factory.profile().name();
    // Pi may also try again by itself: those failures use up the same limit.
    let failures = AtomicU32::new(0);
    retry_schema_failures_counting(request.timeout, &failures, |left| {
        let run = run(factory, target, request.clone(), &failures);
        async move {
            tokio::time::timeout(left, run).await.unwrap_or_else(|_| {
                Err(EngineError::Transport(format!("{name} request timed out.")))
            })
        }
    })
    .await
}

async fn run(
    factory: &PiFactory,
    target: &ProviderTarget,
    request: TextGenerationRequest,
    schema_failures: &AtomicU32,
) -> Result<Value, EngineError> {
    let profile = factory.profile();
    let name = profile.name();
    let raw_args = target
        .launch
        .as_ref()
        .map(|l| l.args.as_slice())
        .unwrap_or(&[]);
    let validated = resolve_launch_args(raw_args, name).map_err(EngineError::StartFailed)?;
    let (filtered, has_offline) = sanitize_text_generation_args(&validated);

    let binary = target
        .launch
        .as_ref()
        .and_then(|l| l.binary.clone())
        .unwrap_or_else(|| factory.binary().to_path_buf());

    let scratch = Scratch::create().map_err(|_| {
        EngineError::StartFailed(format!("Failed to prepare temporary directory for {name}."))
    })?;

    let mut launch = base_launch(binary);
    launch.cwd = Some(scratch.0.clone());
    launch.kill_grace = Duration::from_secs(1);
    if let Some(config) = &target.launch {
        launch
            .env_set
            .extend(config.env.iter().map(|(k, v)| (k.into(), v.into())));
    }
    exit_when_idle(&mut launch, profile);
    launch.env_set.retain(|(k, _)| {
        let key = k.to_string_lossy();
        !key.starts_with("GOAT_") && !key.starts_with("T3CODE_")
    });

    // v1 buildPiRpcLaunch (ephemeral, shortLived, disableExtensions, disableTools).
    launch
        .args
        .extend(["--mode".into(), "rpc".into(), "--no-session".into()]);
    launch.args.extend(filtered.into_iter().map(Into::into));
    if !has_offline {
        launch.args.push("--offline".into());
    }
    // Restrictions follow launch args so user flags cannot re-enable extensions or tools.
    launch
        .args
        .extend(["--no-extensions".into(), "--no-tools".into()]);

    super::probe::preflight(&mut launch, profile, target.launch.as_ref(), None).await?;
    let (mut process, client, mut inbound) = spawn(&launch)?;
    let result = run_session(profile, &client, &mut inbound, &request, schema_failures).await;
    process.shutdown().await;
    drop(scratch);
    result
}

async fn run_session(
    profile: PiProfile,
    client: &super::session::Client,
    inbound: &mut mpsc::UnboundedReceiver<Inbound>,
    request: &TextGenerationRequest,
    schema_failures: &AtomicU32,
) -> Result<Value, EngineError> {
    let name = profile.name();
    let model = request.model.trim();
    if !model.is_empty() && model != "default" {
        let inventory = client
            .call(json!({"type": "get_available_models"}))
            .await
            .ok();
        let Some((provider, model_id)) = resolve_model_slug(model, inventory.as_ref()) else {
            return Err(EngineError::StartFailed(format!(
                "{name} model must use provider/model format."
            )));
        };
        let mut set_model = json!({
            "type": "set_model",
            "provider": provider,
            "modelId": model_id,
        });
        if profile == PiProfile::Omo {
            let known = capabilities(client)
                .await
                .map_err(|error| EngineError::Transport(call_reason(name, &error)))?;
            if !known.contains(MODEL_SCOPE) {
                return Err(model_scope_missing(name));
            }
            set_model["scope"] = json!("session");
        }
        client.call(set_model).await.map_err(|_| {
            EngineError::Transport(format!(
                "{name} rejected the selected model for text generation."
            ))
        })?;
    }

    if let Some(thinking) = request
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|level| THINKING_LEVELS.contains(level))
    {
        // Best-effort for thinking level: ignore unsupported on older Pi/OmO versions.
        let mut set_level = json!({"type": "set_thinking_level", "level": thinking});
        if profile == PiProfile::Omo {
            set_level["scope"] = json!("turn");
        }
        let _ = client.call(set_level).await;
    }

    client
        .call(json!({"type": "prompt", "message": request.prompt}))
        .await
        .map_err(|_| EngineError::Transport(format!("{name} text generation prompt failed.")))?;

    let mut turn_error: Option<EngineError> = None;
    loop {
        match inbound.recv().await {
            Some(Inbound::Record(record)) => {
                let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
                if kind == "agent_settled" {
                    break;
                }
                if kind == "message_end"
                    && let Some(msg) = record.get("message")
                    && msg.get("role").and_then(Value::as_str) == Some("assistant")
                {
                    if super::failure::is_policy_refusal(msg) {
                        turn_error = Some(EngineError::Refused {
                            reason: goat2_engine_api::RefusalReason::Policy,
                            message: goat2_engine_api::policy_refusal_message(name),
                        });
                    } else if msg.get("stopReason").and_then(Value::as_str) == Some("error") {
                        let error = turn_error_detail(
                            msg.get("errorMessage").and_then(Value::as_str),
                            name,
                        );
                        if matches!(error, EngineError::SchemaEnforcement { .. })
                            && schema_failures.fetch_add(1, Ordering::Relaxed) >= MAX_SCHEMA_RETRIES
                        {
                            return Err(error);
                        }
                        turn_error = Some(error);
                    } else {
                        turn_error = None;
                    }
                }
            }
            Some(Inbound::Closed(_)) | None => {
                return Err(EngineError::Transport(format!(
                    "{name} exited before text generation completed."
                )));
            }
        }
    }

    if let Some(err) = turn_error {
        return Err(err);
    }

    let data = client
        .call(json!({"type": "get_last_assistant_text"}))
        .await
        .map_err(|_| EngineError::Transport(format!("{name} could not read generated output.")))?;
    let text = data
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if text.is_empty() {
        return Err(EngineError::Transport(format!(
            "{name} returned empty output."
        )));
    }
    let candidate = extract_json_object(text);
    serde_json::from_str(candidate)
        .map_err(|_| EngineError::Transport(format!("{name} returned invalid structured output.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_json_object_from_fences_and_prose() {
        assert_eq!(
            extract_json_object("Here:\n```json\n{\"title\":\"A {b}\",\"ok\":true}\n```"),
            r#"{"title":"A {b}","ok":true}"#
        );
    }

    #[test]
    fn strips_explicit_extensions_and_tool_selection_args() {
        let input: Vec<String> = [
            "--verbose",
            "--extension",
            "ext.ts",
            "-e=other.ts",
            "--tools",
            "bash",
            "-t=read",
            "--exclude-tools",
            "write",
            "--no-tools",
            "--offline",
        ]
        .map(String::from)
        .to_vec();
        let validated = resolve_launch_args(&input, "Pi").unwrap();
        let (cleaned, has_offline) = sanitize_text_generation_args(&validated);
        assert_eq!(cleaned, vec!["--verbose", "--offline"]);
        assert!(has_offline);
    }

    #[test]
    fn preserves_value_bearing_option_pairs_whose_values_match_stripped_flags() {
        let case_tools: Vec<String> = ["--system-prompt", "--tools", "--verbose"]
            .map(String::from)
            .to_vec();
        let validated = resolve_launch_args(&case_tools, "Pi").unwrap();
        let (cleaned, has_offline) = sanitize_text_generation_args(&validated);
        assert_eq!(cleaned, vec!["--system-prompt", "--tools", "--verbose"]);
        assert!(!has_offline);

        let case_ext: Vec<String> = ["--append-system-prompt", "-e", "--model", "openai/gpt-5"]
            .map(String::from)
            .to_vec();
        let validated = resolve_launch_args(&case_ext, "Pi").unwrap();
        let (cleaned, has_offline) = sanitize_text_generation_args(&validated);
        assert_eq!(
            cleaned,
            vec!["--append-system-prompt", "-e", "--model", "openai/gpt-5"]
        );
        assert!(!has_offline);

        // Mixed: preserves value-position `--tools`/`--offline` while stripping option-position `-e` & `--tools`.
        let mixed: Vec<String> = [
            "--system-prompt",
            "--offline",
            "-e",
            "ext.ts",
            "--append-system-prompt",
            "--tools",
            "--tools",
            "bash",
        ]
        .map(String::from)
        .to_vec();
        let validated = resolve_launch_args(&mixed, "Pi").unwrap();
        let (cleaned, has_offline) = sanitize_text_generation_args(&validated);
        assert_eq!(
            cleaned,
            vec![
                "--system-prompt",
                "--offline",
                "--append-system-prompt",
                "--tools",
            ]
        );
        assert!(
            !has_offline,
            "--offline as a value to --system-prompt is not the --offline flag"
        );
    }

    #[test]
    fn turn_error_detail_hides_raw_message_and_refuses_auth_and_rate_limits() {
        let auth = turn_error_detail(Some("401 Incorrect API key sk-secret-123"), "Pi");
        assert!(matches!(
            auth,
            EngineError::Refused {
                reason: goat2_engine_api::RefusalReason::Auth,
                ref message,
            } if message.contains("HTTP 401") && !message.contains("sk-secret")
        ));
        let generic = turn_error_detail(Some("raw error with Bearer secret-token"), "OmO");
        assert!(matches!(generic, EngineError::Transport(ref m) if !m.contains("secret-token")));
    }
}
