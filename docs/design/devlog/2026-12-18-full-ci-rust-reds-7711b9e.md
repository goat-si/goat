# Full-suite Rust reds on goat2 7711b9e (run 50108157644)

## Goal
The four Rust tests that failed `lane=full` CI run 50108157644 on `goat2` `7711b9e00901` pass again, each
fixed at its cause: a stale phone hello expectation, a Hub learner judged unreachable while one entry
behind, and a peer-router wait that kept a stopped host (and its store lock) alive.

## Baseline & Audit Evidence
Baseline `origin/goat2` `a64ad17588` (2026-12-18). All four reproduced there (observed):

| Test | Symptom on the baseline |
|---|---|
| `goat2-host` `tests/phone_ws.rs` `paired_phone_end_to_end_hello_cards_start_thread_subscribe_and_presence` | hello capabilities carry `board_ws/2`, the expectation does not |
| `goat2-host-bot` `bot::pool::tests::issue_6215::local_only_routines_never_block_the_bots_other_timers_or_copies` | `pool_6215_tests.rs:176` `left: [] right: ["retry"]`, 15 of 15 runs |
| `goat2-host` `tests/remote_dispatch_pen2.rs` `launched_by_distinguishes_local_launch_local_subagent_and_remote_dispatch` | reopening a stopped peer's store: `Locked` |
| `goat2-host` `remote_dispatch_pen2` `...message_reliability::pending_origin_report_survives_worker_restart_and_preserves_correlation` | `store of peer-b stays locked: Locked` after 10 s of retries |

Causes (observed with temporary instrumentation, then read in code):

1. **`board_ws/2` (expected).** #6240 advertises `BOARD_WS_V2_CAPABILITY` next to `board_ws/1` in the phone hello
   (`crates/goat2-host-ws/src/ws/phone.rs`, hello capabilities) and the mobile client reads it
   (`apps/mobile/src/state/goat2PhoneCapabilities.ts`). The test was not updated.
2. **#6215 timer claim.** The test writes routine `retry` (an ordinary Hub write commits a Dirty entry) and claims
   at once. The claim's `reserve()` probes the learner, whose transfer `receive` compares the request scope with
   its own applied state exactly. The learner had not applied the entry the owner had just committed
   (scope revision 4 against its 3, logged on every failing run), answered `stale Hub request`, and
   `reachable()` dropped it. With no replica left, the sole owner of a two-machine fleet reserved an unprotected
   revision, and `verify_roster_write` refused the claim before `claim()` ran ("Hub roster requires a sealable
   revision"). Production effect: a healthy learner one entry behind (until the next heartbeat) is treated as
   unreachable, a timer right after a bot write is refused, and a write right after another is left unprotected
   until a later flush.
3. **`Locked` after restart.** #6245's `opencodex_child_link::restore_when_ready` (called by every
   `peer_router`) spawns a wait of up to 120 s, polling every 2 s, that holds `Arc<dyn WsHost>`. It never looked at
   the supervisor's shutdown, so after `host.shutdown()` the host, its `Arc<Store>` and `store.lock` stayed held
   for up to two minutes. Other recent background loops (Board v2 doorbell, `remote_board`) do not outlive
   shutdown in these tests: with only this fix both restart tests pass.

## Decisions
- Phone hello: assert both board capabilities through the contract constants.
- Hub transfer `receive` waits, only for a request whose scope is ahead of this machine's (same record and pair,
  every counter forward or equal), until its Raft apply catches up, bounded by
  `min(2 x heartbeat, election_timeout_max / 2)` (600 ms direct), inside the sender's probe budget. The scope still
  has to match exactly afterwards; a request that is not ahead is judged at once.
- `ChildLinkSupervisor::closed()` exposes the existing `closing` signal; `restore_when_ready` races its wait against
  it and returns, dropping the host, as soon as the host shuts down.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/full-ci-rust-reds-7711b9e` | GOAT thread (this lane) | the three fixes above | see the PR |

## Verification Proofs
On the branch (based on `a64ad17588`), observed now:
- `cargo test --locked -p goat2-host-bot --lib issue_6215::local_only`: base 15 of 15 fail (`:176`), fixed 15 of 15
  pass; the full `issue_6215` filter passes.
- `cargo test --locked -p goat2-host-core --lib opencodex_child_link_restore_wait`: fails without the ports change
  ("the wait still holds the host after shutdown"), passes with it.
- `cargo test --locked -p goat2-host --test phone_ws`: 24 passed. `--test remote_dispatch_pen2`: 136 passed; the two
  restart tests 24 of 24 under three parallel copies for eight rounds (`RUST_TEST_THREADS=4`).
- `cargo clippy --locked -p goat2-host-bot -p goat2-host-core -p goat2-host-ports -p goat2-host-service -p goat2-host
  --all-targets -- -D warnings`, `cargo fmt --all -- --check`, `pnpm check:ratchets`, `git diff --check`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`: all exit 0.
- Independent review (Codex `gpt-6.3-astra`, high): P0 0, P1 0, P2 2, P3 1; approved, fix forward.

NOT RUN: `lane=full` CI on the branch head (release-cut gate, not per PR).

## Open Gaps
- P2 (review): `restore_when_ready` stops racing shutdown once Pen is ready, so a shutdown during a saved record's
  `ocx-child` status check can still hold the host up to that check's timeout. Next: race the whole
  ready-and-restore future and join the task on shutdown.
- P2 (review): `catch_up` bounds its wait by the receiver's timings, the probe by the sender's; with a direct sender
  and a relay receiver the wait can outlast the probe (only the reply is lost, no check is relaxed). Next: bound by a
  budget both sides agree on and test mixed presets.
- P3 (review): the new host-core test counts the wrapper `Arc` and yields at most 64 times; a completion signal
  would be sturdier.
- Observed, not caused here: a full parallel `cargo test -p goat2-host-bot --lib` on a busy Mac fails the same 10
  `clear_session_tests` / `slack_runtime_tests` 5 s waits on the base and on this branch (331 passed, 10 failed
  both); they pass serially.
