# P13-2: runtime-overrides teardown, batches 1 and 2

## Goal

Part 13 slice P13-2 (lane brief; no PRD file on the lane machine): lower `web-runtime-overrides` from 64 to 40.
Batch 1 deletes the six seam files under `apps/web/src/runtime-overrides/` that only re-export a package module and
points their importers at the package. Batch 2 moves 18 web-only production files out of the folder with `git mv`:
the 15 three.js device viewer modules to `apps/web/src/features/phone/viewer/`, and the three web-only `shared/`
modules. `goatBot/index.ts` stays for batch 3 (it re-exports `face.ts`).

Done means: the countdown reads 40 with no new layer violation, `v1-seam-pkg-v1-imports` does not rise, the moved lift
files keep their code budget exemption, and the web app behaves and bundles as before.

## Baseline & Audit Evidence

- Baseline `origin/goat2` `41e5670357` (2026-12-12). Class C2/C3: one app plus a package export map, no runtime
  behavior change.
- Observed (`node scripts/check-ratchets.ts` on the baseline): `web-runtime-overrides` 64, `deep-relative-package` 71,
  `v1-seam-pkg-v1-imports` 109, `frontend-layer-allowlist` 1948, all at their ceilings.
- Observed (TypeScript AST over `apps/web`, `~/` and relative specifiers resolved): the six re-exports had 130 import
  sites in 121 files. Of their production importers only eight are manifest seam files, and all eight already import
  `@goat2/shared` or `@goat2/client-runtime`, so naming the package cannot raise `v1-seam-pkg-v1-imports`.
- Observed: every name the 92 importers of `client-runtime/environment/index.ts` read is a scoped-ref helper; the lifted
  `packages/client-runtime/src/environment/scoped.ts` only brands `@goat2/client/scoped-refs`.
- Observed: `duoScene`, `duoSnap`, `duoViewer`, `phoneScene`, `phoneViewer` and `screenshot` import types from
  `stream.ts`, and `phoneViewer` imports `presentCanvasRgbaSnapshot` from `frame.ts`, which imports the web shell's
  `device/webglFrameRenderer`. `stream.ts`, `frame.ts` and `stream.testkit.ts` stay (they are three of the 40).
- Observed: `shared/markdownPipeline.ts` imports `shared/threadLinks.ts` (stays), `shared/themePalettes.ts` imports
  `apps/web/src/themePaletteColors.ts` (a 13-line leaf over `@goat2/client/theme-palettes`).

## Decisions

