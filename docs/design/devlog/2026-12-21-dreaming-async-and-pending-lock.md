# Dreaming: async "Dream now" and false pending-proposal conflicts

## Goal

Settings > Memory on a real host (codex/gpt-6-luna) showed two false errors:

1. "Could not check the dreaming proposal. Memory file revision mismatch; reload current content and
   retry." from the read-only `memory_dream_pending` command while a dream ran.
2. "No answer from the host yet; it may still apply. Check before trying again." after every LLM
   "Dream now" run longer than the 15 s WebSocket command timeout, although the host finished the run.

Done means neither message appears for these causes, the Dreaming bar still shows the run live and
reports the real completion, failure or fallback of the run the person started, and Cancel resets it.

## Baseline & Audit Evidence

Baseline: `origin/goat2` 82d50d2e69. Inferred from reading code at that commit:

- `crates/goat2-host-memory/src/memory/dream/recovery.rs:392-410`: `lock_pending_l1()` uses
  `try_lock()` and maps any contention to `MemoryError::Conflict { current_revision: "dream_l1_pending" }`;
  the read-only `pending_l1_approval(s)` take it.
- `crates/goat2-host-memory/src/memory/commands.rs:38-49`: `map_cmd_err` turns `Conflict` into the
  "revision mismatch" message.
- `crates/goat2-host-memory/src/memory/dream/transaction/commit.rs:212` holds the lock across
  `write_mixed_dream(..).await`; `commit.rs:542` holds it across `service.read_file(..).await`.
  A commit that meets a UI read holding the lock fails the same way (`commit.rs:542,668` use `?`).
- `crates/goat2-host-memory/src/memory/dream/l1_plan.rs:770` reads pending approvals during a run, so an
  approve in flight could fail a dream with the same false conflict.
- `apps/web/src/settings/memory/useMemoryDreamReview.ts:47-49` reloads `memory_dream_pending` on every
  `watchMemoryStatus` frame. The hook is mounted twice (`apps/web/src/app/Workspace.tsx:109` and
  `apps/web/src/settings/MemorySettingsPage.tsx:70`).
- `crates/goat2-host-memory/src/memory/commands.rs:388-406` (`dream_now`) awaits the whole run before
  replying; `packages/goat2-client/src/memoryFeed.ts:668-683` uses the default command timeout.
- `MemoryDreamStatus::Running` already exists (`crates/goat2-contracts/src/memory.rs:822`) but the
  status snapshot has no run identity, so a client cannot tell which run settled.
- Mobile (React Native) denies `dreamNow` (`apps/mobile/src/features/settings/Goat2Memory.test.ts:182`);
  the native iOS and Android apps do not send `memory_dream_now` or read the dream status fields.

## Decisions

Plan (this lane, 2026-12-21), C4 because the `memory_dream_now` reply changes meaning and the status
snapshot gains a field:

1. Pending proposal lock (`dream/recovery.rs`, `dream/transaction/commit.rs`, `service/dreams.rs`,
   `commands.rs`).
   - Readers (`pending_l1_approval`, `pending_l1_approvals`) read without the lock. Every write of
     `.dream/pending_l1_approval.json` is an atomic rename made under the lock, so a reader sees the
     file before or after a write, never a partial one.
   - Async writers (approve, dismiss, commit) wait with `pending_l1_lock.lock().await`. Dismiss becomes
     async. No path nests the lock (checked: `commit.rs:212` guard ends with its block; 542 and 668 are
     exclusive branches).
   - The sync stale-expiry keeps its documented "skip when busy" behavior through a private try-lock
     that returns `None`, never `Conflict`; the async expiry waits.
2. Web proposal reload (`useMemoryDreamReview.ts`): reload when the status's pending approvals
   (run id and path) change, on the first ready frame, and when a host sends no pending fields;
   one request at a time, with one follow-up when frames arrived meanwhile.
