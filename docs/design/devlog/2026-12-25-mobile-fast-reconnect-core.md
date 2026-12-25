# Mobile fast reconnect: supervisor, Pen transport, outbox and additive FFI

## Goal
A phone whose connection died (Wi-Fi to 5G, return from the background, carrier NAT that dropped an idle socket) notices it
within seconds and dials again at once. The apps can show what the link really does, so "연결 느림" appears only when it is slow.
Work class C4: the FFI is a public contract for the iOS and Android apps. Scope: `crates/goat2-client-core/src/supervisor/`,
`crates/goat2-mobile-transport/`, `crates/goat2-client-ffi/`, and `crates/goat2-client-core/src/outbox_delivery/` (assigned by the coordinator for decision 21). Native wiring, the host WebSocket and the relay belong to other lanes.

## Baseline & Audit Evidence
Baseline `origin/goat2` at ca1f111808, 2026-12-25. Every row is inferred from reading that commit.

| # | Cause | Evidence |
|---|---|---|
| a | The Rust default is one keepalive interval for every lifecycle: 45 s of silence, then 10 s for the pong, so up to 55 s blind in the foreground. In the background the supervisor sends no ping at all. The apps already do better with timers of their own: Android 8 s + 3 s (`LiveGoatCoreClientReconnect.kt:773-774`), iOS 20 s + 8 s (`LiveConnectionRecoveryState.swift:11-12`) and 3 s after a wake. | `supervisor/types.rs:45-49`, `:256`; `supervisor/governor_lifecycle.rs:384-470` |
| b1 | A return to the foreground probes only a socket silent for 5 s or more and then waits 10 s for the answer. | `supervisor/governor_lifecycle.rs:54-74` |
| b2 | A return to the foreground resets the backoff of suspended hosts only. An open circuit keeps its 60 s. | `supervisor/governor_lifecycle.rs:75-83`, `:293-318` |
| b3 | A path change resets backoff and circuit, but skips connected hosts (no probe) and hosts that are still dialing on the old path. | `supervisor/governor_lifecycle.rs:154-168`, `:287-292` |
| c1 | Outer sockets and tunnels ping every 30 s and end after 60 s of silence, in the foreground too. | `goat2-pen-proto/src/pen/wire.rs:49-50`; `pen/client/outer.rs:33-41`, `:489`; `svc/tunnel_v2.rs:83-98` |
| c2 | `retire` stops new sessions on a tunnel, but its live sessions stay on the dead socket until the 60 s watchdog. Sockets outside a tunnel are not reached at all. | `svc/tunnel_v2.rs` `Tunnels::retire`, `TunnelSock::retire` |
| c3 | The sleep gap (wall clock ahead of the monotonic clock) is checked only when a new session opens. | `svc/tunnel_v2.rs` `open_stream`; `svc/common.rs` `ClockReading::stale` |
| d1 | A new route is refused for 15 s after the last win, even when the current socket does not answer. | `supervisor/route_race.rs` `should_replace_sticky` |
| d2 | A failed upgrade beside a socket that does not answer puts its route on a 300 s cooldown, so the route is missing when the socket dies. | `supervisor/route_race.rs` `on_socket_terminated` |
| d3 | `Connecting` has no time limit in the supervisor, so a dial on the old path waits for the transport (15 s) or the app. | `supervisor/governor_lifecycle.rs:395-502`; `goat2-pen-proto/src/pen/wire.rs:48` |
| d4 | Any activity report clears the pong deadline, also one with a time from before the ping. Android reports the time of the last inbound frame. | `supervisor/governor.rs` `on_activity`; `LiveGoatCoreClientReconnect.kt:652-663` |
| f | "연결 느림" on a thread is a timer in both apps (4 s after opening, reported by the plan audit), not a measurement. The core can supply the measurement; the notice goes away only when the apps use it. | `ThreadOpenCopy.swift:47-50`, `strings_b24_thread_open.xml:6` |
| d5 | A second dial on the current route is refused, so recovery is a sequence: probe, fail, dial. | `supervisor/route_race.rs` `should_replace_sticky` (same `route_id`) |
| d6 | When every relay leg failed, the race still waits for a direct leg that does not answer, up to 15 s. The Android dial timeout is 8 s and doubles. | `pen/client/race.rs:350-430`; `goat2-pen-proto/src/pen/wire.rs:48`; `LiveFastRecovery.kt` `dialTimeoutMs` |
| e2 | The host answers `client_ping` ahead of queued frames and allows it for phones. No phone offers `client-ping/1`. `PenInboundProgress.idle_ms` exists and no phone reads it. | `goat2-host-ws/src/ws/connection.rs:373-380`, `ws/phone_policy.rs:68`; `pen_transport_ffi/progress.rs:24-34` |
| d7 | When the active socket closes, every dial in flight for the host is cancelled. A 4409 for the old socket would cancel the replacement that caused it. | `supervisor/coordinator_transport.rs` `on_socket_closed`; `pen/protocol/CONTRACT.md` "Phone slots" |
| g | A close of a socket the handle does not know returns before 4430 is recorded, and iOS maps 4430 to pairing copy only, so iOS has no 60 s floor. | `supervisor/coordinator_transport.rs:276-287`; `PairingDiagnosis.swift:171`, `PairingFailureReason.swift:113` |
| h | A send in flight during a socket swap costs one of five attempts, although nothing was wrong with it. After five swaps it is `FailedPermanent`. | `outbox_delivery/dispatch.rs:189`, `:386-392`; `outbox_delivery/backoff.rs:15` |
| e | The FFI has no RTT, no probing state and no next deadline, so each app computes its own wake-ups. | `supervisor_ffi/handle.rs`; Android `LiveGoatCoreClientReconnect.kt:685-712` |

