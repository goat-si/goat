# PART_HOT W3 slice 3: the cua/engine.rs split

## Goal

`crates/goat2-host-cua/src/cua/engine.rs` (24,742 lines at `352ddbae888`, one of the largest Rust files in the
repository) becomes `cua/engine/`: a `mod.rs` under 5,000 lines and topic modules under 950 lines each, with zero
behavior change, every public path and test name unchanged, and `rust-file-lines-over-5000` lowered by one.

## Baseline & Audit Evidence

- Baseline goat2 `352ddbae888` (2026-12-08). Open PRs touching `crates/goat2-host-cua`: none
  (`gh pr list --repo goat-si/goat --state open`, files filter). #4357 (W3 slice 2) changes `scripts/ratchets.json`
  and `scripts/lib/ratchets.ts`, so the ratchet value is set after rebasing on whatever goat2 holds then.
- Terra (gpt-6.1-terra xhigh) P/A audit on `fef0f51eb2d`: CHANGES. P1: the added-line discipline gate
  (`scripts/check-discipline.ts`, `git diff --no-renames`) read 81 moved lines as new (74 `test-fixed-sleep`, 7
  `suppression-reason`). P2: `cargo fmt` does not follow `include!`. P2: a verifier blind to all whitespace can
  miss a change inside a string literal. All three applied (below). The last one was real: the first cut dedented
  the test parts line by line, which also stripped 4 spaces from 1,794 lines inside multi-line string literals
  (the fake driver scripts) and failed 82 tests; the dedent now skips lines that start inside a literal.
- Layout of the old file: imports and types 1-2335 (`Inner`, guards, `CuaAppEngine`, `app_error`, secure input
  helpers); `impl CuaAppEngine` 2336-9197 (6,860 lines); free input helpers 9199-9586; a second
  `impl CuaAppEngine` 9588-10339; the two live control provider impls 10343-11020; readiness and driver wedge
  helpers 11022-11281; `impl AppEngine for CuaAppEngine` 11283-12731 (one trait impl, 1,450 lines); one flat
  `#[cfg(test)] mod tests` 12741-24742 (126 `#[test]`s plus `include!("browser_surface_tests.rs")`, 140 listed tests).
- Every `tracing::*!` call in the file (21) names an explicit target (16 `"goat2_host::cua::engine"`, 5
  `"goat2_host::cua"`), so moving them keeps log targets; the split has the same 16 + 5. Outside callers use only
  `crate::cua::engine::{CuaAppEngine, app_error, ...}` items that stay in `mod.rs`. No ratchet allowlist names
  `cua/engine.rs`.

## Decisions

- **Production.** The two `impl CuaAppEngine` blocks are cut on whole methods (leading docs and attributes
  included) into 15 child modules, each one more `impl CuaAppEngine` with `use super::*;`: `construct`,
  `callbacks`, `cursor_targets`, `settings_overlay`, `stop`, `session`, `approve_list`, `bind`, `observe`,
  `input`, `launch`, `gate`, `menu_select_wait`, `call`, `live_targets`. The free helpers go to `input_reply`
  and `readiness_wedge`, the provider trait impls to `live_providers` (their tuple structs stay in `mod.rs`).
  `impl AppEngine for CuaAppEngine` stays whole in `mod.rs` (a trait impl cannot be split, and 1,450 lines is
  over the 950 budget), with the types, guards and `app_error`.
- **Visibility keeps the same reach.** A private method or free item moved into `engine::<child>` becomes
  `pub(super)` (visible in `engine` and its descendants, as a private item of `engine` was); `DriverEvidenceVia`
  fields likewise. `pub`/`pub(crate)` items keep their visibility. `mod.rs` imports by name the moved free items
  that another file uses.
