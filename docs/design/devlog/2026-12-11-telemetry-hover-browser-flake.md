# ThreadDetailsTelemetry hover browser flake

## Goal

`apps/web/src/v1/seam/components/chat/ThreadDetailsTelemetry.browser.test.tsx` passes on every Web browser run, and its
400 ms open-latency guard still fails on a real hover delay.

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
- Root cause: the Playwright pointer belongs to the shared Chromium page and stays where the previous file's last hover
  left it. When the strip renders under that resting pointer, Chromium fires `mouseenter` on the new trigger after
  layout and Base UI opens the popover before `hoverOpenLatency` attaches its childList `MutationObserver`. The open
  popover adds no further nodes, so `openedAt` stays null; `userEvent.hover` onto the same point fires no new
  `pointerenter` either. Checked and ruled out: a slow hover round trip (71 ms), a popover that never opened
  (screenshot), the observer missing attribute changes (the popover is inserted as nodes under `document.body`), and a
  first hover dropped after mount (the deterministic repro's first round always opens in about 9 ms).

## Decisions

- Fix the measurement, not the component: a popover opening because the pointer rests on its trigger is correct
  browser behaviour. `hoverOpenLatency` now parks the pointer on a fixed 8x8 spot in the bottom-right corner, waits
  until the popover is out of the DOM, and only then arms the `pointerenter` clock and the observer. All assertions,
  the 400 ms budget and the 2000 ms poll are unchanged.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-telemetry-hover-browser-flake` | telemetry hover flake lane | test helper + this entry | see PR |

## Verification Proofs

On the baseline plus this change, local Chromium (Vitest browser, Playwright provider):

- Repro (scratch, not committed): render the strip, measure a hover, unmount, render a fresh strip under the resting
  pointer, wait two animation frames, measure again. Old helper: 5/5 failed with `expected null not to be null` and
  "popover already open before hover: true". Without the two frames it failed 1 of about 19 runs, matching a CI flake.
  Fixed helper: 5/5 passed.
- Guard still bites: with `delay={600}` put temporarily on the quota trigger the test fails with
  `expected 617 to be less than 400`.
- `vitest run --project browser .../ThreadDetailsTelemetry.browser.test.tsx` 20 consecutive runs: 20/20 passed.
- The same 20 runs again while `pnpm -r typecheck`, `pnpm check:ratchets` and the v1 graph check ran alongside:
  20/20 passed.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `node apps/web/scripts/check-v1-graph.mjs` and
  `node scripts/check-discipline.ts`: all exit 0.

NOT RUN: the whole Web browser suite (`pnpm --filter @goat2/web test:browser`) and ci:full; the change touches one
test file. NOT RUN: runs with every core busy; the 20x load proof ran beside the typecheck gate only.

## Open Gaps

None known for this test. Other browser tests that measure hover latency from a fresh render under a shared pointer
could hit the same race; none failed in the reviewed job.
