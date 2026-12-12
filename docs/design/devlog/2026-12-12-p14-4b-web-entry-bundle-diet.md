# P14-4b: web entry bundle diet, PR 2

## Goal
Parse less JavaScript before the web app's first frame, on top of P14-4a (#5503), without changing what the first frame
draws: let the bundler drop unused contract code, move what only the threads screen draws into the threads route chunk,
load the terminal drawer, the Settings pages and the English strings no first frame names on demand, then lower the
entry guard's budgets to the new sizes and run the guard in Fast CI. TS-only.

## Baseline & Audit Evidence
- Base `origin/goat2` @ `81ceb9da6f` (P14-4a landed), `node apps/web/scripts/check-entry-bundle.mjs --report`: entry
  **9,508,674 B raw / 2,885,685 B gzip**; first frame bots 9,786,416 / 2,981,486, threads 9,918,217 / 3,028,229 B.
- Dominator tree of the static import graph from `index.html` (each module's "exclusive" bytes: what reaches the entry
  only through it): `surfaces.ts` held route-only lifts (`ThreadSidebarList` 446 KB rendered, `V1ThreadDetailsPopover`
  434 KB with Git actions, branch toolbar, open-in, PR rows and project scripts, `PersistentThreadTerminals` 255 KB
  with the Ghostty surface). About 60 of its exports were imported only by threads route modules.
- `three` was already outside the entry (its chunk loads with the device view); P14-4b only forbids it there.
- Package `sideEffects` measured one package at a time on top of contracts: `@goat2/contracts` -295,620 B raw,
  `@goat2/usage-model` a further -30,850 B, every other package under 2 KB. Flagging `@goat2/shared` (with the others)
  made rolldown split the entry into about 250 initial chunks and grow it to 9,299,739 B raw / 2,926,418 B gzip, so it
  stays unflagged.
- English catalog: 10,188 keys, 705,068 B of domain JSON. Entry modules, and keys workspace packages define (for
  example `@goat2/client`'s setup checklist and computer use view model), name keys in most domains, so at domain
  granularity a small part of English can load lazily.

## Decisions
- `packages/contracts/package.json` and `packages/usage-model/package.json` declare `"sideEffects": false`. Neither package has
  a module whose import matters for its effect alone (the only top-level statements other than declarations fill a
  module-local lookup map in `agentSurface/resolve.ts`); no workspace file imports either package for side effects.
  Mobile's Metro build does not tree-shake (no `EXPO_UNSTABLE_TREE_SHAKING`), desktop does not bundle them.
- `apps/web/src/surfaces.threads.ts` (seam list of `apps/web/v1-lift-manifest.json`): the lifts only the threads screen
  draws (thread sidebar, sidebar header and organize provider, the started thread's canvas, details provider and details
  control, agents details, new thread canvas, hero, toolbar and details toggle, side chat, thread shells) moved out of
  `surfaces.ts`, so they ride the threads route chunk that `main.tsx` already loads before the first render of a threads
  start (P14-4a). The threads first frame draws them as before; a bots start no longer parses them.
  `usePublishHostProjects` (Workspace) moved to `newThreadDraft.ts`. The details card stays first-frame code of the
  threads route: it is open inline by default (`DEFAULT_THREAD_PANEL_VISIBILITY.inlineOpen`), so deferring it would flash.
- Terminals (`terminal/deferredThreadTerminals.tsx`): the drawer and the panel/Space terminal view are one deferred
  chunk with Ghostty. A thread mounts the drawer only while its terminal is open and the drawer draws terminals only once
  the host lists them. `main.tsx` loads the chunk with the start route when a threads start draws a terminal: the start
  thread's drawer is open in the persisted state, or a restored Space holds a terminal pane (`preloadStartTerminals`;
  the Spaces key lives in `mux/spacesStorageKey.ts` so the entry does not load the Spaces store). Otherwise the chunk
  loads with the idle preload after the first frame. The drawer and the panel are two deferred surfaces over that chunk,
  each with its own loaded state, so the start preload settles both (code review round 2: preloading the drawer alone
  left a restored Space pane empty for one commit). The thread id check and the Spaces check are separate, so a stored id
  that is not a valid `ThreadId` does not hide a Space pane. A chunk that fails shows `DeferredLoadFailedNotice` with
  a retry.
