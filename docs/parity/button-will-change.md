# Button will-change (GOAT 2 difference)

PERF-P0-04 (owner backlog row, docs/backlog/P0.md "Performance (PRD Part 11, owner 2026-12-05)"): GOAT 2's lifted
Button holds no standing `will-change`.

**v1.** `apps/web/src/components/ui/button.tsx:9` @ 916b5ccc1b2 gives every enabled Button without a popup
`will-change: scale` all the time, for its 0.97 press scale. Chromium promotes each such Button to its own compositing
layer whether or not it is pressed.

**GOAT 2.** The class `[&:not([aria-haspopup]):not(:disabled):not([aria-disabled=true])]:will-change-[scale]` is removed; the
press transition (`transition-[box-shadow,scale]`, `[&:active:not([aria-haspopup])]:scale-[0.97]`) is unchanged, and the
browser promotes the Button only while it animates.

**Measured** (headless Chromium 1.65 on Linux, threads screen, 140 cards / 11 running, the open running thread streaming;
`apps/web/src/v1/seam/goat2/perf/threadsScreenSurfaces.browser.test.tsx`): 6 Buttons held `will-change`; compositing layers
31 before, 22 after. The macOS IOSurface count the backlog row names was not measured (needs a Mac).

**Checked by** `apps/web/src/v1/seam/goat2/perf/buttonAdaptation.test.ts` (putting the class back gives v1's bytes) and the
surfaces test above (no Button on the threads screen holds `will-change`). `components/chat/ThreadDetailsControl.tsx` keeps
v1's same class: it is not drawn on the measured screen.
