# goat2-client slice 7: remote host capabilities, thread identity and card snooze

## Goal

Seventh `@goat2/client` slice (lane `REFACTOR-CLIENT-S7-REMOTE-CAPS-AND-LINKS`). One shared extraction of the
host_status `remote*` capability flags for Web (`apps/web/src/host/`) and the phone runtime
(`packages/v1/client-runtime/src/goat2/`), so the two clients cannot drift on which frames naming another machine the
connected host forwards; machine-scoped thread identity and link resolution, and the card snooze rule, in
`packages/goat2-client/src/`. Out of scope: Slice 8 (WS connection core, `session.ts`, `transport.ts`) and the
`apps/web/src/v1/packages/` mirror.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `e08a369e15` (2026-12-08). Inferred from reading code at that commit:

| Concern | Web | Phone runtime | Finding |
|---|---|---|---|
| host_status `remote*` extraction | `apps/web/src/host/client.ts` hostStatusFeed watcher (~20 flags, one `=== true` each), `computerUsePermissions.ts` HostCapabilityFeed.set (9 flags), `artifacts.ts` (remoteArtifacts) | `wire.ts` onMessage host_status (11 flags) | Four hand-written extractions of the same fields. |
| Flags passed to `remoteThreadOp` (REMOTE_THREAD_OPS `since`) | `client.ts` remoteHostCapabilities(): 12 of 13 (no `remoteArtifacts`) | `wire.ts` scopeRemoteThreadCommand: 8 of 13; `commandMethod.ts` remote dispatch: 5 of 13 | **Drift.** The phone refused fork_thread, reorder_pinned_thread/stop_held_turn, computer-use app list/revoke, approve_worktree_script, artifact ops on a remote thread even when the host forwards them; Web refused artifact_list/create/promote on a remote thread under `remoteArtifacts`. |
| Thread identity | `threadIdentity.ts`: store keys `:remote:["node","thread"]`, launcher/parent/link resolution | `remoteThreadIdentity.ts`: runtime ids `goat2-remote:<encoded node>:<thread>` | Two distinct persisted encodings of the same pair; no shared code. |
| Card snooze | `cardSnooze.ts` already re-exports `@goat2/client` `cardSnoozed` (in `cardSync.ts`) | Phone evaluates the v1 shell rule `effectiveSnoozed` (`packages/v1/client-runtime/src/state/threadSettled.ts`), which also reads shell-only signals (guest messages, subagent requests) | Not a duplicate of the card rule; left alone. |

The brief named `parseThreadKey`, `scopedRemoteThreadId` and `effectiveSnooze`: none of these exist in the two
target folders. Their counterparts are `threadKeyParts`, `encodeRemoteMachineThreadId` and `cardSnoozed`.

## Decisions

- `packages/goat2-client/src/remoteCaps.ts`: `extractRemoteHostCapabilities(status)` returns every boolean `remote*`
  field of host_status (27 after the merge with goat2, which added remoteBots), true only for a literal `true`. The flag table is typed
  `{ [K in RemoteHostCapabilityFlag]: true }` over a key type derived from the generated host_status type, so a new
  `remote*` field fails the typecheck until it is mapped; `remoteCaps.test.ts` also compares the list against the
  generated `HostFrame.ts` source.
- Both clients pass the full capability object to `remoteThreadOp`. This is the one intended behavior change: a remote
  op whose `since` flag the host sends is now forwarded on the client that used to refuse it. Each client keeps its own
  per-event semantics (null before a status; Web's `false` after a refused subscription for panels, settings,
  storage, provider flows and thread context).
- `packages/goat2-client/src/threadIdentity.ts`: Web's module moved verbatim plus the runtime id codec
  (`encodeRemoteMachineThreadId`, `decodeRemoteMachineThreadId`, `scopeRemoteTurnItem`). The two encodings stay
  distinct (both are persisted). The per-wire machine-name memory (`rememberRemoteMachine`, `wireThread`) stays in
  the runtime.
- `packages/goat2-client/src/cardSnooze.ts`: the snooze rule split out of `cardSync.ts` unchanged.
- Thin re-exports keep every import path: `apps/web/src/host/threadIdentity.ts`, `apps/web/src/host/cardSnooze.ts`,
  `packages/v1/client-runtime/src/goat2/remoteThreadIdentity.ts`.
- `session.ts` (`frame.remotePanels === true`) was left as is to stay clear of Slice 8.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_refactor_client_s7_remote_caps_links` | REFACTOR-CLIENT-S7 | this slice | see PR (2026-12-08) |

## Verification Proofs

On the branch tip before review (`ec4572d065`):

- `packages/goat2-client`: `pnpm exec vitest run` -> 18 files, all pass (incl. `remoteCaps.test.ts`,
  `threadIdentity.test.ts`, `cardSnooze.test.ts`); `pnpm typecheck` -> exit 0.
- `packages/v1/client-runtime`: `pnpm exec vp test run src/goat2` -> 65 files, 512 tests pass (plus 1 new in
  `wire.test.ts`).
- `apps/web`: `pnpm exec vitest run src/host src/v1/seam/goat2/sidebar src/v1/seam/goat2/sideChat src/threads
  src/artifacts src/notifications src/inbox src/agents` -> 1161 pass, 2 fail: `remoteThreadOps.test.ts` "routes to
  the owner exactly the frames that can carry the thread's machine" fails identically with this change reverted
  (schema lets `memory_search` carry `machine`, REMOTE_THREAD_OPS marks it `local`; contracts untouched here);
  `projectSettingsMenu.test.tsx` failed once under load and passes alone.
- Regression tests that fail on the baseline `wire.ts` / `client.ts` and pass after: `wire.test.ts` "forwards a
  remote thread's op once the paired host's status opens its flag", `remoteThreadOps.test.ts` "promotes a remote
  thread's file to an artifact on its machine only on a host that forwards artifacts".
- `apps/mobile`: `vp test run --project unit --project react src/colorClassCoverage.test.ts
  src/reactCompilerCoverage.test.ts src/state/threads src/features/threads` -> 172 files, 2625 tests pass.
- `pnpm -r typecheck` -> exit 0; `pnpm check:ratchets` -> exit 0; `node scripts/check-discipline.ts` -> 0 findings.

NOT RUN: full `apps/web` and `apps/mobile` suites (only the affected folders), Playwright/e2e, full CI.

## Open Gaps

1. `remoteThreadOps.test.ts` `memory_search` schema/table mismatch on `goat2` (pre-existing): contracts owner decides
   whether `memory_search` belongs in `MACHINE_SCOPED_BUT_REFUSED` or the schema drops `machine`.
2. The phone runtime's wire exposes accessors for 11 of 26 flags; Mobile features that need another flag read
   `wire.remoteCapabilities()`.
3. `session.ts` `frame.remotePanels === true` can move to `extractRemoteHostCapabilities` with Slice 8.
