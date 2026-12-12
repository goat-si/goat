# P15-9: relayed remote-thread sessions follow a direct promotion; alwaysOn 3-day classification; remote host QR approval

## Goal
Three user-visible outcomes:

1. **A remote thread a person is watching survives a relay outage once a direct path exists.** When the
   viewer's host reaches another machine through a Pen relay and that machine's card link moves onto a
   LAN or Tailscale path, the open thread view moves onto that direct path as well, without a gap, a
   duplicated line or an error. After the move, a relay that dies (closed or silently blackholed) does not
   touch the view.
2. **Every machine says whether it stays on.** Each host classifies its own last 72 hours as
   `always_on` (observed for 72 hours with no off period of 20 minutes or more), `sleeps` (an off period
   of 20 minutes or more inside the last 72 hours, for example a laptop that slept overnight) or
   `learning` (less than 72 hours observed). The class rides on the machine's host sample, so Settings >
   Machines shows it for this and every remote machine, and agents reading `host.status` see it when they
   place long work.
3. **A headless remote host can be approved from the phone** (follow-up PR, see Decisions): a machine
   reached over SSH that signed in with `goat2 connect login` and waits for approval prints the #5402
   approval QR and its six-digit code in its terminal.

## Baseline & Audit Evidence
Baseline `origin/goat2` `e4d2a513d27` (2026-12-13), contains #5582 (sharded opt-in CI).

Observed by reading code at baseline:
- Card links already move relay -> direct make-before-break (PERF-P1-08):
  `crates/goat2-mesh/src/link.rs` `pump` tries `CardSource::open_direct` every 60 s while the
  connection is relayed; `crates/goat2-host-mesh/src/pen_links/card_source.rs` checks the candidate's
  path line (direct) and hello (expected device), and `commit_upgrade` records the direct path and
  retires the pooled `/mesh/mux` stream. A relay that loses its uplink retires the links whose recorded
  path is that relay (`pen_links/relay_uplink.rs`).
- `retire_links_on_lost_relays` reads which links run on a lost relay **before** it takes
  `reconcile_lock` (`relay_uplink.rs:21`, lock at `:39`), while `commit_upgrade`
  (`card_source.rs:278`) connects the direct candidate and records its path under that lock. A commit
  that lands between the read and the lock gets its promoted link retired (A-Gate R1).
- `on_link_connected` (`link_events.rs:6`) clears the path under the lock and `commit_upgrade` records
  the direct path in a second critical section (`on_link_path`), so a committed link has an unknown path
  for a moment.
- Remote thread views do **not** follow the promotion. `crates/goat2-host-ws/src/ws/remote_thread.rs`
  `forward` opens one `/mesh/thread` stream through `PeerDialer::open_rpc_stream`
  (`crates/goat2-host-peer/src/rpc.rs`, production `PenPeerDialer` in
  `crates/goat2-host-core/src/mcp/remote_dispatch/framing.rs`), which neither reports the stream's path
  nor offers a direct-only open. A view opened over a relay stays on it until the stream ends; with a
  blackholed relay that is the Pen client watchdog (2 x 30 s, `pen/internal/relay/socket.go`
  `startWatchdog`) or the 75 s stream deadline in `relay`, during which the person sees no new line.
  It then redials and resumes (`REDIAL_BACKOFF`, `Resume`).
- A resumed subscription repeats `item_started` for running items and sends an offset-0 text snapshot
  (`crates/goat2-host-ws/src/ws/tests.rs` `running_items_are_sent_again_on_resume_but_not_completed_ones`);
  clients reconcile that by item id and offset (`packages/goat2-client/src/threadSync.ts` `appendStream`:
  a replayed offset-0 prefix is "same" and never truncates; `mergeLines` dedupes by seq).
- No machine availability class exists: `HostSample` (`crates/goat2-contracts/src/machine.rs`, custom
  `Raw` deserializer) has pressure, admission and disk; `goat2_fleet::host_sample` is filled on demand by
  `crates/goat2-host-core/src/core/commands/ws_host_reads.rs` and
  `crates/goat2-host-mcp-dispatch/src/mcp/host_status.rs`; peers receive it through
  `goat2-host-ports` `build_peer_host_status_with_telemetry` (the fleet snapshot's own row). The memory
  sampler parks at 0 Hz while idle, so no existing timer observes an idle host.
- #5402 gives a fresh computer a 90 s approval QR (`apps/web/src/auth/AccountMeshJoinPanel.tsx`,
  `packages/shared/src/qrApproval.ts` `buildMeshJoinQrUri`) from Pen's `meshJoin` state; the CLI
  (`crates/goat2-host-cli/src/connect/`) reads no `meshJoin` field and prints no QR.

## Plan

Class C4 overall (mesh session transport, public contract field); unit 1 and unit 2 are each C3.

