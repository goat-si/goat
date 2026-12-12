//! Sandboxed multi-turn Agentic Dreaming session driver & ephemeral loopback MCP server.
//!
//! Each Dreaming run binds a short-lived `127.0.0.1:0` HTTP MCP server protected by a single-use
//! 256-bit Bearer token and exposes strictly four memory-only tools (`memory_list`, `memory_read`,
//! `memory_search`, `memory_edit`) wired to [`DreamMemorySandbox`]. The engine session runs inside
//! a fresh empty temporary `cwd` under [`RuntimeMode::ApprovalRequired`] with zero external MCP
//! servers, zero ambient skills, and `native_subagent_limit = Some(0)`. Every approval request
//! outside the 4 allowed memory MCP tools is immediately declined.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header::AUTHORIZATION},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use goat2_contracts::{
    EngineConfig, InputId, ModelSelection, ProviderInstanceId, ProviderRequestKind, RequestKind,
    RequestOutcome, RuntimeMode, ThreadId, TurnItem, TurnItemBody,
};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineInput, EngineInputKind, Instructions, McpEndpoint,
    ProviderTarget, RequestAnswer, SessionSkills, SessionSpec, TextGenerationRequest, TurnOutcome,
    TurnSettings, TurnStartResult,
};
use rmcp::{
    ErrorData, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::{RequestContext, RoleServer},
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
    },
};
use serde_json::{Map, Value, json};

use super::{
    AgenticDreamOutput, AgenticDreamRequest, DreamExecutionTier, DreamMemorySandbox,
    DreamSemanticError, DreamSemanticProposal, DreamSemanticRequest,
    build_agentic_dream_system_prompt, build_agentic_dream_turn_prompt,
    build_dream_semantic_prompt, dream_semantic_output_schema, parse_dream_semantic_response,
};

const ALLOWED_DREAM_MCP_TOOLS: &[&str] =
    &["memory_list", "memory_read", "memory_search", "memory_edit"];
/// Hard uncached input token ceiling per Agentic Dreaming run (cost runaway guard).
const DREAM_AGENTIC_MAX_UNCACHED_TOKENS: u64 = 250_000;

/// Empty private temporary directory removed automatically when dropped.
struct EmptyScratchDir(PathBuf);

impl EmptyScratchDir {
    fn create(prefix: &str) -> Result<Self, DreamSemanticError> {
        let path = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir(&path).map_err(|_| DreamSemanticError::ModelFailure {
            reason: "dream_scratch_dir_unavailable".to_owned(),
        })?;
        Ok(Self(path))
    }
}

impl Drop for EmptyScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs the legacy 1-turn tool-disabled semantic consolidator inside a fresh empty temp `cwd`.
pub async fn run_semantic_consolidation_with_factory(
    factory: Arc<dyn EngineFactory>,
    target: ProviderTarget,
    model_id: String,
    req: DreamSemanticRequest,
    validate_schema: impl FnOnce(&Value, &Value) -> bool,
) -> Result<DreamSemanticProposal, DreamSemanticError> {
    let empty_cwd = EmptyScratchDir::create("goat2-dream-scratch")?;
    let schema = dream_semantic_output_schema();
    let timeout = req.bounds.timeout.max(Duration::from_secs(1));
    let text_req = TextGenerationRequest {
        thread_id: None,
        model: model_id,
        reasoning_effort: None,
        prompt: build_dream_semantic_prompt(&req),
        output_schema: schema.clone(),
        cwd: empty_cwd.0.clone(),
        timeout,
    };
    let answer = tokio::time::timeout(timeout, factory.generate_text(&target, text_req))
        .await
        .map_err(|_| DreamSemanticError::ModelFailure {
            reason: "semantic_generation_timeout".to_owned(),
        })?
        .map_err(|_| DreamSemanticError::ModelFailure {
            reason: "semantic_generation_failed".to_owned(),
        })?;
    if !validate_schema(&schema, &answer) {
        return Err(DreamSemanticError::PolicyViolation {
            reason: "semantic_output_schema_mismatch".to_owned(),
        });
    }
    parse_dream_semantic_response(&answer)
}

/// Generates a 256-bit cryptographically random hex bearer token.
fn generate_ephemeral_token() -> String {
    let mut bytes = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rng(), &mut bytes);
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Clone)]
struct DreamMcpAuth {
    expected_token: Arc<String>,
}

