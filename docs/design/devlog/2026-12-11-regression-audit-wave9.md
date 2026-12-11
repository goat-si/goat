# 2026-12-11 Regression audit, Wave 9

Range `4175e8f4f47..36b2e56863` on `goat2` (5 PRs): #5182 Muse stop during start, #5183 ci:full fixes, #5180 Pen
in-band entitlement renewal / primary relay / socket leak, #5185 native Cursor parity, #5186 mobile Pen wakeups,
relay-to-direct upgrade and iOS LAN discovery. Four read-only `gpt-6.1-terra` (high) slices plus a lead read of the
relay renewal, the node renewal flow and the Cursor sign-in and identity code; a spot-check from another machine
added two candidates. Every P0/P1 candidate was checked against the source at `36b2e56863`.

## Proven P1 (fixed on this branch)

- **The relay-to-direct upgrade and the LAN probe timeout never ran on mobile** (#5186).
  `packages/v1/client-runtime/src/connection/driver.ts` kept `socket.penPath` as a bare function and later called
  `penPath()` without its socket. Mobile's `PenSocket.penPath` (`apps/mobile/src/connection/penSocket.ts`) is a
  class method that reads `this.readyState`, so the call threw, the driver's `catch` turned that into `null`, and
  `connectedLease.ts` treated every mobile Pen session as an unknown path: no upgrade probe on a relay session and the
  relay's 15 s silence timeout on a direct one. The tests faked `penPath` at the route level and missed the
  driver-to-socket call. Fix: the driver calls `socket.penPath()` on the socket. RED first:
  `driver.test.ts` "reads the session's path through the socket's own penPath method" got `null` before the fix.
- **A working upgrade would fail commands in flight on the relay session** (#5186, reachable once the fix above
  landed; found by the pre-PR review). `connectedLease.ts` adopted the direct session as soon as it was ready, the old
  lease ended and `goat2/wire.ts` `finish` failed every pending request; `commandMethod.ts` reports that as "wire is
  closed before command could be sent" with no retry, while the host may have run it. Fix: the probe hands over only
  while the relay session's `awaitingReply` is false (checked right before adoption), polling every 100 ms for up to
  `PEN_UPGRADE_IDLE_WAIT_MS` (10 s); a session still busy keeps the lease and the probe runs again at the same schedule
  step. RED first: the two new `penUpgrade.test.ts` cases moved to generation 2 while a reply was due. Residual (P2): a
  request that starts after the check and before the supervisor stops publishing the relay session still fails, as on
  any reconnect; closing it needs an admission-and-drain handover on the wire.

## Candidates checked and not P0/P1

| Candidate | Verdict | Why |
|---|---|---|
| Cursor stored sign-in read without the helper's owner-only re-securing (`stored_sign_in.rs` `read_valid`) | P2 | The helper writes the file owner-only (`credentialStore.ts` `save`); reading it widens no access. Parity hardening: refuse a group/world-accessible file on POSIX. |
| `PenLANDiscovery.swift` resolve: the IPv4-only retry queued while 4 resolutions run loses `ipv4Only` | P2 | Not a spin: the node only re-queues behind other queued nodes; once the queue drains, `finish` frees a slot and the IPv4 retry runs. Bounded by `maxQueued` (32) and the 15 s window. Fix: queue `(endpoint, ipv4Only)`. |
| Cursor `mcp_identity::normalize` marks `is_mcp_tool_call` without `kind == "other"` | P3 | Only Cursor's MCP call shape carries `providerIdentifier` + `toolName`; marking a call MCP adds identity checks (`approval_identity.rs` also compares the raw record) and cannot turn a screen call into an ordinary approval. |

## Other fix-forwards (P2/P3)

- P2 `packages/v1/client-runtime/src/connection/connectedLease.ts` the residual handover window above, and a relay session
  that is busy at every probe keeps probing at the same step (one dial per step delay, never a tight loop).
- P2 `apps/mobile/modules/goat-pen/ios/PenLANDiscovery.swift` `start()` clears `paused`; `GoatPenModule.swift` calls it on
  every node dial, so a background reconnect reopens a 15 s browse window after `pause()`.
- P2 `crates/goat2-engine-cursor/src/ext.rs` a root and a child session that reuse a tool-call id: the second mapping is
  dropped, and a sessionless todo request can update the first session's list.
- P2 `pen/internal/pathrace/pathrace.go` collapses same-origin relay URLs with different path prefixes (`wire.RelayKey`);
  node relay config already rejects same-origin duplicates, mobile `NewNode` does not.

## Clean

Relay in-band renewal (same node and account, later expiry, revocation re-checked and token swapped under `s.mu`,
expiry timer generations), node renewal fallback for relays without the capability, `CloseNow` ownership, primary relay
order and failback; Muse stop during start and shared `jsonl.rs` consumers (helper, Pi); ACP `watch_auth` terminal guard;
staged Node probe; Cursor usage fetch, todo input caps, default-off subagent hook for other ACP flavors; mobile shared
wakeup streams, upgrade authentication and timers; 9 new i18n keys in all 9 locales with matching placeholders.

## Verification

- `pnpm exec vp test run` in `packages/v1/client-runtime`: the full suite passed on the final head (new tests RED before
  each fix).
- `tsc --noEmit` for `@goat/client-runtime` and `apps/mobile`; `pnpm check:ratchets`; `scripts/check-discipline.ts`: clean.
- Pen slice: `go vet` and `-race` for relay, relayserver, pathrace, mobile and the daemon renewal/primary/wake tests passed.

NOT RUN: a live phone relay-to-direct upgrade on the Simulator (the fix is in the shared client driver; no
`apps/mobile` file changes); the full `pen/internal/daemon` race suite (stopped after 91 s); Windows ACL checks for the
Cursor store; live Cursor sessions.
