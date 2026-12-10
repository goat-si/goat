# Mobile: hard freeze on foreground resume until a machine connects

## Goal
Coming back to GOAT Mobile from another app leaves it usable at once: screens backed by the local cache load,
taps and navigation answer, and machines reconnect behind it. Reported on a real iPhone (production build
20261210.3): the UI froze hard after a return from another app until at least one machine had reconnected.

## Baseline & Audit Evidence
Baseline `origin/goat2` at `079b1487826` (2026-12-10).

- Observed (expo-modules-core 58.0.22 source): an Expo `AsyncFunction` that has no queue of its own runs on
  `expo.modules.AsyncFunctionQueue`, ONE serial queue on iOS (`ios/Core/Functions/AsyncFunctionDefinition.swift:20`)
  and ONE `HandlerThread` on Android (`android/.../kotlin/AppContext.kt:70`), shared by every Expo module:
  SecureStore, SQLite (the thread cache, `apps/mobile/src/connection/environment-cache-store.ts`), expo-network,
  FileSystem, Haptics, Clipboard. Even a GoatPen function that takes a Promise and dispatches to `ioQueue` starts its
  body on that queue.
- Inferred from code: GoatPen ran its resume-path Go calls synchronously on that queue (baseline
  `apps/mobile/modules/goat-pen/ios/GoatPenModule.swift:193-235,537-586`, `android/.../GoatPenModule.kt:178-193,454-514`):
  `evictPenTunnelSessions`, `updateAccountRoomNetworkState`, `networkPathSummary`, `localTailnet`,
  `forgetRelayWinners`, the account-room subscribe/snapshot/stop and the direct-address cache writes.
- Inferred from code: every foreground resume calls `evictPenTunnelSessions` (`apps/mobile/src/connection/platform.ts`,
  `resetPenHttpAfterResume` / `evictNativePenTunnelSessions` in `penHttpTunnel.ts`). In Go it reaches
  `relay.Tunnels.Retire` -> `tunnelSock.retire` -> `end` (baseline `pen/internal/relay/tunnel.go:461-465`), which ran
  the WebSocket close handshake in the caller: coder/websocket v1.8.14 `Conn.Close` waits up to 5 s for its write and
  5 s for the peer's close (`close.go:185,199`). A relay tunnel that sat through a background stay usually answers
  nothing, so each retired tunnel held Expo's queue for 5-10 s, one after another.
