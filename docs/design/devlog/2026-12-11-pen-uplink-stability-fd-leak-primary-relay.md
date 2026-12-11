# Pen uplink stability: entitlement renewal, socket leak, primary relay preference

## Goal

A signed-in node's relay uplinks survive the routine entitlement refresh with no moment where a relay sees the node
offline. The pen daemon releases every relay socket it stops using, so no `(CLOSED)` descriptors build up across
reconnects. Hosts and phones prefer the node's primary relay, and a link or socket that fell onto a slow fallback
relay moves back once the primary carries it again.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `338698197c` (2026-12-11).

Reported by the owner (production node, 2026-12-11):

- Every 25 minutes the log showed `entitlement refreshed via /v1/entitlement/refresh` followed by
  `uplink: redialing at once` on both configured relays (the dedicated relay and the workers.dev relay), at the same
  second, on every machine of the mesh.
- `lsof` on the pen daemon listed 34 TCP sockets to the two relays in state `(CLOSED)`, growing with reconnects.
- Hosts and phones reported `activeRelayUrl` on the workers.dev relay (about 2.4 s per round trip) while the
  dedicated relay (about 0.1 s) was healthy.

Inferred from reading code at the baseline:

- `pen/internal/daemon/entitlement_refresh.go` (`applyRefreshedEntitlement`) called
  `reconcileAccountUplinks(true)` whenever either token allowed relaying, and that redials every uplink at once
  (`pen/internal/daemon/wake.go` `redialUplinks`). A token refreshed every 25 minutes (30-minute TTL, 5-minute
  lead) therefore took the node offline on every relay together.
- The Go relay does enforce entitlement expiry on a live uplink: `pen/internal/relayserver/relayserver.go`
  `armEntitlementExpiry` closes it with 4403 at `exp` plus skew, and the uplink sends its token only on the
  upgrade (`pen/internal/relay/uplink.go` `runOnce`). Leaving uplinks alone on refresh is therefore not safe; they
  must move to the new token before the old one expires.
- `github.com/coder/websocket` v1.8.14 closes its connection by itself only on a close frame or a context that ends
  during a read; a read or write that fails on the network returns with the connection still open, and the read
  context's close hook is cleared at that point, so a later `cancel()` does nothing. `relay.Uplink.runOnce`,
  `clientConn.readLoop` (`pen/internal/relay/socket.go`) and `tunnelSock.readLoop` (`pen/internal/relay/tunnel.go`)
  returned on such errors without closing, so each connection the network cut stayed open until a GC happened to
  finalize it. The tunnel pool drops a failed tunnel without closing it.
- `pathrace.OpenPathsFallback` started every relay the caller named at once, with no preference for the first.
- The host's card link (`crates/goat2-mesh/src/link.rs` `pump`) re-raced only direct paths every 60 s; a link on a
  relay never moved to another relay. The phone's machine socket (`apps/mobile/modules/goat-pen/go/socket.go`) kept
  the path it won for its whole life.

Audits: two read-only Codex `gpt-6.1-terra` (high) subagent audits, one of socket and goroutine leaks and one of
relay preference and fail-back.

## Decisions

- **Uplink renewal, make-before-break, one relay at a time** (`pen/internal/daemon/uplink_renew.go`). An
  allowed-to-allowed refresh keeps every uplink up. For each up uplink whose last dial sent an older token, in
  configured order and `UplinkRenewGap` (3 s) apart, a second uplink dials the same relay with the new token. The old
  one is retired only once the relay took the new one: its first `pong`, or the 4409 the relay sends the old socket.
  The relay never sees the node offline. Sessions on the old uplink still end (the relay closes them when it replaces
  an uplink); keeping them would need an in-band token renewal frame in the relay protocol, which both relay
  implementations would have to ship (Open Gaps). An uplink that is not up is kicked to dial with the new token at
  once. A refresh that turns relaying on or off still redials everything at once.
- **Close every relay socket when its reader ends**: `defer ws.CloseNow()` in `Uplink.runOnce` right after the
  dial, and in the `clientConn` and `tunnelSock` read loops.
- **Primary relay head start**: in a race, the caller's later relays wait `PrimaryHeadStart` (150 ms) for the first
  one, and start at once when it fails. The daemon names configured relays first, then learned ones; a phone names
  the relays the node itself reported, which come in the node's configured order.
- **Host fail-back**: new control op `service.dial.primary` (feature `service.dial.primary/1`, contract v1.21)
  dials only the node's primary relay. It answers `no_better_path` with nothing dialed when the caller's link
  already runs there, so the probe is free in the steady state. The card link's 60 s upgrade attempt tries direct
  first, then this op when the link runs on another relay. The candidate is committed through the existing epoch
  fence and `commit_upgrade`, which records the new path, so `activeRelayUrl` follows. A late drop of the old
  link cannot overwrite it (generation fencing).