async fn dream_mcp_auth(
    axum::extract::State(state): axum::extract::State<DreamMcpAuth>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let Some(token) = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !constant_time_eq(token.as_bytes(), state.expected_token.as_bytes()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(req).await
}

#[derive(Clone)]
struct DreamSandboxMcpServer {
    sandbox: Arc<DreamMemorySandbox>,
    consecutive_errors: Arc<AtomicU32>,
}

impl DreamSandboxMcpServer {
    fn new(sandbox: Arc<DreamMemorySandbox>) -> Self {
        Self {
            sandbox,
            consecutive_errors: Arc::new(AtomicU32::new(0)),
        }
    }

    fn tool_definitions() -> Vec<Tool> {
        let list_schema = json!({
            "type": "object",
            "properties": {
                "prefix": {
                    "type": "string",
                    "description": "Optional directory prefix filter (e.g. 'entities/' or 'playbooks/')."
                }
            },
            "additionalProperties": false
        });
        let read_schema = json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Relative markdown path inside the memory root (e.g. 'USER.md', 'MEMORY.md', 'entities/goat.md')."
                }
            },
            "required": ["path"],
            "additionalProperties": false
        });
        let search_schema = json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Keyword or phrase to search across existing memory pages."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 12,
                    "description": "Maximum number of matching pages to return (default 8)."
                }
            },
            "required": ["query"],
            "additionalProperties": false
        });
        let edit_schema = json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Relative target memory page path (USER.md, MEMORY.md, or <category>/<slug>.md)."
                },
                "content": {
                    "type": "string",
                    "description": "Full updated markdown content for the target page."
                },
                "summary": {
                    "type": "string",
                    "description": "Optional one-line summary of what changed."
                }
            },
            "required": ["path", "content"],
            "additionalProperties": false
        });

        let to_obj =
            |val: Value| -> Map<String, Value> { val.as_object().cloned().unwrap_or_default() };

        vec![
            Tool::new(
                "memory_list",
                "List existing markdown pages in the user's memory tree with byte sizes.",
                to_obj(list_schema),
            ),
            Tool::new(
                "memory_read",
                "Read the current content (including staged edits from this run) of a memory page.",
                to_obj(read_schema),
            ),
            Tool::new(
                "memory_search",
                "Search existing memory pages for matching lines and return paths with snippets.",
                to_obj(search_schema),
            ),
            Tool::new(
                "memory_edit",
                "Stage a validated update to a memory page. Enforces taxonomy slugs, secret/PII scrubbing, forget tombstones, L1 char budgets, and the claim-level diff gate (zero silent Current drops or History deletions).",
                to_obj(edit_schema),
            ),
        ]
    }

    fn json_ok(payload: Value) -> CallToolResponse {
        let text = payload.to_string();
        let mut res = CallToolResult::success(vec![ContentBlock::text(text)]);
        res.structured_content = Some(payload);
        res.into()
    }

    fn json_err(message: impl Into<String>) -> CallToolResponse {
        let msg = message.into();
        let payload = json!({ "error": msg });
        let mut res = CallToolResult::success(vec![ContentBlock::text(payload.to_string())]);
        res.structured_content = Some(payload);
        res.is_error = Some(true);
        res.into()
    }
}

impl ServerHandler for DreamSandboxMcpServer {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::default();
        info.capabilities = ServerCapabilities::builder().enable_tools().build();
        info
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(Self::tool_definitions()))
    }

    async fn call_tool(
        &self,
        req: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if self.consecutive_errors.load(Ordering::Acquire) >= 6 {
            return Ok(Self::json_err(
                "dream_consecutive_error_limit: too many consecutive tool errors; stop editing and conclude.",
            ));
        }

        let args = req.arguments.unwrap_or_default();
        let outcome: Result<Value, String> = match req.name.as_ref() {
            "memory_list" => {
                let prefix = args
                    .get("prefix")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.sandbox.list_files(prefix).await
            }
            "memory_read" => {
                let path = args
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                self.sandbox.read_file(path).await
            }
            "memory_search" => {
                let query = args
                    .get("query")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let limit = args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .map(|n| n.clamp(1, 12) as usize);
                self.sandbox.search(query, limit).await
            }
            "memory_edit" => {
                let path = args
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let content = args
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let summary = args
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.sandbox.propose_edit(path, content, summary).await
            }
            other => Err(format!(
                "tool '{other}' is not permitted in the dreaming sandbox"
            )),
        };

        match outcome {
            Ok(val) => {
                self.consecutive_errors.store(0, Ordering::Release);
                Ok(Self::json_ok(val))
            }
            Err(err) => {
                self.consecutive_errors.fetch_add(1, Ordering::AcqRel);
                Ok(Self::json_err(err))
            }
        }
    }
}

