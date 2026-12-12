# Remote Provider Diagnostics, Codex Hook Surfacing, Empty Output & Checkpoint Reasons (#5526, #5531, #5532)

Date: 2026-12-12
Base: `origin/goat2` (`41e5670357fad55acd4e924e289dfd165220ade7`)
Issues: `#5526`, `#5531`, `#5532` (plus macOS external volume/TCC host access warnings and remote `$HOME` default `cwd` surfacing)

## P — Plan (4-layer vertical wiring)

### 1. `#5526` + macOS External Volume / TCC Access Warnings
- **Logic (`crates/goat2-engine-codex`):**
  - New `state_volume.rs`: parses Codex `CODEX_SQLITE_HOME` / `<codex_home>/config.toml` `sqlite_home` and `CODEX_HOME`, classifies unavailable external volumes (`/Volumes/<vol>` unmounted/locked `ENOENT`) vs macOS TCC permission denial (`EPERM`/`EACCES`), and classifies Codex startup stderr (`failed to initialize sqlite state runtime under <path>`, `Operation not permitted`, `Permission denied`).
  - `engine/start.rs`: include a bounded, redacted last stderr cause alongside `; details: diag <id>`, and classify `initialize: connection closed` + non-zero exit as CLI startup exit rather than transport failure.
  - `probe.rs`: fast non-blocking `state_volume` preflight and stderr classification on probe failure; never hang 20s when `sqlite_home` is on a locked/unmounted or TCC-denied volume.
- **Host (`crates/goat2-host-engines`, `crates/goat2-host-core`, `crates/goat2-host-service`):**
  - Record/clear inaccessible provider state volumes in `goat2-host-engines` and expose them via `crates/goat2-host-core/src/core/folder_status.rs::folders_not_responding()` (which already flows into `HostStatus`, `HostSample`, `FleetSnapshot`, `host.status`, and `apps/web/src/hostLoad.ts`) with tailored macOS remediation hints (unlock volume vs System Settings > Privacy & Security > Files & Folders (Removable Volumes) / Full Disk Access).
  - `crates/goat2-host-engines/src/providers/refresh.rs`: structured `tracing` logs on probe start/finish/duration/timeout (zero secrets), bound `host.host_skills` under `PROBE_DEADLINE`, and expose currently pending provider instance IDs so `UiNewThreadOptions` (`peer_dispatch.rs`) and `SubscribeProviders` (`remote_settings.rs`) name which provider(s) are still loading.
  - `crates/goat2-host-service/src/ssh/host_prepare/remote.rs`: extend `build_provider_diagnosis_command` for `codex` to check configured `sqlite_home` / `CODEX_HOME` accessibility so `ssh.host_add` never falsely claims `healthy: true` when Codex's state path is unavailable or permission-denied.
- **Client & UI (`apps/web/src/NewThreadMachinePicker.tsx`, 9 locales):**
  - Surface slow-loading warning after 5 s while loading remote machine options, auto-retry retryable errors with bounded backoff before falling back to manual Retry, and display an inline calm warning when the selected machine reports `foldersNotResponding` (unmounted volume / macOS TCC).

### 2. `#5531` + Remote `$HOME` Default CWD Surfacing
- **Logic (`crates/goat2-engine-codex`):**
  - `protocol/mod.rs` & `protocol/server.rs`: decode `hook/started`, `hook/completed` (`HookNotification`, `HookRunSummary`, `HookOutputEntry`), and `ThreadItem::HookPrompt { id, fragments }`.
  - `engine.rs` & `engine/actor_notifications.rs`: emit a bounded, redacted `SystemNotice` (`Warning`) when a hook blocks, stops, or fails; track `saw_user_message` and `hook_block_reason` on `Owned` so a hook-blocked turn never resolves as `TurnOutcome::Done` (becomes `TurnOutcome::Failed { reason }` with the redacted hook reason).
