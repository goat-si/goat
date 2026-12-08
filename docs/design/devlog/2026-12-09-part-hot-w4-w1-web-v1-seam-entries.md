# PART HOT W4 lane W1: narrow `@v1/*` seam entries for apps/web

## Goal
Give GOAT 2 code under `apps/web/src` typed narrow entries into the lifted v1 tree, so lanes W2-W6 of
[PART_HOT_W4.md](../../lanes/PART_HOT_W4.md) §6 can replace their `src/v1` path imports by changing call sites only.
W1 adds the entries and wires them; it migrates no call site and changes no behavior or UI.

## Baseline & Audit Evidence
- Base `origin/goat2` `f253429055` (2026-12-09). Observed: `python3 docs/lanes/PART_HOT_W4_measure.py seam` lists the
  inward imports §6 names; the 12 solar call sites import 16 icons from `v1/components/solar/index.tsx`; `ui-state/uiState.ts`
  imports three functions and two types from `v1/seam/goat2/sidebar/railPrefs.ts`; the W4 helper call sites use
  `observeResize`, `observeVisibleAnimation`, `dispatchPreviewAction` and (in a test) `isBrowserSurfaceFocused`.
- Inferred from code: `@v1/hint-tooltip` is the model. `apps/web/tsconfig.json` maps it to a declarations-only
  `hintTooltip.types.ts`; `vite-plugin-v1.ts` and the generated `tsconfig.v1.paths.json` map it to `HintTooltip.tsx`,
  which is typed `typeof Api.X`, so the v1 typecheck holds the implementation to the declarations.
- Inferred from code: `ts-orphan-exports-and-stubs` (`scripts/lib/unwired-seams.ts`) flags an exported declaration only
  when no other consumer file mentions its name; every name the entries export is already mentioned by v1 and GOAT 2 files.

## Decisions
- One pair of files per entry under `apps/web/src/v1/seam/goat2/`: `solarEntry.types.ts` + `solarEntry.ts`,
  `railPrefsEntry.types.ts` + `railPrefsEntry.ts`, `uiHelpersEntry.types.ts` + `uiHelpersEntry.ts`. The `Entry` suffix
  keeps them apart from `sidebar/railPrefs.ts` and the lifted `components/solar` barrel.
- `@v1/solar` declares the 16 icons GOAT 2 imports today, not all 217: one more icon is one line in each file.
- `@v1/rail-prefs` also exports `GOAT2_RAIL_DESTINATIONS` with an exact tuple type, so the v1 typecheck fails when the
  seam adds or drops a destination the declarations do not list.
- `vite-plugin-v1.ts` resolves all four narrow entries from one `V1_NARROW_ENTRIES` map (a `Map`, so no prototype keys).
- `tsconfig.v1.json` lists the three implementations: until W2-W6 import them nothing else reaches them in the v1 check.
- `tsconfig.v1.paths.json` is regenerated with `scripts/v1-lift.py`'s own `tsconfigs()` (the full script needs a GOAT 1
  checkout); before the change it reproduced the committed file byte for byte.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w4_w1_web_v1_seam_entries` | PART_HOT W4 lane W1 | entries + wiring + resolution test | code tip `f84d0c7c2c` (2026-12-09), reviewed PASS |

## Verification Proofs
Observed on the branch tip:
- `pnpm --filter @goat2/web typecheck` (tsc on `tsconfig.json`, then `tsconfig.v1.json`) -> exit 0.
- `pnpm -r --if-present typecheck` -> exit 0.
- GOAT 2 side: a temporary `apps/web/src` file importing every declared name through the three aliases, with an
  `@ts-expect-error` on an unknown rail destination, passed `tsc -p tsconfig.json` (exit 0) and was removed.
- Drift guard: dropping `"artifacts"` from the declared tuple made `tsconfig.v1.json` fail with TS2322 at
  `railPrefsEntry.ts:7`; restored.
- `vitest run --project unit src/v1/seam/goat2/narrowEntries.test.ts src/ui-state/shortcuts.previewFind.test.ts
  src/ui-state/uiState.test.ts` -> 3 files, 8 tests passed. The new test calls the plugin's `resolveId` for an importer
  outside `src/v1` (failed with `null` when `@v1/solar` was dropped from `V1_NARROW_ENTRIES`; restored) and checks each
  entry re-exports the very objects of the lifted modules.
- Review (Grok 4.7, read-only) on `0ea3f461e4`: PASS, no P0/P1. Both P2s fixed forward: `observeVisibleAnimation` now
  declares its cleanup return, and the test resolves as a GOAT 2 importer instead of through the in-tree alias map.
- `pnpm check:ratchets` -> exit 0; `ts-orphan-exports-and-stubs` 320 / 320.
- `node scripts/check-discipline.ts` -> 0 findings.

NOT RUN: `python3 scripts/v1-lift.py --check` (needs a GOAT 1 checkout); full web unit and browser suites; `pnpm build`.

## Open Gaps
- W2-W6 move the call sites onto the entries (§6 table); W1 is unwired until W2 lands.
- The lane R ratchets `web-v1-inward-imports` and `web-v1-lift-outward-imports` are not on `origin/goat2` yet.