### Unit 1: session promotion (goat2-host-peer, goat2-host-mesh, goat2-host-core, goat2-host-ws)
| Layer | Change |
|---|---|
| Trait | `PeerDialer` gains three default methods (no existing implementor changes): `open_rpc_stream_with_path` (the stream plus its Pen `PathWatch`; default: no path), `open_rpc_stream_direct` (a stream over a direct path only, with its path; default: none) and `direct_path_hint` (a `watch::Receiver<DirectPathHint {epoch, direct}>` for a machine; default: none). |
| Mesh | `retire_links_on_lost_relays` picks its links under `reconcile_lock`. `on_link_connected` takes the session's path when it is already known, so `commit_upgrade` connects and records the direct path in one critical section. `PenLinks` keeps one hint sender per Pen node (a leaf lock taken last), published only from generation-checked link events under `reconcile_lock` (connect, path line, disconnect, relay-lost retire, member removal); `epoch` grows each time the current card connection is recorded direct. A watcher is created under the same lock with the current state. The hint authorizes nothing. |
| Dialer | `PenPeerDialer` implements the three methods with `PeerTransport::open_with_path` / `open_direct` and `PenLinks::direct_path_hint`. |
| View | `peer_open::CapableStream` carries its path (warm spares included). In `remote_thread::relay`, a subscription whose own path is confirmed relay and which has caught up watches the hint; for a `direct` epoch it has not tried it opens a candidate with `open_rpc_stream_direct` beside the running stream. |
| Barrier | The candidate must have a confirmed direct path, the same Pen node id as the running stream and as the dialer's current binding of the device, a hello for the same device, the same mesh protocol version, a capability set that includes the running stream's, and the thread-view capability. It then gets the zstd opt-in it advertises and the subscription resumed at the current `Resume` cursor, while the old stream keeps relaying. Its frames are buffered (at most 512 frames, 8 MiB, 10 s) until its `thread_caught_up` for this subscription; a foreign or invalid frame, an error, a `thread_reset`, overflow or timeout drops the candidate and the old stream runs on. A dropped or failed candidate is tried again with bounded backoff (2, 5, 15, 30, 60 s, then every 60 s) while the hint stays `direct`; a new epoch restarts the backoff, `direct: false` stops it. |
| Swap | Adopted only when the candidate's caught-up epoch equals both the epoch it was resumed at and the old stream's current cursor epoch (an old stream that reset or caught up in another epoch meanwhile discards the candidate, which is retried). Then: binding rechecked, old stream dropped, socket/hello/compression/path replaced in place (resync channel, deadline and child-machine state kept), buffered frames forwarded through the normal per-frame path with a line filter: lines whose seq is at or below the last forwarded seq of that epoch are dropped (a batch is filtered, an empty one dropped). Resync requests are held while a candidate is pending; the item ids resynced on the old stream recently (last 32) are sent again on the new one. An unanswered child-machines ask is asked again. A promoted stream that later fails is a dropped stream with `answered = true`: the existing redial applies. |