Facts that limit the design:
- Android drops `DialSocket` commands and tracks one socket per host (`LiveGoatCoreClientReconnect.kt:256`,
  `DirectSupervisorUniFfi.kt` `drainCommandsLocked`). The core must not start an extra dial the app did not ask for.
- iOS does not register its sockets with `SupervisorHandle`; it calls the lifecycle, path, tick and Hub methods only. It needs link
  health from `PenTransportManager` as well.
- Both apps switch exhaustively over the exported enums and build `FfiSupervisorConfig` field by field. No new variant and no new field.
- The relay and the direct listener answer text `ping` with `pong` (`pen/internal/relayserver/relayserver.go:1846`,
  `pen/internal/relay/direct.go:608`). No protocol change is needed.
- 4430 is the monthly data cap of the relay, 4429 the phone-slot cap of the node. Only 4430 sets the 60 s floor.
- A phone key has 4 slots. A fifth session is admitted, and the node closes the key's oldest session with 4409 after the new one is confirmed.
- A host decides on the first valid `transport_negotiate` for the life of the socket, so `client-ping/1` has to be in that one offer.
- `svc/sleep` is pure sealing logic without sockets or timers. It needs no change.

## Decisions
1. **Foreground keepalive is a switch.** `set_foreground_keepalive_enabled(true)` pings after 10 s of silence and waits 3.5 s, while the app is active and
   visible. A shorter configured interval wins (Android 8 s). Off by default, so an app that has not been wired keeps its configured
   interval and the 10 s pong. The background still sends no supervisor ping.
2. **The answer time follows the link.** 3 x smoothed RTT, held to 3.5-10 s. Each socket in a row that ends in silence doubles it, up to 30 s,
   because two in a row mean a slow link. An answer or a path change resets the doubling. Android has the same rule today.
3. **`on_foreground_wake` and `on_network_path_change`** reset backoff, circuit and better-route cooldowns, probe every connected
   socket whatever its silence, and redial waiting hosts in the same call. A probe never closes a socket that answers. A 4430 floor, a revoked
   host and a disabled host stay as they are. In the background a path change resets state and sends nothing.
