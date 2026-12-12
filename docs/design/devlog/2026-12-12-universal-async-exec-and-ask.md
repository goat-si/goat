# Universal Async Command Execution & Non-Blocking User Questions

## Goal

Make two engine-agnostic capabilities first-class in GOAT 2 so every provider (Codex, Claude, ACP/Antigravity, Cursor, OpenCode, SDK) shares the same host-backed workflow:

1. **Universal async background commands (`process.run`, `process.read`, `process.list`, `process.stop`)**:
   - Any agent can launch a long-running shell command (CLI jobs, builds, test suites, log/event watchers) through the host without spawning an LLM subagent solely to wait for it.
   - Supports an optional short initial wait (`waitMs`, default `0`, cap `30_000`) to return fast commands inline, then detaches and automatically wakes the owning thread via the durable host wake queue (`Msg::Wake`, `InputSource::System`, idempotent `client_request_id`) when the process exits, times out, or emits matching stdout line events in `monitor` mode.
   - Runs under strict runtime-mode and approval gates (`Plan` refused, `ApprovalRequired` gated behind approval), scrubs host credentials from child environments, redacts labels and captured output prior to spooling and snapshotting, enforces per-thread and global concurrency caps with atomic idempotency reservation, isolates process groups / Windows JobObjects for descendant teardown, and cleans up on `process.stop`, thread Stop/StopCascade/Archive/Delete/Settled, and `Host::shutdown`.
2. **Universal non-blocking async user questions (`request.ask { nonBlocking: true }` + Codex native bridge)**:
   - Any agent can ask structured or free-text questions while continuing independent work (`nonBlocking: true`): `request.ask` refuses `Approval`, records `RequestResponseMode::Async` on `RequestOpened.response_mode`, returns `SurfaceResult::Ok` immediately instead of forcing a turn pause, and when the person answers while a run is active, the host delivers the reply with `InputMode::Steer` (or `InputMode::Followup` when idle).
   - `goat2-engine-codex` parses and projects `AgentMessage.delivery = "async"` (`AssistantDelivery::Async`) and structured `AgentMessage.questions`, without letting an async side-question prematurely mark `owned.answered_turn` or subagent final output.
   - Web client projects `ThreadCard.activeBackgroundProcesses` into the existing Recessed Precision background-work banner (`command` / `monitor`, Stop clears both active children and parent background processes) and treats `responseMode === "async"` asks as non-blocking ("working behind question") in `BotChat.tsx` and `ThreadColumn.tsx`.

## Baseline & Implemented Architecture

- **Baseline commit:** `c7c546cda5b` (`origin/goat2`, 2026-12-12)
- **Implemented 4-layer vertical wiring:**
  - **Layer 1 (Pure Logic — `crates/goat2-host-kit/src/process_bg.rs`, re-exported via `goat2-host-ports`):**
    - `HeadTailBuffer` (`16 KiB` head + `48 KiB` tail UTF-8-safe bounded output ring), `MonitorMatcher`, timeout/wait clamping (`waitMs <= 30s`, `completion` 30m/2h, `monitor` 5m/30m), `MAX_RUNNING_PER_THREAD = 8`, `MAX_GLOBAL_RUNNING_PROCESSES = 64`, `MAX_LINE_BUFFER_BYTES = 64 KiB`, `MAX_MONITOR_LINE_BYTES = 4 KiB`, `should_scrub_env_key`, `normalize_label`, and `format_completion_wake` / `format_monitor_wake`.
  - **Layer 2 (Contracts & Engine):**
    - `crates/goat2-contracts/src/card.rs`: `BackgroundProcessSummary` and `ThreadCard.active_background_processes`.
    - `crates/goat2-contracts/src/log/run_events.rs`: `RequestResponseMode::Async` (`"async"`).
    - Generated TypeScript types and JSON schemas updated via `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`.
    - `crates/goat2-engine-codex/src/{protocol/server.rs, items.rs, engine/actor_notifications.rs}`: `CodexAsyncQuestion`, `AgentMessage { delivery, questions }` -> `AssistantDelivery::Async`, fallback formatted question body, excluded from `answered_turn` / subagent final output.
  - **Layer 3 (Host Process Runner, MCP & Web UI):**
    - `crates/goat2-host-terminal/src/{bg_process.rs, bg_process_supervisor.rs, bg_process_tests.rs}`: host-wide `BgProcessManager` with `BgProcessWakeSink`, `spawn_locked` + `NoConsoleWindow`, Unix `-pgid` `SIGTERM` -> bounded grace -> `SIGKILL` descendant teardown, Windows `CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED` + `goat2_engine_api::windows_job` kill-on-close JobObject, atomic `IdempotencySlot::InFlight` + per-thread/global capacity reservation via RAII `StartReservationGuard`, deterministic `inline_waiter_active` / `inline_claimed` / `inline_waiter_done` handshake (no `yield_now` race), bounded 64 KiB line buffering with pre-spool secret redaction (including split-write secrets), and redacted explicit/command-derived labels.
    - `crates/goat2-host-core/src/core/{host_mcp.rs, host_runs.rs, card_overlay.rs, host_lifecycle.rs, actor/handle.rs, actor/resolve.rs, instructions.rs, instructions_catalog.rs}`: `McpState.bg_processes`, `Host::refresh_overlay_card`, `ThreadCard` overlay, `Host::shutdown` & actor Stop/StopCascade/Organize/Delete/Settled teardown, `RequestResponseMode::Async` -> `InputMode::Steer` when `active_run.is_some()`, and gated `RULE_WAITING_PROC` when `process.run` is listed (preserving `prompt_budget.json` exact byte counts).
    - `crates/goat2-host-mcp-catalog/src/catalog/process.json` & `registry.json`: `process.{run,read,list,stop}` (`capability: "terminal.operate"`, `idempotency: "key"`, `keyRequired: true`, `reconcile: "process.list"`) and `request.ask.nonBlocking`.
    - `crates/goat2-host-mcp-dispatch/src/{mcp/extra_dispatch/process.rs, mcp/extra_dispatch/process_and_async_ask_tests.rs, core/mcp_ops/attachments_requests.rs}`: host handlers, `card.resolved_cwd()`, `is_approval_gated_write_path`, and `nonBlocking: true` returning `SurfaceResult::Ok` while refusing `AskKind::Approval`.
    - `apps/web/src/composer/{threadComposerBanners.ts, threadComposerBanners.test.ts}`, `apps/web/src/app/BotChat.tsx`, `apps/web/src/threads/thread-mode/ThreadColumn.tsx`: background process banner projection, mixed child+process `stopParentBackgroundWork`, and `hasBlockingOpenRequest`.

