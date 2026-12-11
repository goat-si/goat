# Stage 3 PR-2 (V2a): prune 35 orphan v1 modules and the Pen TS conformance code (2026-12-11)

Branch `goat2_stage3-pr2-prune-orphans`, GOAT-managed worktree, started from the Stage 3 PR-1 tip `2528796d46`
(#5218) and rebased onto `origin/goat2` `c216b865b0` after #5218 squash-landed as `17c39ee606`. Parallel to
Stage 3 PR-3 (`tsconfig.v1.json` options parity), which this branch leaves untouched. TS only: no Rust file changes and
no cargo run.

## Goal and limits

Delete the `packages/v1` modules that no product code reaches, with their tests, package exports and the config rows
that named only them, without changing what the web, mobile or desktop apps run. The owner pre-approved deleting the Pen
TS conformance modules: `pen/` (Go) and `crates/goat2-mesh` keep the canonical conformance against
`pen/protocol/vectors`. Kept: every live `packages/v1/pen-protocol/src/client/*` module, its tests and testing
helpers, the test helpers under `packages/v1/*/src/testing` and `packages/v1/vite.config.ts`.

## Audit (observed, on `2528796d46`, re-checked on `c216b865b0`)

A scratch resolver walked every code and CSS file under `apps/`, `packages/`, `scripts/`, `crates/`, `pen/`,
`vendor/` and `.github/` (11,102 files) and resolved each import, re-export, dynamic import, `require`, `vi.mock`
and CSS `@import` through relative paths, the `@goat/*` and `@goat2/client` package exports, `src/v1/aliases.json`
(including the `~` root), `src/v1/seam/npm-aliases.json` and `workspace-bridges.json`.

- No product file imports any of the 35 modules. Importers were only the module's own tests, other modules on the list,
  or tests reaching a module through a web alias:
  `RemoteReportsCard.test.tsx` (`@goat/client-runtime/remote-reports`), `chartJsonAndRuntime.test.tsx` and
  `LiveVisualFrame.p1.test.tsx` (`@goat/shared/vizChartRuntime`). The product files already import
  `@goat2/client/remote-reports` and `@goat2/client/viz-chart-runtime`.
- `device/phoneViewer.ts`: the web answers `@goat/client-runtime/device/phone-viewer` with its own seam file
  (`aliases.json`), which does not import the package file; mobile never imports it; only its own test did.
- `crates/goat2-parity/v1-runner/ParityMcpScenarios.integration.test.ts` imports `@goat/shared/HostProcess` and
  `@goat/shared/shell`, but `run-v1.sh` copies the runner into a GOAT 1 checkout and runs it there, so those resolve to
  GOAT 1's packages. `crates/goat2-host-cua/tests/fixtures/cua/desktop/gen-golden.mjs` only rewrites that text inside a
  GOAT 1 checkout.
- Nine modules were thin re-export shims of `@goat2/client` (Cut 2A/2C/3D/3E). Four of their v1 tests were the only
  direct unit tests of live `@goat2/client` code (`pull-request-checks`, `pull-request-editing`,
  `review-guide-tour`, `viz-chart-runtime`, used by mobile and the web seam), so those tests moved.
- The no-caller seam file is `apps/web/src/v1/seam/goat2/timeline/projectAgents.ts`, a one-line re-export of
  `apps/web/src/agents/rowsFilter.ts` `createAgentRowsFilter`. That function has had no product caller since
  `68b93ab180` ("no agents rowsFilter left on the thread timeline"); the re-export hid it from
  `scripts/audit-unwired-seams.ts`, which flagged it once the seam file went. Neither file is in the web bundle.

## Change

- Deleted: client-runtime `composerModelMentions`, `device/phoneViewer` (+test), `modelSearch`,
  `pullRequestChecks`, `pullRequestEditing`, `remoteReports`, `reviewGuideTour`, `scheduledTaskWorktree`;
  contracts `agentSurface/descriptionBudget` (+test), `agentSurface/signature`; pen-protocol `identity`,
  `login`, `ready`, `service` (+`servicePair.test`), `snapshot`, `vectors`, `loginVectors` with their tests and
  all of `scripts/` (autobahn, bench-noise, hermes-check, noiseBench, vectors); shared `HostProcess`,
  `brandChannels`, `codexAuthHandoff`, `collectStreamText`, `errorGuards`, `gitPatchPath`, `gitWindowsReads`,
  `goatHome`, `macosGit`, `motionTokens`, `providerAuthReturnUrl`, `randomUuid`, `shell` (+11 tests and
  `shellPosixPath.test`), `shellEnvironmentCapture`, `shellPathEntries`, `sourceControl`,
  `speechRecommendation`, `vizChartRuntime`, `windowsExecutableShim`, `windowsTelemetryValueSelection`; web
  `seam/goat2/timeline/projectAgents.ts`, `agents/rowsFilter.ts` and both of its tests.
- Their `package.json` exports (shared 14, client-runtime 7, pen-protocol 5) and the pen-protocol `vectors`,
  `bench:noise`, `hermes-check` scripts. Package dependencies are unchanged (no lockfile change).
- Web config: `npm-aliases.json` and `tsconfig.v1.paths.json` drop `@goat/shared/vizChartRuntime` and
  `@goat/client-runtime/remote-reports`; `workspace-bridges.json` drops the `phoneViewer` bridge.
- `scripts/surface-parity.json` golden rows: the `ts` consumers `identity.test.ts`, `login.test.ts` and
  `servicePair.test.ts` and the `packages/v1/pen-protocol/vectors` copies of `identity`, `login`, `mesh` and
  `token` (now without any consumer; their files are deleted). Go consumers stay.
- `scripts/unwired-seams-baseline.json`: `ts-orphan-exports-and-stubs` 264 -> 260 (`--update-baseline`).
- Moved tests: `pullRequestChecks` and `pullRequestEditing` -> `packages/goat2-client/src/shared/` (fixture types
  derived from the `@goat2/client` signatures, `vitest`); `reviewGuideTour` ->
  `apps/mobile/src/features/pull-requests/guide/` (it needs `@pierre/diffs`); `vizChartRuntime` ->
  `apps/web/src/v1/seam/components/chat/__tests__/` (it needs `node:vm`). Dropped only the cases for the v1-only
  helpers deleted with their module (`canResolvePullRequestThread`, `excerptExpansionOldContents`; the 14,000-byte
  runtime budget is now a test constant).
- `packages/v1/pen-protocol/src/wire.test.ts` keeps `relay.json` checks of the live `wire.ts` (`relayOrigin`,
  `parseAck`, `closePayload`, the challenge message and signature, frames) with `client/bytes.ts` hex helpers; it
  drops only the generator round trip and the node-id derivation that lived in the deleted modules.
- `packages/v1/shared/src/testing/longTempDir.test.ts` skips Windows with `NodeOS.platform()` instead of
  `HostProcess.Platform`.
- Comments and docs naming deleted files: `RemoteReportsCard.tsx`, the seam `phoneViewer.ts` header,
  `agentSurface/types.ts`, `docs/design/os-side-effects.md` (OS-DEVTOOLS row) and `docs/backlog/P2.md` (background
  git item). `scripts/lib/os-side-effect-allowlist.ts` lists no `packages/v1` file on this base, so it needed no change.

## Verification (observed on the rebased head unless noted)

- Web bundle: a scratch `vite build` with a plugin recording `getModuleIds()` and SHA-256 of every output file. On
  `2528796d46`: 8,508 module ids and 968 files, identical across two baseline builds and after the change. On
  `origin/goat2` `c216b865b0` versus this branch: 8,511 module ids and 968 files, both lists byte-identical.
- `node apps/web/scripts/check-v1-graph.mjs`: 0 problems; `node --test apps/web/scripts/check-v1-graph.test.mjs`:
  45/45.
- `pnpm -r typecheck`: exit 0.
- `pnpm check:ratchets`: exit 0, no ceiling raised (unwired seams 260/260).
- `pnpm check:parity`: 0 findings; `pnpm check:i18n`: 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD`:
  0 findings; `node --test scripts/check-surface-parity.test.ts scripts/lib/ratchets.test.ts
  scripts/lib/unwired-seams.test.ts`: 58/58.
- Package suites (`pnpm --filter <pkg> test`): `@goat/contracts` 1087, `@goat/shared` 1745,
  `@goat/client-runtime` 4860, `@goat/pen-protocol` 465, `@goat2/client` 1944 tests, 0 failures.
- Web unit tests under `src/agents`, `src/v1/seam/goat2/timeline`, `src/v1/seam/components/chat`,
  `src/v1/components/device`, `src/v1/components/chat`: 136 files, 1036 tests, 0 failures on `2528796d46`. On the
  rebased head the four changed chat tests plus the timeline folder ran 65 files: one case of
  `seam/goat2/timeline/checkpointRollback.guards.test.tsx` (a timing case, untouched by this branch) failed under the
  parallel package runs and passed 11/11 twice alone.
- Mobile `vp test run src/features/pull-requests` (the package's runner): 37 files, 225 tests, 0 failures, the moved
  `guide/reviewGuideTour.test.ts` included. (Plain `vitest` cannot load the `it.effect` suites there.)
- Independent review: Codex `gpt-6.1-terra` (reasoning high), round 1 PASS, no P0/P1; its one P3 (stale
  `descriptionBudget.ts` comment in `agentSurface/types.ts`) is fixed in this branch.

NOT RUN: full `apps/web` and `apps/mobile` suites, browser and Playwright projects, any cargo or Rust check (no Rust
file changed), and a mobile simulator run (only a test file moved under `apps/mobile/`, which the mobile evidence rule
exempts).

## Open

- `crates/goat2-host-forge/src/forge/native/providers/v1_wire/patch_paths.rs:1` cites
  `packages/v1/shared/src/gitPatchPath.ts`, now at `packages/goat2-client/src/shared/gitPatchPath.ts`. It is a Rust doc
  comment, left for a Rust-side change.
- `packages/v1/pen-protocol/CONTRACT.md` is the GOAT 1 contract text and still mentions `vectors/identity.json`,
  `vectors/login.json` and `scripts/vectors.ts`; the canonical contract is `pen/protocol/CONTRACT.md`.
- `pen-protocol` keeps its devDependencies (`ws`, `@types/ws`, `@goat/shared`): the live client tests and testing
  helpers still use them.
