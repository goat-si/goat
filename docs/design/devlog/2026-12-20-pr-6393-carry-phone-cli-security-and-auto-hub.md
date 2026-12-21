# PR #6393 Carry: Headless Mobile Pairing CLI Security & Auto Hub PoolPrimaryCard

Base: `63c9a8de24800eb2c76c24ac2d38e7d3f9ce9d6d` (`origin/goat2`).
Carried commit: `567906f8dc943fdea03dde8b72610bea1f19f4af` (`pjhsion <221321419+pjhsion@users.noreply.github.com>`, rebased cleanly from `b568d0818`).

## 4-Layer Vertical Wiring

| Layer | Wired Surface | Status |
|---|---|---|
| Core | `crates/goat2-host-core/src/core/commands/ws_host/pool_status.rs` (`hub_managed()` guard); `crates/goat2-host-ws/src/account_pending_http.rs` (`/api/account/phone-admits*` + constant-time 6-digit SAS verification) | Wired & tested |
| Contracts | `crates/goat2-contracts/src/{pool_brain.rs,subscribe/host_frame_status.rs}` → regenerated `packages/contracts-rs/{schema/HostFrame.schema.json,src/generated/HostFrame.ts,src/generated/PoolBrainStatus.ts}` | Blessed & verified |
| CLI / UI | `crates/goat2-host-cli/src/{cli/mod.rs,cli/output.rs,cli/output/connect.rs,connect.rs,connect/phone.rs,connect/phone_wait.rs}` (`person_at_terminal` gate, stderr-only SAS, JSON redaction, 503/401 handling); `apps/web/src/slot-features/bot-inspector/{BotInspector.tsx,PoolPrimaryCard.tsx}`, `apps/web/src/bot-home/{poolBrain.ts,poolCopy.ts}`, 9 locale `botPool.json` | Wired & tested |
| Docs / Dogfood | `docs/user-guides/connecting-computers.md`; fail-first P0/P1 tests in `phone_tests.rs`, `cli/tests.rs`, `PoolBrainUi.test.tsx`, `poolBrain.test.ts` | Verified |

## Fixes Applied on Top of PR #6393

1. **P0 (Security)**: Gated `connect phone pending` and `connect phone approve` (including `--verify-code`) on `person_at_terminal(...)` (`interactive_terminal_required` for `--json`, non-TTY pipes, and `GOAT_THREAD_ID`/`GOAT_MCP_URL`/`T3CODE_THREAD_ID`), omitted `code` from `PendingPhoneRequest::to_json`, stripped `requests[*].code` in `format_json`, and routed formatted SAS codes exclusively to interactive terminal stderr.
2. **P0 (CI)**: Regenerated `packages/contracts-rs` (`HostFrame.schema.json`, `HostFrame.ts`, `PoolBrainStatus.ts`) via `GOAT2_CONTRACTS_BLESS=1` and verified unblessed `cargo test --locked -p goat2-contracts --test generated` (7/7 passed).
3. **P1 (Error handling)**: Inspected JSON `error` codes before mapping HTTP 401/403 in `PhoneAdmitHttpClient::map_http_failure` (with case-insensitive auth-code check and secret scrubbing), and treated HTTP 503 `pen_unavailable` and HTTP 401 `sign_in_required` as empty account admits in `collect_pending` while preserving real `unauthorized` failures. Fixed `Box<PhoneInvite>` rebase drift in `phone_tests.rs`.

## Verification

- **Fail-first RED**: `p0_non_interactive_pending_and_approve_refused_and_json_omits_sas_code` (leaked `"code": "482913"`), `p1_pending_handles_pen_unavailable_and_sign_in_required_vs_real_auth_rejection` (failed on 503 `pen_unavailable`), and `goat2-contracts --test generated` (out-of-date `contracts-rs`) all confirmed red before fixes.
- **Rust**: `cargo fmt --check`, `cargo clippy --locked -p goat2-contracts -p goat2-host-cli -p goat2-host-ws -p goat2-host-core --all-targets -- -D warnings`, `cargo test --locked -p goat2-contracts -p goat2-host-cli`, `cargo test --locked -p goat2-host-ws --lib account_http::pending_http` (7/7), `cargo test --locked -p goat2-host-core --lib pool_status` (2/2) — all passed, 0 failures.
- **TS / Ratchets / Discipline**: `pnpm --filter @goat2/contracts-rs typecheck`, `pnpm --filter @goat2/web typecheck`, `vitest run src/bot-home/PoolBrainUi.test.tsx src/bot-home/poolBrain.test.ts` (15/15), `pnpm check:ratchets` (`host-core-src-lines` 91462/91495, `rust-file-lines-over-1000` 134/134, `phone-command-wiring` 0/0), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).
- **Independent Neon Review**: PASS (0 P0, 0 P1; 1 minor P2 hardening in `map_http_failure` folded in and re-verified).
- **UI Screenshots**: Required for PR Evidence (`AGENTS.md`) because `PoolPrimaryCard.tsx` adds a visible `auto-hub` card state; attach/upload screenshot from final head to PR #6393 (or apply maintainer `ui-screenshot-waived`) — never commit screenshots to the branch.

## NOT RUN

- `git push` (not authorized / expired `gh` token on `lidge`; delivered verified `git bundle`).
- Full workspace `cargo test --workspace`, full `pnpm -r test`, mobile/native iOS/Android suites, live browser screenshot capture of `PoolPrimaryCard`.
