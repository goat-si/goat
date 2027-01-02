# Antigravity and fx (v1 916b5ccc1b2)

Status (2027-01-02): a record of the original port. Later work moved files and closed some of the gaps listed here; the code decides what is true now.

Slice `antigravity-fx` of lane P2-B. One row per GOAT 2 file; line ranges are v1 at `916b5ccc1b2`.

| GOAT 2 path | v1 path@916b5ccc1b2 (lines) | Method |
| --- | --- | --- |
| src/flavor.rs (`ConfigWrite`, `ModelWrite::ConfigOptions`) | packages/provider-acp/src/server/AcpSessionRuntime.ts (1023-1075, 1363-1420); adapter.ts (5961-6113) | ported-to-Rust: setConfigOption validation/skip/resend and the option loop's skips |
| src/flavor.rs (`ModeWrite`, `ModeContext`, `runtime_set_mode`, `mode_write`) | packages/provider-acp/src/server/AcpSessionRuntime.ts (2068-2098); adapter.ts (6047-6116) | ported-to-Rust |
| src/flavor.rs (`StdoutLine::Fail`, `StderrLine`, `stderr_line`) | packages/provider-acp/src/server/AcpSessionRuntime.ts options `transformStdout`, `onStderr` | adapted: a transform/stderr failure ends the connection or fails the turn |
| src/flavor.rs (`AuthFailure`, `auth_failure`) | packages/provider-acp/src/server/adapterFlavor.ts (157); adapter.ts (8419) | adapted (`requiresSignIn` -> sign-in request) |
| src/flavor.rs (`permission_request_action`) | packages/provider-acp/src/server/adapterFlavor.ts (253); adapter.ts (5128-5147) | ported-to-Rust |
| src/flavor.rs (`read_text_file`, `ClientRead`, `prompt_sent`) | packages/provider-acp/src/server/adapter.ts (5081-5096); AntigravityAdapterV2.ts (176-198) | adapted |
| src/flavor.rs (`prompt_attachment_blocks`, `PromptAttachment`) | packages/provider-acp/src/server/adapterFlavor.ts `buildPrompt` | adapted (text block stays with the driver) |
| src/agents/antigravity.rs, src/agents/fx.rs (`extract_subagent` returning `SubagentUpdate`) | packages/provider-acp/src/server/adapterFlavor.ts `extractSubagentUpdate`, `AcpAdapterV2SubagentUpdate`; adapter.ts (1790-2070 `emitSubagent`) | adapted: the slice's own `subagent_update` hook merged into the lane's `extract_subagent` (same v1 hook, same fields); the tool call routes through src/subagents.rs, so it becomes progress events plus a `subagent` item and a failed child's output is the item's result (v1 adapter.ts:1999-2008) |
| src/flavor.rs (`initialize_refusal`) | packages/provider-acp/src/server/adapterFlavor.ts (159) `checksVersionAtHandshake`; apps/server/src/provider/Drivers/AntigravityDriver.ts (346-371, 408-427) | adapted (the driver's handshake check as a flavor hook) |
| src/engine.rs (routing for the hooks above, `write_config`, `fail_process`, selection change detection, first mode write) | packages/provider-acp/src/server/adapter.ts (5081-5200, 5961-6204); AcpSessionRuntime.ts (1363-1420, 2068-2098) | ported-to-Rust |
| src/engine.rs (re-authenticate with the configured method after -32000) | packages/provider-acp/src/server/AcpSessionRuntime.ts (1510-1555) | ported-to-Rust |
| src/engine.rs (stderr hook kept on the live state; transport failure in handshake errors) | GOAT 2 fix | written new: the hook pointed at state replaced after spawn; the lane made the same fix, one copy kept (`pgid: OnceLock<i32>` set once after spawn) |
| src/agents/antigravity.rs | apps/server/src/orchestration-v2/Adapters/AntigravityAdapterV2.ts (67-84, 150-359); apps/server/src/provider/acp/AntigravityAcpSupport.ts (66-145, 147-187, 189-263, 265-354); apps/server/src/provider/Drivers/AntigravityDriver.ts (397-461, 666-672); packages/contracts/src/model.ts (136) | ported-to-Rust |
| src/agents/antigravity_auth.rs | apps/server/src/provider/antigravityAuthSupport.ts (30-248, 398-430 with 401-420 the Linux CA bundle, final review 7, 471-495, 513-742); packages/contracts/src/settings.ts (730-738) | ported-to-Rust (profile prep: directories and settings.json only) |
| src/agents/antigravity_protocol.rs, src/agents/antigravity_protocol/ | apps/server/src/provider/acp/AntigravityProtocol.ts (43-46, 128-288, 290-549, 620-688, 738-790); AntigravityAcpSupport.ts (213-248) | ported-to-Rust; command fields adapted to per-update JSON; text bounds count chars (v1 UTF-16 units) |
| src/agents/antigravity_protocol.rs (`elicitation_form` as `extract_elicitation_form`) | apps/server/src/provider/acp/AntigravityProtocol.ts (218-239 `extractAntigravityElicitationForm`); apps/server/src/orchestration-v2/Adapters/AntigravityAdapterV2.ts (312) | ported-to-Rust: v1's shape (questions plus `respond`: accept with content, cancel when a required answer is missing), on the lane's hook; replaces the slice's `elicitation_questions` hook |
| src/agents/antigravity_goat_tools.rs | packages/shared/src/goatMcpToolPresentation.ts (28-871), goatMcpLifecycleToolPresentation.ts, goatMcpPullRequestToolPresentation.ts | verbatim (the key list of `GOAT_MCP_TOOL_NAMES`) |
| src/agents/antigravity_prompt.rs | apps/server/src/provider/acp/AntigravityAcpSupport.ts (92-98, 356-597); packages/contracts/src/chatAttachment.ts (15-17) | ported-to-Rust (no pasted-text attachments in GOAT 2) |
| src/agents/antigravity_files.rs | apps/server/src/provider/acp/AntigravityClientFiles.ts (15-133; 45 `path.resolve` is lexical) | ported-to-Rust (read only; v1 never advertises writes) |
| src/agents/antigravity_subagent.rs | apps/server/src/orchestration-v2/Adapters/AntigravityAdapterV2.ts (113-141); apps/server/src/provider/acp/AntigravityProtocol.ts (694-736); AntigravitySwarmProtocol.ts (1-120, 238-255); AntigravityChildWork.ts (44-83); AntigravitySwarmWork.ts (10-64) | ported-to-Rust |
| src/agents/fx.rs | packages/provider-fx/src/server/acpSupport.ts (25-238); adapter.ts (51-152, 180-221; 114 the clipped-reply regex); src/settings.ts; driver.ts (108-112) | ported-to-Rust (a reply cut after a lone high surrogate escape drops it: Rust strings hold none) |
| src/agents/fx_skills.rs | packages/provider-fx/src/server/skills.ts (1-373) | ported-to-Rust |
| src/agents/mod.rs | - | module list; tests use `Fx::default()` |
| src/bin/mock_flavors/antigravity_fx.rs | apps/server/scripts/acp-mock-agent.ts (45, 119-125, 158-224, 392-401, 537-557, 628-652, 820-844); acpMockAntigravityThoughtLevel.ts; acpMockHarnessFailure.ts | ported-to-Rust (Antigravity profile); fx profile and the GOAT 2 scenarios marked in the file are new |
| src/bin/acp_mock_agent.rs (two dispatch lines) | - | written new |
| tests/antigravity.rs | apps/server/src/orchestration-v2/Adapters/AntigravityModePolicy.test.ts, AntigravitySteering.test.ts; apps/server/src/provider/acp/AntigravityAcpSupport.test.ts, AntigravityProtocol.test.ts, AntigravityClientFiles.test.ts (behaviours, not code) | written new against the fake agent; the sign-in link tests also check the link is in no event other than `AuthRequired`; the subagent test reads the failed output from the `subagent` item (v1 adapter.ts:1999-2008) |
| tests/fx.rs | packages/provider-fx/src/server/acpSupport.ts, adapter.ts (behaviours) | written new against the fake agent; the subagent test reads task and clipped reply from the `subagent` item, a `run` call has no title (v1 `emitSubagent` keeps `update.title`) |
| tests/probe_status.rs (Antigravity and fx factories) | - | adapted: `Fx::default()` and `Antigravity { auth: AntigravityAuthConfig { .. } }`; the Gemini API key case launches with a synthetic key, since the flavor refuses to start without one |
| src/agents/antigravity_account.rs (`AntigravityAccounts`, `build_models`, `observe_catalog_thinking`) | apps/server/src/provider/AntigravityProvider.ts (73-95 `thinkingCapabilities`/`mergeLiveThinkingConfig`, 97-162 `sessionModelSlug`/`buildAntigravityModelsFromSession`, 288-307 `observeThinkingLevels`, 499-560 `onSessionStarted`, 574-597 `onConfigOptionsUpdated`, 651-698 `markSignedOut`/`clearAccountMetadata`, 760 `onAuthRequired`); acp/AntigravityAcpSupport.ts (274-279 `antigravityThinkingConfig`) | ported-to-Rust: the session-fed account state per profile (in memory, the host's life, as v1's draft); usage limits, slash commands, skills and runtime modes not carried; `_meta` thinking fast-path (reusing Grok's `_meta` format) and learning unseen models on live updates are GOAT 2 additions |
| src/probe_antigravity.rs (`probe_catalog_model_thinking` in `run_catalog_check`) | apps/server/src/provider/Drivers/AntigravityDriver.ts (349-356 `publishCatalog` per-model thinking-level reads, 827-875 `refreshModels`) | adapted: probes every non-default model in the disposable catalog session via `session/set_config_option` (bounded by step timeout and remaining check budget minus cleanup reserve, cancellable on sign-out, restoring the original model before `session/delete`); unlike v1 (:352), probes unconditionally even when the initial model has no `thought_level`, and skips models already covered by `_meta` (GOAT 2 addition) |
| src/flavor.rs (`session_started`, `config_options_updated`, `sign_in_required`, `observed_account`, `ObservedAccount`), src/engine.rs (the calls after session setup, on `config_option_update`, in `auth_required`), src/agents/antigravity.rs (the hooks, `accounts` shared by `with_home`) | apps/server/src/provider/Drivers/AntigravityDriver.ts (436-456 the runtime's `onSessionStarted`/`onSessionEvent`/`onAuthRequired` wiring); orchestration-v2/Adapters/AntigravityAdapterV2.ts (`onSessionStarted`, `onSessionEvent`) | adapted: v1's driver callbacks as flavor hooks |
| src/agents/antigravity_account.rs (`CatalogCheck`, `begin_catalog`/`request_catalog`/`end_catalog`, `on_change`, `sign_ins`) | apps/server/src/provider/Drivers/AntigravityDriver.ts (827-875 `refreshModels`); AntigravityProvider.ts (263 "Checking Antigravity availability."); ws.ts (2191-2216, `refreshModels` on refresh) | adapted: the catalog check is started by the probe in the background, once per profile, retried 5 minutes after a failure; a refresh with `refreshModels` starts it again at once, or queues one more behind a running check; the host hears the row changed |
| src/agents/antigravity_sign_in.rs, src/sign_in.rs (`FlowHandle::ask_code`, `verifying_with`), src/engine.rs (`setup`, `auth_*` for Antigravity) | apps/server/src/provider/AntigravityAuth.ts (336-434 runSignIn and the code-login link, 553-583 respond, 676-690 interaction, messages); Drivers/AntigravityDriver.ts (508-603 codeLogin, 648-659 onAuthenticated -> publishCatalog, 721 authMethods) | ported-to-Rust for the agy CLI's code login; a harness runtime is refused with a fixed message |
| src/bin/mock_flavors/antigravity_fx.rs (`GOAT_ACP_ANTIGRAVITY_LOGIN_STATE`, `--login`) | apps/server/scripts/acp-mock-agent.ts (scenario style) | GOAT 2 addition |

## Not carried (v1 has it, GOAT 2 does not yet)

Antigravity, needing adapter machinery the GOAT 2 driver does not have: background work that outlives
the prompt (`toolOutlivesPrompt`, `postSettleCommandHold`, `enablePostSettleContinuation`,
`deferFinalizeForBackgroundWork`, `wakeOnDetachedRequest`, `replyEndsWithUsageUpdate`,
`preserveRuntimeOnSettledInterrupt`), `promptInactivityTimeout`, `compactViaAdvertisedCommand`,
per-turn Gemini usage, the installer's compatibility advisory in the handshake refusal, the
profile-directory readers (`AntigravityTurnOutcome.ts`, `AntigravityExecutedModel.ts`,
`AntigravityChildWork.ts` transcripts, `AntigravitySubagentTranscript.ts`, `AntigravitySessionFiles.ts`,
`AntigravitySwarmWork.ts` disk members), swarm tool presentation titles
(`normalizeAntigravitySwarmToolPresentation`), edit patch
location (`AntigravityEditLocation.ts`), the picked `_t3/session-mode` under the runtime-mode
ceiling, the browser-suppression preflight and user skill/rule linking (Node helper), `agy acp --login`
code login (helpers `parse_authorization_url(Code)` and `login_response` are ported), installation
resolution and updates.

Antigravity provider status: the sign-in of a runtime with a harness (`agy_acp_server`: ACP
`authenticate`, GOAT's browser helper, loopback callback forwarding, AntigravityAuth.ts `complete`),
sign-out from settings (`logout`), managed release installs and updates (lane P2-U), the
withdrawn-version check of the model manifest, and usage limits (antigravityUsageLimits.ts: quota
windows, not a model list). Per-model thinking-level reads of `publishCatalog` are now carried inside
`run_catalog_check` (via `session/set_config_option` and `_meta` fast-path). The
catalog check runs once per profile when the probe knows nothing about the account, and again on
each provider refresh with `refreshModels` (v1 ws.ts:2191-2216 calling AntigravityDriver.ts:827-875
`refreshModels`): the host passes it as `ProbeOptions::refresh_models` and the probe starts a new
check even after a finished, failed or signed-out one, or queues exactly one more behind a running
check (`AntigravityAccounts::request_catalog`, `tests/antigravity_refresh.rs`). Each running check
holds a `CatalogClaim`; a sign-in's check takes the claim over (`recheck`) and keeps a queued
refresh, so the older check's end neither marks it done nor takes that refresh. The per-profile
bound evicts only a profile whose check is not running. A queued refresh's run gets a fresh claim
in the same lock that ends (or gives up) the check before it, and its task starts no session once a
sign-in has taken that claim over (`CatalogHold::start_run`); a refresh whose run had not started
then stays queued behind the sign-in's check, so a cancelled sign-in still runs it once. As in v1
(`Effect.scoped` then `Effect.timeoutOrElse("90 seconds")`, AntigravityDriver.ts:842-853) the
bound covers the whole check, session delete and shutdown included; on expiry the agent's process
group is killed (`tests/antigravity_refresh.rs`
`a_hung_session_delete_ends_at_the_bound_and_kills_the_agent`).

fx: replay
fixtures (`record-fx-acp-replay-fixture.ts`) belong to P2-D; probes (`status.ts`) belong to the probe slice.
