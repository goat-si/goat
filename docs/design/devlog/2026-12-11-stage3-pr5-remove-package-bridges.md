# Stage 3 PR-5 (V2c): remove the package bridges and delete workspace-bridges.json (2026-12-11)

Branch `goat2_stage3-pr5-remove-package-bridges`. Built on the PR-4 head `856749a3d4` (PR #5231), then moved onto
`origin/goat2` `25770db051` after #5231 landed as `761421baaa` (clean transplant, no conflicts).

## Goal

The four GOAT 1 workspace packages (`packages/{contracts,shared,client-runtime,pen-protocol}`) become ordinary workspace code
for the web: no module of theirs is swapped for a web seam module, their npm imports resolve from their own package, and
`apps/web/src/v1/workspace-bridges.json` is gone. The web bundle keeps the same code.

## Audit (observed at 856749a3d4)

The bridge file listed 19 package modules, but a bridge only acts on a relative import from inside a package (bare
specifiers from v1 files already reach the seam through `aliases.json`). Instrumenting the resolvers showed what
really fired:

| redirect | where it fired | importers |
|---|---|---|
| `state/projects.ts` -> seam | vite + tsc | `operations/projects.ts`, `state/projectGrouping.ts` |
| `shared/themePalettes.ts` -> seam | vite + tsc | `shared/htmlRender.ts`, `shared/themeCssSanitizer.ts` |
| `device/stream.ts` -> seam | tsc only (type imports) | 7 `device/*` files |
| `connection/presentation.ts` -> seam | tsc only | `operations/projects.ts` |
| alias `@goat2/shared/goatMcpToolPresentation` -> seam | vite + tsc | 3 `work-log/*` files (the alias map also applied to package importers) |
| npm resolved from `apps/web` | vite | `@noble/hashes` from `shared/pullRequestAnchor.ts` (2.4.0 instead of shared's 1.8.0) |

The other 15 bridge entries never fired; the other 131 alias lookups from package files gave the file Node gives.

## Changes

- Device: the 14 web-only `device/*` modules (`androidFoldScene`, `deviceFraming`, `deviceMotion`, `deviceViewSnap`, `duoScene`, `duoSnap`, `duoViewer`, `model`, `modelScene`, `phoneInteraction`, `phoneScene`, `renderScheduler`, `screenshot`, `shapeProfile`) and their 16 tests moved to
  `apps/web/src/v1/seam/packages/client-runtime/src/device/`, beside the seam `stream.ts`; their `./stream.ts` imports now name it
  directly. `stream.ts` (the phone's WebView), `duoControl`, `homeButton`, `hubAccess`, `frame` stay in the package; `homeButton`
  is generic over the caller's button union (the web adds `controlCenter`), so it no longer imports `stream.ts`. The five
  package exports for the moved modules and the unused `three`/`@types/three` dependencies left `@goat2/client-runtime`.
- Theme CSS: `themeCssSanitizer.ts` (+ test) and the `themeCssErrors.ts` only it used moved to
  `apps/web/src/v1/seam/packages/shared/src/`, beside the seam `themePalettes.ts`; their exports left `@goat2/shared`.
  `apps/web` gained `@types/css-tree`.
- Projects: the path helpers of `state/projects.ts` (lines 1-207, equal to the seam's except the `@goat2/client/path`
  import, which `@goat2/shared/path` only re-exports) became `state/projectPaths.ts`; `projects.ts` re-exports it with the
  command and atom modules. `operations/projects.ts` and `projectGrouping.ts` import `projectPaths.ts`; the alias
  `@goat2/client-runtime/state/projects` names it; the seam copy is deleted. `operations/projects.ts` takes
  `EnvironmentConnectionPhase` from `@goat2/client/connection-phase`, where `presentation.ts` re-exported it from.
- htmlRender: the default Visualize palettes are a parameter (`HtmlRenderDefaultPalettes`): `GOAT_VIZ_BOOTSTRAP_HTML`
  became `goatVizBootstrapHtml(palettes)` and `buildLiveVisualShellHtml(theme, palettes)`. No production code calls either
  (the web has its own shell in `seam/components/chat/liveVisualShell.ts`, the phone uses neither); the tests pass their
  client's palettes. `@goat2/shared` no longer imports `themePalettes` for it.
- goatMcpToolPresentation: the GOAT 1 table moved to `goatMcpToolPresentationBase.ts`; the seam's Universal Code Mode layer
  (`goat_run`, `goat_code_run`, `code.run`) is now `@goat2/shared/goatMcpToolPresentation` itself, so the web and the phone
  read one module. `toolOutput.ts`, `turnThreadTargets.ts`, `orchestrationV2PendingBackgroundWork.ts` and the lifecycle
  table import the base module, as they read the GOAT 1 module before. The seam test moved to
  `packages/shared/src/goatMcpToolPresentation.codeMode.test.ts`.
- Noble: `@goat2/shared` pins `@noble/hashes` 2.4.0 (the web's); `telemetryId.ts` and `dpop.ts` import
  `@noble/hashes/sha2.js` (2.x exports no `./sha2`). `pen-protocol` keeps the catalog's 1.8.0. `pnpm install` also
  dropped the stale `@vitest/ui@5.0.5` peer variant of the `packages/contracts` importer.
- Plumbing: `workspace-bridges.json` deleted; `vite-plugin-v1.ts` handles importers under `src/v1` only (no package
  roots, no npm-from-web, no bridges); `tsc-v1.mjs` is plain `tsc --noEmit`; `check-v1-graph.mjs` checks every package source
  file with Node's rules, refuses a returning `workspace-bridges.json`, and adds Rule 7 (hidden bridge): a package file that
  imports a specifier the alias map answers must get the file Node gives (tsc applies the paths to package files, Vite does not);
  package test support (`testing/`, `*.bench.ts`) is exempt, and in exchange no v1 source and no shipped package source
  may import it (web and package tests may). Rule 7 would have flagged the old `goatMcpToolPresentation` alias.
- Ratchets: the 16 moved GOAT 1 modules join `MIGRATED_LIFT_SEAM_FILES` (`scripts/lib/ratchet-source.ts`), keeping the
  code-budget exemption they had inside the package; no ceiling changed.
- Hygiene: `scripts/__pycache__/ci-select-rust-crates.cpython-312.pyc` (committed by #5231) removed; `.gitignore` ignores
  `__pycache__/`.
- Docs: `docs/PROVENANCE.md` (check description, `themeCssErrors` row) and the seam headers that named the bridge file.

## Verification (lidge, Linux)

- Web bundle, `vite build` through Vite's API with the repo config plus a plugin recording module ids (main and worker
  graphs), on `25770db051` and on this branch. Two baseline builds of `856749a3d4` were byte-identical.
  - Module ids: 8518 both; after mapping the 19 moved paths, 0 only-before, 0 only-after.
  - Emitted files: 968 both. Raw SHA-256: 263 paths differ, because chunk file names embed hashes and Rolldown derives a chunk's
    name and its minted cross-chunk export names from module paths. With every emitted file name replaced by a placeholder, 54
    files still differ, by those minted names.
  - Unminified builds of both, split per module at Rolldown's `// <path>` markers, paths mapped, minted import/export names
    dropped: 5933 modules, 5930 identical; chunk preambles identical; the 683 cross-chunk export sets identical; the 275 non-JS
    files identical. The three differences: `renderScheduler.ts`/`deviceViewSnap.ts` (the three.js chunk's export block now
    follows `renderScheduler`, the chunk's new last module, which also renames the chunk `deviceViewSnap-*.js` ->
    `renderScheduler-*.js`), and `htmlRender.ts`, which no longer builds the unused default theme CSS at load (intended:
    `rootRule` and the two `htmlRenderTheme(...)` calls are gone, nothing else).
- `node apps/web/scripts/check-v1-graph.mjs`: 3566 files, 23268 imports, 0 problems. `node --test apps/web/scripts/check-v1-graph.test.mjs`:
  49 pass, 0 fail (bridge cases replaced by the retired-file case, two Rule 7 cases, three test-support reachability cases
  and a reached-package dependency case).
- `pnpm -r typecheck` (with `tsc-v1.mjs tsconfig.v1.json`): exit 0. `pnpm check:ratchets`: exit 0
  (`ts-orphan-exports-and-stubs` 260/260; `v1-seam-pkg-v1-imports` 104/201, +1 for `screenshot.ts`'s `@goat2/shared/png`).
  `pnpm check:parity`: 0 findings. `pnpm check:i18n`: 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Package tests: shared 113 files / 1740 tests, contracts 150 / 1087, client-runtime 425 / 4817 (16 device test files moved to
  the web), pen-protocol 17 / 465: all pass.
- `apps/web` unit suite (`unit` + `unit-compiled`): 1064 files, 7387 passed, 1 skipped.
- `apps/mobile` unit suite (`--maxWorkers=6`, run beside the web suite): 955 of 956 files pass; one timing failure in
  `SettingsMemoryRouteScreen.goat2.test.tsx` ("drops a queued restore when a different device reconnects", a polled
  background restore). Rerun alone three times: 16 / 16 each time.
- Independent review (Codex gpt-6.1-terra, high) of `6bb822ae4c`: PASS, no P0/P1. Its P2 (the test-support exemption
  rested on path alone) is fixed here: the reachability guard and its three cases above.

NOT RUN: Rust and Go builds (no `crates/` or `pen/` change). Mobile simulator boot and screenshot (lidge has no iOS
Simulator; mobile production files are unchanged, the phone reaches the change through `@goat2/shared/goatMcpToolPresentation`,
the noble 2.4.0 pin and `state/projects.ts`, covered by the mobile unit suite). Metro export of the iOS bundle. Playwright e2e
and the web browser Vitest project.