4. **Two kinds of probe.** A recovery probe comes from `on_foreground_wake` or `on_network_path_change`. Only `on_keepalive_pong` ends it: the app calls that for
   `client_pong`, or for the answer to its own question on a host without `client-ping/1`. A routine probe comes from `tick` or `set_lifecycle_phase`. Activity at or
   after the time it was sent ends it, the same millisecond included, because Android ends the core's wait that way
   (`LiveGoatCoreClientReconnect.kt:261-265`). Older activity no longer does. The earlier of two deadlines holds, so repeated calls never extend a probe and a wake
   shortens the 10 s that `set_lifecycle_phase` armed before it. A deadline that was already past at a wake is replaced by a new one, because the phone
   slept through it.
   **An early close needs two proofs**: no answer, and no bytes. The app reports `idle_ms` with `on_inbound_progress` before it calls `tick` at a deadline. Bytes and
   frames that came after the probe was sent move the deadline to the last of them plus the answer time. They do not end a recovery probe and do not cancel a
   replacement, because the phone may still be reading what arrived before the path died: frames are counted after a local buffer of 256 KiB. Transport links follow the same rule: any message moves the deadline, only `pong` ends the probe. Without a report since the
   probe was sent the handle knows only half, and the probe gets the 10 s of today.
   **A busy uplink gets 30 s here too.** `on_inbound_progress` carries `uplink_busy`, which `socket_link_health` computes with the 64 KiB count of decision 9.
5. **A path change replaces every dial of the old path**, if a new dial is permitted; that is checked before the old one is cancelled. A dial of 500 ms or more is replaced at once. A younger one is marked and replaced by `tick` when
   it reaches 500 ms, unless it connected. A burst of callbacks therefore restarts a dial at most every 500 ms, and none stays on the old path.
6. **A socket under a recovery probe is suspect**: hysteresis does not protect it, a second socket on the same route may replace it, and a failed racer puts
   no route on cooldown. Without a switch the core starts no racer of its own (Android, above). With `set_parallel_replacement_enabled(true)` it queues one
   `DialSocket` with `is_race: true` beside the suspect socket: at once after a path change, and after 1 s without an answer otherwise. A wake waits the 1 s too:
   with all 4 slots full a replacement costs the oldest session of this phone, which may be a live voice call. While
   `uplink_busy` is reported, a probe that no path change caused starts no replacement before its 30 s are over, or the new socket would end a running upload. It takes the relay route if there is one, because its Pen dial races the direct addresses too, else the best direct route.
   The first of answer and new socket wins and the other is closed. No standby socket exists outside a probe. The replacement needs the free racer slot
   and a permitted dial (4430, revoked, background), and a 4429 on it leaves the suspect socket alone. An app may switch this on only when it dials
   that command and tracks two sockets per host.
7. **The old socket goes only after the new one answered.** While a replacement is dialing, an expired probe does not close the suspect socket: its phase becomes
   Reconnecting and an answer still saves it. A replacement that fails before the probe expired changes nothing for the
   suspect socket. After that a failure closes it, except a 4429, which leaves it the full limit. The limit is 10 s after the probe expired. Background and offline
   clear the replacement, the mark and the limit. A replacement that loses leaves the fence without a cooldown. If the suspect socket
   closes first (4409 included), the replacement stays and the host is `Connecting`. Without a replacement an expired probe closes the socket and the existing
   failure path runs: backoff of at most 300 ms at attempt 0, then a race with the 150 ms relay head start of the supervisor. The jitter protects a relay that
   restarts. A routine keepalive timeout keeps today's behaviour (an existing test pins it).
8. **Transport liveness is one process-wide signal** (`Liveness`): Quiet (30 s ping, 60 s silence, 45 s stale, as today) or Foreground (10 s,
   20 s, 15 s), plus a probe counter. The existing `set_lifecycle_phase` sets the mode. The process starts Quiet.
9. **A busy uplink is not a dead link.** A link counts the bytes it wrote since the last ping that was answered. From 64 KiB on, silence may last 60 s and a probe
   30 s, in every mode. Otherwise a probe gets the time of decision 2, counted from the moment its ping was written; the 10 s write timeout covers a
   ping that cannot be written. The limit is evaluated again when it expires, so bytes written meanwhile count.