struct EphemeralDreamMcpHandle {
    endpoint: McpEndpoint,
    server_task: tokio::task::JoinHandle<()>,
}

impl Drop for EphemeralDreamMcpHandle {
    fn drop(&mut self) {
        self.server_task.abort();
    }
}

async fn spawn_ephemeral_dream_mcp_server(
    sandbox: Arc<DreamMemorySandbox>,
) -> Result<EphemeralDreamMcpHandle, DreamSemanticError> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|_| DreamSemanticError::ModelFailure {
            reason: "agentic_mcp_bind_failed".to_owned(),
        })?;
    let addr = listener
        .local_addr()
        .map_err(|_| DreamSemanticError::ModelFailure {
            reason: "agentic_mcp_addr_failed".to_owned(),
        })?;
    let token = generate_ephemeral_token();
    let mcp_server = DreamSandboxMcpServer::new(sandbox);

    let service = StreamableHttpService::new(
        move || Ok(mcp_server.clone()),
        Arc::new(NeverSessionManager::default()),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true),
    );
    let auth_state = DreamMcpAuth {
        expected_token: Arc::new(token.clone()),
    };
    let router = Router::new()
        .route_service("/mcp", service)
        .layer(middleware::from_fn_with_state(auth_state, dream_mcp_auth));

    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    Ok(EphemeralDreamMcpHandle {
        endpoint: McpEndpoint {
            url: format!("http://127.0.0.1:{}/mcp", addr.port()),
            bearer_token: token,
        },
        server_task,
    })
}

/// Checks whether a candidate tool name token matches one of the 4 allowed memory sandbox tools
/// on the built-in `goat` MCP server (and nothing else).
pub fn matches_allowed_dream_tool_name(raw: &str) -> bool {
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }
    for allowed in ALLOWED_DREAM_MCP_TOOLS {
        if normalized == format!("mcp__goat__{allowed}")
            || normalized == format!("goat__{allowed}")
            || normalized == format!("goat:{allowed}")
            || normalized == format!("goat/{allowed}")
            || normalized == format!("goat.{allowed}")
        {
            return true;
        }
    }
    false
}

/// Fail-closed permission gate for Dreaming engine approval requests (defense in depth behind
/// each driver's `start_strict_mcp_session` isolation).
pub fn is_allowed_dream_permission_request(
    kind: &RequestKind,
    summary: &str,
    item: Option<&TurnItem>,
) -> bool {
    if !matches!(kind, RequestKind::Approval) {
        return false;
    }
    if let Some(turn_item) = item {
        match &turn_item.body {
            TurnItemBody::ApprovalRequest {
                request_kind,
                prompt,
                ..
            } => {
                if !matches!(
                    request_kind,
                    ProviderRequestKind::Permission
                        | ProviderRequestKind::McpElicitation
                        | ProviderRequestKind::Command
                ) {
                    return false;
                }
                if let Some(prompt_text) = prompt
                    && is_single_allowed_tool_text(prompt_text)
                {
                    return true;
                }
            }
            _ => return false,
        }
    }
    is_single_allowed_tool_text(summary)
}

fn is_single_allowed_tool_text(text: &str) -> bool {
    let trimmed = text.trim();
    if matches_allowed_dream_tool_name(trimmed) {
        return true;
    }
    for prefix in ["use tool ", "run tool ", "call tool ", "mcp tool ", "tool "] {
        if let Some(rest) = trimmed.to_ascii_lowercase().strip_prefix(prefix)
            && matches_allowed_dream_tool_name(rest.trim())
        {
            return true;
        }
    }
    false
}

