# Part 7 host events

## S3: missed routines

A due firing uses half its period as its catch-up grace, clamped to two minutes through two hours. An occurrence at or beyond the boundary is recorded once as missed and the next due time advances without a burst. The missed-notice outbox is committed with the missed record, and a bot-session notice is retried without starting the bot. `host_status.routineMissed` advertises the capability.

GOAT 1 `apps/server/src/scheduledTasks/Schedule.ts:72-80` @ `916b5ccc1b2` instead uses a ten-minute grace for fixed-time schedules; the half-period rule is the requested GOAT 2 behavior. `packages/contracts/src/scheduledTask.ts:269-272` names the `check_in` and `work` routine modes; GOAT 2 currently creates check-ins only.
