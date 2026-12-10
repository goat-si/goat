# Web react-effect burndown, wave 1 (outside bot-home and v1)

## Goal
Lower the `react-effect-hooks` ratchet (`goat/react-effect-budget`, scripts/lib/ratchets.ts) by removing React effects
that are not needed in `apps/web/src` outside `bot-home/`, `app/BotChat.tsx` and `v1/` (owned by other lanes), with
no justification comments added to dodge the count and 0 React Compiler bailouts.

## Baseline & Audit Evidence
- Baseline `origin/goat2` 3bcc0f7e95 (2026-12-10). Observed: `react-effect-hooks` 164 / 164; 59 of them in this lane's
  scope, 102 in `v1/`, 1 in `bot-home/`, 2 in `app/BotChat.tsx`.
- Audit of the 59 (read from code): most are real external sync and stay: host feeds (`watch*`, `client.subscribe`),
  window/document listeners (keydown, focus, visibility), timers, module port installs (`installProviderPort`,
  `setV1Navigator`, `setProvidersOpener`, `setGoat2InboxSource`), the power-save hold, DOM focus restore, data
  fetches with abort. Effects that write the UI store or localStorage on a prop change (`useResponsiveSidebar`'s
  widen hook, `useThreadModes` project model) stay because that write cannot run during render.
- ThreadColumn's mounted ref was a candidate and stays: besides guarding setState it stops `onStarted` navigation and
  `waitForRemoteThread` after unmount (apps/web/src/threads/thread-mode/ThreadColumn.tsx at 3bcc0f7e95).
- Observed bug: `useProviderUsage`'s tick effect re-rendered without re-running `selectUsage` under React Compiler, so
  the usage chip never turned stale at its reset in the shipped app. Proof: apps/web/src/agents/useProviderUsage.test.tsx
  in the `unit-compiled` project fails at `expect(latest.stale).toBe(true)` on 3bcc0f7e95.

## Decisions
- Seven effects removed (lane, 2026-12-10): ModelChip queue reset (queue-tagged state with an epoch), deferred-switch
  drop and openRequestNonce open, all settled during render; `useProviderUsage` clock through useSyncExternalStore;
  Workspace mode-switch overlay close during render (apps/web/src/app/modeOverlays.ts); DevicesSection shown pairings
  and last ending in state (also removes one justified effect); AgentsSurface mounted flag that only guarded setState.
- Workspace's render-time rule is stronger than the old effect on purpose: the bot sheet is never held outside bots
  mode (before, the right-panel shortcut on a narrow window outside bots mode opened an invisible sheet whose Escape
  handler swallowed Settings' Escape). The split effect opens the sheet only in bots mode (review round 1 P1: without
  that guard the uncompiled build looped), and returning to bots mode restores it.
- The brief's 164 -> <=135 target is not reachable inside this scope without justification comments or wrappers;
  reported to the coordinator.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_part3-ts-react-effects-wave1 | Lane TS-Effects | this slice | see PR (2026-12-10) |

## Verification Proofs
On the branch tip (2026-12-10):
- `cd apps/web && npx vitest run --project unit --project unit-compiled` -> 968 files passed, 6919 tests passed, 1 skipped.
- `pnpm check:ratchets` -> exit 0, `react-effect-hooks 157 / 164`, `react-compiler-bailouts 0 / 0`.
- `node scripts/react-compiler-bailouts.ts` -> 0 bailouts.
- `NODE_OPTIONS=--max-old-space-size=6144 pnpm -r typecheck` -> exit 0.
- `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0.
- New tests: apps/web/src/providers/ModelChip.resets.test.tsx and apps/web/src/settings/pairPhoneOutcome.test.tsx pass on
  the old and new code (behavior kept); the new useProviderUsage case and pairPhoneOutcome's second-view check fail when
  the guarded line is removed; apps/web/src/app/modeOverlays.test.tsx loops to OOM in `unit` without the bots-mode guard.
- Independent review (Codex gpt-6.1-terra xhigh): round 1 BLOCK (P1 above), round 2 APPROVE.
- NOT RUN: browser project, Electron dev build, manual narrow-window check in the app.

## Open Gaps
- 157 remain. The next real cuts are in `v1/` (lane TS-9). In this scope, the rest are external sync; lowering the
  count further needs an owner decision on honest `-- reason` justifications for them.
