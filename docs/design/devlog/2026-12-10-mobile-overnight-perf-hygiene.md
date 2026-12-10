# Mobile overnight lane: connection resilience, render fan-out and hygiene

Lane: overnight mobile lane on a Linux lane host. Branch `goat2_overnight-mobile-perf-hygiene` from `origin/goat2` `3abf8a83db`.
Scope: `apps/mobile/` only. Class C2 per slice (connection, outbox and render fixes each stay inside one package).

## Goal

Find and fix real gaps in three mobile areas, each red first: connection and outbox resilience (socket race loser, resend
after a lost reply or relaunch, cold start), hot-path render fan-out and unbounded caches, and i18n/hygiene on error,
empty and offline states. No ratchet raised; nothing outside `apps/mobile/` changed.

## Baseline & Audit Evidence

- Baseline (observed, `3abf8a83db`): `pnpm test` in `apps/mobile` 896 of 897 files passed, 8477 tests passed, 1 skipped;
  the one failing file is `src/features/goat-bot/MobileBotLiveStatusFooter.test.tsx` (out of scope, owned by #5083).
  `tsc --noEmit` exit 0.
- Audits: six read-only `gpt-6.1-terra` xhigh lanes (connection, render perf, hygiene; then outbox duplicate send,
  Threads list subscriptions, chat timeline and Bot Home subscriptions). Each finding below was re-checked in code
  before it was fixed; render findings were measured with render counts.

Verified and fixed:

1. `src/connection/penSocket.ts` delivered native frames after `close()` (CLOSING) and after an `open` listener closed
   the socket synchronously; a browser WebSocket drops them. Impact is low in practice (the wire in
   `packages/v1/client-runtime/src/goat2/wire.ts` ignores frames after its own close and removes listeners before
   closing), so P2; an evicted governor slot was the reachable case.
2. `src/state/threadOutboxDelivery.ts` drew a fresh random worktree branch (`buildTemporaryWorktreeBranchName(randomHex)`)
   on every attempt of a queued new-worktree task while keeping its `commandId`. The GOAT 2 host dedupes commands by
   `clientRequestId` and refuses the same id with different arguments as `idempotency_conflict`
   (`crates/goat2-host-api/src/api/commands.rs` header). A lost launch reply followed by the outbox resend (or a relaunch)
   therefore marked the message conflicted although the first attempt had created the thread. P1 for that path.
3. Threads list: `useQueuedMessageWaitReason` (`src/state/threadOutboxWaitReasons.ts`) subscribed every pending or draft
   row to the whole reason map (measured 1 -> 2 renders on all three probe rows when one reason changed), and
   `queuedThreadKeysAtom` (`src/state/use-thread-outbox.ts`) built a new Set on every outbox change. P2.
4. Bot Home: `GoatBotTaskRow` read the whole workspace environment list through `useRemoteConnectionStatus`, so every
   task row rendered when any computer connected or dropped (measured [2,2,2] for three rows when only one machine
   changed). P2.
5. Untranslated states in `MobileBotLibrary.tsx`, `MobileBotComputer.tsx` (offline, older server, failure, loading,
   empty), `TurnMemoryDetails.tsx` and `NativeChildWorkSheet.tsx`. P2.
6. `src/features/artifacts/artifactsCache.ts` kept every artifact detail forever, including deleted artifacts; the
   per-terminal grid cache in `src/features/terminal/terminalUiState.ts` grew with every terminal key. P2/P3.
7. `penSocket.ts` and `mobile-socket-governor.ts` imported the reconnect backoff through the
   `@goat/client-runtime/connection` re-export of `@goat2/client`; every other mobile user of those re-exports already
   imports `@goat2/client` directly. Hygiene.

Rejected or not reproduced (with the evidence that rejects them):

- Cold start past 512 KiB loses or duplicates cards: rejected by `src/connection/shell-cold-start.test.ts` (1,000-card
  restart, 1,200-card lossless index, truncated chunk -> cursorless full replay), all passing.
- Duplicate turns on resend: the outbox reuses the persisted `commandId` (host `clientRequestId`) and persists uploaded
  attachment references before sending (`prepareQueuedMessageAttachments`), so an unchanged resend is a host replay.
  Finding 2 was the one argument that changed between attempts.
- Two delivery instances dispatching one message: the delivery service is app-lifetime (`installThreadOutboxDelivery`
  in `src/App.tsx`) and only disposed on a dev hot reload. P3, not changed.
- Uncertain deliveries forgotten on relaunch (`threadOutboxUncertain.ts` is in memory): after a relaunch the message is
  resent with the same command id and the same body, which the host replays. Kept as is; see Open Gaps.
- Chat timeline streaming fan-out: `ThreadFeed.streaming-memo.test.tsx` keeps three historical rows at 1 render while the
  streaming row reaches 4.

## Decisions

- Worktree branch = FNV-1a of the queued task's `commandId` (`src/lib/queuedWorktreeBranch.ts`), so every attempt and
  relaunch repeats the same arguments without a persisted-schema change; a conflict resend gets a new `commandId`
  (`threadOutboxConflicts.ts`) and so a new branch. Same 32-bit token space as the random draw.
- Artifact copies are pruned only after a list read that reached the host's last page: `readAllArtifactPages` now
  returns `{ records, complete }`. The host pages by `created_at DESC, artifact_id DESC` with a keyset cursor, so a
  complete read holds every artifact that existed throughout it; a read cut at the 20-page cap prunes nothing (review R1).
- The cross-machine terminal summary cache (`src/features/terminal/lens/useTerminalSummariesAcross.ts`) is left as is:
  it grows only with distinct sets of readable machines, and a refcounted release would turn a resubscribe into a
  recompute and a render loop wherever the compiler does not memoize the subscribe function.
- The artifacts list (`ArtifactsBrowser.tsx` inside the Library tab's ScrollView) still mounts every row; virtualizing it
  means restructuring the Library tab and needs a simulator pass this Linux host cannot run.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_overnight-mobile-perf-hygiene` | overnight mobile lane | `apps/mobile`, this devlog | code verified at `523dd2e4af`, pushed for a PR, not merged (2026-12-10) |

Commits: `700ef76dc7` (socket close, worktree branch, outbox selectors, direct imports), `5fce741b73` (i18n),
`3a617630df` (artifact pruning, terminal grid cap), `470b1acaf6` (complete-list pruning, Bot Home row selector),
`523dd2e4af` (page-capped lists keep unlisted artifacts offline; the registry reads hot-shell machines through
`./workspace` so tests that load it with `./workspace` mocked do not pull React Native in).

## Verification Proofs

Red first (each new test failed on the code before its fix, observed):

- `penSocket.test.ts`: 2 tests failed (a frame after `close()` and after a synchronous close in an `open` listener was
  delivered).
- `threadOutboxDelivery.permissions.test.ts`: the resend asked for `goat/00000002` after the lost launch asked for
  `goat/00000001`.
- `threadOutboxWaitReasons.test.tsx`: render counts `{2,2,2}` instead of `{2,1,1}`; `use-thread-outbox.test.ts`: a new
  Set for unchanged membership.
- `MobileBotLibrary.test.tsx`, `MobileBotComputer.test.tsx` Korean cases failed with the original components (English
  copy rendered).
- `artifactsModel.test.ts`: deleted artifact's detail survived; a capped read pruned live copies before the
  `complete` flag.
- `terminalUiState.test.ts`: no cap.
- `GoatBotTaskRow.connection.test.tsx`: [2,2,2] row renders when one machine changed; [1,1,2] after.

Review (codex `gpt-6.1-terra` xhigh, read-only): R1 on `3a617630df` ZERO P0/P1 (P2: pruning assumed a complete list;
P3: grid cache recency on writes, kept as designed: a shown terminal re-sizes on layout). R2 on `470b1acaf6` ZERO P0/P1
(P2: a capped read dropped unlisted artifacts from the offline list and the prune baseline), fixed in `523dd2e4af`.

Gates on `523dd2e4af` (observed):

- `apps/mobile` `pnpm test` (`vp test run --project unit --project react`): 899 of 900 files passed, 8490 tests passed,
  1 skipped; the one failing file is `MobileBotLiveStatusFooter.test.tsx`, failing as on the base (#5083).
- `apps/mobile` `tsc --noEmit` exit 0.
- `pnpm -r typecheck`: every package Done except `apps/web`, whose `tsc` ran out of its default 2 GB heap beside three
  other checks on a 15 GB host; `pnpm --filter @goat2/web typecheck` alone with an 8 GB heap: exit 0.
- `pnpm check:ratchets` exit 0 (no ceiling changed), `pnpm check:i18n` exit 0, `python3 scripts/v1-lift.py --check` 0
  problems, `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: iOS Simulator / Android emulator live pass (the lane host is Linux, with no Xcode or emulator), Go and Rust tests
(no `pen/` or `crates/` change).

## Open Gaps

1. P2: persist the outbox "uncertain" mark (or an in-flight mark written before dispatch) so a relaunch asks the person
   instead of replaying; today the replay is safe only because the host dedupes the same command id and body.
2. P2: virtualize the artifacts list inside the Library tab, with a simulator pass.
3. P3: bound the cross-machine terminal summary cache with an LRU once a lifecycle-safe shape is agreed.
4. P3: the PR-checkout creation path re-runs the checkout after a relaunch (`launchedCreations` is in memory); whether
   the host returns the same worktree path for the same PR was not verified.