## Independent C-Gate Review (Round 1) & Fixes

Reviewer: Codex `gpt-6.1-terra` (`reasoningEffort: xhigh`), Round 1 verdict `REQUEST_CHANGES` (0 P0, 5 P1, 3 P2). All 8 findings addressed before Round 2:

| Severity | Finding | Fix Applied & Verification |
|---|---|---|
| **P1-1** | Raw secrets written to spool file before redaction | Bounded line/chunk assembly (`bg_process_supervisor.rs`) redacts via `goat2_secret_redaction::redact_text` before writing to spool or `HeadTailBuffer` (handles split writes across chunks). Verified by `spool_file_and_labels_redact_secrets_including_split_writes`. |
| **P1-2** | Stop/timeout could leave descendants alive (Unix SIGTERM-ignoring child; Windows shell-only kill) | Unix checks `process_group_alive(pgid)` (`kill(-pgid, 0)`) through grace deadline and escalates `SIGKILL` to `-pgid`. Windows spawns with `CREATE_SUSPENDED` + `goat2_engine_api::windows_job::own` + `resume_suspended` and drops the kill-on-close JobObject on stop/timeout/exit. Unix descendant teardown verified by `stop_kills_sigterm_ignoring_descendant_that_outlives_shell`. |
| **P1-3** | Concurrent duplicate `clientRequestId` could spawn twice; no host-wide cap | Atomic `IdempotencySlot::InFlight(Arc<Notify>)` + `reserved_by_thread` + `reserved_global` (`MAX_GLOBAL_RUNNING_PROCESSES = 64`) under lock before spawn, released on error via RAII `StartReservationGuard`. Verified by `concurrent_retries_with_same_idempotency_key_execute_once`. |
| **P1-4** | Banner Stop missed parent background processes when child work also existed | `stopParentBackgroundWork` also sends `stop_thread` for parent when `activeBackgroundProcesses.length > 0` alongside child stops. Verified by mixed-work test in `threadComposerBanners.test.ts`. |
| **P1-5** | `yield_now()` race between inline `waitMs` completion and completion wake | Replaced with deterministic mutex + `Notify` handshake (`inline_waiter_active`, `inline_claimed`, `inline_waiter_done`) + cancel-safe `InlineWaiterGuard`. |
| **P2-1** | Command-derived and explicit labels were unredacted | Redact `params.label` and `command` via `goat2_secret_redaction::redact_text` before `normalize_label`. Verified in `spool_file_and_labels_redact_secrets_including_split_writes`. |
| **P2-2** | Unbounded `read_until(b'\n')` allocation in monitor mode | Unified bounded 8 KiB chunk reader with `MAX_LINE_BUFFER_BYTES = 64 KiB` flush split + `MAX_MONITOR_LINE_BYTES = 4 KiB` monitor line cap. Verified by `monitor_bounds_unterminated_long_stream_without_unbounded_growth`. |
| **P2-3** | Devlog still reflected Cycle 0 unstarted state | Updated this devlog with final wiring, review resolutions, verification proofs, and `NOT RUN:` list. |

