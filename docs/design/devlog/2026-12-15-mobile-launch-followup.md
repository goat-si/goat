# Mobile launch follow-up: thread-link parser off app start

## Goal

Find one more measurable startup improvement after `4e676e523da` (#6106), without a redesign:
fewer JavaScript modules evaluated before the default Bot Home is usable, proven on a real Metro
export and guarded by a wired test.

## Baseline and audit evidence

- Baseline: `4e676e523da` on `goat2_mobile1215_launch` (2026-12-15).
- Observed (iOS export, `expo export --platform ios --no-bytecode --no-minify --source-maps`,
  counted with `apps/mobile/scripts/measure-startup-modules.mts`):
  - Frame-0 (`index.ts` only): 985 modules, 4,957,256 bytes of unminified module source.
  - App start (`--root apps/mobile/src/App.tsx`, the same two roots as
    `apps/mobile/src/startupModuleGraph.test.ts`): 3,912 modules, 29,841,393 bytes.
- Observed with a dominator pass over the export's eager dependency graph (scratch script, not
  committed): `packages/shared/src/threadLinks.ts` alone holds 106 startup modules: remark-gfm,
  `mdast-util-to-markdown` (50 modules) and the micromark GFM extensions. Its startup importers are
  `apps/mobile/src/state/entities.ts`, `state/threadLinkLookup.ts`, `lib/mobileThreadLinks.ts`,
  `lib/enrichedLinkPresentation.ts` and `lib/markdownLinks.ts`; the walker's shortest chain was
  `App.tsx -> lib/useUiRuntimeMemoryWarningGc.ts -> lib/memoryWarningEviction.ts ->
  lib/composerChipPresentation.ts -> lib/markdownLinks.ts -> threadLinks.ts -> remark-gfm`.
- Inferred from reading code: `threadLinks.ts` built both parsers at module load
  (`threadLinks.ts:232-233` at the baseline) but calls them only from `parsedCodeRanges`, which
  runs for text holding a thread link and a fence-like line that could be indented code. Every other
  export (`hasThreadLinks`, `parseThreadLinkHref`, `percentDecodedThreadLinkId`, ...) is string work.
- Usable Home: `WorkspaceRootScreen.tsx:459-462` renders `BotsTabScreen` on the default Bots tab
  without `HomeRouteScreen`. Observed on the baseline export: the closure of the post-paint
  `MobileGoatBotHomeWorker` has no remark-gfm, so nothing else loads it before the Bot Home rows.
  When the Threads tab is selected, `HomeRouteScreen` loads remark-gfm through its own importers
  (closure observed), so that launch gains nothing and loses nothing.
- GOAT 1 (`dev` at `98ff572b9c2`): `packages/shared/src/threadLinks.ts:6-8,232-233` has the
  same eager remark-gfm import, and its `apps/mobile/src/state/entities.ts:22` reaches it at start.
  GOAT 1 has no Metro stand-in mechanism (`startup-module-redirects.js` does not exist there).

## Other candidates checked

| Candidate | Startup modules it alone holds | Why not this slice |
|---|---|---|
| `index.ts -> components/ui/useSecretReveal.ts -> @goat2/client` | Frame-0 only | App start evaluates `@goat2/client` anyway: moves work, no net cut |
| `lib/useUiRuntimeMemoryWarningGc.ts` (expo-image, eviction helpers) | 20 | Smaller; deferring it changes when memory-warning listeners attach |
| `packages/shared/src/relayJwt.ts` (jose) | 55 | Shared ESM used by web and desktop; relay path belongs to the connection runtime |
| `contracts/agentSurface/resolve.ts` | 56 | Reached by Bot activity presentation, likely needed for Home rows |

## Decision

Lane decision (2026-12-15), following the existing `markdownMath` stand-in:

1. `packages/shared/src/threadLinkMarkdownParser.ts` (new) owns the two unified parsers and
   `parseThreadLinkMarkdown(markdown, footnotes)`; `threadLinks.ts` imports it. Web and desktop
   keep a static import, so their behavior and load order do not change.
