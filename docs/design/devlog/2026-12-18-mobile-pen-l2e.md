# Mobile Go to Rust Phase 2 L2-E: path invalidation, Z1 and PCM, phone slots and 4429, tunnel_v2 in PathRace, LAN candidates for Rust HTTP

## Goal
Close the last socket and transport gaps of the Rust phone Pen stack against the Go oracle (`pen/mobile`,
`apps/mobile/modules/goat-pen/go`), as left open by L2-B-core ([2026-12-17-mobile-pen-l2b-core-svc.md](./2026-12-17-mobile-pen-l2b-core-svc.md))
and L2-B-wire ([2026-12-18-mobile-pen-l2b-wire.md](./2026-12-18-mobile-pen-l2b-wire.md)):

1. Path invalidation: a network path change forgets relay winners in every Rust dialer, forgets resolved MagicDNS
   names and retires relay tunnels, as Go's `ForgetRelayWinners` + `RetireTunnels` do.
2. Z1 and PCM: the production WS manager decodes negotiated `client_ws.zstd/1` frames and can offer them; the speech
   route test matches Go's.
3. Phone slots and 4429: a WS dial frees the node's idle HTTP sessions first (Go `closeIdleForNode`), and a 4429 reads
   as Go's busy answer on both the WS and the HTTP path.
4. `svc/tunnel_v2` carries PathRace relay legs (one tunnel per relay, node and channel shared by the dials of one
   service; 404 falls back to v1 sockets), and the Go-free shell's LAN candidates reach the Rust HTTP dial.

Classification: C4 (mobile transport, protocol behavior, new UniFFI exports, native bridge).
Out of bounds (other open PRs): `GoatPenRs+{Pairing,Sleep,Outbox}.swift`, `GoatPenRs{Pairing,Sleep,Outbox}.kt`,
`pen_{pairing,sleep,outbox}_ffi.rs`. `svc/{pairing,room}.rs` and `pen/account.rs` keep calling `dial_session`
unchanged (no new field in `PenDialOptions`, so no edit there).

## Baseline & Audit Evidence
Baseline `origin/goat2` 62b313f8f6 (L2-B-wire #6272 and P1-0 #6279 landed). Read at that commit:

- MagicDNS. Go `pen/mobile/magicnames.go`: one process cache, names resolved only through Quad100, 5 min TTL, 2 s
  lookup bound, at most 2 names per node and 64 names in all, one lookup per name in flight, a `generation` bumped by
  `clear` so a lookup started before it fills nothing; a dial uses cached literals at once and waits for a lookup
  only when the node has no literal and no relay (`dialCandidates`). `ForgetRelayWinners` clears winners and names.
  Rust `pen/client.rs:940-990` (`dial_session_inner`): no cache; every dial resolves up to 16 names inline with
  a 1.5 s bound before the race starts, even when the node has literals and relays.
- Relay winners. Go: one process set (`pathrace.ForgetRelayWinners`). Rust: one `RelayWinnerCache` per
  `PenTransportManager` and one per `PenHttpMedia` dialer (`pen_http_media_ffi/dialer.rs:66-96`); only the WS
  manager's is forgotten (`pen_transport_ffi.rs:954`, reached from `GoatPenRsModule` `penForgetRelayWinners` and
  `directHintsNetworkChanged` only when a WS transport exists). JS `platform.ts:531-545` reaches Rust only through the
  hint store or a Rust WS launch.
- Tunnels. Go `pen/mobile/mobile.go:346-371`: one process `phoneTunnels` for every phone dial
  (`relay.WithTunnels`), retired by `RetireTunnels` from `EvictTunnelSessions` (`go/session_pool.go:80-87`).
  Rust `svc/tunnel_v2.rs` is complete and tested against a real relay but no dial uses it; `run_race_once`
  (`client.rs:1195`) opens a `/v1/client` socket per relay leg (`dial_outer_ws`).
- Phone slots. Contract "Phone slots" (`pen/protocol/CONTRACT.md:943-953`): 4 per key, 8 per path, 12 per node,
  4429 when full, a race goes on on its other paths. Go frees the node's idle HTTP sessions before a WS, pairing or
  media dial (`socket.go:293`, `pairing.go:43`, `media_proxy.go:159`); Rust media does
  (`svc/media_proxy.rs` `PoolUpstream`), the Rust WS open does not (separate service). Go words 4429 as
  "the node is busy (4429): a relay or node cap, such as this phone's session slots, is full; try again"
  (`mobile.go:576-582`); JS classifies by "(4429)" in the message (`penPaths.ts:44`). Rust relay close 4429 is
  `Closed{4429, "closed 4429"}` (no "(4429)"): an HTTP dial failure reads as "other". The race already goes on past a
  relay's 4429 (`client.rs` `RaceMsg::Failed`), with no test.
