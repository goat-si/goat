# Conversation Rewind & Turn Branching (`< 1/2 >`)

## Goal

Enable true in-thread conversation rewind, edit-and-resend, and ChatGPT-style `< 1/2 >` turn branching inside GOAT 2 across **every provider**, while preserving `goat.jsonl`'s strictly append-only log guarantee, Auto Hub archive/replication compatibility, compaction safety, and zero overhead for linear threads.

User-visible outcome:
- Hovering any settled user turn offers **Edit & rewind** (inline edit + send on a new sibling branch, or **Rewind only** into the main composer).
- Optional pairing with existing workspace `checkpoint_restore` (**Conversation only** vs **Conversation + local files**, reusing dry-run plan hash & safety gates), plus an explicit honest notice that external side effects (`git push`, PRs, emails, API calls) are not undone.
- Any turn with multiple sibling attempts shows a monochrome `< 1 / 2 >` switcher right beside the user message, supporting nested branches and restoring the most recently active leaf of each sibling subtree.
- Works universally across all providers via a 2-track execution engine: **Track A** (native provider fork/rewind or native session resume when available) and **Track B** (transparent fresh session seeded with redacted active-branch prefix context carryover).
- Inactive/replaced branch turns never leak into model context (carryover, provider switch handoff, portable fork, pre-compaction summary, or bot briefs).

## Baseline & Audit Evidence

Baseline commit: `475f44f014e` (`origin/goat2`, 2026-12-16).

### Existing GOAT 2 Building Blocks (observed in codebase at `475f44f014e`)
- **Append-only thread store & version fences:**
  - `crates/goat2-contracts/src/log.rs:1-201` — `LogLine` carries per-event `v = event.line_version()`; `LogEvent` currently has 20 variants up to `SESSION_CLEARED_LINE_VERSION = 4` (`crates/goat2-contracts/src/limits.rs:17-35`).
  - `crates/goat2-contracts/src/card.rs:1070-1106` — `CardFile::version_for_card` bumps `card.json` version (`1..=3`) so older builds reject newer cached folds and rebuild from the fenced log.
  - `crates/goat2-contracts/tests/frozen_v1.rs:14-35` — post-freeze event types register in `ADDED_AFTER_FREEZE` with canonical `tests/fixtures/log_line/*.json` fixtures; `frozen_v1` sample remains immutable.
  - `crates/goat2-thread-store/src/line.rs:41-95` — decodes lines whose `v == event.line_version()` and stops with `Parsed::Unsupported` on higher versions.
  - `crates/goat2-thread-store/src/store/write.rs:46-63` & `compact.rs:10-35` — checkpoints are written after every `run.finished`, and compaction seals older segments before the latest checkpoint.
- **2-Track Provider Fork & Context Carryover:**
  - `crates/goat2-host-ports/src/core/fork/source.rs:73-191` — `resolve_source_point` + `choose_strategy` already resolves per-run `engine_ref` / `engine_turn_ref` and picks `ForkStrategy::Native` vs `ForkStrategy::Portable`.
  - `crates/goat2-engine-codex/src/engine/fork.rs:17-114` — native `thread/fork` with `lastTurnId` (Codex).
  - `crates/goat2-engine-acp/src/engine/fork.rs:82-200` — native `session/fork` with `_meta` step message id when `AcpFlavor::forks_at_message` is advertised (e.g. Antigravity ACP).
  - `crates/goat2-host-ports/src/core/handoff.rs:39-460` — battle-tested redacted transcript carryover (`HANDOFF_PROMPT_MAX_BYTES = 64_000`, `ApprovalValues::redact` + `redact_text`, `prepend_handoff_context`).
- **Workspace File Checkpoints (orthogonal to conversation):**
  - `crates/goat2-contracts/src/checkpoint_restore.rs:11-138` — `CheckpointRestore` dry-run plan + `planHash` + `CheckpointRedo` + refusal safety gate (explicitly anticipates `CheckpointRestoreAlternative::TranscriptOnlyRewind`).
  - `apps/web/src/timeline/EditFromHereMenu.tsx:32-179` & `CheckpointRollbackDialog.tsx:57-250` — currently only offer "Fork & edit" (new thread) and "Restore files" (conversation kept).
