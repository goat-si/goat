# CI flakes: Hub heartbeats, last settled turn, provider sign-in CLI. Uninstall folder list

## Goal
- Three tests that failed now and then on `goat2` give the same answer on every run, with the same or a stricter claim.
- `goat2 uninstall --purge-data` takes a data folder chosen with `--data-dir` after the lazy MCP cache key, a secret
  delivered as a file or an appearance setting was used on it.

## Baseline & Audit Evidence
Baseline `1636d966ec1` (2026-12-25), Linux, 4 cores, busy loops beside one test process, `RUST_TEST_THREADS=4`.

| Test | Failed on the baseline | Load |
|---|---|---|
| `auto_hub_idle_passes_send_no_heartbeats` | 11 of 60 | 6 busy loops |
| `last_settled::a_replay_that_leaves_newer_runs_out_still_names_the_newest` | 11 of 100 | 2 busy loops |
| `every_command_with_a_host_runs_on_that_machine_only` | 5 of 40 | 6 busy loops |

- Heartbeats (`crates/goat2-host-bot/src/bot/auto_hub/tests.rs:1334`). Observed: "2 passes sent one, 1 were due". Inferred
  from openraft 0.10.1: the test compared the leader's per-voter answer times before and after each pass. One regular
  heartbeat is answered by two voters at different moments, so it could count against two passes.
- Last settled turn (`crates/goat2-host-ws/src/ws/tests/last_settled.rs:62`). Observed: the compact replay held the newest
  run's end. Inferred from `replay_branch.rs`: the active branch is packed by bytes, then the ends of other runs fill what
  is left. The store writes a line's time without trailing zeros and gives one append one time, so in about one append of
  ten every line is a byte or more shorter, and the room left can then hold that end. The replay is right either way. The
  test's claim that the end is left out was not.
- Sign-in (`crates/goat2-host/tests/provider_accounts_cli.rs:1091`). Observed: the page address was missing. Inferred from
  `cli/domains/sign_in.rs`: the test ended the sign-in as soon as the driver had started it. The provider feed can bring
  that end before the answer that names the page, and a sign-in that is over shows no page.
- Data folder names. Read in production code: `keys` (`goat2-host-gateway/src/mcp_servers/lazy.rs`), `secret-files`
  (`goat2-host-secrets/src/requests/files.rs`), `settings` (`goat2-host-assets/src/appearance/store.rs`).

## Decisions
1. The heartbeat test turns the regular heartbeats off and counts every request on the leader's own lines. It asks for one
   heartbeat between passes and allows no other request. Before, up to one pass in three seconds was let through. A last
   write that both followers applied proves that no commit message is still to come. The lease keeper waits and proactive
   is off, because both write on clocks of their own. When the machine stalls past the quorum or an answer is lost, the
   measurement starts again. A pass that always writes or always sends still fails the test.
2. `openraft` is a dev-dependency of `goat2-host-bot`, at the version `goat2-control` pins, for the clock of its metrics.
3. The newest run's end in the replay test is longer than any line of the active branch. The room left is smaller than one
   of those lines, so the end never fits.
4. The CLI tests finish a sign-in in the browser only after goat2 showed the page, in all four places that expect it.
5. Only the three names above join the list. It decides what a purge may delete. `keys` and `settings` are also names of a
   person's own folders, so they count as GOAT's only while they hold nothing but the files a host writes there. A folder
   that cannot be read does not count.

## Verification Proofs
Final code on Linux (4 cores), one test process beside busy loops, `RUST_TEST_THREADS=4`.

| Test | Before | After | Load |
|---|---|---|---|
| `auto_hub_idle_passes_send_no_heartbeats` | 11 of 60 failed | 100 of 100 passed | 6 busy loops |
| `last_settled` (both tests) | 11 of 100 failed | 200 of 200 passed | 2 busy loops |
| `every_command_with_a_host_runs_on_that_machine_only` | 5 of 40 failed | 50 of 50 passed | 6 busy loops |
| `provider_accounts_cli`, all 13 tests | not measured | 20 of 20 runs passed | 4 busy loops |

- The heartbeat test still finds the fault it is for. With `auto_resume_voters` in place of `auto_resume_pending_voters`, and
  with a heartbeat that a pass asks for and does not wait for, it failed 5 of 5 each.
- Stall and lease keeper: a review found that the first version of the new heartbeat test could fail on a lease renewal or a
  lapsed quorum. With the keeper at 50 ms that version failed 2 of 3 and the revised one passed 3 of 3. Frozen for 7 s at a
  random moment, it failed 1 of 20 and the revised one passed 20 of 20. Proactive was turned off in the test after that.
- Replay: with the active lines 1 to 12 bytes long, the old end of the newest run failed 5 of 12 lengths, the new one none.
- Without the three names the new uninstall unit test and the `uninstall_keepalive` test fail and name them.
- `cargo test --lib`: goat2-host-service 856 passed, goat2-host-ws 757 passed (1 ignored each), goat2-host-bot 565 passed.
  `cargo test -p goat2-host --test provider_accounts_cli --test uninstall_keepalive`: 13 and 6 passed.
- `cargo clippy -- -D warnings` on the three crates (all targets) and the two goat2-host test files, `cargo fmt --check`,
  `check:ratchets`, `check-discipline` and `check-layers.py --manifests`: clean.
- Independent review (Opus 5.6, high), two rounds: 0 P0 and 1 P1, then 0 P0 and 0 P1. The two P3 of the second round are fixed.
- NOT RUN: macOS and Windows, `cargo clippy --workspace`, the other goat2-host integration tests, CI.

## Open Gaps
- Other names a host or its CLI writes at the top of a data folder are not in the list, so a purge of a folder chosen with
  `--data-dir` refuses once they exist (read in the code, not run): `limit_auto_resume.sqlite`, `cua-permissions`,
  `scheduled-tasks` (the folder), `account`, `dev-import-state.json` and `server-update.go`. The channel folders are not
  affected. Next step: confirm each one and add it with a test.
