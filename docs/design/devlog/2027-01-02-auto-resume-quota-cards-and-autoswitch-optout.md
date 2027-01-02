# 2027-01-02 — Opt-In Thread Auto-Resume, Progressive Quota Streaming & Per-Provider Auto-Switch Opt-Out (L1-P2-03, L4-P2-04)

## Scope & Base

- Branch: `feat/auto-resume-quota-cards-and-autoswitch-optout`
- Base: `origin/goat2` (`fea9a0d3897`)
- Strictly disjoint from `#8351` (`runner/dispatch.rs`), `#8359` (`V1ThreadRightPanel.tsx`), `#8360` (`antigravity_recovery/service_failures.rs`), `#8371` (`mcp_usage.rs`/`scheduler_status.rs`), and `+0` net lines in `crates/goat2-host-core/src`.

## Summary of Changes

1. **L1-P2-03 — Opt-in thread auto-resume with fire-time standing verification:**
   - Added `crates/goat2-host-scheduler/src/auto_resume.rs` (backed by `LimitAutoResumeQueue` / `limit_auto_resume.sqlite` and atomic 0600 `thread-auto-resume-opt-in.json`, default OFF) and authenticated `GET`/`POST /api/threads/auto-resume` (`crates/goat2-host-scheduler/src/auto_resume_http.rs`, mounted in `crates/goat2-host/src/server.rs`).
   - Re-verifies opt-in state, reset timestamp, thread waiting state, account standing (enabled/policy/not paused/signed-in/not cooling down), and per-machine device standing (drain state, Pen binding/revocation, enabled state, fleet online state) at fire time; resumes via `Msg::RetryPreparation(false, ...)` without mutating host-wide `autoResumeLimitedThreads`.
   - Added host-backed `apps/web/src/usage/threadAutoResumeStore.ts` (`useSyncExternalStore`, 0 `useEffect`) and `apps/web/src/usage/ThreadAutoResumeToggle.tsx`, wired into `apps/web/src/providers/RateLimitRecoveryBar.tsx`.
2. **L1-P2-03 — Progressive per-provider quota probe streaming:**
   - Added `crates/goat2-host-engines/src/providers/quota_stream.rs` (`QuotaStreamHub`, `QuotaProbeEvent`, `seed_progressive_checking_rows_locked`) wired into `refresh_for_command` (`refresh.rs`) and parallelized due probes in `auto_refresh.rs` so cold start publishes immediately and slow providers never block faster quota cards.
   - Updated `apps/web/src/usage/RemainingView.tsx` to render fast loaded cards immediately alongside filtered, deduplicated probing rows (`data-usage-provider-probing`) for slow providers still checking.
3. **L4-P2-04 — Per-host, per-provider `autoSwitchAccount` opt-out & unknown-candidate usage probing:**
   - Added `crates/goat2-host-engines/src/providers/auto_switch_policy.rs`, config key `autoSwitchAccount` in `settings.rs`/`instances.rs`/`entries.rs` (propagated atomically across sibling accounts of the same provider; `autoSwitchAccountOff` wire marker), and wired enforcement across interactive chats (`account_moves.rs`, `account_select.rs`, `control/account_moves.rs`), background workers (`account_start.rs`, `cloud_accounts.rs`), and scheduled tasks (`crates/goat2-host-scheduler/src/runner/thread_defaults.rs`).
   - Added deduplicated, tracked, fail-closed `Providers::resolve_failover_with_usage_probe` (wired in `crates/goat2-host-control-runtime/src/control/account_moves.rs`) to probe unknown/stale candidate accounts' usage before switching into them without stalling `auto_refresh` or switching blind into still-unknown accounts.
   - Added per-provider `autoSwitchAccount` toggle row in `apps/web/src/providers/AccountPolicyRows.tsx` and `ProviderDetail.tsx` (updating all sibling accounts in the provider group).
4. **L4-P2-04 — Antigravity quota cooldown early lift (> 60 s):**
   - Added `crates/goat2-engine-acp/src/agents/antigravity_recovery/cooldown_lift.rs` (`should_lift_antigravity_cooldown`, `ANTIGRAVITY_COOLDOWN_LIFT_MIN_ELAPSED_MS = 60_000`, requiring live headroom `< 100%`) and wired into `CooldownBook::note_reading` in `crates/goat2-host-engines/src/providers/account_health.rs`.
5. **L4-P2-04 — Status-bar usage popover (all saved accounts, all shown limit windows):**
   - Added `apps/web/src/usage/statusBarUsageModel.ts` (using `shownQuotaWindows` and `driverDefaultAccounts`), `StatusBarUsagePopover.tsx` (Escape + click-away backdrop, cooldown preserved alongside Default), and `statusBarUsagePopover.css` following Recessed Precision (`INV-01..10`, `PHIL-01..07`, 100% opaque `--surface-popover`, `>=12px` floor, Light + Dark parity), wired into `apps/web/src/components/chat/ThreadDetailsTelemetry.tsx`, `V1ThreadDetailsPopover.tsx`, `UsageHeader.tsx`, and `V1UsageScreen.tsx`.
   - Localized all new strings across all 9 locales (`en`, `de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`).

## Review & Verification

- **C-Gate Review Round 1 (`ae4c887b04`):** Identified 1 P0 (`update_settings` mutation) and 4 P1 (host wiring/device standing, candidate probe timeout/blind failover, provider toggle sibling sync, cold-start progressive seeding) plus P2/P3 polish — all fixed in this revision.
- `cargo fmt --all -- --check`: PASS
- `cargo clippy -p goat2-engine-acp -p goat2-host-engines -p goat2-host-scheduler -p goat2-host-control-runtime -p goat2-host --all-targets -- -D warnings`: PASS (0 warnings)
- `cargo test -p goat2-engine-acp --lib -- antigravity_recovery::cooldown_lift`: 1/1 PASS
- `cargo test -p goat2-host-engines --lib -- providers::auto_switch_policy providers::quota_stream providers::account_health providers::account_moves providers::account_select providers::account_start`: PASS
- `cargo test -p goat2-host-scheduler --lib -- auto_resume`: 4/4 PASS
- `pnpm --filter @goat2/web exec vitest run --project unit src/usage/AccountQuotaDistribution.test.tsx src/usage/usage.test.tsx src/components/chat/ThreadDetailsTelemetry.test.tsx src/providers/HostAccounts.test.tsx src/providers/ProviderAccounts.test.tsx`: 5/5 files, 108/108 PASS
- `node scripts/react-compiler-bailouts.ts` on all 7 touched TSX files: CLEAN (0 bailouts)
- `pnpm --filter @goat2/web typecheck`: PASS
- `pnpm check:i18n`: PASS (9 languages, 0 missing keys)
- `pnpm check:ratchets`: PASS (0 regressions, `react-effect-hooks = 101/101`, `web-components-dir-files = 654/654`, `recessed-precision-web-invariants = 0/0`, `goat2-host-src-lines` under ceiling, `goat2-host-core/src` +0 net lines)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings
- `pnpm --filter @goat2/web check:entry-bundle`: PASS
- Visual Light + Dark verification via `screen.tab()` in `goat_screen_run`: PASS.
- `NOT RUN:` Full workspace Rust test matrix and Windows cross-compilation (Stage 2 coordinator train).
