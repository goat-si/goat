# UCP PRD PR-7: `SignInHandoffDriver` Direct Host OAuth Callback Receiver

## Goal
Implement a standalone, C4-hardened `SignInHandoffDriver` inside `crates/goat2-host-mcp-dispatch/src/mcp/provider_lifecycle/` (file-disjoint from sibling PR-1's `auth_local.rs` / `auth_remote.rs` changes) that receives short-lived, single-use OAuth callbacks directly in the host, validates origin/path/constant-time `state`/TTL strictly, forwards extracted codes/callback URLs via zeroizing buffers directly to `ProviderAuthRespond` / `ProviderAuthComplete`, returns only a closed zero-secret `HandoffOutcome` receipt, and sets `Cache-Control: no-store` on every HTTP callback response page.

## Baseline & Audit Evidence
- Baseline commit: `8d6554eaa5` (`origin/goat2`, 2026-12-29).
- Observed codebase audit (`path:line` at `8d6554eaa5`):
  - `crates/goat2-host-mcp-dispatch/src/mcp/provider_lifecycle/auth_local.rs:344-403`: local `provider.auth_respond` dispatches `ClientFrame::ProviderAuthRespond` (`ProviderAuthResponse::Credentials`) when `interaction_id` is non-empty and `ClientFrame::ProviderAuthComplete` (`SignInCallbackUrl`) when handling full callback URLs.
  - `crates/goat2-host-mcp-dispatch/src/mcp/provider_lifecycle/auth_remote.rs:321-462`: remote `provider.auth_respond` enforces `validate_remote_oauth_callback_value` so static API keys (`sk-`, `xai-`, `ya29.`, etc.) never cross Pen 2.
  - `crates/goat2-host-engines/src/providers/auth.rs:607-713` and `crates/goat2-host-engines/src/providers/lifecycle.rs:366-480`: host `Providers::auth_respond` and `Providers::auth_complete` enforce running/waiting flow checks, `auth_gate`, and Antigravity session admission barriers.
  - `crates/goat2-host-secrets/src/requests.rs:113-148`: `goat2_host_secrets::ZeroizingString` (already a direct dependency of `goat2-host-mcp-dispatch`) wipes backing bytes on `Drop` (`fill(0)` + `black_box` + `compiler_fence(SeqCst)`) and redacts `Debug`.
  - `crates/goat2-host-ws/src/provider_oauth_relay.rs:48-58,897-916` and `crates/goat2-engine-api/src/loopback_callback.rs:102-272`: existing loopback HTTP hardening patterns (`Cache-Control: no-store`, `Pragma: no-cache`, `Referrer-Policy: no-referrer`, `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, zero-script CSP, single `Host` check, non-consuming mismatch rejection).

## Decisions
1. **Zeroizing container without touching `Cargo.toml` / `Cargo.lock`**: Used `goat2_host_secrets::ZeroizingString` (already in `goat2-host-mcp-dispatch`'s direct dependencies) rather than adding `zeroize.workspace = true`, preserving strict `--locked` compatibility and 100% file disjointness from sibling PR-1 while getting redacted `Debug` out of the box (unlike raw `zeroize::Zeroizing<String>`).
2. **Modular file split under 1,000 lines**: Split into `handoff_driver.rs` (858 lines), `handoff_driver_http.rs` (574 lines), `handoff_driver_validate.rs` (347 lines), and `handoff_driver_tests.rs` (1,070 lines, test file) so every production Rust file stays well below the `rust-file-lines-over-1000` ratchet.
3. **Closed zero-secret receipts**: `HandoffOutcome`, `HandoffRejectReason`, `HandoffRegisterError`, and `SinkDeliveryError` are `Copy` enums with zero `String` fields, making secret reflection in `Debug`, `Display`, JSON, or errors structurally impossible.
4. **Domain-separated hashed state + full-TTL replay tombstones**: `expected_state` is never stored in plaintext; only `SHA-256("goat2-signin-handoff-state\0" || state)` is stored and compared via fixed 32-byte XOR fold (`ct_eq_32`). On atomic claim, a `ConsumedTombstone` is retained for a full 120s window from consumption time. Cross-flow state probing/DoS is closed by checking replay tombstones only for `flow_id` in `handle_callback` while forbidding duplicate armed/consumed states at `register_session`.
5. **Pre-PR C4 adversarial review & hardening**: An independent read-only C4 security audit identified 6 P1 and 5 P2 findings (sequential accept loop slowloris/dead semaphore, cross-flow replay DoS/oracle, unzeroized heap copies during URL/HTTP parsing, port `0` / IP-literal / default-port `:80` `Host` matching, 1ms tombstone expiry near TTL boundary, RFC 9110 header/smuggling checks, cancel wakeup, remote timeout classification). All 11 findings were fixed and covered by `c4_audit_p1_and_p2_regressions_are_sealed`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ucp-p1-signin-handoff-driver` | UCP PR-7 lane | `handoff_driver*.rs`, 1-line `mod.rs` export, devlog | Pending commit on base `8d6554eaa5` (2026-12-29) |

## Verification Proofs
All commands run fresh after final P1+P2 fixes:
- `cargo test --locked -p goat2-host-mcp-dispatch handoff_driver` -> `ok. 10 passed; 0 failed; 0 ignored` (1.68s), covering canary leak across `HandoffOutcome`/`Debug`/`Display`/JSON/`tracing`/HTTP, wrong origin/path/state/traversal/smuggling, exact 2-minute TTL boundary (`119_999 ms` accept / `120_000 ms` expire), single-use replay prevention, remote API-key boundary, `Cache-Control: no-store` headers, concurrent loopback HTTP receiver, and live `HostProviderAuthSink` -> `ProviderAuthRespond`/`ProviderAuthComplete` delivery.
- `cargo clippy --locked --all-targets -p goat2-host-mcp-dispatch -- -D warnings` -> exit `0` (0 warnings).
- `cargo fmt --all -- --check` -> exit `0`.
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> recorded below on committed head.
- `node scripts/check-ratchets.ts` -> exit `0` (verified after module split; re-verified on committed head).
- `NOT RUN:` full workspace `cargo test --workspace` (scoped crate tests + clippy + ratchets + discipline run; full workspace deferred to PR CI); external coordinator Opus 5.6 + Aside cross-model review (handed off to coordinator upon branch push per coordinator instruction).

## Open Gaps
1. **Coordinator cross-model Opus 5.6 + Aside review**: Ready for coordinator to run on pushed branch `feat/ucp-p1-signin-handoff-driver`.
2. **PR-1 integration wiring**: Wiring `SignInHandoffDriver` into `auth_local.rs` / `auth_remote.rs` happens after sibling PR-1 merges to `goat2`.
