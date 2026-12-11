# Mobile: PenLANDiscovery pause and path change stop blocking the main thread

Branch `mobile/w3a-085-pen-lan-no-main-sync` from `origin/goat2` at `bb25a0a15b`.

## Problem

`PenLANDiscovery.pause()` and `networkChanged(summary:)` in
`apps/mobile/modules/goat-pen/ios/PenLANDiscovery.swift` ran their work with `queue.sync` on the discovery queue.
`GoatPenModule.swift` calls them from the main thread (the background notification and the network path
callback), so the main thread waited behind any browse or resolve work already queued, and a call made from the
discovery queue itself would have trapped.

## Change

Both now queue their work with `queue.async` and a weak capture. The queue is serial, so every later call on it
(`start()`, `status(for:)`, `candidates(for:)`, `stop()`) still sees the pause or path change applied. No caller
depended on synchronous completion: the module only reads state back through those queued calls.

## Proof

RED on `origin/goat2` with the new test `testPauseAndPathChangeDoNotWaitForTheQueue` in
`apps/mobile/modules/goat-pen/tests/swift/main.swift` (it holds the queue with a work item, waits until that item
runs, then requires each call to return within 2 s): `bash apps/mobile/modules/goat-pen/tests/swift/run.sh`

```
FAIL 262: networkChanged returns while the discovery queue is busy
FAIL 268: pause returns while the discovery queue is busy
2 failure(s)
```

GREEN after the fix: the same command prints `ok`. Gates: `pnpm --filter @goat/mobile exec vp test run
modules/goat-pen/index.test.ts modules/goat-pen/android-lifecycle.test.ts` (37 passed),
`pnpm --filter @goat/mobile typecheck`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`
(0 findings).

NOT RUN: iOS Simulator build and run (native module internals only; no UI changes).
NOT RUN: 50-run timing test under CPU load (the 2 s bound is far above the expected microseconds; the blocker is
proven running before the bound starts).
