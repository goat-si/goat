# Timeline follow released by a scroll clamp reported after later growth

## Goal
A thread that is following its live end stays at the end while content loads and streams, with no
scroll-to-end pill and no lost tail, unless the person scrolls up (wheel, touch, scrollbar, keys, or
scroll chained out of an embedded frame).

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `98a2b38791` (2026-12-08).
- Reported (Final Full CI run 47984497116, Web browser job 147201511329):
  `coordinatorStream.performance.browser.test.tsx` correctness phase timed out waiting for the
  streamed tail in the viewport; `Q21 TAIL` showed the tail rendered, `scrollTop` 1,199 px above
  the end and the scroll-to-end button shown, with no user input.
- Observed now: the same test failed on its first local run at `98a2b38791`
  (`scrollTop` 37,209 of 60,686, button shown), and in 6 of 9 later runs with tracing added.
- Observed with temporary tracing of every `scrollTop`/`scrollTo`/`scrollBy` write, scroll event,
  follow transition and remembered position (removed before commit):
  1. The list sits at its end of the first page (height 5,600, `scrollTop` 4,879).
  2. Content shrinks by 36 px; a forced layout in that commit clamps `scrollTop` to 4,843. The
     clamp's scroll event waits for the next rendering update.
  3. The `readOlder` prepend commit grows the content to 67,077 before that event is dispatched.
  4. `timelineViewport` `handleScroll` then sees the top 36 px higher with taller content; the
     upward detector's shrink exemption no longer applies, the list is far from its end, so it emits
     `{ source: "scroll" }` and `navigationReleasesFollow` releases follow.
  5. `rememberReleasedPosition` stores `atEnd: false`. The probe's per-phase reset called
     `rememberTimelinePosition` with the raw thread id, while the timeline keys positions by the
     scoped thread key, so `useTimelinePositionRestore` (`navigate({ releasesFollow: true })` when
     `atEnd === false`) reopened every later phase released.
- Review round 1 (Codex gpt-6.1-terra xhigh): CHANGES, one P1 (end pin unsampled), two P2 recorded below. Round 2 on `47ddfef987`: APPROVE, P1 resolved, no new P0/P1.
- Inferred from LegendList 3.3.5: the content height is React-rendered state, so the shrink and the
  growth land in separate DOM commits; `scrollAdjust` signals do not cover a browser clamp.

## Decisions
- Sample layout between scroll events instead of judging the clamp at event time
  (`observeTimelineLayout` in `apps/web/src/v1/components/chat/timelineScrollTarget.ts`):
  a MutationObserver on the scroller subtree runs after each commit, and `observeResize` covers size
  changes without mutations. A `layout: true` sample moves the baseline only for changes no gesture
  makes (shrink, grown viewport, downward move, programmatic hold); an upward move stays pending for
  its scroll event, so embedded-frame scroll chaining still releases follow.
- `useTimelineEndPin` feeds the same layout samples to its own detector (review round 1, P1). In
  Chromium its ResizeObserver re-pinned on the growth before the clamp's scroll event in every local
  run, so its browser case is a guard that passes before and after; the reviewer's ordering (scroll
  event first) would otherwise set `released` and stop the pin.
- The probe now clears the scoped key it always meant to clear.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_timeline_end_pin_stream_follow` | fix-timeline-end-pin-stream-follow | viewport clamp sampling, regression test, probe key | `47ddfef987` (2026-12-08) |

## Verification Proofs
On `9b9e949088` unless noted:
- `timelineScrollClamp.browser.test.tsx`: before the fix 1 failed (`expected [ { source: 'scroll' } ] to deeply equal []`), 1 passed; after, 2 passed.
- `coordinatorStream.performance.browser.test.tsx` (browser-perf): 5/5 passed with the fix; 3/3 with the production fix and the probe's original reset key; 3/3 again on `47ddfef987`.
- `vitest --project browser src/v1/seam/goat2/timeline/`: 13 files, 33 tests passed (includes `ScrollToEndPosition`).
- `vitest --project unit src/v1/seam/goat2/timeline src/v1/components/chat`: 60 files, 416 tests passed (includes `useTimelineFollow`, `useTimelineEndPin`).
- `apps/web` `pnpm run typecheck`, `pnpm run check:ratchets`, `node scripts/check-discipline.ts` (0 findings), `scripts/v1-lift.py --check` (0 problems): exit 0.

NOT RUN: CPU-stress repetitions of the perf probe (owner's interactive Mac; load proofs belong on an idle lane machine), Linux CI browser-perf on the branch head, full `apps/web` browser project.

## Open Gaps
- P2 (review): a shrink and a regrowth in one synchronous stretch before the MutationObserver microtask coalesce, so no sample sees the shrink; the clamp would then still be judged at event time. No such ordering was observed.
- P2 (review): a genuine embedded-frame scroll-up whose event arrives after a shrink or a viewport growth is absorbed by that sample; the next scroll event of the gesture still releases.
- A layout change with neither a DOM mutation nor a resize of the
  scroller or its content would still be judged at scroll-event time.
