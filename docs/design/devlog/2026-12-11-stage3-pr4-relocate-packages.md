# Stage 3 PR-4 (V2b): relocate packages/v1/* to packages/* as @goat2/* (2026-12-11)

Branch `goat2_stage3-pr4-relocate-packages`, base `origin/goat2` `fd0b3152d8` (Stage 3 PR-1 #5218, PR-2 #5224 and
PR-3 #5225 landed). Rebased before the PR opened onto `d476065719` (#5226-#5228: desktop, crates and docs only, no
`apps/web`, `packages` or `scripts` change); parity, discipline, check-v1-graph and ratchets rerun green on the rebased head.

## Goal

The four lifted GOAT 1 client packages leave `packages/v1/` and become ordinary workspace packages, with zero behavior
change: same web bundle, same mobile module graph, same ratchet counts.

| before | after |
|---|---|
| `packages/v1/contracts` (`@goat/contracts`) | `packages/contracts` (`@goat2/contracts`), replacing the older 13-file `@goat2/contracts` subset |
| `packages/v1/shared` (`@goat/shared`) | `packages/shared` (`@goat2/shared`) |
| `packages/v1/client-runtime` (`@goat/client-runtime`) | `packages/client-runtime` (`@goat2/client-runtime`) |
| `packages/v1/pen-protocol` (`@goat/pen-protocol`) | `packages/pen-protocol` (`@goat2/pen-protocol`) |
| `packages/v1/LICENSE` | a copy in each of the four packages |
| `packages/v1/vite.config.ts` | `packages/vite.packages.config.ts` |
| `.github/workflows/v1-packages.yml` | `.github/workflows/client-packages.yml` |

Out of scope (PR-5): `workspace-bridges.json`, `device/*`, `themeCssSanitizer`. No `.rs` file changes.

## Audit (observed at `fd0b3152d8`)

- The old `packages/contracts` subset had one importer, `packages/runtime-stamp/src/index.ts` (8 names, all exported
  by the v1 contracts index); `apps/web/package.json` listed it without importing it. The v1 package replaces it.
- `@goat/<pkg>/...` quoted strings are not all import specifiers: 49 Effect service tag ids inside the packages (for
  example `"@goat/contracts/relay/RelayEnvironmentPrincipal"`, `"@goat/client-runtime/connection/driver/ConnectionDriver"`)
  are runtime identity strings and appear in the built bundle. They keep their `@goat/` text.
- `apps/web/vite-plugin-v1.ts`, `apps/web/scripts/tsc-v1.mjs` and `apps/web/scripts/check-v1-graph.mjs` derived the
  lifted package roots with `^packages/v1/[^/]+/`; `scripts/lib/unwired-seams.ts`, `scripts/lib/ratchet-source.ts` and
  `scripts/lib/web-i18n-hardcoded.ts` scoped by `packages/v1/`. Each would have silently changed behavior after the move.
- No Rust `include_str!`/`include_bytes!` or Go code reads these packages (only provenance comments), so the move
  cannot change a Rust or Go build. Rust doc comments and the generated `packages/contracts-rs` schema text that name
  `packages/v1/...` stay as they are (regenerating them would touch Rust).

## Changes