- Z1. `PenTransportManager::new` / `new_with_direct_hint_cache` install no binary processor
  (`PassThroughBinaryProcessor`, `supports_zstd() == false`) and `offer_zstd_for_socket` is Rust-only
  (`pen_transport_ffi.rs:529`): a Rust Pen socket can never negotiate or decode Z1, though the decoder is in the same
  crate (`zstd_bridge::decode_z1`). JS offers Z1 on a Pen socket only when the socket option `clientWsZstd` is set
  and the native exposes `offerClientWsZstd(socketId, reqId, offer)` (`penSocket.ts:465-487`,
  `transportNegotiation.ts:59-69`); no app caller sets it today, Go never offers it.
- PCM. Go `SendSpeech` (`socket.go:396-410`) and Rust `send_binary` (`pen_transport_ffi.rs:812-834`) apply the same
  rules (speech route only, 1..16 KiB, even length). Go decides the speech route on the parsed request path
  (`url.ParseRequestURI`, percent-decoded, query excluded: `socket.go:335-352`); Rust on the raw text
  (`starts_with("/ws/speech/")`, `pen_transport_ffi.rs:670`). Inbound binary on a speech socket: Go refuses it
  (1003, text required) unless SchemaBinary is granted; Rust passes it to JS. The host's live routes send PCM16 down
  (`goat2-host-speech/src/speech/realtime/ws.rs:822`), so Rust keeps passing it (decision below).
- LAN. `penSocket.ts:551-560` puts `shell.lanCandidates(nodeId)` first in a Rust WS dial; `penHttpTunnel.ts`
  `penNodeOptions` (`:625-643`) sends only `target.direct` to Rust HTTP.

## Plan

### 1. Path invalidation (`goat2-mobile-transport`)
- New `pen/magicnames.rs`: `MagicNameCache` (Go `magicNameCache` 1:1: TTL 5 min, lookup bound 2 s, 64 names,
  in-flight dedup, `generation` bumped by `clear`, a lookup that ends after a clear stores nothing; an in-flight entry
  is removed by a drop guard so a lookup task dropped with its runtime never blocks later lookups). Injectable lookup and
  clock for tests; the process instance resolves through `resolve_magicdns_quad100` (Quad100 only, whole answer
  refused on any non-tailnet address, unchanged). `candidates(names, wait)`: cached literals at once, a missing or
  stale name refreshed in the background, waited for only when `wait`.
- `dial_session_inner`: names capped at 2 per dial (Go `maxNodeNames`); literals from the cache; wait only when the
  dial has no direct literal and no node relay (`opts.relays` + `cached.relays` empty), bounded by the lookup bound
  inside the dial's own deadline. `MAGICDNS_LOOKUP_TIMEOUT` becomes 2 s (Go).
- Process path generation in `pen/pathrace.rs`: `forget_paths()` bumps it and clears the name cache. Every
  `RelayWinnerCache` remembers the generation it last saw and empties itself when it moved (so the HTTP dialer's and any
  other instance forget too); `snapshot()` keeps its current semantics.
- `svc/tunnel_v2.rs`: every `Tunnels` registers weakly in a process list; `retire_process_tunnels()` retires them all
  (Go `phoneTunnels.Retire`).

### 2. FFI and native for invalidation
- `goat2-client-ffi`: UniFFI `pen_network_path_changed()` = `forget_paths()` + `retire_process_tunnels()` (sync, no
  runtime needed). `PenTransportManager::forget_relay_winners` also calls it (its callers are the path change and the
  hint-store clear). `PenHttpMedia::evict` retires the process tunnels before the pool eviction (Go
  `EvictTunnelSessions`).
- `GoatPenRsModule` (Swift, Kotlin): `penForgetRelayWinners` and `directHintsNetworkChanged` call the global
  function even when no transport exists; new `Function("penNetworkPathChanged")`.
- JS `platform.ts` `forgetAllRelayWinners`: when the Rust HTTP service runs (`resolvePenHttpMediaCleanup()`
  `started()`), it also calls `GoatPenRs.penNetworkPathChanged` when present (an older binary without it is
  skipped). Nothing is loaded that is not already loaded for that launch.

### 3. Z1 and PCM (`pen_transport_ffi.rs`, `pen/client.rs`)
- `Z1Processor` (`InboundBinaryProcessor`, `supports_zstd() == true`) over `zstd_bridge::decode_z1`: decoded text
  goes to `on_text_frame`; a `BridgeError::Refused { close_code, reason }` closes the socket with that code
  (1002/1003/1007/1009 as the host). Installed by both UniFFI constructors. With no zstd grant every Z1 frame is still
  refused 1003 (`decode_inbound_binary` checks the grant first), so nothing changes unless the app offers.
- UniFFI `PenTransportManager::offer_client_ws_zstd(socket_id, req_id, include_schema_binary)` over
  `offer_zstd_for_socket`. Native `penOfferClientWsZstd` (Swift, Kotlin, transport bridge); JS Rust adapter
  `offerClientWsZstd(socketId, reqId, offer)` present only when the native function is (`include_schema_binary` =
  the offer carries `codec.schema_binary/1`). The app's `clientWsZstd` option stays off by default (decision).
- `is_speech_route(ws_path)`: Go's reading (path part only, percent-decoded) for both the PCM send rule and the
  inbound pass-through.

