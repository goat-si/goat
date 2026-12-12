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
| Host | A heartbeat every 5 min (12 wakeups an hour, also while idle), plus an observation at start and at graceful stop. The log is saved to `<data dir>/fleet/availability.json` (atomic replace) on every observation. At start the step since the saved `lastMs` is the restart gap: at most one heartbeat late, so it errs towards an off period (never a false `always_on`). An unreadable file starts a fresh log (`learning`). The fleet snapshot and the `host.status` fallback fill `sample.availability`; peers receive it with the sample, and `host.status` names it under `capacity.availability`. |
| UI | Settings > Machines detail shows "Always on", "Sleeps" or "Learning" as a badge beside the route badge, with what it means on hover (9 locales), the route badge's style. A host before it shows nothing. |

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
| `goat/bec4a7ab` | P15-9 lane | units 1-2 | baseline `e4d2a513d27` (2026-12-13); tip in the PR |

## Build notes (2026-12-13)
- Host-core budget (`host-core-src-lines`, PART_HOT): nothing new lives in `goat2-host-core`. The availability
  log, its file and its heartbeat thread are in `crates/goat2-fleet/src/availability.rs` (`start`, `stop`,
  `class` by data dir; a stop wakes the heartbeat thread at once); the host calls them at start, stop and in the
  fleet snapshot. The dialer's path-aware and direct-only opens are `PenLinks::open_peer_stream`,
  `open_peer_stream_direct` and `peer_direct_path_hint` (`pen_links/peer_streams.rs`); `PenPeerDialer` in
  `framing.rs` only forwards (host-core net -5 lines).
- `EnabledPeerTransport` moved to `pen_links/enabled_transport.rs` and now fences `open_with_path` and
  `open_direct` as it fenced `open` (before, a resolved peer's transport answered no path and no direct open).
- The availability badge replaced a fifth metric card: at the Settings width it wrapped to a lone full-width row.

## C-Gate (2026-12-13)
- R1 on `053b9f955d1`: claude-opus-5-5 xhigh PASS (3 P2, 7 P3); grok-4.7 xhigh BLOCK, one P1: after the move, lines
  the relayed stream delivered while the candidate caught up could arrive once more, live, on the new stream (only
  the buffer was filtered). Fixed: the move keeps `seen_floor` (epoch, last delivered seq) and drops those lines on
  the new stream until the epoch changes; the relay-outage test now lets the relay deliver a line and text during the
  move before it goes silent, and the viewer model fails on any line seen twice.
- P2 fixed: a machine reads its class observed at read time (a laptop that just woke reads `sleeps` at once); the
  heartbeat never recreates a removed data dir; unit tests for every `SessionBinding` refusal; a contract test for
  `HostSample.availability` (absent, known, unknown, null refused).
- P3 fixed: backoff resets on adoption; only resyncs sent after a candidate opens are repeated; the badge looks its
  value up in a `Map`; a new direct connection starts a new hint epoch. Left: compacted `host.status` tiers omit
  `capacity.availability` (agents see it in the full tier).
- R2 on `7c0c78ba210`: claude-opus-5-5 xhigh PASS, grok-4.7 xhigh PASS (round 1 P1 resolved, no new P0/P1). Their
  P2/P3 notes, fixed in `265fb8519af`:
  - The relay-outage test pins the overlap instead of leaving it to scheduling: B's direct link holds what B sends
    from the candidate's subscription on, and the overlap line is written after the candidate's replay read the
    store, so the candidate gets it live after its catch-up while the relay delivered it first. RED with the floor
    disabled (below).
  - Backoff is settled when the view is back on a relay: a promoted stream that held 60 s starts the next move at
    once, one that ended sooner counts as a failed move, so a direct stream that keeps dying backs off instead of
    cycling (`Backoff`, injected clock, unit test). This replaces "backoff resets on adoption".
  - The swap sends the replaced stream's last 32 resyncs again, also those sent before the candidate opened (an answer
    still unread on the old socket is asked for again). This replaces "only resyncs sent after a candidate opens".
  - `fleet/` is made with `create_dir`, which fails when the data dir is gone, so a heartbeat racing a removal cannot
    recreate it.
  - Kept as known: a path reader other than the relay-lost retire can see `direct: false` for one step between the
    clear and the record of a reconnect (the retire shares `reconcile_lock` and cannot).

## Verification Proofs
RED before the fix, on this branch:
- `cargo test -p goat2-host-mesh --lib relay_uplink` before the lock fix:
  `a_direct_commit_between_the_relay_read_and_the_lock_keeps_the_promoted_link` FAILED "the promoted link was retired"
  (3 passed, 1 failed).