10. **Entering Foreground pings at once and restarts the silence window**, so a healthy socket that was quiet for 25 s is not ended by the shorter limit.
11. **Sleep gap**: in Foreground each ping tick compares both clocks and probes its own link after a gap over 2 s, for a suspension nobody reported. Quiet
    links are not probed for it: a phone that dozes may have no network for the answer.
12. **Retired tunnels are probed.** `pen_retire_stale_tunnels` takes stale tunnels out of use and probes every link, retired ones included, so a dead tunnel ends with all
    its sessions after 3.5 s instead of 60 s. `pen_retire_tunnels` probes too, with at least 10 s, because both apps also call it for one stalled dial
    and that must not put every other link on the short time. In Quiet neither probes.
13. **Slow notice in one place.** `show_slow_notice` is true for a degraded link, or after 3 s of reconnecting. Probing and syncing never set it.
    Degraded starts at a smoothed RTT of 1200 ms after three samples and ends below 800 ms.
14. **iOS reports what it sees.** `report_link_observation` feeds the same health model for a host whose sockets are not registered with the handle, and returns the
    health. The host must be in the catalog. It starts nothing. Each report names its socket: only the socket of the newest
    `Connecting` or `Connected` changes the phase, so a late report of an older socket does not. `Stopped` is about the host and ignores the socket.
    A registered host ignores it. Registered means wanted by `request_connect` or holding a socket in the route fence; an entry that only
    `request_disconnect` made does not count. One thing reaches the governor: `Closed` with code 4430 records the
    same 60 s floor as a registered socket, also from an older socket. Neither a wake, a path change nor a shorter `retry_at_ms` lifts it. `dial_blocked_until_ms` says so. The core
    cannot stop a dial that iOS starts, so iOS has to ask before each one.
15. **A peer without its own socket reports the active Hub's health** with route `hub_proxy` and the Hub's id. If the catalog says the peer is unreachable or
    offline (`update_host_health`), its phase is Offline, so a healthy Hub does not hide a dead peer.
16. **`next_deadline_ms` reports only work that `tick` can still do.** A deadline that an earlier `tick` already saw, and a host without a free slot, are left
    out, so a host that cannot be dialed never makes the app spin. They come back when a slot, a route, the connectivity or the lifecycle changes. The app reads the
    value again after every call that changes the handle.

17. **`client-ping/1` measures the way to the host.** A new offer method adds the capability to the one offer; the old methods send the same bytes as
    before. `send_client_ping` is refused without the grant. The reader matches `client_pong` by id, records the RTT and still delivers the frame. The estimator is
    the one of the web client (`smoothedRtt.ts`: 7/8 old, 1/8 new). `socket_link_health` returns host RTT, relay RTT and `idle_ms` apart.
18. **A direct leg without a TCP connection gets 3 s after the last relay leg failed**, a Tailscale address 6 s, because a cold tunnel answers late. TCP repeats its first packet
    after about 1, 3 and 7 s, so 6 s reaches a tunnel that is up within 3 s. 8 s would pass the 8 s dial timeout of Android and bring the problem back. Then the race returns the
    relay's error. A leg that is connected keeps the deadline of the dial. Fallback relays count as relay legs. A dial without relays is unchanged.
19. **No resend in this layer.** The supervisor and the transport never send a command again. A swap ends sends in flight on the old socket as uncertain, as a drop
    does today, and the outbox alone decides (same request id, five attempts). Commands the host does not deduplicate are not touched here. Decision 6
    keeps the number of swaps low: a socket that answers first is never swapped.
20. **The supervisor's foreground ping stays in the governor's `tick`**, behind the existing background check, so the background sends none.

