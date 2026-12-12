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
  with the Ghostty surface). Of its consumers, about 60 exports were imported only by threads route modules
  (`threads/ThreadMode.tsx`, `threads/thread-mode/*`).
- `three` was already outside the entry (its chunk loads with the device view); P14-4b only forbids it there.
- Package `sideEffects` measured one package at a time on top of contracts: `@goat2/contracts` -295,620 B raw,
  `@goat2/usage-model` a further -30,850 B, every other package under 2 KB. Flagging `@goat2/shared` (with the others)
  made rolldown split the entry into about 250 initial chunks and grow it to 9,299,739 B raw / 2,926,418 B gzip, so it
  stays unflagged.
- English catalog: 10,188 keys, 703 KB of domain JSON. Entry modules name keys in most domains (the composer's slash
  menu alone names a dozen settings domains), so at domain granularity about 146 KB of English can load lazily; a
  second-segment refinement (`fleet.remoteMcp` and the like, allowed by the layout tool) would free about 49 KB more
  for 9 new files per split, so it was not done.

## Decisions
- `packages/contracts/package.json` and `packages/usage-model/package.json` declare `"sideEffects": false`. Neither package has
  a module whose import matters for its effect alone (scanned: top-level statements other than declarations are a
  module-local lookup map in `agentSurface/resolve.ts`); no workspace file imports either package for side effects.
  Mobile's Metro build does not tree-shake (no `EXPO_UNSTABLE_TREE_SHAKING`), desktop does not bundle them.
- `apps/web/src/surfaces.threads.ts`: the lifts only the threads screen draws (thread sidebar, sidebar header and
  organize provider, the started thread's canvas, details provider and details control, agents details, new thread
  canvas, hero, toolbar and details toggle, side chat, thread shells) moved out of `surfaces.ts`, so they ride the
  threads route chunk that `main.tsx` already loads before the first render of a threads start (P14-4a). The threads
  first frame draws them exactly as before; a bots start no longer parses them. `usePublishHostProjects` (Workspace)
  moved to `newThreadDraft.ts` so the entry does not load the hero for it. The details card stays first-frame code
  of the threads route: it is open inline by default (`DEFAULT_THREAD_PANEL_VISIBILITY.inlineOpen`), so deferring its
  content would flash.
- Terminals (`components/deferredThreadTerminals.tsx`): the drawer and the panel/Space terminal view are one deferred
  chunk with Ghostty. A thread mounts the drawer only while its terminal is open and the drawer draws terminals only
  once the host lists them; `main.tsx` loads the chunk with the start route when the persisted terminal state has a
  drawer open (`preloadOpenTerminals`), so that first frame draws it as before, and `surfaces.ts` adds both views to
  the idle preload after the first frame. A chunk that fails shows `DeferredLoadFailedNotice` with a retry in place.
- Project scripts: `terminal/ThreadProjectScriptsControl.tsx` holds v1's control (with its script editor), so
  `terminal/projectScripts.tsx`, whose hooks every thread view runs, no longer imports it. The test-only
  `V1ThreadProjectScripts` wrapper became a local helper in its two tests (no new orphan export).
