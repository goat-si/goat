# Split host-engines providers/mod.rs (R10, PART_HOT W3)

## Goal
Split `crates/goat2-host-engines/src/providers/mod.rs` (4,230 lines) into cohesive sibling modules with zero
behavior change, so every resulting production file is under 1,000 lines.

## Baseline & Audit Evidence
- Baseline `origin/goat2` `8051f3b8a5` (observed): `providers/mod.rs` 4,230 lines; ratchet
  `rust-file-lines-over-1000` 244/244; `cargo test -p goat2-host-engines -- --list` 140 tests.
- The bulk is one `impl Providers` block (about 2,570 lines) plus free helpers; no script references
  `providers/mod.rs` by path.

## Decisions
- Items sliced verbatim by line range (doc comments and attributes travel with their item) into
  `refresh.rs` (probing and refresh, 752), `instances.rs` (settings writes, homes, files, 697), `auth.rs`
  (sign-in and install, 642), `launch.rs` (routes, target, plan mode, 429), `usage.rs` (rate limits, 350),
  `entries.rs` (published list, 334); `mod.rs` keeps types, constants, `open` and accessors (838).
- Private items moved to a child are `pub(super)` and re-imported in `mod.rs`; public and crate paths are
  kept by `pub use`/`pub(crate) use`. `UsageProducer` fields are `pub(super)`.
- The three inline test modules moved to `retain_inventory_tests.rs`, `model_elsewhere_tests.rs` and
  `deadline_tests.rs`, still declared from `mod.rs`, so test paths are unchanged.
- Two moved `#[allow(clippy::...)]` lines gained trailing reason comments (discipline check).
- `scripts/ratchets.json` left untouched (parallel split lanes); the ratchet now reads 243/244.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r10_split_providers_mod` | R10 split lane | providers module split | code `8f381b59df` (2026-12-08), PR held for the release freeze |

## Verification Proofs
Observed at `8f381b59df` on Linux:
- `cargo fmt --check` -> exit 0; `cargo clippy -p goat2-host-engines -p goat2-host --all-targets -- -D warnings` -> exit 0.
- `cargo test -p goat2-host-engines` -> 139 + 1 passed, 0 failed; `-- --list` 140 tests, names identical to baseline.
- `pnpm run check:ratchets` -> pass, `rust-file-lines-over-1000` 243/244; `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- Line-multiset comparison of the original `mod.rs` against the new files (whitespace and `pub(super)`
  normalized): residual is only `mod`/`use` lines, `impl` wrappers, module docs, the two test path edits and rustfmt rewraps.
- Independent review (Codex gpt-6.1-terra, xhigh): VERDICT PASS, no P0/P1.

NOT RUN: Windows or macOS build (the only platform gates in moved code are two `cfg(unix)` blocks using std
items only); `cargo test --workspace`.

## Open Gaps
- P3: `crates/goat2-host-engines/src/providers/settings.rs` (1,115 lines, unchanged) is still over 1,000 lines.
