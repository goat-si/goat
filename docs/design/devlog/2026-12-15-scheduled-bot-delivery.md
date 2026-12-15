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
