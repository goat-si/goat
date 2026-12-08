# Older herdr-core (`hc`) left running after an app update

## Goal

After an app update (or a switch between GOAT 2 channels) the machine's `hc` core can keep running
the previous release's binary. The host only reported the version drift. Now, when no terminal runs in
that older core, the host moves it to its own `hc` once per host start, and keeps it when any terminal runs.

## Baseline & Audit Evidence

- Baseline `origin/goat2` `391aef7c0d`.
- Reported (owner, 2026-12-08): a Mac upgraded from the Dev app to the Nightly app kept the core started from the
  Dev app's bundled `hc`; `daemon_diagnostics` showed the drift and nothing replaced it.
- Inferred from code: `crates/goat2-host-terminal/src/terminal/client.rs` `evaluate_hc_version` and
  `service.rs` `record_daemon_diagnostics` only log and store the drift; `connect_client` adopts any core that answers.
- Observed (isolated hc session, Linux x86_64): `hc server restart` run from the 0.1.22 binary against a 0.1.21 core
  brings up a 0.1.22 core from the 0.1.22 binary; a live terminal stays live in the old holder (`holders[].terminals`
  and `live` still 1); finished terminals stay in the core. With no core running, `server restart` starts one.

## Decisions

- Restart with `hc server restart`, never `server.stop`: `server.stop` ends programs, and a terminal opened between
  the count and the stop would die (the race in `docs/design/macos-tcc-external-volumes.md` decision 2).
- Only an older release (numeric `major.minor.patch`) is restarted. A newer core (another channel's newer app, a
  person's `hc update`) or one without a version is kept, so two channels never take turns restarting it.
- Version only, no binary path check: a same-version core from another path speaks the same protocol, and each
  channel's host starts it from its own data dir, so a path rule would restart it at every channel switch.
- Running terminals = max(`server.status` `live`, sum of holders' `terminals`, non-finished `terminal.list`
  records); each call gives up after 2 s (it runs under the connection lock, `HcClient::call_within` forgets the
  call), and a failed, timed-out or malformed count keeps the core and uses up the attempt.
- Only callers that may start a core (`connect_client(true)`) may restart one. The close and reap paths
  (`try_existing_client`) run under 5 s timeouts and must never start a core, so they adopt any core as it is
  (review round 1, P1). A connection they make to an older core is marked pending: the first caller that may start
  a core checks it on that cached connection, once, and only while the cache is its only handle
  (`HcClient::handles`), so a restart never cuts off a cleanup in flight (review round 2, P1: startup reap
  usually connects first, so without this the check never ran).
- Bounded: the attempt flag is set before the restart and never cleared for the life of the service, so a failed
  restart, or an older core that wins the start, is reported and kept.
- The restart runs the same `hc` the host would start a stopped core from (`program_to_start`: the stable copy in
  the data dir on macOS), with the same scrubbed environment and `CREATE_NO_WINDOW` on Windows.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_hc_stale_daemon_replace` | lane FIX-HC-STALE-DAEMON-REPLACE | `crates/goat2-host-terminal`, this entry, TCC design note | see PR |

## Verification Proofs

- Red first: the fake-core tests `an_older_core_with_no_running_terminals_moves_to_this_hosts_hc` and
  `a_failed_restart_is_tried_once_per_host_start` failed on the baseline (no `server restart` call); the real-hc
  test `real_hc_older_core_moves_to_this_hosts_hc_once_no_terminal_runs` failed on the baseline (core stayed stale).
- `cargo test -p goat2-host-terminal` -> all pass with the change.
- Review round 1 (Codex terra xhigh) blocked on two P1s: an unbounded count under the connection lock, and restarts
  from the never-start close/reap paths. Their tests (`an_older_core_that_hangs_on_the_count_is_kept_and_asked_once`,
  `paths_that_never_start_a_core_never_restart_one`, plus P2 `an_older_core_whose_count_is_malformed_is_kept`)
  failed on the round-1 commit and pass after the fix.
- Review round 2 blocked on one new P1 (the cached never-start connection skipped the check for the life of the
  connection). `paths_that_never_start_a_core_never_restart_one` now checks cleanup first, then `list` on the same
  connection: it failed on `866dda4576` and passes after the fix. Two review rounds is the lane maximum.
- `GOAT2_HC_SMOKE_BIN=<hc 0.1.22> GOAT2_HC_SMOKE_OLD_BIN=<hc 0.1.21> cargo test -p goat2-host-terminal --lib
  terminal::tests::real_hc -- --ignored` -> 2 passed (Linux x86_64).
- NOT RUN: the real-hc test on macOS (TCC stable copy path) and Windows (named pipe).

## Open Gaps

- A core that stays older because terminals keep running in it is moved only at a later host start or reconnect
  after they end; there is no watcher that restarts it the moment the last terminal ends.
