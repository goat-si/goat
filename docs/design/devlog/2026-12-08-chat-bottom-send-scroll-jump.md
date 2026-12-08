# P0: a send from the bottom of a running thread jumps the timeline to its top

## Goal
A message or steer sent while the timeline sits at its end keeps the timeline at its end, through the optimistic
"Sending" row, the host's acceptance and the work that follows. No jump to the top, no Scroll to end pill.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `025fedd378` (2026-12-08).
- Reported (owner, 2026-12-08, Desktop 0.1.0-nightly.20261208.2, screen recording read at 6 fps): at the bottom of a long
  running thread with older turns to load, a steer shows with "Sending" under it; about 170 ms later the timeline is
  at scrollTop 0 ("Load earlier turns" at the top), and about 150 ms after that the Scroll to end pill appears.
- Observed (real Chromium, `sendBottomScroll.browser.test.tsx`): 40 finished turns after a checkpoint, a running turn
  with an earlier steer; typing a steer and pressing Enter, with the host accepting and delivering it at once, moves
  scrollTop from about 11610 to 0 and leaves it there (the test reads an 11802 px drop).
- Observed (temporary logging inside LegendList 3.3.5, removed again): the send pin's `listRef.scrollToEnd()` opened a
  scroll session (`state.scrollingTo`, last row, viewPosition 1) whose target was 16 px past the DOM's end, so it
  never finished. When the "Sending" row left the list (128 -> 127 rows), LegendList's `onScroll` took its
  "scrollingTo is active" branch, clamped the native offset against a content size it was still recomputing
  (`totalSize` 90, content 122 px) and force-scrolled to 16, which the browser clamped to 0. The viewport read that as
  an upward scroll and released follow; the pill followed after its 150 ms debounce.
- Inferred from code: `useTimelineFollow.ts` already carried a 300 ms post-send guard written for "LegendList
  resetting scrollTop=0 on row swap"; it only hid the symptom inside that window. The headless test browser
  reports reduced motion, so the first pin was never animated there; the open session came from the two
  settle pins, which call the same `scrollToEnd`.

## Decisions
- The send pin (`useTimelineFollow.ts`) moves the scroll node itself (`scrollTop = scrollHeight - clientHeight`) for the
  layout-effect pin and both settle frames. Native scroll writes open no LegendList scroll session; LegendList treats
  them as ordinary scrolls. `useTimelineEndPin` already pins the same way.
- (Superseded by the follow-up below: the pill now moves the scroll node too.)
- No LegendList patch change: the library behaviour needs a stale session and a mid-recompute content size together;
  removing our stale session is the smaller change.
- Mobile: `apps/mobile` does not use `useTimelineFollow` (rg for the hook, the nonce and the guard finds none).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_p0_chat_bottom_scroll_jump_up` | P0 fix thread | web timeline send pin | see PR |

## Verification Proofs
See the PR body for the commands and results on the final head.

## Open Gaps
- The LegendList `onScroll` clamp against a mid-recompute content size (`totalSize` 90) is avoided by not opening
  sessions from the follow code; its cause inside LegendList was not found. Other callers that open sessions
  (minimap `scrollToIndex`, citation and find scrolls) keep that exposure.
- Phone: `react-native*` builds of LegendList were not patched or tested.


## 2026-12-08 follow-up: thread switch and the Scroll to end pill (owner report)

- Reported (owner, via the origin thread): the timeline also rolls up when switching threads.
- Observed (`threadSwitchScroll.browser.test.tsx`, Chromium, ThreadMode): switch to a running thread B that writes a
  dozen progress notes, go to A and back to B while its run finishes in the same task. The finished run folds its
  work, so the list drops from 103 to 90 rows while LegendList's opening scroll is still settling.
  LegendList's `resolveInitialScrollOffset` resolves the old end index (102), `calculateOffsetForIndex` reads
  `positions[102] || 0`, and both `abortBootstrapInitialScroll` (an earlier T3 patch) and
  `advanceMeasuredInitialScroll` scroll to 0. The view ends at the top with the pill. The test failed 3/3 on the
  previous patch and passed 4/4 after.
- Observed (same file, second test): Scroll to end from 1000 px, then the run finishes during the scroll. The
  animated LegendList session's `commitPendingAdjust` resolved the old index (102 of 90 rows) to 0 and left the view
  stuck at the top. With that clamped, one frame at 0 remained, from the same `onScroll` clamp as the send
  (`totalSize` 90). The test failed 2/2 on the previous app code (lowest scrollTop 0) and passed 4/4 after.
- Decisions:
  - `patches/@legendapp__list@3.3.5.patch` (`react.mjs` and `react.js` only, the web builds):
    `resolveInitialScrollOffset` and `ScrollAdjustHandler.commitPendingAdjust` resolve a target index against the
    row that is last now (as `dispatchInitialScroll` already does) and keep the current offset while that row's
    position is unknown. The phone's `react-native*` builds are unchanged; the phone likely shares the mechanism.
    NOT RUN on the phone.
  - The pill moves the scroll node itself, as the send does: smooth when motion is allowed, else a jump. Rows that
    measure taller on arrival are left to the end pin and LegendList's end maintenance. This replaces the P2 above.
  - `pnpm-lock.yaml` changes only the patch hash.
- Not found: a bare thread switch with no rows leaving the list during the opening kept the end in every variant
  tried, including fresh, revisited, `wireFrames` replay and streaming after the switch.
- Separate, not fixed here: a running thread whose new assistant messages arrive in one burst keeps the start of the
  newest message in view instead of the end (the distance from the end grows to about 500 px with no pill). The same
  happens without a switch; it looks like the timeline's response-start handling.
