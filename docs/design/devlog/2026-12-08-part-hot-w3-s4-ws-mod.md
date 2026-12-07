# PART_HOT W3 slice 4: the ws/mod.rs split

## Goal

`crates/goat2-host-ws/src/ws/mod.rs` (17,071 lines, the third largest Rust file) becomes a parent under
5,000 lines plus production topic modules under 950 lines each, with no change in what the code does,
the same public API and the same test names. `rust-file-lines-over-5000` drops by one.

## Baseline & Audit Evidence

- Baseline `32706a14482` (goat2, 2026-12-08); rebased onto `e59d4a9221` (after #4362, the slice 3
  `cua/engine.rs` split, which set `rust-file-lines-over-5000` to 19). `ws/mod.rs` is unchanged between them.
- Observed: `ws/mod.rs` is 7,544 lines of production code (lines 1-7544), the inline `mod tests`
  (about 9,400 lines, with four `include!`d test files) and `mod storage_cleanup_feed_tests` (about 100).
- Observed: `connection` (lines 1808-2965) is one 1,158-line function and `impl LiveViewControlQueue`
  (676-1080) one 405-line impl; neither is cut, so `connection` stays in the parent.
- Observed: goat2-host re-exports the module with `pub use goat2_host_ws::ws::*;`
  (`crates/goat2-host/src/ws.rs:9`), so every `pub` item must stay nameable at `ws::<item>`.
- Observed: the moved production code has no `super::`/`self::` paths, no `macro_rules!`, no
  `module_path!`/`type_name` and seven `tracing::` calls without a `target:`.
- Observed (`gh pr list --state open`): #4313 touches `ws/peer.rs` and `ws/phone.rs` only; no open PR
  touches `ws/mod.rs`.
- Terra (gpt-6.1-terra xhigh) P/A audit, read-only: CHANGES. P1: the three moved
  `#[allow(clippy::too_many_arguments)]` need a suppression reason (Repo Hygiene reads moved lines as
  added); P2: say the 950-line bound is for production modules (`tests.rs` stays whole to keep test
  names); P2: moved tracing events keep their target but not their module path, file and line
  metadata. All applied.

## Decisions (as built)

| New file | Baseline lines | Content | Lines |
| --- | --- | --- | --- |
| `ws/preview.rs` | 454-612, 1081-1276 | preview frame slot, `subscribe_preview_frames`, `PreviewRelay`, `WriteCancel`, `preview_gate_closed`, `write_frame_with_cancel` | 363 |
| `ws/live_view_control.rs` | 613-1080 | `live_view_control_err`, `LiveViewControlOp`, `LiveViewControlQueue` | 474 |
| `ws/feeds_inbox.rs` | 3082-3622 | `settings_feed`, `usage_feed`, inbox wires and the inbox feed | 553 |
| `ws/feeds_status.rs` | 3623-4263 | attention, providers, `CardsSeen`, projects, host status, artifacts, storage cleanup, phones feeds | 645 |
| `ws/feeds_fleet.rs` | 4264-4537 | fleet, fleet summary (diff and projection), fleet usage | 277 |
| `ws/cards_feed.rs` | 4538-4779 | `cards` and its caught-up timing consts | 245 |
| `ws/cards_remote.rs` | 4780-5288 | `RemoteMachine`, `RemoteSide`, remote change helpers | 517 |
| `ws/cards_client.rs` | 5292-5607 | `CardsClient`, `CardsPush`, `flush_push` | 324 |
| `ws/cards_answer.rs` | 5608-5833 | `cards_answer` | 229 |
| `ws/replay.rs` | 5834-6598 | `Replay`, `local_page`, native agents, tail budget, `scan_fresh_tail`, replay | 769 |
| `ws/thread_feed.rs` | 6599-7011 | `thread`, started frames, owners, `Drawn` | 432 |
| `ws/streams.rs` | 7012-7544 | `WIDGET_*` consts, `Streams`, piece and UTF-16 helpers | 555 |
| `ws/tests.rs` | test module | the `tests` module body, whole | 9,377 |
| `ws/storage_cleanup_feed_tests.rs` | test module | that test module body, whole | 105 |

