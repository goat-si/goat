# Mobile bot roster during startup and reconnect

On 2026-12-14 the clean base was `385c147beca4e205ea30b9072452d591817016fb`.
Inferred from that revision under `apps/mobile/src/features/goat-bot/`, the disabled read in
`useMobileBotRoster.ts:26-37` missed both the in-memory fallback in `useKeptPerComputer.ts:215-218`
and the scoped projection. The offline reader in `useOfflineBotSummary.ts:49-65` stopped displaying
it on connect. The shared `packages/client-runtime/src/goatBot/botRoster.ts:39-47` correctly
honors false. Mobile conflated unknown and false.

## Decisions and audit

- Restore only for the selected computer through the existing scoped SQLite store. The hot shell's
  pinned IDs are preferences. They cannot prove the active pairing or replace the complete roster.
  Keep the five-field projection. `keptPerComputerStore.test.ts:72-101` excludes private thread
  IDs and purpose. The tab can show a fallback subtitle and count matching ask metadata. Chat,
  management, thread previews, chat tabs and send eligibility still require full profiles.
- Retain saved and hand-picked Home precedence. Only the roster may fall back to a sole pairing
  while config loads. The independent plan audit found two risks. Bind a projected tap and its
  conversation prefetch to the original computer and reject mismatched prepared routes. The
  second plan audit accepted both corrections.
- Sign-out and temporary detach both clear the account atom. The cloud service owns the durable
  sign-out purge. Preserve the existing refusal, lease and catalog fences. Never cache question
  text in the offline projection.

## Observed evidence

- At test commit `789e094857` with unchanged product code, `pnpm --filter @goat/mobile test
  --maxWorkers=6 useMobileBotRoster.hydration BotsTabScreen prepare-conversation` failed 13 cases
  and passed 36. The two member lists were empty, a projected row threw on purpose and the
  conversation lookup selected another computer.
- At `f6d43d28a2275163d1d347144ae71530b7c12023`, the same command with
  `useMobileBotRoster.test useKeptPerComputer keptSummaryPersistence keptPerComputerStore
  MobileNeedsYouStrip MobileBotRoster cloudAccountService` passed 190 tests across 14 files.
  `pnpm --filter @goat/mobile typecheck` exited 0 and
  `node scripts/check-discipline.ts 385c147bec HEAD` reported zero findings.
- NOT RUN: Release Hermes simulator and screenshot upload. The coordinator owns verification on
  the final PR head before merge. No merge or CI labels in this lane.