- Settings (`settings/SettingsRouteContent.tsx`): each of the 13 page modules loads on demand (`deferredSurface` with
  the route's `RouteSuspenseFallback` as its placeholder, so opening Settings shows one loading state); the other pages
  load when idle once the Settings chunk loaded; a page chunk that fails throws to the route's error boundary as a lazy
  route does. Opening Settings > General loads 323,396 + 110,285 B instead of 1,488,100 B (-71%).
- English (`i18n/coreCatalog.ts`, `i18n/groups/*.ts`): the entry bundles every English domain file except five lazy
  groups (`settings`, `devices`, `bot`, `help`, `welcome`: 14 domain files, 113,780 B of JSON; `usage` and
  `settings.voice` stayed core because entry modules name their keys); a group module registers its strings
  (`registerWebStrings`) when imported, and the screens that name its keys import it first. `WebTranslationKey` is still
  `keyof` the generated full `en.ts` (type-only import); the eight other languages still load as one chunk each, and
  English still shows until a language's chunk arrives. `i18n/catalogGroups.test.ts` proves on the source graph (static
  and literal `import()` edges) that every module naming a lazy key (literal, or literal prefix or template head) loads
  only after its group from every place it can load (the entry, or any dynamic import root, where a root inherits what
  every importer's loads guarantee), that `coreCatalog.ts` leaves out exactly the groups' domains, and that no runtime
  module imports `translations/en.ts` or a lazy domain file directly (`providers/defaultSelection.ts` now reads its two
  English reasons through `englishWebText`). A key without English text logs once and shows the key instead of
  throwing. Tests register every group in their setup (`src/test/registerWebCatalogGroups.ts`).
- Guard (`apps/web/scripts/check-entry-bundle.mjs`): budgets lowered to this PR's AFTER plus about 1% (entry
  8,070,000 / 2,447,000 B; first frame 9,593,000 / 2,948,000 B); a new start state "threads with a terminal drawer";
  a start route found in a shared chunk without a facade counts (the terminal chunk is one: the right panel imports
  it statically); `ENTRY_FORBIDDEN_MODULES` (`apps/web/entryIsolation.ts`) names the terminals and Ghostty, the
  threads-only lifts with Git, branch, PR, open-in and project script controls, the Settings router and pages, the
  device view and `three`, and the lazy English groups and `translations/en.ts`. Fast CI's "Fast TypeScript checks"
  job runs the guard's tests and the guard (step "Check the web entry bundle").

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `perf/p14-4b-web-entry-bundle-diet` | P14-4b lane | web entry diet PR 2, TS-only | from `81ceb9da6f` (2026-12-12) |

## Verification Proofs
Bundle, `node apps/web/scripts/check-entry-bundle.mjs` (observed, same machine; before = `81ceb9da6f`):

| Metric | Before | After | Change |
|---|---|---|---|
| Entry JS raw / gzip | 9,508,674 / 2,885,685 B | 7,990,464 / 2,422,507 B | -16.0% / -16.1% |
| First frame, bots | 9,786,416 / 2,981,486 B | 8,303,986 / 2,529,329 B | -15.1% / -15.2% |
| First frame, bots with a worker panel | 9,812,263 / 2,990,347 B | 8,329,836 / 2,538,161 B | -15.1% / -15.1% |
| First frame, bots with a split thread | 9,859,003 / 3,008,956 B | 9,309,163 / 2,858,409 B | -5.6% / -5.0% |
| First frame, threads | 9,918,217 / 3,028,229 B | 9,353,385 / 2,873,307 B | -5.7% / -5.1% |
| First frame, threads with a terminal drawer | 9,918,217 / 3,028,229 B | 9,497,930 / 2,918,838 B | -4.2% / -3.6% |
| Settings > General opened | 1,488,100 B (+ entry) | 433,681 B (+ entry) | -70.9% |
| Chunks in total | 619 | 671 | +52 |

The series target (6,500,000 / 2,000,000 B) is not reached: what stays in the entry is what both start modes draw
(timeline, composer, markdown, React, Base UI, contracts, client). Moving it into a shared route chunk would lower the
entry number without lowering any first frame, so it was not done.
- Guard RED on the base sources with this branch's guard, list and budgets (`git checkout origin/goat2 -- apps/web/src
  packages/contracts/package.json packages/usage-model/package.json`, run the guard, check out HEAD again): exit 1, 39
  forbidden module ids in the entry closure (Ghostty, the terminals, Details, Git and branch controls, open-in, project
  scripts, thread sidebar, new thread surfaces, side chat, `translations/en.ts`, `AboutSettingsPage`) and every budget
  over. GREEN on the branch.
- `node --test apps/web/scripts/check-entry-bundle.test.mjs`: 10/10 (new: a route module in a shared chunk without a
  facade). `src/i18n/catalogGroups.test.ts` and `src/test/entryIsolation.test.ts`: pass.

## Open Gaps
1. A terminal drawer, Settings page or lazy English group opened before its chunk arrived (before the idle preload
   finished) shows nothing, the route placeholder, or waits for that chunk respectively, for the moment the chunk takes.
2. The lazy English groups are domain-granular: entry modules still name a few keys in large domains (`desktop`,
   `fleet`, `providers`, `settings.memory`), which keeps those domains in core.
3. The threads route now holds about 20 more chunks than before (+9 KB of chunk boundary code in the threads first
   frame, inside the measured numbers above).