21. **A clean swap gives the attempt back.** A new outbox method `on_socket_swapped` does what `on_socket_reconnected` does and first lowers `attempt_count` by one for
    each send that was in flight on the older socket, so a fifth attempt is not final. The native client calls it by itself in both attach functions when the new socket took
    over from one that was still attached (`previous_socket` is set), else `on_socket_reconnected` as today. The apps call nothing and the method is not
    exported. It gives nothing back once `lifetime_attempts` reached twice `max_attempts`, so a message whose own send breaks the connection still ends. The
    send stays uncertain, a held message still waits for the person, and the resend keeps its request id, which the host uses to drop a repeat. The outbox
    carries only thread messages, bot messages, approvals and triage actions; secret and channel commands never enter it, and this adds no kind. The
    stored format and the vectors shared with `packages/goat2-client/src/outbox.ts` stay. The web client has no attempt limit; that difference
    is recorded in `scripts/client-parity-pairs.json`.

## Additive FFI (FINAL, locked 2026-12-25)
The coordinator forwarded this list to the native lane. No exported signature changes without telling the coordinator first.

```rust
impl SupervisorHandle {
    fn set_foreground_keepalive_enabled(&self, enabled: bool, now_ms: u64) -> Result<(), FfiSupervisorError>;
    fn set_parallel_replacement_enabled(&self, enabled: bool, now_ms: u64) -> Result<(), FfiSupervisorError>;
    fn on_foreground_wake(&self, now_ms: u64) -> Result<FfiLinkRecoveryReport, FfiSupervisorError>;
    fn on_network_path_change(&self, now_ms: u64) -> Result<FfiLinkRecoveryReport, FfiSupervisorError>;
    fn on_inbound_progress(&self, environment_id: String, socket_id: String, idle_ms: u64, uplink_busy: bool, now_ms: u64)
        -> Result<FfiSupervisorSocketEventDisposition, FfiSupervisorError>;
    fn on_keepalive_pong(&self, environment_id: String, socket_id: String, now_ms: u64)
        -> Result<FfiSupervisorSocketEventDisposition, FfiSupervisorError>;
    fn set_host_syncing(&self, environment_id: String, syncing: bool, now_ms: u64) -> Result<(), FfiSupervisorError>;
    fn report_link_observation(&self, environment_id: String, socket_id: String, observation: FfiLinkObservation, now_ms: u64)
        -> Result<FfiLinkHealth, FfiSupervisorError>;
    fn link_health(&self, environment_id: String, now_ms: u64) -> Result<FfiLinkHealth, FfiSupervisorError>;
    fn all_link_health(&self, now_ms: u64) -> Result<Vec<FfiLinkHealth>, FfiSupervisorError>;
    fn next_deadline_ms(&self, now_ms: u64) -> Result<Option<u64>, FfiSupervisorError>;
}
impl PenTransportManager {
    fn socket_link_health(&self, socket_id: String) -> Option<FfiPenSocketLinkHealth>;
    fn offer_transport_capabilities_with_ping(&self, socket_id: String, req_id: String, include_zstd: bool, include_schema_binary: bool,
        include_terminal_binary: bool, include_client_ping: bool) -> Result<(), PenTransportError>;
    fn is_client_ping_granted(&self, socket_id: String) -> bool;
    fn send_client_ping(&self, socket_id: String) -> Result<u32, PenTransportError>;
}
fn pen_retire_stale_tunnels() -> FfiStaleTunnelReport;

enum FfiLinkPhase { Connected, Syncing, Probing, Reconnecting, Degraded, Suspended, Offline }
enum FfiLinkObservation { Connecting, Connected { route_kind: FfiSupervisorRouteKind, rtt_ms: Option<u64> }, ProbeSent,
    Answered { rtt_ms: Option<u64> }, Closed { close_code: Option<u16>, retry_at_ms: Option<u64> }, Stopped }
record FfiLinkHealth { environment_id: String, phase: FfiLinkPhase, route_kind: Option<FfiSupervisorRouteKind>, via_hub_id: Option<String>,
    smoothed_rtt_ms: Option<u64>, last_rtt_ms: Option<u64>, last_inbound_age_ms: Option<u64>, phase_elapsed_ms: u64,
    next_retry_at_ms: Option<u64>, dial_blocked_until_ms: Option<u64>, show_slow_notice: bool }
record FfiLinkRecoveryReport { sockets_probed: u32, dials_restarted: u32, hosts_redialed: u32, tunnels_retired: u32, links_probed: u32,
    idle_http_sessions_closed: u32 }
record FfiStaleTunnelReport { tunnel_sets: u32, tunnels_retired: u32, links_probed: u32 }
record FfiPenSocketLinkHealth { socket_id: String, generation: u64, path: PenPathKind, phase: FfiLinkPhase, phase_elapsed_ms: u64,
    host_smoothed_rtt_ms: Option<u64>, host_last_rtt_ms: Option<u64>, link_smoothed_rtt_ms: Option<u64>, idle_ms: u64,
    uplink_busy: bool, show_slow_notice: bool }
```
Contract for the apps: `now_ms` is the same clock as for every other method of the handle. `on_foreground_wake` also sets the lifecycle to
Active. `on_network_path_change` is called when a usable path exists; it sets connectivity Online, forgets relay winners, retires all
tunnels and closes idle HTTP sessions. Both queue commands: call `take_commands` after them. A timer at `next_deadline_ms` calls `tick`; without that
timer the short timeouts cannot fire on time.
`pen_forget_paths` and `note_network_changed` on the hint cache stay valid.

