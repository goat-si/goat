# Receding working sidebar row (GOAT 2 difference)

A working thread row steps back so the rows that need the person come first. GOAT 2 does this in weight and ink.

**v1.** `apps/web/src/components/sidebar/SidebarThreadRow.tsx` @ 916b5ccc1b2 gives a row that recedes while its thread
works (`shouldRecede && status === "working"`) `opacity-70` on the whole row, back to 1 on hover or keyboard focus. The
row's status spinner rotated as a compositor animation, so Chromium had to draw every such row through an offscreen
surface on each frame to apply the row's opacity over it (PERF-P0-04).

**GOAT 2 (owner 2026-12-24, DESIGN.md §8.1).** Every thread title is 600. A working or waiting row's title is 400 in
`--fg-muted`, its second line is 12/400 in `--fg-faint` like every other row's, and nothing in the row is dimmed with
opacity. Hover and keyboard focus bring the title to full ink. Two reasons:

- Opacity 0.7 over `--fg-faint` fell below the 4.5:1 floor (DESIGN.md §2.2 allows no further opacity on faint ink).
- Without opacity there is no group for the compositor to draw, so the row costs no extra surface. This replaces the
  PERF-P0-04 workaround of 2026-12-08, which dimmed the row's parts one by one (`--sidebar-row-recede`).

**Unread.** Weight no longer tells unread apart, so an unread row shows a 6px `--signal-unread` dot in its status slot
(`apps/web/src/sidebar/sidebar.css`). A row that needs the person shows its amber dot instead, and a running row none.

**Checked by** `apps/web/src/perf/threadsScreenSurfaces.browser.test.tsx`: a running row's title is 400 with no opacity on
it or its ancestors in the row, hover brings full ink, and no element with opacity below 1 holds a running animation on
the streaming threads screen.
