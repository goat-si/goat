# v1 packages mirror cleanup, phase 1 (lane REFACTOR-V1-MIRROR-PHASE1)

## Goal
`apps/web/src/v1/packages/` held 22 per-package copies (681 files) of GOAT 1 packages that GOAT 2 already keeps as
workspace packages in `packages/v1/*`. Phase 1 removes every mirror that is byte-identical to its workspace package and
makes the web lift, the Vite/Vitest resolver, TypeScript and the forge helper use `packages/v1/<pkg>/src` in place, with
no change to what the web bundle contains or to the lift's byte-for-byte check against GOAT 1.

## Baseline & Audit Evidence
Baseline `origin/goat2` `e08a369e15` (2026-12-08).

Observed (scripted `diff -rq apps/web/src/v1/packages/<pkg>/src packages/v1/<pkg>/src`, then each drifted file hashed
against GOAT 1 `916b5ccc1b2`, the lift's `V1_REF`):

| Tier | Packages | Mirror files | Drift against `packages/v1/<pkg>/src` |
|---|---|---|---|
| A (identical subset) | provider-acp-registry, -claude-cloud, -core, -cursor, -devin-cloud, -fx, -grok, -muse, -opencode, -pi; source-control-azure-devops, -bitbucket, -core, -cursor-origin, -definitions, -forgejo, -gitcafe, -github, -gitlab | 41 | 0 files differ, 0 mirror-only files |
| B (1-5 line drift) | none | 0 | - |
| C (both sides drifted) | contracts, shared, client-runtime | 640 | see Phase 2 inventory |

The 19 package names are the ones present in the mirror; the 22 `provider-*`/`source-control-*` packages GOAT 1 has at
`916b5ccc1b2` all exist under `packages/v1`.

Consumers found by reading code (`rg 'v1/packages'` outside the mirror):
- `scripts/v1-lift.py` writes the mirror, `apps/web/src/v1/aliases.json`, `apps/web/tsconfig.v1.paths.json` and
  `docs/v1-lift-inventory.md`; `--check` runs in CI Repo Hygiene, the release gate and `scripts/lane-merge.sh`.
- `apps/web/vite-plugin-v1.ts` (Vite and Vitest) applied the alias map only to importers under `apps/web/src/v1`.
- `apps/web/src/providers/catalogMeta.ts` and `ProviderGlyph.test.tsx` imported `localPresets.ts` from the mirror.
- The forge helper: 19 `src/shared/*` bridges re-exporting web mirror files, 20 manifest references, 1 evidence record,
  its `check-v1.ts` seed and scan root, and `tsconfig.v1.json` paths generated from the web alias map.
- `scripts/ratchets.json`, `scripts/check-discipline.ts` and `scripts/lib/os-side-effect-allowlist.ts` track no Tier A
  path; no ratchet counts `apps/web/src/v1/packages/`, so no ceiling moves.

Observed before the change: `node apps/forge-helper/scripts/check-v1.ts` already exits 1 on the baseline with 4
errors: drifted vendored files `packages/source-control-github/src/server/{GitHubPullRequestApi,GitHubQuota,gitHubPullRequestSearch}.ts`
and stale `tsconfig.v1.json` paths. The three vendored drifts are outside this lane and remain.

## Decisions
- Granularity is the whole package. Lifted files import siblings by relative path (`contracts/src/index.ts` re-exports
  `./ipc.ts`), so a package with any drifted file cannot point only its identical files at `packages/v1`.
- `scripts/v1-lift.py` gets `WORKSPACE_PKG_RE` (`provider-*`, `source-control-*` with a `packages/v1/<pkg>` folder).
  Their lifted files map to `packages/v1/<pkg>/...`, are still compared byte for byte with GOAT 1 (or an `adapted:`
  record) in both modes, and are never written; a bridge into such a package is reported as a problem. The lift set,
  bridge set and inventory are unchanged (1443 lifted, 225 bridges, 56 externals).
- `apps/web/vite-plugin-v1.ts` also applies the alias map to importers inside each `packages/v1/<pkg>/` that
  `aliases.json` targets (derived from the generated map, not a second list). Without this, those files' bare
  `@goat/shared/*` imports resolve to the workspace `packages/v1/shared` and the bundle gains 5 duplicate modules and
  loses one web-adapted module (measured below). `npm-aliases.json` targets do not widen the importer set.
- Forge helper: bridges re-export `packages/v1/...`; manifest references and evidence move to the new paths with their
  hashes unchanged; `check-v1.ts` expects `packages/v1/<pkg>/...` for these upstreams and treats reachable files there
  as web references, so an unrecorded one still fails.
- `scripts/lane-merge.sh` also runs the lift check when a candidate changes `packages/v1/provider-*` or
  `packages/v1/source-control-*`, since those files are now lifted in place.
- contracts, shared and client-runtime stay as copies (Tier C) for Phase 2: merging them changes web or mobile behavior.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_refactor_v1_mirror_phase1` | lane REFACTOR-V1-MIRROR-PHASE1 | Tier A mirrors, lift, resolver, forge helper | see PR (held until after the `20261208.1` cut) |

## Verification Proofs
On the branch, base `e08a369e15`:
- `python3 scripts/v1-lift.py --check` -> `1443 lifted, 225 bridges, 56 externals, 0 problems` (same counts as the base).
- `bash scripts/test-v1-lift.sh` -> `test-v1-lift: ok`, with new case 6 (a drifted `packages/v1` lifted file fails
  `--check` and write mode, is not rewritten, and nothing is copied back under `apps/web/src/v1/packages/`).
  Fail-before: `V1_LIFT_SCRIPT=<base v1-lift.py>` -> 5 failures, including all three new case-6 assertions.
- Production module graph (`vite build` with a probe plugin listing `getModuleIds()`): 8057 modules on the base and
  8057 on the branch; the only difference is the 41 Tier A files moving from `apps/web/src/v1/packages/` to
  `packages/v1/`. With the base `vite-plugin-v1.ts` on the branch: 8061 modules (+5 `packages/v1/shared`, -1 web copy).
- `tsc -p apps/web/tsconfig.v1.json --listFiles`: all 41 files read from `packages/v1`, no `packages/v1/contracts`
  file, one `effect@4.1.3`.
- `pnpm run typecheck` and `pnpm run build` in `apps/web` -> exit 0.
- `pnpm exec vitest run --project unit` in `apps/web` -> 794 files, 5438 passed, 1 failed, 1 skipped. The failure,
  `src/host/remoteThreadOps.test.ts` "routes to the owner exactly the frames ..." (`memory_search` frame), fails the
  same way on the base `e08a369e15` (1 failed | 20 passed for that file), so it predates this change.
- Forge helper `pnpm run typecheck` -> exit 0; `pnpm run test` -> 211 passed and 278 passed / 1 skipped, exit 0.
- Independent review (Codex gpt-6.1-terra, xhigh, round 1 on `849d5dfde8`): APPROVE, no P0-P3 findings.
- `pnpm --filter @goat/mobile typecheck` -> exit 0.
- `node apps/forge-helper/scripts/check-v1.ts` -> 3 errors, the 3 pre-existing vendored drifts only (base: 4).
  Negative: dropping the `packages/v1/source-control-github/src/shared/icon.ts` reference -> `Unrecorded reachable web reference`.
- `pnpm check:ratchets` -> exit 0; `node scripts/check-discipline.ts` -> 0 findings; `pnpm check:i18n` -> 0 problems.

NOT RUN: `packages/v1` package suites (no `packages/v1` file changes; the v1-packages workflow does not trigger),
browser and e2e suites, Windows path handling of the plugin's importer roots (the code uses `path.join`/`path.sep`).

## Open Gaps
Phase 2 inventory (Tier C), observed on `e08a369e15`; "web" = the mirror differs from GOAT 1, "pkg" = `packages/v1` differs:

| Package | Mirror files | Differ | Generated bridges | Web-only edits | `packages/v1`-only edits | Both edited | Mirror-only |
|---|---|---|---|---|---|---|---|
| contracts | 360 | 9 | 0 | 2 (`ipc.ts`, `pullRequest.ts`) | 7 (`orchestrationV2.ts` 56 lines, `environment.ts`, `botProfile.ts`, `usage.ts`, `agentSurface/envelope.ts`, `channelGateway.ts`, `git.ts`) | 0 | 0 |
| shared | 118 | 7 | 0 | 2 (`pullRequestAnchor.ts`, `themePalettes.ts`) | 2 (`usageMerge.ts` 238 lines, `projectSettings.ts`) | 3 (`goatConnect.ts`, `keybindings.ts`, `htmlRender.test.ts`) | 0 |
| client-runtime | 162 | 46 | 18 (seam re-exports) | 16 (12 `adapted:` device/work-log/providerSkills files, 4 device tests) | 11 (`filePreview.ts`, `goatBot/rows.ts`, `state/decisionInbox.ts`, ...) | 1 (`device/stream.ts`) | 2 (`device/frame.test.ts`, `shapeProfile.test.ts`) |

1. P2: contracts (9 files). Port the 7 GOAT 2 edits into the web or the 2 web edits into `packages/v1` (owner call:
   both are contracts), then add `contracts` to `WORKSPACE_PKG_RE` (and to `check-v1.ts`'s `workspacePackage`). The
   forge helper records 358 contracts files as web references and `apps/web/tsconfig.json` maps
   `@goat/contracts/legacyT3Names` into the mirror; both move with it.
2. P2: shared (7 files), same procedure; `scripts/lib/os-side-effect-allowlist.ts` lists 2 shared mirror paths and the
   forge helper records 16 shared files and maps `@goat/shared/schemaJson` into the mirror.
3. P3: client-runtime keeps its 18 seam bridges by design; only a split of the package (bridged vs lifted modules) or
   a seam in `packages/v1` can remove that mirror.
4. P3 (outside this lane): the forge helper's 3 vendored GitHub server files drift from its manifest on the base.
