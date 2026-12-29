# Cloud Auth OAuth Callback Canonicalization & Safe FFI Diagnostic Reasons

## Goal
Align Rust `goat2-client-core` OAuth callback validation with iOS `CloudOAuthCallbackVerifier` for two benign browser/server redirect artifacts (bare empty `#` fragment and exact trailing `/callback/` slash) while remaining strictly fail-closed on non-empty fragments, extra or dot-segment path components, empty userinfo/port authority forms, surrounding whitespace, control characters, userinfo, ports, and duplicate parameters; and preserve a fixed, static allowlist of non-secret diagnostic failure categories across the UniFFI `FfiCloudAuthError::InvalidCallback` boundary.

## Baseline & Audit Evidence
- Baseline commit: `2123945b075ace082fb868b45d768a415a0eab23` (`origin/goat2`, 2026-12-29).
- Reported trigger: Opus 5.6 audit (`thr_99a3ceded9044eea98f719130681bcae`) identified two gaps between Rust SSOT and iOS `CloudOAuthCallbackVerifier`:
  1. Observed by reading `crates/goat2-client-core/src/cloud_auth/validator.rs:364-370` (at `2123945b075`): `validate_oauth_callback` rejected `parsed.fragment().is_some()` (including bare empty `#`) and required exact `parsed.path() == expected.path()` (rejecting `/callback/`), whereas `apps/mobile-ios/Sources/Core/Auth/LiveCloudAccountClient.swift:32-46` canonicalizes both benign artifacts.
  2. Observed by reading `crates/goat2-client-ffi/src/cloud_auth_ffi/types.rs:63-65` (at `2123945b075`): `From<CloudAuthError> for FfiCloudAuthError` collapsed every `CloudAuthError::InvalidCallback { .. }` to `SAFE_INVALID_CALLBACK = "invalid OAuth callback URL"`, erasing diagnostic failure categories (`invalid_session_params`, `malformed_url`, `redirect_mismatch`, `unexpected_fragment`, `duplicate_param`, `missing_state`, `state_mismatch`, `provider_denied`, `missing_code`, `invalid_code_format`).
  3. Observed during RED→GREEN test execution: `crates/goat2-client-core/src/cloud_auth/validator.rs:442-455` (at `2123945b075`) called `.trim()` on the decoded authorization code before `has_control_char(&raw_code)`, allowing percent-encoded trailing/leading control characters (e.g. `%0A`, `%0D`) to be stripped rather than rejected.
  4. Reported in C4 Cross-Model Review Round 1 (`thr_0093fb94fed2d90e5bfa34dc7e10cfbb`, on `53978467fcf9e4204f140085b1b75f6c87e9f208`, `CHANGES_REQUESTED`):
     - **P1:** `url` 2.5.9 resolves dot segments even on custom schemes (`goat2://`), so `/callback/.`, `/callback/./`, `/callback/%2e`, `/callback/%2E`, `/callback/extra/..`, and `/callback/extra/%2e%2e` normalized to `/callback/` and passed the trailing-slash check.
     - **P2:** `url::Url::parse` normalized away empty authority markers (`@oauth`, `:@oauth`, `oauth:`), `/x/../callback`, surrounding whitespace, and a literal space after `#` (`# `).
  5. Reported in C4 Cross-Model Review Round 2 (`thr_0093fb94fed2d90e5bfa34dc7e10cfbb`, on `779d38b32e804056807d60c3928ef82388f3a6a8`, `APPROVE` — 0 P0, 0 P1): confirmed P1 and P2 resolved with zero regressions across raw URI splitting, allowed forms, validation ordering, and FFI redaction.

