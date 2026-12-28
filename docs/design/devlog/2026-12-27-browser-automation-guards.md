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

## Review follow-up

Review of `8147e9f9634b1e528000ef04cdc3b7a3ab627ebd` found that the retry check
covered only one error code. A possible commit now requires observation across
turns, including when evaluation failed or the reply did not fit. The child frame
counters participate in the comparison. Chooser acceptance starts at mouse press.
Observed the regression failures first, then 15 passing targeted Rust tests including
the two real-browser login flows. The desktop evaluation test reproduced a wait
cycle and passed once the route checked active fills without queuing behind an
evaluation. The focused desktop run passed 55 tests.

Review of `1b8f08d70a401f310ef1ed490debc217318ebfc4` confirmed the returned-error
fixes and identified cancellation before a reply. The new test proved that Enter
went through after dropping an admitted click. A pending mutation guard now covers
both cancellation and uncertain replies. Seven focused checks passed, including
the emergency-stop and cancellation tests.

Review of `f8284d5e8b50413bfb4eacc9aa4e504086595361` identified the interval
between the desktop reply and the cell write. Dropping a prepared reply reproduced
a second dispatch. The guard now travels with the reply through the write, and all
batch steps share it. The regression drops both action and observation replies.
The focused host run passed 32 tests. The coordinator owns inspection of this final
change. No further review round was requested.
