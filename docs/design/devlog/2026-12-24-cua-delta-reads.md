# Delta reads backed by accessibility notifications

## Goal

An agent can check a step on macOS without reading a whole window again. `app.observe({ mode: "diff", deltaOnly: true })`
returns only the nodes that changed, with `axRevision` and `unchanged`. A repeated read with no input in between can be
answered without a driver read, and the answer says what it is based on.

## Baseline & Audit Evidence

Baseline `f3d262c8` (2026-12-24).

- Read in code: the helper relays `get_window_state` to the driver and builds no tree itself
  (`apps/desktop/native/computer-use-helper/McpNativeSession.swift`). Desktop reads live in `crates/goat2-host-cua`.
- Read in code: `app.observe()` already asked the driver for a diff after the first read. The new parts are the public
  option, the revision and the answer without a driver read.
- Observed: at the baseline no script ran the three Swift programs in the helper's `fixtures/`. Built by hand, their 40 cases
  passed. #7186 wired them into the helper test script while this work was open, and the new cases use its runner.
- An independent plan audit found three blocking problems before any code was written: a quiet answer could lift the guard
  set when a person uses the window, reads after input had no revision, and the node lists had no source when the driver sent
  a diff. All three were fixed in the plan.

## Decisions

- **A quiet answer is a statement about notifications.** Apps do not report every change. The answer carries
  `basis: "notifications"` and `treeAgeMs`, and is limited to 1,000 ms after the tree read was sent. The maintainer thread
  that asked for this work accepted the wording and the limit on 2026-12-24.
- **Every read after input reads the window.** The under 15 ms target covers repeated reads with no input in between.
- **The helper decides, the host can only refuse.** The helper answers itself only when its observer, its notification count,
  the focused element, the snapshot, the session, the age, the window's privacy check and the approved app all agree. The host
  offers no revision after input, for windows with web content, for sheets, or after a person used the window.
- **One observer per process, one base per window.** At most four observers, with four bases each. An observer ends on process
  exit, after 30 s without use, on eviction and at session end. The host sends the helper no unbind message, so unbinding is
  covered by the idle limit.
- **A silent change ends quiet answers.** If the driver reports a diff while the count did not move, that window is always read
  for the rest of the session.
- **A window with toggles or tabs is always read.** The driver's text leaves their state out (#7198), so a silent change there
  could not end quiet answers. The host reads such a window whole and compares the state itself.
- **A read waits at most 8 ms for the observer.** Any later frame from the host sends the waiting read first, so input cannot
  overtake it.
- **The window's privacy check is the settle observer's own.** It runs once per window and is then cancelled.
- **`{ deltaOnly: false }` is refused.** It took the older route before.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| This pull request's branch | Desktop computer use | Helper, host, prelude, skills | See the pull request |

## Verification Proofs

Counts for the final head are in the pull request.

- `scripts/test-computer-use-helper.sh` has new fixture cases for revisions, ordering and teardown.
- A code review found that a delta read could call a window unchanged after a focus move or a checkbox, expanded state, depth
  or caret change. Rows, driver focus and the whole tree text are now all compared, and each case has a test.
- Observed with the real observer on a small AppKit test window and a stand-in driver, on an Apple Silicon Mac: 199 of 200
  repeated reads were answered by the helper, median 0.85 ms, 95th percentile 1.15 ms. Text, label and window position changes
  were each noticed in 20 of 20 tries. This covers the helper only, without the host or the cell.
- Eight rules were removed one at a time in a scratch copy of the helper. The fixtures caught seven. The eighth, the second
  approval check, got its own case afterwards.
- `a_quiet_window_a_person_used_is_read_before_input_goes_on` drives the engine against a driver that never reports a change.

NOT RUN: a signed helper with the pinned driver against real apps, so end-to-end latency and the notification coverage of
real apps are not measured.

## Open Gaps

1. Measure end-to-end latency and missed notifications in common apps with a signed helper, then review the 1,000 ms limit.
2. Confirm with the pinned driver that a real diff answer carries its element list. If it does not, the delta read reports a
   full read with a reason.
