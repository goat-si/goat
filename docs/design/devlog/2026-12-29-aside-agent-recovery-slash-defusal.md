# Aside Agent Recovery, Untrusted `/proactive` Slash Defusal & Classifier Hardening

## Goal

Complete Track A Wave 2 parity and security hardening for the Aside ACP flavor (`crates/goat2-engine-acp`) without modifying `crates/goat2-host-core/src`:

1. Wire Aside's prompt auth and quota/billing/rate-limit classifiers (`classify_aside_prompt_auth_error`, `classify_aside_prompt_usage_limit`) onto `AcpFlavor for Aside` (`is_prompt_auth_error`, `prompt_usage_limit`) so live Aside turns emit `EngineEvent::AuthRequired` and `EngineEvent::UsageLimited` (including `resolve_rate_limit_stop` formatting).
2. Enable `Aside::defuses_untrusted_slash_commands() == true` and `Aside::untrusted_slash_command_fallbacks() == &["proactive"]` so untrusted host-composed prompt wrappers cannot trigger `/proactive` (Ultrabrowse) while preserving verified user-authored `/proactive` verbatim, including across authored-range split boundaries.
3. Harden PR #7685's classifier boundaries in `usage_limit.rs` / `usage_limit_aside.rs`:
   - Prevent tool/MCP/connector/plugin/OS-path errors and nested `error.data.toolOutput` payloads from triggering false account-level quarantine (`AuthRequired`, `UsageLimited`, `CreditsDepleted`, `BillingRequired`, `RateLimit`, or 401 `AccountSignal`).
   - Keep Aside-specific quota/rate markers (`"credit limit"`, `"too_many_requests"`, `"insufficient-credits"`, `"out of weekly credits"`, `"fast mode requires usage credits"`) strictly Aside-specific so non-Aside drivers (`Grok`, `Cursor`, `fx`, registry) are neither broadened nor narrowed.
   - Require `data.kind == "rate_limited"` paired with matching rate-limit/throttle wording (or matching rate-limit/credit text) for JSON-RPC code `-32002`, so ACP's `RESOURCE_NOT_FOUND` (`-32002`) is never misclassified as rate-limited.

## Baseline & Audit Evidence

