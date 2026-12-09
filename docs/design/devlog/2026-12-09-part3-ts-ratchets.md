# Part 3: TS/web ratchet cleanup (file length, non-null assertions, derived-state effects)

## Goal
Lower three code-budget ratchets in `scripts/ratchets.json` with clean, behavior-preserving changes and lock the
new ceilings: `file-lines-over-1000`, `non-null-assertions` and `react-effect-hooks`. Pure TS/web work, no Rust builds.

## Baseline & Audit Evidence
- Baseline: `3676f7f336` (origin/goat2, 2026-12-09). Observed with `node scripts/check-ratchets.ts`:
  file-lines-over-1000 9, non-null-assertions 313, react-effect-hooks 194, react-compiler-bailouts 45.
- Out of scope (other lanes): `apps/web/src/onboarding/`, `apps/web/src/planned/`, `MachinesSettingsPage*`,
  `apps/web/src/host/fakeHost.ts`, `apps/web/src/v1/seam/goat2/pullRequests*`, every file listed in
  `scripts/react-compiler-bailouts.json`.
- Inferred from reading code: `apps/web/src/paper/parts.tsx` is tied to `scripts/unwired-seams-baseline.json` and
  `apps/web/src/v1/seam/components/RightPanelTabs.tsx` is a v1 lift seam, so neither was split.

## Decisions
- Split five oversized files into focused modules, each under 1000 lines:
  `apps/web/src/v1/seam/goat2/surfaces.types.ts` (composer and screen declarations moved to
  `surfaces.composer.types.ts` and `surfaces.screens.types.ts`, re-exported with `export *`; every declaration and
  comment kept), `scripts/lib/third-party-licenses.ts` (config decoding and SPDX templates moved to
  `third-party-licenses-config.ts`), `apps/web/e2e/boards.spec.ts` (three spec files, helpers in
  `apps/web/e2e/testing/boards.ts`), `apps/engine-helper/test/opencode2-session.test.ts` (three files, shared
  setup in `test/fakes/opencode2-session-fixtures.ts`) and `apps/web/src/v1/seam/goat2/generalSettings.test.tsx`
  (component suite moved to `generalSettingsScreen.test.tsx`, shared hooks in `__tests__/generalSettingsKit.ts`).
- Shared e2e helpers live under `e2e/testing/` so the orphan-export audit treats them as test code.
- Non-null assertions became real narrowing: `.at(-1)` and guards, destructuring of regex groups, `Buffer.readUInt8`
  for bounds-checked byte reads, `shift()` loops that stop on `undefined`, and a checked `at()` index reader in the
  agent-cursor motion port (`packages/agent-cursor/src/motion/geom.ts`, marked as a GOAT 2 change).
  `apps/forge-helper/src/host/process.ts` was left alone: narrowing there would change how spawn errors flow.
- Effects that only reset or derive state moved into render (React's "adjust state when a prop changes"
  pattern): `AgentsSurface`, `DevicesSection`, `useThreadSelectionModes`, `ThreadMode` (draft thread id),
  `V1FilesSurface` (2), `ProviderDetail` (5). The `ModelChip` deferred-selection effect was left alone because
  its order relative to the turn-end effect matters.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_part3_ts_ratchets | Part 3 lane | this entry | see PR (2026-12-09) |

## Verification Proofs
- `node scripts/check-ratchets.ts` -> pass; file-lines-over-1000 4/9, non-null-assertions 224/313,
  react-effect-hooks 183/194, react-compiler-bailouts 45/45, unlisted bailouts 0. Ceilings lowered to 4 / 224 / 183.
- `pnpm --filter @goat2/web --filter ./apps/desktop --filter ./apps/engine-helper typecheck` -> pass (web includes tsconfig.v1).
- `python3 scripts/v1-lift.py --check` -> 0 problems.
- Web unit (vitest `--project unit`) over the 59 suites that import the touched modules -> 415 pass, 1 fail
  (`sidebar/projectSettingsMenu.test.tsx`, which fails the same way on the baseline).
- General settings suites: 27 tests before and after the split. Engine-helper: opencode2 session suites 120 tests
  before and after; full suite has the same 16 failing tests on baseline and branch.
- agent-cursor vitest 32/32 (golden and snapshot suites). Desktop `FaviconCapture.test.ts` 7/7.
- Third-party license manifest for the mobile bundle: byte-identical output from the old and new generator.
- Playwright boards (94 tests across the three files): 70 pass, 24 fail; the 24 failures are the same set as
  the original `boards.spec.ts` on the baseline.
- NOT RUN: browser-project vitest suites (`*.browser.test.tsx`), cargo (no Rust changed; macmini disk rule),
  mobile simulator (no apps/mobile change).

## Open Gaps
- 24 board e2e tests and 1 web unit test already fail on the baseline; they belong to other lanes.
- Remaining files over 1000 lines: `apps/desktop/src/main.ts`, `apps/web/src/paper/parts.tsx`,
  `GeneralSettingsScreen.tsx`, `RightPanelTabs.tsx`.

