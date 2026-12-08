# PART_HOT W3 R11: the ws/peer.rs split

## Goal

`crates/goat2-host-ws/src/ws/peer.rs` (3,674 lines) becomes the folder `ws/peer/`: a parent under 300 lines
and production topic modules under 800 lines each, with no change in what the code does, the same public
API and the same test names. `rust-file-lines-over-1000` drops by one; `scripts/ratchets.json` is not edited
(parallel split lanes R6-R10 land around the same time).

## Baseline & Audit Evidence

- Baseline goat2 `8051f3b8a5` (2026-12-08).
- Observed: `peer.rs` was 3,295 lines of production code, an inline `mod peer_terminal_gate_tests` (lines
  3296-3671) and `#[path = "peer_rpc_security_tests.rs"] mod peer_rpc_security_tests`.
- Observed: `panel_stream_connection` (lines 1010-1948) was one 939-line function, too large for a module
  near the 750-line target, so two mechanical extractions were made (below).
- Observed: no item in `peer.rs` was `pub(crate)`/`pub(super)`; other modules use only its `pub` items and
  the `goat2_host_peer` re-exports, which stay at `ws::peer::<item>`.
- Observed: no ratchet or allowlist script (`scripts/lib/ratchet-source.ts`, `os-side-effects.ts`) names
  `ws/peer.rs` by path.

## Decisions (as built)

| New file | Baseline lines | Content | Lines |
| --- | --- | --- | --- |
| `ws/peer/mod.rs` | 1-204, 498-540 | docs, imports, re-exports, `hello_for_host`, `accept_delivery`, listener, `PeerApp`, `peer_router`, `upgrade_memory`, `serve_peers`, `upgrade`, the four `*_allowed` gates | 268 |
| `ws/peer/feeds.rs` | 206-497, 3138-3294 | `/mesh/host_status`, `/mesh/live_heads`, `/mesh/usage`, `/mesh/search` | 454 |
| `ws/peer/panel.rs` | 542-1008 | panel upgrade, terminal input gate and worker, `write_panel_frame`, settings frame handler, plus the extracted guards and git action | 689 |
| `ws/peer/panel_stream.rs` | 1010-1948 | `panel_stream_connection` | 760 |
| `ws/peer/thread.rs` | 1950-2274 | child machine asks, `/mesh/thread`, `/mesh/cards` | 331 |
| `ws/peer/rpc.rs` | 2276-2761 | `/mesh/rpc` and its bad-frame diagnostics | 493 |
| `ws/peer/mux.rs` | 2763-3136 | `/mesh/remote_update`, `/mesh/mux` | 378 |
| `ws/peer/peer_terminal_gate_tests.rs` | test module | that inline test module body, whole | 371 |
| `ws/peer/peer_rpc_security_tests.rs` | test file | moved from `ws/` (git rename), header path updated | 342 |

- Cuts fall between whole top-level items with their docs and attributes; the split was made by a script
  (line ranges above, then `cargo fmt`). Each topic file starts with `use super::*;`; `mod.rs` declares it
  and does `use <x>::*;`. Moved `super::` paths became `crate::ws::`.
- Moved private items, and the private fields and inherent methods used across files, became `pub(super)`
  (visible in `ws::peer` and its children only).
- Extraction 1: `StreamOpenGuard` and `PeerLiveControlGuard`, defined inside `panel_stream_connection`,
  moved unchanged to module level in `panel.rs`.
- Extraction 2: the `ClientFrame::GitRunAction` match arm (about 145 lines) became
  `handle_peer_git_run_action(frame, &PanelPeer, &Tx, ...) -> PanelFlow`. The arm body has no inner loop;
  each `continue` became `return PanelFlow::Continue` and the one `break` `return PanelFlow::Break`, which
  the arm maps back to `break`. Other edits: references passed without `&`, `device_id.clone()` on a
  `&str` became `.to_owned()`. Drop order of `BusyReset` is unchanged (dropped on return or moved into
  the spawned task as before).
- The 23 moved `tracing::` calls got `target: "goat2_host_ws::ws::peer"`, the target they logged under, so
  `GOAT2_LOG` filtering is unchanged; their module path, file and line metadata follow the new files.
- The moved `#[allow(clippy::too_many_arguments)]` got a `// discipline-allow: suppression-reason` line.
- The test modules keep their names (`peer_terminal_gate_tests`, `peer_rpc_security_tests`), so every test
  path is unchanged.
- Docs: `docs/structure/41_host_crates.md` and `00_map.md` point at `ws/peer/`.

## Verification Proofs

See the lane report for the final head; all observed on this branch on Linux:

- `cargo test -p goat2-host-ws -- --list` -> 269 tests before (baseline tree) and 269 after; sorted name
  lists identical (`diff` empty).
- `cargo test -p goat2-host-ws` -> 269 passed, 0 failed.
- `cargo clippy -p goat2-host-ws -p goat2-host --all-targets -- -D warnings` -> clean.
- `cargo fmt --check` -> ok.
- `pnpm run check:ratchets` -> pass, `rust-file-lines-over-1000` 243/244 (was 244).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- A line multiset of old `peer.rs` against all new files, after removing the `pub(super)` and
  `crate::ws::` edits, differs only in rustfmt reflow, the git action extraction and the module lines.

NOT RUN: `cargo test --workspace` and full CI lanes (the change is confined to `goat2-host-ws`; clippy on
`goat2-host` covers its reverse dependent's compilation).
NOT RUN: macOS and Windows builds (the split has no platform-specific code).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_r11_split_host_ws_peer` | R11 | this slice | pushed for the coordinator (2026-12-08) |
