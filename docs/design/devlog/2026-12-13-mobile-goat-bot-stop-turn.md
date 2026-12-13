# Mobile GOAT Bot: Stop a running turn (#5821)

- **Issue**: #5821 (`[E2E-iOS] [release .1] GOAT Bot chat offers no way to stop a running turn`)
- **Base**: `origin/goat2` @ `3981a027f9`
- **Class**: C2/C3 (mobile composer UI, shared turn-interrupt state, and 9-locale i18n catalog update)

## Root cause

1. `apps/mobile/src/features/goat-bot/GoatBotRouteScreen.tsx` already wires `onStopBotTurn` to `threadEnvironment.interruptTurn` (`thread.turn.interrupt`).
2. `apps/mobile/src/features/goat-bot/GoatBotScreen.tsx` forwarded `onStopBotTurn` only to `GoatBotDeferredSwitch`, which returns `null` unless a cross-provider model switch is pending (`deferredProviderSwitch`).
3. `apps/mobile/src/features/goat-bot/GoatBotComposer.tsx` rendered only a single `Send message` (`arrow.up`) `ComposerActionButton` in both its main row and dictation toolbar, with no active-turn stop branch. Both the RN feed (`LegendList`) and native feed (`LazyGoatBotNativeFeed`) share this composer.

## Implementation

1. **Shared turn-stop controller (`apps/mobile/src/features/goat-bot/useGoatBotTurnStop.ts`)**:
   - Detects an active interruptible run from `session.chatShell?.runtime` (`preparing | queued | starting | running | waiting` with a non-empty `activeRunId`), and checks `session.chatActivityRun` (derived in `useMobileGoatBotSession.ts` via `deriveThreadActivityRun` on the resident projection, guarded for partial projections) so Stop hides once `chatActivityRun.runId === activeRunId && chatActivityRun.turnEnded === true`.
   - Targets the displayed `session.historyEnvironmentId` + `session.threadId` (tracking member bots and multi-chat tabs) and disables composer Stop in task views (`taskId !== undefined`).
   - Coordinates a single stop lifecycle (`idle` -> `pending` -> `landed` / `timedOut`) with a synchronous `inFlightRef` lock + monotonic token shared between composer Stop and `GoatBotDeferredSwitch` ("Switch now").
   - Resets `pending` immediately on `AsyncResult.isFailure` (the real `useAtomCommand` failure shape), rejected promise, or synchronous throw; ignores stale failures from previous runs/tabs; re-enables after 10 s if the host never settles; and applies a 500 ms `replacementBlocked` tap guard after the active run settles.
   - Disables Stop when `!session.canSend` (offline / permission denied / deleted member) while preserving `GoatBotDeferredSwitch`'s `mayStop` hide behavior.
2. **Composer wiring (`GoatBotScreen.tsx`, `GoatBotComposerPane.tsx`, `GoatBotComposer.tsx`, `GoatBotDeferredSwitch.tsx`)**:
   - In `GoatBotComposer`, when `!hasDraft && turnStop.showStop`, renders `ComposerActionButton` with `icon="stop.fill"`, `variant="danger"`, `disabled={turnStop.disabled}`, and localized `accessibilityLabel` (`Stop {title}'s current turn` / `Stopping {title}'s current turn`).
   - Preserves `Send message` when the user types text or attaches files while a turn is running (queued/follow-up messages) and blocks both Send and hardware Return `onSubmit` during `replacementBlocked`.
   - In `ComposerDictationToolbar`, branches on `showStopAction` before `presentation.showsSend` (matching `ThreadComposer`) so Stop stays reachable during voice dictation.
3. **i18n (`apps/mobile/src/i18n/translations/*.json`)**:
   - Added ICU-hashed keys `08edb0dc001ce135` (`Stop {title}'s current turn`) and `a7e42e3b7cd67a47` (`Stopping {title}'s current turn`) across all 9 mobile locales (`de`, `en`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`).

## Verification receipts

- **Red-on-base -> Green**: `GoatBotScreen.stopTurn.test.tsx` failed 6/6 on base `3981a027f9` (missing Stop control) and passes 7/7 after the fix; `useGoatBotTurnStop.test.tsx` passes 4/4; `GoatBotComposer.test.tsx` passes 16/16; `GoatBotScreen.deferredSwitch.test.tsx` passes 3/3.
- **Full mobile Vitest suite**: `LC_ALL=C pnpm --filter @goat/mobile test` -> **1074/1074 files passed (9938 passed, 1 skipped, 0 failed)**.
- **Workspace typecheck**: `pnpm -r typecheck` -> exit 0 (all 21 projects).
- **Ratchets**: `pnpm check:ratchets` -> exit 0.
- **i18n**: `pnpm check:i18n` -> exit 0 (9 languages, 0 missing keys, 0 problems); `apps/mobile/src/i18n/catalogs.test.ts` -> 9/9 passed.
- **Frontend layers**: `pnpm check:frontend --changed origin/goat2` -> exit 0 (0 new violations).
- **Surface parity**: `pnpm check:parity` -> exit 0 (0 findings).
- **Discipline**: `node scripts/check-discipline.ts` -> exit 0 (0 findings).
- **Production iOS Hermes bundle**: `pnpm --filter @goat/mobile exec expo export --platform ios` -> exit 0 (36 MB `.hbc`, React Compiler enabled).
- **Independent reviews**:
  - Plan review (`codex` `gpt-6.1-terra` `xhigh`): folded P1 (`turnEnded` from resident projection) and P2s (dictation toolbar order, sync lock + token, Return guard, `canSend` gating).
  - Code review 1 (`codex` `xai/grok-4.7` `xhigh`): **NO P0/P1 FINDINGS**.
  - Code review 2 (`codex` `anthropic/claude-opus-5-5` `xhigh`): folded round-1 P1 (`AsyncResult.isFailure` detection for `useAtomCommand`), round 2 -> **NO P0/P1 FINDINGS**.
- `NOT RUN:` Release Hermes iOS Simulator boot and `UI screenshot` PR evidence (owned by the local Mac simulator lane).
