# Full CI `Web & Desktop` CUA strip test alignment (`BD-219`)

## Goal
Unblock Full CI (`lane=full`, `Web & Desktop`) by aligning the 3 CUA strip unit tests broken by `b921c573b36` (`BD-219`) with the intentional non-flicker `ThreadComputerUseStrip` contract without reverting `BD-219` or weakening coverage of remote `machine` forwarding, zero local-to-remote emergency-stop bleed, or browser tab cursor exclusion.

## Baseline & Audit Evidence
- Baseline `79d54f53a12` (`origin/goat2`, 2026-12-07); CI failure observed on `3dee31c2cc63` (`Web & Desktop`, 3 failed / 5059 passed).
- Reproduced all 3 failures on baseline via `pnpm --filter @goat2/web test src/agents/AgentDetail.cua.test.tsx src/threads/ThreadMode.cua.test.ts` (3 failed / 4 passed):
  1. `apps/web/src/agents/AgentDetail.cua.test.tsx:194` — expected `[data-cua-status-pill="agent_controlling"]` during `phase: "acting"`.
  2. `apps/web/src/agents/AgentDetail.cua.test.tsx:355` — expected `[data-cua-status-pill="agent_controlling"]` during `phase: "acting"`.
  3. `apps/web/src/threads/ThreadMode.cua.test.ts:107` — expected `hasActiveComputerUseStrip({ cursorPhase: "acting", cursorTargetId: "desktop:Notes" })` to be `true`.
- Audited `apps/web/src/v1/seam/goat2/cua/ThreadComputerUseStrip.tsx`, `apps/web/src/agents/AgentDetail.tsx`, `apps/web/src/threads/ThreadMode.tsx`, and `apps/web/src/requests/useDock.tsx`:
  - `b921c573b36` (`BD-219`) intentionally hid the strip during ordinary `agent_controlling` (`moving`/`acting`/`thinking`) while preserving all intervention states (`stopped`, `permission_needed`, `waiting_for_you`, `user_controlling`, `screen_locked`, `private_paused`).
  - `AgentDetail` and `ThreadMode` still preserve remote `machine` forwarding, scoped `viewKey` cursor clearing, zero local-to-remote `emergencyStopped` bleed, and browser cursor exclusion; no production code bug was found.

## Decisions
- Kept `ThreadComputerUseStrip.tsx` and `AgentDetail.tsx` production behavior untouched (`BD-219` preserved).
- Updated `apps/web/src/agents/AgentDetail.cua.test.tsx`:
  - Test 1 asserts ordinary `acting` leaves `[data-cua-thread-strip]` unmounted (`BD-219`), then exercises a remote `yielded` intervention with an open `handoff` request to verify `[data-cua-thread-strip="user_controlling"]`, remote `machine` forwarding on `resolve_request`, and scoped `viewKey` cursor clearing.
  - Test 3 asserts local gateway `emergencyStopped: true` never bleeds onto a remote child thread (stays unmounted during `acting` and renders `user_controlling` rather than `stopped` during `yielded`), while a local child thread under the same gateway state renders `stopped` and resumes via `resumeComputerUse`.
- Updated `apps/web/src/threads/ThreadMode.cua.test.ts`:
  - Asserts `hasActiveComputerUseStrip` returns `false` during ordinary `acting` for both browser and desktop cursors (`BD-219`) while `deriveThreadComputerUseStatus` still excludes browser tabs, and verifies intervention states (`yielded`, `screen_locked`, `cursorNeedsYou: true`) exclude browser tab cursors (`tab:1` and 4-tuple runtimeTabId) while mounting for `desktop:Notes`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_neon_fix_full_ci_cua_strip_tests | Neon Hotfix Lane 6 | Web CUA strip test alignment (`BD-219`) | see branch tip commit (2026-12-07) |

## Verification Proofs
- `pnpm --filter @goat2/web test src/agents/AgentDetail.cua.test.tsx src/threads/ThreadMode.cua.test.ts src/v1/seam/goat2/cua/ThreadComputerUseStrip.flicker.test.tsx src/v1/seam/goat2/cua/cuaUi.test.tsx src/v1/seam/goat2/cua/cuaUi.hygiene.test.tsx`: exit 0, 5 test files passed, 23/23 tests passed.
- `pnpm -r typecheck`: exit 0 (all 43 workspace projects).
- `pnpm check:ratchets`: exit 0 (all PASS/LOWERABLE).
- NOT RUN: full `@goat2/web` unit/browser suites (745 unit files; scoped TS-only verification floor per lane brief).