### Independent C-Gate Review (Round 2) & Fixes

Same Codex `gpt-6.1-terra` reviewer (`continueFrom`), Round 2 identified 4 boundary P1s (0 P0, 0 P2/P3). All 4 resolved and verified:

| Severity | Finding | Fix Applied & Verification |
|---|---|---|
| **R2 P1-1** | Secret straddling the 64 KiB forced-split point could evade separate prefix/suffix redaction | `pump_stream` redacts the entire buffered 64 KiB window via `redact_text` BEFORE splitting off the 256-byte tail overlap. Verified by `redacts_secret_straddling_forced_64kib_split_boundary` (tests both 65,280 B split boundary and 65,536 B read boundary). |
| **R2 P1-2** | Cancellation between registry commit and `File::create().await` could leave an unsupervised `Running` entry | Moved `tokio::fs::File::create` ahead of `spawn_locked(|| cmd.spawn())` so zero `.await` points exist between OS spawn, registry commit, and `supervise_process` launch. |
| **R2 P1-3** | Inline wait timeout boundary captured return snapshot outside the lock deciding `inline_claimed` | Added `ProcessEntry::snapshot_locked`, capturing the returned snapshot inside the same mutex guard that decides `inline_claimed` / `inline_waiter_active = false` (and capturing `initial_snapshot` before supervisor spawn for `waitMs == 0`). Verified by `inline_wait_timeout_boundary_never_double_delivers_or_drops_completion`. |
| **R2 P1-4** | Normal Unix shell exit left backgrounded descendants unsupervised | Added `reap_remaining_unix_group` on normal Unix shell exit (matching Windows kill-on-close JobObject drop). Verified by `normal_shell_exit_cleans_up_orphaned_background_descendant`. |

## Verification Proofs

- `scripts/disk-preflight.sh` -> exit 0 (`335 GB free`, `dev-machine-check: ok`).
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` -> **6 passed, 0 failed**.
- `node scripts/mcp-catalog-codegen.ts --write` -> `in sync`.
- `python3 scripts/check-layers.py --manifests` -> `ok, 59 crates, 0 without a layer, 0 layer violations`.
- `cargo fmt --check` -> exit 0.
- `pnpm check:ratchets` -> **ALL PASS** (0 regressions; `raw-engine-cwd-reads: 0/0`, `unlocked-spawns-and-pipes: 0/0`, `windows-visible-child: 0/0`, `prompt-budget: 15116/15129`, `host-core-inner-fields: 61/61`, `host-core-src-lines <= 119810`).
- `pnpm --filter @goat2/web exec vitest run src/composer/threadComposerBanners.test.ts` -> **14 passed, 0 failed**.
- `pnpm -r typecheck` & `pnpm --filter @goat2/web typecheck` -> exit 0 (0 errors).
- `pnpm check:i18n` -> exit 0 (`0 missing keys, 0 problems, 0 new hardcoded`).
- `cargo test -p goat2-host-kit process_bg` -> **5 passed, 0 failed**.
- `cargo test -p goat2-host-terminal bg_process` -> **7 passed, 0 failed** (0 compiler warnings).
- `cargo test -p goat2-engine-codex async_delivery` -> **1 passed, 0 failed**.
- `cargo test -p goat2-host-core --lib instructions` -> **31 passed, 0 failed**.
- `cargo test -p goat2-host-mcp-catalog` -> **14 passed, 0 failed**.
- `cargo test -p goat2-host-mcp --lib` -> **258 passed, 0 failed**.
- `cargo test -p goat2-host-mcp-dispatch --lib process_and_async_ask` -> **5 passed, 0 failed**.
- `cargo check --workspace --all-targets` -> exit 0 (0 errors), `.dSYM` count = `0`.
- `NOT RUN:` Windows native execution/JobObject runtime test (macOS host; Windows JobObject path is code-reviewed and cross-checked against `goat2_engine_api::windows_job`, to be validated on Windows CI).
- `NOT RUN:` Mobile (`apps/mobile`) UI projection and iOS Simulator build/screenshot (`apps/mobile/` production code was intentionally left untouched in this slice; `apps/mobile` TypeScript typecheck ran and passed via `pnpm -r typecheck`).
- `NOT RUN:` Full cross-platform CI (`scripts/ci-full.sh`) and remote Pen 2 routing for `process.*` (scoped to a follow-up wave; unsupported remote routing explicitly refuses with `not_supported`).

## Active Branches / Follow-Up Gaps

- Branch: `goat2_async_exec_ask` (base `c7c546cda5b`; commit SHA recorded in commit & Cycle D report).
- Follow-up wave candidates:
  1. Remote Pen 2 host-routable `process.*` execution (`host` parameter) after local semantics stabilize.
  2. Mobile (`apps/mobile`) background process status banner + non-blocking ask indicator (requires `GOAT Dev iPhone` Hermes simulator verification + screenshot evidence per `AGENTS.md`).
