# ACP & Rust Engine/Host Deep Audit Closeout (2026-12-11)

## Goal

Audit GOAT 2's Rust engine drivers and host actor lifecycle against protocol specifications and current runtime behavior on `goat2`, coordinate non-overlapping driver findings with active sibling lanes, and close every remaining proven P0/P1 gap across `goat2-engine-codex`, `goat2-engine-claude`, `goat2-engine-acp`, `goat2-engine-opencode`, `goat2-engine-sdk`, and `goat2-host-core` with regression tests and independent review.

## Baseline & Audit Evidence

- **Initial audit base:** `0d96d8efc07`; merged with current `origin/goat2` (`1df34f41d46`, 2026-12-11).
- **Already landed on `origin/goat2` (verified by reading code, not duplicated):**
  - ACP v2 `usage_update` pending usage, subagent tracker decoupling, plan mode (`#5147`).
  - ACP `reports_turn_started`, `alwaysLoad` capability alignment (`#5151`).
  - ACP agent CLI alignment, session recycle, cleartext Basic auth guard in `goat2-engine-opencode` (`#5163`, `#5175`), and canonical `file://` PDF `resource_link` (`#5137`, `0e61232078b`).
  - `goat2-engine-codex` `thread/compact/start` and `approvals_reviewer: "auto_review"` for `RuntimeMode::Auto`.
  - `goat2-engine-cursor` native parity (`#5185`, `1df34f41d46`).
- **Zero-overlap boundaries (kept untouched in this slice):**
  - `crates/goat2-engine-cursor/**` (landed in `#5185`; protocol notes handed off to that lane).
  - `crates/goat2-host-core/src/{mcp,bot}/**` (active sibling lane).
  - `EngineFactory::fork()` in `goat2-engine-codex` / `goat2-engine-acp`, `crates/goat2-engine-acp/src/mcp.rs` HTTP/SSE, `goat2-host-mcp`, `goat2-host-forge` (active sibling lane).
  - `crates/goat2-engine-sdk/src/muse/**` (active sibling lane).

### Verified P0/P1 Audit Matrix (Closed in This Slice)

