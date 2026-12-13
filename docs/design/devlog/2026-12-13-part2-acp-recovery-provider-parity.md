# Part 2: ACP Recovery, Provider Protocol Parity, and BYOK Circuit Breaker

## Goal
Deliver the four scoped reliability and provider-parity upgrades for GOAT 2 without touching `crates/goat2-host-core/src/`, `tool_assembler.rs`, `pending_command_registry.rs`, or `apps/mobile/`:

1. **ACP recovery & step-boundary FSM (`crates/goat2-engine-acp`)**: classify Antigravity mid-stream transport drops, quota exhaustion (emitting `EngineEvent::UsageLimited` without restarting the process), and corrupted thinking signatures (retiring the poisoned session ID across restarts so `session/resume` never poison-loops); replace ad-hoc steer booleans with an explicit `usage_update` `StepBoundary` FSM and safe tool-only `steer_read` upholding `STEER-01`.
2. **Codex `0.177.4` parity (`crates/goat2-engine-codex`)**: forward `clientTurnId` on `turn/start` (and decode it on `TurnInfo`), and add `thread/metadata/list` protocol types, 30s optional-read deadline, and `CodexSession::list_thread_metadata` with dual session-secret and credential redaction.
3. **Claude `2.1.346` parity (`crates/goat2-engine-claude`)**: honor `notText` on file-change and `Read` tool results (skipping text-diff synthesis / line counts and emitting a scrubbed, bounded `tool_summary`), and capture prompt-cache miss telemetry (`diagnostics.cache_miss_reason` in both nested object and flat string shapes, deduplicated per `message_id` in a bounded buffer).
4. **BYOK provider circuit breaker (`crates/goat2-host-media-gen`, `crates/goat2-contracts`, `crates/goat2-host-mcp`, `crates/goat2-host-ws`)**: fail fast with a bounded cooldown and operator-visible circuit state (`MediaProviderStatus.circuit`), deprioritize open-circuit providers on `Auto` routing without marking them unconfigured, keep client HTTP 4xx errors non-tripping / neutral in `HalfOpen`, reset on operator key updates or toggles, and map `CircuitOpen` to HTTP 503 + `Retry-After` and MCP `ErrorCode::Unavailable`.

## Baseline & Audit Evidence
- Baseline commit (observed): `f5ffafa725` (`goat/631ada91` branched from `origin/goat2`).
- Baseline ratchets (observed): `pnpm run check:ratchets` passed (`host-core-src-lines: 110329 / 110330`; `rust-production-unwrap-expect: 1943 / 1943`).
- Codex wire shapes (observed): inspected `codex app-server generate-json-schema --experimental` for `TurnStartParams.clientTurnId` and `ThreadMetadataListParams` / `ThreadMetadataListResponse`.
- Claude `cache_miss_reason` wire shape (observed): committed fixture `crates/goat2-engine-claude/tests/fixtures/v1/claude_background_task_wake.ndjson` emits nested `diagnostics.cache_miss_reason.{type, cache_missed_input_tokens}`.
- Dual A-Gate design audits (reported, 2026-12-13, two independent `antigravity / gemini-4-neon` reviewers):
  - Audit 1 (`BLOCK` -> resolved in build): flagged 3 P0s — parallel tool-only `STEER-01` race (fixed by requiring all tools in the step terminal with none failed and no running non-schedule tools), pre-steer tool completing `BetweenSteps` / multi-steer pinning (fixed by tracking per-step `started_tool_ids` and pinning awaiting tool steps to `max_prompt_seq`), and `retire_session` poison-loop across `with_home`/`with_target` (fixed with shared `RetiredSessions` + `factory_handshake` resume bypass) — plus P1s on `UsageLimited` rollback ordering, `-32603` vs `-32000` auth priority, and strict RFC 3339 `reset_at` validation.
  - Audit 2 (`PASS_WITH_CHANGES` -> resolved in build): flagged 7 P1s — nested `cache_miss_reason` object shape, bypassing `track_snapshot_usage` early return with bounded non-empty dedup, 30s `optional_read` deadline + dual redaction on `list_thread_metadata`, short-circuiting `notText` before `patch_line_counts` + scrubbed `Read` `tool_summary`, `HalfOpen` `release_neutral()` + client HTTP 4xx separation on BYOK breaker, `Auto` deprioritization keeping `ready = detected && enabled`, and contracts TS/JSON schema codegen sync.

## Decisions
- **Session retirement on `CorruptedThinkingSignature`**: stored in a bounded `Arc<Mutex<...>>` `RetiredSessions` registry shared across `Antigravity::with_home` / `with_target` so `factory_handshake` forces `session/new` and updates the thread's `engine_ref` instead of re-loading the corrupted session on disk.
- **StepBoundary FSM (`crates/goat2-engine-acp/src/engine/step_boundary.rs`)**: tracks `known_root_tools`, per-step `started_tool_ids`, and `AwaitingToolStep { step_index, max_prompt_seq, tool_ids, had_completed, had_failed }` so tool-only `steer_read` only settles steers after every newly started root tool in that step completes cleanly with zero unresolved permission declines.
- **Codex error scrubbing**: `CodexSession::list_thread_metadata` scrubs RPC/parse errors through both `self.redact.diagnostic(...)` and `self.output_redaction.scrub_output_text(...)` so the session's GOAT MCP bearer token can never leak in error strings (caught RED->GREEN by `codex_0_177_4_protocol.rs`).
- **BYOK circuit breaker placement**: implemented in `crates/goat2-host-media-gen/src/circuit_breaker.rs` with wire types in `crates/goat2-contracts/src/media_gen.rs` and HTTP/MCP mappings in `crates/goat2-host-ws` and `crates/goat2-host-mcp`, keeping `crates/goat2-host-core/src/` net lines at `0`.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `goat/631ada91` | Part 2 implementation lane | ACP recovery + StepBoundary FSM, Codex 0.177.4, Claude 2.1.346, BYOK circuit breaker | `d74fe280bc` -> Round 1 C-Gate fix commit (2026-12-13) |

