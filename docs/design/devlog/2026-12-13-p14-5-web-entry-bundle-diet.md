# P14-5: web entry bundle diet, PR 3

## Goal
Cut what the web app parses before `main.tsx` runs, on top of P14-4b (#5520): from about 8.05 MB raw toward
**<= 5,000,000 B raw**, without a larger or slower first frame, without render flicker and without a missing-key flash
in any of the 9 languages, then lower the entry guard's budgets to the new sizes. TS-only, `apps/web` (plus the
OS side-effect allowlist entry that follows `openExternalUrl`). Class C3: module boundaries across the web app's seam
barrel and the Fast CI guard; no wire contract, persisted state, permission or dependency changes.

## Baseline & Audit Evidence
- Pinned base `origin/goat2` @ `a99696f0cc` (lane start), observed with
  `node apps/web/scripts/check-entry-bundle.mjs --report`: entry closure **8,059,638 B raw / 2,442,268 B gzip**
  (`index` + `rolldown-runtime`, 2,750 modules, 14.55 MB rendered before minify).
- Dominator tree of the entry's static import graph (rendered bytes each module alone holds in the entry):
  `apps/web/src/surfaces.ts` held 8.84 of 14.55 MB. Only 15 entry modules import it (`main.tsx`, `app/AppRoot.tsx`,
  `app/Workspace.tsx`, `app/rail.tsx`, `shell/TopBar.tsx`, `ui-state/v1ShortcutsDispatch.ts`, `bot-home/Face.tsx`,
  `inbox/InboxBridge.tsx`, `notifications/ThreadNotifications.tsx`, ...) for about 100 of its exports: appearance,
  keybindings, i18n and tooltip providers, rail controls, right panel toggles, deferred dialogs, root coordinators.
  The conversation code that only route chunks draw (timeline 1.37 MB, Markdown pipeline with `rehype-raw`/`parse5`,
  composer with TipTap and ProseMirror, `@legendapp/list`, model picker, chart, live visual and MCP app frames) was in
  the entry only because the barrel was.
- After the barrel split three chains still pulled heavy code in (observed with `--why`):
  `composer/composerDraftStore.ts` -> `composerContextRecords.ts` -> `composerChipNodes.tsx` -> `@tiptap/core` and
  ProseMirror; `sidebar/threadMenu.ts` (for the copy-thread shortcut) -> `packages/shared/src/threadLinks.ts`, whose
  module builds its remark parsers at load (`unified().use(remarkParse).use(remarkGfm)`), so remark, micromark and
  mdast came along.
- Merged base for the final numbers: `origin/goat2` @ `e4d2a513d2` (P15-10 feature slots, P15-2 pasted text and others
  landed meanwhile): entry **8,050,796 / 2,439,296 B**.

## Plan and audit
Plan (devlog plan unit, A-gate by Codex `gpt-6.1-terra` xhigh): (1) a shell seam for what entry modules use;
(2) entry chain cuts found with `--why`; (3) a start-route preload only if timing showed a regression; (4) lazy
English domains under strict rules; (5) per-state guard budgets. Round 1 FAIL (P1: seam identity and init order, route
placeholders outside the routes, an unconditional HTML preload, blind spots of the lazy English proof, one shared
first-frame ceiling), round 2 FAIL (P1: controlled delayed and failed chunk sequences, computed translation keys),
round 3 PASS. The folds are the proofs listed below.

## Decisions
- **Shell seam** `apps/web/src/surfaces.shell.ts` (new seam file, `v1-lift-manifest.json`): every export an entry
  module uses is defined there once, moved from `surfaces.ts` with its imports and comments, including
  `DEFERRED_SURFACES` / `preloadDeferredSurfaces`, each deferred surface and dialog, `Goat2BrowserHost`, and the shared
  V1 location behind `setV1Location` / `setV1Navigator`. `surfaces.ts` re-exports those names explicitly, so its ~90
  lazy importers are unchanged and get the same objects. The 15 entry importers import the shell. `entryIsolation.ts`
  forbids `src/surfaces.ts`, the timeline, `ChatMarkdown`, the composer and chip nodes, `sidebar/threadMenu.ts`,
  `packages/shared`'s Markdown pipeline and thread links, TipTap, ProseMirror, `@legendapp/list`, `parse5`,
  `rehype-raw`, `remark-gfm` and `micromark` in the entry; the build (`vite-plugin-entry-isolation.ts`) and
  `src/test/entryIsolation.test.ts` both enforce it. Nothing outside the routes became lazy: what moved was only reached
  through route or lazy chunks already.
