# PART_HOT W3-2: goat2-engine-sdk files under 1,000 lines

## Goal

Every production file in `crates/goat2-engine-sdk/src` drops to 1,000 lines or fewer with zero behavior change,
no new public API, unchanged public paths, unchanged log targets and unchanged test names.

## Baseline & Audit Evidence

- Baseline goat2 `81ba2a7125` (2026-12-09). Observed (`wc -l`): `helper.rs` 2,788 (inline `mod auth_tests` from
  line 2305), `pi/events.rs` 2,291 (one 1,410-line `impl Translator`, inline `mod retry_tests` and
  `mod no_raw_text_tests` from line 1699). Every other production file is under 1,000;
  `pi/session/dialog_lifecycle_tests.rs` (1,615) is a test file and stays as is.
- Observed: neither file has a `tracing` or `log` call, so no log target moves.

## Decisions

- `helper.rs` keeps the constants, `HelperEngine`, `HelperLaunch`, `HelperFactory` with its constructor impl,
  `AttachmentResolver`, the probe sanitizers and `Spawned`. Private child modules: `factory` (the
  `EngineFactory` impl, `Drop` and the session/auth spawn helpers), `auth` (sign-in flows), `session` (JSONL
  client, turn payloads, `EngineSession`) and `translator` (helper event projection).
- `pi/events.rs` keeps the types, free functions and the `Translator` methods from `new` to `translate`. The rest
  of the `impl` moves to `events/translate` (`translate_raw`), `events/redact` (scrubbing and delta holdback) and
  `events/requests` (retries, errors, requests, subagent snapshots). `super::failure` and `super::dialog` become
  `super::super::`.
- Inline test modules become child files with the same module names (`helper/auth_tests.rs`,
  `pi/events/retry_tests.rs`, `pi/events/no_raw_text_tests.rs`); they import what they used through `super::*`.
- Moved items, methods and fields are `pub(super)` only where another file of the same parent uses them, so nothing
  is visible outside `helper` or `pi::events` that was not before; `structured_question` keeps its reach with
  `pub(in crate::pi)`. `lib.rs` re-exports are unchanged.
- Code moved by exact line ranges. A sorted, whitespace-stripped line comparison against the baseline shows only
  imports, `mod` lines, visibility, file headers, the `super::super::` fixes and rustfmt rewraps.
- Result: `helper.rs` 466, `pi/events.rs` 507; largest new production module `helper/factory.rs` 637 lines.
  `scripts/ratchets.json` is left untouched so concurrent W3-2 lanes do not conflict.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w3-2-engine-sdk-split` | PART_HOT W3-2 lane | the two splits | `2fb06532c7` code (2026-12-09) |

## Verification Proofs

On code `2fb06532c7`, Linux, observed:

- `cargo test -p goat2-engine-sdk --locked`: 245 passed, 0 failed, 0 ignored. The `--list --include-ignored`
  output is identical to the baseline (244 test names).
- `node scripts/check-discipline.ts <merge-base> HEAD` (0 findings), `pnpm check:ratchets` (pass) and
  `python3 scripts/v1-lift.py --check` (0 problems).
- `cargo clippy -p goat2-engine-sdk --tests --locked -- -D warnings`, `cargo check --workspace --all-targets --locked`
  and `cargo fmt --all --check`: all pass.
- C-Gate review (Codex `gpt-6.1-terra`, xhigh) on `2fb06532c7`: PASS, no P0/P1. Its P2, intra-doc links in
  `helper/session.rs` broken by the move, is fixed together with two more the rustdoc run found (`helper.rs`
  `EngineFactory`, `helper/factory.rs` `withdraw_memory`, now pointing at `EngineSession::withdraw_memory`).
  `cargo doc -p goat2-engine-sdk --no-deps --document-private-items` now shows only three warnings on lines the move
  did not change (`process.rs` `text_busy_seam`, and the private-item links in the public `start_gated` docs of
  `helper/factory.rs` and `pi/session/factory.rs`). Inferred: those three warned before the split too; a baseline
  rustdoc run was not done.
- The final checks above were run again on the PR head (doc-link fix and this entry).

NOT RUN: macOS and Windows builds (no cfg-gated code in the moved files; fast CI covers Linux).

## Open Gaps

- `pi/session/dialog_lifecycle_tests.rs` (1,615 lines, test-only) is still over 1,000 lines.
- Lowering `rust-file-lines-over-1000` in `scripts/ratchets.json` is left to the ratchet owner.
