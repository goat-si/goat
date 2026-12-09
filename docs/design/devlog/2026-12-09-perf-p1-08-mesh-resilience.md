# PERF-P1-08: Pen 2 mesh link resilience (direct upgrade, silent peer streams)

Lane: Part 8 PERF-P1-08. Branch `goat2_perf_p1_08_mesh_resilience` from `origin/goat2` `73fb03a564`. Class C3 (mesh
transport shared by every host link). A-Gate and C-Gate: codex `gpt-6.1-terra` xhigh.

## Goal

A host whose card link to another machine fell back to a relay while a direct path (LAN or Tailnet) was briefly gone
moves that link back to the direct path about a minute after the path returns, without a disconnect, a card
re-snapshot or a dropped in-flight RPC, and without spending anything on fleets where no machine publishes a direct
address (the safe default `directMode: off`). A peer stream whose remote stops sending anything (half-open socket,
wedged remote host behind live Pen daemons) ends within 90 s instead of staying open until the process restarts.

## Audit of `origin/goat2` `73fb03a564`

| Item | State | Evidence |
|---|---|---|
| Direct candidates raced on a new session | landed, with a caveat | `pen/internal/pathrace/pathrace.go`: direct head start 100 ms, but a node whose last race a relay won races relays and direct together (`relayWinners`), so a direct path does not always win first |
| Upgrade of a session that settled on a relay | **missing** | `crates/goat2-mesh/src/pen/dial.rs` `PenPath`: "A session never changes path". `crates/goat2-mesh/src/link.rs` `run_link_with_retry` keeps one card conn until it ends; pooled mux streams (`pen_links/mux.rs`) likewise |
| Pen socket liveness (relay client, uplink, direct listener) | landed | `pen/internal/relay/socket.go` `startWatchdog` (2 x 30 s), `uplink.go` deadline, `direct.go` `pinger`, `tunnel.go` `tunnelStaleAfter` |
| Client (web/mobile) socket liveness | landed | W4-2 (`2026-12-09-w4-2-mobile-lease-race.md`); `packages/goat2-client/src/wire.ts` 90 s silence; web `transport.ts` wake probe |
| Host-to-host peer stream liveness (caller side) | **missing** | `remote_links.rs` `WsConn::next` and the `pen_links.rs` `MuxPeerConn` reader wait on `stream.next()` with no deadline. The serving host pings every 30 s on card streams (since the first peer router, S13 `83a17e3bef`) and mux streams (`goat2-host-ws/src/ws/peer/{thread,mux}.rs`) and drops a caller silent for 3 intervals, but the caller never drops a silent server |
| Focus-gated reconnect | landed | web `apps/web/src/host/desktopWakeups.ts` (focus/visibility throttled to 30 s, suspend stops reconnects, resume reconnects at once; `desktopWakeups.test.ts`); mobile `app-state-wakeups.ts` + `mobile-socket-governor.ts` (<= 2 active sockets, background eviction, inactive environments never probe); host links follow UI interest and `open_machine` wakes the retry wait (`link.rs` `RetryWake`). No change here |

## A-Gate (codex gpt-6.1-terra xhigh) on the first plan: CHANGES

The first plan probed with a separate session, gated on "a direct path was seen earlier in this host run", paused the
pump during the attempt and reused `CardSource::open`. All four P1s were folded in:

- P1 probe vs replacement race: a positive probe did not prove the replacement's path (separate race, relay winners).
  Now one candidate, opened over direct paths only, whose own path line is checked before it can be used.
- P1 `direct_seen` could block recovery forever (host started during an outage, peer turned direct on later). Now
  eligibility is the Pen node's own: op `service.dial.direct` (Pen v1.20) dials only the member's current direct
  candidates and answers `no_direct_path` at once, with nothing dialed, when there are none. A default `off` fleet pays
  one local control-socket request per relayed link per minute and no network traffic.
- P1 the old connection stopped answering pings while the attempt waited (unbounded gate wait, two 10 s dials). Now the
  attempt runs beside the connection inside the pump's `select!`; it holds no dial gate slot and is bounded by
  `UPGRADE_TIMEOUT`.
