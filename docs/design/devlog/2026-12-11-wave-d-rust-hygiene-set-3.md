# Wave D: Rust hygiene set 3 (>1000-line splits and production unwrap/expect)

## Goal

In nine crates (`goat2-engine-claude`, `goat2-host-store`, `goat2-thread-store`, `goat2-memory`,
`goat2-host-cua`, `goat2-host-gateway`, `goat2-sandbox`, `goat2-host-cli`, `goat2-engine-api`): split every
production `.rs` file over 1,000 lines into cohesive submodules under 750 lines with zero behavior change and the
public API kept, and remove production `unwrap()`/`expect()` with typed handling, without touching
`scripts/ratchets.json` (the coordinator lowers ceilings after merge).

## Baseline & Audit Evidence

- Baseline: `origin/goat2` `e7efde8e569` (2026-12-11).
- Observed: open PRs #5085, #5110, #5111, #5112 touch none of the nine crates (`gh pr view <n> --json files`).
- Observed (ratchet rules, `isProductionRust` and whole-file line count from `scripts/lib/ratchet-source.ts`):
  27 production files over 1,000 lines: engine-claude 4 (`auth.rs`, `launch.rs`, `process.rs`, `usage.rs`),
  host-store 2 (`artifacts/mod.rs` 2310, `store/mod.rs`), memory 5 (`forget.rs`, `history.rs`, `search.rs`,
  `semantic.rs`, `sync_db.rs`), host-cua 13 (`cua/desktop/{driver_replies,input_plan,observations,observe}.rs`,
  `cua/{audit_log,desktop_apps,driver,live_control,manifest,overlay,private_mode,provision,status}.rs`),
  sandbox 1 (`linux.rs`), engine-api 2 (`lib.rs` 2164, `agent_memory_limit.rs`). thread-store, host-gateway
  and host-cli have none.
- Observed (ground truth: `cargo clippy --lib --bins -- -W clippy::unwrap_used -W clippy::expect_used` on macOS):
  178 production sites: host-cua 131, host-store 15, memory 12, host-gateway 9, engine-api 6, engine-claude 4,
  host-cli 1, thread-store 0, sandbox 0 (its Linux-only code is not compiled on macOS; the source scan finds none).
  The masked source scan used by #5098 reports 187: it also counts `cua/test_script.rs` (6, `cfg(all(test, unix))`
  at its `mod` line), the `gate_log.rs` `test-support` fixture (1) and a custom `expect` method in the
  `fake_claude` test binary (1).

## Decisions

- Splits keep `foo.rs` as the module root and add children under `foo/`; inline `mod tests` blocks move to
  `foo/tests.rs` (the ratchet excludes `tests.rs`). Parent `mod` lines, `pub use` paths and visibility stay
  as they were; moved items widen only to `pub(super)`/`pub(crate)` when a sibling needs them.
