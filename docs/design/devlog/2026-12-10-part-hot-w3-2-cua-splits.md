# PART_HOT W3-2: three goat2-host-cua files under 1,000 lines

## Goal

Three production files in `crates/goat2-host-cua/src/cua` drop under 1,000 lines with zero behavior change, no new
public API and unchanged test module paths, and `rust-file-lines-over-1000` is lowered to the new measured count.

## Baseline & Audit Evidence

- Baseline goat2 `d0ae3f4e672` (2026-12-10). Observed: `rust-file-lines-over-1000` 219 / 219.
- Observed: `cua/leases.rs` 1,658 lines (inline `mod tests` from line 878), `cua/cursor_sync.rs` 2,040 (host cursor
  frame emitter 881-1123, inline `mod tests` from 1125), `cua/desktop/guards.rs` 1,636 (key resolution 55-205, inline
  `mod outcome_tests` and `mod policy_tests` from 1051).
- Inferred from reading code: outside the parent, only `desktop/input_plan.rs` imports `guards::resolve_key_press`;
  the tests reach no private item of the emitter block (they use `epoch()` and public frame fields only).

## Decisions

- Inline test modules become child files with the same module names (`leases/tests.rs`, `cursor_sync/tests.rs`,
  `desktop/guards/outcome_tests.rs`, `desktop/guards/policy_tests.rs`), so test names and private access are unchanged.
- `cursor_sync/host_frames.rs` holds `HostCursorFrame`, `FrameOutcome`, `HostCursorEmitter`, `HostCursorTransport`
  and the emit/forget helpers; `desktop/guards/keys.rs` holds key and modifier canonicalization. Both modules are
  private, and the parents re-export exactly the items that were `pub` before, at the same paths.
- A whitespace-insensitive line comparison against the baseline shows only the new headers, imports, `mod` and
  `pub use` lines, and one rustfmt line join with identical tokens.
- Result: `leases.rs` 879, `cursor_sync.rs` 887, `guards.rs` 907 lines; largest new production module 253 lines.
  `rust-file-lines-over-1000` ceiling 219 -> 216.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_part_hot_w3_2_cua` | PART_HOT W3-2 lane | the three splits and the ratchet | see PR (2026-12-10) |

## Verification Proofs

On the branch head (Linux): `cargo test -p goat2-host-cua` 731 passed, 0 failed, 10 ignored;
`cargo clippy -p goat2-host-cua --tests -- -D warnings` clean; `cargo check --workspace --all-targets --locked` ok;
`cargo fmt --all --check` ok; `pnpm check:ratchets` pass (216 / 216); `python3 scripts/v1-lift.py --check` 0 problems;
`node scripts/check-discipline.ts origin/goat2 HEAD` ok.

NOT RUN: macOS and Windows builds (the moved code has no new cfg gates; fast CI covers Linux).

## Open Gaps

- 216 production Rust files remain over 1,000 lines; in this crate `provision.rs`, `desktop/driver_replies.rs`,
  `private_mode.rs`, `driver.rs` and `desktop_apps.rs` are the largest next candidates.
