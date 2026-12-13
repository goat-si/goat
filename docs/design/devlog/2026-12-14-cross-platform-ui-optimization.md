# Thread rendering during text and tool bursts

## Baseline and scope

On 2026-12-14, the first Chromium run used `3d207004354c`. The branch then fast-forwarded to `e2212ba121e0`, with no intervening web changes. All code paths below are in `apps/web/src`. The app already virtualized the 1,000-turn thread to 16 mounted frames during profiling. The cost came from updating those frames and their controls repeatedly.

- At `e2212ba121e0`, `timeline/V1ThreadTimeline.tsx:542–561,848` supplied new diff and empty retry references to `components/chat/MessagesTimeline.tsx:1113–1151`. A commit probe found both changing during the command burst. Thirty command completions rendered historical user rows 150 times.
- `components/chat/timelineStreamingRows.ts:127–132` checked every grouped entry when only assistant text changed. Ten text updates with an expanded 1,000-command group visited 10,000 entries.
- `components/chat/TimelineMinimap.tsx:196–206,310–323` rebuilt button callbacks. A text change with identical button availability rendered both controls again.
- `sidebar/sidebarProjectActivity.ts:84–131` maintained per-project activity heaps, then rebuilt the project index and sorted groups on every revision. A new array missed the lookup cache at `sidebar/sidebarProjects.ts:317–329`. The separate populated project benchmark observed zero lookup hits across 1,000 background title updates for each order.

## Method

Headless Chromium on macOS, 1440 × 900, Vitest browser with the app's React compiler. The real app used an in-memory fake host with decoded frames, 150 local cards and 36 cards from three peers. Load all 1,000 turns, then send 30 remote context changes, three batches of 30 text appends and 30 command completions. Sample two animation frames per update, allow four frames to drain, and measure React work with the commit hook and renderer thread time with CDP. Times are observations on this machine. Regression tests use work counts and visible results.

`pnpm --filter @goat2/web test:browser-perf --reporter=verbose --silent=false threadRenderProbe projectOrderProbe` runs the workloads. Use the same test files against the baseline for comparison. The project benchmark isolates grouping and lookup with 200 projects, a background card below its project's maximum, a second populated project, then a move of the leading card to a third project.

## Paint audit

The initial `threadsScreenSurfaces` run saw 21 idle layers, 82 streaming layers, zero hidden animations, no button will-change and no backdrop filters in the measured scene. Suppressing backdrop filters or button will-change still gave 82 layers. Word fades were visible. No evidence justified changing motion, shadows or platform materials. Existing `timeline/rowVisibility.css` defers skipping until first layout, with exceptions for live and fullscreen content. Further paint containment could clip wide tables.

NOT RUN: Native Windows and Linux compositor or GPU timing. Chromium platform attributes exercise CSS on the test host.

## GOAT 1 comparison

At `916b5ccc1b2`, `components/ChatView.tsx:3554–3556` passes a stable diff callback, and `components/chat/MessagesTimeline.tsx:294` defaults the retry set to a shared empty set. `components/chat/timelineStreamingRows.ts:128–129` scans work groups even with no changed reasoning. `components/chat/TimelineMinimap.tsx:168–175,283–290` closes over the previous and next targets. GOAT 2 must keep checking the current position against the measured row data on click. `hooks/useSidebarProjectGroups.ts:10–15` uses quiet thread shells. GOAT 2 also has separate raw and projected card streams whose revisions can advance independently.

## Changes and audit

The checkout advanced to `9c0b9e1923ac` before implementation. This added an unrelated test and devlog upstream. The implementation is `3605d9082c4f`.

- The timeline now calls the latest committed diff action and uses the existing default set when no preparation can be retried. An actual failure still supplies its projected run IDs. The minimap keeps checking position and availability on click. Its reconstruction test keeps the original GOAT 1 hash.
- Assistant-only changes skip membership checks in work groups. The mixed reasoning and completion test compares the incremental result with a full projection.
- Manual project order now ignores card revisions. Activity order keeps its project mapping, applies every revision to the affected heaps, and skips sorting if their maxima are unchanged. A change of order produces a new array. Skipped revisions still rebuild the index.
- Independent Astra and Grok plan reviews passed after adding the populated project workload, correcting source ranges and demonstrating the grouped-entry test failed before the edit.

The extra `node apps/web/scripts/check-web-flat.mjs` and its Node test failed before implementation with dependencies installed. Eight files outside this change lack Tailwind coverage, including `composer/ComposerSuggestionGhost.tsx`. These paths are outside the assigned scope.

## Paired Chromium results

Before is the failing regression run on `e2212ba121e0`. After is `3605d9082c4f` with the positive row-count control in `ec63f4c80732`. Each row covers 30 updates. The three text rows are successive batches in the same answer. CPU is CDP TaskDuration. Style and layout are RecalcStyleDuration and LayoutDuration. Frame intervals use the 30th and 57th of 60 sorted samples. Times are in milliseconds, before → after.