- **Phone fail-back** (`apps/mobile/modules/goat-pen/go/failback.go`): while a machine socket runs on a relay other
  than the node's first, the bridge probes the primary every 60 s plus jitter with `mobile.ProbeRelay`. That is one
  client socket and a ping, with no Noise session and no phone slot. After two good probes in a row it closes the
  socket with the retryable redial code 4000 (`PEN_REDIAL_CLOSE_CODE` in `apps/mobile/src/connection/penSocket.ts`),
  and the app's supervisor dials again. A WebSocket's messages cannot move between Pen streams, so the move costs
  one reconnect, which resubscribes from the app's cursors. If a fail-back did not stick (the next socket of that node
  landed on another relay again within 10 minutes), the next wait doubles, up to 30 minutes. Only the Go bridge
  changed; no TypeScript or native code.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2-pen-uplink-stability` | pen uplink stability thread | this entry's scope | see the PR (2026-12-11) |

## Verification Proofs

RED before each fix, observed on this branch:

- `TestAllowedEntitlementRefreshRenewsUplinksOneRelayAtATimeWithoutGoingOffline`
  (`pen/internal/daemon/uplink_renew_test.go`) on the baseline daemon logged `uplink: redialing at once` for both
  relays and failed with "relay 2's uplink was redialed while relay 1's renewal was still pending". It passes after
  the change, 30 of 30 runs under `-race`.
- `TestAnUplinkCutByTheNetworkClosesItsSocketEachTime` and
  `TestClientSocketsAndTunnelsCutByTheNetworkCloseTheirSockets` (`pen/internal/relay/socket_leak_test.go`) count
  client connections whose `Close` was never called, with GC off. Before the fix: 2 open after one uplink drop (one
  leaked), and 2 open after a cut of every client socket and tunnel. After it: 0.
- `TestAHealthyPrimaryRelayWinsOverALaterRelayThatAnswersSooner` and
  `TestALaterRelayWinsAfterTheHeadStartWhenThePrimaryRelayHangs` (`pen/internal/pathrace/primary_test.go`) failed
  before the head start (the later relay won).
- `servicedial_primary_test.go`, `pen/mobile/failback_test.go`, the bridge's `failback_test.go` and the Rust tests
  in `crates/goat2-mesh/src/link_upgrade_tests.rs`, `crates/goat2-host-mesh/src/pen_dial_tests.rs` and
  `pen_links_tests.rs` failed first because the API they use did not exist yet (compile-time RED).

Final checks on the PR head are listed in the PR description.

Independent review (Codex `gpt-6.1-terra`, high), two rounds:

- Round 1 (at `d06cdf5b0f`): P1, two overlapping renewals could hold fresh uplinks for the same slot and evict
  each other. P1, the phone's fail-back monitor outlived a socket the app dropped after a receive error. P2, one
  timeout covered both the direct and the primary-relay upgrade opens. P2, the probe's cost was described wrongly.
  P2, the renewal skipped the usual state side effects. Fixed in `32bff28540`: renewals are serialized and a
  superseded run stops between relays, never inside a renewal; the monitor ends on `writeCtx`; the two opens have
  separate bounds; the probe's cost is documented. New tests:
  `TestAnEntitlementRefreshDuringARenewalSupersedesItWithoutTakingARelayOffline` (RED 3/3 on the round-0 code,
  where relay 1 went offline), `TestTheFailBackMonitorEndsWithItsSocket` and
  `a_stalled_direct_open_still_lets_the_primary_relay_upgrade_run` (RED before).
- Round 2 (at `32bff28540`): P1, a relay can authenticate a renewal uplink the node gave up at the timeout, which
  evicts the live uplink and leaves it in its 4409 backoff. No local check can rule out that remote race, so the
  node repairs it instead: a 4409 on a relay within 30 s of a given-up renewal there redials at once (used once).
  P2, swap and failure state was published outside `relaysMu`. Fixed in `71f8c5f193`;
  `TestARenewalUplinkTheRelayTakesAfterItWasGivenUpDoesNotStrandTheRelay` was RED before the fix (stranded about
  13 s in the replaced backoff).

## Open Gaps

1. Relayed sessions still end when an uplink is renewed (about every 25 minutes per relay, now one relay at a time
   and with the relay never offline). Next step: an in-band entitlement renewal frame on the uplink socket, served by
   both the Go relay and the workers.dev relay, so the socket and its sessions stay.
2. The production effect is inferred from code and hermetic tests. Next step: after release, check the node log for
   `uplink renewed with the refreshed entitlement` (one relay at a time), the `lsof` `(CLOSED)` count staying near
   zero, and `activeRelayUrl` returning to the primary within a few minutes of a primary blip.
3. Pooled phone HTTP sessions are kept idle for at most 30 s, so they re-race soon after a blip, but a session that
   stays busy keeps its relay. They were left as they are.

## Follow-up on the same PR (coordinator packet, 2026-12-11)

A coordinator thread sent a packet of findings from four read-only audits. Each claim was checked against the code
before anything changed; every change below has a test that failed first.

- **In-band entitlement renewal** (contract v1.21, "Entitlement renewal on the uplink"). After authentication the Go
  relay sends `cap:1:auth-refresh`. The node then sends `auth:<seq>:<token>` on the live uplink. The relay verifies
  it as on an upgrade, requires the same node and account and a later expiry, swaps the uplink's entitlement under the
  room and server locks, re-arms its expiry timer behind a generation guard, and answers `auth-ok` or `auth-no`. The
  socket and its sessions stay, so on relays that run this code Open Gap 1 is closed. Relays without the capability
  (the workers.dev relays) keep the one-relay-at-a-time socket rollover. The capability is not offered when a separate
  JWT check (`JWTVerifier`) also bounds the uplink.
  Tests: `authrefresh_internal_test.go` (RED: the uplink ended 4403 at the old expiry), `relay/authrefresh_test.go`
  and `TestAllowedEntitlementRefreshRenewsUplinksInBandWithoutNewSockets` (RED: the relay saw a new uplink).
- **Default relay order**: the dedicated relay now comes first in `pen/internal/relays/{release,dev}.txt`.
  `goat2-pen up --default-relays` copies that order, so new nodes had a workers.dev relay as their primary.
  Existing configs are unchanged.
- **One relay per origin**: `wire.RelayKey` (https and wss, case, `:443` and a trailing slash do not tell relays
  apart) keys the race's dedup, the phone's fallback list and dial list, the tunnel support table and the phone
  fail-back check. Before, a phone's `wss://` saved relay never matched the `https://` allowlist, so it got no
  fallbacks and raced the same relay twice. The fail-back monitor also took the primary under the other spelling for
  "another relay" and would have redialed in a loop.
