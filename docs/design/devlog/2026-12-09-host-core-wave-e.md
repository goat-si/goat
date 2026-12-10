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

2026-12-10 resync 2 (PR #4858): merged `origin/goat2` 5444802c05 (#4841, #4861, #4871, #4874, #4877, #4878, #4880)
into the branch in merge commit e72f79736d (no rebase). In the meantime #4880 had moved the bundled docs catalog
(`BundledDoc`, `USER_GUIDE_DOCS`, `BUNDLED_DOCS`) into `crates/goat2-host-ports/src/mcp/docs.rs`. The docs split was
redone on top of upstream's files: that file keeps its path (for its `include_str!` paths) and gains the host-free
helpers, with `search`, `read` and `tests` as `docs/` child modules; `docs/mod.rs` and `docs/bundled.rs` are gone.
#4841's OAuth status change in `mcp_server_status_json` was carried into `control_extended/mcp_servers.rs`. A
line-multiset compare against upstream shows only wrapper, import and comment differences for both files.
host-core-src-lines is set to the measured 154,794 (`origin/goat2` measures 159,043, ceiling 159,252: -4,249 now that
#4880 moved the catalog itself); rust-file-lines-over-1000 stays at 216. Observed on the merge: `cargo fmt --check`,
`cargo check --workspace --all-targets` ok; host-mcp + host-ports tests 390 passed; host-core moved-code +
`extra_dispatch::tests` 60 passed, 1 ignored; goat2-host `mcp_control_extended` 10 + `remote_dispatch_pen2` 117 passed;
test inventory 3,543 = 3,543 with identical names; check:ratchets, check-layers, v1-lift and check-discipline
(both forms) clean. Full `cargo clippy ... -- -D warnings` now fails on an upstream `type_complexity` in
`crates/goat2-fleet/src/naming.rs:385` (#4871), outside this wave; `--no-deps` on the three touched crates is clean.

2026-12-10 rebase (PR #4858, lane D2): the branch is rebuilt as linear commits on `origin/goat2` 9cc40c8876 (after
#4837 Wave D); the merge commits are gone. A reference merge of 9cc40c8876 into the old head 400d1d061d applied
without conflicts, and the rebased tree equals it except `scripts/ratchets.json`, which now matches `origin/goat2`.
That edit caused the old head's `Fast TypeScript checks` failure: host-core-src-lines 154,819 against the lowered
ceiling 154,794 after the resync merges added 25 lines. Tightening the ceiling is left to the landing desk. Every
added line of the upstream commits that touched the moved files since the fork point fa78adffd9 (#4841, #4861, #4880,
#5016) is present in the rebased tree, apart from #4880's attachment sentence that #5016 replaced. Observed on the
rebased head: `cargo fmt --all --check`, `cargo check --workspace --all-targets --locked`, `cargo clippy --workspace
--tests -- -D warnings` exit 0 (the #4871 `type_complexity` is fixed upstream); tests goat2-host-core 1,394 passed,
3 ignored, goat2-host-kit 193, goat2-host-ports 194 + 1, goat2-host-mcp 234; `pnpm -r typecheck`, `pnpm
check:ratchets` (host-core-src-lines 152,173 / 159,252), `check-layers.py --manifests`, `v1-lift.py --check` and
`check-discipline.ts origin/goat2 HEAD` clean. `oauth::tests::no_token_code_or_state_reaches_the_logs` in
goat2-host-mcp fails order-dependently with an empty log buffer; it fails the same way on 9cc40c8876 (2 of 3 runs of
`cargo test -p goat2-host-mcp --lib oauth::`), outside this wave, and passes alone.
NOT RUN: Windows build (cfg gating checked statically only), goat2-host integration suites, full workspace tests.

## Open Gaps
- P3: a few items became `pub` across the crate boundary for host-core's tests
  (`write_config_atomic_0600`, `ws_loop::{serve_ws_session, WsTimingConfig, TestInFlightHook}`).
- `core/mcp_ops.rs` stays above 1,000 lines (one trait impl); a later wave could split `McpHost`
  into domain traits in goat2-host-ports.