- **Host (`crates/goat2-host-core/src/mcp/remote_dispatch/completion.rs`, `peer_launch.rs`):**
  - Surface effective `cwd` on remote completion summaries when a run fails, is blocked by a hook, or finishes with zero output; when `cwd` defaulted to `$HOME`, include a recommendation listing available configured project roots on the remote machine.
  - Prefer a run's `SystemNotice` (e.g. hook block reason) over generic `"Run <id> finished (Completed)"` when no assistant message exists.

### 3. `#5532` — Honest Empty Command Output & Structured Remote Checkpoint Error Reasons
- **Logic & Host (`crates/goat2-engine-codex/src/items.rs`, `output.rs`, `actor_notifications.rs`):**
  - Treat `CommandExecution` `aggregatedOutput: null` / `""` (when no live output deltas were dropped) as empty string `output: Some("")` with `output_omitted: None` instead of `output_omitted: Some(true)` (only outputs exceeding `OUTPUT_KEEP_BYTES` are marked `output_omitted: Some(true)`).
  - In `items::read_item`, return empty string cleanly instead of `output_omitted: Some(true)` when Codex confirms a completed command had empty output.
- **Checkpoint diagnostics (`crates/goat2-host-checkpoint`, `crates/goat2-host-core/src/ws/remote_panel/mod.rs`, `crates/goat2-host-ws/src/ws/remote_panel/stream/unary.rs`):**
  - Record structured capture failure reason (e.g. `disk_pressure`, `missing_file`, `permission_denied`) on `IndexTurn` and surface it when `DiffListState::Unavailable`.
  - Log every local/remote checkpoint load failure with structured `tracing::warn!` on both owner and origin hosts; propagate disk-pressure / unreachable / run-in-progress / missing-file reasons to the client.
- **Client & UI (`apps/web/src/state/checkpointRollback.ts`, `V1ThreadTimeline.tsx`, `OutputLoadError.tsx`, `hostItems.ts`, 9 locales):**
  - Render explicit localized checkpoint failure reasons in `[data-checkpoint-load-error]` instead of generic unexplained failure.
  - Support localized no-output and omission-reason copy (size limit, disk pressure) in `OutputLoadError.tsx`.
  - Mobile (`apps/mobile/`) production files left untouched: mobile already renders `"No output."` for empty streamed commands (`thread-command-output.tsx:47`) and surfaces host-provided `{checkpoint.error}` (`FileChangeInlineDiff.tsx:125`).

## Audit & Verification Ledger

### Pre-PR Internal Diff Audit Fixes Applied
- Removed synchronous `inspect_state_path` from `classify_stderr_issue_for_os` (`crates/goat2-engine-codex/src/state_volume.rs`) so error classification never blocks a Tokio worker thread on a stalled `/Volumes/...` mount.
- Buffered `turnId: null` `HookCompleted` notifications arriving while `turn/start` is in flight (`crates/goat2-engine-codex/src/engine/actor_control.rs`).
- Reset per-turn `saw_user_message`, `hook_block_reason`, and `answered_turn` on goal continuation turns; bounded and redacted hook `event_name`; treated `"stop"`/`"error"` entries as surfaced even when `status == "completed"` (`crates/goat2-engine-codex/src/engine/actor_notifications.rs`).
- Prevented empty follow-up runs (`item_count == 0`) from replaying stale `latest_answer_excerpt` (`crates/goat2-host-ports/src/mcp/remote_dispatch.rs`).
- Bounded `ls "$vol_root"` with `timeout 5` in `ssh.host_add` `check_codex_state` (`crates/goat2-host-service/src/ssh/host_prepare/remote.rs`).
- Recorded classified `error_reason` on baseline capture failure (`before_run.rs`) and `work_tree_answer == None` (`after_run.rs`), and surfaced it in `lists.rs`.
- Used live non-cached `machineSample(...)`, semantic `text-warning`, and non-duplicated path formatting in `apps/web/src/NewThreadMachinePicker.tsx`; preserved structured WS error codes in `useThreadCheckpoints` (`apps/web/src/state/checkpointRollback.ts`).