- **4403 and sleep**: an uplink the relay closes with 4403 asks for a fresh entitlement before it redials, and a wake
  from sleep pokes the refresh loop.
- **No `relayAllowed: false` token on uplinks** (issue #4252, as clients already do).

Declined, with reasons:

- **Clock-skew refresh storm**: not reachable. The refresh request's proof of possession only accepts ±2 minutes of
  skew (`login.ForgetWindow`). A storm needs a skew larger than the token's life minus the lead (25 minutes for
  30-minute tokens); a node that far off gets no token at all.
- **Fixed-sleep and close items already covered**: `DialRace`'s done branch and every `runOnce` return already
  close their socket through the reader's `CloseNow` (`fa475764bb`).
- **Out of this PR's scope** (separate areas, some owned by the companion PRs): exposing the phone socket's relay
  origin to JS (needs native and JS wiring; a Go-only method would be an unwired stub), `legacy_no_mux` in the Rust
  host mux, `service.dial` with mDNS candidates, a TTL on `relayWinners`, the pathrace handshake context,
  write deadlines on the uplink pinger, a tunnel silence watchdog, and diffing unchanged URLs in `startUplinks` (not
  on the refresh path).
- **Renewal order** (backups first): with in-band renewal the order does not matter on relays that offer it, and the
  socket rollover keeps every relay online in either order.

Review of the follow-up (Codex `gpt-6.1-terra`, high), two rounds:

- Round 1 (at `29e58b8f18`) found these, fixed in `8e7d08a2eb`:
  - P1: a revocation landing between a renewal's checks and its swap could be lost. The revocation check now runs
    inside the swap's `s.mu` section. `TestARevocationDuringAnInBandRenewalIsNotLost` drives the interleaving
    deterministically through a relay hook; RED before.
  - P2: a revocation of the replaced token could end the renewed uplink; the kick now re-checks the match under the
    room lock.
  - P2: the origin dedup had merged a direct candidate into a relay on the same origin; direct candidates keep exact
    URLs again (`TestADirectCandidateAndARelayOnOneOriginAreBothDialed`, RED before).
  - P2: the renewal write had no bound of its own; it now has one tied to the socket.
  - P2: the refusal test's later cases passed on the rate limit alone; it now asserts each reason, and the rate limit
    has its own test.
- Round 2 (at `8e7d08a2eb`): no P0/P1. Fix forward:
  - P2, behaviour that predates this PR: a relay whose URL is identical to a direct candidate is raced only as the
    direct candidate.
  - P3: a renewal write stuck on a dying socket can hold a superseding renewal for up to 10 s.