/// Executes one bounded, sandboxed multi-turn Agentic Dreaming session using a resolved
/// [`EngineFactory`] and [`ProviderTarget`].
pub async fn run_agentic_dream_with_factory(
    factory: Arc<dyn EngineFactory>,
    target: ProviderTarget,
    req: AgenticDreamRequest,
) -> Result<AgenticDreamOutput, DreamSemanticError> {
    let started = Instant::now();
    if req.cancel_flag.load(Ordering::SeqCst) {
        return Err(DreamSemanticError::Cancelled);
    }
    if !factory.supports_strict_mcp_session() {
        return Err(DreamSemanticError::PolicyViolation {
            reason: "provider_lacks_strict_mcp_sandbox".to_owned(),
        });
    }
    let (provider_instance_id, model_id) = match &req.tier {
        DreamExecutionTier::Tier1AutoProvider {
            provider_instance_id,
            model_id,
            ..
        }
        | DreamExecutionTier::Tier2PinnedOverride {
            provider_instance_id,
            model_id,
        } => (provider_instance_id.clone(), model_id.clone()),
        DreamExecutionTier::Tier0Deterministic => {
            return Err(DreamSemanticError::ModelFailure {
                reason: "agentic_called_with_tier0".to_owned(),
            });
        }
    };

    let timeout = req.bounds.timeout.max(Duration::from_secs(5));
    let deadline = tokio::time::Instant::now() + timeout;

    let empty_cwd = EmptyScratchDir::create("goat2-dream-agentic")?;
    let mcp_handle = spawn_ephemeral_dream_mcp_server(Arc::clone(&req.sandbox)).await?;

    let model_selection = ModelSelection {
        instance_id: ProviderInstanceId::new(provider_instance_id.clone()),
        model: model_id.clone(),
        options: req.pinned_options.clone(),
    };
    let thread_id = ThreadId::new(format!("dream-{}", uuid::Uuid::new_v4()));
    let engine_config = EngineConfig {
        interaction_mode: None,
        provider_instance_id: ProviderInstanceId::new(provider_instance_id),
        model_selection: model_selection.clone(),
        runtime_mode: RuntimeMode::ApprovalRequired,
        cwd: empty_cwd.0.to_string_lossy().into_owned(),
    };
    let mut spec = SessionSpec::new(thread_id, engine_config, mcp_handle.endpoint.clone());
    spec.instance = Some(target);
    spec.external_mcp_servers = Vec::new();
    spec.native_subagent_limit = Some(0);
    spec.skills = SessionSkills::default();
    spec.instructions = Some(Instructions {
        append_system_prompt: Some(build_agentic_dream_system_prompt(&req.today)),
        first_message_preamble: None,
    });

    let allowed_tools: Vec<String> = ALLOWED_DREAM_MCP_TOOLS
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    let start_wait = Duration::from_secs(30)
        .min(deadline.saturating_duration_since(tokio::time::Instant::now()));
    let mut handle = tokio::select! {
        biased;
        _ = req.cancel_notify.notified() => {
            return Err(DreamSemanticError::Cancelled);
        }
        res = tokio::time::timeout(
            start_wait,
            factory.start_strict_mcp_session(spec, allowed_tools),
        ) => {
            res.map_err(|_| DreamSemanticError::ModelFailure {
                reason: "agentic_session_start_timeout".to_owned(),
            })?
            .map_err(|err| DreamSemanticError::ModelFailure {
                reason: format!("agentic_session_start_failed:{err}"),
            })?
        }
    };
    if req.cancel_flag.load(Ordering::SeqCst) {
        let _ = tokio::time::timeout(Duration::from_secs(5), handle.session.shutdown()).await;
        return Err(DreamSemanticError::Cancelled);
    }

    let turn_prompt = build_agentic_dream_turn_prompt(&req);
    let turn_input = vec![EngineInput {
        kind: EngineInputKind::Prompt,
        input_id: InputId::new(format!("dream-in-{}", uuid::Uuid::new_v4())),
        text: turn_prompt,
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        attachments: Vec::new(),
    }];
    let turn_settings = TurnSettings::new(model_selection, RuntimeMode::ApprovalRequired);
    let turn_start_wait = Duration::from_secs(20)
        .min(deadline.saturating_duration_since(tokio::time::Instant::now()));
    let start_res = tokio::select! {
        biased;
        _ = req.cancel_notify.notified() => {
            let _ = tokio::time::timeout(Duration::from_secs(5), handle.session.shutdown()).await;
            return Err(DreamSemanticError::Cancelled);
        }
        res = tokio::time::timeout(
            turn_start_wait,
            handle.session.start_turn(turn_input, &turn_settings),
        ) => res,
    };

    let active_turn_id = match start_res {
        Ok(TurnStartResult::Accepted { turn_id }) => turn_id,
        Ok(TurnStartResult::Declined { reason })
        | Ok(TurnStartResult::RefusedUnowned { reason })
        | Ok(TurnStartResult::Unknown { reason }) => {
            let _ = tokio::time::timeout(Duration::from_secs(5), handle.session.shutdown()).await;
            return Err(DreamSemanticError::ModelFailure {
                reason: format!("agentic_turn_start_rejected:{reason}"),
            });
        }
        Err(_) => {
            let _ = tokio::time::timeout(Duration::from_secs(5), handle.session.shutdown()).await;
            return Err(DreamSemanticError::ModelFailure {
                reason: "agentic_turn_start_timeout".to_owned(),
            });
        }
    };

    let mut turns: u32 = 1;
    let mut input_tokens: Option<u64> = None;
    let mut output_tokens: Option<u64> = None;
    let mut cached_input_tokens: Option<u64> = None;
    let mut denied_requests: u32 = 0;
    let mut finished_err: Option<DreamSemanticError> = None;

    loop {
        if req.cancel_flag.load(Ordering::SeqCst) {
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                handle.session.interrupt(&active_turn_id),
            )
            .await;
            finished_err = Some(DreamSemanticError::Cancelled);
            break;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                handle.session.interrupt(&active_turn_id),
            )
            .await;
            finished_err = Some(DreamSemanticError::ModelFailure {
                reason: "agentic_turn_timeout".to_owned(),
            });
            break;
        }
        let event_opt = tokio::select! {
            biased;
            _ = req.cancel_notify.notified() => {
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    handle.session.interrupt(&active_turn_id),
                )
                .await;
                finished_err = Some(DreamSemanticError::Cancelled);
                break;
            }
            _ = tokio::time::sleep_until(deadline) => {
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    handle.session.interrupt(&active_turn_id),
                )
                .await;
                finished_err = Some(DreamSemanticError::ModelFailure {
                    reason: "agentic_turn_timeout".to_owned(),
                });
                break;
            }
            ev = handle.events.recv() => ev,
        };
        let Some(event) = event_opt else {
            finished_err = Some(DreamSemanticError::ModelFailure {
                reason: "agentic_event_stream_closed".to_owned(),
            });
            break;
        };

        match event {
            EngineEvent::RequestOpened {
                key,
                kind,
                summary,
                item,
                ..
            }
            | EngineEvent::SessionRequestOpened {
                key,
                kind,
                summary,
                item,
                ..
            } => {
                let allowed = is_allowed_dream_permission_request(&kind, &summary, item.as_deref());
                let answer = if allowed {
                    RequestAnswer {
                        outcome: RequestOutcome::Accept,
                        text: None,
                        answers: None,
                    }
                } else {
                    denied_requests = denied_requests.saturating_add(1);
                    RequestAnswer {
                        // Questions must use `Cancel` (Codex rejects `Decline` on UserInput).
                        outcome: if matches!(kind, RequestKind::Question) {
                            RequestOutcome::Cancel
                        } else {
                            RequestOutcome::Decline
                        },
                        text: Some(
                            "Dreaming sandbox permits only memory_list, memory_read, memory_search, and memory_edit."
                                .to_owned(),
                        ),
                        answers: None,
                    }
                };
                let _ = handle.session.answer_request(&key, answer).await;
                if denied_requests >= 6 {
                    let _ = handle.session.interrupt(&active_turn_id).await;
                    finished_err = Some(DreamSemanticError::PolicyViolation {
                        reason: "agentic_repeated_disallowed_tool_requests".to_owned(),
                    });
                    break;
                }
            }
            EngineEvent::AuthRequired { key, .. } => {
                if let Some(k) = key {
                    let _ = handle
                        .session
                        .answer_request(
                            &k,
                            RequestAnswer {
                                outcome: RequestOutcome::Decline,
                                text: None,
                                answers: None,
                            },
                        )
                        .await;
                }
                let _ = handle.session.interrupt(&active_turn_id).await;
                finished_err = Some(DreamSemanticError::ModelFailure {
                    reason: "agentic_auth_required".to_owned(),
                });
                break;
            }
            EngineEvent::UsageLimited { .. } => {
                let _ = handle.session.interrupt(&active_turn_id).await;
                finished_err = Some(DreamSemanticError::ModelFailure {
                    reason: "agentic_usage_limited".to_owned(),
                });
                break;
            }
            EngineEvent::TokenUsage { usage, .. } => {
                if let Some(inp) = usage.input_tokens {
                    input_tokens = Some(inp);
                } else if usage.used_tokens > 0 {
                    input_tokens = Some(usage.used_tokens);
                }
                if let Some(out) = usage.output_tokens {
                    output_tokens = Some(out);
                }
                if let Some(cached) = usage.cached_input_tokens {
                    cached_input_tokens = Some(cached);
                }
                let uncached = input_tokens
                    .unwrap_or(0)
                    .saturating_sub(cached_input_tokens.unwrap_or(0));
                if uncached > DREAM_AGENTIC_MAX_UNCACHED_TOKENS {
                    let _ = handle.session.interrupt(&active_turn_id).await;
                    finished_err = Some(DreamSemanticError::PolicyViolation {
                        reason: "agentic_token_budget_exceeded".to_owned(),
                    });
                    break;
                }
            }
            EngineEvent::ItemCompleted { item, .. } => {
                if matches!(item.body, TurnItemBody::AssistantMessage { .. }) {
                    turns = turns.saturating_add(1);
                }
                if turns > req.bounds.max_turns {
                    let _ = handle.session.interrupt(&active_turn_id).await;
                    finished_err = Some(DreamSemanticError::PolicyViolation {
                        reason: "agentic_max_turns_exceeded".to_owned(),
                    });
                    break;
                }
            }
            EngineEvent::TurnFinished { outcome, .. } => match outcome {
                TurnOutcome::Done => break,
                TurnOutcome::Failed { reason } => {
                    finished_err = Some(DreamSemanticError::ModelFailure {
                        reason: format!("agentic_turn_failed:{reason}"),
                    });
                    break;
                }
                TurnOutcome::Interrupted => {
                    finished_err = Some(DreamSemanticError::ModelFailure {
                        reason: "agentic_turn_interrupted".to_owned(),
                    });
                    break;
                }
            },
            EngineEvent::Exited { reason } => {
                finished_err = Some(DreamSemanticError::ModelFailure {
                    reason: format!("agentic_session_exited:{reason}"),
                });
                break;
            }
            _ => {}
        }
    }

    handle.session.shutdown().await;
    drop(mcp_handle);
    drop(empty_cwd);

    if let Some(err) = finished_err {
        return Err(err);
    }

    let staged_edits = req.sandbox.snapshot_staged_edits();
    let tool_calls = req.sandbox.tool_call_count();
    Ok(AgenticDreamOutput {
        staged_edits,
        turns: turns.max(1),
        tool_calls,
        duration_ms: started.elapsed().as_millis() as u64,
        input_tokens,
        output_tokens,
        summary: None,
    })
}

