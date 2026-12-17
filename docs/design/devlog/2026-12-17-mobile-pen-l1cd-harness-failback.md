# Mobile Pen Phase 1: L1-D Go/Rust interop harness and L1-C live failback + closed dial API

## Goal
Phase 1 of removing Go from the mobile Pen stack (design Rev 3, sections 4, 4.1, 5.1 rows L1-C and L1-D, 6). Two lanes in one PR:

- L1-D: a real-server harness. The Rust phone transport (the production `PenTransportManager` in `goat2-client-ffi`) dials a real `goat2-pen` daemon through a real `goat2-pen relay serve` and through the daemon's direct listener, with listed admission, refusals and channel isolation, isolated per test, with no fixed waits, passing 50 runs under load.
- L1-C: live failback of a relay socket to the node's primary relay (Go parity: 60 s + up to 10 s jitter, 5 s probe, 2 good in a row, close 4000, doubling up to 30 min), driven by an injectable clock and jitter (test seam; zero real-time waits in tests), keeping the real winning relay identity, coalesced for a phone holding sockets to 20+ machines. The dial API becomes a closed set of session kinds `Listed / ServicePair / Account / Addrs`; Account gets its own state machine (raw phone-admit record + SAS). The same PR carries the failback harness scenario and vector 01/03 checks.

The UniFFI surface (Swift/Kotlin) stays unchanged. Users see no change except that a socket that fell onto a fallback relay moves back to the primary.

## Baseline & Audit Evidence
Baseline: origin/goat2 e75a058c83 (2026-12-17). Inferred from reading code at that commit:

