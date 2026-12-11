# Mobile artifact viewer: cached copy and "Waiting for connection…" while reconnecting

## Problem
While a machine was connecting or reconnecting, the mobile artifact screens reported an error even when the phone
already had what they needed:

- `ArtifactViewerScreen` opened from a thread with only an artifact id. Without a live connection it went straight to
  "Could not load artifacts" without reading `artifactsCache`, so a cached artifact stayed unreadable until the link
  came back.
- With nothing cached, the viewer showed "Could not load artifacts", the Library list showed "Connect to {machine} to
  browse artifacts", and an open artifact whose version text was never cached showed "This version was never opened
  on this phone…". All three are error copy for a connection that has not failed yet.

Baseline: `origin/goat2` `d640118ab9` (includes #5316, the reworked artifact viewer).

## Change
- `apps/mobile/src/features/artifacts/ArtifactViewerScreen.tsx`: reads the connection phase from
  `useWorkspaceState`, the hook other screens use. Before it fetches, it reads the cached detail (then the cached
  list row) from `artifactsCache` and opens that copy at once. The browser refreshes the copy live once connected and
  marks it with the existing "Cached copy" badge. With no cached copy, a `connecting`/`reconnecting` phase shows a
  neutral "Waiting for connection…" with a spinner and no Retry. The read runs again when the phase turns
  `connected`. A failed read after the connection is up, and an offline machine, still show the error.
- `apps/mobile/src/features/artifacts/ArtifactsBrowser.tsx`: new optional `connecting` prop. When it is set, the
  machine is not connected, and nothing is cached, the list and an uncached version text show "Waiting for
  connection…" in place of their error copy.
- `apps/mobile/src/features/workspace/LibraryTabScreen.tsx`: one line passes `connecting` to the Library's
  `ArtifactsBrowser`. Without it the list state would ship unwired.
- i18n: "Waiting for connection…" already exists with translations in all 9 mobile catalogs (Usage screen), so no
  catalog edit.

## Verification proofs
- RED on `d640118ab9` (tests first, source unchanged): `pnpm exec vp test run src/features/artifacts` (in
  `apps/mobile`) -> `Test Files 2 failed | 3 passed (5)`, `Tests 5 failed | 38 passed (43)`. The 5 failing tests:
  viewer opens the cached copy while reconnecting, opens a cached list row while connecting, waits with nothing
  cached; browser list waits; browser version text waits.
- GREEN: same command -> `Test Files 5 passed (5)`, `Tests 43 passed (43)`.
- `pnpm --filter @goat/mobile typecheck` -> exit 0.
- `pnpm exec vp test run src/i18n/catalogs.test.ts src/i18n/localeCatalogs.test.ts` -> 11 passed.
- `pnpm check:i18n` -> 0 missing keys, 0 problems.
- `pnpm check:ratchets` -> exit 0, every ratchet PASS or LOWERABLE.
- `node scripts/check-discipline.ts origin/goat2 HEAD` (on the commit) -> `discipline: 0 finding(s)`.

NOT RUN: iOS Simulator and Android emulator screenshots (the batch lead captures them; the change is visible UI).
NOT RUN: full mobile test suite (only the artifacts and i18n suites).