| ID | Severity | Crate | Area | Fix Summary (observed & tested) |
|---|---|---|---|---|
| `CODEX-01` | P0 | `goat2-engine-codex` | Streaming & plan notifications | Wired `item/plan/delta`, `item/reasoning/summaryTextDelta`, `item/reasoning/textDelta` to `EngineEvent::ContentDelta` and `turn/plan/updated` to `TurnItemBody::TodoList` in `crates/goat2-engine-codex/src/engine/actor_notifications.rs`. |
| `CODEX-02` | P0 (Security) | `goat2-engine-codex` | Command approval bypass | Added `kind: Option<String>` on `CommandApprovalParams` (`src/protocol/server.rs`), tightened `approvals.rs` (`command_allows_session_allowance`, `command_options`, `command_decision_for`, `full_access_accepts_command`), and gated `actor_turns.rs` / `actor_control.rs` so network approvals, `humanCommand`, and restricted `availableDecisions` are never auto-accepted or cached as session allowances. |
| `CODEX-04` | P1 | `goat2-engine-codex` | Error classification | Added 7 newer error codes (`apiKeySpendLimitExceeded`, `projectSpendLimitExceeded`, `organizationSpendLimitExceeded`, `modelNotFound`, `policyCapacityUnavailable`, `bioPolicy`, `inferenceHookDenied`) to `KNOWN_CODES` and classified `bioPolicy` / `inferenceHookDenied` as `PermissionError` in `src/retry.rs`. |
| `CODEX-06` | P1 | `goat2-engine-codex` | Account/plan probe labels | Mapped `gcp` account to `ProviderAuthSource::CloudIam` and added `"sci"` / `"sci_plus"` plan labels in `src/probe/account.rs`. |
| `CODEX-07` | P1 | `goat2-engine-codex` | Active writer conflict error | Added `active_writer_message` in `src/retry.rs` and wired it across `src/engine/start.rs` (`thread/resume`), `src/engine/actor_timers.rs` (`turn/start`), and `src/engine/actor_internal.rs` (`thread/compact/start`). |
| `CLAUDE-01` | P0 | `goat2-engine-claude` | Control request hang | Handled `ui_push` (`control_success(id, {})`) and `ui_request` (`control_success(id, {"action":"cancel"})`) in `src/engine/inner_control.rs` instead of leaving unhandled control requests pending. |
| `CLAUDE-02` | P0 | `goat2-engine-claude` | Account-switch resume refusal | Added `is_account_switch_resume_refusal` / `account_switch_resume_message` in `src/engine/results.rs` and wired into `src/engine/inner_messages.rs`. |
| `CLAUDE-03` | P1 | `goat2-engine-claude` | Scheduled task lifecycle | Tracked `cron` / `scheduled` / `scheduled_task` / `loop` tasks in `State::scheduled_tasks` (`src/engine.rs`, `src/engine/inner_system.rs`, `src/engine/inner_process.rs`) so `has_pending_background_work()` and generation bumping keep sessions alive while scheduled work runs. |
| `CLAUDE-05` | P1 | `goat2-engine-claude` | Auto-compact window suffixes | Extended `valid_auto_compact_window` (`src/launch/parse.rs`) to accept `k`/`K`/`m`/`M` suffixes and reused it in `src/usage.rs::resolve_auto_compact_window`. |
| `ACP-01` | P0 | `goat2-engine-acp` | Teardown & closing flag race | Set `closing` at start of `stop()` / `force_stop()` / `fail_process()` (`src/engine/shared_teardown.rs`) and added `settle_with_closing` / `finalize_with_closing` (`src/engine/shared_settle.rs`) so `closing` flips under the state lock before emitting `TurnFinished` on terminal error/restart paths without firing on rolled-back steers. |
| `ACP-02` | P0 | `goat2-engine-acp` | Running subagent idle eviction | Added `SubagentTracker::has_running()` (`src/subagents.rs`) and wired it into `AcpSession::has_pending_background_work()` (`src/engine/session_engine.rs`). |
| `ACP-03` | P0 | `goat2-engine-acp` | Terminal sign-in orphan cleanup | Added `KillTerminalOnDrop` in `run_terminal_sign_in` and killed active `Waiting::Terminal` processes inside `FlowHandle::finish` (`src/sign_in.rs`). |
| `ACP-04` | P1 | `goat2-engine-acp` | Auth capability scoping | Advertised `clientCapabilities.auth.terminal` only during probe or `SignInAction::Discover` (`src/engine/factory_handshake.rs`). |
| `ACP-05` | P1 | `goat2-engine-acp` | Deferred finalize starvation | Gated `rearm_deferred_finalize()` inside `if had_events` in `src/engine/shared_rpc.rs` so empty notifications do not postpone settlement indefinitely. |
| `ACP-06` | P1 | `goat2-engine-acp` | Prompt RPC error redaction | Added `format_prompt_rpc_error` (`src/engine/shared_prompt.rs`) delegating to `sign_in::error_text` + `stderr::sanitize_error_text` (scrubbing explicit session secrets AND arbitrary provider credentials/tokens across both `error.message` and structured `error.data`), preferring `sign_in_message` on auth failures. |
| `ACP-08` | P1 | `goat2-engine-acp` | Generic ACP v2 subagent events | Generalized `subagent_update` / `session_message` parsing into `AcpFlavor::extract_subagent_session_event` (`src/flavor.rs`), supported optional status + title updates and sender/recipient direction guards (`src/registry/agents/claude.rs`, `src/subagents.rs`). |
| `ACP-10` | P1 | `goat2-engine-acp` | Bounded multimodal attachments | Normalized MIME types, bounded reads via `.take(limit + 1)` (10 MiB image, 20 MiB audio/PDF, 30 MiB cumulative cap), wired audio + embedded PDF context, and returned actionable errors instead of silently dropping empty, oversized, or invalid selected media (`src/engine/shared_prompt.rs`). |
| `ACP-11` | P1 | `goat2-engine-acp` | Elicitation response envelope | Extracted `text_generation_request_reply` in `src/engine/shared_requests.rs` and returned `{"action": {"action": "decline"}}` for `session/elicitation` / `_session/elicitation`. |
| `ACP-12` | P1 | `goat2-engine-acp` | `SigninPending` trait forwarding | Forwarded `start_continuation`, `start_continuation_gated`, `withdraw_memory`, `read_item`, and `running_program` on `SigninPending` (`src/engine/signin.rs`). |
| `OC-01` | P0 | `goat2-engine-opencode` | Dropped reconnect lockup | Added `ReconnectGuard` drop guard in `src/v2/runtime.rs::reconnect_with` and called `runtime.reconnect_with(10 * SECOND, None)` directly in `src/v2/session/consume.rs` so cancelled/timed-out reconnects always restore `reconnect_allowed = true`. |
| `OC-02` | P0 | `goat2-engine-opencode` | `question` tool session break | Recorded `name == "question"` tool IDs in `turn.completed_tools` on `session.tool.input.started` (`src/v2/session/route.rs`) and skipped `question` in `recover_tool` (`src/v2/session/consume.rs`) so question completions never break the session. |
| `OC-03` | P1 (Security) | `goat2-engine-opencode` | V1 server URL validation | Enabled `strict_announcement: true` in `src/v1/server.rs` so server announcements must match the bound loopback port. |
| `OC-05b` | P1 | `goat2-engine-opencode` | V2 MCP capability flag | Set `"supportsMcpTools": true` in `src/v2/capabilities.rs`. |
| `OC-07` | P1 | `goat2-engine-opencode` | Error fidelity & probe cleanup | Preserved `HttpError::InsecureCredentials` in `src/select.rs` and awaited `child.shutdown().await` on timeout in `src/v1/probe.rs`. |
| `PI-01` | P1 | `goat2-engine-sdk` | Atomic turn start rollback | Rolled back `state.turn` and `state.pending_prompts` on `send_under` error, deferred `wake.take()` + `ContinuationWithdrawn` until after write succeeds, and mapped `CallError::SendRefused` to `Declined` (`src/pi/session/engine.rs`). |
| `PI-02` | P1 | `goat2-engine-sdk` | Dropped interrupt `abort_pending` | Added turn-scoped `abort_generation` + `AbortPendingGuard` around `abort` / `clear_queue` in `PiSession::interrupt` (`src/pi/session/engine.rs`) that clears `abort_pending` and triggers deferred `start_probe` if `agent_settled` arrived while abort was in flight. |
| `PI-03` | P1 | `goat2-engine-sdk` | Bounded wake record buffer | Capped `state.wake.1` at `MAX_WAKE_RECORDS = 4_096` while compacting redundant streaming deltas (`*_delta` / `tool_execution_update`), reserving space for `agent_settled` and finalized `*_end` records, and explicitly withdrawing + exiting visibly if non-delta records overflow (`src/pi/session/pump.rs`). |
| `PI-04` | P1 | `goat2-engine-sdk` | Native resume capability flag | Set `"supportsNativeResume": true` in `src/capabilities/pi.json`. |
| `PI-05` | P1 (Security/Orphan) | `goat2-engine-sdk` | Extension fail-closed & process group | Changed `runtimeMode()` fallback in `src/pi/pi-goat-mcp-extension.ts` from `"full-access"` to `"approval-required"` and spawned stdio MCP children detached on Unix with `SIGTERM` -> 2s `SIGKILL` process-group escalation independent of leader liveness (cancelling the timer on leader exit only once `process.kill(-pid, 0)` confirms the group is empty). |
| `HC-02` | P1 | `goat2-host-core` | Premature interrupt on refused switch | Checked non-engine runless open requests (excluding requests closed by `stop_session`: `session_signins`, `preserved_signins`, `session_requests`) before stopping an active run or session in `src/core/actor/switch.rs`. |