- **Auto Hub Archive & Web Projection:**
  - `crates/goat2-host-bot/src/bot/auto_hub/archive/history.rs:82-153` — explicit whitelist in `project(event)` for portable bot history replication.
  - `apps/web/src/timeline/projectThread.ts:363-879` — `projectGoat2Lines` + `DecodeCache` projects `LogLine[]` into `OrchestrationV2ProjectedTurnItem[]`.

### External UX & Clean-Room Reference Synthesis (observed 2026-12-16 via public docs & internal research)
- **Append-only tree journal:** Store entries with `(id, parent_id)` topology and a movable active leaf pointer rather than rewriting or truncating JSONL files. Preserves crash safety, compaction, replication, and lossless branch history.
- **ChatGPT edit/branch UX & pitfalls:** Users strongly rely on in-thread `< 1/2 >` sibling switching (its removal on web drew major user pushback) and nested per-turn switchers; a critical pitfall to prevent is leaking replaced branch messages into the model's subsequent context.
- **Claude Code `/rewind` (`code.claude.com/docs/en/checkpointing`):** Clear separation of *Conversation only*, *Code only*, and *Code + conversation*; places rewound prompt back for editing; explicitly warns that shell/external side effects are not undone.
- **Codex (`developers.openai.com/codex/app-server`):** `thread/rollback` was removed; `thread/fork` with `lastTurnId` is the durable turn-boundary primitive (non-destructive) and leaves local files untouched.
- **Cursor checkpoints (`cursor.com/docs/agent/overview`):** File checkpoints are local and file-only; conversation shortening requires separate branching.
- **Goal hygiene:** Rewinding or branching must cancel any inherited autonomous `/goal` so an older loop does not keep firing on the new branch.

## Decisions

