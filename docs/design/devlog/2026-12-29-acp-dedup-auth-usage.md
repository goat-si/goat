# ACP Auth & Usage-Limit Deduplication and Grok Anti-Quarantine Hardening

## Goal
Unify prompt auth and usage-limit parsing primitives across `goat2-engine-api` and `goat2-engine-acp` while strictly preserving PR #7726 Aside classifier isolation (C4 security class) and hardening `grok_auth::is_prompt_auth_error` so quoted MCP/tool/plugin/connector 401 errors never quarantine the Grok account.

## Baseline & Audit Evidence
- Baseline commit: `4667088624` (`origin/goat2`), 2026-12-29.
- Preflight (observed): `scripts/disk-preflight.sh` passed (`ok, 288 GB free`, kache 2.4.0 daemon healthy).
- Code inventory (observed by reading scoped files at `4667088624`):
  - `crates/goat2-engine-api/src/lib/account_signal.rs:416-451` defines private `stated_status(lower: &str) -> Option<u16>` using word-boundary `word()`; `crates/goat2-engine-api/src/lib.rs:84-86` already re-exports `pub use account_signal::*;`.
  - `crates/goat2-engine-acp/src/usage_limit.rs:5` imports `crate::agents::antigravity_recovery::is_valid_rfc3339_timestamp`; lines `204-224` duplicate a hand-rolled `has_http_429_marker` table without word boundaries; lines `486-490` perform an inline `MAX_JSON_NODES = 64` `collect_json_strings` walk.
  - `crates/goat2-engine-acp/src/engine/shared_account.rs:41,55-58` repeats the same `MAX_DATA_NODES = 64` `collect_json_strings` walk; line `48` holds the PR #7726 early return `if read.is_sign_in() || read.usage_limit.is_some() || self.flavor.reads_account_failures() { return read; }`.
  - `crates/goat2-engine-acp/src/agents/grok_auth.rs:296-339` repeats the `budget = 64` `collect_json_strings` walk, hardcodes 10 `401` substrings without word boundaries (`"http 401"`, ..., `"401 unauthorized"`), and does NOT guard against quoted MCP/tool/plugin/connector prefixes (C4 quarantine hazard).
  - `crates/goat2-engine-acp/src/usage_limit_aside.rs:88` defines `pub(super) fn is_explicit_mcp_or_tool_prefix(msg_lower: &str) -> bool` (module `aside` inside `usage_limit.rs`).

## Decisions
1. **Strict RFC 3339 decoupling (`usage_limit.rs`):** Delegate date/leap/timezone validation to `goat2_engine_api::parse_rfc3339_ms`, while retaining strict RFC 3339 guards (`len` 20..=40, `:SS` at byte 16, hour != `24`, `&bytes[..4] >= b"1970".as_slice()`) matching the previous validator across 100% of inputs (including 1970-01-01/1969-12-31 timezone-offset boundaries).
2. **Word-boundary `stated_http_status` & `has_stated_http_status` (`account_signal.rs`):** Export both functions directly from `account_signal.rs` (zero edits to `lib.rs`, explicitly required by task specification). Normalize case lazily via `Cow` (zero allocations when already lowercased). Check only the requested `status` in `has_stated_http_status` (400..600) so an earlier 401/403 cannot shadow a 429 check, and update `AccountSignal::read` so `refusals_in_text == false` checks `[429, 529]` directly instead of letting a text-only 401 shadow 429. Include `http_status`, `error_code`, `errorcode`, `statuscode`, `status_code` leads and `429` tails (`too many requests`, `too many tokens`, `resource_exhausted`, `rate limit`, `rate limits`, `rate limited`, `rate exceeded`) while keeping all Aside-only markers out of shared code.
3. **Shared `collect_prompt_error_texts` (`usage_limit.rs`):** Add `pub(crate) fn collect_prompt_error_texts(error: &PromptError) -> Vec<String>` bounding `error.message` to `MAX_SCAN_BYTES` and walking `error.data` with `MAX_JSON_NODES = 64` and `MAX_JSON_DEPTH = 8`; make `collect_json_strings` private and reuse `collect_prompt_error_texts` across `usage_limit.rs`, `engine/shared_account.rs`, and `agents/grok_auth.rs`.
4. **C4 Anti-Quarantine Hardening (`grok_auth.rs`, `usage_limit.rs`):** Expose `pub(crate) fn is_explicit_mcp_or_tool_prefix` and `pub(crate) fn states_refused_sign_in` from `usage_limit.rs` (zero edits to `usage_limit_aside.rs`). Apply the 3-step Grok quote decision order across BOTH `grok_auth::is_prompt_auth_error` and `usage_limit::prompt_account_signal("grok", ...)` (preserving `-32003` rate limits):
   1. Grok's own leading refusal statement (`states_own_refused_sign_in`, stripping wrappers and taking the leading clause up to `.`, `,`, `:`, or `\n`) wins over incidental tool/MCP metadata or trailing warnings.
   2. When `error.code == 429` or `usage_limit.is_some()`, keep limit signals unless `error.message` itself frames a tool/MCP quote (`limit_message_is_tool_quote`).
   3. Otherwise treat whole-word `mcp`, `tool`, `connector`, or `plugin` mentions (or explicit prefixes) in message/data strings, plus non-empty attribution JSON keys (ignoring `null`, `false`, empty strings, empty arrays, and empty objects), as a quoted tool failure.
   - Known limitation: bare tool names without a tool/MCP/connector/plugin word (e.g. `"browser_navigate: HTTP 401 Unauthorized"`) cannot be distinguished by wording alone.