| Workload | React renders | CPU | Style | Layout | Frame p50 | Frame p95 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Remote cards | 1,463 → 1,429 | 436 → 389 | 65 → 59 | 10 → 8 | 14.3 → 15.4 | 23.7 → 24.0 |
| Text 1 | 1,845 → 1,809 | 635 → 575 | 41 → 33 | 11 → 9 | 17.2 → 16.4 | 19.8 → 20.5 |
| Text 2 | 1,864 → 1,846 | 562 → 514 | 39 → 33 | 12 → 10 | 16.7 → 16.8 | 21.0 → 20.3 |
| Text 3 | 1,833 → 1,785 | 592 → 590 | 38 → 37 | 13 → 13 | 16.3 → 16.1 | 19.9 → 24.6 |
| Command completions | 6,730 → 3,060 | 1,155 → 1,058 | 22 → 21 | 8 → 8 | 23.1 → 23.3 | 41.6 → 37.0 |

The command burst rendered `UserMessageRow` 150 → 0 times and displayed all 30 commands. The remote burst rendered 30 sidebar row items and zero timeline parents in both runs. Ten text updates in the expanded group went from 10,000 grouped-entry visits to zero. Navigation button renders during the text batches totaled 346 → 329. Position changes still invalidate navigation availability until measurement. With availability fixed the isolated test showed two renders → zero. When only Previous became disabled, exactly one button rendered. The text frame intervals show no consistent improvement.

| 1,000 background title updates | Lookup reuse | Chromium projection time (ms) |
| --- | ---: | ---: |
| Manual order | 0 → 1,000 | 41.3 → 0.2 |
| Last activity | 0 → 1,000 | 92.0 → 1.2 |

Both tests moved the most active card after the burst. Activity order placed its new project first, and manual order stayed unchanged. These are projection timings, independent of the full-app remote card measurement.

## Screenshot evidence

Run the performance command above with `VITE_SHOTS=before` or `VITE_SHOTS=after`. The PR's Screenshots section holds the pairs named `{before,after}-{platform}-{theme}.png` from `apps/web/.vitest/`. Motion was paused for captures only. Pixel comparison of each 1440 × 900 pair found differences only inside the rail activity indicator and elapsed working time. No screenshot files are tracked on the code branch.

| HTML platform | Light changed pixels | Dark changed pixels | Light SHA-256 prefixes | Dark SHA-256 prefixes |
| --- | ---: | ---: | --- | --- |
| web | 201 | 23 | 1548d9ed24d6 → 94c06c668795 | 410e494326c9 → fab63b4c8b2d |
| darwin | 20 | 14 | 4de81acad7bf → af0f07be8496 | 73bfa23d7295 → 20e2fa44c43c |
| win32 | 4 | 8 | 949f9c18761f → 164f54b0cc71 | e30bd5d7e77c → 7a72cc7ef3ac |
| linux | 68 | 62 | 5169d1c0bc86 → 3db6061294de | 09d4cf3209b6 → 0915ebcb58f1 |

The after run also measured 21 idle and 82 streaming layers with no hidden animations. The changes reduce application work. There is no measured GPU layer reduction.

## Verification

Grok 4.7 and Astra 6.3 High independently reviewed `9c0b9e1923ac..3605d9082c4f` and found no P0 or P1 defects. The follow-up test commit `ec63f4c80732` requires the counter to observe user rows before resetting and checks that a one-button availability change only redraws that button.

- `pnpm --filter @goat2/web test src/timeline/projectThread.test.ts src/timeline/minimapLift.test.ts src/timeline/rowsFilter.test.ts src/timeline/checkpointRollback.test.tsx src/timeline/turnFork.test.tsx src/sidebar/sidebarProjects.test.ts src/sidebar/sidebarProjectActivity.test.ts` passed 102 tests.
- `pnpm --filter @goat2/web test:browser --no-file-parallelism minimapAvailability minimapIdentity minimapScroll MinimapHoverOnly rowVisibility.browser timelineActions.browser threadsScreenSurfaces threadsScreenRenders timelineStreamingRenders` passed 25 tests. The final `minimapAvailability` rerun passed both tests. The identity suite logged React act and ResizeObserver diagnostics before and after.
- `VITE_SHOTS=after pnpm --filter @goat2/web test:browser-perf --reporter=verbose --silent=false threadRenderProbe projectOrderProbe sidebarProjectScope` passed four tests.
- `pnpm -r typecheck` passed. `pnpm lint:oxlint` passed and the JSON run counted 12,401 files and zero diagnostics.
- `pnpm --filter @goat2/web build` passed with CSS, chunk size and dynamic import warnings. `node apps/web/scripts/check-entry-bundle.mjs` passed at 1,427,907 gzip bytes for entry JS and 2,904,577 for the threads first frame.
- `node scripts/check-discipline.ts origin/goat2 HEAD` reported zero findings at `ec63f4c80732`. After the change the extra web-flat check output matched the baseline byte for byte, and `node --test apps/web/scripts/check-web-flat.test.mjs` again passed 10 of 11.
- `pnpm check:ratchets` passed. `pnpm check:i18n` reported 11,048 keys across nine languages with zero missing keys or problems.