### 4. Phone slots and 4429
- `pen/client.rs`: a relay close 4429 (socket or tunnel session) is `Closed { code: 4429, reason: BUSY_MESSAGE }` with
  Go's text; `map_client_error` gives the WS close event the same text. HTTP `PoolError::Dial` then carries "(4429)".
- `pen_http_media_ffi`: a process list of running services; `close_idle_http_for_node(phone_key, node_id)` runs each
  pool's `close_idle_for_node` on that service's runtime and waits at most 1 s (Go `tunnelPoolCloseIdleWait`).
  `run_socket_lifecycle` calls it right before the dial with the phone key's Noise pub (the pool's `phone_key`).
- The race keeps going past a relay's 4429 (Go `TestA4429OnOneRelayLeavesTheRaceToTheOtherRelays`): pinned by a test.

### 5. tunnel_v2 in PathRace and LAN candidates
- `pen/client.rs`: `dial_session_over(.., tunnels: Option<&Tunnels>)` and `dial_pen_session_cached_over`;
  the old entry points pass `None` (pairing, room, account, direct-hint refresh unchanged). Relay and fallback legs
  dial `Tunnels::dial(base, node, control, cancel)` when given: a tunnel session where the relay is known to offer
  one, else a v1 socket plus one background probe (404 -> v1 for an hour). `OuterLink::from_relay_conn` adapts a
  `RelayConn` to the race's link (one task; `send_binary_flushed` acks after the session message is queued in order;
  `raise_queue_cap` raises the session's queue to 16 MiB; relay close codes mapped as `dial_outer_ws` maps them;
  dropping the link closes the session 1000). Direct legs are unchanged.
- One `Tunnels` per `PenTransportManager` and one per `PenHttpMedia` (each on its own runtime; decision below), both
  in the process retire list. Stats accessors for tests (Rust-only).
- JS `penHttpTunnel.ts`: a Rust ticket's `direct` is `[...shell.lanCandidates(nodeId), ...target.direct]`, read from
  the Go-free shell only (`native === "shell"`; an older shell-less build sends the QR addresses as today), loaded
  after the ticket and before the key read; the dispatch-time activation check stays the last step.

## Tests (failure first)
- Rust unit: `MagicNameCache` (TTL by injected clock, one lookup in flight, a clear during a lookup stores nothing,
  64-name bound, wait only when asked, a dropped lookup frees its slot); `RelayWinnerCache` forgets on a process path
  change; `retire_process_tunnels` retires every registered `Tunnels`; `is_speech_route` table (query, percent
  encoding, `//`); 4429 mapping text; `Z1Processor` refusal codes; `OuterLink::from_relay_conn` close-code and queue
  mapping.
- Rust real-world (`crates/goat2-client-ffi/tests/pen_go_tunnel.rs`, unix, real `goat2-pen relay serve` with and
  without `--enable-v2-tunnel` and a real daemon + echo service from `tests/pen_go_support`): ON: the first WS dial
  takes a v1 socket and starts the probe; once supported, three more sockets ride one tunnel (one tunnel upgrade, three
  tunnel sessions, no new socket upgrade) and all echo; an HTTP fetch rides its own service's tunnel; `pen_network_path_changed`
  retires it and the next dial opens a fresh tunnel. OFF: the probe sees 404, every dial takes a v1 socket and echoes.
  4429: a fake relay that closes 4429 first in the list and the real relay second: the socket opens on the real relay.
  Slots: after an HTTP fetch leaves one idle session, a WS open to the same node closes it before dialing.
  Z1: a socket on the real stack offers zstd, the echo service grants it and sends Z1 raw and dict frames that arrive as
  text; an ungranted Z1 closes 1003.
- JS vitest: Rust adapter exposes `offerClientWsZstd` only with the native function and passes the SchemaBinary flag;
  `forgetAllRelayWinners` calls `penNetworkPathChanged` when the Rust HTTP service runs; a Rust HTTP ticket sends LAN
  candidates first and a shell-less build sends none (Go module never loaded); existing rustSwitch tests keep passing.
- Kotlin: `compileDebugKotlin` + `testDebugUnitTest` with the new bridge functions.

## Gates
`cargo test --locked -p goat2-mobile-transport -p goat2-client-ffi`, `cargo clippy -p goat2-mobile-transport -p
goat2-client-ffi --all-targets --locked -- -D warnings`, `cargo fmt --all -- --check`,
`apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check`, Android arm64
`:goat-pen-rs:compileDebugKotlin :goat-pen-rs:testDebugUnitTest`, mobile vitest (connection + affected),
`pnpm --filter @goat/mobile typecheck`, `oxlint`, `check:ratchets`, `check-discipline`, `git diff --check`.
NOT RUN by design: Swift compile and the iOS simulator (no Xcode on this Linux lane; coordinator QA).

## Decisions
- 2026-12-18 lead: no new `PenDialOptions` field (18 struct literals in five files, two owned by open lanes); tunnels
  enter through new `*_over` entry points.
- 2026-12-18 lead: one `Tunnels` per Rust service (WS manager, HTTP service). Go has one per process; here every tunnel
  task runs on the runtime of the service that opened it, and one service's shutdown must not end the other's sessions.
  Cost: up to two tunnels per relay and node instead of one. Retirement is process wide, as in Go.
