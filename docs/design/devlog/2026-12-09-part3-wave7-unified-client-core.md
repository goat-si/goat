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

