# PART_HOT W3-2: goat2-host-terminal files under 1,000 lines

## Goal

Every production file in `crates/goat2-host-terminal/src` drops to 1,000 lines or fewer with zero behavior change,
no new public API, unchanged public paths, unchanged log targets and unchanged test names.

## Baseline & Audit Evidence

- Baseline goat2 `f0baf26035d` (2026-12-10). Observed (`wc -l`): `terminal/service.rs` 3,570 (three inline test
  modules from line 3291), `terminal/client.rs` 1,563 (inline `mod writer_guard_tests` from line 872). Every other
  production file is under 1,000; `terminal/tests.rs` (2,372) is a test file and stays as is.
- Inferred from reading code: outside `service`, only `service::normalize_path_for_match` and the test-only
  `service::path_within` name a free function that moves; every other moved item is private or a method.

## Decisions

- `service.rs` keeps the public types, the `TerminalService` struct, its constructor and setters. The other
  `impl TerminalService` method groups and free functions move to private child modules: `connect` (adopting and
  restarting the core connection), `open` (open, TUI, restart), `io` (list, attach, read, write, resize), `close`
  (close and path matching), `sessions` (persisted sessions and orphan reaping), `attach` (attach task, pump, label
  watcher) and `hc_process` (starting the core and its systemd placement).
- Inline test modules become child files with the same module names (`service/thread_write_gate_tests.rs`,
  `service/resize_bookkeeping_tests.rs`, `service/core_placement_tests.rs`, `client/writer_guard_tests.rs`).
- Moved private items are `pub(super)` only where another file in `service` uses them, so nothing is visible outside
  `service` that was not before. `service` re-exports `normalize_path_for_match` and `path_within` at their old paths.
- The 15 moved `tracing` calls carry `target: "goat2_host_terminal::terminal::service"`, the old `module_path!()`,
  so `GOAT2_LOG` filters match exactly as before.
- A whitespace-insensitive line comparison against the baseline shows only imports, `mod`/`pub use` lines, file
  headers, `impl` headers, the added log targets, `super::` to `super::super::` path fixes and rustfmt rewraps.
- Result: `service.rs` 901, `client.rs` 873; largest new module `service/open.rs` 462 lines.
  `scripts/ratchets.json` is left untouched so concurrent W3-2 lanes do not conflict.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w3-2-host-terminal-split` | PART_HOT W3-2 lane | the two splits | `2fddb56aa26` code (2026-12-10) |

## Verification Proofs

On the PR head (code `2fddb56aa26`; the last commit only updates this entry), Linux, observed:

- `cargo test -p goat2-host-terminal --locked`: 78 passed, 0 failed, 3 ignored. The `--list --include-ignored`
  output is identical to the baseline (81 test names).
- `cargo clippy -p goat2-host-terminal --tests --locked -- -D warnings`, `cargo check --workspace --all-targets
  --locked`, `cargo fmt --all --check`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check` (0 problems) and
  `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings): all pass. The moved fixed sleeps in
  `client/writer_guard_tests.rs` and the moved `clippy::too_many_arguments` allow carry `discipline-allow` comments
  saying they moved unchanged.
- C-Gate review (Codex `gpt-6.1-terra`, xhigh) on `91895ec4cc5`: PASS, no P0/P1/P2. Its P3, three intra-doc links
  broken by the move, is fixed; `cargo doc -p goat2-host-terminal --no-deps --document-private-items` now shows only
  the two older `paths.rs` warnings. It also noted that `tracing` metadata `module_path` now names the child module
  (the `target` is unchanged, and `GOAT2_LOG` filters on the target).

NOT RUN: macOS and Windows builds (no new cfg gates; every import in the new files is used outside the gated blocks;
fast CI covers Linux).

## Open Gaps

- `terminal/tests.rs` (2,372 lines, test-only) is still over 1,000 lines.
- Lowering `rust-file-lines-over-1000` in `scripts/ratchets.json` is left to the ratchet owner.