- Project scripts: `terminal/ThreadProjectScriptsControl.tsx` holds v1's control (with its script editor), so
  `terminal/projectScripts.tsx`, whose hooks every thread view runs, no longer imports it. The test-only
  `V1ThreadProjectScripts` wrapper became `src/test/projectScriptsHarness.tsx` (no new orphan export).
- Settings (`settings/SettingsRouteContent.tsx`): each of the 13 page modules loads on demand. A page whose chunk has
  not arrived renders through `React.lazy` in the route's existing `Suspense`, which shows the route placeholder and
  holds back `LazyRouteLoaded` until the page commits, so the route's chunk reload guard stays set and a chunk that
  fails reloads once, then shows the route's error with Reload (code review round 1, both reviewers: the first version
  used `deferredSurface`, which does not suspend, so `LazyRouteLoaded` cleared the guard and a failing page reloaded
  forever). A page the idle preload already loaded renders at once; the element type is fixed per mount.
  After that one reload a failed page keeps its error until Reload, as every lazy route does. A fresh `React.lazy` per
  failure (suggested in round 2) was tried and loops: a suspended mount that never committed runs its `useState`
  initializer again on each retry, so it fetched again on every rejection (125,763 fetches in 50 ms in the test below).
- English (`i18n/coreCatalog.ts`, `i18n/groups/*.ts`): the entry bundles every English domain file except four lazy
  groups: `settings` (Settings pages, search index, source control, passkeys, setup checklist), `devices` (device
  view, device settings, device sign-in), `bot` (`settings.bot`) and `help`: 10 domain files, 71,034 B of JSON. A group
  module registers its strings (`registerWebStrings`) when imported, and the screens that name its keys import it first.
  `WebTranslationKey` is still `keyof` the generated full `en.ts` (type-only import); the eight other languages still
  load as one chunk each, and English still shows until a language's chunk arrives. Two proofs:
  `i18n/catalogGroups.test.ts` on the source graph (static and literal `import()` edges: every module naming a lazy
  key, literal or literal prefix or template head, loads only after its group from every place it can load; a dynamic
  root inherits what every importer's loads guarantee and nothing when no live module imports it), and the entry guard
  on the real build (the entry closure names no lazy key or lazy-only prefix, which also covers keys workspace packages
  define). The guard found 114 `settings.computerUse` and `settings.devices` keys from `@goat2/client` in the entry, so
  those domains, `settings.permissions`, `usage`, `settings.voice` and `welcome` stay core. A key without English text
  logs once and shows the key instead of throwing. Tests register every group in their setup
  (`src/test/registerWebCatalogGroups.ts`); the two proofs cover the app.
- Guard (`apps/web/scripts/check-entry-bundle.mjs`): budgets lowered to this PR's head plus about 1% (entry 8,118,000 /
  2,460,000 B; first frame 9,636,000 / 2,960,000 B); a new start state "threads with a terminal drawer"; a start route
  found in a shared chunk without a facade counts (the terminal chunk is one: the right panel imports it statically);
  the lazy English check above; `ENTRY_FORBIDDEN_MODULES` (`apps/web/entryIsolation.ts`) names the terminals and
  Ghostty, the threads-only lifts with Git, branch, PR, open-in and project script controls, the Settings router and
  pages, the device view and `three`, and the lazy English groups and `translations/en.ts`. Fast CI's "Fast TypeScript
  checks" job runs the guard's node tests, the guard, `src/test/entryIsolation.test.ts` and `src/i18n/catalogGroups.test.ts`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `perf/p14-4b-web-entry-bundle-diet` | P14-4b lane | web entry diet PR 2, TS-only | from `81ceb9da6f`, merged `origin/goat2` @ `d85132c38a`, then @ `77c709d45c` (2026-12-12), PR #5520 |

## Verification Proofs
Bundle, `node apps/web/scripts/check-entry-bundle.mjs` in this worktree (observed, same machine; before = `81ceb9da6f`,
after = `81aadf1422`, every change of this PR on the same base):

