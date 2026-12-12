# P13-2: runtime-overrides teardown, batches 1 and 2

## Goal

Part 13 slice P13-2 (lane brief; no PRD file on the lane machine): lower `web-runtime-overrides` from 64 to 40.
Batch 1 deletes the six seam files under `apps/web/src/runtime-overrides/` that only re-export a package module and
points their importers at the package. Batch 2 moves 18 web-only production files out of the folder with `git mv`:
the 15 three.js device viewer modules to the L3 feature `apps/web/src/features/phone/viewer/`, and the three web-only
`shared/` modules. `goatBot/index.ts` stays for batch 3 (it re-exports `face.ts`).

Done means: the countdown reads 40 with no new layer violation, the phone viewer is a checked L3 feature,
`v1-seam-pkg-v1-imports` does not rise, the moved lift files keep their code budget exemption, and the web app behaves
and bundles as before.

## Baseline & Audit Evidence

- Built on `origin/goat2` `41e5670357`, then rebased (unpushed) onto `4195c6ead8` (2026-12-12/13); upstream touched
  none of the runtime-overrides files. Class C3: one app, the `@goat2/client-runtime` export map and the layer config.
- Observed on `4195c6ead8` (`node scripts/check-ratchets.ts`): `web-runtime-overrides` 64, `deep-relative-package` 71,
  `v1-seam-pkg-v1-imports` 109, `frontend-layer-allowlist` 1947, all at their ceilings.
- Observed (TypeScript AST over `apps/web`, `~/` and relative specifiers resolved): the six re-exports had 130 import
  sites in 121 files. Of their production importers only eight are manifest seam files, and all eight already import
  `@goat2/shared` or `@goat2/client-runtime`.
- Observed: every name the 92 importers of `client-runtime/environment/index.ts` read is a scoped-ref helper; the lifted
  `packages/client-runtime/src/environment/scoped.ts` only brands `@goat2/client/scoped-refs`.
- Observed: the viewer modules imported `DeviceScreenSize`/`DeviceStreamTarget` (types) from `stream.ts`, and
  `phoneViewer` imported `presentCanvasRgbaSnapshot` from `frame.ts`, which imports the shell's
  `device/webglFrameRenderer`. `stream.ts`, `frame.ts` and `stream.testkit.ts` stay (three of the 40).
- Observed: `shared/markdownPipeline.ts` imports `shared/threadLinks.ts` (stays), `shared/themePalettes.ts` imports
  `apps/web/src/themePaletteColors.ts` (a 13-line leaf over `@goat2/client/theme-palettes`).

## P: plan

