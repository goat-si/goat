# 2026-12-08 FLEET-WIRE-2: live heads wired through the host (Plane ①)

Branch `goat2_fleet_wire2_host_live_heads_sqlite`, base `c8001b1a3a` (origin/goat2). Plane ② (the remote card cache)
has its own entry: [2026-12-08-fleet-wire2-remote-card-cache.md](./2026-12-08-fleet-wire2-remote-card-cache.md).

## What changed

- Owning host: `crates/goat2-host-core/src/core/host_background.rs` keeps a `LiveHeadTracker` in the same card task
  as the `WorkCounter`: seeded from the served store cards, updated per card change and removal, rebuilt on a reset,
  a lagged feed and the periodic reconcile (`LiveHeadTracker::reset`, new in `crates/goat2-mesh/src/live_heads.rs`).
  Archived cards never have a head. The store epoch is the start time in ms kept above the last one used, saved in
  `<data dir>/live-heads-epoch` through a synced temporary file and a rename; when it cannot be read or saved the
  host announces no heads (fail closed) rather than an epoch that might go backwards.
- Wire: `PeerHostStatus.liveHeads` (`LiveHeadPoke`, read leniently) on `/mesh/host_status` and the `host_status` mux
  op; capability `live_heads/1`; `/mesh/live_heads` (hello, one `LiveHeadDigest`, close) and `PeerMuxOp::LiveHeads`,
  both behind `PeerCapability::ReadHostStatus` (`crates/goat2-host-peer/src/peer.rs`,
  `crates/goat2-host-ws/src/ws/peer.rs`). An older peer answers the unknown mux op with `ok: false`; the hub only
  pulls from a peer that lists `live_heads/1`.
- Hub: `crates/goat2-host-mesh/src/pen_links/live_heads.rs`. After every recorded status (status monitor, unlinked
  probe, `host.status`), a poke for the same device id goes to `LiveHeadDirectory::observe_poke`; on a new hash one
  pull per machine runs over the pooled mux stream when one is open, else one `/mesh/live_heads` stream through the
  dial gate (no link slot). The digest must name the bound device and the member incarnation must be unchanged.
  A full directory drops machines that are no longer current members (heads or none) and retries once.
- Contract: `FleetLiveHead`, `FleetLiveHeads`, `FleetLiveHeadStatus` and optional `liveHeads` on `FleetMachine` and
  `FleetMachineSummary` (`crates/goat2-contracts/src/machine.rs`, regenerated `packages/contracts-rs`). Same JSON
  as the client's `packages/goat2-client/src/liveHeads.ts` `LiveHead`. Read checks: at most 256 heads, 64 lowercase
  hex `contentHash`, safe u64s. Rows carry heads only while the machine shows online.
- Work links: `DEFAULT_MAX_WORK_LINKS` stays 96 and configurable (`PenLinksConfig::max_work_links`); its doc now
  says heads keep 60-100 busy machines listed with any cap, links only add full cards.

## Decisions

- Pull the whole digest on a hash mismatch (at most 256 heads), never deltas: one code path, and a hub that missed
  any change converges on the next status. Pokes ride the existing 15 s status cadence; no new timer.
- The tracker's node id is filled in when served (the machine id is read after the tracker is seeded); the content
  hash does not cover it.

## Review (Codex gpt-6.1-terra xhigh, round 1 on `aed2102925`): FAIL, 2 P1 + 3 P2

- P1 "restart may skip an out-of-order card": refuted. `crates/goat2-host-core/src/core/card_forward.rs` lines 1-8 make
  one forwarder the only source of `cards_tx`, in cardSeq order across threads, also on its catch-up;
  `crates/goat2-host-ws/src/ws/feeds_status.rs` lines 182-184 say live cards arrive in order. The stale ordering note
  in `crates/goat2-mesh/src/cards.rs` was corrected.
- P1 "a snapshot lacking a member purges its cache": fixed in `crates/goat2-host-mesh/src/pen_links/machines.rs`
  (absence keeps the disk cache; a disabled binding or a forgotten device purges it).
- P2 fixed: bounded cache writer queue with purge-until-snapshot on overflow
  (`crates/goat2-host-mesh/src/remote_card_mirror.rs`); atomic, fail-closed epoch file; directory reclaim by node id.

## Verification

- `cargo test --locked -p goat2-host --test live_heads_fleet`: unlinked worker with a running thread reaches the hub's
  `fleet` and `fleet_summary` frames with 0 card links and 0 pooled mux streams; no second pull while the hash is
  unchanged; a new thread is one more pull; a mux-fetched status pulls over the same stream. 8 of 8 runs passed.
- Library suites, clippy, fmt, ratchets, layers, discipline and contracts-rs typecheck: see the PR description.

NOT RUN: GOAT 1 comparison on the home Mac; post-merge run on another OS; real-Pen E2E (needs `GOAT2_PEN_E2E_BIN`).
## Review round 2 (same reviewer, on `3131b050a3`): FAIL, 1 P1 + 1 P2; fixed in `22c986a35d`

- Closed: the round 1 ordering P1 (the reviewer confirmed the ordered forwarder and that peer subscriptions do not
  coalesce pushes).
- P1: the round 1 bounded queue marked a dropped change only in memory and purged after the batch, so a later delta
  could commit a cursor past the lost one. Now the enqueue side blocks the machine under the same lock as the
  `try_send`: no later delta is queued until a snapshot is, and the disk keeps the cursor behind the lost change
  (test `after_a_dropped_change_no_later_delta_moves_the_disk_cursor_until_a_snapshot`, which fails on the round 1
  code).
- P2: detach and purge no longer wait on a full queue under the hub's locks: a lifecycle lane drained before every
  queued message, with a per-machine purge count so a change queued before a purge cannot write the machine back
  (test `a_purge_never_waits_and_a_change_queued_before_it_does_not_write_the_machine_back`).
- Two review rounds is the limit (AGENTS.md "Review rules"); these fixes are verified by the regressions above.
