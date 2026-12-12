# P14-5 Gap 1: route chunk reload loop, and three desktop test flakes

## Goal
1. A web page whose route chunk keeps failing (for example `BotChat-*.js` answering HTTP 503) reloads at most once,
   then shows the route's "This page could not be loaded." with its Reload button, instead of reloading forever
   (P14-5 Open Gap 1 in [the P14-5 entry](./2026-12-13-p14-5-web-entry-bundle-diet.md)).
2. `apps/desktop` `hostSupervisor`, `AutomationPorts` and `ScreenTabOps` tests pass every time on a loaded machine,
   with no production code change.

TS-only. Class C3 for the web slice (a shared helper and its 14 callers across modules; no wire contract, persisted
schema, permission or dependency change), C1 for the desktop test slice.

## Baseline & Audit Evidence
Base `origin/goat2` @ `71cb02cf17`.
- Observed (jsdom probe: the real `App` with `FakeHost`, the `BotChat` module rejecting with "Failed to fetch
  dynamically imported module", `window.location.reload` stubbed, page loads simulated with a fresh root and the same
  `sessionStorage`): every load reloads again (4 reloads in 4 loads) while `goat2:chunk-reload:<route>` is set.
- Inferred from code: `apps/web/src/app/Workspace.tsx:926` renders `LazyRouteLoaded` beside the screen outside any
  `Suspense`, so it commits with the route's placeholder and clears the guard
  (`apps/web/src/components/RootErrorBoundary.tsx:34`) before the route content loads. The bots and threads routes are
  `deferredSurface`s without a `failed` view (`apps/web/src/app/workspaceRoutes.tsx:17`): they never suspend, fetch
  after mount and throw the chunk error to the route boundary, which finds the guard cleared and reloads
  (`RootErrorBoundary.tsx:92`). The same happens to any such surface mounted under a route whose marker already
  committed: the Fleet, Inbox and Settings sections in `apps/web/src/surfaces.shell.ts:120`, `StageModeRail`, the
  orchestration board.
- Observed (desktop, the three files 5 runs in a row with one busy loop per core): run 4 failed (`ScreenTabOps`
  golden flow, `wait_for` with a 500 ms budget refused at load ~25); the other runs passed 71/71.
- Inferred from code (desktop): `hostSupervisor.test.ts` picks a free port, closes it and lets the fake host bind it
  later; the fake host's crash modes exit 300 ms after listening, which can be before the supervisor saw it ready;
  several "nothing happened yet" checks wait 100-150 ms against a 150-600 ms retry or grace; two `stop()` bounds sit
  on a 2 s default kill wait. `AutomationPorts.test.ts` races a 5 ms open timer and asserts `< 400 ms` wall clock.
  `ScreenTabOps.test.ts` fires `createTab`/`closeTab` without awaiting them and settles with 30 microtasks.

## Decisions
- **The route's guard names its owner.** The guard stays one `sessionStorage` key per route
  (`goat2:chunk-reload:<route>`); its value says what set it. A `deferredSurface` without a `failed` view must name
  its `reloadGuard` (required by its options type, each name used once: `deferredSurfaceReloadGuards.test.ts`); its
  chunk error reaches the route boundary as a `SurfaceChunkLoadError` and the boundary stores `surface:<reloadGuard>`;
  any other chunk error stores "1" (what every guard held before). Only the owner clears it: the surface once it
  rendered its component (never its pending view, never another surface), a `LazyRouteLoaded` marker only for a
  guard that no surface owns. So a route reloads at most once, however many of its surfaces fail (Fleet and Inbox
  share one chunk between two and three surfaces), and content that rendered beside a failing surface, earlier or in a
  later commit (`StageModeRail` after its card, the board when opened, a Settings section inside a lazy page), cannot
  re-arm the reload. Rejected on the way: counting pending surfaces on the boundary (a surface mounted in a later
  commit still looped) and one key per surface (a chunk shared by several surfaces reloaded once per surface).
- **`LazyRouteLoaded` keeps its meaning** for `React.lazy` routes (inside their `Suspense`, after the lazy content);
  the workspace's early marker beside the screen is removed.
- **A lazy screen inside a lazy page gets its own boundary.** Settings > Phone & Devices and the Fleet Devices tab draw
  `DeviceSettingsScreen`, a `React.lazy` chunk inside a lazy page whose marker commits first; each now sits in its own
  `LazyRouteBoundary` with its marker after the screen, so a screen chunk that keeps failing reloads once and then shows
  its error inside the page (found by the C-gate review, older than this change).
- **No new effect hook, file in `src/components` or budget change**: the clear runs in the surface's existing fetch
  effect; the helpers live in `RootErrorBoundary.tsx` beside the existing guard.
