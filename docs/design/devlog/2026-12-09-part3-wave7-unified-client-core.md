# Part 3 Wave 7: unified client core (final core unification)

Branch `goat2_part3_wave7_unified_client_core`, base `origin/goat2` 24ce2b1db0 (after #4745).

## Plan (P)

Baseline: `host-client-lines` 2644 (ceiling 5535), `goat2-client-impure-imports` 0 / 0, `packages/goat2-client/src/index.ts`
933 lines. Class C3 (shared client core consumed by Web and the phone runtime).

What is left in `apps/web/src/host/client/` is mostly effectful glue (send, timers, listeners, `window` events). Two pure
blocks remain, and one of them is duplicated in the phone runtime:

| Unit | New module | Takes from | Consumers |
|---|---|---|---|
| W7-1 | `packages/goat2-client/src/hostStatusFlags.ts`: `HostStatusFlags`, `readHostStatusFlags(status, event)`, `UNKNOWN_HOST_STATUS_FLAGS` | the host_status watcher in `apps/web/src/host/client/hostClient.ts` (40 flag assignments) and the 40 flag fields of `state.ts`; the host_status block of `packages/v1/client-runtime/src/goat2/wire.ts` (remoteCaps, softDeleteReceipts, vcsLiveStatus, threadPrTracking, botModelPolicy, slackChannel, fleetUsage, pullRequestMethods) | Web `HostClient` keeps one `hostFlags` object (readers become `this.hostFlags.<flag>`; it is passed whole to `remoteCommandCapabilityBlock`); the phone wire keeps one `flags` value set on each host_status and reset on close |
| W7-2 | `packages/goat2-client/src/cacheHydration.ts`: `hydrateCachedState(cached, kept)` | the cache block of the `HostClient` constructor (re-key remote cards, rebuild cached thread views with cursor and replay rule, accepted client request ids, keep the newest `CLOSED_THREADS_KEPT` by card time) | Web `HostClient` constructor |

Exact semantics kept (W7-1): `event` is web's `HostStatusEvent` (`status` / `error` / `reset`). remote caps exist only for
`status`. Tri-state flags keep their three web rules: `caps ? caps.X : event === "error" ? false : null` (remotePanels,
remoteSettings, remoteStorage, remoteProviderFlows, remoteThreadContext), `caps?.X ?? null` (remoteMarkRead, remoteThreadCommands,
remoteDeleteArchive, remoteSecretAnswers, remoteAssets, remoteSkills, remoteSideChatFork, remoteMoreThreadCommands,
remoteThreadWorkspace, remoteMergeAndReceipts, remoteRemoveWorktree, remoteWorktreeScripts, remotePreview), `caps?.X === true`
(remoteProviderSetup, remoteSkillsMcp, remoteMcpEdit, remoteSourceControl, remoteComputerUse, remoteDevices, remoteMemory,
remoteSecrets, remoteArtifacts, remoteBots, remoteFleetRouting); vcsLiveStatus (`status`: === true, `error`: false, `reset`: null);
botModelPolicy (`hostStatusBotModelPolicy`, `error`: false); softDeleteReceipts (boolean or null); checkpointRevertMarkers and
decisionFreeText (=== true with a status, else null); botChatTabs, storageCleanupBackground (=== true on `status`);
workspaceFilesThreadScope (=== true). Phone-only reads (threadPrTracking, slackChannel, fleetUsage: === true with a status, else null;
pullRequestMethods: the string entries, empty without a status) match `wire.ts` today. `readHostStatusFlags(null, "reset")` equals
every initial value `state.ts` declares today. Web transition effects (remote panel watch resync, remote storage and settings
capability changes, remote preview subscribe, outbox flush) stay in web, compared on the previous and next flag objects.
The phone keeps its `remoteX()` accessors (`flags.remoteCaps?.X ?? null`) and its status waiters unchanged.

Index stays at 933 lines: new exports go through the existing `hostClientCore.ts` sub-barrel.

Considered and left as they are (semantics differ, recorded so a later wave does not redo the search):
- phone `scopeRemoteThreadCommand` (wire.ts) vs `planCommand`: the phone addresses another machine by its encoded
  `goat2-remote:<node>:<thread>` id and a wider `REMOTE_PANEL_TYPES` set (subscribe_*, terminal_input/resize, vcs_*, git_pull);
  web resolves cards and uses `REMOTE_PANEL_COMMAND_TYPES`. Swapping either set changes which frames are refused.
- phone `applyBrowserOwnerFrame` (immutable state, merges agent cursors) vs `foldBrowserOwnerFrame` (mutable maps, sub-scoped).
- phone gitMethods live VCS streams (v1 `VcsStatusStreamEvent` / branch de-dupe) vs `vcsStatusEvent` / `vcsBranchEvent` (web watch events).
- `hostStore` / `deriveThread` / `snapshotCache`: the phone projects into v1 `OrchestrationThread` shapes through
  `threadProjection*.ts` (queue fold already shared since wave 5) and persists through `hot-shell-store`; not the same state.

Tests (red first): `hostStatusFlags.test.ts` pins every rule above per event, including the reset equality to the old web
initial values and the phone-only reads; `cacheHydration.test.ts` pins re-keying, cursor/hasOlder/replayRule, accepted ids
and closed-thread trimming; a phone source scan in `clientUnify.test.ts` keeps the wire's local host_status flag copies from
coming back, and the existing `wire.test.ts` / web `src/host` suites cover the boundary behavior.

Ratchet: `host-client-lines` 5535 -> the exact post-wave count; no other ratchet changes; `file-lines-over-1000` <= 9.

Gates: `@goat2/client` test + typecheck; `@goat2/web` typecheck + `vitest run --project unit src/host`; `@goat/client-runtime`
typecheck + `src/goat2` vitest; `@goat2/mobile` typecheck; `pnpm check:ratchets`; `python3 scripts/v1-lift.py --check`;
`node scripts/check-discipline.ts origin/goat2 HEAD`; independent C-gate review (codex gpt-6.1-terra xhigh).


## Audit (A)

Codex gpt-6.1-terra xhigh, read-only on 5217a81d0a: REVISE.

- P1 (one atomic flag object changes what a synchronous callback sees): accepted. The web status watcher assigned fields in
  sequence and ran effects in between; remote panel watch refusals call user callbacks synchronously, so an `onError` that
  read `hasRemoteSettingsCapability` saw the old Settings flag. Resolved with `applyHostStatusFlagStage(current, next, n)`:
  five stages (panels; Settings and storage; Settings pages; the rest; the three flags the outbox waits for), each written
  onto the current flags, with web's effects between them in the old order. Each change check compares a flag with its
  value before its own stage (the Settings feeds check reads the value before stage 1, as the old code did, though it runs
  after stage 2).
- P2 (preview subscribe and outbox flush are level triggered): kept level triggered with the same predicates; a repeated
  status test pins that panel resync is change triggered and sends nothing twice.
- P2 (hydration order): `hydrateCachedState` keeps the cached card keys for the thread lookup and age sort, collects accepted
  ids before trimming, and the constructor calls `outbox.onAccepted` before the snapshot, `outbox.list()` and the outbox
  subscription, as before.
- Phone wire waiter timing: the wire publishes remote caps and pull request methods, fires its status waiters, then the rest
  of the flags (and the reverse on close), so a resumed waiter reads what it read before.
- Exclusions (phone remote thread scoping, browser owner folding) confirmed.

## Build (B)

Red first: `d211bc15c1` added `hostStatusFlags.test.ts` and `cacheHydration.test.ts` (failing: modules missing).

- `packages/goat2-client/src/hostStatusFlags.ts`: `HostStatusFlags`, `readHostStatusFlags`, `UNKNOWN_HOST_STATUS_FLAGS`,
  `HOST_STATUS_FLAG_STAGES`, `applyHostStatusFlagStage`.
- `packages/goat2-client/src/cacheHydration.ts`: `hydrateCachedState`.
- Both exported through the `hostClientCore.ts` sub-barrel; `index.ts` stays 933 lines.
- Web: the 40 flag fields of `state.ts` are one `hostFlags` object; readers in `commands`, `connection`, `feeds`, `settings`,
  `threads`, `watches`, `workspace` read `this.hostFlags.<flag>`; `remoteCommandCapabilityBlock` takes `this.hostFlags` whole
  (its gate flags are a subset). `hostClient.ts` keeps the transport wiring, the outbox subscription and the staged effects.
- Phone: `wire.ts` replaces its nine host_status lets with one `flags` value from `readHostStatusFlags`; every `wire.remoteX()`,
  `softDeleteReceipts()`, `vcsLiveStatus()`, `threadPrTracking()`, `botModelPolicy()`, `slackChannel()`, `fleetUsage()`,
  `supportsPullRequestMethod()` accessor keeps its shape. `clientUnify.test.ts` scans the wire for the old local copies.
- New web test `apps/web/src/host/hostStatusStages.test.ts`: a waiting remote panel refused by a status reads the old
  Settings flag in its `onError` (it fails with `[true]` when stage 0 publishes every flag at once, checked by a temporary
  swap), and a repeated status subscribes a waiting remote panel once.

## What lives where after Part 3

`@goat2/client` holds the platform-neutral client core: wire narrowers and handshake, host store fold and `deriveThread`,
queue fold and tracker, frame router folds, command planning and remote command gates, thread, feed, watch, settings, forge
and workspace command bodies and answer shaping, connection lifecycle, snapshot cache and now cache hydration, host status
feed and the host_status flags, pull request refreshes, fleet counters and live heads, machine interest, outbox, backoff and
silence watchdog.

Thin platform adapters that stay:

- Web (`apps/web/src/host/client/`, 2502 lines): the `HostClient` layer chain owning the maps, timers, listeners, `window`
  events, `localStorage`, perf hooks, send traces and webT i18n; it calls the core for every decision.
- Mobile (`packages/v1/client-runtime/src/goat2/`, `apps/mobile`): the Effect-based phone wire and session (scoped
  streams, Hermes UUIDs, reconnect governor), the projection into v1 `OrchestrationThread` shapes, the remote thread id
  encoding (`goat2-remote:<node>:<thread>`) and its own remote command scoping, and `hot-shell-store` persistence. These read
  the same core for the queue fold, narrowers, handshake, backoff, fleet, machine interest and host_status flags; the
  remaining differences are recorded under "Considered and left" above.

Part 3 Core Unification is complete for the shared logic both clients can take without changing behavior; the Mobile UX /
TS-4 wave can start on this base.

## Check (C)

On `HEAD` after the fix commit:

- `pnpm --filter @goat2/client test`: 71 files, 571 tests pass (new: 16 in the two new files); typecheck clean.
- `apps/web`: `pnpm typecheck` (tsc + tsc-v1) exit 0; `vitest run --project unit src/host`: 87 files, 553 tests pass.
- `packages/v1/client-runtime`: `pnpm typecheck` exit 0; `vp test run src/goat2` (the package runner): 70 files, 564 tests pass.
- `apps/mobile`: `pnpm typecheck` exit 0.
- `pnpm check:ratchets` exit 0: `host-client-lines` 2502 / 2502 (ceiling lowered from 5535; 2644 before this wave),
  `goat2-client-impure-imports` 0 / 0, `file-lines-over-1000` 9 / 9; no other ratchet changed.
- `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `apps/web` `vitest run --project unit` (whole unit project) on 9f8bc5d9e8: 837 files, 5807 tests pass, 1 skipped (existing).
- C-gate review (Codex gpt-6.1-terra xhigh, exact head 9f8bc5d9e8): PASS, no P0/P1. Its P2 (an effect check compared with the
  outer status instead of the current flags, so a nested status delivered by a storage watcher could repeat the Settings
  refusal) is fixed forward: every effect check and the preview and outbox predicates read `this.hostFlags`, as the old code
  read its fields; `src/host` (87 files, 553 tests) and `tsc` re-run clean after it.
- NOT RUN: app-level e2e and a simulator boot (no UI and no `apps/mobile` change); a test that delivers a nested host status
  from inside a storage watcher (the P2 path; the fix makes the code read the same fields the old code read).

