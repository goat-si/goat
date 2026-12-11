# Pen relay recovery: learned-relay test race

## Goal

`TestANodeLearnsTheRelayAMemberAnsweredOnAndKeepsItWhenItsOwnRelayDies` (`pen/internal/daemon`) passes every
time, with the production recovery behavior unchanged.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `25770db0518`.
- Reported: `ci:full` run 48720586057, job `Pen (Go)` 149765749701, failed after 30.00 s at
  `relayrecovery_test.go:173` (the first `waitRelay(a, r2, learned)`) with "the pen daemon is not running". The
  test context (30 s) also drives the daemon's `Run`, so that error is the deadline stopping the daemon while the
  wait still polled; the real failure is that `a` never showed r2 as a learned uplink.
- Inferred from code, then observed: `recoveryMesh` moves `b` to r2 with both nodes on the build list [r1, r2], so
  `b`'s plan has r1 as a fallback relay (`relayrecovery.go` `relayPlan`). When `b`'s r2 uplink comes up,
  `onUplink` (`daemon.go`) runs `pushAll`; `b`'s push finds `a` on r1 through the fallback race and
  `noteMemberRelay` (`push.go`) learns r1 and opens an uplink there. That is the designed recovery. If that
  uplink is up before the test's push from `a`, `a` reaches `b` over its configured r1, learns nothing, and the wait
  for a learned r2 never ends. The CI log shows exactly one "learned" line (`b` learning r1), as in the forced
  reproduction; a passing run shows two (`b` learns r1, then `a` learns r2).
- Observed: a probe that waits for `b` to be online on r1 before `a`'s push failed 5/5 on the baseline, one run with
  the CI message verbatim.

## Decisions

- Test defect, no production change: `b` coming back to r1 is relay recovery working. A timeout bump or retry would
  not help (the wait cannot succeed once `b` is on r1).
- `recoveryMesh` takes each node's build list. This test gives `b` the list [r2] (a newer build that dropped the
  retired relay), so `b` has no fallback relay and cannot learn r1; `a` keeps [r1, r2]. The dormant-node test keeps
  [r1, r2] for both.
- The test also waits until r1 drops `b`'s cancelled uplink (`waitOffline`) before `a` pushes, so "b is no longer on
  r1" holds when the push runs (a cancelled uplink stays registered at the relay until its socket ends).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-pen-relayrecovery-race` | pen CI fix lane | `pen/internal/daemon/relayrecovery_test.go`, this entry | see PR (2026-12-11) |

## Verification Proofs

See the PR description for the commands and results on the branch head.

## Open Gaps

None known.