3. Async "Dream now".
   - Contract (additive): `MemoryStatusSnapshot.dream_recent_outcomes: Vec<MemoryDreamRunOutcome>`
     (newest first, at most 8) with `run_id`, `status`, `finished_at`, `facts_written`, optional
     `fallback_reason`, `note`, `error`. Older clients ignore it; older hosts omit it.
   - Host admission: `dream_now` reserves the engine's single run slot synchronously
     (`MemoryDreamEngine::try_admit`, an owned guard that also records the active run id) before it
     answers, so the scheduler, a second click and Cancel all see the run from the first instant.
     The reserved run skips the slot claim inside `run_transactional_dream` and keeps the cancel flag
     the admission reset. The guard is held through the service's post-run work and dropped after the
     outcome is recorded.
   - Every acknowledged run id gets an outcome: completed, failed (error text), skipped with a note
     (memory disabled, not the leader, cancelled, withdrawn) or failed with `dream_task_panicked` when the
     run task panics. Other transactional runs (scheduler) record theirs too, except "already_running"
     skips. An error also stores a failed report for the existing `dreamLastRunTier` fields.
   - `dream_now` without `dryRun` answers at once with `status: "running"` and the reserved id; when a
     transactional run is already active it answers `running` with that run's id (join); when the slot is
     held by recovery or the legacy cycle it answers `skipped` as before. `dryRun: true` stays synchronous.
   - Client: `readMemoryStatusDetail` parses `dreamRecentOutcomes`.
   - Web (`useMemoryDreamActions.ts`): on a `running` reply, keep Dreaming on, check the latest status
     frame at once and settle when a frame lists that run id (completion, failure with reason,
     fallback, skip), then call `onDreamSettled()`. Cancel and a feed that leaves "ready"
     (disconnect, host restart) stop tracking. A synchronous report from an older host is handled as
     before. The page feeds status frames through its existing subscription.

Plan audit (independent reviewer, Codex gpt-6.1-terra xhigh, 2026-12-21): FAIL with four P1 and three P2.

- P1 non-atomic admission and cancel before the slot: folded (synchronous admission above).
- P1 skips before admission never settle: folded (outcome for every acknowledged id).
- P1 one lossy last-outcome field: folded (bounded recent list, immediate reconcile after the reply).
- P1 older clients treat `running` as done: rebutted. The only senders of `memory_dream_now` are web and
  desktop builds (mobile denies it, native apps do not send it, the MCP catalog has no dream tool).
  An older build shows its "Dreaming..." notice and its bar keeps the live stage, spinner and Cancel
  from `dreamStage` (`MemoryDreamingBar.tsx:154`); it loses only the final notice. Keeping the old
  synchronous reply for them would keep the 15 s false timeout this change fixes. A version
  handshake would add a `ClientFrame` field across host, peer forwarding and clients for that notice.
- P2 cross-file snapshot during approve: folded. The planner's read (`l1_plan.rs:770`) waits for the
  lock (`pending_l1_approvals_settled`), so it never sees an approve between its L1 write and the
  proposal removal. UI reads stay lock-free; a mid-approve read equals a read just before the approve.
- P2 lock order with the withdrawal fence: checked, no change. Only `commit.rs:103` and
  `agentic_mcp.rs:599` take the fence, both with `try_`; approve and dismiss never take it, and every
  holder of the pending lock takes the store lock after it, never before.
- P2 dry runs and surfaces: dry runs stay synchronous (no UI sends them); contract codegen, the MCP
  catalog status schema and the fake host are in the verification list.

Code review round 1 (Codex gpt-6.1-terra xhigh, on 9184b17d18): FAIL, two P1 and three P2.

- P1 a scheduler run's error was published under a fresh id, so a "Dream now" that joined it never
  settled: fixed in 1c0684010b (`MemoryService::run_transactional_dream_at` names the run and
  `run_transactional_dream_as` runs under that id).
- P1 `try_admit` cleared the cancel flag after the slot became visible, losing a Cancel in between:
  fixed in 1c0684010b. `claim_slot`, `release_slot` and `cancel_current_dream` share the active
  run id lock, and the legacy cycle and recovery claim through them too.
