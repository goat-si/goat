# Bot redesign lane ledger

## Landed on `origin/goat2` (11 slices)

| Lane | Slice | Landing |
| --- | --- | --- |
| W1-Web | S2a | `a9f8fda6dcb` |
| W1-Mobile | S2b | `5c9ef430bcd` |
| W1-Core | S1a | `6dffd59b94c` |
| W2-Settings-Mobile | S2f | `ab50b64a3e8` |
| W2-Settings-Web | S2e | `3ddbe45c8cb` |
| W2-Mobile-1Hop | S2d | `56330825851` |
| W3-Chat | S2g | `f145c5d2890`, with P2 fix-forward `bc757aeeec5` |
| W3-Chat-Mobile | S2h | `c9a26f3f7d9` |
| W4-Mobile-Settings-Polish | S2j | `73d05d53533` |
| W4-Home-Panel | S2i | `9e02a33ad54` |
| W3-Routines | S3a | `c6627f2ea24` |

## Queued at Desk A / Desk B (5 slices)

| Lane | Slice | Branch and head | Desk | Landing notes |
| --- | --- | --- | --- | --- |
| W1-Contracts | S1b | `goat2_bot_work_kind_s1b @ 7d79fb2274` | A | Unblocks `W2-UI-Web @ d4a3ede07` and `W2-UI-Mobile @ 574768f37`, both `terra xhigh APPROVE` and `READY_AFTER_S1B`. |
| W2-Pool-1 | S1c-1 | `goat2_bot_pool_single_main_s1c1 @ 6efc98836` | A | Behind `GOAT2_POOL=1`. |
| W2-Pool-2 | S1c-2 | `goat2_bot_pool_brain_failover_s1c2 @ 0b70a6858` | A | Depends on S1c-1 and is behind `GOAT2_POOL=1`. |
| W3-Channels | S4a | `goat2_bot_slack_wire_s4a @ 7e164681f` | A | Slack three-layer E2E. |
| W3-Watchdog-Work | S3b | `goat2_bot_watchdog_work_s3b @ 4b5524d46f0` | B | Behind `GOAT2_BOT_WATCHDOG=1`. |

## Feature switches — fix before default on

All blockers below must be resolved before enabling the corresponding switch by default.

### `GOAT2_BOT_WATCHDOG=1` (default off)

The gate runs from `crates/goat2-host-core/src/bot/mod.rs:90` to
`watchdog.rs:1057-1061`, with related checks at `watchdog.rs:37` and
`watchdog.rs:355-357`. The line references below describe the queued S3b slice.

The three blockers below are resolved on branch `goat2_bot_watchdog_blockers`
(W3b-Watchdog-Blockers); the switch stays off until the post-merge macOS and
Linux runs confirm them.

1. Resolved. In `crates/goat2-host-core/src/bot/watchdog.rs:438-443`, `report_seen`
   checks only `!f.running_child_ids.contains(&card.id)` for registered
   `task.create` children (`card.parent.is_some()`). Match
   `ChildReported.child_run_id` for each pending run.
   Now `report_seen` searches the parent's log for the `child.reported` line of
   exactly that run (`watchdog::is_child_report_of`).
2. Resolved. In `crates/goat2-host-core/src/bot/watchdog.rs:821-830`, `catch_up`
   judges only `fresh.last()` when `card.active_run_id.is_none()`. Judge
   each earlier unreported run in a card-stream gap, including runs that
   ended before a now-active run. Bound each judgment by the next run's start.
   Now every run of the gap that the person did not stop is judged, and each
   unreported one gets its own ended entry.
3. Resolved for local children. Wire `work_ledger::admit` into the production `task.create` path in
   `crates/goat2-host-core/src/core/mcp_ops.rs`. Use durable request IDs and
   hold capacity when the outcome is unknown, as in GOAT 1's `ChannelChildWork.ts`.
   Now a bot's local `task.create` / `thread.start` goes through
   `work_ledger::admit_child_start` (keyed by `clientRequestId`). Still open: a
   `task.create` on another machine is not admitted, because its worker has no
   local card for the supervisor to free its lane. Admitting remote work needs
   end tracking from the remote report first.

### `GOAT2_POOL=1` (default off)

1. Carry `brain_lease.fence` through the roughly 27 MCP write paths and
   `remote_dispatch`. Re-verify the fence on the receiver in the C4
   peer-protocol lane.
2. Replicate the main bot's conversation and memory for live stand-in
   replies (Step 4). Wire the UI callers for `PoolPrimarySet` and
   `failover_notice`.
