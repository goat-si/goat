# ACP Recovery Split, Deduplication, and Engine Teardown Cleanup

## Goal
Shrink `crates/goat2-engine-acp/src/agents/antigravity_recovery.rs` below the 1,000-line production ratchet ceiling (1,216L -> 696L) and deduplicate `ToolState::is_mcp_tool_call`, hyphenated UUID validation, `non_empty`, `shared_teardown::stop_inner`, and `shared_subagent_idle` inside `goat2-engine-acp`, keeping strict file disjointness from sibling ACP deduplication lanes.

## Baseline & Audit Evidence
- Baseline commit: `4667088624` (`origin/goat2`, 2026-12-29).
- Observed before edits:
  - `crates/goat2-engine-acp/src/agents/antigravity_recovery.rs` was 1,216 lines (above the `rust-file-lines-over-1000` ceiling) with inline `#[cfg(test)] mod tests` (`:806-1216`), duplicate `collect_json_strings` (`:602-630`, identical to `crate::usage_limit::collect_json_strings`), and hand-rolled `days_in_month` + calendar validation in `is_valid_rfc3339_timestamp` (`:715-804`).
  - `_meta.is_mcp_tool_call == true` checks were duplicated in `antigravity_protocol/background.rs` (`is_mcp_tool`), `antigravity_protocol/permissions.rs`, `antigravity_subagent.rs` (3 sites), and `antigravity_workflow.rs`.
  - Hyphenated 36-byte ASCII UUID checks were duplicated between `antigravity_subagent.rs::is_hyphenated_uuid` and `grok_tools.rs` (`UUID_ONLY` regex + `is_uuid`, also imported by child `grok_tools/notices.rs` via `use super::*`).
  - `grok_model.rs::non_empty` duplicated `grok_tools.rs::non_empty`.
  - `engine/shared_teardown.rs` duplicated teardown setup between `stop_inner` and `force_stop`.
  - `engine/shared_subagent_idle.rs` duplicated the `state.subagents.child_idle(...)` loop between `discovered_idle` and `bound_idle`.

## Decisions
1. **RFC 3339 validator delegation (`antigravity_recovery.rs`)**: Delegated calendar/timezone parsing in `pub(crate) fn is_valid_rfc3339_timestamp` to `goat2_usage::time::parse_rfc3339_ms` while preserving exact legacy strictness via explicit guards: `(20..=40).contains(&bytes.len())`, `bytes[16] == b':'` (seconds required, rejecting `YYYY-MM-DDTHH:MM+09:00`), `&bytes[0..4] >= b"1970".as_slice()` (year `1970..=9999`), and `&bytes[11..13] != b"24"` (rejecting ISO-8601 `24:00:00` midnight). Signature preserved for sibling Lane 3 compatibility.
2. **UUID deduplication without touching out-of-scope `grok_tools/notices.rs`**: Added `pub(super) fn is_hyphenated_uuid` in `crates/goat2-engine-acp/src/agents/mod.rs`, deleted `antigravity_subagent::is_hyphenated_uuid` and `grok_tools::{UUID_ONLY, is_uuid}`, and bound `use super::is_hyphenated_uuid as is_uuid;` in `grok_tools.rs` so child `grok_tools/notices.rs` compiles untouched with zero duplicate definitions.
3. **`ToolState::is_mcp_tool_call` (`items/mod.rs`)**: Added `pub fn is_mcp_tool_call(&self) -> bool` on `ToolState`, deleted `antigravity_protocol/background::is_mcp_tool` and its re-export in `antigravity_protocol.rs`, and migrated all in-scope callers (`background.rs`, `permissions.rs`, `antigravity_subagent.rs`, `antigravity_workflow.rs`).
4. **Teardown unification (`engine/shared_teardown.rs`)**: Parameterized `stop_inner` with `ShutdownMode { Graceful { planned_idle: bool }, Force }`. Preserved `closing.store(true)` before `stopping.swap(true)` for `Force` vs `stopping.compare_exchange(false, true)` before `closing.swap(true)` for `Graceful`, preserved `idle_reclaimed.remove` on lost race when `!planned_idle`, preserved `!was_closing && !terminals_running && !mcp_in_flight && child_alive_before_stop`, and kept `stderr_tail()` capture gated to `Graceful`.
5. **Subagent idle unification (`engine/shared_subagent_idle.rs`)**: Chained `discovered_idle` filtered by `accepted_binds` with `bound_idle` into one `state.subagents.child_idle(...)` loop preserving exact execution order.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/acp-dedup-recovery-and-teardown` | ACP dedup lane | `goat2-engine-acp` recovery split, MCP/UUID/`non_empty` dedup, teardown & idle unification | `85f6b83914` (code commit, reviewed & approved) + devlog update (2026-12-29) |

## Verification Proofs
Observed on commit `85f6b83914`:
- `scripts/disk-preflight.sh`: PASS (0 warnings, kache 2.4.0 ok).
- `cargo fmt --all -- --check`: PASS.
- `cargo clippy --locked --all-targets -p goat2-engine-acp -- -D warnings`: PASS (0 warnings).
- `cargo test --locked -p goat2-engine-acp`: PASS (967 unit tests + all integration suites passed, 0 failed).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: `0`.
- `pnpm check:ratchets`: PASS (`rust-file-lines-over-1000` dropped from 118 ceiling to 115; ratchets baseline untouched per file-disjointness scope).
- `python3 scripts/check-layers.py --manifests`: PASS (80 crates, 0 without a layer, 0 layer violations).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (`discipline: 0 finding(s)`).
- Line count check: `antigravity_recovery.rs` = 696 lines; every modified production `.rs` file <= 1,000 lines.
- Replacement check (`git grep`): 0 remaining consumers of all replaced/deleted in-scope symbols (`antigravity_protocol/background::is_mcp_tool`, `antigravity_recovery::collect_json_strings`, `antigravity_recovery::days_in_month`, `antigravity_subagent::is_hyphenated_uuid`, `grok_tools::UUID_ONLY`, `grok_tools::is_uuid`, `grok_model::non_empty`).
- Independent Pre-PR Review (Round 1, Codex `anthropic/claude-opus-5-6` `high`, source-only review on `85f6b83914`): **`APPROVED (0 P0/P1)`**, 0 P2, 3 P3 (devlog accuracy & out-of-scope follow-ups documented below).
- `NOT RUN:` `cargo test --workspace` (scoped crate test run per worktree rules; Fast CI runs workspace checks on PR).

## Open Gaps / Out-of-Scope Follow-Ups
Out-of-scope duplicates noted during replacement audit and Opus 5.6 review (intentionally untouched for strict file disjointness with sibling ACP lanes; candidates for a small follow-up once this batch lands):
- `crates/goat2-engine-acp/src/agents/antigravity_transcript.rs:97` (`fn is_uuid`, also used by `antigravity_transcript/swarm.rs:4` and `antigravity_transcript/child_discovery.rs:24`) can delegate to `super::is_hyphenated_uuid`.
- `crates/goat2-engine-acp/src/agents/grok_media.rs:55-60` and `crates/goat2-engine-acp/src/computer_use.rs:114` can use `ToolState::is_mcp_tool_call()`, and `crates/goat2-engine-acp/src/mcp_tool.rs:373,474` repeat the raw meta check.
- `crates/goat2-engine-acp/src/probe_grok.rs:74` has an identical `non_empty` helper.