- Observed (RED test below): `Retire` of a tunnel whose peer never answers the close took 5.002 s on the baseline.
- Effect: after resume every Expo async call (SQLite cache reads, SecureStore, `Network.getNetworkStateAsync`, and the
  start of GoatPen's own `openSocket` bodies) queued behind the eviction, so cached screens did not load and no dial
  could start until the handshakes timed out. That is why the app came back together with the first machine. The same
  `end` also ran synchronously when a dial found a stale tunnel (`openStream`) and when a retired tunnel's last
  session closed, adding up to 10 s to the first reconnect.
- JS audit (read only): the resume handlers in `platform.ts`, `runtime.ts` (one-hop foreground), the socket governor
  and `background-activity.ts` fire native calls without awaiting them and do small bounded work; no overlay,
  `pointerEvents` guard or navigation gate waits on a connected machine. No JS change was needed.

## Decisions
- Go (`pen/internal/relay/tunnel.go`): `end` still fails the tunnel's sessions and drops it from the pool at once;
  the WebSocket close handshake and context cancel run in a goroutine. Only the phone uses these tunnels
  (`relay.WithTunnels` in `pen/mobile/mobile.go`). Ships to phones with the next `GoatPen.xcframework` / AAR build at
  release time.
- iOS: every GoatPen function that calls Go and can wait gets `.runOnQueue(self.ioQueue)`. Android: the same functions
  take a Promise and run on `ioExecutor` (`offModuleQueue`). Calls that never wait and must keep their order with
  their neighbours stay on Expo's queue: `cancelOpen` (after `openSocket` registered its op), `socketPath`, key and
  seal helpers, and the sleep-ingress state calls. JS already awaits each account-room network-state update before
  the next (`syncActiveAccountRoomsNetworkState`), so moving those to a concurrent queue keeps their order.
- Guard: `apps/mobile/modules/goat-pen/native-queue.test.ts` reads both native sources and fails when any GoatPen
  `AsyncFunction` outside a short allowlist runs on Expo's queue, and when a resume-path call is allowlisted.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile-foreground-resume-freeze` | mobile resume-freeze lane | Go tunnel close, GoatPen iOS/Android queues, guard test | see PR (2026-12-10) |

## Verification Proofs
- RED, baseline `tunnel.go`: `go test ./internal/relay/ -run TestRetiringATunnelWhosePeerNeverAnswersTheCloseDoesNotBlock`
  -> FAIL "Retire ... took 5.002448541s". With the fix: `go test ./internal/relay/` -> ok; the new and neighbouring
  tunnel tests pass under `-race -count=3`.
- RED, baseline native sources: `vp test run --project unit modules/goat-pen/native-queue.test.ts` -> 4 failed, listing
  the 12 iOS and 13 Android functions above. With the fix: 4 passed.
- `go test ./...` in `apps/mobile/modules/goat-pen/go` -> ok.
- `go test ./...` in `pen`: all packages ok except `internal/daemon`
  `TestServiceDialEndsWhenTheDaemonStopsUnderBackpressure` ("the writer never got going"), which fails the same way on
  this build machine with the baseline `tunnel.go` restored (3/3), so it predates this change; the daemon does not use
  phone tunnels.
- `pnpm --filter @goat/mobile test` -> 880 files passed, 8368 tests passed, 1 skipped; `pnpm --filter @goat/mobile
  typecheck` -> exit 0; `pnpm check:i18n`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`,
  `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (final-head numbers in the PR description).
- Review: Codex gpt-6.1-terra xhigh, round 1 APPROVE, no P0/P1. Its P2 on Android `subscribeAccountRoom` calling
  `room.stop()` under the module lock is fixed in the same branch; the two other P2s (the guard sees a dispatch
  anywhere in a body, not its position; un-awaited account-room calls may reorder on the concurrent queue, while
  the lifecycle path stays serialized in `platform.ts`) are recorded below.
- `xcrun swiftc -parse GoatPenModule.swift` -> exit 0 (syntax only).
- NOT RUN: Swift type-check / iOS build (the build machine has Command Line Tools, no Xcode).
- NOT RUN: Kotlin compile / Android build (no Kotlin or Android toolchain on the build machine).
- NOT RUN: on-device resume repro; the native fix reaches phones with the next native build.

## Open Gaps
1. Verify on a device build carrying the new `GoatPen.xcframework` / AAR: background 30 s+ with several paired
   machines offline, return, and check that cached threads open and scroll at once.
2. `internal/daemon` backpressure test failure on this build machine: separate from this lane, needs its own look.
3. Review P2 (fix forward): the guard test accepts a dispatch anywhere in a function body, so a Go call added before
   the dispatch would pass; the Android destroy path still closes sockets on Expo's queue.

## 2026-12-10 follow-up: coordinator audit A1-A3 (same PR)
A six-layer mobile freeze audit on another lane (three Terra xhigh audits) found three more P1 blockers in the same
area; the coordinator asked for them on this PR.

- A1 (Android module lock). Observed in code: `pair`, `openSocket`, `createSleepIngress` and `restoreSleepIngress`
  closed or stopped their Go handle inside `synchronized(lock)` when they raced `OnDestroy`, and `OnDestroy` cancelled
  every open under the lock. Fix: decide under the lock, close/stop/cancel after it. The guard now fails when a Kotlin
  `synchronized(lock)` block or a Swift `lock.lock()`..`lock.unlock()` region calls `.close(`, `.stop(` or `.cancel(`;
  RED against the previous Kotlin listed exactly those five regions. Swift already did all of them outside the lock.
- A2 (dial waits for idle closes). Observed in code: `closeIdleForNode` (`apps/mobile/modules/goat-pen/go/session_pool.go`)
  closed the node's idle HTTP sessions one by one and waited for each before the WebSocket, pairing or media dial
  (`socket.go`, `pairing.go`, `media_proxy.go`); a relay socket's close handshake can take 5 s + 5 s on a dead path.
  Fix: close them all at once and wait at most 500 ms (`tunnelPoolCloseIdleWait`); a close still running goes on
  behind the dial, and a node still counting that slot answers 4429, which the dial retries. RED:
  `TestCloseIdleForNodeDoesNotWaitForAStuckClose` (blocked 2 s+ before). Checked, no change: `Op.run` releases the
  caller on cancel while the worker dial runs on inside its own `timeoutMs` context and closes its result
  (`open.go`); it holds no lock or queue.
- A3 (direct-address cache file I/O). Observed in code: `DirectAddrCache` (`pen/mobile/direct_addrs.go`) wrote its file
  under `c.mu`, the lock every dial's `Hints`/`RelayHints` takes, and `SetDirectAddrCacheFile` read the file under
  penbridge's global lock while the native module was being created (Swift and Kotlin `OnCreate`). Fix: writes take a
  numbered snapshot under the lock and write it after (one writer, an older snapshot never overwrites a newer one);
  `NewDirectAddrCacheLoading` reads the file in the background, dial reads wait for it at most 300 ms
  (`directLoadWait`), Forget and Clear wait for it so they apply to the file, and writes wait for it so they never
  replace a file not yet read. RED: `TestDirectAddrCacheReadsDoNotWaitForAFileWrite` and
  `TestSetDirectAddrCacheFileDoesNotWaitForTheFile` (a FIFO stands for slow storage). A first version without the
  bounded wait failed the existing `direct_test.go` cases (the first dial missed the relays the node told the phone),
  which is why reads wait up to 300 ms.
- iOS `ioQueue` is `attributes: .concurrent` (`GoatPenModule.swift:82`); the guard asserts it.

### Review round 2 (Codex gpt-6.1-terra xhigh on 479938dd73a): BLOCK, fixed
- P1: `Hints`/`RelayHints` still wrote the file themselves when eviction dropped an entry, so a dial could wait for
  another write or the load; `ObserveDialResult` could wait for both after the dial. Fix: a dial's read and result
  only record the change and write in the background (`persistLater`); `ObserveDial`'s 4401 forget no longer waits
  for the load. RED against 479938dd73a: `TestDirectAddrCacheDialPathNeverWaitsForTheFile` (both cases blocked 1 s+).
- P2: a write taken while the file was still being read could overwrite what the read merged, and a node this run
  emptied could come back from the file. Fix: the writer encodes the entries as they are when it runs (after the
  read), and nodes this run stored, dropped or forgot (or a Clear) are kept from the file. RED against 479938dd73a:
  `TestDirectAddrCacheFileReadLateKeepsWhatThisRunChanged` (the emptied node came back, in memory and after a reload).
- P2: the `closeIdleForNode` comment claimed the dial retries a 4429; these opens do not. The comment now says what
  happens (the race keeps its other paths; a failed open goes to the app's reconnect backoff) and the wait is 1 s so
  a live cellular close fits inside it.
- No third review round: AGENTS.md caps reviews at two.