- `crates/goat2-mobile-transport/src/pen/client.rs`: `run_race_once` returns only `WinningPathKind::{Direct,Relay}`; the winning relay URL is lost. `run_initiator_handshake` hard-codes `KIND_SESSION` and `psk = None`. `dial_pen_session_with_hints` always builds `SessionPayload::service`; `fetch_direct_answer` builds the `addrs` payload ad hoc. No failback exists in Rust.
- Go oracle for failback: `apps/mobile/modules/goat-pen/go/failback.go` (per-socket loop, `failbackEvery`=60 s, jitter 10 s, `failbackNeeded`=2, probe 5 s, `failbackForget`=10 min, `failbackMaxWait`=30 min, close 4000 "moving to the primary relay"), `pen/mobile/failback.go` (`PrimaryRelay` = node.relays[0], `SameRelay` = `wire.RelayKey` equality, `ProbeRelay` = one control client socket, ping, wait for pong or close, close 1000), `pen/internal/relay/socket.go` `Racer.Dial` (a relay without the node's uplink closes 4404 before any pong).
- Account oracle: `pen/mobile/account_auth.go` `AdmitAccountPhone`: kind 0x04, payload `{"v":1,"stream":"account-phone","name":<label>}`, then ONE raw encrypted record `{"t":"phone-admit","assertion":<raw>,"deviceName":..,"platform":..}`, ONE raw reply (<= 4096 B) `{"t":"queued","id",...,"code"}`, constant-time check of `code` against `PairCode(PairSAS(h))`.
- `crates/goat2-client-ffi/src/pen_transport_ffi.rs` `run_socket_lifecycle` owns each socket; `BoundedOutboundQueue` always accepts a Close frame into its terminal slot.
- Existing interop (`crates/goat2-mobile-transport/tests/pen_rust_to_go_interop.rs`, `crates/goat2-client-ffi/tests/pen_transport_ffi.rs`) talks to `pen/internal/interoptest`, a Go responder wired straight to `session.Respond`: no real relay room, daemon registration, admission or delivery.
- Daemon control socket (`pen/internal/daemon/control.go`): JSON lines on `<home>/control.sock`; `service.register` holds a registration for the connection's life; `service.clients` / `service.clients.vouch` on the same connection (contract "Registration", "Ops on the registration"); local delivery `PENSVC/1` (contract "Local delivery").
- `scripts/ci-select-rust-crates.py`: `pen/` maps only to host crates (first prefix wins), so a daemon/relay change never selects the phone crates.

## Plan

### A. Closed dial API (goat2-mobile-transport, layer 0)
New `pen/session.rs`:

```rust
pub enum PenSession {
    Listed { service: String, ask_refusal: bool },                       // kind 0x01, stream "service"
    ServicePair { service: String, invite_secret: Zeroizing<[u8; 32]> }, // kind 0x03 IKpsk2
    Account { device_label: String },                                    // kind 0x04, stream "account-phone"
    Addrs,                                                               // kind 0x01, stream "addrs"
}
pub struct SessionSpec { pub kind: u8, pub psk: Option<Zeroizing<[u8; 32]>>, pub payload: SessionPayload, pub control: bool }
impl PenSession { pub fn spec(&self, channel, node_id, node_noise_pub) -> Result<SessionSpec, NoiseError> }
```

ServicePair derives `service_invite_id` and `service_psk` (existing `noise.rs` fns). `control` = `wire::is_control_stream`. Only `Listed` may set `refusal:1`; an explained refusal on any other kind is a crypto failure.

`client.rs`: `pub async fn dial_session(opts, &PenSession, identity, winners, cached, cancel, flag) -> Result<PenDialed, PenClientError>` with `PenDialed { link, session, path, relay: Option<String>, raced }`. `relay` is the relay base URL exactly as the dial got it (`opts.relays`, cached relays or fallback). `run_race_once` reports the winning candidate URL; `dial_session_inner` keeps a map from candidate WS URL back to base relay. `run_initiator_handshake` takes the spec (kind, psk). `dial_pen_session`, `dial_pen_session_with_hints` and `fetch_direct_answer` become thin wrappers (same signatures, same behavior) so callers and the hint-store path do not change. `PenDialed::pair_code()` returns `pair_code(pair_sas(h))` for ServicePair/Account.

New `pen/account.rs`: `account_phone_admit(opts, identity, winners, cancel, flag, AccountAdmitRequest{assertion_json, device_name, platform}) -> Result<AccountPhoneAdmit, AccountAdmitError>`, a separate state machine: Dialing -> Confirmed -> RequestSent -> ReplyRead -> Verified. Rules mirrored from Go: assertion must be valid JSON, sent compacted with its own bytes (whitespace-only compaction, no key reordering); label trimmed, capped at 64 bytes on a char boundary, default "Phone"; platform ios|android else "mobile"; one raw record each way (no DATA/FIN/CREDIT framing); reply <= 4096 B, `t == "queued"`, non-empty id; constant-time compare of `code` with the local pair code, mismatch is an error; request bytes zeroized; link closed 1000; whole exchange bounded by the timeout (default 15 s). Not exposed through UniFFI in this PR (L2-A wires it and proves it against a real daemon).

### B. Failback scheduler (goat2-mobile-transport `pen/failback.rs`)
Seams (production code; tests inject):

```rust
pub trait FailbackClock: Send + Sync + 'static {
    fn now(&self) -> Duration;                                    // monotonic since the clock's origin
    fn sleep_until(&self, at: Duration) -> BoxFuture<'static, ()>;
    fn jitter(&self, max: Duration) -> Duration;                  // uniform in [0, max)
}
pub trait RelayProber: Send + Sync + 'static {
    fn probe(&self, relay: String, node_id: String, timeout: Duration) -> BoxFuture<'static, Result<(), PenClientError>>;
}
```

`SystemClock` (tokio `sleep_until` on an `Instant` origin, jitter from `getrandom`) and `WsRelayProber` (`websocket_url(relay, "/v1/client/<node>") + "?channel=control"`, same TLS connector and frame caps as a dial, sends text `ping`, success on text `pong`, failure on close/EOF/error, then close 1000; bounded by the 5 s probe timeout in real time, which is a bound, not a wait). A `ManualClock` (advance, count of armed sleeps) lives behind a new cargo feature `manual-clock`, enabled only from dev-dependencies, so it never ships in the app library.

`FailbackScheduler` (one per `PenTransportManager`):
- `watch(handle, node_id, primary, used, on_move) -> Option<FailbackWatch>`; `None` when `primary` is empty or `relay_key(used) == relay_key(primary)`. Dropping `FailbackWatch` unwatches; the last socket of a node removes the node's entry.
- One entry per (node, primary): all sockets of that node share one probe schedule and move together.
- One driver task per scheduler, alive only while entries exist (nothing runs, no timer armed, when no socket sits on a non-primary relay). It sleeps until the earliest due time (clock), or until a watch is added or removed.
- Coalescing: on wake it probes every entry due within `COALESCE_WINDOW` = 10 s of now, at most `MAX_CONCURRENT_PROBES` = 4 at a time, so 20 machines cost one radio wake per round rather than 20.
- Timing (Go parity): first probe after `failback_wait(node)` + jitter(10 s), where `failback_wait` = 60 s, or `min(2 x last wait, 30 min)` when this node failed back within the last 10 min (book capped at 256 entries, pruned like Go). After a good probe the next is 60 s + jitter. 2 good in a row move the node.
- Battery change from Go (to be confirmed by the battery lane; see Open Gaps): after k failed probes in a row the next wait is `min(60 s x 2^(k-1), 30 min)` + jitter, reset by a good probe. Go keeps 60 s forever.
- Move pacing: moves of different nodes are spaced at least `MOVE_SPACING` = 2 s + jitter(2 s) apart, so 20 machines whose shared primary relay came back never redial at once. A queued move whose sockets all closed meanwhile is dropped.
- A move records the node's failback (for the doubling), removes the entry and runs each socket's `on_move` outside every lock.

### C. FFI wiring (goat2-client-ffi, UniFFI surface unchanged)
- `run_socket_lifecycle` calls `dial_session` with `PenSession::Listed` (behavior unchanged) and stores `PenDialed.relay` in the slot.
- After `on_open` succeeds and the slot is Active, a socket whose path is a relay other than the primary registers `scheduler.watch`. Primary = first of `allowed_relays(channel, opts.relays)` when the allowlist is enforced, else `opts.relays[0]` (Go: node.relays[0]; the Rust rule never probes a relay a dial would refuse). `on_move` pushes `OutboundWsFrame::Close { code: 4000, reason: "moving to the primary relay" }`; the writer sends the inner close and `on_close` reports 4000, which `apps/mobile/src/connection/penSocket.ts` already treats as `PEN_REDIAL_CLOSE_CODE`. The watch handle lives in `run_socket_lifecycle`, so any socket end unwatches.
- Rust-only (not `#[uniffi::export]`) additions, like the existing `with_binary_processor`: `PenTransportManager::with_failback(config, clock, prober)` and `socket_relay(socket_id) -> Option<String>` for tests. `new` and `new_with_direct_hint_store` use `SystemClock` + `WsRelayProber`.

### D. L1-D harness (goat2-client-ffi integration tests, non-ignored, unix only)
`crates/goat2-client-ffi/tests/support/pen_go.rs` (reusable) + `tests/pen_go_interop.rs`:
1. Build `goat2-pen` once per test binary with `go build -o <CARGO_TARGET_TMPDIR>/goat2-pen .` in `pen/`.
2. Isolation: each test gets its own short `tempfile` root (unix control socket path limit) removed on drop; children get an empty environment plus PATH (and Go cache vars only for the build), `GOAT2_PEN_HOME`, `GOAT2_PEN_SSH_DIR`, `GOAT2_PEN_HOSTKEYS=none`, `GOAT2_PEN_SERVICE=none`, `GOAT2_PEN_RELAY_RECOVERY=off` (AGENTS.md self-hosting isolation). Every child is spawned with a kill-and-wait guard and its stdout/stderr drained.
3. Relay: `goat2-pen relay serve --plain --listen 127.0.0.1:0`, address parsed from its "relay listening on" line (bounded 10 s read).
4. Daemon: `goat2-pen up --foreground --no-service --zero-relay-anonymous=false --relay <url> --name n` with `GOAT2_PEN_DIRECT=127.0.0.1:0` when a test needs direct. Readiness: the control socket answers `{"op":"status"}` (child proved it started), then separately the wanted uplink is up and `direct` is listening; both are bounded polls (10 s deadline) and only then are scenario deadlines armed.
5. Service: a loopback TCP listener; registration `service.register goat2` on a held control connection, then `service.clients` + `service.clients.vouch` as each test needs. Each delivery runs PENSVC/1 (verify line 1, send `Ng A`, read line 3 byte by byte, verify `B` and check `J` is the client form naming the phone's noisePub), then serves an inner WebSocket echo.
6. Scenarios (L1-D gate): relay-only listed admission with text echo and a 1 MiB message (crosses 64 KiB ACK and 512 KiB credit); direct-only; relay+direct race with one winner and loser cleanup (the node's live sessions for the phone go back to 0 after close); authenticated `unlisted` (vouched list without the phone); `unregistered` (no registration); unvouched list gives a plain 4401 with no refusal reason; channel isolation (a Dev phone against the release node is refused without an authenticated reason and never admitted); PQ prefer/off against the daemon.
7. Failback scenario (L1-C, same PR): relays A (primary) and B; node uplinks only to B; phone with relays [A, B] lands on B (`socket_relay` == B) because A closes 4404. Manual clock: advance -> probe of A fails (A lacks the uplink), no move. `goat2-pen relay add A` on the running node, wait until its A uplink is up. Advance -> good 1, no close yet; advance -> good 2 -> socket closes 4000 "moving to the primary relay". Reopen -> lands on A (`socket_relay` == A) and arms no watch.
8. Proof under load: the harness binary 50 times with `RUST_TEST_THREADS=4` plus busy loops on every core, on this lane machine (never the owner's daily machine), reaping every child.

### E. Vectors 01 / 03
`crates/goat2-mobile-transport/tests/pen_conformance_vectors.rs`: `PenSession::ServicePair` reproduces `ikpsk2ServicePair` (inviteId, psk, payload line, SAS, code from the vector's handshake hash); `Listed` / `Addrs` / `Account` specs give the kind and payload lines of vector 01 where present and their control classification matches vector 03 `controlStreams`; the failback probe URL for each vector 03 origin is its `/v1/client` URL plus `?channel=control`.

### F. Unit tests (failure first, no network, ManualClock + fake prober)
Scheduler: no driver and no armed sleep without a watch; primary and direct sockets never watch; 2 good in a row needed, a failure resets; first-wait doubling after a failback within 10 min, reset after; failed-probe backoff capped at 30 min; 20 nodes due in one window -> one wake, at most 4 probes in flight; moves of 20 nodes spaced >= 2 s; unwatch during a probe drops the move; two sockets of one node share one schedule and both get `on_move`. Account: SAS mismatch, wrong `t`, oversize reply, invalid assertion JSON, label/platform normalization, against an in-process Rust responder (`ResponderHandshake`) over loopback WebSocket.

### G. CI selector
`scripts/ci-select-rust-crates.py`: specific prefixes before `pen/` (`pen/internal/{session,relay,relayserver,wire,stream,daemon,cli}/`, `pen/mobile/`, `pen/conformance-vectors/`, `pen/protocol/`) map to the existing host crates plus `goat2-mobile-transport` and `goat2-client-ffi`, so the host mapping is kept and daemon/relay/transport changes also run the phone harness. Selector tests updated.

### Files
- crates/goat2-mobile-transport: Cargo.toml (feature `manual-clock`), src/pen/{mod.rs, client.rs, session.rs (new), account.rs (new), failback.rs (new)}, tests/pen_conformance_vectors.rs
- crates/goat2-client-ffi: Cargo.toml (dev-deps: hmac, sha2, base64, tempfile, goat2-mobile-transport with `manual-clock`), src/pen_transport_ffi.rs, tests/support/pen_go.rs (new), tests/pen_go_interop.rs (new)
- scripts/ci-select-rust-crates.py (+ its test)
- this devlog

No new runtime dependency (futures-util, getrandom, tokio-tungstenite already in the graph). Apple graph unchanged (`scripts/check-apple-deps.sh`).

### Verification floor (C4)
Failure-first unit tests; harness 50 runs under load; `scripts/check-apple-deps.sh`; `cargo test -p goat2-mobile-transport -p goat2-client-ffi`; `cargo clippy -p ... --all-targets -- -D warnings`; `cargo fmt --check`; `pnpm check:layers`, `pnpm check:ratchets`, `pnpm check:discipline`; `git diff --check`; Astra 6.3 independent review 0 P0 / 0 P1.

## Decisions
- 2026-12-17 lead: Account and ServicePair get the closed-set dial and state machine here; their real-daemon proof and UniFFI exposure stay in L2-A (design 5.1).
- 2026-12-17 lead: register the test service over the control socket (same op the CLI holder sends) to avoid an extra child per test.
- 2026-12-17 lead: probe timeout uses real time (a bound); every scheduler wait uses the injected clock.
- 2026-12-17 Astra 6.3 plan review (FAIL, 3 P1) and the fixes taken:
  - P1 `goat2-pen relay add` restarts every uplink and would drop the B session under test (`pen/internal/daemon/daemon.go` startUplinks). Fix: the node starts with both relays; its link to A goes through a test TCP proxy that holds connections until opened (`GatedProxy`), so B is never touched.
  - P1 the primary must come from the dial's own merged list (learned relays first, then saved, allowlist-filtered), as Go builds the node. Fix: `PenDialed.primary` = first relay of the list the race used.
  - P1 a queued Close(4000) does not win against a stuck writer or the reader. Fix: `redial_on_move` claims the socket (fails when it already ended or is closing for another reason, so an earlier close wins), and a `redial` branch in the lifecycle select gives the writer 250 ms and ends with 4000. Doubling is recorded only when some socket accepted the move.
  - P2 coalescing is delay-only (wake at earliest due + 5 s, never early); probe results and moves are fenced by entry generation; in-flight probes abort on pause or when the last watch goes; the driver exits under the state lock.
  - P2 20-node tests stay at scheduler level (the FFI caps sockets at 16); PQ require, classical fallback, relay loss and more than 4 MiB of traffic are in the harness; loser cleanup is not claimed (on loopback the direct path wins inside its head start, so the relay candidate never starts).
  - P2 account: platform lowercased, raw assertion compacted with Go's HTML escaping, request capped at 4096 bytes like the daemon, label cut on a character boundary.
  - P2 CI: transport-only PRs also run the FFI tests (`PR_TEST_COMPANIONS`); dev-edge `default-features = false`.
- 2026-12-17 Lane 7 (battery) confirmed the failback invariants: one driver per manager alive only while a socket sits on a non-primary relay; one schedule per node; delay-only coalescing +5 s; at most 4 probes in flight; failed probes back off 60 s x 2^(k-1) up to 30 min (Go keeps 60 s); moves spaced >= 2 s + 0-2 s jitter; a pause hook for background quiesce (`set_failback_paused`, Rust-only until the native shell wires it).

- 2026-12-17 Astra 6.3 code review round 1 (FAIL, 1 P1): a successful Close(4000) push did not claim the socket's ending, so an app close, cancel, shutdown or the reader could still finish it with another code. Fix: a first-wins terminal cause on the slot, claimed under its lock by the move and reported by every finish path (unit tests for move-then-finish, finish-then-move, a queued app close and socket id reuse; dropping the override fails them). P2s fixed in the same commit: a ready move does not survive a pause, the probe abort is armed before a batch is claimed, one schedule per node, the account dial gets the admission's bound and any cancel ends the admission, the primary is the first dialable relay, the wrong-code test can no longer match by chance.
- 2026-12-17 Astra 6.3 code review round 2: APPROVE, 0 P0 / 0 P1. Of its P2s, the pause race (a pause just before the abort was armed could leave a schedule probing forever) was fixed before the push: no batch is claimed while paused and a result that arrives paused returns the entry to waiting. The account cancel contract (flag, then notify) is documented.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| (this lane's branch) | L1-C/L1-D lead | harness + failback + dial API | see PR |

## Verification Proofs
Observed on this lane machine, base e75a058c83 plus the lane commits:
- `cargo test -p goat2-mobile-transport -p goat2-client-ffi`: all suites ok (transport lib 47, vectors 7, Rust-to-Go 7, FFI pen_transport 12, pen_go_interop 10, others unchanged).
- `pen_go_interop` 50 runs in a row with `RUST_TEST_THREADS=4` and 16 busy loops (one per core): 50 pass, 0 fail, 124 s; no child or temp root left. Repeated after the review-1 fixes: 50 pass, 0 fail, 123 s.
- Mutation checks (each reverted): 2 good probes -> 1 fails the harness; no failed-probe backoff fails its unit test; early coalescing makes the driver spin (test never finishes); dropping the relay identity fails the harness; no move pacing fails its unit test; no redial wake fails the harness (the move waited 13.6 s for the stuck writer).
- `cargo clippy -p goat2-mobile-transport -p goat2-client-ffi --all-targets -- -D warnings`, `cargo fmt --check`: ok.
- `apps/mobile/modules/goat-pen-rs/scripts/check-apple-deps.sh`: ok on aarch64-apple-ios, -ios-sim, -darwin.
- `cargo metadata ... | scripts/check-layers.py`: 0 violations. `node scripts/check-discipline.ts e75a058c83 HEAD`: 0 findings. `pnpm check:ratchets`: pass. `git diff --check`: clean.
- `scripts/ci-select-rust-crates.test.py` (Python 3.12): 27 tests ok.
- NOT RUN: iOS/Android device or simulator (no app code changed); Windows (the harness is unix-only, the daemon's control socket is AF_UNIX); CI.

## Open Gaps
0. Review-2 P2 follow-ups: when a later socket of a node names a different primary than the schedule's, the schedule keeps the first one (reconcile primaries); account cancellation needs the caller to notify after setting the flag (a single waking token would remove that contract).
1. The native shell does not call `set_failback_paused` yet (L1-B1/L1-E own the shell); until then failback timers keep running while sockets live in the background, as Go's do.
2. Account admission against a real signed-in daemon and its UniFFI exposure: L2-A.
