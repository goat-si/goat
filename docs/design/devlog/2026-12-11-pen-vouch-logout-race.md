# Pen vouch: overlapping pass drops the forget of a committed member

## Goal
`TestVouchInterruptedAfterCommitForgetsRemovedMember/logout` (Pen (Go), ci:full run 48713540332, job 149742459125)
fails at random with `committed member not forgotten`. Find the real cause, fix it, and prove it with a test that fails
deterministically before the fix.

## Baseline & Audit Evidence
- Baseline `origin/goat2` d476065719fc.
- Reported (CI log): the logout subtest admitted the member, then after 3 s the registry still held it.
- Inferred from code, then observed by the regression test:
  - `vouchMembers` (`pen/internal/daemon/vouch.go`) is meant to run one pass at a time; production calls it only from
    `meshVouchLoop`. The test also calls it directly while the daemon's own loop keeps running.
  - In the test hook, `revoke` runs `viewChanged`, which sets `vouchViewChanged` and wakes the loop. The loop's pass takes
    `acctSave` (released by the in-flight pass during its HTTP request) and `reconcileVouchesLocked` treats the in-flight
    member as removed: it queues a forget and deletes the member's `sending` journal entry.
  - That early forget can reach the registry before the in-flight request's registration (the hook's `RegisterNode`),
    so it removes nothing.
  - `AccountLogout` -> `clearVouchesLocked` keeps only `sending` entries; with that entry gone it clears the journal's
    `AccountID`, so the in-flight pass's post-reply reconcile (guarded by `vouchState.AccountID == account`) is skipped
    and the second `vouchMembers` returns at once on the signed-out marker. Nothing forgets the committed registration.
  - In the lost_reply and rotated_token modes the same overlap can happen; they fail only when the early forget wins the
    race too, which is why CI caught the logout mode.
- 50 race runs of the original test on the baseline all passed (the window is narrow without forcing the order).
- Scope of the race (inferred, confirmed by the independent review): production has one `vouchMembers` caller, the single
  `meshVouchLoop`, so passes there never overlap; the overlap came from the test driving a pass beside the daemon's loop.
  The test's `RegisterNode` after the forget also bypasses the registry's 40-minute forgotten-member fence
  (`pen/protocol/CONTRACT.md`), so this is not proof that a compliant registry could resurrect a member. The lock makes
  the one-pass rule hold for every caller, so tests and any later caller cannot reintroduce the overlap.

## Decisions
- Serialize every `vouchMembers` pass with a new `vouchRun` mutex (outermost, before `acctSave`). This makes the
  "one pass at a time" rule hold for every caller instead of relying on there being a single loop; a pass woken while
  another's request is in flight now waits and reconciles after the reply. Production behaviour of the single loop does
  not change. A longer test timeout would not help: the forget is never sent.
- Regression test `TestVouchPassesNeverOverlapAnInFlightRequest` forces the CI interleaving: during the in-flight vouch it
  revokes the member, wakes the loop, waits (bounded) for the loop to drop the journal entry and for every queued forget
  to finish, then registers the member and signs out.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix-pen-vouch-logout-race | Pen vouch race lane | fix + regression test | (filled at push) |

## Verification Proofs
- Regression test on the baseline production code (base `vouch.go`/`daemon.go`, new test kept): FAIL 5/5 across two
  runs, `after 5s: committed member not forgotten`.
- With the fix: `go test -race -count=50 -run 'TestVouchInterruptedAfterCommitForgetsRemovedMember|TestVouchPassesNeverOverlapAnInFlightRequest' ./internal/daemon`
  -> ok, 0 failures (host load average 14-21 on 16 cores during the run).
- `go test ./...` in `pen/` -> 20 packages ok; `go vet ./...` -> clean.
- `pnpm check:ratchets` -> pass; `node scripts/check-discipline.ts` -> 0 findings.
- Independent review (Codex gpt-6.1-terra, high): PASS, no P0/P1; no lock-order inversion (only `vouchMembers` takes
  `vouchRun`; nothing holding `acctSave`, `logoutMu` or `vouchMu` waits for it). P2 fixed forward: the test's hook
  receive no longer blocks.
- NOT RUN: macOS/Windows runs, full `ci:full` Pen (Go) job on the PR head.

## Open Gaps
- P2 (review, pre-existing): `clearVouchesLocked` overwrites `vouches.json` from memory without loading it first, so a
  sign-out or account change after a restart and before the first eligible pass can drop persisted `sending` entries;
  and `vouchMembers` resets the journal on an account switch, dropping preserved old-account `sending` entries. Next
  step: load the journal before clearing, and queue forgets for old-account `sending` entries before a reset.
- P2 (review): the regression test's 2 s wait for the loop's pass is scheduler-dependent on the base code (under heavy
  load the base might pass falsely); it never fails falsely on the fix.
