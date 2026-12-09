# Host-ports large-file split (PART_HOT W3-2)

## Goal

The largest Rust files in `crates/goat2-host-ports/src` are split into cohesive private
submodules of at most 1000 lines each, with no behavior change and no public path change.

## Baseline & Audit Evidence

Baseline `origin/goat2` `2ded46dda8d`. Observed (`wc -l`): `api.rs` 2224, `mcp/keys.rs` 2196,
`terminal/ws.rs` 1988, `control/settings.rs` 1807, `scheduled_tasks/store.rs` 1371,
`forge/ws.rs` 1312.

## Decisions

- `api.rs` is left as is: it is the `WsHost` and `McpHost` trait definitions, and `McpHost` alone
  is about 1330 lines. A trait body cannot span files, and supertraits or moved default bodies
  would change what implementors must write. The A-Gate review agreed.
- `mcp/keys.rs` (2196) becomes `keys.rs` (769, production) plus `keys/windows.rs`,
  `keys/tests.rs` and `keys/windows_tests.rs`; the module names, `cfg` gates and the
  `mod windows` doc comment stay on the declarations in `keys.rs`.
- `terminal/ws.rs` (1988) becomes `ws.rs` (788) plus `ws/output.rs` (one subscription's output
  stream: `exit_frame`, `Out`, `AfterLoss`, `wait_for_new_shell`, `final_reason`, `stream`),
  `ws/tests.rs` and `ws/windows_env_tests.rs`. `Out`, its fields and `stream` are `pub(super)`
  so `handle` and the tests still build them; nothing public moved.
- Moved bodies were dedented except lines that start inside a string literal, so the PowerShell and
  C# raw strings in `keys/windows_tests.rs` are byte-identical.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w3-2-host-ports-split` | PART_HOT W3-2 | the split above | `8ccb7212b29` code (2026-12-10) |

## Verification Proofs

On `8ccb7212b29`, observed:

- Rebuilding each original file from the new pieces matches `origin/goat2` apart from imports and
  two rustfmt rewraps; the C-Gate review confirmed this with its own literal-aware comparison.
- `cargo test -p goat2-host-ports --locked`: 186 + 1 passed, 0 failed; the moved test modules ran
  every test they declare (keys 9 of 9, terminal ws 15 of 15).
- `cargo clippy -p goat2-host-ports --tests --locked -- -D warnings`,
  `cargo check --workspace --all-targets --locked`, `cargo fmt --all --check`,
  `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`: all pass.
- A-Gate and C-Gate (Codex `gpt-6.1-terra`, xhigh): PASS, no P0/P1/P2.

NOT RUN: Windows compile and tests of `keys/windows.rs`, `keys/windows_tests.rs` and
`ws/windows_env_tests.rs` (no Windows target on the Linux build host; reviewed statically, left to
the Windows cross-check).

## Open Gaps

- `api.rs`, `control/settings.rs`, `scheduled_tasks/store.rs` and `forge/ws.rs` are still over
  1000 lines; `api.rs` needs a trait-shape decision before it can shrink.
- `pnpm check:ratchets` reports five ratchets below their ceiling; lowering them edits
  `scripts/ratchets.json`, which this lane does not touch.
