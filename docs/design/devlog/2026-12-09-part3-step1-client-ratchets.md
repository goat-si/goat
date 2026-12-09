# 2026-12-09 Part 3 step 1-2: host-client-lines ratchet, @goat2/client purity guard, shared interest fold

## Goal

Start the Part 3 strangler migration: a platform-neutral `@goat2/client` package, a ceiling on the web host client so
it only shrinks, and the machine-interest pilot shared by the Web/Desktop UI and the phone with no behaviour change.

## Baseline

`origin/goat2` at `fb44541de7`. Read at that commit:

- `packages/goat2-client` (`@goat2/client`) exists since the pilot #4274 (devlog `2026-12-07-goat2-client-pilot.md`):
  dependency `@goat2/contracts-rs` only, `typecheck`/`test` scripts, tests run by `v1-packages.yml` and the
  lane-merge mobile gate. `MachineInterestCoordinator` lives in `src/machineInterest.ts`; the web
  (`apps/web/src/host/client/state.ts`, per-elevation) and `packages/v1/client-runtime/src/goat2/fleetInterest.ts`
  (per-connection) both build it from the package.
- Nothing checked that the package stays free of DOM/React/Electron/React Native imports: `scripts/check-layers.py`
  checks Cargo crates only; `tsconfig.json` (`lib: ["ESNext"], types: []`) blocks DOM globals but not imports.
- `apps/web/src/host/client.ts` is a 79-line facade over `apps/web/src/host/client/`; the two hold 6008 production
  lines (19 files, tests and test helpers excluded). No ratchet capped them.
- `apps/mobile/src/connection/mobile-socket-governor.ts` re-derived the interest level by hand in two places when a
  machine loses focus (`visible` while listed, else `summary`), the same fold the coordinator applies to its holds.

## Change

- `scripts/lib/ratchet-client-core.ts` (wired into `scripts/lib/ratchets.ts`, ceilings in `scripts/ratchets.json`):
  - `host-client-lines` (max 6008): production lines of `apps/web/src/host/client.ts` and `apps/web/src/host/client/**`.
  - `goat2-client-impure-imports` (max 0): any import in `packages/goat2-client/src` other than relative files and
    `@goat2/contracts-rs` (tests may also use `vitest` and `node:`), any runtime/peer/optional dependency other
    than `@goat2/contracts-rs`, a DOM `lib` or a non-empty `types` in its tsconfig.
- `@goat2/client` exports `foldMachineInterest(levels, { hidden })` (focus > visible > summary; hidden is summary).
  The coordinator's effective level and the mobile governor's demotion both use it; outputs are unchanged.
- `apps/web/src/lib/ratchets.test.ts` lists the two new ids in its full ratchet record.

## Verification

- Failing first: `node --test scripts/lib/ratchet-client-core.test.ts` failed (module missing) and
  `vitest run src/machineInterest.fold.test.ts` failed 3/3 (no export) before the implementation.
- `node --test scripts/lib/ratchet-client-core.test.ts`: 4 passed.
- `pnpm check:ratchets`: exit 0; `host-client-lines 6008 / 6008`, `goat2-client-impure-imports 0 / 0`.
- `pnpm --filter @goat2/client test`: 32 files, 222 tests passed; `pnpm --filter @goat2/client typecheck`: exit 0.
- `pnpm --filter @goat2/web typecheck`, `pnpm --filter @goat/client-runtime typecheck`,
  `pnpm --filter @goat/mobile typecheck`: exit 0.
- apps/web vitest (`--maxWorkers=2`) `src/host/machineInterest.test.tsx`, `src/lib/ratchets.test.ts`,
  `src/settings/MachinesSettingsPage.test.tsx`: 3 files, 33 tests passed.
- client-runtime `vp test run src/goat2/fleetInterest.test.ts`: 9 passed.
- apps/mobile `vp test run --project unit --project react` over `src/connection` and the machine-interest feature
  tests: 29 files, 261 passed, 1 skipped (pre-existing skip).

NOT RUN: full `pnpm -r test`, Playwright/e2e and the mobile simulator (no runtime or UI change; the governor emits
the same levels, pinned by `mobile-socket-governor.test.ts`).

## Review

Read-only review (codex `xai/grok-4.7`) at `0a0df87597`: APPROVE, no P0/P1; interest levels and frame order match
`origin/goat2`. Its P2/P3 were fixed before the PR opened: the import scan uses TypeScript's `preProcessFile` (strings
and comments that look like imports, `//` earlier on a line, dynamic imports with options or a template literal); an
unset tsconfig `lib` is a finding; `.spec` files and a `testing/` folder do not count toward `host-client-lines`;
tests may import `vitest/*`. `node --test scripts/lib/ratchet-client-core.test.ts`: 4 passed; `pnpm check:ratchets`:
exit 0.
