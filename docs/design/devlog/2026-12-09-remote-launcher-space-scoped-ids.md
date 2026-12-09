# Remote launcher and Spaces chip machine-scoped ids (P2)

Opened 2026-12-09 on branch `goat2_fix_p2_remote_launcher_and_space_scoped_ids`, base `origin/goat2` @ `9c58a4f523`.

## Goal

Close two rows of `docs/backlog/P2.md`: "Launchers fall back to a colliding local card when the remote launcher card is
absent" and "Spaces chip compares the current thread by raw id".

## Evidence (read from code at the base)

- The launcher fallback the row named had moved into `packages/goat2-client/src/threadIdentity.ts`
  `resolveLauncherOwnerNode` (an unknown machine id resolves to a same-id local card) and
  `apps/web/src/v1/seam/state/entities.ts` `launcherCardOf` (`cards[id]` for a remote child).
- `SpacesChip` receives ThreadMode's `ui.threadId`, a store key (`threadKey`), while each space carries an environment
  id and a raw thread id; `spacePreviewModel.ts` and `SpacesChip.tsx` `handleJump` compared the raw id with it.

## Decisions

- This machine's node id comes from the fleet's local machine (`findLocalFleetMachine`), through one shared per-client
  fleet store (`apps/web/src/v1/seam/state/fleetSnapshot.ts`, moved out of `turnThreadCardPlace.ts`).
- `resolveLauncherOwnerNode`/`Key` take it as an optional argument, so callers that do not pass it keep the old
  behaviour. With it (also null, before the fleet arrives) an id other than this machine's never resolves to a local card.
- Spaces compare and navigate by `spaceThreadKey` (raw id here, machine-scoped elsewhere).

## Proof (observed on this branch)

- New tests failed first: 2 in `threadIdentity.test.ts`, 2 in `inbox/feed.test.ts`, 1 each in
  `entitiesCollision.test.tsx` and `V1AgentsDetailsSection.identity.test.tsx`, 2 in `HoverPreviewAndSpaces.test.tsx`; all pass after.
- `pnpm --filter @goat2/web typecheck`, `@goat2/client` typecheck, `pnpm check:ratchets` exit 0.
- `src/v1/seam/goat2/preview-sessions/PreviewSessionIntegration.test.tsx` fails 2 tests on the base and on this branch
  alike (unrelated).

## Review

- grok-4.7 review on `ebfdb0bed4`: APPROVE, no P0/P1. Fixed forward: a remote host inbox item whose asking card is missing no longer falls back to the same-id local parent when the local node id is known (`feed.test.ts`, failed before the fix). Other P2s are listed below and on the backlog rows.

## Open

- `matchesThreadParent` (agents section child membership) and `readThreadShell` keep the old inference.
- A local space clicked from a remote thread: `ThreadMode.tsx` `openFromThread` resolves the raw id on the remote machine.

- Still on the old inference (no local node id passed): `apps/web/src/threads/ThreadMode.tsx` breadcrumb,
  `apps/web/src/host/cardSelectors.ts`, `apps/web/src/threads/botCodingFold.ts`, sidebar `cardShell.ts` `resolveLauncher`.

NOT RUN: full web unit suite, Playwright/browser tests, mobile typecheck.

