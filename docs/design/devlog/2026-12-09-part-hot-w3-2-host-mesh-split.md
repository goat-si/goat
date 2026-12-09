# PART_HOT W3-2: the control_plane/handle.rs and pen_links.rs splits in goat2-host-mesh

## Goal

The two largest production Rust files over 1,000 lines in `crates/goat2-host-mesh/src` are cut into private topic
modules with zero behavior change: every public item keeps its path, tracing targets stay the same, and every file ends
at or under 1,000 lines. `phones*` and `account*` files are left to PR #4971.

## Baseline & Audit Evidence

- Baseline goat2 `2ded46dda8` (2026-12-09). Files over 1,000 lines in the crate: `pen_links_tests.rs` 4,061 (test
  file, outside the production ratchet), `phones_tests.rs` 1,706 (excluded), `control_plane/handle.rs` 1,674,
  `phones.rs` 1,544 (excluded), `pen_links.rs` 1,312, `control_plane/tests.rs` 1,145 (test file).
- `control_plane/handle.rs`: configuration types and env constants (lines 32-444), `ControlPlaneError`,
  `RuntimeState`, `ControlPlaneHandle` and one inherent impl whose `start_inner` alone is about 400 lines.
- `pen_links.rs` already had 14 child modules using `use super::*;`. Two private clusters were still inline:
  interest folding (`InterestState`, `interest_rank`, `PRIORITY_*`, `status_busy`) and the mux connection
  (`MuxReply`, `PendingMuxMap`, `fail_all_pending`, `PendingMuxGuard`, `MuxPeerConn`, `MuxPoolState`,
  `MuxFetchOutcome`). Slice 9 kept them in the parent to stay under 5,000 lines; they now move to finish under 1,000.
- Terra (gpt-6.1-terra xhigh) A/C review of the first commit: no P0/P1. One P2 (moved `tracing::` calls changed their
  default target) was fixed before the push.

## Decisions

- `control_plane/handle/config.rs`: the env constants, `ControlTransportMode`, `resolve_control_timings`,
  `timings_preset`, `ClusterPeerConfig`, `ControlPlaneMode` and `ControlPlaneConfig`, re-exported by name from
  `handle.rs`, so `crate::control_plane::handle::*` and the `control_plane` re-exports are unchanged.
- `control_plane/handle/start.rs`: `impl ControlPlaneHandle { pub(super) async fn start_inner }`. It reads
  `RuntimeState` and private fields and methods of the parent, which a child module may do, so nothing else widens.
- `pen_links/interest.rs` and `pen_links/mux_conn.rs`: moved private items, their fields and inherent methods become
  `pub(super)` (visible inside `pen_links` only, as before); the parent glob-imports both privately like `tasks`.
- Moved `tracing::` calls get `target: "goat2_host_mesh::control_plane::handle"` or
  `target: "goat2_host_mesh::pen_links"`, the targets they had, so `GOAT2_LOG` filtering is unchanged.
- No test module moved, so test paths and names are unchanged. `rust-file-lines-over-1000` goes down by 2 under its
  ceiling; `scripts/ratchets.json` is not edited.

| File | Lines before | Lines after |
|---|---|---|
| `control_plane/handle.rs` | 1,674 | 873 |
| `control_plane/handle/config.rs` | new | 416 |
| `control_plane/handle/start.rs` | new | 403 |
| `pen_links.rs` | 1,312 | 906 |
| `pen_links/interest.rs` | new | 180 |
| `pen_links/mux_conn.rs` | new | 240 |

## Verification

See the PR body for the run on the pushed head.

NOT RUN: post-merge run on macOS/Windows (pure Rust module move, no platform code touched); full CI (`scripts/ci-full.sh`), batched by the coordinator.
