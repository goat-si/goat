# Split goat2-engine-sdk pi/session.rs (R14-SPLIT-PI-SESSION)

## Goal
Split `crates/goat2-engine-sdk/src/pi/session.rs` (4083 lines) into topic child modules with zero behavior
change so every production file is under 1000 lines (PART_HOT W3 continuation).

## Baseline & Audit Evidence
- Baseline `75ade9b03c` (observed): `pi/session.rs` 4083 lines, of which the `dialog_lifecycle_tests`
  module is 1616 lines; `cargo test -p goat2-engine-sdk -- --list` lists 241 tests.
- Path consumers (observed): `pi/probe.rs` and `pi/text_generation.rs` import `session::{base_launch, spawn,
  call_reason, Client, PiProfile, PiFactory}`; no ratchet or allowlist script names `pi/session.rs`
  (only lane docs cite old line numbers).

## Decisions
- `session.rs` keeps imports, constants and every shared type (`Shared`, `Client`, `PiSession`,
  `PiFactory`, `PiProfile`, `UiRequest`, ...) so child modules read private fields unchanged.
- Children: `prompt.rs` (compaction, start-ack watchdog, prompt payload, settlement probes), `pump.rs`
  (inbound pump, `spawn`), `factory.rs` (skill/plan-mode launch helpers, `base_launch`, `impl
  EngineFactory`), `engine.rs` (`impl EngineSession`, steer helpers), `turn_control.rs` (`impl PiSession`),
  `dialog_lifecycle_tests.rs` (the test module, same module path so test names are unchanged).
- Code is sliced verbatim by line range. Only edits: `pub(super)` on items crossing files,
  `pub(in crate::pi)` on `spawn`/`base_launch` (re-exported `pub(super)` from `session`),
  `super::{probe,failure,text_generation}::` -> `crate::pi::...::`, one explicit test import line, rustfmt
  rewrapping after the test dedent. `scripts/ratchets.json` is untouched (parallel split lanes).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r14_split_pi_session` | r14 split lane | pi/session.rs split | see origin report (2026-12-08) |

## Verification Proofs
Observed on base `75ade9b03c`:
- Line counts after: session.rs 486, engine.rs 531, pump.rs 511, factory.rs 467, prompt.rs 267,
  turn_control.rs 241, dialog_lifecycle_tests.rs 1615 (test file, outside the production ratchet).
- `cargo test -p goat2-engine-sdk -- --list`: 241 before, 241 after, sorted lists identical.
- `cargo test -p goat2-engine-sdk` -> 0 failed; `cargo clippy -p goat2-engine-sdk -p goat2-host --all-targets -- -D warnings` -> exit 0;
  `cargo fmt --check` -> exit 0.
- Normalized line-multiset diff (visibility prefixes, `crate::pi::` paths and indentation stripped) against
  the original shows only module plumbing and rustfmt rewraps.