## Decisions

1. **Preserve pinned schema contract in `goat2-engine-codex`**: Existing probe tests (`crates/goat2-engine-codex/tests/probe.rs`, `src/probe/tests.rs`) intentionally assert strict rejection of unknown `AccountShape`, `ConfigLayerSourceShape`, `CyberAccessProgramShape`, and `InputModalityShape` variants. Opening those enums is deferred to a coordinated schema upgrade PR rather than weakened here.
2. **Preserve canonical PDF `resource_link` in `goat2-engine-acp`**: Commit `0e61232078b` (`#5137`) intentionally pinned canonical `file://` `resource_link` in `crates/goat2-engine-acp/src/agents/antigravity_prompt.rs`; left untouched.
3. **Preserve local UI `runtime_mode` override on `provider.switch`**: Remote/agent dispatch already enforces `runtime_mode_escalation_denied` (`crates/goat2-host/tests/remote_dispatch_pen2.rs`); local person UI switches legitimately carry `runtime_mode` changes, so only the pre-interrupt runless-request check (`HC-02`) was changed in `switch.rs`.
4. **Exact session-owned request tracking for `HC-02`**: Instead of string-prefix heuristics alone, `switch.rs` checks exact membership in `self.session_signins`, `self.preserved_signins`, and `self.session_requests` (the exact sets closed by `drop_session()`), so switching away from a provider with an open engine `Signin` request remains permitted while host-level runless requests fail fast before interrupting an active run.
5. **Independent review round 1 fixes**: Closed all 3 P1 findings (ACP diagnostic credential redaction across `message` and `error.data`, Pi wake delta compaction + terminal preservation + explicit overflow exit, ACP non-silent error on empty/oversized/invalid audio/PDF) and both P2 findings (Unix process-group `SIGKILL` independent of leader exit, devlog clean-room sanitization + `origin/goat2` merge).