## Decisions
- **Closed static error code enum (`OAuthCallbackErrorCode`):** Added `OAuthCallbackErrorCode` in `crates/goat2-client-core/src/cloud_auth/types.rs` with 10 static snake_case codes (`invalid_session_params`, `malformed_url`, `redirect_mismatch`, `unexpected_fragment`, `duplicate_param`, `missing_state`, `state_mismatch`, `provider_denied`, `missing_code`, `invalid_code_format`) and `CloudAuthError::invalid_callback(code)`. Preserves the existing `CloudAuthError::InvalidCallback { reason: String }` and `FfiCloudAuthError::InvalidCallback { reason: String }` shapes with zero UniFFI ABI/binding breakage.
- **Strict FFI static allowlist (`safe_invalid_callback_reason`):** In `crates/goat2-client-ffi/src/cloud_auth_ffi/types.rs`, mapped `OAuthCallbackErrorCode::from_reason(&reason)` exhaustively to compile-time `&'static str` constants (`"invalid OAuth callback URL: <category>"`). Any unrecognized `reason` collapses fail-closed to `"invalid OAuth callback URL"` so raw URLs, query parameters, codes, or state can never cross FFI.
- **Pre-normalization raw URI validation (`split_raw_oauth_uri`) + benign canonicalization:** In `crates/goat2-client-core/src/cloud_auth/validator.rs`, split raw `scheme`, `authority`, `path`, `query`, and `fragment` before `Url::parse` in both `is_allowed_oauth_redirect_uri` and `validate_oauth_callback`. Rejects dot segments (`/callback/.`, `/callback/%2e`, `/callback/extra/..`, `/x/../callback`), raw authority artifacts (`@oauth`, `:@oauth`, `oauth:`), surrounding whitespace, control characters, and non-empty raw fragments (including `# `), while allowing only bare `#` and exact `/callback/` on callbacks (and keeping `is_allowed_oauth_redirect_uri` strictly on `/callback`). Checks `has_control_char` on the untrimmed authorization code prior to `.trim()`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/cloud-auth-oauth-callback-canonicalization-and-reasons` | `thr_a325f2f2399d4ea383fde3c5a3229a9d` | `crates/goat2-client-core/src/cloud_auth/{types,validator,tests}.rs`, `crates/goat2-client-ffi/src/cloud_auth_ffi/{types,tests}.rs`, devlog | Code commit `779d38b32e804056807d60c3928ef82388f3a6a8` (reviewed `APPROVE`), followed by this devlog-only update (2026-12-29) |

## Verification Proofs
- **RED (pre-fix, on working tree over `2123945b075`):**
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-client-core -p goat2-client-ffi oauth_callback` -> FAILED (observed): `cloud_auth::tests::oauth_callback_canonicalizes_benign_artifacts_and_emits_distinct_safe_reasons` failed on bare `#` with `InvalidCallback { reason: "callback URL did not match allowlisted redirect URI" }`.
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-client-ffi verify_oauth_callback_canonicalizes_artifacts_and_preserves_safe_static_reasons` -> FAILED (observed): failed on bare `#` with `InvalidCallback { reason: "invalid OAuth callback URL" }`.
- **GREEN (observed on code commit `779d38b32e804056807d60c3928ef82388f3a6a8`):**
  - `cargo fmt --all -- --check` -> PASS (exit 0).
  - `cargo clippy --locked --all-targets -p goat2-client-core -p goat2-client-ffi -- -D warnings` -> PASS (exit 0, 0 warnings).
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-client-core -p goat2-client-ffi` -> PASS (exit 0; 948 `goat2-client-core` unit tests + all integration tests + all `goat2-client-ffi` unit/integration tests including Swift/Kotlin UniFFI binding checks passed, 0 failed).
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
  - `pnpm check:ratchets` -> PASS (exit 0).
  - `python3 scripts/check-layers.py --manifests` -> PASS (`check-layers: ok, 80 crates, 0 without a layer, 0 layer violations`).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`discipline: 0 finding(s)`).
  - Cross-Model C4 Pre-PR Review (`codex` / `anthropic/claude-opus-5-6` `high`, `thr_0093fb94fed2d90e5bfa34dc7e10cfbb`): Round 2 `APPROVE` (0 P0, 0 P1).
- **NOT RUN:** Whole-workspace `cargo test --workspace` (scoped to changed crates `goat2-client-core` and `goat2-client-ffi` per lane brief); mobile native iOS/Android builds (`apps/` untouched).

## Open Gaps
1. **P3 follow-up (out of Rust-only lane write scope, `apps/`):** Map `invalid OAuth callback URL: <category>` to user-friendly copy in Android `apps/mobile-android/app/src/main/java/si/goat/mobile/core/auth/LiveCloudAuthAndQrController.kt:277-279`.
2. **P3 follow-up (out of Rust-only lane write scope, `apps/`):** Update Kotlin mirror `apps/mobile-android/app/src/main/java/si/goat/mobile/core/auth/RustCloudAuthBindings.kt:166-176` (to accept bare `#` and `/callback/` and reject dot segments/raw authority forms) and refresh stale comment in `apps/mobile-ios/Sources/Core/Auth/LiveCloudAccountClient.swift:7-8`.