- `git mv` of the four packages and the shared test config; `packages/v1/` removed.
- Codemod over `apps/`, `packages/`, `scripts/` and root docs: a quoted `@goat/<pkg>` string is renamed when it is
  a specifier (bare name, an `exports` subpath of that package, a `/*` path pattern, or anywhere outside the
  packages' own `src/`); the Effect tag ids above are kept. Unquoted mentions in comments follow, except GOAT 1
  provenance notes (`apps/desktop/src/preview/*`, two `goat2-client` "v1's ..." notes). `packages/v1/<pkg>` paths
  become `packages/<pkg>`. `@goat/mobile-*` is untouched. A normalizing diff (map `@goat2?/<pkg>` to one form and
  `packages/(v1/)?<pkg>` to one form, then compare with `origin/goat2`) showed every codemodded file a pure rename.
- Resolver roots: the three web scripts use the explicit roots `packages/(contracts|shared|client-runtime|pen-protocol)/`;
  `unwired-seams.ts` excludes the four packages except `packages/client-runtime/src/goat2/` (as it did under
  `packages/v1`); `ratchet-source.ts` and `web-i18n-hardcoded.ts` exclude the four packages.
- `v1-seam-pkg-v1-imports` matches `@goat2/(shared|client-runtime)`; ceiling unchanged (201).
- `apps/web/src/v1/aliases.json` re-sorted (it was key-sorted on `origin/goat2`); `tsconfig.v1.paths.json` regenerated
  with `expectedPathsJson`.
- `pnpm-workspace.yaml` drops `packages/v1/*`; `pnpm install` updated the lockfile: importer paths and names, plus
  pnpm re-resolving the vite-plus/vitest 5.0.5 peer variants used only by the four packages' own test runs.
- CI and gates: `client-packages.yml` (four path filters, four `--filter`s), `ci.yml` `rust_free_re`,
  `scripts/ci-select-rust-crates.py` (+ test cases for the four roots), `scripts/lane-merge.sh` (`RUST_FREE`, mobile
  and v1-graph gates).
- Lifted-file pins: `rowsFilter.test.ts`, `timelineWorkEntryRowAdaptation.test.ts` and `outputPanels.test.ts` hash
  lifted files against GOAT 1's bytes after undoing their recorded adaptations; the `@goat2/<pkg>` specifier rename is
  undone the same way before hashing, so the GOAT 1 hashes stay unchanged. `apps/web/src/lib/ratchets.test.ts` now
  expects the four lifted packages outside the code budget (the old GOAT 2 `packages/contracts` was inside it).
- `packages/pen-protocol/src/client/noise.test.ts` reads `pen/protocol/vectors/session.json` one level up less.
- `check-discipline.ts` diffs with `--no-renames`, so the moved tests' 53 existing fixed sleeps and one
  `@ts-expect-error` counted as added lines: each got a `discipline-allow` line naming the move.
- Docs: `NOTICE`, `CREDITS.md`, `README.md`, `CONTRIBUTING.md`, `AGENTS.md` (CI policy line),
  `docs/structure/00_map.md`, `docs/structure/40_deps.md`, `.agents/skills/goat2/references/v1-lift.md`, `docs/PROVENANCE.md`
  (82 GOAT 2 paths and the layout sentence; mentions of deleted v1 packages stay).

## Verification (observed on this branch, macOS lane machine)

- Web bundle: `vite build` through Vite's API with the repo config plus a plugin listing every module id, output in
  the lane scratch folder. Two baseline builds of `fd0b3152d8` were identical. After the change: 8511 module ids, the
  same set as the baseline after mapping `packages/v1/` to `packages/` (0 only-before, 0 only-after, 0 ids left under
  `packages/v1/`); 968 output files, every SHA-256 identical.
- `node apps/web/scripts/check-v1-graph.mjs`: 3547 files, 23186 imports, 0 problems.
  `node --test apps/web/scripts/check-v1-graph.test.mjs`: 45 pass, 0 fail.
- `pnpm -r typecheck` (includes `tsc-v1.mjs tsconfig.v1.json` and `runtime-stamp` against the new contracts): exit 0.
- `pnpm check:ratchets`: exit 0; the 44-row table is identical to `origin/goat2`'s (run on an export of
  `fd0b3152d8`). `v1-seam-pkg-v1-imports`: origin's function on origin's files and the new one on this branch give the
  same 103 findings (file, specifiers, line).
- `pnpm check:i18n`: 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `pnpm check:parity`: one paired-diff finding, `asset-url-resolution`, because the relocated
  `packages/client-runtime/src/state/assets.ts` reads as changed; waived in the commit message
  (`Parity-Waiver: asset-url-resolution: ...`), the file is a pure rename.
- Package tests: contracts 150 files / 1087 tests, shared 113 / 1745, client-runtime 441 / 4860, pen-protocol 17 / 465,
  usage-model 7 / 53, all pass. `python3 scripts/ci-select-rust-crates.test.py`: 14 tests OK.
- `apps/mobile` full unit suite (`--maxWorkers=6`): 955 files pass; `hermesRuntimeSafety.test.ts` hit its 120 s
  timeout under that load. Rerun alone with `startupModuleGraph.test.ts` and `src/lib/coreParity.test.ts`: 3 files,
  29 tests pass in 33 s.
- `apps/web`: the full unit run was stopped on the coordinator's request (16 GB machine under memory pressure).
  Before it stopped, 25 files had failed. Rerun with one worker: `rowsFilter`, `timelineWorkEntryRowAdaptation` and
  `ratchets.test.ts` failed for real, and a search for other lifted-file pins found `outputPanels`; all four fixed
  (with `minimapLift` and `buttonAdaptation`: 6 files / 19 tests pass). The other 22 pass (12 files / 160 tests,
  10 files / 71 tests). The 8 changed web tests that read repo files: 8 files / 89 tests pass.
- `node --test` on the changed script tests (ratchet-client-core, ratchet-part-hot-w4, unwired-seams,
  web-i18n-hardcoded, check-discipline): 41 pass. `bash -n scripts/lane-merge.sh`: ok; `scripts/test-lane-merge.sh`: all passed.
- Independent review (Codex gpt-6.1-terra, high) of `fcf0e40d7a`: PASS, no P0/P1; its P2 (current paths in
  `docs/PROVENANCE.md`) fixed.

NOT RUN: Rust builds and tests (no `.rs` change; this machine is TS-only). Mobile simulator boot and screenshot (this machine has no `GOAT Dev iPhone` and is memory-bound;
`apps/mobile/src` production files change only import specifiers, and `startupModuleGraph.test.ts` plus
`hermesRuntimeSafety.test.ts` resolve the shipped graph through the renamed packages). Metro export of the iOS bundle.
Playwright e2e. The full `apps/web` Vitest suite (coordinator: run on lidge and in CI before merge).
