# Scheduled Bot result delivery

## Baseline and audit

At `198f9b300c1cb683302c3d3812d37555c088d702`, the actor holds the thread fence
through publication and Bot delivery (`crates/goat2-host-core/src/core/actor/finish.rs:122,505–616`).
The scheduler reads the result before acquiring any fence
(`crates/goat2-host-scheduler/src/runner/watch.rs:254–267`). The guard separately writes
the session answer (`crates/goat2-host-bot/src/bot/guards.rs:972–1017`).
The promise guard counts schedules created by this turn, so it cannot identify a firing
(`crates/goat2-host-bot/src/bot/guards/promise_and_reports.rs:3–18,84`).
GOAT 1 at `bd37d35b333b` correlates by run or message in
`apps/server/src/scheduledTasks/ScheduledTaskRuns.ts:792–797`. GOAT 2 has a per-thread
fence and a run log, so this fix uses those directly.

The Web projection at the baseline accepts the completed assistant item first
(`apps/web/src/timeline/projectThread.ts:755–778`). The shared deduper drops empty
text and the identical session mirror, but a shorter prefix is distinct
(`packages/goat2-client/src/botNotifyDedup.ts:444–472`). Each completed message
has its own timestamp paragraph (`apps/web/src/components/chat/TimelineAssistantRows.tsx:378–389`).
The reported data gives no evidence of a third empty notification.

## Regression

On the unchanged production base, `cargo test --locked -p goat2-host --test bot_runtime scheduled_bot_`
failed the table case with a 400-character fallback and a 1,942-character session result
for one run. The other three tests passed. The fixture uses a synthetic report.

## Implementation and verification

Regression commit `d502ac126b` and implementation `7d091a9ce7` on `goat/a296c33d`.
The guard owns the first result. The scheduler now takes the same fence before checking
the log and writing a missing Bot result, then releases it before read-mark work or schedule
storage. The guard rechecks any intervening result under that fence when retrying.
A delayed watcher looks up the firing by input if it missed the start. The lookup stops at
the input and matches its own finish even when another run has replaced the card outcome.

Observed during development with `cargo test --locked -p goat2-host --test bot_runtime scheduled_bot_`:
four passes after serialization, including the complete table, an explicit send, a failed and
an empty turn, and three quiet markers. An additional attempt to send twice exposed the
ordinary three-bubble allowance. The guard now limits repeated explicit results on scheduled
system turns. Human messages retain their existing bubble allowance.

`cargo test --locked -p goat2-host-scheduler --lib` passed 59 tests during development,
including the paged missed-start check and the user-thread preview. The branch passed
the manifest layer check and changed-line discipline check at `7d091a9ce7`.
Final verification and independent review are recorded against the PR head.

NOT RUN: Web build and screenshots. No client file changed.

## Review correction

At `153570221e` review found that catch-up still trusted the latest card when the
watcher knew the run ID, and could report a queued cancellation as a prior success.
The focused regression returned a failed outcome for a completed run followed by
a different failure. The watcher now uses the card only to trigger a log check.
It recovers a known finish directly or matches the firing input, handles cancellation
and refusal separately, and leaves an unresolved input unsettled.
`cargo test --locked -p goat2-host-scheduler --lib missed_start_recovers` passed with
known and missed starts, an unrelated later failure, an unknown input and a queued
cancellation after a success. The retry guard test passed in the 288-test Bot suite.

## Internal handoff

Review of `d8d73d0f17` confirmed the catch-up correction but identified a separate
delivery risk. `cargo test --locked -p goat2-host --test board_bot_collab an_internal_steer_withholds`
reproduced a board handoff steering into a running routine and the scheduler
posting its withheld answer. The Bot guard now marks the internal run on the
active firing under the thread fence. The watcher checks that exact run ID
before any fallback. Dropping the firing clears the decision. The marker stays
in memory and changes no persisted or wire format.

## PR 6108 base update

Merged `d38beb6538e35222866b26a84d1ec98b7bf49737` into `a13ebc585dffd8e32174dc814eafa24438aae9c2`.
Both branches appended tests to `crates/goat2-host/tests/board_bot_collab.rs`.
Compared the three Git stages and verified the resolution is byte-for-byte the
upstream file followed by the PR's internal-steer test. All 11 tests remain.
