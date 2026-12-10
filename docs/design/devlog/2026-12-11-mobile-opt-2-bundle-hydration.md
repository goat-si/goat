# Mobile Opt 2: Hermes bundle, lazy screens, startup hydration and cache hygiene

## Goal

Make GOAT 2 Mobile start with less JavaScript work and keep long sessions from growing module caches without
bound, with numbers measured from `expo export --platform ios` before and after. Scope excludes `apps/mobile/index.ts`
and the deferred app root (#5142), ThreadFeed/HomeScreen render memoization and socket batching (Mobile-Opt-1),
PoolPrimaryCard/PoolFailoverBanner, and every GOAT 1 path (`packages/v1/`, `apps/web/src/v1/`).

## Baseline & Audit Evidence

Baseline `f847896944` (goat2, 2026-12-11). All numbers are observed on mac-studio with Expo SDK 58 and Metro.

How it is measured. `expo export --platform ios` writes one Hermes bytecode bundle (`.hbc`); Metro inlines every
`import()` and `require()` target into that single native bundle, so deferring a module moves its cost from app start
to first use but does not shrink the bundle. Startup work is therefore measured separately:
`apps/mobile/scripts/measure-startup-modules.mts` reads an unminified export (`--no-bytecode --no-minify --source-maps`),
splits it into Metro module factories, maps each to its source file through the indexed source map, counts a
dependency as startup work when its require runs in the factory body (or in a function invoked right there), and
walks that closure from the bundle's `__r(...)` entries. It is a static approximation: a require inside a named
function that module code calls at once counts as deferred, and one in an untaken top-level branch counts as startup.

Audit at the baseline (observed, `node scripts/measure-startup-modules.mts <export> --why <file>`):

| Startup cost | Size (unminified) | How it reached startup | Outcome |
|---|---|---|---|
| 91 route screens (Settings, Diagnostics, PR, Files, Terminal, Review, sheets) | 1,684 app modules started in total | static imports in `apps/mobile/src/Stack.tsx` and `features/settings/goat-settings-screens.ts` | deferred (route loaders) |
| 8 translation catalogs (de, es, fr, ja, ko, pt-BR, ru, zh) | about 1.7 MB | static JSON imports in `apps/mobile/src/i18n/I18nProvider.tsx` | deferred (active locale only) |
| `SettingsMemoryRouteScreen.tsx` + `MemoryV2Screen.tsx` | 238 KB | Settings list and GOAT Bot rows imported one small row component from the 2,027-line screen | moved entry points out |
| `unbash` shell parser | 226 KB | `lib/highlights.ts` -> `packages/v1/client-runtime/src/work-log/embeddedScripts.ts` | deferred to first shell highlight |
| `jszip` | 153 KB | `Stack.tsx` -> `AttachmentFileScreen` -> `ZipArchiveView` | deferred with its route |
| KaTeX | 621 KB | `lib/composerContext.ts` and `packages/v1/client-runtime/src/operations/threadTitle.ts` -> `packages/v1/shared/src/composerInlineTokens.ts` -> `markdownMath.ts` -> `remark-math` | open: needs a `packages/v1` change (out of scope) |
| remark/micromark Markdown stack | about 1.3 MB | 11 eager importers, several in `packages/v1` | kept: the thread feed renders Markdown |
| `@formatjs` Intl polyfills + `decimal.js` | about 500 KB | `i18n/intl-polyfills.ts` | kept: Hermes lacks `Intl.Locale` and friends |

Storage reads at startup (lane A, Codex `gpt-6.1-terra` high, inferred from code, partial inventory):

| Key or file | Store and trigger | Bound | Ordering after this work |
|---|---|---|---|
| `hot-shell:v1` | synchronous KV during `state/shell.ts` init; first-frame rows | 256 KiB, 30 machines, 50 cards | synchronous (needed for the first frame) |
| preferences row + `goat.preferences.fallback` | SQLite and secure storage in `persistence/mobile-preferences.ts` | none | both reads now start together (before: one after the other) |
| `composer-drafts/drafts.json` | file, `ensureComposerDraftsLoaded` | none | one read; writes debounced 200 ms and serialized |
| `thread-outbox/*.json` | files, delivery service | none | 16 files at a time in directory order (before: serial) |
| `goat2.composer.mentionUsage.v1` | KV on first mention lookup | 400 items | unchanged, already bounded |

Module caches (lane B, Codex `gpt-6.1-terra` high, inferred from code): source documents, file previews, Mermaid
diagrams, video thumbnails, terminal grids, favicons, Markdown and diff tokens already have count limits.
Conversation find cleared all 2,000 entries at once and had no byte limit; chip accents had no limit.

## Decisions

- Route screens load through `deferredScreen(() => require("<literal path>").X)` wrappers in
  `apps/mobile/src/deferred-route-screens.ts` (lead). Literal `require` keeps Metro's static resolution and the
  `hermesRuntimeSafety.test.ts` walk; the wrapper keeps the props type, so React Navigation's static param inference
  is unchanged, and its component identity is stable, so screens never remount. `Stack.tsx` uses
  `screen: Deferred.X` and shrinks from 1,150 to 1,054 lines. Home (`WorkspaceRootScreen`) stays static.
- Catalogs use a synchronous `require` inside gt's already-async `loadTranslations` (`i18n/localeCatalogs.ts`), not
  `import()`: Expo rewrites `import()` to its async-require runtime, which failed 17 GOAT Bot test files with
  `__DEV__ is not defined`. Timing for non-English users is unchanged (the loader was already async).
- The dev-only component catalog route requires its screen under `if (__DEV__)`, so release builds drop it.
- Draft writes stay as they are: they are already debounced and serialized; skipping identical encodes saves little
  and could miss a rewrite after storage is cleared.
- Lane B's per-subscriber rewrite of `useTerminalSummariesAcross` was not taken: that cache is keyed by environment
  sets, which stay few.
- Review: one Codex `gpt-6.1-terra` (high) round on `f847896944..c910053304` found no P0/P1. Its two P2s were
  fixed forward in `62cfd2fc92` (the guard follows extensionless JSON imports; the script states its approximation).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `mobile-opt-2-bundle-hydration` | Mobile-Opt-2 lead (Opus 5.5) | all of the above | see the PR head (2026-12-11) |
| lane A worktree | Codex `gpt-6.1-terra` high | concurrent startup reads | `a423b8f1bb`, `18e658964a` (taken into `c910053304`) |
| lane B worktree | Codex `gpt-6.1-terra` high | bounded caches | `a917dfa9d7` (taken into `c910053304` without the terminal rewrite) |

## Verification Proofs

Before -> after, `expo export --platform ios` on `f847896944` -> `62cfd2fc92` (observed):

| Metric | Before | After | Change |
|---|---|---|---|
| Hermes bundle (`.hbc`) bytes | 29,907,984 | 29,925,932 | +17,948 (+0.06%) |
| Unminified JS bundle bytes | 50,317,214 | 50,326,184 | +8,970 |
| Modules in the bundle | 6,212 | 6,215 | +3 |
| Modules run at startup | 5,600 | 4,994 | -606 (-10.8%) |
| Startup module code (unminified bytes) | 44,545,009 | 36,864,104 | -7,680,905 (-17.2%) |
| App modules (`apps/mobile`) run at startup | 1,684 | 1,164 | -520 (-30.9%) |
| Modules deferred past startup | 612 | 1,221 | +609 |

Per step: route loaders (`36fb2c0536`) 5,030 startup modules and 39,280,867 bytes; catalogs, Memory entry points and
the shell parser (`44dd13aca5`) 4,993 and 36,860,860; bounded caches (`c910053304`) 4,994 and 36,863,976.

Tests and gates on `62cfd2fc92` (observed):

- `pnpm --filter @goat/mobile test` -> 908 files, 8,517 passed, 1 skipped (existing skip) at `c910053304`;
  `src/startupModuleGraph.test.ts` re-run green after `62cfd2fc92`.
- `src/startupModuleGraph.test.ts` fails on the baseline sources (all 18 guarded modules reported on startup) and
  passes after; `hermesRuntimeSafety.test.ts`, `reactCompilerCoverage.test.ts`, `dependency-graph.test.ts`,
  `metro.config.test.ts`, `AppSymbol.test.tsx` -> 5 files, 1,773 tests passed.
- New deterministic tests: `features/layout/deferredRouteScreen.test.ts`, `i18n/localeCatalogs.test.ts`,
  `lib/boundedLruCache.test.ts`, `lib/composerChipCache.test.ts`, `features/conversation-find/conversationFindCache.test.ts`,
  `state/thread-outbox-storage-parallel.test.ts`, `persistence/mobile-preferences.test.ts` (the two concurrency tests
  failed before lane A's change, reported by lane A). No wall-clock assertions.
- `pnpm -r --workspace-concurrency=1 typecheck`, `pnpm check:ratchets`, `pnpm check:parity`, `pnpm check:i18n`,
  `node scripts/check-discipline.ts f847896944 HEAD` -> all exit 0 (discipline: 0 findings; parity: 0 findings).

NOT RUN: on-device startup timing (no wall-clock measurement was taken; the module counts are static); a release
(Hermes bytecode) build on a simulator; Android emulator; Fast Refresh in a dev session.

## Open Gaps

1. KaTeX (621 KB) and `remark-math` still start with the app through `packages/v1/shared/src/markdownMath.ts`.
   Next step: a GOAT 1 package change that loads `remark-math` on first math range, owned by a v1 lane.
2. `apps/mobile/src/features/review/reviewModel.ts` interns review patch ids without a bound (lane B); a direct key
   broke the compact row-id invariant. Needs an identity design for live and revisited reviews.
3. No app-background flush of pending composer drafts was established (lane A). Check before relying on the
   200 ms debounce for crash safety.
4. Bundle bytes stay flat: deferring does not remove code from the single Hermes bundle. Byte cuts need code removal
   (dead routes, polyfills Hermes no longer needs).
5. Simulator proof for the PR is pending: this Mac has no Xcode, so it runs on a lane Mac with `GOAT Dev iPhone`.

2026-12-11: gaps 1-3 are closed by Mobile-Opt-3 (`2026-12-11-mobile-opt-3-perf-closeout.md`).