- P1 `open` has side effects (refusal handlers, generation publish). Now `CardSource::open_direct` prepares a candidate
  with no effect on link state (an identity or version refusal is logged and dropped; the relayed link passed the same
  check when it opened), and `CardSource::commit_upgrade` publishes the generation and swaps synchronously.
- P2s taken: cursor is the last caught-up cursor, so repeats are expected and dropped by per-card fences (tested); a
  reset or replay during the attempt drops the candidate (tested); upgrade attempts are counted apart from the link's
  dial history (`LinkStats.upgrade_attempts`, `upgrades`) and hold no gate slot; mux retirement bumps the peer
  generation so a dial started before it cannot put an older stream back; the silence deadline persists across
  cancelled reads.

## Build

1. Pen `pen/internal/daemon` (no `relayserver` change): op `service.dial.direct` in `controlServiceDial` races
   `directURLs(m)` with no relays; `no_direct_path` before any dial; feature `service.dial.direct/1`; contract section
   "Service dial", direct only, and the v1.20 row.
2. `goat2-mesh` `link.rs`: `CardConn::relayed`, `CardSource::open_direct` / `commit_upgrade` (defaults: never move),
   `CardSource: Sync`; the pump tries every `DIRECT_UPGRADE_INTERVAL` (60 s) + up to `UPGRADE_JITTER` (5 s) while the
   connection is relayed and the projection has a cursor, commits only under the same epoch, and keeps reading the old
   connection throughout.
3. `goat2-host-mesh`: `open_pen_service_direct` (never the pipe: it races relays), `PeerTransport::open_direct`
   (default None), `PenCardConn` keeps its path watch and is committable, `PenCardSource::open_direct` /
   `commit_upgrade` (records the direct path, retires the pooled mux stream), `PEER_SILENCE_TIMEOUT` (3 x
   `PING_INTERVAL_SECS` = 90 s) on `WsConn::next` and the `MuxPeerConn` reader, counted from creation and each message.

`crates/goat2-host-core/src` untouched.

## Check (observed on this branch)

- Red first:
  - Pen: the 4 new `servicedial_direct_test.go` tests failed on the base op set ("unknown op", feature missing).
  - `goat2-mesh` `link_upgrade_tests` with the upgrade trigger disabled: 6 of 7 failed ("not within an hour of virtual
    time"); the never-tries case passed, as it should.
  - `goat2-host-mesh` silence tests with the deadlines pushed out by 2^30 s: both failed.
- Green: `go test ./internal/daemon` ok (81 s); `cargo test -p goat2-mesh --lib` 184 passed; `cargo test -p
  goat2-host-mesh --lib` 212 passed, 1 ignored (`pen_dial::e2e_tests` needs a built goat2-pen); `cargo clippy -p
  goat2-mesh -p goat2-host-mesh --tests -- -D warnings` clean; `cargo fmt --all`.
- All new Rust tests run on tokio's paused clock; no wall-clock sleeps were added.
- Real node: `pen_dial::e2e_tests` with a `goat2-pen` built from this branch (scratch folder, `GOAT2_PEN_E2E_BIN`)
  passed, including a new case: a direct-only dial to a member running no listener answers `no_direct_path`, no relay,
  no pipe.

## Review (C-Gate, codex gpt-6.1-terra xhigh)

Round 1: APPROVE, no P0/P1. Two P2s fixed forward:

- `no_direct_path` came after the stream place was taken, so a saturated node answered `busy` for a member with nothing
  to dial. The check now runs before the place is taken; `TestServiceDialDirectWithNoDirectAddressIsNotBusyWhenThePlacesAreFull`.
- A same-cardSeq refresh (C5-3) the relay delivered before the commit can sit behind the older content in the
  candidate's buffer. Those buffered frames apply in one batch window under one hub lock and are published as one
  event ending with the refreshed content; `a_same_seq_refresh_across_the_handoff_ends_with_the_refreshed_content`.

GOAT 1 (`origin/dev` `packages/client-runtime/src/connection/connectedLease.ts:18-32,82-94`) checks a client lease for
a better route every 60 s and probes silent connections; no GOAT 1 host-to-host card stream equivalent was found.

Out of scope: phone sessions (`pen/mobile`, client-runtime): they re-race on every foreground resume and W4-2 races
stale requests; a foreground phone pinned to a relay for a long time is a follow-up.

