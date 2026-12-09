# 2026-12-09 Part 3 step 3 slice 3: command answers, anonymous refusals and computer use state in @goat2/client

Base: origin/goat2 `ac62311c2c` (#4710; `host-client-lines` 5796, `goat2-client-impure-imports` 0/0). Branch
`goat2_part3_step3_slice3_client_projection`.

## What moved

- `packages/goat2-client/src/commandAnswer.ts`: the answers the web host client gives itself without a host answer
  (`notConnectedResult`, `noAnswerResult`, `commandTimeoutResult`, `uncertainStartResult` / `pendingStartResult` /
  `uncertainMutationResult`, `cleanupLostResult` / `cleanupRunFailedResult`, `isUnknownOutcome`), the shaping of a
  host answer (`isUnsupportedCommandError` moved from `apps/web/src/host/composerCatalogRpc.ts`, `refusedAnswer`,
  `parseErrorAnswer`, `commandValueAnswer` for the ten SSH / tailnet / LAN / code join / identity reads) and
  `parseAppearanceRead` / `parseAppearanceUpdate`. Messages, codes, reasons and retryable flags are unchanged.
- `packages/goat2-client/src/rejectionAttribution.ts`: `attributeAnonymousRejection` decides which waiting group
  (client settings, usage feed or queries, appearance, fleet updates, forwarded reads) an anonymous `bad_frame` /
  `unknown_frame` belongs to, in the same order and with the same rules as the five branches it replaces in
  `apps/web/src/host/client/frames.ts`; `frames.ts` keeps only the side effects (`onAnonymousRejection`).
- `packages/goat2-client/src/computerUseState.ts`: `ComputerUseStateSnapshot`, `INITIAL_COMPUTER_USE_STATE` and
  `foldComputerUseState`; `shared.ts` re-exports them, so `apps/web/src/host/client.ts` exports the same names.
  The `goat2:cua-emergency-stop` window event stays in `frames.ts`.
- Web callers: `settings.ts`, `frames.ts`, `feeds.ts`, `commands.ts`, `shared.ts`. `packages/v1/client-runtime`
  has no copy of these answers (its `goat2/*` methods answer through its own session), so nothing changed there.

## Ratchets

`host-client-lines` 5796 -> 5535 (lowered in `scripts/ratchets.json`). `goat2-client-impure-imports` 0/0. No ceiling
raised, no `as any`, no v1-lift adapted file touched.

## Red first

`commandAnswer.test.ts`, `rejectionAttribution.test.ts` and `computerUseState.test.ts` failed before the modules
existed (import not found), then passed (30 tests; the last, `unknown_frame` through the usage and appearance
branches, was added from the review's P3).

## Review

One read-only round (codex `xai/grok-4.7`, `5ef8d4b1e5`): PASS, no P0/P1. P3 fixed forward: the `unknown_frame` test
above. P3 left as is: `commandValueAnswer` failures now also carry `retryable` (only `identityRead` did); no caller
reads it on those paths.

## Verification

Recorded in the PR body: `pnpm --filter @goat2/client test` and `typecheck`, `pnpm --filter @goat2/web typecheck`,
`pnpm --filter @goat/client-runtime typecheck`, `vitest run src/host` in `apps/web` plus the 15 web test files that
drive the moved paths, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`,
`node scripts/check-discipline.ts origin/goat2 HEAD`.