## File map
- `goat2-client-core/src/supervisor/link_health.rs` (new): RTT estimator, phases, thresholds. `link_recovery.rs` (new): wake, path change, probe, next
  deadline, health queries. Small edits in `types.rs`, `governor.rs`, `governor_lifecycle.rs`, `route_race.rs`, `coordinator.rs`,
  `coordinator_transport.rs`, `mod.rs`. Tests in `tests_link_recovery.rs`.
- `goat2-mobile-transport/src/liveness.rs` (new): signal, timing profile, watchdog state machine, link statistics. Edits in `pen/client/outer.rs`,
  `svc/tunnel_v2.rs`, `svc/tunnel_v2/{link,conn}.rs`, `svc/http_pool.rs` (evict every pool of the process).
- `goat2-client-ffi/src/supervisor_ffi/{link_recovery,types_link_health}.rs` (new), `pen_transport_ffi/link_health.rs` (new), one forward in
  `supervisor_ffi/handle.rs` `set_lifecycle_phase`, slot statistics in `pen_transport_ffi/{manager,lifecycle}.rs`, the offer and the pong in `pen_transport_ffi/terminal_binary.rs`. Outbox: `goat2-client-core/src/outbox_delivery/dispatch.rs`,
  `composer_outbox_ffi/handle.rs`, `native_client_ffi/pipeline/inner.rs`, `scripts/client-parity-pairs.json`.

