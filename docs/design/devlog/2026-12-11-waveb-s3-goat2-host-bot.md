# Wave B S3: `goat2-host-bot` out of `goat2-host-core`

## Goal

Move the bot services out of `crates/goat2-host-core/src/bot/` into a new crate `crates/goat2-host-bot` above
host-core, as [the upward split ADR](../adr-host-core-upward-mcp-bot-split.md) designs it (its S3 and S4 in one PR),
with zero behaviour change, every file under 1000 lines, no production `unwrap`/`expect` in the new crate, and no
edit to `crates/goat2-host-core/src/mcp/**` beyond what the origin approved (cc-02 is moving the MCP cluster in S2 at
the same time).

## Baseline & Audit Evidence

- Branch `goat2_waveb-s3-host-bot` from `origin/goat2` `ace78a28f2`, last merged with `origin/goat2` `b3c136faac`
  (S2 #5179 already landed); no upstream commit touched `crates/goat2-host-core/src/bot/`.
- Observed (`measurePartHotW4`, `scripts/lib/ratchet-part-hot-w4.ts`): host-core production lines 129,157 at
  `b3c136faac`, 119,460 on this branch (-9,697). Ceiling lowered 152,090 -> 119,460 in `scripts/ratchets.json`.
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
- **Hygiene.** Production lock `expect`s became `unwrap_or_else(PoisonError::into_inner)` (precedent #5139); the crate
  denies `clippy::unwrap_used`/`expect_used` outside tests; the seven files over 1000 lines were split by topic.

## Branch & Commits

- `goat2_waveb-s3-host-bot`; WIP commits squash on landing. Slices: A (bot crate tests), B (splits + hygiene),
  C (facade tests), D (9 bot-driven host-core tests moved), E (root cause of two `bot::models` failures: the
  provider-cache bug fixed upstream in `669d0d4ec0`, cleared by the merge), each Codex `gpt-6.1-terra` high.

## Verification

VERIFICATION_PLACEHOLDER

## Open

- `goat2-host-mcp-dispatch` (layer 7) keeps naming `goat2_host_core::bot::...`; those paths resolve through the
  forwarders.
- `rust-file-lines-over-1000` (95/136) and `rust-production-unwrap-expect` (1986/2113) are lowerable; the desk runs
  `--lower` after the train.
- Host-core files over 1000 lines that this branch grew: `bot/registry.rs` (1406 -> 1434) and `core/commands.rs`
  (+16), both test-support wrappers for the moved tests; split them in a later slice.
