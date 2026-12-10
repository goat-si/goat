# CI flake hunt (lead)

Baseline: `98e812109617c6062d5fc239b0f620223381e074`. Lane on lidge (Linux, 16 cores). Detail entries:
[host integration flakes](./2026-12-11-host-integration-flakes.md),
[web browser flakes](./2026-12-11-web-browser-flake-hunt.md).

## Triage of recent full CI runs

The failed jobs of the 16 `lane=full` runs from 48324643128 to 48609048783 were read test by test.
Still live on the baseline (test file unchanged since the failure, no later fix):

| Test | Run | Finding |
|---|---|---|
| `goat2-host` `restore_setup_race.rs:67` | 48587994278 | test bug, see host entry |
| `goat2-host-core` Slack `shutdown_during_the_restart_delay_never_starts_the_bridge_again` | #5093 rebase | product bug, below |
| `goat2-host` `auto_settle_env.rs:137` | 48393107043 | fixed before the baseline by `e3cb83e359` |
| web `V1FilesSurface` save tests | 48415816347, 48351913076 | test bug, see web entry |
| web `V1FilesSurface` open-file and thread-tabs tests | found by the loaded stress here | cold module loads inside a test budget, see web entry |
| web `CheckLog`, `perf/subagentsScale`, `perf/threadsScreenRenders` | 48483915485, 48557002673 | cause unproven, open |

Already fixed on the baseline: cua `window_yield`/`d017` stale references (#4873, #5083), host-core
`task_cancel_pending_start`/`bot_work_kind`, host-device `physical_ios`, `bot_runtime` (#5092),
`V1PullRequestsRow` (#4934), `timelineEmbeds` (#4879). Settings-count drift, contracts inventory and
testkit links were regressions, not flakes. Owned by other lanes and left alone: `direct_cdp`,
`card_order_tests`, `artifactShell`, `visualizeSecurity`.

## Slack bridge restart during host shutdown (product bug)

`Host::shutdown` (`crates/goat2-host-core/src/core/host_lifecycle.rs`) stops background waits, engines
(3 s budget), aborted tasks (2 s), checkpoint seals and bots before `slack_runtime::shutdown`, which
was the only place that set the runtime's `closing` flag, although that field's doc said "set first
thing at host shutdown". A bridge restart falling due in that window started a fresh bridge on a
quitting host: a new lease, `slack/start` with the tokens, live renew and flush loops. The test's
1.5 s restart delay fell inside that window whenever shutdown was slow.

Decision: `fence_bridge_starts` runs first thing in `Host::shutdown` and sets `bridges_fenced`;
`refuses_bridges()` (`closing` or fenced) guards `start_bridge_locked` before and after
`slack/start` and the scheduled restart. `closing` stays late on purpose: it refuses every owned
task, including the outbound scan that puts a run's last replies into the outbox while engines stop.
A start refused after it took its lease now releases it (`stop_connection`), since it never
registers and shutdown's cleanup would not see it (review round 1, P2). A fenced restart stays
pending; the runtime goes away with shutdown.

The test holds `Host::shutdown` at its background waits (after the fence, no deadline) with a
background wait whose drop blocks until released, loses the lease there with restart delay 0, waits
for the restart to be pending, then releases shutdown and asserts one `slack/start` in total.

## Verification (lidge, 16 CPU busy loops, at most 4 copies, `RUST_TEST_THREADS=4`)

- Slack test without the fence (`fence_bridge_starts` call commented out): fails, first version
  `left: 2, right: 1` (a second `slack/start`), final version at the pending-restart wait.
- Slack test with the fence: 100/100; whole `channels::slack_runtime` module (40 tests) 20/20.
- `restore_setup_race` 20/20 and `auto_settle_env` quiet-time test 20/20 on the lead branch (the host
  entry has the 50/50 and the old test's 8/20).
- `V1FilesSurface.browser.test.tsx`, whole file (22 tests), 20 sequential runs each under 16 busy loops:
  baseline-equivalent `d309366490` 16/20 (all 4 failures the open-file read); final head 20/20 and 18/20.
  The 2 failed runs (back to back, then recovered) failed to import the test file from the vitest
  browser server before any test ran (`Failed to fetch dynamically imported module`, no optimizer
  activity, `.vite` cache untouched): the shared host, not the test. Both save tests passed in every run.
- `cargo fmt --check`, `cargo clippy -p goat2-host-core --all-targets -- -D warnings` and
  `-p goat2-host`: pass. `pnpm check:ratchets`: exit 0, `host-core-src-lines` 152023 / 152090.
  `node scripts/check-discipline.ts 98e8121096 HEAD`: 0 findings.
- Review: Terra (gpt-6.1-terra, high), round 1: 0 P0/P1, two P2 fixed in this branch.
- NOT RUN: full `cargo test --workspace`, macOS and Windows runs (fast CI and the batch full CI cover them).
