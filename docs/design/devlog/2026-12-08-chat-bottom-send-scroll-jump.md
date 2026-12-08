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
- The Scroll to end pill keeps LegendList's `scrollToEnd`: it may cross unmeasured rows far from the end, where the
  list's index scroll is needed. NOT FIXED here: the same stale-session clamp could in principle hit a pill scroll that
  is still open when a row leaves the list.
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
- P2: the pill's animated `scrollToEnd` shares LegendList's stale-session clamp; follow up if it is ever observed.

