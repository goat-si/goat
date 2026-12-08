# Receding working sidebar row (GOAT 2 difference)

PERF-P0-04 (owner backlog row, docs/backlog/P0.md "Performance (PRD Part 11, owner 2026-12-05)"): a receding working
card row in GOAT 2's lifted sidebar dims its parts instead of the whole row. It looks the same and costs the GPU less.

**v1.** `apps/web/src/components/sidebar/SidebarThreadRow.tsx` @ 916b5ccc1b2 gives a row that recedes while its thread
works (`shouldRecede && status === "working"`) `opacity-70` on the whole row, back to 1 on hover or keyboard focus. The
row's status spinner rotates as a compositor animation, so Chromium has to draw every such row through an offscreen
surface on each frame to apply the row's opacity over it.

**GOAT 2.** For a card row that draws nothing but its text lines and status icons (no draft tint, file drop ring, jump
hint, drag or sweep badge, and no title being regenerated), the row sets `--sidebar-row-recede` (0.7, 1 on hover or focus
within) and these parts read it:

- the first line's leading cluster (provider icon, draft mark, title, history hint, pin, terminal status), now one flex
  box that grows as the title did, so the layout is unchanged;
- the spinner's drawing (a `<g>` around its circle and arc, painted once; the rotating `<svg>` itself stays at 1);
- the worktree mark beside the spinner;
- the second line.

The status icon's box gets `contain: paint` (the spinner is a circle and never leaves it), so the dimmed second line,
painted after the rotating spinner, is not lifted into a layer of its own. Every other row, and the slim variant, keeps
v1's whole-row opacity.

**Same pixels.** The row surface is transparent while it recedes and the parts do not overlap, so dimming each part
draws what dimming the whole row draws, up to rounding:

- GPU Chrome on macOS, one receding row, animations paused: v1's markup against GOAT 2's, 68 of 12,768 pixels differ, by
  at most 1 of 255 per channel.
- `apps/web/src/v1/seam/goat2/perf/threadsScreenSurfaces.browser.test.tsx` compares the row dimmed by parts with the same
  row dimmed whole (at most 2 of 255) and checks hover brings every part to full ink.

**Measured** (Apple M5 Pro, macOS 27.0, Chrome 157 with Metal, threads screen at 140 cards / 11 running with the open
thread streaming; GPU process IOSurface regions from `vmmap -summary`, three fresh browsers each): 83 before, 63 after.
Details and the attribution in docs/design/devlog/2026-12-08-perf-p0-04-05-iosurface-launch-fold.md.

**Checked by** the surfaces test above: no element with opacity below 1 holds a running animation on the streaming
threads screen (5 rows before).
