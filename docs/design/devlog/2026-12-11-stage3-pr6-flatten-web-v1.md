# Stage 3 PR-6 (V3): flatten the web lift into apps/web/src and retire vite-plugin-v1 (2026-12-11)

Branch `goat2_stage3-pr6-flatten-web-v1`, built on `origin/goat2` `5875445e10` (#5238 on top of #5216) and moved onto
`98813a4625` before the PR opened (the five commits between touch no `apps/web` file; clean rebase). Measurements below are
against `5875445e10`.

## Goal

The lifted GOAT 1 web tree stops being a folder of its own: every file of the lift folder (lifted GOAT 1 files and the GOAT 2
seam around them) lives in `apps/web/src` beside GOAT 2's own, imports name their files (relative or `~/` = `apps/web/src`),
one `tsconfig.json` checks everything, and the alias plugin, alias maps, v1 tsconfigs and the v1 graph check are gone. The web
bundle keeps the same modules and byte-identical CSS.

## Codemod (deterministic)

Old resolution rules (the plugin's alias maps, `~/` = the lift folder, the narrow `@v1/*` entries, bridges, the Vitest ghostty
alias) resolved each of the 26.8k specifiers in apps/web (imports, re-exports, import types, `vi.mock` family, `import()`,
`declare module`, CSS `@import`/`url()`, `new URL(.., import.meta.url)`, `import.meta.glob`) to a file; the file went through the move
map and the specifier was rewritten (`~/` kept, alias keys -> `~/...` in src or the package export, relative ones recomputed,
extension added only where an extensionless form would resolve elsewhere). A separate verifier re-resolved every specifier
with the new rules only: 0 mismatches.

| old | new | files |
|---|---|---|
| 211 one-line bridges (`export * from "./seam/<same>"`) | deleted | 211 |
| lift folder `<p>` (lifted GOAT 1) | `src/<p>` | 806 |
| `seam/goat2/<p>`, `seam/<p>` | `src/<p>` | 1482 |
| `seam/packages/<pkg>/src/<p>` | `src/runtime-overrides/<pkg>/<p>` | 86 |
| `seam/base-ui/*` / `seam/npm/*` | `src/popup/base-ui/*` / `src/npm-shims/*` | 23 / 2 (a third shim deleted, below) |

Collisions and exceptions: the seam `diffPanelStore.ts` (types) -> `components/chat/diffPanelTypes.ts` beside the lifted
`diffPanelStore.ts`; the lifted `env.ts` -> `electronEnv.ts` (a `src/env.ts` would drop GOAT 2's `src/env.d.ts` from the tsc program,
tsc treats it as that file's output); the forwarders `seam/i18n/index.ts` and `seam/goat2/motion/index.ts` and the
byte-identical `i18n/GENERALTRANSLATION-ICU-NOTICES` copy deleted (importers name `src/i18n/index.ts` / `src/motion/index.ts`); GOAT 1's
JSON catalogs -> `src/i18n/lifted-translations/` (in `src/i18n/translations` the GOAT 2 layout tool would merge and delete a
`<locale>.json`); `seam/v1-entry.css` -> `lift-entry.css`; the lift's LICENSE -> `src/LICENSE`; the 55 test imports of the
`vite-plus/test` shim import `vitest` (Vitest hoists `vi.mock` only for that name) and the shim is gone;
`@goat2/client-runtime/state/projects` (the alias answered `projectPaths.ts`) is the new export `./state/project-paths`;
`apps/web` depends on `@goat2/client-runtime` and `@goat2/shared` (their alias keys are now package imports). Path strings the
codemod could not see were swept the same way: tests reading files by relative path, glob keys, `.vitest/` screenshot paths,
a dev-server URL, `"v1/..."` source paths in GOAT 2 tests; `pdfEngine.ts` is GOAT 1's text again (its adaptation existed for
the extra folder level).

## Config and gates

- Deleted: `vite-plugin-v1.ts`, `tsconfig.v1.json`, `tsconfig.v1-all.json`, `tsconfig.v1.paths.json`, `scripts/tsc-v1.mjs`,
  `scripts/check-v1-graph.mjs` (+test), the two alias maps, `typecheck:v1-all`.
- `vite-resolve.ts` (global `~/` alias, the pre-bundled list the plugin carried) used by `vite.config.ts` and `vitest.config.ts`
  (browser globs are `src/**` now: the same 169 + 10 files); `tsconfig.json` has only `~/*` paths, no exclude, and
  `rewriteRelativeImportExtensions: false` (noEmit; the option refuses `~/x.ts`); `typecheck` runs tsc with a 6 GB heap (4.4 GB
  default ran out).
- `v1-lift-manifest.json` (806 lifted, 1593 seam, 11 css): `postcss.config.js` sets Tailwind `source(none)` and one `@source` per
  manifest file (Vite inlines `@import "tailwindcss"` before user plugins, so `source(none)` goes on `@tailwind utilities`) and
  scopes exactly the 11 stylesheets to [data-v1]; `scripts/lib/web-lift-manifest.ts` gives the ratchets the lifted and seam
  sets (code budget, raw-engine-cwd, hardcoded-i18n, gt text, v1-seam-pkg-v1-imports). `web-v1-inward-imports` and
  `web-v1-lift-outward-imports` retired. No ceiling raised.
- `apps/web/scripts/check-web-flat.mjs` (+test): no lift folder, `@v1/` import, old path or retired v1 config comes back; the
  manifest names real files once. Replaces the v1 graph check in CI Repo Hygiene, the release gate (`web-flat-check`) and
  `lane-merge.sh` (+harness).
- `scripts/check-discipline.ts` diffs with rename detection (its rule: only added lines; `--no-renames` reported 234 moved lines);
  `check-surface-parity.ts` lifts `diff.renameLimit` for its `-M` and measures a renamed file's removed lines at the old path;
  the i18n key check follows `~/` imports and no longer takes a bare `i18n` folder import for the runtime (`src/i18n.tsx` wins).
  Each change has a test that fails on the old behavior.

## Typecheck of the whole tree

`tsc -p apps/web` now checks the former v1 tree (before: 1162 errors in `typecheck:v1-all`, never a gate). Production: `surfaces.ts`
re-exports the facade types (`export type *`), one facade annotation, a cast at the storage-cleanup wire/v1 boundary
(`AppRoot.tsx`), CDP types for the perf probes. Tests: about 860 errors fixed type-only by five Codex gpt-6.1-terra xhigh workers
and the lead; each file's type-stripped JS was compared with the base (identical), except these deliberate edits:
`stamp={undefined}` (3 details browser tests), `onOpenChange` for a stale `setOpen` prop (`RightPanelSweep.i18n.test.tsx`),
`children={undefined}` (6 renders in `turnDiffSummaries.test.tsx`), an `onOpenThread` undefined cast (`outboxTimeline.test.tsx`); the
`changedFileKind` type test compares a readonly view (its `toEqualTypeOf` never held: the contract struct is readonly);
`src/test/jsdom.d.ts` declares the jsdom API one test uses. The `*.types.ts` facades stay as `surfaces.ts`'s typed contract:
without them tsc reports 139 errors (64 callback parameters typed only by the facade, 31 facade-only types GOAT 2 imports).

## Verification (lidge, Linux, head of this branch)

- Bundle, `vite build` through Vite's API with a probe plugin, against `origin/goat2` (two baseline builds identical):
  module ids main 6877 -> 6715, worker 526 -> 526; after the move map, 0 only-before and 0 only-after; the 162 dropped ids are
  bridges and the two forwarders. All 11 CSS assets byte-identical (sha256 and size, names unchanged) and every non-JS asset
  identical. 558 of 559 chunks have identical module sets; the dropped `device-*.js` held only the bridge `state/device.ts`.
  Unminified, split per module: 5872 regions each side, 5830 identical, 30 identical after normalising chunk file names and
  minted import names; the 12 others differ by chunk hashes and `__vite__mapDeps` indices (the dropped chunk), the
  `import.meta.glob` keys of `pdfEngine.ts` and `initializeI18n.ts` (paths), interop lines moving between two adjacent modules
  (same lines), comments, and one demo-data string (`demoPullRequests.ts` names the moved test file).
- `pnpm -r typecheck` exit 0 (16 projects). `apps/web` Vitest: unit + unit-compiled 1076 files, 7425 passed, 1 skipped; browser
  169 files, 872 passed (Chromium headless shell 1255); perf 4 files, 6 passed; browser-perf 9 files passed and 1 skipped by its own condition, 28 tests passed, 2 skipped. The unit, unit-compiled and perf
  projects select the same test files as on `origin/goat2` (through the move map; 1024 / 52 / 4).
- Packages: contracts 150 files / 1087 tests, shared 113 / 1740, client-runtime 425 / 4818, pen-protocol 17 / 465.
- `pnpm check:ratchets` exit 0 (no ceiling raised; v1-seam-pkg-v1-imports 79 / 201); `pnpm check:parity` 0 findings;
  `pnpm check:i18n` 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings; `check-web-flat` clean (5/5 tests);
  `scripts/test-lane-merge.sh` all passed.
- `rg 'src/v1|@v1/'` outside devlogs and `docs/lanes` (lane briefs, kept as history): only names that merely contain the text,
  `packages/usage-model/src/v1Bridge.ts` (its package export and one test), a `t3-context://user@v1/...` fixture URI in
  `packages/shared`, and the history row of the retired `apps/forge-helper/src/v1Aliases.ts` in `docs/PROVENANCE.md`.
- Independent review: Codex gpt-6.1-terra (high), round 1 PASS, no P0/P1. Its P2 on the i18n key check missing `~/` imports is
  fixed here; its other P2 stands: a new file that uses v1 Tailwind classes must be added to the manifest
  (postcss scans only the manifest; `check-web-flat` cannot tell which new files need it).

NOT RUN: Playwright e2e specs (their edits are path strings only), Rust and Go builds (no `crates/` or `pen/` change), mobile
Simulator boot (lidge has no iOS Simulator; the five `apps/mobile/src` production edits are comments), the Windows cross-check.