- Batch 1 targets: `themeCssErrors` -> `@goat2/client/theme-css-errors`; `localPresets` -> `@goat2/client/provider-meta`;
  the scoped-ref helpers -> `@goat2/client/scoped-refs` (same runtime functions; generic ids carry the branded types
  through); `parseScopedThreadKey`, which brands what it parses, -> new subpath `@goat2/client-runtime/environment/scoped`
  (the package's `environment` barrel also exports `descriptor.ts`, the v1 HTTP descriptor fetch the seam left out);
  `state/terminal` -> new subpath `@goat2/client-runtime/state/terminal-session` (the package's `state/terminal` is the
  terminal atom runtime); `state/deviceHubAccess` -> `@goat2/client-runtime/device/hub-access`; `state/shell` ->
  `@goat2/client-runtime/state/models`.
- `EnvironmentShellStatus`: its only package home is `packages/client-runtime/src/state/shell.ts`, the shell runtime,
  whose imports reach `rpc/session.ts`, which the web tsconfig rejects (TS7006, observed). `threadRoutes.ts` declares
  the one union it reads (v1 `state/shell.ts:59`, verbatim).
- Two lift pin tests (`timeline/rowsFilter.test.ts`, `timeline/timelineWorkEntryRowAdaptation.test.ts`) map the new
  specifiers back to GOAT 1's `@goat/client-runtime/environment` before hashing.
- The viewer lives in `features/phone/viewer/`; code outside imports `~/features/phone` (`features/phone/index.ts` ->
  `viewer/index.ts`). The barrel re-exports the light modules, only the types of `phoneViewer`/`duoViewer`, and
  `loadPhoneViewer`/`loadDuoViewer` (the two viewports' former local loaders), so three.js stays in the lazy viewer
  chunks. Tests keep importing concrete modules (their `vi.doMock` targets).
- The web app does not declare `src/features/` to the frontend layer checker in this slice: the viewer's imports of
  `stream.ts`/`frame.ts` would be six new L3 -> L4 violations. Declaring it waits for the slice that moves `stream` and
  `frame`.
- `themeCssSanitizer` (+ test) and `themePalettes` move to `lib/` (L2-kit) with their leaf `themePaletteColors.ts`, so
  the kit imports nothing from the shell. `markdownPipeline` moves to `apps/web/src/` beside the other markdown modules
  (shell): in `lib/` its `threadLinks` import would be a new kit -> shell violation; it can join `lib/` with
  `threadLinks`.
- A moved file changes only where an import path had to follow the move; where a relative path into
  `packages/shared` changed anyway, it names the package subpath (`@goat2/shared/markdownPipeline`,
  `@goat2/shared/themePalettes`, the same files). Rename similarity (`git diff -M`): 29 of 36 at 100%, five at 96-99%,
  `screenshot.ts` 93% and `lib/themePalettes.ts` 90% (30 and 11 lines with one and two import lines changed).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/647001e7 | P13-2 lane | this slice | in review (2026-12-12) |

## Verification Proofs

- `node scripts/check-ratchets.ts` exit 0: `web-runtime-overrides` 64 -> 40, `deep-relative-package` 71 -> 62,
  `v1-seam-pkg-v1-imports` 109 -> 105, `frontend-layer-allowlist` 1948 -> 1944; `file-lines-over-1000` 0,
  `non-null-assertions` 0, `web-components-dir-files` 713 unchanged. Ceilings lowered for those four only.
- `pnpm check:frontend --changed origin/goat2`: ok, 844 allowlisted, 0 new, 0 added, 0 loosened (four stale import
  sites pruned: three `lib/` files no longer import the environment seam, `hooks/useHtmlRenderTheme.ts` reaches
  `themePaletteColors` inside the kit).
- `pnpm -r typecheck` exit 0. `pnpm --filter @goat2/web build` exit 0; `phoneViewer`, `duoViewer` and
  `themeCssSanitizer` still build as their own chunks.
- `node apps/web/scripts/check-entry-bundle.mjs` passed. Entry closure 9,514,211 -> 9,514,144 B raw, 2,886,743 ->
  2,886,818 B gzip; largest first frame (threads) 9,923,712 -> 9,923,651 B raw, 3,029,291 -> 3,029,390 B gzip. The entry
  lost `packages/client-runtime/src/environment/endpoint.ts` and kept the same modules otherwise; the gzip delta is
  renamed bindings.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Web unit tests (vitest `unit` + `unit-compiled`): batch 1, 69 files (every changed test plus the lift pin tests),
  651 passed; batch 2, `src/features src/lib src/components/device src/device src/components/chat src/timeline
  src/sidebar src/components/pullRequest` and the theme tests, 216 files, 1507 passed and 1 failed:
  `sidebar/projectSettingsMenu.test.tsx` timed out waiting for the lazy Settings routes under the parallel run and
  passed 3 of 3 alone (untouched code).
- Web browser tests (vitest `browser`, Chromium): 11 files, 81 passed (the eight changed browser tests,
  `device/DevicePhoneViewport.browser.test.tsx` and `device/DeviceStreamView.browser.test.tsx` with the WebGL viewer,
  `themeCss.browser.test.tsx`, `themeImportCss.browser.test.tsx`).
- Before/after Chromium captures of the fake-host scenes `v1-rich-blocks` and `settings-appearance` (light and dark,
  1280x800, no page errors): two pairs pixel-identical, two differ in 4 pixels of the rail's top-left badge.
- `node apps/web/scripts/check-web-flat.mjs`: the manifest names real files; it fails on four Tailwind coverage gaps
  (`files/NewFolderField.tsx`, `composer/ComposerSuggestionGhost.tsx`, `fleet/FleetMachineSshRecovery.tsx`,
  `forge/ForgeListViewSwitch.tsx`) that `origin/goat2` `41e5670357` reports the same way; not touched here.
- NOT RUN: `perf/coordinatorStream.performance.browser.test.tsx` (browser-perf project; only its import line changed).
- NOT RUN: Windows and Linux runs of the web suites (Fast CI on the PR runs typecheck and ratchets).

## Open Gaps

- `stream.ts`, `frame.ts` and `stream.testkit.ts` stay in `runtime-overrides/client-runtime/device/`; when they move, the
  web app can declare `src/features/` and the phone feature becomes an enforced L3 unit.
- `markdownPipeline.ts` joins `lib/` when `threadLinks.ts` leaves runtime-overrides.
- `goatBot/index.ts` and the remaining state, provider and connection seams are later batches.
