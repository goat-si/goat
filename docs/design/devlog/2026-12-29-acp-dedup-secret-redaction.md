# ACP Deduplication: Secret Redaction Consolidation (C4)

## Goal

Consolidate six hand-rolled secret/token/URL-userinfo redactors across `goat2-engine-acp`,
`goat2-aside-acp`, and `goat2-host-engines` onto shared single-pass primitives in
`goat2-secret-redaction`, deleting all replaced private helpers (`redact_aside_text`,
`RemoteControlClient::scrub_token`, `scrub_url_userinfo`, `redact_url_user`) with zero remaining
production consumers, and exporting `secret_echo_forms` for future `sign_in.rs` deduplication.

## Baseline & Audit Evidence

- Baseline commit: `origin/goat2` at `46670886` (2026-12-29).
- Observed hand-rolled redactors at baseline:
  1. `crates/goat2-engine-acp/src/probe_aside.rs:91` (`redact_aside_text`): `raw.replace(secret, "[REDACTED]")` followed by `redact_diagnostic`.
  2. `crates/goat2-aside-acp/src/remote.rs:214` (`RemoteControlClient::scrub_token`): `text.replace(self.token.as_str(), "[REDACTED]")`.
  3. `crates/goat2-aside-acp/src/config.rs:156` (`AsideAcpConfig::without_token`): `text.replace(token, "[REDACTED]")` (public method with external callers in `server.rs`, `cli.rs`, `ext.rs`, and `crates/goat2-host-ws/src/aside_http.rs:483`).
  4. `crates/goat2-host-engines/src/providers/mcp_list.rs:211` (`redact_provider_text`): sequential `for secret in secrets { out = out.replace(...) }` loop vulnerable to unsorted overlap fragmentation and marker re-scanning (e.g., a secret containing `"REDACTED"`).
  5. `crates/goat2-aside-acp/src/errors.rs:194-209` (`sanitize_error_text`): manual `while let Some(idx) = rest.find("token=")` loop; ordinary `?token=`, `&token=`, and bare `token=` forms are covered by `packages/secret-redaction/rules.json` (`query-secret-param`, `secret-assignment`, `credential-field`).
  6. `crates/goat2-secret-redaction/src/argv.rs:289` (`scrub_url_userinfo`) and `crates/goat2-host-engines/src/providers/installer_output.rs:216` (`redact_url_user`): duplicate URL userinfo redactors with diverging delimiters, `git@` handling, and whole-userinfo vs password-only redaction.
- Observed echo-form duplication at baseline:
  - `crates/goat2-secret-redaction/src/live.rs:125` (`percent_encode_uri_component`) and `crates/goat2-engine-acp/src/sign_in.rs:454-484` (`percent_encode` / `echo_forms`, out of write scope for this lane).

## Decisions

- **Unified `redact_url_userinfo` & `redact_url_userinfo_with_mode` (`UrlUserinfoMode`) in `crates/goat2-secret-redaction/src/lib.rs`**:
  - Default `redact_url_userinfo` uses `UrlUserinfoMode::RedactWhole` (fail-closed: replaces the entire userinfo so tokens passed as usernames such as `https://<token>:x-oauth-basic@host` or `https://<token>:x@host` are never leaked, matching `installer_output.rs` and `goat2-client-core`), while preserving bare `git@` SSH userinfo (`git+ssh://git@host/...`, `ssh://git@host/...`) and empty userinfo (`https://@host`, `https://:@host`).
  - `argv.rs` uses `UrlUserinfoMode::PreserveUsernameWithPassword` to preserve non-secret usernames in `user:pass@host` for CLI traces while still redacting `token@`, `token:@`, `:pass@`, and multi-`@` smuggling (`tok1@tok2:part@host`).
  - Authority scanning stops on whitespace and `/?#"'`, and stops on `>` only when the URL scheme is immediately preceded by `<` (so `<https://host>alice@example.com` is preserved while passwords/tokens containing `<` or `>` such as `https://user:pa<ss@h/x` are still redacted).
- **Exported `secret_echo_forms` from `crates/goat2-secret-redaction/src/live.rs`** (re-exported at crate root):
  - Shares `percent_encode` / `percent_encode_uri_component` across RFC 3986 (`-._~`) and JS `encodeURIComponent` (`-_.!~*'()`) unreserved sets (both upper and lower hex), plus raw and JSON-escaped forms, sorted longest-first and deduplicated. Returns empty `Vec` on empty input.
  - `register_live_secret_variants` delegates to `secret_echo_forms` (still gated on `MIN_LIVE_SECRET_BYTES`) and zeroes the deduplicated `String` buffers returned by `secret_echo_forms` via `into_bytes()` + `zero()` before drop (deduplicated/intermediate allocations inside `secret_echo_forms` and `serde_json::to_string` remain short-lived heap temporaries).
- **Single-pass exact-needle + diagnostic consolidation**:
  - Deleted `redact_aside_text` (`probe_aside.rs`), `RemoteControlClient::scrub_token` (`remote.rs`), `scrub_url_userinfo` (`argv.rs`), and `redact_url_user` (`installer_output.rs`).
  - Replaced `AsideAcpConfig::without_token` body with `redact_exact_needles` + `redact_diagnostic`.
  - Replaced `redact_provider_text` sequential loop in `mcp_list.rs` with single-pass `redact_exact_needles`.
  - Deleted manual `while let Some(idx) = rest.find("token=")` loop in `errors.rs` (`sanitize_error_text` delegates to `redact_diagnostic(raw).trim().to_owned()`).