/// Host provider lookup adapter used by [`install_dream_bridge`] to wire all three Dreaming traits
/// (`DreamProviderPool`, `DreamSemanticConsolidator`, `DreamAgenticRunner`) without duplicating
/// boilerplate in `goat2-host-core`.
pub trait DreamFactoryLookup: Send + Sync {
    fn list_provider_statuses(&self) -> Vec<goat2_contracts::ServerProviderEntry>;
    fn factory_for_start(&self, pid: &str) -> Option<(Arc<dyn EngineFactory>, ProviderTarget)>;
    fn model_price_and_context(&self, model: &str) -> (Option<f64>, Option<u64>);
    fn validate_schema(&self, schema: &serde_json::Value, value: &serde_json::Value) -> bool;
}

struct BridgedDreamRuntime<L: DreamFactoryLookup>(Arc<L>);

impl<L: DreamFactoryLookup + 'static> super::DreamProviderPool for BridgedDreamRuntime<L> {
    fn list_candidates(&self) -> Vec<super::DreamProviderCandidate> {
        let statuses = self.0.list_provider_statuses();
        super::dream_candidates_with_metadata(&statuses, |m| self.0.model_price_and_context(m))
            .into_iter()
            .filter_map(|mut c| {
                let (factory, _) = self.0.factory_for_start(&c.provider_instance_id)?;
                // Live fail-closed check against the real driver factory (never guessed).
                c.supports_agentic_sandbox =
                    !c.models.is_empty() && factory.supports_strict_mcp_session();
                Some(c)
            })
            .collect()
    }
}