## Test plan (red first, virtual time only)
| # | Scenario | Test |
|---|---|---|
| 1 | NAT drops an idle foreground socket: ping at 10 s, closed 3.5 s later, new dial within 4 s of the ping; the same trace with the switch off still takes 55 s; a second silent socket gets 7 s | core `tests_link_recovery.rs` |
| 2 | Wake after 60 s with a dead socket, a live socket, a stale pre-sleep deadline, repeated wakes, `set_lifecycle_phase` before and after the wake, activity older than the probe | core |
| 3 | Path change with an open circuit, backoff, cooldown, a dial of 499 ms and of 500 ms on the old path, a 4430 floor, a revoked host, the background | core |
| 4 | Suspect socket loses to another route inside 15 s; failed racer leaves no cooldown; an expired probe keeps the racer | core |
| 4b | Link ends 4408 at 3.5 s after a probe without an answer, stays with one; tunnel sessions end together; the sleep gap probes in Foreground only; stale tunnels retire; an upload over 64 KiB without an answer survives 3.5 s and 20 s | transport, in-memory duplex streams, paused tokio clock, injected `SvcClock` |
| 2b | Two proofs: bytes after the probe move the deadline once and a dead path still ends, a busy uplink gets 30 s, bytes from before count for nothing, a buffered frame does not end a recovery probe, activity in the same millisecond ends a routine probe, no replacement beside a busy upload after a wake, no report means 10 s, a stream of slow frames is never cut | core |
| 4c | Parallel replacement: at once after a path change, else at 1 s and not at 999 ms, old socket kept until the new one answers, replacement kept when the old one closes 4409, 10 s limit, answer first and dial first, same route, occupied racer slot, 4429 and 4430 on the replacement, switch off | core |
| 4d | All relays refused and a direct address that never answers: the race ends 3 s later with the relay's error; a direct leg that answers at 2.9 s wins; a Tailscale leg at 5.9 s wins; a connected leg keeps the dial deadline | transport, paused clock |
| 4e | `client-ping/1`: exact offer bytes of old and new method, no ping without a grant, RTT by id, unknown id ignored, frame still delivered | ffi |
| 4f | iOS 4430: floor returned and kept over wake, path change and a shorter retry time; 4429 sets none; unknown host refused; late `Closed`, `Answered` and `Connected` of an older socket; host with only a disconnect entry | core and ffi |
| 4g | Outbox: six clean swaps leave the attempt count unchanged and the message is delivered; a swap during the fifth attempt; the refund ends at twice `max_attempts`; through both attach functions of the native client, with and without a previous socket; `on_socket_reconnected` still counts; a held message stays held; the request id stays; a late call with an older generation is refused | core and ffi |
| 5 | Background: no supervisor ping over hours; transport stays at 30 s / 60 s; switch off keeps 45 s | core and transport |
| 5b | Health: phases, RTT, notice, iOS observations through a reconnect, dead peer behind a live Hub, `next_deadline_ms` never repeats a deadline that `tick` handled | core |
| 6 | New methods end to end through the handle, panic guard, generated Swift and Kotlin hold every old supervisor signature and the new ones | ffi `tests/link_recovery_ffi.rs` (own process for the process-wide signal), `tests/bindgen.rs` |

