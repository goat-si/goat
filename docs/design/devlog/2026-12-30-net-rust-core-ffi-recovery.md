# Mobile Rust core: probe limit and ordered lifecycle steps

## Goal
A phone leaves a dead connection in bounded time even while unrelated frames arrive, and a late background step never turns off an app that is already back in front.

## Baseline & Audit Evidence
Base `204e1710d3fad841c77f9ff73c922c7304b53927`. Findings A02-Rust (P1) and A06 (P2) of the NET-A audit, confirmed by reading and by tests that fail on this base.

- A02: `crates/goat2-client-core/src/supervisor/link_probe.rs:92-147` computed both deadlines from the last byte. A frame each second kept an unanswered check open for good.
- A06: `crates/goat2-client-ffi/src/native_client_ffi/lifecycle.rs:289-309` and `:515-533` compared the epoch and then called the supervisor and the workspace. `crates/goat2-client-ffi/src/supervisor_ffi/handle.rs:333-358` changed the link mode before it took the state lock.

## Decisions
- A check ends 180 s after its first question, whatever else arrives (`PROBE_ANSWER_LIMIT_MS`). The existing slow-stream test allows an unanswered check for 120 s, so the limit had to be longer. The silence limits stay as they were.
- Wakes, path changes and a check that takes over keep the first limit while frames still arrive. After silence, or when the app was frozen for more than 10 s past the limit, the check asks again.
- The 10 s grace for a replacement dial counts from the limit, so later wakes cannot renew it.
- The supervisor phase, the link mode and the workspace foreground compare the epoch under the lock that publishes them. The epoch moves before the newer step publishes, so the newest step always lands last. The lifecycle lock is not held for it, and listeners still run with no lock held.
- The session surface now changes together with the runtime foreground under the lifecycle lock. It has no listener.

## Active Branches/SHAs
| Branch | Scope | Base |
|---|---|---|
| `fix/net-rust-core-ffi-recovery` | both fixes, Stage 1, not merged | `204e1710d3` |

## Verification Proofs
- Final core test file on base production code: 3 failed, 43 passed. With the fix: all pass.
- `a_stale_transition_never_overwrites_a_newer_one` on base code with the pause points added: supervisor phase and probe admission wrong when paused before the supervisor, workspace wrong when paused before the workspace, in both directions. With the fix: passes.
- Comparing the epoch just outside the lock fails `a_transition_that_begins_during_a_publication_lands_last`. Not inheriting the limit fails two core tests.
- Gate results on the final commit are in the pull request.

NOT RUN: iOS and Android app builds, simulator, emulator and physical devices.

## Open Gaps
1. `crates/goat2-mobile-transport/src/liveness.rs:607-635`: the transport's own check has the same moving deadline.
2. `crates/goat2-client-ffi/src/native_client_ffi/pipeline/inner.rs:351-368`: a surface change writes the session surface and the workspace foreground without the epoch, and a resume can write an older surface back.
3. A background close can be dropped when a resume wins before the command is pumped (`pen_bridge.rs:551-557`).
4. Direct supervisor calls by the apps carry no epoch. Going to the background or offline clears a check, so its limit starts again.
