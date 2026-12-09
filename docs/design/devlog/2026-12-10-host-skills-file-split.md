# host-skills large-file split (PART_HOT W3-2)

## Goal

`crates/goat2-host-skills/src/skills/mod.rs` (3,284 lines) and `skills/builtin.rs` (2,992) are split into
cohesive private submodules of at most 1,000 lines each, with no behavior change, every public path kept
through re-exports and every test keeping its name and module path.

## Baseline & Audit Evidence

- Baseline `origin/goat2` `d94187eb1d`. Observed (`wc -l`): `mod.rs` 3,284 (inline `mod tests` from line
  1853), `builtin.rs` 2,992 (inline `mod tests` from 1404); every other file in the crate is under 1,000.
- Observed: neither file has tracing or log calls, `macro_rules!`, `file!`, `line!` or `module_path!`;
  `builtin.rs` has `include_str!` reference files.
- Observed: `scripts/lib/ratchets-prompt-budget.ts` (`PROMPT_SKILLS_FILE`) and `scripts/lib/unwired-seams.ts`
  (`SKILL_BUILTIN`) parse `builtin.rs` text for the resident skill cores, the registry and the parse helpers.

## Decisions

- `builtin.rs` keeps everything those two scripts read (registry, parse/resolve helpers, the five resident
  skill cores), the `include_str!` constants (so no include path changes) and session materialization.
  Long guides move to `builtin/guides.rs`; `HostOsProfile` and the OS-tailored computer-use guide move to
  `builtin/computer_use.rs`.
- `mod.rs` keeps `GlobalSkills` listing and removal; `turn.rs` holds a second `impl GlobalSkills` with the
  turn-time methods; `roots.rs`, `mentions.rs`, `disk.rs` and `prompt_paths.rs` hold root discovery,
  mention parsing, nofollow disk reads and prompt path compression. The parents re-export exactly the items
  that were `pub` before, at the same paths; items that were private now used across files are `pub(super)`.
- Tests stay one `mod tests` per parent: `tests.rs` `include!`s one chunk (`discovery_tests.rs`,
  `builtin/os_and_parity_tests.rs`), the precedent of earlier W3 splits, so names stay `skills::tests::*` and
  `skills::builtin::tests::*`. `cargo fmt` does not follow `include!`; the chunks were passed through
  `rustfmt --edition 2024`. Bodies were dedented except lines that start inside a string literal.
- Result: `mod.rs` 545, `builtin.rs` 767; largest new file `discovery_tests.rs` 846, largest new
  production module `disk.rs` / `builtin/guides.rs` 420.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w3-2-host-skills-split` | PART_HOT W3-2 | the split above | see PR (2026-12-10) |

## Verification Proofs

On the branch head (Linux), observed:

- A whitespace-insensitive line comparison against the baseline shows only imports, `mod` / `pub use` lines,
  module headers, `pub(super)` markers, the `impl` wrapper in `turn.rs`, one doc link target and rustfmt
  rewraps; all 452 lines that start inside a string literal are byte-identical.
- `cargo test -p goat2-host-skills --locked`: 57 passed, 0 failed; the `--list` names equal the `#[test]`
  names of the baseline files (57 of 57).
- `cargo clippy -p goat2-host-skills --tests --locked -- -D warnings`, `cargo check --workspace --all-targets
  --locked`, `cargo fmt --all --check`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`: all pass.
- C-Gate review (Codex `gpt-6.1-terra`, xhigh): PASS, no P0/P1; its one P3 (a doc link that lost scope in
  `roots.rs`) is fixed.

NOT RUN: macOS and Windows builds (no new `cfg` gates; the moved `cfg(unix)` / `cfg(windows)` blocks are
unchanged).

## Open Gaps

- `pnpm check:ratchets` reports `rust-file-lines-over-1000` and other ratchets below their ceiling; lowering
  them edits `scripts/ratchets.json`, which this lane does not touch.
- rustdoc's existing warning that `compress_path_with_home` links to the private `prompt_path` is unchanged.
