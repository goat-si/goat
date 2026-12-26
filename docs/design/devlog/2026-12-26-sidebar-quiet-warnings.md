# The Artifacts sidebar keeps its list at the top

Branch `ux/sidebar-quiet-warnings`, base `goat2` at `a6a8a29eea`.

## Fault

Machines that did not answer, and machines too old for the library, were each a bordered note above the list. Beside an
open artifact the sidebar is about 220px wide, so with three missing machines and one old one the list began 282px below
its heading (210px in Korean). In the wide page it began 120px below.

## Decision

- One icon button says that some artifacts may be missing. It stands beside "Back to the library" in the sidebar and beside
  the count in the wide page, so it adds no row: the list begins 32px below the heading with and without it. A triangle
  means a machine did not answer, the circled i that the list is only limited or still being indexed.
- Its popover holds every reason, the machines' names, and Try again or Search again.
- It cannot be dismissed. The mark takes no room, and a machine that does not answer stays visible (`PHIL-02`).
- When no artifact is listed, the reasons stand in the list's place, because there they are the answer to why.
- Asking again empties the library's trouble until the machines answer. The popover keeps the machines it asked meanwhile,
  with the button dimmed, so it does not close under the press. When the last one answers, the mark goes and the keyboard
  stays at its place.
- Screen readers hear the machines by name, so one more is said too.

## Other sidebars

Threads, bots, inbox, routines, usage, pull requests, terminals, media and memory were read for the same fault. None stacks
notes about machines above its list. The thread search says it in one compact footer (`SearchStatusFooter.tsx`).

## Checks

The demo scene `artifacts-partial` has three machines that do not answer and one too old for the library.
`e2e/artifacts-library.spec.ts` measures the list's place in both layouts and goes through the popover by keyboard.
`the keyboard moves, stars, selects, opens and goes back` in the same file is intermittent. It failed once on the base commit and
once here, and passed in a later full run here.

The independent review of `10211215a4` found no P0 or P1. Its three P2 findings (machines held after a failed retry, focus lost
when the mark goes, a further machine not announced) are fixed.