- 2026-12-18 lead: inbound binary on a speech route stays passed through (the host's live routes send PCM16 down);
  Go's 1003 there predates those routes.
- 2026-12-18 lead: the app keeps `clientWsZstd` off; L2-E makes the Rust socket able to negotiate and decode Z1 with the
  host's refusal codes, turning it on is a product decision.


- 2026-12-18 Astra 6.3 plan review round 1 at 2cec1434f9: FAIL, 7 P1. Amendments (they replace the matching plan text):
  - P1 flushed confirmation. A tunnel or v1 relay leg's confirmation counts only once written: `Link::send_data_flushed`
    carries a completion to the writer, which reports it after `sink.send` returns (Go `tunnel.go:592-606`,
    `socket.go:576-586`); a writer that stalls past its 10 s write bound or ends first fails it. The race checks the
    cancel flag before every confirmation record (a hybrid confirmation is several records), raises the queue and notes a
    winner only after the last flushed write and a second flag check (unchanged order). A confirmation already handed to
    the socket writer when the dial is abandoned may still leave, as in Go where a write in progress completes; the flag
    check after it closes the session 1000. Tests: a flushed send fails when the link stops before writing; a sibling
    session on the same tunnel keeps working after one session's dial is abandoned.
  - P1 one receive budget. No second queue: `RelayConn::split` gives the race's link the session's own receiving side
    (`RelayRecv`) and a `RelayQueueLimit` handle; `OuterLink` reads it directly and `raise_queue_cap` sets that
    queue's limit to 16 MiB. One writer task owns the conn for sends and closes, so reads and writes progress
    independently. Overflow is the session queue's own (4408 for that SID on a tunnel, the socket on a v1 socket,
    backlog dropped). Tests: a consumer that stops reading overflows only its own SID (4408), a sibling session on the
    same tunnel keeps echoing.
  - P1 who invalidates. Forget and retire are separate, as in Go: `pen_forget_paths()` (relay winners of every Rust
    dialer + MagicDNS names) and `pen_retire_tunnels()` (every Rust `Tunnels`), UniFFI globals that need no service.
    Native (Swift, Kotlin) `GoatPenRsModule` functions `penForgetPaths` and `penRetireTunnels`;
    `penForgetRelayWinners` and `directHintsNetworkChanged` also forget paths with no transport. JS: one helper
    `rustPenPaths()` (reads `GoatPenRs` through `requireOptionalNativeModule`, never the Go module; absent functions
    skipped). `forgetAllRelayWinners` calls `forgetPaths`; `evictNativePenTunnelSessions` calls `retireTunnels`
    whatever `HttpMedia.started()` says, so every resume, long wake and transport change retires Rust tunnels (WS
    included) before the wake is offered (`penTunnelEvictionSettled`). The early roam (`platform.ts:606-610`, no
    re-race yet) goes through the bounded `forgetAllRelayWinnersBounded` instead of hints only. The overlay-only re-race
    (VPN or Tailscale on the same transport) forgets and never retires (unchanged: it does not evict).
    `PenHttpMedia::evict` also retires the process tunnels (Go `EvictTunnelSessions`). Tests (vitest): transport change
    and resume reach `retireTunnels` and `forgetPaths` with WS Rust/Go, HTTP Rust started/not, hint store Rust/Go and a
    cold start with the Go module trapped; overlay-only reaches `forgetPaths` and never `retireTunnels`.
  - P1 stale results. A dial captures `path_generation()` before its first await; `note_winner` records only when the
    generation is unchanged at confirmation (Go `pathrace.go:497-505` records no path from the previous network). The
    WS manager's hint-store report (`observe_shared`, which drops direct hints a relay win raced) is skipped when the
    generation moved, so durable hints are never dropped for an old-path race. The name cache stores only for the
    generation and in-flight entry it started under (token, as Go's `inflight[name] == done`). Not changed:
    `penSocket.ts:680-696` publishes the path of a socket that is still open, which stays true after a path change until
    that socket closes. Tests: a race confirmed after `forget_paths` records no winner; the hint store keeps an entry
    that an old-path relay win raced.
  - P1 4429 kept. The race keeps Go's precedence (`pathrace.go:515-533`): the first relay error from the handshake
    stage that is not 4404, then 4404, then the last error; `RaceMsg::Failed` carries the stage. A tunnel session's own
    CLOSE code survives a later send (`TunnelStream::send` reports the session's terminal code before the tunnel's). A
    socket whose inner upgrade fails after confirmation reports the outer close code the splice saw (bounded wait on
    `outer_close_rx`), so a confirmed session the node closes 4429 reads busy. Tests: relays [4429 relay, real relay]
    open on the real relay after the 4429 close was observed; all relays failing [4429, 4404] gives 4429 on WS and HTTP;
    a direct leg's 4429 close stays 1006 (no spoof); 4401 keeps `ERR_PEN_REFUSED`.
  - P1 phone slots across services. Rust HTTP pools register in a process list in `goat2-mobile-transport`
    (`svc::http_pool::close_idle_everywhere(node_id)`: every live pool closes the node's idle sessions of every phone
    key, in parallel, under one 1 s bound). Callers: the Rust WS open (native, before the dial; cancelling the open stops
    the wait) and JS before a Go socket or Go pairing dial when the Rust HTTP service runs (`HttpMedia.closeIdleForNode`,
    native group function that never starts a service). The pool's session close waits for the Pen session's own close:
    the dialer's `PoolIo` finishes `poll_shutdown` only after the splice wrote its outer close, inside the pool's close
    bound. Not reachable: a Rust WS dial cannot free a Go HTTP pool (no Go export; Go leaves in L3-B). The contract's
    path-change extra slot admits a `service` handshake whose own key's 4 slots are full, so sockets are covered there;
    pairings are an open gap. No local cap is added. Tests (real daemon): an idle HTTP session is closed before the WS
    dial starts; a stuck close does not hold the open past the bound; an open cancelled during the wait dials nothing.
  - P1 LAN merge. `pen_http_media_ffi` no longer refuses more than 16 direct lines: it takes at most 64 and the dial keeps
    Go's `NodeFromHints` rules (names, at most 2, kept as names; literals validated, deduplicated, at most 16; bad hints
    dropped). JS merges `[...lan, ...target.direct]` deduplicated and bounded to 64, read through a shell-only loader
    (`GoatPenShell` via `requireOptionalNativeModule`, never the Go fallback of `loadPenShell`), and checks the owner
    epoch after that await; the activation check at dispatch stays last.
  - P2 taken: speech is FFI-only in this lane (the Rust adapter has no `sendSpeech` or binary subscription and
    `openPenSpeech` stays Go); the Z1 offer restores the negotiation state when the offer frame cannot be queued; v1-only
    callers (pairing, room, account, direct-hint refresh) are named in the code; a test cancels the dial that created a
    shared tunnel upgrade while a second dial waits on it; a test shuts the WS manager down while an HTTP service's
    tunnel keeps working.

