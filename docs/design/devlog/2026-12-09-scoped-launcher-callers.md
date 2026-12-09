# Machine-scoped launcher callers (P2 fix-forwards from #4697)

## Goal
A local and a remote thread that share a raw thread id never stand in for each other: a remote thread whose launcher
another machine names is never folded, listed, counted or walked under the same-id thread on this machine, and a local
space clicked from a remote thread opens the local thread.

## Baseline & Audit Evidence
- Baseline `origin/goat2` `7fd4a37116` (2026-12-09).
- Reported: `docs/backlog/P2.md` items 19 and 22 (#4697, review grok-4.7) list the callers still on the older inference.
- Inferred from code at the baseline: `resolveLauncherOwnerNode` without `localNodeId` falls back to a same-id local card
  for an unknown machine id (`packages/goat2-client/src/threadIdentity.ts`). Callers without it: `apps/web/src/host/cardSelectors.ts`
  `getCardIndex`, `apps/web/src/threads/botCodingFold.ts` `upKey`, `apps/web/src/v1/seam/goat2/sidebar/cardShell.ts`
  `resolveLauncher`, `apps/web/src/threads/ThreadMode.tsx` breadcrumb, `matchesThreadParent` (agents section, timeline child
  rows, composer banners). `ThreadMode.tsx` `openFromThread` re-resolved a space's raw local key onto the open remote thread's machine.

## Decisions
- One rule everywhere (lane, following #4697): pass this machine's fleet node id (`useLocalNodeId`; `readLocalNodeId` outside React).
  Unknown fleet (null) fails closed; no host client at all (palette port) keeps the older inference.
- `fleetSnapshot.ts` moved to `apps/web/src/fleet/` (the seam path re-exports it) so Threads and Bot Home use it without a
  `src/v1` path import (`web-v1-inward-imports` stays 0).
- Every cache that holds a launcher resolution keys on the node id: `cardSelectors` card index, `cardShell` active-children
  index, `deriveSidebarShells`, the Threads list projector, `useChildCardsForThread`.
- Spaces: the right panel takes `onOpenThreadKey`; ThreadMode passes `openThreadKey`, which opens the space's store key as it is.
- Tests whose fixtures name this machine by a node id give their client a fleet naming it (`apps/web/src/test/localFleet.ts`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_remaining_scoped_thread_id_callers` | cc-01 scoped-thread-id lane | web + `@goat2/client` TS | `048daee79c` pushed, PR not opened (2026-12-09) |

## Verification Proofs
On `048daee79c` unless noted:
- New tests fail on the old code and pass now (source stashed, tests kept): `threadIdentity.test.ts` (matchesThreadParent),
  `cardSelectors.test.ts` (expected `['mine']`, got `['foreign','mine']`), `botCodingFold.test.ts`, `cardShell.test.ts` x2
  (launch folded under `goat2-local`; foreign task counted), `LocalSpaceFromRemoteThread.test.tsx` (opened
  `:remote:["peer","local-space-b"]`).
- `pnpm --filter @goat2/web typecheck` -> exit 0.
- `pnpm exec vitest run --project unit` over threads, bot-home, host, inbox, app, fleet and the seam's sidebar, agents,
  composer, timeline, preview, rightPanel, sideChat, inbox and state -> 354 files, 2345 passed, 1 skipped.
- `packages/goat2-client` `pnpm exec vitest run` -> 34 files, 235 passed.
- `python3 scripts/v1-lift.py --check` -> 0 problems; `pnpm check:ratchets` -> exit 0 (file-lines-over-1000 14/14,
  web-v1-inward-imports 0/0, web-v1-lift-outward-imports 0/0); `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- NOT RUN: browser (Playwright) suites, full CI, a live two-machine check in the packaged app.

## Open Gaps
- Until the fleet answers (startup, offline host), a remote thread launched by this machine is not folded under its local
  launcher; it folds once the fleet names this machine (the fail-closed rule #4697 chose).
- Side chats keyed by bare id stay with H1-rest (`docs/backlog/P2.md` item 16).
