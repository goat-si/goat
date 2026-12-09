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
- Review round 1 (grok-4.7, `048daee79c`, REQUEST_CHANGES, P1): surfaces that already resolve a store key must not pass it
  through `openFromThread` (a local key is the raw id, which it re-places on the open remote thread's machine). The
  breadcrumb, the agents lineage rows and the composer banners now use `openThreadKey`; message links, the agents
  surface's raw agent ids and pull request links keep `openFromThread`. P2 fixed too: the open subagent, side chat
  parent status and side chat tab label build their shells with the node id.
- Review round 2 (grok-4.7, `bad90a9301`, REQUEST_CHANGES, two P1s): turn cards resolved a turn's thread with this
  host as context (the lifted timeline names every environment as this host's); the seam timeline now provides the
  open thread's machine (`TurnThreadContextNode`), so the card names that machine's thread first. Banner agent rows of
  provider-native agents carried raw ids; they now carry the store key `openFromThread` would have chosen
  (`agentThreadKey`). The palette's shells keep the older inference: they never read launcher fields and the palette
  must send the host nothing when it opens (`paletteScale.test.tsx`). Two rounds is the limit (AGENTS.md); these fixes
  carry failing-first tests and are not reviewed a third time.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_remaining_scoped_thread_id_callers` | cc-01 scoped-thread-id lane | web + `@goat2/client` TS | `24685cafa7` (reviewed `048daee79c`, `bad90a9301`), PR not opened (2026-12-09) |

## Verification Proofs
On `24685cafa7` (code head) unless noted:
- Failing-first (source fix removed, tests kept; each failed, each passes now): `threadIdentity.test.ts` matchesThreadParent,
  `cardSelectors.test.ts` (got `['foreign','mine']`), `botCodingFold.test.ts`, `cardShell.test.ts` x2 (launch folded under
  `goat2-local`; foreign task counted), `LocalSpaceFromRemoteThread.test.tsx` (opened `:remote:["peer","local-space-b"]`),
  `threadStateParityTimeline.test.tsx` breadcrumb (opened `:remote:["peer-studio","launcher-shared"]`),
  `turnThreadCardsRemote.test.tsx` (card showed the same-id local thread), `threadComposerBanners.test.ts` (native agent
  row carried the local id).
- `pnpm --filter @goat2/web typecheck` -> exit 0.
- `pnpm exec vitest run --project unit` over `src/threads src/bot-home src/host src/inbox src/app src/fleet
  src/v1/seam/goat2 src/v1/seam/state src/v1/seam/components` -> 574 files, 3846 passed, 1 skipped.
- `packages/goat2-client` `pnpm exec vitest run` -> 34 files, 235 passed.
- `python3 scripts/v1-lift.py --check` -> 0 problems; `pnpm check:ratchets` -> exit 0 (file-lines-over-1000 14/14,
  web-v1-inward-imports 0/0, web-v1-lift-outward-imports 0/0); `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- NOT RUN: browser (Playwright) suites, full CI, a live two-machine check in the packaged app, a third review round
  (AGENTS.md allows two).

## Open Gaps
- Until the fleet answers (startup, offline host), a remote thread launched by this machine is not folded under its local
  launcher; it folds once the fleet names this machine (the fail-closed rule #4697 chose).
- Side chats keyed by bare id stay with H1-rest (`docs/backlog/P2.md` item 16).
