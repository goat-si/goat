//! What one ACP agent needs beyond the shared driver.
//!
//! v1: `packages/provider-acp/src/server/adapterFlavor.ts` (`AcpAdapterV2Flavor`) and the runtime
//! options each provider passes to `AcpSessionRuntime.layer` (`AcpSessionRuntime.ts:131-200`).
//! Only hooks with a GOAT 2 consumer are carried; each default is v1's behaviour when the flavor
//! leaves the hook unset.
//!
//! [AcpFlavor] is the one place a new agent plugs in: it implements the hooks it needs and inherits
//! the rest. The types those hooks take and return are grouped by what they are about in the
//! submodules and re-exported here.

mod events;
mod launch;
mod requests;
mod subagents;
mod writes;

use std::path::PathBuf;
use std::sync::Arc;

use futures::future::BoxFuture;
use goat2_contracts::{
    ApprovalOption, EngineDriver, ModelSelection, ProviderCapabilities, RuntimeMode,
};
use goat2_engine_api::{EngineError, SessionSpec};
use serde_json::{Map, Value};

use crate::capabilities::acp_base_capabilities;
use crate::items::ToolState;
use crate::mcp_report::McpReport;
use crate::policy::{self, Disposition, RuntimePolicy};
use crate::wire::{InitializeInfo, ModeState, SessionSetup};

pub use events::{
    BackgroundMutation, BackgroundStatus, FlavorEvent, IdleTurnSettlement, StderrLine, StdoutLine,
    TranscriptSettlementPolicy,
};
pub use launch::{
    AgentEnv, AuthFailure, AuthPolicy, ClientCaps, LaunchCommand, ObservedAccount, ResumeMethod,
    TerminalResume,
};
pub use requests::{
    ClientRead, ElicitationRespond, ExtAnswer, ExtRequest, NativeElicitationForm, PromptAttachment,
    PromptContext, PromptError, PromptOutcomeCheck, default_approval_options,
};
pub use subagents::{
    ChildIdle, SubagentBatch, SubagentEndNotice, SubagentIdleWatch, SubagentSessionEvent,
    SubagentUpdate, UnboundSubagent,
};
pub use writes::{
    ConfigWrite, ModeContext, ModeWrite, ModelWrite, default_model_write, model_write_with_custom,
    runtime_set_mode,
};

