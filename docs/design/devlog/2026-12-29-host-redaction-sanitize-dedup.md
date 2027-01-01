# 2026-12-29 — Host Redaction & Sanitizer Deduplication

- **Branch:** `feat/host-redaction-and-sanitize-dedup`
- **Base SHA:** `fe74019c` (`origin/goat2`)
- **Risk class:** C4 (secrets / redaction)
- **Scope:** Consolidate duplicated Layer-1 single-line/URL sanitizers, JSON value redaction walkers, and hand-rolled redactors bypassing `goat2-secret-redaction` across host crates without violating the Layer DAG or dropping domain-specific credential patterns.

## Plan & Audit

1. **Layer-1 pure sanitizers (`crates/goat2-host-kit/src/util.rs`):**
   - Add `sanitize_single_line` (collapses Unicode line breaks to spaces, strips control characters, trims, clips to `max_chars`) and `sanitize_first_line` (extracts first non-empty line, delegates to `sanitize_single_line`).
   - Add `redact_url_query_credentials` (`wsTicket` / `dpop` query/param values -> `<redacted>`) and `redact_url_credentials` (parse-free URL userinfo + query/fragment stripping per whitespace token, layered with `redact_url_query_credentials`).
   - `goat2-host-kit` stays Layer 1 with zero dependency on `goat2-host-secrets` or `goat2-secret-redaction`.

2. **Canonical JSON value redaction walkers (`crates/goat2-host-secrets/src/redact.rs`):**
   - Add `redact_value_with`, `redact_value_cloned_with`, and `any_json_string` using the fast no-reallocation path when keys are unchanged and `goat2_secret_redaction::insert_apart` for collision-safe key redaction.
   - Delegate `redact_value_with_sorted`, `crates/goat2-host-ports/src/core/redaction.rs` (`redact_tool_output_values`, `json_values_occur`, `json_values_redacted`, plus deduplicating `redact_screen_run_meta`), `crates/goat2-host-mcp/src/mcp/events.rs`, and `crates/goat2-host-mcp/src/mcp/tasks_protocol.rs` onto these walkers.

