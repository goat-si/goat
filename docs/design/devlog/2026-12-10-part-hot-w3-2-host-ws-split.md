# PART_HOT W3-2: split oversized goat2-host-ws stream files

## Goal
Split the largest files over 1000 lines in `crates/goat2-host-ws/src` into cohesive private submodules of at most
1000 lines each, with zero behavior change and every existing item path kept.

## Baseline & Audit Evidence
Baseline `origin/goat2` 2ded46dda8 (2026-12-10). Observed with `wc -l` on that commit: `ws/tests.rs` 9602,
`ws/phone.rs` 3639, `ws/mod.rs` 2629, `account_http.rs` 2285, `ws/remote_panel/stream.rs` 2101,
`ws/peer_tests.rs` 1734, `ws/remote_settings.rs` 1066, `files/ws.rs` 1040.

Observed with `gh pr view`: open PRs #4971 and #4948 edit `ws/phone.rs` and the `account*` files, and #4969 edits
`ws/locate_thread.rs`. `scripts/ratchets.json` tracks no goat2-host-ws file.

## Decisions
- Split `ws/remote_panel/stream.rs` into `stream.rs` (UI frame routing), `stream/unary.rs` (`forward_unary` over
  `/mesh/rpc`), `stream/panel_stream.rs` (dialing, writes and the `/mesh/panel_stream` forwarding loop) and
  `stream/tests.rs` (the former inline tests, same module path `remote_panel::stream::tests`).
- Split `ws/remote_settings.rs` into `remote_settings.rs` (routing and refresh fan-out) and `remote_settings/stream.rs`
  (the settings and providers stream loop).
- Children use `use super::*;`. Items that were `pub(super)` stay visible at `remote_panel::stream::<name>` through
  `pub(super) use` re-exports, so `git_action_stream.rs` and `remote_panel/tests.rs` are unchanged. Private helpers
  needed by the parent or its tests became `pub(super)`. Visibility widened only within the parent module.
- `ws/phone.rs` is skipped because open PRs #4971 and #4948 edit it. `ws/tests.rs` is test-only.
- `ws/mod.rs` is not split. Its `connection()` is one 1316-line function, a `tokio::select!` loop whose
  incoming-frame arm is about 1100 lines, so no file holding it can be at most 1000 lines without restructuring that
  loop (passing about 25 mutable locals and its `continue` paths into new functions). That is a logic change,
  outside a pure move. The Terra review flagged this as P1 against the 1000-line goal. The lane kept the scope and
  left it as an open gap for the owner.
- The `remote_panel::stream::PREVIEW_SILENCE` re-export was dropped. The constant is used only by the moved
  stream loop, and keeping a re-export with no users would need an `unused_imports` allow (Terra review P2, fixed
  forward as a note).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_hot_w3_2_host_ws_split` | PART_HOT W3-2 lane | the two splits above | see PR (2026-12-10) |

## Verification Proofs
- Moved-code identity, observed: the new files joined back together and compared, ignoring whitespace, against
  `git show origin/goat2:<path>` differ only in module wiring, the visibility edits listed above, the
  `crate::ws::PreviewRelay` path and rustfmt rewrapping.
- `cargo test -p goat2-host-ws` -> 284 passed, 0 failed (the same 284 test names, including the 3 under
  `remote_panel::stream::tests`).
- `cargo clippy -p goat2-host-ws --tests -- -D warnings` -> clean.
- Workspace gates: see the PR body for the exact-head results.
- Review: Codex gpt-6.1-terra at xhigh, one round. P1 (ws/mod.rs not split) rejected as out of scope for a pure
  refactor, see Decisions. P2 noted above. No behavior or name-resolution finding.

## Open Gaps
1. `ws/mod.rs` (2629 lines): a split needs `connection()` restructured into per-frame handlers first. Next step is a
   separate lane with behavior review, since it touches the UI socket's main loop.
2. `ws/phone.rs`, `account_http.rs` and `files/ws.rs` stay over 1000 lines. Split them after #4971 and #4948 land.
