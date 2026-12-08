# goat2-client slice 8: shared reconnect backoff, phone handshake and silence watchdog

## Goal

Eighth `@goat2/client` slice (lane REFACTOR-CLIENT-S8-HOST-WS-CORE). Move the connection logic that the Web host
client (`apps/web/src/host/`) and the phone runtime (`packages/v1/client-runtime`) each implement into
`packages/goat2-client/src/`, rewire both sides, and keep every timing, reset point, error text and close code.
Out of scope: Slice 7 (`remoteCaps`, `threadIdentity`, `cardSnooze`, the `apps/web/src/v1/packages/` mirror).

## Survey (inferred from reading code at base e08a369e15)

| Concern | Web | Phone | Outcome |
|---|---|---|---|
| Reconnect ladder | `transport.ts` hand-rolled 500 ms doubling to 8 s, reset on open and wake | `connection/reconnectBackoff.ts` Full Jitter 300 ms .. 30 s, reset after 30 s healthy uptime or network change | Shared `createReconnectBackoff` with per-caller policy, jitter and reset rule |
| Resync ladders | `client.ts` inbox resync table 25, 50, 100, 200, 250 ms | `rpc/client.ts` `subscriptionRetryDelay` (goat2 thread subscription resync), `connection/loopbackHost.ts` `retryDelayMs` | Shared `backoffCeilingMs` |
| Inbound frame parse | `transport.ts` bare `JSON.parse` (a `null` frame reached the handlers) | `goat2/wire.ts` and `goat2/phoneHello.ts` each check text, size cap, JSON, object with type | Shared `parseInboundFrame`; the host caps every outbound frame at `HOST_FRAME_MAX_BYTES` (goat2-host-ws `ws/mod.rs`, `ws/peer.rs`) |
| phone_hello + protocol version | none: the desktop route has no hello | `goat2/wire.ts` and `goat2/phoneHello.ts` each decode and gate `minProtocolVersion` | Shared `acceptPhoneHello`, `createPhoneHandshake` |
| Silence deadline | `transport.ts` wake probe (one ping interval + 3 s after a wake, ends at the first frame) | `goat2/wire.ts` coalesced 90 s watchdog | Shared `createSilenceWatchdog` over `TimerPort` |
| Subscription bookkeeping | one handler per feed in `client.ts` and the feed classes, renewed in `onState("open")` | generic `subId` map in `goat2/wire.ts`; each session is a new Effect scope | Not shared: no common logic. A web-internal watcher-owned subscription helper is a candidate for a later slice |
| ping/pong | `store.ts` | `goat2/wire.ts` | Not shared: one line each, in different layers |

## Decisions

- Each side keeps its policy. The Web keeps no jitter (one local host per page) and its reset on every open; the
  phone keeps Full Jitter and the 30 s healthy-uptime reset that `apps/mobile` `mobile-socket-governor.ts` relies on.
  `connection/reconnectBackoff.ts` re-exports the shared names, so `@goat/client-runtime/connection` is unchanged.
- The Web transport now drops a message that is not a JSON object with a string type (before, `JSON.parse("null")`
  reached the frame handlers), or one over the host frame cap, which the host never sends.
- Error texts stay per caller: the wire keeps "Expected text frame", "Duplicate phone_hello" and the rest, and
  `readPhoneHello` keeps its own phrasing, through small reason-to-text maps.

## Verification (observed at 7bed744f58)

- `packages/goat2-client`: `pnpm exec vitest run`: 16 files, 116 tests passed; `tsc -p tsconfig.json` exit 0.
- `packages/v1/client-runtime`: `pnpm exec vp test run src/goat2 src/connection/reconnectBackoff.test.ts
  src/connection/supervisor.test.ts
  src/connection/supervisor-offline-retry.test.ts src/connection/supervisorProbe.test.ts src/connection/loopbackHost.test.ts src/rpc`: 87 files, 735 tests passed.
- `apps/web`: `pnpm exec vitest run src/host`: 509 of 510 passed. The failure,
  `remoteThreadOps.test.ts` (`memory_search`), fails on base e08a369e15 too (1 failed, 20 passed with this
  change stashed).
- `pnpm -r typecheck`: exit 0. `pnpm check:ratchets`: exit 0. `node scripts/check-discipline.ts`: 0 findings.

NOT RUN: `apps/mobile` jest suites and the `GOAT Dev iPhone` simulator (no `apps/mobile` file changed; its imports of
`@goat/client-runtime/connection` are covered by `pnpm -r typecheck`). NOT RUN: Playwright/e2e and full CI.