- 2026-12-18 Astra 6.3 plan review round 2 at fa3a6312a2: FAIL, 3 P1 (single receive budget, invalidation surfaces, 4429
  and LAN merge resolved; the `penSocket.ts:680-696` point withdrawn). Amendments, implemented and tested at the head
  that carries this entry:
  - P1 queued confirmation. A flushed data frame carries its completion to the socket writer, which drops it at dequeue
    when its waiter is gone (the dial abandoned, timed out or cancelled by an owner retirement, all of which drop the
    race future through `bounded_dial`); a write already started finishes and the session's CLOSE follows. The same
    check runs in `dial_outer_ws`'s writer and in the relay-leg writer (`svc/tunnel_v2/link.rs`, `pen/client.rs`).
    Frames without a waiter (OPEN, CLOSE, plain sends) are never dropped. Tests: `a_flushed_frame_whose_sender_gave_up_never_reaches_the_socket`
    (a later frame on the same socket still goes out), `a_flushed_send_fails_when_the_socket_ends_before_writing`.
  - P1 hint store. Dial tokens carry `clear_gen + net_gen`; `note_network_changed` moves `net_gen` and drops the
    refresh reservations, so a token from before the change reports nothing (`observe_shared` drops no hint and starts
    no cooldown, `complete_shared` completes nothing) for the WebSocket manager and Go's delegate alike; a refusal is
    the node's own answer and still forgets. Durable entries are never touched by an old token. The in-memory
    `drop_raced` and `store_if_current` (no hint store) are fenced by the dial's path generation. Test:
    `a_network_change_fences_the_reports_and_refreshes_of_older_dials`.
  - P1 phone slots. Scope is key and node (`close_idle_everywhere(phone_key, node_id)`, Go `session_pool.go:668-675`).
    Callers: the Rust WS open; every `ServicePair` dial inside `dial_session_over` (the one dial entry of the Rust
    pairing, Go `pairing.go:43`); JS before a Go socket or pairing dial when the Rust HTTP service runs
    (`HttpMedia.closeIdleForNode({noiseKey,nodeId})`); and, for a Rust socket when this process made a Go dial
    (`goTransportUsed`), a new Go export `CloseIdleTunnelSessionsForNode` on both OS, same scope. A pooled session's
    close waits for its CLOSE to be written: relay legs close through `close_flushed` (writer acknowledgment), and the
    dialer's stream finishes `poll_shutdown` only after the splice wrote its outer close. Tests (real daemon):
    `at_four_slots_a_socket_takes_the_idle_http_slot_instead_of_replacing_a_socket` (3 sockets + 1 idle HTTP session;
    a fourth socket replaces nobody, no 4409), `a_socket_frees_its_keys_idle_http_sessions_at_the_node_before_it_dials`
    (the idle stream ends at the service before the socket's stream opens; the other key's stays).
  - P2 taken: forget on an observed roam and retire on every resume, each once per event (one helper).
- 2026-12-18 lead: mutation check, each reverted: no idle-slot freeing, offline before the handshake error, relay legs
  never on tunnels, no production Z1 processor, winners noted across a path change, an abandoned flushed frame written,
  4429 without Go's words, a hint store that ignores network changes: each turns its test red.