Existing supervisor tests stay unchanged; they pin the default profile.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/22b77072` | mobile fast reconnect core | this entry | in progress (2026-12-25) |

## Verification Proofs
Baseline on ca1f111808: `cargo test -p goat2-client-core -p goat2-mobile-transport -p goat2-client-ffi --no-fail-fast` -> 1859 passed, 8 failed, all in
`cloud_auth_ffi` ("state directory permissions are too permissive").
Plan audit round 1: FAIL, 0 P0, 4 P1 (slow uplink, dial younger than 500 ms, old activity ends a probe, iOS telemetry). Decisions 2, 4, 5, 7, 9, 11, 14, 15 and 16 answer it.
Coordinator findings (Reconnect-R1), each checked against the code on 2026-12-25: connected hosts skipped (b3), no parallel replacement (d5), direct wait of 15 s (d6),
retired tunnels (c2), `client-ping/1` and `idle_ms` unused (e2). Decisions 3, 6, 12, 17 and 18 answer them.
Reconnect-R2b: 4430 for iOS (decision 14), two proofs (4), replacement at once and old socket kept (6, 7), no resend (19), ping in `tick` (20). Round 2 was
cancelled twice without a verdict, because the text changed while it ran.
Plan audit round 2: FAIL, 0 P0, 2 P1 (buffered bytes end a probe, busy uplink missing in the supervisor), 7 P2, 3 P3. The text above contains the fixes and has NOT been audited
again. Phase B has not started. Coordinator decision (2026-12-25): a third, short audit of the changed decisions, the FFI list and decision 21. Approved:
the two changes that differ from the input: a wake waits 1 s before a replacement (R2b asked for 0 s), and Tailscale gets 6 s (the auditor's
fix would still cut a cold tunnel).
Plan audit round 3 (plan hash 79a3ff11ebb86726): FAIL, 0 P0, 3 P1 (a buffered frame ended a recovery probe; the same-millisecond rule would cut Android uploads; the swap
refund never ran in the apps), 1 P2, 4 P3. The text above contains the fixes and has NOT been audited again. Only P3-2 (8 s for Tailscale) was not taken, see decision 18.
Coordinator decision (2026-12-25): Phase B starts without a fourth round. Each P1 of round 3 becomes a test that fails first, and the independent code
review has to end with 0 P0 and 0 P1 before the pull request.
NOT RUN: everything else (plan stage).

## Open Gaps
- Bytes are seen per Pen record of up to 65,518 bytes. Below about 19 KB/s one record can take longer than 3.5 s; the RTT rule and the doubling cover that
  only partly.
- `show_slow_notice` turns true after 3 s without an event, so the apps read `link_health` again at that time.
- Native wiring (Track B): `on_keepalive_pong` for every answer, `on_inbound_progress` before `tick`, `dial_blocked_until_ms` before each iOS dial, switch on, wake and path calls, timer at `next_deadline_ms`, iOS observations, `client-ping/1` in the first offer,
  parallel replacement once two sockets per host are tracked, and the 4 s thread-open notice must ask
  `show_slow_notice`. Until the last item lands, the false "연결 느림" stays.

## Build log (2026-12-25)
Found while building, each with a test that failed first:

- **A check could start without its ping.** The writer and the reader of a link wake on the same signal. When the writer came first, its ping was not
  recorded as the ping of the check, and a dead link ended after 13.5 s where 3.5 s was meant. Both now begin the check, whoever comes first.
- **An older pong ended a check.** A pong that waited in the socket during a suspend answers a ping from before it. When a ping still waited at the start of a check, the first pong
  ends nothing: the link sends one more ping. It does not count pongs, because the relay may answer two pings with one. Such a pong is not measured either.
- **Links that died together lengthened each other's wait.** The doubling after a silent link is now fixed when a check starts.
- **`client-ping/1` could not be reached on managed sockets**, which both apps open: the native client sends its own offer first and a host takes only one. That offer now carries
  `client-ping/1` too. No exported signature changed. `offer_transport_capabilities_with_ping` is for sockets an app opens without the native client.
- **For the apps:** call `on_keepalive_pong` only for a `client_pong` whose id `send_client_ping` returned at or after the last `ProbeSocket`. The answer to an older ping proves nothing.
- The fake relay of `r18a_gsb1_tests.rs` closed on a text `ping`. The relay (`relayserver.go` `onText`) and the direct node (`direct.go` `readLoop`) answer one at any time, also before
  the handshake is complete, so the fake does now too.

## Code review (2026-12-26)
Round 1 on d1c18008b3 (Opus 5.6, high): 0 P0, 1 P1, 4 P2, 4 P3. Each P1 and P2 fix has a test that failed before it, and so do the first two P3 fixes. The mode check has a test that was written with the fix.

- **P1. A host could stop redialing.** The jitter of a retry can be 0, so the redial was due in the same tick that closed the socket, and `next_deadline_ms` counted it as already
  seen. `tick` now sets that mark first, and what it changes clears it. The test runs 2000 seeds.
- **P2. An answer from the old path ended the check of the new one**, in the supervisor and in the links. A path change during a check now asks again (`ProbeSocket`) and keeps the first deadline. A link
  waits for the answer to its newer ping.
- **P2.** `next_deadline_ms` left out the end of a route cooldown and an overdue Hub failover. Both are in it now.
- **P2.** `on_network_path_change` checked no link when no lifecycle call had come before it. The links now follow the lifecycle of the handle.
- **P3, fixed.** An expired check without another dial is due at once. While offline, the deadline follows what `tick` does. A check no longer begins when the app left the front meanwhile.
- **P3, open.** No test runs `run_race_once` with refused relays and a direct address that never answers. The timer, the count of relay legs and the dial that gives up are tested one by one.

Round 2 on c651be5a7a: PASS, 0 P0, 0 P1, 2 P2, 2 P3. All four were fixed after it, so no reviewer has seen these fixes. The first three have a test that failed before.

- **P2.** A host that became the Hub got a free slot, and `next_deadline_ms` did not say so until the next ping.
- **P2.** A short check that joined a longer one counted from the ping of the longer one and could end a link at once. It now counts from its own ping, and the longer one keeps its end.
- **P3.** Progress reported after a `tick` makes a close due at once.
- **P3.** The mode check has a test, and the sentence above is corrected.
