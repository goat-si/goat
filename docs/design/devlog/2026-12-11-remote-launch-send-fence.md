# Remote launch send fence held across the peer's answer (Spot-Check P1 #15)

## Goal
A capability, memory or ceiling change on the launching machine never waits on (and is never refused
behind) a slow or silent peer answering a remote `thread.launch` that vouches `personalOrigin`, while
no change can still land between the live vouch check and the frame that carries it.

## Baseline & Audit Evidence
Baseline `origin/goat2` 853902ddd3 (2026-12-11).

- Inferred from code: `crates/goat2-host-core/src/mcp/remote_dispatch/remote_launch.rs:304-346` took
  `send_fence_read()` before the vouch check and dropped it after `send_peer_rpc` returned, i.e.
  after the peer's answer, bounded only by `DEFAULT_PEER_RPC_TIMEOUT` (30 s,
  `crates/goat2-host-core/src/mcp/remote_dispatch.rs:70`).
- Inferred from code: exclusive writers use `send_fence_pause`
  (`crates/goat2-host-memory/src/memory/service/policy.rs:223`), bounded by `SEND_FENCE_PAUSE_BOUND`
  (5 s, `crates/goat2-host-memory/src/memory/service.rs:130`) and refusing the change on timeout
  (bot capability/tool edits, memory withdraw, host maintenance, memory reset, Slack commands). The
  tokio `RwLock` queues new readers behind a waiting writer, so fenced provider sends also stalled.
- Observed: the new test `a_capability_change_does_not_wait_for_a_vouching_launchs_answer` failed on
  the base logic (commit 9ffef23096): `send_fence_pause` returned `None` after 5.5 s.
- Inferred from code: the vouch lands on the peer as `origin_bindings[..].personal_origin`; the origin
  never revokes it, and nothing after the answer on the origin read the fence (the old drop came
  before the ledger update). Changes landing while a launch is in flight are already handled through
  the dispatched ledger and pending cancels (`bot/tools.rs` `stop_for_capabilities`,
  `queue_cancels_from`).
- Every other `send_fence_read` caller holds the fence across local work only.

## Decisions
- The fence covers the vouch from its check to the written frame and is released before the answer
  (`rpc_round_trip_with_id` takes the guard and drops it right after the write; early errors drop
  it on return).
- `remote_launch.rs` binds the remote dispatch service once, so `goat2-host-core` stays under its
  production-line ratchet (lanes never edit `scripts/ratchets.json`).
- Two test-only pause points (no-op outside `test`/`test-support`) make the in-flight states
  deterministic: `peer-launch-received:<key>` (peer side) and `remote-launch-vouched:<key>` (origin).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-remote-launch-send-fence-lock` | P1 #15 lane | red test + fix | 0442e95f4f (2026-12-11) |

## Verification Proofs
On 0442e95f4f:
- `cargo test -p goat2-host --test remote_dispatch_pen2` -> 124 passed, 0 failed.
- `cargo test -p goat2-host-core --lib remote_dispatch` -> 42 passed, 0 failed.
- `cargo clippy --locked -p goat2-host-core --all-targets -- -D warnings` -> exit 0.
- `cargo fmt --check` -> exit 0.
- `pnpm check:ratchets` -> exit 0 (`host-core-src-lines` 119651 / 119679).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- Mutation: releasing the fence before the write fails
  `the_send_fence_still_covers_the_vouch_until_its_frame_is_written`.

NOT RUN: `cargo test --workspace`, full CI lanes, Windows/Linux runs, 50x load proof (the tests use
pause points and a bounded fence wait, not a fake child with a deadline).

Independent review (codex gpt-6.1-terra, high, read-only, head 0442e95f4f): approve, 0 P0 / 0 P1.

## Open Gaps
- P2 (review): the invariant test pauses before the guard is handed to the RPC, so a regression that
  drops it between that point and the socket write would pass; a test with a controlled pending
  write (and a partial-write/timeout case) would pin the write boundary. Fix forward.
- P2 (review, predates this change): \`crates/goat2-host-core/src/core/actor/started.rs:56\` holds the
  read fence across \`EngineSession::shutdown()\` (lines 90 and 110), which can await provider calls;
  audit whether shutdown can move outside the guard without weakening session registration. Fix
  forward.
