# Wave 2 Batch 2 (R2-2C): Remote Inbox Continuity, Fleet Attach/Refill Stability & Probe-Storm Bounds

- **Date:** 2026-12-29
- **Base:** `origin/goat2` (`09b7e177170`, post-Train #6)
- **Scope:** Exclusive 11-file slice across `crates/goat2-mesh`, `crates/goat2-host-mesh`, `crates/goat2-host-ws`, `crates/goat2-host-engines` (`crates/goat2-host-core/src`: `+0L`).

## Problem & Root Causes

1. **[P0 #3] Remote Inbox vanishes on unlinked, detached, and refilling links**
   - `RemoteCards::detach` cleared `reachable = false` and `inbox_snapshot()` skipped `!entry.reachable`, dropping all `needs_you` items on policy detach (LRU cap, Summary demotion, idle eviction, relay rotation) and on restart cache hydration (`hydrate_detached`).
   - Unlinked peers (Plane ① live heads only) had no `RemoteCards` entry, so their `NeedsYou` threads never appeared in `inbox_snapshot()` or `SubscribeInbox`.
   - `run_link_with_retry` (`crates/goat2-mesh/src/link.rs`) unconditionally called `feed.set_reachable(false)` on planned `ReplayReason::Refill | ReplayReason::Opened`, flashing remote inbox items away on every cap refill or opened-thread replay.

2. **[P1 #8] `fleet_machines` flashes `Online -> Offline` on attach/refill; `live_heads` drops pokes & dead mux**
   - `fleet_rows.rs::fleet_machines` mapped any `has_link && !m.connected` to `MachineState::Offline` even when `m.info.online && !m.host_unreachable`, causing an immediate `Online -> Offline` flash on link attach.
   - `PenCardConn::drop` always called `on_link_disconnected` (`connected = false`, `host_unreachable = true`) even during a planned refill replay.
   - `live_heads.rs::observe_live_heads` used a `HashSet` (`pulling`), silently dropping newer `LiveHeadPoke`s arriving while an earlier pull was in flight (and risking leaks on task abort).
   - `live_heads.rs::pull_live_heads` failed immediately on a broken/timed-out pooled `MuxPeerConn` without evicting it from `mux_pool` or falling back to one-shot `/mesh/live_heads`.

3. **[P1 #9] Probe and refresh storms**
   - `auto_refresh.rs` retried permanently failing/unauthenticated providers every 15 m and provisional `Ready` catalogs every 5 m indefinitely.
   - `tasks.rs::unlinked_probe_loop` triggered full-mesh sweeps on observer departures and back-to-back `clear_all()` storms on multi-subscription bursts, without resetting `sweep_at`; unbound `member()` dialed `online: false` Pen members in a backoff loop.
   - `probe_wait.rs` had zero jitter across synchronized dead-peer waves.
   - `relay_uplink.rs::retire_links_on_lost_relays` detached and re-attached links on flapping relays with no per-node cooldown, resetting link backoff to 0..250 ms.
   - `link.rs::pump` probed direct/primary-relay upgrades every 60 s indefinitely even on permanently relayed peers.

## Changes

- **`crates/goat2-mesh/src/remote.rs`**: Added `Entry.inbox_retained` (preserving inbox across policy detach, hydration, and reattach while honoring `B-F08` on explicit `set_reachable(false)`), `set_unlinked_inbox` / `clear_unlinked_inbox` for Plane ① live-head `NeedsYou` items (including freshly attached unsynced fallback, detached reconciliation, and unreachable-then-detached recovery).
- **`crates/goat2-mesh/src/link.rs`**: Kept `feed` reachable and `Connected` status across planned `ReplayReason::Refill | ReplayReason::Opened`, added default `CardConn::mark_replacing` and `CardSource::on_open_failed(&error, was_replacing)` hooks, and added exponential backoff (`1x, 1x, 2x, 4x, 8x` up to 10 m) for repeated failed upgrade attempts.
- **`crates/goat2-host-ws/src/ws/feeds_inbox.rs`**: Added end-to-end `inbox_with_remote` regression coverage across unlinked, detached, reattaching, and cleared peers.
- **`crates/goat2-host-mesh/src/pen_links/{fleet_rows.rs,card_source.rs,link_events.rs}`**: Preserved `MachineState::Online` during initial attach (`m.info.online && !m.host_unreachable`), wired `PenCardConn::mark_replacing` + `PenCardSource::on_open_failed` -> `on_replacing_open_failed` for planned refills, and cleared unlinked/detached inbox on unreachable/disconnect transitions.
- **`crates/goat2-host-mesh/src/pen_links/live_heads.rs`**: Replaced `pulling` set with `in_flight` map + `InFlightGuard` to coalesce and drain mid-pull pokes (bounded loop), bounded pooled mux pulls by `HOST_STATUS_RPC_TIMEOUT` with `Arc::ptr_eq` eviction and `/mesh/live_heads` fallback, and synced `NeedsYou` heads into `RemoteCards::set_unlinked_inbox` (guarded by `m.info.online && !m.host_unreachable`).
- **`crates/goat2-host-mesh/src/pen_links/{tasks.rs,probe_wait.rs,relay_uplink.rs}`**: Added `clear_offline_inboxes` on Pen offline `state_rx` updates, suppressed sweeps on observer departure, coalesced observer-arrival bursts with cooldown and `sweep_at` reset, stopped unbound `member()` from dialing `online: false` peers, added bounded `[85%, 100%]` probe jitter, and added per-node exponential cooldown (10 s..60 s) for flapping relay retires.
- **`crates/goat2-host-engines/src/providers/auto_refresh.rs`**: Strictly bounded `ErrorRecovery` to 4 attempts (1 m, 2 m, 5 m, 15 m -> `None` until `BinaryDrift` or `Ready`) and graduated exhausted provisional `Ready` catalogs out of the 5 m loop to 60 m `SteadyTtl`.

## Verification (RED -> GREEN) & C-Gate

- Every fix was verified RED -> GREEN before final gates.
- Targeted test suites (exact final code):
  - `cargo test -p goat2-mesh --lib`: **234 passed, 0 failed**
  - `cargo test -p goat2-host-mesh --lib`: **525 passed, 0 failed, 1 ignored**
  - `cargo test -p goat2-host-engines --lib auto_refresh`: **7 passed, 0 failed**
  - `cargo test -p goat2-host-ws --lib -- feeds_inbox subscribe_inbox`: **6 passed, 0 failed**
- Static & lint gates:
  - `cargo clippy -p goat2-mesh -p goat2-host-mesh -p goat2-host-ws -p goat2-host-engines --all-targets -- -D warnings`: **PASS**
  - `cargo fmt --check`: **PASS**
  - `pnpm check:parity`: **PASS** (0 findings)
  - `pnpm check:ratchets`: **PASS**
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: run on committed `HEAD`.
- Independent Code C-Gate Review (`gemini-4-neon`, `thought_level: high`, `full-access`):
  - Round 1: FAIL (2 P1 findings in Fix #1: detached/Pen-offline B-F08 cleanup & recovery, and freshly attached unlinked peer masking Plane ① items before first sync).
  - Round 2 (continued): **PASS (0 P0, 0 P1 findings)** after fixing all R1 P1s and P2s strictly within the 11 exclusive-scope files.
- `NOT RUN:` full `cargo test --workspace` (scoped 4-crate targeted suites + clippy/fmt/parity/ratchets/discipline ran fresh on head).
