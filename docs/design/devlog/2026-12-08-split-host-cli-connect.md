# Split goat2-host-cli connect.rs into topic modules (PART_HOT W3)

## Goal
`crates/goat2-host-cli/src/connect.rs` (3,964 lines, 2,246 of them production) becomes a small
dispatch root plus topic submodules under `crates/goat2-host-cli/src/connect/`, every production file
under 1,000 lines, with zero behavior change and every public path (`goat2_host_cli::connect::*`,
re-exported as `goat2_host::connect::*`) unchanged.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `c31eb00a89` (observed, 2026-12-08).
- No ratchet or allowlist script names `connect.rs` by path (observed: `rg` over `scripts/`, `docs/structure/`).
  `docs/PROVENANCE.md` names `crates/goat2-host-cli/src/connect.rs`, which still exists as the module root.
- `crates/goat2-host/src/connect/mod.rs` re-exports with `pub use goat2_host_cli::connect::*`, so the public
  surface is whatever `connect.rs` exports at its root (inferred from code).

## Decisions
- Layout (lane): `connect.rs` keeps the module docs, invite TTL constants, `COMPROMISED_ROTATION_WARNING`,
  `ConnectCommand` and its redacting `Debug`, and `execute`/`execute_with_transport`. Submodules:
  `pen_control` (timeouts, transport, socket call, error/result mapping), `validate` (argument and reply
  field validation), `account` (local state file, Pen account parsing and merge), `status` (status,
  legacy report, relay mode), `mesh` (invite, join, leave, revoke), `login` (login, redeem), `logout`
  (logout, delete account, unbind), and `tests` (the former inline test module).
- Code bodies move verbatim. The only edits are imports, `pub(super)` on items another connect
  module or the tests use, and rustfmt reflow. Public items are re-exported with `pub use` at the root.
- `scripts/ratchets.json` ceilings stay unchanged (coordinator: parallel split lanes land together).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r19_split_cli_connect` | r19 split lane | this split | see lane report (2026-12-08) |

## Verification Proofs
On the split tree (observed, 2026-12-08):
- `cargo fmt --check` -> clean.
- `cargo clippy -p goat2-host-cli -p goat2-host --all-targets -- -D warnings` -> exit 0.
- `cargo test -p goat2-host-cli -- --list` -> 85 tests, sorted list identical to the baseline list.
- `cargo test -p goat2-host-cli` -> 85 passed, 0 failed.
- `pnpm run check:ratchets` -> pass; `rust-file-lines-over-1000` 243 against ceiling 244 (one fewer file).
- Item-by-item comparison of the 65 production items, whitespace-insensitive and ignoring `pub(super)`:
  all present; only differences are trailing commas rustfmt added to three wrapped signatures. Test
  bodies differ only by rustfmt reflow after the one-level dedent.

NOT RUN: full workspace `cargo test`, Windows/Linux builds (no platform-specific code moved besides the
existing `#[cfg(unix)]` block in `save_local_account_state`, kept verbatim).

## Open Gaps
- None for this slice. PR opening waits for the coordinator to lift the release freeze.
