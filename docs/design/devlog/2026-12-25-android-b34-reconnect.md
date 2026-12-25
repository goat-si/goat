# Android .34: reconnect without a gap, and no false "slow connection"

## Goal

A phone that changes networks or comes back from the background gets a new connection without losing the old one first. A thread
says "Slow connection" only when the connection is slow, never because a list takes long.

## Baseline & Audit Evidence

Baseline `452ae38407` (`origin/goat2`, 2026-12-25).

- Observed: `threadOpenSignals` emitted `SLOW` four seconds into any load over a connected host. A probe test on the baseline saw
  `[QUIET, QUIET, QUIET, SYNCING, SYNCING, SLOW, SLOW, QUIET]`.
- Observed: 14 of 16 behaviour tests failed on the baseline: 13 of 15 in `Beta34HedgedReconnectTest`, and that probe test.
- Read: `LiveGoatCoreClientReconnect.eligible()` refused every dial of a connected host, and `openSerially` closed the open socket
  before a requested dial had an answer.
- Read: any inbound frame ended the quiet check, also one that was buffered before the connection died.
- Read: a managed Pen socket sends its own zstd-only `transport_negotiate` first (`native_client_ffi/pen_bridge.rs:299-310`), and a second
  offer is refused (`pen_transport_ffi/terminal_binary.rs:111-118`).

## Decisions

- The older socket is in `attachedSockets`, the second one in `pendingSockets`. The swap is the existing `attachCurrent`.
- A second socket is dialled at once for a new network, after one second without an answer when the app comes back, and for a manual
  reconnect. Never in the background, during an upload, for 60 s after close 4430, or after 4401 `unlisted`.
- A socket that gave no answer stays while a second one is on its way. If that one fails, it is closed and the host is dialled again.
- Commands in flight over the older socket fail as "outcome unknown". They are not sent again.
- Only the answer to a question ends it. Bytes that arrive extend the wait without a limit, so a silent way up with a busy way down is
  found by the next network change or return, not by the check.
- The supervisor hears only the answer to the newest question: a pong with a lower number, or the answer to an earlier question, can be
  from before a pause. Whether a computer answers `client_ping` is looked up for every question, because the grant comes after open.
- Kotlin offers nothing on a managed socket. Rust offers `client-ping/1` there itself.
- `SupervisorLinkBinding` has the names of the Rust contract. `LocalLinkHealth` applies the rules until the library has them.
- Gradle compiles `src/linkHealthDirect` once the bindings have all 14 exports, else `src/linkHealthStub`.

## Verification

See the delivery report of the lane for the counts of the last run.

- `NOT RUN:` device or emulator, real relay, Rust bindings with the link rules (not on origin yet), Dev and Production flavours.
- The native adapter was compiled and exercised against hand-written classes in the shape of the contract, not against UniFFI output.

## Open

1. `DirectSupervisorUniFfi.kt` belongs to another lane. Its `create` has to wrap the binding once the Rust side is there:
   `SupervisorHandle.withConfig(nativeConfig).let { DirectLinkHealthUniFfi.attach(it, DirectNativeSupervisorFleetBinding(it)) }`.
   Until then `LocalLinkHealth` runs, also with the new bindings.
2. Reported by the Rust lane on 2026-12-25: its offer on managed sockets has `client-ping/1` now. Not checked here, its commit is not on origin.
3. `report_link_observation` and `all_link_health` have no caller on Android and are not wrapped.
