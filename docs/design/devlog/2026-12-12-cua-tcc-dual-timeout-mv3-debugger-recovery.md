# CUA TCC preflight and debugger recovery

## Goal
Bound permission preflights with honest pending and timeout diagnostics, and recover lost debugger attachments safely.

## Baseline & Audit Evidence
Baseline: `907259c81ed82b48ed37a3d7e320ff3aecd95ab2`.

Observed: `crates/goat2-host-cua/src/cua/status.rs` waited for the host Automation check in `spawn_blocking` with no bound, and the Settings answer waited on the helper's `check_permissions` reply (Accessibility and Screen Recording reads, `apps/desktop/native/computer-use-helper/PermissionSettle.swift`) for up to the 20 s `PROBE_TIMEOUT` behind a process-wide mutex, so every other status call queued behind a stuck read. `apps/chrome-extension/src/debugger.ts` reconciled worker-restart orphans only for page targets whose `extensionId` matched; Chrome sets `TargetInfo.extensionId` only for `background_page` targets, so that filter never matched and a later attach failed with "Another debugger is already attached".

## Decisions
- Tokio cannot cancel a `spawn_blocking` task, so a probe slot (`crates/goat2-host-cua/src/cua/status/bounded.rs`) owns at most one running check per permission kind (Automation: one slot; driver check: one slot per launch executable and state dir). Callers only wait on it.
- Soft deadline: the caller answers pending (`Probe::Pending`, `AutomationGrantStatus::Pending`) while the check goes on. Hard deadline, measured from the check's start: timed out (`Probe::HelperUnreachable` / `Probe::Failed`, `AutomationGrantStatus::TimedOut`); a later call reuses the stuck check and never starts a second one. A check that answers after every caller left records its result; the next call within 30 s takes it once. None of these states carries a grant.
- Deadlines: Automation soft 2 s, hard 10 s. Driver check soft 8 s, hard 25 s (the driver's own 20 s timeout plus time to stop it). Settings (`read_for_settings`) waits up to the soft deadline; computer use readiness (`read_with_meta_and_input_monitoring`) waits for the whole check, so actions do not fail on a check that is merely slow.
- No wire contract change: a pending driver check reads as `helper_unreachable` (through the helper) or `driver_unavailable` (direct), grants `unknown`, next step "still checking", and the reason in `diagnosticReason`. A dedicated `checking` readiness value would be a contract change and is left for a separate slice.
- The Swift helper is unchanged: the host bounds its wait on the helper's answer.
- Never replay a failed debugger command. Forget an attachment when the debugger API reports it lost, letting the next command attach; retain a concurrent user-control or closed state.
- Debugger ownership is proved by Chrome itself: only the attaching extension may send to or detach a tab. Reconciliation no longer filters on `extensionId`, skips tabs the manager holds, and reports only detaches that succeeded. An attach that meets this extension's own stale attachment detaches it once and attaches again; another debugger keeps `attach_failed`.

## Active Branches/SHAs
`goat2_pr074-cua-tcc-preflight-mv3-recovery`: chrome-ext RED `1aa1395ace7`, fix `d0074d4276d`; Automation RED `d2d5c7a2cb4`; bounded-check RED `23e1775c489`, fix `29bf872b738`; worker-restart RED `21e1fe1a80a`, fix `2b550905afe`; Settings pending flag and end-to-end Settings read test `1e74e37d12b` (written after the fix: a guard, not a RED proof).

## Verification Proofs
`cargo test -p goat2-host-cua automation_probe_does_not_block_status_when_slow` on the inherited implementation with the new test: FAILED, 0 passed; 1 failed. The assertion reported `slow automation probe blocked the status answer`. The fake signals startup before the paused clock is advanced; it makes no OS permission probe.

On `1aa1395ace7`, `pnpm --filter @goat2/chrome-extension exec vitest run src/__tests__/debugger.test.ts -t 'forgets a lost attachment'` failed: expected `isAttached` false, received true.

On `23e1775c489` (seam keeps the unbounded wait), each new test binary run alone under a 20 s alarm: the soft-deadline, hard-deadline, late-result, stale-result (slot level) and the Automation pending, timed-out, late-result and slow-helper tests hung until the alarm (exit 142); `concurrent_checks_share_one_probe` and `a_lost_probe_frees_the_slot_and_never_answers` failed; `automation_probe_does_not_block_status_when_slow` failed. The fast-path and full-wait guards passed, as intended. All fakes prove they started (a channel) before the paused clock reaches a deadline; no test sleeps or makes a real permission call.

On `21e1fe1a80a`, `pnpm --filter @goat2/chrome-extension exec vitest run src/__tests__/debugger.test.ts`: 2 failed, 19 passed. The restart command test got "Another debugger is already attached" and the reconciliation test adopted `[]`. The six other new tests (attach failure, foreign debugger, lost attachment, user cancel, closed target, reattach refusal) passed on the existing code: they are coverage.

On `2b550905afe`: `cargo test -p goat2-host-cua` 871 passed, 0 failed, 7 ignored; `pnpm --filter @goat2/chrome-extension test` 7 files, 52 tests passed; `cargo fmt --all --check` exit 0; `cargo clippy -p goat2-host-cua --all-targets --no-deps -- -D warnings` clean. Without `--no-deps` clippy stops in the untouched dependency `crates/goat2-host-kit/src/appearance_theme_set.rs:82` (`unnecessary if let`), present on the baseline.

Final gates on `1e74e37d12b`: `cargo fmt --all --check` exit 0; `cargo test -p goat2-host-cua` 872 passed, 0 failed, 7 ignored; `cargo clippy -p goat2-host-cua --all-targets --no-deps -- -D warnings` and the same for `goat2-host-core` exit 0; `cargo test -p goat2-host-core computer_use` 7 passed; `pnpm --filter @goat2/chrome-extension test` 7 files, 52 tests passed; `pnpm -r typecheck`, `pnpm run check:ratchets`, `pnpm run check:i18n` exit 0; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: real macOS TCC behavior (Automation, Accessibility, Screen Recording prompts or stuck reads), a real Chrome worker restart, Windows and Linux host runs, independent review.

## Open Gaps
A pending driver check reuses the `helper_unreachable` / `driver_unavailable` wire states; clients show their copy for those states next to the "still checking" next step until a dedicated readiness value exists.