### Unit 2: alwaysOn classification (goat2-fleet, goat2-contracts, goat2-host-core, goat2-host-mcp-dispatch, apps/web)
| Layer | Change |
|---|---|
| Core | `goat2-fleet/src/availability.rs`: `AwakeLog {sinceMs, lastMs, lastOffEndMs?, lastOffMs?}`, pure, every method takes `now_ms`. An off period is a wall-clock step of 20 min or more since the last observation (sleep, host stopped, or a forward clock correction, counted conservatively: a machine whose clock was set forward by 20 minutes or more reads `sleeps` for 72 h; known limitation, never a false `always_on`). A step backwards is never an off period. Only the latest off period matters, so nothing is capped away. `classify`: `sleeps` while the latest off period ended within 72 h (or in the future after a clock step back), else `always_on` when `now - since >= 72 h`, else `learning`. |
| Contract | `HostAvailability` open enum (`always_on`, `sleeps`, `learning`); `HostSample.availability` optional in the struct and in its `Raw` deserializer (older hosts omit it); schemas, TS and fixtures regenerated. |
| Host | A host-owned heartbeat every 5 min (one timer, also while idle: 12 wakeups an hour, below the Pen supervisor's idle probe), plus an observation at start and at graceful stop. The log is saved to `<data dir>/fleet/availability.json` (atomic replace) on every observation. At start the step since the saved `lastMs` is the restart gap: at most one heartbeat late, so it errs towards an off period (never a false `always_on`). An unreadable file starts a fresh log (`learning`). The fleet snapshot and the `host.status` fallback fill `sample.availability`; peers receive it with the sample. |
| UI | Settings > Machines detail shows "Always on", "Sleeps" or "Learning (3 days)" next to the metric cards for every machine with a sample (9 locales), existing card style. |

## Acceptance criteria and proving commands
- AC1 (RED->GREEN): with the owner streaming a running item and appending lines, a relayed view moves to the
  direct path once the machine's hint says direct; then the relay is blackholed (no bytes, never closed)
  and the next owner line and text arrive; no error; no line seq twice; the client-visible text of the
  running item (offset rules of `appendStream`) equals the owner's. `cargo test -p goat2-host --test
  remote_thread_promotion`; RED recorded with the trait methods and dialer present but no view change.
- AC2 (fail closed): candidates with another Pen node, another device, another protocol version, fewer
  capabilities, an unknown or relay path, a binding that moved, or no caught-up before the barrier are not
  adopted; the relayed view keeps delivering every line once. Same test file.
- AC3: `cargo test -p goat2-host-mesh --lib direct_path`: a commit records connect and direct path in one
  step and bumps the hint epoch; a relay-lost retire after the commit leaves the promoted link connected
  (same generations); a retire before the commit makes the commit fail (old generation); a path line from
  an older connection publishes nothing; a watcher created after a commit starts at `direct`.
- AC4: `cargo test -p goat2-fleet availability`: learning, always_on at 72 h, overnight sleep, restart gap,
  clock step back, forward correction, expiry after 72 h, future timestamps, corrupt file.
- AC5: `cargo test -p goat2-contracts` (round trip, older-peer read, forward-compatible unknown value).
- AC6: host wiring with a scratch data dir and an injected clock: heartbeat, restart gap and graceful stop
  reach `sample.availability`. `cargo test -p goat2-host-core availability`.
- AC7: Settings > Machines shows the class; targeted `@goat2/web` tests, `pnpm check:i18n`, Light/Dark
  screenshots through `scripts/pr-evidence-upload.sh`.
- Gates: `cargo fmt --check`, `cargo clippy` on touched crates with `-D warnings`, `pnpm -r typecheck`,
  `pnpm check:ratchets`, `node scripts/check-discipline.ts`, `node scripts/check-surface-parity.ts`.

## Decisions
- 2026-12-13 (lane): this is **not RFC 9449 DPoP**. GOAT 2 peer streams carry no bearer token. Possession of
  the member's key is proven by the Pen Noise IK handshake to its pinned static key on every path, relayed
  or direct; session continuity is what this lane adds: the barrier and swap checks above, the dialer's
  current binding, and the owner's store epoch (a different epoch resets the view as a redial does). No JWT
  layer is added on top of an authenticated, encrypted stream.
- 2026-12-13 (lane): promotion is pull-only and make-before-break; a promoted view never moves back to a
  relay by itself. When the direct stream later dies, the existing redial picks any live path.
- 2026-12-13 (lane): panel streams (git status, remote settings) keep today's redial-on-loss; they can adopt
  the same helper later.
- 2026-12-13 (lane): availability is classified by the machine about itself (it knows when it slept or
  stopped); a viewer never infers it from its own link history, which would count the viewer's own sleep.
- 2026-12-13 (A-Gate R1, terra xhigh, BLOCK 4 P1 / 3 P2): P1 live-delta continuity -> barrier on the
  candidate's catch-up, line filter, resume contract named and tested (AC1); P1 on-demand classifier -> host
  heartbeat, conservative restart and clock rules, latest-off-period state (unit 2); P1 retire/commit race
  -> retire picks links under the lock, commit records connect and path together (AC3); P1 binding fence ->
  current-binding recheck at swap, confirmed direct path, store-epoch reset (AC2). P2s: resync/children
  carried over, hint published only from generation-checked events, `Raw` deserializer updated. Unit 3 moves
  to a follow-up PR: it needs a QR encoder port with decoding tests and a terminal-only disclosure rule for
  the six-digit code, and shares no code with units 1-2.
- 2026-12-13 (A-Gate R2, terra xhigh, BLOCK 2 P1 / 1 P2; last round under the two-round rule, fixed here and
  checked at the C-Gate): P1 a failed candidate never retried within one epoch -> bounded backoff while the
  hint stays direct (Barrier row, test: first candidate fails, second adopted without a new epoch); P1 swap
  without comparing the old stream's current epoch -> three-way epoch check at the swap (Swap row, pure
  decision function with its own unit test). P2 forward clock correction reads as `sleeps`: documented as
  a conservative limitation (Core row). R1's retire race, heartbeat, binding fence and DPoP wording were
  confirmed resolved.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/bec4a7ab` | P15-9 lane | units 1-2 | baseline `e4d2a513d27` (2026-12-13) |

## Verification Proofs
NOT RUN: everything (plan only).

## Open Gaps
- Units 1-2 to build.
- Unit 3 (follow-up PR): `goat2 connect status` reads `meshJoin`; while `pending_approval` with a live
  challenge, the human output prints the approval QR (byte-mode encoder ported from the vendored MIT
  encoder, cross-checked against `packages/shared/src/qrCode.ts` matrices and a decode round trip), the
  six-digit code and the expiry on the terminal only; `--json` carries the state and approval URI but
  never the code.
