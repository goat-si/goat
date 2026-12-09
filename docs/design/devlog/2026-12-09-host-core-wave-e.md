# host-core extraction Wave E: external/remote MCP and docs logic

## Goal
Shrink `goat2-host-core` with a pure mechanical move (zero behavior change): move host-free code
into lower crates, keep every old module path resolving, split files above 1,000 lines, and lower
`host-core-src-lines` and `rust-file-lines-over-1000` in `scripts/ratchets.json`.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` fa78adffd9 (2026-12-09).
- Observed (production-line measure from `scripts/lib/ratchet-part-hot-w4.ts`): `core/commands.rs`
  (2,971) and `scheduled_tasks/runner.rs` (2,456) call `Host` throughout, so moving them would
  not be a pure move. `core/external_mailbox.rs` (1,451, no `Host` refs), `core/remote_mcp_tunnel.rs`
  (977) and `core/remote_mcp_ws_loop.rs` (648) only use `goat2-host-ports`/`goat2-host-kit`
  types; most of `mcp/docs.rs` (1,569) is host-free search/read logic.
- Off-limits (other waves): `worktree/`, `appearance/`, `projects/`, `channels/`, `bot/`,
  `instructions.rs`, `push/`, `presence.rs`, `apps/`. None touched.
- Inferred: `core/mcp_ops.rs` (2,240) is one `impl McpHost for Host` block of 165 short methods and
  cannot be split below 1,000 lines without forwarding every method; left as is.

## Decisions
- Domain: external/remote MCP plus MCP docs (lane decision, 2026-12-09): it is the largest host-free
  cohesive set left in host-core.
- `external_mailbox` and `remote_mcp_tunnel` go to `goat2-host-mcp` (layer 5, already an allowed
  same-layer dependency of host-core). The docs logic goes to `goat2-host-ports::mcp::docs`, where
  its argument types already lived.
- The tunnel's in-flight test hook moves from `cfg(test)` to `cfg(any(test, feature = "test-support"))`;
  only the host-core and goat2-host dev-dependencies enable that feature.
- `mcp/control_extended.rs` (host glue) is split into `bots`, `mcp_servers`, `skills_secrets` and
  `channel_status` submodules.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_host-core-wave-e` | PART_HOT Wave E lane | moves and splits above | see branch tip (2026-12-09) |

## Verification Proofs
Observed on the branch tip (2026-12-09):
- `cargo fmt --all --check` -> ok; `cargo check --workspace --all-targets` -> ok;
  `cargo clippy -p goat2-host-core -p goat2-host-mcp -p goat2-host-ports --all-targets -- -D warnings` -> ok.
- `cargo test -p goat2-host-mcp` + `-p goat2-host-ports` -> 348 passed, 0 failed.
- `cargo test -p goat2-host-core --lib -- external_mailbox remote_mcp_tunnel control_extended mcp::docs mailbox`
  -> 23 passed; `-- extra_dispatch::tests` -> 37 passed, 1 ignored (already marked `#[ignore]`).
- `cargo test -p goat2-host --test remote_dispatch_pen2 --test remote_skills_mcp` -> 121 passed.
- Test inventory (static `#[test]`/`#[tokio::test]` names over goat2-host-core, -mcp, -ports and
  goat2-host): 3,503 before and after, identical name lists (13 moved: 5 mailbox, 8 docs).
- `pnpm check:ratchets` -> host-core-src-lines 160,789 (was 165,331), rust-file-lines-over-1000 224
  (was 227), host-core-internal-deps 35 (unchanged), crate-layer-violations 0.
- `scripts/check-layers.py` -> 0 violations; `python3 scripts/v1-lift.py --check` -> 0 problems;
  `node scripts/check-discipline.ts` (origin/goat2...HEAD) -> 0 findings after a follow-up commit gave
  the moved bare `#[allow(clippy::...)]` lines and two moved test sleeps their discipline reasons (the
  C-Gate found 10 findings on the first commit: the moved lines count as added lines).
- C-Gate (xai/grok-4.7 xhigh) round 1: BLOCK on that check-discipline gap, every other claim confirmed.
- A-Gate review (xai/grok-4.7 xhigh): PASS, no P0/P1.

NOT RUN: the full `cargo test --workspace`, the full goat2-host-core and goat2-host test suites,
and macOS/Windows runs (Linux only; fast CI and the batched full CI cover them).

2026-12-09 resync (PR #4858): merged `origin/goat2` daa25c34dd (Wave A #4835) into the branch (no rebase).
Upstream never touched the moved files. Ratchets re-measured on the merge: host-core-src-lines 154,649
(goat2 159,252), rust-file-lines-over-1000 216 (goat2 219). Observed on the merge: `cargo check --workspace
--all-targets` ok; host-mcp + host-ports tests 358 passed; host-core moved-code + `extra_dispatch::tests`
60 passed, 1 ignored; test inventory 3,494 = 3,494 with identical names; check:ratchets, check-layers,
v1-lift and check-discipline clean. `cargo clippy ... -- -D warnings` fails on an upstream Linux-only
`unused_mut` in `crates/goat2-host-kit/src/presence.rs:258` (from #4856, outside this wave's boundary);
`cargo clippy --no-deps` on the three touched crates with `-D warnings` is clean.

## Open Gaps
- P3: a few items became `pub` across the crate boundary for host-core's tests
  (`write_config_atomic_0600`, `ws_loop::{serve_ws_session, WsTimingConfig, TestInFlightHook}`).
- `core/mcp_ops.rs` stays above 1,000 lines (one trait impl); a later wave could split `McpHost`
  into domain traits in goat2-host-ports.