#[async_trait::async_trait]
impl<L: DreamFactoryLookup + 'static> super::DreamSemanticConsolidator for BridgedDreamRuntime<L> {
    async fn propose(
        &self,
        req: super::DreamSemanticRequest,
    ) -> Result<super::DreamSemanticProposal, DreamSemanticError> {
        let (pid, model_id) = match &req.tier {
            DreamExecutionTier::Tier1AutoProvider {
                provider_instance_id,
                model_id,
                ..
            }
            | DreamExecutionTier::Tier2PinnedOverride {
                provider_instance_id,
                model_id,
            } => (provider_instance_id.as_str(), model_id.clone()),
            DreamExecutionTier::Tier0Deterministic => {
                return Ok(super::DreamSemanticProposal::default());
            }
        };
        let (factory, target) =
            self.0
                .factory_for_start(pid)
                .ok_or_else(|| DreamSemanticError::ModelFailure {
                    reason: "provider_not_startable".to_owned(),
                })?;
        let lookup = Arc::clone(&self.0);
        run_semantic_consolidation_with_factory(factory, target, model_id, req, move |s, a| {
            lookup.validate_schema(s, a)
        })
        .await
    }
}

#[async_trait::async_trait]
impl<L: DreamFactoryLookup + 'static> super::DreamAgenticRunner for BridgedDreamRuntime<L> {
    fn is_configured(&self) -> bool {
        true
    }
    async fn run_agentic_dream(
        &self,
        req: AgenticDreamRequest,
    ) -> Result<AgenticDreamOutput, DreamSemanticError> {
        let pid = match &req.tier {
            DreamExecutionTier::Tier1AutoProvider {
                provider_instance_id,
                ..
            }
            | DreamExecutionTier::Tier2PinnedOverride {
                provider_instance_id,
                ..
            } => provider_instance_id.as_str(),
            DreamExecutionTier::Tier0Deterministic => {
                return Err(DreamSemanticError::ModelFailure {
                    reason: "agentic_called_with_tier0".to_owned(),
                });
            }
        };
        let (factory, target) =
            self.0
                .factory_for_start(pid)
                .ok_or_else(|| DreamSemanticError::ModelFailure {
                    reason: "agentic_provider_not_startable".to_owned(),
                })?;
        run_agentic_dream_with_factory(factory, target, req).await
    }
}