Scope, acceptance and invariants as above. Invariants and the command that proves each: countdown and no ratchet rise
(`node scripts/check-ratchets.ts`); no new layer violation and the feature's L3/barrel rules (`pnpm check:frontend
--changed origin/goat2`); manifest names real files (`node apps/web/scripts/check-web-flat.mjs`); types
(`pnpm -r typecheck`); runtime behavior (focused vitest unit and Chromium browser suites, the GOAT 1 lift pin tests);
lazy chunks and entry size (`pnpm --filter @goat2/web build`, `node apps/web/scripts/check-entry-bundle.mjs`); added
lines (`node scripts/check-discipline.ts`); UI unchanged (before/after Chromium captures).

## A: design audit (run after the build, before the PR)

No A-Gate ran before the build; a retro A-Gate (Codex `gpt-6.1-terra` xhigh) audited the plan on the first head:
FAIL, one P1. Dispositions:

- P1 (fixed): `features/phone/viewer` was a feature by name only, since the web app did not declare `src/features/` to
  the layer checker. Fix round 1 removed the viewer's two shell edges (types to the kit, the snapshot upload injected)
  and declared `"features": "src/features/"`; the checker now treats `features/phone/` as an L3 unit (barrel and cycle
  rules included) with 0 new violations.
- P2 (scope exception, kept): `markdownPipeline.ts` sits at `apps/web/src/`, not `lib/`, because it imports
  `runtime-overrides/shared/threadLinks.ts`; moving `threadLinks` too would take the count to 39 and step into a later
  batch. It joins `lib/` with `threadLinks`.
- P3 (fix forward): `threadRoutes.ts` keeps its own copy of the four-value `EnvironmentShellStatus` union; a shared home
  means editing the lifted `client-runtime` shell/models modules.
- Compatibility decision: the two new `@goat2/client-runtime` subpaths (`./environment/scoped`, `./state/terminal-session`)
  are additive entries in a private workspace package's export map; no existing subpath changed, so mobile and the
  other consumers resolve as before (`pnpm -r typecheck` covers them). No wire, persisted state, provider protocol,
  permission or dependency change.

## B: build

Commits (rebased): `0c9f212848` batch 1, `986598f970` batch 2, `f3047cf190` devlog, `adb4b44060` fix round 1.

- A moved file changes only where an import path had to follow the move, except `phoneViewer.ts` (fix round 1: the
  `presentRgbaSnapshot` option and its header comment). Where a relative path into `packages/shared` changed anyway it
  names the package subpath (`@goat2/shared/markdownPipeline`, `@goat2/shared/themePalettes`, the same files). Rename
  similarity against `origin/goat2` (`git diff -M --summary`): 26 of 36 at 100%, eight at 95-99%, `screenshot.ts` 94% and
  `lib/themePalettes.ts` 90% (30 and 11 lines with one and two import lines changed).
- RED -> GREEN for the one behavior seam fix round 1 added (the injected snapshot upload), each test run against the
  previous commit's file swapped in and restored: `components/device/DevicePhoneViewport.test.tsx` "passes the web frame
  renderer's GPU snapshot upload to the 3D viewer" failed (expected undefined to be presentCanvasRgbaSnapshot) and passes;
  `device/DevicePhoneViewport.browser.test.tsx` "hands the GPU snapshot of a directly uploaded frame to the injected
  frame renderer upload on dispose" (real WebGL) failed (called 0 times) and passes. The rest is a structural countdown:
  the new ceilings (40, 62, 106, 1943) fail on the base's 64, 71, 109, 1947 and pass on the head. No ceiling was raised
  against the base and no test was loosened; the two lift pin tests map the new specifiers back to GOAT 1's.

## Decisions

- Batch 1 targets: `themeCssErrors` -> `@goat2/client/theme-css-errors`; `localPresets` -> `@goat2/client/provider-meta`;
  the scoped-ref helpers -> `@goat2/client/scoped-refs` (same runtime functions; generic ids carry the branded types
  through); `parseScopedThreadKey`, which brands what it parses, -> `@goat2/client-runtime/environment/scoped` (the
  package's `environment` barrel also exports `descriptor.ts`, the v1 HTTP descriptor fetch the seam left out);
  `state/terminal` -> `@goat2/client-runtime/state/terminal-session` (the package's `state/terminal` is the terminal
  atom runtime); `state/deviceHubAccess` -> `@goat2/client-runtime/device/hub-access`; `state/shell` ->
  `@goat2/client-runtime/state/models`.
- `EnvironmentShellStatus`: its only package home, `packages/client-runtime/src/state/shell.ts`, is the shell runtime,
  whose imports reach `rpc/session.ts`, which the web tsconfig rejects (TS7006, observed). `threadRoutes.ts` declares
  the union (v1 `state/shell.ts:49` at `916b5ccc1b2`, line 59 of the lifted copy).
- The phone feature: code outside imports `~/features/phone` (`features/phone/index.ts` -> `viewer/index.ts`), which
  re-exports the light modules, only the types of `phoneViewer`/`duoViewer`, and `loadPhoneViewer`/`loadDuoViewer`, so
  three.js stays in the lazy viewer chunks. Tests keep importing concrete modules (their `vi.doMock` targets).
  `DeviceScreenSize`/`DeviceStreamTarget` live in `lib/deviceStream.types.ts` (verbatim; `stream.ts` re-exports them; a
  manifest seam file, so `v1-seam-pkg-v1-imports` counts it: 105 -> 106). `DevicePhoneViewport` passes `frame.ts`'s
  `presentCanvasRgbaSnapshot` as `presentRgbaSnapshot`; without it the viewer draws the snapshot through the 2D context,
  which is what `frame.ts` did when no renderer was registered for the canvas.
- `themeCssSanitizer` (+ test) and `themePalettes` move to `lib/` (L2-kit) with their leaf `themePaletteColors.ts` (one
  file beyond the 18, outside runtime-overrides), so the kit imports nothing from the shell.

## C: check

Fresh on `adb4b44060` (the code head; the devlog commit after it changes this file only):

- `node scripts/check-ratchets.ts` exit 0: `web-runtime-overrides` 40/40, `deep-relative-package` 62/62,
  `v1-seam-pkg-v1-imports` 106/106, `frontend-layer-allowlist` 1943/1943, `file-lines-over-1000` 0/0,
  `non-null-assertions` 0/0, `web-components-dir-files` 713/713. Against `origin/goat2` only those four ceilings changed.
- `pnpm check:frontend --changed origin/goat2`: ok, 843 allowlisted, 0 new, 0 added, 0 loosened, with the web
  `features` folder declared.
- `pnpm -r typecheck` exit 0; `pnpm lint:oxlint` on the 191 changed TS files exit 0;
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- `pnpm --filter @goat2/web build` exit 0 (`phoneViewer`, `duoViewer` and `themeCssSanitizer` are their own chunks);
  `node apps/web/scripts/check-entry-bundle.mjs` passed. Entry closure `4195c6ead8` -> head: 8,058,511 -> 8,058,117 B
  raw, 2,442,165 -> 2,442,098 B gzip; every first-frame state 346-392 B smaller raw, gzip within +134 B.
- Web unit (`unit` + `unit-compiled`): 85 changed test files plus `src/features src/lib src/components/device src/device`,
  120 files, 952 passed, 2 failed: `timeline/minimapLift.test.ts` and `timeline/timelineWorkEntryRowAdaptation.test.ts` fail
  on `4195c6ead8` itself with the same received hashes (upstream breakage; this diff leaves the hashed GOAT 1
  reconstruction byte-identical).
- Web browser (Chromium): 11 files, 81 of 82 passed, the WebGL phone viewer and the new snapshot test included;
  `changes/V1ChangesSurface.browser.test.tsx` lost one menu click under the parallel run and passed 11/11 alone three times
  (its diff is one import line).
- Before/after Chromium captures of the fake-host scenes `v1-rich-blocks` and `settings-appearance` (light and dark,
  1280x800, no page errors) on `4195c6ead8` and `adb4b44060`: one pair pixel-identical, three differ in 2-3 pixels of the
  rail's animated top-left badge.
- `node apps/web/scripts/check-web-flat.mjs`: the manifest names real files; it fails on four Tailwind coverage gaps
  (`files/NewFolderField.tsx`, `composer/ComposerSuggestionGhost.tsx`, `fleet/FleetMachineSshRecovery.tsx`,
  `forge/ForgeListViewSwitch.tsx`) that `4195c6ead8` reports the same way; not touched here.
- C-Gate round 1 on the first head `53b24c473a`: Codex `xai/grok-4.7` xhigh PASS (one P3), Codex `anthropic/claude-opus-5-5`
  xhigh PASS (four P3). Fixed: the `threadRoutes` v1 line, the PROVENANCE bridge rows for the deleted and moved seams and
  the sanitizer path, the rename counts above. Fix forward: the header comments of `lib/themePalettes.ts` and
  `lib/themePaletteColors.ts` still name their pre-flattening seam paths (left so those 11- and 13-line moves stay renames).
- NOT RUN: `perf/coordinatorStream.performance.browser.test.tsx` (browser-perf project; only its import line changed).
- NOT RUN: Windows runs of the web suites.

## D: done

Gate round 2 on `ce6bd8477a` (the fix round, after the rebase): A-Gate PASS (P1 resolved; one P3 fix forward: a future
caller of `createPhoneViewer` could leave out `presentRgbaSnapshot`, whose absence the option's comment documents);
Codex `xai/grok-4.7` xhigh PASS with no findings; Codex `anthropic/claude-opus-5-5` xhigh PASS (two P3: this section, and
the rebased batch 2 commit message still quoting its pre-rebase allowlist numbers, which the squash message replaces).

Delivery: a Ready PR against `goat2`, not merged (`goat2` is under the owner's merge freeze), linked with
`pull_request.link`. Fast CI on the exact head is the merge gate. The owner's 2026-12-13 rule also asks for the affected
opt-in slice (`ci:web`) on the exact head; its web unit job runs `timeline/minimapLift.test.ts` and
`timeline/timelineWorkEntryRowAdaptation.test.ts`, which `bfe73db6cf` (#5525, IME Enter guards in `TimelineMinimap.tsx`
and `TimelineWorkEntryRow.tsx`) left failing on `goat2`. Updating those GOAT 1 pins changes existing test expectations,
so it waits for the coordinator's call. The PR and its CI runs carry the final receipts.

## Open Gaps

- `stream.ts`, `frame.ts` and `stream.testkit.ts` stay in `runtime-overrides/client-runtime/device/`.
- `markdownPipeline.ts` joins `lib/` when `threadLinks.ts` leaves runtime-overrides.
- `EnvironmentShellStatus` has two copies (`threadRoutes.ts`, the lifted `state/shell.ts`).
- `goatBot/index.ts` and the remaining state, provider and connection seams are later batches.
