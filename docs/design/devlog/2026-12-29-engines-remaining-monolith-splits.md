# Remaining 6 Engine Monolith Splits (`<= 1,000` lines)

## Goal

Decompose the remaining 6 production Rust monoliths over 1,000 lines across `goat2-engine-codex`,
`goat2-engine-opencode`, and `goat2-engine-acp` (6,945 total lines) into focused submodules
(`<= 1,000` lines each), eliminating intra-module copy-paste duplication while preserving 100% of
security, approval, session-routing, redaction, isolation, and shutdown invariants and requiring 0
edits outside the 6 target module scopes.

## Baseline & Audit Evidence

- **Baseline commit:** `4bc33b8cce` (`origin/goat2`, 2026-12-29).
- **Pre-split line counts (observed):**
  - `crates/goat2-engine-codex/src/realtime.rs`: 1,160 lines
  - `crates/goat2-engine-codex/src/engine/start.rs`: 1,038 lines
  - `crates/goat2-engine-codex/src/engine/actor_internal.rs`: 1,011 lines
  - `crates/goat2-engine-opencode/src/v2/session/route.rs`: 1,068 lines
  - `crates/goat2-engine-acp/src/engine/approval_prompt.rs`: 1,365 lines
  - `crates/goat2-engine-acp/src/engine/shared_requests.rs`: 1,303 lines
  - Total: 6,945 lines (`rust-file-lines-over-1000`: 117 / 118 ceiling before split).
- **Allowlist & vault-fence audit (observed via `rg` on `scripts/`, `.github/`, and `crates/goat2-host/tests/vault_fence_starts.rs`):**
  - 0 of the 6 target files are allowlist-pinned in `vault_fence_starts.rs`, `scripts/lib/ratchet-source.ts`, `scripts/lib/ratchet-windows-spawns.ts`, or `scripts/lib/mcp-catalog-codegen.ts`.
  - No process-spawn sites were added or moved across allowlisted files.

## Decisions

1. **Preserve external module surfaces 100%:** Every split keeps its root `.rs` module path and
   re-exports all public / `pub(crate)` / `pub(super)` items with identical visibility so 0 external
   modules or crates need edits.
2. **Module decomposition (all resulting files `<= 724` lines):**
   - `crates/goat2-engine-codex/src/realtime.rs` (33L) -> `realtime/protocol.rs` (341L),
     `realtime/bridge.rs` (504L, extracted `spawn_event_pump`), `realtime/tests.rs` (325L).
   - `crates/goat2-engine-codex/src/engine/start.rs` (465L, reused `instance_key`) ->
     `engine/start/config.rs` (191L), `engine/start/open_thread.rs` (403L, extracted
     `emit_diagnostic`).
   - `crates/goat2-engine-codex/src/engine/actor_internal.rs` (224L, extracted `drain_inbound` and
     `begin_guarding`) -> `engine/actor_internal/goal.rs` (516L, extracted `take_matching_hold` and
     `has_adopted_host_turn`), `engine/actor_internal/turn_dispatch.rs` (334L).
   - `crates/goat2-engine-opencode/src/v2/session/route.rs` (422L, extracted `route_request_event`)
     -> `route/children.rs` (256L, extracted `matching_subagent_tool_ids` and
     `finish_or_wait_detached`), `route/terminal.rs` (199L), `route/tools.rs` (239L).
   - `crates/goat2-engine-acp/src/engine/approval_prompt.rs` (724L, extracted
     `ApprovalPresentation::simple`, `push_redacted_target_paths`, `build_command_approval`,
     `build_file_approval`, unified 5 repeated `build_unavailable_command` call sites) ->
     `approval_prompt/command.rs` (250L), `approval_prompt/paths.rs` (289L, extracted
     `collect_move_endpoint` and `collect_path_value`), `approval_prompt/tests.rs` (124L).
   - `crates/goat2-engine-acp/src/engine/shared_requests.rs` (341L, extracted
     `respond_disabled_request` and `emit_proposed_plan`) -> `shared_requests/permission.rs` (655L,
     preserving all three STEER-01 lock scopes verbatim), `shared_requests/answer.rs` (178L),
     `shared_requests/tests.rs` (126L).
3. **Do not touch `scripts/ratchets.json` in this feature PR:** Per exact write scope and Stage 1
   Batch/Train policy, `scripts/ratchets.json` stays untouched here so parallel split lanes do not
   conflict; `pnpm check:ratchets` confirms the count dropped by 6 (`117 -> 111 / 118`) and the
   coordinator/train can lower ceilings cleanly after batching.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/engines-remaining-monolith-splits` | `thr_23594371268647fbb03dfee9e500798e` | Split remaining 6 monoliths across `goat2-engine-{codex,opencode,acp}` + devlog | `3c584e21e7` (code splits, 2026-12-29); devlog follow-up commit on same branch |

## Verification Proofs

Observed on `3c584e21e7` (and re-verified after adding this devlog):

- `scripts/disk-preflight.sh` -> exit 0 (`dev-machine-check: ok, kache 2.4.0`).
- `cargo fmt --all -- --check` -> exit 0.
- `cargo clippy --locked --all-targets -p goat2-engine-codex -p goat2-engine-opencode -p goat2-engine-acp -- -D warnings` -> exit 0 (0 warnings, 0 errors).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-codex -p goat2-engine-opencode -p goat2-engine-acp` -> exit 0 (all unit & integration suites passed, 0 failures; including 982 ACP lib tests, 260 Codex lib tests, 654 OpenCode lib tests, plus all integration binaries).
- `pnpm check:ratchets` -> exit 0 (`rust-file-lines-over-1000`: `111 / 118`, clearing all 6 target files; `rust-production-unwrap-expect`: `1222 / 1610`).
- `python3 scripts/check-layers.py --manifests` -> exit 0 (`80 crates, 0 without a layer, 0 layer violations`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`discipline: 0 finding(s)`).
- `.dSYM` check (`ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`) -> `0`.
- `git diff --stat -- crates/goat2-host-core/src` -> empty (`0` lines).
- Replacement check (`rg` across all 3 crates) -> 1 definition per extracted helper, 0 duplicate copies left behind.
- **Cross-Model Pre-PR C4 Review (Round 1, reported by independent Codex `anthropic/claude-opus-5-6` `high` reviewer on `3c584e21e7`):** **PASS — 0 P0, 0 P1, 0 P2, 2 P3** (P3-1: ratchet ceiling not lowered in `scripts/ratchets.json`, intentional per write scope; P3-2: missing devlog entry, resolved by this file). Confirmed all ACP lock scopes (STEER-01), TOCTOU checks, redaction order, Codex shutdown/isolation/process cleanup, and OpenCode error classification/cancellation invariants preserved.

**NOT RUN:**
- Whole-workspace `cargo test --workspace` (including `goat2-host` integration tests such as `vault_fence_starts`, verified unchanged by `rg` allowlist audit; covered by `ci:train` / PR CI).
- Linux and Windows cross-OS builds (covered by GitHub Actions CI).
- Live provider runtime sessions (pure structural refactor with zero wire/behavior changes).

## Open Gaps

- **P3 (deferred to coordinator / `ci:train`):** Lower `rust-file-lines-over-1000` ceiling in `scripts/ratchets.json` via `node scripts/check-ratchets.ts --lower` once the batch of monolith-split PRs lands together.
