# 2026-12-08 Mobile freeze on home Wi-Fi

Owner report (2026-12-08 16:02 KST): since the last TestFlight the GOAT 2 iPhone app is very heavy and freezes. Field
experiment the same afternoon, same phone and hosts: home Wi-Fi with Tailscale off is slow, 5G with Tailscale off is
fast, home Wi-Fi with Tailscale on is faster again.

Base: `origin/goat2` 1394bb6c3e. Branch `goat2_fix_mobile_freeze`.

## Root cause: a slow saved relay held every phone session

- Measured from a Mac on the same home network (KT): the workers.dev Pen relay is served from Cloudflare `colo=LAX`
  (`/cdn-cgi/trace`), traceroute leaves KT at about 10 ms and reaches Cloudflare at about 138 ms. TCP connect 140 ms,
  TLS 285 ms, first byte 450 ms over five samples. The Oracle Seoul relay (`158-180-76-7.sslip.io`) from the same
  network: TCP 8 ms, TLS 20 ms, first byte 28 ms. cloudflare.com itself is served from `colo=ICN` on that network.
- A phone session to a Seoul host through the workers.dev relay therefore hairpins through Los Angeles: about 270 ms per
  round trip before any work, and every request, page load and frame pays it. On 5G the carrier reaches Cloudflare
  locally; with Tailscale on the phone wins a direct tailnet path and skips the relay.
- Why the phone stayed on it: `pen/mobile/mobile.go` races the node's saved relays (pairing QR plus relays the node
  told it within 7 days) as primaries and the build's other allowlisted relays as fallbacks, and
  `pen/internal/pathrace/pathrace.go` started a fallback only after every primary had *failed*. A slow relay never
  fails, so the Oracle relay (on the release allowlist since 9aab815f64) was never raced.
- Ruled out with evidence: the hub's direct LAN listener (off since 09:23 KST, no direct socket from the phone in a live
  90 s capture), host CPU (0.5-19 %), reconnect storms (no phone close/reset lines), the Go client read loop and the
  native inbound batcher (both drain independently of JS), blackholed Tailscale direct candidates (the race cancels
  them and starts relays within 100 ms), the `goat-websocket` removal in #4416 (GOAT 2 traffic uses goat-pen), and
  the persist throttle port in #4425 (equivalent to the code it replaced).

## Fixes (red-first)

| Commit | Change | Fail-before proof |
|---|---|---|
| 9d048223ba (+ test commits) | Fallback relays also join when no saved relay has won within 250 ms of starting (`FallbackHeadStart`); contract text in `pen/protocol/CONTRACT.md` "A phone's fallback relays". Also applies to node relay recovery (`pen/internal/daemon/race.go`). | `pen/mobile/relay_slow_test.go`: stalled saved relay, 5 s dial fails on base (context deadline), wins on the allowlisted relay after the fix. |
| 610c5ee3c4 | Turn cards read a cached per-environment `KnownMachines` (`createKnownMachinesSelector`), so fleet frames that keep machine ids and names do not re-render them. | `TurnThreadCards.test.tsx`: 20 counter-only fleet republishes, 8 -> 48 card renders before, 8 after. |
| 31a5559627 | `useRelayedThreadMachineInterest` subscribes to the relayed machine's name only; the open `ThreadRouteScreen` no longer re-renders on every fleet frame. | `useRelayedThreadMachineInterest.test.tsx`: the route re-rendered on fleet frames that keep the machine's name before (render count above mount), not after; a rename still re-renders once. |
| 6ccb0c741f | An identified GOAT 2 session keeps one `subscribe_host_status` (the extra drain stays for probe sessions only). | `session.test.ts`: 2 subscriptions before, 1 after. |

The two render fixes and the host_status dedupe are JS-thread load reductions found by the parallel audits; they are
not the Wi-Fi cause.

## Shipping note

`GoatPen.xcframework` is vendored. The next TestFlight must rebuild it from this tree
(`PEN_CHANNEL=release apps/mobile/modules/goat-pen/scripts/build-pen-mobile.sh ios`), or the relay fix is not in the
app.

## Remaining P2 (not fixed here)

- `packages/goat2-client/src/cardSync.ts` launcher change: O(K*N + K^2) per `cards_changed` burst of K new cards
  (`shellMethod.ts` calls it per card, since febdbf49a9).
- `apps/mobile/src/connection/runtime.ts` stringifies an oversized shell baseline on every throttled write before the
  512 KiB check rejects it (older than this window).
- `apps/mobile/src/native/useRetryingImageSource.ts` retries at once when the resolver identity changes; no proven loop.

## Verification

- `pnpm test` in `apps/mobile`: 808 files, 7863 passed, 1 skipped.
- `vp test run` in `packages/v1/client-runtime`: 458 files, 5121 passed; `packages/goat2-client`: 23 files, 171 passed.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings): pass.
- `go test ./internal/pathrace/ ./mobile/` in `pen`: pass.
- `go test ./internal/daemon/`: `TestServiceDialEndsWhenTheDaemonStopsUnderBackpressure` fails ("the writer never got
  going"), and fails the same way on the base `pathrace.go`; every other daemon test passes.

NOT RUN: a TestFlight or simulator build with a rebuilt GoatPen.xcframework; an on-device check that the phone now picks
the Oracle relay on home Wi-Fi; Pen critical CI; 50-run load proof of the new relay test (it holds no child and arms no
deadline against a child).