- **Desktop flakes fixed in the tests only**: the fake host binds port 0 and announces the bound port; it exits when the
  test, having seen it ready, writes its exit file; settle windows and kill waits are sized so load cannot flip them;
  spawned promises are awaited; every test cleans up in `t.after` / `finally`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/b24c2c9e` | P14-5 hardening lane | Gap 1 reload loop + desktop deflake, TS-only | from `71cb02cf17`; PR head in the PR (2026-12-13) |

## Verification Proofs
Base `71cb02cf17`; head = this branch (commits listed in the PR). Observed on one Mac mini unless noted.

- **RED before GREEN (web)**, the new tests on the base's production sources (the fix stashed, tests kept):
  `npx vitest run --project unit src/deferredSurface.test.tsx src/app/workspaceRouteChunkReload.app.test.tsx` fails 6 of
  13: the App test reloads the bots page 6 times in 6 loads and the threads page 6 in 6 ("expected 6 to be 1"); the
  Settings-shaped route (React.lazy page + failing section) 5 in 5; the guard holds "1", not its owner. On the head the
  same files plus `deferredSurfaceReloadGuards.test.ts`, `LazyRouteBoundary.test.tsx` and `RootErrorBoundary.test.tsx`:
  24/24.
  `src/settings/devicesScreenChunkReload.test.tsx` (the real Devices page in Settings' shape, its screen chunk failing on
  every load): base page 5 reloads in 5 loads, head 1 reload, then the error inside the page; with the Devices, Settings
  and Fleet suites 12 files, 108/108.
- **Real browser** (scratch Playwright harness, not committed: prototype builds, a local static server answering 503 for
  `BotChat-*.js`, `?fake=2R-1`, a cold Chromium context, 6 s): base 45 page loads, no route error, the guard set; head 2
  loads (the first and one reload), then "This view could not be loaded. Reload to try again." with Reload, Light and
  Dark, no page errors.
- **Desktop flake proof**: the three files in a row with one busy loop per core (load 7 to 13.5): 5/5 runs, 71/71 each;
  again with two loops per core (load 13 to 21): 5/5, 71/71 each. Base under the first condition: 4/5 (run 4 failed
  the `ScreenTabOps` golden flow). With `hostAttach.test.ts` (the fixture's other user) added, one loop per core:
  3/3 runs, 116/116 each, on the head before the final review folds and again on the final head.
- `pnpm --filter @goat2/web test` (unit and unit-compiled): 1,201 files, 8,139 tests: 8,132 passed, 1 skipped, 6 failed,
  all in `developerSettings.test.tsx` and `components/preview/previewAddressError.test.ts`, which fail the same 6 on the
  base's web sources on this machine (`object.stream is not a function`, gt-i18n not initialised).
- **Entry bundle** (`node apps/web/scripts/check-entry-bundle.mjs`, budgets unchanged): entry 4,830,343 / 1,418,209 B
  -> 4,831,277 / 1,417,975 B (raw / gzip, +934 / -234); first frame "threads with a terminal drawer" 9,549,845 /
  2,954,456 -> 9,550,647 / 2,954,342 B (ceiling 2,960,000 B gzip); every state within its ceiling; check passed.
  `node --test apps/web/scripts/check-entry-bundle.test.mjs` 14/14.
- Gates on the head: `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0 (react effect hooks 139/139 and
  397/397, no file over 1,000 lines); `pnpm check:i18n` exit 0; `pnpm check:frontend --changed origin/goat2` exit 0;
  `pnpm lint:oxlint` exit 0 (warnings only, none in changed files); `node scripts/check-discipline.ts origin/goat2 HEAD`
  0 findings (each new wait in a test says why it is not a fixed sleep).
- `pnpm --filter @goat2/desktop test` (full): the only failures are 2 failed and 15 cancelled tests in
  `BrowserSession`, `compileCache`, `stopComputerUse`, `updaterAsarFs` and `updaterHardening`, which fail the same
  way (68 tests, 51 pass, 2 fail, 15 cancelled) on the base's desktop sources on this machine (Node 22; CI uses Node 26).
  The full run also caught `hostAttach.test.ts` reading the fake host's agent line before the agent wrote it; that test
  now waits for it (45/45).
- Reviews: A-gate (Codex `gpt-6.1-terra` xhigh, plan audit) round 1 FAIL (two P1 races in the planned desktop fixes:
  a crash trigger that also fired on replacement hosts, widened windows instead of gates), round 2 PASS. C-gate on the
  diff: Codex `anthropic/claude-opus-5-5` xhigh PASS (P2: the Devices screen loop, folded; P3: an e2e audit counting only
  "1" guards, a readiness bound equal to the cap, a formatting nit, all folded); Codex `xai/grok-4.7` xhigh PASS (P3:
  Open Gap 1 below).

NOT RUN: `ci:web` and the other opt-in CI jobs (the owner's brief for this PR: Fast CI only, no `ci:*` labels); Rust,
Go and mobile checks (no file there changes); a packaged desktop app; the browser vitest project
(`pnpm --filter @goat2/web test:browser`); a committed built-browser test of the 503 path (Fast CI runs no built
browser suite; the scratch harness above stands in).

## Open Gaps
1. **A route guard whose owner never renders again stays set for the tab session.** A surface whose chunk failed owns
   its route's guard until it renders; if the user never returns to it on that route (the board stays closed, the
   section is not reopened), that route gets no automatic reload for a later chunk error in that session, only the
   Reload button. Same for the workspace route's guard a React.lazy chunk set, now that the early marker is gone.
   A "1" an older build left on a workspace route is the same case: no surface clears it. Next: when a surface's chunk
   error finds "1", skip the reload but hand the guard to that surface (`surface:<id>`), so its later render clears it.
2. **Different deferred surfaces failing on different routes** each reload once (one guard per route).
3. **The built-browser 503 check is a scratch harness.** A committed Playwright spec would need a production-build
   config Fast CI does not run.
