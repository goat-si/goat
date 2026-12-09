# PERF-P1-08: Pen 2 mesh link resilience (direct upgrade probe, silent peer streams)

Lane: Part 8 PERF-P1-08. Branch `goat2_perf_p1_08_mesh_resilience` from `origin/goat2` `73fb03a564`. Class C3 (mesh
transport shared by every host link). A-Gate and C-Gate: codex `gpt-6.1-terra` xhigh.

## Goal

A host whose card link to another machine fell back to a relay while a direct path (LAN or Tailnet) was briefly gone
moves that link back to the direct path within about a minute of the path returning, without a disconnect, a card
re-snapshot or a dropped in-flight RPC. A peer stream whose remote stops sending anything (half-open socket, wedged
remote host behind live Pen daemons) ends within 90 s instead of staying open until the process restarts.

## Audit of `origin/goat2` `73fb03a564`

| Item | State | Evidence |
|---|---|---|
| Direct path raced first on every new session | landed | `pen/internal/pathrace/pathrace.go` (direct head start 100 ms, relay winners remembered per node, forgotten when a node's listener comes on) |
| 60 s direct upgrade of a session that settled on a relay | **missing** | `crates/goat2-mesh/src/pen/dial.rs` `PenPath`: "A session never changes path: a reconnect is a new pipe". `crates/goat2-mesh/src/link.rs` `run_link_with_retry` keeps one card conn until it ends; nothing re-races a relayed link. Pooled mux streams (`pen_links/mux.rs`) likewise stay on the session they opened on while in use. |
| Pen socket liveness (relay client, uplink, direct listener) | landed | `pen/internal/relay/socket.go` `startWatchdog` (2 x 30 s), `uplink.go` deadline, `direct.go` `pinger` 15 s + pong timeout, `tunnel.go` `tunnelStaleAfter` |
| Client (web/mobile) socket liveness | landed | W4-2 (`2026-12-09-w4-2-mobile-lease-race.md`): offline probe, 150 ms race on stale requests; `packages/goat2-client/src/wire.ts` 90 s silence; web `transport.ts` wake probe |
| Host-to-host peer stream liveness (caller side) | **missing** | `crates/goat2-host-mesh/src/remote_links.rs` `WsConn::next` and `pen_links.rs` `MuxPeerConn` reader wait on `stream.next()` with no deadline. The serving host pings every 30 s (`goat2-host-ws/src/ws/peer/thread.rs`, `peer/mux.rs`) and drops a silent caller after 3 intervals, but the caller never drops a silent server. Pen's own keepalives only cover Pen's sockets: a remote goat2-host that stops serving behind a healthy Pen session leaves the link open forever. |
| Focus-gated reconnect | landed | web `apps/web/src/host/desktopWakeups.ts` (focus/visibility throttled to 30 s, suspend stops reconnects, resume reconnects at once) with `desktopWakeups.test.ts`; mobile `app-state-wakeups.ts` + `mobile-socket-governor.ts` (<= 2 active sockets, background eviction, inactive environments never probe); host links follow UI interest and `open_machine` wakes the retry wait (`link.rs` `RetryWake`). No change. |

## Plan

1. `goat2-mesh` `link.rs` (pure logic):
   - `CardConn::relayed(&self) -> bool` (default false) and `CardSource::probe_direct(&mut self) -> bool` (default
     false), plus `CardSource::upgraded(&self)` (default no-op).
   - `pump` arms a timer every `DIRECT_UPGRADE_INTERVAL` (60 s) and returns between batches (never mid-batch, so no
     frame read from the old conn is lost) when it fires. The run loop then, only if the conn is still relayed and the
     projection has a cursor: takes a `DialGate` slot at `DialRank::Relayed`, asks `probe_direct` (bounded by
     `UPGRADE_TIMEOUT` 10 s), and when it answers true opens a new conn from the cursor (bounded the same). On success
     the new conn replaces the old one (make before break: the old conn is dropped only after the new one subscribed
     from the projection's cursor, so frames the old conn had not delivered come again on the new one, never twice);
     the link stays `Connected`, the feed stays reachable, the projection is not marked disconnected. On any failure
     the old conn keeps running. The upgrade is recorded in `LinkStats` history like any dial.
2. `goat2-host-mesh`:
   - `PeerRelayState.direct_seen`: set whenever a link, probe or member probe observed a direct path to the node. The
     probe runs only for nodes reached directly before in this host's run, so with the safe default `directMode: off`
     (no direct listener anywhere, so no direct path ever wins) no extra session is ever dialed.
   - `PenCardConn` keeps its `PathWatch`; `relayed()` is true only when the path line said relay (unknown stays
     false, never probed). `PenCardSource::probe_direct` opens a bare service stream (no WebSocket, no card
     subscription), waits for its path line, records the observed path hint, and answers whether it was direct.
   - `PenCardSource::upgraded` retires the node's pooled mux stream from the pool: in-flight requests hold their own
     `Arc` and finish on it; the next request dials a fresh stream, which Pen races with the direct head start again.
   - Silence watchdog `PEER_SILENCE_TIMEOUT` = 3 x `PING_INTERVAL_SECS` (90 s, the serving side's own rule and the
     TS client's `HOST_SILENCE_TIMEOUT_MS`) on `WsConn::next` (deadline from the last inbound message, cancel safe)
     and on the `MuxPeerConn` reader (marks closed, fails pending requests). Ends the link, which then reconnects
     through the normal backoff.
3. Tests, red first, tokio paused clock only (no wall-clock sleeps):
   - link_tests: relayed conn + direct probe -> one upgrade open from the cursor after 60 s, old conn dropped, status
     never leaves Connected, frames on the new conn applied, none lost or doubled; probe false -> no open, probed again
     each 60 s; direct conn -> never probed; upgrade open fails -> old conn keeps delivering; no cursor -> no probe.
   - remote_links_tests: silent card stream ends at 90 s, not at 89 s; a stream pinged every 30 s stays open.
   - pen_links_tests: mux stream silent 90 s -> closed and pending request fails; pinged -> stays; probe skipped (no
     dial) until a direct path was seen; retire removes the pooled conn while an in-flight request completes.
4. Gates: `cargo test -p goat2-mesh -p goat2-host-mesh`, clippy `--tests -D warnings` on both, `cargo fmt --all
   --check`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2
   HEAD`. `pen/` and `crates/goat2-host-core/src` untouched; `pen/internal/relayserver` untouched.

Out of scope: phone sessions (`pen/mobile`, client-runtime): their sockets re-race on every foreground resume and W4-2
races stale requests; a foreground phone pinned to a relay for a long time is a follow-up.