- **Chain cuts**: `composer/composerChipLinks.ts` holds the chip link string helpers (no TipTap) that the draft store's
  context records need; `sidebar/threadLinkMarkdown.ts` holds `threadLinkMarkdown` for the copy-thread shortcut and
  writes a local thread's link itself, which `sidebar/threadLinkMarkdown.test.ts` keeps equal to packages/shared
  `formatThreadLink` (brackets, backslashes, line breaks, empty titles, parentheses in ids).
- **One real first-frame cut**: the project script editor dialog that a thread's details card mounts closed is a
  `deferredDialog` (`deferredProjectScriptEditorDialog.ts`, idle preload in the shell, P14-4a's pattern), with its
  model and action icon split into `projectScriptEditorModel.tsx`. It takes about 58 KB rendered out of every threads
  first frame.
- **No start-route preload**: timing on prototype builds shows the head reaching its first commit, first contentful
  paint and route content sooner than the base in every start state (below), so no `modulepreload` was added.
- **No English domain moved** (plan step 4 measured, not built): the core English catalog stays in the entry. With the
  conversation code gone, 52 core domain files (129 KB of JSON) are named by no entry module, but 42 of them are drawn
  by the first-frame routes (timeline, mux, composer details, rollback, ...) and the brief keeps those core; the rest
  that only non-first-frame screens name add up to about 6 KB (`botFace`, `newBot`, `routines`, `relay`, `shortcuts`,
  `terminal`, ...). The large non-critical domains (`desktop` 35 KB, `fleet` 32 KB, `settings.memory` 28 KB,
  `providers` 25 KB, `settings.slack` 25 KB, `settings.general` 22 KB, `pullRequestPanel` 21 KB, ...) are each named
  by a few entry keys (desktop update banners, the memory dream review, `i18n/hostErrors.ts`, snooze presets, rail
  labels), and a key's domain file is fixed by its dotted prefix (`scripts/lib/web-i18n-layout.ts`), so they cannot
  move without moving that entry code first. New groups for 6 KB were not worth the proof surface. The guard still
  reports 0 lazy English keys in the entry.
- **Guard** (`apps/web/scripts/check-entry-bundle.mjs`): `ENTRY_BUDGET` 4,877,000 / 1,428,000 B (was 8,118,000 /
  2,460,000 B); `FIRST_FRAME_BUDGETS` gives each start state its own ceiling at its head plus about 1%, never above
  P14-4b's single 9,636,000 / 2,960,000 B ceiling (`threads with a terminal drawer` keeps exactly that one); a state
  without a ceiling fails (`firstFrameBudgetProblems`, node test). `SERIES_TARGET` is P14-5's goal, 5,000,000 B.
- **Known cost: gzip of the first frame +0.43% to +0.66%.** Raw first-frame JS is lower than the base in every state, but
  splitting what used to be one entry file into the entry plus route-shared chunks costs per-file compression context
  (each chunk gzips alone; the route chunks now import a few hundred bindings from the entry). This was measured against
  the timing that matters for the first frame (below), which improves; the per-state ceilings lock the new numbers.
  A rolldown `codeSplitting` group that merged the route-shared modules into one chunk was tried and dropped: it grew
  every first frame by about 800 KB (it captured modules tree-shaking had dropped).
- **CSS moved with its modules.** The entry stylesheet shrinks from 766,808 to 736,690 B (prototype builds): the CSS of
  moved modules (the artifact viewer and dock styles, 29,793 B, and 327 B of dock rules) now ships as the route chunks'
  stylesheets, which Vite's preload helper loads before the route chunk's import resolves, so a route never renders
  without them. They now come after the entry stylesheet in the cascade; their selectors are scoped and the captures
  below are pixel identical.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/c7dbc1c6` | P14-5 lane | web entry diet PR 3, TS-only | from `a99696f0cc`, merged `origin/goat2` @ `e4d2a513d2` and `39158532b9`; PR head in the PR (2026-12-13) |

## Verification Proofs
Bundle, `node apps/web/scripts/check-entry-bundle.mjs` (observed, same machine; base = `origin/goat2` @ `39158532b9`
sources, head = `b10afb4bec`, this branch merged with that base; raw / gzip B):

| Metric | Base | Head | Change |
|---|---|---|---|
| Entry JS | 8,060,384 / 2,442,568 | 4,841,294 / 1,417,856 | -39.9% / -42.0% |
| First frame, bots | 8,369,709 / 2,547,854 | 8,366,689 / 2,564,551 | -0.04% / +0.66% |
| First frame, bots with a split thread | 9,382,191 / 2,879,190 | 9,367,601 / 2,891,528 | -0.16% / +0.43% |
| First frame, bots with a worker panel | 8,395,558 / 2,556,725 | 8,392,607 / 2,573,406 | -0.04% / +0.65% |
| First frame, threads | 9,426,648 / 2,894,163 | 9,412,300 / 2,906,596 | -0.15% / +0.43% |
| First frame, threads with a terminal drawer | 9,571,604 / 2,939,762 | 9,557,497 / 2,952,391 | -0.15% / +0.43% |

On the first merge (base `e4d2a513d2`, head `9aeef64dd3`) the same rows were entry 8,050,796 / 2,439,296 -> 4,832,843 /
1,414,589 B and first frames -0.04% to -0.17% raw, +0.39% to +0.63% gzip.

Timing (a scratch Playwright harness, not committed: Chromium headless, prototype builds of base `e4d2a513d2` and head
served by one local HTTP/1.1 static server on the same machine, a new browser context per run so caches are cold, 4x CPU
throttle through CDP and no network throttling, base and head interleaved; ms from navigation start). Head =
`0784311edb`, quiet machine (load average 3 to 6, MAD at most 12 ms), 41 runs per build and start state (21 hosted):

| Start | Mark | Base median / p90 | Head median / p90 | Change (median) |
|---|---|---|---|---|
| bots (`?fake=2R-1`) | route content | 1,285 / 1,360 | 1,221 / 1,289 | -5.0% |
| bots | first `#root` commit | 967 | 897 | -7.2% |
| bots | first contentful paint | 1,168 | 1,100 | -5.8% |
| threads (`?fake=1NEM-1`) | route content | 1,138 / 1,179 | 1,067 / 1,183 | -6.2% |
| threads | first contentful paint | 1,484 | 1,416 | -4.6% |
| hosted build (`VITE_GOAT2_HOSTED=1`) | sign-in gate | 823 | 638 | -22.5% |

Two earlier runs (21 runs each): on `a6552fd439` the head was faster by the same margins (bots route -5.3%, threads
-6.0%, hosted gate -24.8%); one run taken while other suites loaded the machine (MAD 111 to 134 ms) had bots route +5.3%
and threads -1.2%, both inside the plan's noise rule (a regression is a head median above base median + max(3%, 2 x MAD)).
No run breaks that rule. Load sequences were the same on both builds in every run: bots `root+bot panel skeleton > route
content` with the route chunk loaded before the first commit (the bot panel skeleton is the panel's data placeholder),
threads `root+route content` in the first commit, hosted `root+gate`. No console errors.

Controlled sequences (3 runs per build and start, no CPU throttle): the start route chunk (`BotChat` / `ThreadMode`)
delayed 500 ms gives the normal path on both builds (no route placeholder; the route in the first commit); delayed 3.5 s
gives the timeout path on both (the route placeholder, then the route); a hosted build with every chunk delayed 500 ms
paints the gate first on both. Delaying every chunk response by 500 ms over HTTP/1.1 (six connections) also sends both
builds down the timeout path, and there the head's route arrives later (bots 4.4 s against 2.5 s), because its first
frame is 38 to 57 chunk requests against 16 to 35: a cost on a high-latency HTTP/1.1 link, which neither the desktop
app (loopback) nor the hosted origin (HTTP/2) has. The route chunk answering 503 makes both builds reload in a loop (34
loads in 6 s on the base, 44 on the head): an existing bug, see Open Gaps.

- RED before GREEN, on the pinned base's sources with this branch's guard, isolation list and budgets
  (`git checkout a99696f0cc -- apps/web/src`, keeping the new `src/test/entryIsolation.test.ts`, then back to HEAD):
  `entryIsolation.test.ts` fails 2 of 2 (`main.tsx -> surfaces.ts`, `... -> timeline/V1ThreadTimeline.tsx`,
  `... -> composer/V1ThreadComposer.tsx`, ...; no `surfaces.shell.ts`), and the guard fails with 67 forbidden module
  ids in the entry closure (TipTap, ProseMirror, `composerChipNodes.tsx`, `remark-gfm`, `threadLinks.ts`,
  `threadMenu.ts`, `@legendapp/list`, `rehype-raw`, the Markdown pipeline, `ChatMarkdown`, the timeline, the
  composer) and an 8,055,195 B entry over the 4,877,000 B budget. On the head both pass (2/2; "entry bundle check passed").
- `node --test apps/web/scripts/check-entry-bundle.test.mjs`: 14/14 (new: per-state ceilings, a state without one fails,
  every start state has a ceiling).
- Seam identity: `src/surfaces.shell.test.ts` 2/2 (every one of the shell's 100+ exports is the barrel's same object; a
  V1 location set through the shell is the one a navigator installed through the barrel resolves a hash-only
  navigation against). `src/sidebar/threadLinkMarkdown.test.ts` 2/2.
- Init order: of the 1,106 modules that left the entry (657 app and package sources), the ones with top-level statements
  that are not declarations register syntax highlighter extensions (`lib/syntaxHighlighting.ts`,
  `lib/readableSyntaxTheme.ts`, `packages/client-runtime/src/assemblyHighlighting.ts`), inject the Pierre icon sprite
  (`components/chat/PierreEntryIcon.tsx`) or clear their own cache on hosted sign-out
  (`assets/longLivedAssetUrls.ts`); each serves only code that now loads with it, so nothing the entry runs before a
  route depends on them (observed with a script over the two build reports, inferred from reading each module).
- English: `pnpm check:i18n` exit 0; `src/i18n/catalogGroups.test.ts` 4/4; the guard names 0 lazy English keys in the
  entry. Nine languages (Playwright `locale` = en-US, de-DE, es-ES, fr-FR, ja-JP, ko-KR, pt-BR, ru-RU, zh-CN) x {bots
  start, threads start, Settings > General} on the head prototype build, cold contexts, scanned at 300 ms, 1.5 s and
  settled: 27/27 with no "no English text" console error and no visible text, `aria-label`, placeholder or title equal
  to a catalog key; again 27/27 with every language catalog chunk delayed 2 s (English fallback while it loads); the
  base build 27/27 as well.
- Captures: Light and Dark, 1440x900, reduced motion, fixed clock, base and head prototype builds: bots start, a threads
  start with its open thread, Settings > General and a restored Space with a terminal pane: all 8 pairs are pixel
  identical (0 differing pixels), no console errors.
- Gates on the branch: `pnpm -r typecheck` exit 0 (after the first merge; `apps/web` `tsc` exit 0 again after the
  second); `pnpm check:ratchets` exit 0 (after moving the two new modules out of `src/components`, whose file count is a
  countdown, and the `openExternal` allowance to `surfaces.shell.ts`); `pnpm check:frontend`, `pnpm check:parity`,
  `pnpm check:i18n`, `node scripts/check-discipline.ts origin/goat2 HEAD`, `scripts/check-frontend-layers.py` and
  `pnpm lint:oxlint` exit 0 (oxlint warnings only, none in changed files). `node apps/web/scripts/check-web-flat.mjs`
  exits 1 on four Tailwind findings in files this branch does not touch (`NewFolderField.tsx`,
  `ComposerSuggestionGhost.tsx`, `FleetMachineSshRecovery.tsx`, `ForgeListViewSwitch.tsx`); `origin/goat2`'s sources
  give the same four. `pnpm --filter @goat2/web test` (unit and unit-compiled) on `b10afb4bec`: 1,177 files, 7,969 passed, 1 skipped.
  `pnpm --filter @goat2/web test:browser`: 190 of 193 files, 969 of 972 tests; the three failures (`V1ThreadDetailsPopover`, `V1FilesSurface`, `V1ThreadRightPanel` browser tests, polls that timed out while the suite loaded the machine) pass 61/61 alone, twice. Before the second merge it was 933 of 934, the one failure (`remoteAddProject`) passing 3/3 alone.
- C-gate (independent, read-only, on `8867e9b94a`): Codex `xai/grok-4.7` xhigh PASS (P0 0, P1 0, P3 3: a stale timing
  sentence, the guard comment's pre-merge entry size, a leftover barrel mock); Codex `anthropic/claude-opus-5-5` xhigh
  NEAR-PASS (P0 0, P1 0, P2 1: record the standard checks and NOT RUN lines; P3 7: the same comment and mock, blank-line
  runs left by the moves, two comments naming `surfaces.ts` for the idle preload, `rail.tsx`'s type import, say that the
  timing has no network throttling, say that CSS moved). All folded in `0784311edb` and this entry.

NOT RUN: Rust, Go and mobile checks (no file under `crates/`, `pen/`, `packages/` or `apps/mobile/` changes); the
`apps/web/e2e` Playwright specs (`lazy-production-audit.spec.ts` fails 54 of 98 on the base already, P14-4b; the 9-locale
and lazy route coverage ran through the scratch harness above instead); a packaged desktop app or a deployed hosted
origin (the prototype and hosted prototype builds stand in); network throttling over HTTP/2.

## Open Gaps
1. **A start route chunk that keeps failing reloads the page in a loop** (existing on `origin/goat2`, same on this
   branch): serve `BotChat-*.js` as 503 and `?fake=2R-1` reloads 34 times in 6 s with an empty page, although the
   `goat2:chunk-reload` guard key is set. Next: a lane on `components/LazyRouteBoundary.tsx` and `main.tsx`'s start route
   path, with this repro as its RED test.
2. **First-frame gzip +0.43% to +0.66%** (raw lower in every state, measured time lower): the cost of splitting the old
   entry into the entry plus route-shared chunks. The next cuts that would pay it back are real first-frame cuts:
   route chunks import the whole `surfaces.ts` barrel, so a bots first frame also parses exports only threads or
   Settings use (a per-route barrel split, as `surfaces.threads.ts` did in P14-4b), the model picker's popup body (83 KB
   rendered), and `rehype-raw` with `parse5` (285 KB rendered) only for Markdown that holds raw HTML.
3. **English stays one core catalog** (663 KB rendered in the entry): domain files are fixed by key prefix, and entry
   modules still name a few keys in each large non-critical domain (desktop update banners, the memory dream review,
   `i18n/hostErrors.ts`, snooze presets, rail labels). Moving that entry code first, then the domains, is the next step.
4. **Many chunk requests on a high-latency HTTP/1.1 link**: the head's first frame is 38 to 57 requests against 16 to 35.
   Neither the desktop app (loopback) nor the hosted origin (HTTP/2) is such a link; a deployment that is would see it.
5. Browser tests that poll layout (`V1ThreadDetailsPopover`, `V1FilesSurface`, `V1ThreadRightPanel`, `remoteAddProject`) timed out once each in a full browser suite under load and pass alone; not this branch's code.