- **Opus 5.6 (`high`) C4 Review Round 1 (on `540e32d4`)**:
  - Reported: `P0=0, P1=1, P2=1, P3=4`.
  - Fixed P1 (#1): switched `redact_url_userinfo` default to `UrlUserinfoMode::RedactWhole` so `installer_output.rs` redacts opaque username tokens (`https://<token>:x-oauth-basic@host`, `https://<token>:x@host`) while `argv.rs` uses `UrlUserinfoMode::PreserveUsernameWithPassword`; added regression tests in `tests.rs` and `installer_output_tests.rs`.
  - Fixed P3 (#3): stopped treating `<` as an authority delimiter and only treat `>` as one for `<scheme://...>` angle-bracketed URLs, restoring coverage for `<`/`>` inside credentials (`https://user:pa<ss@h/x`, `https://to<ken@h/x`).
  - Partially fixed P3 (#6): zeroed the deduplicated `secret_echo_forms` buffers returned to `register_live_secret_variants` before drop.
  - Deferred (non-blocking follow-ups):
    - P2 (#2): Deliverable 2 explicitly required deleting the hand-rolled `while let Some(idx) = rest.find("token=")` loop in `errors.rs` in favor of `redact_diagnostic`. Ordinary `?token=`, `&token=`, and bare `token=` (long and short) are covered by `rules.json`, while edge cases (`%3Ftoken=`, `%26token=`, `token=<val>`, `token=Some(val)`, `token=a,b`, `token=a;b`, `token=[REDACTED].tail`) remain for a future `packages/secret-redaction/rules.json` + shared-fixtures follow-up (outside this lane's 12-file scope).
    - P3 (#4): interval-merging partially overlapping needles in `redact_exact_needles`.
    - P3 (#5): wiring `sign_in.rs` to `secret_echo_forms` and `goat2-client-core/src/diagnostics/url_redact.rs` to `redact_url_userinfo` (both files outside this lane's 12-file scope).
- **Opus 5.6 (`high`) C4 Review Round 2 (on `ec3d03bc`)**:
  - Reported: `VERDICT: P0=0, P1=0, P2=1, P3=5` (P1 fixed; 300,000-string randomized idempotence & leak check clean; nothing blocks merge).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/acp-dedup-secret-redaction` | ACP dedup secret-redaction lane | 12 scoped Rust files + devlog | code tip `ec3d03bc`, followed by this devlog-only commit (2026-12-29) |

## Verification Proofs

Observed on `ec3d03bc219ca52a01ecd1ccd8de905c373597ed` (all 12 Rust files unchanged after `ec3d03bc`):

- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-secret-redaction -p goat2-aside-acp -p goat2-engine-acp --lib` -> PASS (`goat2-secret-redaction`: 68 passed; `goat2-aside-acp`: 48 passed; `goat2-engine-acp`: 967 passed; 0 failed).
- `CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-engines --lib` -> PASS (525 passed; 0 failed).
- `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-secret-redaction -p goat2-aside-acp -p goat2-engine-acp -p goat2-host-engines -- -D warnings` -> PASS (0 warnings).
- `cargo fmt --all -- --check` -> PASS.
- `pnpm check:ratchets` -> PASS (all ceilings met, 5 improved below ceiling).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`discipline: 0 finding(s)`).
- `python3 scripts/check-layers.py --manifests` -> PASS (80 crates, 0 without layer, 0 violations).
- `node scripts/check-secret-access.ts` -> PASS (49 pinned rows match all production readers).
- Replacement check (`! rg -n "redact_aside_text|scrub_token|scrub_url_userinfo|redact_url_user\b" crates/`) -> PASS (0 remaining consumers).
- `.dSYM` check (`ls -d target/debug/deps/*.dSYM`) -> 0 bundles.
- Independent Opus 5.6 (`high`) C4 security review: Round 1 on `540e32d4` (`P0=0, P1=1, P2=1, P3=4`), Round 2 on `ec3d03bc` (`P0=0, P1=0, P2=1, P3=5`).
- NOT RUN: full workspace `cargo test --workspace` (targeted 4-crate test suites and clippy `--all-targets` ran per lane verification spec).

## Open Gaps

- P2 follow-up: extend `packages/secret-redaction/rules.json` + `fixtures.json` (both Rust & TS engines) to cover `%3Ftoken=` / `%26token=`, `token=<val>` / `[val]` / `{val}` / `Some(val)`, `;` / `,` delimiters inside token values, and `token=[REDACTED].tail`.
- P3 follow-ups:
  - Wire `crates/goat2-engine-acp/src/sign_in.rs:454-484` onto `goat2_secret_redaction::secret_echo_forms` (outside write scope).
  - Wire `crates/goat2-client-core/src/diagnostics/url_redact.rs:299` onto `goat2_secret_redaction::redact_url_userinfo` (outside write scope).
  - Consider interval-merging partially overlapping needles in `redact_exact_needles`, zeroing intermediate deduplicated/JSON buffers inside `secret_echo_forms`, and refining `<`/`>` edge cases (`https://example.com<br>alice@x.com`).
