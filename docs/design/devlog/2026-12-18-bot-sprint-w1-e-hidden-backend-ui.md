# Bot Sprint W1-E (B-10): Unlock Hidden Backend UIs (`gate_script`, `bot.wait_until` Active Waits, `team_routines`)

## Goal
Expose three existing GOAT 2 host automation backends cleanly in the Web UI under the Recessed Precision design system (`DESIGN.md` `INV-01..10`) with minimal, strictly scoped Rust WS read/cancel hooks and full authorization/redaction boundaries:

1. **Active Waits (`bot.wait_until`)**: Inspect active watches and pending wakes per bot in the Bot Inspector (`apps/web/src/slot-features/bot-inspector/ActiveWaitsPanel.tsx`), displaying sanitized targets, source badge (bot session or worker thread), expiry/next check times, and cancel action.
2. **Pre-Check Script (`gate_script`)**: Inspect, create, update, and clear 0-token shell pre-checks (`gateScript`, `gateTimeoutMs`) cleanly on routine create and edit cards (`apps/web/src/settings/routines/GateScriptSection.tsx`), with minimal single-slot integration into `apps/web/src/settings/routines/RoutineRowCard.tsx` (`+6/-1` lines) to avoid merge friction with Lane W1-D.
3. **Team Routines (`team_routines`)**: Inspect file-based `<dataDir>/team-routines/*.{toml,json}` catalogs, surface sanitized parse warnings, visualize multi-step DAG stages, activate/run/pause/remove schedules, and author multi-step inline team routines (`apps/web/src/settings/routines/TeamRoutinesPanel.tsx`) under a `Routines` / `Team routines` tab switcher in `apps/web/src/settings/RoutinesSettingsPage.tsx`.

## Baseline & Audit Evidence
- **Base commit (`origin/goat2`)**: `441e3b2f407a` (2026-12-18).
- **Observed existing Rust backends** (inspected at `441e3b2f407a`):
  - `crates/goat2-host-bot/src/bot/waits.rs`: persisted bot waits and pending wakes already existed, lacking UI read/cancel WS hooks.
  - `crates/goat2-host-scheduler/src/gate_script.rs` & `crates/goat2-host-ports/src/scheduled_tasks/`: `gate_script` and `gate_timeout_ms` existed on `TaskRecord`/`TaskView` and MCP, but were not wired into WS `ClientFrame`/`ScheduledTaskView` or Web UI.
  - `crates/goat2-host-scheduler/src/team_routines.rs`: declarative TOML/JSON multi-step DAG executor and inline/reference prompt resolver existed, lacking a host catalog WS command and Web UI.
- **Scope boundary verification (observed)**: zero edits in `unshipped.rs`, `webhook_template.rs`, `gateway/*`, or `mcp/events.rs`; `apps/web/src/settings/routines/RoutineRowCard.tsx` touched by a single `preCheckSlot?: ReactNode` mount slot (`+6/-1` lines).

## Decisions
1. **Strict local-UI-only boundary for `gate_script`, bot waits, and team routine catalog**:
   - `ListBotWaits`, `CancelBotWait`, `ListTeamRoutines`, and `UpdateScheduledTask` with `gateScript`/`gateTimeoutMs` are `PhoneFramePolicy::LocalUiOnly` (`crates/goat2-host-ws/src/ws/phone_policy.rs`).
   - `strip_nonlocal_scheduled_task_fields` (`crates/goat2-host-ports/src/scheduled_tasks/edit.rs`) strips `gate_script`, `gate_timeout_ms`, and inline `goat-team-routine/v1` prompt bodies (which may carry routine- or step-level gate commands) from `scheduled_tasks`, `scheduled_task`, and `scheduled_task_run.task` at both `WsHost::command_from_phone_connection` (`crates/goat2-host-core/src/core/commands/ws_host.rs`) and the WS transport boundary (`crates/goat2-host-ws/src/ws/connection.rs`).
