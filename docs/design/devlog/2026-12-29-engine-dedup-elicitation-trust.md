# Engine Dedup: MCP Elicitation, WorkspaceTrust, Safe Failures, `now_ms`, and Dead Wrappers

## Goal
Eliminate duplicated cross-engine infrastructure across `goat2-engine-api`, `goat2-engine-codex`,
`goat2-engine-claude`, `goat2-engine-sdk`, `goat2-engine-opencode`, and `goat2-host-engines` while
preserving fail-closed security invariants and clean provider extensibility:
1. Unify the 3 identical `WorkspaceTrust` definitions (`codex`, `claude`, `sdk`) into
   `goat2-engine-api` with redacted `Debug` (`"WorkspaceTrust"` only, zero path leakage), deleting
   all 3 local `workspace_trust.rs` copies. (Note: `crates/goat2-engine-acp/src/agents/skill_access.rs:12`
   retains its own `WorkspaceTrust` intentionally because it adds a default "no answer" state,
   `refuses`, and `for_scan`, and is outside this lane's scope.)
2. Unify MCP form-elicitation projection (`mcp_elicitation_form_questions`), default extraction
   (`mcp_elicitation_default_content`), and fail-closed scalar coercion
   (`mcp_elicitation_answers_to_content`) in `goat2-engine-api`, reused by Claude and Codex.
3. Share `SafeFailureCategory`, `SafeFailure`, `safe_failure`, and `usage_limited_event` in
   `goat2-engine-sdk`, reused across Muse and OpenCode.
4. Reuse `goat2_engine_api::now_ms` in place of 3 local definitions/wrappers, and delete dead
   re-export wrappers `crates/goat2-engine-sdk/src/muse/usage.rs` and
   `crates/goat2-engine-codex/src/usage.rs` with all callers migrated to `goat2_usage::*`.

## Baseline & Audit Evidence
- Baseline commit on `origin/goat2`: `51d05d16507594844e6505b38eb311d204bf5b93` (2026-12-29).
- Observed before edits:
  - 3 verbatim `WorkspaceTrust` definitions: `crates/goat2-engine-codex/src/workspace_trust.rs`,
    `crates/goat2-engine-claude/src/workspace_trust.rs`, and
    `crates/goat2-engine-sdk/src/workspace_trust.rs` (only Claude implemented redacted `Debug`).
  - Duplicated MCP elicitation form-question projection and scalar coercion across
    `crates/goat2-engine-claude/src/engine/requests.rs:142-291` and
    `crates/goat2-engine-codex/src/approvals/elicitation.rs:306-434`.
  - Duplicated `safe_failure` (4 core failure categories) across
    `crates/goat2-engine-sdk/src/muse/failure.rs:260-288` and
    `crates/goat2-engine-opencode/src/common/failures.rs:264-295`, and duplicated `usage_limited`
    event emission across `crates/goat2-engine-sdk/src/translator.rs:64-85` and
    `crates/goat2-engine-opencode/src/sink.rs:320-340`.
  - 3 local `now_ms` helpers/wrappers: `crates/goat2-engine-codex/src/engine.rs:734`,
    `crates/goat2-engine-codex/src/auth_flows.rs:87`, and
    `crates/goat2-host-engines/src/providers/account_select.rs:23`.
  - 2 dead re-export wrappers: `crates/goat2-engine-sdk/src/muse/usage.rs` (3 internal callers) and
    `crates/goat2-engine-codex/src/usage.rs` (10 internal/test callers, 0 external crate callers).
  - Pre-existing host/test observations on `51d05d16507594844e6505b38eb311d204bf5b93` (unrelated to
    this branch):
    - `crates/goat2-engine-claude/src/probe/closed_network.rs:48-66` reads `~/.claude/settings.json`
      when `CLAUDE_CONFIG_DIR` is unset, causing 8 fake-CLI probe tests to fail on hosts with proxy
      settings unless `CLAUDE_CONFIG_DIR` is isolated (all 309/309 pass with `CLAUDE_CONFIG_DIR`
      isolated).
    - `crates/goat2-engine-sdk/src/muse/cli_path_tests.rs:49-75`
      (`muse_pin_auth_protocol_and_post_init_failures_are_terminal`) fails pre-existingly since
      `c2aeb377b0` (#7648) added parallel `skills::discover(&pinned, None)` in `muse/probe.rs:169`.
    - `crates/goat2-engine-sdk/tests/muse_native_session.rs:170`
      (`streamed_items_and_turn_completion_cross_the_public_api`) failed when `"file"` was split
      across redactor holdback chunks (`"fil"` + `"e"`), untouched by this branch.

## Decisions
- Placed `WorkspaceTrust` in `crates/goat2-engine-api/src/lib/session_spec.rs` and MCP elicitation
  helpers in `crates/goat2-engine-api/src/lib/session.rs` (both already `pub use *` from
  `crates/goat2-engine-api/src/lib.rs`, avoiding any edit to `lib.rs` and keeping sibling dedup
  lanes conflict-free).
- Kept `pub use goat2_engine_api::WorkspaceTrust;` only at the roots of `goat2-engine-codex`
  (imported by `crates/goat2-host-engines/src/engine/codex.rs` and integration tests) and
  `goat2-engine-claude` (imported by integration test `tests/skill_ancestors.rs`). Removed the
  unused root re-export from `goat2-engine-sdk` after migrating `muse/msp_tests/skills.rs` directly
  to `goat2_engine_api::WorkspaceTrust`.
- Unified `mcp_elicitation_form_questions` with whole-schema rejection when any property entry is
  not a JSON object (addressing Opus 5.6 R1 P2 so broken mixed schemas are never partially
  projected with silently dropped fields), blank `fallback_message` -> `header` fallback, empty
  `enum`/`oneOf` on `boolean` -> `Yes`/`No`, and fail-closed scalar coercion (`"maybe"`, `"1.5"`
  for integer, `"NaN"`/`"inf"` for number stay verbatim). Codex `form_response` also fails closed to
  `{"action":"cancel"}` when `form(raw)` rejects the schema.
- Placed `SafeFailureCategory`, `SafeFailure`, `safe_failure`, and
  `usage_limited_event(event, normalize_reset_at)` in `crates/goat2-engine-sdk/src/lib.rs` so
  OpenCode preserves `parse_explicit_reset_at` timezone safety and its `SchemaEnforcement` variant
  without modifying any `v1/*` or `v2/*` files.
- Migrated all callers of deleted `codex/src/usage.rs`, `sdk/src/muse/usage.rs`, and
  `account_select::now_ms` directly to `goat2_usage::*` and `goat2_engine_api::now_ms` (0 remaining
  consumers). Note: `crates/goat2-engine-codex/src/engine/actor_internal.rs` was pre-existing at
  1,011 lines on `origin/goat2` and kept at 1,011 lines (+2/-2 token migration).

## Cross-Model Pre-PR Review
- **R1 (Codex `anthropic/claude-opus-5-6`, `high`, full-access, on `4105089baf81`):** `APPROVED`
  (0 P0, 0 P1; 1 P2, 4 P3).
- Polish applied after R1:
  - Fixed P2 in `crates/goat2-engine-api/src/lib/session.rs`: reject the entire schema when any
    entry in `properties` is not a JSON object, plus unit test for mixed valid + non-object
    properties.
  - Fixed P3 in `crates/goat2-engine-sdk/src/lib.rs`: removed unneeded `WorkspaceTrust` root
    re-export and migrated `crates/goat2-engine-sdk/src/muse/msp_tests/skills.rs` to
    `goat2_engine_api::WorkspaceTrust`.
  - Fixed P3 in `crates/goat2-engine-codex/tests/usage.rs` (updated stale `src/usage.rs` header
    comment) and this devlog (noted `goat2-engine-acp` `WorkspaceTrust` intentionally separate).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/engine-dedup-elicitation-trust-wrappers` | engine-dedup-elicitation-trust lane | Shared `WorkspaceTrust`, MCP elicitation helpers, SDK/OpenCode safe failure + `usage_limited_event`, `now_ms` + dead usage wrapper removal | `4105089baf` -> R1 polish commit (2026-12-29) |

## Verification Proofs
- Observed after R1 polish edits:
  - `bash scripts/disk-preflight.sh` -> exit 0 (125 GB free, kache 2.4.0 ok).
  - `cargo fmt --all -- --check` -> exit 0.
  - `cargo clippy --locked --all-targets -p goat2-engine-api -p goat2-engine-codex -p goat2-engine-claude -p goat2-engine-sdk -p goat2-engine-opencode -p goat2-host-engines -- -D warnings` -> exit 0 (0 warnings).
  - `RUST_TEST_THREADS=4 CLAUDE_CONFIG_DIR=/nonexistent cargo test --locked -p goat2-engine-api -p goat2-engine-codex -p goat2-engine-claude -p goat2-engine-opencode` -> exit 0 (298 api + all codex unit/integration + 309 claude unit/integration + 654 opencode passed; 2 live opencode tests ignored).
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-sdk --lib -- --skip muse::probe::cli_path_tests::muse_pin_auth_protocol_and_post_init_failures_are_terminal` -> exit 0 (310 passed, 1 skipped pre-existing `#7648` probe test; `muse_native_session` 12/13 passed, 1 pre-existing chunk-split test in `streamed_items_and_turn_completion_cross_the_public_api`).
  - `cargo test --locked -p goat2-host-engines --lib providers::account_select` + `providers::cloud_accounts` -> exit 0 (7 + 18 passed on `4105089baf`; `cargo check --locked -p goat2-host-engines` exit 0 post-polish).
  - `python3 scripts/check-layers.py --manifests` -> exit 0 (`80 crates, 0 without a layer, 0 layer violations`).
  - `pnpm check:ratchets` -> exit 0 (all ratchets pass; 5 lowerable).
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
  - `git diff origin/goat2 -- crates/goat2-host-core/src | wc -l` -> `0`.
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> verified after final commit.
- NOT RUN: full workspace `cargo test --workspace`, live provider E2E tests (`live_opencode`,
  `live_opencode2_io`), full `goat2-host-engines` integration suite.

## Open Gaps
- Stage 1 PR awaiting GitHub Fast CI and coordinator `ci:train` batch merge (do not direct-merge).
- Follow-up (out of scope for this PR): Claude `inner_control.rs:277-300` declines vs falls through
  to Approval card when a form schema is completely unreadable (noted in Opus 5.6 R1 P2), and
  pre-existing `muse_pin_auth_protocol_and_post_init_failures_are_terminal` / `muse_native_session`
  test flakes.
