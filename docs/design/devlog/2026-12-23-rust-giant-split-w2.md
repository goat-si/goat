# Rust giant file split, wave 2

## Goal
Split six production Rust files over 1,500 lines into cohesive modules under 1,000 lines each, remove
helpers duplicated within those crates, and lower `rust-file-lines-over-1000` by six with no behavior
change. Every public path, module visibility and crate layer stays as it was.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `612f3c7dc0` (2026-12-23). `rust-file-lines-over-1000` ceiling 134,
  measured 134 before this work (observed: `node scripts/check-ratchets.ts`).
- Excluded by the lane brief: every file touched by open PRs #7057, #7075, #7082 and #7067 (observed:
  `gh pr view <n> --json files`), and the 1001-1045 line band. #7090 does not resolve in goat-si/goat.
  No other open PR touches the chosen files (observed: `gh pr list --state open --json files`).
- Skipped candidates (inferred from reading code): `goat2-host-ports/src/api.rs` is two trait definitions
  (`WsHost` about 970 lines, `McpHost` about 1,490 lines) that cannot be split without changing the
  public traits; `goat2-client-ffi/src/row_batch_ffi.rs` is UniFFI-exported, and moving exported items
  can reorder generated mobile bindings. `control/settings.rs`, `providers/auth.rs`,
  `remote_settings.rs` and `core/mcp_ops.rs` are in open PRs.

## Decisions
- Files split (lines on `origin/goat2` -> parent after; new modules):
  - `crates/goat2-host-channels/src/unified_runtime.rs` 3,747 -> 941: `unified_runtime_discord.rs`,
    `unified_runtime_telegram.rs`, `unified_runtime_telegram_inbound.rs`, `unified_runtime_bridge.rs`,
    `unified_runtime_managed_slack.rs` (the crate's `#[path]` sibling style).
  - `crates/goat2-mobile-transport/src/pen/client.rs` 3,782 -> 290: `pen/client/{outer, dial, race, splice,
    negotiation, inner_ws, magicdns}.rs`, tests in `pen/client/recovery_tests.rs`. The Apple, Android and
    rustls TLS connectors stay in the parent; `std::sync::Arc` there is now gated
    `cfg(not(target_vendor = "apple"))`, the same gate as its only users.
  - `crates/goat2-host-mcp-dispatch/src/mcp/part5_ops.rs` 3,079 -> 780: `part5_ops/{worktree,
    project_clone, project_delete_approval, project_delete, thread_diff}.rs`, tests in
    `part5_ops/tests.rs`. `mcp.rs` (in #7075) is untouched.
  - `crates/goat2-engine-acp/src/agents/antigravity_protocol.rs` 2,680 -> 433:
    `antigravity_protocol/{sanitize, read_repair, permissions, background}.rs`, tests in
    `antigravity_protocol/tests.rs`.
  - `crates/goat2-host-connectors/src/lib.rs` 2,616 -> 595: `ConnectorService` approval and Draft->Send
    methods in extra `impl` blocks in `service_approvals.rs` and `service_drafts.rs`, tests in `tests.rs`.
  - `crates/goat2-host-kit/src/pressure.rs` 2,354 -> 655: `pressure/{state, monitor}.rs`, tests in
    `pressure_tests.rs` beside `pressure_linux_tests.rs` so their `include_str!` paths are unchanged.
- Moved code is byte-for-byte the same apart from `pub(super)` on moved items (and on the struct fields
  and methods siblings or tests use), and `super::super::` for three sibling paths in `part5_ops`.
- Dedup: `jstr`, `short_id` and `now_ms` were identical in four `goat2-host-channels` files; they now live
  once in `crates/goat2-host-channels/src/util.rs`. `unified_manager` re-exports `now_ms` at its old path.
- Path-keyed lists follow the moved code: the MagicDNS UDP entry in
  `scripts/lib/os-side-effect-allowlist.ts` and the `engine.cwd` caps for `part5_ops` in
  `scripts/lib/ratchets.ts` (found by the independent review).
- Only `rust-file-lines-over-1000` is lowered: 134 -> 128 on the original base, then 124 -> 118 after
  merging `origin/goat2` at `3be45790fe` (#7096 split ten other files and set 124). `check-ratchets --lower`
  would also lower eight ceilings this change does not move; they are left for their owners so open PRs
  keep their headroom.
- #7102 (merged during this work) asks for no mechanical splits of ~1,000-line files. The six files here
  were 2,354-3,782 lines, each split along its own concerns.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `refactor/foundation-rust-giant-split-w2` | giant-split wave 2 lane | six splits, helper dedup, ratchet; merged `origin/goat2` `3be45790fe` | see PR head (2026-12-23) |

## Verification Proofs
On Windows, at `61aec8e346` plus this entry:
- `cargo clippy` on the six crates `--all-targets -- -D warnings` -> exit 0.
- `cargo fmt -p <crate> --check` for each of the six crates -> exit 0.
- `node scripts/check-ratchets.ts` (Node 24) -> exit 0; `rust-file-lines-over-1000` 128 / 134 before lowering;
  after merging `origin/goat2` (`3be45790fe`) -> exit 0, 118 / 124 before lowering to 118.
- Independent review (two rounds): round 1 found one P1 (stale path-keyed ratchet exceptions), fixed in
  `61aec8e346`; round 2 PASS with no P0/P1.
- `python scripts/check-layers.py --manifests` -> 76 crates, 0 violations.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- A token-multiset comparison of each original file (`origin/goat2`) against its new files shows only
  added `pub(super)`, `mod`/`#[path]` lines, the `super::super::` rewrites and the removed helper copies.
- `cargo test`: goat2-host-channels 470 passed, 1 failed; goat2-mobile-transport library 177 passed;
  goat2-engine-acp library 667 passed, 1 failed; goat2-host-mcp-dispatch library 656 passed, 4 failed;
  goat2-host-connectors and goat2-host-kit all passed. Every moved test module ran and passed (19 of 19
  in `antigravity_protocol`, 4 in `part5_ops`). The failures are Windows-only or load-only and reproduce on
  the base: `pending_oauth_store_fails_closed_*` (channels), `resolution_prefers_custom_then_runtime_then_agy`
  (engine-acp), `remote_repo_map_supports_project_id_*`, `ssh_host_add_in_full_access_pins_*` and
  `bot_mcp_and_restart_cannot_self_approve_*` (mcp-dispatch) fail identically with the base sources;
  `force_stop_answers_when_the_engine_never_stops` failed once in the full parallel run and passed 5 of 5 alone
  on this head. In goat2-mobile-transport, `sink_replaces_only_after_eof_*` and
  `file_upload_opens_and_fstats_fd_*` fail identically on the base.
- NOT RUN: the Go interop tests in goat2-mobile-transport (`pen_rust_to_go_interop`; Go is not installed on
  this machine). CI runs them.
- NOT RUN: macOS, iOS, Android and Linux builds (Windows only here); the review read every cfg-gated block.
- NOT RUN: `cargo fmt --all --check` (Windows command-line length limit, os error 206); the per-crate checks
  above cover every changed file.

## Open Gaps
- Two moved test files are just over 1,000 lines (`antigravity_protocol/tests.rs` 1,021,
  `pressure_tests.rs` 1,005). They were that size inline; the ratchet counts production files only.
