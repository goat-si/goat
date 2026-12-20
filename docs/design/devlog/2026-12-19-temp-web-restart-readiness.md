# Temp web restart readiness

## Goal

Keep `TestTempWebRestartPersistenceRefusesReplayAndRevoked` deterministic after a daemon restart. The test must assert the persisted 4401 refusals after the restarted daemon's new relay uplink is ready.

## Baseline and diagnosis

Baseline `a2e6438f1316d3500b73fca558ea8934f4471495`. The exact test passed 50/50 on the baseline and the four `TestTempWeb*` tests passed 20/20. The baseline failure was reproduced twice in 400 runs under four-core CPU saturation. Both failures were `closed 4404` at `temp_web_test.go:460` in the first replay after restart.

`startWith` waits on `relaytest.Server.WaitOnline`, which accepts an already-online node ID. After the first daemon stops, the relay can still report the old uplink online while its socket is draining. The restart then passes that check before its new uplink is authenticated. The service registration is local and already present, but the client reaches the relay during the gap and receives 4404. A diagnostic run observed the old node online immediately after daemon stop in 199 of 400 stressed runs. The two `node_not_registered` 403 messages come from the fake login server because this test binds an account without registering the node. They are unrelated to the 4404.

## Fix and verification

Commit `43374999595db259f8a2bd05236c2d9a25716429` adds `WaitUplinkSocketsDone` after stopping the old daemon and before the restart's `Online` check. The `a.done` result is restored before the wait, so a drain failure cannot starve the cleanup receiver.

- `go test ./internal/daemon -run '^TestTempWebRestartPersistenceRefusesReplayAndRevoked$' -count=50` passed.
- `go test ./internal/daemon -run '^TestTempWeb' -count=20` passed.
- Four parallel copies of the fixed test, 100 repetitions each, under four busy CPU workers passed 400/400.
- `gofmt -d internal/daemon/temp_web_test.go` produced no diff.
- `git diff --check` passed.
- Independent Codex gpt-6.1-terra high review round 2 found no P0/P1 blockers.
- NOT RUN: full release CI, live login services, real relay services, race detector, merge and push.