/// Installs a unified Dreaming bridge (provider pool + semantic consolidator + multi-turn
/// sandboxed agentic runner) on `engine`.
pub fn install_dream_bridge<L: DreamFactoryLookup + 'static>(
    engine: &super::MemoryDreamEngine,
    lookup: Arc<L>,
) {
    let bridge = Arc::new(BridgedDreamRuntime(lookup));
    engine.set_provider_pool(bridge.clone());
    engine.set_semantic_consolidator(bridge.clone());
    engine.set_agentic_runner(bridge);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::dream::AgenticDreamBounds;
    use goat2_contracts::{ApprovalOption, RequestId, TurnItemStatus};

    fn test_turn_item(id: &str, body: TurnItemBody) -> TurnItem {
        TurnItem {
            id: goat2_contracts::ItemId::new(id),
            thread_id: ThreadId::new("dream-test"),
            run_id: None,
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: TurnItemStatus::Running,
            title: None,
            started_at: None,
            completed_at: None,
            updated_at: "2026-12-12T00:00:00Z".to_owned(),
            body,
        }
    }

    #[test]
    fn permission_firewall_accepts_only_four_memory_mcp_tools() {
        let perm_item = |prompt: &str| {
            test_turn_item(
                "i1",
                TurnItemBody::ApprovalRequest {
                    request_id: RequestId::new("r1"),
                    request_kind: ProviderRequestKind::Permission,
                    prompt: Some(prompt.to_owned()),
                    reason: None,
                    options: Some(Vec::<ApprovalOption>::new()),
                },
            )
        };
        let cmd_item = test_turn_item(
            "i2",
            TurnItemBody::ApprovalRequest {
                request_id: RequestId::new("r2"),
                request_kind: ProviderRequestKind::Command,
                prompt: Some("memory_read".to_owned()),
                reason: None,
                options: None,
            },
        );

        assert!(is_allowed_dream_permission_request(
            &RequestKind::Approval,
            "mcp__goat__memory_read",
            Some(&perm_item("mcp__goat__memory_read"))
        ));
        assert!(is_allowed_dream_permission_request(
            &RequestKind::Approval,
            "goat:memory_edit",
            Some(&perm_item("goat:memory_edit"))
        ));
        assert!(!is_allowed_dream_permission_request(
            &RequestKind::Approval,
            "memory_edit: entities/goat.md",
            Some(&perm_item("memory_edit: entities/goat.md"))
        ));
        assert!(!is_allowed_dream_permission_request(
            &RequestKind::Approval,
            "bash: rm -rf /",
            Some(&cmd_item)
        ));
        assert!(!is_allowed_dream_permission_request(
            &RequestKind::Approval,
            "mcp__goat__goat_call: terminal.write",
            Some(&perm_item("mcp__goat__goat_call"))
        ));
        assert!(!is_allowed_dream_permission_request(
            &RequestKind::Question,
            "memory_read",
            None
        ));
    }

    #[tokio::test]
    async fn ephemeral_mcp_server_enforces_bearer_auth_and_exposes_four_memory_tools() {
        let dir = tempfile::tempdir().unwrap();
        let svc = crate::memory::service::MemoryService::open(
            dir.path().to_path_buf(),
            "dev-mcp-test".to_owned(),
            true,
            false,
        )
        .unwrap();
        std::fs::create_dir_all(svc.memory_root().join("entities")).unwrap();
        std::fs::write(
            svc.memory_root().join("entities/goat.md"),
            "# GOAT\n\n## Current\n- Uses Rust.\n\n## History\n- [2026-11-01] Started.\n",
        )
        .unwrap();

        let bounds = AgenticDreamBounds::default();
        let sandbox = Arc::new(DreamMemorySandbox::new(svc, Vec::new(), &bounds));
        let handle = spawn_ephemeral_dream_mcp_server(Arc::clone(&sandbox))
            .await
            .unwrap();
        let client = reqwest::Client::new();

        let unauth = client
            .post(&handle.endpoint.url)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let wrong_auth = client
            .post(&handle.endpoint.url)
            .header("authorization", "Bearer wrong-token")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_auth.status(), StatusCode::UNAUTHORIZED);

        let list_resp = client
            .post(&handle.endpoint.url)
            .header(
                "authorization",
                format!("Bearer {}", handle.endpoint.bearer_token),
            )
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_json: Value = list_resp.json().await.unwrap();
        let tool_names: Vec<&str> = list_json["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(
            tool_names,
            vec!["memory_list", "memory_read", "memory_search", "memory_edit"]
        );

        let edit_resp = client
            .post(&handle.endpoint.url)
            .header(
                "authorization",
                format!("Bearer {}", handle.endpoint.bearer_token),
            )
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": "memory_edit",
                        "arguments": {
                            "path": "entities/goat.md",
                            "content": "# GOAT\n\n## Current\n- Uses Rust.\n- [2026-12-12] Uses pnpm for web.\n\n## History\n- [2026-11-01] Started.\n",
                            "summary": "Added pnpm fact"
                        }
                    }
                })
                .to_string(),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(edit_resp.status(), StatusCode::OK);
        let edit_json: Value = edit_resp.json().await.unwrap();
        assert_ne!(edit_json["result"]["isError"], json!(true), "{edit_json}");

        let staged = sandbox.snapshot_staged_edits();
        let edit = staged
            .iter()
            .find(|e| e.path == "entities/goat.md")
            .expect("entities/goat.md must be staged");
        assert!(edit.new_content.contains("Uses pnpm for web"));
    }
}