- P2 release could clear a newly admitted run's stage: fixed (release clears stage and id first).
- P2 hosts that never announce proposals would not reload: fixed (the reload key includes
  `dreamLastRunAt`).
- P2 a skipped run's note is never shown: kept. A settled skip shows no notice. The bar already
  shows the live stage, and the notes are host-internal strings without translations.

Code review round 2 (same reviewer, on 1c0684010b): NEAR-PASS, no P0/P1. Its P2 (a "Dream now" that
joined a dry run never settled because dry runs published no outcome) is fixed in 367cf68ab7.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/dreaming-async-timeout-and-pending-lock` | this lane | both bugs | code 367cf68ab7 on base 82d50d2e69 (2026-12-21), devlog commit after it |

## Verification Proofs

Failing first, observed on the base code with the new tests:

- `cargo test -p goat2-host-memory --lib async_now_tests` at 82d50d2e69 plus the tests: 3 failed.
  The read and the dismiss failed with `Conflict { current_revision: "dream_l1_pending" }`, and
  `memory_dream_now` hit the 10 s bound while the gated LLM run was still blocked.
- `npx vitest run src/settings/memory/useMemoryDreamActions.hook.test.ts
  src/settings/memory/useMemoryDreamReview.hook.test.ts` with the base hooks: 8 failed, 1 passed
  (the older-host test). Seven Dreaming status ticks made 7 `memory_dream_pending` requests; the
  hook settled a `running` answer at once.

Green on 367cf68ab7 (this VM, Linux):

- `cargo test --locked -p goat2-host-memory`: 369 passed, 0 failed (14 in `async_now_tests`,
  `unavailable_agentic_dream...` and `pending_l1_approval_lifecycle...` included).
- The 14 async and lifecycle tests 50 times with `RUST_TEST_THREADS=4` while a web typecheck ran:
  50 passed, 0 failed.
- `cargo test --locked -p goat2-contracts --test generated --test memory_contract`: 7 and 10 passed
  (`dream_recent_outcomes_are_additive_and_roundtrip` included); TS and schema regenerated with
  `GOAT2_CONTRACTS_BLESS=1`.
- `cargo fmt --all -- --check`: exit 0. `cargo clippy --locked -p goat2-host-memory --all-targets --
  -D warnings`: exit 0.
- `cargo check --locked -p goat2-host-core` (dispatches `memory_dream_now` into this crate): exit 0.
- `npx vitest run src/settings/memory src/host/memory.test.ts src/host/fakeMemory.test.ts
  src/settings/MemorySettingsPage src/app` in `apps/web`: 260 passed. `npx vitest run
  src/memoryFeed.test.ts` in `packages/goat2-client`: 12 passed.
- `pnpm -C apps/web typecheck`, `pnpm -C packages/goat2-client typecheck`,
  `pnpm -C packages/contracts-rs typecheck`: exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `node scripts/check-ratchets.ts`:
  exit 0 (MCP catalog codegen check included).

NOT RUN: a live "Dream now" on a real host with codex/gpt-6-luna (no paired host here).
NOT RUN: macOS build, Playwright and e2e, `cargo test --workspace`.
NOT RUN: the opt-in CI labels (`ci:rust-test`, `ci:rust-full`, `ci:web`).
NOT RUN: `scripts/disk-preflight.sh` passing. It exits 1 on this VM because kache and the OpenSSL
headers are missing (193 GB free). Only targeted crate builds ran here.

## Open Gaps

1. Live proof on a real host: run "Dream now" with an LLM model and confirm the bar stays on and
   then shows the run's result, and that no "revision mismatch" appears during the run.
2. Older desktop builds talking to this host show "Dreaming..." after the click, without the final
   notice. Their bar still follows the live stage.
3. The host-error id fix is covered by construction and by the join test on the success path. No
   test forces a host error in the middle of a run that a "Dream now" joined.
