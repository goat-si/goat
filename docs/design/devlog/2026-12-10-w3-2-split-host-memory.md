# PART_HOT W3-2: split goat2-host-memory files over 1,000 lines

## Goal
Bring every production file in `crates/goat2-host-memory/src` under 1,000 lines as private
submodules, with no behavior change, every public and crate item at its old path, the same
tracing targets and the same test names.

## Baseline & Audit Evidence
Lane started from `origin/goat2` 9a7c49acb2 and was rebased cleanly onto f521c5a696 (no
upstream change in this crate). Observed non-test files over 1,000 lines: `memory/recall.rs`
3,087, `memory/model_manager.rs` 2,963, `memory/bot_notes.rs` 2,116, `memory/receipts.rs`
1,999, `memory/extract.rs` 1,760, `memory/watcher.rs` 1,603, `bot/notes.rs` 1,271,
`memory/mcp.rs` 1,229. No script, `include_str!`, `#[path]` or `module_path!` names these
files; `scripts/v1-lift.d` does not reference the crate. `memory/service/tests.rs` and
`memory/dream/tests.rs` are test files (outside the production ratchet) and were left as is.

## Decisions
- Inline `#[cfg(test)] mod tests { }` blocks moved to sibling `<module>/tests.rs`, so test
  paths (`<module>::tests::<name>`) are unchanged. Lines were dedented only outside string
  literals; the 28 multi-line literal lines in `bot_notes` tests are byte-identical.
- `recall/tests.rs` and `model_manager/tests.rs` moved their fake backends and mock sources
  into `tests/support.rs` (helpers only, no test functions) to stay under 1,000 lines.
- New private children: `recall/{terms,backend,enrich,render}`,
  `model_manager/{manifest,source,download,metered}` (`download` holds a second
  `impl BekkoModelManager`), `bot_notes/{tokenize,migrate,index}`,
  `receipts/{persist,scrub,entries}` (two extra `impl TurnMemoryReceiptStore` blocks),
  `extract/{shard,filters}`, `watcher/scan`, `bot/notes/select`. `mcp.rs` only lost its tests.
- Moved `pub` items are re-exported with `pub use self::<child>::...`; items used across the new
  files are `pub(super)`. `super::dream` in moved code became `crate::memory::dream`.
- The six tracing calls that moved into a child carry `target: "<old module path>"`
  (`goat2_host_memory::memory::{bot_notes,receipts,watcher}`), so `GOAT2_LOG` filters match as before.
- `scripts/ratchets.json` untouched.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/7f85a0b1 | W3-2 host-memory lane | this split | see PR (2026-12-10), open |

## Verification Proofs
Observed: `cargo test -p goat2-host-memory -- --list` lists the same 254 names before (9a7c49acb2)
and after. A multiset comparison of code lines (original 8 files against all resulting files,
ignoring imports, `mod` lines, blank lines, module docs and `pub(super)`) differs only by rustfmt
reflow, the impl and tests wrappers, the `crate::memory::dream` path and the tracing targets.
Three timing-sensitive tests (`memory::watcher::tests::live_watcher_*` x2,
`memory::dream::pressure_tests::red_first_l1_write_triggers_a_pressure_dream`) fail
intermittently on a loaded build Mac; on unmodified 9a7c49acb2 the same three failed in 2 of 3 runs.
Full gate results on the final SHA are in the PR description.
Review: Codex gpt-6.1-terra xhigh, round 1, no P0/P1 findings.