3. **Unify `sanitize_single_line` & `redact_url_credentials` callers:**
   - `crates/goat2-host-mcp/src/mcp/code_run/port.rs` -> `goat2_host_kit::util::sanitize_single_line` after `self.redact_text`.
   - `crates/goat2-host-mcp-dispatch/src/mcp/environment.rs` -> `goat2_host_kit::util::sanitize_first_line`.
   - `crates/goat2-host-projects/src/projects/clone/remote_url.rs` -> `goat2_secret_redaction::redact_text(&goat2_host_kit::util::redact_url_credentials(text))`.
   - `crates/goat2-host-worktree/src/worktree/redact.rs` -> `goat2_host_kit::util::redact_url_query_credentials` (preserving `REDACTIONS`'s `scheme://***@` and `wsTicket`/`dpop` `<redacted>` invariants).

4. **Route hand-rolled redactors through `goat2_secret_redaction` (additive layering):**
   - `crates/goat2-host-channels/src/slack_native/{redact.rs, error.rs}`: preserve all domain Slack patterns (`xoxe.xox[abceoprs]-`, `xox[abceoprs]-`, `xapp-`, `Bearer`, `Authorization`, `?ticket=`) and layer `goat2_secret_redaction::redact_text_with_replacement(..., "[redacted]")`; redact `retry_after_header` in `SlackError::rate_limited`.
   - `crates/goat2-host-forge/src/forge/native/providers/github/ci_log.rs`: hoist `URL_RE` to `LazyLock`, preserve `location` + signed storage URL redaction, and layer `goat2_host_kit::util::redact_url_query_credentials` + `goat2_secret_redaction::redact_text_with_replacement(..., "[redacted]")`.
   - `crates/goat2-host-forge/src/forge/native/replay.rs`: route `redact()` through `goat2_secret_redaction::redact_text` after `{{token}}` substitution; route `ContractFixture::parse()` through `goat2_secret_redaction::find_first_secret_match(..., HighConfidenceOnly)` layered with a `LazyLock` regex for Bitbucket `ATBB` and `Bearer|token|Basic <16+>`.

## Environment Note (cc-13)

- `scripts/disk-preflight.sh`: `246 GB free on cc-13` (disk check OK; `dev-machine-check` reports missing global `kache` and `libssl-dev` on this cloud VM; lanes do not edit global config per `AGENTS.md` §7).
- Baseline checks on `fe74019c`: `check-layers.py --manifests` -> `ok, 80 crates, 0 violations`; `check-discipline.ts` -> `0 finding(s)`.

## Verification Log (Pre-Review)

- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked --lib -p goat2-host-kit -p goat2-host-secrets -p goat2-host-worktree -p goat2-host-channels -p goat2-host-projects -p goat2-host-forge -p goat2-host-ports -p goat2-host-mcp -p goat2-host-mcp-dispatch -- util:: redact redaction events:: tasks_protocol code_run:: environment:: clone slack_native:: ci_log replay tool_output_tests`:
  - `goat2-host-channels`: 93 passed, 0 failed
  - `goat2-host-forge`: 21 passed, 0 failed
  - `goat2-host-kit`: 33 passed, 0 failed
  - `goat2-host-mcp`: 40 passed, 0 failed
  - `goat2-host-mcp-dispatch`: 28 passed, 0 failed
  - `goat2-host-ports`: 30 passed, 0 failed
  - `goat2-host-projects`: 71 passed, 0 failed
  - `goat2-host-secrets`: 11 passed, 0 failed
  - `goat2-host-worktree`: 18 passed, 0 failed (plus 156 `worktree::tests::` passed in prior pass)
- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo clippy --locked --all-targets -p goat2-host-kit -p goat2-host-secrets -p goat2-host-worktree -p goat2-host-channels -p goat2-host-projects -p goat2-host-forge -p goat2-host-ports -p goat2-host-mcp -p goat2-host-mcp-dispatch -- -D warnings`: pass (0 warnings).
- `cargo fmt --all -- --check`: pass.
- `pnpm check:ratchets`: pass (0 failures).
- `python3 scripts/check-layers.py --manifests`: pass (`80 crates, 0 without a layer, 0 layer violations`).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: pass (`0 finding(s)`).
- `.dSYM` count in `target/debug/deps`: `0`.
- `git diff --stat origin/goat2 -- crates/goat2-host-core/src`: `0` lines.
- Replacement check (`rg`): `0` remaining duplicate `sanitize_single_line`, `redact_json_values`, `redact_value_in_place`, or `redact_token` definitions.
- `NOT RUN:` full workspace `cargo test --workspace` (targeted all 9 affected crates' modules + clippy `--all-targets`).

## Cross-Model C4 Review

- **Round 1** (`codex` `anthropic/claude-opus-5-6`, `high`, commit `4841fea9`): `0 P0, 1 P1, 3 P2, 4 P3`.
  - **P1-1 fixed (`replay.rs`):** Restored unanchored `gh[pousr]_`, `github_pat_`, and `glpat-` patterns in `EXTRA_LIVE_TOKEN` alongside `goat2_secret_redaction::find_first_secret_match(..., HighConfidenceOnly)` so JSON-escaped prefixes (`\n`, `\t`, `\u001b[31m`, `%3A`) are rejected; added regression tests.
  - **P2-1 & P3-1 fixed (`util.rs`, `code_run/port.rs`, `events.rs`):** Added `normalize_single_line` (mapping `\t` to `' '` and stripping control chars) and `sanitize_single_line_with` so control characters are stripped *before* secret redaction and capping, preventing control-split secret reassembly; applied the same ordering in `events.rs::sanitize_short_field` with regression tests.
  - **P2-2 fixed (`goat2-host-secrets/src/redact.rs`):** Replaced quadratic `insert_apart` probing in `redact_value_with_ref` with linear per-object `HashMap<String, usize>` suffix tracking; added 4,000-collision regression test (12 `goat2-host-secrets` tests complete in 0.89s).
  - **P3-4 fixed (`util.rs`):** Clarified `redact_url_credentials` doc comment on whitespace-token boundaries.
  - **Deferred follow-ups (existing / out of write scope):** P2-3 (`packages/secret-redaction/rules.json` `ghs_<digits>_<JWT>` and ANSI-prefix rules — `crates/goat2-secret-redaction` and `packages/secret-redaction` are read-only in this lane), P3-2 (`ci_log.rs` `spawn_blocking`), P3-3 (`client_tokens.rs` outside write scope).

- **Round 2** (`codex` `anthropic/claude-opus-5-6`, `high`, commit `23bcaf77`): `0 P0, 1 P1 (P1-2)` — Round 1 P1-1, P2-2, P3-1 (for `util.rs`), P3-4 confirmed fixed; normalizing before redaction introduced P1-2 (leaking line-2 headers, truncated/complete PEM keys, newline/tab/BEL-prefixed tokens, and multi-line exact `ApprovalValues` secrets).
  - **P1-2 fixed (`util.rs`, `events.rs`, `code_run/port.rs`):** Changed `sanitize_single_line_with` (`impl Fn(&str) -> String`) and `events.rs::sanitize_short_field` to **redact -> `normalize_single_line` -> redact** (then trim + cap), preserving both line/control-bounded secrets AND catching control-split secrets while collapsing tabs/newlines to spaces in `events.rs` too. Added end-to-end regression tests covering all 10 cases (including multi-line `ApprovalValues` in `code_run/port.rs` and all 9 cases in `events.rs`).

- **Delta Check (P1-2)** (`codex` `anthropic/claude-opus-5-6`, `high`, commit `857e7db4`): **Approved — P1-2 resolved, 0 P0/P1 findings remain.**
  - Confirmed `sanitize_single_line_with` and `sanitize_short_field` redact on both sides of `normalize_single_line`, all 10 Round 2 table cases are covered by regression tests, P3-1 is resolved for `events.rs`, and scope/layers stay clean.
  - Non-blocking follow-ups recorded: P2-3 (`packages/secret-redaction/rules.json` for `ghs_<digits>_<JWT>` and ANSI-preceded tokens), P3-2 (`ci_log.rs` `spawn_blocking`), P3-3 (`client_tokens.rs` key collision outside write scope), and pre-existing partial-tail redaction when a control character splits a token after >=20 chars.

## Verification Log (Final)

- 348 targeted unit tests across all 9 affected crates (on `857e7db4`): `0` failed (`channels` 93, `forge` 21, `kit` 33, `mcp` 42, `mcp-dispatch` 28, `ports` 30, `projects` 71, `secrets` 12, `worktree` 18).
- `cargo clippy --locked --all-targets` on all 9 affected crates `-- -D warnings`: pass (0 warnings).
- `cargo fmt --all -- --check`: pass.
- `pnpm check:ratchets` (on `857e7db4`): pass (0 failures).
- `python3 scripts/check-layers.py --manifests`: pass (`80 crates, 0 without a layer, 0 layer violations`).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: pass (`0 finding(s)`).
- `.dSYM` count in `target/debug/deps`: `0`.
- `git diff --stat origin/goat2 -- crates/goat2-host-core/src`: `0` lines.
- Replacement check (`rg`): `0` remaining duplicate `sanitize_single_line`, `redact_json_values`, `redact_value_in_place`, or `redact_token` definitions.
- `NOT RUN:` full workspace `cargo test --workspace` (targeted all 9 affected crates' modules + clippy `--all-targets`).
