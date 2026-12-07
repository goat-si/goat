# Lane BR: goat2 base red (host-core lib, web suites, timeline opening scroll)

## Goal
`goat2-host-core` lib tests and the web unit/browser suites are green on goat2 for the right reasons: no test is
loosened to hide a product regression, and a thread that loads older pages as it opens still opens at the bottom.

## Baseline & Audit Evidence
- Observed (2026-12-07, origin/goat2 `5c24790ee0`, macOS): `cargo test -p goat2-host-core --lib` failed
  `core::instructions::tests::every_section_fits_one_codex_instruction_entry` (composed entry #4 at 4039 B; 4049 B on
  Linux X11, 4069 B on Wayland, because the `<computer_use>` L0 core differs by OS) and
  `mcp::control_extended::tests::settings_schema_matches_host_settings_and_control_allowlist`.
- Bisected: the instruction entry broke in `90e8e61753` (#4194; passes at its parent). The schema test broke in
  `1f4947bc3a` (#4155: `lanConnections` is an `Option` skipped when unset and the fixture did not set it) and was
  fixed by `7c592ab5bd` (#4202).
- Observed (ci-full run 47803627239 on `571ed2f64c`): 7 web files red. `dea308cda07` (pushed to goat2) fixed them.
  Two root causes differed from that commit:
  - `ThreadDetailsTelemetry.browser.test.tsx`: the popover opens about 8 ms after `pointerenter`. The 488 ms came from
    the `userEvent.hover()` round trip. `dea308cda07` starts the clock after `hover()`, which can hide part of a real
    delay on a slow runner.
  - `perf/minimapScroll.browser.test.tsx`: red from `56e8b43092` (52rem reading width; bisected, passes with 43.75rem).
    The first page became short enough that an older page arrived before LegendList 3.3.5's opening scroll had laid
    out. The list then retried its stale end offset (2343 of 32792 px), that upward move released follow, and the view
    stayed 29694 px above the end. `dea308cda07` scrolled back to the bottom in the test, which hid it.

## Decisions
- Instruction cap: trim wording only. The paint-freeze clause moves to the computer-use SKILL.md that already carries
  it. The test now sizes the entry for the longest host-OS `<computer_use>` core (lane BR, brief: never delete rules).
- Telemetry: measure `pointerenter` -> popover with the 400 ms budget unchanged (coordinator: keep only the delta).
- Timeline: until LegendList reports `onLoad`, the lifted MessagesTimeline holds back older entries prepended before
  the one it opened with; after load, `maintainVisibleContentPosition` keeps position (it already did for later pages).
  A LegendList that unmounts (empty state) resets the hold, so a list that mounts again holds again (light check P2).
  Patching the library's initial-scroll session was rejected: the race is inside its watchdog retry, and the public
  state does not expose the session.
- People hit this when the requests dock (`useDock` missing items) or the Inbox decision detail reads older pages as a
  thread opens; "Load earlier turns" and Find load from the top after the list has loaded, which was already fine.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_base_red_host_core | lane BR | instruction entry under the 4000 B cap on every OS | landed `571ed2f64c` (#4217, 2026-12-07) |
| goat2_fix_telemetry_open_latency | lane BR | telemetry popover latency measured from pointerenter | `1a8c64575b` (#4237, open) |
| goat2_fix_timeline_older_anchor | lane BR | opening hold for older pages; minimap test without scroll-back | this change (open) |

## Verification Proofs
- `cargo test -p goat2-host-core --lib` on `90d91e2d2e`: Linux 1243 passed / 0 failed; macOS (post-merge) 1243 / 0.
- Telemetry on `1a8c64575b`: 3/3 pass; with `delay={600}` on the quota trigger it fails at 619 ms.
- Timeline, base `dea308cda07`: `olderPagesKeepPosition.browser.test.tsx` and `minimapScroll.browser.test.tsx` (without
  the scroll-back) fail without the MessagesTimeline change (29694 px from the end; Previous turn disabled) and pass
  with it. The other two cases (settled reader at the bottom, reader mid-thread) pass both ways.
- NOT RUN: the timeline browser tests on Linux or Windows runners before CI.

## Open Gaps
- LegendList 3.3.5's initial-scroll watchdog can still retry a stale offset if the data changes before the first layout
  for a reason other than a prepend (for example, rows replaced). Next step: report upstream with the reproduction.