- Initial stacked base: `ba7300740c` (`feat/aside-usage-snapshot-and-recovery`, PR #7685; subsequently squash-merged into `origin/goat2` as `310d8e20a2`).
- Rebased cleanly prior to first push onto `origin/goat2` tip `ff7b36c2c2` (2026-12-29), which includes both PR #7684 and PR #7685.
- Inferred from reading code at `ba7300740c`:
  - `crates/goat2-engine-acp/src/agents/aside.rs:102-267` did not override `is_prompt_auth_error`, `prompt_usage_limit`, `defuses_untrusted_slash_commands`, or `untrusted_slash_command_fallbacks`.
  - `crates/goat2-aside-acp/src/proactive.rs:11-33` triggers Ultrabrowse mode on leading `/proactive` and `crates/goat2-aside-acp/src/commands.rs:44-78` advertises `available_commands_update` asynchronously, creating a Turn-1 window requiring static fallback `&["proactive"]`.
  - `crates/goat2-engine-acp/src/usage_limit.rs:240-250,480,549,597` added 5 Aside markers to shared `is_rate_limit_or_quota`, matched bare `error.code == -32002` unconditionally, and called `AccountSignal::from_error` with full `error.data` before the `driver == "aside"` gate.
  - `crates/goat2-engine-acp/src/engine/slash_defuse.rs:127-138` defused prefix/suffix slices independently of `verified_authored_range()`, allowing split tokens across the boundary (e.g. authored `"/pro"` + untrusted `"active on"`).
- Observed red-first test failures before implementation:
  - Round 1 (against `ba7300740c`): `cargo test --locked -p goat2-engine-acp --lib -- ...` -> 6/6 new regression tests failed (`Aside::is_prompt_auth_error` returned `None`, `Aside::defuses_untrusted_slash_commands` returned `false`, `/proactive` not defused, MCP tool error returned `UsageLimited`).
  - Round 2 (against `1aaa93d663`): 2/2 new regression tests failed (`browser_navigate failed: HTTP 401 Unauthorized` triggered `AuthRequired`; split `/pro` + `active on` bypassed defusal).
  - Round 3 (against `729d985b57`): 1/1 new regression test failed (`prompt is too long: 240123 tokens > 200000 maximum` triggered loose auth confirmation).

## Decisions

1. **Flavor hook wiring (`crates/goat2-engine-acp/src/agents/aside.rs:119-143`)**:
   - Wired `Aside::is_prompt_auth_error` -> `crate::usage_limit::classify_aside_prompt_auth_error(error)` and `Aside::prompt_usage_limit` -> `crate::usage_limit::classify_aside_prompt_usage_limit(error, extra_secrets)`.
   - Enabled `defuses_untrusted_slash_commands() -> true` and `untrusted_slash_command_fallbacks() -> &["proactive"]`.
2. **Full-text boundary-aware slash defusal (`crates/goat2-engine-acp/src/engine/slash_defuse.rs:85-145`)**:
   - Updated `defuse_engine_input` to scan the full text and preserve a command token only when `idx..name_end` lies wholly inside `verified_authored_range()`, closing split-token bypasses while keeping authored `/proactive` and `$skill` intact.
3. **Dedicated `usage_limit_aside.rs` module & classifier hardening (`crates/goat2-engine-acp/src/usage_limit.rs`, `crates/goat2-engine-acp/src/usage_limit_aside.rs`)**:
   - Extracted Aside-specific classification into `crates/goat2-engine-acp/src/usage_limit_aside.rs` (654 lines) so every modified production `.rs` file stays well below the 1,000-line ratchet (`aside.rs`: 567, `usage_limit.rs`: 511, `usage_limit_aside.rs`: 654, `slash_defuse.rs`: 333).
   - Restored shared `is_rate_limit_or_quota` to its pre-PR #7685 marker set; guarded shared `classify_prompt_usage_limit` only against explicit MCP/tool/connector/plugin failure prefixes on `error.message` (never `error.data` and never generic `<subject> failed:`), preserving Grok tool-use and request-failed rate limits.
   - Selected the final substantive error line (`effective_aside_segment`, walking back past trailing `resets ...` / `upgrade to ...` / `request id` detail lines), stripped URI/path/scoped-package/`file.rs:line:col` tokens (`strip_paths_and_uris`), scoped `extract_reset_at` strictly to `&raw_tail` (preventing earlier leaked lines from poisoning cooldown duration), prioritized `CreditsDepleted` over `Upgrade to Pro` billing upsells, tightened auth confirmation (`is_confirmed_aside_auth_line`) against unlucky `401`/`token`/`auth` substrings, and preserved connected-provider names (e.g. `openai-codex`, `OpenAI Codex`) in `AuthRequired` without emitting an account-wide 401 `AccountSignal`.
4. **Track C-3 coordination (`reads_account_failures`)**:
   - After PR #7716 (`feat/track-c-shared-acp-engine-parity`, merge commit `23df1ac3a148`) merged into `origin/goat2`, merged `origin/goat2` into this branch and wired `fn reads_account_failures(&self) -> bool { true }` on `Aside` (`crates/goat2-engine-acp/src/agents/aside.rs`) with a regression test proving Aside-rejected non-account errors are never re-promoted by `Shared::read_account_failure`'s shared ACP fallback reader.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/aside-agent-recovery-and-slash-defusal` | Track A Wave 2 | `crates/goat2-engine-acp/src/{agents/aside.rs,usage_limit.rs,usage_limit_aside.rs,usage_limit_tests.rs,engine/slash_defuse.rs,engine/skill_prompt_tests.rs}` + devlogs | `ee92efd2e2` (code tip before devlog commit, 2026-12-29) |

## Verification Proofs

Observed now on `ee92efd2e2` (diff against `origin/goat2` `ff7b36c2c2`; 0 lines changed in `crates/goat2-host-core/src`):
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-acp` -> exit 0 (`958 passed; 0 failed` unit tests + all integration test binaries green, 0 failed).
- `cargo clippy --locked --all-targets -p goat2-engine-acp -- -D warnings` -> exit 0 (0 warnings).
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-engines` -> exit 0 (`516 passed; 0 failed` unit tests + all 4 integration test binaries green, 0 failed).
- `cargo clippy --locked --all-targets -p goat2-host-engines -- -D warnings` -> exit 0 (0 warnings).
- `cargo fmt --all -- --check` -> exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`discipline: 0 finding(s)`).
- `node scripts/check-ratchets.ts` -> exit 0 (all ratchets pass).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- Cross-model Opus 5.6 pre-PR review (3 rounds, read-only, compiled harness verification):
  - Round 1 on `1aaa93d663`: `REQUEST_CHANGES` (0 P0, 1 P1, 5 P2, 4 P3).
  - Round 2 on `729d985b57`: `REQUEST_CHANGES` (0 P0, 1 P1, 3 P2, 4 P3).
  - Round 3 on `475d264f73` (identical Rust behavior to `ee92efd2e2`, which only applied `clippy::manual-strip`): **`APPROVE`** (0 P0, 0 P1, 2 non-blocking P2, 3 P3; 51/51 classifier regression cases and 14,672 authored-range slash-defusal combinations verified).

NOT RUN:
- Workspace-wide `cargo test --workspace` (scoped to `goat2-engine-acp` and downstream `goat2-host-engines`; zero changes outside `crates/goat2-engine-acp/` and `docs/design/devlog/`).
- Live end-to-end Aside CLI / Remote Control account session test (covered by unit and integration test suites; live CLI wording edge cases noted in Open Gaps).

## Open Gaps

1. **CLOSED (2026-12-29, same PR #7726) — Wire `Aside::reads_account_failures(&self) -> bool { true }` after PR #7716 merged**: Merged `origin/goat2` (containing `23df1ac3a148`) and wired `Aside::reads_account_failures(&self) -> bool { true }` + regression test in `engine/skill_prompt_tests.rs`.
2. **P2 — `goat2-aside-acp` bridge error-line & classifier hardening (out of scope for this wave)**: `crates/goat2-aside-acp/src/cli.rs:407-415` joins all stderr `Error:` lines with `\n` and `crates/goat2-aside-acp/src/errors.rs:85-123` uses unguarded substring checks (`"401"`, `"429"`, `"quota"`, `"unauthorized"`). Harden `cli.rs` to classify the terminal exit error and tighten `AsideError::classify` in a dedicated `goat2-aside-acp` follow-up.
3. **P2 — Minor fix-forward items from Opus 5.6 Round 3**:
   - Run anchored `401 Unauthorized` confirmation on `raw_line` before URL stripping so a line beginning with a URL (`https://api.github.com/user: 401 Unauthorized`) cannot reduce to bare `401 unauthorized`.
   - Accept additional anchored signed-out phrasings (`not signed in to aside`, `you are not signed in to aside`, `please sign in first`) and trailing `see <url>` detail lines.
4. **P3 — Follow-ups from Opus 5.6 Round 3**: Anchor `sign-in has expired` against third-party prefixes (`GitHub: your sign-in has expired`), distinguish `Tool call rate limit exceeded` from `tool call failed`, and evaluate untrusted `$skill` defusal if Aside executes arbitrary `$skill` mentions outside authored text.
