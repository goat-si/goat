# Browser automation guards

## Goal and baseline

Stage 2, lane S2-2 started from `33da927b80d256ca04b77491354ffe38920ca47f` on
`fix/browser-secret-fence-stale-ref-and-fuses`. Keep automation actions bound to the
document and controls the agent saw. No change to visible controls or runtime mode.
The desktop fuse config and its verification tests already require
`GrantFileProtocolExtraPrivileges` to be false.

## Decisions and checks

The desktop checks paused requests against the live page and destination. A foreign
frame that hides a secret keeps its owner mask. Opaque documents that share actual
document access retain field masks. File chooser events belong to the armed frame
and session. The macOS app metadata sets boolean downgrade prevention.

The screen host tracks issued rows across compact diffs, compares a live read with
the original observation and requires a new observation after an uncertain action.
The direct browser tracks DOM mutations and checks the landing control on a retry.

Observed before the fixes, four desktop regressions failed. Afterward the focused
run passed 103 tests. The capture and zoom suites passed 183 tests after preserving
shared-origin frame geometry. Three host ref and timeout tests and a checked-click
replacement test failed before the fix and passed afterward. The direct DOM counter
and sibling chooser tests also reproduced their respective failures before changes.
Final verification and the reviewed head are recorded with the delivery bundle.

NOT RUN: signed macOS packaging and installation on this Linux lane.