## C-Gate Review Round 1 Fixes (2026-12-13)
- **Reviewer 1 (`BLOCK` -> resolved)**:
  - P0-1: gated `classify_stderr_line_with_secrets` to error/fatal stderr lines only (ignoring glog `I`/`W`/`D`, benign `429`/`GOAWAY`/`thought_signature` logs, and quota stderr so `session/prompt` emits `UsageLimited` without killing); required HTTP/status context for `429` and failure context for `thought_signature`; stopped pushing JSON object keys into `collect_json_strings`; upgraded `HARNESS_FAILURE_LOG` with corrupted thinking signature to `FailAndRetire`.
  - P1-1: computed `needs_step_end = usage_update_ends_steps && is_step_open()` in `SteerSteps::on_steer_sent` so steers sent while `BetweenSteps` during pre-steer tool execution are never stranded across the next step.
  - P1-2: added `SteerSteps::on_non_completing_root_tool` for `ToolRoute::Handled` subagent tools and `schedule_tool_calls` so `StepBoundary` reopens cleanly from `BetweenSteps`.
  - P1-3: added `AcpFlavor::stderr_line_with_secrets` so `extra_secrets` are scrubbed before any 240-char truncation.
  - P1-4: threaded `usage_limit` into `Shared::settle_with_options` -> `finalize_checked_with_usage_limit` so `EngineEvent::UsageLimited` is emitted atomically inside the single `state` lock only when `!interrupted && matches!(outcome, TurnOutcome::Failed { .. })`.
  - P2s: interpolated only validated `usage_limit_reset_at` into `user_message`, added calendar `days_in_month` validation in `is_valid_rfc3339_timestamp`, added corrupted-signature fallback in `factory_handshake`, and replaced `unreachable!` in `step_boundary.rs` with `with_in_step`.
- **Reviewer 2 (`BLOCK` -> resolved)**:
  - P1-1: added `self.circuit_breaker.reset(provider)` in `MediaGenService::delete_provider_api_key`.
  - P1-2: bumped `entry.epoch` on every circuit cycle transition (`Closed->Open`, `HalfOpen->Open`, `HalfOpen->Closed`), guarded `HalfOpen` arms on `is_half_open_probe`, and moved `last_error_*` writes inside `Closed`/`HalfOpen` arms so stale pre-outage permits never corrupt `Open`/`HalfOpen`/recovered state.
  - P2-1: trimmed and filtered non-empty `settings.run_id` when populating `clientTurnId`.

## Verification Proofs
All results below are **observed** on this worktree after Dual C-Gate Round 1 fixes:
- RED proof (ACP tool-only `steer_read`): `a_completed_post_steer_tool_only_step_settles_steer_read_at_usage_update` failed before the FSM change (`left: []`, `right: [([InputId("in-2")], Completed)]`).
- RED proof (Codex error redaction): `codex_0_177_4_client_turn_id_and_thread_metadata_list_session_round_trip` failed before adding `output_redaction.scrub_output_text` to RPC errors (`tok goat-codex-tok-777` leaked in `EngineError::Unsupported`).
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` -> **6 passed; 0 failed**.
- `cargo test -p goat2-engine-acp --lib -- --skip timeout_kills_grandchild_process_group` -> **707 passed; 0 failed**.
- `cargo test -p goat2-engine-acp --test antigravity_resilience` -> **7 passed; 0 failed**.
- `cargo test -p goat2-engine-codex --lib` -> **114 passed; 0 failed**.
- `cargo test -p goat2-engine-codex --test protocol --test codex_0_177_4_protocol` -> **6 passed; 0 failed**.
- `cargo test -p goat2-engine-claude --lib` -> **158 passed; 0 failed**.
- `cargo test -p goat2-host-media-gen --lib` -> **42 passed; 0 failed**.
- `cargo test -p goat2-host-mcp media_gen` -> **passed; 0 failed**.
- `cargo test -p goat2-host-ws media_gen` -> **10 passed; 0 failed**.
- `cargo fmt --all --check` -> **passed**.
- `cargo clippy -p goat2-contracts -p goat2-engine-acp -p goat2-engine-codex -p goat2-engine-claude -p goat2-host-media-gen -p goat2-host-mcp -p goat2-host-ws --all-targets --no-deps -- -D warnings` -> **passed (0 warnings)**.
- `pnpm --filter @goat2/contracts-rs typecheck` -> **passed**.
- `pnpm run check:ratchets` -> **passed (0 regressions; `crates/goat2-host-core/src/` untouched)**.
- `node scripts/check-discipline.ts $(git merge-base origin/goat2 HEAD) HEAD` -> **0 finding(s)**.
- `NOT RUN:` `cargo test --workspace` (scoped to touched crates), `apps/mobile` simulator/emulator checks (`apps/mobile/` untouched), `pnpm run check:i18n` (no UI i18n strings modified), `ci:*` opt-in GitHub Actions labels (merge freeze requires 0 `ci:*` labels).

## Open Gaps
1. Complete Dual C-Gate Round 2 verification (`continueFrom` on both `antigravity / gemini-4-neon` reviewers) confirming 0 P0/P1 findings.
2. Open Ready PR against `goat2` (`0` `ci:*` labels, `merge=false`), link & watch Fast CI, and report via `origin.report`.