- `mod.rs` keeps the imports, options, `App`, `Sub`, routers and upgrade (1-453), `Outgoing`, `Tx`, the git
  progress sinks and the send and error helpers (1277-1807), `connection` and `relay_attach` (1808-3081) and
  the `OverflowTrigger` re-export: 2,293 lines.
- Cuts fall only between whole top-level items, with their docs and attributes. The split was made by a
  script (line ranges above, then `cargo fmt`), not by hand.
- Each topic file starts with `use super::*;`; `mod.rs` declares it and does `use self::<x>::*;`. The three
  moved `pub` constants (`WIDGET_COALESCE_EVERY`, `WIDGET_COALESCE_BYTES`, `WIDGET_TRUNCATED_MARKER`) get
  `pub use self::streams::{...}`, so goat2-host's glob still exports them.
- Moved private items, their private fields and private inherent methods became `pub(super)` (visible in
  `ws` and its children: the parent, the sibling modules and the tests). Moved items that were already
  `pub(super)` (the `LiveViewControlQueue` methods) became `pub(crate)`, the same reach as before, since
  the parent of `ws` is the crate root. Trait impls are untouched.
- `project_fleet_summary` and `diff_fleet_summary` stay `pub(crate)` in `feeds_fleet.rs` and reach `ws` and
  the tests through the private glob. A `pub(crate) use` at `ws::` was an unused import: nothing outside
  `ws` names them.
- The seven moved `tracing::` calls got `target: "goat2_host_ws::ws"`, the target they logged under, so
  `GOAT2_LOG` filtering is unchanged. Their `module_path`, file and line metadata follow the new files;
  no repository code reads those fields.
- The three moved `#[allow(clippy::too_many_arguments)]` got a `// discipline-allow: suppression-reason` line.
- The test modules are declared where they were (`#[cfg(test)] mod tests;`, `#[cfg(test)] mod
  storage_cleanup_feed_tests;`), so module paths and test names are unchanged; their `include!` and
  `include_str!` paths resolve from the same folder. Their bodies lost one indent level and nothing else.
- Ratchet: `rust-file-lines-over-5000` 19 -> 18. `rust-file-lines-over-1000` is unchanged (243/250): the
  parent stays above 1,000 and no new production file reaches it.

## Verification Proofs

On the commit rebased onto goat2 `e59d4a9221` (observed):

- `cargo test -p goat2-host-ws --lib -- --list` -> 259 tests with the `ws/` folder of `e59d4a9221` and 259 on
  this commit, the sorted name lists identical (`diff` empty).
- `cargo test -p goat2-host-ws --lib` -> 259 passed, 0 failed, 0 ignored.
- `cargo check --workspace --tests --locked` -> exit 0, no warnings or errors.
- `cargo clippy -p goat2-host-ws --tests --no-deps -- -D warnings` -> clean.
- `cargo fmt --all --check` -> ok.
- `pnpm check:ratchets` / `node scripts/check-ratchets.ts` -> pass (`rust-file-lines-over-5000` 18/18,
  `rust-file-lines-over-1000` 243/250).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `python3 scripts/check-layers.py --manifests` -> ok, 49 crates, 0 violations.
- A token multiset of the old `mod.rs` against all new files, after removing the `pub(super)`/`pub(crate)`
  and `target:` edits, shows no token of the old file missing; the only added tokens are the module and
  `use` lines, the `//!` headers and the three suppression reasons.
- Terra (gpt-6.1-terra xhigh) code review round 1, read-only: APPROVE, no P0/P1; two P3s (record the
  fleet summary glob decision and the tracing metadata change here), both applied.

NOT RUN: `cargo test --workspace` and the full CI lanes (the change is confined to `goat2-host-ws`; its
lib tests and the workspace check cover the crate and its reverse dependents' compilation).
NOT RUN: macOS and Windows builds (this ran on Linux; the split has no platform-specific code).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_r3_ws_mod_split` | R3-WS-SPLIT | this slice | bundle for the coordinator (2026-12-08) |

