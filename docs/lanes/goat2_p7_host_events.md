# Part 7 host events

## S3: missed routines

A due firing uses half its period as its catch-up grace, clamped to two minutes through two hours. An occurrence at or beyond the boundary is recorded once as missed and the next due time advances without a burst. The missed-notice outbox is committed with the missed record, and a bot-session notice is retried without starting the bot. `host_status.routineMissed` advertises the capability.

When the current time is outside active hours, a due firing is deferred to the next opening, retaining its original due time. At that opening the original due time is used for grace: if stale it becomes one missed record, otherwise it fires once. The next occurrence is computed from the claim time. The outbox records a thread-log cursor before insertion; delivery scans only later lines, outside the schedule-store mutex. Existing outbox rows created before the cursor migration scan from the beginning. Notice wording is neutral because there is no persisted evidence that GOAT was off.

Review regressions: the spring-gap test first returned 03:01 instead of the next day's 02:30; the active-hours claim test first dispatched at 17:01 and then incorrectly dispatched at the next opening despite the expired grace; the notice wording test first found the unsupported outage claim. The log-scan regression with the old scan-from-zero behavior read four historical pages where the cursor-bounded implementation reads zero. These tests passed with the fixes.

GOAT 1 `apps/server/src/scheduledTasks/Schedule.ts:72-80` @ `916b5ccc1b2` instead uses a ten-minute grace for fixed-time schedules; the half-period rule is the requested GOAT 2 behavior. `packages/contracts/src/scheduledTask.ts:269-272` names the `check_in` and `work` routine modes; GOAT 2 currently creates check-ins only.
