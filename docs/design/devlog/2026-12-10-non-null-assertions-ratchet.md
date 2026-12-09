# 2026-12-10 Non-null assertions ratchet (Part 3 TS safety)

## Goal

Remove TypeScript non-null assertions (`x!`) in `packages/goat2-client/src` and `apps/web/src` without changing behaviour
on any reachable path, and lower the `non-null-assertions` ceiling in `scripts/ratchets.json` to the new measured count.

## Baseline

Base `d19a1a55005` (origin/goat2). Observed with `measureRepoRatchets` (`scripts/lib/ratchets.ts`): 67 counted sites, ceiling
67. 48 of them sit in the slice's area; 19 are in `apps/forge-helper`, `apps/desktop`, `apps/engine-helper` and
`apps/web/src/notifications` (owned elsewhere). `apps/web/src/v1/**` outside `v1/seam/` and `apps/mobile` are not counted.

## Change

40 sites in 26 files, each replaced by narrowing on a value the code already checked:

- `findIndex` + index read: read the element once and check `undefined` (fake host bots, secrets, projects, fork run end).
- Queue heads: take `queued(t)[0]` and start a demo run only when it exists (fake host send, resume, run end).
- `goat2-client`: `threadCommands` eviction loop checks the shifted id, `hostClient/frames` keeps the narrowed
  `cardDraft` in a local, `feedCommands` reads `result.error` through a local guard (`isUnknownOutcome` stays a boolean).
- `composerTriggerEngine`: the lazily created trigger machine comes from a `useState` initializer instead of a ref.
- `V1CommandPalette`: clone/cancel forward to the latest handler or the one the snapshot was built with.
- Fake host `lanStatus` takes the scene its three callers already narrowed; `sideChatPort` and `main.tsx` throw a named error
  if their constant shortcut or the `#root` element is missing.

Left for later (in scope but skipped): `v1/seam/goat2/sidebar/ThreadSidebarList.tsx` (6, hot file),
`forge/V1PullRequestDetailSurface.tsx` (1), `rightPanel/V1ThreadRightPanel.tsx` (1, `cwd!` needs a product decision).

Measured after: 27; ceiling lowered 67 -> 27.

## Review

A-gate: Codex gpt-6.1-terra xhigh, APPROVE with two P2s, both fixed forward (`isUnknownOutcome` predicate reverted to a boolean;
`StatusBanners` keeps its reverse index scan instead of `toReversed()` copies).
C-gate: Codex gpt-6.1-terra xhigh on `462b83f1e49`, APPROVE; its P2 (this entry lacked verification and commits) is fixed by
this section.

## Commits and verification

Branch `goat2_nonnull-ratchet`: `52bd68491bf` (40 sites), `462b83f1e49` (review fixes, ceiling 67 -> 27, this entry); the
commit that adds this section changes only this file.

Observed by the lane on `462b83f1e49` (each command exited 0):

- `pnpm check:ratchets`: `non-null-assertions` 27 / 27, `react-compiler-bailouts` 0 / 0 (the C-gate reran it: same result).
- `pnpm -r typecheck`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check` (0 problems),
  `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).
- `pnpm -C packages/goat2-client test`: 83 files, 695 tests passed.
- `apps/web` unit Vitest: 932 files, 6500 passed, 1 skipped on `52bd68491bf`; the four StatusBanners test files (34 tests)
  rerun on `462b83f1e49`.
- Playwright Light/Dark screenshots of the demo workspace (`?fake=2R-1`) on the PR head.

NOT RUN: full `apps/web` unit Vitest on `462b83f1e49` (only StatusBanners and `goat2-client` changed after `52bd68491bf`);
web browser and e2e suites; full CI (`scripts/ci-full.sh`).

## Wave 2 (2026-12-10, base `2ded46dda8`)

Goal: remove the remaining cleanly fixable `x!` in `apps/web/src`. Observed with `measureRepoRatchets` on the base: 27 sites,
12 in `apps/web/src` and 15 outside it.

Changed (12 sites, 5 files), each by narrowing a value the code already checks:

- `notifications/cards.ts`: the newest ask's summary is read from the bound `card.needsYou` the condition checks.
- `notifications/coordinator.ts`: the oldest ask banner comes from the iterator result after a `done` check; the result
  summary binds `banners[0]` once and returns when it is missing (same as the old `length === 0` return).
- `forge/V1PullRequestDetailSurface.tsx`: the workflow-definitions loader calls the port method optionally; the enclosing
  condition already requires it, and a missing method now rejects with the existing "Workflow definitions unavailable" error.
- `rightPanel/V1ThreadRightPanel.tsx`: the terminal branch adds `props.cwd !== null` (already implied by `hasWorkspace`)
  so `cwd` narrows. The cwd question noted in wave 1 needed no product decision: `hasWorkspace` already rules out null.
- `sidebar/ThreadSidebarList.tsx`: `heldPinOrder` sorts `{row, index}` pairs; `ownRank` reads the cache once (it holds
  a rank or null, never undefined); `foldedSectionOf`, `renderRow` and `renderSearchResult` skip a shell with no card.
  `deriveSidebarShells` (`sidebar/sidebarPartitionCache.ts`) files a card for every shell, so that guard never fires today.

Left (15 sites, outside `apps/web/src`): `apps/forge-helper/src/host/process.ts` (12: child stdio pipes the spawn
options guarantee, one regex group), `apps/desktop/src/hostSupervisor.ts` (2: spawned child pid, recorded pgid) and
`apps/engine-helper/src/engines/opencode2/session.ts` (1). These sit in process supervision and spawn code, which gets
a full review on its own; a follow-up slice there can bring them to 0.

Measured after: 15; ceiling lowered 27 -> 15.

Review: A-gate Codex gpt-6.1-terra xhigh on the plan: PASS, no P0/P1. C-gate Codex gpt-6.1-terra xhigh on `91f2542824`: APPROVE, no P0/P1; it reran `pnpm check:ratchets` (15 / 15, bailouts 0 / 0).

Observed on the working tree (each exited 0 unless noted): `pnpm check:ratchets` (`non-null-assertions` 15 / 15,
`react-compiler-bailouts` 0 / 0), `pnpm -r typecheck`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`
(0 problems). `apps/web` Vitest over `src/notifications`, `src/v1/seam/goat2/sidebar`, the PR detail surface, right
panel and notification seam tests: 44 files, 313 passed and 1 failed (`projectSettingsMenu.test.tsx` timed out waiting
for a lazy Settings page while `pnpm -r typecheck` ran at the same time); that file reran alone: 3 / 3 passed.

NOT RUN: full `apps/web` unit Vitest; web browser and e2e suites; full CI (`scripts/ci-full.sh`).