| Metric | Before | After | Change |
|---|---|---|---|
| Entry JS raw / gzip | 9,508,674 / 2,885,685 B | 8,031,809 / 2,433,528 B | -15.5% / -15.7% |
| First frame, bots | 9,786,416 / 2,981,486 B | 8,340,817 / 2,538,674 B | -14.8% / -14.9% |
| First frame, bots with a worker panel | 9,812,263 / 2,990,347 B | 8,366,666 / 2,547,549 B | -14.7% / -14.8% |
| First frame, bots with a split thread | 9,859,003 / 3,008,956 B | 9,346,002 / 2,867,566 B | -5.2% / -4.7% |
| First frame, threads | 9,918,217 / 3,028,229 B | 9,390,169 / 2,882,538 B | -5.3% / -4.8% |
| First frame, threads with a terminal drawer | 9,918,217 / 3,028,229 B | 9,534,710 / 2,927,956 B | -3.9% / -3.3% |
| Settings > General opened (route + page chunks) | 1,488,100 B | 392,786 B | -73.6% |

After merging `origin/goat2` @ `d85132c38a` (10 commits, no conflicts) and the round 2 fixes (PR head): entry
8,037,456 / 2,435,221 B, first frames bots 8,346,441 / 2,540,353, worker panel 8,372,291 / 2,549,191, split thread
9,351,604 / 2,869,532, threads 9,395,799 / 2,884,478, threads with a terminal drawer 9,540,330 / 2,929,976 B;
Settings > General 392,803 B. Against the base that is entry -15.5% raw / -15.6% gzip.
After merging `origin/goat2` @ `77c709d45c` (thread popouts #5512, async process runner #5511, multi-machine Add
Project #5528 and others; one conflict in `threads/ThreadMode.tsx` imports, and the new popout route takes
`ThreadHeaderBreadcrumb` from `surfaces.threads.ts`): entry 8,058,402 / 2,442,075 B, first frames bots 8,367,386 /
2,547,117, worker panel 8,393,235 / 2,555,994, split thread 9,374,764 / 2,876,449, threads 9,419,586 / 2,891,725,
threads with a terminal drawer 9,564,162 / 2,937,270 B, 0 lazy English keys in the entry. The landed features add
20,946 B raw / 6,854 B gzip to the entry; the budgets hold, unchanged.
The series target (6,500,000 / 2,000,000 B) is not reached: what stays in the entry is what both start modes draw
(timeline, composer, markdown, React, Base UI, contracts, client). Moving it into a shared route chunk would lower the
entry number without lowering any first frame, so it was not done.
- Guard RED on the base sources with this branch's guard, list and budgets (`git checkout origin/goat2 -- apps/web/src
  packages/contracts/package.json packages/usage-model/package.json`, run the guard, check out HEAD again): exit 1, 39
  forbidden module ids in the entry closure (Ghostty, the terminals, Details, Git and branch controls, open-in, project
  scripts, thread sidebar, new thread surfaces, side chat, `translations/en.ts`, `AboutSettingsPage`) and every budget
  over. The lazy English check is RED on the review-1 grouping (114 keys, exit 1) and GREEN now (0). GREEN on the head.
- Settings page chunk: `SettingsRouteContent.test.tsx` "keeps a page's chunk reload guard until that page's own chunk has
  loaded and the page committed" fails on the `deferredSurface` version (guard cleared: expected null to be '1') and
  passes now. "a page whose chunk fails shows the route's error once its one reload is spent, and does not fetch again
  in a loop" fails on the fresh-wrapper variant above (the error never shows) and passes now.
- Start terminals: `src/terminal/deferredThreadTerminals.test.tsx` writes a real `serializeSpaces` Space with a
  terminal pane and renders each deferred surface once with `renderToStaticMarkup` (no effects: the first commit). On
  the drawer-only preload it fails 2 of 4 (the panel's first render is empty, expected '' to be '<p>panel</p>'; a blank
  stored thread id hides the Space, expected false to be true) and passes 4/4 now, with an open drawer, another thread's
  open drawer and a bots start as the other cases.
- Light and Dark screenshots (1440x900, prototype builds, demo host) of the bots start, a threads start with an open
  thread and its details card, the opened terminal drawer, and Settings > General: base `81ceb9da6f` and head are
  identical in 5 of 8 captures; the other three differ in 49-68 pixels on the animated bot faces and running spinners.
- `e2e/lazy-production-audit.spec.ts` against both prototype builds (its first test, which reads `apps/web/dist` from a
  prototype build, excluded): the base fails 54 of 98 (the spec still names Settings items such as "Bots" and
  "Channels" from before the 13-page Settings); before the review fold the head failed 5 more, all chunk failure
  recoveries on Settings pages, which is the round 1 P1. After the fold the head fails 54 of 98 too. Three
  "failed route chunk can recover" Settings pages fail on each side and they differ (head: Computer use, Memory,
  Developer; base: Notifications, Providers, Storage), all at the same step (the error alert shows, then no Retry button
  within 5 s), so that step is timing-dependent on both builds.
- `node --test apps/web/scripts/check-entry-bundle.test.mjs` 11/11; `src/i18n/catalogGroups.test.ts` 4/4;
  `src/test/entryIsolation.test.ts` 2/2; `src/terminal/deferredThreadTerminals.test.tsx` 4/4.
- Final gates on the PR code (`cad7fb7b6a`; the devlog commit after it changes no code): `pnpm -r typecheck` exit 0;
  `pnpm --filter @goat2/web build` exit 0; `pnpm --filter @goat2/web test` 1,154 files, 7,821 passed, 1 skipped;
  `pnpm check:i18n` (10,216 keys, 0 missing), `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`,
  `scripts/check-frontend-layers.py`, `scripts/check-workflow-pins.py` and `actionlint` clean.
  `pnpm --filter @goat2/web test:browser`: 181 of 183 files, 912 of 914 tests. `perf/subagentsScale.browser.test.tsx`
  failed under load and passes alone. `browser/RemoteBrowserInteractive.browser.test.tsx` fails 4 of 5 runs alone on
  the head and 3 of 5 on `origin/goat2` @ `d85132c38a`: its "window gone" event reaches a preview subscription that
  was already replaced, so the view stays on "Connecting". It is flaky on the base too.
- Light and Dark captures of the final prototype build (bots start, a restored thread with its details card, a
  restored open terminal drawer, Settings > General): no page or console errors in any of the 8.
- Reviews: code review round 1, Codex `xai/grok-4.7` xhigh FAIL (P1 Settings page reload loop; P2 Fast CI did not run
  `catalogGroups.test.ts`, hosted drawer pop-in; P3 vacuous fixpoint for importer-less roots) and Opus NEAR-PASS (P1 the
  same loop; P1 the `file-lines-over-1000` ratchet on a test; P2 Space terminal panes not preloaded; P3 over-broad drawer
  preload, keys `@goat2/client` defines in the entry, welcome group in every first frame, stale records). All P1s and
  the P2s and P3s above folded except the hosted drawer pop-in (Open Gaps).
- Round 2: Grok FAIL (P1 a restored Space pane still first-painted empty, since only the drawer surface was preloaded;
  P3 a thread id that throws also skipped the Spaces check; P3 a cycle of dynamic-import roots keeps every group in the
  i18n graph test) and Opus PASS (P3 a failed Settings page stays failed until Reload; P3 no test for the start
  terminal preload; P3 note what the lazy-key check cannot see; P3 say why Fast CI runs the two source-graph tests). The
  P1 and the first Grok P3 are fixed with the test above; the Opus notes are folded except the failed-page refetch, which
  loops (Decisions); the root cycle is an Open Gap.

## Open Gaps
1. A terminal drawer opened before its chunk arrived (before the idle preload finished) shows nothing for the moment the
   chunk takes; on the hosted origin, which paints its sign-in gate first and does not wait for routes, a drawer the
   persisted state has open can appear a commit after the threads route.
2. The lazy English groups are domain-granular: entry modules and packages still name a few keys in large domains
   (`desktop`, `fleet`, `providers`, `settings.memory`, `settings.computerUse`), which keeps those domains in core.
3. Opening Settings fetches the route chunk, then the page chunk; nothing preloads Settings on hover or intent.
4. `e2e/lazy-production-audit.spec.ts` fails 54 of 98 on the base (stale Settings names); it is not run by CI.
5. `scripts/unwired-seams-baseline.json` still lists `V1ThreadTerminal.tsx#V1ThreadProjectScripts` (now gone; the audit
   passes and suggests `--update-baseline`), and `docs/PROVENANCE.md` still describes the old wrapper; both are outside
   this lane's files.
6. `catalogGroups.test.ts` starts every dynamic-import root with all groups and narrows to what its importers
   guarantee, so a cycle of dynamic roots would keep every group; the current graph has none.
7. A Settings page whose chunk fails again after its one reload stays failed in that session until Reload.
8. `RemoteBrowserInteractive.browser.test.tsx` is flaky on `origin/goat2` (above); not this lane's code.

