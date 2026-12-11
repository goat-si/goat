# CUA TCC preflight and debugger recovery

## Goal
Bound permission preflights with honest pending and timeout diagnostics, and recover lost debugger attachments safely.

## Baseline & Audit Evidence
Baseline: `907259c81ed82b48ed37a3d7e320ff3aecd95ab2`.

Observed: `crates/goat2-host-cua/src/cua/status.rs:296` waits for an Automation probe after the driver's deadline. `apps/desktop/native/computer-use-helper/main.swift:458` invokes the Accessibility and Screen Recording checks through `PermissionSettle.swift:25`; both can block inside a read. `apps/chrome-extension/src/debugger.ts:598` already handles detach reasons and `debugger.ts:728` reconciles attachments after worker restart.

## Decisions
Never replay a failed debugger command. Forget an attachment when the debugger API reports it lost, letting the next command attach; retain a concurrent user-control state.

## Active Branches/SHAs
`goat2_pr074-cua-tcc-preflight-mv3-recovery`: test `1aa1395ace7`, partial fix `d0074d4276d`.

## Verification Proofs
`cargo test -p goat2-host-cua automation_probe_does_not_block_status_when_slow` on the inherited implementation with the new test: FAILED, 0 passed; 1 failed. The assertion reported `slow automation probe blocked the status answer`. The fake signals startup before the paused clock is advanced; it makes no OS permission probe.

On `1aa1395ace7`, `pnpm --filter @goat2/chrome-extension exec vitest run src/__tests__/debugger.test.ts -t 'forgets a lost attachment'` failed: expected `isAttached` false, received true.

On `d0074d4276d`, `pnpm --filter @goat2/chrome-extension test` passed: 7 files, 44 tests. `pnpm --filter @goat2/chrome-extension typecheck` passed. `node scripts/check-discipline.ts origin/goat2 HEAD` reported 0 findings.

NOT RUN: TCC regression, slice Rust test, Rust formatting and clippy, workspace typecheck, ratchets, i18n, independent review, cross-platform host check.

## Open Gaps
TCC soft and hard deadlines, bounded in-flight probe ownership, typed pending and timeout diagnostics, and tests remain unimplemented. Verify debugger recovery on restart, attach failure and user cancellation before delivery.