### Local Verification Gates (pre-review commit)
- `scripts/disk-preflight.sh`: PASS (319 GB free, kache 2.4.0 healthy)
- `cargo fmt --all --check`: PASS
- `cargo clippy -p goat2-engine-codex -p goat2-host-engines -p goat2-host-checkpoint -p goat2-host-service -p goat2-host-ports -p goat2-host-ws -p goat2-host-core --all-targets -- -D warnings`: PASS (0 warnings)
- `cargo test -p goat2-engine-codex --test diagnostics_and_hooks --test items`: PASS (5/5 + 30/30)
- `cargo test -p goat2-engine-codex --lib state_volume`: PASS (6/6)
- `cargo test -p goat2-engine-codex --test engine a_failed_instance_start_keeps_stderr_out_and_redacts_its_home`: PASS (1/1)
- `cargo test -p goat2-host-ports --lib mcp::remote_dispatch`: PASS (2/2)
- `cargo test -p goat2-host-service --lib ssh::host_prepare::tests::provider_diagnosis`: PASS (2/2)
- `cargo test -p goat2-host-checkpoint --lib checkpoint::reason_tests`: PASS (1/1)
- `cargo test -p goat2-host-engines --lib providers`: PASS
- `cargo check --workspace --all-targets --locked`: PASS (`DSYM_COUNT=0`)
- `pnpm -r typecheck`: PASS (19/19 projects)
- `pnpm check:i18n`: PASS (9 locales, 10,229 keys, 0 missing/problems)
- `pnpm check:ratchets`: PASS (0 regressions; `host-core-src-lines` 119,809 / 119,810)
- `pnpm check:frontend --changed origin/goat2`: PASS
- `node scripts/check-surface-parity.ts`: PASS
- `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs`: PASS (0 budget regression)
- Focused Web Vitest + Chromium browser tests (`NewThreadMachinePicker.test.tsx`, `NewThreadMachinePicker.browser.test.tsx`, `checkpointRefresh.test.ts`, `checkpointLoadBanner.test.tsx`, `OutputLoadError.test.tsx`, `hostItems.test.ts`, `outputPanels.test.ts`): PASS
- `NOT RUN:` Full mobile iOS Simulator boot (`apps/mobile/` production code untouched).

### Dual C-Gate Pre-PR Reviews (Round 1 -> Fixes)
- **Review 1 (`codex/gpt-6.1-terra` `xhigh`):** `CHANGES_REQUESTED` — 2 P1s, 2 P2s:
  - Fixed P1-1: Merged latest `origin/goat2` (`ddd2e438442`) into `goat/48a94f11`, preserving upstream `delivery=async` semantics in `actor_notifications.rs` and `protocol/server.rs` and upstream `NewThreadMachinePicker` focus-interest / highlight changes.
  - Fixed P1-2: Enforced `<instance home>` (`crate::home_layout::REDACTED`) and `auth.json` exclusion BEFORE returning classified volume issues in `state_volume.rs::brief_stderr_cause` (+ unit regression test).
  - Fixed P2-1: Preserved `output_omitted: Some(true)` when live command output deltas streamed and final `aggregatedOutput` is `null` or `""` (+ integration regression test); kept `items::read_item` conservative on `aggregatedOutput: null` so known omissions are never overwritten as empty.
  - Fixed P2-2: Wrapped `ssh.host_add` `check_codex_state` `/Volumes/*` inspection in a portable POSIX shell watchdog fallback for stock macOS without GNU `timeout`.