/// One ACP agent's handling. Every method has v1's shared-runtime default.
pub trait AcpFlavor: Send + Sync + 'static {
    /// v1 driver kind: `grok`, `fx`, `antigravity` or `acpRegistry`.
    fn driver(&self) -> &str;
    /// The card's engine driver (`Grok`, `Fx`, `Antigravity` or `AcpRegistry { agent_id }`).
    fn engine_driver(&self) -> EngineDriver;
    fn capabilities(&self) -> ProviderCapabilities {
        acp_base_capabilities()
    }
    /// Whether this agent's approvals for GOAT's MCP tools name their tool in a shape the driver
    /// reads and checks (crate::approval_identity), so the host may let it run screen cells
    /// (P2-B, docs/gaps/acp-screen-identity.md). Off unless recorded evidence of the agent's MCP
    /// call and permission shapes backs it.
    fn screen_approval_identity(&self) -> bool {
        false
    }
    /// Whether the agent has a tool-search tool (`search_tool`) that finds GOAT's MCP tools by
    /// name. Only Grok has one; the ACP instruction hint names `search_tool` only for an agent
    /// that answers true (crate::engine launch `with_acp_tool_fallback`).
    fn tool_search(&self) -> bool {
        false
    }
    /// The session was made for one answer (a title, a model check) and is over. An agent that keeps
    /// its sessions on disk and cannot delete one records here that it is GOAT's to remove. Blocking.
    fn session_was_one_off(&self, _session_id: &str) {}
    /// `session/new` just made `session_id` for one answer; it is `owner`'s. Blocking.
    fn disposable_session_opened(
        &self,
        _session_id: &str,
        _owner: &crate::disposable::DisposableOwner,
    ) {
    }
    /// That session's agent has ended: remove what it left on disk, when it is `owner`'s. Blocking.
    fn disposable_session_ended(
        &self,
        _session_id: &str,
        _owner: &crate::disposable::DisposableOwner,
    ) {
    }
    /// Before a fork of `session_id` on this flavor's account: make a session of another account
    /// readable for it. What comes back is dropped when the fork has ended. An error says why the agent
    /// cannot fork it, without paths. Blocking.
    fn import_fork_source(
        &self,
        _session_id: &str,
    ) -> Result<Option<Box<dyn std::any::Any + Send>>, &'static str> {
        Ok(None)
    }
    /// Remove one session from the agent's own store ([goat2_engine_api::EngineFactory::remove_session]).
    /// Blocking.
    fn remove_session(
        &self,
        _removal: &goat2_engine_api::SessionRemoval,
    ) -> Result<goat2_engine_api::SessionRemoved, EngineError> {
        Ok(goat2_engine_api::SessionRemoved::Unsupported)
    }
    /// The prompt text sent for one text generation request (titles, commit messages). Antigravity
    /// wraps it with an instruction to answer from the input alone; other agents get it unchanged.
    fn text_generation_prompt(&self, prompt: String) -> String {
        prompt
    }
    /// The command line for this thread's runtime mode. `SessionSpec.launch` overrides are applied
    /// by the driver afterwards (binary replaces the program, args replace, env adds).
    fn launch(&self, spec: &SessionSpec) -> Result<LaunchCommand, EngineError>;
    /// Adjust the final command once `SessionSpec.launch` (or a probe's launch settings) has been
    /// merged in. Grok fills a blank merged `XAI_API_KEY` from the stored key here (v1
    /// `applyStoredGrokApiKey` on the merged environment, provider-grok auth.ts:57-64).
    fn finish_launch(&self, _command: &mut LaunchCommand) {}
    /// The interactive CLI's arguments that reopen `session_id` in a terminal, with the
    /// thread's runtime mode where the CLI has flags for it; the program and environment are the
    /// session's launch (crate::terminal). None: the agent has no checked terminal resume.
    fn terminal_resume(&self, _session_id: &str, _mode: &RuntimeMode) -> Option<TerminalResume> {
        None
    }
    /// `initialize._meta` (Grok `clientType: extension`).
    fn initialize_meta(&self) -> Option<Map<String, Value>> {
        None
    }
    /// The ACP version `initialize` offers this agent.
    fn offered_protocol_version(&self) -> u16 {
        crate::engine::OFFERED_PROTOCOL_VERSION
    }
    fn client_capabilities(&self) -> ClientCaps {
        ClientCaps::default()
    }
    /// v1 `clientTerminals` (provider-acp-registry adapter.ts:451-459): GOAT serves
    /// `terminal/*` for this agent and advertises `clientCapabilities.terminal`. None (every agent
    /// but Devin, as in v1) answers those methods "method not found".
    fn client_terminals(&self) -> Option<crate::client_terminals::ClientTerminalOptions> {
        None
    }
    /// v1 `checksVersionAtHandshake` (adapterFlavor.ts:159): refuse the runtime `initialize`
    /// reported, with the message to show. None accepts it.
    fn initialize_refusal(&self, _init: &InitializeInfo) -> Option<String> {
        None
    }
    fn auth_policy(&self) -> AuthPolicy {
        AuthPolicy::OnRequired { method_id: None }
    }
    /// [Self::auth_policy] for one session (Grok picks the API key method when the launch
    /// environment has a key, v1 `resolveGrokAuthMethodId`).
    fn auth_policy_for(&self, _spec: &SessionSpec) -> AuthPolicy {
        self.auth_policy()
    }
    /// None: `session/load` when advertised, otherwise `session/resume` (v1 default).
    fn resume_method(&self) -> Option<ResumeMethod> {
        None
    }
    /// Whether this agent can answer a session setup with success although it gave up loading GOAT's MCP server
    /// (src/engine/mcp_ready.rs): the first prompt then waits until GOAT's tools are loaded.
    fn may_open_without_mcp_tools(&self) -> bool {
        false
    }
    /// `_meta` for session new/load/resume. `instructions` is the GOAT system prompt append.
    fn session_meta(
        &self,
        _init: &InitializeInfo,
        _instructions: Option<&str>,
    ) -> Option<Map<String, Value>> {
        None
    }
    /// Whether [Self::session_meta] already carries the instructions (Antigravity `systemPrompt.append`).
    fn instructions_in_session_meta(&self, _init: &InitializeInfo) -> bool {
        false
    }
    /// `session/cancel._meta` (Grok `cancelTrigger: ctrl_c`).
    fn cancel_meta(&self) -> Option<Map<String, Value>> {
        None
    }
    /// v1 `transformSessionUpdate` / `normalizeSessionUpdate`, after the shared v1 normalization.
    fn normalize_update(&self, params: Value) -> Value {
        params
    }
    fn stdout_line(&self, _line: &str) -> StdoutLine {
        StdoutLine::Json
    }
    fn stderr_auth_url(&self, _line: &str) -> Option<String> {
        None
    }
    /// v1 `onStderr`. The default reports [Self::stderr_auth_url].
    fn stderr_line(&self, line: &str) -> StderrLine {
        match self.stderr_auth_url(line) {
            Some(url) => StderrLine::AuthUrl(url),
            None => StderrLine::Ignore,
        }
    }
    /// Variant of [Self::stderr_line] that receives the session's `extra_secrets` so flavors
    /// scrub opaque secrets before truncating or surfacing any failure message.
    fn stderr_line_with_secrets(&self, line: &str, extra_secrets: &[String]) -> StderrLine {
        let _ = extra_secrets;
        self.stderr_line(line)
    }
    /// v1 `requiresSignIn`: what a failed eager `authenticate` means.
    fn auth_failure(&self, _code: i32, _message: &str) -> AuthFailure {
        AuthFailure::Default
    }
    /// v1 `clientFileSystem.readTextFile` (adapter.ts:5081-5087, #48738): serve
    /// `fs/read_text_file`. None answers "method not found". `cwd` is the thread's folder,
    /// `extra_roots` are additional workspace folders granted by the active policy, and
    /// `attachments` holds the session's saved attachment files plus read-only skill roots.
    fn read_text_file(
        &self,
        _request: &Value,
        _cwd: Option<&str>,
        _extra_roots: &[std::path::PathBuf],
        _attachments: &[std::path::PathBuf],
    ) -> Option<ClientRead> {
        None
    }
    /// Called before each `session/prompt` of `session_id` is sent (v1 Antigravity resets its
    /// read repair, AntigravityAdapterV2.ts:197-198).
    fn prompt_sent(&self, _session_id: &str) {}
    /// Optional `_meta` attached to GOAT's built-in `"goat"` MCP server entry.
    fn builtin_mcp_meta(&self) -> Option<serde_json::Map<String, Value>> {
        None
    }
    /// v1 `buildPrompt`: the content blocks for the turn's attachments, after the text. None keeps
    /// the shared handling (images when [Self::supports_image_prompts]). `config_options` and
    /// `models` reflect the live session's active model (deciding inline media support).
    fn prompt_attachment_blocks(
        &self,
        _init: &InitializeInfo,
        _config_options: &[Value],
        _models: Option<&crate::wire::ModelState>,
        _attachments: &[PromptAttachment<'_>],
    ) -> Option<Result<Vec<Value>, String>> {
        None
    }
    /// v1 `permissionDisposition`. `request` is the whole `session/request_permission` params.
    fn permission_disposition(&self, policy: &RuntimePolicy, request: &Value) -> Disposition {
        policy::permission_disposition(policy, request.get("toolCall").unwrap_or(&Value::Null))
    }
    /// Where this agent's program names the MCP server and tool of a call.
    fn mcp_report(&self) -> McpReport {
        McpReport::Fields
    }
    /// v1 `adapterFlavor.ts:266-268`: choices permitted when answering a request.
    fn answerable_permission_options(&self, options: Vec<Value>) -> Vec<Value> {
        options
    }
    /// v1 `extractPermissionQuestion` (adapter.ts:5128-5147): a permission request that is really a
    /// question. [ExtRequest::AskUser] holds it open for the person; a dismissed or unmatched
    /// answer must build `{"outcome":{"outcome":"cancelled"}}`. `request` carries the answerable
    /// options.
    fn permission_request_action(&self, _request: &Value) -> Option<ExtRequest> {
        None
    }
    /// v1 `approvalOptions`: the choices shown for a permission request.
    fn approval_options(&self, request: &Value) -> Vec<ApprovalOption> {
        default_approval_options(request)
    }
    /// The option that answers `choice` among the request's answerable `options` (v1
    /// `selectPermissionOptionId`, permissionOptions.ts:4-15). A flavor whose session choice is
    /// one specific option overrides this, so a person's "for this session" never selects a
    /// broader grant the agent listed first.
    fn permission_option_id(
        &self,
        options: &[Value],
        choice: policy::PermissionChoice,
    ) -> Option<String> {
        policy::select_permission_option_id(options, choice)
    }
    /// v1 `sessionModeForPolicy`: the ACP session mode for a runtime mode.
    fn session_mode_for(&self, _mode: RuntimeMode, _modes: Option<&ModeState>) -> Option<String> {
        None
    }
    /// Select an advertised session mode for Plan interaction.
    fn plan_session_mode(&self, choices: &[(String, String)]) -> Option<String> {
        crate::registry::modes::plan_mode(choices).map(str::to_owned)
    }
    /// Whether [Self::mode_write] follows a changed runtime mode through the session's modes. A session that
    /// offers a choice of them then changes its access mode without a new process.
    fn writes_session_modes(&self) -> bool {
        false
    }
    /// How the session mode for `mode` is written. The default writes [Self::session_mode_for]
    /// with `session/set_mode` when the agent offers it and it is not current.
    fn mode_write(&self, mode: RuntimeMode, context: &ModeContext<'_>) -> ModeWrite {
        match self.session_mode_for(mode, context.modes) {
            Some(mode_id)
                if context
                    .modes
                    .is_some_and(|m| m.has(&mode_id) && m.current_mode_id != mode_id) =>
            {
                ModeWrite::SetMode(mode_id)
            }
            _ => ModeWrite::Keep,
        }
    }
    /// How to apply the selected model (v1 `applyModelSelection` / runtime `setModel`).
    fn model_write(&self, selection: &ModelSelection, setup: &SessionSetup) -> ModelWrite {
        default_model_write(selection, setup)
    }
    /// [Self::model_write] with what `initialize` reported (v1 `applyModelSelection` reads the
    /// protocol version).
    fn model_write_for(
        &self,
        selection: &ModelSelection,
        setup: &SessionSetup,
        _init: &InitializeInfo,
    ) -> ModelWrite {
        self.model_write(selection, setup)
    }
    /// The agent's own computer use beside GOAT's desktop control ([crate::computer_use]).
    fn computer_use_arbitration(&self) -> crate::computer_use::ComputerUseArbitration {
        crate::computer_use::ComputerUseArbitration::Off
    }
    /// Its subagents' sessions take §session/cancel§ of their own.
    fn cancels_child_sessions(&self, _init: &InitializeInfo) -> bool {
        self.capabilities().subagents.can_close_subagents
    }
    /// v1 `steersWithPrompt`: a second `session/prompt` steers the running turn.
    fn steers_with_prompt(&self, _init: &InitializeInfo) -> bool {
        false
    }
    /// Whether this flavor steers a running turn through a dedicated extension RPC
    /// (e.g. Grok's `_x.ai/interject`) instead of sending a second `session/prompt`.
    fn steers_with_interject(&self, _session_id: &str, _init: &InitializeInfo) -> bool {
        false
    }
    /// Extra [FlavorEvent]s derived from an inbound `session/update` notification (e.g. active
    /// `retry_state` updates reported on `session/update` rather than a custom extension method).
    fn session_update_events(&self, _params: &Value) -> Vec<FlavorEvent> {
        Vec::new()
    }
    /// Build `(method, params)` for a mid-turn interject steering RPC.
    fn interject_request(
        &self,
        _session_id: &str,
        _prompt_id: &str,
        _blocks: &[Value],
    ) -> Option<(&'static str, Value)> {
        None
    }
    /// Return a refusal reason if an interject RPC response explicitly rejected the steer.
    fn interject_rejected(&self, _response: &Value) -> Option<String> {
        None
    }
    /// Record that `session_id` returned `-32601 Method not found` for interject steering.
    fn interject_unsupported(&self, _session_id: &str) {}
    /// Inspect an `Ok(response)` from `session/prompt` for a flavor-specific failure hidden
    /// inside a stop reason or metadata (e.g. Grok `HookDenied` cancellations).
    fn prompt_response_failure(&self, _response: &Value) -> Option<String> {
        None
    }
    /// Per-session model context window limit (never mutating a shared catalog).
    fn session_model_context_limit(
        &self,
        _session_id: &str,
        _model_id: Option<&str>,
    ) -> Option<u64> {
        None
    }
    /// Reset `cachedInputTokens` when absent or zero on a subsequent turn's usage report
    /// rather than carrying forward a prior turn's cached count monotonically.
    fn resets_absent_cached_input_tokens(&self) -> bool {
        false
    }
    /// The agent ends every model step with `sessionUpdate: "usage_update"` and sends nothing of
    /// that step after it, so a `usage_update` is a step boundary: a steer written before it is
    /// read by the next step, and a step that ended on a finished reply closes it as its answer.
    /// Other agents may report usage mid-stream, so their `usage_update` is only a usage report.
    fn reply_ends_with_usage_update(&self) -> bool {
        false
    }
    /// v1 `restartRuntimeAfterInterrupt` (Grok keeps `task_already_running` until exit).
    fn restart_after_interrupt(&self) -> bool {
        false
    }
    /// Optional tighter cancel grace window before aborting the local prompt task and terminating
    /// a wedged process group. Combined with `AcpTimeouts::cancel` via `min`.
    fn cancel_grace(&self) -> Option<std::time::Duration> {
        None
    }
    /// Bounded retries on transient session-open / stale-process failures (0 by default).
    fn transient_open_retries(&self) -> usize {
        0
    }
    /// When a `session/prompt` error indicates the user was signed out, return the sign-in
    /// prompt message so the driver emits `AuthRequired` instead of silently failing.
    fn is_prompt_auth_error(&self, _error: &PromptError) -> Option<String> {
        None
    }
    /// A notification that is not `session/update` (vendor extensions).
    fn ext_notification(&self, _method: &str, _params: &Value) -> Vec<FlavorEvent> {
        Vec::new()
    }
    /// A request the shared client does not serve. None answers "method not found".
    fn ext_request(&self, _method: &str, _params: &Value) -> Option<Value> {
        None
    }
    /// A request the shared client does not serve, when the flavor needs more than an immediate
    /// answer. The default answers through [Self::ext_request].
    fn ext_request_action(&self, method: &str, params: &Value) -> ExtRequest {
        match self.ext_request(method, params) {
            Some(value) => ExtRequest::Respond(value),
            None => ExtRequest::Unhandled,
        }
    }
    /// `session/prompt._meta` for the prompt GOAT names `prompt_id` (xAI matches completions to it).
    fn prompt_meta(&self, _prompt_id: &str) -> Option<Map<String, Value>> {
        None
    }
    /// v1 `preferHttpMcp` (`adapterFlavor.ts:126`): hand GOAT's MCP endpoint over HTTP when the agent
    /// advertises `mcpCapabilities.http`; otherwise the stdio bridge (see [crate::mcp]).
    fn prefers_http_mcp(&self) -> bool {
        false
    }
    /// v1 `rewriteUserText`.
    fn rewrite_user_text(&self, text: String) -> String {
        text
    }
    /// Whether this agent executes slash commands (e.g. `/goal`, `/compact`, `/swarm`) found
    /// anywhere inside a `session/prompt` text block, so untrusted host-composed text (outside
    /// `EngineInput::verified_authored_range()`, preambles, clarifications, and attachment notes)
    /// must have matching command tokens defused before sending.
    fn defuses_untrusted_slash_commands(&self) -> bool {
        false
    }
    /// Static fallback slash-command names (without leading `/`) to defuse in untrusted prompt
    /// text when [Self::defuses_untrusted_slash_commands] is `true`, unioned with live
    /// `available_commands_update` entries.
    fn untrusted_slash_command_fallbacks(&self) -> &'static [&'static str] {
        &[]
    }
    /// Whether this ACP flavor enforces strict MCP-only sandboxing (disables all native tools
    /// via session metadata and relies strictly on the driver's allowlisted `goat` MCP tools).
    /// Defaults to `false` (fail-closed).
    fn supports_strict_mcp_session(&self) -> bool {
        false
    }
    /// Native tool names disabled via session metadata when `strict_mcp_only` is active.
    fn strict_mcp_disabled_tools(&self) -> &'static [&'static str] {
        &[]
    }
    /// v1 `rewriteUserText` when the rewrite needs the session (Grok asks `grok inspect` for its
    /// skills). Applied to the start of the message before [Self::rewrite_user_text].
    fn rewrite_user_text_for(
        &self,
        text: String,
        _context: &PromptContext,
    ) -> BoxFuture<'static, String> {
        Box::pin(std::future::ready(text))
    }
    /// v1 `supportsImagePrompts`: send images even when `promptCapabilities.image` is false.
    fn supports_image_prompts(&self, init: &InitializeInfo) -> bool {
        init.prompt_image
    }
    /// v1 `clientCapabilitiesMeta` (`adapter.ts:1018`): `initialize.clientCapabilities._meta`.
    fn client_capabilities_meta(&self) -> Option<Map<String, Value>> {
        None
    }
    /// v1 `normalizeToolCall`: fix a merged tool call before anything reads it.
    fn normalize_tool_call(&self, tool: ToolState) -> ToolState {
        tool
    }
    /// Image blocks (`{"type": "image", "mimeType", "data"}`, the shape of a Codex `view_image`
    /// row) for media the agent saved in session `session_id`'s own folder and named in the
    /// finished `tool`'s result. The projector appends them to the row's output beside its text.
    fn tool_result_images(&self, _session_id: &str, _tool: &ToolState) -> Vec<Value> {
        Vec::new()
    }
    /// Workspace-aware variant of [Self::tool_result_images] for flavors whose native media tools
    /// save files inside the thread's pinned workspace root (so reads stay strictly workspace-bound).
    fn tool_result_images_in_workspace(
        &self,
        session_id: &str,
        _workspace: Option<(&std::path::Path, &goat2_engine_api::tool_media::PinnedRoot)>,
        tool: &ToolState,
    ) -> Vec<Value> {
        self.tool_result_images(session_id, tool)
    }
    /// v1 `extractSubagentUpdate`: a tool call that starts or reports an agent-native subagent.
    /// The driver projects it as a subagent instead of a tool.
    fn extract_subagent(&self, _tool: &ToolState) -> Option<SubagentUpdate> {
        None
    }
    /// Expand a root launch into independently tracked workers when one call started several.
    fn subagent_batch(
        &self,
        _tool: &ToolState,
        _update: &SubagentUpdate,
    ) -> Option<(SubagentBatch, Vec<SubagentUpdate>)> {
        None
    }
    /// v1 `followAgentWorkState` together with `extractSubagentSessionEvent`: the agent reports
    /// child sessions itself. v1 turns this on only on negotiated ACP v2 (`adapter.ts:499-502`);
    /// on v1 such a flavor's [Self::extract_subagent] is off (`adapter.ts:465-468`).
    fn follows_agent_work_state(&self) -> bool {
        false
    }
    /// v1 `isProvisionalSubagentTool`: a subagent tool whose input has not arrived yet; held back.
    fn is_provisional_subagent_tool(&self, _tool: &ToolState) -> bool {
        false
    }
    /// v1 `extractSubagentSessionEvent`. `params` is the whole `session/update` params object.
    fn extract_subagent_session_event(&self, params: &Value) -> Option<SubagentSessionEvent> {
        crate::registry::agents::claude::extract_claude_subagent_session_event(params)
    }
    /// No tool call of this agent is known to start a subagent ([Self::extract_subagent]): the first
    /// child-session frame that says what a child is for makes it one.
    fn child_sessions_are_subagents(&self) -> bool {
        false
    }
    /// v1 `subagentsIdleOnTurnCompletion` (`AntigravityAdapterV2.ts:257`, `adapter.ts:6394-6407`):
    /// when a turn completes, any remaining non-terminal subagent belonging to that turn
    /// transitions to `TurnItemStatus::Completed` and writes its completed item instead of
    /// carrying over forever.
    fn subagents_complete_on_turn_completion(&self) -> bool {
        false
    }
    /// Child session id encoded inside a root-session `tool_call` / `tool_call_update` (e.g.
    /// `agy_acp_server 1.5.20` emits child tool updates on the root `sessionId` with
    /// `toolCallId = "<childUuid>:<callId>"`). When `Some(child)` differs from the root
    /// `sessionId`, the driver routes the update to `SubagentTracker::child_update` instead of
    /// projecting it on the parent timeline.
    fn subagent_tool_session(&self, _update: &Value) -> Option<String> {
        None
    }
    /// Watch the active turn's running subagents for an idle end the agent never reports on the
    /// wire (see [SubagentIdleWatch]); None: their end comes from the agent or the turn.
    fn subagent_idle_watch(&self) -> Option<SubagentIdleWatch> {
        None
    }
    /// Off the async runtime: Some when the records of child session `child_session` (started
    /// by root session `parent_session`) show it idle or stopped. None when it still works or
    /// its state cannot be read (the subagent then stays running).
    fn subagent_child_idle(
        &self,
        _parent_session: &str,
        _child_session: &str,
        _scrub: &dyn Fn(&str) -> String,
    ) -> Option<ChildIdle> {
        None
    }
    /// Off the async runtime: the child session ids already recorded on disk under `parent_session`
    /// before a turn starts, so an unbound subagent launched in the new turn never binds a stale
    /// descriptor from an earlier turn or before a session resume.
    fn known_subagent_sessions(&self, _parent_session: &str) -> std::collections::HashSet<String> {
        std::collections::HashSet::new()
    }
    /// Off the async runtime: match unbound running subagents of `parent_session` against unclaimed
    /// child descriptors on disk (ignoring `excluded`), returning `(native_task_id, child_session_id)`.
    fn resolve_subagent_children(
        &self,
        _parent_session: &str,
        _unbound: &[UnboundSubagent],
        _excluded: &std::collections::HashSet<String>,
    ) -> Vec<(String, String)> {
        Vec::new()
    }
    /// A child's finished tool call that delivers its report to its caller (`caller_session`,
    /// the root session): the report's text, which becomes the subagent's result.
    fn subagent_report(&self, _tool: &ToolState, _caller_session: &str) -> Option<String> {
        None
    }
    /// The sessions a tool call sends a message to (agy `send_message`): a child it names wakes
    /// up, so the idle watch restarts that child's quiet window instead of trusting the record's
    /// last `DONE` from before the message.
    fn subagent_message_recipients(&self, _tool: &ToolState) -> Vec<String> {
        Vec::new()
    }
    /// The current length of the child's own record ([Self::subagent_child_idle] reads it), taken
    /// when a message wakes the child: an idle answer then counts only from a line written after
    /// it. Some(0) when the child has no record yet; None when it cannot be told (the child then
    /// waits for the turn's end). A metadata read, called under the session's state lock.
    fn subagent_child_record_len(&self, _child_session: &str) -> Option<u64> {
        None
    }
    /// v1 `extractElicitationForm`: the agent's own question form; None uses the generic mapping.
    fn extract_elicitation_form(&self, _params: &Value) -> Option<NativeElicitationForm> {
        None
    }
    /// v1 `restartRuntimeAfterPromptError`: prompt failures after which the agent keeps failing
    /// until its process is replaced.
    fn restart_after_prompt_error(&self, _error: &PromptError) -> bool {
        false
    }
    /// Optional structured, secret-scrubbed user message overriding the raw `session/prompt`
    /// JSON-RPC error text.
    fn format_prompt_error_override(
        &self,
        _error: &PromptError,
        _extra_secrets: &[String],
    ) -> Option<String> {
        None
    }
    /// Whether a `session/prompt` error indicates an unrecoverable poisoned session history
    /// (e.g. corrupted thinking signature) requiring the active session id to be retired so the
    /// next turn opens a fresh session instead of resuming.
    fn retire_session_after_prompt_error(&self, _error: &PromptError) -> bool {
        false
    }
    /// When a `session/prompt` error indicates quota / rate-limit exhaustion, returns
    /// `(message, optional_rfc3339_reset_at)` so the driver emits `EngineEvent::UsageLimited`.
    fn prompt_usage_limit(
        &self,
        _error: &PromptError,
        _extra_secrets: &[String],
    ) -> Option<(String, Option<String>)> {
        None
    }
    /// Whether [Self::is_prompt_auth_error] and [Self::prompt_usage_limit] know this agent's errors, so
    /// that None from both is an answer: a full model or a passing 401 of Antigravity has the words of a
    /// used-up quota or an ended sign-in. For the others the shared reading of ACP's sign-in code, HTTP
    /// 429 and quota words follows. A flavor that overrides those two overrides this as well.
    fn reads_account_failures(&self) -> bool {
        matches!(
            self.engine_driver(),
            EngineDriver::Grok | EngineDriver::Antigravity
        )
    }
    /// The limit, as [Self::prompt_usage_limit] returns it, when the last message of a prompt that
    /// ended normally is only the provider's notice of a used-up limit. The message comes as the agent
    /// sent it, with the line breaks around it.
    fn answer_usage_limit(&self, _answer: &str) -> Option<(String, Option<String>)> {
        None
    }
    /// The message for the person when that last message is only the agent's notice of a failure that is
    /// no limit of the account.
    fn answer_failure(&self, _answer: &str) -> Option<String> {
        None
    }
    /// Record `session_id` as retired so subsequent handshakes open a fresh session instead of
    /// resuming the poisoned history.
    fn retire_session(&self, _session_id: &str) {}
    /// An id that is the same each time a message is sent in `thread`. None: the agent has no use for
    /// one.
    fn prompt_replay_id(
        &self,
        _thread: &str,
        _inputs: &[goat2_engine_api::EngineInput],
    ) -> Option<String> {
        None
    }
    /// The message for a prompt that failed the same way before, in a session retired for it.
    fn replayed_prompt_message(&self, _error: &PromptError, _replay_id: &str) -> Option<String> {
        None
    }
    /// The session was retired after `error` answered the prompt `replay_id`.
    fn prompt_retired(&self, _error: &PromptError, _replay_id: &str) {}
    /// The agent answered the prompt `replay_id`.
    fn prompt_answered(&self, _replay_id: &str) {}
    /// True if `session_id` was retired and must not be resumed via `session/resume` or
    /// `session/load`.
    fn is_session_retired(&self, _session_id: &str) -> bool {
        false
    }
    /// v1 `watchPromptOutcome`: runs before `session/prompt`; a failure the returned check reports
    /// fails the turn and restarts the agent before the next one.
    fn watch_prompt_outcome(
        &self,
        _session_id: &str,
        _env: &AgentEnv,
    ) -> Option<Box<dyn PromptOutcomeCheck>> {
        None
    }
    /// v1 `releaseRuntime`: the agent process of `session_id` ended; drop per-runtime state.
    fn release_runtime(&self, _session_id: &str) {}
    /// The flavor for a provider instance whose per-account state lives in `home`
    /// (`ProviderTarget.home`, a private folder the host owns). None: the driver keeps no
    /// per-account state there and the instance runs as this flavor. Antigravity puts its
    /// profile (sign-in token, settings) in it. Errors never name the path.
    fn with_home(
        &self,
        _home: &std::path::Path,
    ) -> Result<Option<Arc<dyn AcpFlavor>>, EngineError> {
        Ok(None)
    }
    /// The flavor specialized for one provider instance target (its `instance_id`, private `home`,
    /// or per-instance auth settings). Defaults to [Self::with_home] when `target.home` is set.
    fn with_target(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<Option<Arc<dyn AcpFlavor>>, EngineError> {
        match target.home.as_deref() {
            Some(home) => self.with_home(home),
            None => Ok(None),
        }
    }
    /// The `$` skills this agent offers in `cwd` when `target` runs it, for the host's
    /// per-workspace refresh ([goat2_engine_api::EngineFactory::probe_workspace]). Reads files
    /// only (the factory calls it off the runtime) and never starts the agent. None: the agent has
    /// no workspace discovery here, so the host keeps the machine inventory; `Some(vec![])` is an
    /// authoritative "no skills in this workspace".
    fn workspace_skills(
        &self,
        _target: &goat2_engine_api::ProviderTarget,
        _cwd: &std::path::Path,
    ) -> Option<Vec<goat2_contracts::ServerProviderSkill>> {
        None
    }
    /// v1 `extractSubagentEndNotice`: a subagent end announced in injected user text.
    fn subagent_end_notice(&self, _text: &str) -> Option<SubagentEndNotice> {
        None
    }
    /// v1 `extractProposedPlanMarkdown`: the plan a tool call writes. `Some("")` is an empty plan
    /// write, which is not captured. `launch_env` is the session's launch environment.
    fn proposed_plan_markdown(
        &self,
        _tool: &ToolState,
        _launch_env: &[(String, String)],
    ) -> Option<String> {
        None
    }
    /// v1 `extractBackgroundTaskId`: the background task a tool call runs or watches.
    fn background_task_id(&self, _tool: &ToolState) -> Option<String> {
        None
    }
    /// v1 `isPersistentBackgroundTool`: a background task that must not hold the turn open.
    fn is_persistent_background_tool(&self, _tool: &ToolState) -> bool {
        false
    }
    /// v1 `extractBackgroundTaskCompletion`: background tasks a tool call (a poll or kill) ends.
    fn background_task_completions(&self, _tool: &ToolState) -> Vec<BackgroundMutation> {
        Vec::new()
    }
    /// v1 `extractBackgroundToolMutation`: background task output injected as user text.
    fn background_tool_mutations(&self, _text: &str) -> Vec<BackgroundMutation> {
        Vec::new()
    }
    /// v1 `isProviderWakeNotification`: a `session/update` of a turn the agent started by itself
    /// after a background task ended. `params` is the whole notification.
    fn is_wake_notification(&self, _params: &Value) -> bool {
        false
    }
    /// Whether uncorrelated root updates after settlement may start a continuation.
    fn enables_post_settle_continuation(&self, _init: &InitializeInfo) -> bool {
        false
    }
    /// v1 `deferFinalizeForBackgroundWork`: after the prompt answers, the turn stays open while
    /// background tasks or subagents run.
    fn defers_finalize_for_background_work(&self) -> bool {
        false
    }
    fn defers_finalize_for_initialized_agent(&self, _init: &InitializeInfo) -> bool {
        self.defers_finalize_for_background_work()
    }
    /// v1 `preserveRuntimeOnSettledInterrupt`: interrupting a turn whose prompt already answered
    /// neither cancels nor restarts the agent (its background work keeps running).
    fn preserve_runtime_on_settled_interrupt(&self) -> bool {
        false
    }
    /// v1 xAI `cancel` (`xaiAcpExtension.ts:1323-1357,1553-1560`, `abortPendingPromptCompletions`):
    /// once `session/cancel` is sent the open prompt counts as cancelled, without waiting for an
    /// answer the agent may never send.
    fn settles_prompt_on_cancel(&self) -> bool {
        false
    }
    /// Post-output idle turn-settlement policy for ACP agents whose `session/prompt` RPC can stay
    /// open indefinitely after the assistant finishes outputting its final reply. Default `None`.
    fn idle_turn_settlement(&self) -> Option<IdleTurnSettlement> {
        None
    }
    /// Fast `DONE` settlement policy backed by the agent's on-disk session transcript. Default
    /// `None`.
    fn transcript_settlement(&self) -> Option<TranscriptSettlementPolicy> {
        None
    }
    /// Snapshot the session transcript baseline before a prompt runs. Returns `None` when this
    /// session has no inspectable transcript (e.g. no profile configured or non-UUID session id);
    /// returns `Some(TranscriptBaseline::default())` when a transcript path is valid even before
    /// the file is created on the first turn.
    fn session_transcript_baseline(
        &self,
        _session_id: &str,
    ) -> Option<crate::agents::antigravity_transcript::TranscriptBaseline> {
        None
    }
    /// Inspect the session's on-disk transcript relative to `baseline` for terminal `DONE` and
    /// token usage. Always called off the async runtime (`spawn_blocking`).
    fn inspect_session_transcript(
        &self,
        _session_id: &str,
        _baseline: crate::agents::antigravity_transcript::TranscriptBaseline,
    ) -> Option<crate::agents::antigravity_transcript::TranscriptTurnState> {
        None
    }
    /// True when a non-failed root tool call is a harness-native schedule tool (such as
    /// Antigravity's `schedule`) known to hold `session/prompt` open until its timer fires.
    fn is_turn_holding_schedule_tool(&self, _tool: &ToolState) -> bool {
        false
    }
    /// Task id of a completed non-daemon native background command that legitimately holds
    /// `session/prompt` open while it runs (deferring the short `after_schedule` window until it
    /// completes or is killed).
    fn background_command_task_id(&self, _tool: &ToolState) -> Option<String> {
        None
    }
    /// Task id when a completed root tool call explicitly killed a tracked native background task
    /// (such as Antigravity's `manage_task` with `Action: "kill"` and a non-empty `TaskId`).
    fn cleared_background_command_task_id(&self, _tool: &ToolState) -> Option<String> {
        None
    }
    /// Native background command tasks announced as ended in an injected user message (e.g.
    /// Antigravity's `Task id "<id>" finished with result:` or `failed with error:`), with how
    /// each ended.
    fn ended_background_command_tasks(&self, _text: &str) -> Vec<(String, BackgroundStatus)> {
        Vec::new()
    }
    /// A session opened (`session/new`, or `resumed` by load/resume) with `setup` (its config
    /// options as the session holds them) on an agent that reported `agent_version`. v1 Antigravity
    /// `onSessionStarted` (AntigravityProvider.ts:499-560).
    fn session_started(&self, _setup: &SessionSetup, _resumed: bool, _agent_version: Option<&str>) {
    }
    /// Variant of [Self::session_started] carrying whether the agent advertised
    /// `agentCapabilities.auth.logout`.
    fn session_started_with_logout(
        &self,
        setup: &SessionSetup,
        resumed: bool,
        agent_version: Option<&str>,
        _can_logout: bool,
    ) {
        self.session_started(setup, resumed, agent_version);
    }
    /// Variant of [Self::session_started_with_logout] carrying the provider instance id so flavors
    /// that cache account/model state can publish live changes.
    fn session_started_for_instance(
        &self,
        _instance_id: &str,
        setup: &SessionSetup,
        resumed: bool,
        agent_version: Option<&str>,
        can_logout: bool,
    ) {
        self.session_started_with_logout(setup, resumed, agent_version, can_logout);
    }
    /// Variant of [Self::session_started_with_logout] carrying the full [InitializeInfo] from the
    /// session handshake (version, logout support, and prompt capabilities).
    fn session_started_with_init(
        &self,
        setup: &SessionSetup,
        resumed: bool,
        init: &InitializeInfo,
    ) {
        self.session_started_with_logout(
            setup,
            resumed,
            init.agent_version.as_deref(),
            init.auth_logout,
        );
    }
    /// Variant of [Self::session_started_for_instance] carrying the full [InitializeInfo].
    fn session_started_for_instance_with_init(
        &self,
        instance_id: &str,
        setup: &SessionSetup,
        resumed: bool,
        init: &InitializeInfo,
    ) {
        self.session_started_for_instance(
            instance_id,
            setup,
            resumed,
            init.agent_version.as_deref(),
            init.auth_logout,
        );
    }
    /// A live session's config options changed (`config_option_update`). v1 Antigravity
    /// `onConfigOptionsUpdated` (AntigravityProvider.ts:574-597).
    fn config_options_updated(&self, _options: &[Value]) {}
    fn config_options_updated_for_instance(&self, _instance_id: &str, options: &[Value]) {
        self.config_options_updated(options);
    }
    /// Session-scoped variant called when a write response returns refreshed `configOptions` so
    /// flavors with per-session model context tables stay in sync without mutating shared state.
    fn session_config_options_updated(&self, _session_id: &str, _options: &[Value]) {}
    fn available_commands_updated(&self, _instance_id: &str, _commands: &[Value]) {}
    /// The agent asked the person to sign in. v1 Antigravity `onAuthRequired`
    /// (AntigravityProvider.ts:687-698, 760).
    fn sign_in_required(&self) {}
    fn sign_in_required_for_instance(&self, _instance_id: &str) {
        self.sign_in_required();
    }
    /// What this flavor's sessions showed about the account since the factory was built, for a
    /// probe that does not start the agent itself. None: nothing seen (or not tracked).
    fn observed_account(&self) -> Option<ObservedAccount> {
        None
    }
    /// Antigravity: the account state its sessions and catalog checks share, for the probe.
    fn antigravity_accounts(
        &self,
    ) -> Option<crate::agents::antigravity_account::AntigravityAccounts> {
        None
    }
    /// Antigravity: the configured authentication mode and credential settings.
    fn antigravity_auth_config(
        &self,
    ) -> Option<crate::agents::antigravity_auth::AntigravityAuthConfig> {
        None
    }
    /// Antigravity: effective credential storage (`SystemCli` vs `IsolatedProfile`).
    fn antigravity_credential_storage(
        &self,
    ) -> crate::agents::antigravity_auth::AntigravityCredentialStorage {
        crate::agents::antigravity_auth::AntigravityCredentialStorage::IsolatedProfile
    }
    /// Antigravity: the user's home directory when known (for syncing system CLI file tokens).
    fn antigravity_user_home(&self) -> Option<PathBuf> {
        None
    }
    /// Grok: per-instance stored xAI API key store and in-app sign-in controller.
    fn grok_auth(&self) -> Option<Arc<crate::agents::grok_auth::GrokAuth>> {
        None
    }
    /// Grok: resolve the CLI program to use when signing into a specific isolated auth slot
    /// (honors `grokLegacyBinaryPath` when signing into Slot B even while Slot A is active).
    fn grok_program_for_slot(
        &self,
        _slot: crate::agents::grok_slots::GrokAuthSlot,
        _instance_id: &str,
    ) -> Option<PathBuf> {
        None
    }
    /// Grok: whether this instance runs under Private Inference / AWS Bedrock mode, where
    /// external-vendor MCP servers must be rejected fail-closed.
    fn is_private_inference(&self) -> bool {
        false
    }
    /// Session-aware variant of [Self::is_private_inference] so callers that did not bind
    /// `with_target` still resolve the session's `provider_instance_id` accurately.
    fn is_private_inference_for(&self, _spec: &SessionSpec) -> bool {
        self.is_private_inference()
    }
    /// Session-aware variant of [Self::finish_launch] that can fail closed (e.g. refusing a
    /// symlinked isolated auth directory) and resolves `spec.engine.provider_instance_id`.
    fn finish_launch_for(
        &self,
        _spec: &SessionSpec,
        command: &mut LaunchCommand,
    ) -> Result<(), EngineError> {
        self.finish_launch(command);
        Ok(())
    }
    /// Optional per-session staleness monitor checked by [goat2_engine_api::EngineSession::program_status].
    /// Returning `ProgramStatus::Stale` recycles idle child processes cleanly while keeping
    /// in-flight turns pinned to the slot/program they started on.
    fn session_program_status_check(
        &self,
        _spec: &SessionSpec,
    ) -> Option<Arc<dyn Fn() -> goat2_engine_api::ProgramStatus + Send + Sync>> {
        None
    }
    /// The profile folder whose account [Self::observed_account] describes (empty: none).
    fn account_profile(&self) -> PathBuf {
        PathBuf::new()
    }
    /// Look up a native subagent's child session id from disk metadata by parent session id and
    /// subagent role when ACP updates did not carry `child_session_id`.
    fn find_subagent_session(&self, _parent_session: &str, _role: &str) -> Option<String> {
        None
    }
    /// Whether the started agent forks a session at one of its step messages (`session/fork`
    /// with [Self::fork_at_message_meta]): GOAT then forks from a turn by the step message that
    /// ended it (src/engine/fork.rs).
    fn forks_at_message(&self, _init: &InitializeInfo) -> bool {
        false
    }
    /// The `_meta` of a `session/fork` that forks at the agent's step message `message_id`.
    fn fork_at_message_meta(&self, _message_id: &str) -> Option<Value> {
        None
    }
    /// The transcript the agent wrote for its native subagent's child session `child` (G25 2C),
    /// when this agent keeps one where GOAT can read it, with `scrub` (the session's own secrets)
    /// applied to every text before it is cut. None: no transcript.
    fn subagent_transcript(
        &self,
        _child: &str,
        _scrub: crate::agents::antigravity_transcript::Scrub<'_>,
    ) -> Option<crate::agents::antigravity_transcript::SubagentTranscript> {
        None
    }
}
