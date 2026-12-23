# Sidebar working spinner turns in steps (GOAT 2 difference)

PERF-P0-04 (owner backlog row, docs/backlog/P0.md "Performance (PRD Part 11, owner 2026-12-05)"): a working row's
spinner in GOAT 2's lifted sidebar turns cleanly in shared phase across all visible rows (`12 × 30°` at `80 ms` =
`960 ms` full rotation, `12.5 Hz`), driven by one shared timer with zero compositor layers.

**v1.** `apps/web/src/components/sidebar/SidebarThreadRow.tsx` @ 916b5ccc1b2 draws the spinner with the
`visible-animate-sidebar-spin` utility (`apps/web/src/index.css`: `animation: spin 1.6s steps(16, end) infinite`,
paused off screen through `--visible-animation-state`, `will-change: transform` while running), and
`sidebarSpinner.ts` `synchronizeSidebarSpinner` sets each animation's start time to 0 so every row turns in one phase.
A running transform animation keeps a compositing layer per visible spinner.

**GOAT 2.** `sidebarSpinner.ts` `observeSidebarSpinner` is the spinner's ref. One shared timer, armed only while a
spinner is on screen (IntersectionObserver), the window is visible and motion is not reduced, writes the same `rotate`
to every visible spinner at each **80 ms** step boundary (`floor(now / 80 ms) mod 12` steps of 30 degrees = **960 ms**
full rotation, 12.5 Hz, zero compositor layers). The spinner keeps v1's box (`display: block`, `contain: layout paint`)
and is painted in the sidebar's own layer. With reduced motion (the system's or the app's own setting) it stays still, as v1's `motion-reduce:animate-none` did.
Once the page rests (20 s without input) while another window has the focus, the timer stops too: nobody is at the window,
and each step costs a style, paint and commit. A focused window keeps its spinners turning.

**Why not a CSS custom-property animation.** `@property` with `transform: rotate(var(--angle))` drops the layers too,
but Chromium services a main-thread animation every frame: 247 style recalculations in 4 s and 140 ms of main-thread
task time on the surfaces test's idle threads screen, against 14-17 ms with the compositor animation. The single shared
timer recalculates only the visible spinners at each 80 ms step (12.5 times a second).

**Cost and gain** (headless Chromium on Linux, the surfaces test world: 140 cards, 11 running, 6 spinners on screen):

- Compositing layers, threads screen: idle 23 -> 12 (with the timeline fade overlay), streaming 20 -> 4. The spinners
  alone account for 7 of the idle layers.
- Main thread while idle with spinners on screen: 93-141 ms of task time per 4 s (14-17 ms before): each step repaints
  and commits the sidebar layer. The compositor no longer produces a frame every vsync for the spinners; while a thread
  streams, the page paints every frame anyway.

**Checked by** `apps/web/src/perf/threadsScreenSurfaces.browser.test.tsx`: the spinners run no CSS
animation, turn together in 30 degree steps (`80 ms` / `12 × 30°`, `960 ms` full rotation), and stop turning once off
screen.
