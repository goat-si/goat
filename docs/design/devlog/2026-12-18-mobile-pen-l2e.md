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

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| goat/d02272b2 | L2-E lead | this lane | see PR |

## Verification Proofs
(filled as gates run)

## Open Gaps
(filled at the end)

