# Roaming during mobile HTTP setup

## Goal and audit

Keep a batch of HTTP fetches from failing together behind an obsolete connection attempt on wake or network change. Preserve active transfers, reuse and retry limits. Branch `goat2_roam1214_native` starts at `75f3f8969170`.

Inferred from that baseline, with paths relative to the repository.

- `apps/mobile/src/connection/platform.ts:332-341,495-504` signals eviction on a network change or foreground probe. `apps/mobile/src/connection/penHttpTunnel.ts:262-272,556-563` also cancels older GETs on a reset and may retry once. A new request can arrive while native eviction or an older dial is pending.
- `apps/mobile/modules/goat-pen/go/http_tunnel.go:219-222,307,358` shares the pool between downloads and uploads. In `session_pool.go:329-364`, a stale success gets dropped but the old dial holds the dialing slot until completion. Its failure can reach all current waiters. Replacing a dial before any HTTP bytes are sent must never replay an upload.
- `pen/mobile/mobile.go:373-397` already provides setup cancellation. `pen/internal/pathrace/pathrace.go:478-506` checks cancellation around confirmation. `pen/internal/daemon/clients.go:344-366` explains why confirming an abandoned phone session can displace a working one. `pen/internal/relay/tunnel.go:76-90,260-271` retires shared tunnels separately from an individual open. None of these shared mechanisms needs a protocol change.
- GOAT 1 at `bd37d35b333b`, `packages/pen-protocol/src/client/penFetch.ts:229-250,268-281`, removes an aborted waiter and closes a late single stream. It has no equivalent Go pool. Preserve the GOAT 2 pool's ordinary same-path cancellation and retention behavior.

## Verification plan

Observe the first handshake at a local relay before switching. Count failed fetches, new dials and peer closure. Exercise repeated switches, genuine offline and terminal answers, busy and idle transfers, cancellation and bounded retries. Use synthetic data only. Treat setup work as a proxy for radio use.

Baseline observation at `75f3f8969170`. From `pen/`, `go test -p 2 -parallel 2 -count=1 -v -run '^TestLatencyBudgetsUnderEachNetworkProfile$' ./mobile` passed LAN, good 5G, lossy 4G, blackhole handoff and relay-only CGNAT. Handoff redial took 57 ms after the simulated cut. That test dials directly and does not exercise the bridge's single pending dial. The existing focused pool and HTTP tests also passed under the race detector before any production change.

## Audit decisions

Grok A called out the ambiguity of 4408. It means timeout, including cancellation during handshake receive (`pen/internal/session/session.go:393-395` at `75f3f8969170`). Require both an explicit change of the pool epoch and a cancellation-shaped result. Preserve ordinary timeout, offline, refusal, crypto and cap errors. Keep the dialing slot until its owner returns. Only a new eviction can interrupt a successor. Do not reset the waiting operation's deadline.

Check both orphaned attempts after cancellation and concurrent waiters. The review described a serial queue, but `apps/mobile/modules/goat-pen/ios/GoatPenModule.swift:99` declares a concurrent queue, used at lines 286–288 and 512. Both orderings matter.

## One shared replacement served all 12 queued fetches

Observed with `go test -p 2 -parallel 2 -count=1 -run 'TestTunnelPool(EvictedHandshake|StoppedExchange|EvictionErrors|RepeatedSwitches)' .` in `apps/mobile/modules/goat-pen/go`. Red test commit `c85594f729` carries baseline production code. Fix `a4b5fad774` passes the same cases with the private dial fixture updated for the attempt parameter.

| Synthetic case | Before | After |
| --- | ---: | ---: |
| Failed fetches queued behind a canceled GET across one eviction | 12 of 12 | 0 of 12 |
| New HTTP sessions for those 12 fetches | 0 | 1 |
| Elapsed until old peer reported close, one local sample | 3.013 s | 5.49 ms |
| Dials started for 12 pre-stopped exchanges with distinct service keys | 12 | 0 |

`session_pool_roam_test.go:22-128` at `a4b5fad774` holds a loopback WebSocket after the first real Pen handshake frame. The first dial has a deliberately short 3 s budget. The peer waits to read the close until all 12 requests queue. A local HTTP server over a pipe serves the replacement. This checks delivered response bodies and the close frame. It measures neither native queue scheduling nor radio energy.

In `session_pool.go:62-70,255-275,328-366,404-407,535-545` the pool owns the pending attempt and picks paths from a live waiter. Explicit eviction cancels setup without taking the slot away until the dial returns. Same-path cancellation can still warm a shared session. No active HTTP exchange is replayed by this change. Existing idle eviction and busy-stream retirement remain in effect. A detached shared tunnel upgrade may continue. A completely silent peer can still delay close acknowledgement. A confirmation already on the wire cannot be recalled.

## Verification at a4b5fad774

Observed with offline dependencies, isolated scratch and two Go workers. All commands below exited zero.

- Bridge `go vet -p 2 .`, clean `gofmt -l` on all changed Go files, `git diff --check 75f3f8969170 HEAD` and `node scripts/check-discipline.ts 75f3f8969170 HEAD` (zero findings).
- Bridge `go test -p 2 -parallel 2 -count=50 -race -run 'TestTunnelPool(EvictedHandshake|StoppedExchange|EvictionErrors|RepeatedSwitches|EvictedWithoutDemand)$' .` passed. Repeated explicit path switches serialize, cancellation without demand drains, and ordinary timeout, refusal, crypto, offline and cap cases preserve their errors.
- Bridge `go test -p 2 -parallel 2 -count=1 -race -run 'Test(TunnelPool|EvictTunnelSessions|TheDefaultPool|CloseIdleForNode|CancelReleasesPendingPenHandshake|PreCanceled|FetchToSink|Upload|HTTPTunnel|RefusedOpen|ABusyOpen|OverCapOpen|ANotListedOpen|AnUnregisteredOpen)' .` passed, including busy and idle background eviction and upload replay protection.
- From `pen/`, `go test -p 2 -parallel 2 -count=1 -race -run 'Test(CanceledWinnerLeavesFourPhoneSessionsAlive|DialAttemptCloseOnlyCancelsSetup|DialsShareOneRelayTunnelWhereTheRelayOffersIt|ASeededSimulationOfDropsForegroundSwitchesAndRevocationLeavesNoOrphansAndNoDuplicateRuns)$' ./mobile` passed, including slot survival and the seeded local switching, loss, background and revocation simulation.

NOT RUN: Device, live-network, battery or production interruption measurements. No fleet-wide 10× result can be inferred. No native builds, Rust builds, external CI or unrelated suites in this Go-only lane.

Repeating the last two selections with `-json` and without `-race` reported 69 bridge and 6 Pen passing tests including subtests, zero failures and zero skips.

## Independent review and remaining limits

Grok A passed after clarification of its three findings. The independent Grok C review passed the code at `a4b5fad774` with no P0/P1. Two timing limits remain. A real 4408 overlapping eviction is indistinguishable from cancellation at handshake receive. The next timeout without a new eviction still fails. A shared setup that started before the last waiter stopped can continue until its own timeout unless an eviction arrives. Tying it to any one waiter would cancel work shared by others. The module README at `apps/mobile/modules/goat-pen/README.md:9` omits pending setup cancellation and falls outside this lane's write scope.