- **Review 2 (`codex/anthropic/claude-opus-5-5` `xhigh`):** `CHANGES_REQUESTED` — 3 P1s, 7 P2s:
  - Fixed P1-1: Changed `macos_volume_root` to match `std::path::Component::RootDir` instead of `"/"` (fixes Windows unit tests) and guarded `inspect_state_path_detects_missing_external_volume` with `#[cfg(unix)]`.
  - Fixed P1-2: Guarded `"Removable Volumes / Full Disk Access"` assertion in `diagnostics_and_hooks.rs` with `#[cfg(target_os = "macos")]` (fixes Linux `Rust tests (engines)`).
  - Fixed P1-3: Replaced blocking `std::fs::canonicalize` in `is_home_directory` with pure non-blocking path normalization (`crates/goat2-host-ports/src/mcp/remote_dispatch.rs`) and skipped `cwd_note` computation when an assistant answer exists (`completion.rs`).
  - Fixed P2-4/5/6/7/8/9/10: Included turn ID + ordinal in hook `ItemId` and cleared `reported_hooks` on goal continuation; recorded `hook_block_reason` before dedupe; added early `turnId: null` hook buffering integration test; added bounded `recheck_active_volume_issues()` on the 5 s `folder_status` tick; added `"timeout"` and `"unsupported"` (`CaptureError::Unsupported`) checkpoint messages; tightened `hostItems.ts` matching; logged slow provider probes (`>= 5 s`) at `warn!`; moved `folder_hint` into `goat2-host-engines` to stay under `host-core-src-lines`.

### Dual C-Gate Pre-PR Reviews (Round 2 -> PASS)
- **Review 1 Round 2 (`codex/gpt-6.1-terra` `xhigh`):** **PASS** (0 P0/P1 findings on `ebe5e8586996a3f871c14b4fa8436fd50aa01e64`).
- **Review 2 Round 2 (`codex/anthropic/claude-opus-5-5` `xhigh`):** **PASS** (0 P0/P1 findings on `ebe5e8586996a3f871c14b4fa8436fd50aa01e64`). Follow-up non-blocking P2/P3 polish also applied in final commit: `AtomicBool` in-flight guard + `is_absolute()` filter in `recheck_active_volume_issues()`, and `>/dev/null 2>&1` redirect on the macOS SSH watchdog subshell so `sleep` never holds the command-substitution pipe open.

### Final Local Verification Gates (post-merge + C-Gate fixes)
- `cargo fmt --all --check`: PASS
- `cargo clippy --no-deps -p goat2-engine-codex -p goat2-host-engines -p goat2-host-checkpoint -p goat2-host-service -p goat2-host-ports -p goat2-host-ws -p goat2-host-core --all-targets -- -D warnings`: PASS (0 warnings; `--no-deps` isolates touched crates from pre-existing `origin/goat2` `goat2-host-kit` lint tracked in PR #5556)
- `cargo test -p goat2-engine-codex --test diagnostics_and_hooks --test items`: PASS (7/7 + 30/30)
- `cargo test -p goat2-engine-codex --lib state_volume`: PASS (7/7)
- `cargo test -p goat2-engine-codex --test engine a_failed_instance_start_keeps_stderr_out_and_redacts_its_home`: PASS (1/1)
- `cargo test -p goat2-host-ports --lib mcp::remote_dispatch`: PASS (2/2)
- `cargo test -p goat2-host-service --lib ssh::host_prepare::tests::provider_diagnosis`: PASS (2/2)
- `cargo test -p goat2-host-checkpoint --lib checkpoint::reason_tests`: PASS (1/1)
- `cargo test -p goat2-host-engines --lib providers`: PASS (151/151)
- `DSYM_COUNT`: 0
- `pnpm -r typecheck`: PASS (20/20 projects)
- `pnpm check:i18n`: PASS (9 locales, 0 missing/problems)
- `pnpm check:ratchets`: PASS (0 regressions)
- `pnpm check:frontend --changed origin/goat2`: PASS
- `node scripts/check-surface-parity.ts`: PASS
- `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs`: PASS (0 budget regression)
- Web Vitest + Chromium browser tests: PASS (7/7 files, 34/34 tests)
- `NOT RUN:` Mobile iOS Simulator boot (`apps/mobile/` production code untouched); full cross-platform `ci:*` opt-in lanes deferred per coordinator queue-freeze notice until PR #5556 lands.