- Same rules as the satellite wave (#5098, `2026-12-11-satellite-unwrap-and-splits.md`): lock poisoning uses
  `unwrap_or_else(PoisonError::into_inner)` only where a panicking holder cannot leave torn state, otherwise the
  crate's error; invariants are carried by the type (`let-else`, entry APIs, restructured iteration), never by an
  invented default.
- `serde_json::to_string` of a `&str` or string list becomes `serde_json::Value::from(..).to_string()`, which is
  infallible and prints the same bytes.
- HMAC-SHA256 keys: where no error channel exists, a key is reduced per RFC 2104 (hashed when longer than the
  64-byte block, then zero-padded) and passed to the fixed-size constructor; tests pin equality with
  `new_from_slice` for short, block-size and long keys.
- Literal regexes compiled once in `LazyLock` stay (same reason as #5098: the only alternative is a fallback that
  skips a match, a leak for redaction); each keeps its `expect` under a reasoned `#[allow]` and a unit test forces
  every such static to compile.
- Each crate that reaches zero gets `#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]` so the
  count cannot grow back.
- Work ran as `gpt-6.1-terra` (high) workers in isolated worktrees with disjoint file ownership (one file per
  task after the first round stopped early), plus a scripted item mover for the remaining splits, integrated on one
  branch and reviewed by Terra (high) until no P0/P1 remained.
- `run_observe` (934 lines in one function) is broken into read steps (`depth_arg`, `read_extras`,
  `resolve_sheet`, `replace_ghost_window`, `put_window_region`, `note_paint_freeze`) that keep every await and side
  effect in order.
- Ratchet allowlists in `scripts/lib` (not `scripts/ratchets.json`) follow code the splits moved, and extracted
  Unix/Linux-only module files carry the inner `cfg` their `mod` line already had.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_wave-d-rust-hygiene-3` | Wave D lead | all nine crates | see the PR head (2026-12-11) |

## Verification Proofs

All on macOS (aarch64) at the PR head unless noted; base `e7efde8e569`, `origin/goat2` merged in once (`f407a4e7ce9`).

- Files over 1,000 lines (ratchet rules): 27 -> 0 in the nine crates. Every split root and new production child
  is under 750 lines (largest: `cua/private_mode/png.rs` and `cua/desktop/observe/run.rs`, 745).
  `pnpm check:ratchets` exits 0 with `rust-file-lines-over-1000` 83 / 136 (LOWERABLE); `scripts/ratchets.json`
  is unchanged.
- Production unwrap/expect (clippy `unwrap_used`/`expect_used` on lib and bin targets): 178 -> 0 unallowed. Each
  crate root denies both lints outside tests, so `cargo clippy --all-targets -- -D warnings` proves it. 32 sites
  stay under a reasoned `#[allow]`: 30 literal regex statics (host-cua 20, memory secrets 10), each file with a
  test forcing them to compile, and the 2 artifacts `Reader` deref sites.
- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` on all nine crates: exit 0.
- `cargo test --no-fail-fast` on all nine crates: 1,941 passed, 10 ignored, 2 failed. The two failures
  (`goat2-engine-claude` `tests/skill_discovery.rs` `plugins_are_scoped_and_declared_paths_cannot_escape_install`
  and `linked_worktrees_share_project_plugins_only_with_valid_backlinks`) are pre-existing on macOS: they fail the
  same way with `origin/goat2`'s own `skills.rs` (left: [] right: ["demo:..."]); Linux CI does not see them.
- Red first: `goat2-host-store` `a_writer_that_panicked_under_the_thread_write_lock_does_not_block_later_writes`
  fails with `write: PoisonError` on the old expect; `goat2-engine-api`
  `a_panic_while_holding_the_registry_does_not_break_later_calls` panics with `owned groups: PoisonError` on the old
  expect. Both pass now. New typed paths also tested: `hmac_key` tags equal `new_from_slice` for 0-200-byte keys;
  `call_serialized` never sends an unserializable input.
- Linux (an x86_64 lane host, head `9d132962229`): `cargo clippy -p goat2-sandbox -p goat2-engine-api -p goat2-engine-claude
  -p goat2-host-store -p goat2-memory --all-targets -- -D warnings` exit 0; `cargo test -p goat2-sandbox` (53
  passed) and `cargo test -p goat2-engine-api --lib` (88 passed) exit 0. This covers the Linux-only `linux.rs` and
  `agent_memory_limit/imp.rs` splits.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Review (gpt-6.1-terra, high): five scoped rounds (host-cua observe refactor, host-cua engine/cursor/locks, host-cua
  remaining hunks, the eight other crates, a first partial host-cua pass): 0 P0/P1, no P2/P3.

NOT RUN: Windows build of the `cfg(windows)` code moved by the engine-api `lib.rs` split and engine-claude
`auth/pty_windows.rs` (left to CI's Windows cross-check); full workspace `cargo test`; load or flake proofs (none of
the changed tests start a fake child with a deadline).

## Open Gaps

1. The two macOS-only `skill_discovery` failures predate this work (temporary paths under the `/var` ->
   `/private/var` symlink); a fix belongs to the skills owner (canonicalize on macOS as #5127 does on Windows).
2. 30 literal-regex `expect`s stay by design (same decision as #5098); a compile-checked regex construction would
   retire them.
3. The coordinator lowers `rust-file-lines-over-1000` after merge.
4. Terra workers in this harness stopped after one unit of work; most splits were done by a scripted item mover
   (outline, move, visibility, path rewrite) checked by clippy, tests and the review rounds above.