## Active Branches/SHAs

| Branch | Owner | Scope | Tip / Status |
|---|---|---|---|
| `goat/b766a568` | Deep audit closeout `$loop` | `goat2-engine-codex`, `goat2-engine-claude`, `goat2-engine-acp`, `goat2-engine-opencode`, `goat2-engine-sdk`, `goat2-host-core` | Pending final exact-head verification & PR |

## Verification Proofs

Observed on exact branch tip (merged with `origin/goat2` `1df34f41d46`, after independent review rounds 1 and 2):

- `cargo fmt --check` -> PASS (0 diffs).
- `cargo clippy -p goat2-engine-codex -p goat2-engine-claude -p goat2-engine-acp -p goat2-engine-opencode -p goat2-engine-sdk -p goat2-host-core --all-targets -- -D warnings` -> PASS (0 warnings, 0 errors).
- `cargo check -p goat2-host --all-targets` -> PASS (0 errors).
- `cargo check -p goat2-engine-cursor --all-targets` -> PASS (0 errors; `SubagentSessionEvent::State` kept backwards-compatible via `SubagentSessionEvent::Metadata`).
- `RUST_TEST_THREADS=4 cargo test -p goat2-engine-codex --lib --test probe --test approvals --test deep_audit_regressions` -> PASS (147 passed: 101 lib, 5 approvals, 3 deep_audit_regressions, 38 probe; 0 failed).
- `RUST_TEST_THREADS=4 cargo test -p goat2-engine-claude --lib` -> PASS (112 passed, 0 failed).
- `RUST_TEST_THREADS=4 cargo test -p goat2-engine-acp --lib` -> PASS (642 passed, 0 failed).
- `RUST_TEST_THREADS=4 cargo test -p goat2-engine-opencode --lib` -> PASS (469 passed, 0 failed).
- `RUST_TEST_THREADS=4 cargo test -p goat2-engine-sdk --lib --test pi_extension_stdio_mcp --test pi_send_gate --test pi_fake` -> PASS (252 passed: 181 lib, 1 pi_extension_stdio_mcp, 61 pi_fake, 9 pi_send_gate; 0 failed).
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib -- switch_blocker_tests::non_engine_runless_request_refuses_switch_without_interrupting_active_run switch_blocker_tests::the_switch_waits_for_what_the_store_would_refuse switch_blocker_tests::rapid_same_instance_switch_race_preserves_latest_model_selection` -> PASS (3 passed, 0 failed).
- `python3 scripts/check-layers.py --manifests` -> PASS (52 crates, 0 without a layer, 0 layer violations).
- `pnpm check:ratchets` -> PASS.
- `pnpm check:parity` -> PASS (0 findings).
- `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD` -> PASS.
- `NOT RUN:` Full `cargo test --workspace` (prohibited by local machine load rules; targeted per-crate test suites and `cargo check -p goat2-host --all-targets` run instead); Windows / Linux CI runners (run by PR fast CI).

## Open Gaps

1. **Pinned schema upgrade in `goat2-engine-codex`** (P2): Opening `InputModalityShape` (`video`) and newer `ConfigLayerSourceShape`/`AccountShape` variants requires a coordinated schema + probe fixture upgrade.
2. **Native parity in `goat2-engine-cursor`** (closed on `origin/goat2` via `#5185`): Handed off and landed separately.