- **`super::` in moved production code becomes `crate::cua::`** (103 paths, all meaning `cua::` before).
- **Tests keep their names.** Test names carry the module path, so the cases cannot move into child modules
  without being renamed. `mod tests` becomes `engine/tests.rs` (same `use` lines, `include!("../browser_surface_tests.rs")`)
  that `include!`s 15 contiguous parts `engine/tests/<topic>_tests.rs` (639-879 lines each), dedented 4 spaces
  and passed through `rustfmt`. This follows the crate's existing `include!("browser_surface_tests.rs")`. Tradeoff:
  `cargo fmt` does not follow `include!`, so the parts are rustfmt-clean now but not held there by `cargo fmt --check`.
- **Discipline markers.** Each moved line the gate flags gets the slice 1 marker: a
  `// discipline-allow: <rule> moved unchanged from cua/engine.rs` line above it (63: 56 Rust test sleeps, 7
  `#[allow(clippy::...)]`). 18 flagged lines are Python `time.sleep(...)` inside the fake driver scripts (Rust
  string literals), where a Rust comment cannot go; they get a trailing Python comment
  `# discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs`. That is the only
  change to any literal, and it does not change what the scripts do.
- The split is produced by a script (scratch, not committed) and checked by a second script that compares every
  moved range with its new file after reversing the edits above, with a small Rust lexer: whitespace and trailing
  commas are ignored in code and comments, string and char literals are compared byte for byte. The test parts are
  compared with `rustfmt` of the (literal-aware) dedented original, and their literals with the original file.
  Because `cargo fmt` does not reach the parts, the verification runs `rustfmt --edition 2024 --check` on each.
- Ratchet: `rust-file-lines-over-5000` 20 -> 19, measured 19 after rebasing on goat2 `32706a14482` (#4357, slice 2,
  had already taken it 21 -> 20). `rust-file-lines-over-1000` is unchanged by this slice (`engine.rs` counted
  once, now `engine/mod.rs`; every new production file is under 1,000).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_r3_cua_engine_split` | R3-CUA-SPLIT | this slice | see PR (2026-12-08) |

## Verification Proofs

On the squashed branch commit over goat2 `32706a14482` (#4357 landed during the slice; goat2 after
`352ddbae888` touches no `goat2-host-cua` file), Linux x86_64:

- `cargo test -p goat2-host-cua --lib -- --list` -> 609 tests; sorted list identical to the one taken on
  `352ddbae888` before the split (`diff` empty; 140 under `cua::engine::tests::`).
- `cargo test -p goat2-host-cua --lib` -> 602 passed, 0 failed, 7 ignored.
- `cargo clippy -p goat2-host-cua --tests --no-deps -- -D warnings` -> exit 0, no warnings.
- `cargo check --workspace --tests` -> exit 0, no warnings.
- `cargo fmt --all --check` -> ok; `rustfmt --edition 2024 --check` on each `engine/tests/*_tests.rs` -> ok.
- `pnpm check:ratchets` -> pass: `rust-file-lines-over-5000` 19 / 19, `rust-file-lines-over-1000` 243 / 250
  (unchanged by this slice). `node --test scripts/lib/ratchets.test.ts` -> 11 passed.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `python3 scripts/check-layers.py --manifests` -> ok, 49 crates.
- Split verifier (lexer based, literals byte-exact) -> every moved range and `mod.rs` identical to the original.
- Sizes: `engine/mod.rs` 3,831 lines; production children 264-699; test parts 639-879.

NOT RUN: macOS and Windows builds (this host has only the Linux target; the moved `cfg(target_os = "macos")`
branches in `construct.rs` and `live_targets.rs` use absolute `crate::cua::` paths to the same items as before);
full `cargo test --workspace`.

Review: Terra (gpt-6.1-terra xhigh) code review round 1 APPROVE on `f06ce0e921b` (same tree before squash and
rebase), no P0/P1. P2 (this section was still pending) and P3 (the tracing target wording) are fixed here.

## Open Gaps

1. `engine/mod.rs` is still about 3,800 lines: `impl AppEngine for CuaAppEngine` (with the 757-line
   `call_press_key_batch`) could delegate to inherent methods in a later slice; that is a code change, not a move.

