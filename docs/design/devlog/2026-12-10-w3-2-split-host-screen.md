# PART_HOT W3-2: split goat2-host-screen production files

## Goal
Bring every production (non-test) file in `crates/goat2-host-screen/src` to 1,000 lines or fewer as
submodules, with no behavior, public path, tracing target or test-name change.

## Baseline & Audit Evidence
Baseline `origin/goat2` f521c5a696 (branch rebased onto 5bf0eea627 before review). Observed sizes of
the files over 1,000 lines: `screen/relay.rs` 3,008, `screen/win_sandbox.rs` 2,901,
`screen/supervisor.rs` 2,627, `screen/tabs.rs` 2,281, `screen/journal.rs` 2,137,
`screen/phone_engine.rs` 1,666, `screen/live_frames.rs` 1,639, `screen/live_control.rs` 1,548,
`cursor/phases.rs` 1,449, `screen/app_port.rs` 1,118. The last three were under 1,000 production lines
plus inline tests. Files that are already test files (`tabs/tests.rs`, `phone_port_tests.rs`, ...) are
out of scope. `scripts/ratchets.json` names none of these files.

## Decisions
- Inline `mod tests` blocks moved to `<module>/tests.rs` (relay, win_sandbox, supervisor, journal,
  live_frames, live_control, cursor/phases, app_port) and supervisor's second test module to
  `supervisor/phone_target_metadata_tests.rs`; module names and test paths are unchanged. The moved
  `app_port` tests' `include_str!` of the cell prelude gained one `../` (same file). Dedent left lines that
  start inside multi-line string literals untouched.
- Inherent `impl` blocks moved whole into children: `relay/tab_relay.rs` (`impl TabRelay`),
  `supervisor/supervisor_impl.rs` (`impl Supervisor`), `journal/steps.rs` (KV, lineage, replay and record
  methods of `CellJournalStore`), `live_frames/worker.rs` (capture worker), `phone_engine_handlers.rs`
  (handler methods; `#[path]` sibling like the existing phone engine children) and
  `phone_engine_support.rs` (free helpers). `relay::fake` became `relay/fake.rs`.
- `win_sandbox::platform` (Windows only) became `win_sandbox/platform.rs` with children `profiles`, `spawn`
  and `acl`. `OwnedSid`, `LocalFree` and `LocalMemGuard` stay in the root because root code builds them;
  every public item of the children is re-exported by name, so all `platform::<item>` paths
  (`child.rs`, the tests, `goat2-host-core`'s `start_time_probe`) are unchanged.
- `tabs.rs`: `TabMethod` moved to `tabs/method.rs` (re-exported at its old visibility). The per-method
  request `match` inside `call_impl` (1,228 lines, no `.await` or `?`) became two synchronous helpers,
  `tabs/request_input.rs` and `tabs/request_page.rs`, that return
  `Result<ScreenTabRequest, (Value, bool)>`; each `return reply` became `return Err(reply)` and the four
  locals the arms set are passed as `&mut`. `call_impl` routes the same method groups and keeps its
  `unreachable!("handled above")` arm; each helper ends with an unreachable arm for methods it is
  never given.
- Children `use super::*`; moved private items became `pub(super)`, moved `pub(super)` items became
  `pub(in <grandparent>)`, and moved `super::` paths became `super::super::`.
- Moved `tracing` calls without a target now name the original module path as `target:`
  (`win_sandbox::platform`, `phone_port::engine`), so log lines and `GOAT2_LOG` filters are identical.
- Moved `too_many_arguments` allows carry a reason comment for the discipline check.
- `scripts/ratchets.json`, `goat2-host-core`, `apps/` and `pen/` untouched.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_w3-2-split-host-screen | W3-2 lane | this split | see PR (2026-12-10), open |

## Verification Proofs
Observed on macOS (aarch64): `cargo test -p goat2-host-screen` 410 passed, 1 ignored, doc test 1
passed; `cargo test -p goat2-host-screen -- --list` gives the same 411 unit and 1 doc test names
before and after. Also clean: `cargo clippy -p goat2-host-screen --tests -- -D warnings`,
`cargo check --workspace --all-targets --locked`, `cargo fmt --all --check`, `pnpm check:ratchets`,
`python3 scripts/v1-lift.py --check` (0 problems), `node scripts/check-discipline.ts origin/goat2 HEAD`
(0 findings). Every moved test file matches its source block after whitespace normalization except
the one `include_str!` path and rustfmt rewraps.
NOT RUN: Windows build locally (no Windows target on the build host; `win_sandbox/platform*` was
checked by reading and is covered by the Fast Windows Rust check in CI), full CI (`scripts/ci-full.sh`).

## Open Gaps
None known.
