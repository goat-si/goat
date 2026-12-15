# Retire account media when the phone signs out

The shared hint store at `696514abc42` made a pre-existing lifetime issue visible. A registered loopback route held a phone identity after the key left secure storage. The proxy also reused a URL for the same machine and path under a different identity. That could let a player start another request with a retired key. The GOAT 1 client checks cancellation after a pending operation in `packages/pen-protocol/src/client/penFetch.ts` lines 277–284 and 306–310.

## Changes and boundaries

- `apps/mobile/src/features/cloud/mobileCloudSession.ts` queues key deletion, retirement and machine cleanup together. A failed key deletion reports an error. The phone does not rotate unrelated self-paired keys.
- `apps/mobile/src/connection/penHttpTunnel.ts` invalidates the account's generation in JavaScript before awaiting native cancellation. Swift and Kotlin call Go on a worker queue. The native commit advances one owner. The asynchronous sweep only cancels work from earlier generations.
- `apps/mobile/modules/goat-pen/go/session_pool.go`, `http_tunnel.go` and `media_proxy.go` separate owners and generations in the pool, route registration and stream admission. Requests register before waiting for a slot and recheck before dialing and writing. A cancelled response joins the deadline callback before the connection can serve another request.
- App restarts reset the in-memory generation. Account files therefore use a SHA-256 digest scoped to the phone and machine keys and canonical asset path. The file name contains no raw key. A missing key blocks a disk hit. Concurrent writes use generation-specific temporary files. On an older binary account videos use the cancellable download path. Self-paired videos keep the proxy.

## Evidence

The original two-identity test reused a URL. The first fix still allowed a dial or initial write to slip through and allowed a delayed cancellation to interrupt a later response. The regressions at `b75a23c624` and `e1116b19da` cover these cases. Independent confirmation found both corrected. The Go bridge passed its race suite and 15 targeted checks over 50 repetitions under load. The wider mobile run on `b75a23c624` passed 10,851 with two skipped.

The integration at `adf986a9de5` built with the regenerated Go framework and linked Rust in iOS Release Hermes. The Go race suite, 350 mobile tests, type checking, lint and frontend layers passed. Two additional tests then exposed a cross-account disk hit after restart and a file returned while the owner was being retired. Both failed on that build. The correction passed 58 tests across the tunnel, asset and media URI suites, including an unchanged-key disk hit and replacement of either key.

## Limits

A write already past its final check may reach the network. An older native download can finish, but JavaScript refuses its stale result. This does not terminate existing machine WebSockets or erase all cached files. A stalled native retirement can hold the identity queue until restart. No test operated a real account.

NOT RUN: physical network handoff or battery measurements.