5. **PR #7726 Invariant:** Zero edits to `usage_limit_aside.rs`, `agents/aside.rs`, `antigravity_recovery.rs`, `antigravity_flavor.rs`, `crates/goat2-engine-api/src/lib.rs`, or `engine/shared_account.rs`'s `reads_account_failures()` early-return gate.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/acp-dedup-auth-usage-limits` | ACP dedup lane | `account_signal.rs`, `usage_limit.rs`, `usage_limit_tests.rs`, `shared_account.rs`, `grok_auth.rs` | `44a329dfe0` (R1), `61550b392e` (R2), final tip recorded in commit & PR (2026-12-29) |

## Verification Proofs
- Preflight (observed): `scripts/disk-preflight.sh` -> `ok, 288 GB free`, kache 2.4.0 daemon ok.
- Red-first C4 regression proof (observed before fix): `cargo test --locked -p goat2-engine-acp grok_auth::tests::quoted_mcp_or_tool_auth_errors_and_partial_401_numbers_never_quarantine_grok` -> FAILED (`MCP server github failed: HTTP 401 Unauthorized` falsely classified as Grok auth error).
- Independent Codex `anthropic/claude-opus-5-6` (`high`) C4 security review (2 rounds, repo max):
  - Round 1 (`44a329dfe0`): 0 P0, 2 P1, 2 P2, 4 P3 -> addressed in `61550b392e`.
  - Round 2 (`61550b392e`): 0 P0, 2 P1 (P1-A remaining tool/MCP wrappers, P1-B genuine Grok sign-in/limit regressions from blanket key/line suppression), 0 new P2, 1 non-blocking P3 (`P3-3`), 0/363,363 RFC 3339 diffs -> both P1-A and P1-B fixed via the reviewer's 3-step decision order and turned into `prompt_account_signal("grok", ...)` regression tests.
- Final verification on final code (observed):
  - `cargo fmt --all -- --check` -> exit 0.
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-api` -> 296 unit tests + all integration tests passed, 0 failed.
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-acp --lib -- --skip agents::grok_sign_in::tests::timeout_kills_grandchild_process_group` -> 969 passed, 0 failed, 1 skipped.
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-acp --test '*'` -> all integration test binaries passed, 0 failed.
  - `cargo clippy --locked --all-targets -p goat2-engine-api -p goat2-engine-acp -- -D warnings` -> exit 0, 0 warnings.
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
  - `pnpm check:ratchets` -> PASS.
  - `python3 scripts/check-layers.py --manifests` -> `80 crates, 0 without a layer, 0 layer violations`.
  - File sizes: `account_signal.rs` (595L), `usage_limit.rs` (514L), `shared_account.rs` (141L), `grok_auth.rs` (728L) — all <= 1,000L; `crates/goat2-host-core/src` = 0 lines touched; 0 new `ClientFrame`/`HostFrame` variants; 0 remaining consumers of replaced helpers.
- NOT RUN: `agents::grok_sign_in::tests::timeout_kills_grandchild_process_group` (pre-existing out-of-scope FIFO stall on macOS under this harness); full workspace `cargo test --workspace` (scoped to changed crates `goat2-engine-api` and `goat2-engine-acp`; Fast CI runs on PR head).

## Open Gaps
- Stage 1 PR awaiting Fast CI green and coordinator `ci:train` batch merge (do NOT direct-merge).
- Non-blocking P3-3 (`error: 429 files changed` / `line 429 rate limit helper`) and bare tool-name heuristic limitation (`browser_navigate: HTTP 401 Unauthorized`) tracked as known follow-ups if needed.