- 2026-12-18 Astra 6.3 plan review round 3 at f867d5025e: FAIL, 4 P1. Amendments, implemented with regression tests:
  - P1 relay-leg confirmation gate. The socket writer asks a gate right before it writes a flushed data frame
    (`WriteGate`, `svc/tunnel_v2/link.rs`); the relay leg's gate reads the dial's own answer slot (`ack_gate` in
    `pen/client.rs`: true while the dial still waits), so one check covers both queues (the leg's writer task and the
    socket's FIFO). Dropping the race future (cancel, deadline, owner retirement through `bounded_dial`) closes the
    slot synchronously. Tests: `a_flushed_frame_whose_gate_closed_is_dropped_at_the_writer`,
    `a_relay_legs_write_gate_closes_when_its_dial_stops_waiting`. (A test that tried to stage the abandonment between
    the two writers on a current-thread runtime was not deterministic, since the socket writer ran first; it was
    replaced by these two, which pin each half.)
  - P1 generation under the lock. `RelayWinnerCache::note_winner_at(node, relay_won, generation)` checks the dial's
    generation under the cache's lock; `DirectAddrCache::{drop_raced, begin_refresh, store_if_current}` take the dial's
    generation and check it under theirs; `refresh_direct_addrs` takes the dial's generation (no re-sampling after the
    spawn). Test (`tests/pen_l2e_paths.rs`): an old-path race that finishes after the change neither records its winner
    nor erases the new path's. Correction to round 2: a dial token from before a network change reports nothing to the
    hint store, a refusal included; the next dial's refusal forgets.
  - P1 close-idle runtime. `close_idle_for_node` runs each close on the session's own runtime (`s.rt`), so a caller
    runtime that shuts down mid-close still returns the slot. Test: `a_close_idle_from_a_runtime_that_shuts_down_still_frees_the_slot`
    (the closing runtime is dropped while the close is gated; live reaches 0 and the key dials again).
  - P1 session close codes. A tunnel CLOSE ends the session's queue before its SID leaves the table (under the tunnel's
    lock); a send on a v1 socket that ended waits (bounded, 1 s) for the socket's end and reports the relay's code.
    Tests: `a_tunnel_session_reports_its_own_close_code_to_a_later_send`, `a_v1_socket_reports_the_relays_close_code_to_a_later_send`.
  - P2 taken: Z1 test frames are compressed (`page` frames, tags 0x01/0x02 asserted); the tests that retire or count
    process tunnels hold one lock and wait for the probe's `supported`; the 4429 race test asserts the busy relay's close
    was sent; a withdrawn zstd offer also takes back the SchemaBinary caps it set; EOF blank lines removed.
- 2026-12-18 lead: mutation check of the round-3 fixes, each reverted: close-idle task on the caller's runtime, a v1 send
  reporting 1006, a tunnel send reporting the tunnel's code, a writer ignoring the gate, an old-path winner recorded:
  each turns its test red.
- 2026-12-18 lead: JS. `penRustPaths.ts` (`forgetRustPenPaths`, `retireRustPenTunnels`, `forgetPenPathsEverywhere`:
  hint store, else the Rust socket adapter, else the process forget, each Rust launch once); `platform.ts` routes every
  forget (early roam included) through it; `evictNativePenTunnelSessions` retires Rust tunnels directly when no Rust HTTP
  service runs (a running one retires them in its eviction). `penHttpTunnel.ts` sends LAN candidates (Go-free shell
  only, `goFreeLanCandidates`) first in a Rust request, deduplicated and bounded to 64. `penSocket.ts`: a Go socket or
  pairing frees the key's idle Rust HTTP sessions when this JS runtime used Rust HTTP (superseded at 5121c00521: the
  process-wide `HttpMedia.started()` decides, so a service a JS reload left running is reached too); a Rust
  socket frees the key's idle Go HTTP sessions when this process made Go dials (`closeIdleTunnelSessionsForNode`, a new
  Go export with a Go test). The Rust adapter offers Z1 only when the native build has `penOfferClientWsZstd`.