- `cargo test -p goat2-host --test remote_thread_promotion` with `remote_thread.rs` at the baseline view (dialer and
  mesh changes present): `a_relayed_view_moves_to_the_direct_path_and_survives_a_relay_outage` FAILED "after the relay
  went silent: nothing more reached the viewer within 15s"; `an_unbound_candidate_is_refused_and_a_later_bound_one_is_adopted`
  FAILED "Unreachable: no candidate was opened" (0 passed, 2 failed).
- Same test, pinned overlap, with `seen_floor` disabled for one run: FAILED "line 7 reached the viewer twice"
  (the "During the move" line, once over the relay and once live on the promoted stream).

GREEN and gates, fresh on `e698af42605` (lane commits merged with `origin/goat2` `868bcae59b7`), on a macOS lane Mac:
- `cargo fmt --all --check`: clean. `cargo clippy -p goat2-contracts -p goat2-fleet -p goat2-host-core
  -p goat2-host-mcp-dispatch -p goat2-host-mesh -p goat2-host-peer -p goat2-host-ws --all-targets -- -D warnings`: exit 0;
  `cargo clippy -p goat2-host --test remote_thread_promotion -- -D warnings`: exit 0.
- `cargo test -p goat2-host --test remote_thread_promotion`: 2 passed (5 runs in a row before the merge, again at the head).
- `cargo test -p goat2-host --test remote_thread_view`: 55 passed.
- `cargo test -p goat2-host-ws --lib`: 415 passed, 1 ignored. `goat2-host-mesh --lib`: 289 passed, 1 ignored.
  `goat2-host-peer`: 60 passed. `goat2-fleet`: 112 passed. `goat2-contracts` (all targets, generated files current): exit 0.
  `goat2-host-core --lib`: 774 passed, 1 ignored (removal tests run apart, below).
  `goat2-host-mcp-dispatch --lib`: 552 passed, 1 failed (below).
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n` (9 languages, 0 missing), `pnpm check:frontend --changed
  origin/goat2`, `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings), `node scripts/check-surface-parity.ts`
  (0 findings): exit 0. Badge unit tests 2 passed; `e2e/machines-availability.spec.ts` Light and Dark 2 passed (captures in the PR).

Failures on this Mac that this branch does not cause:
- Tests run from inside the GOAT app inherit `GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST=0`; with it set,
  `remote_approve_worktree_script_requires_trust_and_the_shown_digest` (remote_thread_view) and
  `unapproved_setup_script_is_rejected_fail_closed_under_strict_explicit_and_initialized_store` (host-core) fail; with it unset
  both pass. The receipts above ran with it unset.
- `goat2-host-core` `worktree::host_tests::removal_tests`: 5 of 40 fail ("made less than an hour ago" after the test aged the
  worktree), also with this branch's two host-core lines taken out and with a clean environment (`env -i`).
- `goat2-host-mcp-dispatch` `force_stop_answers_when_the_engine_never_stops` (from #5674) failed once in the full run at load
  about 85, then passed alone 3 of 3.
- `goat2-host-mesh` `a_short_write_can_be_followed_by_shutdown_at_once` hangs (stopped at 120 s); `pen_dial.rs` and its tests
  are identical to `origin/goat2`.

NOT RUN: a live two-machine relay outage over a real Pen relay and LAN (the host-level test uses an in-process relay pipe that
goes silent); load or flake proofs (this Mac is not a load-proof machine).

Final head: `origin/goat2` `dda50f1b054` merged again (`2e5168806c9`). That base fails `generated_artifacts_are_current` on its
own (a `CommandError` doc change from #5698 was not regenerated), so `e9034911b8b` regenerates it. Fresh on `e9034911b8b`:
`cargo fmt --all --check`; the generated, golden and host_status contract tests (6, 2 and 11 passed); both clippy commands
above (exit 0); `goat2-host-ws --lib` 417 passed, 1 ignored; `goat2-fleet` 112 passed; `remote_thread_promotion` 2 passed and
`remote_thread_view` 55 passed; `pnpm -r typecheck`, `node scripts/check-discipline.ts origin/goat2 HEAD` and
`pnpm check:ratchets`: exit 0.

## Open Gaps
- Compacted `host.status` tiers (Summary, Minimal) omit `capacity.availability`; the full tier and Settings carry it.
- Unit 3 (follow-up PR): `goat2 connect status` reads `meshJoin`; while `pending_approval` with a live
  challenge, the human output prints the approval QR (byte-mode encoder ported from the vendored MIT
  encoder, cross-checked against `packages/shared/src/qrCode.ts` matrices and a decode round trip), the
  six-digit code and the expiry on the terminal only; `--json` carries the state and approval URI but
  never the code.