1. **D1 — Strictly Append-Only Branch Event (`branch.switched`) + O(1) `Fold::branch_state` (A-Gate P1 #1 & #2 resolved):**
   - Never truncate or rewrite `goat.jsonl`. Append `LogEvent::BranchSwitched` at `BRANCH_LINE_VERSION = 5` (and `CARD_FILE_BRANCH_VERSION = 4`).
   - **Strict version precedence (P1 #1):** `LogEvent::line_version()` checks `BranchSwitched` and `Checkpoint` with `fold.branch_state.is_some()` **first** (v5 wins over `SessionCleared` v4, `GoalUpdated`/goal checkpoint v3, `ProviderSwitched`/handoff checkpoint v2). `CardFile::version_for_card()` checks `fold.branch_state.is_some()` **first** (v4 wins over goal v3 and handoff v2). `goat2-thread-store/src/line.rs` rejects `branch.switched` at any `v != 5`. `frozen_v1` stays immutable with a canonical `branch_switched.json` fixture registered in `ADDED_AFTER_FREEZE`.
   - **Zero overhead for linear threads:** `Fold::branch_state` is `None` (omitted from JSON) until the first rewind/branch switch. Linear threads emit `v: 1` lines and `v: 1` `card.json`.
   - **O(1) event & fold size — zero 64 KiB risk, zero silent ancestor eviction (P1 #2):** `BranchSwitched` (~250 bytes) carries NO node table (`active_head_run_id`, `previous_head_run_id`, `rewound_before_run_id`, `execution_mode`, `engine_ref`, `restored_checkpoint_turn`). `Fold::branch_state` (~120 bytes) carries ONLY `{ active_head_run_id, pending_carryover, switch_count }`. Full branch topology and per-node MRU `last_active_seq` are deterministically reconstructed in O(N) from the append-only log (`run.started`, `run.finished`, `branch.switched`, `session.cleared`, `provider.switched`), which `store.read_page` reads losslessly across hot + sealed segments.
2. **D2 — 2-Track Provider Execution Engine with Session Retirement & Strict Carryover Ack (A-Gate P1 #3 & #4 resolved):**
   - **Actor-serialized session retirement (P1 #3):** `rewind_branch` and `switch_branch` execute inside the thread `Actor` while idle (`Phase::Idle`, no `fork_holds`, no `pending_steers`, no `held_inputs`/open `Resend`). Before appending `BranchSwitched`, the actor retires any live idle `self.session` via `stop_session("branch switched")`, increments `pgen`, revokes live tokens, clears `brief_due` / bot brief cache, and resets `portable_delivered`.
   - **Proven Session-Head Identity for Track A (`NativeResume`):** Switching back to an existing branch leaf `L` reuses `L.engine_ref` ONLY if `L` completed on the current `provider_instance_id`, no later run in the log mutated that same `engine_ref`, and no `SessionCleared` / `ProviderSwitched` / bot reset invalidated it. Otherwise falls back to Track B.
   - **Track A (`NativeFork`):** On `rewind_branch` to `parent_run_id = Some(p)`, if the provider advertises native turn-fork (`can_fork_thread && can_fork_from_turn` with strong `engine_ref` + `engine_turn_ref`), calls `factory.fork(...)` to get a native forked `EngineRef`. On `EngineError::Unsupported(_)`, falls back cleanly to Track B.
   - **Track B (`ContextCarryover` / `FreshRoot`) with strict ack (P1 #4):** Sets `pending_carryover = Some(PendingBranchCarryover { branch_seq, target_head_run_id })` when `active_head_run_id.is_some()`. `pending_carryover` is cleared ONLY on confirmed ordinary turn delivery (`InputDelivered { as: Turn, outcome: Accepted }` for an active-run input where `ordinary_input != Some(false)`), `SessionCleared`, `ProviderSwitched` (atomic supersession into `pending_handoff`), or a newer `BranchSwitched`. Goal-only `RunAccepted` and declined/failed starts preserve `pending_carryover` across retries and restarts.
3. **D3 — Canonical Branch Context Isolation (A-Gate P1 #5 resolved):**
   - `crates/goat2-host-ports/src/core/branch.rs` provides `BranchTree::from_lines(&[LogLine])` and `active_branch_lines_at(lines, target_head, through_seq)` which resolves ancestry at exact `(seq, runId)` boundaries, joins `InputAccepted`/`InputChanged` strictly through active-branch delivery/start, scopes runless events (`SessionCleared`, `UserNotified`, `ChildStarted`, `ChildReported`) to their owning branch head, and stops at the latest active-branch `SessionCleared`.
   - Wired into ALL 5 context builders: branch carryover (`branch.rs`), provider switch (`handoff.rs`), portable fork (`fork/history.rs`), pre-compaction (`pre_compaction.rs`), and bot briefs (`bot/brief.rs`).
   - Auto Hub archive (`auto_hub/archive/history.rs`) projects `BranchSwitched` by stripping `engine_ref` and rewriting `execution_mode` to `ContextCarryover` (when `active_head_run_id.is_some()`) or `FreshRoot`.
4. **D4 — Safe Optional File Rollback Coordination (A-Gate P1 #6 resolved):**
   - File-bearing `RewindBranch` (`restore_checkpoint_turn.is_some()`) is desktop-only (refused on paired phones in `phone_policy.rs`; transcript-only rewind is allowed on phones).
   - Inside the serialized actor handler: pre-validate thread health, target run existence, and exact `turn <-> parent_run_id` mapping (`turn == 0` for root; checkpoint `turn:<n>`'s `run_id == parent_run_id`) before calling `checkpoint_restore` with `expected_plan_hash`.
   - If `checkpoint_restore` returns `Refused`, zero log lines are written and the refusal is returned cleanly.
   - If `checkpoint_restore` returns `Restored { redo_id, .. }` and the subsequent `write_durable(BranchSwitched)` fails, immediately attempt compensating `checkpoint_redo(redo_id)` and surface `redo_id` in the error if compensation fails. On success, return both `branch_switched` and `checkpoint_restore` (`redo_id`) so the Web Undo strip works immediately.
5. **D5 — Branch-Aware WS Replay & Ratchet Budget (A-Gate P1 #7 resolved):**
   - In `crates/goat2-host-ws/src/ws/replay.rs`: bump `REPLAY_RULE` (`2 -> 3`). Linear threads keep the exact existing `scan_fresh_tail` + `fold_settled` fast path. For branched threads (`fold.branch_state.is_some()`), disable `fold_settled` and ensure `scan_fresh_tail` walks back far enough (within `REPLAY_MAX_BYTES`) to cover the full log or include active-branch ancestor runs + `branch.switched` history so switching to an older sibling never opens blank.
   - Advertise `conversationBranching: true` on `host_status` (`feeds_status.rs` + `packages/goat2-client/src/hostStatusFlags.ts`).
   - **Host-core ratchet budget (`host-core-src-lines: 91489 / 91495`, 6-line headroom):** Extracted pure branch tree/carryover/validation logic into `crates/goat2-host-ports/src/core/branch.rs`, checkpoint coordination into `crates/goat2-host-ports/src/checkpoint_restore.rs`, and pure turn-item lookup/blob/bounding helpers into `crates/goat2-host-ports/src/core/turn_item.rs` so net `host-core-src-lines` stays well under ceiling.
   - **Entry bundle budget (`first-frame JS, threads with a terminal drawer <= 2,960,000 B gzip`):** Deferred `RewindBranchDialog` and `CheckpointRollbackDialog` via `apps/web/src/timeline/deferredRewindBranchDialog.ts` so entry & first-frame JS stay under budget (`2,959,321 B gzip`).
   - **Wave 1 (this PR):** Contracts + codegen + Store + Auto Hub + Host ports/core + WS replay + `@goat2/client` + Web/Desktop UI (`< 1 / 2 >` switcher, Rewind & Edit dialog with optional checkpoint pairing, rewound return banner, all 9 locales, fake-host, tests & Light/Dark Chromium screenshots).
   - **Wave 2 (follow-up):** Native mobile (`apps/mobile`) UI and remote machine forwarding (`ui_thread_control.branch/1`).

## 4-Layer Vertical Wiring Table

| Layer | Files | Responsibility | Verification |
|---|---|---|---|
| **1. Core & Store** | `crates/goat2-contracts/src/{branch.rs,limits.rs,log.rs,card.rs}`, `crates/goat2-thread-store/src/{fold/event.rs,line.rs,store/compact.rs}`, `crates/goat2-host-checkpoint/src/checkpoint/index_store.rs`, `crates/goat2-host-ports/src/{checkpoint_restore.rs,core/{branch.rs,turn_item.rs,handoff.rs,fork/history.rs,pre_compaction.rs}}`, `crates/goat2-host-bot/src/bot/{auto_hub/archive/history.rs,brief.rs}`, `crates/goat2-parity/src/goat2_map.rs` | `BranchSwitched` log event (`v=5`), `Fold::branch_state` (`CardFile v=4`), store validation/fold/compaction fence, pure branch tree & MRU leaf resolution, active-branch context filter & redacted carryover builder, checkpoint-turn validation & compensating redo, Auto Hub projection | `cargo test -p goat2-contracts`, `cargo test -p goat2-thread-store --test log_and_fold`, `cargo test -p goat2-host-ports --lib core::branch`, `cargo test -p goat2-host-bot --lib auto_hub::archive::history` |
| **2. Contracts & Wire** | `crates/goat2-contracts/src/subscribe/{client_frame_thread_lifecycle.rs,client_frame_impl.rs,closed_projects_threads.rs,command_value_ops.rs,host_frame_status.rs}`, `crates/goat2-contracts/src/codegen/*`, `crates/goat2-contracts/tests/{frozen_v1.rs,roundtrip.rs,fixtures/**}`, `packages/contracts-rs/` (regenerated + `src/remoteThreadOps.ts`), `crates/goat2-host-ws/src/ws/{phone_policy.rs,feeds_status.rs,replay.rs,tests.rs}` | Closed `ClientFrame::{RewindBranch,SwitchBranch}`, `CommandValue::branch_switched`, `host_status.conversationBranching`, WS replay branch-safe tail (`REPLAY_RULE = 3`, `foldSettledTurns` disabled for branched threads), TS/JSON Schema codegen | `cargo test -p goat2-contracts --test generated --test roundtrip --test frozen_v1`, `pnpm --filter @goat2/contracts-rs test`, `cargo test -p goat2-host-ws --lib ws::tests::branched_fresh_replay_includes_old_active_branch_after_twelve_newer_runs` |
| **3. Host & Client** | `crates/goat2-host-core/src/core/{actor/{clear_session.rs,switch.rs,begin_run_helpers.rs,handle.rs,msg.rs,refusals.rs,spawn.rs},commands/{execute_8_9_14.rs,bot_writes.rs,turn_item.rs}}`, `crates/goat2-host/tests/conversation_branching.rs`, `packages/goat2-client/src/{branchTree.ts,branchTree.test.ts,deriveThread.ts,hostClient/threads.ts,hostStatusFlags.ts,hostStatusFlags.test.ts}` | Actor-serialized `rewind_branch` / `switch_branch` handlers (idle guard, session retirement, Track A native fork/resume + Track B carryover, optional checkpoint restore + redo compensation, goal cancellation), `begin_run` carryover injection, shared TS `branchTree` projector | `cargo test -p goat2-host --test conversation_branching`, `pnpm --filter @goat2/client test src/branchTree.test.ts src/hostStatusFlags.test.ts` |
| **4. UI, i18n & Docs** | `apps/web/src/timeline/{projectThread.ts,threadContext.ts,V1ThreadTimeline.tsx,EditFromHereMenu.tsx,BranchSwitcher.tsx,RewindBranchDialog.tsx,deferredRewindBranchDialog.ts,branchActions.ts,messages-timeline/turnFolds.ts}`, `apps/web/src/components/chat/TimelineUserMessageRow.tsx`, `apps/web/src/host/fake-host/{branch.ts,commands-threads.ts,scenes.ts}`, `apps/web/src/i18n/translations/*/rollback.json`, `apps/web/src/timeline/BranchSwitcher.browser.test.tsx`, `apps/web/e2e/conversation-branching.spec.ts` | Zero-overhead linear fast path in `projectGoat2Lines`, active-branch folded-turn filtering, monochrome `< 1 / 2 >` switcher, deferred Rewind & Edit dialog with file-restore toggle & side-effects notice, rewound return banner, all 9 locales, fake-host scenes | `pnpm --filter @goat2/web exec vitest run --project browser src/timeline/BranchSwitcher.browser.test.tsx`, `pnpm --filter @goat2/web exec playwright test e2e/conversation-branching.spec.ts`, `pnpm check:i18n`, `node scripts/check-ratchets.ts`, `node apps/web/scripts/check-entry-bundle.mjs` |

## Active Branches / SHAs

| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `goat/5c2b04e8` | local implementation lane | Wave 1: Core + Contracts + Host + Auto Hub + WS + Web/Desktop UI | updated in commit following this devlog (base `475f44f014e`, 2026-12-16) |

## Verification Proofs (C-Gate R1 & R2 Fixes Verified)

All 10 C-Gate R1 P1 blockers (8 Rust/Host/Store/WS from `gpt-6.3-astra` + 2 Client/Web UI from `claude-opus-5-5`, plus O(N) MRU propagation and accepted-steer parity) and all 5 C-Gate R2 P1 blockers from `gpt-6.3-astra` (plus Opus R2 P2s for flicker-free switching and sparse pagination) resolved:
- **R1 Rust P1-1..8 & UI P1-1..2 (`597360a7bf8`, Opus Client/Web UI R2 PASS `0 P0 / 0 P1`):**
  - `Command::RewindBranch` reuses `send::prevalidate_user_send`, `resolve_attachments_in_place`, and `finish_upload_binding`; actor prevalidates serialized `InputAccepted` size before session retirement or file restore and releases Stop-hold on edit-and-resend.
  - `compensate_rewind_write_failure` distinguishes `StoreError::is_refused_write()` (compensating redo + answer inspection) from uncertain I/O/sync failures (fences without blind redo and surfaces `redoId` for manual recovery).
  - `resolve_source_point(..., None)` filters candidates to the active branch; `provider_supports_native_resume` + `provider_supports_native_turn_fork` require strong native identity and proven provider resumability; `classify_rewind_fork_result` falls back only on `EngineError::Unsupported(_)`; `memory_withdraw` fences dormant branch `engine_ref`s via `collect_branch_engine_refs`.
  - `prepare_turn_handoff` propagates carryover errors into `TurnStartResult::Declined` before engine dispatch so `pending_carryover` survives retries and restarts; `bot/brief.rs` fails closed when branched history read fails.
  - `BranchTree` and `active_branch_lines_at` normalize unsorted log lines chronologically, keep accepted steers (`DeliveredAs::Steer`), and compute MRU `last_active_seq` in O(N).
  - `EditFromHereMenu` passes the message's own `rewindRunId` (never `k-1`); `resolveLocalBranchRunId` unwraps fork-qualified `[threadId, rawRunId]` for current-thread rows and excludes inherited parent rows and secondary steer rows.
- **R2 Rust P1-1..5 (resolved in follow-up commit on `goat/5c2b04e8`):**
  - **Upload settlement & attachment-only size check:** `rewind_input_text` unifies text/attachment-only rewind across `validate_rewind_request_input_size` (35-char synthetic `in_...` ID) and `build_rewind_events`; `execute_8_9_14.rs` settles uploads only when `out.branch_switched.input_id.is_some()` and releases tentative bindings on refused checkpoint restores.
  - **Pending / Stop-held queue guard:** `branch_preflight` refuses branch mutations while `!pending_in(&fold).is_empty()` so an older queued/Stop-held prompt can never run ahead of an edited rewind prompt.
  - **Preflight & post-restore fence compensation:** `branch_preflight` refuses already-fenced actors before session retirement/file restore; if `self.is_fenced()` trips after `apply_rewind_checkpoint` succeeded, routes through `compensate_rewind_write_failure` so `checkpoint_redo` runs and `redoId` is never dropped.
  - **Fail-closed bot reset on unreadable branch history:** `collect_branch_engine_refs` returns `Result<Vec<String>, String>` and `memory_withdraw.rs` aborts before `begin_reset` or wiping memory files if dormant branch history cannot be read.
  - **Server-driven sparse branch reset + gap-aware pagination + flicker-free switch:** `scan_branched_fresh_tail` returns `(lines, sparse)` so `thread_feed.rs` triggers `Again::Reset(ResetReason::TooFarBehind)` for any sparse subscriber receiving live `BranchSwitched` (initiator, second tab, paired phone); `hostClient/threads.ts` drops the flickering `retryThreadView` reset on switch; `threadSync.ts` / `hostStore.ts` inspect internal seq gaps on branched threads (`newestSeqGapBefore`) so truncated active history stays pageable; WS test uses `"compactWindow": compact_window` and proves passive sparse-subscriber live reset + Branch B delivery.
  - **Host-core ratchet extraction:** Moved pure git-text context/routing helpers (`git_text_context.rs`) into `goat2-host-ports` (`host-core-src-lines: 91489 / 91495`).

- **R3 Rust/WS/Client-Runtime P1-1..3 + P2 (resolved in follow-up commit on `goat/5c2b04e8`):**
  - **WS cursor resume on branched threads (`ws/replay.rs`):** Cursor resumes that missed a `BranchSwitched` immediately trigger `ResetReason::TooFarBehind` and rebuild via `scan_branched_fresh_tail`; cursor resumes with no missed switch (including 0-delta reconnects) preserve `reset_on_branch_switch = true` so subsequent live switches reset cleanly rather than projecting empty content.
  - **Withheld-permit edit-and-resend reservation (`core/branch.rs`, `ws/replay_branch.rs`):** `BranchTree::pending_active_input_seqs` collects unassigned `InputAccepted`/`InputChanged`/`InputDelivered` after the latest `BranchSwitched`, and `pack_branched_replay` reserves them in Tier 1a right after the latest `BranchSwitched` so sparse resets never drop an in-flight edit-and-resend before `run.started`.
  - **Paired mobile / `client-runtime` read parity (`packages/client-runtime/src/goat2/{threadProjection.ts,threadMethod.ts}`):** `projectGoat2Thread` and `hasVisibleTimelineContent` filter inactive branches via `@goat2/client`'s `projectThreadBranches`; `hasEarlierThreadHistory` / `earlierHistoryBeforeSeq` / `applyThreadCaughtUp` / `applyThreadPage` / `threadMethod.ts` support sparse branched pagination past `seq 1`.
  - **Monotonic gap pagination past skipped event tags (`threadSync.ts`, `hostStore.ts`, `threadProjection.ts`):** `clearedGapBefores` + `recordResolvedGapBefore` prevent looping on the same `before` cursor when unknown/skipped event tags sit inside a gap.

- **R4/R5 Rust/WS/Client-Runtime P1 + P2 (resolved in final commits on `goat/5c2b04e8`):**
  - **Trimmed live-subscriber recovery (`ws/replay_branch.rs`, `ws/thread_feed.rs`):** Capped compact/desktop branched replays to `500` / `1,200` lines (strictly under mobile's `600` and web's `1,500` `MAX_LIVE_THREAD_LINES` eviction caps) and triggered `Again::Reset(ResetReason::TooFarBehind)` on live `BranchSwitched` when `sparse_branch || line.seq > 500`, so initially-small subscribers that crossed eviction limits live always recover the active branch cleanly.
  - **Visibility-independent queue reconciliation (`packages/client-runtime/src/goat2/threadProjection.ts`):** Reconciles `currentRunId` and `applyQueueTrackerLine` across all lines (including dormant branch runs) so fold-seeded inputs after 600-line eviction bind to their dormant `runId` and are filtered out of `timeline` when inactive.
  - **All-skipped page + `hasMore=true` & pending inherited ancestry (`threadMethod.ts`, `threadCommands.ts`, `hostStore.ts`):** Internal branch gaps record `clearedGapBefores` even on empty `hasMore: true` pages; `planReadOlder` returns `null` when all local gaps are cleared and no inherited ancestry is pending (while allowing `before: 1, includeInherited: true` when `inherited.status === "pending"`).

Fresh runs on current tree:
- `scripts/disk-preflight.sh` -> `disk-preflight: ok`, `dev-machine-check: ok, kache 2.4.0`.
- `python3 scripts/check-layers.py --manifests` -> `check-layers: ok, 67 crates, 0 without a layer, 0 layer violations`.
- `cargo fmt --all -- --check` -> exit 0.
- `cargo clippy -p goat2-contracts -p goat2-thread-store -p goat2-host-checkpoint -p goat2-host-ports -p goat2-host-core -p goat2-host-bot -p goat2-host-ws -p goat2-parity -p goat2-host --all-targets --locked -- -D warnings` -> exit 0 (0 warnings).
- `cargo test -p goat2-contracts --test generated --test frozen_v1 --locked` -> `generated` 7/7, `frozen_v1` 4/4.
- `cargo test -p goat2-thread-store --test log_and_fold --locked` -> **20/20 passed**.
- `cargo test -p goat2-host-ports --lib --locked` -> **367/367 passed** (plus fresh `core::branch` 4/4).
- `cargo test -p goat2-host-core --lib git_text --locked` -> **5/5 passed**.
- `cargo test -p goat2-host-bot --lib auto_hub::archive::history::tests::project_strips_native_refs_and_checkpoints_from_branch_switched --locked` -> 1/1 passed.
- `cargo test -p goat2-host-ws --lib ws::tests::branched_fresh_replay --locked` -> **2/2 passed**; `ws::tests::live_branch_switch_after_600_lines_resets_trimmed_compact_subscriber` -> **1/1 passed**.
- `cargo test -p goat2-host --test conversation_branching --locked` -> 2/2 passed.
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- `pnpm --filter @goat2/client test src/branchTree.test.ts src/hostStore.test.ts src/threadCommands.test.ts` -> **38/38 passed** (full `@goat2/client` suite 265/265 files, 2,493/2,493 passed prior to final gap helper).
- `pnpm --filter @goat2/client-runtime test src/goat2/threadProjection.test.ts src/goat2/threadMethod` -> **4 files, 70/70 passed** (including 600-line eviction + backfill regression).
- `pnpm --filter @goat2/client typecheck && pnpm --filter @goat2/client-runtime typecheck && pnpm --filter @goat2/web typecheck` -> exit 0.
- `pnpm lint:oxlint` -> `0 warnings and 0 errors`.
- `pnpm check:i18n` -> `9 languages, 11412 keys, 0 missing keys, 0 problems`, `0 new` hard-coded UI text.
- `node scripts/check-ratchets.ts` -> all ratchets PASS (7 improved, 0 regressions; `host-core-src-lines: 91489 / 91495`).
- `node apps/web/scripts/check-entry-bundle.mjs` -> `entry bundle check passed` (`first-frame JS, threads with a terminal drawer: 2,959,968 B gzip`).
- `pnpm --filter @goat2/web exec vitest run --project browser src/timeline/BranchSwitcher.browser.test.tsx` -> **6/6 passed** in real Chromium.
- `pnpm --filter @goat2/web exec playwright test e2e/conversation-branching.spec.ts` -> 1/1 passed in real Chromium (6.6s).
- `git diff --check` -> exit 0.
- `NOT RUN:` full workspace `cargo test --workspace` (deferred to PR opt-in CI after release freeze lifts); full Playwright E2E matrix; `apps/mobile` iOS Simulator / Android Emulator (no `apps/mobile` production code touched in Wave 1).

## Open Gaps

1. **Wave 2 (Mobile Native UI):** `apps/mobile` `< 1 / 2 >` switcher and rewind action sheet (deferred to follow-up PR so Wave 1 stays focused and does not block on mobile simulator release-build churn during release freeze; wire contracts and `@goat2/client/branchTree` ship in Wave 1).
2. **Remote machine forwarding:** Initial Wave 1 supports local threads (and rejects remote `machine` with explicit `not_available` until mesh peer capability `ui_thread_control.branch/1` is negotiated in Wave 2).
