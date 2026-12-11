# ThreadDetailsTelemetry hover browser flake

## Goal

`apps/web/src/v1/seam/components/chat/ThreadDetailsTelemetry.browser.test.tsx` passes on every Web browser run, and its
400 ms open-latency guards fail on a real hover delay of either capsule.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `25770db051`.

- Reported: ci:full run 48717857800, Web browser job 149756725796 (head `7e2f81d40d`) failed at
  `hoverOpenLatency` (test file line 77, called from line 120) with `expected null not to be null` after the 2000 ms poll.
- Observed (job log): the `hover` command took 71 ms, so the runner was not slow; the file took 2391 ms (the poll timeout).
- Observed (job artifact `web-browser-failure-screenshots`): the quota popover is open with both Gemini windows and
  "resets in 2h 18m", and the quota trigger shows its hover background. The component opened the popover; the test's
  measurement missed it.
- Inferred from Base UI 1.9.0 (`floating-ui-react/hooks/useHoverReferenceInteraction`, `tooltip/trigger/TooltipTrigger`):
  with `delay={0}` the trigger opens only from a native `mouseenter`; `onMouseMove` returns early when the rest delay
  is 0, so a pointer already inside the trigger never reopens it.
- Most likely cause (inferred from the screenshot and the timings above, then reproduced locally; the CI event
  sequence itself was not recorded): the Playwright pointer belongs to the shared Chromium page and stays where the
  previous file's last hover left it. When the strip renders under that resting pointer, Chromium fires `mouseenter`
  on the new trigger after layout and Base UI opens the popover before `hoverOpenLatency` attaches its childList
  `MutationObserver`. The open popover adds no further nodes, so `openedAt` stays null; `userEvent.hover` onto the
  same point fires no new `pointerenter` either. Checked: the hover round trip was fast (71 ms), the popover did
  open (screenshot), and it is inserted as nodes under `document.body`, which the observer watches.
- Found in review (gpt-6.1-terra, round 1), then observed: the host measurement ran within Base UI's 300 ms delay-group
  instant phase after the quota popover closed, so with `delay={600}` on the host trigger the old test still passed.
  The "host opens immediately" guard did not guard anything before this change.

## Decisions

- Fix the measurement, not the component: a popover opening because the pointer rests on its trigger is correct
  browser behaviour.
- `hoverOpenLatency` parks the pointer on a fixed 8x8 spot in the bottom-right corner, remounts the strip under a new
  key (a fresh `TooltipProvider`, so a cold delay group, and any open popover dropped), waits until the popover is out
  of the DOM, and only then arms the `pointerenter` clock and the observer. All assertions, the 400 ms budget and the
  2000 ms poll are unchanged.
- A second test pins the resting-pointer case: it renders the strip under the pointer, waits for the spontaneous
  open, then requires a cold measured open under 400 ms.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-telemetry-hover-browser-flake` | telemetry hover flake lane | test helper + this entry | see PR |

## Verification Proofs

Local Chromium (Vitest browser, Playwright provider), on the baseline plus this change:

- Scratch repro (render, hover, unmount, render a fresh strip under the resting pointer, wait two animation frames,
  hover again): the old helper failed 5/5 with `expected null not to be null` and the popover already open before the
  hover; without the two frames it failed 1 of about 19 runs, like a CI flake. The fixed helper passed 5/5.
- The committed resting-pointer test fails with `expected null not to be null` when the helper's park, remount and
  close-wait steps are removed, and passes with them.
- Guards bite: `delay={600}` on the quota trigger fails at 610 ms; `delay={600}` on the host trigger fails at 613 ms
  (it passed before this change).
- 20 consecutive runs of the file: 20/20 passed, with `pnpm -r typecheck`, `pnpm check:ratchets` and the v1 graph
  check running alongside. (The first version of the fix, without the remount, also passed 20/20 alone and 20/20
  under the same gates.)
- `pnpm -r typecheck`, `pnpm check:ratchets`, `node apps/web/scripts/check-v1-graph.mjs`,
  `node scripts/check-discipline.ts`: all exit 0.
- Review: gpt-6.1-terra (high), round 1 PASS with no P0/P1; its P2 (no committed resting-pointer regression), P3
  (devlog overstated certainty) and the instant-phase finding are addressed above.

NOT RUN: the whole Web browser suite (`pnpm --filter @goat2/web test:browser`) and ci:full; the change touches one
test file. NOT RUN: runs with every core busy.

## Open Gaps

None known for this test. Other browser tests that time a hover open from a fresh render under the shared pointer
could hit the same race; `V1ThreadDetailsPopover.browser.test.tsx` polls the popover text instead, so it is not affected.