- 2026-12-18 Astra 6.3 plan + code review round 4 at aa681bb271: FAIL, 4 P1 (round-3 generation and runtime fixes
  confirmed). Fixed at 5121c00521:
  - P1 dial gate. `DialLegs { tunnels, live }`: the dial's owned cancel reading (the WS open's flag, the pool's `Cancel`,
    which owner retirement sets synchronously) and its deadline form one gate on every leg's link; both socket writers
    ask it right before a flushed write, while the race future is still alive. Test:
    `a_relay_leg_writes_no_record_of_a_dial_whose_gate_closed`.
  - P1 tunnel end. `TunnelSock::fail` ends every session's queue under the state lock in the step that marks the
    tunnel ended; a v1 send that failed waits (1 s) for the queue's own end code (a separate notify-all), not for the
    link's stop. Test: `sessions_of_a_tunnel_the_relay_closed_report_its_code`.
  - P1 mixed slots. `penPhoneSlots.ts` reads `GoatPenRs.HttpMedia.started()` from the Expo module table (process-wide, no
    module load) at the final Go dispatch of a socket (after any Rust fallback), a pairing and a speech socket.
  - P1 invalidation. Go and Rust forgets run concurrently; the early roam's bounded forget joins the eviction before the
    wake; one process forget per native call (the manager's forget covers its own winners only).
  - P2 taken: the activation is checked again after the LAN read. Left (fix forward): JS/Rust Z1 grant-parse parity
    (`clientWsZstd` stays off by default) and an observed-close barrier in the 4429 race test.

- 2026-12-18 Astra 6.3 code review round 2 at 5121c00521: FAIL, 1 P1 (all four round-4 P1s confirmed fixed).
  - P1 pairing cancellation. The lazy pairing bridge awaited the Rust slot close and the GoatPen load, then called Go
    `pair`/`openSocket` unconditionally, so a pairing cancelled during that wait still dialed and spent the invite's
    handshake budget (`pen/internal/daemon/clients.go:277-283`). Fix: `penPhoneSlots.ts` `createGoDialGuard` and
    `dialGoAfterFreeingSlots` (the slot wait and the module load each end at once on cancel, and the guard is read
    synchronously right before the Go call); `penPairing.ts` makes one guard per `pair`/`resume` attempt, passes it to
    both dials and `cancelActivePairing` cancels it; `penPairingPlatform.ts` routes both wrappers through the helper.
    Tests: `dialGoAfterFreeingSlots` (held slot close, held module load, pre-cancelled) and two controller tests (a
    pair and a resume probe cancelled while the slot close is held: zero Go `pair`/`openSocket` calls after release).
    Mutation: the guard checks removed turn all four red.
  - P2 taken: `dial_session_over` takes one absolute deadline (on tokio's clock, so a paused test clock moves both)
    before the pairing slot wait and discovery and shares it between `bounded_dial` and the writers' gate. P3 taken: the
    stale JS-flag note above is marked superseded.
- 2026-12-18 Astra 6.3 code review round 3 at d38e0ba2f6: PASS, 0 P0 / 0 P1 (round-2 P1 fixed; in-memory comparison
  reproduced the late Go dial at 5121c00521 in all four pair/resume x held close/held load cases, none at d38e0ba2f6).
  d4dce3740e after it is test-only: the cancel tests await the ended bridge call instead of a zero timer
  (check-discipline `test-fixed-sleep`).
- 2026-12-18 lead: merged `origin/goat2` 74bac6ae2b (L2-A-wire #6273, which routes pairing through
  `penPairingServices.ts` on Go or GoatPenRs.Pairing) at 47cc67f7b3. `penPairingPlatform.ts` takes #6273's version; the
  L2-E pairing guard moves into the router: `pairingNative.pair`/`openSocket` take the attempt's guard, `routed` checks
  it after the module resolution, the Go branch runs `dialGoAfterFreeingSlots` (Rust HTTP slots first, guard right
  before GoatPen), and the Rust pair, probe and identity read free the key's idle Go HTTP sessions first where this
  process made Go dials (`freeGoHttpSlots`, the same shell check as the Rust socket), then check the guard and the
  activation before the Rust dispatch. A cancel or a stale activation there settles "ok" (no latch). Tests:
  `penPairingServices phone slots and cancellation (mobile Pen L2-E)`, 3 cases; two mutations (the Rust branch without
  the Go slot wait, the Go branch dialing GoatPen directly) turn them red. No protected file is in the branch diff.
  Base failure seen after the merge: `roaming.integration.test.ts` "keeps background idle work bounded during repeated
  path notifications" fails the same way with every modified mobile source reset to `origin/goat2` 74bac6ae2b.
- 2026-12-18 Astra 6.3 code review round 4 at 47cc67f7b3: FAIL, 2 P1, fixed:
  - P1 the final check ran inside an async helper its caller awaited, so a cancel or retirement could fall between the
    check and the Rust dial. `dialRustAfterSlots` now takes the dispatch and calls it in the same synchronous step as the
    guard and activation checks. Test: a cancel and a retirement queued by the final guard read land after the dial
    (`seen == [false]`); an extra `await` before the dispatch turns it red.
  - P1 the Rust probe and identity read are listed sessions (`pen_pairing_ffi.rs` `PenSession::Listed`), and only the
    service pairing frees Rust HTTP slots natively. Both now wait for `freeRustHttpSlotsBeforeGoDial` (this key and node
    only) together with the Go cleanup. Test: probe and identity read ask the running Rust HTTP service before they dial,
    the pair does not; dropping the wait turns it red.
- 2026-12-18 Astra 6.3 code review round 5 at 663f5fae79: PASS, 0 P0 / 0 P1 (both round-4 P1s fixed; an in-memory probe
  over 80 interleavings found 5 late native calls at 47cc67f7b3 and none at 663f5fae79).
- 2026-12-18 lead: Draft PR #6292 opened at 166f925ef3. Then merged `origin/goat2` d4f84aa894 (L2-C-wire #6271, L2-D-wire
  #6269, the roaming test fix #6294) at 7f956f0637 with no conflict: the four service groups (HTTP media, Pairing, Sleep,
  Outbox) and L2-E stay side by side in `GoatPenRsModule.{swift,kt}`, `SmokeMain.swift`, `generate-bindings.sh` and the
  manifests. `freezeGuard.test.ts`'s widened native-entry audit named the L2-E entry points; 2c3aafc438 reviews them
  (`penForgetPaths`, `penRetireTunnels`, `penOfferClientWsZstd` sync: a lock and a signal, no wait;
  `HttpMedia.closeIdleForNode` a hand-off to the Rust HTTP runtime), on both OS.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| goat/d02272b2 | L2-E lead | this lane | see PR |

## Verification Proofs
Observed on this Linux lane machine (lidge) at 2c3aafc438 (base `origin/goat2` d4f84aa894), the code head of the PR (the
commit after it changes this devlog only), unless a line names another commit.

- `cargo test --locked -p goat2-mobile-transport -p goat2-client-ffi`: 447 passed, 0 failed (34 binaries, with the four
  service groups' FFI tests; 395 / 30 before the merges). New:
  `tests/pen_go_l2e.rs` 10 tests against a real `goat2-pen relay serve` with and without `--enable-v2-tunnel` and a
  real daemon (relay legs share one tunnel after the probe and a retirement opens a fresh one; a relay without tunnels
  keeps v1 sockets; a 4429 relay leaves the race to the next; [4404, 4429] reports 4429 with Go's words on WS and HTTP;
  a direct 4429 is not the node's; a race that ends after a path change records no winner; a socket frees its key's idle
  HTTP session before it dials and the other key's stays; at four slots a socket takes the idle HTTP slot instead of
  replacing a socket (no 4409); HTTP dials ride their own tunnel and outlive a WS manager shutdown; compressed Z1 raw and
  dict frames arrive as text, an ungranted one closes 1003); `tests/pen_l2e_paths.rs`; unit tests for the name cache,
  the writer gates, session close codes, the hint-store network fence, the close-idle runtime, the Z1 processor, speech
  routes and the offer withdrawal.
- Mutations, each reverted and the tree checked clean: 18 (idle-slot freeing, error precedence, tunnel legs, Z1
  processor, winner gating, abandoned and gated flushed frames, Go's 4429 words, hint-store fence, close-idle runtime,
  v1 and tunnel send codes, old-path winner, pairing dial guard, the routed Go and Rust slot waits, the check-to-dial
  step, the listed Rust slot wait): each turned its test red.
- `cargo clippy -p goat2-mobile-transport -p goat2-client-ffi --all-targets --locked -- -D warnings`: ok.
  `cargo fmt --all -- --check`: ok.
- `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check`: deterministic, Apple FFI dependency check
  passed (ios, ios-sim, darwin), staticlib symbols checked (engine, conversation cache, board, frame batcher, fleet,
  outbox registry). NOT RUN there: the Swift smoke test (no swiftc).
- Android arm64: `build-goat-pen-rs.sh android` (`GOAT_PEN_RS_ANDROID_ABIS=arm64-v8a`, 16 KB aligned),
  `build-pen-mobile.sh android` (Go AAR with the new export; its `go test` ok), `expo prebuild --platform android --clean`, then
  `./gradlew -PreactNativeArchitectures=arm64-v8a :goat-pen-rs:compileDebugKotlin :goat-pen-rs:testDebugUnitTest
  :goat-mobile-pen-native:compileDebugKotlin`: BUILD SUCCESSFUL, `GoatPenRsServiceGroupsTest` 4 tests, 0 failures.
- `go test ./...` in `apps/mobile/modules/goat-pen/go` at 5121c00521 (no Go change since): ok (new
  `TestCloseIdleTunnelSessionsForNodeClosesOnlyThatKeysSessions`).
- Mobile: the whole `@goat/mobile` vitest (`vp test run`): 1208 files, 12079 passed, 2 skipped, 0 failed
  (`roaming.integration.test.ts` passes with #6294; `freezeGuard.test.ts` 4/4).
  `pnpm --filter @goat/mobile typecheck`: ok. `pnpm lint:oxlint`: ok. `node scripts/check-ratchets.ts`: pass.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `git diff --check origin/goat2`: ok.
- NOT RUN: Swift compile, iOS simulator and a Hermes run of the new GoatPenRs functions (no Xcode on this lane; coordinator
  QA). CI (no labels, per the brief).

## Open Gaps
- Swift compile and iOS simulator QA of the new GoatPenRs functions (`penForgetPaths`, `penRetireTunnels`,
  `penOfferClientWsZstd`, `HttpMedia.closeIdleForNode`) and of GoatPen `closeIdleTunnelSessionsForNode` (coordinator).
- The app keeps `clientWsZstd` off; turning it on needs the JS and Rust grant parsers made identical first (P2 left).
- One `Tunnels` per Rust service (WS manager, HTTP service): up to two tunnels per relay and node where Go has one.
- Speech PCM over the Rust socket is FFI-only: `openPenSpeech` stays on Go.
