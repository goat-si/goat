# v1 packages mirror cleanup, phase 3: client-runtime (lane REFACTOR-V1-MIRROR-PHASE3)

## Goal
Phases 1 and 2 (PR #4475 and its stacked Phase 2 branch) made the web use the `provider-*`, `source-control-*`, `contracts` and `shared` workspace
packages in place. Phase 3 does the same for the last copy, `client-runtime`, so `apps/web/src/v1/packages/` is gone: the
web lift, the Vite/Vitest resolver, TypeScript and the forge helper use `packages/v1/client-runtime/src` directly. The web
and the phone keep their behavior; the five modules where they differ are `bridge:` seams.

## Baseline & Audit Evidence
Base: `goat2_refactor_v1_mirror_phase2` at `82e4337e61` (unlanded; this branch stacks on it).

Observed, each file of `apps/web/src/v1/packages/client-runtime/src` (162) diffed with `packages/v1/client-runtime/src` and
hashed against GOAT 1 `916b5ccc1b2` (the lift's `V1_REF`): 116 identical, 46 differ.

| Group | Files | Phone reaches it? | Resolution |
|---|---|---|---|
| Generated seam re-exports (`// Bridge: v1`) | 18 (`connection/{index,presentation}`, `environment/index`, `goatBot/index`, 14 `state/*`) | n/a | become `workspace-bridges.json` entries (Phase 2 mechanism); 2 drop out (below) |
| packages/v1-only GOAT 2 edits | 11 (`filePreview`, `mediaSource`, `connection/model`, `work-log/itemDetail`, `goatBot/{botWork,rows,visibility}`, `state/{decisionInbox,itemSupport,models,threadSettled}`) | yes | 10 taken by the web with `adapted:` records (`scripts/v1-lift.d/v1_packages.txt`); `state/decisionInbox.ts` kept as GOAT 1 (seam, below) |
| Web-only edits, phone-neutral | 8 sources (`device/{duoViewer,model,modelScene,phoneInteraction,phoneScene,renderScheduler,shapeProfile}`, `work-log/presentation`) + 4 tests + 1 mirror-only test | no: the phone imports only `device/stream`, `device/hub-access` and calls `summarizeToolGroup` without the new optional argument | ported into packages/v1 (existing `adapted:` hashes unchanged) |
| Web-only edits the phone would see, or that need GOAT 2 web code | `device/stream.ts` (edited on both sides), `device/frame.ts` (imports `seam/goat2/device/webglFrameRenderer`), `device/phoneViewer.ts` (needs the web frame's `presentCanvasRgbaSnapshot`), `providerSkills.ts` (app/plugin scopes, catalog-digest retry) | stream/frame: in the phone's WebView bundle (`apps/mobile/metro.config.js`); providerSkills: 7 phone files | pinned `bridge:` seams holding the web's bytes, only relative imports changed |
| Mirror-only web tests | `device/{stream,frame}.test.ts` (web versions), `device/shapeProfile.test.ts` | n/a | stream/frame tests beside their seams (stream split in two around `stream.testkit.ts`); shapeProfile into packages/v1 |

Consumers moved (read from code, `rg` for relative imports landing in the mirror): 28 web files (3 GOAT 2 files: `providers/view.ts`,
`providers/ModelChip.tsx`, `threads/contextWindowCatalog.ts`; 25 seam files), 9 seam re-exports inside
`seam/packages/client-runtime`, the forge helper's `check-v1.ts` and generated `tsconfig.v1.json` paths (its manifest records no
client-runtime file), `scripts/lib/os-side-effect-allowlist.ts` (2 keys removed, as Phase 2 did: the scanner reads `apps/` and
`crates/` only), `docs/PROVENANCE.md`. Each moved import keeps its target: a mirror re-export file now names its seam module,
any other mirror file the same bytes in packages/v1.

## Decisions
- `scripts/v1-lift.py`: `WORKSPACE_PKG_RE` adds `client-runtime` (and `check-v1.ts`'s `workspacePackage`).
- `bridge:<path> <sha256>` pins a seam module's bytes: `--check` fails when it drifts, as it did for the same files as
  `adapted:` lifts under the deleted copy, and `scripts/lib/ratchet-source.ts` (`pinnedLiftSeamFiles`) keeps exactly those seams
  out of the code-budget ratchets, which skipped them there. Unpinned seams stay budgeted. Pinned: `device/{stream,frame,phoneViewer}.ts`,
  `providerSkills.ts`, `state/decisionInbox.ts`. This also closes Phase 2 Open Gap 5 for these five (not for `themePalettes`, an
  authored seam).
- `state/decisionInbox.ts` stays GOAT 1 for the web: packages/v1's version adds secret items and remote-host decisions typed against
  packages/v1's `threadRequests`/connection modules, which the web answers from seams, and the web inbox draws no secret item
  (typecheck: `inboxModel.ts` kind labels, `InboxRequestCards.tsx` `resumedAfterRestart`).
- TypeScript: `tsc` cannot redirect a relative import, so in place it typed lifted files' relative imports of bridged modules
  against the packages/v1 originals and read about 135 GOAT 2 package files the web never loads (6 errors, `rpc/session.ts` and the
  stream button type). `apps/web/scripts/tsc-v1.mjs` runs the `tsconfig.v1` passes through the compiler API with the plugin's rule
  (relative import from an in-place package that resolves to a `workspace-bridges.json` file -> its seam). `typecheck` and
  `typecheck:v1-all` use it; `tsconfig.json` is unchanged.
- `packages/v1/client-runtime` tests: GOAT 1's device test files stay unchanged and the web's moved tests sit beside them as
  `<name>.web.test.ts` (the first port replaced them and lost 9 GOAT 1 cases that pass against the ported code). The duo viewer test's
  fakes gain the DOM/WebGL calls the ported viewer makes (`document.addEventListener`, `renderer.getContext()`), assertions unchanged.
- `state/connections.ts` and `state/threadDetail.ts` leave `workspace-bridges.json`: their only lifted importer was `decisionInbox.ts`,
  now a seam that imports them as siblings.
- Ratchet ceilings are not lowered here (same reason as Phase 2).

## Deleted
`apps/web/src/v1/packages/client-runtime`: 162 files, 34,135 lines; `apps/web/src/v1/packages/` no longer exists.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_refactor_v1_mirror_phase1` | lane REFACTOR-V1-MIRROR-PHASE1 | provider/source-control mirrors | `e9b1e65843` (PR #4475) |
| `goat2_refactor_v1_mirror_phase2` | lane REFACTOR-V1-MIRROR-PHASE2-CONTRACTS-SHARED | contracts/shared mirrors | `82e4337e61` |
| `goat2_refactor_v1_mirror_phase3` | lane REFACTOR-V1-MIRROR-PHASE3 | client-runtime mirror | see PR (stacked on Phase 2) |

## Verification Proofs
On `goat2_refactor_v1_mirror_phase3`, base `82e4337e61`, Linux (4 cores):
- `python3 scripts/v1-lift.py --check` -> `1436 lifted, 228 bridges, 56 externals, 0 problems` (base 1441/226: +5 bridges for the seams,
  -2 for `connections`/`threadDetail`, -5 lifted for the seams).
- `bash scripts/test-v1-lift.sh` -> `test-v1-lift: ok`, with client-runtime cases (a drifted in-place file fails both modes and is
  not rewritten; `apps/web/src/v1/packages` is never recreated; client-runtime bridges are listed in `workspace-bridges.json`; a
  drifted pinned seam fails both modes).
- Production module graph (`vite build` with a probe plugin listing `getModuleIds()`, measured on `fa0e8db1df`; later commits change
  no bundled source): base 7753 modules, branch 7751. Mapping each base mirror path to its packages/v1 file (or seam), the only
  difference is the 2 mirror re-export modules `state/{projects,runtime}.ts`, whose importers now reach the seam modules directly.
  The 128 mirror modules are 121 packages/v1 modules plus 5 seams; 0 duplicates; 0 modules from `apps/web/src/v1/packages`.
- `packages/v1/client-runtime`: `tsc --noEmit -p .` exit 0; `pnpm exec vp test run` -> 457 files, 5107 passed (base 5092; the device
  suite alone 20 files, 83 tests, including the 18 GOAT 1 cases).
- `apps/web` `pnpm run typecheck` -> exit 0 (both passes; `tsc-v1.mjs` without the redirect: 6 errors; with a planted type error in
  the `state/runtime.ts` seam: exit 2 naming it).
- `apps/web` `pnpm exec vitest run --project unit` -> 788 files, 5408 passed, 3 failed, 1 skipped, on `4a777a81a2`. Two failures
  (`webglFrameRenderer.test.ts` viewer disposal) were stale `vi.doMock` paths into the deleted mirror, fixed in `dcb82016e3`
  (rerun of that file plus `src/v1/seam/packages`: 6 files, 58 passed). The third, `src/host/remoteThreadOps.test.ts` (`memory_search`
  frame), is the failure Phases 1 and 2 recorded on their bases; this branch changes nothing under `src/host`.
- `pnpm --filter @goat/mobile typecheck` -> exit 0.
- `apps/forge-helper` `pnpm run typecheck` -> exit 0; `pnpm run test` -> exit 0. `node apps/forge-helper/scripts/check-v1.ts` -> the 3
  vendored GitHub drifts Phases 1 and 2 recorded, nothing else.
- `pnpm check:ratchets` -> exit 0 (line and non-null ceilings held: the five pinned seams are exempt, the 1641-line web stream test
  is split into 745 + 888 lines); `node scripts/check-discipline.ts` -> 0 findings; `pnpm check:i18n` -> 0 problems.
- Independent review (Codex gpt-6.1-terra, xhigh, round 1 on `e6b7f99cc6`): APPROVE, no P0/P1; P2 (any pinned seam could leave the
  budget) fixed in `4a777a81a2` with the reviewed `MIGRATED_LIFT_SEAM_FILES` list; P3 (PROVENANCE device row) fixed there too.

NOT RUN: mobile test suite and simulator (the phone imports no changed module: its WebView bundles packages/v1 `device/stream.ts`
and `frame.ts`, both unchanged; `work-log/presentation.ts` gains an optional argument the phone never passes), web browser and e2e
suites, Windows path handling of `tsc-v1.mjs` and the plugin (both use `path.resolve`/`path.join`).

## Open Gaps
1. P2: `device/stream.ts` exists twice: the web seam (GOP replay, hardware decode, iOS text input, WebRTC level raise) and
   packages/v1 for the phone (042f5c42eb freeze fixes). Converging them needs a phone WebView pass with simulator before/after.
2. P2: `providerSkills.ts` (app/plugin scopes, catalog-digest retry) and `state/decisionInbox.ts` (packages/v1's secret and
   remote-host items) differ between web and phone; each can collapse into packages/v1 once the other client takes the change.
3. P3: Phase 2 Open Gap 5 remains for unpinned seams such as `themePalettes` (the packages/v1 file behind a re-exporting seam is not
   hash-checked); Open Gap 6 (absolute or outside-package relative imports of a bridged module) is unchanged, and `tsc-v1.mjs` follows
   the same rule.
4. P3 (outside this lane, unchanged): the forge helper's 3 vendored GitHub server files drift from its manifest.