2. `apps/mobile/startup-module-redirects.js` sends that file to
   `apps/mobile/src/lib/threadLinkMarkdownParserDeferred.ts`, which `require`s the real module on
   the first parse. The load is synchronous, so a notification tap, a deep link or a background
   refresh that relabels a link gets the same tree as before; only the module evaluation moves.
3. The `./threadLinkMarkdownParser` export in `packages/shared/package.json` carries a `default`
   condition so the stand-in can `require` the package name (a relative path into
   `packages/shared` raised the `deep-relative-package` ratchet to 14/13 in an intermediate run).

No rendered UI changes; `DESIGN.md` invariants are untouched.

## Verification (observed on the final tree)

- RED before the fix: `pnpm exec vp test run src/startupModuleGraph.test.ts` (apps/mobile) failed
  2 of 120 (`keeps heavy package remark-gfm out of iOS app start` and the Android twin, chain above).
  GREEN after: 120/120.
- Candidate export, same commands as the baseline:
  - Frame-0: 985 modules, 4,957,256 bytes (unchanged).
  - App start: **3,808 modules (-104), 29,471,796 bytes (-369,597)**; `--why remark-gfm` prints
    `not loaded at startup: remark-gfm`. The bundle grows from 6,712 to 6,714 modules (the new
    shared leaf and the stand-in); remark-gfm stays in the bundle for later use.
  - Bundle wiring: `threadLinks.ts` depends eagerly on the stand-in; the stand-in depends lazily on
    `packages/shared/src/threadLinkMarkdownParser.ts`, which depends eagerly on remark-gfm,
    remark-parse and unified.
- Tests (`--maxWorkers=2`): the new `lib/threadLinkMarkdownParserDeferred.test.ts` (no load before
  the first parse, the same trees as the real parser, one load; GFM footnotes only when asked) with
  `startupModuleGraph`, `metro.config`, `hermesRuntimeSafety`, `dependency-graph`,
  `state/entities.threadLinks`, `lib/markdownLinks`, `lib/mobileThreadLinks` and
  `lib/enrichedLinkPresentation`: 9 files, 161 tests passed. An earlier wider run of 16 files
  (adds `reactCompilerCoverage`, `freezeGuard`, `deferredAppRoot`, `deferred-startup-coordinators`,
  `hermesBuiltins`, `platformExportsCoverage`, `markdownMathDeferred`): 2,242 passed.
  `packages/shared` `pnpm test`: 116 files, 1,824 tests passed (includes `threadLinks.test.ts`).
- `pnpm --filter @goat/mobile typecheck` and `pnpm --filter @goat2/shared typecheck`: exit 0.
  `pnpm lint:oxlint`: exit 0. `pnpm check:ratchets`: exit 0 (`deep-relative-package` 13/13).
  `python3 scripts/check-frontend-layers.py`: ok, 0 new. `node scripts/react-compiler-bailouts.ts` on
  the stand-in: 0 bailouts. `git diff --check`: clean.

These are module counts from a static reading of the bundle, not timings. No launch-time claim is
made from them.

NOT RUN: Release Hermes build, simulator or device launch timing, and paired Home E2E (parent owns
the exact-head device run).
NOT RUN: Android Metro export measurement (`measure-startup-modules.mts` reads the iOS export); the
Android startup graph guard covers remark-gfm statically.
NOT RUN: full `@goat/mobile` suite, `ci:mobile`/`ci:web` jobs, push, PR or merge (out of this lane).

## Open gaps

1. `lib/useUiRuntimeMemoryWarningGc.ts` is the only startup path to expo-image (20 modules). A
   post-paint mount would cut them, but memory-warning listeners would attach later; needs an owner
   decision.
2. The Threads-tab launch still evaluates remark-gfm through `HomeRouteScreen`'s own importers.
