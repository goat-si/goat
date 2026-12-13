# 2026-12-13: Suppress checkpoint load error banner on running worker and running threads

- Base: `origin/goat2` (`6deac2c68d`)
- Scope: Web timeline/checkpoint rollback + targeted Rust host checkpoint polish (`crates/goat2-host-core/src/` 0 lines changed, `apps/mobile/` 0 lines changed).

## Root Causes

1. **Worker (subagent) threads enabled checkpoint rollback in `ThreadColumn` and `V1ThreadTimeline`:**
   - `apps/web/src/threads/thread-mode/ThreadColumn.tsx` passed `enableCheckpointRollback` without checking `card.kind !== "worker"`.
   - `apps/web/src/timeline/V1ThreadTimeline.tsx` computed `cardAllowsRollback` without checking `card.kind !== "worker"`.
   - Opening a running subagent in full view triggered `vcs_diff` turn-list reads and surfaced `Checkpoints didn't load (run still in progress) · Retry`, inconsistent with `apps/web/src/changes/V1ChangesSurface.tsx` and `apps/web/src/agents/AgentTranscript.tsx`.
2. **Running normal threads surfaced transient `vcs_diff` failures as `Checkpoints didn't load (run still in progress) · Retry`:**
   - `apps/web/src/state/checkpointRollback.ts` (`useThreadCheckpoints` and `checkpointLoadErrorBanner`) stored and displayed transient/timed-out/busy `vcs_diff` failures while `running === true`, even though rollback is blocked mid-turn and checkpoints automatically reload when `running` transitions `true -> false` or `completedRunCount` increments.
   - On the host, `crates/goat2-host-checkpoint/src/checkpoint/lists.rs` returned `Unavailable` in the brief race where a `pending` reservation matched `active_run` before `self.pending` registered, and `crates/goat2-host-ports/src/checkpoint.rs` (`serve_diff`) returned `Unavailable` instead of `WaitingForCheckpoint` for `WorktreeCwdError::WorktreePreparing` on `DiffScope::Turn`.

## Changes

- `apps/web/src/threads/thread-mode/ThreadColumn.tsx`: exclude `card.kind === "worker"` from `enableCheckpointRollback`.
- `apps/web/src/timeline/V1ThreadTimeline.tsx`: exclude `card.kind === "worker"` from `cardAllowsRollback`, pass filtered `visibleCheckpointLoadError` to `useCheckpointPending`, and gate footer mount on `checkpointBanner !== null` while preserving raw `checkpointLoadError` for `isConfirmedNonGit` and `supportsConversationRollback`.
- `apps/web/src/state/checkpointRollback.ts`: suppress transient running errors (`run_in_progress`, `busy`) in `useThreadCheckpoints` (both rejection and unanswered `unavailable` paths) and `checkpointLoadErrorBanner` while leaving `loaded: false` so post-run transitions reload cleanly and genuine idle or hard faults (`disk_pressure`, `permission_denied`, `remote_unreachable`) still report with Retry.
- `crates/goat2-host-checkpoint/src/checkpoint/lists.rs`: treat `pending` reservations matching `active_run` as `WaitingForCheckpoint`.
- `crates/goat2-host-ports/src/checkpoint.rs`: answer `WaitingForCheckpoint` for `WorktreeCwdError::WorktreePreparing` on `DiffScope::Turn`.
- Tests added in `apps/web/src/timeline/checkpointLoadBanner.test.tsx`, `apps/web/src/state/checkpointRefresh.test.ts`, `apps/web/src/threads/runningThreadTimeline.test.tsx`, `crates/goat2-host-checkpoint/src/checkpoint/tests.rs`, and `crates/goat2-host-ports/src/checkpoint.rs`.

## Dual C-Gate Reviews

- Reviewer 1 (`codex / anthropic/claude-opus-5-5`, `xhigh`): **APPROVE** (0 P0, 0 P1; deduplicated suppression helper and added running `disk_pressure` test from P3 feedback).
- Reviewer 2 (`antigravity / gemini-4-neon`, `xhigh`): **APPROVE** (0 P0, 0 P1; confirmed zero lines changed in `crates/goat2-host-core/src/` and `apps/mobile/`, no false non-git state, and live mid-turn diff preservation).
