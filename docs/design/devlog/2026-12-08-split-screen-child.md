# Split goat2-host-screen screen/child.rs cell loop into topic modules (R13, PART_HOT W3)

## Goal
Split `crates/goat2-host-screen/src/screen/child.rs` (2978 lines) so every production file is under 1000 lines,
with zero behavior change, zero public API change and the same test list.

## Baseline & Audit Evidence
- Baseline `origin/goat2` `75ade9b03c` (observed): `child.rs` 2978 lines; about 2400 of them are one async block
  inside `ScreenChild::run_with_engine_and_secret_policy` (select loop over child frames and `goat.*` completions,
  then the call dispatch: KV store, `goat.call`, plan-mode / vault / cursor gates, tab, phone, app single and
  `Promise.all` batch, fallback).
- Observed: no script, ratchet or allowlist names `screen/child.rs` by path.
- Observed: `cargo test -p goat2-host-screen -- --list` lists 277 tests on macOS; `child/tests.rs` is
  `cfg(target_os = "linux")` and only compiles on Linux.

## Decisions
- The loop's former locals became `CellState` (mutable) and the borrowed inputs `CellEnv` (Copy), in
  `child/cell_loop.rs` with the select loop, `on_frame` and `on_call`. Branches moved to `goat_call.rs`
  (`on_kv_call`, `on_goat_call`), `tab_call.rs`, `phone_call.rs`, `app_call.rs`, `app_batch.rs` and `goat_done.rs`.
  Each handler returns `Flow::{Continue, Finish}`.
- Bodies were extracted verbatim by original line range and destructure `CellEnv` / `CellState` at the top, so the
  moved text stays as it was. Edits: outer-loop `continue` -> `return Ok(Flow::Continue)` (only those the compiler
  rejected as outside a loop; inner `for` continues untouched), cell-ending returns wrapped in `Flow::Finish`, `*` on
  state scalars now bound by `&mut`, `super::` -> `screen::`, clippy needless_borrow / needless_return.
- `CellState` field order keeps the old drop order (fields drop in declaration order; the locals dropped last
  declared first), which matters for `InFlightWrite::drop`.
- `scripts/ratchets.json` ceilings untouched (parallel split lanes land at the same time).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r13_split_screen_child` | r13 split-screen-child lane | child.rs module split | code `353810909981` (2026-12-08), held for the release freeze |

## Verification Proofs
Observed on code head `353810909981` (macOS arm64):
- Line counts: `child.rs` 2978 -> 678; new `child/` files 270-439 lines (cell_loop 413, goat_call 439, goat_done 309,
  tab_call 270, phone_call 331, app_call 318, app_batch 371).
- `cargo fmt --check` -> exit 0.
- `cargo clippy -p goat2-host-screen -p goat2-host --all-targets -- -D warnings` -> exit 0.
- `cargo test -p goat2-host-screen` -> 276 + 1 passed, 0 failed; sorted `--list` identical before and after (277).
- `pnpm run check:ratchets` -> exit 0, `rust-file-lines-over-1000` 243 / 244.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `cargo rustdoc -p goat2-host-screen --lib -- --document-private-items` -> no warning in `src/screen/child`.
- Whitespace-insensitive diff of the pristine line-range extraction against the edited handlers: only the edits listed
  under Decisions.
- Independent review (Codex gpt-6.1-terra, xhigh): PASS, no P0/P1.
- Reported by the Linux test task on a Linux lane host, code head `353810909981`: sorted `--list` 302 on base `75ade9b03c` and 302 on head, identical (24 are the Linux-only `screen::child::tests`); `RUST_TEST_THREADS=4 cargo test -p goat2-host-screen` -> 301 + 1 passed, 0 failed.

NOT RUN: Windows build (`cargo check --target x86_64-pc-windows-msvc` stops in the `libsqlite3-sys` build script on
macOS before this crate compiles; the `cfg(windows)` change is two type aliases matching the existing `ScreenChild`
fields); `cargo test --workspace`.

## Open Gaps
- None for the split. A PR onto `goat2` waits for the coordinator to lift the release freeze.
