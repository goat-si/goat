# Wave B S3: `goat2-host-bot` out of `goat2-host-core`

## Goal

Move the bot services out of `crates/goat2-host-core/src/bot/` into a new crate `crates/goat2-host-bot` above
host-core, as [the upward split ADR](../adr-host-core-upward-mcp-bot-split.md) designs it (its S3 and S4 in one PR),
with zero behaviour change, every file under 1000 lines, no production `unwrap`/`expect` in the new crate, and no
edit to `crates/goat2-host-core/src/mcp/**` beyond what the origin approved (cc-02 is moving the MCP cluster in S2 at
the same time).

## Baseline & Audit Evidence

- Branch `goat2_waveb-s3-host-bot` from `origin/goat2` `ace78a28f2`, last merged with `origin/goat2` `b2d6a662b9`
  (S2 #5179 already landed). The only upstream edit to a moved bot file was #5215's `SessionCleared` stop in
  `bot::brief::tail`, ported to `crates/goat2-host-bot/src/bot/brief.rs`.
- Observed (`measurePartHotW4`, `scripts/lib/ratchet-part-hot-w4.ts`): host-core production lines 129,401 at
  `b2d6a662b9`, 119,629 on this branch (-9,772). Ceiling lowered 152,090 -> 119,629 in `scripts/ratchets.json`.
- The ADR's audit tables (`docs/design/adr-host-core-upward-mcp-bot-split-audit.md` A4, A6) gave the edges; the
  compiler gave the rest.

## Decisions

- **One seam, old paths kept.** Host-core reaches the bot services only through
  `crates/goat2-host-core/src/bot/runtime.rs` (`BotRuntime`, one typed method per forwarded function, same arguments
  after `host`). Host-core keeps thin forwarders at the old `crate::bot::<module>::<fn>` paths
  (`crates/goat2-host-core/src/bot/hooks/`, the hooks in `bot/mod.rs`), so `core/`, `core/mcp_ops*` and
  `mcp/**` callers are unchanged and cc-02's S2 crate keeps naming `goat2_host_core::bot::...`. This differs from the
  ADR's three traits with folded enums: typed one-to-one methods kept every call site byte-identical.
- **Handles stay host-core types.** `PendingBrief`, `LaneHold` and `RemoteLaneHold` are host-core wrappers over boxed
  runtime trait objects (`BriefHandle`, `ChildLane`, `RemoteLane`), so their `Drop` rules (lane released unsent;
  kept after `sending` with no answer) run exactly as before.
- **What stays in host-core** (deviation from the ADR, which kept only the 8 kernel modules): `attention`, `alerts`,
  `decisions` and `expiry` serve every thread (read marks, needs-you feed, inbox, ask expiry); `commands` is the
  registry's write path that host-core's own tests and `core/mcp_ops` tests drive; `tools` names only kernel and
  `remote_dispatch` items. Keeping them makes a host without bot services (`NoBots`) behave as today for every
  thread that is not a bot's.
- **Install.** `HostOptions.bot_runtime: Option<BotRuntimeFactory>`; the facade sets
  `goat2_host_bot::BotService::FACTORY` in `crates/goat2-host/src/server.rs`. A production `Host::open` without it
  refuses to open; test hosts (`test`/`test-support`) get `NoBots` (`crates/goat2-host-core/src/bot/runtime/no_bots.rs`),
  whose start/shutdown run the kernel's host-wide work in the old order.
- **Layers.** `goat2-host-bot` = 6, facade 6 -> 8, parity 7 -> 9 (the ADR's end state; 7 stays for
  `goat2-host-mcp-dispatch`).
- **Log targets kept.** Moved `tracing` calls carry an explicit `target: "goat2_host_core::bot::<module>"`, so log
  filters and `crates/goat2-host/tests/bot_runtime.rs` see the same targets.
- **Tests follow the behaviour.** Tests that drive bot services moved with their helpers into the bot crate and install
  the real runtime (`bot/core_tests/`, `bot/*_moved_tests.rs`); assertions
  unchanged. Facade tests that drive bots set `opts.bot_runtime`. Host-core test helpers the moved tests need are
  `#[cfg(any(test, feature = "test-support"))] pub fn test_*` wrappers.
- **After S2.** S2 (#5179) moved the bot tests that call `McpHost` (`bot/work_ledger_tests.rs`,
  `bot/pool_brain/tests.rs`, `mcp/remote_dispatch/brain_tests.rs`, `core/actor/switch_blocker_tests.rs`,
  `core/bot_work_kind_tests.rs`) into `goat2-host-mcp-dispatch`. They stay there with `goat2-host-bot` as a
  dev-dependency (test-support); the hosts of the tests that drive bots set `bot_runtime`, imports point at
  `goat2_host_bot::bot::...`, assertions unchanged. The pre-S2 plan to move `mcp/remote_dispatch_brain_tests.rs` into
  this crate (and its `brain_test_support` re-exports) was dropped: this PR changes nothing under
  `crates/goat2-host-core/src/mcp/`.
- **Upstream code that calls moved functions.** #5215 (`/clear`, bot session and memory reset) calls
  `crate::bot::brief::forget_record` from `core/actor/clear_session.rs` and `core/commands/reset_bot_memory.rs`; it
  reaches the bot services through one more seam method, `BotRuntime::forget_brief_record` (`NoBots`: `Ok(())`,
  a host without bot services writes no brief record). Its `core/clear_session_tests.rs` (7 of 9 tests drive the main
  bot's brief) moved whole to `crates/goat2-host-bot/src/bot/core_tests/clear_session_tests.rs` with the services
  installed; under `NoBots` the brief-leak assertions would pass with no brief at all.
- **Hygiene.** Production lock `expect`s became `unwrap_or_else(PoisonError::into_inner)` (precedent #5139); the crate
  denies `clippy::unwrap_used`/`expect_used` outside tests; the seven files over 1000 lines were split by topic.

## Branch & Commits

- `goat2_waveb-s3-host-bot`; WIP commits squash on landing. Slices: A (bot crate tests), B (splits + hygiene),
  C (facade tests), D (9 bot-driven host-core tests moved), E (root cause of two `bot::models` failures: the
  provider-cache bug fixed upstream in `669d0d4ec0`, cleared by the merge), each Codex `gpt-6.1-terra` high.

## Verification

Test runs at `4b794688b8` (merged with `origin/goat2` `3b22177d7b`); the PR head adds only a clean merge of
`origin/goat2` `b2d6a662b9` (no call into bot code), the ratchet value and this devlog:

- `cargo fmt --all --check`: pass.
- `cargo check --workspace --all-targets`: pass.
- `cargo clippy -p goat2-host-bot -p goat2-host-core -p goat2-host -p goat2-host-mcp-dispatch --all-targets -- -D warnings`:
  pass.
- `cargo test -p goat2-host-bot`: 168 passed, 0 failed, 0 ignored.
- `cargo test -p goat2-host-mcp-dispatch`: 521 passed, 0 failed, 1 ignored.
- `cargo test -p goat2-host-core`: 777 passed, 0 failed, 2 ignored. In earlier full runs
  `scheduled_tasks::cadence_tests::ticker_loop_backs_off_...` sometimes missed its 500 ms shutdown bound; it fails
  the same way on `origin/goat2` (3 of 3 runs of `--lib scheduled_tasks` at `b3c136faac`) and passes alone.
- `cargo test -p goat2-host`: 1724 passed, 4 failed, 9 ignored. `code_mode` passes alone (8/0): load timing.
  `core_behaviour`'s shutdown-budget tests are flaky on `origin/goat2` `3b22177d7b` (10 runs of `shutdown_`: 4 with a
  failure) and passed 10 of 10 on this branch. `forge_wiring::vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval`
  and `remote_panels::remote_subscribe_vcs_status_branch_and_refresh_upstream_stream_live` fail alone on this branch and
  on `origin/goat2` `3393ca9e2b` (same assertion: nested probe in worktree status). `bot_runtime` passed; it is
  timing-flaky on `origin/goat2` too (1 failure in 2 of 3 runs at `adc8c9e2f4`).
- Test inventory: 3,220 `#[test]`/`#[tokio::test]` functions across host-core, mcp-dispatch, host-bot and the facade on
  both `origin/goat2` and this branch, none missing by name; `#[ignore]` 12 = 12.
- `python3 scripts/check-layers.py --manifests` and the `cargo metadata` form: ok, 54 crates, 0 violations.
- `pnpm check:ratchets`: pass (`host-core-src-lines` 119,629 / 119,629). `pnpm check:parity`: 0 findings.
- `node --experimental-strip-types scripts/check-discipline.ts <merge-base> HEAD`: 0 findings.
- Largest file in `crates/goat2-host-bot`: 981 lines.
- Review: Codex `gpt-6.1-terra` high, full review APPROVE (0 P0/P1) at `a3b708411e`; delta review of
  `a3b708411e..d901f42e29` APPROVE (no findings). After it only clean merges of `origin/goat2` (last `b2d6a662b9`, which adds no call into bot code; re-checked there: workspace check, clippy, layers, ratchets, parity, discipline, test inventory) and the ratchet value.
- NOT RUN: `cargo test --workspace`; other OS (Linux/Windows); a live packaged-app run.

## Open

- `goat2-host-mcp-dispatch` (layer 7) keeps naming `goat2_host_core::bot::...`; those paths resolve through the
  forwarders.
- `rust-file-lines-over-1000` (95/136) and `rust-production-unwrap-expect` (1986/2113) are lowerable; the desk runs
  `--lower` after the train.
- Host-core files over 1000 lines that this branch grew: `bot/registry.rs` (1406 -> 1434) and `core/commands.rs`
  (+16), both test-support wrappers for the moved tests; split them in a later slice.
