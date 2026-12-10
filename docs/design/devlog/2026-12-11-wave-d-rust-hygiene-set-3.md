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
- Work runs as six `gpt-6.1-terra` (high) workers in isolated worktrees with disjoint file ownership, integrated
  on one branch and reviewed by Terra (high) until no P0/P1 remains.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_wave-d-rust-hygiene-3` | Wave D lead | all nine crates | see the PR head (2026-12-11) |

## Verification Proofs

In progress.

## Open Gaps

In progress.