2. **Locked merged-task authority validation & unbound local team-routine creator authority**:
   - Added `ScheduledTaskService::update_task_checked` (`crates/goat2-host-ports/src/scheduled_tasks/service.rs`) and `prepare_ws_update_authority` (`crates/goat2-host-ports/src/scheduled_tasks/edit.rs`) so WS updates validate the merged task under the store lock — refusing rebind to a non-FullAccess thread or unbind without verified FullAccess authority whenever a `gate_script` is retained.
   - `resolve_ws_create_authority` persists `creator_runtime_mode: Some(RuntimeMode::FullAccess)` for unbound local-UI team routine tasks (never elevating above a bound thread's runtime mode), preventing `dispatch.rs` from falling back to `ApprovalRequired` and blocking default FullAccess bot steps or nested gates.
3. **Confined no-follow file reads & sanitized parse issues**:
   - Added `ensure_regular_dir_nofollow` and `read_confined_utf8_file` (`crates/goat2-host-kit/src/durable_fs.rs`): Unix uses `open(O_DIRECTORY|O_NOFOLLOW|O_CLOEXEC)` + `openat(O_RDONLY|O_NOFOLLOW|O_CLOEXEC|O_NONBLOCK)` + `fstat` regular-file verification; Windows pins the directory with `FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES` (MS-FSA 2.1.5.1.2.2) without `FILE_SHARE_DELETE` and opens with `FILE_FLAG_OPEN_REPARSE_POINT`; other platforms fail closed with `Unsupported`.
   - Enforced 128 KiB file cap, 128-file directory cap, `spec.id == file_stem`, `.toml`-over-`.json` shadowing (even for invalid `.toml` files, matching the resolver), and sanitized/redacted `TeamRoutineParseIssue` diagnostics (`crates/goat2-host-scheduler/src/team_routines.rs`).
4. **Zero-ratchet-regression Web state management**:
   - Kept `react-effect-hooks-justified` at `395/395`, `manual-memo-hooks` at `25/25`, `react-compiler-bailouts` at `0/0`, `native-title-tooltips` at `0/0`, `recessed-precision-web-invariants` at `0/0`, and `host-core-src-lines` under ceiling via `useSyncExternalStore` external resources (`apps/web/src/slot-features/bot-inspector/activeWaitsClient.ts`, `apps/web/src/settings/routines/teamRoutinesClient.ts`) with StrictMode-safe resubscription, cancel-race generation invalidation, and task-ID-keyed team routine cards (never merging colliding file and inline IDs).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/98723c9b` | Lane W1-E (`B-10`) | Contracts + host WS hooks + `ActiveWaitsPanel`, `GateScriptSection`, `TeamRoutinesPanel` + tests | Based on `441e3b2f407a` (2026-12-18; head committed for PR) |

## Verification Proofs
All commands below were run fresh on the final tree before commit and exited 0:

- **Contracts codegen & roundtrip (observed)**:
  - `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` -> 7 passed, 0 failed.
  - `cargo test -p goat2-contracts --test roundtrip canonical_and_derived_round_trip_and_validate` -> 1 passed, 0 failed.
- **Rust crate unit & integration tests (observed)**:
  - `cargo test -p goat2-host-kit --lib durable_fs` -> 4 passed, 0 failed.
  - `cargo test -p goat2-host-ports --lib scheduled_tasks` -> 10 passed, 0 failed.
  - `cargo test -p goat2-host-scheduler --lib team_routines` -> 4 passed, 0 failed (includes symlink dir/file, oversized file, mismatched stem, invalid `.toml` shadowing `.json`, and secret-redaction checks).
  - `cargo test -p goat2-host-ws --lib ws::phone::policy::tests` -> 7 passed, 0 failed (includes `LocalUiOnly` policy and serialized canary stripping for top-level + inline JSON/TOML routine & step gates).
  - `cargo test -p goat2-host-core --lib bot_writes` -> 3 passed, 0 failed (includes gate create/update/clear, locked rebind refusal, unbound team routine FullAccess persistence, and phone `ListScheduledTasks`/`UpdateScheduledTask` stripping).
  - `cargo test -p goat2-host-bot --lib ui_hooks_list_filter_and_cancel_active_waits_with_persistence` -> 1 passed, 0 failed.
  - `cargo fmt -p goat2-contracts -p goat2-host-kit -p goat2-host-ports -p goat2-host-core -p goat2-host-bot -p goat2-host-scheduler -p goat2-host-ws -- --check` -> 0 diffs.
- **Web typecheck, i18n, ratchets, unit & browser tests (observed)**:
  - `pnpm -r typecheck` -> 0 errors across all packages & apps.
  - `pnpm check:i18n` -> 9 languages (`de, en, es, fr, ja, ko, pt-BR, ru, zh`), 11,750 keys, 0 missing keys, 0 new hard-coded UI text.
  - `pnpm check:ratchets` -> PASS across 12,764 files (0 regressions; `recessed-precision-web-invariants: 0/0`, `react-effect-hooks-justified: 395/395`, `manual-memo-hooks: 25/25`, `native-title-tooltips: 0/0`).
  - `pnpm --filter @goat2/web exec vitest run --project unit src/slot-features/bot-inspector/ActiveWaitsPanel.test.tsx src/settings/routines/GateScriptSection.test.tsx src/settings/routines/TeamRoutinesPanel.test.tsx src/settings/routines/hostAdapter.test.ts src/settings/routines/useRoutinesController.test.tsx` -> 5 files, 51 passed, 0 failed (includes StrictMode double-mount, stale cancel race, colliding file/inline IDs, and multi-schedule task-ID targeting).
  - `pnpm --filter @goat2/web exec vitest run --project browser src/slot-features/bot-inspector/ActiveWaitsPanel.browser.test.tsx src/settings/routines/RoutinesUnlocked.browser.test.tsx` -> 2 files, 2 passed, 0 failed; 6 Light/Dark rendered PNG screenshots captured and uploaded as PR evidence.
- **Independent C-Gate Review (reported by Astra 6.3, `gpt-6.3-astra`, `reasoningEffort: high`, `serviceTier: default`)**:
  - Round 1: `CHANGES_REQUIRED` (P0: 0, P1: 5, P2: 7, P3: 2).
  - Round 2: `CHANGES_REQUIRED` (P0: 0, P1: 2, P2: 5, P3: 1).
  - Round 3: `CHANGES_REQUIRED` (P0: 0, P1: 1, P2: 4, P3: 1).
  - Round 4: **`VERDICT: PASS (P0: 0, P1: 0)`**.

- **NOT RUN**:
  - `NOT RUN: Windows native runtime execution of windows_pin_regular_dir_blocks_rename_and_junctions_while_held (verified on macOS; note .github/workflows/ci.yml currently excludes goat2-host-kit from native Windows unit tests and only runs a Windows cross-check).`
  - `NOT RUN: Full cargo test --workspace (deferred to opt-in CI labels ci:rust-test and ci:rust-full).`
  - `NOT RUN: Mobile simulator/emulator E2E (apps/mobile untouched; new WS commands are LocalUiOnly with surface-parity na: entries).`

## Open Gaps
- **P2 (fix-forward)**: Remaining 4 low-severity P2 observations from Astra 6.3 (e.g., native Windows CI coverage for `goat2-host-kit` unit tests) do not block merge and can be addressed in follow-up slices if prioritized.
- **Pre-existing base CI note**: `crates/goat2-pen-cli/src/verbs/mod.rs:115` (`function unsupported is never used`, from base `#6300`) was observed in `PR Rust clippy` and is outside Lane W1-E's scope.
- **Merge gate**: PR `#6354` updated with follow-up fixes for all 6 `BOT-VERIFIER-ASTRA` / CI findings; awaiting fresh CI green and sequential merge by `BOT-VERIFIER-ASTRA` (`LANE-MERGE-GRANT-01`).

### 2026-12-18 Follow-up (`BOT-VERIFIER-ASTRA` Findings #1–#6)
1. **Scoped tablist invariant** (`apps/web/src/settings/routines/RoutinesSidebar.test.tsx`): preserved 1 search input + 1 vertical status filter `[role="tablist"]` in `[data-routines-sidebar]` and separately verified `[data-routines-surface-tabs]` in `[data-main-well]`.
2. **`gate_script` + `team_routines` interaction** (`crates/goat2-host-scheduler/src/runner/dispatch.rs`, `team_routines.rs`, `part8_autonomy_tests.rs`): separated outer `gate_script` stdout from `task.prompt` until after team routine resolution, forwarding stdout into `TeamRoutineExecutor::execute_with_gate_output` (`{{gate.output}}`); non-team routines retain framed stdout. Verified via `part8_autonomy_tests` (6/6) and `team_routines` (4/4).
3. **Inline DAG delete confirmation** (`apps/web/src/settings/routines/TeamRoutinesPanel.tsx`, `TeamRoutinesPanel.test.tsx`): inline team routines require explicit `Confirm delete` / `Cancel` confirmation matching `RoutineRowCard.tsx`.
4. **Surface tab vs `+ New routine` form** (`apps/web/src/settings/RoutinesSettingsPage.tsx`, `RoutinesSidebar.test.tsx`): disables `Team routines` tab and keeps `Routines` selected while `createOpen` is active so unsaved drafts are preserved and `aria-selected` matches rendered content.
5. **Host integration test constructors** (`crates/goat2-host/tests/mcp_schedule.rs`): added `gate_script: None, gate_timeout_ms: None` to all 7 `CreateScheduledTask`/`UpdateScheduledTask` struct literals; verified `cargo test -p goat2-host --test mcp_schedule` (12/12 passed) and `cargo check -p goat2-host --tests` (0 errors).
6. **Feature bundle budget** (`apps/web/src/slot-features/bot-inspector/BotInspector.tsx`, `ActiveWaitsPanel.tsx`): lazy-loaded `ActiveWaitsPanel.tsx` via `React.lazy` + `Suspense`, reducing `goat.bot-inspector` from `31,367 B` to `24,157 / 26,000 B gzip` (`pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs` passed).
